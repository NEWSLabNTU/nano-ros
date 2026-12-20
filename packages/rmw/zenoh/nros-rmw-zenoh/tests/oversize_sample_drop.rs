//! GitHub #7298 -- a sample larger than the receiver's reassembly buffer.
//!
//! zenoh-pico reassembles a fragmented sample into a buffer of
//! `NROS_ZENOH_FRAG_MAX_BYTES` and frees one that overflows it in the read
//! loop, on a success return: the subscription it was for never sees it and
//! no call returns an error. This lane builds that buffer at 512 B and the
//! unicast batch at 256 B. The batch matters: a sample that fits one batch
//! travels whole and is never reassembled, which is why the receive ceiling
//! is the larger of the two. These tests hold the two ways that loss is now
//! visible:
//!
//! - **the count**: `nros_rmw_zenoh::defrag_drops_total()` counts every such
//!   drop in the process;
//! - **the protected subscriber**: the dropped sample still took a sequence
//!   number on the publisher, so the next sample the subscription receives
//!   carries `IntegrityStatus::gap == 1`.
//!
//! And the one case the gap cannot cover, stated rather than left implicit:
//! when every sample after some point is oversize, nothing more arrives, so no
//! `IntegrityStatus` exists to carry a gap. Only the count reports it, and the
//! silence is the age monitor's (`max_outage`) to judge.
//!
//! The link is IVC's host mock. The two peers are two processes, as in `point_to_point_peer`:
//! the test re-runs its own binary as the receiving peer, and the two exchange
//! one marker file each way. The good samples come first, so a missing sample
//! later is a drop and not a link that never came up.
//!
//! Runs in `just check required-features-tests` (`.config/feature-lanes.toml`).
//! Needs no router and no network.

#![cfg(all(
    feature = "platform-posix",
    feature = "link-ivc",
    feature = "safety-e2e"
))]

mod support;

use nros_rmw::{
    Publisher, QoSProfile, Session, SessionMode, TopicInfo, Transport, TransportConfig,
};
use nros_rmw_zenoh::ZenohTransport;
use std::{
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Fits the lane's 512-byte reassembly buffer, with headers.
const GOOD: usize = 100;
/// Overflows it four times over.
const OVERSIZE: usize = 2000;
/// Byte 8 of every sample says which phase sent it.
const WARMUP: u8 = 0;
const AFTER: u8 = 1;
const ROLE_ENV: &str = "NROS_OVERSIZE_TEST_ROLE";
const DIR_ENV: &str = "NROS_OVERSIZE_TEST_DIR";
/// Marker files: the receiver has taken a warm-up sample; the sender has
/// finished sending.
const READY: &str = "ready";
const SENT: &str = "sent";

/// Each test's IVC channel pair. A process registers a channel once, so a
/// harness that runs both tests in one process needs them distinct.
struct Channels {
    listen_id: u32,
    connect_id: u32,
    listen: &'static [(&'static str, &'static str)],
    connect: &'static [(&'static str, &'static str)],
}

fn config(properties: &'static [(&'static str, &'static str)]) -> TransportConfig<'static> {
    TransportConfig {
        locator: None,
        mode: SessionMode::Peer,
        properties,
        node_name: "",
        namespace: "",
        domain_id: 0,
    }
}

fn topic() -> TopicInfo<'static> {
    TopicInfo::new("test/oversize", "ByteSeq", "hash7298")
}

/// A CDR-shaped sample of `len` bytes whose byte 8 is `phase`.
fn sample(len: usize, phase: u8) -> Vec<u8> {
    let mut msg = vec![0u8; len];
    msg[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
    msg[8] = phase;
    msg
}

/// Bind `mine` and connect it to `theirs` once `theirs` exists.
fn socket_end(mine: &Path, theirs: &Path) -> UnixDatagram {
    let sock = UnixDatagram::bind(mine).expect("bind this end's socket");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !theirs.exists() {
        assert!(
            Instant::now() < deadline,
            "the other end never bound {}",
            theirs.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
    sock.connect(theirs)
        .expect("connect to the other end's socket");
    sock
}

/// What the sender does once the receiver has a warm-up sample.
#[derive(Clone, Copy)]
enum Scenario {
    /// One oversize sample, then good ones until the receiver finishes.
    OneOversize,
    /// Three oversize samples and nothing after them.
    AllOversize,
}

const ALL_OVERSIZE_COUNT: u32 = 3;

/// The receiving peer, run in the child process. Exits 0 when what it saw
/// matches the scenario, non-zero (after saying why) otherwise.
fn receiving_peer(scenario: Scenario, ch: &Channels, dir: &Path) -> ! {
    nvidia_ivc::unix_mock::register_fd(
        ch.listen_id,
        socket_end(&dir.join("listen"), &dir.join("connect")),
    );
    let mut session = match ZenohTransport::open(&config(ch.listen)) {
        Ok(s) => s,
        Err(e) => panic!("receiving peer did not open: {e:?}"),
    };
    let mut sub = session
        .create_subscription(&topic(), QoSProfile::BEST_EFFORT)
        .expect("subscriber on the receiving peer");
    let fail = |code: i32, why: String| -> ! {
        eprintln!("receiving peer: {why}");
        std::process::exit(code)
    };
    let mut buf = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ready = false;
    let mut sent_seen_at: Option<Instant> = None;
    while Instant::now() < deadline {
        let _ = session.drive_io(10);
        match sub.take_validated(&mut buf) {
            Ok(Some((len, status))) => {
                if len != GOOD {
                    fail(3, format!("a {len}-byte sample arrived; only {GOOD} fits"));
                }
                match buf[8] {
                    WARMUP => {
                        if status.gap != 0 {
                            fail(4, format!("a warm-up sample carried {status:?}"));
                        }
                        if !ready {
                            std::fs::write(dir.join(READY), b"").unwrap();
                            ready = true;
                        }
                    }
                    AFTER => {
                        let drops = nros_rmw_zenoh::defrag_drops_total();
                        if !matches!(scenario, Scenario::OneOversize) {
                            fail(5, "a sample arrived after the oversize ones".into());
                        }
                        if status.gap != 1 || drops != 1 {
                            fail(
                                6,
                                format!(
                                    "the first sample after one oversize sample carried \
                                     {status:?} with {drops} reassembly drop(s); want gap 1 \
                                     and 1 drop"
                                ),
                            );
                        }
                        std::process::exit(0);
                    }
                    other => fail(7, format!("unknown phase byte {other}")),
                }
            }
            Ok(None) => {}
            Err(e) => fail(8, format!("take_validated: {e:?}")),
        }
        if matches!(scenario, Scenario::AllOversize) && dir.join(SENT).exists() {
            // Give the last oversize sample's fragments time to land, then
            // judge: nothing arrived, and every one was counted.
            let at = *sent_seen_at.get_or_insert_with(Instant::now);
            if at.elapsed() > Duration::from_secs(2) {
                let drops = nros_rmw_zenoh::defrag_drops_total();
                if drops != ALL_OVERSIZE_COUNT {
                    fail(
                        9,
                        format!(
                            "{drops} reassembly drop(s) counted for {ALL_OVERSIZE_COUNT} \
                             oversize samples"
                        ),
                    );
                }
                std::process::exit(0);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    fail(10, format!("timed out (warm-up sample taken: {ready})"))
}

fn run(test_name: &str, scenario: Scenario, ch: &Channels) {
    if std::env::var(ROLE_ENV).as_deref() == Ok("receiver") {
        receiving_peer(
            scenario,
            ch,
            &PathBuf::from(std::env::var(DIR_ENV).unwrap()),
        );
    }
    let _turn = support::session_turn();

    let dir = std::env::temp_dir().join(format!(
        "nros-oversize-{}-{}",
        test_name.len(),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(ROLE_ENV, "receiver")
        .env(DIR_ENV, &dir)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn the receiving peer");

    nvidia_ivc::unix_mock::register_fd(
        ch.connect_id,
        socket_end(&dir.join("connect"), &dir.join("listen")),
    );
    let mut session = ZenohTransport::open(&config(ch.connect))
        .expect("the sending peer should open with no router");
    let publisher = session
        .create_publisher(&topic(), QoSProfile::BEST_EFFORT)
        .expect("publisher on the sending peer");

    let warmup = sample(GOOD, WARMUP);
    let after = sample(GOOD, AFTER);
    let oversize = sample(OVERSIZE, AFTER);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut sent_oversize = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            break None;
        }
        if !dir.join(READY).exists() {
            publisher
                .publish_raw(&warmup)
                .expect("publish a warm-up sample");
        } else if !sent_oversize {
            let n = match scenario {
                Scenario::OneOversize => 1,
                Scenario::AllOversize => ALL_OVERSIZE_COUNT,
            };
            for _ in 0..n {
                // The publisher sees nothing wrong: the loss is the receiver's.
                publisher
                    .publish_raw(&oversize)
                    .expect("publish an oversize sample");
                thread::sleep(Duration::from_millis(100));
            }
            sent_oversize = true;
            if matches!(scenario, Scenario::AllOversize) {
                std::fs::write(dir.join(SENT), b"").unwrap();
            }
        } else if matches!(scenario, Scenario::OneOversize) {
            publisher
                .publish_raw(&after)
                .expect("publish a sample after the oversize one");
        }
        let _ = session.drive_io(10);
        thread::sleep(Duration::from_millis(200));
    };
    let _ = std::fs::remove_dir_all(&dir);
    let status = status.expect("the receiving peer did not finish within 30 s");
    assert!(
        status.success(),
        "the receiving peer reported a mismatch ({status}); see its output above"
    );
    // The sender's own transport dropped nothing: the drops are the receiver's.
    assert_eq!(nros_rmw_zenoh::defrag_drops_total(), 0);
}

/// The dropped sample is a gap of one on the next sample, and one count.
#[test]
fn a_protected_subscriber_sees_an_oversize_sample_as_a_gap() {
    run(
        "a_protected_subscriber_sees_an_oversize_sample_as_a_gap",
        Scenario::OneOversize,
        &Channels {
            listen_id: 1,
            connect_id: 2,
            listen: &[("listen", "ivc/1")],
            connect: &[("connect", "ivc/2")],
        },
    );
}

/// With nothing after the oversize samples there is no gap to report: each
/// is counted, and the silence is the age monitor's case.
#[test]
fn when_every_sample_is_oversize_only_the_count_reports_it() {
    run(
        "when_every_sample_is_oversize_only_the_count_reports_it",
        Scenario::AllOversize,
        &Channels {
            listen_id: 3,
            connect_id: 4,
            listen: &[("listen", "ivc/3")],
            connect: &[("connect", "ivc/4")],
        },
    );
}
