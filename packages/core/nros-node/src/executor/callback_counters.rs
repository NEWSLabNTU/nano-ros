//! Per-callback counters: what the executor saw each callback do.
//!
//! A trace is the best evidence of a schedule and the most expensive: it needs
//! a buffer and a host to drain it, and many deployed images have neither.
//! The executor also keeps, per callback slot, the statistics RTEMS's rate
//! monotonic manager keeps per period: the job count, the missed deadlines,
//! and the minimum, maximum and mean of execution time and response time.
//! They are a few words of the executor's backing per slot, filled from clock
//! reads the executor already makes, so they reach images that cannot afford
//! tracing. Counters give extremes, not the schedule that produced them; a
//! miss a counter finds is diagnosed with a trace.
//!
//! Read them with [`Executor::callback_counters`](super::Executor::callback_counters),
//! indexed by the callback's slot, which is the handle the callback trace's
//! `register` event names.
//!
//! # What each number is
//!
//! * **Execution time** is the dispatch: callback entry to exit, on the
//!   executor's clock.
//! * **Response time** is the dispatch end minus the job's release, taken per
//!   dispatch kind:
//!   - a timer on the steady clock: its due instant, which the executor knows
//!     exactly from how far the timer ran past its period
//!     ([`ResponseFrom::Release`]);
//!   - everything else (a subscription, a service, a timer on another clock):
//!     the instant the executor first found the callback ready. The true
//!     release (a sample's arrival) is no later than that, so the response is
//!     a LOWER BOUND on the real one ([`ResponseFrom::Readiness`]). An
//!     observed maximum above an analysed bound is still a real miss; one
//!     below it is no counterexample, never a proof.
//!   - each later message of a burst one dispatch runs: the previous
//!     message's end, where it is proven queued
//!     ([`ResponseFrom::BurstReadiness`]);
//!   - a message still queued when a job ends: that job's end, for the same
//!     reason, not the next scan;
//!   - a job with none of these (an always-ready slot, a timer whose due
//!     instant is unknown): its own dispatch start, its execution alone
//!     ([`ResponseFrom::Start`]).
//!
//!   Every one of these is a LOWER BOUND on the real response, so an
//!   observed maximum above an analysed bound is a real miss.
//!   No run can confirm the other side: an upper bound needs each
//!   message's arrival, which the executor never sees.
//!
//!   **This is not end-to-end.** Every subscription response, a burst's or
//!   not, starts when the executor first saw the subscription ready. Time a
//!   message spent in the transport before that scan (the network, the RMW's
//!   own queue) is not in it, so neither the counters nor the deadline rule
//!   see it. The response-time analysis takes its release from the same
//!   instant, so the two agree; the transport's share belongs to the path's
//!   latency budget, not to a callback's deadline.
//! * **Missed** counts the jobs the runtime deadline rule
//!   (`deadline-miss-runtime`) judged late: a response above the bound
//!   SchedContext's `deadline_us`. The rule judges the same lower-bound
//!   response recorded here, so a miss it counts is a real miss, and a job
//!   it passes may still have missed by up to the wait before readiness.
//!
//! Every number is in microseconds of the executor's clock. With no clock
//! installed the executor reads none, so only the job count moves.

// RFC-0151 D10 and R16 (#6328, slice E2). The backlog stamp is GitHub
// #7589, the start anchor #7588, the missing arrival stamp #7590.

/// Where a response time was measured from.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponseFrom {
    /// No response measured yet (no clock, or no job).
    #[default]
    None = 0,
    /// From the instant the executor first found the callback ready, which is
    /// no earlier than its release: a lower bound on the response.
    Readiness = 1,
    /// From the job's release itself (a steady-clock timer's due instant):
    /// the response exactly, to the clock's resolution.
    Release = 2,
    // GitHub #7561.
    /// A later message of a burst, from the previous message's end (#7589):
    /// its own call began there, so it was queued by then, and the response
    /// is a lower bound like [`Self::Readiness`]'s.
    BurstReadiness = 3,
    // GitHub #7588.
    /// From the job's own dispatch start: no scan stamped it and it has no
    /// exact release (an always-ready slot, or a timer whose due instant
    /// is unknown). That is its execution time alone, the weakest lower
    /// bound: a miss judged on it is still real, but it says nothing about
    /// the wait before the dispatch.
    Start = 4,
}

impl ResponseFrom {
    // GitHub #7588 -- how little a response measured this way says about
    // the real one: exact first, then ever weaker lower bounds.
    fn weakness(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Release => 1,
            Self::Readiness => 2,
            Self::BurstReadiness => 3,
            Self::Start => 4,
        }
    }
}

/// One callback slot's counters. Read-only to a user; the executor fills it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallbackCounters {
    /// Jobs dispatched: dispatches in which the callback did work.
    pub jobs: u32,
    /// Jobs the runtime deadline rule judged late: a response above the
    /// bound SchedContext's deadline (see the module documentation).
    pub missed: u32,
    /// Jobs dispatched with a clock: each has an execution and a response
    /// recorded, so this is the divisor of both means.
    pub timed_jobs: u32,
    /// Shortest execution, µs (`u32::MAX` until one is recorded).
    pub exec_min_us: u32,
    /// Longest execution, µs.
    pub exec_max_us: u32,
    /// Sum of executions, µs: the mean is `exec_sum_us / timed_jobs`.
    pub exec_sum_us: u64,
    /// Shortest response, µs (`u32::MAX` until one is recorded).
    pub resp_min_us: u32,
    /// Longest response, µs.
    pub resp_max_us: u32,
    /// Sum of responses, µs: the mean is `resp_sum_us / timed_jobs`.
    pub resp_sum_us: u64,
    /// What the last job's response was measured from.
    pub response_from: ResponseFrom,
    // GitHub #7588.
    /// The weakest source any timed job's response was measured from:
    /// [`ResponseFrom::Release`] only if every one was exact, otherwise the
    /// weakest seen (`Start` > `BurstReadiness` > `Readiness` > `Release`).
    /// This labels the row: a consumer comparing the extremes against a
    /// bound reads this, not [`Self::response_from`] (the last job's), and not
    /// the maximum's own source, since a lower-bound job may truly have
    /// exceeded a bound while measuring under an exact maximum.
    pub resp_from_weakest: ResponseFrom,
    // The instant this slot was first found ready and not yet dispatched, or
    // the running job's exact release (`ready_exact`).
    ready_at_us: Option<u64>,
    ready_exact: bool,
    // GitHub #7561.
    /// The stamp is the previous message's end, standing for a
    /// later message of a burst ([`ResponseFrom::BurstReadiness`]).
    ready_burst: bool,
}

impl Default for CallbackCounters {
    fn default() -> Self {
        Self {
            jobs: 0,
            missed: 0,
            timed_jobs: 0,
            exec_min_us: u32::MAX,
            exec_max_us: 0,
            exec_sum_us: 0,
            resp_min_us: u32::MAX,
            resp_max_us: 0,
            resp_sum_us: 0,
            response_from: ResponseFrom::None,
            resp_from_weakest: ResponseFrom::None,
            ready_at_us: None,
            ready_exact: false,
            ready_burst: false,
        }
    }
}

impl CallbackCounters {
    /// The mean execution, µs; `None` before the first timed job.
    #[must_use]
    pub fn exec_mean_us(&self) -> Option<u64> {
        (self.timed_jobs > 0).then(|| self.exec_sum_us / u64::from(self.timed_jobs))
    }

    /// The mean response, µs; `None` before the first response.
    #[must_use]
    pub fn resp_mean_us(&self) -> Option<u64> {
        (self.timed_jobs > 0).then(|| self.resp_sum_us / u64::from(self.timed_jobs))
    }

    /// The slot was found ready at `now_us`. The earliest stamp stands until
    /// the job is dispatched, so a job deferred across passes keeps the
    /// instant it was first seen.
    // Called by the dispatch, which only an RMW seam compiles (`has_rmw`).
    #[cfg_attr(not(any(has_rmw, test)), allow(dead_code))]
    pub(crate) fn mark_ready(&mut self, now_us: u64) {
        if self.ready_at_us.is_none() {
            self.ready_at_us = Some(now_us);
        }
    }

    // GitHub #7561.
    /// The next job is a later message of a burst, proven queued at
    /// `stamp_us` (the previous message's end, #7589): its response is
    /// measured from there.
    #[cfg_attr(not(any(has_rmw, test)), allow(dead_code))]
    pub(crate) fn mark_burst_ready(&mut self, stamp_us: u64) {
        self.ready_at_us = Some(stamp_us);
        self.ready_exact = false;
        self.ready_burst = true;
    }

    /// The job now dispatching was released at `release_us`, exactly (a
    /// steady-clock timer's due instant). Replaces any readiness stamp.
    // Called by the dispatch, which only an RMW seam compiles (`has_rmw`).
    #[cfg_attr(not(any(has_rmw, test)), allow(dead_code))]
    pub(crate) fn mark_released(&mut self, release_us: u64) {
        self.ready_at_us = Some(release_us);
        self.ready_exact = true;
    }

    /// The response a dispatch spanning `start_us..end_us` had: from the
    /// readiness stamp, or from `start_us` when there is none (or the stamp is
    /// later), so it is never longer than the real response. Does not consume
    /// the stamp: the deadline rule asks before [`Self::record`] runs.
    // Called by the dispatch, which only an RMW seam compiles (`has_rmw`).
    #[cfg_attr(not(any(has_rmw, test)), allow(dead_code))]
    pub(crate) fn response_us(&self, start_us: u64, end_us: u64) -> u32 {
        let from = self.ready_at_us.map_or(start_us, |r| r.min(start_us));
        clamp_us(end_us.saturating_sub(from))
    }

    /// One dispatch ended. `did_work` false (a timer polled before it was
    /// due) is no job and leaves the readiness stamp for the dispatch that
    /// does run it. `span_us` is the dispatch's (start, end), when the
    /// executor read its clock.
    // Called by the dispatch, which only an RMW seam compiles (`has_rmw`).
    #[cfg_attr(not(any(has_rmw, test)), allow(dead_code))]
    pub(crate) fn record(&mut self, did_work: bool, span_us: Option<(u64, u64)>, missed: bool) {
        if !did_work {
            return;
        }
        self.jobs = self.jobs.saturating_add(1);
        if missed {
            self.missed = self.missed.saturating_add(1);
        }
        let Some((start, end)) = span_us else {
            self.ready_at_us = None;
            self.ready_exact = false;
            self.ready_burst = false;
            return;
        };
        let resp = self.response_us(start, end);
        let from = if self.ready_at_us.is_none() {
            ResponseFrom::Start
        } else if self.ready_exact {
            ResponseFrom::Release
        } else if self.ready_burst {
            ResponseFrom::BurstReadiness
        } else {
            ResponseFrom::Readiness
        };
        self.ready_at_us = None;
        self.ready_exact = false;
        self.ready_burst = false;
        let exec = clamp_us(end.saturating_sub(start));
        self.timed_jobs = self.timed_jobs.saturating_add(1);
        self.exec_min_us = self.exec_min_us.min(exec);
        self.exec_max_us = self.exec_max_us.max(exec);
        self.exec_sum_us = self.exec_sum_us.saturating_add(u64::from(exec));
        self.resp_min_us = self.resp_min_us.min(resp);
        self.resp_max_us = self.resp_max_us.max(resp);
        if self.timed_jobs == 1 || from.weakness() > self.resp_from_weakest.weakness() {
            self.resp_from_weakest = from;
        }
        self.resp_sum_us = self.resp_sum_us.saturating_add(u64::from(resp));
        self.response_from = from;
    }
}

// Called by the dispatch, which only an RMW seam compiles (`has_rmw`).
#[cfg_attr(not(any(has_rmw, test)), allow(dead_code))]
fn clamp_us(v: u64) -> u32 {
    v.min(u64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_records_execution_and_a_response_from_its_readiness() {
        let mut c = CallbackCounters::default();
        assert_eq!((c.exec_mean_us(), c.resp_mean_us()), (None, None));
        c.mark_ready(100);
        c.mark_ready(150); // a later sighting does not move the stamp
        c.record(true, Some((180, 200)), false);
        assert_eq!((c.jobs, c.timed_jobs), (1, 1));
        assert_eq!((c.exec_min_us, c.exec_max_us), (20, 20));
        assert_eq!((c.resp_min_us, c.resp_max_us), (100, 100));
        assert_eq!(c.response_from, ResponseFrom::Readiness);

        // Unstamped: the response is from the dispatch's own start, and
        // says so (#7588).
        c.record(true, Some((300, 340)), true);
        assert_eq!(c.response_from, ResponseFrom::Start);
        assert_eq!(
            c.resp_from_weakest,
            ResponseFrom::Start,
            "the row's weakest"
        );
        assert_eq!((c.jobs, c.missed), (2, 1));
        assert_eq!((c.exec_min_us, c.exec_max_us), (20, 40));
        assert_eq!((c.resp_min_us, c.resp_max_us), (40, 100));
        assert_eq!(c.exec_mean_us(), Some(30));
        assert_eq!(c.resp_mean_us(), Some(70));
    }

    #[test]
    fn a_poll_that_did_no_work_is_no_job_and_keeps_the_stamp() {
        let mut c = CallbackCounters::default();
        c.mark_ready(10);
        c.record(false, Some((20, 21)), false);
        assert_eq!(c, {
            let mut want = CallbackCounters::default();
            want.mark_ready(10);
            want
        });
        c.record(true, Some((50, 60)), false);
        assert_eq!(c.resp_max_us, 50, "from the first stamp, not the poll");
    }

    #[test]
    fn without_a_clock_only_jobs_and_overruns_move() {
        let mut c = CallbackCounters::default();
        c.record(true, None, true);
        assert_eq!((c.jobs, c.missed, c.timed_jobs), (1, 1, 0));
        assert_eq!(c.response_from, ResponseFrom::None);
        assert_eq!(c.exec_mean_us(), None);
    }

    #[test]
    fn an_exact_release_is_tagged_and_replaces_a_readiness_stamp() {
        let mut c = CallbackCounters::default();
        c.mark_ready(100);
        c.mark_released(40);
        c.record(true, Some((90, 110)), true);
        assert_eq!((c.resp_max_us, c.missed), (70, 1));
        assert_eq!(c.response_from, ResponseFrom::Release);
        // The next job, unmarked, is from readiness again.
        c.mark_ready(200);
        c.record(true, Some((210, 220)), false);
        assert_eq!(c.response_from, ResponseFrom::Readiness);
    }

    // GitHub #7588.
    #[test]
    fn the_row_is_labelled_by_its_weakest_measurement() {
        let mut c = CallbackCounters::default();
        // An exact release with the larger response, then a readiness job:
        // the row is readiness, whatever the maximum's own source.
        c.mark_released(0);
        c.record(true, Some((50, 100)), false);
        assert_eq!(
            c.resp_from_weakest,
            ResponseFrom::Release,
            "all exact so far"
        );
        c.mark_ready(200);
        c.record(true, Some((210, 220)), false);
        assert_eq!(
            (c.resp_max_us, c.resp_from_weakest),
            (100, ResponseFrom::Readiness)
        );
        // An exact job after does not strengthen it; a start-measured one weakens it.
        c.mark_released(300);
        c.record(true, Some((300, 310)), false);
        assert_eq!(c.resp_from_weakest, ResponseFrom::Readiness);
        c.record(true, Some((400, 405)), false);
        assert_eq!(c.resp_from_weakest, ResponseFrom::Start);
        assert_eq!(c.response_from, ResponseFrom::Start, "the last job's");
    }

    /// RFC-0151 D10: "a few words of static memory per callback". One per
    /// callback slot in the executor's backing, so it scales with the slot
    /// count; pinned here so a field added later is a decision.
    #[test]
    fn a_slot_costs_at_most_64_bytes() {
        assert!(core::mem::size_of::<CallbackCounters>() <= 64);
    }

    #[test]
    fn a_stamp_after_the_start_never_lengthens_the_response() {
        let mut c = CallbackCounters::default();
        c.mark_ready(500); // stamped by a merge after this dispatch began
        c.record(true, Some((400, 450)), false);
        assert_eq!(c.resp_max_us, 50, "never more than end - start here");
    }
}
