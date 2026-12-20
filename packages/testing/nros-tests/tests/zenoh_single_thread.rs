//! A single-threaded zenoh session reads its link on every drive, and keeps
//! it non-blocking across a reconnect (GitHub #6605, #6567).
//!
//! In zenoh-pico's CALLER mode (`NROS_ZENOH_MULTI_THREAD=0`) the executor
//! reads the link inside `spin_once` and parks on the link's descriptor. Two
//! defects lived there, and each test below pins one:
//!
//! - **The read cadence (#6605).** After an empty read zenoh-pico's link read
//!   future sleeps for a millisecond, so the drive that followed a park found
//!   only a sleeper and read nothing. The link was read every ~2 ms, which
//!   capped a 64-byte flood at about 2,000 msg/s at the default ring depth.
//!   [`single_thread_flood_clears_the_old_read_cadence_cap`] asserts a floor
//!   well above that cap.
//! - **The reconnect (#6567).** `zpico_link_fd` remembered "made non-blocking"
//!   by descriptor NUMBER, and a reconnect's new socket gets the same number
//!   back with `O_NONBLOCK` cleared. Every drive with nothing to read then
//!   waited out the socket's 100 ms receive timeout, so round trips sat near
//!   100 ms. [`single_thread_round_trips_recover_after_a_reconnect`] restarts
//!   the router under a running ping/pong pair, proves the echo side came back
//!   on a new socket, and asserts the round trips stayed near a millisecond.
//!
//! Measured on host 118 with the fixes, pinned to cores: the flood ran at about
//! 17,000 msg/s, and the round-trip median after the reconnect was about 1 ms.
//!
//! ## Prerequisites
//!
//! - the single-threaded `packages/testing/nros-bench/stress-zenoh` fixture row
//!   (`NROS_ZENOH_MULTI_THREAD = "0"`)
//! - `rmw_zenohd` (ROS 2's zenoh router)
//!
//! Run with: `cargo nextest run -p nros-tests --test zenoh_single_thread`

use nros_tests::{
    fixtures::{
        ManagedProcess, ZenohRouter, require_zenohd, zenoh_stress_test_single_thread_binary,
        zenohd_unique,
    },
    output::{
        STRESS_ZENOH_PING_DONE, STRESS_ZENOH_PONG_READY, STRESS_ZENOH_SINK_DONE,
        STRESS_ZENOH_SINK_READY, STRESS_ZENOH_SOURCE_DONE,
    },
};
use rstest::rstest;
use std::{collections::BTreeSet, path::PathBuf, process::Command, time::Duration};

/// The 64-byte flood's floor, in msg/s. The cap the read-cadence defect
/// imposed was about 2,000 msg/s; the fixed build measured about 17,000 on
/// pinned cores. Three times the old cap leaves room for an unpinned, loaded
/// host while still failing the defect by a wide margin.
const FLOOD_FLOOR_MSGS_PER_S: u64 = 6_000;
/// Messages the flood sends.
const FLOOD_COUNT: u64 = 50_000;

/// When the router is restarted, after ping starts: early enough that most
/// round trips are measured on the reconnected link.
const RESTART_AFTER: Duration = Duration::from_secs(5);
/// Round trips the ping side measures, one per [`PING_PERIOD_MS`].
const PING_SAMPLES: u64 = 300;
const PING_PERIOD_MS: u64 = 100;
/// The round-trip median's ceiling after the reconnect, in µs. The defect held
/// every round trip near 100,000 µs; the fixed build measured about 1,000.
const RTT_MEDIAN_CEILING_US: u64 = 20_000;

#[rstest]
fn single_thread_flood_clears_the_old_read_cadence_cap(
    zenohd_unique: ZenohRouter,
    zenoh_stress_test_single_thread_binary: PathBuf,
) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let bin = &zenoh_stress_test_single_thread_binary;

    let mut sink_cmd = Command::new(bin);
    sink_cmd
        .env("NROS_LOCATOR", &locator)
        .env("MODE", "sink")
        .env("PAYLOAD_SIZE", "64")
        .env("IDLE_SECS", "2")
        .env("DURATION_SECS", "90");
    let mut sink =
        ManagedProcess::spawn_image(sink_cmd, "single-thread-sink").expect("start the sink");
    sink.wait_for_output_pattern(STRESS_ZENOH_SINK_READY, Duration::from_secs(20))
        .expect("the sink announces its subscription");

    let mut source_cmd = Command::new(bin);
    source_cmd
        .env("NROS_LOCATOR", &locator)
        .env("MODE", "source")
        .env("PAYLOAD_SIZE", "64")
        .env("COUNT", FLOOD_COUNT.to_string());
    let mut source =
        ManagedProcess::spawn_image(source_cmd, "single-thread-source").expect("start the source");
    let source_out = source.collect_until(STRESS_ZENOH_SOURCE_DONE, Duration::from_secs(90));
    let sink_out = sink.collect_until(STRESS_ZENOH_SINK_DONE, Duration::from_secs(30));
    source.kill();
    sink.kill();

    let sent = summary(&source_out, STRESS_ZENOH_SOURCE_DONE, "sent=");
    let received = summary(&sink_out, STRESS_ZENOH_SINK_DONE, "received=");
    let rate = summary(&sink_out, STRESS_ZENOH_SINK_DONE, "msgs_per_s=");
    let invalid = summary(&sink_out, STRESS_ZENOH_SINK_DONE, "invalid=");
    let ring_drops = summary(&sink_out, STRESS_ZENOH_SINK_DONE, "ring_drops=");
    assert_eq!(
        sent, FLOOD_COUNT,
        "the source sent {sent} of {FLOOD_COUNT}:\n{source_out}"
    );
    assert!(
        rate >= FLOOD_FLOOR_MSGS_PER_S,
        "a single-threaded 64-byte flood ran at {rate} msg/s, under the {FLOOD_FLOOR_MSGS_PER_S} \
         floor: the link is being read on the sleeping read future's cadence again \
         (about 2,000 msg/s; GitHub #6605).\n{sink_out}"
    );
    assert_eq!(invalid, 0, "the sink read corrupt payloads:\n{sink_out}");
    // Where the messages the sink did not receive went. The link and the
    // publisher are RELIABLE, so a message is either received or evicted by
    // the sink's receive ring, which is KEEP_LAST by design: when the sink is
    // descheduled for longer than a burst takes to fill the ring, the oldest
    // samples are replaced. How many that is depends on the host's load, not
    // on this build (175's gate, load about 15: 91.3 % and 91.9 % received,
    // every miss an eviction). So the bound is the accounting, not a delivery
    // percentage: every message sent is received or counted as evicted, and
    // nothing is lost anywhere else. The defect itself is caught by the rate
    // floor above.
    assert_eq!(
        received + ring_drops,
        sent,
        "the sink received {received} and its ring evicted {ring_drops}, which does not \
         account for the {sent} sent: messages were lost outside the KEEP_LAST ring.\n{sink_out}"
    );
    eprintln!(
        "single-thread flood: {received}/{sent} received ({ring_drops} evicted by the ring) at \
         {rate} msg/s"
    );
}

#[rstest]
fn single_thread_round_trips_recover_after_a_reconnect(
    zenohd_unique: ZenohRouter,
    zenoh_stress_test_single_thread_binary: PathBuf,
) {
    require_zenohd();
    let mut router = Some(zenohd_unique);
    let (locator, port) = {
        let r = router.as_ref().expect("the router");
        (r.locator(), r.port())
    };
    let bin = &zenoh_stress_test_single_thread_binary;

    let mut pong_cmd = Command::new(bin);
    pong_cmd
        .env("NROS_LOCATOR", &locator)
        .env("MODE", "pong")
        .env("SPIN_MS", "10")
        .env("DURATION_SECS", "120");
    let mut pong = ManagedProcess::spawn_image(pong_cmd, "single-thread-pong").expect("start pong");
    pong.wait_for_output_pattern(STRESS_ZENOH_PONG_READY, Duration::from_secs(20))
        .expect("pong announces its subscription");
    let pong_pid = pong.handle_mut().id();
    let sockets_before = socket_inodes(pong_pid);
    assert!(
        !sockets_before.is_empty(),
        "pong (pid {pong_pid}) holds no socket after it said it was ready"
    );

    let mut ping_cmd = Command::new(bin);
    ping_cmd
        .env("NROS_LOCATOR", &locator)
        .env("MODE", "ping")
        .env("SPIN_MS", "10")
        .env("WARMUP", "0")
        .env("SAMPLES", PING_SAMPLES.to_string())
        .env("PERIOD_MS", PING_PERIOD_MS.to_string())
        .env("REPLY_TIMEOUT_MS", "1000");
    let mut ping = ManagedProcess::spawn_image(ping_cmd, "single-thread-ping").expect("start ping");

    // Restart the router on the same port: both sessions see their link end
    // and reconnect on a new socket, which the kernel gives the old number.
    std::thread::sleep(RESTART_AFTER);
    drop(router.take());
    let _restarted = nros_tests::fixtures::or_unmet(ZenohRouter::start(port));

    let ping_out = ping.collect_until(STRESS_ZENOH_PING_DONE, Duration::from_secs(120));
    let sockets_after = socket_inodes(pong_pid);
    ping.kill();
    pong.kill();

    // The premise: the session came back on a NEW socket. Without it the round
    // trips below prove nothing, since the defect needs a reconnect.
    assert!(
        sockets_before.difference(&sockets_after).next().is_some()
            && sockets_after.difference(&sockets_before).next().is_some(),
        "pong never reconnected: its sockets were {sockets_before:?} before the router \
         restart and {sockets_after:?} after it, so the round trips say nothing about a \
         reconnected link.\n{ping_out}"
    );
    // GitHub #7201 -- the router's outage loses the pings sent during it: a
    // put on a session with no link fails, or its echo never comes. That is
    // the cost of the outage, not the defect, so it is bounded by the outage
    // ping measured (its longest gap between two echoed pings), plus one
    // sample each side of it. And ping must be answered again at the end: a
    // reconnect that never comes back leaves `last_reply` short of the last
    // sample.
    let lost = summary(&ping_out, STRESS_ZENOH_PING_DONE, "lost=");
    let gap_ms = summary(&ping_out, STRESS_ZENOH_PING_DONE, "max_gap_ms=");
    assert!(
        lost <= gap_ms / PING_PERIOD_MS + 2,
        "ping lost {lost} samples, more than its longest outage ({gap_ms} ms at \
         {PING_PERIOD_MS} ms a sample) explains.\n{ping_out}"
    );
    let last = summary(&ping_out, STRESS_ZENOH_PING_DONE, "last_reply=");
    assert!(
        last + 2 >= PING_SAMPLES,
        "the last echoed ping was sample {last} of {PING_SAMPLES}: the session did not \
         stay reconnected.\n{ping_out}"
    );
    let median = summary(&ping_out, STRESS_ZENOH_PING_DONE, "median=");
    assert!(
        median <= RTT_MEDIAN_CEILING_US,
        "after a reconnect the single-threaded round-trip median is {median} us, over the \
         {RTT_MEDIAN_CEILING_US} us ceiling: the reconnected link is blocking again, so every \
         empty drive waits out the 100 ms receive timeout (GitHub #6567).\n{ping_out}"
    );
    // The lower side: ping's drives really park. A drive that returned at once
    // instead of waiting on the descriptor would spin, and ping's CPU time
    // would approach its wall time.
    let cpu = summary(&ping_out, STRESS_ZENOH_PING_DONE, "cpu_ms=");
    let wall = summary(&ping_out, STRESS_ZENOH_PING_DONE, "wall_ms=");
    assert!(
        wall >= PING_SAMPLES * PING_PERIOD_MS,
        "ping finished {PING_SAMPLES} samples at {PING_PERIOD_MS} ms in {wall} ms, faster \
         than its own pacing allows.\n{ping_out}"
    );
    assert!(
        cpu * 4 <= wall,
        "ping used {cpu} ms of CPU over {wall} ms: its drives are spinning rather than \
         parking on the link.\n{ping_out}"
    );
    eprintln!(
        "single-thread reconnect: median {median} us, ping cpu {cpu} of {wall} ms, \
         {lost} lost over a {gap_ms} ms outage"
    );
}

/// The number after `key` on the `marker` line of `out`.
fn summary(out: &str, marker: &str, key: &str) -> u64 {
    let line = out
        .lines()
        .find(|l| l.contains(marker))
        .unwrap_or_else(|| panic!("no `{marker}` line in the output:\n{out}"));
    let rest = line
        .split_once(key)
        .unwrap_or_else(|| panic!("no `{key}` on the line: {line}"))
        .1;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("`{key}` carries no number: {line}"))
}

/// The socket inodes held by process `root` and every descendant of it
/// (`/proc/<pid>/fd` -> `socket:[N]`). A spawned image runs under its runner
/// (`nros run`), so the image's own sockets are a descendant's.
fn socket_inodes(root: u32) -> BTreeSet<String> {
    // pid -> ppid, from field 2 after the `)` that ends the command name.
    let parents: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let ppid: u32 = stat
                .rsplit_once(')')?
                .1
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()?;
            Some((pid, ppid))
        })
        .collect();
    let mut tree = BTreeSet::from([root]);
    loop {
        let before = tree.len();
        for &(pid, ppid) in &parents {
            if tree.contains(&ppid) {
                tree.insert(pid);
            }
        }
        if tree.len() == before {
            break;
        }
    }
    tree.into_iter()
        .flat_map(|pid| {
            std::fs::read_dir(format!("/proc/{pid}/fd"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| std::fs::read_link(e.path()).ok())
                .filter_map(|t| {
                    let t = t.to_string_lossy().into_owned();
                    t.strip_prefix("socket:[")
                        .and_then(|s| s.strip_suffix(']'))
                        .map(str::to_string)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

// GitHub #7203.
/// One reconnect attempt's budget in a single-threaded zenoh-pico build
/// (`Z_REOPEN_ATTEMPT_BUDGET_MS`, the socket receive timeout), in µs.
const REOPEN_ATTEMPT_BUDGET_US: u64 = 100_000;
/// The longest `spin_once(10 ms)` may take while the router is unreachable:
/// one reconnect attempt, with room for the connect and the teardown around
/// its handshake (measured on 118: about 145 ms against a peer that never
/// answers). Before the fix one spin held the whole connect budget, 10 s.
const OUTAGE_SPIN_CEILING_US: u64 = 2 * REOPEN_ATTEMPT_BUDGET_US;

// GitHub #7203.
/// A single-threaded (CALLER-mode) spin keeps its period while the router is
/// down: the session's reconnect makes one bounded attempt per wake, re-armed
/// every second, instead of holding `spin_once` for its whole connect budget.
/// Every other callback, timer and deadline of the image runs on that spin.
///
/// The probe spins `spin_once(10 ms)` and reports, every 500 ms, its longest
/// spin and how many took over four periods. Two seconds in the router is
/// killed; for 1.5 s its port refuses, then a listener takes it that accepts
/// every connect and answers nothing (a router coming back, the case in which
/// an attempt waits for its handshake). Both bounds hold over the outage: no
/// spin over [`OUTAGE_SPIN_CEILING_US`], and at most one long spin a second.
#[rstest]
fn single_thread_spin_keeps_its_period_while_the_router_is_down(
    zenohd_unique: ZenohRouter,
    zenoh_stress_test_single_thread_binary: PathBuf,
) {
    require_zenohd();
    let mut router = Some(zenohd_unique);
    let (locator, port) = {
        let r = router.as_ref().expect("the router");
        (r.locator(), r.port())
    };
    let mut cmd = Command::new(&zenoh_stress_test_single_thread_binary);
    cmd.env("NROS_LOCATOR", &locator)
        .env("MODE", "spin-probe")
        .env("SPIN_MS", "10")
        .env("DURATION_SECS", "9");
    let mut probe = ManagedProcess::spawn_image(cmd, "single-thread-spin-probe").expect("start");
    probe
        .wait_for_output_pattern(
            nros_tests::output::STRESS_ZENOH_SPIN_PROBE_READY,
            Duration::from_secs(20),
        )
        .expect("the probe opens its session");
    std::thread::sleep(Duration::from_secs(2));
    drop(router.take());
    std::thread::sleep(Duration::from_millis(1500));
    let silent = std::net::TcpListener::bind(("127.0.0.1", port))
        .unwrap_or_else(|e| nros_tests::unmet!("bind a silent listener on {port}: {e}"));
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for c in silent.incoming().flatten() {
            held.push(c);
        }
    });
    let out = probe.collect_until(
        nros_tests::output::STRESS_ZENOH_SPIN_PROBE_DONE,
        Duration::from_secs(30),
    );
    // (t_ms, max_us, long) per window.
    let windows: Vec<(u64, u64, u64)> = out
        .lines()
        .filter_map(|l| {
            let rest = l.split("SPIN_PROBE: t_ms=").nth(1)?;
            let mut w = rest.split_whitespace();
            let t = w.next()?.parse().ok()?;
            let m = w.next()?.strip_prefix("max_us=")?.parse().ok()?;
            let n = w.next()?.strip_prefix("long=")?.parse().ok()?;
            Some((t, m, n))
        })
        .collect();
    eprintln!("spin-probe windows (t_ms, max_us, long): {windows:?}");
    let first_t = windows.first().map_or(0, |w| w.0);
    let outage: Vec<&(u64, u64, u64)> = windows
        .iter()
        .filter(|(t, _, _)| *t >= first_t + 2_000)
        .collect();
    // The premise: the silent phase was reached and an attempt waited in it.
    // Without one, the bounds below say nothing about a handshake.
    assert!(
        outage.len() >= 10 && outage.iter().any(|(_, m, _)| *m > 40_000),
        "no spin in the outage waited on a handshake, so the silent listener was never \
         reached:\n{out}"
    );
    let worst = outage.iter().map(|w| w.1).max().unwrap_or(0);
    assert!(
        worst <= OUTAGE_SPIN_CEILING_US,
        "with the router down a spin_once(10 ms) took up to {worst} us, over the \
         {OUTAGE_SPIN_CEILING_US} us ceiling of one reconnect attempt: the reconnect holds \
         the spin.\n{out}"
    );
    for pair in outage.windows(2) {
        assert!(
            pair[0].2 + pair[1].2 <= 1,
            "more than one long spin within a second ({pair:?}): the reconnect retries \
             inside the spin instead of once a wake.\n{out}"
        );
    }
}
