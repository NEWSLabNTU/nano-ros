//! The proved check of a response-time bound: a port of rlm's
//! `RlmProofs.Check.answer` and `answerAll` (`proofs/RlmProofs/Check/Response.lean`),
//! and of `answerTail` and `answerAllTail` (`proofs/RlmProofs/Check/Tail.lean`),
//! which charge a pass's own tail to the jobs before it.
//!
//! An analysis (this crate's [`crate::rta`]) searches for each callback's
//! longest busy period and for when each of its jobs starts and ends. The
//! check does not repeat that search: it is handed those numbers ([`Found`])
//! and the facts the analysis states of the core ([`CoreFacts`]), and tests
//! the inequalities of rlm's `Rta.Solves` once. rlm's `answer_sound` theorem
//! is what a passed test means: every job of the callback is done within `R`
//! of the release the claim counts from, in every run that obeys the
//! executor's rules.
//!
//! Three answers ([`Answer`]):
//! - **bounded**: the numbers pass.
//! - **unanalysable**: a premise of the theorem is broken or not stated
//!   ([`Why`]). No numbers would help, so none are read. A premise nobody
//!   states counts as broken.
//! - **not shown**: the numbers fail the test. That is no proof that the
//!   callback is late.
//!
//! Numbers larger than needed pass, so an analysis may charge more than the
//! theorem's model does.
//!
//! The port is literal: each function is the Lean definition of the same
//! name, in the same order, with Lean's truncating natural subtraction. It
//! departs from Lean in one place only: Lean's naturals are unbounded and
//! these are `u128`, so a computation that would overflow answers
//! [`CheckError::TooLarge`] instead of an answer. That needs inputs past
//! about 2^60, and it is never a pass.
//!
//! The case format ([`Case`]) is rlm's `docs/rta-check-format.md`, versions 1
//! and 2, the ones `lake exe rta-check` reads, so the port can be compared with the
//! Lean checker case by case (`tests/data/rta_check/`).
//!
//! The port, and the Lean answers committed beside its cases, are of rlm
//! revision [`RLM_REVISION`]. When rlm's `Check/Response.lean` or
//! `Check/Tail.lean` moves, port the
//! change and remake the answers at the new revision (the README there says
//! how).
//!
//! [`CheckError::TooLarge`] is an error, never an [`Answer`]: a claim the port
//! cannot compute is refused with that reason, and never reads as
//! `not_shown`.

// The port follows rlm at v0.3.67 (cf5021a). `Check/Tail.lean` came in at
// 2e920e5 (rlm #123); `Check.answer` is unchanged since 2300e4f, which added
// `CoreFacts.slot`, and `lake exe rta-check` came in at a8eb06b (rlm #115).

/// The rlm revision this port follows, and that the committed Lean answers
/// (`tests/data/rta_check/lean-answers.jsonl`) were made at.
pub const RLM_REVISION: &str = "v0.3.67";

// Format 2 came with rlm #123.
/// The `rta-check` case format versions [`Case::parse`] reads. Version 2
/// adds `facts.tail_cost`. Any other version is refused, never read as one
/// of these.
pub const CASE_FORMATS: [u64; 2] = [1, 2];

use serde::Deserialize;
use serde_json::{Value, json};

/// One task of a core, `Rta.Task`. A lower `level` is more urgent; `rank`
/// orders the tasks of one level, lower first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Task {
    pub level: u64,
    pub rank: u64,
    /// The level its jobs hold once started.
    pub threshold: u64,
    /// The longest its jobs run, kernel overheads included.
    pub cost: u64,
    pub period: u64,
    pub jitter: u64,
}

/// What an analysis states of one task. `None` is not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskFacts {
    pub task: Task,
    /// Whether a budget holds the task back.
    pub budgeted: Option<bool>,
    /// Whether its jobs wait mid-run.
    pub suspends: Option<bool>,
    /// Whether one of its jobs can wait one more pass of its level.
    pub waits: Option<bool>,
    /// Whether one dispatch can run several of its jobs in a row.
    pub bursts: Option<bool>,
}

/// What an analysis states of one core, `Check.CoreFacts`.
///
/// `tasks` must hold **everything that runs on the core**, not only its
/// callbacks: the backend's tasks, interrupt handlers, the kernel's tick and
/// the session drain are tasks too. The check cannot see that one is missing,
/// and without it a `bounded` answer can be false.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreFacts {
    pub tasks: Vec<TaskFacts>,
    /// Whether tasks share a lock the levels do not account for.
    pub locks: Option<bool>,
    /// Whether a pass does work of its own after its callbacks.
    pub tail: Option<bool>,
    /// The queue each task is served from: tasks with one slot are the
    /// arrival streams of one callback. Unstated, any two tasks of a level may
    /// share one, and the level is refused. When stated, one entry per task.
    pub slot: Option<Vec<u64>>,
}

/// What the analysis found for one callback, `Check.Found`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Found {
    /// It covers every task that may block.
    pub blocking: u64,
    /// The longest busy period.
    pub length: u64,
    /// The start and the end of each job of the busy period. A missing one
    /// reads as 0, as in Lean.
    pub starts: Vec<u64>,
    pub ends: Vec<u64>,
}

/// The release a bound counts from, `Check.Origin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// The nominal release, which nano-ros reports from.
    Nominal,
    /// The actual release, up to the jitter later than the nominal one.
    Actual,
}

/// Why a callback has no answer, `Check.Why`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A budget holds a task of the core back, or nobody says none does.
    Budget,
    /// A task of the core waits mid-run, or nobody says none does.
    Suspension,
    /// Tasks share a lock the levels do not account for.
    Lock,
    /// A pass does work of its own after its callbacks.
    Tail,
    /// On its level, one dispatch of a callback can take several messages.
    Burst,
    /// On its level, tasks may share a queue, and which do is not stated.
    Queue,
    /// A period of 0, a threshold less urgent than its level, or tasks of one
    /// queue that differ in level or rank.
    Invalid,
}

impl Why {
    /// The Lean constructor's name, as `rta-check` prints it.
    #[must_use]
    pub fn lean_name(self) -> &'static str {
        match self {
            Self::Budget => "budget",
            Self::Suspension => "suspension",
            Self::Lock => "lock",
            Self::Tail => "tail",
            Self::Burst => "burst",
            Self::Queue => "queue",
            Self::Invalid => "invalid",
        }
    }
}

/// The check's answer, `Check.Answer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Bounded,
    Unanalysable(Why),
    NotShown,
}

impl Answer {
    /// The answer as `rta-check` prints it.
    #[must_use]
    pub fn lean_json(self) -> Value {
        match self {
            Self::Bounded => json!("bounded"),
            Self::NotShown => json!("not_shown"),
            Self::Unanalysable(w) => json!({ "unanalysable": w.lean_name() }),
        }
    }
}

/// The check could not be computed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    /// A number grew past `u128`, where Lean's naturals do not stop.
    #[error("the numbers are too large to check (a sum or product passed 2^128)")]
    TooLarge,
    /// `i` names no task of the core.
    #[error("task {0} is not a task of the core ({1} tasks)")]
    NoTask(usize, usize),
    /// `slot` does not have one entry per task.
    #[error("the queue list has {0} entries for {1} tasks")]
    SlotLength(usize, usize),
    /// `answer_all` was not given one `Found` and one bound per task.
    #[error("{0} findings and {1} bounds for {2} tasks")]
    Claims(usize, usize, usize),
}

type Calc<T> = Result<T, CheckError>;

fn add(a: u128, b: u128) -> Calc<u128> {
    a.checked_add(b).ok_or(CheckError::TooLarge)
}

fn mul(a: u128, b: u128) -> Calc<u128> {
    a.checked_mul(b).ok_or(CheckError::TooLarge)
}

/// `Rta.eta`: the most jobs of a task with period `t` and jitter `j` released
/// in a window of `d`. `t` is positive (`core` checks it).
fn eta(t: u128, j: u128, d: u128) -> Calc<u128> {
    Ok(add(add(d, j)?, t - 1)? / t)
}

/// A core whose numbers make one (`Rta.Core`): every period positive, every
/// threshold no less urgent than its level.
struct Core<'a> {
    task: &'a [TaskFacts],
}

impl Core<'_> {
    fn t(&self, m: usize) -> &Task {
        &self.task[m].task
    }

    fn n(&self) -> usize {
        self.task.len()
    }

    /// `Rta.demand`.
    fn demand(&self, m: usize, d: u128) -> Calc<u128> {
        let t = self.t(m);
        mul(
            eta(u128::from(t.period), u128::from(t.jitter), d)?,
            u128::from(t.cost),
        )
    }

    /// `Rta.before`: `m` is ahead of `i` on its core.
    fn before(&self, i: usize, m: usize) -> bool {
        let (ti, tm) = (self.t(i), self.t(m));
        m != i && (tm.level < ti.level || tm.level == ti.level && tm.rank <= ti.rank)
    }

    /// `Rta.competes`.
    fn competes(&self, i: usize, m: usize) -> bool {
        m == i || self.before(i, m)
    }

    /// `Rta.preempts`.
    fn preempts(&self, i: usize, m: usize) -> bool {
        m != i && self.t(m).level < self.t(i).threshold
    }

    /// `Rta.sameComp`.
    fn same_comp(&self, i: usize, p: usize) -> bool {
        self.competes(i, p) && self.t(p).level == self.t(i).level
    }

    /// `Rta.sumOver`.
    fn sum_over(&self, k: impl Fn(usize) -> bool, g: impl Fn(usize) -> Calc<u128>) -> Calc<u128> {
        let mut s = 0u128;
        for m in 0..self.n() {
            if k(m) {
                s = add(s, g(m)?)?;
            }
        }
        Ok(s)
    }

    /// `Rta.passCount`.
    fn pass_count(&self, i: usize, l: u128, m: usize) -> Calc<u128> {
        let (ti, tm) = (self.t(i), self.t(m));
        if tm.level == ti.level && ti.rank < tm.rank {
            let jobs = self.sum_over(
                |p| self.competes(i, p),
                |p| {
                    let tp = self.t(p);
                    eta(u128::from(tp.period), u128::from(tp.jitter), l)
                },
            )?;
            mul(add(1, jobs)?, u128::from(tm.cost))
        } else {
            Ok(0)
        }
    }

    /// `Rta.passCountLevel`.
    fn pass_count_level(&self, i: usize, l: u128, m: usize) -> Calc<u128> {
        let (ti, tm) = (self.t(i), self.t(m));
        if tm.level == ti.level && ti.rank < tm.rank {
            let jobs = self.sum_over(
                |p| self.same_comp(i, p),
                |p| {
                    let tp = self.t(p);
                    eta(u128::from(tp.period), u128::from(tp.jitter), l)
                },
            )?;
            mul(add(1, mul(2, jobs)?)?, u128::from(tm.cost))
        } else {
            Ok(0)
        }
    }

    /// `Rta.passCountMin`, for every task `m`.
    fn pass_count_min(&self, i: usize, l: u128) -> Calc<Vec<u128>> {
        (0..self.n())
            .map(|m| {
                Ok(self
                    .pass_count(i, l, m)?
                    .min(self.pass_count_level(i, l, m)?))
            })
            .collect()
    }

    /// `Check.solves`: the inequalities of `Rta.SolvesShared` with the count
    /// `x`, and the bound `r`.
    fn solves(&self, i: usize, x: &[u128], w: &Found, o: Origin, r: u128) -> Calc<bool> {
        let s = |q: usize| u128::from(w.starts.get(q).copied().unwrap_or(0));
        let f = |q: usize| u128::from(w.ends.get(q).copied().unwrap_or(0));
        let t = *self.t(i);
        let (blocking, length) = (u128::from(w.blocking), u128::from(w.length));
        let cost = u128::from(t.cost);
        if length == 0 {
            return Ok(false);
        }
        // Every task that may block is covered by `blocking`.
        for m in 0..self.n() {
            let tm = self.t(m);
            let blocks = tm.threshold <= t.level
                && (t.level < tm.level || t.level == tm.level && t.rank < tm.rank);
            if blocks && tm.cost > w.blocking {
                return Ok(false);
            }
        }
        let total_x = x.iter().try_fold(0u128, |a, &b| add(a, b))?;
        let busy = add(
            add(blocking, total_x)?,
            self.sum_over(|m| self.competes(i, m), |m| self.demand(m, length))?,
        )?;
        if busy > length {
            return Ok(false);
        }
        let jobs = eta(u128::from(t.period), u128::from(t.jitter), length)?;
        // Lean checks every q below `jobs`. Past the last listed job a start
        // and an end read as 0, so every later q has the same start and end
        // conditions with a larger q * cost (which only fails sooner), and a
        // `covers` that is the same or easier: the first such q decides them
        // all.
        let listed = w.starts.len().max(w.ends.len()) as u128;
        let last = jobs.min(add(listed, 1)?);
        let mut q = 0u128;
        while q < last {
            let qi = usize::try_from(q).map_err(|_| CheckError::TooLarge)?;
            let (sq, fq) = (s(qi), f(qi));
            let start_bound = add(
                add(add(blocking, total_x)?, mul(q, cost)?)?,
                self.sum_over(|m| self.before(i, m), |m| self.demand(m, add(sq, 1)?))?,
            )?;
            if start_bound > sq {
                return Ok(false);
            }
            let end_bound = add(
                add(sq, cost)?,
                self.sum_over(
                    |m| self.preempts(i, m),
                    |m| {
                        Ok(self
                            .demand(m, fq)?
                            .saturating_sub(self.demand(m, add(sq, 1)?)?))
                    },
                )?,
            )?;
            if end_bound > fq {
                return Ok(false);
            }
            if !covers(o, &t, r, q, fq)? {
                return Ok(false);
            }
            q += 1;
        }
        Ok(true)
    }
}

/// `Check.covers`: `r` covers job `q` of a busy period, which ends `f` after
/// the period starts.
fn covers(o: Origin, t: &Task, r: u128, q: u128, f: u128) -> Calc<bool> {
    let qt = mul(q, u128::from(t.period))?;
    Ok(match o {
        Origin::Nominal => add(f, u128::from(t.jitter))? <= add(r, qt)?,
        Origin::Actual => f <= add(r, qt.saturating_sub(u128::from(t.jitter)))?,
    })
}

impl CoreFacts {
    fn check_shape(&self) -> Calc<()> {
        match &self.slot {
            Some(s) if s.len() != self.tasks.len() => {
                Err(CheckError::SlotLength(s.len(), self.tasks.len()))
            }
            _ => Ok(()),
        }
    }

    fn level(&self, m: usize) -> u64 {
        self.tasks[m].task.level
    }

    /// `Check.shares`: another task has the level of `i`.
    fn shares(&self, i: usize) -> bool {
        (0..self.tasks.len()).any(|m| m != i && self.level(m) == self.level(i))
    }

    /// `Check.noneOn`: `p` is stated false of every task that shares level `l`.
    fn none_on(&self, p: impl Fn(&TaskFacts) -> Option<bool>, l: u64) -> bool {
        (0..self.tasks.len())
            .all(|m| self.level(m) != l || p(&self.tasks[m]) == Some(false) || !self.shares(m))
    }

    /// `Check.CoreFacts.slotFn`: each task's queue, its own where none is
    /// stated.
    fn slot_fn(&self, m: usize) -> u64 {
        match &self.slot {
            Some(s) => s[m],
            None => m as u64,
        }
    }

    /// `Check.sharedSlotOn`: two tasks of level `l` share a queue.
    fn shared_slot_on(&self, l: u64) -> bool {
        let n = self.tasks.len();
        (0..n).any(|p| {
            (0..n).any(|q| {
                p != q
                    && self.level(p) == l
                    && self.level(q) == l
                    && self.slot_fn(p) == self.slot_fn(q)
            })
        })
    }

    /// `Check.calm`: no task of level `l` waits one more pass.
    fn calm(&self, l: u64) -> bool {
        self.none_on(|t| t.waits, l) && !self.shared_slot_on(l)
    }

    /// `Check.slotsValid`: the tasks of one queue share a level and a rank.
    fn slots_valid(&self) -> bool {
        let n = self.tasks.len();
        (0..n).all(|p| {
            (0..n).all(|q| {
                self.slot_fn(p) != self.slot_fn(q)
                    || (self.tasks[p].task.level == self.tasks[q].task.level
                        && self.tasks[p].task.rank == self.tasks[q].task.rank)
            })
        })
    }

    /// `Check.orderly`: no task of level `l` breaks its rank order.
    fn orderly(&self, l: u64) -> bool {
        self.none_on(|t| t.bursts, l) && self.calm(l)
    }

    /// The premises every answer needs, in `excluded`'s order.
    fn excluded_common(&self, i: usize) -> Option<Why> {
        if !self.tasks.iter().all(|t| t.budgeted == Some(false)) {
            Some(Why::Budget)
        } else if !self.tasks.iter().all(|t| t.suspends == Some(false)) {
            Some(Why::Suspension)
        } else if self.locks != Some(false) {
            Some(Why::Lock)
        } else if self.tail != Some(false) {
            Some(Why::Tail)
        } else if self.slot.is_none() && self.shares(i) {
            Some(Why::Queue)
        } else if !self.slots_valid() {
            Some(Why::Invalid)
        } else {
            None
        }
    }

    /// `Check.excluded`: why task `i` cannot be judged by [`answer`].
    fn excluded(&self, i: usize) -> Option<Why> {
        self.excluded_common(i)
            .or_else(|| (!self.none_on(|t| t.bursts, self.level(i))).then_some(Why::Burst))
    }

    /// `Check.CoreFacts.core?`.
    fn core(&self) -> Option<Core<'_>> {
        self.tasks
            .iter()
            .all(|t| t.task.period > 0 && t.task.threshold <= t.task.level)
            .then_some(Core { task: &self.tasks })
    }

    /// `Check.behindCount`.
    fn behind_count(&self, c: &Core<'_>, i: usize, l: u64) -> Calc<Vec<u128>> {
        if self.orderly(self.level(i)) {
            Ok(vec![0; self.tasks.len()])
        } else {
            c.pass_count_min(i, u128::from(l))
        }
    }

    /// `Check.burstCount`.
    fn burst_count(&self, c: &Core<'_>, m: usize, l: u64) -> Calc<Vec<u128>> {
        if self.calm(self.level(m)) {
            Ok(vec![0; self.tasks.len()])
        } else {
            c.pass_count_min(m, u128::from(l))
        }
    }

    /// `Check.burstLevelPasses`: on level `l`, every task passes from the
    /// nominal release, and every one that may burst responds within less
    /// than its period.
    fn burst_level_passes(&self, c: &Core<'_>, w: &[Found], r: &[u64], l: u64) -> Calc<bool> {
        for m in 0..self.tasks.len() {
            if self.level(m) != l {
                continue;
            }
            let x = self.burst_count(c, m, w[m].length)?;
            let passes = c.solves(m, &x, &w[m], Origin::Nominal, u128::from(r[m]))?
                && (self.tasks[m].bursts == Some(false) || r[m] < self.tasks[m].task.period);
            if !passes {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// **The check**, `Check.answer`: does `r` bound task `i`'s response from the
/// release `o` names? A level where a callback may burst is
/// [`Why::Burst`] here; [`answer_all`] judges it.
pub fn answer(f: &CoreFacts, i: usize, w: &Found, o: Origin, r: u64) -> Result<Answer, CheckError> {
    f.check_shape()?;
    if i >= f.tasks.len() {
        return Err(CheckError::NoTask(i, f.tasks.len()));
    }
    if let Some(why) = f.excluded(i) {
        return Ok(Answer::Unanalysable(why));
    }
    let Some(c) = f.core() else {
        return Ok(Answer::Unanalysable(Why::Invalid));
    };
    let x = f.behind_count(&c, i, w.length)?;
    Ok(if c.solves(i, &x, w, o, u128::from(r))? {
        Answer::Bounded
    } else {
        Answer::NotShown
    })
}

/// **The check of every task's claim**, `Check.answerAll`, answered for task
/// `i`: `w[m]` and `r[m]` are task `m`'s. On a level with a burst every claim
/// is checked from the nominal release, which bounds the actual one too.
pub fn answer_all(
    f: &CoreFacts,
    w: &[Found],
    o: Origin,
    r: &[u64],
    i: usize,
) -> Result<Answer, CheckError> {
    f.check_shape()?;
    let n = f.tasks.len();
    if w.len() != n || r.len() != n {
        return Err(CheckError::Claims(w.len(), r.len(), n));
    }
    if i >= n {
        return Err(CheckError::NoTask(i, n));
    }
    if let Some(why) = f.excluded_common(i) {
        return Ok(Answer::Unanalysable(why));
    }
    let Some(c) = f.core() else {
        return Ok(Answer::Unanalysable(Why::Invalid));
    };
    let pass = if f.none_on(|t| t.bursts, f.level(i)) {
        let x = f.behind_count(&c, i, w[i].length)?;
        c.solves(i, &x, &w[i], o, u128::from(r[i]))?
    } else {
        f.burst_level_passes(&c, w, r, f.level(i))?
    };
    Ok(if pass {
        Answer::Bounded
    } else {
        Answer::NotShown
    })
}

// ---------------------------------------------------------------------------
// A pass's own tail, charged to the jobs before it: rlm's `Check/Tail.lean`
// (rlm #123).

/// Each level's tail cost, the `tc` of `Check.answerTail`: the most a pass of
/// that level costs after its last callback, kernel overheads included. A
/// level it does not list costs 0, which says its passes have no tail.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailCost {
    costs: Vec<(u64, u64)>,
}

impl TailCost {
    /// The costs, one `(level, cost)` per level. A level listed twice is
    /// refused, as `rta-check` refuses it.
    pub fn new(costs: Vec<(u64, u64)>) -> Result<Self, String> {
        for (k, (l, _)) in costs.iter().enumerate() {
            if costs[..k].iter().any(|(m, _)| m == l) {
                return Err(format!("level {l} already has a tail cost"));
            }
        }
        Ok(Self { costs })
    }

    /// Level `l`'s tail cost; 0 for a level not listed.
    #[must_use]
    pub fn of(&self, l: u64) -> u64 {
        self.costs
            .iter()
            .find(|(m, _)| *m == l)
            .map_or(0, |(_, c)| *c)
    }
}

impl CoreFacts {
    /// `CoreFacts.withTail`: the same core with each level's tail charged to
    /// its tasks' costs (`tailed`), and so with no tail left over. A cost
    /// past `u64` is [`CheckError::TooLarge`], where Lean's naturals go on.
    pub fn with_tail(&self, tc: &TailCost) -> Result<Self, CheckError> {
        let mut f = self.clone();
        for t in &mut f.tasks {
            t.task.cost = t
                .task
                .cost
                .checked_add(tc.of(t.task.level))
                .ok_or(CheckError::TooLarge)?;
        }
        f.tail = Some(false);
        Ok(f)
    }

    /// `tailLevelsHold`: every task of a level with a tail cost has its
    /// threshold at its level, so the level a tail holds is its own.
    #[must_use]
    pub fn tail_levels_hold(&self, tc: &TailCost) -> bool {
        self.tasks
            .iter()
            .all(|t| tc.of(t.task.level) == 0 || t.task.threshold == t.task.level)
    }
}

/// **The check with tails**, `Check.answerTail`: a stated tail
/// (`tail = Some(true)`) with its cost is charged to the jobs before it; with
/// no cost, or on a level a task holds above, it stays [`Why::Tail`]. In
/// every other case it is [`answer`]. rlm's `answerTail_sound` is what a
/// `bounded` means: every job, its tail included, is done within `r`, given
/// the premises `Check/Tail.lean` states (a tail runs on its pass's worker
/// right after the last callback, holds that job's level, costs at most its
/// level's cost, and a pass that ran no callback has none).
pub fn answer_tail(
    f: &CoreFacts,
    tc: Option<&TailCost>,
    i: usize,
    w: &Found,
    o: Origin,
    r: u64,
) -> Result<Answer, CheckError> {
    f.check_shape()?;
    if i >= f.tasks.len() {
        return Err(CheckError::NoTask(i, f.tasks.len()));
    }
    match (f.tail, tc) {
        (Some(true), Some(t)) => {
            if f.tail_levels_hold(t) {
                answer(&f.with_tail(t)?, i, w, o, r)
            } else {
                Ok(Answer::Unanalysable(Why::Tail))
            }
        }
        _ => answer(f, i, w, o, r),
    }
}

/// [`answer_all`] with tails, `Check.answerAllTail`, as [`answer_tail`] is
/// [`answer`] with them.
pub fn answer_all_tail(
    f: &CoreFacts,
    tc: Option<&TailCost>,
    w: &[Found],
    o: Origin,
    r: &[u64],
    i: usize,
) -> Result<Answer, CheckError> {
    f.check_shape()?;
    if i >= f.tasks.len() {
        return Err(CheckError::NoTask(i, f.tasks.len()));
    }
    match (f.tail, tc) {
        (Some(true), Some(t)) => {
            if f.tail_levels_hold(t) {
                answer_all(&f.with_tail(t)?, w, o, r, i)
            } else {
                Ok(Answer::Unanalysable(Why::Tail))
            }
        }
        _ => answer_all(f, w, o, r, i),
    }
}

// ---------------------------------------------------------------------------
// The case format of rlm's `docs/rta-check-format.md`, versions 1 and 2.

/// One task of a case: its `Task` and its stated facts.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseTask {
    level: u64,
    rank: u64,
    threshold: u64,
    cost: u64,
    period: u64,
    jitter: u64,
    #[serde(default)]
    budgeted: Option<bool>,
    #[serde(default)]
    suspends: Option<bool>,
    #[serde(default)]
    waits: Option<bool>,
    #[serde(default)]
    bursts: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseFacts {
    tasks: Vec<CaseTask>,
    #[serde(default)]
    locks: Option<bool>,
    #[serde(default)]
    tail: Option<bool>,
    #[serde(default)]
    slot: Option<Vec<u64>>,
    /// Format 2: each level's tail cost.
    #[serde(default)]
    tail_cost: Option<Vec<CaseTailCost>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseTailCost {
    level: u64,
    cost: u64,
}

/// One claim of a case: a task, its bound and what the analysis found.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub task: usize,
    #[serde(rename = "R")]
    pub r: u64,
    pub found: Found,
}

/// Which checker a case asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Mode {
    #[serde(rename = "answer")]
    Answer,
    #[serde(rename = "answerAll")]
    AnswerAll,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCase {
    format: u64,
    id: String,
    #[serde(default)]
    #[allow(dead_code)]
    producer: Option<Value>,
    facts: CaseFacts,
    origin: Origin,
    check: Mode,
    claims: Vec<Claim>,
}

/// One case: a core's facts and the claims to check on it.
#[derive(Debug, Clone)]
pub struct Case {
    pub id: String,
    pub facts: CoreFacts,
    /// Each level's tail cost, when the case states one (format 2).
    pub tail_cost: Option<TailCost>,
    pub origin: Origin,
    pub check: Mode,
    pub claims: Vec<Claim>,
}

impl Case {
    /// Decode one case line. The error names the field, as `rta-check`'s does;
    /// its text is not meant to match the Lean executable's.
    pub fn parse(line: &str) -> Result<Self, String> {
        let raw: RawCase = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if !CASE_FORMATS.contains(&raw.format) {
            return Err(format!(
                "format {} is not one of {CASE_FORMATS:?}, the rta-check formats this port reads",
                raw.format
            ));
        }
        // Format 1 has no tail cost: a case that names one is refused rather
        // than read as format 2.
        let tail_cost = match raw.facts.tail_cost {
            None => None,
            Some(_) if raw.format == 1 => {
                return Err(
                    "facts.tail_cost: format 1 has no tail cost; state format 2".to_string()
                );
            }
            Some(v) => Some(
                TailCost::new(v.into_iter().map(|e| (e.level, e.cost)).collect())
                    .map_err(|e| format!("facts.tail_cost: {e}"))?,
            ),
        };
        let n = raw.facts.tasks.len();
        if let Some(s) = &raw.facts.slot
            && s.len() != n
        {
            return Err(format!("facts.slot: {} entries for {n} tasks", s.len()));
        }
        let mut seen = vec![false; n];
        for (k, c) in raw.claims.iter().enumerate() {
            if c.task >= n {
                return Err(format!("claims[{k}].task: {} is not < {n}", c.task));
            }
            if std::mem::replace(&mut seen[c.task], true) {
                return Err(format!(
                    "claims[{k}].task: a second claim for task {}",
                    c.task
                ));
            }
        }
        if raw.check == Mode::AnswerAll && seen.iter().any(|s| !s) {
            return Err("answerAll needs a claim for every task".to_string());
        }
        let tasks = raw
            .facts
            .tasks
            .into_iter()
            .map(|t| TaskFacts {
                task: Task {
                    level: t.level,
                    rank: t.rank,
                    threshold: t.threshold,
                    cost: t.cost,
                    period: t.period,
                    jitter: t.jitter,
                },
                budgeted: t.budgeted,
                suspends: t.suspends,
                waits: t.waits,
                bursts: t.bursts,
            })
            .collect();
        Ok(Self {
            id: raw.id,
            facts: CoreFacts {
                tasks,
                locks: raw.facts.locks,
                tail: raw.facts.tail,
                slot: raw.facts.slot,
            },
            tail_cost,
            origin: raw.origin,
            check: raw.check,
            claims: raw.claims,
        })
    }

    /// Check every claim, in input order: `(task, answer)`.
    pub fn check(&self) -> Vec<(usize, Result<Answer, CheckError>)> {
        match self.check {
            Mode::Answer => self
                .claims
                .iter()
                .map(|c| {
                    (
                        c.task,
                        answer_tail(
                            &self.facts,
                            self.tail_cost.as_ref(),
                            c.task,
                            &c.found,
                            self.origin,
                            c.r,
                        ),
                    )
                })
                .collect(),
            Mode::AnswerAll => {
                let n = self.facts.tasks.len();
                let mut w = vec![Found::default(); n];
                let mut r = vec![0; n];
                for c in &self.claims {
                    w[c.task] = c.found.clone();
                    r[c.task] = c.r;
                }
                self.claims
                    .iter()
                    .map(|c| {
                        (
                            c.task,
                            answer_all_tail(
                                &self.facts,
                                self.tail_cost.as_ref(),
                                &w,
                                self.origin,
                                &r,
                                c.task,
                            ),
                        )
                    })
                    .collect()
            }
        }
    }
}

/// Check a whole `rta-check` input, one output line per claim (or one
/// `error` line per case that does not decode), in `rta-check`'s output
/// format. A claim the port cannot compute prints `{"id","task","error"}`.
#[must_use]
pub fn check_lines(input: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for line in input.lines().filter(|l| !l.trim().is_empty()) {
        match Case::parse(line) {
            Err(e) => {
                let id = serde_json::from_str::<Value>(line)
                    .ok()
                    .and_then(|v| v.get("id").cloned())
                    .unwrap_or(Value::Null);
                out.push(json!({ "id": id, "error": e }));
            }
            Ok(case) => {
                for (task, a) in case.check() {
                    out.push(match a {
                        Ok(a) => json!({ "id": case.id, "task": task, "answer": a.lean_json() }),
                        Err(e) => json!({ "id": case.id, "task": task, "error": e.to_string() }),
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
