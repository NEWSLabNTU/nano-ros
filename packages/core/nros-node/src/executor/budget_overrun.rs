// RFC-0142 D1 (amended 2026-11-29).
//! A port's budget server's overrun reports, handed to the executor's one
//! violation path.
//!
//! A budget overrun is a `budget-overrun-runtime`
//! violation, recorded through `Monitor::record` like every other rule, so the
//! log line, the trace and `/diagnostics` all get the same report. A port's
//! server (the FreeRTOS port's `freertos_task_glue.c`) detects the overrun on
//! its timer task, which cannot reach the executor. So it posts the overrun
//! here, per level, lock-free, and that level's next pass that dispatches
//! takes it ([`take`]) and records it.
//!
//! One pending report per level: a second overrun before the level's pass
//! takes the first overwrites it, keeping the newest numbers, and counts the
//! one it replaced in [`overwritten`]. A level that overruns its budget every
//! window still reports once a pass.

use portable_atomic::{AtomicU32, Ordering};

use super::level_liveness::MAX_LEVELS;

/// Per level: the pending report's measured CPU (microseconds) plus one, 0 =
/// none pending, so one word says both whether and what.
static MEASURED: [AtomicU32; MAX_LEVELS] = [const { AtomicU32::new(0) }; MAX_LEVELS];
/// Per level: the pending report's declared budget (microseconds).
static DECLARED: [AtomicU32; MAX_LEVELS] = [const { AtomicU32::new(0) }; MAX_LEVELS];
/// Reports overwritten before a pass took them, all levels.
static OVERWRITTEN: AtomicU32 = AtomicU32::new(0);

/// Post an overrun for `level`: its task used `measured_us` of CPU in a
/// window whose budget is `budget_us`. A level outside the table is ignored.
pub fn post(level: u8, measured_us: u32, budget_us: u32) {
    let l = level as usize;
    if l >= MAX_LEVELS {
        return;
    }
    // The declared half first: a pass that sees the measured word sees it.
    DECLARED[l].store(budget_us, Ordering::Relaxed);
    let prev = MEASURED[l].swap(measured_us.saturating_add(1), Ordering::AcqRel);
    if prev != 0 {
        OVERWRITTEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Take `level`'s pending overrun, as `(measured_us, budget_us)`.
pub fn take(level: u8) -> Option<(u32, u32)> {
    let l = level as usize;
    if l >= MAX_LEVELS {
        return None;
    }
    let m = MEASURED[l].swap(0, Ordering::AcqRel);
    if m == 0 {
        return None;
    }
    Some((m - 1, DECLARED[l].load(Ordering::Relaxed)))
}

/// Reports a newer one replaced before a pass took them, since boot.
pub fn overwritten() -> u32 {
    OVERWRITTEN.load(Ordering::Relaxed)
}

/// [`post`] for a port's C budget server. Safe from any task context.
#[unsafe(no_mangle)]
pub extern "C" fn nros_sched_budget_overrun(level: u32, measured_us: u32, budget_us: u32) {
    post(level.min(255) as u8, measured_us, budget_us);
}

/// The violation a taken report becomes. `fqn` is the SC slot stand-in the
/// deadline monitor also uses at this altitude.
#[cfg(any(has_rmw, test))]
pub(crate) fn violation(measured_us: u32, budget_us: u32) -> super::monitor::Violation {
    super::monitor::Violation {
        rule: "budget-overrun-runtime",
        fqn: "sched-context",
        measured: measured_us,
        declared: budget_us,
        level: "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each test uses its own level: the table is image-global.

    #[test]
    fn a_posted_overrun_is_taken_once() {
        post(20, 2_300, 2_000);
        assert_eq!(take(20), Some((2_300, 2_000)));
        assert_eq!(take(20), None);
    }

    #[test]
    fn a_zero_measurement_is_still_a_report() {
        post(21, 0, 2_000);
        assert_eq!(take(21), Some((0, 2_000)));
    }

    #[test]
    fn a_second_post_before_the_take_keeps_the_newest_and_counts_the_first() {
        let before = overwritten();
        post(22, 2_100, 2_000);
        post(22, 2_900, 2_000);
        assert_eq!(take(22), Some((2_900, 2_000)));
        assert!(overwritten() > before);
    }

    #[test]
    fn a_level_outside_the_table_is_ignored() {
        post(200, 1, 1);
        assert_eq!(take(200), None);
    }

    #[test]
    fn the_violation_names_rule_code_18() {
        let v = violation(2_300, 2_000);
        assert_eq!(super::super::monitor::rule_code(v.rule), 18);
        assert_eq!((v.measured, v.declared), (2_300, 2_000));
    }
}
