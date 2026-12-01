// phase-575 W5.
//! The decision a port's sporadic server makes each poll:
//! throttle the task, restore it, or leave it.
//!
//! ONE implementation, here, for every port that builds a server of its own
//! (the FreeRTOS port's `freertos_task_glue.c` calls it through
//! [`nros_sched_budget_step`]), so the rule is unit-tested on the host instead
//! of only on an emulator. The port supplies the measurements (the task's CPU
//! time, how many mutexes it holds) and applies the action; this owns the
//! arithmetic.
//!
//! The rule:
//! - A window is `period_ns` long. A task that has used `budget_ns` of CPU in
//!   the current window is throttled.
//! - **Never while it holds a mutex.** A kernel that inherits priority only
//!   when a waiter blocks (FreeRTOS) would leave a waiter that blocked while
//!   the task outranked it behind a task at the floor. The throttle is
//!   DEFERRED to the first poll at which the task holds none, not dropped.
//! - **An overrun is debt.** At the end of a window, what the task used past
//!   its budget carries into the next window, so a throttle deferred across a
//!   window boundary is applied in the next one rather than forgiven. A task
//!   that always holds a lock at the moment its budget runs out therefore
//!   cannot keep more than its budget on average. A throttled task is
//!   restored only once a window starts with its debt below one budget.

/// What the port does after a [`step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetAction {
    /// Nothing changes.
    Keep,
    /// Lower the task to the floor.
    Throttle,
    /// Give the task its own priority back.
    Restore,
}

impl BudgetAction {
    const fn code(self) -> u8 {
        match self {
            Self::Keep => 0,
            Self::Throttle => 1,
            Self::Restore => 2,
        }
    }
}

/// One server's state between polls: when its window ends, and the task's
/// CPU time at which the window's consumption is counted from (`base_ns`, its
/// CPU time at the window's start, less any debt carried in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetWindow {
    pub window_end_ns: u64,
    pub base_ns: u64,
}

/// The poll's decision at `now_ns`, for a task that has used `run_ns` of CPU
/// in all and holds `mutexes_held` mutexes, and is `throttled` or not.
#[must_use]
pub fn step(
    w: BudgetWindow,
    now_ns: u64,
    run_ns: u64,
    mutexes_held: u64,
    throttled: bool,
    budget_ns: u64,
    period_ns: u64,
) -> (BudgetWindow, BudgetAction) {
    let mut w = w;
    let period = period_ns.max(1);
    if now_ns >= w.window_end_ns {
        // One or more windows ended. The windows skipped while the poll was
        // late each brought a budget too.
        let windows = (now_ns - w.window_end_ns) / period + 1;
        w.window_end_ns = w
            .window_end_ns
            .saturating_add(windows.saturating_mul(period));
        let used = run_ns.saturating_sub(w.base_ns);
        let debt = used.saturating_sub(budget_ns.saturating_mul(windows));
        w.base_ns = run_ns.saturating_sub(debt);
        let owes_a_budget = debt >= budget_ns;
        return match (throttled, owes_a_budget) {
            (true, false) => (w, BudgetAction::Restore),
            (false, true) if mutexes_held == 0 => (w, BudgetAction::Throttle),
            _ => (w, BudgetAction::Keep),
        };
    }
    let used = run_ns.saturating_sub(w.base_ns);
    if !throttled && used >= budget_ns && mutexes_held == 0 {
        return (w, BudgetAction::Throttle);
    }
    (w, BudgetAction::Keep)
}

/// [`step`] for a port's C server, which keeps the two state words itself.
/// Returns 0 (keep), 1 (throttle) or 2 (restore), and updates both words.
///
/// # Safety
/// `window_end_ns` and `base_ns` point at live `u64`s the caller owns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_sched_budget_step(
    window_end_ns: *mut u64,
    base_ns: *mut u64,
    now_ns: u64,
    run_ns: u64,
    mutexes_held: u64,
    throttled: u8,
    budget_ns: u64,
    period_ns: u64,
) -> u8 {
    if window_end_ns.is_null() || base_ns.is_null() {
        return BudgetAction::Keep.code();
    }
    // SAFETY: the caller's contract.
    let w = unsafe {
        BudgetWindow {
            window_end_ns: *window_end_ns,
            base_ns: *base_ns,
        }
    };
    let (w, action) = step(
        w,
        now_ns,
        run_ns,
        mutexes_held,
        throttled != 0,
        budget_ns,
        period_ns,
    );
    // SAFETY: as above.
    unsafe {
        *window_end_ns = w.window_end_ns;
        *base_ns = w.base_ns;
    }
    action.code()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    const BUDGET: u64 = 2 * MS;
    const PERIOD: u64 = 10 * MS;

    fn at(window_end_ns: u64, base_ns: u64) -> BudgetWindow {
        BudgetWindow {
            window_end_ns,
            base_ns,
        }
    }

    #[test]
    fn a_task_within_its_budget_is_left_alone() {
        let (_, a) = step(at(PERIOD, 0), 5 * MS, BUDGET - 1, 0, false, BUDGET, PERIOD);
        assert_eq!(a, BudgetAction::Keep);
    }

    #[test]
    fn a_task_at_its_budget_is_throttled() {
        let (_, a) = step(at(PERIOD, 0), 5 * MS, BUDGET, 0, false, BUDGET, PERIOD);
        assert_eq!(a, BudgetAction::Throttle);
    }

    /// The throttle waits while the task holds a mutex, and lands at the first
    /// poll at which it holds none, in the same window.
    #[test]
    fn a_mutex_holder_is_throttled_once_it_lets_go() {
        let w = at(PERIOD, 0);
        let (w, a) = step(w, 3 * MS, 3 * MS, 1, false, BUDGET, PERIOD);
        assert_eq!(a, BudgetAction::Keep, "lowered while holding a mutex");
        let (_, a) = step(w, 4 * MS, 4 * MS, 0, false, BUDGET, PERIOD);
        assert_eq!(a, BudgetAction::Throttle, "the deferred throttle was lost");
    }

    /// The acceptance's case: an overrunning callback that holds a lock past
    /// the end of the window, then releases it. The overrun is debt, so the
    /// throttle lands in the NEXT window instead of being forgiven at refill.
    #[test]
    fn a_throttle_deferred_past_the_window_is_applied_in_the_next_one() {
        // Held a lock the whole window and ran all of it: 10 ms against 2 ms.
        let (w, a) = step(
            at(PERIOD, 0),
            PERIOD - MS,
            PERIOD - MS,
            1,
            false,
            BUDGET,
            PERIOD,
        );
        assert_eq!(a, BudgetAction::Keep);
        // The window ends with the lock still held: 8 ms of debt carried in.
        let (w, a) = step(w, PERIOD, PERIOD, 1, false, BUDGET, PERIOD);
        assert_eq!(a, BudgetAction::Keep, "lowered while holding a mutex");
        assert_eq!(w.window_end_ns, 2 * PERIOD);
        assert_eq!(
            w.base_ns,
            PERIOD - (PERIOD - BUDGET),
            "the overrun was forgiven"
        );
        // It lets go: throttled at once, though the new window has barely begun.
        let (w, a) = step(
            w,
            PERIOD + 100_000,
            PERIOD + 100_000,
            0,
            false,
            BUDGET,
            PERIOD,
        );
        assert_eq!(
            a,
            BudgetAction::Throttle,
            "the deferred throttle was forgiven at refill"
        );
        // Throttled, it runs no more of its own; 8 ms of debt is four budgets,
        // so the next three windows keep it at the floor and the fourth frees it.
        let run = PERIOD + 100_000;
        let mut w = w;
        for k in 2..=4 {
            let (nw, a) = step(w, k * PERIOD, run, 0, true, BUDGET, PERIOD);
            assert_eq!(
                a,
                BudgetAction::Keep,
                "restored at window {k} with debt left"
            );
            w = nw;
        }
        let (_, a) = step(w, 5 * PERIOD, run, 0, true, BUDGET, PERIOD);
        assert_eq!(a, BudgetAction::Restore);
    }

    #[test]
    fn a_throttled_task_is_restored_when_the_window_refills() {
        let (w, a) = step(
            at(PERIOD, 0),
            PERIOD,
            BUDGET + MS / 2,
            0,
            true,
            BUDGET,
            PERIOD,
        );
        assert_eq!(a, BudgetAction::Restore);
        assert_eq!(w.window_end_ns, 2 * PERIOD);
        assert_eq!(w.base_ns, BUDGET, "a half-tick overrun is carried as debt");
    }

    /// A late poll that skips whole windows credits each with a budget, so an
    /// idle stretch is not counted as an overrun.
    #[test]
    fn skipped_windows_each_bring_a_budget() {
        let (w, a) = step(
            at(PERIOD, 0),
            5 * PERIOD + MS,
            3 * BUDGET,
            0,
            false,
            BUDGET,
            PERIOD,
        );
        assert_eq!(a, BudgetAction::Keep);
        assert_eq!(w.window_end_ns, 6 * PERIOD);
        assert_eq!(w.base_ns, 3 * BUDGET, "five windows' budgets cover 6 ms");
    }

    #[test]
    fn the_c_entry_point_updates_both_words() {
        let (mut end, mut base) = (PERIOD, 0u64);
        // SAFETY: both point at locals.
        let code = unsafe {
            nros_sched_budget_step(&mut end, &mut base, PERIOD, BUDGET, 0, 1, BUDGET, PERIOD)
        };
        assert_eq!(code, 2);
        assert_eq!((end, base), (2 * PERIOD, BUDGET));
        // SAFETY: a null pointer is refused, not written.
        let code = unsafe {
            nros_sched_budget_step(core::ptr::null_mut(), &mut base, 0, 0, 0, 0, BUDGET, PERIOD)
        };
        assert_eq!(code, 0);
    }
}
