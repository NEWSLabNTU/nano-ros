// The proved check of each bound, report only: for a callback the analysis
// bounds on the plain direct path (S7.R1's busy period, no waiting pass), an
// rlm core built from exactly the terms that callback's fixed point charged,
// and rlm's `Check.answer` run on it. The rulings (per claim, the facts, the
// paths left out, final round only) are the RTA owners' of 2026-12-24; the
// own-demand comparison is the own-demand rule owner's.

//! The proved check of the analysis's own bounds, report only.
//!
//! For each callback bounded on the plain direct path, its claim is mapped
//! to a small rlm core ([`crate::rta_check`]): the callback itself, one task
//! per load its busy period charged before its start (a more urgent level
//! when the load also preempts it, a same-level task ranked ahead when it
//! does not), and one less urgent blocker of the charged blocking. The
//! callback's cost is `C + overheads + own` when the core has no tail work. The
//! check reads the busy period's length and each job's start and finish as
//! the analysis computed them.
//!
//! When the executor does work of its own around the callbacks (a tick, a
//! parameter or lifecycle piece, a pass's own work), the core is rlm's format
//! 4 with `R` ending at the callback (`Check.answerOwnTail`): the callback's
//! own released work is its own tail, charged on every job that delays it
//! and never on its own finish, as the analysis charges it, and each load
//! that rides a release is a task whose jobs are tails alone. Each tail runs
//! at its own task's level; a less urgent level's tail that blocks the
//! callback is the blocker's cost.
//!
//! Nothing here changes a verdict.

use super::{
    Arrival, Core, Load, Outcome, ReleaseBasis, Service, Suspension, Task, Verdict, finish_after,
    holder_level, response_bound,
};
use crate::rta_check::{
    Answer, CheckError, CoreFacts, Found, Origin, TaskFacts, TaskTail, Why, answer,
    answer_own_tail, with_releases,
};

/// The label of the second result: the same check with the monitored rates
/// (a subscription's or an interrupt's arrivals, checked at run time) taken
/// as proved, and nothing else (the user's rulings of 2026-12-26). It is
/// never a certified bound.
pub const ASSUMING_MONITORED_RATE: &str = "assuming the monitored publisher and interrupt rates";

/// The reason a callback on the waiting path is not checked.
pub(super) const NOT_CHECKED_WAITING: &str = "waiting path";
/// The reason a callback behind the kernel's server is not checked.
pub(super) const NOT_CHECKED_KERNEL_SERVER: &str = "kernel server (S7.R2)";
/// The reason a callback behind the executor's server is not checked.
pub(super) const NOT_CHECKED_EXECUTOR_SERVER: &str = "executor server (S7.R2b)";
/// The reason a callback with no response bound is not checked.
pub(super) const NOT_CHECKED_NO_BOUND: &str = "no response bound";
/// The reason a callback whose suspension (or an interferer's) is unstated
/// is not checked.
pub(super) const NOT_CHECKED_SUSPENSION: &str = "suspension unstated";
/// The load bookkeeping did not mirror the loads (a defect in the wiring,
/// never a fact of the model).
pub(super) const NOT_CHECKED_MISALIGNED: &str = "load bookkeeping out of step";
/// A charged load with a carried-in job: no rlm task has one.
pub(super) const SKIP_CARRY_IN: &str = "carry_in";

/// What the check found for one callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvedCheck {
    /// rlm's answer.
    Answered(Answer),
    /// The check could not be computed.
    Error(CheckError),
    /// The claim has a term no rlm task can carry: the cause.
    Skipped(&'static str),
    /// The claim is not mapped to rlm: the reason (its path, or no bound).
    NotChecked(&'static str),
}

/// Why rlm did not show a bound the analysis gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvedCause {
    /// Only because rlm charges the callback's own released work on its
    /// finish: with that charged, the bound grows by no more than that work
    /// and rlm shows it. Neither agreement nor a defect.
    OwnDemand,
    /// A real disagreement.
    Arithmetic,
    /// rlm showed the claim, but the claim's `R` is not the `R` the verdict
    /// reports: what was checked is not what was stated.
    Mismatch,
}

impl ProvedCause {
    fn name(self) -> &'static str {
        match self {
            Self::OwnDemand => "own demand",
            Self::Arithmetic => "arithmetic",
            Self::Mismatch => "claim R is not the verdict's R",
        }
    }
}

/// One callback's row of the proved check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvedRow {
    pub callback: String,
    /// The analysis's final outcome kind.
    pub outcome: &'static str,
    /// Whether that outcome states a response bound.
    pub bounded: bool,
    /// The response bound the final verdict reports, if it states one. The
    /// claim (`r_us`) is the last round's, before the passes that run after
    /// the rounds. Those passes are meant to withdraw a bound, never change
    /// it; a changed one is reported as [`ProvedCause::Mismatch`].
    pub verdict_r_us: Option<u64>,
    pub check: ProvedCheck,
    /// Why rlm did not show the bound, when it did not.
    pub cause: Option<ProvedCause>,
    /// The bound checked, from the nominal release.
    pub r_us: Option<u64>,
    /// On a row rlm did not show and that charges own work: the bound with
    /// that work charged on each job's finish too (`R'`), which rlm was
    /// asked to show in its place.
    pub r_own_us: Option<u64>,
    // The user's ruling of 2026-12-26.
    /// When a task's releases are not proved (a message-released callback,
    /// packet-released RMW work, an interrupt from outside), the check is
    /// `unanalysable releases`; this is the same check with the monitored
    /// rates taken as proved, reported under [`ASSUMING_MONITORED_RATE`] and
    /// never as a certified answer. `None` when the releases change nothing,
    /// or no unproved rate is monitored.
    pub assuming_monitored_rate: Option<AssumedCheck>,
}

/// The check with every release taken as proved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssumedCheck {
    pub check: ProvedCheck,
    pub cause: Option<ProvedCause>,
    pub r_own_us: Option<u64>,
}

impl ProvedRow {
    /// `R' - R`, when `R'` was computed.
    #[must_use]
    pub fn own_gap(&self) -> Option<i128> {
        Some(i128::from(self.r_own_us?) - i128::from(self.r_us?))
    }
}

/// The claim one callback's verdict makes, for the check.
#[derive(Clone, Debug)]
pub(super) enum Claim {
    NotChecked(&'static str),
    Skipped(&'static str),
    Direct(Box<DirectClaim>),
}

/// The terms the plain direct path charged, as [`super::verdict_of`] has
/// them.
pub(super) struct DirectTerms<'a> {
    pub me: &'a Task,
    /// C with the per-job overheads.
    pub c: u64,
    pub own: u64,
    pub before: &'a [Load],
    /// Where in `before` the pass work riding a release starts (a tick, a
    /// piece, a pass's own work): every load from here on is a tail.
    pub tail_from: usize,
    pub before_suspends: &'a [Option<bool>],
    /// For each of `before`, what its releases rest on (format 5's
    /// `releases`).
    pub before_proved: &'a [ReleaseBasis],
    /// For each preempting load, its index in `before`.
    pub preempt_of: &'a [usize],
    /// How many preempting loads the analysis charged.
    pub preempt_len: usize,
    pub blocker_suspends: Option<bool>,
    pub tail: bool,
    pub locks: bool,
    pub found: super::BusyFound,
    pub r: u64,
}

/// A claim mapped to rlm.
#[derive(Clone, Debug)]
pub(super) struct DirectClaim {
    facts: CoreFacts,
    /// What each task's releases rest on, in `facts.tasks` order.
    releases: Vec<ReleaseBasis>,
    found: Found,
    r: u64,
    arrival: Arrival,
    c: u64,
    own: u64,
    /// The loads that preempt the callback once it runs.
    preempt: Vec<Load>,
    /// Each task's own tail (format 4), when the executor does tail work.
    tc: Option<TaskTail>,
}

/// Whether a callback waits mid-run, as it states; `None` unstated.
pub(super) fn suspends_of(t: &Task) -> Option<bool> {
    match t.suspension? {
        Suspension::None => Some(false),
        Suspension::Bounded { .. } | Suspension::Unbounded => Some(true),
    }
}

/// Whether the RMW's locks may block across levels the rlm levels do not
/// account for: false only when no lock is stated, or every lock's holders
/// run at one level. Unstated locks, or a holder whose level is not known,
/// count as true.
pub(super) fn rmw_locks_unaccounted(core: &Core) -> bool {
    let Some(locks) = &core.rmw_locks else {
        return true;
    };
    locks.iter().any(|l| {
        let mut levels = l.users.iter().map(|u| holder_level(core, &u.holder));
        match levels.next() {
            None => false,
            Some(None) => true,
            Some(first) => levels.any(|x| x != first),
        }
    })
}

/// rlm's levels: a load that preempts the callback, the callback's own
/// level, and the blocker's.
const URGENT: u64 = 0;
const OWN: u64 = 1;
const BLOCKER: u64 = 2;

/// Map one direct-path claim to rlm.
pub(super) fn direct_claim(t: DirectTerms<'_>) -> Claim {
    let me = t.me;
    let Some(arrival) = me.arrival else {
        return Claim::NotChecked(NOT_CHECKED_NO_BOUND);
    };
    // The bookkeeping must mirror the loads one for one: a shorter list would
    // drop loads from the check silently and let a bound pass on less than
    // the analysis charged. A preempting load with no index would be mapped
    // as a same-level load ranked ahead, which charges it only up to the
    // start, so rlm would show a smaller bound and the row would still agree.
    let Some(urgent) = urgent_of(
        t.before.len(),
        t.before_suspends.len(),
        t.preempt_of,
        t.preempt_len,
    ) else {
        debug_assert!(false, "the proved check's load bookkeeping is out of step");
        return Claim::NotChecked(NOT_CHECKED_MISALIGNED);
    };
    if t.before_proved.len() != t.before.len() {
        debug_assert!(
            false,
            "the proved check's release bookkeeping is out of step"
        );
        return Claim::NotChecked(NOT_CHECKED_MISALIGNED);
    }
    if t.before.iter().any(|l| l.carry_in > 0) {
        return Claim::Skipped(SKIP_CARRY_IN);
    }
    let Some(me_suspends) = suspends_of(me) else {
        return Claim::NotChecked(NOT_CHECKED_SUSPENSION);
    };
    if t.before_suspends.iter().any(Option::is_none) || t.blocker_suspends.is_none() {
        return Claim::NotChecked(NOT_CHECKED_SUSPENSION);
    }
    let budgeted = match me.service {
        Service::Direct => false,
        Service::KernelServer { .. } | Service::ExecutorServer { .. } => true,
    };
    // With tail work, rlm's format 4 (`r_ends` the callback): the callback's
    // own released work is its tail, charged on every job that delays it,
    // its own earlier jobs included, and never on its own finish, as the
    // analysis charges it. Each load riding a release is a task whose jobs
    // are tails alone. Without tail work, format 1, and the callback's own
    // work (none) is in its cost.
    let mut tc = vec![if t.tail { t.own } else { 0 }];
    let mut tasks = vec![TaskFacts {
        task: crate::rta_check::Task {
            level: OWN,
            rank: 1,
            threshold: OWN,
            cost: if t.tail { t.c } else { t.c + t.own },
            period: arrival.period_us,
            jitter: arrival.jitter_us,
        },
        budgeted: Some(budgeted),
        suspends: Some(me_suspends),
        waits: Some(false),
        bursts: Some(me.bursts),
    }];
    // The callback's own releases: proved only when a timer releases it.
    // Message-released callbacks are `unproved` until the route rule of
    // ros-contract #140 (feed-forward from proved timers) is wired in.
    let mut releases = vec![ReleaseBasis::of(me)];
    releases.extend_from_slice(t.before_proved);
    for (k, ((l, u), s)) in t
        .before
        .iter()
        .zip(&urgent)
        .zip(t.before_suspends)
        .enumerate()
    {
        let (level, threshold) = if *u { (URGENT, URGENT) } else { (OWN, OWN) };
        let ride = t.tail && k >= t.tail_from;
        tc.push(if ride { l.c } else { 0 });
        tasks.push(TaskFacts {
            task: crate::rta_check::Task {
                level,
                rank: 0,
                threshold,
                cost: if ride { 0 } else { l.c },
                period: l.arrival.period_us,
                jitter: l.arrival.jitter_us,
            },
            budgeted: Some(false),
            suspends: *s,
            waits: Some(false),
            bursts: Some(false),
        });
    }
    let found = &t.found;
    // The blocker: rlm asks only that its cost fit `found.blocking`, which it
    // charges once per busy period (no count multiplies it), and it is in no
    // relation whose demand reads a period. So its period is filler, the
    // callback's own, there only to keep the task valid.
    if found.blocking > 0 {
        tasks.push(TaskFacts {
            task: crate::rta_check::Task {
                level: BLOCKER,
                rank: 0,
                threshold: OWN,
                cost: found.blocking,
                period: arrival.period_us,
                jitter: 0,
            },
            budgeted: Some(false),
            suspends: t.blocker_suspends,
            waits: Some(false),
            bursts: Some(false),
        });
        // A stand-in for the charged blocking, which no single release
        // drives: nothing establishes its releases, so they are not claimed.
        releases.push(ReleaseBasis::Unproved);
    }
    let slot = Some((0..tasks.len() as u64).collect());
    // The blocker, when there is one, causes no tail: its cost is the whole
    // blocking, a less urgent level's tail included.
    tc.resize(tasks.len(), 0);
    Claim::Direct(Box::new(DirectClaim {
        facts: CoreFacts {
            tasks,
            locks: Some(t.locks),
            tail: Some(t.tail),
            slot,
            // No lock facts are stated yet, so a core with RMW locks stays
            // `unanalysable lock`, as before rlm #124.
            lock_facts: Vec::new(),
            nested: None,
        },
        releases,
        found: Found {
            blocking: found.blocking,
            length: found.length,
            starts: found.starts.clone(),
            ends: found.ends.clone(),
        },
        r: t.r,
        arrival,
        c: t.c,
        own: t.own,
        preempt: t
            .before
            .iter()
            .zip(&urgent)
            .filter(|(_, u)| **u)
            .map(|(l, _)| l.clone())
            .collect(),
        tc: t.tail.then(|| TaskTail::new(tc)),
    }))
}

/// Which of `before` preempt the callback once it runs, from the index of
/// each preempting load: `None` unless the bookkeeping mirrors the loads one
/// for one (a suspension per `before`, an index per preempting load, each
/// in range and named once).
fn urgent_of(
    before: usize,
    before_suspends: usize,
    preempt_of: &[usize],
    preempt: usize,
) -> Option<Vec<bool>> {
    if before_suspends != before || preempt_of.len() != preempt {
        return None;
    }
    let mut urgent = vec![false; before];
    for &k in preempt_of {
        if core::mem::replace(urgent.get_mut(k)?, true) {
            return None;
        }
    }
    Some(urgent)
}

/// The bound with the callback's own work charged on each job's finish too,
/// and the findings with those finishes: `None` when a finish has no bound.
fn with_own_on_finish(d: &DirectClaim) -> Option<(u64, Found)> {
    let mut found = d.found.clone();
    let mut r = 0u64;
    for (q, (&s, f)) in d.found.starts.iter().zip(&mut found.ends).enumerate() {
        *f = finish_after(s, d.c + d.own, &d.preempt).ok()?;
        let late = (*f + d.arrival.jitter_us).saturating_sub(q as u64 * d.arrival.period_us);
        r = r.max(late);
    }
    Some((r, found))
}

/// Check one mapped claim with its releases as stated (format 5), and, when
/// a release is not proved, the same check with every release taken as
/// proved, for [`ASSUMING_MONITORED_RATE`].
fn check(
    d: &DirectClaim,
) -> (
    ProvedCheck,
    Option<ProvedCause>,
    Option<u64>,
    Option<AssumedCheck>,
) {
    let (plain, cause, r_own) = check_all_proved(d);
    let ProvedCheck::Answered(a) = &plain else {
        return (plain, cause, r_own, None);
    };
    let proved: Vec<bool> = d
        .releases
        .iter()
        .map(|b| *b == ReleaseBasis::Proved)
        .collect();
    let stated = with_releases(&d.facts, &proved, 0, *a);
    if stated == *a {
        return (plain, cause, r_own, None);
    }
    // No monitored rate to assume: there is no second result.
    if !d.releases.contains(&ReleaseBasis::Monitored) {
        return (ProvedCheck::Answered(stated), None, None, None);
    }
    // The labelled result takes the monitored rates as proved and nothing
    // else: an interrupt or a request nothing watches stays `unproved`.
    let monitored: Vec<bool> = d
        .releases
        .iter()
        .map(|b| *b != ReleaseBasis::Unproved)
        .collect();
    let assumed = match with_releases(&d.facts, &monitored, 0, *a) {
        m if m == *a => AssumedCheck {
            check: plain,
            cause,
            r_own_us: r_own,
        },
        m => AssumedCheck {
            check: ProvedCheck::Answered(m),
            cause: None,
            r_own_us: None,
        },
    };
    (ProvedCheck::Answered(stated), None, None, Some(assumed))
}

/// The check as format 4 had it: every release proved. The answer, why a
/// bound was not shown, and `R'`.
fn check_all_proved(d: &DirectClaim) -> (ProvedCheck, Option<ProvedCause>, Option<u64>) {
    if let Some(tc) = &d.tc {
        // Format 4 charges the callback's own work only where the analysis
        // does, so a bound it does not show is a real disagreement.
        return match answer_own_tail(&d.facts, Some(tc), None, 0, &d.found, Origin::Nominal, d.r) {
            Err(e) => (ProvedCheck::Error(e), None, None),
            Ok(Answer::NotShown) => (
                ProvedCheck::Answered(Answer::NotShown),
                Some(ProvedCause::Arithmetic),
                None,
            ),
            Ok(a) => (ProvedCheck::Answered(a), None, None),
        };
    }
    match answer(&d.facts, 0, &d.found, Origin::Nominal, d.r) {
        Err(e) => (ProvedCheck::Error(e), None, None),
        Ok(Answer::NotShown) => {
            let not_shown = ProvedCheck::Answered(Answer::NotShown);
            if d.own == 0 {
                return (not_shown, Some(ProvedCause::Arithmetic), None);
            }
            let Some((r_own, found)) = with_own_on_finish(d) else {
                return (not_shown, Some(ProvedCause::Arithmetic), None);
            };
            let shown = answer(&d.facts, 0, &found, Origin::Nominal, r_own);
            let within = r_own >= d.r && r_own - d.r <= d.own;
            let cause = if shown == Ok(Answer::Bounded) && within {
                ProvedCause::OwnDemand
            } else {
                ProvedCause::Arithmetic
            };
            (not_shown, Some(cause), Some(r_own))
        }
        Ok(a) => (ProvedCheck::Answered(a), None, None),
    }
}

fn outcome_kind(o: &Outcome) -> &'static str {
    match o {
        Outcome::Meets { .. } => "meets",
        Outcome::Misses { .. } => "misses",
        Outcome::MeetsWeaklyHard { .. } => "meets_weakly_hard",
        Outcome::Unbounded { .. } => "unbounded",
        Outcome::Refused { .. } => "refused",
    }
}

/// One callback's row, from its final verdict and its last round's claim.
pub(super) fn row(v: &Verdict, claim: Claim) -> ProvedRow {
    let mut row = ProvedRow {
        callback: v.callback.clone(),
        outcome: outcome_kind(&v.outcome),
        bounded: response_bound(&v.outcome).is_some(),
        verdict_r_us: response_bound(&v.outcome),
        check: ProvedCheck::NotChecked(NOT_CHECKED_NO_BOUND),
        cause: None,
        r_us: None,
        r_own_us: None,
        assuming_monitored_rate: None,
    };
    match claim {
        Claim::NotChecked(why) => row.check = ProvedCheck::NotChecked(why),
        Claim::Skipped(why) => row.check = ProvedCheck::Skipped(why),
        Claim::Direct(d) => {
            let (check, cause, r_own, assumed) = check(&d);
            // The verdict's bound, when it states one, must be the bound
            // checked; a bound the later passes withdrew is reported apart.
            let mismatch = row.verdict_r_us.is_some_and(|r| r != d.r);
            row.cause = match check {
                ProvedCheck::Answered(Answer::Bounded) if mismatch => Some(ProvedCause::Mismatch),
                _ => cause,
            };
            row.check = check;
            row.r_us = Some(d.r);
            row.r_own_us = r_own;
            row.assuming_monitored_rate = assumed.map(|mut a| {
                if let ProvedCheck::Answered(Answer::Bounded) = a.check
                    && mismatch
                {
                    a.cause = Some(ProvedCause::Mismatch);
                }
                a
            });
        }
    }
    row
}

/// The header every summary starts with.
pub const PROVED_SUMMARY_HEADER: &str = "Checks each bound's arithmetic over the terms it charged; \
     it does not check that the term list is complete";

/// A report of the proved check over `rows`.
#[must_use]
pub fn proved_summary(rows: &[ProvedRow]) -> String {
    use std::{collections::BTreeMap, fmt::Write};
    let mut fed = 0usize;
    let mut agree = 0usize;
    let mut own: Vec<String> = Vec::new();
    let mut arith: Vec<String> = Vec::new();
    let mut mismatch: Vec<String> = Vec::new();
    let mut withdrawn: Vec<String> = Vec::new();
    let mut why: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut errors: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped: BTreeMap<&'static str, Vec<&str>> = BTreeMap::new();
    let mut unchecked: BTreeMap<&'static str, usize> = BTreeMap::new();
    // The second result, for the rows refused only for their releases.
    let mut assumed_agree: Vec<&str> = Vec::new();
    let mut assumed_not_shown: Vec<String> = Vec::new();
    let mut assumed_other: BTreeMap<String, usize> = BTreeMap::new();
    for r in rows {
        if let Some(a) = &r.assuming_monitored_rate {
            match (&a.check, a.cause) {
                (ProvedCheck::Answered(Answer::Bounded), None) if r.bounded => {
                    assumed_agree.push(&r.callback);
                }
                (ProvedCheck::Answered(Answer::NotShown), cause) => {
                    assumed_not_shown.push(format!(
                        "{} (cause {})",
                        r.callback,
                        cause.unwrap_or(ProvedCause::Arithmetic).name()
                    ))
                }
                (other, cause) => {
                    let k = match (other, cause) {
                        (_, Some(c)) => format!("rlm bounded, cause {}", c.name()),
                        (ProvedCheck::Answered(Answer::Unanalysable(w)), _) => {
                            format!("unanalysable {}", why_name(*w))
                        }
                        (ProvedCheck::Answered(Answer::Bounded), _) => {
                            "rlm bounded, bound withdrawn by a later pass".to_string()
                        }
                        (ProvedCheck::Error(e), _) => format!("error {e}"),
                        _ => "other".to_string(),
                    };
                    *assumed_other.entry(k).or_default() += 1;
                }
            }
        }
        match &r.check {
            ProvedCheck::Answered(a) => {
                fed += 1;
                // rlm answers the claim, which is the last round's bound; the
                // final outcome only says whether a later pass withdrew it.
                let later = (!r.bounded).then(|| format!(" (verdict: {})", r.outcome));
                let later = later.unwrap_or_default();
                match (a, r.cause) {
                    (Answer::Unanalysable(w), _) => *why.entry(why_name(*w)).or_default() += 1,
                    (_, Some(ProvedCause::Mismatch)) => mismatch.push(format!(
                        "{} (claim {:?}, verdict {:?})",
                        r.callback, r.r_us, r.verdict_r_us
                    )),
                    (Answer::Bounded, _) if r.bounded => agree += 1,
                    (Answer::Bounded, _) => withdrawn.push(format!("{}{later}", r.callback)),
                    (Answer::NotShown, cause) => {
                        let gap = r.own_gap().map(|g| format!(" (R' - R = {g})"));
                        let line = format!("{}{}{later}", r.callback, gap.unwrap_or_default());
                        match cause.unwrap_or(ProvedCause::Arithmetic) {
                            ProvedCause::OwnDemand => own.push(line),
                            ProvedCause::Arithmetic | ProvedCause::Mismatch => arith.push(line),
                        }
                    }
                }
            }
            ProvedCheck::Error(e) => {
                fed += 1;
                let k = match e {
                    CheckError::TooLarge => "TooLarge".to_string(),
                    e => e.to_string(),
                };
                *errors.entry(k).or_default() += 1;
            }
            ProvedCheck::Skipped(c) => skipped.entry(c).or_default().push(&r.callback),
            ProvedCheck::NotChecked(c) => *unchecked.entry(c).or_default() += 1,
        }
    }
    let mut s = String::new();
    let _ = writeln!(s, "{PROVED_SUMMARY_HEADER}.");
    let _ = writeln!(s, "callbacks: {}", rows.len());
    let _ = writeln!(s, "fed: {fed}");
    let _ = writeln!(s, "agree: {agree}");
    let list = |s: &mut String, what: &str, names: &[String]| {
        let _ = writeln!(s, "{what}: {}", names.len());
        for n in names {
            let _ = writeln!(s, "  {n}");
        }
    };
    list(&mut s, "rlm not_shown, cause own demand", &own);
    list(
        &mut s,
        &format!("rlm not_shown, cause {}", ProvedCause::Arithmetic.name()),
        &arith,
    );
    list(
        &mut s,
        &format!("rlm bounded, cause {}", ProvedCause::Mismatch.name()),
        &mismatch,
    );
    list(
        &mut s,
        "rlm bounded, bound withdrawn by a later pass",
        &withdrawn,
    );
    let _ = writeln!(s, "unanalysable: {}", why.values().sum::<usize>());
    for (w, n) in &why {
        let _ = writeln!(s, "  {w}: {n}");
    }
    let _ = writeln!(
        s,
        "TooLarge: {}",
        errors.get("TooLarge").copied().unwrap_or(0)
    );
    for (e, n) in errors.iter().filter(|(e, _)| *e != "TooLarge") {
        let _ = writeln!(s, "error {e}: {n}");
    }
    let _ = writeln!(
        s,
        "skipped: {}",
        skipped.values().map(Vec::len).sum::<usize>()
    );
    for (c, names) in &skipped {
        let _ = writeln!(s, "  {c}: {}", names.join(", "));
    }
    let _ = writeln!(s, "not checked: {}", unchecked.values().sum::<usize>());
    for (c, n) in &unchecked {
        let _ = writeln!(s, "  {c}: {n}");
    }
    let assumed =
        assumed_agree.len() + assumed_not_shown.len() + assumed_other.values().sum::<usize>();
    if assumed > 0 {
        let _ = writeln!(
            s,
            "{ASSUMING_MONITORED_RATE} (not certified): {assumed} of the rows above refused for \
             their releases"
        );
        let _ = writeln!(s, "  agree: {}", assumed_agree.len());
        for n in &assumed_agree {
            let _ = writeln!(s, "    {n}");
        }
        let _ = writeln!(s, "  rlm not_shown: {}", assumed_not_shown.len());
        for n in &assumed_not_shown {
            let _ = writeln!(s, "    {n}");
        }
        for (k, n) in &assumed_other {
            let _ = writeln!(s, "  {k}: {n}");
        }
    }
    s
}

fn why_name(w: Why) -> &'static str {
    w.lean_name()
}

#[cfg(test)]
mod tests;
