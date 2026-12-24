//! Issues 2985 and #5778: a timer or guard condition Rust code creates reaches
//! the census, whichever route created it.
//!
//! Timers and guard conditions never touch the RMW, so the census counts a
//! callback slot for one only when something reports it. The two executor
//! primitives that write such a slot (`register_timer_entry_with`,
//! `register_guard_condition_on`) report it, and nothing else does, so every
//! route -- the C, C++ and declarative shims, the Rust `Node` methods and a Rust
//! caller of the public `Executor::register_*` forms -- is counted once.
//!
//! These drive every `Node` method, and every public primitive called
//! directly, on an executor opened over the transport-free `metadata` backend,
//! and read the sidecar the census is built from: one `timers[]` row each, of
//! its own kind.

use nros::{TimerClockSource, TimerDuration};

// The posix C port DEFINES the `nros_platform_*` symbols the executor calls.
extern crate nros_platform_cffi as _;

/// The recorder is process-global, so the tests here take turns.
static RECORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The `"kind"` of every row of every node's `"timers"` array, in order.
fn timer_kinds(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, _) in json.match_indices("\"timers\":[") {
        let rest = &json[at + "\"timers\":[".len()..];
        // The array ends at the first `]` at depth 0.
        let mut depth = 0i32;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '{' | '[' => depth += 1,
                '}' => depth -= 1,
                ']' if depth == 0 => {
                    end = i;
                    break;
                }
                ']' => depth -= 1,
                _ => {}
            }
        }
        out.extend(
            rest[..end]
                .split("\"kind\":\"")
                .skip(1)
                .map(|s| s.split('"').next().unwrap_or("").to_owned()),
        );
    }
    assert!(
        !out.is_empty() || json.contains("\"timers\":["),
        "no timers array: {json}"
    );
    out
}

#[test]
fn imperative_rust_timers_and_guards_reach_the_census() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    // What `begin_node` does on a census run's first node; this test has no
    // hooked node, so it arms the observers itself.
    nros::metadata_mode::listen_for_registrations();

    // Two executors of four slots each (the default `NROS_EXECUTOR_MAX_CBS`
    // this test builds with), one node each, between them every `Node` method.
    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let ms = TimerDuration::from_millis;

    let mut first = nros::Executor::open(&config).expect("the metadata backend must open");
    let id = first
        .node_builder("clocked")
        .build()
        .expect("node clocked registers");
    {
        let mut node = first.node_mut(id);
        let group = node.create_callback_group("ctrl");
        node.create_timer_repeating(ms(10), || {})
            .expect("repeating");
        node.create_timer_oneshot(ms(20), || {}).expect("oneshot");
        node.create_timer_inert(ms(30), || {}).expect("inert");
        node.create_timer_in_group(&group, ms(40), || {})
            .expect("in group");
    }

    let mut second = nros::Executor::open(&config).expect("the metadata backend must open");
    let id = second
        .node_builder("woken")
        .build()
        .expect("node woken registers");
    {
        let mut node = second.node_mut(id);
        let group = node.create_callback_group("ctrl");
        node.create_timer_on_clock(ms(50), TimerClockSource::Steady, || {})
            .expect("on clock");
        node.create_timer_on_clock_in_group(&group, ms(60), TimerClockSource::Steady, || {})
            .expect("on clock in group");
        node.create_timer_with_info(ms(70), TimerClockSource::Steady, true, |_info| {})
            .expect("with info");
        let _ = node.create_guard_condition(|| {}).expect("guard");
    }

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "imperative")
        .executable("imperative")
        .language("rust");
    let json = nros::metadata_mode::to_json(&export).expect("serialize");

    let mut kinds = timer_kinds(&json);
    kinds.sort();
    // A kind is derived from what the primitive was handed: one-shot, then a
    // group, then the clock (`Steady` is the wall).
    let mut want = vec![
        "guard_condition",
        "in_group",
        "in_group",
        "oneshot",
        "wall",
        "wall",
        "wall",
        "wall",
    ];
    want.sort_unstable();
    assert_eq!(
        kinds, want,
        "one row per Rust timer and guard condition, each of its own kind: {json}"
    );
}

/// #5778 -- a Rust caller of the public primitives, not a `Node` method, is
/// counted too: before, only the routes that recorded at their own call site
/// were, so this image's census was four slots short.
#[test]
fn a_rust_caller_of_the_executor_primitives_reaches_the_census() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    nros::metadata_mode::listen_for_registrations();

    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let ms = TimerDuration::from_millis;
    let mut executor = nros::Executor::open(&config).expect("the metadata backend must open");
    let _ = executor
        .node_builder("direct")
        .build()
        .expect("node direct registers");
    executor.register_timer(ms(10), || {}).expect("timer");
    executor
        .register_timer_on_clock(ms(20), TimerClockSource::Ros, || {})
        .expect("timer on a clock");
    executor
        .register_timer_oneshot(ms(30), || {})
        .expect("oneshot");
    let _ = executor.register_guard_condition(|| {}).expect("guard");

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "direct")
        .executable("direct")
        .language("rust");
    let json = nros::metadata_mode::to_json(&export).expect("serialize");
    let mut kinds = timer_kinds(&json);
    kinds.sort();
    assert_eq!(
        kinds,
        vec!["clock", "guard_condition", "oneshot", "wall"],
        "one row per primitive call, counted once: {json}"
    );
}

// GitHub #7600.
/// A Rust caller of `Executor::register_device*`, with no census hook call of
/// its own, gets one device row per registration: the slot is reported where
/// the executor writes it. Before, only the routes that called a per-route
/// hook were counted, and this image's census was two slots short.
#[test]
fn a_rust_caller_of_register_device_reaches_the_census() {
    let _turn = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    nros::metadata_mode::listen_for_registrations();

    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let mut executor = nros::Executor::open(&config).expect("the metadata backend must open");
    let id = executor
        .node_builder("devices")
        .build()
        .expect("node devices registers");
    let _ = executor.register_device(|| {}).expect("device");
    let _ = executor
        .register_device_on(Some(id), || {})
        .expect("node-bound device");

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "devices")
        .executable("devices")
        .language("rust");
    let json = nros::metadata_mode::to_json(&export).expect("serialize");
    assert_eq!(
        timer_kinds(&json),
        vec!["device", "device"],
        "one device row per registration, counted once: {json}"
    );
}
