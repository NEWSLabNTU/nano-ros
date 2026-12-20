//! The executor's lock is handed to an urgent waiter between two pieces of a
//! less urgent level's pass tail, on FreeRTOS on MPS2-AN385 (GitHub #6820).
//!
//! **Bucket: matrix consumer.** The cell
//! `(FreertosMps2, Rust, Zenoh, PassTailHandoff, Workspace)` and its negative
//! control, the same cell with `[MeasureWholeTail]`.
//!
//! The images are `packages/testing/fixtures/pass-tail-handoff`'s. A 10 ms
//! timer on the urgent level logs the worst lateness it has seen, which is how
//! long it waited for the executor's lock; on the less urgent level two
//! components each tick for [`TICK_US`] after their own 100 ms timer, so that
//! level's pass tail has two pieces.
//!
//! - `handoff`: the executor gives the lock up between the two pieces, and
//!   FreeRTOS hands it to the urgent waiter at the release, so the worst wait
//!   is one piece: at least [`TICK_US`] (the tail really blocked), below
//!   1.5 × [`TICK_US`].
//! - `handoff_whole`: built with `executor.measure_whole_tail`, it holds the
//!   lock across the whole tail, so the urgent level waits for both pieces:
//!   at least 1.5 × [`TICK_US`]. The negative control, which is what makes the
//!   first bound mean the handoff and not a quiet tail.
//!
//! Both images run in this one test and are never skipped apart: their rows
//! share one coordinate, so a lane takes both or neither, and a missing or
//! stale image is unmet. Measured on 118 (issue comment 7885171846): 20.2 ms
//! against 40.2 ms.
//!
//! ## Prerequisites
//!
//! - the rows `pass-tail-handoff-freertos` and
//!   `pass-tail-handoff-freertos-whole` (`just build freertos`)
//! - `qemu-system-arm` and `zenohd`
//!
//! Run with: `cargo nextest run -p nros-tests --test freertos_pass_tail_handoff_e2e`

use nros_tests::{
    alloc::{PASS_TAIL_HANDOFF_WHOLE_PORT, port_of},
    fixtures::{
        QemuProcess, RequireFixture, ZenohRouter, build_pass_tail_handoff_freertos,
        build_pass_tail_handoff_freertos_whole, is_qemu_available,
    },
    matrix::{Lang, PlatformId, Workload},
    output::PASS_TAIL_HANDOFF_PREFIX,
    process::require_zenohd,
};
use std::{path::Path, time::Duration};

/// One piece of the less urgent level's tail, µs: `piece_*_pkg::TICK_US`.
const TICK_US: u64 = 20_000;

/// Urgent ticks a run collects before its worst wait is read: enough for the
/// less urgent level's 100 ms timers to have run both pieces many times.
const TICKS: u64 = 1_500;

/// How long one report may take to arrive.
const REPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// The worst wait and the tick count of one report line, or `None` when the
/// line is not one.
fn report(line: &str) -> Option<(u64, u64)> {
    let rest = &line[line.find(PASS_TAIL_HANDOFF_PREFIX)? + PASS_TAIL_HANDOFF_PREFIX.len()..];
    let mut words = rest.split_whitespace();
    let worst = words.next()?.parse().ok()?;
    if words.next()? != "us" || words.next()? != "over" {
        return None;
    }
    let ticks = words.next()?.parse().ok()?;
    Some((worst, ticks))
}

/// Boot `binary` under a router on `port`, and the urgent level's worst wait,
/// µs, once it has run [`TICKS`] ticks.
fn worst_wait(binary: &Path, port: u16, what: &str) -> u64 {
    let _router = ZenohRouter::start_on("0.0.0.0", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let mut qemu = QemuProcess::start_mps2_an385_networked(binary)
        .unwrap_or_else(|e| panic!("start QEMU for {what}: {e}"));
    loop {
        let out = qemu
            .wait_for_output_pattern(PASS_TAIL_HANDOFF_PREFIX, REPORT_TIMEOUT)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let Some((worst, ticks)) = out.lines().rev().find_map(report) else {
            panic!("{what}: a report line that does not parse:\n{out}");
        };
        if ticks >= TICKS {
            eprintln!("{what}: urgent worst wait {worst} us over {ticks} ticks");
            return worst;
        }
    }
}

#[test]
fn freertos_pass_tail_hands_the_lock_to_an_urgent_waiter() {
    // Both images or neither: their rows share one coordinate.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the pass-tail handoff images",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }
    require_zenohd();
    let handoff = build_pass_tail_handoff_freertos()
        .require("pass-tail-handoff-freertos — run `just build freertos`");
    let whole = build_pass_tail_handoff_freertos_whole()
        .require("pass-tail-handoff-freertos-whole — run `just build freertos`");

    let one_piece = worst_wait(
        handoff,
        port_of(
            PlatformId::FreertosMps2,
            Lang::Rust,
            Workload::PassTailHandoff,
        ),
        "handoff (lock released between pieces)",
    );
    let both_pieces = worst_wait(
        whole,
        PASS_TAIL_HANDOFF_WHOLE_PORT,
        "handoff_whole (lock held across the tail)",
    );

    assert!(
        one_piece >= TICK_US,
        "the urgent level never waited a whole piece ({one_piece} us < {TICK_US} us): the tail \
         did not block it, so the run shows nothing about the handoff"
    );
    assert!(
        one_piece * 2 < TICK_US * 3,
        "the urgent level waited {one_piece} us, more than one {TICK_US} us piece and a half: \
         the release between pieces did not hand it the lock"
    );
    assert!(
        both_pieces * 2 >= TICK_US * 3,
        "the negative control waited only {both_pieces} us, under 1.5 x {TICK_US} us: the image \
         built to hold the lock across the tail did not, so the bound above proves nothing"
    );
}

/// The case above answers exactly the cells `matrix::consumer_of` routes here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Config, Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_config_cases,
    };
    let cell = (
        P::FreertosMps2,
        L::Rust,
        R::Zenoh,
        W::PassTailHandoff,
        K::Workspace,
    );
    assert_consumer_config_cases(
        Consumer::FreertosPassTailHandoff,
        &[(cell, &[]), (cell, &[Config::MeasureWholeTail])],
    );
}
