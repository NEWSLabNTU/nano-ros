//! E2E Safety Protocol Integration Tests
//!
//! Tests the full safety-e2e stack:
//! - Publisher CRC computation → transport → subscriber CRC validation
//! - Sequence tracking across multiple messages
//! - Backward compatibility (safety publisher → standard listener)

use nros_tests::fixtures::{
    ManagedProcess, RequireFixture, Rmw, ZenohRouter, build_c_companion_listener,
    build_c_companion_listener_cyclonedds, build_cpp_companion_listener,
    build_message_info_observer, build_native_c_example_rmw, build_native_cpp_example_rmw,
    build_native_declarative_safety_listener, build_native_e2e_companion_talker_cyclonedds,
    build_native_e2e_fault_talker, build_native_listener_safety, build_native_talker_safety,
    build_native_workspace_c_deadline_entry, build_native_workspace_cpp_companion_entry,
    build_native_workspace_cpp_deadline_entry, build_native_workspace_cpp_entry_param_deadline,
    build_native_workspace_rust_deadline_entry, require_zenohd, zenohd_unique,
};
use rstest::rstest;
use std::time::Duration;

// =============================================================================
// Full-Stack E2E: safety talker + safety listener
// =============================================================================

/// Test that safety-e2e talker + listener communicate correctly.
///
/// The listener should print `[SAFETY]` status lines showing valid CRC and
/// zero sequence gap for sequential messages.
#[rstest]
fn test_safety_e2e_talker_listener(zenohd_unique: ZenohRouter) {
    use std::process::Command;

    require_zenohd();

    let talker_path = build_native_talker_safety().require("safety talker");
    let listener_path = build_native_listener_safety().require("safety listener");
    let locator = zenohd_unique.locator();

    // Start listener first (subscriber before publisher)
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "safety-listener")
        .expect("Failed to start safety listener");

    // Wait for listener readiness
    listener
        .wait_for_output_pattern(
            nros_tests::output::SAFETY_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .expect("Listener did not start");

    // Start talker
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "safety-talker")
        .expect("Failed to start safety talker");

    // Wait for listener to receive multiple safety-validated messages.
    // The listener prints lines like:
    //   [N] Received: data=M [SAFETY] seq_gap=0 dup=false crc=ok
    let output = listener
        .wait_for_output_count("crc=ok", 3, Duration::from_secs(30))
        .expect("safety listener did not receive 3 valid messages");

    let safety_ok_count = output.matches("crc=ok").count();
    let safety_fail_count = output.matches("crc=FAIL").count();

    eprintln!(
        "safety-e2e results: {} ok, {} fail",
        safety_ok_count, safety_fail_count
    );

    assert!(
        safety_ok_count >= 3,
        "Expected at least 3 valid safety messages, got {}. Output:\n{}",
        safety_ok_count,
        output
    );
    assert_eq!(
        safety_fail_count, 0,
        "Expected no CRC failures. Output:\n{}",
        output
    );

    // Verify sequential messages have gap=0
    let gap_zero_count = output.matches("seq_gap=0").count();
    assert!(
        gap_zero_count >= 3,
        "Expected sequential messages with gap=0, got {} matches. Output:\n{}",
        gap_zero_count,
        output
    );
}

// =============================================================================
// Mixed Mode: safety talker + standard listener
// =============================================================================

/// Mixed peers: a safety-e2e talker → a receiver built WITHOUT safety.
///
/// Issue 3097 (GitHub #5790). The receiver must not merely receive the
/// messages, it must read each frame's RMW header: the safety publisher's
/// attachment is that 33-byte header plus a 4-byte CRC, and the receiver's
/// ring slot is 33 bytes. Until the fix the slot dropped the whole
/// attachment, so the sequence number and source timestamp were lost with no
/// error, and the message count alone (what this test used to assert, through
/// `int32-sink`) stayed green. The receiver is the `message-info-observer`
/// in its Int32 mode, which prints each message's `MessageInfo` and says
/// `MessageInfo ABSENT` when there is none.
#[rstest]
fn test_safety_talker_standard_listener(zenohd_unique: ZenohRouter) {
    use nros_tests::output::{LISTENER_READY_MARKER, MESSAGE_INFO_ABSENT, MESSAGE_INFO_LOG_PREFIX};
    use std::process::Command;

    require_zenohd();

    let talker_path = build_native_talker_safety().require("safety talker");
    let listener_path =
        build_message_info_observer().require("the MessageInfo observer (no safety)");
    let locator = zenohd_unique.locator();

    // Receiver without safety first.
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("NROS_OBSERVE_INT32", "1")
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "std-observer")
        .expect("Failed to start the observer");
    listener
        .wait_for_output_pattern(LISTENER_READY_MARKER, Duration::from_secs(10))
        .expect("the observer never created its subscription");

    // Safety talker: Int32 on /chatter, header + CRC attached.
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "safety-talker")
        .expect("Failed to start safety talker");

    let output = listener
        .wait_for_output_count(MESSAGE_INFO_LOG_PREFIX, 3, Duration::from_secs(30))
        .unwrap_or_else(|e| {
            panic!(
                "the receiver without safety reported no MessageInfo for a safety \
                 publisher's frames (issue 3097): {e}"
            )
        });

    assert!(
        !output.contains(MESSAGE_INFO_ABSENT),
        "a safety frame reached the receiver without its header:\n{output}"
    );
    // `seq=<n> gid=<hex> ts=<t> rx=<r>`: the header's sequence number and
    // source timestamp, read from the frame.
    let field = |line: &str, key: &str| -> i64 {
        line.split_whitespace()
            .find_map(|w| w.strip_prefix(key))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("no `{key}` in observer line {line:?}"))
    };
    let infos: Vec<(i64, i64)> = output
        .lines()
        .filter_map(|l| l.find(MESSAGE_INFO_LOG_PREFIX).map(|at| &l[at..]))
        .map(|l| (field(l, "seq="), field(l, "ts=")))
        .collect();
    assert!(infos.len() >= 3, "expected 3 MessageInfo lines:\n{output}");
    assert!(
        infos.windows(2).all(|w| w[1].0 > w[0].0),
        "the sequence numbers a safety publisher sent must increase: {infos:?}"
    );
    assert!(
        infos.iter().all(|&(_, ts)| ts > 0),
        "every frame carries the publisher's source timestamp: {infos:?}"
    );
}

// =============================================================================
// Phase 250 Wave 5 — DECLARATIVE safety listener (Node + .safety() + ctx.integrity())
// =============================================================================

/// The declarative safety path end-to-end: a `Node` whose subscription opts in
/// via `create_subscription_for_callback_name_with_safety` reads `ctx.integrity()`
/// in its callback. Driven board-less by `ExecutorNodeRuntime`, it receives from
/// the (imperative) safety talker over zenohd and logs the same
/// `[SAFETY] ... crc=ok` lines — proving the declarative `.safety()` surface
/// validates real wire CRC + sequence, not just the unit-level mechanism.
#[rstest]
fn test_declarative_safety_listener_receives_integrity(zenohd_unique: ZenohRouter) {
    use std::process::Command;

    require_zenohd();

    let listener_path =
        build_native_declarative_safety_listener().require("declarative-safety-listener");
    let talker_path = build_native_talker_safety().require("safety talker");
    let locator = zenohd_unique.locator();

    // Declarative subscriber first.
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "decl-safety-listener")
        .expect("Failed to start declarative safety listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::SAFETY_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .expect("declarative listener did not start");

    // Imperative safety talker (publisher; attaches CRC + sequence).
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "safety-talker")
        .expect("Failed to start safety talker");

    // The declarative callback logs, per message:
    //   [N] Received: data=M [SAFETY] INTEGRITY seq_gap=0 dup=false crc=<ok|FAIL|n-a>
    // The `INTEGRITY` token is printed exactly when `ctx.integrity()` is `Some` — the
    // proof the declarative `.safety()` opt-in surfaced the status over a real transport.
    // `crc=ok` is the validated CRC-32 (publisher attaches, subscriber recomputes); it
    // requires the zenoh backend's own `safety-e2e` feature on BOTH ends (the talker
    // fixture + this bin enable `nros-rmw-zenoh?/safety-e2e` — `nros/safety-e2e` alone
    // does not reach the backend).
    let output = listener
        .wait_for_output_count("crc=ok", 3, Duration::from_secs(30))
        .expect("declarative safety listener did not validate 3 CRCs");

    let surfaced = output.matches("[SAFETY] INTEGRITY").count();
    let absent = output.matches("NO-INTEGRITY").count();
    let crc_ok = output.matches("crc=ok").count();
    let crc_fail = output.matches("crc=FAIL").count();
    eprintln!(
        "declarative safety: {surfaced} integrity-surfaced, {absent} absent, {crc_ok} crc-ok, {crc_fail} crc-fail"
    );

    assert!(
        surfaced >= 3,
        "Expected >=3 ctx.integrity()==Some reads from the declarative .safety() sub, got {surfaced}. Output:\n{output}"
    );
    assert_eq!(
        absent, 0,
        "A .safety() subscription must always surface integrity (never None). Output:\n{output}"
    );
    assert!(
        crc_ok >= 3,
        "Expected >=3 validated CRCs (crc=ok), got {crc_ok}. Output:\n{output}"
    );
    assert_eq!(crc_fail, 0, "Expected no CRC failures. Output:\n{output}");
    assert!(
        output.matches("seq_gap=0").count() >= 3,
        "Expected sequential gap=0 from the validator. Output:\n{output}"
    );
}

// =============================================================================
// Issue 0073 — C API safety: rclc_polling_subscription_take_validated + ctx integrity
// =============================================================================

/// The C/C++ safety path end-to-end: a C listener polling
/// `rclc_polling_subscription_take_validated` (built with `NROS_SAFETY_E2E=ON`)
/// receives from the safety talker over zenohd and validates the CRC the
/// publisher attached — proving the new C ABI surfaces real integrity, not just
/// the Rust path. The C listener logs `[SAFETY] INTEGRITY ... crc=ok`.
#[rstest]
fn test_c_safety_listener_validates_crc(zenohd_unique: ZenohRouter) {
    use std::process::Command;

    require_zenohd();

    let listener = build_native_c_example_rmw("safety-listener", "c_safety_listener", Rmw::Zenoh)
        .require("c safety-listener");
    let talker = build_native_talker_safety().require("safety talker");
    let locator = zenohd_unique.locator();

    let mut listener_cmd = Command::new(&listener);
    listener_cmd.env("NROS_LOCATOR", &locator);
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "c-safety-listener")
        .expect("Failed to start C safety listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::INT32_SINK_READY_MARKER,
            Duration::from_secs(10),
        )
        .expect("C safety listener did not start");

    let mut talker_cmd = Command::new(talker);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "safety-talker")
        .expect("Failed to start safety talker");

    let output = listener
        .wait_for_output_count("crc=ok", 3, Duration::from_secs(30))
        .expect("C safety listener did not validate 3 CRCs");

    let crc_ok = output.matches("crc=ok").count();
    let crc_fail = output.matches("crc=FAIL").count();
    eprintln!("c safety: {crc_ok} crc-ok, {crc_fail} crc-fail");
    assert!(
        crc_ok >= 3,
        "Expected >=3 validated CRCs from the C API, got {crc_ok}. Output:\n{output}"
    );
    assert_eq!(crc_fail, 0, "Expected no CRC failures. Output:\n{output}");
}

/// Phase-259 W3 (issue 0073/0076 §B) — the C++ analog of the C safety e2e. The
/// C++ ABI (`Subscription::take_validated`) calls the same backend
/// `RmwSubscriber::take_validated`; this gives the C++ surface its own
/// regression coverage. The C++ listener logs `[SAFETY] INTEGRITY ... crc=ok`.
#[rstest]
fn test_cpp_safety_listener_validates_crc(zenohd_unique: ZenohRouter) {
    use std::process::Command;

    require_zenohd();

    let listener =
        build_native_cpp_example_rmw("safety-listener", "cpp_safety_listener", Rmw::Zenoh)
            .require("cpp safety-listener");
    let talker = build_native_talker_safety().require("safety talker");
    let locator = zenohd_unique.locator();

    let mut listener_cmd = Command::new(&listener);
    listener_cmd.env("NROS_LOCATOR", &locator);
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "cpp-safety-listener")
        .expect("Failed to start C++ safety listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::INT32_SINK_READY_MARKER,
            Duration::from_secs(10),
        )
        .expect("C++ safety listener did not start");

    let mut talker_cmd = Command::new(talker);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "safety-talker")
        .expect("Failed to start safety talker");

    let output = listener
        .wait_for_output_count("crc=ok", 3, Duration::from_secs(30))
        .expect("C++ safety listener did not validate 3 CRCs");

    let crc_ok = output.matches("crc=ok").count();
    let crc_fail = output.matches("crc=FAIL").count();
    eprintln!("cpp safety: {crc_ok} crc-ok, {crc_fail} crc-fail");
    assert!(
        crc_ok >= 3,
        "Expected >=3 validated CRCs from the C++ API, got {crc_ok}. Output:\n{output}"
    );
    assert_eq!(crc_fail, 0, "Expected no CRC failures. Output:\n{output}");
}

// GitHub #7297.
/// A sample's status in the safety listener's line: its sequence gap, whether
/// it was a duplicate, and its CRC verdict.
type Status = (i64, bool, String);

// GitHub #7297.
/// One `[SAFETY]` status line of the safety listener: the sample's data and
/// its status.
fn safety_line(line: &str) -> Option<(i32, i64, bool, String)> {
    let field = |name: &str| -> Option<&str> {
        let rest = &line[line.find(name)? + name.len()..];
        rest.split_whitespace().next()
    };
    Some((
        field("data=")?.parse().ok()?,
        field("seq_gap=")?.parse().ok()?,
        field("dup=")?.parse().ok()?,
        field("crc=")?.to_string(),
    ))
}

// GitHub #7297.
/// Each E2E fault class, injected by a real nano-ros publisher and judged by a
/// real subscriber. The talker arms the fault for the sample with data 10
/// (`e2e-fault-talker`), and the listener's status for samples 9 to 12 must
/// show exactly that fault, with the samples around it clean: the check is
/// the subscriber's, not a model's.
#[rstest]
#[case::corruption("corrupt")]
#[case::repetition("repeat")]
#[case::reordering("reorder")]
#[case::loss("loss")]
fn an_injected_e2e_fault_is_reported_by_the_subscriber(
    zenohd_unique: ZenohRouter,
    #[case] fault: &str,
) {
    use std::{collections::BTreeMap, process::Command};
    require_zenohd();
    let talker_path = build_native_e2e_fault_talker().require("e2e fault talker");
    let listener_path = build_native_listener_safety().require("safety listener");
    let locator = zenohd_unique.locator();

    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "safety-listener")
        .expect("start the safety listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::SAFETY_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .expect("listener did not start");
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .arg(fault)
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "e2e-fault-talker")
        .expect("start the fault talker");

    let output = listener
        .wait_for_output_pattern("data=13 ", Duration::from_secs(30))
        .expect("the listener did not receive sample 13");
    let seen: BTreeMap<i32, Status> = output
        .lines()
        .filter_map(safety_line)
        .map(|(data, gap, dup, crc)| (data, (gap, dup, crc)))
        .collect();
    let clean = (0, false, "ok".to_string());
    let status = |d: i32| seen.get(&d).cloned();
    assert_eq!(
        status(9),
        Some(clean.clone()),
        "sample 9, before the fault:\n{output}"
    );
    let want: [(i32, Option<Status>); 3] = match fault {
        // GitHub #6037 (the E2E design's ruling g): a failed CRC covers the
        // header too, so the corrupted sample does not move the tracker and
        // the next good one is judged against sample 9: a gap of 1, which
        // counts the corrupted sample as lost.
        "corrupt" => [
            (10, Some((0, false, "FAIL".to_string()))),
            (11, Some((1, false, "ok".to_string()))),
            (12, Some(clean.clone())),
        ],
        "repeat" => [
            (10, Some((0, true, "ok".to_string()))),
            (11, Some(clean.clone())),
            (12, Some(clean.clone())),
        ],
        "reorder" => [
            (10, Some((1, false, "ok".to_string()))),
            (11, Some((0, true, "ok".to_string()))),
            (12, Some(clean.clone())),
        ],
        "loss" => [
            (10, None),
            (11, Some((1, false, "ok".to_string()))),
            (12, Some(clean.clone())),
        ],
        other => unreachable!("no such fault {other}"),
    };
    for (data, expected) in want {
        assert_eq!(status(data), expected, "{fault}: sample {data}:\n{output}");
    }
}

// GitHub #7383.
/// A declarative `ExecutableNode` with a protected subscription, receiving
/// `/chatter` as E2E companion frames, sees each frame the subscription
/// refuses as its own callback (`ctx.refusal()`, no message) in its place
/// among the messages: the talker breaks the frames for data 10, 12, 14 and
/// 16 four different ways and sends the odd data intact, so the callbacks for
/// data 9 to 17 must alternate exactly, with each refusal's reason and count.
#[rstest]
fn a_declarative_node_sees_refused_companion_frames_in_order(zenohd_unique: ZenohRouter) {
    use std::process::Command;
    require_zenohd();
    let listener_path =
        build_native_declarative_safety_listener().require("declarative-safety-listener");
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_COMPANION_DATA_ID", "257")
        .env("RUST_LOG", "info");
    refused_companion_frames_arrive_in_order(&zenohd_unique, listener_cmd, "declarative", false);
}

// GitHub #7556 follow-up (NROS-0067).
/// A PLAIN subscription on a companion topic, on an image whose row warns
/// (the default off a safety image): it is created with one warning naming
/// the topic and the safety form, and its callback is handed the intact
/// frames' messages only. The four broken frames are refused by the backend,
/// logged (the first, then every 64th) and never reach the callback, which is
/// not told they existed; nor does the replayed frame 17 (data 18), which is
/// withheld as repeated.
#[rstest]
fn a_plain_subscription_on_a_companion_topic_gets_verified_payloads_only(
    zenohd_unique: ZenohRouter,
) {
    use std::process::Command;
    require_zenohd();
    let listener_path =
        build_native_declarative_safety_listener().require("declarative-safety-listener");
    let talker_path = build_native_e2e_fault_talker().require("e2e fault talker");
    let locator = zenohd_unique.locator();
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_COMPANION_DATA_ID", "257")
        .env("NROS_COMPANION_PLAIN", "warn")
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "plain-companion-listener")
        .expect("start the plain listener");
    // The warning is logged as the subscription is created, before the
    // ready line, so it is in this first read and not the second.
    let startup = listener
        .wait_for_output_pattern(
            nros_tests::output::SAFETY_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("the plain listener did not start: {e:?}"));
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .arg("companion")
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "e2e-companion-talker")
        .expect("start the companion talker");
    // Data 18 is a replay of 17, which a plain subscription is not handed
    // (GitHub #7719); 19 is the next message it is.
    let output = listener
        .wait_for_output_pattern("data=19 ", Duration::from_secs(30))
        .unwrap_or_else(|e| panic!("the plain listener did not receive data 19: {e:?}"));
    let output = format!("{startup}{output}");

    assert!(
        output.contains("NROS-0067: a plain subscription on /chatter")
            && output.contains("`_with_safety`"),
        "one warning names the topic and the safety form:\n{output}"
    );
    assert!(
        output.contains("E2E companion frame on '/chatter' not valid"),
        "the backend logs the frames that are not valid:\n{output}"
    );
    assert!(
        !output.contains("[SAFETY] REFUSED"),
        "a plain callback is never told about a refusal:\n{output}"
    );
    let received: Vec<i64> = output
        .lines()
        .filter_map(|l| {
            // A message line: `data=<n>` and the subscription's verdict.
            if !l.contains("NO-INTEGRITY") {
                return None;
            }
            let i = l.find("data=")? + "data=".len();
            l[i..].split_whitespace().next()?.parse().ok()
        })
        .collect();
    let from = received
        .iter()
        .position(|d| *d == 9)
        .unwrap_or_else(|| panic!("no message for data 9:\n{output}"));
    assert_eq!(
        received[from..].iter().take(6).copied().collect::<Vec<_>>(),
        [9, 11, 13, 15, 17, 19],
        "the intact frames' messages only, in order, and not the replay of 17:\n{output}"
    );
}

// GitHub #7556 follow-up (NROS-0067).
/// A plain subscription on a companion topic whose row denies it (a safety
/// image, or a subscriber that states `e2e: required`) is refused when the
/// image starts, and the log line names the topic, the code and the safety
/// form, so the boot failure explains itself.
#[rstest]
fn a_denied_plain_subscription_on_a_companion_topic_is_refused_at_boot(zenohd_unique: ZenohRouter) {
    use std::process::Command;
    require_zenohd();
    let listener_path =
        build_native_declarative_safety_listener().require("declarative-safety-listener");
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_COMPANION_DATA_ID", "257")
        .env("NROS_COMPANION_PLAIN", "deny")
        .env("NROS_LOCATOR", zenohd_unique.locator())
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "denied-plain-listener")
        .expect("start the plain listener");
    let output = listener
        .wait_for_output_pattern(
            "register declarative safety listener",
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("the denied registration was not reported: {e:?}"));
    assert!(
        output.contains("NROS-0067: refused a plain subscription on /chatter")
            && output.contains("`_with_safety`"),
        "the refusal names the topic, the code and the safety form:\n{output}"
    );
    assert!(
        !output.contains("Plain subscriber created"),
        "nothing was created:\n{output}"
    );
}

// GitHub #7573.
/// An image whose contract states a requested deadline on `/chatter` and a
/// reaction detected by it (`on_violation` with `mechanism: qos`) keeps the
/// deadline itself, with nothing registered in the node's code. While the
/// 1 Hz talker runs, the 1.5 s deadline holds; once the talker is stopped the
/// reaction runs, with the first missed period counted, no later than the
/// deadline after the last message plus a margin for the take and the job.
#[rstest]
fn a_contract_deadline_reacts_when_its_topic_goes_silent(zenohd_unique: ZenohRouter) {
    use std::{process::Command, time::Instant};
    require_zenohd();
    let listener_path =
        build_native_workspace_rust_deadline_entry().require("deadline listener image");
    let talker_path = nros_tests::fixtures::build_native_talker().require("native talker");
    let locator = zenohd_unique.locator();
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "deadline-listener")
        .expect("start the deadline listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("the deadline listener did not start: {e:?}"));
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut talker =
        ManagedProcess::spawn_image(talker_cmd, "native-talker").expect("start the talker");
    // Three messages a second apart: the deadline is met while they flow. A
    // miss before the first one is the talker's start-up, not a fault.
    for i in 0..3 {
        let between = listener
            .wait_for_output_pattern(
                nros_tests::output::DEADLINE_LISTENER_RECEIVED_MARKER,
                Duration::from_secs(10),
            )
            .unwrap_or_else(|e| panic!("the listener received nothing: {e:?}"));
        assert!(
            i == 0 || !between.contains(nros_tests::output::DEADLINE_MISSED_MARKER),
            "a deadline missed while the talker ran:\n{between}"
        );
    }
    talker.kill();
    let stopped = Instant::now();
    let after = listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_MISSED_MARKER,
            Duration::from_secs(5),
        )
        .unwrap_or_else(|e| panic!("no reaction after the talker stopped: {e:?}"));
    let waited = stopped.elapsed();
    assert!(
        waited <= Duration::from_millis(1500 + 500),
        "the reaction ran {waited:?} after the talker stopped, past the 1.5 s deadline \
         plus the margin:\n{after}"
    );
    assert!(
        after.contains("change=1"),
        "the first silent period, counted once:\n{after}"
    );
}

// GitHub #7582.
/// The same contract on the C and C++ roads: an image whose contract states a
/// requested deadline on `/chatter` and a reaction detected by it keeps the
/// deadline in the executor, and the subscriber's own handler (C:
/// `rclc_executor_add_subscription_deadline`; C++: rclcpp's
/// `deadline_callback`, a member call) runs once the talker is stopped, with
/// the first missed period counted, no later than the deadline after the last
/// message plus a margin.
#[rstest]
#[case::c("c")]
#[case::cpp("cpp")]
fn a_c_or_cpp_subscription_deadline_reacts_when_its_topic_goes_silent(
    zenohd_unique: ZenohRouter,
    #[case] lang: &str,
) {
    use std::process::Command;
    require_zenohd();
    let listener_path = match lang {
        "c" => build_native_workspace_c_deadline_entry().require("C deadline listener image"),
        _ => build_native_workspace_cpp_deadline_entry().require("C++ deadline listener image"),
    };
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", zenohd_unique.locator())
        .env("RUST_LOG", "info");
    deadline_reacts_when_the_talker_stops(&zenohd_unique, listener_cmd, lang);
}

// GitHub #7789.
/// A Rust listener installed by a generated C++ entry, whose requested
/// deadline on `/chatter` comes from a launch parameter
/// (4 s, set in `cpp_entry_param_deadline.launch.xml`): the entry hands the node its `qos_overrides.*` table
/// across the install seam, and once the talker stops the reaction runs at
/// the PARAMETER's deadline. The last message is at most a talker period
/// (1 s) before the stop, so the reaction lands in [3 s, 4.5 s]: a 1.5 s
/// deadline, or none, would fall outside it.
#[rstest]
fn a_cpp_entry_hands_its_rust_node_a_parameter_sourced_deadline(zenohd_unique: ZenohRouter) {
    use std::{process::Command, time::Instant};
    require_zenohd();
    let listener_path = build_native_workspace_cpp_entry_param_deadline()
        .require("cpp entry with a Rust deadline listener");
    let talker_path = nros_tests::fixtures::build_native_talker().require("native talker");
    let locator = zenohd_unique.locator();
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "cpp-entry-rust-deadline")
        .expect("start the listener image");
    listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("the deadline listener did not start: {e:?}"));
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut talker =
        ManagedProcess::spawn_image(talker_cmd, "native-talker").expect("start the talker");
    for i in 0..3 {
        let between = listener
            .wait_for_output_pattern(
                nros_tests::output::DEADLINE_LISTENER_RECEIVED_MARKER,
                Duration::from_secs(10),
            )
            .unwrap_or_else(|e| panic!("the listener received nothing: {e:?}"));
        assert!(
            i == 0 || !between.contains(nros_tests::output::DEADLINE_MISSED_MARKER),
            "a deadline missed while the talker ran:\n{between}"
        );
    }
    talker.kill();
    let stopped = Instant::now();
    let after = listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_MISSED_MARKER,
            Duration::from_secs(8),
        )
        .unwrap_or_else(|e| panic!("no reaction after the talker stopped: {e:?}"));
    let waited = stopped.elapsed();
    assert!(
        waited >= Duration::from_millis(3000),
        "the reaction ran {waited:?} after the talker stopped, before the 4 s \
         parameter deadline could expire:\n{after}"
    );
    assert!(
        waited <= Duration::from_millis(4000 + 500),
        "the reaction ran {waited:?} after the talker stopped, past the 4 s parameter \
         deadline plus the margin:\n{after}"
    );
    assert!(
        after.contains("change=1"),
        "the first silent period, counted once:\n{after}"
    );
}

// GitHub #7789.
/// The same image, asked from outside: a stock ROS 2 peer reads the deadline
/// the Rust listener's `/chatter` subscription ADVERTISES, and it is the
/// override table's 4 s.
///
/// The reaction test above cannot tell whether the table arrived: the
/// reaction is armed from the contract's own deadline rows, and the build
/// refuses a `qos_overrides.*` parameter that disagrees with the contract
/// (NROS-0049), so no image can make the two sources differ. The subscription's
/// RMW profile is different. The listener's code asks for the default QoS (no
/// deadline), and the only thing that folds a deadline into it before the
/// subscription is created is the node's override table. The zenoh backend
/// writes the created profile into the liveliness token, which is what
/// `ros2 topic info --verbose` prints. So a dropped table advertises
/// `Deadline: Infinite`, and an arrived one advertises 4 s.
#[rstest]
fn a_cpp_entry_hands_its_rust_node_the_qos_override_table(zenohd_unique: ZenohRouter) {
    use std::process::Command;
    require_zenohd();
    nros_tests::ros2::require_ros2();
    let listener_path = build_native_workspace_cpp_entry_param_deadline()
        .require("cpp entry with a Rust deadline listener");
    let locator = zenohd_unique.locator();
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "cpp-entry-rust-deadline")
        .expect("start the listener image");
    listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("the deadline listener did not start: {e:?}"));

    // Polled, not asked once (issue 0761); selected by node (issue 0690).
    const DISCOVERY_BUDGET: Duration = Duration::from_secs(20);
    let (report, found) = nros_tests::ros2::await_topic_endpoints(
        &locator,
        nros_tests::ros2::DEFAULT_ROS_DISTRO,
        "/chatter",
        &[("SUBSCRIPTION", "deadline_listener")],
        DISCOVERY_BUDGET,
    )
    .unwrap_or_else(|e| {
        listener.kill();
        panic!("ros2 topic info failed: {e}")
    });
    listener.kill();
    let subscription = match found[0].as_slice() {
        [e] => e.block.clone(),
        [] => panic!(
            "ros2 did not discover the subscription of `deadline_listener` on /chatter \
             within {}s:\n{report}",
            DISCOVERY_BUDGET.as_secs()
        ),
        many => panic!(
            "{} subscriptions named `deadline_listener` on /chatter: another image is in \
             this graph (issue 0690):\n{report}",
            many.len()
        ),
    };
    let deadline = subscription
        .lines()
        .find_map(|l| l.trim().strip_prefix("Deadline:"))
        .map(str::trim)
        .unwrap_or_else(|| {
            panic!("the subscription's profile states no deadline:\n{subscription}")
        });
    assert_ne!(
        deadline, "Infinite",
        "the subscription runs the code's default QoS: the override table the C++ entry \
         passes did not reach the Rust node:\n{subscription}"
    );
    assert!(
        deadline == "4 seconds" || deadline.starts_with("4000000000 nanoseconds"),
        "the subscription advertises deadline `{deadline}`, not the 4 s the override table \
         carries:\n{subscription}"
    );
}

/// Start `listener_cmd`, run the 1 Hz talker for three messages, stop it, and
/// time the listener's reaction against the 1.5 s deadline plus a margin.
fn deadline_reacts_when_the_talker_stops(
    zenohd_unique: &ZenohRouter,
    listener_cmd: std::process::Command,
    label: &str,
) {
    use std::{process::Command, time::Instant};
    let talker_path = nros_tests::fixtures::build_native_talker().require("native talker");
    let locator = zenohd_unique.locator();
    let mut listener = ManagedProcess::spawn_image(listener_cmd, format!("{label}-deadline"))
        .expect("start the deadline listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("{label}: the deadline listener did not start: {e:?}"));
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut talker =
        ManagedProcess::spawn_image(talker_cmd, "native-talker").expect("start the talker");
    // Three messages a second apart: the deadline is met while they flow. A
    // miss before the first one is the talker's start-up, not a fault.
    for i in 0..3 {
        let between = listener
            .wait_for_output_pattern(
                nros_tests::output::DEADLINE_LISTENER_RECEIVED_MARKER,
                Duration::from_secs(10),
            )
            .unwrap_or_else(|e| panic!("{label}: the listener received nothing: {e:?}"));
        assert!(
            i == 0 || !between.contains(nros_tests::output::DEADLINE_MISSED_MARKER),
            "{label}: a deadline missed while the talker ran:\n{between}"
        );
    }
    talker.kill();
    let stopped = Instant::now();
    let after = listener
        .wait_for_output_pattern(
            nros_tests::output::DEADLINE_MISSED_MARKER,
            Duration::from_secs(5),
        )
        .unwrap_or_else(|e| panic!("{label}: no reaction after the talker stopped: {e:?}"));
    let waited = stopped.elapsed();
    assert!(
        waited <= Duration::from_millis(1500 + 500),
        "{label}: the reaction ran {waited:?} after the talker stopped, past the 1.5 s \
         deadline plus the margin:\n{after}"
    );
    assert!(
        after.contains("change=1"),
        "{label}: the first silent period, counted once:\n{after}"
    );
}

// GitHub #7556.
/// A mixed C++/Rust image built by a generated C++ entry, whose contract
/// carries /chatter as E2E companion frames (Data ID 0x0101), installs the
/// companion table from that contract with no table call in any source: its
/// Rust node's `_with_safety` subscription must hand over the intact frames'
/// messages and see each of the four broken frames as a refusal, with its
/// reason and count, in its place among the messages for data 9 to 17. No
/// `NROS_COMPANION_DATA_ID` is set; only the generated table can make it pass.
/// Its fault hook then reports the replay of frame 17 as judged repeated.
#[rstest]
fn a_generated_cpp_entry_installs_its_contract_companion_table(zenohd_unique: ZenohRouter) {
    use std::process::Command;
    require_zenohd();
    let entry = build_native_workspace_cpp_companion_entry().require("cpp companion entry");
    let mut listener_cmd = Command::new(entry);
    listener_cmd.env("RUST_LOG", "info");
    refused_companion_frames_arrive_in_order(
        &zenohd_unique,
        listener_cmd,
        "generated-cpp-entry",
        true,
    );
}

// GitHub #7385.
/// The C and C++ companion tables and fault callbacks, against real frames:
/// each listener lists `/chatter` (Data ID 0x0101) in its language's
/// companion table and registers a fault callback, and its validated callback
/// subscription must hand over the intact frames' messages and report the
/// four broken frames to the fault callback, each with its reason and count,
/// in their places among the messages for data 9 to 17; the fault callback
/// then reports the replay of frame 17 as judged repeated, with the Data ID.
#[rstest]
#[case::c("c")]
#[case::cpp("cpp")]
fn c_and_cpp_listeners_see_refused_companion_frames_in_order(
    zenohd_unique: ZenohRouter,
    #[case] lang: &str,
) {
    use std::process::Command;
    require_zenohd();
    let listener_path = match lang {
        "c" => build_c_companion_listener().require("c companion listener"),
        "cpp" => build_cpp_companion_listener().require("cpp companion listener"),
        other => unreachable!("no {other} companion listener"),
    };
    refused_companion_frames_arrive_in_order(
        &zenohd_unique,
        Command::new(listener_path),
        lang,
        true,
    );
}

// GitHub #7351.
/// The C companion listener over Cyclone DDS, against the same frames sent
/// over Cyclone: the backend refuses a companion subscription, so the cffi
/// layer above it opens the companion topic as an ordinary subscription and
/// verifies each frame. Each broken frame must still be refused at exactly
/// its place among the messages for data 9 to 17, and the replay of frame 17
/// reported as judged repeated.
#[test]
fn c_listener_over_cyclonedds_sees_refused_companion_frames_in_order() {
    use std::process::Command;
    let listener_path = build_c_companion_listener_cyclonedds().require("c companion listener");
    let talker_path =
        build_native_e2e_companion_talker_cyclonedds().require("e2e companion talker");
    let domain = nros_tests::unique_ros_domain_id().to_string();
    let mut listener_cmd = Command::new(listener_path);
    let mut talker_cmd = Command::new(talker_path);
    for cmd in [&mut listener_cmd, &mut talker_cmd] {
        cmd.env("ROS_DOMAIN_ID", &domain);
        nros_tests::dds_isolation::apply_to_command(cmd);
    }
    companion_frames_in_order(listener_cmd, talker_cmd, "c-cyclonedds", true);
}

/// Start `listener_cmd` and `e2e-fault-talker companion` on `router`, and
/// assert the listener's callbacks for data 9 to 17: each intact frame's
/// message, and each broken frame's refusal with its reason and count, in
/// arrival order. Every listener prints the same two line shapes.
fn refused_companion_frames_arrive_in_order(
    router: &ZenohRouter,
    mut listener_cmd: std::process::Command,
    what: &str,
    sink: bool,
) {
    use std::process::Command;
    let talker_path = build_native_e2e_fault_talker().require("e2e fault talker");
    let locator = router.locator();
    listener_cmd.env("NROS_LOCATOR", &locator);
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd.env("NROS_LOCATOR", &locator);
    companion_frames_in_order(listener_cmd, talker_cmd, what, sink);
}

/// Start `listener_cmd`, then `talker_cmd companion` (both already pointed at
/// one bus), and assert the listener's callbacks for data 9 to 17 as
/// [`refused_companion_frames_arrive_in_order`] describes.
fn companion_frames_in_order(
    listener_cmd: std::process::Command,
    mut talker_cmd: std::process::Command,
    what: &str,
    sink: bool,
) {
    let mut listener =
        ManagedProcess::spawn_image(listener_cmd, format!("{what}-companion-listener"))
            .expect("start the companion listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::SAFETY_LISTENER_READY_MARKER,
            Duration::from_secs(10),
        )
        .unwrap_or_else(|e| panic!("[{what}] companion listener did not start: {e:?}"));
    talker_cmd.arg("companion").env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "e2e-companion-talker")
        .expect("start the companion talker");

    let output = listener
        .wait_for_output_pattern("data=17 ", Duration::from_secs(30))
        .unwrap_or_else(|e| panic!("[{what}] the listener did not receive data 17: {e:?}"));
    // The callbacks in order, each a message's data or a refusal's text.
    let events: Vec<String> = output
        .lines()
        .filter_map(|line| {
            if let Some(i) = line.find("[SAFETY] REFUSED ") {
                return Some(line[i + "[SAFETY] REFUSED ".len()..].trim().to_string());
            }
            safety_line(line)
                .map(|(data, gap, dup, crc)| format!("data={data} gap={gap} dup={dup} crc={crc}"))
        })
        .collect();
    let from = events
        .iter()
        .position(|e| e.starts_with("data=9 "))
        .unwrap_or_else(|| panic!("[{what}] no callback for data 9:\n{output}"));
    let want = [
        "data=9 gap=0 dup=false crc=ok",
        "topic=/chatter reason=ShortHeader { received: 5 } refused=1",
        "data=11 gap=0 dup=false crc=ok",
        "topic=/chatter reason=LengthMismatch { declared: 8, received: 7 } refused=2",
        "data=13 gap=0 dup=false crc=ok",
        "topic=/chatter reason=CrcMismatch refused=3",
        "data=15 gap=0 dup=false crc=ok",
        "topic=/chatter reason=WrongDataId { carried: 258, expected: 257 } refused=4",
        "data=17 gap=0 dup=false crc=ok",
    ];
    let got: Vec<&str> = events[from..]
        .iter()
        .take(want.len())
        .map(String::as_str)
        .collect();
    assert_eq!(
        got, want,
        "[{what}] the callbacks for data 9 to 17, in order:\n{output}"
    );
    if sink {
        assert_sink_reports_the_replay(&mut listener, what);
    }
}

/// GitHub #7719 -- the listener's image-wide fault hook prints one
/// `[E2E-SINK]` line for data 18, frame 17 replayed: judged repeated, handed
/// to the safety subscription (not withheld), with the Data ID, and fifth of
/// the frames reported, so the four refusals before it were reported too.
fn assert_sink_reports_the_replay(listener: &mut ManagedProcess, what: &str) {
    let want = "[E2E-SINK] topic=/chatter data_id=257 judged lost=0 repeated=true late=false \
                publisher_changed=false withheld=false reported=5";
    let output = listener
        .wait_for_output_pattern(
            "[E2E-SINK] topic=/chatter data_id=257 judged",
            Duration::from_secs(30),
        )
        .unwrap_or_else(|e| panic!("[{what}] the fault hook did not report the replay: {e:?}"));
    let judged: Vec<&str> = output
        .lines()
        .filter_map(|l| l.find("[E2E-SINK]").map(|i| l[i..].trim()))
        .filter(|l| l.contains(" judged "))
        .collect();
    assert_eq!(
        judged,
        [want],
        "[{what}] the replay is the one judged report:\n{output}"
    );
}

/// RFC-0051 §7c (phase-511) — the cases this file runs are exactly the
/// Runtime cells `matrix::consumer_of` assigns to it. Fixture-free: a cell
/// added, retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::Safety,
        &[
            (P::Linux, L::Rust, R::Zenoh, W::Safety, K::Example),
            (P::Linux, L::C, R::Zenoh, W::Safety, K::Example),
            (P::Linux, L::Cpp, R::Zenoh, W::Safety, K::Example),
            (P::Linux, L::C, R::Cyclonedds, W::Safety, K::Example),
        ],
    );
}
