//! An mps3-an536 FreeRTOS image whose wall clock is the BOARD's own: the
//! board's weak `nros_board_wall_clock_ns` reads the PL031 RTC, which QEMU
//! seeds from the host's UTC, so the image's wall clock is epoch time
//! (GitHub #7062, GitHub #7096).
//!
//! **Bucket (phase-329 W4): matrix consumer.** The configured cell
//! `(FreertosMps2, Cpp, Cyclonedds, Pubsub, Workspace) + [ClockBoard]` of
//! `matrix::CELLS`: the mps3-an536 board has no platform axis of its own
//! (issue #6439), so it sits on the FreeRTOS coordinate, as its Rust pair does.
//!
//! The image is the C++ workspace's `an536_talker_board_clock` (the demo
//! bringup): `[knobs.clock] source = "board"`, re-asking the board every 2 s
//! because under `-icount` the monotonic clock and the RTC run at different
//! rates, and a launch running the talker beside `clock_board_pkg`'s
//! `clock_report`. That component prints the wall clock and its state once a
//! second and, unlike the linux images' `clock_board`, links no stub hook, so
//! the board's RTC answers. The test asserts:
//!
//! - the boot names the board as the wall clock's source;
//! - every report is synced, from `board` (source 3);
//! - each report is within [`TOLERANCE`] of the host's UTC read when the line
//!   arrives, over [`HOLD`]: the RTC's seconds edge is good to about 1 ms, the
//!   rest is QEMU scheduling and the runner's load;
//! - the wall clock never steps backwards;
//! - the image links the board's WEAK hook and no strong one.
//!
//! What it does not check: the talker's samples' source stamps. Those come
//! from the backend (`docs/reference/source-timestamps.md`), and seeing them
//! needs a host peer across QEMU's network; this cell holds the clock the
//! image's nodes read.
//!
//! ## Prerequisites
//!
//! - the row `workspace-cpp-mps3-an536-freertos-clock-board`
//!   (`just build freertos`)
//! - `qemu-system-arm` with the `mps3-an536` machine, and `nm`
//!
//! Run with: `cargo nextest run -p nros-tests --test freertos_an536_board_clock`

use nros_tests::{
    fixtures::{
        QemuProcess, RequireFixture, build_freertos_workspace_cpp_an536_clock_board_entry,
        is_qemu_available,
    },
    matrix::{Config, PlatformId},
    output::{CLOCK_BOARD_PREFIX, clock_board_readings, clock_latched_source},
};
use std::{
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// How long the readings are held against the host clock.
const HOLD: Duration = Duration::from_secs(30);

/// The most a reading may sit from the host's UTC, either way. Measured by
/// hand: -0.57..+0.29 s over 34 readings on a loaded host.
const TOLERANCE: Duration = Duration::from_secs(2);

/// Readings the hold must collect: the report runs at 1 Hz, so fewer than this
/// means the image stalled.
const MIN_READINGS: usize = 20;

/// `NROS_WALL_CLOCK_SOURCE_BOARD`.
const SOURCE_BOARD: u8 = 3;

fn host_ns() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the host clock is before the epoch")
        .as_nanos() as i128
}

/// `nm`'s type letter for `nros_board_wall_clock_ns` in `binary`, or `None`
/// when the image does not define it.
fn hook_symbol_kind(binary: &std::path::Path) -> Option<char> {
    let out = Command::new("arm-none-eabi-nm")
        .arg(binary)
        .output()
        .or_else(|_| Command::new("nm").arg(binary).output())
        .unwrap_or_else(|e| nros_tests::unmet!("nm not available: {e}"));
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        let mut f = l.split_whitespace();
        let (_addr, kind, name) = (f.next()?, f.next()?, f.next()?);
        (name == "nros_board_wall_clock_ns")
            .then(|| kind.chars().next())
            .flatten()
    })
}

#[test]
fn the_an536_board_clock_follows_host_utc() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the mps3-an536 board-clock image",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }

    let binary = build_freertos_workspace_cpp_an536_clock_board_entry()
        .require("workspace-cpp-mps3-an536-freertos-clock-board — run `just build freertos`");

    assert_eq!(
        hook_symbol_kind(binary),
        Some('W'),
        "the image must link the board's WEAK PL031 hook and no strong one \
         (a stub such as `clock_board`'s would mask the RTC): {}",
        binary.display()
    );

    let mut qemu =
        QemuProcess::start_mps3_an536_user(binary).expect("start QEMU for the board-clock image");

    let boot = qemu.collect_until(CLOCK_BOARD_PREFIX, Duration::from_secs(60));
    assert_eq!(
        clock_latched_source(&boot),
        Some("board"),
        "the boot did not name the board as the wall clock's source:\n{boot}"
    );

    // (guest wall ns, host ns when the line arrived)
    let mut readings: Vec<(i64, i128)> = Vec::new();
    let mut transcript = boot.clone();
    let mut pending = boot;
    let start = Instant::now();
    while start.elapsed() < HOLD {
        let arrived = host_ns();
        for r in clock_board_readings(&pending) {
            assert!(
                r.synced && r.source == SOURCE_BOARD,
                "a report is not synced from the board (source {}, synced {}):\n{transcript}",
                r.source,
                r.synced
            );
            readings.push((r.wall_ns, arrived));
        }
        pending = qemu.collect_until(CLOCK_BOARD_PREFIX, Duration::from_secs(5));
        transcript.push_str(&pending);
    }
    qemu.kill();

    assert!(
        readings.len() >= MIN_READINGS,
        "only {} wall-clock reports in {HOLD:?} (expected about one a second):\n{transcript}",
        readings.len()
    );

    let tol = TOLERANCE.as_nanos() as i128;
    let offsets: Vec<f64> = readings
        .iter()
        .map(|&(g, h)| (g as i128 - h) as f64 / 1e9)
        .collect();
    let (lo, hi) = offsets
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), &o| (lo.min(o), hi.max(o)));
    eprintln!(
        "board clock minus host UTC over {} readings: {lo:+.3}..{hi:+.3} s",
        readings.len()
    );
    for &(g, h) in &readings {
        assert!(
            (g as i128 - h).abs() <= tol,
            "a wall-clock reading ({g} ns) is {:+.3} s from the host's UTC, beyond \
             {TOLERANCE:?}:\n{transcript}",
            (g as i128 - h) as f64 / 1e9
        );
    }

    for pair in readings.windows(2) {
        assert!(
            pair[1].0 >= pair[0].0,
            "the wall clock stepped backwards: {} ns then {} ns:\n{transcript}",
            pair[0].0,
            pair[1].0
        );
    }
}

/// The case above answers exactly the cell `matrix::consumer_of` routes here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_config_cases,
    };
    assert_consumer_config_cases(
        Consumer::FreertosAn536BoardClock,
        &[(
            (
                P::FreertosMps2,
                L::Cpp,
                R::Cyclonedds,
                W::Pubsub,
                K::Workspace,
            ),
            &[Config::ClockBoard],
        )],
    );
}
