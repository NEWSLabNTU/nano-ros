//! How each preemption level is realized on the port (S6).
//!
//! For every level and every scheduling dimension (urgency, activation,
//! deadline, budget, non-preemptive scope, placement) one outcome: realized
//! natively, backfilled by the executor, degraded with a reason, or not
//! requested. On a safety image, a degraded urgency, deadline or budget on a
//! core that runs a protected callback refuses the build: the bound the
//! analysis reports for that callback would rest on a construct the port does
//! not provide. Anywhere else a degradation is reported.
//!
//! The levels are the ones [`crate::levels::derive_levels`] banded; while the
//! runtime binds one rank per node, a level's members are nodes, and a
//! level's callbacks are every callback of its member nodes.
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    budget_request::{BudgetRequest, CallbackBudget},
    callback_record::{CallbackKind, M1, ReleaseKind},
    levels::LevelPlan,
    rtos_realizer::SchedCaps,
};

/// A scheduling dimension a level may ask the port for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dim {
    Urgency,
    Activation,
    Deadline,
    Budget,
    NonPreemptScope,
    Placement,
}

impl Dim {
    /// Every dimension, in report order.
    pub const ALL: [Dim; 6] = [
        Dim::Urgency,
        Dim::Activation,
        Dim::Deadline,
        Dim::Budget,
        Dim::NonPreemptScope,
        Dim::Placement,
    ];

    /// The dimension's report name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Dim::Urgency => "urgency",
            Dim::Activation => "activation",
            Dim::Deadline => "deadline",
            Dim::Budget => "budget",
            Dim::NonPreemptScope => "non-preempt-scope",
            Dim::Placement => "placement",
        }
    }
}

/// How the port answers one dimension of one level.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Outcome {
    /// A kernel or executor construct provides it as asked.
    Native { construct: String },
    /// The executor provides it in place of a kernel construct the port
    /// lacks; the analysis accounts for the difference.
    Backfill { mechanism: String },
    /// Not provided as asked: the guarantee is weaker, for `reason`.
    Degrade { reason: String },
    /// The level asks nothing of this dimension.
    NotRequested,
}

impl Outcome {
    fn native(s: impl Into<String>) -> Self {
        Outcome::Native {
            construct: s.into(),
        }
    }
    fn backfill(s: impl Into<String>) -> Self {
        Outcome::Backfill {
            mechanism: s.into(),
        }
    }
    fn degrade(s: impl Into<String>) -> Self {
        Outcome::Degrade { reason: s.into() }
    }
}

/// One callback of a level, as the realization reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelCallback {
    pub callback: String,
    pub kind: CallbackKind,
    pub release: ReleaseKind,
    /// The callback has a deadline (stated, or derived from its path).
    pub has_deadline: bool,
    pub budget: BudgetRequest,
    /// It states a deadline or runs a supervised path.
    pub protected: bool,
}

/// What [`realize`] reads about one level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelFacts {
    /// The core the level's task states or the derivation placed it on.
    pub core: Option<u32>,
    /// The level's index on its core, 0 the most urgent.
    pub level: usize,
    /// The level's kernel priority.
    pub priority: i64,
    /// Another level on the same core has the same kernel priority: the
    /// allocator ran out of the application pool, or the board has fewer
    /// priorities than levels, so the kernel cannot order the two.
    pub priority_shared: bool,
    /// The level asks for deadline order among its members. Nothing asks
    /// yet: fixed priority, checked by the analysis, is the only order.
    pub deadline_order: bool,
    /// Every mutually exclusive group in the level is kept apart by the
    /// shared level alone: each group lies in one level on one core, and the
    /// executor lock is held per callback.
    pub group_exclusion_kept: bool,
    pub callbacks: Vec<LevelCallback>,
}

/// One level's outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LevelRealization {
    pub core: Option<u32>,
    pub level: usize,
    pub priority: i64,
    pub outcomes: BTreeMap<Dim, Outcome>,
}

/// A degraded dimension the realization reports, or refuses the build on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RealizationFinding {
    /// The core the level is realized on: its stated core when placement is
    /// native, else the boot core (`None`).
    pub core: Option<u32>,
    pub level: usize,
    pub dim: Dim,
    pub reason: String,
    /// The protected callbacks on that core whose bound the degradation
    /// undermines; empty for a report.
    pub protected: Vec<String>,
}

/// The realization of every level (M6).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Realization {
    pub levels: Vec<LevelRealization>,
    /// Safety-image refusals: the build stops on any of these.
    pub refusals: Vec<RealizationFinding>,
    /// Every other degradation, reported.
    pub reports: Vec<RealizationFinding>,
}

/// One outcome per dimension for each level, and the refusal on a safety
/// image (`safety`: some path of the image carries `supervise:`).
#[must_use]
pub fn realize(levels: &[LevelFacts], caps: &SchedCaps, safety: bool) -> Realization {
    let mut out = Realization::default();
    for facts in levels {
        let outcomes = Dim::ALL
            .iter()
            .map(|&d| (d, outcome(d, facts, caps)))
            .collect();
        out.levels.push(LevelRealization {
            core: facts.core,
            level: facts.level,
            priority: facts.priority,
            outcomes,
        });
    }

    // The analysis reads the REALIZED core: a level whose placement is not
    // native runs on the boot core.
    let realized_core = |r: &LevelRealization| match r.outcomes.get(&Dim::Placement) {
        Some(Outcome::Native { .. }) => r.core,
        _ => None,
    };
    let mut protected_on: BTreeMap<Option<u32>, BTreeSet<String>> = BTreeMap::new();
    for (facts, r) in levels.iter().zip(&out.levels) {
        protected_on.entry(realized_core(r)).or_default().extend(
            facts
                .callbacks
                .iter()
                .filter(|c| c.protected)
                .map(|c| c.callback.clone()),
        );
    }
    let mut refusals = Vec::new();
    let mut reports = Vec::new();
    for r in &out.levels {
        let core = realized_core(r);
        for (&dim, o) in &r.outcomes {
            let Outcome::Degrade { reason } = o else {
                continue;
            };
            let protected: Vec<String> = protected_on
                .get(&core)
                .map(|s| s.iter().cloned().collect())
                .unwrap_or_default();
            let bound_dim = matches!(dim, Dim::Urgency | Dim::Deadline | Dim::Budget);
            if safety && bound_dim && !protected.is_empty() {
                refusals.push(RealizationFinding {
                    core,
                    level: r.level,
                    dim,
                    reason: reason.clone(),
                    protected,
                });
            } else {
                reports.push(RealizationFinding {
                    core,
                    level: r.level,
                    dim,
                    reason: reason.clone(),
                    protected: Vec::new(),
                });
            }
        }
    }
    out.refusals = refusals;
    out.reports = reports;
    out
}

/// One dimension of one level.
fn outcome(dim: Dim, f: &LevelFacts, caps: &SchedCaps) -> Outcome {
    match dim {
        // S6.R1. A level the allocator refused has no derived task, so it
        // never reaches here.
        Dim::Urgency => {
            if f.priority_shared {
                Outcome::degrade("levels share a kernel priority")
            } else {
                Outcome::native(format!("kernel priority {}", f.priority))
            }
        }
        // S6.R2.
        Dim::Activation => {
            if f.callbacks
                .iter()
                .any(|c| c.release == ReleaseKind::Sporadic)
            {
                Outcome::degrade("minimum inter-arrival monitored, not enforced")
            } else if f.callbacks.iter().any(|c| c.kind == CallbackKind::Timer) {
                Outcome::native("timer")
            } else {
                Outcome::NotRequested
            }
        }
        // S6.R3.
        Dim::Deadline => {
            if !f.callbacks.iter().any(|c| c.has_deadline) {
                Outcome::NotRequested
            } else if !f.deadline_order {
                Outcome::native("fixed priority, checked by the response-time analysis")
            } else if caps.edf {
                Outcome::native("EDF")
            } else {
                Outcome::degrade("deadline order not realized")
            }
        }
        // S6.R4.
        Dim::Budget => {
            let reserve = f
                .callbacks
                .iter()
                .any(|c| matches!(c.budget, BudgetRequest::Reserve { .. }));
            let enforce = f
                .callbacks
                .iter()
                .any(|c| matches!(c.budget, BudgetRequest::Enforce { .. }));
            if reserve && caps.reservation {
                Outcome::native("kernel reservation")
            } else if reserve {
                Outcome::backfill("executor budget accounting")
            } else if enforce {
                Outcome::backfill("per-release overrun check")
            } else {
                Outcome::NotRequested
            }
        }
        // S6.R5 and S6.R6.
        Dim::NonPreemptScope => {
            if f.callbacks.len() < 2 {
                Outcome::NotRequested
            } else if !f.group_exclusion_kept {
                Outcome::degrade("group exclusion not kept: blocking is a pass")
            } else {
                Outcome::native("one worker per level: a started callback runs to completion")
            }
        }
        // S6.R7.
        Dim::Placement => match (f.core, caps.affinity, caps.n_cores) {
            (None, _, _) => Outcome::NotRequested,
            (Some(_), false, _) => Outcome::degrade("placement not realized"),
            (Some(_), true, None) => Outcome::degrade("core count unknown"),
            (Some(k), true, Some(n)) if k < u32::from(n) => {
                Outcome::native(format!("affinity mask, core {k}"))
            }
            (Some(k), true, Some(n)) => {
                Outcome::degrade(format!("core {k} is not one of the image's {n} cores"))
            }
        },
    }
}

/// The facts of every derived level, from the levels S5 banded, the callback
/// records, the budget requests and the protected callbacks.
#[must_use]
pub fn level_facts(
    plans: &[LevelPlan],
    m1: &M1,
    budgets: &[CallbackBudget],
    protected: &BTreeSet<String>,
) -> Vec<LevelFacts> {
    let budget: BTreeMap<&str, BudgetRequest> = budgets
        .iter()
        .map(|b| (b.callback.as_str(), b.request))
        .collect();
    let mut out = Vec::new();
    for plan in plans {
        let mut at_priority: BTreeMap<i64, usize> = BTreeMap::new();
        for level in &plan.levels {
            *at_priority.entry(level.priority).or_default() += 1;
        }
        for level in &plan.levels {
            let nodes: BTreeSet<&str> = level.members.iter().map(|m| m.node.as_str()).collect();
            let callbacks = m1
                .callbacks
                .iter()
                .filter(|r| nodes.contains(r.node.as_str()))
                .map(|r| LevelCallback {
                    callback: r.callback.clone(),
                    kind: r.kind,
                    release: r.release,
                    has_deadline: r.deadline_us.is_some(),
                    budget: budget
                        .get(r.callback.as_str())
                        .copied()
                        .unwrap_or(BudgetRequest::None),
                    protected: protected.contains(&r.callback),
                })
                .collect();
            out.push(LevelFacts {
                core: plan.core,
                level: level.index,
                priority: level.priority,
                priority_shared: at_priority[&level.priority] > 1,
                deadline_order: false,
                // While the runtime binds one rank per node, every callback
                // group lies inside one node, so in one level on one core;
                // every shipped runner holds the executor lock per callback.
                group_exclusion_kept: true,
                callbacks,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(edf: bool, reservation: bool, affinity: bool, n_cores: Option<u16>) -> SchedCaps {
        SchedCaps {
            edf,
            reservation,
            preempt_threshold: false,
            affinity,
            n_cores,
            n_priorities: 32,
            low_number_is_high: true,
            same_core_lock_handoff: false,
        }
    }

    fn cb(name: &str, kind: CallbackKind, release: ReleaseKind) -> LevelCallback {
        LevelCallback {
            callback: name.to_string(),
            kind,
            release,
            has_deadline: false,
            budget: BudgetRequest::None,
            protected: false,
        }
    }

    fn level(core: Option<u32>, callbacks: Vec<LevelCallback>) -> LevelFacts {
        LevelFacts {
            core,
            level: 0,
            priority: 5,
            priority_shared: false,
            deadline_order: false,
            group_exclusion_kept: true,
            callbacks,
        }
    }

    fn one(f: &LevelFacts, caps: &SchedCaps, d: Dim) -> Outcome {
        realize(std::slice::from_ref(f), caps, false).levels[0].outcomes[&d].clone()
    }

    /// Every level answers every dimension exactly once (L6.1).
    #[test]
    fn every_dimension_of_every_level_has_one_outcome() {
        let f = level(
            None,
            vec![cb("t", CallbackKind::Timer, ReleaseKind::Periodic)],
        );
        let r = realize(&[f.clone(), f], &caps(false, false, false, None), false);
        assert_eq!(r.levels.len(), 2);
        for l in &r.levels {
            assert_eq!(
                l.outcomes.keys().copied().collect::<Vec<_>>(),
                Dim::ALL.to_vec()
            );
        }
    }

    #[test]
    fn urgency_is_native_unless_the_priority_is_shared() {
        let mut f = level(None, vec![]);
        let c = caps(false, false, false, None);
        assert_eq!(
            one(&f, &c, Dim::Urgency),
            Outcome::native("kernel priority 5")
        );
        f.priority_shared = true;
        assert!(matches!(one(&f, &c, Dim::Urgency), Outcome::Degrade { .. }));
    }

    #[test]
    fn activation_by_release() {
        let c = caps(false, false, false, None);
        let timer = level(
            None,
            vec![cb("t", CallbackKind::Timer, ReleaseKind::Periodic)],
        );
        assert_eq!(one(&timer, &c, Dim::Activation), Outcome::native("timer"));
        let mut mixed = timer.clone();
        mixed
            .callbacks
            .push(cb("s", CallbackKind::Subscription, ReleaseKind::Sporadic));
        assert_eq!(
            one(&mixed, &c, Dim::Activation),
            Outcome::degrade("minimum inter-arrival monitored, not enforced")
        );
        let event = level(
            None,
            vec![cb("s", CallbackKind::Subscription, ReleaseKind::Served)],
        );
        assert_eq!(one(&event, &c, Dim::Activation), Outcome::NotRequested);
    }

    /// A deadline met by fixed priority and checked by the analysis is
    /// native on every port (L6.2); only an asked-for deadline order needs EDF.
    #[test]
    fn deadline_is_native_by_fixed_priority_and_needs_edf_only_for_deadline_order() {
        let mut t = cb("t", CallbackKind::Timer, ReleaseKind::Periodic);
        let none = level(None, vec![t.clone()]);
        let no_edf = caps(false, false, false, None);
        assert_eq!(one(&none, &no_edf, Dim::Deadline), Outcome::NotRequested);
        t.has_deadline = true;
        let mut f = level(None, vec![t]);
        assert!(matches!(
            one(&f, &no_edf, Dim::Deadline),
            Outcome::Native { .. }
        ));
        f.deadline_order = true;
        assert_eq!(
            one(&f, &no_edf, Dim::Deadline),
            Outcome::degrade("deadline order not realized")
        );
        assert_eq!(
            one(&f, &caps(true, false, false, None), Dim::Deadline),
            Outcome::native("EDF")
        );
    }

    #[test]
    fn budget_by_request_and_reservation() {
        let mut served = cb("s", CallbackKind::Subscription, ReleaseKind::Served);
        served.budget = BudgetRequest::Reserve {
            q_us: 1_000,
            p_us: 10_000,
        };
        let mut enforced = cb("t", CallbackKind::Timer, ReleaseKind::Periodic);
        enforced.budget = BudgetRequest::Enforce { c_us: 500 };
        let reserve = level(None, vec![served, enforced.clone()]);
        assert_eq!(
            one(&reserve, &caps(false, true, false, None), Dim::Budget),
            Outcome::native("kernel reservation")
        );
        assert_eq!(
            one(&reserve, &caps(false, false, false, None), Dim::Budget),
            Outcome::backfill("executor budget accounting")
        );
        let enforce = level(None, vec![enforced]);
        assert_eq!(
            one(&enforce, &caps(false, true, false, None), Dim::Budget),
            Outcome::backfill("per-release overrun check")
        );
        let none = level(
            None,
            vec![cb("t", CallbackKind::Timer, ReleaseKind::Periodic)],
        );
        assert_eq!(
            one(&none, &caps(false, true, false, None), Dim::Budget),
            Outcome::NotRequested
        );
    }

    #[test]
    fn non_preempt_scope_is_the_shared_worker() {
        let c = caps(false, false, false, None);
        let single = level(
            None,
            vec![cb("t", CallbackKind::Timer, ReleaseKind::Periodic)],
        );
        assert_eq!(
            one(&single, &c, Dim::NonPreemptScope),
            Outcome::NotRequested
        );
        let mut pair = single.clone();
        pair.callbacks
            .push(cb("u", CallbackKind::Timer, ReleaseKind::Periodic));
        assert!(matches!(
            one(&pair, &c, Dim::NonPreemptScope),
            Outcome::Native { .. }
        ));
        pair.group_exclusion_kept = false;
        assert_eq!(
            one(&pair, &c, Dim::NonPreemptScope),
            Outcome::degrade("group exclusion not kept: blocking is a pass")
        );
    }

    #[test]
    fn placement_by_affinity_and_core_count() {
        let unplaced = level(None, vec![]);
        assert_eq!(
            one(
                &unplaced,
                &caps(false, false, true, Some(2)),
                Dim::Placement
            ),
            Outcome::NotRequested
        );
        let placed = level(Some(1), vec![]);
        assert_eq!(
            one(&placed, &caps(false, false, false, Some(2)), Dim::Placement),
            Outcome::degrade("placement not realized")
        );
        assert_eq!(
            one(&placed, &caps(false, false, true, None), Dim::Placement),
            Outcome::degrade("core count unknown")
        );
        assert_eq!(
            one(&placed, &caps(false, false, true, Some(2)), Dim::Placement),
            Outcome::native("affinity mask, core 1")
        );
        assert!(matches!(
            one(&placed, &caps(false, false, true, Some(1)), Dim::Placement),
            Outcome::Degrade { .. }
        ));
    }

    /// S6.R8: a degraded bound dimension refuses a safety image only on the
    /// core of a protected callback; elsewhere, and on any other image, it is
    /// reported.
    #[test]
    fn a_safety_refusal_is_scoped_to_the_protected_core() {
        let c = caps(false, false, true, Some(2));
        let mut guarded = cb("guarded", CallbackKind::Timer, ReleaseKind::Periodic);
        guarded.protected = true;
        let mut shared = level(
            Some(0),
            vec![cb("x", CallbackKind::Timer, ReleaseKind::Periodic)],
        );
        shared.priority_shared = true;
        shared.level = 1;
        let protected_level = level(Some(0), vec![guarded]);
        let mut other_core = shared.clone();
        other_core.core = Some(1);

        let r = realize(&[protected_level.clone(), shared.clone()], &c, true);
        assert_eq!(r.refusals.len(), 1, "{r:?}");
        assert_eq!(r.refusals[0].dim, Dim::Urgency);
        assert_eq!(r.refusals[0].protected, ["guarded"]);

        let r = realize(&[protected_level.clone(), other_core], &c, true);
        assert!(r.refusals.is_empty(), "{r:?}");
        assert_eq!(r.reports.len(), 1);

        let r = realize(&[protected_level, shared], &c, false);
        assert!(r.refusals.is_empty());
        assert_eq!(r.reports.len(), 1);
    }

    /// Under a placement that is not native every level runs on the boot
    /// core, so a degradation on a level stated for another core still
    /// shares the protected callback's core.
    #[test]
    fn a_degraded_placement_puts_every_level_on_the_boot_core() {
        let c = caps(false, false, false, Some(2));
        let mut guarded = cb("guarded", CallbackKind::Timer, ReleaseKind::Periodic);
        guarded.protected = true;
        let protected_level = level(Some(0), vec![guarded]);
        let mut shared = level(
            Some(1),
            vec![cb("x", CallbackKind::Timer, ReleaseKind::Periodic)],
        );
        shared.priority_shared = true;
        let r = realize(&[protected_level, shared], &c, true);
        assert_eq!(r.refusals.len(), 1, "{r:?}");
        assert_eq!(r.refusals[0].core, None);
        // Placement itself is not a bound dimension: reported, not refused.
        assert!(r.reports.iter().all(|f| f.dim == Dim::Placement));
    }
}

#[cfg(test)]
mod facts_tests {
    use super::*;
    use crate::levels::{Level, LevelMember, LevelMethod};

    fn lvl(index: usize, priority: i64, node: &str) -> Level {
        Level {
            index,
            priority,
            threshold: 0,
            members: vec![LevelMember {
                node: node.to_string(),
                groups: Vec::new(),
                rank: 0,
                priority,
                sched_task: None,
            }],
            sched_tasks: Vec::new(),
            best_effort: Vec::new(),
        }
    }

    fn plan(core: Option<u32>, levels: Vec<Level>) -> LevelPlan {
        LevelPlan {
            core,
            max_levels: 8,
            cap_source: "platform",
            method: LevelMethod::PerRank,
            levels,
            degradations: Vec::new(),
        }
    }

    /// Two levels on one core at one kernel priority share it; the same
    /// priority on another core is not shared.
    #[test]
    fn a_priority_is_shared_only_within_a_core() {
        let m1 = M1::default();
        let facts = level_facts(
            &[
                plan(
                    Some(0),
                    vec![lvl(0, 3, "/a"), lvl(1, 3, "/b"), lvl(2, 4, "/c")],
                ),
                plan(Some(1), vec![lvl(0, 4, "/d")]),
            ],
            &m1,
            &[],
            &BTreeSet::new(),
        );
        let shared: Vec<(Option<u32>, usize, bool)> = facts
            .iter()
            .map(|f| (f.core, f.level, f.priority_shared))
            .collect();
        assert_eq!(
            shared,
            [
                (Some(0), 0, true),
                (Some(0), 1, true),
                (Some(0), 2, false),
                (Some(1), 0, false)
            ]
        );
    }
}
