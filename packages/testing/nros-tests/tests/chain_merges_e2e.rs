//! RFC-0154 D9 (GitHub #6656) — the runtime consumer for the `ChainMerges` cell.
//!
//! `examples/workspaces/chain-merges` is the in-tree example with real merges
//! that RFC-0154's chain guarantees are demonstrated and tested on:
//!
//! - **fusion pair** — two 10 Hz sources matched with an approximate window
//!   at M4's bound (`pair`, 50 ms) and below it (`pair_tight`, 20 ms);
//! - **multi-rate sample** — a 20 Hz timer reading a 50 Hz and a 5 Hz input
//!   (`sample`, both `sampled: true`);
//! - **external event** — `/event/in` with a stated rate floor and
//!   `/event/in_unbounded` without one, both published from outside;
//! - **two unrelated chains** on one core, then inside reservations (D6).
//!
//! The analysis half of RFC-0154 judges the contract; this file proves the
//! example RUNS the topology the contract states, on both bringups: every
//! merge that the contract guarantees delivers, both chains deliver, and the
//! external event reaches its output. `pair_tight` is counted but not
//! asserted, because below M4's bound a match is exactly what the contract
//! does not promise.
//!
//! Run with: `cargo nextest run -p nros-tests --test chain_merges_e2e`.

use nros_tests::{
    TestResult,
    fixtures::{
        ManagedProcess, RequireFixture, ZenohRouter, build_int32_source,
        build_native_workspace_rust_chain_merges_entry,
        build_native_workspace_rust_chain_merges_reserved_entry, require_zenohd, spawn_int32_sink,
    },
    matrix::{
        Cell as MCell, Kind as MK, Lang as ML, PlatformId, Rmw as MR, Tier as MT, Workload as MW,
    },
    output::{CHAIN_MERGES_BOOT_MARKER, INT32_LISTENER_LOG_PREFIX},
};
use rstest::rstest;
use std::{path::PathBuf, process::Command, time::Duration};

/// An output the image publishes and how many samples a run must see on it.
/// `None` is counted and reported but not asserted.
struct Output {
    topic: &'static str,
    at_least: Option<usize>,
    why: &'static str,
}

/// Every output of the image. The minimums are a few periods of each path,
/// well inside the window the test waits.
const OUTPUTS: &[Output] = &[
    Output {
        topic: "/pair/fused",
        at_least: Some(3),
        why: "the approximate pair AT M4's bound (50 ms window, T/2 = 50 ms) matches every message",
    },
    Output {
        topic: "/pair/fused_tight",
        at_least: None,
        why: "below M4's bound (20 ms) a match is not guaranteed, so it is counted only",
    },
    Output {
        topic: "/sample/fused",
        at_least: Some(5),
        why: "the 20 Hz sampling timer publishes once both inputs have been heard",
    },
    Output {
        topic: "/event/out",
        at_least: Some(3),
        why: "the external event with a stated floor reaches its output",
    },
    Output {
        topic: "/event/out_unbounded",
        at_least: Some(3),
        why: "the same event path with no stated floor still runs; only its bound is missing",
    },
    Output {
        topic: "/chain1/out",
        at_least: Some(3),
        why: "chain1 (20 Hz) delivers end to end on its own task",
    },
    Output {
        topic: "/chain2/out",
        at_least: Some(3),
        why: "chain2 (25 Hz) delivers end to end on its own task",
    },
];

/// The cell this file consumes, as a predicate read by both the test and the
/// tripwire.
fn is_chain_merges_cell(c: &MCell) -> bool {
    matches!(c.platform, PlatformId::Linux)
        && matches!(c.kind, MK::Workspace)
        && matches!(c.workload, MW::ChainMerges)
        && matches!(c.tier, MT::Runtime)
}

type Resolver = fn() -> TestResult<PathBuf>;

fn merges_entry() -> TestResult<PathBuf> {
    build_native_workspace_rust_chain_merges_entry().map(|p| p.to_path_buf())
}

fn reserved_entry() -> TestResult<PathBuf> {
    build_native_workspace_rust_chain_merges_reserved_entry().map(|p| p.to_path_buf())
}

#[rstest]
#[case::unreserved("merges_bringup", merges_entry as Resolver)]
#[case::reserved("reserved_bringup", reserved_entry as Resolver)]
fn every_guaranteed_merge_and_both_chains_deliver(#[case] bringup: &str, #[case] entry: Resolver) {
    let cell = nros_tests::matrix::CELLS
        .iter()
        .find(|c| is_chain_merges_cell(c))
        .expect("matrix regression: no Linux/ChainMerges/Workspace/Runtime cell");
    assert!(matches!(cell.lang, ML::Rust) && matches!(cell.rmw, MR::Zenoh));

    let binary = entry().require(&format!("chain-merges {bringup} (linux)"));
    let source = build_int32_source()
        .map(|p| p.to_path_buf())
        .require("int32-source (the external event publisher)");

    require_zenohd();
    let router = ZenohRouter::start_unique()
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start: {e}"));
    let locator = router.locator();

    // Subscriptions live before anything publishes.
    let mut sinks: Vec<(&Output, ManagedProcess)> = OUTPUTS
        .iter()
        .map(|o| (o, spawn_int32_sink(Some(o.topic), &locator)))
        .collect();

    let mut cmd = Command::new(&binary);
    cmd.env("NROS_LOCATOR", &locator).env("RUST_LOG", "info");
    let mut image = ManagedProcess::spawn_image(cmd, format!("chain-merges-{bringup}"))
        .unwrap_or_else(|e| panic!("spawn chain-merges {bringup}: {e}"));
    image
        .wait_for_output_pattern(CHAIN_MERGES_BOOT_MARKER, Duration::from_secs(15))
        .unwrap_or_else(|e| {
            panic!("chain-merges {bringup} never logged `{CHAIN_MERGES_BOOT_MARKER}` ({e})")
        });

    // The external event source: both event topics, every 100 ms, which is
    // inside the floor and ceiling the contract states for `/event/in`.
    let mut src = Command::new(&source);
    src.env("NROS_LOCATOR", &locator)
        .env("NROS_SESSION_MODE", "client")
        .env("NROS_PUB_TOPICS", "/event/in,/event/in_unbounded")
        .env("NROS_PUB_PERIOD_MS", "100")
        .env("RUST_LOG", "info");
    let mut source = ManagedProcess::spawn_image(src, "event-source")
        .unwrap_or_else(|e| panic!("spawn int32-source: {e}"));

    let mut report = Vec::new();
    let mut failures = Vec::new();
    for (o, sink) in sinks.iter_mut() {
        let want = o.at_least.unwrap_or(1);
        let (out, err) =
            sink.collect_until_count(INT32_LISTENER_LOG_PREFIX, want, Duration::from_secs(10));
        let n = nros_tests::count_pattern(&out, INT32_LISTENER_LOG_PREFIX);
        report.push(format!("  {:<22} {n:>3} sample(s)", o.topic));
        if let Some(min) = o.at_least
            && n < min
        {
            failures.push(format!(
                "{}: {n} sample(s), want at least {min}: {}{}",
                o.topic,
                o.why,
                err.unwrap_or_default()
            ));
        }
    }
    source.kill();
    image.kill();
    for (_, s) in sinks.iter_mut() {
        s.kill();
    }
    // What the image printed, for the failure message; `collect_until` returns
    // the output read so far whether or not the pattern appears.
    let image_out = image.collect_until("chain-merges: never printed", Duration::from_secs(2));
    eprintln!("chain-merges {bringup}:\n{}", report.join("\n"));
    assert!(
        failures.is_empty(),
        "chain-merges {bringup}: an output the contract guarantees did not deliver:\n  {}\n\
         --- counts ---\n{}\n--- image output ---\n{image_out}",
        failures.join("\n  "),
        report.join("\n")
    );
}

/// Tripwire — a second cell would need its own case here, or it runs nowhere.
#[test]
fn chain_merges_cases_cover_every_matrix_cell() {
    let cells: Vec<&MCell> = nros_tests::matrix::CELLS
        .iter()
        .filter(|c| is_chain_merges_cell(c))
        .collect();
    assert_eq!(
        cells.len(),
        1,
        "expected exactly ONE Linux/ChainMerges/Workspace/Runtime cell; found {cells:?}. A \
         new cell needs a case in this file, or it runs nowhere."
    );
}

/// RFC-0051 §7c — the cases this file runs are exactly the Runtime cells
/// `matrix::consumer_of` assigns to it. Fixture-free.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::ChainMerges,
        &[(P::Linux, L::Rust, R::Zenoh, W::ChainMerges, K::Workspace)],
    );
}
