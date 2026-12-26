//! Shared output validation utilities for integration tests.
//!
//! All nano-ros standalone examples match the official ROS 2 demo wording
//! (phase-277 W4 chatter, W5 service/action):
//! - Talker: `"Publishing: 'Hello World: N'"`
//! - Listener: `"I heard: [Hello World: N]"`
//! - Service server: `"Incoming request"` + `"a: A b: B"`;
//!   client: `"Result of add_two_ints: N"`
//! - Action server: `"Received goal request with order N"`, `"Executing goal"`,
//!   `"Publish feedback"`, `"Goal succeeded"`; client: `"Sending goal"`,
//!   `"Goal accepted by server, waiting for result"`,
//!   `"Next number in sequence received: [...]"`, `"Result received: [...]"`
//!
//! This module provides `parse_*` functions to extract structured data from
//! process output, and `assert_*` convenience functions that panic with
//! diagnostic messages on failure.
//!
//! phase-277 W2.a — [`TALKER_LOG_PREFIX`] / [`LISTENER_LOG_PREFIX`] (plus the
//! [`talker_line`] / [`listener_line`] helpers) are the SINGLE source of truth
//! for the standalone talker/listener chatter wording. Every test that
//! asserts on the plain talker/listener example output (any platform / RMW /
//! language variant of `examples/*/talker` + `examples/*/listener`) should go
//! through these instead of hard-coding the wording, so a future wording flip
//! stays a one-file change. This does NOT apply to nodes with their own
//! wording (workspace feature packages like the QoS/lifecycle demos, bridge
//! forwarders, or purpose-built test bins) — see
//! `packages/testing/nros-tests/tests/*.rs` call sites for the per-test
//! rationale.

/// The talker (publisher) log-line prefix used by the standalone
/// talker/listener chatter examples (`"Publishing:"`, as in the official
/// ROS 2 demo `Publishing: 'Hello World: N'`).
pub const TALKER_LOG_PREFIX: &str = "Publishing:";

/// The listener (subscriber) log-line prefix used by the standalone
/// talker/listener chatter examples (`"I heard:"`, as in the official
/// ROS 2 demo `I heard: [Hello World: N]`).
pub const LISTENER_LOG_PREFIX: &str = "I heard:";

/// Readiness marker: the talker is considered alive once it prints its
/// first chatter line. phase-277 W4 dropped the separate
/// `"Publishing messages"` boot banner, so "talker up" == "it printed its
/// first `Publishing:` line". Kept as a distinct constant so call sites
/// that only need liveness (not a specific N) stay self-documenting.
pub const TALKER_READY_MARKER: &str = TALKER_LOG_PREFIX;

/// Readiness marker: the Rust chatter LISTENER is subscribed and ready.
///
/// `examples/linux/rust/listener` prints
/// `Subscriber created for topic: /chatter` once its subscription exists —
/// the line its own source names as the readiness gate.
///
/// Issue 0471: several suites (`qos`, `multi_node`, `safety_e2e`,
/// `nano2nano`) waited for the literal `"Waiting for"` instead, a banner this
/// binary does not print. That wait could never succeed, and NOTHING noticed,
/// because `wait_for_output_pattern` returned `Ok` on timeout as long as the
/// process had printed anything — which a starting listener always has. The
/// literal is exactly what the "use `output::*` constants, never literal
/// strings" rule exists to prevent (phase-277); this constant is the fix, and
/// the strict wait is what made the breakage visible.
pub const LISTENER_READY_MARKER: &str = "Subscriber created for topic:";

/// The line the patched XRCE Agent prints when it drops a sample whose DATA
/// submessage is over 65,535 bytes, instead of wedging the client's stream
/// (issue 2978).
pub const XRCE_AGENT_DROPPED_OVERSIZED: &str = "dropped a sample for client";

/// RFC-0071 D16 (phase-545 W3) — printed once by the out-of-tree `acme` RMW
/// backend (`fixtures/out-of-tree-rmw/src/acme_rmw`, its `PUBLISH_MARKER`) on
/// the first sample published THROUGH it, so a test can tell a sample that
/// went through `acme` from one that went straight to the zenoh backend it
/// delegates to.
pub const OUT_OF_TREE_RMW_PUBLISH_MARKER: &str = "acme rmw: publishing through backend acme";

/// The out-of-tree `acme` backend's own knob (RFC-0140 G6, phase-581 W3): its
/// build script reads `[image.<id>.knobs.acme] pool_slots` (the fixture states
/// 4) through `nros_knob_build::emit`, and the backend logs the value it was
/// built with beside [`OUT_OF_TREE_RMW_PUBLISH_MARKER`].
pub const OUT_OF_TREE_RMW_KNOB_MARKER: &str = "acme rmw: pool_slots = 4";

/// Readiness marker for the SAFETY chatter listener
/// (the `safety-chatter-listener` bin), which prints
/// `Safety subscriber created for topic: /chatter`.
///
/// Deliberately a separate constant rather than a prefix of
/// [`LISTENER_READY_MARKER`]: the safety binary spells it
/// `Safety subscriber` (lower-case `s`), so the plain listener's marker is
/// NOT a substring of it and matching one against the other would silently
/// never fire — the same failure mode issue 0471 exposed.
pub const SAFETY_LISTENER_READY_MARKER: &str = "Safety subscriber created for topic:";

// GitHub #7573.
/// The deadline listener (`rust_deadline_listener_pkg`) has created its
/// subscription.
pub const DEADLINE_LISTENER_READY_MARKER: &str = "Deadline subscriber created for topic:";

// GitHub #7573.
/// The deadline listener took a message on `/chatter`.
pub const DEADLINE_LISTENER_RECEIVED_MARKER: &str = "Received on /chatter";

// GitHub #7573.
/// The deadline listener's reaction ran: `/chatter`'s requested deadline was
/// missed. Followed by `total=<n> change=<n>`.
pub const DEADLINE_MISSED_MARKER: &str = "[DEADLINE] missed topic=/chatter";

/// Talker line WITH the opening payload quote — distinguishes a real
/// publish line from setup prose containing "Publishing" (phase-295 W2).
pub const TALKER_PAYLOAD_PREFIX: &str = "Publishing: '";

/// MessageInfo attachment trace (issue 0429). The zenoh publisher shim logs the
/// per-message MessageInfo it stamps into the wire attachment under `RUST_LOG=trace`
/// (`nros-rmw-zenoh/src/shim/publisher.rs`): `… with attachment: topic=/t, seq=N,
/// ts=…, gid=[..]`. This is the authoritative source of the sequence/GID a subscriber
/// then reads — the DEMO listener is slim and no longer traces the receive side, so
/// tests observe the values here. The line marker proves the attachment path fired.
pub const MESSAGE_INFO_ATTACHMENT_MARKER: &str = "with attachment:";
/// The publishing topic inside [`MESSAGE_INFO_ATTACHMENT_MARKER`] (`topic=/t,`).
/// Every node also publishes the stock `/parameter_events` and `/rosout`, each
/// with its own sequence and GID, so a per-publisher check selects its topic's
/// lines with [`message_info_trace_for_topic`].
pub const MESSAGE_INFO_TOPIC_PREFIX: &str = "topic=";

/// The text that starts the MessageInfo trace of one publisher on `topic`
/// (absolute name): `with attachment: topic=<topic>,`.
pub fn message_info_trace_for_topic(topic: &str) -> String {
    format!("{MESSAGE_INFO_ATTACHMENT_MARKER} {MESSAGE_INFO_TOPIC_PREFIX}{topic},")
}
/// The per-message sequence number inside [`MESSAGE_INFO_ATTACHMENT_MARKER`]
/// (`seq=N,`). Monotonic per publisher.
pub const MESSAGE_INFO_SEQ_PREFIX: &str = "seq=";
/// The publisher GID inside [`MESSAGE_INFO_ATTACHMENT_MARKER`] (`gid=[..]`).
/// Constant per publisher.
pub const MESSAGE_INFO_GID_PREFIX: &str = "gid=";

/// Pre-W4 Int32 chatter wording, retained by nodes OUTSIDE the phase-277 W4
/// demo-parity flip: the purpose-built fixture bins
/// (`packages/testing/nros-tests/bins/{param,safety,header}-chatter-*`,
/// `int32-sink`), the workspace demo packages
/// (`examples/workspaces/{rust,c,cpp,mixed,ws-*}`), and the nros-bench
/// stress bins. Tests that assert on THOSE outputs use these constants, so
/// the standalone-example constants above can evolve independently.
pub const INT32_TALKER_LOG_PREFIX: &str = "Published:";

/// See [`INT32_TALKER_LOG_PREFIX`] — the listener/sink side (`"Received:"`).
pub const INT32_LISTENER_LOG_PREFIX: &str = "Received:";

/// issue 1384 — `examples/linux/c/custom-platform` announcing the EAGER
/// publisher it created on an executor-bound node.
///
/// Its own constant because it is the only marker in the tree that proves an
/// eager `rclc_publisher_init_default` succeeded on a node from
/// `rclc_executor_node_init`. The demo prints it only after the `RCL_RET_OK`;
/// the failing shape prints [`CUSTOM_PLATFORM_PUBLISHER_FAILED_PREFIX`]
/// instead and used to exit 0 anyway.
pub const CUSTOM_PLATFORM_PUBLISHER_CREATED_PREFIX: &str = "Publisher created:";

/// The negative marker beside [`CUSTOM_PLATFORM_PUBLISHER_CREATED_PREFIX`].
///
/// Asserted as ABSENT, because "the success line never appeared" and "the
/// failure line appeared" are different verdicts and only the second one names
/// the return code.
pub const CUSTOM_PLATFORM_PUBLISHER_FAILED_PREFIX: &str = "Failed to init publisher:";

/// issue 2452 — `examples/linux/c/custom-transport-loopback` announcing its
/// link's callback counts, printed once the session has closed. Each count is
/// on its own line below it, named by [`CUSTOM_LINK_CALLBACKS`].
pub const CUSTOM_LINK_COUNTS_HEADER: &str = "custom link callback counts:";

/// The four `nros_transport_ops_t` callbacks, as the lines under
/// [`CUSTOM_LINK_COUNTS_HEADER`] name them (`  open:  1`).
pub const CUSTOM_LINK_CALLBACKS: [&str; 4] = ["open:", "write:", "read:", "close:"];

/// The count the image printed for `callback` (one of [`CUSTOM_LINK_CALLBACKS`])
/// under [`CUSTOM_LINK_COUNTS_HEADER`], or `None` when it printed none.
pub fn custom_link_count(output: &str, callback: &str) -> Option<u64> {
    let (_, counts) = output.split_once(CUSTOM_LINK_COUNTS_HEADER)?;
    counts
        .lines()
        .find_map(|l| l.trim().strip_prefix(callback))
        .and_then(|v| v.trim().parse().ok())
}

/// issue 0441 — the receive-side `MessageInfo` marker emitted by the
/// `message-info-observer` bin (`seq=<n> gid=<hex> ts=<t>`).
///
/// A constant rather than a literal for the reason this whole module exists:
/// the previous zero-copy assertion grepped `seq=` out of the listener EXAMPLE,
/// and when phase-277 slimmed that example to the two lines a ROS 2 demo prints
/// the test kept looking for a string nothing emitted any more. The observer is
/// now the one producer, and this is the one spelling of what it produces.
pub const MESSAGE_INFO_LOG_PREFIX: &str = "seq=";

/// Issue 2349 -- what `message-info-component` prints, at error level, for a
/// message whose callback found `CallbackCtx::message_info()` empty. The
/// test counts it as a failure. The bin's `main.rs` prints these exact words.
pub const MESSAGE_INFO_ABSENT: &str = "MessageInfo ABSENT";

/// issue 2088 — the per-request `ServiceInfo` line emitted by the
/// `service-info-server` bin
/// (`REQUEST_ID guid=<32 hex> seq=<client sequence number> a=<a> b=<b>`).
/// The bin is the one producer; it prints `REQUEST_ID ABSENT …` instead when
/// the backend reported no request id, which this prefix does not match.
pub const SERVICE_INFO_LOG_PREFIX: &str = "REQUEST_ID guid=";

/// issue 2136 — the per-reply `ServiceInfo` line emitted by the
/// `service-info-client` bin
/// (`RESPONSE_INFO guid=<32 hex> seq=<n> source_ts=<ns|absent> received_ts=<ns|absent> sum=<s>`).
/// The bin is the one producer; it prints `RESPONSE_INFO ABSENT …` instead when
/// the backend reported no request id, which this prefix does not match.
pub const RESPONSE_INFO_LOG_PREFIX: &str = "RESPONSE_INFO guid=";

/// issue 2136 — what the `service-info-client` bin prints after its last call.
pub const RESPONSE_INFO_DONE_MARKER: &str = "RESPONSE_INFO done";

/// issue 2163 — one line per sample the `constrained-link-probe` bin receives
/// (`CLP_RECEIVED <n>`).
pub const CLP_RECEIVED_PREFIX: &str = "CLP_RECEIVED ";

/// The constrained-link probe's receive time, beside each
/// [`CLP_RECEIVED_PREFIX`] line (`CLP_RECEIVED_AT <n> <unix ms>`; issue 2366).
pub const CLP_RECEIVED_AT_PREFIX: &str = "CLP_RECEIVED_AT ";

/// The constrained-link probe's publisher role, once per publish
/// (`CLP_PUBLISHED <n>`).
pub const CLP_PUBLISHED_PREFIX: &str = "CLP_PUBLISHED ";

/// issue 2163 — the probe's graph answer when graph discovery is compiled in
/// (`CLP_GRAPH_NODES <count>`).
pub const CLP_GRAPH_NODES_PREFIX: &str = "CLP_GRAPH_NODES ";

/// issue 2163 — the probe's graph answer when graph discovery is compiled out.
pub const CLP_GRAPH_UNSUPPORTED_MARKER: &str = "CLP_GRAPH_UNSUPPORTED";

/// issue 2163 — what the probe prints last.
pub const CLP_DONE_MARKER: &str = "CLP_DONE";

/// The constrained-link probe's subscription exists (`CLP_READY topic=...`).
pub const CLP_READY_MARKER: &str = "CLP_READY";

/// issue 2120 — the env var that picks the `service-info-server` bin's
/// service QoS (`default` | `best_effort`), so a stock peer can read back
/// what both endpoints were created with.
pub const SERVICE_INFO_SERVER_QOS_ENV: &str = "SERVICE_INFO_SERVER_QOS";

/// issues 0459 / 0460 — tell "produced output that LACKS marker X" apart from
/// "produced nothing at all", and say which.
///
/// A narrow assertion at the end of a chain names the last missing thing, so an
/// image that emitted nothing after its boot banner gets reported as, say, a
/// missing EDF marker — and the reader goes looking at the scheduler. Issue
/// 0459 was exactly that: the Zephyr C++ realtime entry produced four lines
/// total and the failure said `expected exactly 1 "nros: EDF deadline set
/// sched_task=", saw 0`. It is not a scheduling problem; it never reached sched task
/// startup. Issue 0460's message went further and blamed a subsystem
/// ("the embedded LAUNCH-entry runtime delivery did not work") from the
/// OBSERVER's silence, without showing the guest's output at all.
///
/// The signal is whether the nano-ros runtime ever spoke. Every runtime line
/// this project emits carries `nros` (`nros: …`, `[nros] …`, or a target of
/// `nros_*` under `env_logger`), so zero such lines means the image did not
/// reach application code and a missing application marker says nothing about
/// that marker.
///
/// Returns `None` when the runtime did speak — then a missing marker really is
/// about the marker, and the caller's own message is the right one.
pub fn runtime_silence_note(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.iter().any(|l| l.contains("nros")) {
        return None;
    }
    let tail = lines
        .iter()
        .rev()
        .take(3)
        .rev()
        .map(|l| format!("    {}", l.trim_end()))
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!(
        "NO RUNTIME OUTPUT: {} non-empty line(s), none from the nano-ros runtime.\n           The image did not reach application code, so a missing marker below is NOT \n           evidence about that marker — look between boot and the first `nros` line \n           (issues 0459, 0460).{}",
        lines.len(),
        if tail.is_empty() {
            String::new()
        } else {
            format!("\n  last line(s) seen:\n{tail}")
        }
    ))
}

/// The exact `int32-sink` / workspace-listener log line for value `n`
/// (`"Received: N"`).
pub fn int32_listener_line(n: impl std::fmt::Display) -> String {
    format!("{INT32_LISTENER_LOG_PREFIX} {n}")
}

/// The parameter values the `features` workspace's `param_talker` resolves to,
/// and the two WRONG values that each name a specific resolution rule.
///
/// `demo_bringup/system.toml` gives the node an inline `publish_period_ms` and a
/// LATER `params_files` entry whose `param_talker:` block sets 120 and whose
/// `/**:` block sets 999. ROS applies parameter sources in list order, and a
/// node's own block beats `/**` within a file, so the resolved value is 120.
///
/// These live here rather than in one test file because two suites assert on
/// them — `param_live_read_e2e` (the nros<->nros half) and `params`
/// (the `ros2 param set` reconfig half) — and they disagreed: the reconfig test
/// waited for 250, which is the value that means the params FILE was dropped.
/// It passed only while a stale resolver was dropping it (issue 0409), so the
/// test encoded the bug and turned RED when the bug was fixed. One constant, one
/// meaning.
pub mod param_talker {
    /// What the node must publish: the params-file value for its own block.
    pub const RESOLVED: i64 = 120;
    /// The inline value. Seeing it means source ORDERING was lost — an inline
    /// value beat a later param file (play_launch issue 0007).
    pub const ORDERING_LOST: i64 = 250;
    /// The `/**` value. Seeing it means within-file SPECIFICITY was lost — the
    /// wildcard block beat the node's own because it is written later.
    pub const SPECIFICITY_LOST: i64 = 999;
}

/// The exact Int32 fixture-talker log line for value `n` (`"Published: N"`).
pub fn int32_talker_line(n: impl std::fmt::Display) -> String {
    format!("{INT32_TALKER_LOG_PREFIX} {n}")
}

/// The boot line a NuttX QEMU image prints with the address the KERNEL gave
/// `eth0` (`nros-board-nuttx-qemu`'s `ETH0_REPORT_PREFIX`, read back with
/// `SIOCGIFADDR`). NuttX owns that interface (RFC-0109 D2); issue 2048 retired
/// the board's `SIOCSIFADDR` push, so this line is what proves the kernel's
/// own `defconfig` address is the one the session dials from.
pub const NUTTX_ETH0_REPORT: &str = "nros: eth0 ";

/// The IPv4 address on a [`NUTTX_ETH0_REPORT`] line, if `output` has one.
pub fn parse_nuttx_eth0(output: &str) -> Option<[u8; 4]> {
    let line = output.lines().find_map(|l| {
        l.find(NUTTX_ETH0_REPORT)
            .map(|i| &l[i + NUTTX_ETH0_REPORT.len()..])
    })?;
    let dotted = line.split_whitespace().next()?;
    let mut out = [0u8; 4];
    let mut parts = dotted.split('.');
    for b in &mut out {
        *b = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// NuttX's NSH prompt, which the shell prints when it is ready for the next
/// command (`nuttx_env_probe`'s kernel boots to it).
pub const NUTTX_NSH_PROMPT: &str = "nsh> ";

/// The prefix of every line the `nuttx_env_probe` fixture's NSH builtin
/// prints (`fixtures/nuttx-env-probe/app/nros_env_probe_main.c`), one per run.
pub const NUTTX_ENV_PROBE_PREFIX: &str = "nros_env_probe: ";

/// Why the boot-config ladder refuses a `ROS_DOMAIN_ID` that is not a number
/// (`BootConfigError::DomainIdParse`); the env probe prints the same words for
/// the same input, because `nros_env_resolve_u32` answers it with -1 alone.
pub const ROS_DOMAIN_ID_PARSE_REFUSAL: &str = "ROS_DOMAIN_ID is set but is not a decimal integer";

/// The env probe's line for a domain id `ROS_DOMAIN_ID` gave it.
pub fn nuttx_env_probe_env_line(domain_id: u32) -> String {
    format!("{NUTTX_ENV_PROBE_PREFIX}domain_id={domain_id} (env)")
}

/// The env probe's line when `ROS_DOMAIN_ID` is unset: the ROS default, 0.
pub fn nuttx_env_probe_default_line() -> String {
    format!("{NUTTX_ENV_PROBE_PREFIX}domain_id=0 (default)")
}

/// The env probe's line when `ROS_DOMAIN_ID` holds `text`, which is not a
/// number.
pub fn nuttx_env_probe_refusal_line(text: &str) -> String {
    format!("{NUTTX_ENV_PROBE_PREFIX}refused ROS_DOMAIN_ID={text}: {ROS_DOMAIN_ID_PARSE_REFUSAL}")
}

/// The first env-probe line in `output`, without its line ending.
pub fn parse_nuttx_env_probe(output: &str) -> Option<&str> {
    output.lines().find_map(|l| {
        l.find(NUTTX_ENV_PROBE_PREFIX)
            .map(|i| l[i..].trim_end_matches(['\r', '\n']))
    })
}

/// Readiness marker of the `int32-sink` fixture bin: it prints
/// `"Waiting for Int32 messages on <topic>..."` once its subscription is
/// live (its boot banner also contains `"Listener"`, but this line is the
/// post-subscribe signal every observer spawn should key on).
pub const INT32_SINK_READY_MARKER: &str = "Waiting for Int32";

/// Readiness marker of the `param-chatter-talker` fixture bin: it prints
/// `"Publishing Int32 messages every 1s..."` once its publisher AND its
/// parameter services are registered.
///
/// NOT [`TALKER_READY_MARKER`] (`"Publishing:"`, with the colon): this bin
/// publishes Int32 under the pre-W4 wording, so the chatter talker's marker
/// never matches it. Waiting on this line is what tells a parameter test the
/// services it is about to call actually exist.
pub const PARAM_TALKER_READY_MARKER: &str = "Publishing Int32 messages";

/// Issue 1706 / phase-382 W3' — the executor logs this ONCE when it builds a
/// parameter store out of the backing's carved region
/// (`parameter store: N slots (B B) carved from the executor backing`). Its
/// absence on an image whose build implied a store means the store took the
/// heap road instead.
///
/// Anchored on the line's own `… B) carved from …` tail, never on the bare
/// phrase: a refusal or hint that EXPLAINS the carve uses the same words, and
/// a wait on the bare phrase was satisfied by such a line.
pub const PARAM_STORE_CARVED_MARKER: &str = "B) carved from the executor backing";

/// Issue 2812 — the ThreadX board's byte-pool peak line
/// (`nros: byte pool peak N of M bytes (F free) ...`,
/// `nros-board-threadx/src/entry.rs`), the measurement the pool's working sets
/// and per-node term are taken from.
pub const THREADX_BYTE_POOL_PEAK_MARKER: &str = "nros: byte pool peak";

/// Issue 2812 — the FreeRTOS board's heap_4 peak line
/// (`nros: heap peak N of M bytes (F free) ...`, `freertos_c_entry.c`).
pub const FREERTOS_HEAP_PEAK_MARKER: &str = "nros: heap peak";

/// Issue 2812 — the ThreadX board's refusal when its byte pool cannot hold an
/// allocation at boot (`threadx_hooks.c`'s `nros_tx_pool_refuse`).
pub const THREADX_BYTE_POOL_REFUSED_MARKER: &str = "FATAL: the ThreadX byte pool cannot hold";

/// Issue 2812 — an RMW entity handle the platform heap could not hold
/// (`nros-rmw-cffi`'s adapter: `heap exhausted: could not allocate N bytes for
/// a <kind> handle`). The entity is NOT created and the image keeps running, so
/// a delivery check alone passes over it.
pub const RMW_HANDLE_HEAP_EXHAUSTED_MARKER: &str = "heap exhausted: could not allocate";

/// Issue 1706 — the executor's named refusal when the HEAP road could not hold
/// the store (`parameter store refused: needs N bytes in one allocation …`).
pub const PARAM_STORE_REFUSED_MARKER: &str = "parameter store refused";

/// phase-426 W6 — the `param-two-node-talker` fixture prints one of these per
/// node once the first spin has reconciled the per-node parameter services,
/// followed by that node's fully-qualified name.
///
/// It doubles as the readiness marker (the services provably exist by the time
/// it is printed) and as the fixture's own answer to W6's question, from
/// `Executor::parameter_service_node_names` — the list the six servers are
/// built from. A test that sees the same two FQNs here and on the wire has
/// checked both ends of one claim; a test that sees ONE line here is looking at
/// a tree where the per-node registration is gone.
pub const PARAM_SERVICE_NODE_PREFIX: &str = "param services registered for node: ";

/// FreeRTOS realtime-sched-task workspace nodes (`ws-realtime-{c,cpp}-mps2`)
/// print `"[<sched_task>] tick=N"` on the QEMU serial console **only when the
/// sched task's publish succeeds** — the marker doubles as a delivery proof for
/// lanes observed via serial output instead of host-side subscribers.
pub fn sched_task_tick_marker(sched_task: impl std::fmt::Display) -> String {
    format!("[{sched_task}] tick=")
}

/// issue 0636 gap 2 — the RUST realtime nodes' per-sched-task dispatch marker.
///
/// `realtime-rust`'s `ctrl_pkg` / `telem_pkg` print
/// `on_<x>: first publish OK (sched_task <name> is dispatching)` on their FIRST
/// successful publish and nothing per tick after it — a recorded decision
/// (issue 0572), because the 10 ms sched task would swamp the serial console the
/// e2e observers read. So the C/C++ [`sched_task_tick_marker`] has no Rust
/// counterpart, and a serial-console proof for a Rust cell has to anchor here.
///
/// It is the right anchor for what #0636 is about: the defect that issue keeps
/// finding is a sched task that is NEVER SCHEDULED, and "this sched task dispatched and its
/// publish succeeded" is exactly that property. It does not prove ONGOING
/// publication — `CounterRatio3x` is the proof for that, and it needs host
/// observers the freertos/mps2 lane does not use.
pub fn sched_task_dispatch_marker(sched_task: impl std::fmt::Display) -> String {
    format!("(sched task `{sched_task}` is dispatching)")
}

/// Issue 2067 -- the FreeRTOS level runners (C `freertos_run_sched_tasks.c`, Rust
/// `nros-board-freertos` `entry.rs`) print the kernel's
/// `configUSE_TIME_SLICING` once their levels are spawned:
/// [`KERNEL_TIME_SLICING_OFF`] for a level image (RFC-0108 D6, issue 2017),
/// [`KERNEL_TIME_SLICING_ON`] for a kernel that still slices. A single-executor
/// runner prints neither.
pub const KERNEL_TIME_SLICING_PREFIX: &str = "nros: kernel time slicing ";
/// See [`KERNEL_TIME_SLICING_PREFIX`].
pub const KERNEL_TIME_SLICING_OFF: &str = "nros: kernel time slicing OFF";
/// See [`KERNEL_TIME_SLICING_PREFIX`].
pub const KERNEL_TIME_SLICING_ON: &str = "nros: kernel time slicing ON";

/// Issue 2780 -- a Zephyr image prints its platform heap's high-water mark,
/// `nros: heap peak <peak> of <arena> bytes (...)`, once it has held and again
/// whenever it rises, so the LAST such line is the image's peak. Every heap
/// default is sized from these lines.
pub const ZEPHYR_HEAP_PEAK: &str = "nros: heap peak ";

/// Phase-593 W3 -- a Zephyr image whose heap is the rest of RAM prints the
/// arena it got and the floor the link checked, once at boot:
/// `nros: heap arena <len> bytes at 0x<base> (the rest of RAM; floor <floor>)`.
pub const ZEPHYR_HEAP_ARENA: &str = "nros: heap arena ";

/// Phase-593 W5 -- a rest-of-RAM image's boot check, read off its console:
/// the arena line is present, the arena is at least its floor, and the last
/// heap peak line is below the arena. Returns `(arena, floor, peak)`.
///
/// Panics, with the console, when either line is missing or a bound fails.
/// A missing arena line is a failure, not a skip: the board this is called
/// for states no heap size, so the line is the evidence it took the rest of
/// RAM at all.
pub fn assert_rest_of_ram_heap(console: &str) -> (usize, usize, usize) {
    let arena_line = console
        .lines()
        .find_map(|l| l.split_once(ZEPHYR_HEAP_ARENA).map(|(_, rest)| rest))
        .unwrap_or_else(|| {
            panic!("no `{ZEPHYR_HEAP_ARENA}` line: the image did not report a rest-of-RAM heap.\nConsole:\n{console}")
        });
    let arena =
        leading_usize(arena_line).unwrap_or_else(|| panic!("unreadable arena line `{arena_line}`"));
    let floor = arena_line
        .split_once("floor ")
        .and_then(|(_, f)| leading_usize(f))
        .unwrap_or_else(|| panic!("arena line `{arena_line}` names no floor"));
    let peak = console
        .lines()
        .filter_map(|l| l.split_once(ZEPHYR_HEAP_PEAK).map(|(_, rest)| rest))
        .filter_map(leading_usize)
        .next_back()
        .unwrap_or_else(|| {
            panic!("no `{ZEPHYR_HEAP_PEAK}` line: the heap peak was never reported.\nConsole:\n{console}")
        });
    assert!(
        arena >= floor,
        "the rest-of-RAM arena ({arena} B) is below its floor ({floor} B), which the link \
         should have refused.\nConsole:\n{console}"
    );
    assert!(
        peak < arena,
        "the heap peak ({peak} B) reached the arena ({arena} B).\nConsole:\n{console}"
    );
    (arena, floor, peak)
}

fn leading_usize(s: &str) -> Option<usize> {
    let digits: String = s
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Issue 2780 -- the platform heap's refusal line, printed by the shared
/// allocator funnel (`nros_baremetal_common::heap`, `HEAP EXHAUSTED
/// (<verdict>): request N bytes, ...`) when an allocation does not fit. Its
/// presence in a boot log is the heap derivation under-pricing the image.
pub const PLATFORM_HEAP_EXHAUSTED: &str = "HEAP EXHAUSTED (";

/// The tutorial talker's payload prefix (`"Hello World:"`, the `data` of
/// every `std_msgs/String` it publishes). A peer that sees the payload rather
/// than the talker's log — `ros2 topic echo` prints `data: Hello World: N` —
/// greps this.
pub const TUTORIAL_PAYLOAD_PREFIX: &str = "Hello World:";

/// The exact talker log line for sequence value `n`
/// (`"Publishing: 'Hello World: N'"`).
pub fn talker_line(n: impl std::fmt::Display) -> String {
    format!("{TALKER_LOG_PREFIX} '{TUTORIAL_PAYLOAD_PREFIX} {n}'")
}

// ---------------------------------------------------------------------------
// Workspace entry-pkg wording (phase-295 W3.b consolidation).
//
// Markers printed by the `examples/workspaces/*` demo packages and the
// `nros::main!` hosted spin — consumed by the multihost / roundtrip matrix
// files. Single source, same one-file-flip rationale as the demo constants.
// ---------------------------------------------------------------------------

/// `nros::main!` env-gated hosted spin exit marker: the entry prints a
/// `"nros: hosted spin complete …"` line (with its callback counters) once
/// its `NROS_ENTRY_SPIN_MS` budget elapses.
pub const HOSTED_SPIN_COMPLETE_MARKER: &str = "hosted spin complete";

/// What a hosted entry prints when `main` returned `Ok(())`.
///
/// `nros-board-linux` (and every other hosted board) prints this and exits
/// SUCCESS; the `Err` arm prints [`ENTRY_ERROR_MARKER`] and exits failure. The
/// status is the authority — these exist so a failure REPORT can quote the
/// line rather than hand the reader an exit code (issues 0157/0164: a test
/// greps a constant, never a literal, because banners get slimmed).
pub const ENTRY_COMPLETE_MARKER: &str = "nros: application complete";

// GitHub #7659.
/// What the entry-poc fixture's component logs from `on_shutdown`: printed by
/// a generated host image at a clean stop.
pub const ENTRY_POC_SHUTDOWN_MARKER: &str = "entry_poc on_shutdown ran";

/// What an EMBEDDED Rust board entry prints once `setup` returned `Ok`, just
/// before it enters a spin loop it never leaves.
///
/// The embedded counterpart of [`ENTRY_COMPLETE_MARKER`]: a board image that
/// runs as a host process (threadx-linux) cannot be asked to stop, because it
/// reads no runtime environment, so "setup completed" is the verdict a
/// registration check can have. A SUBSTRING of both spellings: the single
/// entry's `Application setup complete — entering spin loop.` and the sched task
/// runner's `Multi-sched_task setup complete — entering boot-sched_task spin loop.`.
/// The FreeRTOS C/C++ level and sched-task funnels print the latter at the end
/// of their spawn chain (GitHub #7236).
pub const ENTRY_SETUP_COMPLETE_MARKER: &str = "setup complete — entering";

/// What a hosted entry prints when `main` returned `Err`.
pub const ENTRY_ERROR_MARKER: &str = "nros: application error:";

/// The `Err` an entry reports when a node could not be declared.
///
/// Issue 1295's whole signature: the session opens, then the first node fails
/// with `NodeError::Transport(PublisherCreationFailed)` because the backend
/// never got its type descriptors. Distinguishing THIS from "the session could
/// not open at all" is what lets a run-test tell a real defect from an absent
/// peer.
pub const ENTRY_NODE_REGISTER_ERROR: &str = "NodeRegister";

/// The line an executor prints once its RMW session is up.
///
/// `nros-node`'s `spin.rs` carries a STABILITY CONTRACT on this exact leading
/// text ("test harnesses grep for it verbatim"); the trailing `(rmw=…)` detail
/// is not part of it, so match a PREFIX.
pub const SESSION_OPEN_MARKER: &str = "nros: session open";

/// The line an executor prints when the backend refused the session.
///
/// This is what separates a DEFECT from an absent peer, and the separation is
/// not cosmetic: an image with no XRCE Agent fails session open and THEN
/// reports [`ENTRY_NODE_REGISTER_ERROR`] as a consequence, which reads
/// identically to issue 1295 (session up, registration refused) unless you look
/// here first. Measured: the xrce entry with no Agent prints
/// `RMW session open failed — Backend("rmw_ret error")`, then
/// `proceeding with NullNodeRuntime`, then the same `NodeRegister` line the
/// real defect ends with.
pub const SESSION_OPEN_FAILED_MARKER: &str = "RMW session open failed";

/// Issue 2389 -- what `nros-rmw-zenoh` prints when a session open gives up:
/// `zenoh open: no session with <locator> within connect_timeout_ms=<N> (...)`
/// (`zpico.rs::report_open_budget_spent`). The budget follows
/// [`ZENOH_OPEN_BUDGET_KEY`].
pub const ZENOH_OPEN_BUDGET_SPENT_PREFIX: &str = "zenoh open: no session with ";

/// Issue 2389 -- what the zpico shim prints when zenoh-pico closed a session
/// because a write on its link failed: the router took no byte for
/// `Z_TRANSPORT_TX_WAIT_BEFORE_CLOSE`, or the link broke mid-write
/// (`zpico.c::_zpico_report_link_tx_failures`).
pub const ZPICO_LINK_TX_CLOSED_PREFIX: &str =
    "zpico: session closed: a write to the router took no byte";

/// Issue 2389 -- the key the budget is named under in
/// [`ZENOH_OPEN_BUDGET_SPENT_PREFIX`]'s line, the knob's own name.
pub const ZENOH_OPEN_BUDGET_KEY: &str = "connect_timeout_ms=";

/// Counter key inside the hosted-spin exit line (`"message_callbacks=N"`) —
/// N is how many subscription callbacks fired during the spin.
pub const HOSTED_SPIN_MESSAGE_CALLBACKS_KEY: &str = "message_callbacks=";

/// The trailing "now blocking on input" banner — `"Waiting for messages"` —
/// printed by a subscriber AFTER its subscription exists.
///
/// Shared, not workspace-specific: the C workspace listener component, the
/// native C/C++ listeners and `qos-override-pubsub`'s listener role all print
/// it, so it has exactly one spelling here. (It
/// was `LISTENER_WAITING_BANNER` until issue 0480 converted the non-workspace
/// sites and the workspace-only name stopped being true.) The C++ workspace
/// listener prints [`LISTENER_READY_MARKER`] since phase-535.
///
/// Prefer the role's own marker where one exists ([`LISTENER_READY_MARKER`],
/// [`INT32_SINK_READY_MARKER`], …): this banner is printed LAST, so keying on
/// it waits longer than the readiness it stands for. Use it when it is the only
/// line the binary prints, or when a test deliberately wants the last marker.
pub const LISTENER_WAITING_BANNER: &str = "Waiting for messages";

/// The `async-service-client` image's line for a reply taken in a callback
/// (`"async reply: sum=5"`).
pub const ASYNC_REPLY_PREFIX: &str = "async reply: sum=";

/// Its line for a request nobody answered: how long it was outstanding and how
/// often the client's 10 ms timer fired meanwhile
/// (`"async timeout: ms=300 beats=30"`).
pub const ASYNC_TIMEOUT_PREFIX: &str = "async timeout: ms=";

/// Its line for a blocking call nobody answered
/// (`"blocking call: ms=700 answered=false"`). Printed last.
pub const BLOCKING_CALL_PREFIX: &str = "blocking call: ms=";
/// The `async-service-client` image's line for a reply to a request it sent
/// from a timer callback, not from `tick` (GitHub #7437).
pub const CALLBACK_REPLY_PREFIX: &str = "callback reply: sum=";
/// The same image's line for the contract timeout of a request sent from a
/// timer callback.
pub const CALLBACK_TIMEOUT_PREFIX: &str = "callback timeout: ms=";

/// Readiness marker of the mixed workspace's service + action SERVER
/// components (`"server ready"`). The C and C++ workspaces run the tutorial
/// servers since phase-535 and print [`SERVICE_SERVER_READY_MARKER`] /
/// [`ACTION_SERVER_READY_MARKER`].
pub const WS_SERVER_READY_MARKER: &str = "server ready";

/// Per-reply prefix of the mixed workspace's service CLIENT component
/// (`"sum: N"` for each server-computed AddTwoInts reply).
pub const WS_SERVICE_CLIENT_SUM_PREFIX: &str = "sum:";

/// The exact mixed-workspace service-client reply line for `sum`
/// (`"sum: N"`).
pub fn ws_service_client_sum_line(sum: impl std::fmt::Display) -> String {
    format!("{WS_SERVICE_CLIENT_SUM_PREFIX} {sum}")
}

/// The mixed workspace's action CLIENT result line for the last sequence
/// element (`"result last=N"` — 55 for a Fibonacci goal of order 10).
pub fn ws_action_result_last_line(n: impl std::fmt::Display) -> String {
    format!("result last={n}")
}

/// Per-publish prefix of the ws-custom-msg workspace talker components
/// (`"sent seq=N"` — C/C++/mixed `reading_talker_pkg`).
pub const WS_CUSTOM_MSG_SENT_PREFIX: &str = "sent seq=";

/// Per-receive prefix of the ws-custom-msg workspace listener components
/// (`"reading seq=N …"` — the decoded `sequence` field of
/// `custom_msgs/Reading`).
pub const WS_CUSTOM_MSG_READING_PREFIX: &str = "reading seq=";

/// Decoded second field of the ws-custom-msg listener line (`"temp="`) —
/// proves the full CDR layout, not just a counter, survives the trip.
pub const WS_CUSTOM_MSG_TEMP_FIELD: &str = "temp=";

/// The `features` workspace's `rust_before_boot_talker_pkg` per-tick line when
/// the image's `before_boot` step ran before the node registered (RFC-0065 D5
/// amendment, issue 1511). The other arm prints `before_boot DID NOT run`.
pub const WS_BEFORE_BOOT_MARKER: &str = "before_boot ran first";

/// Issue 0469 — the per-tick line the phase-209 port template publishes. The
/// template vendors the upstream ROS 2 tutorial's `minimal_publisher.cpp`
/// VERBATIM, so this string is the tutorial's, not ours: changing the template
/// to make a test pass would defeat the point of the fixture (a stock rclcpp
/// node building and running against nano-ros unmodified).
pub const CPP_PORT_PUBLISH_MARKER: &str = "Publishing: 'Hello, world!";

// phase-482 W3 — the other two port templates. Like the marker above, every
// string here is the PORTED SOURCE's (`examples/templates/*/src/*.cpp`), which
// stays unmodified; a test that needs a different string changes the test.

/// `rclcpp-compat-smoke`'s start-up log line (`RCLCPP_INFO` in its node's
/// constructor), printed once its publisher exists.
pub const CPP_PORT_SMOKE_UP_MARKER: &str = "rclcpp_compat_smoke up";

/// The Int32 topic `rclcpp-compat-smoke` publishes. Relative in the source
/// (`"smoke_topic"`), so it resolves to the root namespace.
pub const CPP_PORT_SMOKE_TOPIC: &str = "/smoke_topic";

/// The smoke node's name (`rclcpp::Node("rclcpp_compat_smoke")`).
pub const CPP_PORT_SMOKE_NODE: &str = "rclcpp_compat_smoke";

/// The name of the smoke node's one `diagnostic_updater` task.
pub const CPP_PORT_SMOKE_DIAG_TASK: &str = "publish_count";

/// The smoke node's `Updater::setHardwareID`.
pub const CPP_PORT_SMOKE_HARDWARE_ID: &str = "smoke";

/// phase-518 W4 — `examples/templates/ament-workspace-port`'s node constructor
/// log, which every build of it prints once it is up.
pub const AMENT_WORKSPACE_PORT_UP_MARKER: &str = "workspace_port up";

/// phase-518 W4 — the topic that template publishes `std_msgs/Int32` on.
pub const AMENT_WORKSPACE_PORT_TOPIC: &str = "/workspace_port_topic";

/// `topic-state-monitor-port`'s start-up log line, printed once both
/// subscriptions and the updater exist.
pub const CPP_PORT_MONITOR_UP_MARKER: &str = "topic_state_monitor up";

/// The topics the monitor watches. Relative in the source (`"a"`, `"b"`);
/// each one is also the name of its diagnostic task.
pub const CPP_PORT_MONITOR_TOPICS: [&str; 2] = ["a", "b"];

/// The monitor's node name (`rclcpp::Node("topic_state_monitor")`).
pub const CPP_PORT_MONITOR_NODE: &str = "topic_state_monitor";

/// The monitor's `Updater::setHardwareID`.
pub const CPP_PORT_MONITOR_HARDWARE_ID: &str = "topic_state_monitor";

/// `diagnostic_msgs/DiagnosticStatus` levels (`OK`, `ERROR`), as the
/// diagsink prints them. The monitor reports a topic `OK` while its last
/// sample is under 500 ms old and `ERROR` past 2 s.
pub const DIAG_LEVEL_OK: u8 = 0;
/// See [`DIAG_LEVEL_OK`].
pub const DIAG_LEVEL_ERROR: u8 = 2;

/// The `DiagnosticStatus.name` a `diagnostic_updater::Updater` publishes for
/// one task: `<node name>: <task name>`, as upstream's updater names it.
/// GitHub #7031 -- the port tests matched the bare task name, which the
/// updater stopped publishing once it named statuses the upstream way.
pub fn diagnostic_updater_status_name(node: &str, task: &str) -> String {
    format!("{node}: {task}")
}

/// The `contract-monitor-diagsink` line for one received status:
/// `DIAG rule=<name> hw=<hardware_id> level=<level>`.
pub fn diagsink_status_line(name: &str, hardware_id: &str, level: u8) -> String {
    format!("{CONTRACT_MONITOR_DIAG_PREFIX}{name} hw={hardware_id} level={level}")
}

/// The C workspace talker's per-tick `RCLC_LOG_INFO` line marker
/// (`"c_talker logging seq=N"`); the MIXED workspace reuses the C talker,
/// so its logging cell greps the same marker.
pub const WS_C_LOGGING_MARKER: &str = "c_talker logging";

/// The C++ workspace talker's per-tick `RCLC_LOG_INFO` line marker
/// (`"cpp_talker logging seq=N"`).
pub const WS_CPP_LOGGING_MARKER: &str = "cpp_talker logging";

/// phase-479 W6 (RFC-0102) — the record every `logging-smoke-*` fixture emits
/// through a CHILD of its `smoke` logger, as `<name>: <message>`. The dotted
/// name is the point: it proves `create_child` / `rclc_logger_get_child` named
/// the child `<parent>.<suffix>` and that the name reached the platform writer.
/// Deliberately without the `[INFO] ` prefix — Zephyr's writer hands the same
/// `<name>: <message>` text to `LOG_INF`, which prints its own `<inf>` tag.
pub const LOGGING_SMOKE_CHILD_RECORD: &str = "smoke.child: child payload";

/// Issue 1906 — the lines the `condvar-contract-*` RTOS images print, one per
/// check, and the one they print when every check passed. Re-exported from the
/// crate the images run, so the test and the image share one spelling.
pub use nros_condvar_contract::{
    ALL_PASSED as CONDVAR_CONTRACT_ALL_PASSED, FAIL_PREFIX as CONDVAR_CONTRACT_FAIL,
    PASS_PREFIX as CONDVAR_CONTRACT_PASS,
};

/// The lines the platform conformance images print (`PASS <check>`, `FAIL
/// <check>: <detail>`, then `CONFORMANCE OK`), and the checks in the order they
/// print. Re-exported from the crate the images run, so the test and the image
/// share one spelling.
pub use nros_platform_conformance::{
    ALL_PASSED as PLATFORM_CONFORMANCE_OK, CHECKS as PLATFORM_CONFORMANCE_CHECKS,
    FAIL_PREFIX as PLATFORM_CONFORMANCE_FAIL, PASS_PREFIX as PLATFORM_CONFORMANCE_PASS,
};

/// Issue 2507 — what the `stack-guard-freertos-mps2` image prints: the app
/// task's stack high-water mark (read under the guard), the line before it
/// overflows a task named `overflow`, and the board's report when that task's
/// stack hits its guard. A line with the FAIL prefix means the overflow was not
/// caught.
pub const STACK_GUARD_HIGH_WATER: &str = "stack-guard: app high-water ";
pub const STACK_GUARD_OVERFLOWING: &str = "stack-guard: overflowing the task 'overflow'";
pub const STACK_GUARD_CAUGHT: &str =
    "*** STACK OVERFLOW: overflow *** (the task's stack hit its guard)";
pub const STACK_GUARD_FAIL: &str = "stack-guard: FAIL";
/// phase-578 W2 (RFC-0118 D9) — what the `fault-report-freertos-mps2` image
/// prints before its fault, and its FAIL line if the fault is not taken.
pub const FAULT_REPORT_INJECTING: &str = "fault-report: injecting a fault";
pub const FAULT_REPORT_FAIL: &str = "fault-report: FAIL";
/// The head of the `nros-fault:` line a nano-ros fault handler prints.
pub const NROS_FAULT_HARDFAULT: &str = "nros-fault: kind=hardfault";
/// The head of the line the CLI prints under a fault line for its `pc`.
pub const NROS_FAULT_PC_LOOKUP: &str = "nros:   pc ";
/// What the MPS2-AN385 FreeRTOS board printed for a task stack overflow before
/// it had a stack guard (issue 2507).
pub const FREERTOS_MALLOC_FAILED: &str = "*** MALLOC FAILED ***";

// ---------------------------------------------------------------------------
// Service (AddTwoInts) demo wording — phase-277 W5.
//
// Single source of truth for the standalone service-server / service-client
// example wording (any platform / RMW / language variant), matching the
// official `demo_nodes_cpp` `add_two_ints` demo. Same one-file-flip rationale
// as the chatter constants above. Workspace feature packages and purpose-built
// test bins keep their own wording.
// ---------------------------------------------------------------------------

/// First line the service server logs per request (`"Incoming request"`).
pub const SERVICE_INCOMING_REQUEST_MARKER: &str = "Incoming request";

/// Second line the service server logs per request (`"a: A b: B"`).
pub fn service_request_line(a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
    format!("a: {a} b: {b}")
}

/// Readiness marker the rclpy `add_two_ints` helper logs once its service is
/// advertised (`ros2.rs`'s `add_two_ints_server_with_domain`). A test that
/// starts a client against this server waits on THIS rather than sleeping a
/// budget: the helper runs `python3 -u` precisely so the line arrives while the
/// waiter is still looking.
pub const ROS2_SERVICE_SERVER_READY: &str = "Service server ready";

/// Readiness marker printed on STDOUT by the ROS 2 `fibonacci` action server the
/// interop suite spawns (`ros2.rs`), and its terminal marker.
///
/// Issue 0687 — the action test slept a fixed 6 s instead of waiting for this,
/// even though the script has always printed it with `flush=True`. The nano-ros
/// action client sends its goal ONCE with no retry, so when rclpy's import + 5
/// entity creations + DDS discovery ran past the sleep, the goal was dropped and
/// the test waited out its full 20 s budget for a result that could never come.
pub const ROS2_ACTION_SERVER_READY: &str = "SERVER READY";

/// Prefix of the service client's single result line
/// (`"Result of add_two_ints:"`, as in the official demo
/// `Result of add_two_ints: 5`).
pub const SERVICE_RESULT_PREFIX: &str = "Result of add_two_ints:";

/// What a service client prints when a call fails and it will retry
/// (issue 1044 — moved here from a file-local `const` in `tests/services.rs`).
///
/// There are TWO of these because the example groups word it differently, and a
/// test that greps the wrong one waits out its whole budget against a client
/// that is reporting the failure perfectly well. This is the RUST wording,
/// shared verbatim by the `qemu-armv7a-nuttx`, `mps2-an385-freertos` and
/// `threadx-linux` copies.
pub const SERVICE_CALL_FAILED_MARKER: &str = "Service call failed, retrying:";

/// The C and C++ groups' wording of [`SERVICE_CALL_FAILED_MARKER`]
/// (`"Service call failed with error %d"`, so only the prefix is stable).
///
/// Verified across all six C/C++ service-client copies; no test greps it yet,
/// and it is here so the next one does not invent a third spelling.
pub const SERVICE_CALL_FAILED_MARKER_C: &str = "Service call failed with error";

/// What the native Rust service client prints, once per timer tick, while
/// `service_is_ready` says no server is up (phase-428 W13) — rclcpp's exact
/// wording from the official `add_two_ints_client` demo, so a ROS user reading
/// the log recognises it.
///
/// This is the sound of "no server" on a backend WITH discovery (zenoh): the
/// client sends nothing, so [`SERVICE_CALL_FAILED_MARKER`] does not appear.
/// On a backend without it (XRCE) the readiness check cannot answer, the
/// request goes out, and the failure marker is still the evidence.
pub const SERVICE_NOT_AVAILABLE_MARKER: &str = "service not available, waiting again...";

/// The exact service client result line for `sum`
/// (`"Result of add_two_ints: N"`).
pub fn service_result_line(sum: impl std::fmt::Display) -> String {
    format!("{SERVICE_RESULT_PREFIX} {sum}")
}

/// Marker the zenoh backend logs when `NROS_SESSION_MODE=peer` is requested of
/// a shim compiled without multicast transport / scouting (issue 0682).
///
/// The test greps this rather than guessing from a timeout: a build that never
/// had peer mode and a peer mode that regressed used to look identical.
pub const ZENOH_PEER_MODE_UNSUPPORTED_MARKER: &str = "peer mode unsupported:";

/// Readiness marker: the service server prints a line containing this once
/// its service is up (`"Waiting for service requests"`).
pub const SERVICE_SERVER_READY_MARKER: &str = "Waiting for service requests";

/// issue 1750 — what a threadx-linux image prints on stderr when a host thread
/// ThreadX did not create (a host library's own thread — Cyclone's, in the
/// measured case) reaches a ThreadX service through the platform ABI.
///
/// Mirrors the text `nros_threadx_refuse_foreign` writes in
/// `packages/platform/nros-platform-threadx/src/platform.c`, which is the
/// definition. Before that guard the same call leaked a recursion level of the
/// port's `_tx_linux_mutex` and wedged the kernel silently; now it is refused
/// (a wake/condvar signal) or fatal (everything else), and either way the line
/// names the function, so a test can tell a new foreign path from a slow peer.
pub const THREADX_FOREIGN_THREAD_REFUSAL: &str = "called from a host thread ThreadX does not own";

/// issue 1769 — what a freertos-posix image prints on stderr when a FreeRTOS
/// `configASSERT` fires, just before it aborts.
///
/// Mirrors `freertos_assert_failed` in
/// `packages/boards/nros-board-freertos-posix/c/freertos_posix_hooks.c`, which is
/// the definition. Measured as the failure a host library's thread produced by
/// entering heap_3's scheduler bracket (`queue.c:1678`, `tasks.c:4033`): 5 of
/// 10 runs, intermittent, so a test asserts its ABSENCE rather than relying on
/// a delivery check that the image could pass before dying.
pub const FREERTOS_ASSERT_FAILED: &str = "FreeRTOS ASSERT FAILED";

/// issue 0697 — the marker an exhausted zenoh session pool prints.
///
/// Mirrors `nros_rmw_zenoh::zpico::SESSION_POOL_EXHAUSTED_MARKER`, which is the
/// definition. Kept as a constant here rather than a literal at the grep site
/// because a slimmed banner has broken ~10 tests before; kept as a MIRROR rather
/// than a re-export because `nros-tests` reaches this module without the zenoh
/// backend in every feature set. Nothing asserts the two agree now; the
/// consuming test's ~~`pool_exhaustion_marker_matches_the_backend`~~ did.
pub const ZENOH_SESSION_POOL_EXHAUSTED: &str = "zenoh session pool exhausted";

/// Issue 2492 — the zenoh C shim's line for a refused liveliness token
/// (`zpico_declare_liveliness` in `zpico-sys/c/zpico/zpico.c`). A MIRROR, like
/// [`ZENOH_SESSION_POOL_EXHAUSTED`].
pub const ZPICO_LIVELINESS_POOL_EXHAUSTED: &str = "zpico: liveliness pool exhausted";

/// Issue 2492 — `nros-rmw-zenoh`'s record for the same refusal
/// (`declare_keyexpr` in `shim/session.rs`), which names the knob to raise.
pub const ZENOH_LIVELINESS_DECLARE_FULL: &str = "liveliness: declare failed (Full)";

/// The verdict line the issue-0697 fixture prints when BOTH halves hold.
pub const POOL_EXHAUSTION_VERDICT: &str = "second session refused with Full";

/// Issue 2732 -- the ThreadX byte pool's boot refusal for a task stack
/// (`nros_tx_pool_refuse` in `nros-board-common/c/threadx_hooks.c`). A MIRROR,
/// like [`ZENOH_SESSION_POOL_EXHAUSTED`].
pub const THREADX_POOL_TASK_STACK_REFUSED: &str =
    "FATAL: the ThreadX byte pool cannot hold a sched task's stack";

/// The knob that refusal names, and the build that counts the stacks.
pub const THREADX_POOL_REFUSAL_KNOB: &str = "[image.<id>.knobs.threadx] byte_pool_bytes";

/// Printed by the issue-2732 fixture before its spawn, and only if the pool
/// took a stack it must refuse.
pub const SCHED_TASK_POOL_REFUSAL_SPAWNING: &str = "sched-task-pool-refusal: spawning";
pub const SCHED_TASK_POOL_REFUSAL_ACCEPTED: &str = "the pool accepted the stack";
pub const SCHED_TASK_POOL_REFUSAL_TASK_RAN: &str = "sched-task-pool-refusal: the task ran";

// ---------------------------------------------------------------------------
// Action (Fibonacci) demo wording — phase-277 W5.
//
// Single source of truth for the standalone action-server / action-client
// example wording, matching the official `action_tutorials` fibonacci demo
// (feedback/result sequences printed rclpy-style: `[0, 1, 1, 2, ...]`).
// ---------------------------------------------------------------------------

/// Action server log prefix when a goal request arrives
/// (`"Received goal request with order"`, followed by the order).
pub const ACTION_GOAL_REQUEST_PREFIX: &str = "Received goal request with order";

/// issue 0461 — the order every `action-client` example sends.
///
/// Named so a test can assert the value ROUND-TRIPS rather than merely that a
/// goal arrived. Nothing checked this, which is how a server that read `1`
/// (Rust), `256` (C/C++) or `0` for every goal passed every action e2e for
/// months: the assertions covered delivery markers, and the one consumer of the
/// decoded order was a log line.
pub const ACTION_GOAL_ORDER: i32 = 10;

/// Parse the order out of a server's `Received goal request with order N` line.
///
/// `None` when the line is absent or unparseable — the caller decides whether
/// that is a failure, since some cells legitimately never receive a goal.
pub fn goal_order_in(log: &str) -> Option<i32> {
    log.lines()
        .find_map(|l| l.split_once(ACTION_GOAL_REQUEST_PREFIX))
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|tok| tok.trim_end_matches(['.', ',']).parse().ok())
}

/// Issue 0454 / phase-354 W3 — the raw-goal wire probe's readiness line.
pub const RAW_GOAL_PROBE_READY_MARKER: &str = "raw-goal probe ready";

/// The probe's success line: it saw a result consistent with the order it sent.
pub const RAW_GOAL_SINGLE_HEADER_MARKER: &str = "raw goal shipped exactly one encapsulation header";

/// The order the raw-goal probe sends.
///
/// Deliberately NOT [`ACTION_GOAL_ORDER`]: the examples' 10 would also be a
/// plausible misparse of some other layout, whereas 7 is not reachable from the
/// double-header shift (which yields 65536). Must match `GOAL_ORDER` in
/// `packages/testing/nros-tests/bins/action-raw-goal-probe/src/main.c` — a
/// mismatch fails the test rather than weakening it.
pub const RAW_GOAL_PROBE_ORDER: i32 = 7;

/// What the server actually reads as the order when the goal carries TWO
/// encapsulation headers: **256**, MEASURED by reintroducing the defect and
/// reading the server's own log, not derived on paper.
///
/// The obvious arithmetic — "the header bytes `00 01 00 00` land in `order`, so
/// a little-endian peer reads 0x00010000 = 65536" — is wrong, because the
/// request the server parses is `[encap][GoalUuid(16)][order]`: the extra four
/// bytes shift the whole tail, so what lands in `order` is a straddle reading
/// 0x00000100. Issue 0461 recorded the same 256 from the other direction.
///
/// Named so the test can assert the regression's exact signature is absent,
/// not merely that some order arrived.
pub const RAW_GOAL_DOUBLE_HEADER_ORDER: i32 = 256;

/// The WCET bench's refusal when the cycle counter is dead (issue 0403).
///
/// `packages/testing/nros-bench/wcet-cycles-qemu` measures with the Cortex-M
/// DWT cycle counter. QEMU does not implement DWT counting, so the counter
/// never advances, and issue 0403 decided the right response is to emit NO
/// measurements and fail rather than report zeros: a zero is indistinguishable
/// from "this operation is free", which is the most optimistic WCET there is
/// and always errs toward "schedulable".
///
/// That makes an emulator an unmet CAPABILITY for this benchmark, not a
/// regression — which is what the consuming test keys on.
pub const WCET_DEAD_COUNTER_MARKER: &str = "the DWT cycle counter is not counting";

/// The WCET bench's completion line, printed only after real measurements.
pub const WCET_COMPLETE_MARKER: &str = "Benchmark complete";

/// The prefix of every machine-readable line the WCET bench emits
/// (`scripts/bench/wcet-log-to-json.py` reads them). A refusing bench must
/// print none: one such line under a dead counter is a measurement of zero.
pub const WCET_MEASUREMENT_MARKER: &str = "NROS_WCET_V1";

/// The timing suite's line when it refuses to measure: the DWT cycle counter
/// did not advance, as under QEMU (#6328). It prints no term after it.
pub const TIMING_SUITE_REFUSED_MARKER: &str = "nano-ros timing suite: refused";

/// The timing suite's line after it measured every term it could.
pub const TIMING_SUITE_DONE_MARKER: &str = "nano-ros timing suite: done";

/// The timing suite's dead-counter condition line
/// (`scripts/bench/timing-log-to-profile.py` refuses such a run).
pub const TIMING_SUITE_DEAD_COUNTER: &str = "NROS_TIMING_V1\tcondition\tcounter_valid\t0";

/// The prefix of a measured term's line. A refusing suite prints none.
pub const TIMING_SUITE_TERM_MARKER: &str = "NROS_TIMING_V1\tterm\t";

/// Action server log line when goal execution starts (`"Executing goal"`).
pub const ACTION_EXECUTING_MARKER: &str = "Executing goal";

/// Action server log line on each feedback publish (`"Publish feedback"`).
pub const ACTION_PUBLISH_FEEDBACK_MARKER: &str = "Publish feedback";

/// Action server log line when the goal succeeds (`"Goal succeeded"`).
pub const ACTION_GOAL_SUCCEEDED_MARKER: &str = "Goal succeeded";

/// Readiness marker: the action server prints a line containing this once
/// its action is up (`"Waiting for action goals"`).
pub const ACTION_SERVER_READY_MARKER: &str = "Waiting for action goals";

/// Action client log line before sending the goal (`"Sending goal"`).
pub const ACTION_SENDING_GOAL_MARKER: &str = "Sending goal";

/// Multi-goal stress fixture (`bins/action-client-multigoal`, issue 0322) —
/// the one summary line it prints after sending every goal.
///
/// The whole regression lives in this line's numbers: with a server whose
/// `active_goals` table holds `MAX_GOALS` (4), a 6-goal run must report
/// `accepted=4 rejected=2`. Before the fix it reported `accepted=6 rejected=0`
/// — the overflow goals were acknowledged and then dropped.
/// phase-455 W2 GAINS fields on this line rather than changing its meaning:
/// `completed=<n> sent=<n> result_missing=<n>` follow `of <total>`, and both
/// consumers parse by KEY, so issue 0322's `accepted=`/`rejected=` assertion is
/// untouched.
pub const MULTIGOAL_SUMMARY_PREFIX: &str = "multigoal: summary accepted=";

/// The exact summary line for a completed multi-goal run.
pub fn multigoal_summary_line(
    accepted: usize,
    rejected: usize,
    total: usize,
    completed: usize,
    result_missing: usize,
) -> String {
    format!(
        "{MULTIGOAL_SUMMARY_PREFIX}{accepted} rejected={rejected} of {total} \
         completed={completed} sent={total} result_missing={result_missing}"
    )
}

/// Parse `key<n>` out of the multi-goal client's one summary line.
///
/// By KEY, not by position — the line GAINED `completed=`/`sent=`/
/// `result_missing=` in phase-455 W2 and every consumer must keep reading the
/// fields it cares about. A missing key PANICS naming the line, because a
/// summary that lost a field is a different failure from a field with a wrong
/// value and the two must not read alike.
///
/// Here rather than in one test file because phase-455 W4 gave the line a
/// second consumer (`tests/zephyr.rs`, the same probe against a `native_sim`
/// image). A second spelling of a parser is the #282 -> #326 shape.
///
/// # Panics
/// If `key` does not appear in `summary`, or its value does not parse.
#[must_use]
pub fn multigoal_summary_field(summary: &str, key: &str) -> usize {
    summary
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix(key))
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("no `{key}<n>` in summary line: {summary}"))
}

/// issue 0902 / phase-455 W2 — the heartbeat `bins/action-server-concurrent`
/// prints with its zenoh reply-slot refusal count.
///
/// The count belongs to the SERVER's queryable, so the client cannot report it
/// however it is asked. `refusals=0` is the acceptance; `refusals=n/a
/// no-zenoh-shim` is what a non-zenoh build prints, and asserting `=0` is
/// therefore red on a build that could never have answered rather than green on
/// one that never looked.
pub const REPLY_SLOT_REPORT_PREFIX: &str = "reply-slot: refusals=";

/// Action client log PREFIX once the server accepts the goal
/// (`"Goal accepted by server"`). The stock demo continues
/// `", waiting for result"` — see [`ACTION_GOAL_ACCEPTED_MARKER`] for the full
/// line. The prefix exists separately because `output_marker_gate` scans for
/// the shortest form a test might spell; matching only the full line would let
/// a bare `"Goal accepted by server"` literal through.
pub const ACTION_GOAL_ACCEPTED_PREFIX: &str = "Goal accepted by server";

/// Action client log line once the server accepts the goal
/// (`"Goal accepted by server, waiting for result"`) —
/// [`ACTION_GOAL_ACCEPTED_PREFIX`] plus `", waiting for result"`.
pub const ACTION_GOAL_ACCEPTED_MARKER: &str = "Goal accepted by server, waiting for result";

/// Action client log line once a declarative (`nros::node!`) client has SENT
/// its goal (`"Goal sent, waiting for result"`).
///
/// Issue 1918: those clients used to print [`ACTION_GOAL_ACCEPTED_MARKER`] when
/// `send_goal_for_name` returned `Ok`, which means sent, not accepted. They now
/// print this line instead. The C and C++ clients keep the accepted line,
/// because their `send_goal` waits for the server's answer.
pub const ACTION_GOAL_SENT_MARKER: &str = "Goal sent, waiting for result";

/// Issue 1930 — the tail every action-client example logs when it sends a
/// goal AGAIN because the first send was BLIND (the backend could not confirm
/// a server — XRCE, issue 1686) and drew no answer. The Rust clients print
/// `"No result yet; sending the goal again"`, the C and C++ clients
/// `"No goal response; sending the goal again"`; this is the part they share.
pub const ACTION_GOAL_RESENT_MARKER: &str = "sending the goal again";

/// Did the server accept the client's goal, judged from the client's output?
///
/// A client that waits for the goal response says so
/// ([`ACTION_GOAL_ACCEPTED_PREFIX`]). A declarative client only says it sent
/// the goal ([`ACTION_GOAL_SENT_MARKER`]), so for it acceptance is proven by
/// the result: a server only completes a goal it accepted. A sent goal with
/// no result is therefore NOT accepted.
pub fn action_goal_accepted(output: &str) -> bool {
    output.contains(ACTION_GOAL_ACCEPTED_PREFIX)
        || (output.contains(ACTION_GOAL_SENT_MARKER) && output.contains(ACTION_RESULT_PREFIX))
}

/// Action client log prefix when the server RECEIVED the goal and DECLINED it
/// (`"Goal was rejected by server"`).
///
/// Issue 0868 — this line used to be printed for every non-OK `send_goal`
/// return, so a test asserting it proved only "something failed": a timeout,
/// a failed send and a real rejection all produced it. `send_goal` now
/// returns `Rejected` only for a server decision, and the examples branch on
/// it, so this marker means what it says — and
/// [`ACTION_GOAL_NO_RESPONSE_PREFIX`] is what a timeout prints instead.
pub const ACTION_GOAL_REJECTED_PREFIX: &str = "Goal was rejected by server";

/// Action client log prefix when no goal response arrived within the
/// `send_goal` budget (`"No goal response from server"`).
///
/// Issue 0868 — the case that used to masquerade as a server rejection. The
/// server may never have received the goal at all, so this names the missing
/// response rather than a decision nobody made.
pub const ACTION_GOAL_NO_RESPONSE_PREFIX: &str = "No goal response from server";

/// Action client log prefix for each feedback sample
/// (`"Next number in sequence received:"`, followed by the partial sequence
/// like `[0, 1, 1, 2]`).
pub const ACTION_FEEDBACK_PREFIX: &str = "Next number in sequence received:";

/// Action client terminal log prefix for the result
/// (`"Result received:"`, followed by the full sequence).
pub const ACTION_RESULT_PREFIX: &str = "Result received:";

/// The full-sequence suffix for a Fibonacci goal of order 10, as the action
/// client prints it (`"[0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55]"`).
pub const FIBONACCI_ORDER_10_SEQUENCE: &str = "[0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55]";

/// GitHub #6840 — the `bins/nested-action-client` result line's prefix,
/// followed by `float64=<f> int64=<i> uint64=<u> bool=<b> int8=<i> float32=<f>
/// sec=<i>` (the decoded `test_msgs/action/NestedMessage` result's members a
/// misaligned GetResult decode would get wrong).
pub const NESTED_RESULT_PREFIX: &str = "NESTED_RESULT";

/// The exact listener log line for value `n`
/// (`"I heard: [Hello World: N]"`).
pub fn listener_line(n: impl std::fmt::Display) -> String {
    format!("{LISTENER_LOG_PREFIX} [Hello World: {n}]")
}

/// Extract the sequence number from a chatter payload, i.e. the `N` out of
/// `'Hello World: N'` (talker, and `ros2 topic echo`'s `data:` value) or
/// `[Hello World: N]` (listener). Returns `None` when the payload doesn't have
/// the official demo shape.
pub fn parse_hello_world_n(rest: &str) -> Option<i64> {
    let inner = rest
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
        .unwrap_or(rest);
    inner
        .trim()
        .strip_prefix(TUTORIAL_PAYLOAD_PREFIX)?
        .trim()
        .parse()
        .ok()
}

/// Parsed talker (publisher) output.
#[derive(Debug)]
pub struct TalkerOutput {
    /// Number of [`TALKER_LOG_PREFIX`] lines found.
    pub published_count: usize,
    /// Sequence numbers extracted from `"Publishing: 'Hello World: N'"` lines.
    pub values: Vec<i64>,
}

/// Parsed listener (subscriber) output.
#[derive(Debug)]
pub struct ListenerOutput {
    /// Number of [`LISTENER_LOG_PREFIX`] lines found.
    pub received_count: usize,
    /// Sequence numbers extracted from `"I heard: [Hello World: N]"` lines.
    pub values: Vec<i64>,
}

/// Parsed action client output.
#[derive(Debug)]
pub struct ActionClientOutput {
    /// Whether the goal was accepted.
    pub goal_accepted: bool,
    /// Number of [`ACTION_FEEDBACK_PREFIX`] lines.
    pub feedback_count: usize,
    /// Whether the action completed.
    pub completed: bool,
}

/// Parse talker output, extracting `"Publishing: 'Hello World: N'"` lines.
pub fn parse_talker(output: &str) -> TalkerOutput {
    let mut values = Vec::new();
    let mut count = 0;
    for line in output.lines() {
        if let Some(rest) = extract_after(line, TALKER_LOG_PREFIX) {
            count += 1;
            if let Some(v) = parse_hello_world_n(rest) {
                values.push(v);
            }
        }
    }
    TalkerOutput {
        published_count: count,
        values,
    }
}

/// Parse listener output, extracting `"I heard: [Hello World: N]"` lines.
pub fn parse_listener(output: &str) -> ListenerOutput {
    let mut values = Vec::new();
    let mut count = 0;
    for line in output.lines() {
        if let Some(rest) = extract_after(line, LISTENER_LOG_PREFIX) {
            count += 1;
            if let Some(v) = parse_hello_world_n(rest) {
                values.push(v);
            }
        }
    }
    ListenerOutput {
        received_count: count,
        values,
    }
}

/// Parse action client output (the W5 fibonacci demo wording).
pub fn parse_action_client(output: &str) -> ActionClientOutput {
    let goal_accepted = action_goal_accepted(output);
    let feedback_count = output.matches(ACTION_FEEDBACK_PREFIX).count();
    let completed = output.contains(ACTION_RESULT_PREFIX);
    ActionClientOutput {
        goal_accepted,
        feedback_count,
        completed,
    }
}

/// Assert that the talker published at least `min_count` messages.
///
/// Panics with diagnostic output on failure.
pub fn assert_talker(output: &str, min_count: usize) -> TalkerOutput {
    let result = parse_talker(output);
    assert!(
        result.published_count >= min_count,
        "Talker: expected at least {} published messages, got {}.\nOutput:\n{}",
        min_count,
        result.published_count,
        output,
    );
    result
}

/// Assert that the listener received at least `min_count` messages.
///
/// Panics with diagnostic output on failure.
pub fn assert_listener(output: &str, min_count: usize) -> ListenerOutput {
    let result = parse_listener(output);
    assert!(
        result.received_count >= min_count,
        "Listener: expected at least {} received messages, got {}.\nOutput:\n{}",
        min_count,
        result.received_count,
        output,
    );
    result
}

/// Assert that the action client accepted a goal, received feedback, and completed.
///
/// Panics with diagnostic output on failure.
pub fn assert_action_client(output: &str) -> ActionClientOutput {
    let result = parse_action_client(output);
    assert!(
        result.goal_accepted && result.feedback_count > 0 && result.completed,
        "Action client: goal_accepted={}, feedback_count={}, completed={}.\nOutput:\n{}",
        result.goal_accepted,
        result.feedback_count,
        result.completed,
        output,
    );
    result
}

/// Assert that the values are monotonically non-decreasing.
pub fn assert_monotonic(values: &[i64]) {
    if values.len() < 2 {
        return;
    }
    for window in values.windows(2) {
        assert!(
            window[0] <= window[1],
            "Values are not monotonically increasing: {} > {} in {:?}",
            window[0],
            window[1],
            values,
        );
    }
}

// ---------------------------------------------------------------------------
// RFC-0052 / phase-296 W3b.4/.5 — contract-monitor parity fixture markers.
// The rule ids are the play_launch runtime-enforcement vocabulary (RFC-0050),
// so the same contract yields the same rule string on either runtime.
// ---------------------------------------------------------------------------

/// `contract-monitor-diagsink` per-status prefix (`"DIAG rule=<id> hw=<ep>"`).
pub const CONTRACT_MONITOR_DIAG_PREFIX: &str = "DIAG rule=";

/// Readiness marker of the `contract-monitor-diagsink` observer (its banner
/// contains "Listener", like the other sink fixtures).
pub const CONTRACT_MONITOR_DIAGSINK_READY_MARKER: &str = "diagsink Listener";

/// Publisher-rate-contract violation rule id (`min_rate_hz` guarantee).
pub const RULE_RATE_HIERARCHY_RUNTIME: &str = "rate-hierarchy-runtime";

/// Subscriber late-take violation rule id (`max_latency_ms` assumption: a
/// take later than it, publish to take).
pub const RULE_LATE_TAKE_RUNTIME: &str = "late-take-runtime";

/// Path max-latency violation rule id (a contracted path's `max_latency`).
pub const RULE_MAX_LATENCY_RUNTIME: &str = "max-latency-runtime";

/// Input-triggered route latency violation rule id (phase10-B3).
pub const RULE_ROUTE_LATENCY_RUNTIME: &str = "route-latency-runtime";

// GitHub #7749.
/// A weakly-hard callback's misses in its last `K` jobs exceeded its
/// contract's `m` (`miss: { max: m, in: K }`).
pub const RULE_MISS_WINDOW_RUNTIME: &str = "miss-window-runtime";

/// The log floor's line for one verdict, printed at detection by every image:
/// `contract violation: <rule> <fqn> <measured name>=.. <declared name>=..`.
/// MIRRORS `log_violation` in `nros-node/src/executor/monitor.rs`.
pub const CONTRACT_VIOLATION_LOG_PREFIX: &str = "contract violation: ";

/// The weakly-hard example node's line for each job it overruns on purpose
/// (`examples/workspaces/rust`, `miss_window_bringup`).
pub const WEAKLY_HARD_OVERRUN_PREFIX: &str = "WH_OVERRUN ";

/// The drain-and-report hook's line for one stored verdict, printed when the
/// image is built with `CONFIG_NROS_VIOLATION_DRAIN_REPORT`:
/// `contract violation #<seq>: <rule> <fqn> measured=.. declared=..`.
/// MIRRORS the `format!` in `nros-node/src/executor/monitor.rs`.
pub const CONTRACT_VIOLATION_PREFIX: &str = "contract violation #";

/// The arming line's tail (`contract monitors armed (..); <n> verdict(s)
/// before arming suppressed`), from `nros-node/src/executor/spin.rs`.
pub const MONITORS_ARMED_SUPPRESSED_MARKER: &str = "before arming suppressed";

/// Printed by the Zephyr shim's trampoline as a spawned sched task's thread
/// starts (`nros_zephyr_sched_task_trampoline`).
pub const ZEPHYR_SCHED_TASK_ENTERED_MARKER: &str = "[nros] sched task entered";

/// Emitted by `nros-board-zephyr`'s `run_sched_tasks` when a real-time sched task's
/// kernel EDF deadline is applied (phase-296 W5.5). MIRRORS the literal
/// `::log::info!` prefix in `nros-board-zephyr/src/entry_sched_tasks.rs`
/// (`apply_sched_task_deadline`) AND the C/C++ arm's `zephyr_apply_sched_task_deadline`
/// in `nros-board-zephyr/c/zephyr_run_sched_tasks.c` — keep all three in lockstep
/// (the no_std board crate cannot depend on this crate).
pub const ZEPHYR_EDF_DEADLINE_MARKER: &str = "nros: EDF deadline set sched_task=";

/// issue 1537 — the HEADER of the Zephyr boot report
/// (`nros_zephyr_report_sched_task_vs_transport`, `zephyr/nros_platform_zephyr_shims.c`,
/// called by BOTH sched task arms after the session opens and before any sched task runs):
/// printed once, on the first sched task whose RAW k_thread priority ties or outranks
/// the least urgent transport task the kernel actually created. The Zephyr twin
/// of FreeRTOS's `report_sched_tasks_above_transport`. MIRRORS the `printk` literal
/// there — keep in lockstep (the C shim cannot depend on this crate).
///
/// A test asserts its ABSENCE on an image whose sched tasks must sit below the
/// transport: the derived-sched-task cell of `sched_dims_applied_e2e`, where a
/// `nros::main!` that regressed to the Kconfig defaults projection puts both
/// sched tasks inside the lowered band and this line is the runtime signal.
pub const ZEPHYR_SCHED_TASK_MEETS_TRANSPORT_MARKER: &str =
    "nros: sched task priority meets the transport band";

/// issue 1537 — the report's OTHER line: printed once when the image created no
/// task at an explicit priority, so there is no transport band to judge a sched task
/// against. Its absence is what makes [`ZEPHYR_SCHED_TASK_MEETS_TRANSPORT_MARKER`]'s
/// absence mean "judged and below", rather than "never judged". MIRRORS the
/// `printk` literal in the same function — keep in lockstep.
pub const ZEPHYR_SCHED_TASK_NOT_CHECKED_MARKER: &str =
    "nros: sched task priorities NOT checked against the transport";

/// issue 1537 — printed by the Zephyr Rust sched task arm (`ZephyrBoard::run_sched_tasks`,
/// `nros-board-zephyr/src/entry_sched_tasks.rs`) once the boot sched task is set up, AFTER
/// the transport report ran. MIRRORS the `::log::info!` literal there — keep in
/// lockstep. A single-executor image prints `zephyr workspace entry up` instead
/// and never reaches the report at all, so this line is what makes a SILENT
/// report mean "judged" rather than "never called" — measured: the first build of
/// the derived-sched-task fixture derived no table, booted single-executor, and a
/// silence-only assert passed it.
pub const ZEPHYR_MULTI_SCHED_TASK_ENTRY_UP_MARKER: &str =
    "nros: zephyr multi-sched-task entry up (";

/// [`ZEPHYR_MULTI_SCHED_TASK_ENTRY_UP_MARKER`] with the sched task COUNT, so a cell can pin
/// how many sched tasks the image runs rather than only that it runs some.
pub fn zephyr_multi_sched_task_entry_up_line(sched_tasks: usize) -> String {
    format!("{ZEPHYR_MULTI_SCHED_TASK_ENTRY_UP_MARKER}{sched_tasks} sched tasks")
}

/// The branch signal of the native multi-sched-task entry
/// (`nros-board-linux`'s `run_sched_tasks`). Both of its boot outcomes carry it —
/// `multi-sched-task entry needs a live session` (no router, abort) and
/// `multi-sched-task run — N sched task(s)` (router reachable) — and the
/// single-sched-task `BoardEntry::run` path carries neither, so its presence is
/// which branch the macro emitted.
///
/// A constant because the literal drifted: phase-536 renamed the board's
/// strings to `multi-sched-task` and the test's to `multi-sched_task`, so the
/// positive assertion failed on every run and the NEGATIVE one (the
/// single-sched-task path must not print it) passed vacuously.
pub const MULTI_SCHED_TASK_MARKER: &str = "multi-sched-task";

/// Emitted by the NuttX board seam (`nuttx_run_sched_tasks.c`,
/// `nros_nuttx_apply_current_sporadic` — shared by the C/C++ AND Rust sched task
/// arms) when the kernel actually accepted SCHED_SPORADIC for a sched task
/// (phase-296 W5.9). MIRRORS the printf literal there — keep in lockstep.
pub const NUTTX_SPORADIC_MARKER: &str = "nros: sporadic budget set sched_task=";

/// The honest-fallback sibling: printed when a sched task DECLARED a sporadic
/// budget but the running kernel lacks `CONFIG_SCHED_SPORADIC` (the
/// executor's cooperative Sporadic SchedContext stays the enforcement).
/// MIRRORS the printf literal in `nuttx_run_sched_tasks.c` — keep in lockstep.
pub const NUTTX_SPORADIC_FALLBACK_MARKER: &str = "nros: sporadic budget declared for sched_task=";

/// Emitted by the ThreadX board (`nros-board-threadx/src/entry.rs`, both the
/// boot reprioritize and the spawn path) when the kernel ACCEPTED a sched task's
/// preemption threshold (phase-296 W5.10, the non_preempt_scope dim).
/// MIRRORS the `B::println` literal there — keep in lockstep.
pub const THREADX_PREEMPT_MARKER: &str = "nros: preempt threshold set sched_task=";

/// Emitted by the Zephyr board when the kernel ACCEPTED a sched task's CPU pin
/// (phase-296 W5.11, the `placement` dim). MIRRORS the `::log::info!` prefix
/// in `nros-board-zephyr/src/entry_sched_tasks.rs` (`apply_boot_sched_task_core_pin`) AND the
/// `printk` literal in the C/C++ arm's `zephyr_apply_boot_core_pin`
/// (`nros-board-zephyr/c/zephyr_run_sched_tasks.c`) — keep all three in lockstep
/// (the no_std board crate cannot depend on this crate).
pub const ZEPHYR_CORE_PIN_MARKER: &str = "nros: core pin sched_task=";

/// The honest-fallback sibling: printed when a sched task DECLARED a `core` but the
/// running image cannot honor the pin (`CONFIG_SCHED_CPU_MASK_PIN_ONLY` off /
/// no SMP / bad cpu) — the sched task runs unpinned, loudly. MIRRORS the `FAILED`
/// literals in both Zephyr arms — keep in lockstep.
pub const ZEPHYR_CORE_PIN_FALLBACK_MARKER: &str = "nros: core pin FAILED sched_task=";

/// issue 0260 — the CPU a sched task was OBSERVED running on, printed from the sched task's
/// own thread.
///
/// Distinct from [`ZEPHYR_CORE_PIN_MARKER`], which reports only that the kernel
/// ACCEPTED the pin. On a uniprocessor image that acceptance is true and says
/// nothing: a pin to cpu 0 is accepted and cpu 0 is the only CPU. This marker
/// is what an SMP fixture must assert on; without it the SMP image proves
/// exactly what native_sim already proves.
///
/// ABSENT on an image that cannot answer (no `CONFIG_SMP` — the posix arch does
/// not provide `arch_proc_id`), rather than reporting a fabricated `cpu 0`.
pub const ZEPHYR_CORE_PIN_OBSERVED_MARKER: &str = "nros: core pin observed sched_task=";

/// issue 0260 — the SMP fixture's exact expected line.
///
/// The PREFIX above is not a sufficient assertion for the placement cell: it
/// matches `running_on=0` just as happily, and 0 is where an unpinned sched task
/// lands anyway. The cell must pin the VALUE, so the value is part of the
/// constant — including the sched task name, because `smp_bringup` declares the
/// `core` on `high` and a different sched task reporting it would not be the same
/// claim.
/// issue 0750 — BOARD-NEUTRAL on purpose. The NuttX board
/// (`nros_nuttx_report_observed_cpu`) prints this identical line, so a
/// `ZEPHYR_`-prefixed name would be drift by construction: the first NuttX cell
/// would grep a Zephyr-named constant, and the next person to slim the Zephyr
/// banner would have no way to know a second board depended on it. One literal,
/// one name, both boards.
pub const CORE_PIN_OBSERVED_CPU1: &str = "nros: core pin observed sched_task=`high` running_on=1";

/// Deprecated alias kept so the rename lands without touching the Zephyr cell in
/// the same commit. Remove once the NuttX cell exists and both read the
/// board-neutral name.
pub const ZEPHYR_CORE_PIN_OBSERVED_CPU1: &str = CORE_PIN_OBSERVED_CPU1;

/// Emitted by the NuttX board seam (`nuttx_run_sched_tasks.c`,
/// `nros_nuttx_apply_current_affinity` — shared by the C/C++ AND Rust sched task
/// arms) when the kernel accepted a sched task's SMP core pin (phase-296 W5.11, the
/// placement dim). The board-agnostic literal is identical to the Zephyr arm's;
/// kept board-scoped here for lockstep clarity. MIRRORS the printf literal in
/// `nuttx_run_sched_tasks.c` — keep in lockstep.
pub const NUTTX_CORE_PIN_MARKER: &str = "nros: core pin sched_task=";

/// phase-302 W3 (issue 0263) — the nuttx Rust arm's sched-task-priority adopt
/// marker (`nros_nuttx_apply_current_priority`, nuttx_run_sched_tasks.c).
pub const NUTTX_SCHED_TASK_PRIORITY_MARKER: &str = "nros: sched task priority set sched_task=";

/// The loud-failure sibling: printed when a sched task DECLARED a
/// `[tasks.*.nuttx] priority` but `pthread_setschedparam` rejected it — the
/// sched task runs at its INHERITED priority, loudly. MIRRORS the `FAILED` printf in
/// `nuttx_run_sched_tasks.c` — keep in lockstep.
///
/// issue 0579 / phase-358 W4 — this const exists because the e2e cell spelled
/// the note as a bare literal, which is the thing that lets a marker be slimmed
/// out from under a test.
pub const NUTTX_SCHED_TASK_PRIORITY_FAILED_MARKER: &str =
    "nros: sched task priority FAILED sched_task=";

/// issue 0636 — the FreeRTOS seam's sched-task-priority markers
/// (`freertos_apply_sched_task_priority`, freertos_run_sched_tasks.c). The literals are the
/// SAME strings the NuttX seam prints; kept board-scoped here for lockstep
/// clarity, exactly as the two core-pin markers are.
///
/// These exist because until 0636 FreeRTOS printed no sched-task-priority marker in
/// EITHER language, so #579's "every declaring sched task adopts or says why" was
/// enforced on NuttX alone — and a boot task that adopted nothing at all had no
/// cell that could see it.
pub const FREERTOS_SCHED_TASK_PRIORITY_MARKER: &str = "nros: sched task priority set sched_task=";

/// The loud-failure sibling of [`FREERTOS_SCHED_TASK_PRIORITY_MARKER`]: printed when
/// a sched task DECLARED a priority this build cannot express (>= `configMAX_PRIORITIES`).
/// `xTaskCreate` would clamp such a value SILENTLY, which makes a mis-authored
/// table read as honored. MIRRORS the `FAILED` literal in
/// `freertos_run_sched_tasks.c` — keep in lockstep.
pub const FREERTOS_SCHED_TASK_PRIORITY_FAILED_MARKER: &str =
    "nros: sched task priority FAILED sched_task=";

/// The Zephyr seam's boot-sched-task priority markers, printed by
/// `zephyr_run_sched_tasks.c` (C/C++) and `entry_sched_tasks.rs` (Rust) after
/// the boot thread adopts `sched_tasks[0]`'s priority, from the value
/// `k_thread_priority_get` reads back. Zephyr 3.7 has no tracing hook in
/// `k_thread_priority_set`, so before these a boot sched task that kept the
/// main-thread default left no trace. The same literals as the FreeRTOS and
/// NuttX seams.
pub const ZEPHYR_SCHED_TASK_PRIORITY_MARKER: &str = "nros: sched task priority set sched_task=";

/// The loud-failure sibling of [`ZEPHYR_SCHED_TASK_PRIORITY_MARKER`]: the kernel
/// reports a priority other than the declared one after the set.
pub const ZEPHYR_SCHED_TASK_PRIORITY_FAILED_MARKER: &str =
    "nros: sched task priority FAILED sched_task=";

/// Render the per-sched-task form of a sched-task-priority marker, so a test can assert
/// that a SPECIFIC sched task adopted a SPECIFIC declared priority rather than that
/// some sched task adopted something.
///
/// Board-neutral on purpose: the NuttX and FreeRTOS seams print the identical
/// line, so they share ONE renderer. A second per-kernel spelling of this is
/// exactly how the two seams came to differ in the first place (0636).
///
/// issue 0579 / phase-358 W4 — the reason this exists. The sched-task-priority cell
/// asserted `log.contains(NUTTX_SCHED_TASK_PRIORITY_MARKER)`, which one spawned sched task
/// satisfies for the whole image; the boot sched task dropped its declared priority
/// for the life of the bug with that assert green. The rule is "every DECLARING
/// sched task adopts or says why", so the gate has to name the sched tasks (the issue-0196
/// class: gate coverage narrower than the rule it enforces).
pub fn sched_task_priority_line(marker: &str, sched_task: &str, priority: u32) -> String {
    format!("{marker}`{sched_task}` prio={priority}")
}

/// The honest-fallback sibling: printed when a sched task DECLARED a `core` but the
/// NuttX image lacks `CONFIG_SMP` (or the kernel rejected the pin) — the sched task
/// runs unpinned, loudly. MIRRORS the `FAILED` literals in both NuttX seams —
/// keep in lockstep.
pub const NUTTX_CORE_PIN_FALLBACK_MARKER: &str = "nros: core pin FAILED sched_task=";

/// Emitted by the FreeRTOS board seam (`freertos_run_sched_tasks.c`) over the
/// semihosting console when a sched task's SMP core pin is applied
/// (`vTaskCoreAffinitySet` on a `configUSE_CORE_AFFINITY` build) — phase-296
/// W5.11, the placement dim. Board-agnostic literal; kept board-scoped for
/// lockstep clarity. MIRRORS the `semihosting_write0` literal — keep in lockstep.
pub const FREERTOS_CORE_PIN_MARKER: &str = "nros: core pin sched_task=";

/// The honest-fallback sibling: printed when a sched task DECLARED a `core` but the
/// FreeRTOS build is uniprocessor (no `configUSE_CORE_AFFINITY`) — the sched task
/// runs unpinned, loudly (before W5.11 this was a SILENT `(void)task`). MIRRORS
/// the `FAILED` literal in `freertos_run_sched_tasks.c` — keep in lockstep.
pub const FREERTOS_CORE_PIN_FALLBACK_MARKER: &str = "nros: core pin FAILED sched_task=";

/// Emitted by the ThreadX board (`nros-board-threadx/src/entry.rs`,
/// `apply_sched_task_core_exclude`, boot + spawned) when the kernel accepted a sched task's
/// SMP core pin (`tx_thread_smp_core_exclude` — the placement dim's ThreadX
/// realization, RFC-0052's "SMP core exclude"), phase-296 W5.13. Board-agnostic
/// literal; MIRRORS the `B::println` literal there — keep in lockstep.
pub const THREADX_CORE_PIN_MARKER: &str = "nros: core pin sched_task=";

/// The honest-fallback sibling: printed when a sched task DECLARED a `core` but the
/// ThreadX build lacks `TX_THREAD_SMP` (no core-affinity API) — the sched task runs
/// unpinned, loudly. MIRRORS the `FAILED` literal in `entry.rs` — keep in
/// lockstep.
pub const THREADX_CORE_PIN_FALLBACK_MARKER: &str = "nros: core pin FAILED sched_task=";

/// Emitted by the ThreadX board (`nros-board-threadx/src/entry.rs`, boot +
/// spawned) when a sched task's round-robin time slice was applied
/// (`tx_thread_create` slice param / `tx_thread_time_slice_change`), phase-296
/// issue #0266. ThreadX honors a per-thread slice unconditionally, so this is
/// accept-only (no fallback). MIRRORS the `B::println` literal there — keep in
/// lockstep.
pub const THREADX_TIME_SLICE_MARKER: &str = "nros: time slice set sched_task=";

/// Emitted by the LINUX board (`nros-board-linux/src/lib.rs`,
/// `apply_sched_task_affinity`, boot + spawned) when `sched_setaffinity` pinned a
/// sched task thread to its declared `core` (phase-296 W5.13, the placement dim). A
/// Linux host is genuinely multi-core and the call needs no privilege, so this
/// is the FIRST RUNTIME accept-arm proof of the core-pin consumer (issue 0260).
/// MIRRORS the `B::println` literal there — keep in lockstep.
pub const LINUX_CORE_PIN_MARKER: &str = "nros: core pin sched_task=";

/// The honest-fallback sibling: printed when `sched_setaffinity` rejects a
/// declared `core` (bad cpu id) — the sched task runs unpinned, loudly. MIRRORS the
/// `FAILED` literal in `nros-board-linux/src/lib.rs` — keep in lockstep.
pub const LINUX_CORE_PIN_FALLBACK_MARKER: &str = "nros: core pin FAILED sched_task=";

/// issue 0680 — the `errno-isolation` fixture's verdict lines.
///
/// The fixture proves newlib's `errno` is PER-THREAD on threadx-riscv64: one
/// task is driven into a failing `write(-1, …)` while another observes its
/// own. Before issue 0680 both resolved through one `_impure_ptr`.
///
/// Three markers rather than one, because "no PASS" has three very different
/// causes and a test that cannot tell them apart is the kind this fixture
/// exists to replace: SETUP means the probe never fired (the image could not
/// spawn, or `write(-1, …)` did not fail) and proves NOTHING about errno;
/// FAIL means the observer saw the victim's value, which is the bug; PASS
/// means isolation held. MIRRORS the `printf` literals in
/// `examples/rv-virt-threadx/c/errno-isolation/src/main.c` — keep in
/// lockstep.
/// Common prefix of ALL three verdicts, so a harness can wait for "the fixture
/// decided" rather than for one outcome — waiting on PASS alone turns a real
/// FAIL into a timeout, which reads as a hang and hides the finding.
pub const ERRNO_ISOLATION_VERDICT: &str = "errno-isolation: verdict";
pub const ERRNO_ISOLATION_PASS: &str = "errno-isolation: verdict PASS per-thread errno";

/// issue 1795 — the ThreadX typed-carrier fixture's publish line
/// (`examples/rv-virt-threadx/c/typed-carrier/src/Talker.c` prints
/// `[typed_carrier] sent: <n>`). Keep in sync with that `printf`.
pub const TYPED_CARRIER_SENT_PREFIX: &str = "[typed_carrier] sent:";

/// issue 1036 — the line `scripts/read-boot-report.py` prints when the record
/// names an arena exhaustion. Not output of the IMAGE: the image has no
/// console. It is the decoder's verdict over a dump of the halted guest, and
/// `zephyr_cortex_m_qemu` asserts on it the way an operator reads it.
pub const BOOT_REPORT_ARENA_EXHAUSTED: &str = "ARENA EXHAUSTED:";

// GitHub #6820.
/// The urgent level's report in the pass-tail handoff measurement
/// (`packages/testing/fixtures/pass-tail-handoff`, `urgent_pkg`):
/// `pass-tail handoff: urgent worst wait <us> us over <n> ticks`.
pub const PASS_TAIL_HANDOFF_PREFIX: &str = "pass-tail handoff: urgent worst wait ";

/// phase-521 W7 — the idle-wake witness's armed line, printed once its
/// subscription and timer are registered
/// (`packages/testing/nros-tests/bins/idle-wake-zephyr-mps2/src/Witness.c`).
pub const IDLE_WAKE_ARMED_MARKER: &str = "idle-wake: armed";

/// phase-521 W7 — the idle-wake witness's result line, printed at the end of
/// its window: `idle-wake: switch_ins=N wakes=K rx_wakes=R
/// rx_irqs=I fires=F window_ms=W max_late_us=L max_early_us=E`. Parsed by [`parse_idle_wake`].
pub const IDLE_WAKE_RESULT_PREFIX: &str = "idle-wake: switch_ins=";

/// The idle-wake witness's result, parsed from [`IDLE_WAKE_RESULT_PREFIX`]'s
/// line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleWake {
    /// Times the executor's thread was switched in over the window: its
    /// wakes, plus every resumption after a preemption or a reschedule pass
    /// in which nothing else ran. Reported, not bounded (issue 2666).
    pub switch_ins: u32,
    /// Times the executor's thread was switched in after it had BLOCKED:
    /// the wakes RFC-0113 D2.3 bounds.
    pub wakes: u32,
    /// The wakes with a receive interrupt since the previous wake: a frame
    /// arrived on the link, so the wake may have had its cause there. One
    /// interrupt explains one wake at most. A subset of `wakes`.
    pub rx_wakes: u32,
    /// Receive interrupts in the window, whatever the thread was doing: the
    /// link's own frame rate, and at least `rx_wakes`.
    pub rx_irqs: u32,
    /// Timer expiries inside the window.
    pub fires: u32,
    /// The window's length, first expiry to last.
    pub window_ms: u32,
    /// Worst lateness of an expiry's dispatch against its deadline.
    pub max_late_us: u64,
    /// Worst earliness of an expiry's dispatch against its deadline.
    pub max_early_us: u64,
}

/// phase-521 W7 (a) — the witness's arrival→dispatch line, printed after five
/// samples from a host talker: `arrival-latency: n=N min_us=A mean_us=B
/// max_us=C`. Parsed by [`parse_arrival_latency`].
pub const ARRIVAL_LATENCY_PREFIX: &str = "arrival-latency: n=";

/// The witness's arrival→dispatch result: microseconds from the last LAN9118
/// receive interrupt to the subscription callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrivalLatency {
    pub n: u32,
    pub min_us: u32,
    pub mean_us: u32,
    pub max_us: u32,
}

/// Parse the first arrival-latency line in `out`, if there is one.
pub fn parse_arrival_latency(out: &str) -> Option<ArrivalLatency> {
    let line = out
        .lines()
        .find_map(|l| l.find(ARRIVAL_LATENCY_PREFIX).map(|i| &l[i..]))?;
    let field = |name: &str| -> Option<u32> {
        let key = format!("{name}=");
        let start = line.find(&key)? + key.len();
        let rest = &line[start..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    Some(ArrivalLatency {
        n: field("n")?,
        min_us: field("min_us")?,
        mean_us: field("mean_us")?,
        max_us: field("max_us")?,
    })
}

/// Parse the first idle-wake result line in `out`, if there is one.
pub fn parse_idle_wake(out: &str) -> Option<IdleWake> {
    let line = out
        .lines()
        .find_map(|l| l.find(IDLE_WAKE_RESULT_PREFIX).map(|i| &l[i..]))?;
    let field = |name: &str| -> Option<u64> {
        let key = format!("{name}=");
        let start = line.find(&key)? + key.len();
        let rest = &line[start..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    Some(IdleWake {
        switch_ins: u32::try_from(field("switch_ins")?).ok()?,
        wakes: u32::try_from(field("wakes")?).ok()?,
        rx_wakes: u32::try_from(field("rx_wakes")?).ok()?,
        rx_irqs: u32::try_from(field("rx_irqs")?).ok()?,
        fires: u32::try_from(field("fires")?).ok()?,
        window_ms: u32::try_from(field("window_ms")?).ok()?,
        max_late_us: field("max_late_us")?,
        max_early_us: field("max_early_us")?,
    })
}

/// phase-511 A6 — the bare-metal MPS2-AN385 board's `init_hardware` banner
/// (`packages/boards/nros-board-mps2-an385/src/node.rs` prints it before the
/// executor opens). Keep in sync with that `hprintln!`.
pub const QEMU_BAREMETAL_BOARD_BANNER: &str = "nros QEMU Platform";

/// phase-511 A6 — the text every board's boot prints as it reaches
/// `Executor::open`, in either outcome (`Executor::open failed:` without a
/// peer). Boot reaching it is the `BoardEntryBoot` proof.
pub const EXECUTOR_OPEN_REACHED: &str = "Executor::open";

/// phase-381 — the graph probe's verdict line. Like `ERRNO_ISOLATION_PASS`,
/// this is not delivery: it is the fixture saying it saw the peer it was told
/// to expect, which is the only thing a discovery workload can assert.
/// phase-425 W5 — the sim-clock listener's per-second report:
/// `SIMCLOCK t=<n> ros=<n> wall=<n> ros_now_ms=<n> active=<bool> attached=<bool>`.
///
/// A prefix and not a whole line, because the test parses the FIELDS: the
/// numbers are the evidence, and a marker that only proves the line printed
/// would pass on a listener whose ROS timer never ticked.
pub const SIMCLOCK_REPORT_PREFIX: &str = "SIMCLOCK t=";

/// phase-425 W5 — the publisher has stopped sending `/clock` and is idling with
/// its session still open. The test waits for this before measuring the SILENT
/// half: a peer that exited would take its participant out of the graph, and a
/// listener that stops ticking because its peer vanished has demonstrated
/// nothing about simulated time.
pub const SIMCLOCK_PUB_STOPPED: &str = "SIMCLOCK_PUB_STOPPED";

pub const GRAPH_PROBE_SAW: &str = "GRAPH_PROBE_SAW";

/// phase-433 W6 — `qos-event-probe` delivered one QoS status event to an
/// application callback.
///
/// A PREFIX, not a whole line: the probe prints the four
/// `LivelinessChangedStatus` fields after it and the test reads the deltas, so
/// a marker matching only the line would pass on a callback that fired with
/// every counter zero — which is what a poll that finds nothing also produces.
pub const QOS_EVENT_LIVELINESS_CHANGED: &str = "QOS_EVENT LIVELINESS_CHANGED";

/// phase-433 W6 — the probe registered the callback, spun its whole budget and
/// observed nothing. Distinct from [`QOS_EVENT_PROBE_UNSUPPORTED`] on purpose:
/// "the backend declined" and "the backend accepted and never fired" are
/// different defects and the second is the one `produced` cannot see.
pub const QOS_EVENT_PROBE_NONE: &str = "QOS_EVENT_PROBE_NONE";

/// phase-433 W6 — the backend refused the event kind. The honest answer from a
/// backend whose `subscription_event_init` slot is NULL.
pub const QOS_EVENT_PROBE_UNSUPPORTED: &str = "QOS_EVENT_PROBE_UNSUPPORTED";

/// phase-433 W6 — the probe's capability line, printed BEFORE the outcome so a
/// failure can name which half broke.
pub const QOS_EVENT_SUPPORTS: &str = "QOS_EVENT_SUPPORTS";

/// phase-433 W6 — the probe has its subscription and its callback and is
/// spinning. The peer may start.
pub const QOS_EVENT_PROBE_READY: &str = "QOS_EVENT_PROBE_READY";

/// Issue 2039 — `matched-events-probe-c` has its publisher, its subscription
/// and all three C callbacks registered, and is spinning. The peers may start.
pub const MATCHED_PROBE_READY: &str = "matched-events-probe-c: READY";

/// Issue 2039 — the C publisher's MATCHED callback fired. A PREFIX: the probe
/// prints `current=<n> change=<d> total=<n>` after it, and the test reads the
/// counts.
pub const MATCHED_PROBE_PUB: &str = "matched-events-probe-c: PUB_MATCHED";

/// Issue 2039 — the C subscription's MATCHED callback fired (same fields).
pub const MATCHED_PROBE_SUB: &str = "matched-events-probe-c: SUB_MATCHED";

/// Issue 2039 — the C subscription's `LivelinessChanged` callback fired; the
/// probe prints `alive=<n> alive_change=<d>` after it.
pub const MATCHED_PROBE_LIVELINESS: &str = "matched-events-probe-c: LIVELINESS";

/// Issue 2039 — a C setter was refused (the backend does not generate that
/// event); the probe exits 3.
pub const MATCHED_PROBE_UNSUPPORTED: &str = "matched-events-probe-c: UNSUPPORTED";

/// phase-381 verification — the probe exercised ALL ELEVEN graph slots against
/// a live peer and every one answered.
///
/// Distinct from [`GRAPH_PROBE_SAW`], which reports only that the peer was
/// enumerated. `check-rmw-slot-producers` calls all eleven `produced`, but that
/// means something writes and reads the slot — NOT that either met a real ROS 2
/// node. Issue 0903 was nine slots that had never been called at all sitting
/// behind two that had.
pub const GRAPH_PROBE_ALL_SLOTS_OK: &str = "GRAPH_PROBE_ALL_SLOTS_OK";

/// Issue 1978 — the probe's `count_services` answer on the peer's
/// `/<node>/get_parameters`, followed by the count. Present only when the slot
/// ANSWERED (an `Unsupported` prints `GRAPH_SLOT_UNSUPPORTED count_services`
/// instead), so its presence is what proves a ROS 2 service was counted.
pub const GRAPH_COUNT_SERVICES: &str = "GRAPH_COUNT_SERVICES ";

// ---------------------------------------------------------------------------
// phase-467 Row 8 — the graph-CHANGE edge (`graph-probe`'s watch mode).
//
// Eleven graph slots answer "what is in the graph". This one answers "the
// graph MOVED", which nothing in the tree could observe before: the vtable
// slot existed from phase-376 W4 and no backend filled it, so the eleven
// green slots above were compatible with a graph that never notified anyone.
// ---------------------------------------------------------------------------

/// The probe has a graph-change guard condition, has seen the peer, and has
/// latched its edge count. Everything after this line is caused by a change
/// that happened AFTER arming — which is what makes killing the peer a real
/// subject rather than a re-reading of the startup burst.
///
/// A PREFIX: the latched count follows, so a reader can tell "armed at 0"
/// from "armed at 40" when a failure has to be explained.
pub const GRAPH_PROBE_CHANGE_ARMED: &str = "GRAPH_PROBE_CHANGE_ARMED";

/// The backend fired the graph-change edge after arming, and the executor
/// dispatched it as a guard-condition callback on the spin thread.
///
/// Distinct from [`GRAPH_PROBE_CHANGE_UNSUPPORTED`] on purpose, and for the
/// reason [`QOS_EVENT_PROBE_NONE`] is distinct from
/// [`QOS_EVENT_PROBE_UNSUPPORTED`]: "the backend declined" and "the backend
/// accepted and never fired" are different defects, and the second is the one
/// a `produced` classification cannot see. `check-rmw-slot-producers`'s own
/// report says so — a Rust backend reads as filled whether or not it
/// implements the trait method.
pub const GRAPH_PROBE_CHANGE_FIRED: &str = "GRAPH_PROBE_CHANGE_FIRED";

/// The backend has no graph-change edge, said so before anything was
/// allocated, and the probe made no guard condition. The honest answer from
/// XRCE or uORB.
pub const GRAPH_PROBE_CHANGE_UNSUPPORTED: &str = "GRAPH_PROBE_CHANGE_UNSUPPORTED";

/// The backend ACCEPTED the callback and never fired it within the budget.
/// The failure mode the eleven enumeration slots cannot produce and this cell
/// exists to catch.
pub const GRAPH_PROBE_CHANGE_NONE: &str = "GRAPH_PROBE_CHANGE_NONE";

// ---------------------------------------------------------------------------
// Issue 1495 — publisher identity (`graph-probe` with `GRAPH_PROBE_GID`, and
// the stock `message_info_peer.py`). Each carries 48 hex digits: a whole
// 24-byte `rmw_gid_t::data`.
// ---------------------------------------------------------------------------

/// The probe's entities exist; a peer may be started against them.
pub const GRAPH_PROBE_GID_READY: &str = "GRAPH_PROBE_GID_READY";
/// What our publisher's `get_gid()` reports for itself.
pub const GRAPH_PROBE_PUB_GID: &str = "GRAPH_PROBE_PUB_GID ";
/// `MessageInfo::publisher_gid` of a sample our subscription took.
pub const GRAPH_PROBE_TAKE_GID: &str = "GRAPH_PROBE_TAKE_GID ";
/// Our subscription took a sample and the backend reported NO metadata —
/// Cyclone's state before the `take_with_info` dispatch.
pub const GRAPH_PROBE_TAKE_ABSENT: &str = "GRAPH_PROBE_TAKE_ABSENT";
/// Our graph's endpoint gid for the peer publishing on the probe's sub topic.
pub const GRAPH_PROBE_PEER_GRAPH_GID: &str = "GRAPH_PROBE_PEER_GRAPH_GID ";
/// The stock peer's subscription exists.
pub const MESSAGE_INFO_PEER_READY: &str = "PEER_READY";
/// `rmw_message_info_t::publisher_gid.data` as a STOCK rmw read it off one of
/// our samples.
pub const MESSAGE_INFO_PEER_TAKE_GID: &str = "PEER_TAKE_GID ";

// ---------------------------------------------------------------------------
// phase-479 W5 (RFC-0102 D5) — the runtime-logger arena knob
// (`log-arena-probe`, `tests/log_arena_knob.rs`).
// ---------------------------------------------------------------------------

/// A PREFIX: `capacity=<n> in_use=<m>` follows, the probe's own reading of
/// `nros_log::dynamic_logger_capacity()` / `dynamic_loggers_in_use()`, then
/// (issue 1037) `max_level=<0..6> buffer=<n> early=<n> rosout=<n>
/// clock=<0|1>` — the rest of the `[knobs.log]` tenant as the image reads it.
pub const LOG_ARENA_PROBE_LINE: &str = "log-arena-probe: ";

// ---------------------------------------------------------------------------
// issue 1712 — the workspace cmake road's APP rung (`image-env-probe-c`,
// `tests/image_env_cmake_knob.rs`).
// ---------------------------------------------------------------------------

/// A PREFIX: `max_handles=<n> info_enabled=<0|1> warn_enabled=<0|1>` follows —
/// the C header's `NROS_EXECUTOR_MAX_HANDLES` and whether nros-log's
/// compile-time ceiling admits INFO / WARN on a logger set to DEBUG.
pub const IMAGE_ENV_PROBE_LINE: &str = "image-env-probe-c: ";

// GitHub #7448.
/// The one line `bins/subscription-burst-{c,cpp}` print: `<lang> got=<n>`, the
/// delivery times in seconds since the first publish, then `s -> PROMPT` or
/// `s -> LATE`.
pub const SUBSCRIPTION_BURST_LINE: &str = "BURST ";

/// phase-481 W4 — the workspace twin of [`IMAGE_ENV_PROBE_LINE`]
/// (`fixtures/image_config_ws`, `probe_pkg`): the same three fields, printed by
/// a component in a GENERATED workspace entry.
pub const IMAGE_CONFIG_PROBE_LINE: &str = "image-config-probe: ";

/// A PREFIX of `read-boot-report.py`'s line for the runtime-logger arena:
/// `<in use> of <capacity> slots` follows.
pub const BOOT_REPORT_RUNTIME_LOGGERS: &str = "runtime loggers";

/// A PREFIX of `nros-mem-report.py`'s capacity line under
/// `## runtime loggers`: `<n> loggers` follows.
pub const MEM_REPORT_RUNTIME_LOGGER_CAPACITY: &str = "capacity       ";

// ---------------------------------------------------------------------------
// phase-467 Q4 — the `/rosout` bridge (`rosout-talker`), ledger row
// `c:logging_rosout_enabled`.
//
// The subject is not delivery of a message the app built; it is whether a LOG
// CALL reaches an operator's `ros2 topic echo /rosout`. Those are different
// questions: every other pubsub cell publishes a struct the test author wrote,
// and this one publishes whatever the runtime happened to log, through a sink
// installed in `nros_log`'s dispatch walk.
// ---------------------------------------------------------------------------

/// The probe's node exists. Since phase-556 W13 the executor creates the
/// node's `/rosout` writer on the next spin and the node builder has already
/// started the queue, so records raised after this line have somewhere to go.
pub const ROSOUT_PROBE_READY: &str = "ROSOUT_PROBE_READY";

/// A PREFIX (Rust probe only): the running total of records the executor's
/// writers have published (`nros::rosout::published`) follows.
pub const ROSOUT_PROBE_PUMPED: &str = "ROSOUT_PROBE_PUMPED";

/// The run ended. The Rust probe follows it with its accounting: `pumped=`,
/// `dropped=`, `suppressed=`, so a short echo can be told apart from a full
/// queue.
pub const ROSOUT_PROBE_DONE: &str = "ROSOUT_PROBE_DONE";

/// The XRCE backend's line when a service server finds every slot taken
/// (`nros-rmw-xrce`'s `session.c`, `"no free %s slot for '%s'"` with the
/// service-server kind). A server that hit it does not exist: the image runs
/// on without it (issue 3021).
pub const XRCE_SERVICE_SERVER_SLOT_REFUSED: &str = "no free service server slot for";

/// The RUNTIME's line when a node's six parameter services could not all be
/// created (`nros_node`'s parameter-service registration). The node runs on
/// without them, which no publish count shows (issue 3021).
pub const PARAM_SERVICES_REFUSED: &str = "parameter services could not be created for node";

/// The RUNTIME's line when a node's `/rosout` writer could not be created
/// (`nros_node`'s `report_rosout_refused`). A probe that prints it published
/// nothing for that node.
pub const ROSOUT_WRITER_REFUSED: &str = "/rosout could not be created for node";

/// The RUNTIME's line when the transport refused a `/rosout` publish.
pub const ROSOUT_PUBLISH_REFUSED: &str = "a /rosout publish was refused";

/// The RUNTIME's line when `nros_log`'s appendable sink list was already full
/// (`MAX_ADDED_SINKS`), so the queue is NOT installed. Its own line because
/// "no records arrived" otherwise reads identically to a transport failure.
pub const ROSOUT_QUEUE_REFUSED: &str = "the /rosout log queue could not be installed";

// ---------------------------------------------------------------------------
// phase-433 W6 — the ADVERTISED-STATE probe (`advertised-state-probe`).
//
// Four slot families that are `produced` and have never met a peer: matched
// counts, the publisher GID, the actual-QoS read-back (issue 0823) and
// `get_serialization_format`. The probe prints what OUR side says; the test
// asks a stock ROS 2 peer the same questions about the same entities.
// ---------------------------------------------------------------------------

/// Every advertised-state slot the probe needs is non-NULL in this backend's
/// vtable. Printed before any entity exists, so a backend that fills none of
/// them (zenoh, XRCE, uORB) fails here rather than somewhere downstream.
pub const ADV_PROBE_SLOTS_OK: &str = "ADV_PROBE_SLOTS_OK";

/// The publisher and subscription are open and every read-back has been
/// printed. The peer can be started once this appears.
pub const ADV_PROBE_READY: &str = "ADV_PROBE_READY";

/// `get_serialization_format`'s answer, verbatim.
pub const ADV_FORMAT: &str = "ADV_FORMAT ";

/// `get_gid_for_publisher`'s 24 bytes as 48 lowercase hex digits.
pub const ADV_GID: &str = "ADV_GID ";

/// The profile the probe ASKED for, as `key=value` pairs.
///
/// Printed alongside the granted one because the comparison between them is
/// the point: issue 0823 found the runtime reporting the request AS the grant,
/// and a probe that printed only the grant could not tell the two apart.
pub const ADV_QOS_REQUESTED: &str = "ADV_QOS_REQUESTED ";

/// `publisher_get_actual_qos`'s answer, same field order.
pub const ADV_QOS_PUB_GRANTED: &str = "ADV_QOS_PUB_GRANTED ";

/// `subscription_get_actual_qos`'s answer, same field order.
pub const ADV_QOS_SUB_GRANTED: &str = "ADV_QOS_SUB_GRANTED ";

/// `publisher_count_matched_subscriptions` reached ≥ 1 — a peer's SUBSCRIPTION
/// matched our writer.
pub const ADV_PUB_MATCHED_ROSE: &str = "ADV_PUB_MATCHED_ROSE";

/// …and came back to 0 after that peer left. The second edge is the one a
/// constant-returning stub cannot fake.
pub const ADV_PUB_MATCHED_FELL: &str = "ADV_PUB_MATCHED_FELL";

/// `subscription_count_matched_publishers` reached ≥ 1 — a peer's PUBLISHER
/// matched our reader.
pub const ADV_SUB_MATCHED_ROSE: &str = "ADV_SUB_MATCHED_ROSE";

/// …and came back to 0 after that peer left.
pub const ADV_SUB_MATCHED_FELL: &str = "ADV_SUB_MATCHED_FELL";

// ---------------------------------------------------------------------------
// GitHub #7388 -- the C++ publisher graph/gid probe
// (`bins/publisher-graph-gid-probe-cpp`): two publishers, the zero-argument
// `get_subscription_count()` of each and both forms of `get_gid()`.
// ---------------------------------------------------------------------------

/// Both publishers exist and their gid lines are printed.
pub const PUB_GRAPH_GID_READY: &str = "pub-graph-gid-probe-cpp: READY";

/// One publisher's gids: `pub=<name> upstream=<hex> identifier=<null|text>
/// buffer=<hex> buffer_rc=<n>`.
pub const PUB_GRAPH_GID_LINE: &str = "pub-graph-gid-probe-cpp: GID ";

/// The two zero-argument counts, `listened=<n> unlistened=<n>`: the first
/// reading, then each change.
pub const PUB_GRAPH_GID_COUNT: &str = "pub-graph-gid-probe-cpp: COUNT ";

/// The control run's count on a never-created publisher, `count=<n>`.
pub const PUB_GRAPH_GID_CONTROL: &str = "pub-graph-gid-probe-cpp: CONTROL ";

/// The line the zero-argument `get_subscription_count()` logs, once, when it
/// cannot read the graph and answers 1 (`rclcpp/publisher.hpp`'s
/// `NROS_RCLCPP_SUBSCRIPTION_COUNT_UNKNOWN_RUNTIME`, its first sentence).
pub const SUBSCRIPTION_COUNT_FALLBACK_LOG: &str =
    "get_subscription_count(): the graph could not be read";

pub const ERRNO_ISOLATION_FAIL: &str = "errno-isolation: verdict FAIL shared errno";
pub const ERRNO_ISOLATION_SETUP: &str = "errno-isolation: verdict SETUP failed";

/// Extract the trimmed text after a marker in a line.
///
/// Returns `None` if the marker is not found.
fn extract_after<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let idx = line.find(marker)?;
    Some(line[idx + marker.len()..].trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARENA_LINE: &str =
        "nros: heap arena 237000 bytes at 0x20026000 (the rest of RAM; floor 114688)\r\n";

    #[test]
    fn rest_of_ram_heap_reads_arena_floor_and_last_peak() {
        let console = format!(
            "{ARENA_LINE}nros: heap peak 15000 of 237000 bytes (222000 free at the peak) - x\r\n\
             nros: heap peak 16000 of 237000 bytes (221000 free at the peak) - x\r\n"
        );
        assert_eq!(assert_rest_of_ram_heap(&console), (237000, 114688, 16000));
    }

    #[test]
    #[should_panic(expected = "no `nros: heap arena ` line")]
    fn rest_of_ram_heap_refuses_a_console_with_no_arena_line() {
        assert_rest_of_ram_heap("nros: heap peak 1 of 2 bytes (1 free at the peak) - x\n");
    }

    #[test]
    #[should_panic(expected = "no `nros: heap peak ` line")]
    fn rest_of_ram_heap_refuses_a_console_with_no_peak_line() {
        assert_rest_of_ram_heap(ARENA_LINE);
    }

    #[test]
    #[should_panic(expected = "below its floor")]
    fn rest_of_ram_heap_refuses_an_arena_below_its_floor() {
        assert_rest_of_ram_heap(
            "nros: heap arena 1000 bytes at 0x0 (the rest of RAM; floor 2000)\n\
             nros: heap peak 10 of 1000 bytes (990 free at the peak) - x\n",
        );
    }

    #[test]
    #[should_panic(expected = "reached the arena")]
    fn rest_of_ram_heap_refuses_a_peak_at_the_arena() {
        let console = format!(
            "{ARENA_LINE}nros: heap peak 237000 of 237000 bytes (0 free at the peak) - x\n"
        );
        assert_rest_of_ram_heap(&console);
    }

    #[test]
    fn parse_arrival_latency_reads_the_witness_line() {
        let out = "idle-wake: armed\r\narrival-latency: n=5 min_us=310 mean_us=402 max_us=655\r\n";
        assert_eq!(
            parse_arrival_latency(out),
            Some(ArrivalLatency {
                n: 5,
                min_us: 310,
                mean_us: 402,
                max_us: 655
            })
        );
        assert_eq!(parse_arrival_latency("idle-wake: armed\n"), None);
    }

    #[test]
    fn parse_idle_wake_reads_the_witness_line() {
        let out = "*** Booting Zephyr ***\r\nidle-wake: armed\r\n\
                   idle-wake: switch_ins=15 wakes=7 rx_wakes=2 rx_irqs=4 fires=5 window_ms=5001 \
                   max_late_us=812 max_early_us=0\r\n";
        assert_eq!(
            parse_idle_wake(out),
            Some(IdleWake {
                switch_ins: 15,
                wakes: 7,
                rx_wakes: 2,
                rx_irqs: 4,
                fires: 5,
                window_ms: 5001,
                max_late_us: 812,
                max_early_us: 0,
            })
        );
        assert_eq!(parse_idle_wake("idle-wake: armed\n"), None);
        // A witness built before it counted wakes, or rx wakes, is refused,
        // not read as zero of them.
        assert_eq!(
            parse_idle_wake(
                "idle-wake: switch_ins=6 fires=5 window_ms=5001 max_late_us=0 max_early_us=0\n"
            ),
            None
        );
        assert_eq!(
            parse_idle_wake(
                "idle-wake: switch_ins=6 wakes=5 fires=5 window_ms=5001 max_late_us=0 \
                 max_early_us=0\n"
            ),
            None
        );
    }

    #[test]
    fn nuttx_env_probe_lines_parse_and_the_refusal_is_the_ladders_wording() {
        // The probe restates the ladder's reason; the ladder's own Display is
        // the spelling it must stay equal to.
        assert_eq!(
            ROS_DOMAIN_ID_PARSE_REFUSAL,
            nros::BootConfigError::DomainIdParse.to_string()
        );
        let shell = "nsh> nros_env_probe\r\nnros_env_probe: domain_id=42 (env)\r\nnsh> ";
        assert_eq!(
            parse_nuttx_env_probe(shell),
            Some(nuttx_env_probe_env_line(42).as_str())
        );
        // The echoed command is not a probe line.
        assert_eq!(parse_nuttx_env_probe("nsh> nros_env_probe\r\n"), None);
        assert_eq!(
            nuttx_env_probe_refusal_line("abc"),
            "nros_env_probe: refused ROS_DOMAIN_ID=abc: \
             ROS_DOMAIN_ID is set but is not a decimal integer"
        );
        assert_eq!(
            nuttx_env_probe_default_line(),
            "nros_env_probe: domain_id=0 (default)"
        );
    }

    #[test]
    fn parse_nuttx_eth0_reads_the_board_report_line() {
        let boot = "NuttShell (NSH)\r\nnros: eth0 10.0.2.15 (kernel-owned)\r\n";
        assert_eq!(parse_nuttx_eth0(boot), Some([10, 0, 2, 15]));
        assert_eq!(
            parse_nuttx_eth0("nros: eth0 unreadable (SIOCGIFADDR rc=-1)"),
            None
        );
        assert_eq!(parse_nuttx_eth0("nros entry ready"), None);
    }

    #[test]
    fn test_talker_line_and_listener_line() {
        assert_eq!(talker_line(4), "Publishing: 'Hello World: 4'");
        assert_eq!(listener_line(250), "I heard: [Hello World: 250]");
        // The helpers build on the same prefix constants `parse_talker` /
        // `parse_listener` use, so a line built by `talker_line`/`listener_line`
        // round-trips through the parser.
        let output = format!("{}\n", talker_line(7));
        assert_eq!(parse_talker(&output).values, vec![7]);
        let output = format!("{}\n", listener_line(7));
        assert_eq!(parse_listener(&output).values, vec![7]);
    }

    #[test]
    fn test_parse_talker() {
        let output = "[INFO talker] Publishing: 'Hello World: 1'\n\
                      [INFO talker] Publishing: 'Hello World: 2'\n\
                      [INFO talker] Publishing: 'Hello World: 3'\n";
        let result = parse_talker(output);
        assert_eq!(result.published_count, 3);
        assert_eq!(result.values, vec![1, 2, 3]);
    }

    #[test]
    fn test_parse_listener() {
        let output = "[INFO listener] I heard: [Hello World: 5]\n\
                      [INFO listener] I heard: [Hello World: 6]\n";
        let result = parse_listener(output);
        assert_eq!(result.received_count, 2);
        assert_eq!(result.values, vec![5, 6]);
    }

    #[test]
    fn test_parse_talker_with_noise() {
        let output = "Starting up...\nPublishing: 'Hello World: 1'\nsome noise\n\
                      Publishing: 'abc'\nPublishing: 'Hello World: 2'\n";
        let result = parse_talker(output);
        // "Publishing: 'abc'" counts as a published line but yields no N
        assert_eq!(result.published_count, 3);
        assert_eq!(result.values, vec![1, 2]);
    }

    #[test]
    fn test_parse_hello_world_n_shapes() {
        // Quoted (talker), bracketed (listener), and bare payloads all parse.
        assert_eq!(parse_hello_world_n("'Hello World: 12'"), Some(12));
        assert_eq!(parse_hello_world_n("[Hello World: 12]"), Some(12));
        assert_eq!(parse_hello_world_n("Hello World: 12"), Some(12));
        assert_eq!(parse_hello_world_n("'Hello World: x'"), None);
        assert_eq!(parse_hello_world_n("42"), None);
    }

    #[test]
    fn test_parse_action_client() {
        let output = "Goal accepted by server, waiting for result\n\
                      Next number in sequence received: [0]\n\
                      Next number in sequence received: [0, 1]\n\
                      Result received: [0, 1]\n";
        let result = parse_action_client(output);
        assert!(result.goal_accepted);
        assert_eq!(result.feedback_count, 2);
        assert!(result.completed);
    }

    #[test]
    fn a_sent_goal_is_accepted_only_once_its_result_arrives() {
        let sent = "Goal sent, waiting for result\n";
        assert!(!action_goal_accepted(sent));
        let done = "Goal sent, waiting for result\n\
                    Result received: [0, 1]\n";
        assert!(action_goal_accepted(done));
        assert!(action_goal_accepted(
            "Goal accepted by server, waiting for result\n"
        ));
        assert!(!action_goal_accepted("Waiting for action server...\n"));
    }

    #[test]
    fn test_assert_monotonic() {
        assert_monotonic(&[0, 1, 2, 3]);
        assert_monotonic(&[0, 0, 1, 1, 2]);
        assert_monotonic(&[]);
        assert_monotonic(&[42]);
    }

    #[test]
    #[should_panic(expected = "not monotonically increasing")]
    fn test_assert_monotonic_fails() {
        assert_monotonic(&[0, 2, 1, 3]);
    }

    #[test]
    fn test_extract_after() {
        assert_eq!(
            extract_after("[INFO] Published: 42", "Published:"),
            Some("42")
        );
        assert_eq!(extract_after("no match here", "Published:"), None);
        assert_eq!(extract_after("Received: hello", "Received:"), Some("hello"));
    }
}

#[cfg(test)]
mod silence_tests {
    use super::runtime_silence_note;

    /// The exact shape issue 0459 reported: a Zephyr image that booted and then
    /// said nothing. The old failure named a missing EDF marker, which reads as
    /// a scheduling problem and is not one.
    #[test]
    fn a_boot_banner_and_nothing_else_is_silence() {
        let log = "WARNING: Using a test - not safe - entropy source\n\
                   *** Booting Zephyr OS build v3.7.0 ***\n";
        let note = runtime_silence_note(log).expect("must classify as silent");
        assert!(note.contains("NO RUNTIME OUTPUT"), "{note}");
        assert!(note.contains("2 non-empty line(s)"), "{note}");
        assert!(
            note.contains("Booting Zephyr"),
            "tail must be shown: {note}"
        );
    }

    #[test]
    fn empty_output_is_silence() {
        assert!(runtime_silence_note("").is_some());
        assert!(runtime_silence_note("\n\n  \n").is_some());
    }

    /// The other half, and the one that keeps this from swallowing real
    /// failures: once the runtime has spoken, a missing marker IS about the
    /// marker and the caller's own message must stand alone.
    #[test]
    fn a_runtime_that_spoke_is_not_silence() {
        let log = "*** Booting Zephyr OS ***\n[nros] sched task entered\n";
        assert!(runtime_silence_note(log).is_none());
        assert!(runtime_silence_note("nros: session open\n").is_none());
    }
}

// =============================================================================
// Readiness, by ROLE — issue 0481 / phase-342
// =============================================================================

/// The role a fixture binary plays in the standard ROS demo (talker/listener,
/// service, action, sink).
///
/// # Why this exists
///
/// The native examples are three implementations of the SAME demo, and they do
/// not print the same readiness line:
///
/// ```text
/// rust/listener   "Subscriber created for topic: /chatter"
/// c/listener      "Waiting for messages (Ctrl+C to exit)..."
/// cpp/listener    "Node created: …" then "Waiting for messages (…)..."
/// ```
///
/// So "wait until the listener is ready" has three spellings, and every call
/// site used to pick one by hand. That is not a hypothetical: nine sites picked
/// wrong, each waiting out its FULL timeout in silence — 90 s across the suite,
/// found only by noticing one cell was 7x its siblings (issue 0481).
///
/// Naming the ROLE instead of the STRING moves the choice to one place. A test
/// says what it is waiting for; this module knows how that role spells it in
/// each language.
///
/// The deeper fix is for the demos to agree on one banner, which would collapse
/// this mapping to a single constant. That is an EXAMPLE-facing change — the
/// banners are load-bearing for other greps (phase-277 slimmed them and broke
/// ~10 tests) — so it wants its own change with its own sweep. Until then, the
/// divergence is real and belongs in exactly one table.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DemoRole {
    /// Publishes on `/chatter`.
    Talker,
    /// Subscribes to `/chatter` — the role whose spelling differs most.
    Listener,
    /// The CRC-validating safety listener, which deliberately does NOT share the
    /// plain listener's marker (see [`SAFETY_LISTENER_READY_MARKER`]).
    SafetyListener,
    /// `add_two_ints` server.
    ServiceServer,
    /// Fibonacci action server.
    ActionServer,
    /// The `int32-sink` observer.
    Int32Sink,
}

/// The readiness marker for `(role, lang)` — the ONE place that mapping lives.
///
/// `lang` is currently ignored by every arm — the native demos were converged on
/// one spelling per role (phase-342), which is what makes that possible. It stays
/// in the signature because the divergence is a property of the EXAMPLES, not of
/// this table: a future language whose demo cannot print the shared line gets an
/// arm here instead of a literal at the call site.
pub fn ready_marker(role: DemoRole, _lang: crate::matrix::Lang) -> &'static str {
    match role {
        DemoRole::Talker => TALKER_READY_MARKER,
        // phase-342 — ONE marker for every language. The three native listeners
        // used to spell readiness three ways (rust "Subscriber created…", C
        // "Subscription created…", C++ nothing but a "Waiting for messages"
        // banner), which is what made a hand-picked literal match two languages
        // out of three and silently time out on the third. They now all print
        // `LISTENER_READY_MARKER`, so this arm no longer branches on `lang`.
        DemoRole::Listener => LISTENER_READY_MARKER,
        DemoRole::SafetyListener => SAFETY_LISTENER_READY_MARKER,
        DemoRole::ServiceServer => SERVICE_SERVER_READY_MARKER,
        DemoRole::ActionServer => ACTION_SERVER_READY_MARKER,
        DemoRole::Int32Sink => INT32_SINK_READY_MARKER,
    }
}

// ── Guest-side failure signatures (issue 0557 / phase-358 W5) ───────────────
//
// A readiness wait that times out reports "didn't reach readiness within N s".
// That is a true statement and usually the WRONG headline: when the guest died
// at boot, the marker was never going to arrive, and the actual error is
// already sitting in the collected output a few lines up. The reader takes the
// timeout as the verdict and starts investigating latency.
//
// Issue 0445 named this shape at the fixture level — "a STALE verdict is
// ABSORBING … whatever it would have done at runtime is replaced by a message
// that explains itself" — and 0557 is the same thing one layer out: a
// self-explaining harness verdict standing in front of a specific guest error.
// 0557's own report shows six `tid … is in use!` lines and
// `run_components failed rc=-100` under a headline that says the server
// "didn't reach readiness within 60 s".
//
// So: when a readiness wait fails, LEAD with the guest's own error if there is
// one. The signatures below are all failures observed in this tree, not a
// speculative list:
//
//   `run_components failed rc=`  the entry's own failure code (0557)
//   `ZEPHYR FATAL ERROR`         Zephyr's fatal handler (0552 stack overflow)
//   `USAGE FAULT` / `MPU FAULT`  Cortex-M faults (0552: PC=0 from an overflow)
//   `BUS FAULT` / `HARD FAULT`   siblings of the above
//   `is in use!`                 Zephyr dynamic thread stack reuse (0557)
//   `<err> os:`                  any Zephyr kernel error log line
//   `panicked at`                a Rust panic inside the guest
//
// ORDER IS PRECEDENCE, not documentation — `first_guest_failure` scans this
// list in order and returns the first line matching the highest-ranked
// signature present (phase-358 W5). Put the most specific, most authoritative
// signatures first: an entry's own error code beats a kernel log line, and a
// kernel log line beats a generic `<err>`. `is in use!` is deliberately LOW:
// issue 0557 established it is benign (Zephyr's `pthread_attr_destroy` frees
// the stack of the thread it just created, logs `-EBUSY`, and returns 0), and
// it is printed BEFORE the real failure, so ranking it high made the verdict
// lead with a red herring.
pub const GUEST_FAILURE_SIGNATURES: &[&str] = &[
    "run_components failed rc=",
    "ZEPHYR FATAL ERROR",
    "USAGE FAULT",
    "MPU FAULT",
    "BUS FAULT",
    "HARD FAULT",
    "is in use!",
    "<err> os:",
    "panicked at",
];

/// The most SPECIFIC guest-side failure line in `output`, if any.
///
/// Scanning is rank-major: take [`GUEST_FAILURE_SIGNATURES`] in order and
/// return the first line matching the highest-ranked signature present, not the
/// earliest failure-ish line in the log.
///
/// phase-358 W5 — it used to be plain line order, on the reasoning that "the
/// earliest failure is usually the cause and the rest are its consequences".
/// Issue 0557 is the counter-example, and it was the very issue this function
/// was written for: the guest prints six `tid … is in use!` lines BEFORE
/// `run_components failed rc=-100`, so line order made the verdict lead with
/// them. Those lines are benign — Zephyr's `pthread_attr_destroy` calls
/// `k_thread_stack_free` on the stack of the thread it just created, logs
/// `-EBUSY`, and returns 0 anyway — so the headline named a red herring while
/// the entry's own error code sat four lines down. A diagnostic that names the
/// wrong line is a new hiding place, which is the thing this function exists to
/// remove.
///
/// Within one signature it is still the earliest matching line, so 0552's
/// fault-then-register-dump and 0557's six consecutive lines each collapse to
/// their first.
///
/// Returns the whole line, trimmed — callers put it in the headline so the
/// verdict names the failure instead of naming the wait that observed it.
pub fn first_guest_failure(output: &str) -> Option<&str> {
    GUEST_FAILURE_SIGNATURES.iter().find_map(|sig| {
        output
            .lines()
            .map(str::trim)
            .find(|line| line.contains(sig))
    })
}

/// The zenoh router's per-SESSION DEBUG line, and the only evidence a test on
/// this side of the link has that a peer re-dialled it.
///
/// Deliberately the transport line and not `"Accepted TCP connection"`: a
/// healthy FreeRTOS pair produces THREE accepts and two sessions, because the
/// first dial is abandoned before the handshake (measured: accept at t=0.0 with
/// no transport, then one transport each at t=2.0 and t=22.0). Counting accepts
/// would have to carry that boot artefact as slack, on every platform, forever.
/// Sessions are the thing being asserted anyway.
///
/// It is third-party text (RFC-0075: the router is whatever ROS ships), so
/// `rtos_e2e`'s `assert_no_session_churn` treats "not one of these in the whole log" as a
/// FAILURE rather than as zero reconnects — a rename upstream must show up as a
/// red naming this constant, never as a cell that silently stops checking.
pub const ROUTER_SESSION_MARKER: &str = "New transport opened";

/// Router log filter for [`ROUTER_SESSION_MARKER`]. Scoped to the crate that
/// emits it — a whole-router `debug` writes ~46 KB per cell to say the same
/// thing.
pub const ROUTER_SESSION_LOG_FILTER: &str = "zenoh_transport=debug";

#[cfg(test)]
mod guest_failure_tests {
    use super::*;

    #[test]
    fn the_0557_transcript_reports_its_own_error_not_the_timeout() {
        // Verbatim shape from issue 0557.
        let out = "*** Booting Zephyr OS build v3.7.0 ***\n\
                   <inf> cyclonedds: session_create: domain=29 entering\n\
                   <err> os: tid 0x581fa0 is in use!\n\
                   <inf> cyclonedds: dds_create_participant returned 49379019\n\
                   nros zephyr entry: run_components failed rc=-100\n";
        // phase-358 W5 — this used to expect the `tid … is in use!` line, on
        // the theory that the earliest failure is the cause. Running the guest
        // disproved it: those lines are benign (Zephyr's `pthread_attr_destroy`
        // frees the stack of the thread it just created, logs `-EBUSY`, returns
        // 0), and leading with them buried the entry's own error code four
        // lines down — a diagnostic pointing at a red herring, which is the
        // failure mode this helper exists to prevent.
        assert_eq!(
            first_guest_failure(out),
            Some("nros zephyr entry: run_components failed rc=-100")
        );
    }

    #[test]
    fn a_benign_line_alone_is_still_reported() {
        // Ranking `is in use!` low must not make it invisible: with nothing
        // better in the log it is still far more use than a bare timeout.
        let out = "*** Booting Zephyr OS build v3.7.0 ***\n\
                   <err> os: tid 0x581fa0 is in use!\n";
        assert_eq!(
            first_guest_failure(out),
            Some("<err> os: tid 0x581fa0 is in use!")
        );
    }

    #[test]
    fn precedence_beats_line_order_but_not_within_a_signature() {
        // A later, higher-ranked signature wins over an earlier, lower one …
        let out = "<err> os: tid 0x1 is in use!\n\
                   <err> os: ***** USAGE FAULT *****\n";
        assert_eq!(
            first_guest_failure(out),
            Some("<err> os: ***** USAGE FAULT *****")
        );
        // … while repeats of the SAME signature still collapse to the first,
        // which is what makes 0552's fault-then-register-dump read correctly.
        let dump = "<err> os: ***** USAGE FAULT *****\n\
                    <err> os: ***** USAGE FAULT ***** (second core)\n";
        assert_eq!(
            first_guest_failure(dump),
            Some("<err> os: ***** USAGE FAULT *****")
        );
    }

    #[test]
    fn a_healthy_boot_has_no_failure_line() {
        let out = "*** Booting Zephyr OS build v3.7.0 ***\n\
                   Subscriber created for topic: /chatter\n\
                   I heard: [Hello World: 1]\n";
        assert_eq!(first_guest_failure(out), None);
    }

    #[test]
    fn a_cortex_m_fault_is_recognised() {
        // Issue 0552's transcript: the fault line precedes the register dump.
        let out = "<err> os: ***** USAGE FAULT *****\n\
                   <err> os:   Illegal use of the EPSR\n";
        assert_eq!(
            first_guest_failure(out),
            Some("<err> os: ***** USAGE FAULT *****")
        );
    }
}

/// Issue 2696 -- what `isr-wake-freertos-mps2` prints: one
/// `ISR_WAKE <latency_us>` per guard callback the timer interrupt woke, and
/// `ISR_WAKE_DONE <interrupts> <callbacks> <refused>` when it has enough. The image's
/// `main.rs` prints these exact words.
pub const ISR_WAKE_SAMPLE: &str = "ISR_WAKE ";
/// See [`ISR_WAKE_SAMPLE`].
pub const ISR_WAKE_DONE: &str = "ISR_WAKE_DONE ";
/// Phase 579 W1b -- what `isr-wake-freertos-c-mps2` prints: one
/// `C_ISR_WAKE <latency_us>` per device continuation the timer interrupt woke
/// through `nros_completion_signal_from_isr`, and
/// `C_ISR_WAKE_DONE <interrupts> <continuations>` when it has enough. The
/// image's `IsrWake.c` prints these exact words.
pub const C_ISR_WAKE_SAMPLE: &str = "C_ISR_WAKE ";
/// See [`C_ISR_WAKE_SAMPLE`].
pub const C_ISR_WAKE_DONE: &str = "C_ISR_WAKE_DONE ";
/// What `isr-wake-freertos-mps2` prints after its device phase:
/// `DEVICE_PRIO_DONE <rounds> <device_first> <low_first> <refused>`. Each
/// round the timer interrupt readied a best-effort guard and then signalled a
/// device bound to a critical sched context; `device_first` counts the rounds
/// whose device continuation ran before the guard's callback.
pub const DEVICE_PRIO_DONE: &str = "DEVICE_PRIO_DONE ";
/// `ISR_WAKE_READY period_us=<n>`: the interrupt period an interrupt-wake image
/// states when it arms. The hosted ThreadX image's wakes are held to arriving
/// within it (issue 2745).
pub const ISR_WAKE_READY_PERIOD: &str = "ISR_WAKE_READY period_us=";
/// Issue 2706 -- what `isr-wake-baremetal-mps2`'s race probe prints: one
/// `ISR_RACE <latency_us>` per round (an interrupt pended between the park's
/// flag read and its idle), then `ISR_RACE_DONE <rounds>`.
pub const ISR_RACE_SAMPLE: &str = "ISR_RACE ";
/// See [`ISR_RACE_SAMPLE`].
pub const ISR_RACE_DONE: &str = "ISR_RACE_DONE ";
/// Issue 2706 -- the last line `isr-wake-zephyr-native-sim` prints:
/// `ISR_WAKE_NOT_IN_ISR <n>`, the timer expiries that did NOT run in
/// interrupt context (must be 0, or the run tested a thread wake).
pub const ISR_WAKE_NOT_IN_ISR: &str = "ISR_WAKE_NOT_IN_ISR ";
/// Issue 2706 -- what `isr-wake-nuttx-qemu-arm`'s handle-park phase prints:
/// one `ISR_PARK <latency_us> <rc> <parked_us> <interrupts>` per round (the
/// park's return: 0 woken, 1 deadline; the interrupts that signalled during
/// it), then `ISR_PARK_DONE <woken> <refused>`.
pub const ISR_PARK_SAMPLE: &str = "ISR_PARK ";
/// See [`ISR_PARK_SAMPLE`].
pub const ISR_PARK_DONE: &str = "ISR_PARK_DONE ";

/// Issue 2714 — the hosted resolver's boot line (`nros::env::report`):
/// `boot config: domain <n> (<source>), locator <l> (<source>), rmw …`.
pub const BOOT_CONFIG_LINE: &str = "boot config: domain ";

/// Issue 2714 — the warning a host image prints when `$ROS_DOMAIN_ID`
/// overrides the `domain_id` its system.toml states
/// (`nros::env::warn_env_overrides_statement`):
/// `ROS_DOMAIN_ID=<env> overrides system.toml's domain_id=<stated>`.
pub const ENV_OVERRIDES_DOMAIN: &str = "overrides system.toml's domain_id=";

/// Issue 2714 — the locator twin of [`ENV_OVERRIDES_DOMAIN`]:
/// `NROS_LOCATOR=<env> overrides system.toml's locator=<stated>`.
pub const ENV_OVERRIDES_LOCATOR: &str = "overrides system.toml's locator=";

/// Phase-572 W2 — the answer each graph-query parity probe prints once
/// (`packages/testing/nros-tests/fixtures/graph_query_ws`):
/// `GRAPH_QUERY lang=<c|cpp|rust> nodes=<n> topics=<n> services=<n>
/// chatter_publishers=<n> chatter_type=<type>`.
pub const GRAPH_QUERY_MARKER: &str = "GRAPH_QUERY lang=";

/// The Zephyr wall-clock resolver's verdict when a source answered:
/// `nros: wall clock from <source>` (`nros/clock_resolve.h`).
pub const CLOCK_FROM_PREFIX: &str = "nros: wall clock from ";

/// The Zephyr wall-clock resolver's verdict when no source answered:
/// `nros: no wall-clock source answered (<sources>); ...`.
pub const CLOCK_NONE_PREFIX: &str = "nros: no wall-clock source answered (";

/// What the boot paid for the resolution, on the image's own clock:
/// `nros: clock resolution took <n> ms` (`zephyr/nros_platform_zephyr_shims.c`, and
/// the FreeRTOS port's boot point in `nros-platform-freertos`).
pub const CLOCK_RESOLUTION_TOOK_PREFIX: &str = "nros: clock resolution took ";

/// A Zephyr image's line for each of its first SNTP answers: the guest time
/// the whole query took, the server and guest clocks the offset was taken
/// from, and how far it moved the installed offset.
pub const SNTP_ANSWER_PREFIX: &str = "nros: SNTP answer ";

/// The marker on the answer that installed the first offset.
pub const SNTP_FIRST_INSTALL: &str = "(first install)";

/// The milliseconds a [`CLOCK_RESOLUTION_TOOK_PREFIX`] line reports, or `None`
/// when the output holds no such line.
pub fn clock_resolution_ms(output: &str) -> Option<u64> {
    output.lines().find_map(|l| {
        let rest = &l[l.find(CLOCK_RESOLUTION_TOOK_PREFIX)? + CLOCK_RESOLUTION_TOOK_PREFIX.len()..];
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// phase-582 W1d -- the stub board's wall-clock line, printed once a second
/// by `clock_board_pkg`'s node in each language workspace:
/// `clock-board: wall_ns=<ns> synced=<0|1> source=<id> steps=<n>`.
pub const CLOCK_BOARD_PREFIX: &str = "clock-board: ";

/// One [`CLOCK_BOARD_PREFIX`] line, parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockBoardReading {
    /// The wall clock, ns since the Unix epoch (`Clock::system()` and kin).
    pub wall_ns: i64,
    /// The state query's `synced`.
    pub synced: bool,
    /// The state query's source (`NROS_WALL_CLOCK_SOURCE_*`; 3 is `board`).
    pub source: u8,
    /// The state query's `steps`.
    pub steps: u32,
}

/// Every [`CLOCK_BOARD_PREFIX`] line in `output`, in order. A line missing a
/// field is skipped, so a test that needs one reading sees none.
pub fn clock_board_readings(output: &str) -> Vec<ClockBoardReading> {
    output
        .lines()
        .filter_map(|l| {
            let rest = &l[l.find(CLOCK_BOARD_PREFIX)? + CLOCK_BOARD_PREFIX.len()..];
            let field = |k: &str| rest.split_whitespace().find_map(|f| f.strip_prefix(k));
            Some(ClockBoardReading {
                wall_ns: field("wall_ns=")?.parse().ok()?,
                synced: field("synced=")? == "1",
                source: field("source=")?.parse().ok()?,
                steps: field("steps=")?.parse().ok()?,
            })
        })
        .collect()
}

/// The source a [`CLOCK_FROM_PREFIX`] line names, or `None` when the output
/// holds no such line.
pub fn clock_latched_source(output: &str) -> Option<&str> {
    output.lines().find_map(|l| {
        let rest = &l[l.find(CLOCK_FROM_PREFIX)? + CLOCK_FROM_PREFIX.len()..];
        rest.split_whitespace().next()
    })
}

/// Issue 2738 -- the line the Zephyr port's
/// `nros_zephyr_log_dead_holder_check` prints, once, when a thread dies
/// holding nros_log's dispatcher (`packages/platform/nros-platform-zephyr/
/// src/platform.c`). The thread's name follows it.
pub const LOG_DEAD_HOLDER_REPORT: &str = "died holding the nros_log dispatcher; released it";

/// Issue 2738 -- `bins/log-dead-holder-zephyr-smp`'s progress lines.
pub const LOG_DEAD_HOLDER_PHASE1_DONE: &str = "log-dead-holder: phase 1 done";
/// The image's fatal error handler returned for a death (one per victim).
pub const LOG_DEAD_HOLDER_HANDLER_RETURNS: &str = "log-dead-holder: handler returns";
/// The image finished both phases.
pub const LOG_DEAD_HOLDER_DONE: &str = "log-dead-holder: done";
/// The record main logs after the first death, which the release delivers.
pub const LOG_DEAD_HOLDER_AFTER_RECORD: &str = "record after the released death";
/// The record main logs after the second death (check skipped): the negative
/// control, held for a dead holder and never delivered.
pub const LOG_DEAD_HOLDER_STRANDED_RECORD: &str = "record after the unreported death";
/// Issues 2738 and 2762 -- the prefix the image's faulting (serialised) sink
/// echoes each record it gets with. A dead holder strands records owed to a
/// serialised sink only: the Zephyr console sink is re-entrant.
pub const LOG_DEAD_HOLDER_SERIAL_PREFIX: &str = "log-dead-holder: serialised sink got [main]: ";

/// Issue 2762 -- `bins/log-stress-zephyr-smp`'s start line: its shape
/// (`loggers N, records N, isr records N, sink buffers N, cpus N`) follows.
pub const LOG_STRESS_START: &str = "log-stress: start, ";
/// Its summary line: `records N, serialised sink got N, fallbacks N` follows.
pub const LOG_STRESS_DONE: &str = "log-stress: done, ";
/// A logger thread's record: `t<NN> r<NNNN>` follows.
pub const LOG_STRESS_THREAD_RECORD: &str = "stress t";
/// The timer interrupt's record: `r<NNNN>` follows.
pub const LOG_STRESS_ISR_RECORD: &str = "stress isr r";
/// What Zephyr's deferred log core prints when its own buffer dropped
/// messages, which this cell must tell apart from a record nros_log lost.
pub const ZEPHYR_LOG_MESSAGES_DROPPED: &str = "messages dropped";

/// The executor's first-spin arena advisory
/// (`nros-node/src/executor/arena.rs`), one-shot per process. A test that checks
/// the one-shot counts records carrying this, never every record a sink saw.
pub const EXECUTOR_ARENA_ADVISORY: &str = "arena larger than needed";

// GitHub #7203.
/// The stress binary's `spin-probe` mode has opened its session.
pub const STRESS_ZENOH_SPIN_PROBE_READY: &str = "Ready: spin-probe";
// GitHub #7203.
/// The stress binary's `spin-probe` mode has finished.
pub const STRESS_ZENOH_SPIN_PROBE_DONE: &str = "SPIN_PROBE_DONE:";

/// GitHub #6623 -- `nros-bench/stress-zenoh`'s ready line for `MODE=pong`.
pub const STRESS_ZENOH_PONG_READY: &str = "Ready: pong";
/// GitHub #6623 -- `MODE=sink`'s ready line.
pub const STRESS_ZENOH_SINK_READY: &str = "Ready: sink";
/// GitHub #6623 -- `MODE=ping`'s summary line
/// (`PING_DONE: samples=N lost=L publish_failed=F max_gap_ms=G rtt_us_min=.. median=M ...`).
pub const STRESS_ZENOH_PING_DONE: &str = "PING_DONE:";
/// GitHub #6623 -- `MODE=source`'s summary line (`SOURCE_DONE: sent=N ...`).
pub const STRESS_ZENOH_SOURCE_DONE: &str = "SOURCE_DONE:";
/// GitHub #6623 -- `MODE=sink`'s summary line
/// (`SINK_DONE: received=N invalid=I lost=L msgs_per_s=R ... ring_drops=D`).
pub const STRESS_ZENOH_SINK_DONE: &str = "SINK_DONE:";

/// Phase 574 W2 -- `bins/large-msg`'s listener, once its subscription is live.
pub const LARGE_MSG_READY_MARKER: &str = "Ready: large-msg listener";
/// Phase 574 W2 -- `bins/large-msg`'s talker summary line
/// (`LARGE_PUB_DONE: size=N sent=K failed=F first_error=...`).
pub const LARGE_MSG_PUB_DONE: &str = "LARGE_PUB_DONE:";
/// Phase 574 W2 -- `bins/large-msg`'s listener summary line
/// (`LARGE_RECV_DONE: size=N received=K valid=V invalid=I errors=E first_error=...`).
pub const LARGE_MSG_RECV_DONE: &str = "LARGE_RECV_DONE:";

/// A tick-drift probe's one result line (`fixtures/<board>-tick-drift/main.c`),
/// followed by `host_s= tick_s= drift_pct= worst_period_ms=` fields.
/// `drift_pct` is positive when the tick runs slow.
pub const TICK_DRIFT_RESULT_PREFIX: &str = "TICK_DRIFT ";

/// Issue 2428 -- what `bins/lifecycle-driver` prints after each step:
/// `LC_PHASE <phase> ok=<bool> state=<label> rx=<count>`, where `phase` is
/// `boot`, `configure`, `activate` or `deactivate`, `ok` the transition's reply,
/// `state` what `get_state` answers afterwards and `rx` the messages heard in
/// the window. The driver's `main.rs` prints these exact words.
pub const LC_PHASE: &str = "LC_PHASE ";
/// See [`LC_PHASE`]: printed once the last step is reported.
pub const LC_DONE: &str = "LC_DONE";

/// RFC-0140 D9 (phase-581 W12) — `$NROS_RMW` overriding the backend the image
/// states: `NROS_RMW=<env> overrides system.toml's rmw=<stated>`.
pub const ENV_OVERRIDES_RMW: &str = "overrides system.toml's rmw=";

/// Issue 2739 — `$NROS_NODE_NAME` renaming the image's one stated node
/// (`nros_node::executor::env_identity::apply`):
/// ``NROS_NODE_NAME=<env> renames node `<stated>`, the image's only node``.
pub const ENV_RENAMES_ONLY_NODE: &str = ", the image's only node";

/// Issue 2739 — `$NROS_NODE_NAMESPACE` replacing a node's differing stated
/// namespace: ``NROS_NODE_NAMESPACE=<env> overrides node `<name>`'s namespace `<stated>` ``.
pub const ENV_OVERRIDES_NODE_NAMESPACE: &str = "'s namespace `";

/// RFC-0140 D9 — `$NROS_SESSION_MODE` overriding the session file's `mode`:
/// `NROS_SESSION_MODE=<env> overrides the session file's mode=<stated>`.
pub const ENV_OVERRIDES_SESSION_MODE: &str = "overrides the session file's mode=";

/// RFC-0140 D4 (phase-581 W13) — a retired variable with a manual
/// replacement, refused at startup: `<VAR> is retired and no longer read: use
/// <instead>` (`nros_env::Refusal`). The six `ZENOH_*` variables nano-ros
/// invented each name their `ZENOH_CONFIG_OVERRIDE` key after it.
pub const ENV_RETIRED_USE: &str = " is retired and no longer read: use ";

/// RFC-0140 D11 — the logger every `nros-env` line (warning, notice,
/// refusal) is logged on (`nros_env`'s `LOGGER`).
pub const ENV_LOGGER: &str = "nros.env";

/// RFC-0140 D9 (phase-581 W14) — a set variable nano-ros does not read (an
/// IGNORE row, logger `nros.env`, once per process):
/// `<VAR> is set, but nano-ros does not read it: <why>`
/// (`nros_env::notice_if_set`).
pub const ENV_NOT_READ: &str = " is set, but nano-ros does not read it: ";

/// RFC-0140 D9 (phase-581 W14) — `$RMW_IMPLEMENTATION` naming a backend
/// other than the image's: `RMW_IMPLEMENTATION=<lib> is set, but nano-ros does
/// not read it: this image's backend is <backend> (...)`
/// (`nros_env::notice_rmw_implementation`). A PREFIX, after the value.
pub const ENV_RMW_IMPLEMENTATION_NOT_READ: &str =
    " is set, but nano-ros does not read it: this image's backend is ";

/// RFC-0140 D9 (phase-581 W14) — a REFUSE row whose condition holds, refused
/// at startup: `<VAR> is set, and nano-ros refuses to start with it:
/// <instead>` (`nros_env::Refusal::Refused`, `BootConfigError::EnvRefused`).
pub const ENV_REFUSED: &str = " is set, and nano-ros refuses to start with it: ";

/// phase-581 W14 — the two-session probe (`bins/env-notice-probe-c`): both
/// sessions opened.
pub const ENV_NOTICE_PROBE_SESSIONS: &str = "env-notice-probe: sessions=2";

/// phase-581 W14 — the probe's one log line, the message of a WARN record on
/// the probe's own logger.
pub const ENV_NOTICE_PROBE_LOG_MESSAGE: &str = "env-notice-probe: two sessions open";

/// phase-581 W14 — the probe refused to open a session:
/// `env-notice-probe: session <n> refused (<ret>)`.
pub const ENV_NOTICE_PROBE_REFUSED: &str = "env-notice-probe: session ";

/// RFC-0140 D9 (phase-581 W13) — `$ZENOH_SESSION_CONFIG_URI` set on an image
/// that baked a session file: `ZENOH_SESSION_CONFIG_URI=<path> replaces the
/// image's baked session file (rmw_config) whole`.
pub const ZENOH_URI_REPLACES_BAKED_FILE: &str =
    " replaces the image's baked session file (rmw_config) whole";

/// RFC-0140 D9 (phase-581 W13) — `$ZENOH_CONFIG_OVERRIDE` changing keys the
/// image's baked session file states: `ZENOH_CONFIG_OVERRIDE overrides the
/// image's baked session file's <key>=<file value>, …`.
pub const ZENOH_OVERRIDE_CHANGES_BAKED_FILE: &str =
    "ZENOH_CONFIG_OVERRIDE overrides the image's baked session file's ";

/// RFC-0140 D9 (phase-581 W13) — `$CYCLONEDDS_URI` set on an image that baked
/// a Cyclone file: `CYCLONEDDS_URI=<v> composes with the image's baked
/// rmw_config: Cyclone applies both, …`.
pub const CYCLONEDDS_URI_COMPOSES: &str = " composes with the image's baked rmw_config";

/// RFC-0140 D9 (phase-581 W13, ruled 2026-11-21) — a `ZENOH_CONFIG_OVERRIDE`
/// `mode` winning over a disagreeing `$NROS_SESSION_MODE`:
/// `ZENOH_CONFIG_OVERRIDE's mode=<m> overrides NROS_SESSION_MODE=<v>`.
pub const ZENOH_OVERRIDE_MODE_OVER_SESSION_MODE: &str = " overrides NROS_SESSION_MODE=";

/// #6499 -- the FVP board-import fixture's line once `main` runs
/// (`fixtures/board_import_fvp/src/main.c`).
pub const BOARD_IMPORT_SMOKE_OK: &str = "nros: smoke ok";

/// GitHub #6656 -- the chain-merges image (RFC-0154 D9) logs this when its
/// first node, `pair_source`, registers; `chain_merges_e2e` waits for it
/// before counting.
pub const CHAIN_MERGES_BOOT_MARKER: &str = "chain-merges: pair_source registered";

/// GitHub #7640 -- what the start/stop fixture's C host
/// (`fixtures/start_stop_entry_linux/host/host.c`) prints.
/// [`START_STOP_HOST_START`] is followed by the export's return code; each
/// [`START_STOP_HOST_THREAD`] line by ``tid= name=`<comm>` policy= prio=
/// wakes= window_ms=`` for one thread over the measured window;
/// [`START_STOP_HOST_ALIVE_AFTER_STOP`] by the name of a thread still alive
/// once `nros_app_stop` returned.
pub const START_STOP_HOST_START: &str = "host: nros_app_start -> ";
pub const START_STOP_HOST_THREAD: &str = "host: thread ";
pub const START_STOP_HOST_STOPPED: &str = "host: nros_app_stop returned";
pub const START_STOP_HOST_RESTART: &str = "host: second nros_app_start -> ";
pub const START_STOP_HOST_ALIVE_AFTER_STOP: &str = "host: alive after stop name=";
/// The listener's per-sample log line (`fixtures/start_stop_entry_linux`).
pub const START_STOP_LISTENER_HEARD: &str = "I heard: [Hello World: ";
