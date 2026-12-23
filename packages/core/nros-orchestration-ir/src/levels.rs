//! Preemption levels, derived from the
//! contract.
//!
//! A LEVEL is a contiguous band of ranks that one worker dispatches without
//! preempting itself; levels preempt each other through the kernel. Until the
//! scheduler/worker split (P6) and the level runners (P9) land, a derived
//! level is realised as one derived sched task: one thread at the band's most
//! urgent priority, whose members dispatch in rank order inside it (P2).
//!
//! # The rules
//!
//! 1. **Default:** one level per distinct rank. Equal ranks share a level.
//! 2. **Merge with execution times.** When every callback of the free nodes
//!    is analysable and carries C (the callback record's `exec_us`, or a
//!    server's budget), a dynamic program over the band boundaries finds the
//!    fewest contiguous bands in which every callback still meets its
//!    deadline under the preemption-threshold response time
//!    ([`response_time`](crate::levels::response_time)). Ties go to the largest minimum normalised slack
//!    `(D - R) / D`.
//! 3. **Merge without execution times,** only to meet the cap: merge the
//!    least urgent adjacent pair, skipping a pair whose more urgent band
//!    holds a deadline or a supervised route. Only when every remaining pair
//!    touches such a band is one merged anyway, with a degradation naming the
//!    blocking it adds.
//! 4. **The cap** is a count, `max_levels`: the image's
//!    `CONFIG_NROS_EXECUTOR_MAX_LEVELS` when its `.config` is in hand
//!    ([`crate::priority_plan::PriorityPlan::max_levels`]), else the
//!    platform's default ([`default_max_levels`](crate::levels::default_max_levels)).
//! 5. **Report:** one `level-cap` degradation per member that loses its
//!    rank, naming the cap, the rank it would have had and the band it
//!    shares.
//! 6. **Authored sched tasks are pins:** each is one band at its own priority, and
//!    the derivation bands only the nodes no sched task binds. A free band never
//!    spans a pin's priority.
//! 7. (The cost report is P9's.)
//! 8. **Equal kernel priorities merge** on a time-slicing kernel
//!    ([`time_slices_equal_priorities`](crate::levels::time_slices_equal_priorities)): two levels at one priority there
//!    buy no preemption, only memory, and slicing would cut a callback.
//!
//! An unanalysable callback is placed at the least urgent rank
//! of its level ([`Level::best_effort`](crate::levels::Level::best_effort)), so it never orders ahead of an
//! analysed member of its band.
//!
//! # Where the response-time analysis lives (deferred)
//!
//! Here, in `nros-orchestration-ir`, beside the derivation that consumes it.
//! The analysis needs what only this side has: the board's priority plan,
//! the authored sched tasks that pin bands, the callback records with their C, and the
//! cap. rlm's ranker orders the work and stays platform-free; moving the
//! analysis there would make rlm read board facts, or make this crate hand
//! its bands back across the pin boundary.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    callback_record::{CallbackKind, CallbackRecord, ReleaseKind},
    priority_plan::PriorityPlan,
    rtos_realizer::Degradation,
};

/// The platform's default level cap, when the image states
/// none. `plan` gives the pool width, which is ThreadX's default (its native
/// preemption threshold makes a level cheap).
pub fn default_max_levels(target_rtos: &str, plan: &PriorityPlan) -> u16 {
    match target_rtos {
        "zephyr" | "posix" | "native" | "nuttx" => 8,
        "threadx" => u16::try_from(plan.app.width()).unwrap_or(u16::MAX).max(1),
        "freertos" => 4,
        // phase-562 W10 -- one RTIC software-task priority per level, out of
        // the board's plan (`nros-macros`' `rtic_priority_plan`, which also
        // states the cap).
        "rtic" => u16::try_from(plan.app.width()).unwrap_or(u16::MAX).max(1),
        // No RTOS family: one thread, nothing to preempt with.
        _ => 1,
    }
}

/// Does this kernel time-slice threads of equal priority (level rule
/// 8)? FreeRTOS does by default (`configUSE_TIME_SLICING`). Linux and
/// NuttX levels run `SCHED_FIFO`, never `SCHED_RR`; Zephyr's sched tasks run with
/// `CONFIG_TIMESLICE_SIZE` 0; ThreadX's sched task threads take no time slice.
pub fn time_slices_equal_priorities(target_rtos: &str) -> bool {
    target_rtos == "freertos"
}

/// A ranked node the derivation may band.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelNode {
    /// The node FQN.
    pub node: String,
    /// The ids of the node's callback groups this band runs: a node whose
    /// groups are bound to different sched tasks is in several bands, each
    /// with its own groups.
    pub groups: Vec<String>,
    /// Its allocated kernel priority, in the board's direction.
    pub priority: i64,
    /// Why a capped merge must not add blocking to it: `"deadline"` (the
    /// contract states one) or `"supervised"` (a supervised route).
    pub protected: Option<&'static str>,
}

/// An authored sched task: a pinned band (level rule 6).
#[derive(Clone, Debug, PartialEq)]
pub struct PinnedBand {
    pub sched_task: String,
    /// The sched task's kernel priority: authored, or allocated from its most
    /// urgent member (rule 2).
    pub priority: i64,
    /// Its members, each at its own allocated priority (its rank).
    pub members: Vec<LevelNode>,
}

/// How the bands were chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelMethod {
    /// Rule 1: one level per distinct rank, nothing merged.
    PerRank,
    /// Rule 2: the fewest bands that keep every deadline.
    ResponseTime,
    /// Rule 3: merged from the least urgent end to meet the cap.
    Capped,
    /// Rule 2, then rule 3 because the fewest feasible bands exceed the cap.
    ResponseTimeCapped,
    /// Rule 2 on a searched order: under the chain-aware order a callback is
    /// not shown to meet its deadline,
    /// and Audsley's assignment found one that keeps every deadline
    /// (RFC-0150 S5.R12).
    ResponseTimeReordered,
}

impl LevelMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            LevelMethod::PerRank => "per-rank",
            LevelMethod::ResponseTime => "response-time",
            LevelMethod::Capped => "capped",
            LevelMethod::ResponseTimeCapped => "response-time-capped",
            LevelMethod::ResponseTimeReordered => "response-time-reordered",
        }
    }
}

/// One member of a level.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelMember {
    /// The node FQN.
    pub node: String,
    // #6668: which callbacks each group runs is not known on any build road
    // (a group declaration names no members), so a member carries its groups,
    // not its callbacks.
    /// The ids of the node's callback groups this level runs. A node whose
    /// groups are bound to different sched tasks is a member of several
    /// levels, each with its own groups; empty only where a caller builds a
    /// member by hand.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// Its normalised rank (0 = most urgent), the dispatch key inside the
    /// level.
    pub rank: u8,
    /// Its allocated kernel priority.
    pub priority: i64,
    /// The authored sched task that pins it, `None` for a derived member.
    pub sched_task: Option<String>,
}

/// One preemption level.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Level {
    /// 0 is the most urgent level.
    pub index: usize,
    /// The level's kernel priority: its most urgent member's, or the pin's.
    pub priority: i64,
    /// Every member's threshold: the most urgent rank of the band.
    pub threshold: u8,
    /// The members, most urgent first.
    pub members: Vec<LevelMember>,
    /// The authored sched tasks this level is (empty for a derived level).
    pub sched_tasks: Vec<String>,
    /// Unanalysable callbacks of its members, each dispatched at the band's
    /// least urgent rank: `(callback, rank)`.
    pub best_effort: Vec<(String, u8)>,
}

impl Level {
    /// The free (unpinned) members.
    pub fn derived_members(&self) -> impl Iterator<Item = &LevelMember> {
        self.members.iter().filter(|m| m.sched_task.is_none())
    }
}

/// The derived levels of one core.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelPlan {
    /// The core these levels run on: the derived placement of their
    /// members, `None` for the nodes it left unpinned.
    pub core: Option<u32>,
    /// The cap the levels were derived against.
    pub max_levels: u16,
    /// Where the cap came from: `"image"` (its `.config`) or `"platform"`.
    pub cap_source: &'static str,
    pub method: LevelMethod,
    pub levels: Vec<Level>,
    /// The `level-cap`, `level` and `feasibility` reports.
    #[serde(skip)]
    pub degradations: Vec<Degradation>,
}

/// What [`derive_levels`] reads.
#[derive(Clone, Debug)]
pub struct LevelInput<'a> {
    /// The core every node in `free` is placed on (`None`: unpinned). The
    /// caller partitions first, so one call never spans two cores' scheduling
    /// domains.
    pub core: Option<u32>,
    /// Work this call does not see can preempt on this core: unpinned
    /// nodes beside placed ones. Their interference is not in `callback_records`, so the
    /// analysed merge (rule 2) could not bound it and stays off, as it does
    /// for a pin.
    pub floating_interference: bool,
    /// The nodes no authored sched task binds.
    pub free: &'a [LevelNode],
    /// The authored sched tasks.
    pub pinned: &'a [PinnedBand],
    /// The callback record of every callback.
    pub callback_records: &'a [CallbackRecord],
    pub max_levels: u16,
    pub cap_source: &'static str,
    /// `true` when a smaller number is more urgent (Zephyr, ThreadX).
    pub low_number_is_high: bool,
    /// [`time_slices_equal_priorities`].
    pub time_slicing: bool,
    /// The priority of every node the contract ranked, groupless ones too,
    /// so a member's rank is the one codegen seeds ([`node_ranks`]).
    pub ranked_priorities: &'a [i64],
    // RFC-0150 S7.R2b.
    /// The kernel enforces a served callback's budget (a reservation
    /// scheduler); `false`: the executor's cooperative server does, which
    /// can run one callback over its budget.
    pub budget_native: bool,
}

/// Each ranked node's normalised rank: the distinct priorities in urgency
/// order, 0 the most urgent, equal priorities one rank. The
/// one normalisation the C/C++ packs and the Rust entry seed with
/// (`bind_node_rank`), and the levels' ranks.
pub fn node_ranks(
    realized: &[crate::rtos_realizer::RealizedNode],
    smaller_is_urgent: bool,
) -> Vec<(String, u8)> {
    let mut distinct: Vec<i64> = realized.iter().map(|n| n.priority).collect();
    distinct.sort_unstable();
    distinct.dedup();
    if !smaller_is_urgent {
        distinct.reverse();
    }
    realized
        .iter()
        .map(|n| {
            let rank = distinct.iter().position(|p| *p == n.priority).unwrap_or(0);
            (n.name.clone(), u8::try_from(rank).unwrap_or(u8::MAX))
        })
        .collect()
}

/// One analysable callback, for [`response_time`].
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub callback: String,
    /// Its band position: the index of its rank among the analysed ranks,
    /// 0 the most urgent.
    pub rank: usize,
    /// C, T and D in microseconds. A served callback's are its budget Q, its
    /// period P and its D.
    pub c: u64,
    pub t: u64,
    pub d: u64,
    /// What it adds once per busy period beyond `c` per `t`: the one job of
    /// C an executor-served callback can run over its budget (S7.R2b, in any
    /// k periods at most k·Q + C), 0 for every other callback.
    pub carry_in: u64,
    /// One job's C once started: what it blocks a more urgent member of its
    /// band for. A served callback's is its C, not its budget Q, because a
    /// started callback runs to completion.
    pub run: u64,
    // GitHub #7428.
    /// None of its releases can join its level's running pass (a timer, a
    /// guard condition, a slot the executor's budget gates), so in a band it
    /// shares it waits for the rest of that pass, whatever its rank.
    pub waits: bool,
    // GitHub #7449.
    /// One dispatch runs it for every message that waits, so in a band it
    /// shares two of them may never wait together.
    pub bursts: bool,
}

/// The job's C, T and D, or `None` when the record cannot be analysed.
/// `budget_native`: [`LevelInput::budget_native`].
fn job_of(t: &CallbackRecord, rank: usize, budget_native: bool) -> Option<Job> {
    let (c, period, carry_in, run) = match t.release {
        ReleaseKind::Periodic | ReleaseKind::Sporadic => {
            let c = t.exec_us?;
            (c, t.period_us?, 0, c)
        }
        // A served callback is the periodic task (Q, P) to the analysis, plus
        // the one job of C the executor's server can carry over its budget
        // (S7.R2b). It needs a C either way: one job of it blocks a more
        // urgent member of its band.
        ReleaseKind::Served => {
            let c = t.exec_us?;
            let carry_in = if budget_native { 0 } else { c };
            (t.budget_us?, t.budget_period_us?, carry_in, c)
        }
        // A one-shot callback is out of the steady-state analysis (RFC-0150
        // S1.R9).
        ReleaseKind::OneShot | ReleaseKind::Unanalysable => return None,
    };
    if period == 0 {
        return None;
    }
    Some(Job {
        callback: t.callback.clone(),
        rank,
        c,
        t: period,
        d: t.deadline_us?,
        carry_in,
        run,
        waits: t.release == ReleaseKind::Periodic
            || matches!(t.kind, CallbackKind::Timer | CallbackKind::External)
            || (t.release == ReleaseKind::Served && !budget_native),
        bursts: t.kind == CallbackKind::Subscription,
    })
}

/// The callbacks `jobs[i]` cannot preempt once they have started, when its
/// band covers the ranks `top..=bottom`: every other member of the band
/// (they share one worker, and a started callback runs to completion). A
/// mutually exclusive group lies in one level on one core, so its members are
/// in the band too, and this is the whole relation, for both causes.
pub fn np_set(jobs: &[Job], i: usize, top: usize, bottom: usize) -> impl Iterator<Item = &Job> {
    np_indices(jobs, i, top, bottom).map(|k| &jobs[k])
}

fn np_indices(
    jobs: &[Job],
    i: usize,
    top: usize,
    bottom: usize,
) -> impl Iterator<Item = usize> + '_ {
    jobs.iter()
        .enumerate()
        .filter(move |(k, j)| *k != i && (top..=bottom).contains(&j.rank))
        .map(|(k, _)| k)
}

/// The blocking `jobs[i]` suffers in its band `top..=bottom`: the largest C
/// of a less urgent callback it cannot preempt ([`np_set`]), 0 when there is
/// none. One release of one such callback at most, under one worker per
/// level and the executor lock held per callback.
pub fn blocking(jobs: &[Job], i: usize, top: usize, bottom: usize) -> u64 {
    let me = jobs[i].rank;
    np_set(jobs, i, top, bottom)
        .filter(|j| j.rank > me)
        .map(|j| j.run)
        .max()
        .unwrap_or(0)
}

/// Most busy-period jobs examined before the analysis gives up (and calls
/// the band infeasible: it could not prove the deadline).
const MAX_JOBS: u64 = 100_000;

/// The worst-case response time of `jobs[i]` when its band covers the ranks
/// `top..=bottom`, under fixed-priority preemption-threshold scheduling
/// (Wang and Saksena 1999, with every job of the level-i busy period
/// examined). `None` when it cannot be bounded within the
/// job's deadline (the band misses it).
///
/// - Blocking `B` is [`blocking`]: the largest C of a less urgent member of
///   the band (a started callback runs to completion).
/// - Before the job starts, every other job of equal or more urgent rank
///   interferes (equal ranks are FIFO, so one released first goes first).
/// - Once it runs, only bands more urgent than its own preempt it.
/// - A job that can wait for the rest of a pass of its band is counted by
///   passes instead, as the response-time analysis counts it
///   (`rta::band_response`): else a band is merged here that the analysis
///   then refuses.
/// - No bound in a shared band where two messages of one subscription can
///   wait together: one dispatch would run both.
pub fn response_time(jobs: &[Job], i: usize, top: usize, bottom: usize) -> Option<u64> {
    let mates: Vec<usize> = np_indices(jobs, i, top, bottom).collect();
    if mates.is_empty() {
        return ranked_response(jobs, i, top, bottom);
    }
    let band: Vec<usize> = mates.iter().copied().chain([i]).collect();
    let round = |known: &BTreeMap<usize, u64>| -> BTreeMap<usize, u64> {
        band.iter()
            .filter_map(|&k| Some((k, response_given(jobs, k, top, bottom, known)?)))
            .collect()
    };
    let known = round(&round(&BTreeMap::new()));
    // GitHub #7449 -- as `rta::bursts_leave_no_bound`: strictly below its period.
    if band
        .iter()
        .any(|k| jobs[*k].bursts && known.get(k).is_none_or(|r| *r >= jobs[*k].t))
    {
        return None;
    }
    response_given(jobs, i, top, bottom, &known).filter(|r| *r <= jobs[i].d)
}

/// [`response_time`] with the bounds `known` of the band's other jobs, not
/// held to the deadline when the job waits.
fn response_given(
    jobs: &[Job],
    i: usize,
    top: usize,
    bottom: usize,
    known: &BTreeMap<usize, u64>,
) -> Option<u64> {
    let me = &jobs[i];
    let members = np_indices(jobs, i, top, bottom)
        .map(|k| {
            let j = &jobs[k];
            crate::rta::Member {
                c: j.run,
                ahead: j.rank <= me.rank,
                // A served one's jobs do not follow its period.
                period_us: (j.carry_in == 0 && j.run == j.c).then_some(j.t),
                response_us: known.get(&k).copied(),
                releases: crate::rta::Arrival {
                    period_us: j.t,
                    jitter_us: 0,
                },
            }
        })
        .collect();
    let above: Vec<(u64, u64, u64)> = jobs
        .iter()
        .filter(|j| j.rank < top)
        .map(|j| (j.c, j.t, j.carry_in))
        .collect();
    match crate::rta::band_response((me.c, me.t), me.waits, members, &above) {
        Some(r) => r,
        None => ranked_response(jobs, i, top, bottom),
    }
}

/// [`response_time`] of a job that never waits for the rest of a pass.
fn ranked_response(jobs: &[Job], i: usize, top: usize, bottom: usize) -> Option<u64> {
    let me = &jobs[i];
    let blocking = blocking(jobs, i, top, bottom);
    let hp: Vec<&Job> = jobs
        .iter()
        .enumerate()
        .filter(|(k, j)| *k != i && j.rank <= me.rank)
        .map(|(_, j)| j)
        .collect();
    let preempt: Vec<&Job> = jobs.iter().filter(|j| j.rank < top).collect();

    // The level-i busy period.
    let util: f64 =
        hp.iter().map(|j| j.c as f64 / j.t as f64).sum::<f64>() + me.c as f64 / me.t as f64;
    if util > 1.0 {
        return None;
    }
    // An executor-served interferer's carried-in job enters once per busy
    // period (S7.R2b); its own carry-in is not interference on itself.
    let carried: u64 = hp.iter().map(|j| j.carry_in).sum();
    let mut l = blocking + me.c + hp.iter().map(|j| j.c).sum::<u64>() + carried;
    loop {
        let next = blocking
            + me.c * l.div_ceil(me.t)
            + hp.iter().map(|j| j.c * l.div_ceil(j.t)).sum::<u64>()
            + carried;
        if next == l {
            break;
        }
        if next > me.t.saturating_mul(MAX_JOBS) {
            return None;
        }
        l = next;
    }
    let jobs_in_busy = l.div_ceil(me.t).max(1);

    let mut worst = 0u64;
    for q in 0..jobs_in_busy {
        // Start time.
        let mut s = blocking + q * me.c + hp.iter().map(|j| j.c).sum::<u64>() + carried;
        loop {
            let next =
                blocking + q * me.c + hp.iter().map(|j| (s / j.t + 1) * j.c).sum::<u64>() + carried;
            if next == s {
                break;
            }
            if next + me.c > q * me.t + me.d {
                return None;
            }
            s = next;
        }
        // Finish time.
        let mut f = s + me.c;
        loop {
            let next = s
                + me.c
                + preempt
                    .iter()
                    .map(|j| (f.div_ceil(j.t).saturating_sub(s / j.t + 1)) * j.c)
                    .sum::<u64>();
            if next == f {
                break;
            }
            if next > q * me.t + me.d {
                return None;
            }
            f = next;
        }
        let r = f - q * me.t;
        if r > me.d {
            return None;
        }
        worst = worst.max(r);
    }
    Some(worst)
}

/// The least normalised slack `(D - R) / D` of the band `top..=bottom`'s
/// jobs, or `None` when one of them is not shown to meet its deadline.
fn band_slack(jobs: &[Job], top: usize, bottom: usize) -> Option<f64> {
    let mut least = f64::INFINITY;
    for (i, j) in jobs.iter().enumerate() {
        if j.rank < top || j.rank > bottom {
            continue;
        }
        let r = response_time(jobs, i, top, bottom)?;
        let slack = (j.d - r) as f64 / j.d.max(1) as f64;
        least = least.min(slack);
    }
    Some(least)
}

/// Rule 2: the fewest contiguous bands over `n` ranks in which every job
/// meets its deadline, ties to the largest least slack. Each band is
/// `(top, bottom)`. `None` when no banding keeps every deadline.
///
/// A job's response time depends only on its own band (blocking comes from
/// below it in the band, preemption from the bands above), so a band's
/// feasibility is independent of the others and the program is O(n^2) band
/// analyses.
pub fn fewest_feasible_bands(jobs: &[Job], n: usize) -> Option<Vec<(usize, usize)>> {
    fewest_feasible_bands_where(jobs, n, &|_, _| true)
}

/// [`fewest_feasible_bands`] over the bands `allowed(top, bottom)` admits.
fn fewest_feasible_bands_where(
    jobs: &[Job],
    n: usize,
    allowed: &dyn Fn(usize, usize) -> bool,
) -> Option<Vec<(usize, usize)>> {
    // best[e]: the best banding of ranks 0..e, as (bands, least slack, prev).
    let mut best: Vec<Option<(usize, f64, usize)>> = vec![None; n + 1];
    best[0] = Some((0, f64::INFINITY, 0));
    for e in 1..=n {
        for s in 0..e {
            let Some((count, slack, _)) = best[s] else {
                continue;
            };
            if !allowed(s, e - 1) {
                continue;
            }
            let Some(band) = band_slack(jobs, s, e - 1) else {
                continue;
            };
            let cand = (count + 1, slack.min(band), s);
            let better = match best[e] {
                None => true,
                Some((c, sl, _)) => cand.0 < c || (cand.0 == c && cand.1 > sl),
            };
            if better {
                best[e] = Some(cand);
            }
        }
    }
    best[n]?;
    let mut bands = Vec::new();
    let mut e = n;
    while e > 0 {
        let (_, _, s) = best[e]?;
        bands.push((s, e - 1));
        e = s;
    }
    bands.reverse();
    Some(bands)
}

// RFC-0150 S5.R12.
/// An order of the `n` rank groups, a level each, in which
/// every job keeps its deadline, found by Audsley's assignment, or `None`
/// when no order does. `order[k]` is the rank group at the k-th most urgent
/// position.
///
/// It fills positions from the least urgent. At each it takes, among the
/// unplaced groups whose every member meets its deadline with all the other
/// unplaced groups above it, the one with the least urgent chain-aware rank,
/// so an order that already keeps every deadline comes back unchanged. With
/// a level per group, a job's response time depends only on the SET of
/// groups above it: interference is a sum over that set, a level of one
/// group has no less urgent member to block it, and the groups below never
/// preempt it. That is what makes the greedy choice optimal: a group that
/// fits the lowest free position can take it without costing the others a
/// feasible order (Audsley 2001).
pub fn audsley_order(jobs: &[Job], n: usize) -> Option<Vec<usize>> {
    let mut unplaced: Vec<usize> = (0..n).collect();
    let mut from_bottom = Vec::with_capacity(n);
    while !unplaced.is_empty() {
        let pick = unplaced
            .iter()
            .rev()
            .copied()
            .find(|&g| fits_below(jobs, &unplaced, g))?;
        unplaced.retain(|&u| u != pick);
        from_bottom.push(pick);
    }
    from_bottom.reverse();
    Some(from_bottom)
}

/// Whether every member of group `g` keeps its deadline in a level of its
/// own, below every other group of `unplaced` (and above the rest, which do
/// not reach it).
fn fits_below(jobs: &[Job], unplaced: &[usize], g: usize) -> bool {
    let above: Vec<usize> = unplaced.iter().copied().filter(|&u| u != g).collect();
    let position = above.len();
    let sub: Vec<Job> = jobs
        .iter()
        .filter_map(|j| {
            let rank = if j.rank == g {
                position
            } else {
                above.iter().position(|&u| u == j.rank)?
            };
            Some(Job { rank, ..j.clone() })
        })
        .collect();
    sub.iter()
        .enumerate()
        .filter(|(_, j)| j.rank == position)
        .all(|(i, _)| response_time(&sub, i, position, position).is_some())
}

/// `jobs` with each group at its position in `order` ([`audsley_order`]).
fn reranked(jobs: &[Job], order: &[usize]) -> Vec<Job> {
    jobs.iter()
        .map(|j| Job {
            rank: order.iter().position(|&g| g == j.rank).unwrap_or(j.rank),
            ..j.clone()
        })
        .collect()
}

/// A free band during the derivation: a run of free ranks inside one
/// segment (free ranks between two pins).
#[derive(Clone, Debug)]
struct FreeBand {
    segment: usize,
    /// Indices into the free ranks, `top..=bottom`.
    top: usize,
    bottom: usize,
}

/// Derive one core's levels.
pub fn derive_levels(input: &LevelInput<'_>) -> LevelPlan {
    let urgent_first = |a: &i64, b: &i64| {
        if input.low_number_is_high {
            a.cmp(b)
        } else {
            b.cmp(a)
        }
    };
    // The normalised rank of every priority a ranked node holds.
    let mut distinct: Vec<i64> = input
        .free
        .iter()
        .chain(input.pinned.iter().flat_map(|p| p.members.iter()))
        .map(|n| n.priority)
        .chain(input.ranked_priorities.iter().copied())
        .collect();
    distinct.sort_by(urgent_first);
    distinct.dedup();
    let rank_of = |p: i64| -> u8 {
        let r = distinct.iter().position(|d| *d == p).unwrap_or(0);
        u8::try_from(r).unwrap_or(u8::MAX)
    };

    // The free ranks, most urgent first, each with its nodes.
    let mut free_prios: Vec<i64> = input.free.iter().map(|n| n.priority).collect();
    free_prios.sort_by(urgent_first);
    free_prios.dedup();
    let nodes_at =
        |p: i64| -> Vec<&LevelNode> { input.free.iter().filter(|n| n.priority == p).collect() };
    // Segments: a pin's priority strictly between two free ranks splits
    // them, so no free band spans a pinned band (contiguity).
    let mut segment_of: Vec<usize> = Vec::with_capacity(free_prios.len());
    let mut seg = 0usize;
    for (k, p) in free_prios.iter().enumerate() {
        if k > 0 {
            let prev = free_prios[k - 1];
            let splits = input.pinned.iter().any(|pin| {
                urgent_first(&prev, &pin.priority).is_lt() && urgent_first(&pin.priority, p).is_lt()
            });
            if splits {
                seg += 1;
            }
        }
        segment_of.push(seg);
    }
    let segments = if free_prios.is_empty() { 0 } else { seg + 1 };

    let mut degradations: Vec<Degradation> = Vec::new();
    let cap = usize::from(input.max_levels.max(1));
    let free_budget = cap.saturating_sub(input.pinned.len()).max(segments);
    if input.pinned.len() + segments > cap {
        degradations.push(Degradation {
            node: format!("max_levels = {}", input.max_levels),
            dim: "level-cap",
            // RFC-0108 D4 rule 6.
            reason: format!(
                "the cap of {} level(s) cannot be met: {} authored sched task(s) are pins \
                 and the derived nodes between them need {} \
                 level(s) at least, so this core runs {} levels",
                input.max_levels,
                input.pinned.len(),
                segments,
                input.pinned.len() + segments
            ),
        });
    }

    // Rule 1: one band per free rank.
    let per_rank: Vec<FreeBand> = (0..free_prios.len())
        .map(|k| FreeBand {
            segment: segment_of[k],
            top: k,
            bottom: k,
        })
        .collect();

    // Rule 2: the analysed merge, when every free callback has C.
    let free_nodes: BTreeSet<&str> = input.free.iter().map(|n| n.node.as_str()).collect();
    let free_records: Vec<&CallbackRecord> = input
        .callback_records
        .iter()
        .filter(|t| free_nodes.contains(t.node.as_str()))
        .collect();
    let rank_index = |node: &str| -> Option<usize> {
        let p = input.free.iter().find(|n| n.node == node)?.priority;
        free_prios.iter().position(|q| *q == p)
    };
    // A served callback needs its C, not only its budget: one job of C
    // blocks a more urgent member of its band, and under the executor's
    // server one job of C is carried over the budget (S7.R2b). Without it
    // the analysed merge cannot bound its band, and says so.
    for t in free_records
        .iter()
        .filter(|t| t.release == ReleaseKind::Served && t.exec_us.is_none())
    {
        degradations.push(Degradation {
            node: t.callback.clone(),
            dim: "feasibility",
            reason: if input.budget_native {
                "a served callback that states no C: once started it runs its whole C, \
                 which can block a more urgent member of its level, so the levels are not \
                 merged by analysis"
                    .to_string()
            } else {
                "a callback served by the executor's budget that states no C: the server \
                 can run one job of C over its budget, so its interference has no bound and \
                 the levels are not merged by analysis"
                    .to_string()
            },
        });
    }
    let jobs: Option<Vec<Job>> =
        if input.pinned.is_empty() && !input.floating_interference && !free_records.is_empty() {
            free_records
                .iter()
                .map(|t| job_of(t, rank_index(&t.node)?, input.budget_native))
                .collect()
        } else {
            None
        };
    let mut method = LevelMethod::PerRank;
    let mut bands = per_rank.clone();
    // The rank group at each position, most urgent first: the chain-aware
    // order unless S5.R12's search moved it.
    let mut order: Vec<usize> = (0..free_prios.len()).collect();
    let mut analysed = false;
    if let Some(jobs) = jobs.as_ref() {
        match fewest_feasible_bands(jobs, free_prios.len()) {
            Some(found) => {
                analysed = true;
                if found.len() < per_rank.len() {
                    method = LevelMethod::ResponseTime;
                }
                bands = found
                    .into_iter()
                    .map(|(top, bottom)| FreeBand {
                        segment: 0,
                        top,
                        bottom,
                    })
                    .collect();
            }
            None => match audsley_order(jobs, free_prios.len()) {
                Some(found) => {
                    // A band on the new order shares one worker, and the
                    // executor orders its members by their contract rank:
                    // merge only groups whose contract order agrees with
                    // the new one, so the analysed order is the run order.
                    let agrees = |top: usize, bottom: usize| {
                        found[top..=bottom].windows(2).all(|w| w[0] < w[1])
                    };
                    let moved = reranked(jobs, &found);
                    // A level per group keeps every deadline, so a banding
                    // exists.
                    if let Some(b) = fewest_feasible_bands_where(&moved, found.len(), &agrees) {
                        analysed = true;
                        method = LevelMethod::ResponseTimeReordered;
                        bands = b
                            .into_iter()
                            .map(|(top, bottom)| FreeBand {
                                segment: 0,
                                top,
                                bottom,
                            })
                            .collect();
                        for (to, &from) in found.iter().enumerate() {
                            if to == from {
                                continue;
                            }
                            for n in nodes_at(free_prios[from]) {
                                degradations.push(Degradation {
                                    node: n.node.clone(),
                                    dim: "level-order",
                                    reason: format!(
                                        "under the chain-aware order a callback on this core is not shown to meet its \
                                         core, and an order that keeps every deadline moves \
                                         this node from rank {from} to level position {to}; \
                                         the chains it is on are not checked against the new \
                                         order"
                                    ),
                                });
                            }
                        }
                        order = found;
                    }
                }
                None => {
                    for (i, j) in jobs.iter().enumerate() {
                        if response_time(jobs, i, j.rank, j.rank).is_none() {
                            degradations.push(Degradation {
                                node: j.callback.clone(),
                                dim: "feasibility",
                                // RFC-0108 D4 rule 2.
                                reason: format!(
                                    "no order or banding of this core's ranks keeps every \
                                 deadline: with a level per rank this \
                                 callback (C={}us, T={}us) is still not shown to meet \
                                 D={}us, so the levels stay one per rank",
                                    j.c, j.t, j.d
                                ),
                            });
                        }
                    }
                }
            },
        }
    }

    // Rule 3: merge from the least urgent end until the cap fits.
    let protected_of = |b: &FreeBand| -> Option<(&'static str, &str)> {
        order[b.top..=b.bottom].iter().find_map(|&g| {
            nodes_at(free_prios[g])
                .into_iter()
                .find_map(|n| n.protected.map(|why| (why, n.node.as_str())))
        })
    };
    while bands.len() > free_budget {
        let pairs: Vec<usize> = (0..bands.len().saturating_sub(1))
            .rev()
            .filter(|&i| bands[i].segment == bands[i + 1].segment)
            .collect();
        let Some(&first) = pairs.first() else {
            break;
        };
        let pick = pairs
            .iter()
            .copied()
            .find(|&i| protected_of(&bands[i]).is_none());
        let i = match pick {
            Some(i) => i,
            None => {
                // Every remaining pair touches a protected band: merge the
                // least urgent anyway, and name the blocking it adds.
                let (why, holder) = protected_of(&bands[first]).unwrap_or(("deadline", "?"));
                let added: Vec<String> = order[bands[first + 1].top..=bands[first + 1].bottom]
                    .iter()
                    .flat_map(|&g| nodes_at(free_prios[g]))
                    .map(|n| format!("`{}`", n.node))
                    .collect();
                degradations.push(Degradation {
                    node: holder.to_string(),
                    dim: "level-cap",
                    // RFC-0108 D4 rule 3.
                    reason: format!(
                        "max_levels = {} forces a merge into the band holding this node's \
                         {why}: every remaining pair touches a deadline or a supervised \
                         route. A started callback of {} now blocks \
                         it for up to that callback's execution time.",
                        input.max_levels,
                        added.join(", ")
                    ),
                });
                first
            }
        };
        bands[i].bottom = bands[i + 1].bottom;
        bands.remove(i + 1);
        method = if analysed {
            LevelMethod::ResponseTimeCapped
        } else {
            LevelMethod::Capped
        };
    }

    // The levels: the free bands and the pins, most urgent first.
    let mut levels: Vec<Level> = Vec::new();
    for b in &bands {
        // A level's priority is the one at its position, so the levels stay
        // in urgency order whatever group fills it.
        let members: Vec<LevelMember> = order[b.top..=b.bottom]
            .iter()
            .flat_map(|&g| nodes_at(free_prios[g]))
            .map(|n| LevelMember {
                node: n.node.clone(),
                groups: n.groups.clone(),
                rank: rank_of(n.priority),
                priority: n.priority,
                sched_task: None,
            })
            .collect();
        levels.push(Level {
            index: 0,
            priority: free_prios[b.top],
            threshold: rank_of(free_prios[b.top]),
            members,
            sched_tasks: Vec::new(),
            best_effort: Vec::new(),
        });
    }
    for pin in input.pinned {
        let mut members: Vec<LevelMember> = pin
            .members
            .iter()
            .map(|n| LevelMember {
                node: n.node.clone(),
                groups: n.groups.clone(),
                rank: rank_of(n.priority),
                priority: n.priority,
                sched_task: Some(pin.sched_task.clone()),
            })
            .collect();
        members.sort_by_key(|m| m.rank);
        levels.push(Level {
            index: 0,
            priority: pin.priority,
            threshold: members.first().map_or(0, |m| m.rank),
            members,
            sched_tasks: vec![pin.sched_task.clone()],
            best_effort: Vec::new(),
        });
    }
    levels.sort_by(|a, b| {
        urgent_first(&a.priority, &b.priority).then(b.sched_tasks.len().cmp(&a.sched_tasks.len()))
    });

    // Rule 8: one level per kernel priority on a time-slicing kernel.
    if input.time_slicing {
        let mut merged: Vec<Level> = Vec::new();
        for l in levels {
            match merged.last_mut() {
                Some(prev) if prev.priority == l.priority => {
                    let names: Vec<String> =
                        l.members.iter().map(|m| format!("`{}`", m.node)).collect();
                    degradations.push(Degradation {
                        node: names.join(", "),
                        dim: "level",
                        // RFC-0108 D4 rule 8.
                        reason: format!(
                            "two levels would run at kernel priority {} on a kernel \
                             that time-slices equal priorities, which buys no \
                             preemption between them and would cut a callback mid-run: \
                             they are one level",
                            l.priority
                        ),
                    });
                    prev.members.extend(l.members);
                    prev.members.sort_by_key(|m| m.rank);
                    prev.threshold = prev.members.first().map_or(prev.threshold, |m| m.rank);
                    for t in l.sched_tasks {
                        if !prev.sched_tasks.contains(&t) {
                            prev.sched_tasks.push(t);
                        }
                    }
                }
                _ => merged.push(l),
            }
        }
        levels = merged;
    }

    // Rule 5: every free member that loses its rank. (A pinned member's
    // loss is the authored sched task's, reported by sched task derivation rule 2.)
    for (k, l) in levels.iter().enumerate() {
        let lead = l
            .members
            .first()
            .map(|m| m.node.clone())
            .unwrap_or_default();
        for m in l.derived_members() {
            if m.rank == l.threshold {
                continue;
            }
            let others: Vec<String> = l
                .members
                .iter()
                .filter(|o| o.node != m.node)
                .map(|o| format!("`{}`", o.node))
                .collect();
            let why = match method {
                LevelMethod::ResponseTime => format!(
                    "the response-time analysis merged its band with `{lead}`'s because \
                     every deadline still holds with fewer levels"
                ),
                _ => format!(
                    "the image caps this core at max_levels = {} ({}), so its band was \
                     merged",
                    input.max_levels, input.cap_source
                ),
            };
            degradations.push(Degradation {
                node: m.node.clone(),
                dim: "level-cap",
                // RFC-0108 D4 rule 5.
                reason: format!(
                    "{why}: it would have had rank {} at priority {} and its own level; it \
                     now shares level {} (threshold rank {}, priority {}) with {}, so a \
                     started callback of a less urgent member of the band blocks it and it \
                     no longer preempts them",
                    m.rank,
                    m.priority,
                    k,
                    l.threshold,
                    l.priority,
                    others.join(", ")
                ),
            });
        }
    }
    for (k, l) in levels.iter_mut().enumerate() {
        l.index = k;
    }

    // A necessary condition on every analysable callback of the final
    // levels: C + B <= D. Interference only adds, so a callback that fails
    // it misses its deadline under any priorities, pin or threshold. Here B
    // also counts an EQUAL-rank member (a sibling started just before the
    // release): the analysis charges it as interference, which this check
    // does not count, so leaving it out would lose a real delay. A member
    // whose C is unknown blocks nothing here, which biases the check toward
    // silence: it stops nothing, it reports.
    for l in &levels {
        let nodes: BTreeMap<&str, u8> = l
            .members
            .iter()
            .map(|m| (m.node.as_str(), m.rank))
            .collect();
        let jobs: Vec<Job> = input
            .callback_records
            .iter()
            .filter_map(|t| {
                job_of(
                    t,
                    usize::from(*nodes.get(t.node.as_str())?),
                    input.budget_native,
                )
            })
            .collect();
        let (Some(top), Some(bottom)) = (
            jobs.iter().map(|j| j.rank).min(),
            jobs.iter().map(|j| j.rank).max(),
        ) else {
            continue;
        };
        for (i, j) in jobs.iter().enumerate() {
            let b = np_set(&jobs, i, top, bottom)
                .filter(|o| o.rank >= j.rank)
                .map(|o| o.run)
                .max()
                .unwrap_or(0);
            if j.c.saturating_add(b) > j.d {
                degradations.push(Degradation {
                    node: j.callback.clone(),
                    dim: "feasibility",
                    reason: format!(
                        "execution + blocking exceeds the deadline before any \
                         interference is considered: C={}us + B={b}us > D={}us, B the \
                         longest callback of its level that is not more urgent. No \
                         priority, core pin or preemption threshold can recover this.",
                        j.c, j.d
                    ),
                });
            }
        }
    }

    // Unanalysable callbacks go to the least urgent rank of their level.
    for l in &mut levels {
        let floor = l.members.iter().map(|m| m.rank).max().unwrap_or(0);
        for t in input.callback_records {
            if t.release == ReleaseKind::Unanalysable && l.members.iter().any(|m| m.node == t.node)
            {
                l.best_effort.push((t.callback.clone(), floor));
            }
        }
    }

    LevelPlan {
        core: input.core,
        max_levels: input.max_levels,
        cap_source: input.cap_source,
        method,
        levels,
        degradations,
    }
}

/// `node -> level index`, for the record and the tests.
pub fn level_of(plan: &LevelPlan) -> BTreeMap<String, usize> {
    plan.levels
        .iter()
        .flat_map(|l| l.members.iter().map(move |m| (m.node.clone(), l.index)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callback_record::{CallbackKind, ReleaseSource};

    fn node(name: &str, priority: i64) -> LevelNode {
        LevelNode {
            node: name.to_string(),
            groups: Vec::new(),
            priority,
            protected: None,
        }
    }

    fn input<'a>(
        free: &'a [LevelNode],
        pinned: &'a [PinnedBand],
        callback_records: &'a [CallbackRecord],
        cap: u16,
    ) -> LevelInput<'a> {
        LevelInput {
            core: None,
            floating_interference: false,
            free,
            pinned,
            callback_records,
            max_levels: cap,
            cap_source: "image",
            low_number_is_high: true,
            time_slicing: false,
            ranked_priorities: &[],
            budget_native: false,
        }
    }

    fn members(plan: &LevelPlan) -> Vec<Vec<&str>> {
        plan.levels
            .iter()
            .map(|l| l.members.iter().map(|m| m.node.as_str()).collect())
            .collect()
    }

    fn timer(node: &str, c: Option<u64>, t: u64) -> CallbackRecord {
        CallbackRecord {
            exec_refused: None,
            suspension: None,
            callback: format!("{node}/tick"),
            node: node.to_string(),
            kind: CallbackKind::Timer,
            rule: crate::callback_record::Rule::S1R1,
            release_rule: None,
            release: ReleaseKind::Periodic,
            source: ReleaseSource::TimerRate,
            reason: None,
            period_us: Some(t),
            jitter_us: Some(0),
            deadline_us: Some(t),
            deadline_stated: false,
            miss: None,
            exec_us: c,
            exec_evidence: c.map(|_| crate::evidence::Evidence::Declared),
            budget_us: None,
            budget_period_us: None,
            inherited_from: Vec::new(),
            service_peers: Vec::new(),
            queue_depth: None,
            queue_shared_by: None,
        }
    }

    fn level_budget(plan: &LevelPlan) -> Vec<&str> {
        plan.degradations
            .iter()
            .filter(|d| d.dim == "level-cap")
            .map(|d| d.node.as_str())
            .collect()
    }

    /// Rule 1: equal ranks share a level, so two equal-rank nodes plus one
    /// other give 2 levels (rule 4 of sched task derivation gave 3 sched tasks).
    #[test]
    fn two_equal_rank_nodes_and_one_other_give_two_levels() {
        let free = [node("/a", 5), node("/b", 5), node("/c", 6)];
        let plan = derive_levels(&input(&free, &[], &[], 8));
        assert_eq!(members(&plan), vec![vec!["/a", "/b"], vec!["/c"]]);
        assert_eq!(plan.method, LevelMethod::PerRank);
        assert!(level_budget(&plan).is_empty(), "{:?}", plan.degradations);
        assert_eq!(plan.levels[0].threshold, 0);
        assert_eq!(plan.levels[1].threshold, 1);
    }

    /// Rule 3: cap 2 over 3 ranks merges the least urgent pair, and the
    /// member that loses its rank is reported by name.
    #[test]
    fn cap_two_over_three_ranks_merges_the_least_urgent_pair() {
        let free = [node("/h", 5), node("/e", 7), node("/c", 8)];
        let plan = derive_levels(&input(&free, &[], &[], 2));
        assert_eq!(members(&plan), vec![vec!["/h"], vec!["/e", "/c"]]);
        assert_eq!(plan.method, LevelMethod::Capped);
        assert_eq!(level_budget(&plan), vec!["/c"]);
        let line = &plan.degradations[0].reason;
        assert!(
            line.contains("max_levels = 2") && line.contains("rank 2"),
            "{line}"
        );
        assert!(line.contains("`/e`"), "names the band it shares: {line}");
    }

    /// Rule 3 skips a band that holds a deadline or a supervised route: the
    /// island's 2-level fallback keeps `mrm_handler` alone even when the
    /// least urgent pair is protected first.
    #[test]
    fn a_protected_band_is_skipped_by_the_capped_merge() {
        let mut free = [node("/h", 5), node("/e", 7), node("/c", 8)];
        free[1].protected = Some("deadline");
        let plan = derive_levels(&input(&free, &[], &[], 2));
        // (e, c) would add c's blocking to e's deadline, so the least urgent
        // pair whose more urgent band is unprotected is (h, e).
        assert_eq!(members(&plan), vec![vec!["/h", "/e"], vec!["/c"]]);
        assert_eq!(level_budget(&plan), vec!["/e"]);

        // The island: the handler is supervised, the operators are not.
        let mut island = [
            node("/mrm_handler", 5),
            node("/mrm_emergency_stop_operator", 7),
            node("/mrm_comfortable_stop_operator", 8),
        ];
        island[0].protected = Some("supervised");
        let plan = derive_levels(&input(&island, &[], &[], 2));
        assert_eq!(
            members(&plan),
            vec![
                vec!["/mrm_handler"],
                vec![
                    "/mrm_emergency_stop_operator",
                    "/mrm_comfortable_stop_operator"
                ]
            ]
        );
        let plan3 = derive_levels(&input(&island, &[], &[], 8));
        assert_eq!(plan3.levels.len(), 3, "one level per rank by default");
    }

    /// Only when every remaining pair touches a protected band is one merged,
    /// and that merge is reported with the blocking it adds.
    #[test]
    fn a_forced_merge_names_the_blocking_it_adds() {
        let mut free = [node("/h", 5), node("/e", 7)];
        free[0].protected = Some("supervised");
        let plan = derive_levels(&input(&free, &[], &[], 1));
        assert_eq!(plan.levels.len(), 1);
        let forced = plan
            .degradations
            .iter()
            .find(|d| d.node == "/h")
            .expect("the protected node is named");
        assert!(forced.reason.contains("`/e`"), "{}", forced.reason);
    }

    /// Cap 1 reports every member that loses its rank.
    #[test]
    fn cap_one_reports_every_member() {
        let free = [node("/a", 5), node("/b", 6), node("/c", 7), node("/d", 7)];
        let plan = derive_levels(&input(&free, &[], &[], 1));
        assert_eq!(plan.levels.len(), 1);
        assert_eq!(level_budget(&plan), vec!["/b", "/c", "/d"]);
    }

    /// The fixture where the naive merge misses a deadline: A (C 1, T 4),
    /// B (C 2, T 8), C (C 6, T 40), implicit deadlines. Merging the least
    /// urgent pair {B, C} lets C block B for 6 us, and B misses 8 us. The
    /// analysed merge finds {A, B} | {C}, which keeps every deadline, in as
    /// few levels.
    #[test]
    fn with_c_stated_the_merge_keeps_every_deadline_where_the_naive_merge_misses() {
        let free = [node("/a", 5), node("/b", 6), node("/c", 7)];
        let tasks = [
            timer("/a", Some(1), 4),
            timer("/b", Some(2), 8),
            timer("/c", Some(6), 40),
        ];
        let plan = derive_levels(&input(&free, &[], &tasks, 2));
        assert_eq!(members(&plan), vec![vec!["/a", "/b"], vec!["/c"]]);
        assert_eq!(plan.method, LevelMethod::ResponseTime);

        // The same jobs under the naive banding: B misses.
        let jobs: Vec<Job> = tasks
            .iter()
            .enumerate()
            .map(|(k, t)| job_of(t, k, false).unwrap())
            .collect();
        assert_eq!(response_time(&jobs, 1, 1, 2), None, "B misses behind C");
        assert_eq!(response_time(&jobs, 0, 0, 0), Some(1));
        // And every job of the chosen banding meets its deadline.
        assert_eq!(response_time(&jobs, 0, 0, 1), Some(3));
        assert_eq!(response_time(&jobs, 1, 0, 1), Some(3));
        assert_eq!(response_time(&jobs, 2, 2, 2), Some(14));
        // One band would let C block A past its 4 us.
        assert_eq!(response_time(&jobs, 0, 0, 2), None);

        // Without C the same image falls back to the capped merge.
        let blind = [
            timer("/a", None, 4),
            timer("/b", None, 8),
            timer("/c", None, 40),
        ];
        let plan = derive_levels(&input(&free, &[], &blind, 2));
        assert_eq!(members(&plan), vec![vec!["/a"], vec!["/b", "/c"]]);
        assert_eq!(plan.method, LevelMethod::Capped);
    }

    /// Issue 0259: work this call cannot see (unpinned nodes beside placed
    /// ones) may preempt on its core, so the analysed merge cannot bound the
    /// bands and the levels come from rules 1 and 3, exactly as for a pin.
    #[test]
    fn floating_interference_keeps_the_analysed_merge_off() {
        let free = [node("/a", 5), node("/b", 6), node("/c", 7)];
        let tasks = [
            timer("/a", Some(1), 100),
            timer("/b", Some(1), 200),
            timer("/c", Some(1), 400),
        ];
        let mut inp = input(&free, &[], &tasks, 8);
        assert_eq!(derive_levels(&inp).method, LevelMethod::ResponseTime);
        inp.core = Some(1);
        inp.floating_interference = true;
        let plan = derive_levels(&inp);
        assert_eq!(plan.method, LevelMethod::PerRank);
        assert_eq!(plan.levels.len(), 3);
        assert_eq!(plan.core, Some(1));
    }

    /// The analysed merge also merges below the cap: it finds the fewest
    /// levels, and an all-feasible single band is one level.
    #[test]
    fn the_analysed_merge_finds_the_fewest_levels() {
        let free = [node("/a", 5), node("/b", 6), node("/c", 7)];
        let tasks = [
            timer("/a", Some(1), 100),
            timer("/b", Some(1), 200),
            timer("/c", Some(1), 400),
        ];
        let plan = derive_levels(&input(&free, &[], &tasks, 8));
        assert_eq!(plan.levels.len(), 1);
        assert_eq!(plan.method, LevelMethod::ResponseTime);
        assert_eq!(level_budget(&plan), vec!["/b", "/c"]);
        assert!(
            plan.degradations[0]
                .reason
                .contains("response-time analysis"),
            "{}",
            plan.degradations[0].reason
        );
    }

    /// An authored sched task is a pin: its members form one band at its own
    /// priority, the free nodes are banded around it, and a free band never
    /// spans it.
    #[test]
    fn an_authored_sched_task_is_a_pin() {
        let free = [node("/a", 5), node("/c", 9)];
        let pinned = [PinnedBand {
            sched_task: "mid".to_string(),
            priority: 7,
            members: vec![node("/m1", 7), node("/m2", 8)],
        }];
        let plan = derive_levels(&input(&free, &pinned, &[], 2));
        // Cap 2 cannot be met: the pin splits the free nodes.
        assert_eq!(
            members(&plan),
            vec![vec!["/a"], vec!["/m1", "/m2"], vec!["/c"]]
        );
        assert_eq!(plan.levels[1].sched_tasks, vec!["mid".to_string()]);
        assert!(
            plan.degradations
                .iter()
                .any(|d| d.dim == "level-cap" && d.reason.contains("cannot be met")),
            "{:?}",
            plan.degradations
        );
        // No free member lost a rank; the pin's members are the sched task's report.
        assert!(
            level_budget(&plan)
                .iter()
                .all(|n| n.starts_with("max_levels"))
        );
    }

    /// Rule 8: on a time-slicing kernel two levels at one kernel priority are
    /// one level.
    #[test]
    fn two_levels_at_one_kernel_priority_merge_on_a_time_slicing_kernel() {
        let free = [node("/a", 3), node("/b", 2)];
        let pinned = [PinnedBand {
            sched_task: "ctl".to_string(),
            priority: 3,
            members: vec![node("/p", 3)],
        }];
        let mut inp = input(&free, &pinned, &[], 8);
        inp.low_number_is_high = false; // FreeRTOS: bigger is more urgent
        let fifo = derive_levels(&inp);
        assert_eq!(fifo.levels.len(), 3, "FIFO kernel: two threads at 3");
        inp.time_slicing = true;
        let sliced = derive_levels(&inp);
        assert_eq!(members(&sliced), vec![vec!["/p", "/a"], vec!["/b"]]);
        assert_eq!(sliced.levels[0].sched_tasks, vec!["ctl".to_string()]);
        assert!(sliced.degradations.iter().any(|d| d.dim == "level"));
    }

    /// An unanalysable callback goes to the least urgent rank of its level.
    #[test]
    fn an_unanalysable_callback_dispatches_at_its_levels_least_urgent_rank() {
        let free = [node("/a", 5), node("/b", 6)];
        let mut sub = timer("/a", None, 10);
        sub.callback = "/a/cmd".to_string();
        sub.kind = CallbackKind::Subscription;
        sub.release = ReleaseKind::Unanalysable;
        sub.source = ReleaseSource::None;
        sub.period_us = None;
        sub.deadline_us = None;
        let tasks = [sub];
        let plan = derive_levels(&input(&free, &[], &tasks, 1));
        assert_eq!(plan.levels[0].best_effort, vec![("/a/cmd".to_string(), 1)]);
    }

    /// The platform defaults of RFC-0108 D6.
    #[test]
    fn the_platform_defaults_follow_d6() {
        let z = PriorityPlan::for_target("zephyr");
        assert_eq!(default_max_levels("zephyr", &z), 8);
        assert_eq!(
            default_max_levels("freertos", &PriorityPlan::for_target("freertos")),
            4
        );
        let t = PriorityPlan::for_target("threadx");
        assert_eq!(default_max_levels("threadx", &t), t.app.width() as u16);
        assert!(time_slices_equal_priorities("freertos"));
        assert!(!time_slices_equal_priorities("zephyr"));
    }

    fn job(callback: &str, rank: usize, c: u64) -> Job {
        Job {
            callback: callback.to_string(),
            rank,
            c,
            t: 100_000,
            d: 100_000,
            carry_in: 0,
            run: c,
            waits: false,
            bursts: false,
        }
    }

    /// The NP set is the rest of the band; blocking is its largest less
    /// urgent C. Neither reaches outside the band, nor counts the callback
    /// itself or an equal or more urgent one.
    #[test]
    fn blocking_is_the_largest_less_urgent_c_of_the_band() {
        let jobs = [
            job("a", 0, 9),
            job("b", 1, 2),
            job("b2", 1, 7),
            job("c", 2, 5),
            job("d", 3, 40),
        ];
        let np: Vec<&str> = np_set(&jobs, 1, 0, 2)
            .map(|j| j.callback.as_str())
            .collect();
        assert_eq!(np, ["a", "b2", "c"]);
        assert_eq!(
            blocking(&jobs, 1, 0, 2),
            5,
            "c only: a is more urgent, b2 equal, d outside"
        );
        assert_eq!(blocking(&jobs, 0, 0, 2), 7);
        assert_eq!(blocking(&jobs, 3, 2, 2), 0, "out of its own band: no one");
        assert_eq!(blocking(&jobs, 4, 3, 3), 0, "alone in its band");
    }

    // GitHub #7449 -- a subscription that can respond later than its period in
    // a shared band is not merged with anything: one dispatch would run two of
    // its messages. Two of C 6 every 10: each waits for the other, 12.
    #[test]
    fn a_subscription_that_can_fall_a_message_behind_shares_no_band() {
        let mut jobs: Vec<Job> = (0..2).map(|i| job("j", i, 4)).collect();
        for j in &mut jobs {
            (j.t, j.d) = (10, 40);
        }
        assert_eq!(fewest_feasible_bands(&jobs, 2), Some(vec![(0, 1)]));
        jobs[1].bursts = true;
        assert_eq!(
            fewest_feasible_bands(&jobs, 2),
            Some(vec![(0, 1)]),
            "8 < 10"
        );
        // Its response equal to its period is a burst too.
        jobs[1].t = 8;
        assert_eq!(response_time(&jobs, 1, 0, 1), None, "8 = 8");
        jobs[1].t = 10;
        for j in &mut jobs {
            (j.c, j.run, j.t) = (6, 6, 20);
        }
        jobs[1].t = 11;
        jobs[0].bursts = true;
        assert_eq!(response_time(&jobs, 0, 0, 1), None, "12 > 11");
        assert_eq!(
            response_time(&jobs, 0, 0, 0),
            Some(6),
            "alone it is bounded"
        );
    }

    // GitHub #7428 -- an urgent timer (C 1, T 10, D 8) over three jobs of C 4.
    // Merged, it waits for all three: 13. A subscription in its place waits
    // for one, 5, and one level holds them all. So the timer gets a level of
    // its own, and the others share one.
    #[test]
    fn a_timer_is_not_merged_with_work_it_cannot_wait_for() {
        let mut jobs: Vec<Job> = (0..4).map(|i| job("j", i, 4)).collect();
        for j in &mut jobs {
            (j.t, j.d) = (100, 100);
        }
        (jobs[0].c, jobs[0].run, jobs[0].t, jobs[0].d) = (1, 1, 20, 8);
        assert_eq!(response_time(&jobs, 0, 0, 3), Some(5));
        assert_eq!(fewest_feasible_bands(&jobs, 4), Some(vec![(0, 3)]));
        jobs[0].waits = true;
        assert_eq!(response_time(&jobs, 0, 0, 3), None);
        jobs[0].d = 20;
        assert_eq!(response_time(&jobs, 0, 0, 3), Some(13));
        jobs[0].d = 8;
        assert_eq!(fewest_feasible_bands(&jobs, 4), Some(vec![(0, 0), (1, 3)]));
    }

    fn timed(node: &str, c: u64, d: u64) -> CallbackRecord {
        let mut r = timer(node, Some(c), 50_000);
        r.deadline_us = Some(d);
        r
    }

    fn feasibility(plan: &LevelPlan) -> Vec<(&str, &str)> {
        plan.degradations
            .iter()
            .filter(|d| d.dim == "feasibility")
            .map(|d| (d.node.as_str(), d.reason.as_str()))
            .collect()
    }

    /// #6152 -- whether every job keeps its deadline with a level per group
    /// in `order`.
    fn order_keeps_every_deadline(jobs: &[Job], order: &[usize]) -> bool {
        let moved = reranked(jobs, order);
        (0..moved.len()).all(|i| response_time(&moved, i, moved[i].rank, moved[i].rank).is_some())
    }

    /// Every order of `0..n`.
    fn permutations(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![vec![]];
        }
        let mut out = Vec::new();
        for p in permutations(n - 1) {
            for at in 0..=p.len() {
                let mut q = p.clone();
                q.insert(at, n - 1);
                out.push(q);
            }
        }
        out
    }

    /// A seeded job set of `groups` rank groups, one or two jobs each.
    fn generated(seed: u64, groups: usize) -> Vec<Job> {
        let mut x = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut next = |m: u64| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) % m
        };
        let mut jobs = Vec::new();
        for g in 0..groups {
            for k in 0..1 + next(2) {
                let t = [10_000, 20_000, 40_000][next(3) as usize];
                let c = 500 + next(4_000);
                let d = (c + next(t)).min(t);
                jobs.push(Job {
                    callback: format!("g{g}j{k}"),
                    rank: g,
                    c,
                    t,
                    d,
                    carry_in: 0,
                    run: c,
                    waits: false,
                    bursts: false,
                });
            }
        }
        jobs
    }

    /// #6152 -- an order that already keeps every deadline is returned
    /// unchanged: the search only moves what it must.
    #[test]
    fn a_feasible_chain_aware_order_is_kept() {
        let mut checked = 0;
        for seed in 0..400 {
            let groups = 1 + (seed as usize % 6);
            let jobs = generated(seed, groups);
            let identity: Vec<usize> = (0..groups).collect();
            if order_keeps_every_deadline(&jobs, &identity) {
                assert_eq!(audsley_order(&jobs, groups), Some(identity), "seed {seed}");
                checked += 1;
            }
        }
        assert!(
            checked > 50,
            "only {checked} feasible sets: the generator is too tight"
        );
    }

    /// #6152 -- optimality: for every generated set of up to 6 groups the
    /// search finds an order exactly when one of all the permutations keeps
    /// every deadline, and any order it returns does.
    #[test]
    fn the_order_search_finds_an_order_exactly_when_one_exists() {
        let (mut found, mut none, mut moved) = (0, 0, 0);
        for seed in 0..600 {
            let groups = 1 + (seed as usize % 6);
            let jobs = generated(seed, groups);
            let exists = permutations(groups)
                .iter()
                .any(|o| order_keeps_every_deadline(&jobs, o));
            match audsley_order(&jobs, groups) {
                Some(o) => {
                    assert!(exists, "seed {seed}: found {o:?} where none exists");
                    assert!(order_keeps_every_deadline(&jobs, &o), "seed {seed}: {o:?}");
                    found += 1;
                    if o.iter().enumerate().any(|(k, &g)| k != g) {
                        moved += 1;
                    }
                }
                None => {
                    assert!(!exists, "seed {seed}: missed an order");
                    none += 1;
                }
            }
        }
        // The generator reaches all three outcomes.
        assert!(found > 0 && none > 0 && moved > 0, "{found} {none} {moved}");
    }

    /// #6152 -- worked: `/a` (C 4 ms, D 10 ms) is ranked above `/b` (C 2 ms,
    /// D 3 ms), both every 10 ms. In that order `/b` waits for `/a`: R = 6
    /// ms, over its 3 ms. Swapped, `/b` R = 2 ms and `/a` R = 2 + 4 = 6 ms <= 10 ms. The
    /// levels come out swapped, each in a level of its own (their contract
    /// order disagrees with the new one, so they are not merged), and both
    /// moves are reported.
    #[test]
    fn a_missed_chain_aware_order_is_searched_and_the_moves_reported() {
        let mut a = timer("/a", Some(4_000), 10_000);
        a.deadline_us = Some(10_000);
        let mut b = timer("/b", Some(2_000), 10_000);
        b.deadline_us = Some(3_000);
        let free = [node("/a", 5), node("/b", 6)];
        let plan = derive_levels(&input(&free, &[], &[a, b], 8));
        assert_eq!(plan.method, LevelMethod::ResponseTimeReordered);
        assert_eq!(members(&plan), vec![vec!["/b"], vec!["/a"]]);
        let priorities: Vec<i64> = plan.levels.iter().map(|l| l.priority).collect();
        assert_eq!(priorities, vec![5, 6], "the levels keep the urgency order");
        assert!(feasibility(&plan).is_empty(), "{:?}", plan.degradations);
        let moves: Vec<(&str, &str)> = plan
            .degradations
            .iter()
            .filter(|d| d.dim == "level-order")
            .map(|d| (d.node.as_str(), d.reason.as_str()))
            .collect();
        assert_eq!(moves.len(), 2, "{moves:?}");
        let why = |n: &str| moves.iter().find(|m| m.0 == n).map(|m| m.1).unwrap_or("");
        assert!(
            why("/a").contains("rank 0 to level position 1"),
            "{moves:?}"
        );
        assert!(
            why("/b").contains("rank 1 to level position 0"),
            "{moves:?}"
        );
        assert!(why("/a").contains("not checked"), "{moves:?}");
    }

    /// #6155 -- a served callback: budget Q 2 ms per P 10 ms, C 5 ms.
    fn served(node: &str, exec: Option<u64>) -> CallbackRecord {
        let mut r = timer(node, exec, 10_000);
        r.release = ReleaseKind::Served;
        r.period_us = None;
        r.budget_us = Some(2_000);
        r.budget_period_us = Some(10_000);
        r
    }

    /// #6155 -- the executor's server can run one job of C over its budget
    /// (S7.R2b), so the work below it waits for that C once per busy period;
    /// a kernel server stops it at Q. By hand, `lo` (C 1 ms, T 20 ms) under
    /// `hi`: with a kernel server its busy period is 1 + 2 = 3 ms and R = 3
    /// ms; with the executor's, 3 + 5 = 8 ms, larger by exactly hi's C.
    #[test]
    fn an_executor_served_callback_carries_one_job_over_its_budget() {
        let lo = timer("/lo", Some(1_000), 20_000);
        let r = |native: bool| {
            let jobs = [
                job_of(&served("/hi", Some(5_000)), 0, native).unwrap(),
                job_of(&lo, 1, native).unwrap(),
            ];
            (jobs[0].carry_in, jobs[0].run, response_time(&jobs, 1, 1, 1))
        };
        assert_eq!(r(true), (0, 5_000, Some(3_000)));
        assert_eq!(r(false), (5_000, 5_000, Some(8_000)));
    }

    /// #6155 -- a started served callback runs its whole C, so in one band it
    /// blocks a more urgent member for C, not for its budget Q.
    #[test]
    fn a_served_callback_blocks_for_its_whole_c() {
        let jobs = [
            job_of(&timer("/a", Some(1_000), 20_000), 0, true).unwrap(),
            job_of(&served("/hi", Some(5_000)), 1, true).unwrap(),
        ];
        assert_eq!(blocking(&jobs, 0, 0, 1), 5_000);
    }

    /// #6155 -- a served callback with no C cannot be bounded, and the level
    /// derivation says so instead of analysing it as its budget.
    #[test]
    fn a_served_callback_with_no_c_is_not_analysed_and_says_so() {
        assert!(job_of(&served("/hi", None), 0, false).is_none());
        assert!(job_of(&served("/hi", None), 0, true).is_none());
        let free = [node("/hi", 5), node("/lo", 6)];
        let records = [served("/hi", None), timer("/lo", Some(1_000), 20_000)];
        let plan = derive_levels(&input(&free, &[], &records, 8));
        let why = feasibility(&plan);
        assert_eq!(why.len(), 1, "{why:?}");
        assert_eq!(why[0].0, "/hi/tick");
        assert!(
            why[0].1.contains("one job of C over its budget"),
            "{}",
            why[0].1
        );
    }

    /// A level's less urgent member turns a callback that fits on its own
    /// into one that cannot: 6 ms plus a 5 ms blocker exceeds 10 ms, under
    /// any priorities. Without the merge there is no blocker, and nothing is
    /// reported.
    #[test]
    fn a_less_urgent_member_of_the_level_can_make_a_callback_infeasible() {
        let free = [node("/hi", 5), node("/lo", 6)];
        // A pin keeps the analysed merge off, so the cap decides the bands.
        let records = [timed("/hi", 6_000, 10_000), timed("/lo", 5_000, 50_000)];
        let merged = derive_levels(&LevelInput {
            floating_interference: true,
            ..input(&free, &[], &records, 1)
        });
        let found = feasibility(&merged);
        assert_eq!(found.len(), 1, "{:?}", merged.degradations);
        assert_eq!(found[0].0, "/hi/tick");
        assert!(
            found[0].1.contains("C=6000us + B=5000us > D=10000us"),
            "{}",
            found[0].1
        );

        let apart = derive_levels(&LevelInput {
            floating_interference: true,
            ..input(&free, &[], &records, 8)
        });
        assert!(feasibility(&apart).is_empty(), "{:?}", apart.degradations);
    }

    /// A sibling on the same node has the same rank: the analysis charges it
    /// as interference, which the necessary check does not count, so the
    /// check counts it as the delay it is.
    #[test]
    fn an_equal_rank_sibling_counts_in_the_necessary_check() {
        let free = [node("/n", 5)];
        let mut sibling = timed("/n", 5_000, 50_000);
        sibling.callback = "/n/other".to_string();
        let records = [timed("/n", 6_000, 10_000), sibling];
        let plan = derive_levels(&LevelInput {
            floating_interference: true,
            ..input(&free, &[], &records, 8)
        });
        let found = feasibility(&plan);
        assert_eq!(found.len(), 1, "{:?}", plan.degradations);
        assert_eq!(found[0].0, "/n/tick");
        assert!(found[0].1.contains("B=5000us"), "{}", found[0].1);
    }

    /// A callback whose own C exceeds D is infeasible with nothing to block
    /// it; a callback with no deadline or no C gets no verdict.
    #[test]
    fn an_overrunning_callback_is_reported_with_no_blocker() {
        let free = [node("/n", 5)];
        let over = [timed("/n", 9_000, 4_000)];
        let plan = derive_levels(&LevelInput {
            floating_interference: true,
            ..input(&free, &[], &over, 8)
        });
        let found = feasibility(&plan);
        assert_eq!(found.len(), 1, "{:?}", plan.degradations);
        assert!(found[0].1.contains("B=0us"), "{}", found[0].1);

        let unknown = [timer("/n", None, 1_000)];
        let plan = derive_levels(&input(&free, &[], &unknown, 8));
        assert!(feasibility(&plan).is_empty(), "{:?}", plan.degradations);
    }
}
