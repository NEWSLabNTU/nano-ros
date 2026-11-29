//! phase-575 W5 -- a FreeRTOS sched task's budget, held by the PORT's sporadic
//! server (`nros_freertos_apply_current_budget`, `freertos_task_glue.c`), on
//! mps2-an385 under QEMU.
//!
//! `levels-cpp`'s `budget.launch.xml` runs two levels:
//! - `load_capped` burns 80 ms of CPU per 10 Hz release on `capped`
//!   (FreeRTOS priority 3, `real_time`, 2000us per 10000us, a 20 ms
//!   deadline, `warn`);
//! - `load_boot` burns 100 us per release on `background` (the boot level,
//!   priority 2, a 5 ms deadline, `warn`).
//!
//! The acceptance, as ruled on 2026-11-29:
//! - the injected overrun is throttled at its budget and logged;
//! - a deadline miss runs its policy;
//! - the other sched tasks keep the deadlines they keep WITHOUT the overrun.
//!
//! The last one is relative because a level image on FreeRTOS has a floor of
//! its own: the levels' shared executor lock delays the boot level by tens of
//! milliseconds with nothing long running beside it (issue 3033). So the test
//! MEASURES that floor in the same run, from the image's idle twin
//! (`freertos_budget_idle`: the same budgeted task burning 100 us), rather
//! than carrying a number that would rot on a faster host. It also runs the
//! unthrottled twin (`freertos_budget_off`: the same 80 ms burn on a task
//! with no budget), which shows the boot level's lateness the server removes.

use nros_tests::fixtures::{
    RequireFixture, build_freertos_workspace_cpp_levels_budget_entry,
    build_freertos_workspace_cpp_levels_budget_idle_entry,
    build_freertos_workspace_cpp_levels_budget_off_entry,
};
use std::{path::Path, time::Duration};

/// The boot level's releases each run collects: 15 s of its 10 Hz timer.
const BOOT_RELEASES: usize = 150;

/// `background`'s and `capped`'s declared deadlines (system.toml).
const BOOT_DEADLINE_US: u64 = 5_000;
const CAPPED_DEADLINE_US: u64 = 20_000;

/// `capped`'s budget and one tick: what a throttled task can still take from
/// the boot level beyond the floor. It runs for its budget at its own priority
/// in every period, and the server lowers it up to one tick late (it polls
/// each tick).
const CAPPED_BUDGET_US: u64 = 2_000;
const TICK_US: u64 = 1_000;

/// How much later the unthrottled run's worst boot release must be than the
/// throttled run's for the server to have done what it is for. Measured
/// 2026-11-29: about 890 ms against about 40 ms.
const UNTHROTTLED_FACTOR: u64 = 4;

/// Boot `bin` on QEMU against the router and collect its console until the
/// boot level has released `BOOT_RELEASES` times.
fn run(bin: &Path, what: &str) -> String {
    let mut qemu = nros_tests::qemu::QemuProcess::start_mps2_an385_networked(bin)
        .unwrap_or_else(|e| panic!("boot the {what} image on QEMU: {e}"));
    let console =
        qemu.collect_until_count("[load_boot] tick=", BOOT_RELEASES, Duration::from_secs(120));
    qemu.kill();
    let boots = console.matches("[load_boot] tick=").count();
    assert!(
        boots >= BOOT_RELEASES,
        "the {what} image's boot level released {boots} times, not {BOOT_RELEASES}: it did \
         not come up or stalled\n--- console ---\n{console}"
    );
    console
}

/// Every deadline miss the executor reported against `declared_us`: the
/// callback's measured time, from its `warn` policy's line.
fn misses(console: &str, declared_us: u64) -> Vec<u64> {
    let tail = format!(" declared={declared_us}");
    console
        .lines()
        .filter(|l| {
            l.contains("contract violation: deadline-miss-runtime") && l.trim_end().ends_with(&tail)
        })
        .filter_map(|l| {
            l.split("measured=")
                .nth(1)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

/// One line per run for whoever reads a red: the boot level's misses, their
/// median and worst, and how often `capped` was throttled.
fn summarize(what: &str, console: &str) {
    let mut m = misses(console, BOOT_DEADLINE_US);
    m.sort_unstable();
    let median = m.get(m.len() / 2).copied().unwrap_or(0);
    let throttles = console.matches("nros: budget exhausted").count();
    eprintln!(
        "budget: {what}: {} boot releases, {} past {BOOT_DEADLINE_US} us (median {median} us, \
         worst {} us), {throttles} throttle line(s)",
        console.matches("[load_boot] tick=").count(),
        m.len(),
        m.last().copied().unwrap_or(0),
    );
}

/// The boot level's late releases, at the 95th percentile: the release time
/// 95 % of its misses stay within, or its deadline when it missed none.
///
/// Not the single worst. Under QEMU a run's worst is one stall the guest's
/// clock happened to take, and it comes from the emulation, not the image:
/// measured 2026-11-29, one stall of exactly 217,828 us appeared in an IDLE
/// run once and in a throttled run once, and an idle run's worst moved from
/// 58 ms to 218 ms between two runs of one image. The percentile is the bound
/// a run can repeat, so the comparison asks the question the acceptance does.
fn late_boot_us(console: &str) -> u64 {
    let mut m = misses(console, BOOT_DEADLINE_US);
    if m.is_empty() {
        return BOOT_DEADLINE_US;
    }
    m.sort_unstable();
    m[(m.len() * 95 / 100).min(m.len() - 1)]
}

#[test]
fn a_freertos_level_past_its_budget_is_throttled_by_the_port() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::FreertosMps2],
        "the FreeRTOS budget images",
    );
    for id in [
        "workspace-cpp-freertos-levels-budget",
        "workspace-cpp-freertos-levels-budget-idle",
        "workspace-cpp-freertos-levels-budget-off",
    ] {
        nros_tests::fixtures::lane::require_workspace_in_lane(id).require(id);
    }
    if !nros_tests::qemu::qemu_system_available("qemu-system-arm") {
        nros_tests::unmet!("qemu-system-arm not found (env, build/qemu, store, PATH)");
    }
    nros_tests::fixtures::require_zenohd();
    let throttled =
        build_freertos_workspace_cpp_levels_budget_entry().require("the FreeRTOS budget image");
    let idle = build_freertos_workspace_cpp_levels_budget_idle_entry()
        .require("the FreeRTOS budget image's idle twin");
    let off = build_freertos_workspace_cpp_levels_budget_off_entry()
        .require("the FreeRTOS budget image's unthrottled twin");

    // One router for the three images, which bake the same locator.
    let _router = nros_tests::fixtures::or_unmet(nros_tests::fixtures::ZenohRouter::start_slirp(
        nros_tests::alloc::FREERTOS_BUDGET_PORT,
    ));

    let idle_console = run(idle, "idle twin");
    summarize("idle twin", &idle_console);
    let throttled_console = run(throttled, "budget");
    summarize("budget", &throttled_console);
    let off_console = run(off, "unthrottled twin");
    summarize("unthrottled twin", &off_console);

    // The overrun is throttled at its budget, by the port, and logged.
    for marker in [
        "nros: budget set sched_task=`capped` 2000us/10000us enforced by the PORT",
        "nros: level budget sched_task=`capped` 2000us/10000us enforced by the PORT",
        "nros: budget exhausted sched_task=`capped`",
    ] {
        assert!(
            throttled_console.contains(marker),
            "`{marker}` absent: the port does not hold `capped`'s budget\n--- console ---\n\
             {throttled_console}"
        );
    }
    assert!(
        !off_console.contains("nros: budget set sched_task="),
        "the unthrottled twin states a budget, so it is no control\n--- console ---\n{off_console}"
    );

    // A deadline miss runs its policy: every 80 ms release of `capped` misses
    // 20 ms, and its `warn` reports each one.
    let capped_releases = throttled_console.matches("[load_capped] tick=").count();
    let capped_misses = misses(&throttled_console, CAPPED_DEADLINE_US).len();
    assert!(
        capped_releases > 0 && capped_misses >= capped_releases,
        "`capped` released {capped_releases} times past its {CAPPED_DEADLINE_US} us deadline \
         and its `warn` policy reported {capped_misses} misses\n--- console ---\n\
         {throttled_console}"
    );

    // The other sched task keeps the deadline it keeps without the overrun.
    let floor = late_boot_us(&idle_console);
    let with_server = late_boot_us(&throttled_console);
    let without_server = late_boot_us(&off_console);
    eprintln!(
        "budget: boot level's late releases (p95), idle {floor} us, throttled overrun \
         {with_server} us, unthrottled overrun {without_server} us"
    );
    assert!(
        with_server <= floor + CAPPED_BUDGET_US + TICK_US,
        "beside the throttled overrun the boot level's late releases (p95) took {with_server} \
         us, past its idle floor {floor} us plus one budget and one tick: the server lets the \
         overrun take more than its budget from the other level\n--- console ---\n\
         {throttled_console}"
    );
    assert!(
        without_server >= UNTHROTTLED_FACTOR * with_server,
        "unthrottled, the boot level's late releases (p95) took {without_server} us, not {}x \
         the throttled run's {with_server} us: the control does not show what the server \
         removes\n--- console ---\n{off_console}",
        UNTHROTTLED_FACTOR
    );
}
