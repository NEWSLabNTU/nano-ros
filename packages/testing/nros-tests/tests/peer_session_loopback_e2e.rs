//! GitHub #7614 — ONE image opens ONE zenoh session in peer mode, with no router
//! and no peer, and its own entities talk to each other: a publisher and a
//! subscriber exchange messages, and a service client completes a call to a
//! service server, all in that image.
//!
//! `linux_peer_loopback_entry` (`demo_bringup:peer_loopback.launch.xml`) boots
//! `talker`, `listener`, `add_server` and `add_client` on one executor. The
//! session is told to be a peer that listens on a multicast group on `lo` at a
//! port leased for this run, and to dial nothing: no `connect` endpoint, no
//! locator, no scouting. Nothing else is on that group, so every delivery the
//! image sees came back from its own session, through zenoh-pico's same-session
//! loopback (`Z_FEATURE_LOCAL_SUBSCRIBER` for the topic,
//! `Z_FEATURE_LOCAL_QUERYABLE` for the call).
//!
//! The native build compiles both flags on by default (`nros-zpico-build`:
//! the subscriber flag is a literal 1, the queryable flag follows
//! `nros_zephyr_build::rmw_local_queryable`, on unless
//! `NROS_RMW_LOCAL_QUERYABLE=0` is stated); this test asserts the deliveries
//! the flags exist for. Proving that it FAILS with either flag off needs a way
//! to build with one off; the native road offers it only for the queryable
//! flag, and no fixture row builds that variant — that half of #7614 waits on
//! a maintainer ruling. Measured by hand instead: with
//! `nros-zpico-build` writing `Z_FEATURE_LOCAL_SUBSCRIBER 0` this test fails on
//! `I heard:`, and with `Z_FEATURE_LOCAL_QUERYABLE 0` it fails on
//! `Result of add_two_ints:`.
//!
//! Run with: `cargo nextest run -p nros-tests --test peer_session_loopback_e2e`

use nros_tests::{
    fixtures::{ManagedProcess, RequireFixture, build_native_workspace_rust_peer_loopback_entry},
    output,
    port_lease::{Transport, lease_port},
};
use std::{process::Command, time::Duration};

/// The variables that could hand the image a router or a session file. A test
/// whose whole claim is "no router" removes them rather than trusting the
/// runner's environment.
const ROUTER_CARRIERS: &[&str] = &[
    "NROS_LOCATOR",
    "ZENOH_SESSION_CONFIG_URI",
    "ZENOH_CONFIG_OVERRIDE",
    "NROS_SESSION_MODE",
];

#[test]
fn lone_peer_session_delivers_pubsub_and_a_service_call_to_itself() {
    let entry = build_native_workspace_rust_peer_loopback_entry()
        .map(|p| p.to_path_buf())
        .require("lone peer session loopback entry");

    // A multicast port no other fixture is using, so no peer can share the
    // group. The lease is held until the test ends.
    let lease = lease_port(Transport::Udp)
        .unwrap_or_else(|e| nros_tests::unmet!("could not lease a UDP port: {e}"));
    let listen = format!("udp/224.0.0.224:{}#iface=lo", lease.port());
    let override_cfg = format!(
        "mode=\"peer\";connect/endpoints=[];listen/endpoints=[\"{listen}\"];\
         scouting/multicast/enabled=false"
    );
    assert!(
        !override_cfg.contains("tcp/"),
        "the session config must name no router endpoint: {override_cfg}"
    );

    let mut cmd = Command::new(entry);
    for var in ROUTER_CARRIERS {
        cmd.env_remove(var);
    }
    cmd.env("RUST_LOG", "info")
        .env("NROS_SESSION_MODE", "peer")
        .env("ZENOH_CONFIG_OVERRIDE", &override_cfg)
        .env(
            "ROS_DOMAIN_ID",
            nros_tests::unique_ros_domain_id().to_string(),
        )
        .env("NROS_ENTRY_SPIN_MS", "20000")
        .env("NROS_ENTRY_SPIN_STEP_MS", "10");
    let mut image =
        ManagedProcess::spawn_image(cmd, "peer-loopback").expect("spawn the peer loopback image");

    // The session must open as a peer. A build without the multicast
    // transport refuses peer mode BEFORE the session opens, so the refusal is
    // only in the failed wait's output; that is a broken fixture, not a skip.
    let mut seen = image
        .wait_for_output_pattern(output::SESSION_OPEN_MARKER, Duration::from_secs(20))
        .unwrap_or_else(|e| {
            image.kill();
            let e = e.to_string();
            if e.contains(output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER) {
                panic!(
                    "the fixture was built without the multicast transport, so it \
                     cannot open a peer session — the image's `[knobs.zenoh] \
                     multicast_transport` did not reach the build: {e}"
                );
            }
            panic!("the peer session never opened: {e}")
        });

    // Both deliveries, in whichever order the image prints them.
    for (marker, what) in [
        (
            output::SERVICE_RESULT_PREFIX,
            "add_client's call to add_server never completed on the lone peer \
             session (same-session query→queryable, Z_FEATURE_LOCAL_QUERYABLE)",
        ),
        (
            output::LISTENER_LOG_PREFIX,
            "the listener never received the talker's message on the lone peer \
             session (same-session put→subscriber, Z_FEATURE_LOCAL_SUBSCRIBER)",
        ),
    ] {
        if seen.contains(marker) {
            continue;
        }
        match image.wait_for_output_pattern(marker, Duration::from_secs(20)) {
            Ok(out) => seen.push_str(&out),
            Err(e) => {
                image.kill();
                panic!("{what}: {e}\nOutput so far:\n{seen}");
            }
        }
    }
    // No router and no peer, checked on the running process rather than
    // trusted from its configuration: it holds no TCP socket at all (zenoh's
    // client link to a router is TCP). The only transport it may hold is the
    // multicast group leased above.
    let pid = image.handle_mut().id();
    let tcp = tcp_sockets_of(pid);
    image.kill();
    assert!(
        tcp.is_empty(),
        "the lone peer image holds TCP sockets {tcp:?}, so something besides \
         its own session may have delivered. Output:\n{seen}"
    );

    // The tutorial request is 2 + 3; the server computes the sum.
    let expected = output::service_result_line(5);
    assert!(
        seen.contains(expected.as_str()),
        "expected the server-computed result line {expected:?}, got:\n{seen}"
    );
    drop(lease);
}

/// The TCP socket inodes process `pid` holds, from `/proc`: its fd links name
/// `socket:[inode]`, and `/proc/net/tcp{,6}` lists every TCP socket's inode.
/// An unreadable `/proc` is an unmet precondition, never an empty answer.
fn tcp_sockets_of(pid: u32) -> Vec<String> {
    let fd_dir = format!("/proc/{pid}/fd");
    let fds = std::fs::read_dir(&fd_dir)
        .unwrap_or_else(|e| nros_tests::unmet!("cannot read {fd_dir}: {e}"));
    let held: std::collections::HashSet<String> = fds
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter_map(|l| {
            let l = l.to_string_lossy().into_owned();
            Some(l.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned())
        })
        .collect();
    let mut found = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(table)
            .unwrap_or_else(|e| nros_tests::unmet!("cannot read {table}: {e}"));
        for line in text.lines().skip(1) {
            if let Some(inode) = line.split_whitespace().nth(9) {
                if held.contains(inode) {
                    found.push(format!("{table}: {}", line.trim()));
                }
            }
        }
    }
    found
}
