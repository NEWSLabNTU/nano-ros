//! C XRCE-DDS API integration tests
//!
//! Tests the C examples (c-xrce-talker, c-xrce-listener) prebuilt with
//! CMake using the XRCE-DDS backend. `just linux build-fixtures` stages
//! them under `examples/linux/c/{talker,listener}/build-xrce/`; test
//! bodies only resolve and execute those binaries.
//!
//! Prerequisites:
//!   just build-xrce-agent   # Build the Micro-XRCE-DDS Agent from source
//!   just linux build-fixtures  # Prebuild C XRCE example binaries

use nros_tests::{
    count_pattern,
    fixtures::{
        ManagedProcess, Rmw, XrceAgent, c_xrce_listener_binary, c_xrce_talker_binary,
        require_cmake, require_xrce_agent, wait_for_xrce_client_ready,
    },
};
use rstest::rstest;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// The C talker's timer period (`rclc_timer_init_default(..., 1000000000ULL,
/// ...)` in examples/linux/c/talker/src/native_c_talker/src/main.c). Its
/// first `Publishing:` line is the first timer callback, so it cannot come
/// sooner than this after the process starts: the LOWER bound of the start.
///
/// Issue 3126 — the UPPER bound is not a number here. Each wait below ends on
/// the client's own readiness edge through [`wait_for_xrce_client_ready`]
/// (issue 3071): a dead Agent or an exited client fails at once and names its
/// stage, and only a client that reports nothing at all is cut off, by that
/// helper's 45 s watchdog. Measured 2026-12-05 (aarch64): spawn to first
/// publish 1.12 s solo, 1.18 s with the talker and Agent on one CPU shared
/// with 8 busy loops, 1.29 s with the Agent alone starved; pausing the Agent
/// for 3 s after its session opened delayed no publish. The nightly that
/// failed had a 5 s budget and a 4.5 s green run beside it: a budget the
/// lane's own load could cross, which this replaces.
const TALKER_PERIOD: Duration = Duration::from_secs(1);

/// The image's command. It runs line-buffered — `stdbuf -oL -eL`, stated as
/// the plan's `prefix` ([`nros_tests::run::LINE_BUFFERED`]) at the spawn —
/// because C's `printf` fully-buffers when stdout is a pipe, which breaks
/// `wait_for_output_pattern`.
fn image_command(binary: &Path) -> Command {
    Command::new(binary)
}

// =============================================================================
// (Phase 182.3) `test_c_xrce_{talker,listener}_builds` removed — they only
// asserted the C XRCE fixtures compiled, covered by `build-all` + the C XRCE
// runtime tests below (which build the same binaries via the shared
// `build_c_xrce_*` resolvers).
// =============================================================================

// =============================================================================
// Startup Tests
// =============================================================================

#[rstest]
fn test_c_xrce_talker_starts(c_xrce_talker_binary: PathBuf) {
    require_xrce_agent();

    require_cmake();

    let mut agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();

    let mut cmd = image_command(&c_xrce_talker_binary);
    cmd.env("NROS_LOCATOR", &addr);
    let started = Instant::now();
    let mut talker =
        ManagedProcess::spawn_image_with(cmd, nros_tests::run::LINE_BUFFERED, "c-xrce-talker")
            .expect("Failed to start c-xrce-talker");

    // Phase-277 W5.C1 slimmed linux/c/talker to the official-demo shape,
    // which dropped the "Support initialized" print — the publish line is
    // the talker's started-marker now (also proves the timer fired).
    let output = wait_for_xrce_client_ready(
        &mut talker,
        &mut agent,
        nros_tests::output::TALKER_PAYLOAD_PREFIX,
    )
    .expect("C XRCE talker did not initialize");
    let first_publish = started.elapsed();

    eprintln!("C XRCE talker output ({first_publish:?} to the first publish):\n{output}");

    // The first publish is the first timer callback: never before one period.
    assert!(
        first_publish >= TALKER_PERIOD,
        "the C XRCE talker published {first_publish:?} after it started, sooner than its \
         {TALKER_PERIOD:?} timer period allows.\nOutput:\n{output}"
    );

    assert!(
        output.contains(nros_tests::output::TALKER_PAYLOAD_PREFIX),
        "C XRCE talker failed to initialize.\nOutput:\n{}",
        output
    );
}

#[rstest]
fn test_c_xrce_listener_starts(c_xrce_listener_binary: PathBuf) {
    require_xrce_agent();

    require_cmake();

    let mut agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();

    let mut cmd = image_command(&c_xrce_listener_binary);
    cmd.env("NROS_LOCATOR", &addr);
    let mut listener =
        ManagedProcess::spawn_image_with(cmd, nros_tests::run::LINE_BUFFERED, "c-xrce-listener")
            .expect("Failed to start c-xrce-listener");

    // Issue 3126 — the listener's readiness edge, not a 5 s guess (see TALKER_PERIOD).
    let output = wait_for_xrce_client_ready(
        &mut listener,
        &mut agent,
        nros_tests::output::LISTENER_READY_MARKER,
    )
    .expect("C XRCE listener did not initialize");

    eprintln!("C XRCE listener output:\n{}", output);

    assert!(
        output.contains(nros_tests::output::LISTENER_READY_MARKER),
        "C XRCE listener failed to initialize.\nOutput:\n{}",
        output
    );
}

// =============================================================================
// Communication Tests
// =============================================================================

#[rstest]
fn test_c_xrce_talker_listener_communication(
    c_xrce_talker_binary: PathBuf,
    c_xrce_listener_binary: PathBuf,
) {
    require_xrce_agent();

    require_cmake();

    let mut agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();

    // Start listener first (subscribe before publishing)
    let mut listener_cmd = image_command(&c_xrce_listener_binary);
    listener_cmd.env("NROS_LOCATOR", &addr);
    let mut listener = ManagedProcess::spawn_image_with(
        listener_cmd,
        nros_tests::run::LINE_BUFFERED,
        "c-xrce-listener",
    )
    .expect("Failed to start c-xrce-listener");

    // Issue 3126 — each side's own readiness edge, not a 5 s guess.
    let init_output = wait_for_xrce_client_ready(
        &mut listener,
        &mut agent,
        nros_tests::output::LISTENER_READY_MARKER,
    )
    .expect("C XRCE listener did not initialize");
    eprintln!("C XRCE listener initialized:\n{}", init_output);

    // Start talker
    let mut talker_cmd = image_command(&c_xrce_talker_binary);
    talker_cmd.env("NROS_LOCATOR", &addr);
    let mut talker = ManagedProcess::spawn_image_with(
        talker_cmd,
        nros_tests::run::LINE_BUFFERED,
        "c-xrce-talker",
    )
    .expect("Failed to start c-xrce-talker");
    wait_for_xrce_client_ready(
        &mut talker,
        &mut agent,
        nros_tests::output::TALKER_PAYLOAD_PREFIX,
    )
    .expect("C XRCE talker did not initialize");

    // Both sides are up, so what is left is delivery: three samples at the
    // talker's period, with the start-up already behind it.
    let message_output = listener
        .wait_for_output_count(
            nros_tests::output::LISTENER_LOG_PREFIX,
            3,
            Duration::from_secs(12),
        )
        .expect("C XRCE listener did not receive 3 messages");
    let listener_output = format!("{init_output}{message_output}");

    talker.kill();

    eprintln!("C XRCE listener output:\n{}", listener_output);

    // Verify initialization
    assert!(
        listener_output.contains(nros_tests::output::LISTENER_READY_MARKER),
        "C XRCE listener failed to initialize.\nOutput:\n{}",
        listener_output
    );

    // Verify message reception (expect at least 3 messages)
    let received_count = count_pattern(&listener_output, nros_tests::output::LISTENER_LOG_PREFIX);
    eprintln!("C XRCE listener received {} messages", received_count);

    assert!(
        received_count >= 3,
        "Expected at least 3 messages, got {}.\nOutput:\n{}",
        received_count,
        listener_output
    );
}

// =============================================================================
// Native C XRCE service + action E2E (Phase 183.2)
//
// The C XRCE examples ship 6 cases but only pub/sub had an e2e
// (`test_c_xrce_talker_listener_communication`). These add the service
// request/response + action goal/feedback/result roundtrips, mirroring the
// Rust `tests/xrce.rs` service/action tests but driving the C `build-xrce/`
// binaries against a unique XRCE Agent. Binaries are prebuilt by
// `just linux build-fixtures`; an unmet precondition when absent.
// =============================================================================

/// Resolve a native C XRCE example binary (prebuilt), or skip.
fn nano_c_xrce(case: &str, _binary: &str) -> PathBuf {
    nros_tests::fixtures::linux_pair_image("c", case, Rmw::Xrce).unwrap_or_else(|e| {
        nros_tests::unmet!(
            "linux/c/{case} xrce fixture not prebuilt (run `just linux build-fixtures`): {e:?}"
        )
    })
}

/// C XRCE service server ↔ client (AddTwoInts roundtrip).
#[test]
fn test_c_xrce_service_request_response() {
    require_xrce_agent();
    require_cmake();
    let mut agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();

    let server_bin = nano_c_xrce("service-server", "c_service_server");
    let mut server_cmd = image_command(&server_bin);
    server_cmd.env("NROS_LOCATOR", &addr);
    let mut server = ManagedProcess::spawn_image_with(
        server_cmd,
        nros_tests::run::LINE_BUFFERED,
        "c-xrce-service-server",
    )
    .expect("start c-xrce-service-server");
    // Issue 3126 — the server's readiness edge. This was a discarded 15 s
    // wait, so a server that never came up went on to a client timeout.
    wait_for_xrce_client_ready(
        &mut server,
        &mut agent,
        nros_tests::output::SERVICE_SERVER_READY_MARKER,
    )
    .expect("C XRCE service server did not initialize");

    let client_bin = nano_c_xrce("service-client", "c_service_client");
    let mut client_cmd = image_command(&client_bin);
    client_cmd.env("NROS_LOCATOR", &addr);
    let mut client = ManagedProcess::spawn_image_with(
        client_cmd,
        nros_tests::run::LINE_BUFFERED,
        "c-xrce-service-client",
    )
    .expect("start c-xrce-service-client");

    let client_output = client.collect_until(
        nros_tests::output::SERVICE_RESULT_PREFIX,
        Duration::from_secs(20),
    );
    std::thread::sleep(Duration::from_millis(500));
    let server_output = server.collect_until(
        nros_tests::output::SERVICE_INCOMING_REQUEST_MARKER,
        Duration::from_secs(2),
    );
    client.kill();
    server.kill();
    drop(agent);

    eprintln!("C XRCE service client:\n{client_output}\n--- server ---\n{server_output}");
    let calls = count_pattern(&client_output, nros_tests::output::SERVICE_RESULT_PREFIX);
    let handled = count_pattern(
        &server_output,
        nros_tests::output::SERVICE_INCOMING_REQUEST_MARKER,
    );
    assert!(
        calls >= 1 || handled >= 1,
        "C XRCE service roundtrip produced no calls/requests.\nclient:\n{client_output}\nserver:\n{server_output}"
    );
}

/// C XRCE action server ↔ client (Fibonacci goal → feedback → result).
#[test]
fn test_c_xrce_action_fibonacci() {
    require_xrce_agent();
    require_cmake();
    let mut agent = XrceAgent::start_unique().expect("Failed to start XRCE Agent");
    let addr = agent.addr();

    let server_bin = nano_c_xrce("action-server", "c_action_server");
    let mut server_cmd = image_command(&server_bin);
    server_cmd.env("NROS_LOCATOR", &addr);
    let mut server = ManagedProcess::spawn_image_with(
        server_cmd,
        nros_tests::run::LINE_BUFFERED,
        "c-xrce-action-server",
    )
    .expect("start c-xrce-action-server");
    // Issue 3126 — the server's readiness edge. This was a discarded 15 s
    // wait, so a server that never came up went on to a client timeout.
    wait_for_xrce_client_ready(
        &mut server,
        &mut agent,
        nros_tests::output::ACTION_SERVER_READY_MARKER,
    )
    .expect("C XRCE action server did not initialize");

    let client_bin = nano_c_xrce("action-client", "c_action_client");
    let mut client_cmd = image_command(&client_bin);
    client_cmd.env("NROS_LOCATOR", &addr);
    let mut client = ManagedProcess::spawn_image_with(
        client_cmd,
        nros_tests::run::LINE_BUFFERED,
        "c-xrce-action-client",
    )
    .expect("start c-xrce-action-client");

    let client_output = client.collect_until(
        nros_tests::output::ACTION_RESULT_PREFIX,
        Duration::from_secs(20),
    );
    std::thread::sleep(Duration::from_millis(500));
    let server_output = server.collect_until("Received goal request", Duration::from_secs(2));
    client.kill();
    server.kill();
    drop(agent);

    eprintln!("C XRCE action client:\n{client_output}\n--- server ---\n{server_output}");
    assert!(
        client_output.contains("Goal accepted"),
        "C XRCE action client: goal not accepted.\n{client_output}"
    );
    assert!(
        client_output.contains(nros_tests::output::ACTION_RESULT_PREFIX)
            || server_output.contains("Received goal request"),
        "C XRCE action did not reach a result.\nclient:\n{client_output}\nserver:\n{server_output}"
    );
}
