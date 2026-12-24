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
//! callback's cost is `C + overheads + own`: rlm also charges its own
//! released work on its finish, which is stricter than the analysis. The
//! check reads the busy period's length and each job's start and finish as
//! the analysis computed them.
//!
//! Nothing here changes a verdict.

use super::{
    Arrival, Core, Load, Outcome, Service, Suspension, Task, Verdict, finish_after, holder_level,
    response_bound,
};
use crate::rta_check::{Answer, CheckError, CoreFacts, Found, Origin, TaskFacts, Why, answer};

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
/// A load that preempts the callback but does not delay its start: no rlm
/// level selects it.
pub(super) const SKIP_SYNTHESISED: &str = "synthesised load";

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
}

impl ProvedCause {
    fn name(self) -> &'static str {
        match self {
            Self::OwnDemand => "own demand",
            Self::Arithmetic => "arithmetic",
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
    pub check: ProvedCheck,
    /// Why rlm did not show the bound, when it did not.
    pub cause: Option<ProvedCause>,
    /// The bound checked, from the nominal release.
    pub r_us: Option<u64>,
    /// On a row rlm did not show and that charges own work: the bound with
    /// that work charged on each job's finish too (`R'`), which rlm was
    /// asked to show in its place.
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
    pub before_suspends: &'a [Option<bool>],
    /// For each preempting load, its index in `before`.
    pub preempt_of: &'a [Option<usize>],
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
    found: Found,
    r: u64,
    arrival: Arrival,
    c: u64,
    own: u64,
    /// The loads that preempt the callback once it runs.
    preempt: Vec<Load>,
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
    // the analysis charged.
    let aligned = t.before_suspends.len() == t.before.len()
        && t.preempt_of.iter().flatten().all(|k| *k < t.before.len());
    debug_assert!(
        aligned,
        "the proved check's load bookkeeping is out of step"
    );
    if !aligned {
        return Claim::NotChecked(NOT_CHECKED_MISALIGNED);
    }
    let mut urgent = vec![false; t.before.len()];
    for k in t.preempt_of {
        match k {
            Some(k) => urgent[*k] = true,
            None => return Claim::Skipped(SKIP_SYNTHESISED),
        }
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
    let mut tasks = vec![TaskFacts {
        task: crate::rta_check::Task {
            level: OWN,
            rank: 1,
            threshold: OWN,
            cost: t.c + t.own,
            period: arrival.period_us,
            jitter: arrival.jitter_us,
        },
        budgeted: Some(budgeted),
        suspends: Some(me_suspends),
        waits: Some(false),
        bursts: Some(me.bursts),
    }];
    for ((l, u), s) in t.before.iter().zip(&urgent).zip(t.before_suspends) {
        let (level, threshold) = if *u { (URGENT, URGENT) } else { (OWN, OWN) };
        tasks.push(TaskFacts {
            task: crate::rta_check::Task {
                level,
                rank: 0,
                threshold,
                cost: l.c,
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
    }
    let slot = Some((0..tasks.len() as u64).collect());
    Claim::Direct(Box::new(DirectClaim {
        facts: CoreFacts {
            tasks,
            locks: Some(t.locks),
            tail: Some(t.tail),
            slot,
        },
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
    }))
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

/// Check one mapped claim: the answer, why a bound was not shown, and `R'`.
fn check(d: &DirectClaim) -> (ProvedCheck, Option<ProvedCause>, Option<u64>) {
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
        check: ProvedCheck::NotChecked(NOT_CHECKED_NO_BOUND),
        cause: None,
        r_us: None,
        r_own_us: None,
    };
    match claim {
        Claim::NotChecked(why) => row.check = ProvedCheck::NotChecked(why),
        Claim::Skipped(why) => row.check = ProvedCheck::Skipped(why),
        Claim::Direct(d) => {
            let (check, cause, r_own) = check(&d);
            row.check = check;
            row.cause = cause;
            row.r_us = Some(d.r);
            row.r_own_us = r_own;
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
    let mut rlm_only: Vec<String> = Vec::new();
    let mut why: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut errors: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped: BTreeMap<&'static str, Vec<&str>> = BTreeMap::new();
    let mut unchecked: BTreeMap<&'static str, usize> = BTreeMap::new();
    for r in rows {
        match &r.check {
            ProvedCheck::Answered(a) => {
                fed += 1;
                match (a, r.bounded) {
                    (Answer::Bounded, true) | (Answer::NotShown, false) => agree += 1,
                    (Answer::Bounded, false) => rlm_only.push(r.callback.clone()),
                    (Answer::NotShown, true) => {
                        let gap = r.own_gap().map(|g| format!(" (R' - R = {g})"));
                        let line = format!("{}{}", r.callback, gap.unwrap_or_default());
                        match r.cause.unwrap_or(ProvedCause::Arithmetic) {
                            ProvedCause::OwnDemand => own.push(line),
                            ProvedCause::Arithmetic => arith.push(line),
                        }
                    }
                    (Answer::Unanalysable(w), _) => *why.entry(why_name(*w)).or_default() += 1,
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
    list(
        &mut s,
        "analysis bounded, rlm not_shown, cause own demand",
        &own,
    );
    list(
        &mut s,
        &format!(
            "analysis bounded, rlm not_shown, cause {}",
            ProvedCause::Arithmetic.name()
        ),
        &arith,
    );
    list(&mut s, "rlm bounded, analysis has no bound", &rlm_only);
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
    s
}

fn why_name(w: Why) -> &'static str {
    w.lean_name()
}

#[cfg(test)]
mod tests;
