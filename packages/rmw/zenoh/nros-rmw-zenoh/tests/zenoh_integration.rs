//! Integration tests for zenoh transport
//!
//! Run with:
//! cargo test --features platform-posix -p nros-rmw-zenoh

#![cfg(feature = "platform-posix")]

use nros_rmw::{
    Publisher, QoSProfile, ServiceInfo, Session, SessionMode, Subscription, TopicInfo, Transport,
    TransportConfig,
};
use nros_rmw_zenoh::{
    DEFAULT_LOCATOR, ZenohServiceServer, ZenohTransport, effective_client_locator,
    keyexpr::{ServiceKeyExpr, TopicKeyExpr},
    normalize_locator,
};
use nros_tests::fixtures::{ZenohRouter, or_unmet};
use std::{thread, time::Duration};

/// Start a private zenohd on an EPHEMERAL port for one test (issue 0328).
///
/// These tests used to hardcode `tcp/127.0.0.1:7447` and carry
/// `#[ignore = "requires zenohd router on tcp/127.0.0.1:7447"]`, so they never
/// ran in any lane. The precondition is self-provisioning:
/// `ZenohRouter::start_unique()` picks a free port, reaps an orphaned router
/// from a previous run, and shuts down on `Drop`.
///
/// An ephemeral port is also the CORRECT choice here rather than a slot from
/// `nros_tests::alloc` — that allocator is for baked-isolation cells, whose
/// images compile a locator in. Its own docs say native host tests should take
/// runtime-ephemeral ports instead, which are parallel-safe by construction.
///
/// FAILS as an unmet precondition (`nros_tests::unmet!`, issue 1758) when
/// zenohd is absent, and FAILS when a router that is present will not start. It owns
/// that verdict rather than handing the caller an `Option`: it used to return
/// `None` after an `eprintln!`, and all five callers spelled the `None` arm
/// `else { return }` — which is a PASS, so each of them reported green having
/// run nothing on every host without zenohd.
fn router() -> ZenohRouter {
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    or_unmet(ZenohRouter::start_unique())
}

/// Test that we can open and close a session in peer mode
/// (doesn't require a router).
/// Multicast scouting is disabled to avoid contention under parallel test load.
/// Issue 0682 — what a PEER-mode `open()` must do, given how the shim was built.
///
/// These tests used to accept either outcome ("connection failure is acceptable
/// in CI/test environments"), which made them unable to fail: peer mode has
/// never worked in a nano-ros build and they reported green throughout. The
/// answer is a compile-time fact, so there is ONE place that states it.
fn assert_peer_open_matches_build(
    result: Result<<ZenohTransport as nros_rmw::Transport>::Session, nros_rmw::TransportError>,
) {
    if nros_rmw_zenoh::zpico::ZPICO_PEER_MODE_SUPPORTED {
        let mut session = result
            .expect("the shim is compiled WITH multicast transport, so a peer session must open");
        assert!(session.is_open(), "Session should be open");
        assert!(session.close().is_ok(), "Failed to close session");
    } else {
        assert!(
            matches!(result, Err(nros_rmw::TransportError::Unsupported)),
            "peer mode is compiled out, so open() must be REFUSED with Unsupported \
             rather than attempted and failed as a transport error — got {:?}",
            result.map(|_| "Ok(session)")
        );
    }
}

#[test]
fn test_session_open_close_peer() {
    let config = TransportConfig {
        locator: None,
        mode: SessionMode::Peer,
        properties: &[("multicast_scouting", "false")],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let result = ZenohTransport::open(&config);
    assert_peer_open_matches_build(result);
}

/// Test topic info generation
#[test]
fn test_topic_info_key_generation() {
    let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::Int32_", "abc123def456");

    let key: heapless::String<256> = topic.to_key();

    assert!(key.contains("chatter"), "Key should contain topic name");
    assert!(
        key.contains("std_msgs::msg::dds_::Int32_"),
        "Key should contain type name"
    );
    // For Humble, data keyexprs use TypeHashNotSupported (liveliness uses RIHS01_ prefix)
    assert!(
        key.contains("TypeHashNotSupported"),
        "Key should use TypeHashNotSupported for Humble"
    );
}

/// Test CDR message format for Int32
#[test]
fn test_cdr_int32_format() {
    // CDR little-endian format for Int32 with value 42
    let cdr_msg: [u8; 8] = [
        0x00, 0x01, 0x00, 0x00, // CDR encapsulation header (LE)
        0x2A, 0x00, 0x00, 0x00, // Int32: 42 (little-endian)
    ];

    assert_eq!(cdr_msg[0], 0x00, "First byte should be 0x00");
    assert_eq!(cdr_msg[1], 0x01, "Second byte should be 0x01 (LE)");

    let value = i32::from_le_bytes([cdr_msg[4], cdr_msg[5], cdr_msg[6], cdr_msg[7]]);
    assert_eq!(value, 42, "Decoded value should be 42");
}

/// Test full pub/sub cycle (requires working zenoh network)
/// This test requires a zenoh router running: ZENOH_CONFIG_OVERRIDE='listen/endpoints=["tcp/127.0.0.1:7447"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd
#[test]
fn test_pubsub_loopback() {
    let _router = router();
    let router_locator = _router.locator();
    // Connect to router as client
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let mut session = match ZenohTransport::open(&config) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Could not open session: {:?}", e);
            // The inner quotes are part of the zenoh config value and must be
            // ESCAPED — unescaped they close the Rust literal, which is how this
            // line arrived as a syntax error (#0654's rewrite).
            eprintln!(
                "Start a router with: ZENOH_CONFIG_OVERRIDE='listen/endpoints=[\"{}\"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd",
                router_locator
            );
            panic!("Failed to connect to zenoh router");
        }
    };

    // Create topic with simple key for testing
    let topic = TopicInfo::new("test/loopback", "Int32", "hash123");

    // Create subscriber first
    let mut subscriber = session
        .create_subscription(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create subscriber");

    // Wait for subscriber to be established
    thread::sleep(Duration::from_secs(1));

    // Create publisher
    let publisher = session
        .create_publisher(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create publisher");

    // Publish a CDR-encoded Int32 message
    let test_value: i32 = 12345;
    let cdr_msg: [u8; 8] = [
        0x00,
        0x01,
        0x00,
        0x00, // CDR header (LE)
        (test_value & 0xFF) as u8,
        ((test_value >> 8) & 0xFF) as u8,
        ((test_value >> 16) & 0xFF) as u8,
        ((test_value >> 24) & 0xFF) as u8,
    ];

    publisher
        .publish_raw(&cdr_msg)
        .expect("Failed to publish message");

    // Wait for message to arrive
    thread::sleep(Duration::from_secs(2));

    // Try to receive
    let mut recv_buf = [0u8; 64];
    match subscriber.take_serialized(&mut recv_buf) {
        Ok(Some(len)) => {
            assert_eq!(len, 8, "Message length should be 8 bytes");

            // Verify CDR header
            assert_eq!(recv_buf[0], 0x00);
            assert_eq!(recv_buf[1], 0x01);

            // Verify value
            let received_value =
                i32::from_le_bytes([recv_buf[4], recv_buf[5], recv_buf[6], recv_buf[7]]);
            assert_eq!(
                received_value, test_value,
                "Received value should match sent value"
            );

            println!("Successfully received message: {}", received_value);
        }
        Ok(None) => {
            panic!("No message received");
        }
        Err(e) => {
            panic!("Error receiving message: {:?}", e);
        }
    }

    session.close().expect("Failed to close session");
}

/// Issue 2135 — a taken sample reports when it was RECEIVED: the ring
/// producer's stamp on the platform wall clock (`rmw_zenoh_cpp` stamps
/// `system_clock::now()` in its sample callback), not the take's own time.
///
/// The take runs well after the arrival, so a stamp taken at take time lands
/// after `arrived_by_ns` and fails the upper bound.
#[test]
fn a_taken_sample_reports_when_it_was_received() {
    unsafe extern "C" {
        fn nros_platform_time_now_ns() -> u64;
    }
    let now = || unsafe { nros_platform_time_now_ns() } as i64;

    let router = router();
    let locator = router.locator();
    let config = TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session = ZenohTransport::open(&config)
        .unwrap_or_else(|e| panic!("could not open a client session on {locator}: {e:?}"));
    let topic = TopicInfo::new("test/received_timestamp", "Int32", "hash123");
    let mut subscriber = session
        .create_subscription(&topic, QoSProfile::default())
        .expect("create_subscription");
    let publisher = session
        .create_publisher(&topic, QoSProfile::default())
        .expect("create_publisher");
    thread::sleep(Duration::from_millis(500));

    let sent_ns = now();
    publisher
        .publish_raw(&[0x00, 0x01, 0x00, 0x00, 7, 0, 0, 0])
        .expect("publish_raw");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !subscriber.has_data() {
        let _ = session.spin_once(10);
        assert!(
            std::time::Instant::now() < deadline,
            "the sample never arrived"
        );
    }
    let arrived_by_ns = now();
    thread::sleep(Duration::from_millis(200));

    let mut buf = [0u8; 64];
    let (_, info) = subscriber
        .take_serialized_with_info(&mut buf)
        .expect("take_serialized_with_info")
        .expect("the sample is takeable");
    let info = info.expect("a sample from a nano-ros publisher carries its attachment");
    let received_ns = info.received_timestamp().to_nanos();
    let source_ns = info.source_timestamp().to_nanos();
    assert!(
        sent_ns <= received_ns && received_ns <= arrived_by_ns,
        "received timestamp {received_ns} ns is outside [publish {sent_ns}, arrival seen \
         {arrived_by_ns}] — the take (200 ms later) is not the receive"
    );
    assert!(
        received_ns >= source_ns,
        "received {received_ns} before the publisher's source stamp {source_ns}"
    );
    session.close().expect("close");
}

/// phase-328 (issue 0348) — two independent zpico sessions in ONE process
/// deliver across each other through the router.
///
/// This replaces ~~`second_session_open_in_one_process_is_refused`~~ (issue 0347's
/// honest stop-gap). 0347 made a second `ZenohTransport::open` FAIL rather than
/// memset the first session's registration tables out from under it; 0348 adds
/// the actual capability. `zpico.c`'s `g_session` and every per-session `g_*`
/// table now live inside a pooled `zpico_session_t` (`ZPICO_MAX_SESSIONS`,
/// default 1), and every `zpico_*` entry point takes a handle — so a second
/// open takes its own pool slot instead of clobbering the first.
///
/// Proof of independence: session A holds the SUBSCRIBER, session B (opened
/// second) holds the PUBLISHER, on the SAME topic + domain through the router.
/// Under the old global-state shim the second open would have wiped A's
/// subscriber registration and delivery would fail; with per-session state it
/// succeeds, exactly as two separate processes do (verified 11/11 with the
/// stock talker/listener).
///
/// Requires the shim built with `ZPICO_MAX_SESSIONS >= 2`, which is a BUILD
/// input: `just test-zpico-multisession` builds it that way, every other lane
/// builds the shipped default of 1. Issue 1704 — so the requirement is a
/// compile-time `ignore`, not a runtime `skip!`. A `skip!` panic is a FAILURE
/// in nextest's own summary, and in a single-session build the test could do
/// nothing but skip, so `just ci gate` and the merge-queue `test-unit` printed
/// `1 failed` on EVERY run — a lane whose one red is permanent cannot show a
/// second one. Ignored, it is a native skip there; in the multi-session lane
/// it is selected and must pass, and a pool that silently stayed at 1 selects
/// no test, which nextest refuses (`no tests to run`).
#[test]
#[cfg_attr(
    not(zpico_multi_session),
    ignore = "needs a shim built with NROS_ZENOH_MAX_SESSIONS>=2 — `just test-zpico-multisession` (issue 1704)"
)]
fn two_sessions_deliver_cross_session_through_router() {
    let _router = router();
    let router_locator = _router.locator();
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    // Session A — opened first, owns the subscriber.
    let mut session_a = ZenohTransport::open(&config).expect("first session should open");

    // Session B — opened SECOND. The test is un-ignored only in a build whose
    // pool holds two sessions (`zpico_multi_session`), so a refusal here is the
    // defect this test exists to catch, not a precondition (issue 1704).
    let mut session_b = ZenohTransport::open(&config).unwrap_or_else(|e| {
        panic!(
            "second session refused ({e:?}) in a build compiled with \
             NROS_ZENOH_MAX_SESSIONS={} — the pool should hold two",
            nros_rmw_zenoh::zpico::ZPICO_MAX_SESSIONS
        )
    });

    let topic = TopicInfo::new("test/cross_session", "Int32", "hash348");

    // Subscriber on session A, established BEFORE session B publishes.
    let mut subscriber = session_a
        .create_subscription(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create subscriber on session A");
    thread::sleep(Duration::from_secs(2));

    // Publisher on session B.
    let publisher = session_b
        .create_publisher(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create publisher on session B");

    let test_value: i32 = 348;
    let cdr_msg: [u8; 8] = [
        0x00,
        0x01,
        0x00,
        0x00, // CDR header (LE)
        (test_value & 0xFF) as u8,
        ((test_value >> 8) & 0xFF) as u8,
        ((test_value >> 16) & 0xFF) as u8,
        ((test_value >> 24) & 0xFF) as u8,
    ];

    // Cross-session delivery goes through the router (not the same-session
    // local-loopback path), so allow discovery/matching to settle: republish
    // and poll for up to ~10 s.
    let mut recv_buf = [0u8; 64];
    let mut received: Option<i32> = None;
    for attempt in 0..20 {
        publisher
            .publish_raw(&cdr_msg)
            .expect("Failed to publish from session B");
        thread::sleep(Duration::from_millis(500));
        match subscriber.take_serialized(&mut recv_buf) {
            Ok(Some(len)) => {
                assert_eq!(len, 8, "cross-session message length should be 8 bytes");
                received = Some(i32::from_le_bytes([
                    recv_buf[4],
                    recv_buf[5],
                    recv_buf[6],
                    recv_buf[7],
                ]));
                eprintln!("[cross-session] delivered on attempt {attempt}");
                break;
            }
            Ok(None) => continue,
            Err(e) => panic!("Error receiving on session A: {:?}", e),
        }
    }

    match received {
        Some(v) => assert_eq!(
            v, test_value,
            "session A must receive what session B published — the two \
             sessions are independent (issue 0348)"
        ),
        None => panic!(
            "session A received nothing after 20 attempts — a second open wiped \
             its subscriber, or two in-process sessions do not route through the \
             router (the pre-0348 global-state failure)"
        ),
    }

    session_a.close().expect("Failed to close session A");
    session_b.close().expect("Failed to close session B");
}

/// Issue 1929 — with two sessions in one process, an arrival wakes the
/// executor of the session it arrived on, and no other.
///
/// The runtime wake each executor installs (`Session::set_wake_callback`) was
/// mirrored into ONE process-global slot, which the read-task arrival hook
/// fires. So the session that installed LAST received every wake: A's
/// executor was never woken by its own data, slept out each `spin_once` bound
/// and took one sample per spin (measured in phase-436's probe: 5 of 4999
/// samples in 5 s at 1 kHz). Here A installs first and B second, which is the
/// order that starved A.
///
/// Same build requirement as the test above (issue 1704).
#[test]
#[cfg_attr(
    not(zpico_multi_session),
    ignore = "needs a shim built with NROS_ZENOH_MAX_SESSIONS>=2 — `just test-zpico-multisession` (issue 1704)"
)]
fn two_sessions_arrival_wakes_only_its_own_session() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WAKES_A: AtomicUsize = AtomicUsize::new(0);
    static WAKES_B: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn wake_a(_ctx: *mut core::ffi::c_void) {
        WAKES_A.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn wake_b(_ctx: *mut core::ffi::c_void) {
        WAKES_B.fetch_add(1, Ordering::SeqCst);
    }

    let _router = router();
    let router_locator = _router.locator();
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session_a = ZenohTransport::open(&config).expect("first session should open");
    let mut session_b = ZenohTransport::open(&config).unwrap_or_else(|e| {
        panic!(
            "second session refused ({e:?}) in a build compiled with \
             NROS_ZENOH_MAX_SESSIONS={} — the pool should hold two",
            nros_rmw_zenoh::zpico::ZPICO_MAX_SESSIONS
        )
    });
    // SAFETY: the callbacks take no context; both are cleared before the
    // sessions close.
    unsafe {
        session_a.set_wake_callback(Some(wake_a), core::ptr::null_mut());
        session_b.set_wake_callback(Some(wake_b), core::ptr::null_mut());
    }

    let topic = TopicInfo::new("test/wake_per_session", "Int32", "hash1929");
    let mut subscriber = session_a
        .create_subscription(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create subscriber on session A");
    thread::sleep(Duration::from_secs(2));
    let publisher = session_b
        .create_publisher(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create publisher on session B");

    let cdr_msg: [u8; 8] = [0x00, 0x01, 0x00, 0x00, 0x29, 0x19, 0x00, 0x00];
    let mut recv_buf = [0u8; 64];
    let mut delivered = false;
    for _ in 0..20 {
        publisher
            .publish_raw(&cdr_msg)
            .expect("Failed to publish from session B");
        thread::sleep(Duration::from_millis(500));
        if let Ok(Some(_)) = subscriber.take_serialized(&mut recv_buf) {
            delivered = true;
            break;
        }
    }
    let (a, b) = (
        WAKES_A.load(Ordering::SeqCst),
        WAKES_B.load(Ordering::SeqCst),
    );
    unsafe {
        session_a.set_wake_callback(None, core::ptr::null_mut());
        session_b.set_wake_callback(None, core::ptr::null_mut());
    }
    assert!(
        delivered,
        "session A received nothing from session B — see the test above"
    );
    assert!(
        a > 0,
        "an arrival on session A woke A's executor {a} times (B's: {b}) — the \
         arrival's wake went to the session that installed its callback last"
    );
    assert_eq!(
        b, 0,
        "session B has no subscription, yet its executor was woken {b} times by \
         session A's arrivals"
    );

    session_a.close().expect("Failed to close session A");
    session_b.close().expect("Failed to close session B");
}

/// Test multiple publishers on same session
#[test]
fn test_multiple_publishers() {
    let _router = router();
    let router_locator = _router.locator();
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let mut session = match ZenohTransport::open(&config) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Could not open session: {:?}", e);
            panic!("Failed to connect to zenoh router");
        }
    };

    let topic1 = TopicInfo::new("test/pub1", "Int32", "hash1");
    let topic2 = TopicInfo::new("test/pub2", "Int32", "hash2");

    let _pub1 = session
        .create_publisher(&topic1, QoSProfile::BEST_EFFORT)
        .expect("Failed to create publisher 1");

    let _pub2 = session
        .create_publisher(&topic2, QoSProfile::BEST_EFFORT)
        .expect("Failed to create publisher 2");

    session.close().expect("Failed to close session");
}

/// Test multiple subscribers on same session
#[test]
fn test_multiple_subscribers() {
    let _router = router();
    let router_locator = _router.locator();
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let mut session = match ZenohTransport::open(&config) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Could not open session: {:?}", e);
            panic!("Failed to connect to zenoh router");
        }
    };

    let topic1 = TopicInfo::new("test/sub1", "Int32", "hash1");
    let topic2 = TopicInfo::new("test/sub2", "Int32", "hash2");

    let _sub1 = session
        .create_subscription(&topic1, QoSProfile::BEST_EFFORT)
        .expect("Failed to create subscriber 1");

    let _sub2 = session
        .create_subscription(&topic2, QoSProfile::BEST_EFFORT)
        .expect("Failed to create subscriber 2");

    session.close().expect("Failed to close session");
}

// =============================================================================
// Transport Configuration Properties Tests
// =============================================================================

/// Test TransportConfig with properties field
#[test]
fn test_transport_config_with_properties() {
    let props: &[(&str, &str)] = &[
        ("multicast_scouting", "false"),
        ("scouting_timeout_ms", "1000"),
    ];

    let config = TransportConfig {
        // Never connected — this test only asserts the struct's fields, so a
        // literal locator is right and no router is needed.
        locator: Some("tcp/127.0.0.1:7447"),
        mode: SessionMode::Client,
        properties: props,
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    assert_eq!(config.properties.len(), 2);
    assert_eq!(config.properties[0], ("multicast_scouting", "false"));
    assert_eq!(config.properties[1], ("scouting_timeout_ms", "1000"));
}

/// Test TransportConfig default has empty properties
#[test]
fn test_transport_config_default_has_empty_properties() {
    let config = TransportConfig::default();
    assert!(config.properties.is_empty());
    assert!(config.locator.is_none());
}

/// Test that a peer session opens with multicast_scouting disabled
///
/// This verifies that properties are passed through the FFI boundary
/// without crashing. Peer mode doesn't require a router.
#[test]
fn test_session_open_peer_with_scouting_disabled() {
    let config = TransportConfig {
        locator: None,
        mode: SessionMode::Peer,
        properties: &[("multicast_scouting", "false")],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let result = ZenohTransport::open(&config);
    assert_peer_open_matches_build(result);
}

/// Test that a peer session opens with ZENOH_MULTICAST_SCOUTING env var
///
/// Verifies that env vars are read and passed through to zenoh-pico
/// without crashing. Peer mode doesn't require a router.
#[test]
fn test_session_open_with_env_scouting_disabled() {
    // Safety: test-only env var manipulation, tests run serially via nextest
    unsafe { std::env::set_var("ZENOH_MULTICAST_SCOUTING", "false") };

    let config = TransportConfig {
        locator: None,
        mode: SessionMode::Peer,
        properties: &[], // Empty — env var should fill in
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let result = ZenohTransport::open(&config);
    // Issue 0682 — peer mode is refused BEFORE the property/env plumbing runs, so
    // this no longer proves the env var reaches zenoh-pico; it proves the refusal.
    // Still better than the old accept-anything arm, and the gap is recorded
    // rather than papered over: env/property precedence needs a CLIENT-mode test.
    assert_peer_open_matches_build(result);

    unsafe { std::env::remove_var("ZENOH_MULTICAST_SCOUTING") };
}

/// Test that explicit properties take precedence over ZENOH_* env vars
#[test]
fn test_session_explicit_props_override_env() {
    // Safety: test-only env var manipulation, tests run serially via nextest
    unsafe { std::env::set_var("ZENOH_MULTICAST_SCOUTING", "true") };

    // But explicitly set to "false" via properties
    let config = TransportConfig {
        locator: None,
        mode: SessionMode::Peer,
        properties: &[("multicast_scouting", "false")],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let result = ZenohTransport::open(&config);
    // Issue 0682 — same as above: the refusal precedes the property merge, so this
    // asserts the refusal; precedence coverage is follow-up work.
    assert_peer_open_matches_build(result);

    unsafe { std::env::remove_var("ZENOH_MULTICAST_SCOUTING") };
}

/// Test pub/sub loopback with multicast_scouting disabled
///
/// This proves that the multicast_scouting property actually reaches
/// zenoh-pico: with scouting disabled, the client only connects to the
/// specified router (no multicast discovery). Communication still works
/// because we explicitly provide the router locator.
#[test]
fn test_pubsub_loopback_with_scouting_disabled() {
    let _router = router();
    let router_locator = _router.locator();
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[("multicast_scouting", "false")],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    let mut session = match ZenohTransport::open(&config) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Could not open session: {:?}", e);
            // The inner quotes are part of the zenoh config value and must be
            // ESCAPED — unescaped they close the Rust literal, which is how this
            // line arrived as a syntax error (#0654's rewrite).
            eprintln!(
                "Start a router with: ZENOH_CONFIG_OVERRIDE='listen/endpoints=[\"{}\"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd",
                router_locator
            );
            panic!("Failed to connect to zenoh router");
        }
    };

    let topic = TopicInfo::new("test/props-loopback", "Int32", "hash_props");

    let mut subscriber = session
        .create_subscription(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create subscriber");

    thread::sleep(Duration::from_secs(1));

    let publisher = session
        .create_publisher(&topic, QoSProfile::BEST_EFFORT)
        .expect("Failed to create publisher");

    // Publish a CDR-encoded Int32 message
    let test_value: i32 = 99999;
    let cdr_msg: [u8; 8] = [
        0x00,
        0x01,
        0x00,
        0x00, // CDR header (LE)
        (test_value & 0xFF) as u8,
        ((test_value >> 8) & 0xFF) as u8,
        ((test_value >> 16) & 0xFF) as u8,
        ((test_value >> 24) & 0xFF) as u8,
    ];

    publisher
        .publish_raw(&cdr_msg)
        .expect("Failed to publish message");

    thread::sleep(Duration::from_secs(2));

    let mut recv_buf = [0u8; 64];
    match subscriber.take_serialized(&mut recv_buf) {
        Ok(Some(len)) => {
            assert_eq!(len, 8, "Message length should be 8 bytes");
            let received_value =
                i32::from_le_bytes([recv_buf[4], recv_buf[5], recv_buf[6], recv_buf[7]]);
            assert_eq!(
                received_value, test_value,
                "Received value should match sent value"
            );
            println!(
                "SUCCESS: Pub/sub works with scouting disabled, received: {}",
                received_value
            );
        }
        Ok(None) => {
            panic!("No message received (scouting disabled should not affect client-router path)");
        }
        Err(e) => {
            panic!("Error receiving message: {:?}", e);
        }
    }

    session.close().expect("Failed to close session");
}

// =============================================================================
// Issue 0330 — the backend owns the default locator
// =============================================================================

/// Pure unit coverage of the normalization contract: `None` and `""` are the
/// SAME thing ("caller supplied nothing"), and only this crate turns that into
/// a concrete endpoint.
///
/// These do NOT prove the session path applies it — that is what
/// `client_session_with_absent_locator_dials_backend_default` below is for.
#[test]
fn absent_locator_normalizes_to_the_backend_default() {
    assert_eq!(normalize_locator(None), None);
    assert_eq!(normalize_locator(Some("")), None, "empty string == absent");
    assert_eq!(
        normalize_locator(Some("tcp/1.2.3.4:1234")),
        Some("tcp/1.2.3.4:1234")
    );

    // This is a hosted build (`target_os != "none"`), so the default applies.
    // On an embedded image `effective_client_locator` yields `None` — dialling
    // the board's own loopback would be strictly worse than zenoh-pico's
    // multicast scouting, which is what "no endpoint" gets you.
    assert_eq!(effective_client_locator(None), Some(DEFAULT_LOCATOR));
    assert_eq!(effective_client_locator(Some("")), Some(DEFAULT_LOCATOR));
    assert_eq!(
        effective_client_locator(Some("tcp/1.2.3.4:1234")),
        Some("tcp/1.2.3.4:1234"),
        "an explicitly supplied locator must never be overridden"
    );
}

/// Parse the TCP port out of [`DEFAULT_LOCATOR`] (`tcp/<host>:<port>`), so the
/// test tracks the const instead of restating the literal it is guarding.
fn default_locator_port() -> u16 {
    DEFAULT_LOCATOR
        .rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("DEFAULT_LOCATOR {DEFAULT_LOCATOR:?} has no `:<port>` suffix"))
}

/// Issue 0330 — **the** regression test for the rung this issue moved.
///
/// Every other hosted test in the tree pins `NROS_LOCATOR` or passes an
/// explicit router locator, so none of them touch the bottom rung. Here the
/// caller supplies NOTHING (`locator: None`, and the two locator env vars are
/// removed) and a router is started on the DEFAULT port. The session must
/// still open — which can only happen if the zenoh backend substituted
/// [`DEFAULT_LOCATOR`] itself.
///
/// Why "session opened" is the right assertion and delivery is not: same-session
/// pub/sub is served by zenoh-pico's local loopback
/// (`Z_FEATURE_LOCAL_SUBSCRIBER=1` on host builds), so a delivery check would
/// pass even with a dead endpoint (see the note on
/// `two_sessions_deliver_cross_session_through_router`). `ZenohTransport::open`, by
/// contrast, only returns `Ok` after zenoh-pico completed a TCP connect +
/// session handshake against the endpoint it was configured with. Remove the
/// substitution and this test fails: `zpico_init_with_config` gets no connect
/// endpoint (or a bare `""` one) and the open errors out.
///
/// Unlike the rest of this file, this test cannot use an ephemeral port — the
/// value under test IS the default port. It probes first and never stomps on
/// whatever already holds it.
///
/// A held port is not a reason to fail (issue 2196). On a shared host the
/// holder is almost always somebody's `rmw_zenohd` (`just zenohd`, an l3
/// router), and the assertion — a no-locator open completes a zenoh handshake
/// on the default port — holds against ANY zenoh router there. So when the
/// port is taken the test dials it as found, and only a holder that does not
/// answer as a zenoh router is an unmet precondition. Removing the
/// substitution still fails either way: no router is dialled at all.
#[test]
fn client_session_with_absent_locator_dials_backend_default() {
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }

    let port = default_locator_port();

    // The default port is shared-host territory. Confirm it is free before
    // `ZenohRouter::start` (which reaps whatever is listening) so this test
    // never kills an unrelated router.
    let held_by = match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(probe) => {
            drop(probe);
            None
        }
        Err(e) => Some(e),
    };

    // The rung under test is "nothing supplied anywhere" — make sure the env
    // overlay really is absent (this process only; nextest gives each test its
    // own process).
    // SAFETY: single-threaded test setup, before any session or extra thread
    // is created.
    unsafe {
        std::env::remove_var("NROS_LOCATOR");
    }

    let _router = match held_by {
        None => Some(or_unmet(ZenohRouter::start(port))),
        Some(_) => None,
    };

    let config = TransportConfig {
        // Nothing supplied. The backend — and ONLY the backend — decides.
        locator: None,
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };

    // A foreign holder must first prove it answers as a zenoh router when it
    // is dialled EXPLICITLY; otherwise a failed no-locator open below could be
    // the holder's fault rather than the substitution's. Bounded, because a
    // holder that accepts the TCP connect and never answers the handshake
    // costs `open` one handshake deadline (~10 s; ~104 s before issue 2207's
    // fix, which ran this test into nextest's 60 s timeout).
    if let Some(e) = &held_by {
        let (tx, rx) = std::sync::mpsc::channel();
        let base = config.clone();
        thread::spawn(move || {
            let explicit = TransportConfig {
                locator: Some(DEFAULT_LOCATOR),
                ..base
            };
            let outcome = ZenohTransport::open(&explicit)
                .map(|mut probe| probe.close().expect("Failed to close probe session"))
                .map_err(|open_err| format!("{open_err:?}"));
            let _ = tx.send(outcome);
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => {}
            Ok(Err(open_err)) => nros_tests::unmet!(
                "default locator port {port} (from {DEFAULT_LOCATOR}) is held by \
                 something on this host ({e}) that refuses a zenoh session when \
                 dialled explicitly: {open_err}"
            ),
            Err(_) => nros_tests::unmet!(
                "default locator port {port} (from {DEFAULT_LOCATOR}) is held by \
                 something on this host ({e}) that does not answer a zenoh \
                 handshake within 10 s when dialled explicitly"
            ),
        }
    }

    let mut session = ZenohTransport::open(&config).unwrap_or_else(|e| {
        panic!(
            "client session with NO locator must fall back to the backend default \
             ({DEFAULT_LOCATOR}) and connect to the router on port {port}; got {e:?}"
        )
    });

    session.close().expect("Failed to close session");
}

/// Issue 2207: a locator whose peer accepts the TCP connect and never speaks
/// zenoh must fail the open within a bound, not block it for good.
///
/// The listener is a bare `TcpListener` that is never `accept`ed: the kernel
/// completes the handshake from the backlog, so the client's connect succeeds
/// and its first read sees nothing — the shape of a wrong port, a half-up
/// router, or any other service on 7447. The open runs on its own thread so a
/// regression reads as a failed assertion rather than nextest's timeout.
#[test]
fn client_open_against_a_silent_listener_fails_within_a_bound() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
    let port = listener.local_addr().expect("local addr").port();
    let locator: &'static str = Box::leak(format!("tcp/127.0.0.1:{port}").into_boxed_str());

    let (tx, rx) = std::sync::mpsc::channel();
    let started = std::time::Instant::now();
    thread::spawn(move || {
        let config = TransportConfig {
            locator: Some(locator),
            mode: SessionMode::Client,
            properties: &[],
            node_name: "",
            namespace: "",
            domain_id: 0,
        };
        let outcome = ZenohTransport::open(&config)
            .map(|mut s| {
                let _ = s.close();
            })
            .map_err(|e| format!("{e:?}"));
        let _ = tx.send(outcome);
    });

    // One handshake deadline (zenoh-pico's `Z_TRANSPORT_CONNECT_TIMEOUT`,
    // 10 s) plus slack. Before the fix: ten deadlines, 103.7 s measured.
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Err(_)) => {}
        Ok(Ok(())) => panic!("a listener that never speaks zenoh cannot open a session"),
        Err(_) => panic!(
            "open against a silent listener on {locator} has not returned after {:?}",
            started.elapsed()
        ),
    }
    drop(listener);
}

// ============================================================================
// issue 0902 / issue 1332 — the declined-query probe
// ============================================================================

/// The service the probe declares. Nothing answers on this key but the server
/// under test, and the key is built by the same [`ServiceKeyExpr`] the server
/// uses — a hand-spelled key that MISSES is indistinguishable from a fix that
/// works, which is the failure mode issue 1332 is about.
const PROBE_SERVICE: ServiceInfo<'static> = ServiceInfo::new(
    "/nros_reply_slot_decline_probe",
    "example_interfaces/srv/AddTwoInts",
    "TypeHashNotSupported",
);

/// How long a probe query waits for a reply that will never come.
///
/// The server DECLINES these, so every one of them ends in the client-side
/// timeout; short enough that `capacity + 2` of them cost under a second.
const PROBE_QUERY_TIMEOUT_MS: u32 = 200;

/// issue 0902 / issue 1332 — a query the service callback DECLINES gives its
/// reply slot back, and the probe proves the declined arm was reached at all.
///
/// ## What this controls, and why the obvious test could not
///
/// zenoh-pico clones a query into one of `ZPICO_MAX_PENDING_REPLIES` slots
/// BEFORE the user callback runs. `shim/service.rs`'s callback returns early on
/// two ordinary paths — an empty payload (what a liveliness/discovery probe
/// looks like through a queryable) and a full request ring — and before
/// `1a032a10b` the first of those did not return the slot. Four such queries and
/// the table was gone for the life of the queryable: every later reply failed
/// silently, which is issue 0902's 20-90 % goal-completion spread.
///
/// Issue 1332 measured that the native lane cannot exercise this AT ALL. Graph
/// discovery here is a liveliness SUBSCRIBER (phase-381 / issue 0903), and a
/// subscriber delivers samples, not queries; both action client paths are
/// single-in-flight. So no declined query ever reaches a queryable, and the
/// refusal counter reads zero on a tree WITH the fix, on a tree with the fix
/// REVERTED, and even with a ONE-slot table. A green that cannot fail.
///
/// This test builds the missing population instead of hoping for it: it sends
/// `capacity + 2` EMPTY-PAYLOAD queries to the server's own keyexpr — exactly
/// what the callback's liveliness arm sees — and then asks, in order:
///
/// 1. `declines + refusals >= started` — the queries REACHED the queryable.
///    Without this the assertions below are vacuous, which IS issue 1332.
/// 2. `held == 0` — no slot is still held. This is the leak, read directly, and
///    it is what goes red on a default build.
/// 3. `refusals == 0` — no allocation was refused.
/// 4. `started == attempts` — the querier's own pool never ran dry.
///
/// ## Measured, both directions (2026-09-12), with `1a032a10b`'s reclaim
/// removed as the negative control
///
/// | `ZPICO_MAX_PENDING_REPLIES` | tree | verdict | counters |
/// | ---: | --- | --- | --- |
/// | 4 (shipped) | reclaim present | PASS | `started=6 declines=6 held=0 refusals=0` |
/// | 4 (shipped) | reclaim REVERTED | FAIL | `started=4 declines=4 held=4 refusals=0` |
/// | 2 | reclaim present | PASS | `started=4 declines=4 held=0 refusals=0` |
/// | 2 | reclaim REVERTED | FAIL | `started=4 declines=2 held=2 refusals=2` |
///
/// `refusals` does NOT move on the shipped build, and that is a property of the
/// sizes rather than of the fix: `ZPICO_MAX_PENDING_REPLIES` (4) equals the
/// querier's `ZPICO_MAX_PENDING_GETS` (4), and a leaked slot holds the cloned
/// query for ever — so it never finalises, the querier's own slot is never
/// released, and the pool runs dry one query short of a refusal. `held` is the
/// observable there; `refusals` is what a REAL graph, whose queries come from
/// other processes with pools of their own, would show.
///
/// ## What this does NOT reach
///
/// The RING-FULL arm. An empty payload returns above the ring check, so the
/// request ring stays empty. And at the shipped sizes that arm cannot leak
/// anyway: `SERVICE_REQUEST_RING_DEPTH` (4) EQUALS `ZPICO_MAX_PENDING_REPLIES`
/// (4) and an enqueued request consumes one of each, so a query meeting a full
/// ring has already been refused a slot and holds nothing to reclaim. Measured
/// with a payload-carrying scratch variant: `declines=0 held=4 refusals=8` at
/// capacity 4, `declines=8 held=4 refusals=0` at capacity 8. Nor `b56e3d50a`'s
/// arm, which is the FAILED-REPLY path inside `zpico_query_reply` — this probe
/// never makes the server reply at all.
#[test]
fn a_declined_query_hands_its_reply_slot_back() {
    // `unmet!`, not the `Option`-and-return `router()` this file once had: a bare
    // return reports PASS, and a probe whose whole purpose is to be a negative
    // control must never be able to pass by not running (CLAUDE.md; issue 0584
    // for the class).
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    let _router = or_unmet(ZenohRouter::start_unique());
    let router_locator = _router.locator();

    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session = ZenohTransport::open(&config)
        .unwrap_or_else(|e| panic!("could not open a client session on {router_locator}: {e:?}"));

    // The REAL shim server, so the callback under test is the one that ships.
    let server = ZenohServiceServer::new(session.inner(), &PROBE_SERVICE, None)
        .expect("failed to declare the probe service server");
    let queryable = server.queryable_handle();

    let (held, refusals, capacity) = session
        .inner()
        .reply_slot_stats(queryable)
        .expect("the probe server's queryable handle must address a reply-slot table");
    assert_eq!(held, 0, "a freshly declared queryable holds no reply slot");
    assert_eq!(refusals, 0, "a freshly declared queryable refused nothing");
    assert!(capacity >= 1, "ZPICO_MAX_PENDING_REPLIES must be >= 1");

    // One MORE than the table holds, so a tree that never reclaims runs OUT
    // rather than merely filling up — the difference between a leak that is
    // latent and a leak that is observable.
    let attempts = capacity + 2;

    // The key the SERVER declared, derived the same way it derives it.
    let key: heapless::String<256> = PROBE_SERVICE.to_key();
    let mut keyexpr = [0u8; 257];
    assert!(key.len() < keyexpr.len(), "probe keyexpr does not fit");
    keyexpr[..key.len()].copy_from_slice(key.as_bytes());

    let mut reply = [0u8; 64];
    let mut started = 0u32;
    let mut finalised = 0u32;
    let mut start_error = None;

    for _ in 0..attempts {
        // An EMPTY payload is what makes this a DECLINED query: the callback's
        // first early return (`shim/service.rs`) drops exactly this shape.
        //
        // A start FAILURE is not fatal here, and the reason is the defect
        // itself: a leaked slot holds the cloned query for ever, so the query
        // never finalises, so the CLIENT's own pending-get slot is never
        // released either and the pool runs dry a few queries in. That is the
        // leak arriving one layer out, not a separate fault — record it and let
        // the reply-slot assertions below say what happened.
        let handle = match session
            .inner()
            .get_start(&keyexpr, &[], PROBE_QUERY_TIMEOUT_MS)
        {
            Ok(h) => h,
            Err(e) => {
                start_error = Some(e);
                break;
            }
        };
        started += 1;

        // Best-effort drain. A declined query finalises as soon as the server
        // drops it, which is what makes the client slot reusable; if it does
        // not, move on rather than asserting on the client side — the table is
        // what is under test.
        let deadline = std::time::Instant::now()
            + Duration::from_millis(u64::from(PROBE_QUERY_TIMEOUT_MS) * 2);
        while std::time::Instant::now() < deadline {
            let _ = session.spin_once(5);
            match session.inner().get_check(handle, &mut reply) {
                // A reply would mean the server ANSWERED an empty-payload
                // query, which is not the arm under test.
                Ok(Some(len)) => panic!(
                    "a probe query was answered with {len} bytes — an empty-payload \
                     query must be DECLINED by the service callback, not replied to"
                ),
                Ok(None) => {}
                // The query ended with no reply: the declined path, completed.
                Err(_) => {
                    finalised += 1;
                    break;
                }
            }
        }
    }

    let declines = session
        .inner()
        .reply_slot_declines(queryable)
        .expect("the probe server's queryable handle must address a decline count");
    let (held, refusals, _) = session
        .inner()
        .reply_slot_stats(queryable)
        .expect("the probe server's queryable handle must address a reply-slot table");

    println!(
        "phase-455 W2.b: attempts={attempts} started={started} finalised={finalised} \
         capacity={capacity} declines={declines} held={held} refusals={refusals}"
    );

    // 1 — the POSITIVE control, and the reason this test is not another green
    // that cannot fail. Everything below is about a population that has to
    // exist first, and on this lane nothing else creates it (issue 1332).
    //
    // `declines + refusals`, not `declines`: a query REFUSED a slot never gets
    // a reply seq, so `query_handler`'s decline arm cannot see it. Both counts
    // together are "reached this queryable and was not answered", which is what
    // reach means here. Measured — on a two-slot table with the reclaim
    // reverted this read `declines=2 refusals=2` for four queries, and
    // `declines >= started` alone called that a probe that had missed.
    assert!(
        declines + refusals >= started && started > 0,
        "{declines} declines + {refusals} refusals for {started} empty-payload \
         queries started — the probe did not reach the queryable under test, so the \
         reply-slot assertions below would say nothing (issue 1332). The server \
         declared {key}"
    );

    // 2 — the leak, read directly off the table.
    assert_eq!(
        held, 0,
        "{held} of {capacity} reply slots are still HELD after {declines} declined \
         queries — a query the callback dropped kept its slot for the life of the \
         queryable, which is issue 0902's leak (fixed by `1a032a10b`). \
         started={started}, finalised={finalised}, start_error={start_error:?} \
         (a client-side pool exhaustion here is the same leak: a held query never \
         finalises, so the querier's slot is never released either)"
    );

    // 3 — and what the leak costs once the table is gone: from here on every
    // reply fails silently and a goal is accepted, executed and never answered.
    assert_eq!(
        refusals, 0,
        "the reply-slot table refused {refusals} allocation(s) over {declines} \
         declined queries against a table of {capacity} (issue 0902)"
    );

    // 4 — and only now, the client side. Stated last because its failure is a
    // CONSEQUENCE of 2: with slots reclaimed, every probe query finalises and
    // the querier's pool recycles, so all of them start.
    assert_eq!(
        started, attempts,
        "only {started} of {attempts} probe queries could be started \
         ({start_error:?}) — with the reply slot reclaimed, a declined query \
         finalises at once and the querier's pending-get pool recycles"
    );

    session.close().expect("Failed to close session");
}

// ============================================================================
// phase-461 W1 - the service inbox ring is a header over caller-visible storage
// ============================================================================

use nros_rmw::ServiceTrait;
use nros_rmw_zenoh::{
    ZenohSession,
    shim::{InboxRing, InboxSpec, InboxStorage},
};

/// A builtin family's ring, as `nros-node` will declare one (phase-461 W2):
/// storage this crate owns, at a geometry only it can price. 96-byte slots,
/// one deep -- neither number is a shim default, so a request that lands here
/// used the caller's geometry and not the crate's.
static CALLER_INBOX: InboxStorage<96, 1> = InboxStorage::new();
static CALLER_RING: InboxRing = InboxRing::over(&CALLER_INBOX);

/// The service the caller-ring probe declares; its own key, so nothing else
/// answers on it.
const CALLER_SERVICE: ServiceInfo<'static> = ServiceInfo::new(
    "/nros_caller_inbox_probe",
    "example_interfaces/srv/AddTwoInts",
    "TypeHashNotSupported",
);

/// No router, no session: the storage and its header are plain statics of
/// THIS crate, which is what "caller-visible" means. The header is `const`-
/// built over the storage, so a `static` ring can be handed to
/// `InboxSpec::Caller` from anywhere.
#[test]
fn a_caller_ring_is_a_static_of_the_callers_crate() {
    assert!(CALLER_RING.is_bound());
    assert!(CALLER_RING.is_over(&CALLER_INBOX));
    assert_eq!((CALLER_RING.slot_bytes(), CALLER_RING.depth()), (96, 1));
    assert_eq!((CALLER_INBOX.slot_bytes(), CALLER_INBOX.depth()), (96, 1));
    assert_eq!(CALLER_RING.storage_bytes(), InboxStorage::<96, 1>::BYTES);
    // And the shim's own default is the single table this phase split.
    assert_eq!(nros_rmw_zenoh::SERVICE_BUFFER_SIZE, 1024);
}

// ============================================================================
// phase-461 W2b - the builtin families are selected by name
// ============================================================================

/// A parameter service exactly as `rclcpp` names one: the endpoint is the last
/// segment under a node's fully-qualified name.
const BUILTIN_SERVICE: ServiceInfo<'static> = ServiceInfo::new(
    "/nros_w2b_probe/planner/set_parameters",
    "rcl_interfaces/srv/SetParameters",
    "TypeHashNotSupported",
);

/// The look-alike: a USER service whose name merely ENDS with one of the
/// eleven endpoint words. A `contains` would give it the builtin table.
const LOOKALIKE_SERVICE: ServiceInfo<'static> = ServiceInfo::new(
    "/nros_w2b_probe/planner/my_set_parameters",
    "example_interfaces/srv/AddTwoInts",
    "TypeHashNotSupported",
);

/// Both servers register through the ORDINARY `new` -- the path
/// `RmwServiceServer::create` takes -- and both receive, through the real C
/// shim, on a build whose builtin table is EMPTY because nothing declared an
/// application service surface.
///
/// That empty table is half the guard and the reason this test is worth
/// running: the look-alike and the real one draw the SAME ring here, so the
/// name match cannot change anyone's geometry on an undeclared image. Which
/// TABLE each name selects is `shim::service`'s
/// `the_builtin_endpoints_are_matched_whole_and_under_a_node`; what this adds
/// is that the new branch in `new` still registers and still delivers.
#[test]
fn a_parameter_named_queryable_and_its_look_alike_both_register_and_receive() {
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    let _router = or_unmet(ZenohRouter::start_unique());
    let router_locator = _router.locator();

    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session = ZenohTransport::open(&config)
        .unwrap_or_else(|e| panic!("could not open a client session on {router_locator}: {e:?}"));

    let budget = Duration::from_secs(5);
    let mut recv = [0u8; 256];

    for (what, info, payload) in [
        ("the parameter service", &BUILTIN_SERVICE, 0x61u8),
        ("its look-alike", &LOOKALIKE_SERVICE, 0x62u8),
    ] {
        let mut server = ZenohServiceServer::new(session.inner(), info, None)
            .unwrap_or_else(|e| panic!("{what} could not be declared: {e:?}"));
        let key: heapless::String<256> = info.to_key();
        let mut keyexpr = [0u8; 257];
        assert!(key.len() < keyexpr.len(), "probe keyexpr does not fit");
        keyexpr[..key.len()].copy_from_slice(key.as_bytes());

        let sent = [payload; 32];
        session
            .inner()
            .get_start(&keyexpr, &sent, PROBE_QUERY_TIMEOUT_MS)
            .expect("query start");
        assert!(
            spin_until_request(&mut session, &server, budget),
            "{what} never received its request on {key}"
        );
        let req = server
            .take_request(&mut recv)
            .unwrap_or_else(|e| panic!("{what} could not take its request: {e:?}"))
            .expect("the ring reported a request");
        assert_eq!(req.data, &sent[..], "{what} took the bytes that were sent");
        // No reply: this test is about which ring the REQUEST lands in, and
        // the reply path is the caller-ring test's subject one function down.
        // Each server gets its own key and its own queryable, so the query
        // simply times out on the client side.
        assert!(!server.has_request(), "{what} held exactly one request");
    }

    session.close().expect("Failed to close session");
}

/// Spin the session until the server holds a request, or `budget` elapses.
fn spin_until_request(
    session: &mut ZenohSession,
    server: &ZenohServiceServer,
    budget: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + budget;
    while std::time::Instant::now() < deadline {
        let _ = session.spin_once(5);
        if server.has_request() {
            return true;
        }
    }
    false
}

/// The REAL callback, through the REAL C shim, into a ring the caller
/// supplied: the geometry the request meets is 96 x 1, not the crate's
/// 1024 x 4. Three arms, each of which the single table cannot produce:
///
/// 1. 96 bytes land, and `take_request` hands them back;
/// 2. 97 bytes overflow the caller's slot: `MessageTooLarge`, from a payload
///    the shim's 1024-byte slot would have accepted;
/// 3. a second request at depth 1 is the ring-full drop, which the C shim
///    counts as a DECLINE (the callback returned before taking a reply seq).
#[test]
fn a_service_server_receives_through_the_ring_the_caller_supplied() {
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    let _router = or_unmet(ZenohRouter::start_unique());
    let router_locator = _router.locator();

    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session = ZenohTransport::open(&config)
        .unwrap_or_else(|e| panic!("could not open a client session on {router_locator}: {e:?}"));

    let mut server = ZenohServiceServer::new_with_inbox(
        session.inner(),
        &CALLER_SERVICE,
        None,
        InboxSpec::Caller(&CALLER_RING),
    )
    .expect("failed to declare the caller-ring service server");
    let queryable = server.queryable_handle();

    let key: heapless::String<256> = CALLER_SERVICE.to_key();
    let mut keyexpr = [0u8; 257];
    assert!(key.len() < keyexpr.len(), "probe keyexpr does not fit");
    keyexpr[..key.len()].copy_from_slice(key.as_bytes());

    let budget = Duration::from_secs(5);
    let mut recv = [0u8; 256];

    // 1 - the slot size is the caller's: 96 bytes land.
    let fits = [0x42u8; 96];
    session
        .inner()
        .get_start(&keyexpr, &fits, PROBE_QUERY_TIMEOUT_MS)
        .expect("query start");
    assert!(
        spin_until_request(&mut session, &server, budget),
        "the 96-byte request never reached the caller ring on {key}"
    );
    let seq = {
        let req = server
            .take_request(&mut recv)
            .expect("a 96-byte request fits a 96-byte caller slot")
            .expect("the ring reported a request");
        assert_eq!(req.data, &fits[..], "the bytes taken are the bytes sent");
        req.sequence_number
    };
    // Answer it, so the reply slot the C shim cloned is released.
    server
        .send_response(seq, b"ok")
        .expect("the reply to a taken request goes out");

    // 2 - one byte past the caller's slot: overflow, where the shim's own
    // 1024-byte slot would have taken it.
    let too_big = [0x43u8; 97];
    session
        .inner()
        .get_start(&keyexpr, &too_big, PROBE_QUERY_TIMEOUT_MS)
        .expect("query start");
    assert!(
        spin_until_request(&mut session, &server, budget),
        "the 97-byte request never reached the caller ring on {key}"
    );
    assert!(
        matches!(
            server.take_request(&mut recv),
            Err(nros_rmw::TransportError::MessageTooLarge)
        ),
        "97 bytes into a 96-byte caller slot must be MessageTooLarge"
    );
    // phase-461 W4 -- counted, and its LENGTH reported: the parameter
    // service's issue-1271 line names both this and the inbox knob.
    assert_eq!(
        server.refused_request_len(),
        Some(97),
        "an inbox overflow keeps the request's length for the caller"
    );
    assert_eq!(
        server.inbox_drop_stats(),
        nros_rmw_zenoh::shim::InboxDropStats {
            ring_full: 0,
            overflow: 1
        },
        "one oversized request is one overflow, no ring-full drop"
    );

    // 3 - depth is the caller's: with one request held, the next is the
    // ring-full drop, which the callback declines before taking a reply seq.
    let declines_before = session
        .inner()
        .reply_slot_declines(queryable)
        .expect("the queryable handle addresses a decline count");
    let first = [0x44u8; 8];
    let second = [0x45u8; 8];
    session
        .inner()
        .get_start(&keyexpr, &first, PROBE_QUERY_TIMEOUT_MS)
        .expect("query start");
    session
        .inner()
        .get_start(&keyexpr, &second, PROBE_QUERY_TIMEOUT_MS)
        .expect("query start");
    let deadline = std::time::Instant::now() + budget;
    let mut declines = declines_before;
    while std::time::Instant::now() < deadline {
        let _ = session.spin_once(5);
        declines = session
            .inner()
            .reply_slot_declines(queryable)
            .expect("the queryable handle addresses a decline count");
        if declines > declines_before {
            break;
        }
    }
    assert_eq!(
        declines,
        declines_before + 1,
        "a second request at depth 1 is exactly one ring-full decline"
    );
    let seq = {
        let req = server
            .take_request(&mut recv)
            .expect("the first of the two requests is held")
            .expect("the ring reported a request");
        assert_eq!(
            req.data,
            &first[..],
            "the held request is the FIRST (drop-newest)"
        );
        req.sequence_number
    };
    server
        .send_response(seq, b"ok")
        .expect("the reply to a taken request goes out");
    // phase-461 W4 -- the second request at depth 1 is ONE counted ring-full
    // drop, beside the C shim's decline count for the same event.
    assert_eq!(
        server.inbox_drop_stats(),
        nros_rmw_zenoh::shim::InboxDropStats {
            ring_full: 1,
            overflow: 1
        },
        "two requests in one batch at depth 1: exactly one ring-full drop"
    );
    assert!(
        !server.has_request(),
        "the second request was dropped, not queued behind the first"
    );

    println!(
        "phase-461 W1: caller ring {}x{} served 96 B, refused 97 B, declined 1 of 2 at depth 1 \
         (declines {declines_before} -> {declines})",
        CALLER_RING.slot_bytes(),
        CALLER_RING.depth()
    );

    drop(server);
    session.close().expect("Failed to close session");
}

// ============================================================================
// Issue 1632 - a refused take_request / take_response names the size it needed
// ============================================================================

/// Its own key, so nothing else answers on it.
const REFUSED_SERVICE: ServiceInfo<'static> = ServiceInfo::new(
    "/nros_refused_len_probe",
    "example_interfaces/srv/AddTwoInts",
    "TypeHashNotSupported",
);

/// The real queryable and the real client, through the real C shim:
///
/// 1. a 64-byte request into a 16-byte buffer is `BufferTooSmall`, and
///    `refused_request_len` is 64;
/// 2. a 200-byte reply into a 32-byte buffer is `BufferTooSmall` - not the
///    `InvalidConfig` it used to surface as, which is `ZPICO_ERR_FULL`'s
///    pool-exhaustion meaning (issue 0465) - and `refused_response_len` is
///    200, read back through `zpico_get_reply_len`.
#[test]
fn refused_service_takes_name_the_size_they_needed() {
    use nros_rmw::ClientTrait;

    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    let _router = or_unmet(ZenohRouter::start_unique());
    let router_locator = _router.locator();
    let config = TransportConfig {
        locator: Some(router_locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session = ZenohTransport::open(&config)
        .unwrap_or_else(|e| panic!("could not open a client session on {router_locator}: {e:?}"));
    let qos = QoSProfile::services_default();
    let mut server = session
        .create_service(&REFUSED_SERVICE, qos)
        .expect("the service server is declared");
    let mut client = session
        .create_client(&REFUSED_SERVICE, qos)
        .expect("the service client is declared");
    let budget = Duration::from_secs(5);

    // 1 - the request refused, with its size.
    let request = [0x51u8; 64];
    client.send_request_raw(&request).expect("request sent");
    assert!(
        spin_until_request(&mut session, &server, budget),
        "the request never reached the server"
    );
    let mut small = [0u8; 16];
    assert!(
        matches!(
            server.take_request(&mut small),
            Err(nros_rmw::TransportError::BufferTooSmall)
        ),
        "64 bytes into 16 must be BufferTooSmall"
    );
    assert_eq!(
        server.refused_request_len(),
        Some(request.len()),
        "the server knew the request's size; it must say so"
    );

    // 2 - a request taken whole, answered with a reply too big for the client.
    client.send_request_raw(&request).expect("request sent");
    assert!(
        spin_until_request(&mut session, &server, budget),
        "the second request never reached the server"
    );
    let mut whole = [0u8; 256];
    let seq = server
        .take_request(&mut whole)
        .expect("a 256-byte buffer holds the request")
        .expect("the ring reported a request")
        .sequence_number;
    let reply = [0x52u8; 200];
    server.send_response(seq, &reply).expect("reply sent");

    let mut tiny = [0u8; 32];
    let deadline = std::time::Instant::now() + budget;
    let verdict = loop {
        let _ = session.spin_once(5);
        match client.take_response_raw(&mut tiny) {
            Ok(None) if std::time::Instant::now() < deadline => continue,
            other => break other,
        }
    };
    assert_eq!(
        verdict,
        Err(nros_rmw::TransportError::BufferTooSmall),
        "a 200-byte reply into 32 bytes must be BufferTooSmall"
    );
    assert_eq!(
        client.refused_response_len(),
        Some(reply.len()),
        "the client held the reply; it must say how big it was"
    );
    println!(
        "issue 1632: refused request {:?} B, refused reply {:?} B",
        server.refused_request_len(),
        client.refused_response_len()
    );

    drop(client);
    drop(server);
    session.close().expect("Failed to close session");
}

/// Issue 1711 — concurrent declares on ONE session never share a slot.
///
/// A multi-sched-task image shares one zenoh session across its sched task threads
/// (RFC-0015 Model 1), and each sched task declares its entities at boot. The shim
/// used to FIND a free slot, declare into it, and only then mark it active, so
/// two threads declaring at once took the same slot: one's failure path freed
/// the keyexpr the other had just allocated there, which ASan reported as a
/// heap-use-after-free and a plain build as a SIGSEGV in `malloc`, about one
/// boot in four on `derived-sched-tasks-cpp`.
///
/// Four threads declare two publishers each, released together by a barrier,
/// for 20 rounds. Every handle in a round must be distinct.
#[test]
fn concurrent_declares_on_one_session_never_share_a_slot() {
    use std::sync::{Arc, Barrier};

    let router = router();
    let locator = format!("{}\0", router.locator());
    let ctx = nros_rmw_zenoh::zpico::Context::new(locator.as_bytes()).expect("open the session");
    // The sched tasks reach the session through a raw handle the same way; the
    // context outlives every thread (they are joined below).
    let shared = &ctx as *const nros_rmw_zenoh::zpico::Context as usize;

    const THREADS: usize = 4;
    const PER_THREAD: usize = 2;
    for round in 0..20 {
        let start = Arc::new(Barrier::new(THREADS));
        let all_declared = Arc::new(Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|t| {
                let (start, all_declared) = (start.clone(), all_declared.clone());
                thread::spawn(move || {
                    let ctx = unsafe { &*(shared as *const nros_rmw_zenoh::zpico::Context) };
                    start.wait();
                    let publishers: Vec<_> = (0..PER_THREAD)
                        .map(|p| {
                            let key = format!("issue1711/r{round}/t{t}/p{p}\0");
                            ctx.declare_publisher(key.as_bytes(), false, true)
                                .unwrap_or_else(|e| panic!("round {round} t{t} p{p}: {e:?}"))
                        })
                        .collect();
                    let handles: Vec<i32> = publishers.iter().map(|p| p.handle()).collect();
                    // Every thread's publishers are live together before any is
                    // dropped, so a shared slot cannot hide behind a reuse.
                    all_declared.wait();
                    drop(publishers);
                    handles
                })
            })
            .collect();
        let mut handles: Vec<i32> = workers
            .into_iter()
            .flat_map(|w| w.join().expect("a declaring thread panicked"))
            .collect();
        handles.sort_unstable();
        let total = handles.len();
        handles.dedup();
        assert_eq!(
            handles.len(),
            total,
            "round {round}: two concurrent declares were handed the same slot"
        );
    }
}

/// Issue 1835 — two threads opening a session at once must not share a slot.
///
/// `zpico_session_acquire` claimed a pool slot with an unlocked test-and-set,
/// so concurrent opens could both take slot 0 and build their configs in it:
/// one `z_open`'s `z_config_drop` freed what the other was still inserting
/// (`double free or corruption`, or a SIGSEGV in `_z_hashmap_insert`). Opens
/// are now serialised, so each round's threads either hold a slot of their own
/// or are refused cleanly with `Full` once the pool is spent: never more held
/// at once than `ZPICO_MAX_SESSIONS`, which a shared slot would exceed.
#[test]
fn concurrent_opens_never_share_a_session_slot() {
    use std::sync::{Arc, Barrier};

    let router = router();
    let locator = format!("{}\0", router.locator());
    const THREADS: usize = 4;
    for round in 0..10 {
        let start = Arc::new(Barrier::new(THREADS));
        let all_opened = Arc::new(Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                let (start, all_opened, locator) =
                    (start.clone(), all_opened.clone(), locator.clone());
                thread::spawn(move || {
                    start.wait();
                    let opened = nros_rmw_zenoh::zpico::Context::new(locator.as_bytes());
                    let held = match &opened {
                        Ok(_) => true,
                        Err(nros_rmw_zenoh::zpico::ZpicoError::Full) => false,
                        Err(e) => panic!("round {round}: an open failed with {e:?}, not Full"),
                    };
                    // Every open of the round is held together, so two threads
                    // in one slot cannot hide behind a close.
                    all_opened.wait();
                    drop(opened);
                    held
                })
            })
            .collect();
        let held = workers
            .into_iter()
            .map(|w| w.join().expect("an opening thread panicked"))
            .filter(|&h| h)
            .count();
        let max = nros_rmw_zenoh::zpico::ZPICO_MAX_SESSIONS;
        assert!(held >= 1, "round {round}: no open succeeded");
        assert!(
            held <= max,
            "round {round}: {held} sessions open at once in a pool of {max}: \
             two concurrent opens shared a slot"
        );
    }
}

/// Issue 1749 — declares and undeclares keep running across a reconnect.
///
/// With `Z_FEATURE_AUTO_RECONNECT`, zenoh-pico's LEASE task re-opens a dropped
/// session and replays its declaration cache (`_z_reopen`) on its own thread,
/// while application threads keep pushing onto and pruning from that same
/// list. The shim's declare lock (issue 1733) cannot reach the lease task, so
/// the walk raced every declare: under ThreadSanitizer the replay encoded a
/// cache node an undeclare had just freed. The lock now lives in zenoh-pico.
///
/// Four threads churn publishers and liveliness tokens (both cache entries)
/// while the router is killed and restarted on the same port. The test needs
/// the outage to be SEEN (a declare fails) and the session to come back (a
/// declare succeeds after the restart), so it cannot pass without the replay
/// having run under the churn.
///
/// It also pins issue 1751: the replay's re-sent interests come back as
/// DECLARE_FINALs while their publishers are dropped, and the read task used
/// to call the write filter back through the freed interest (SIGSEGV, 2 of 2).
#[test]
fn declares_keep_running_across_a_reconnect() {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::Instant,
    };

    fn wait_for(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + limit;
        while !done() {
            assert!(
                Instant::now() < deadline,
                "timed out after {limit:?} waiting for {what}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    let router = router();
    let port = router.port();
    let locator = format!("{}\0", router.locator());
    let ctx = nros_rmw_zenoh::zpico::Context::new(locator.as_bytes()).expect("open the session");
    // Long-lived entries, so the replay walks a non-trivial list.
    let _keep_pub = ctx
        .declare_publisher(b"issue1749/keep/pub\0", false, true)
        .expect("keep pub");
    let _keep_tok = ctx
        .declare_liveliness(b"issue1749/keep/token\0")
        .expect("keep token");
    let shared = &ctx as *const nros_rmw_zenoh::zpico::Context as usize;

    // Issue 1802 — the workers reach `ctx` through a raw pointer, so they must
    // be stopped and joined before `ctx` drops on EVERY path. A `wait_for`
    // timeout panics, and the unwind used to drop the session under four
    // threads still declaring on it: a use-after-free that nextest reported as
    // SIGSEGV instead of the timeout. Declared after `ctx`, so it drops first.
    struct StopAndJoin {
        stop: Arc<AtomicBool>,
        workers: Vec<thread::JoinHandle<()>>,
    }
    impl StopAndJoin {
        fn finish(mut self) {
            self.stop.store(true, Ordering::Relaxed);
            for w in self.workers.drain(..) {
                w.join().expect("a declaring thread panicked");
            }
        }
    }
    impl Drop for StopAndJoin {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            for w in self.workers.drain(..) {
                // Already unwinding: the original panic is the report.
                let _ = w.join();
            }
        }
    }

    // Issue 1976 — the shim reports every failed declare with `printf`, and on
    // POSIX that is this process's stdout: about 63,000 lines per outage
    // (measured, 4 threads at a 5 ms retry). The retry stays at 5 ms, because a
    // declare must land while `_z_reopen` replays the cache or the test proves
    // nothing about issue 1749. Instead fd 1 goes to an unlinked file for the
    // churn, and is restored on every path — declared before `workers`, so the
    // threads that print are joined first. The restore prints the line count
    // and the last lines, so a passing run's output stays readable and a
    // failing one still shows how the shim ended.
    struct QuietStdout {
        saved: i32,
        file: std::fs::File,
    }
    unsafe extern "C" {
        fn dup(fd: i32) -> i32;
        fn dup2(from: i32, to: i32) -> i32;
        fn close(fd: i32) -> i32;
        fn fflush(stream: *mut core::ffi::c_void) -> i32;
    }
    impl QuietStdout {
        fn start() -> Self {
            use std::{io::Write, os::fd::AsRawFd};
            let path = std::env::temp_dir().join(format!("nros-1976-{}.out", std::process::id()));
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .expect("open the stdout capture file");
            let _ = std::fs::remove_file(&path);
            let _ = std::io::stdout().flush();
            // SAFETY: plain fd calls on fds this process owns.
            let saved = unsafe {
                fflush(core::ptr::null_mut());
                let saved = dup(1);
                assert!(saved >= 0, "dup(1) failed");
                assert!(dup2(file.as_raw_fd(), 1) >= 0, "dup2 onto stdout failed");
                saved
            };
            QuietStdout { saved, file }
        }
        fn restore(&mut self) {
            use std::io::{Read, Seek, Write};
            if self.saved < 0 {
                return;
            }
            let _ = std::io::stdout().flush();
            // SAFETY: `saved` is the dup of the original stdout, taken above.
            unsafe {
                fflush(core::ptr::null_mut());
                dup2(self.saved, 1);
                close(self.saved);
            }
            self.saved = -1;
            let mut text = String::new();
            let _ = self.file.rewind();
            let _ = self.file.read_to_string(&mut text);
            let lines: Vec<&str> = text.lines().collect();
            println!(
                "issue 1976: the shim wrote {} line(s) to stdout during the churn; the last {}:",
                lines.len(),
                lines.len().min(6)
            );
            for l in &lines[lines.len().saturating_sub(6)..] {
                println!("    {l}");
            }
        }
    }
    impl Drop for QuietStdout {
        fn drop(&mut self) {
            self.restore();
        }
    }
    let mut quiet = QuietStdout::start();

    let stop = Arc::new(AtomicBool::new(false));
    let ok = Arc::new(AtomicU64::new(0));
    let failed = Arc::new(AtomicU64::new(0));
    let workers: Vec<_> = (0..4)
        .map(|t| {
            let (stop, ok, failed) = (stop.clone(), ok.clone(), failed.clone());
            thread::spawn(move || {
                // The context outlives every thread: they are joined below.
                let ctx = unsafe { &*(shared as *const nros_rmw_zenoh::zpico::Context) };
                let mut n = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    let key = format!("issue1749/t{t}/{}\0", n % 8);
                    n = n.wrapping_add(1);
                    let p = ctx.declare_publisher(key.as_bytes(), false, true);
                    let l = ctx.declare_liveliness(key.as_bytes());
                    if p.is_ok() && l.is_ok() {
                        ok.fetch_add(1, Ordering::Relaxed);
                    } else {
                        failed.fetch_add(1, Ordering::Relaxed);
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            })
        })
        .collect();
    let workers = StopAndJoin {
        stop: stop.clone(),
        workers,
    };

    wait_for("declares on a live link", Duration::from_secs(10), || {
        ok.load(Ordering::Relaxed) >= 50
    });
    drop(router);
    wait_for(
        "a declare to fail with the router gone",
        Duration::from_secs(25),
        || failed.load(Ordering::Relaxed) > 0,
    );
    // The same port, so the session's configured locator reaches it again.
    let restarted = or_unmet(ZenohRouter::start(port));
    let before = ok.load(Ordering::Relaxed);
    let restarted_at = Instant::now();
    // Lease expiry plus `_z_reopen`'s 1 s retry, then the replay: measured
    // 39.8 s, 6 runs of 6, at the default 10 s lease (see the nextest
    // override for this test). Issue 1802: under load it took over 50 s in 1
    // run of 96 (8 copies beside 32 CPU hogs), so the limit leaves 35 s.
    //
    // Issue 1976 — a timeout here is either a LATE resume (load) or NO resume
    // (a hang), and the two want different fixes. So the wait records when the
    // first declare succeeded after the restart, the timeout says whether one
    // ever did, and a pass prints both times (the nextest override shows it).
    let limit = Duration::from_secs(75);
    let mut first_ok = None;
    let resumed = loop {
        let now = ok.load(Ordering::Relaxed);
        if first_ok.is_none() && now > before {
            first_ok = Some(restarted_at.elapsed());
        }
        if now >= before + 50 {
            break restarted_at.elapsed();
        }
        assert!(
            restarted_at.elapsed() < limit,
            "timed out after {limit:?} waiting for declares to resume after the restart: \
             {} round(s) ok since the restart, first at {first_ok:?} ({}), {} failed in all",
            now - before,
            if first_ok.is_some() {
                "late"
            } else {
                "never resumed"
            },
            failed.load(Ordering::Relaxed),
        );
        thread::sleep(Duration::from_millis(50));
    };
    workers.finish();
    quiet.restore();
    println!(
        "issue 1749: {} declare rounds ok, {} failed across the outage; \
         issue 1976: first declare {:?} after the restart, resumed (50 rounds) {:?} after it",
        ok.load(Ordering::Relaxed),
        failed.load(Ordering::Relaxed),
        first_ok.expect("resumed implies a first success"),
        resumed,
    );
    drop(restarted);
}

// ============================================================================
// Issue 1942 — a service request reports its client's identity
// ============================================================================

/// The probe service for the request-info cell; its own key.
const REQUEST_INFO_SERVICE: ServiceInfo<'static> = ServiceInfo::new(
    "/nros_request_info_probe",
    "example_interfaces/srv/AddTwoInts",
    "TypeHashNotSupported",
)
.with_node_name("request_info_probe");

/// Issue 1942 — the REAL shim server reads the query attachment the REAL shim
/// client wrote, through the router, and reports rclrs's `ServiceInfo`: the
/// client's gid (what that client's `get_gid` returns), the sequence number
/// the client assigned (what its `send_request_raw` returned), and a source
/// timestamp on the platform's wall clock in NANOSECONDS.
///
/// The timestamp bound is the negative control for the client side: the
/// client wrote MILLISECONDS until this issue, which reads here as a time
/// ~1e6 too early and fails the lower bound.
#[test]
fn a_service_request_reports_its_clients_identity() {
    use nros_rmw::{ClientTrait, ServiceTrait as _};
    unsafe extern "C" {
        fn nros_platform_time_now_ns() -> u64;
    }

    let router = router();
    let locator = router.locator();
    let config = TransportConfig {
        locator: Some(locator.as_str()),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    };
    let mut session = ZenohTransport::open(&config)
        .unwrap_or_else(|e| panic!("could not open a client session on {locator}: {e:?}"));
    let mut server = session
        .create_service(&REQUEST_INFO_SERVICE, QoSProfile::services_default())
        .expect("create_service");
    let mut client = session
        .create_client(&REQUEST_INFO_SERVICE, QoSProfile::services_default())
        .expect("create_client");
    let client_gid = ClientTrait::get_gid(&client).expect("the zenoh client reports its gid");
    assert_ne!(
        &client_gid[..16],
        &[0u8; 16],
        "a client on a named node has a gid"
    );
    assert_eq!(
        server.request_info(),
        nros_rmw::ServiceRequestInfo::NOT_REPORTED,
        "nothing taken yet, nothing to report"
    );

    // Give the queryable declaration time to reach the router.
    thread::sleep(Duration::from_millis(300));

    let before_ns = unsafe { nros_platform_time_now_ns() } as i64;
    // CDR header + one int32; the server never decodes it.
    let client_seq = client
        .send_request_raw(&[0x00, 0x01, 0x00, 0x00, 7, 0, 0, 0])
        .expect("send_request_raw");
    let after_ns = unsafe { nros_platform_time_now_ns() } as i64;

    let mut buf = [0u8; 64];
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let reply_seq = loop {
        let _ = session.spin_once(10);
        if let Some(req) = server.take_request(&mut buf).expect("take_request") {
            break req.sequence_number;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the request never reached the server through the router at {locator}"
        );
    };

    let info = server.request_info();
    let id = info
        .request_id
        .expect("a request from a nano-ros client carries its identity");
    assert_eq!(
        id.sequence_number, client_seq,
        "the CLIENT's sequence number, not the server's reply-slot token ({reply_seq})"
    );
    assert_eq!(
        &id.writer_guid[..],
        &client_gid[..16],
        "the requester's gid is the gid the client reports"
    );
    let source = info
        .source_timestamp
        .expect("the client's attachment carries a source timestamp");
    let source_ns = i64::from(source.sec) * 1_000_000_000 + i64::from(source.nanosec);
    assert!(
        before_ns <= source_ns && source_ns <= after_ns,
        "source timestamp {source_ns} ns is outside the send window \
         [{before_ns}, {after_ns}] — a client stamping milliseconds reads ~1e6 too early"
    );
    // Issue 2135 — the receive time is the queryable callback's own stamp, on
    // the same wall clock: after the send began, before the take returned,
    // and not before the client's source stamp.
    let taken_ns = unsafe { nros_platform_time_now_ns() } as i64;
    let received = info
        .received_timestamp
        .expect("the queryable callback stamps the receive time");
    let received_ns = i64::from(received.sec) * 1_000_000_000 + i64::from(received.nanosec);
    assert!(
        before_ns <= received_ns && received_ns <= taken_ns && received_ns >= source_ns,
        "received timestamp {received_ns} ns is outside [send start {before_ns}, take \
         {taken_ns}] or before the source stamp {source_ns}"
    );

    // Issue 2136 — answer it, and the CLIENT reads the reply's info: the id
    // of its own request (its gid and sequence number), the SERVER's send
    // time, and its own receive time.
    assert_eq!(
        client.response_info(),
        nros_rmw::ServiceRequestInfo::NOT_REPORTED,
        "no reply taken yet, nothing to report"
    );
    let reply_before_ns = unsafe { nros_platform_time_now_ns() } as i64;
    server
        .send_response(reply_seq, &[0x00, 0x01, 0x00, 0x00, 8, 0, 0, 0])
        .expect("send_response");
    let reply_after_ns = unsafe { nros_platform_time_now_ns() } as i64;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let (_, answered) = loop {
        let _ = session.spin_once(10);
        if let Some(hit) = client
            .take_response_raw(&mut buf)
            .expect("take_response_raw")
        {
            break hit;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the reply never reached the client through the router at {locator}"
        );
    };
    let reply_taken_ns = unsafe { nros_platform_time_now_ns() } as i64;
    assert_eq!(answered, client_seq);
    let rinfo = client.response_info();
    let rid = rinfo
        .request_id
        .expect("a reply carries the id of the request it answers");
    assert_eq!(rid.sequence_number, client_seq, "the client's own sequence");
    assert_eq!(
        &rid.writer_guid[..],
        &client_gid[..16],
        "the request writer is this client"
    );
    let rsource = rinfo
        .source_timestamp
        .expect("the reply attachment carries the replier's send time");
    let rsource_ns = i64::from(rsource.sec) * 1_000_000_000 + i64::from(rsource.nanosec);
    // The negative control for the server's restamp: an ECHOED request
    // attachment carries the client's send time, which is before the server
    // even took the request.
    assert!(
        reply_before_ns <= rsource_ns && rsource_ns <= reply_after_ns,
        "reply source timestamp {rsource_ns} ns is outside the server's send window \
         [{reply_before_ns}, {reply_after_ns}] — an echo of the request's stamp reads {source_ns}"
    );
    let rreceived = rinfo
        .received_timestamp
        .expect("the reply callback stamps the receive time");
    let rreceived_ns = i64::from(rreceived.sec) * 1_000_000_000 + i64::from(rreceived.nanosec);
    assert!(
        rsource_ns <= rreceived_ns && rreceived_ns <= reply_taken_ns,
        "reply received timestamp {rreceived_ns} ns is outside [server send {rsource_ns}, \
         take {reply_taken_ns}]"
    );
    drop(client);
    drop(server);
    session.close().expect("Failed to close session");
}

// ---------------------------------------------------------------------------
// RFC-0125 D2 (phase-563 W2) — `from_intra_process` and matched-only wire
// publish.
// ---------------------------------------------------------------------------

fn client_config(locator: &str) -> TransportConfig<'_> {
    TransportConfig {
        locator: Some(locator),
        mode: SessionMode::Client,
        properties: &[],
        node_name: "",
        namespace: "",
        domain_id: 0,
    }
}

/// A CDR-encapsulated payload of `len` bytes (header + a counter).
fn cdr_payload(len: usize, n: u32) -> Vec<u8> {
    let mut v = vec![0u8; len];
    v[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
    v[4..8].copy_from_slice(&n.to_le_bytes());
    v
}

/// Spin `session` until `sub` has data or `within` passes.
fn wait_for_data(
    session: &mut <ZenohTransport as Transport>::Session,
    sub: &<<ZenohTransport as Transport>::Session as Session>::SubscriptionHandle,
    within: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + within;
    while !sub.has_data() {
        let _ = session.spin_once(10);
        if std::time::Instant::now() >= deadline {
            return false;
        }
    }
    true
}

/// A sample from a publisher in this image says so (`from_intra_process`),
/// on the default build: same-session delivery is zenoh-pico's own loopback.
#[test]
fn a_sample_from_this_image_reports_from_intra_process() {
    let router = router();
    let locator = router.locator();
    let mut session = ZenohTransport::open(&client_config(&locator))
        .unwrap_or_else(|e| panic!("could not open a client session on {locator}: {e:?}"));
    let topic = TopicInfo::new("test/from_intra_process", "Int32", "hash563");
    let mut subscriber = session
        .create_subscription(&topic, QoSProfile::default())
        .expect("create_subscription");
    let publisher = session
        .create_publisher(&topic, QoSProfile::default())
        .expect("create_publisher");
    thread::sleep(Duration::from_millis(500));

    publisher
        .publish_raw(&cdr_payload(8, 7))
        .expect("publish_raw");
    assert!(
        wait_for_data(&mut session, &subscriber, Duration::from_secs(5)),
        "the same-image sample never arrived"
    );
    let mut buf = [0u8; 64];
    let (_, info) = subscriber
        .take_serialized_with_info(&mut buf)
        .expect("take_serialized_with_info")
        .expect("the sample is takeable");
    let info = info.expect("a sample from a nano-ros publisher carries its attachment");
    assert!(
        info.from_intra_process(),
        "a sample published in this image must report from_intra_process"
    );
    drop(publisher);
    drop(subscriber);
    session.close().expect("close");
}

/// A TCP relay between a session and its router that counts the bytes the
/// session SENDS — what this image puts on the wire.
struct UplinkMeter {
    locator: String,
    up: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl UplinkMeter {
    fn start(router_locator: &str) -> Self {
        use std::{
            io::{Read, Write},
            net::{TcpListener, TcpStream},
            sync::atomic::Ordering,
        };
        let target = router_locator
            .strip_prefix("tcp/")
            .unwrap_or_else(|| panic!("the meter relays a tcp locator, not {router_locator}"))
            .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the relay");
        let port = listener.local_addr().expect("relay address").port();
        let up = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = up.clone();
        thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { return };
                let Ok(server) = TcpStream::connect(&target) else {
                    return;
                };
                let (mut c_rx, mut s_tx) =
                    (client.try_clone().unwrap(), server.try_clone().unwrap());
                let (mut s_rx, mut c_tx) = (server, client);
                let counter = counter.clone();
                thread::spawn(move || {
                    let mut buf = [0u8; 16 * 1024];
                    while let Ok(n) = c_rx.read(&mut buf) {
                        if n == 0 || s_tx.write_all(&buf[..n]).is_err() {
                            break;
                        }
                        counter.fetch_add(n, Ordering::Relaxed);
                    }
                });
                thread::spawn(move || {
                    let mut buf = [0u8; 16 * 1024];
                    while let Ok(n) = s_rx.read(&mut buf) {
                        if n == 0 || c_tx.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Self {
            locator: format!("tcp/127.0.0.1:{port}"),
            up,
        }
    }

    fn sent(&self) -> usize {
        self.up.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Matched-only wire publish (`NROS_RMW_MATCHED_ONLY_WIRE=1`): a same-image
/// subscriber receives every sample with no remote peer, the wire carries
/// none of them, and once a remote subscriber matches it receives too.
///
/// The wire is measured, not inferred: the publishing session reaches its
/// router through [`UplinkMeter`], so "nothing on the wire" is a byte count.
/// The test prints the delay before the first remote sample and the bytes the
/// unmatched phase did not send, which is the evidence RFC-0125 Decision 1
/// asks for before the default changes.
///
/// Needs a shim built with the knob AND a two-session pool (the remote
/// subscriber is a second session in this process): the `matched_only` lane
/// of `just test-zpico-multisession`. Ignored in any other build, so a knob
/// that failed to reach the shim selects no test there (nextest exits 4).
#[test]
#[cfg_attr(
    not(all(zpico_matched_only_wire, zpico_multi_session)),
    ignore = "needs a shim built with NROS_RMW_MATCHED_ONLY_WIRE=1 and NROS_ZENOH_MAX_SESSIONS>=2 — `just test-zpico-multisession`"
)]
fn matched_only_wire_publishes_locally_until_a_remote_subscriber_matches() {
    const SAMPLES: u32 = 200;
    const LEN: usize = 256;

    let router = router();
    let router_locator = router.locator();
    let meter = UplinkMeter::start(&router_locator);

    let mut image = ZenohTransport::open(&client_config(&meter.locator))
        .unwrap_or_else(|e| panic!("could not open the image session via the meter: {e:?}"));
    let topic = TopicInfo::new("test/matched_only_wire", "Int32", "hash563w2");
    let mut local_sub = image
        .create_subscription(&topic, QoSProfile::default())
        .expect("create the same-image subscription");
    let publisher = image
        .create_publisher(&topic, QoSProfile::default())
        .expect("create_publisher");
    thread::sleep(Duration::from_secs(1));

    // Phase 1 — no remote subscriber: every sample reaches the same-image
    // subscriber, and none reaches the wire.
    let before = meter.sent();
    let mut buf = [0u8; 1024];
    for n in 0..SAMPLES {
        publisher
            .publish_raw(&cdr_payload(LEN, n))
            .expect("publish_raw");
        assert!(
            wait_for_data(&mut image, &local_sub, Duration::from_secs(2)),
            "sample {n} never reached the same-image subscriber"
        );
        let (len, info) = local_sub
            .take_serialized_with_info(&mut buf)
            .expect("take")
            .expect("takeable");
        assert_eq!(len, LEN, "sample {n} arrived whole");
        assert_eq!(&buf[4..8], &n.to_le_bytes(), "sample {n} arrived in order");
        assert!(
            info.expect("the attachment travels with the local sample")
                .from_intra_process(),
            "a locally delivered sample reports from_intra_process"
        );
    }
    let unmatched = meter.sent() - before;
    let payload_bytes = SAMPLES as usize * LEN;
    eprintln!(
        "[matched-only] {SAMPLES} samples x {LEN} B with no remote subscriber: \
         {unmatched} B sent, {payload_bytes} B of payload kept off the wire"
    );
    assert!(
        unmatched < LEN * 4,
        "with no remote subscriber the image sent {unmatched} B for {payload_bytes} B \
         of payload — the samples went on the wire"
    );

    // Phase 2 — a remote subscriber matches: it receives, and the wire turns on.
    let mut remote = ZenohTransport::open(&client_config(&router_locator))
        .unwrap_or_else(|e| panic!("second session refused ({e:?}) in a two-session build"));
    let mut remote_sub = remote
        .create_subscription(&topic, QoSProfile::default())
        .expect("create the remote subscription");
    let matched_from = std::time::Instant::now();
    let before = meter.sent();
    let mut first_remote: Option<Duration> = None;
    let mut n = SAMPLES;
    while first_remote.is_none() && matched_from.elapsed() < Duration::from_secs(15) {
        publisher
            .publish_raw(&cdr_payload(LEN, n))
            .expect("publish_raw");
        n += 1;
        // Keep the local ring drained; every sample still arrives there.
        if wait_for_data(&mut image, &local_sub, Duration::from_secs(2)) {
            let _ = local_sub.take_serialized_with_info(&mut buf);
        }
        if wait_for_data(&mut remote, &remote_sub, Duration::from_millis(50)) {
            first_remote = Some(matched_from.elapsed());
        }
    }
    let delay = first_remote.expect(
        "the remote subscriber received nothing within 15 s of declaring — \
         the wire never turned on for a matched remote subscriber",
    );
    let (len, info) = remote_sub
        .take_serialized_with_info(&mut buf)
        .expect("remote take")
        .expect("remote takeable");
    assert_eq!(len, LEN, "the remote sample arrived whole");
    let sent = meter.sent() - before;
    eprintln!(
        "[matched-only] first remote sample {} ms after the remote subscriber \
         declared; {sent} B sent meanwhile",
        delay.as_millis()
    );
    assert!(
        sent >= LEN,
        "the remote subscriber received a sample, so the image must have sent one \
         ({sent} B through the meter)"
    );
    assert!(info.is_some(), "the remote sample carries its attachment");

    drop(publisher);
    drop(local_sub);
    drop(remote_sub);
    image.close().expect("close the image session");
    remote.close().expect("close the remote session");
}
