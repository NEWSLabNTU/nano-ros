//! Core placement on a multicore target, gated by the response-time analysis.
//!
//! The rule: the units no author placed are taken most urgent first, at equal
//! urgency largest utilisation first, then by name. Each tries the cores from
//! least to most utilised and goes to the first one where the analysis still
//! passes for everything already on that core and for the unit itself. A unit
//! no core accepts is reported as "no placement found", with each core's
//! reason, so an integrator can pin it by hand. The heuristic is not complete:
//! a unit it cannot place may still have a placement.
//!
//! Utilisation alone is not enough. A packing that keeps every core under one
//! processor can still leave a callback past its deadline, because a callback
//! that runs to completion blocks a more urgent one of its level, and
//! interference depends on the periods, not only on the totals.
//!
//! A unit is a node: the runtime binds one rank per node, so a node's
//! callbacks run on one core. A mutually exclusive group lies inside one node
//! today, so it is never split. Authored placements are not units: they are
//! already on their cores, so they count toward each core's load and the
//! analysis sees them. If a mutually exclusive group ever spans nodes, the unit
//! becomes the group; the model cannot state one today (no group membership
//! across nodes), so there is nothing to guard yet.

use std::collections::BTreeMap;

/// One node to place.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unit {
    pub name: String,
    /// Urgency, 0 the most urgent.
    pub urgency: usize,
    /// Σ C/T over its analysable callbacks.
    pub utilisation: f64,
}

/// Why a core refused a unit.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CoreRefusal {
    pub core: u32,
    pub reason: String,
}

/// The outcome of [`place`].
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Placement {
    /// The core of every unit placed.
    pub cores: BTreeMap<String, u32>,
    /// The units no core accepted, each with every core's reason.
    pub not_found: Vec<(String, Vec<CoreRefusal>)>,
}

/// Place `units` on `n_cores` cores. `load` is each core's utilisation from
/// work already on it (authored placements). `accepts(core, members)` runs the
/// analysis for that core with `members`, the units already placed there plus
/// the candidate, last, and says why it fails.
pub(crate) fn place(
    mut units: Vec<Unit>,
    n_cores: u32,
    mut load: Vec<f64>,
    mut accepts: impl FnMut(u32, &[&str]) -> Result<(), String>,
) -> Placement {
    load.resize(n_cores as usize, 0.0);
    units.sort_by(|a, b| {
        a.urgency
            .cmp(&b.urgency)
            .then_with(|| {
                b.utilisation
                    .partial_cmp(&a.utilisation)
                    .unwrap_or(core::cmp::Ordering::Equal)
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut on: Vec<Vec<String>> = vec![Vec::new(); n_cores as usize];
    let mut out = Placement::default();
    for u in units {
        let mut order: Vec<u32> = (0..n_cores).collect();
        order.sort_by(|a, b| {
            load[*a as usize]
                .partial_cmp(&load[*b as usize])
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| a.cmp(b))
        });
        let mut refusals = Vec::new();
        let mut placed = false;
        for core in order {
            let mut members: Vec<&str> = on[core as usize].iter().map(String::as_str).collect();
            members.push(&u.name);
            match accepts(core, &members) {
                Ok(()) => {
                    on[core as usize].push(u.name.clone());
                    load[core as usize] += u.utilisation;
                    out.cores.insert(u.name.clone(), core);
                    placed = true;
                    break;
                }
                Err(reason) => refusals.push(CoreRefusal { core, reason }),
            }
        }
        if !placed {
            refusals.sort_by_key(|r| r.core);
            out.not_found.push((u.name, refusals));
        }
    }
    out
}

/// The core facts the analysis-gated placement reads besides the units.
pub(crate) struct Analysis<'a> {
    pub m1: &'a [crate::callback_record::CallbackRecord],
    pub max_levels: u16,
    pub cap_source: &'static str,
    pub low_number_is_high: bool,
    pub time_slicing: bool,
    pub ranked_priorities: &'a [i64],
    /// A served callback's budget is the kernel's own server (S6.R4).
    pub budget_native: bool,
    /// Whether the image's RMW makes an arrival wait one more pass
    /// ([`crate::derive::ImageFacts::arrival_waits_a_pass`]); `None` when it is
    /// not known, which every verdict then reports as a gap.
    pub slot_rmw: Option<bool>,
    /// The kernel's facts, from the board's timing profile
    /// ([`crate::derive::ImageFacts::timing`]); each unstated term is a gap
    /// on every verdict.
    pub overheads: crate::rta::Overheads,
    /// The locks and tasks the image's RMW states
    /// ([`crate::derive::ImageFacts::rmw_locks`],
    /// [`crate::derive::ImageFacts::rmw_tasks`]); each unstated part is a
    /// gap on every verdict.
    pub rmw: crate::rta::RmwFacts<'a>,
    /// What each node's code set on its executor
    /// ([`crate::derive::ImageFacts::executors`]); a level nobody states is a
    /// gap on its verdicts.
    pub executors: Option<&'a crate::rta::ExecutorFacts>,
    /// The cost of each node's pass-tail pieces
    /// ([`crate::rta::tail_pieces`]); a piece it does not list is unstated.
    pub tail: &'a [crate::rta::TailPiece],
    /// The contract monitors' reaction hook ([`crate::rta::reaction_hook`]).
    pub reaction_hook: &'a crate::rta::ReactionHook,
}

/// What [`place_by_analysis`] decided: each placed node's core, and the
/// reports.
#[derive(Debug, Default)]
pub(crate) struct Placed {
    pub cores: BTreeMap<String, u32>,
    pub degradations: Vec<crate::rtos_realizer::Degradation>,
}

/// RFC-0150 S2.R13: place the free nodes on `n_cores` cores, accepting a core
/// only when the response-time analysis of its levels finds no miss.
/// `pinned` are the authored sched tasks with their authored core; one with
/// no core can run anywhere, so every trial sees it.
///
/// Nothing is placed, and the reason is reported, when a free node has a
/// callback the analysis cannot bound: a placement over a taskset it cannot
/// see would be a guess.
pub(crate) fn place_by_analysis(
    free: &[crate::levels::LevelNode],
    pinned: &[(Option<u32>, crate::levels::PinnedBand)],
    n_cores: u32,
    a: &Analysis<'_>,
) -> Placed {
    use crate::{callback_record::ReleaseKind, rtos_realizer::Degradation};
    let mut out = Placed::default();
    let report = |reason: String| Degradation {
        node: "<system>".to_string(),
        dim: "placement",
        reason,
    };

    // Each node's utilisation, and the first callback it cannot bound.
    let util = |node: &str| -> Result<f64, String> {
        let mut u = 0.0;
        for r in a.m1.iter().filter(|r| r.node == node) {
            let (c, t) = match r.release {
                ReleaseKind::OneShot => continue,
                ReleaseKind::Periodic | ReleaseKind::Sporadic => (r.exec_us, r.period_us),
                ReleaseKind::Served => (r.budget_us, r.budget_period_us),
                ReleaseKind::Unanalysable => (None, None),
            };
            match (c, t, r.deadline_us, r.exec_us) {
                (Some(c), Some(t), Some(_), Some(_)) if t > 0 => u += c as f64 / t as f64,
                _ => return Err(r.callback.clone()),
            }
        }
        Ok(u)
    };
    let mut units = Vec::new();
    let mut unbounded = Vec::new();
    // Urgency: the distinct priorities, most urgent first.
    let mut prios: Vec<i64> = free.iter().map(|n| n.priority).collect();
    prios.sort_unstable();
    prios.dedup();
    if !a.low_number_is_high {
        prios.reverse();
    }
    for n in free {
        match util(&n.node) {
            Ok(utilisation) => units.push(Unit {
                name: n.node.clone(),
                urgency: prios.iter().position(|p| *p == n.priority).unwrap_or(0),
                utilisation,
            }),
            Err(cb) => unbounded.push(cb),
        }
    }
    if !unbounded.is_empty() {
        out.degradations.push(report(format!(
            "core placement is not derived: the analysis cannot bound {} (no C, period or \
             deadline), so a placement would be a guess; pin the nodes by hand",
            unbounded.join(", ")
        )));
        return out;
    }

    // Authored work already on each core. Only the ORDER of the cores reads
    // this; an unbounded pinned member adds nothing here, and the analysis
    // below refuses every candidate it interferes with.
    let mut load = vec![0.0; n_cores as usize];
    for (core, band) in pinned {
        if let Some(c) = core.filter(|c| *c < n_cores) {
            for m in &band.members {
                load[c as usize] += util(&m.node).unwrap_or(0.0);
            }
        }
    }
    let floating = pinned.iter().any(|(c, _)| c.is_none());
    // A callback's node, to tell whose verdicts a trial judges.
    let node_of: BTreeMap<&str, &str> =
        a.m1.iter()
            .map(|r| (r.callback.as_str(), r.node.as_str()))
            .collect();
    // A callback served by a stated budget whose own release is not stated:
    // its load on the other callbacks is bounded (k·Q + C), so a trial can
    // judge THEM; its own response is not, because its jobs can queue. That
    // is a gap of this placement, not a reason to refuse the core.
    // #6445: #6421 made that own verdict Unanalysable, which left every image
    // with such a callback with no placement.
    let served_unstated: std::collections::BTreeSet<&str> =
        a.m1.iter()
            .filter(|r| {
                // Only a budget the server can be, 0 < Q <= P: a bad one
                // is refused as before, and so is a server that is not
                // schedulable (a miss, not this gap).
                r.release == ReleaseKind::Served
                    && r.period_us.is_none()
                    && matches!(
                        (r.budget_us, r.budget_period_us),
                        (Some(q), Some(p)) if q > 0 && q <= p
                    )
            })
            .map(|r| r.callback.as_str())
            .collect();
    // The gaps of every trial (for a unit no core accepts) and of the
    // accepted ones (for the placement made).
    let mut tried_gaps: std::collections::BTreeSet<crate::rta::Gap> = Default::default();
    let mut accepted_gaps: std::collections::BTreeSet<crate::rta::Gap> = Default::default();
    // #6310: a Meets close to its limit, by the headroom of the C behind it.
    let mut accepted_tight: std::collections::BTreeSet<String> = Default::default();
    // Per core: whether the trial it last accepted had no bounded verdict.
    let mut accepted_unbounded: BTreeMap<u32, bool> = BTreeMap::new();
    let floating_gap = crate::rta::Gap {
        dim: "floating-work",
        reason: "authored work with no core runs on every core here, as interference; its \
                 migration cost and the global queue's order are not stated, and its own \
                 response is not bounded by one core's analysis"
            .to_string(),
    };
    let p = place(units, n_cores, load, |core, members| {
        let level_nodes: Vec<crate::levels::LevelNode> = free
            .iter()
            .filter(|n| members.contains(&n.node.as_str()))
            .cloned()
            .collect();
        let bands: Vec<crate::levels::PinnedBand> = pinned
            .iter()
            .filter(|(c, _)| c.is_none() || *c == Some(core))
            .map(|(_, b)| b.clone())
            .collect();
        let plan = crate::levels::derive_levels(&crate::levels::LevelInput {
            core: Some(core),
            floating_interference: floating,
            free: &level_nodes,
            pinned: &bands,
            callback_records: a.m1,
            max_levels: a.max_levels,
            cap_source: a.cap_source,
            low_number_is_high: a.low_number_is_high,
            time_slicing: a.time_slicing,
            ranked_priorities: a.ranked_priorities,
            budget_native: a.budget_native,
        });
        let mut input = crate::rta::core_from_levels(
            &plan,
            a.m1,
            &|_| a.budget_native,
            a.slot_rmw,
            a.overheads.clone(),
        );
        // A release can come from another core: its IPI is a gap.
        input.spans_cores = n_cores > 1;
        a.rmw.apply(&mut input, a.m1);
        crate::rta::apply_executor_facts(&mut input, a.m1, a.executors);
        // GitHub #7443 -- what leaves every callback of an executor without a
        // bound does so on any core, so it says nothing about this one. The
        // trial compares cores without it; the image's own verdicts have it.
        let held = std::mem::take(&mut input.pass_unbounded);
        if !held.is_empty()
            && let Some(facts) = input.pass_facts.as_mut()
        {
            for t in &input.tasks {
                facts.entry(t.level).or_insert_with(|| held.join("; "));
            }
        }
        crate::rta::apply_tail_costs(&mut input, a.tail);
        // GitHub #6852: a known optimism. A trial charges no session drain:
        // neither the drain's load and blocking (`rta::charge_drain`) nor the
        // release jitter it adds to an input fed off the boot level. Both
        // depend on the fixed point over the whole image's arrivals, which a
        // per-core trial does not run, and on who drives the sessions, which
        // `Analysis` does not carry. So a trial may accept a core that the
        // fixed point then finds missing; the fixed point's verdicts, not the
        // trial's, are the image's.
        crate::rta::apply_reaction_hook(&mut input, a.reaction_hook);
        let verdicts = crate::rta::analyse(&input);
        // Judged: the trial's free nodes and the work pinned to THIS core.
        // Floating work only interferes here: a task that migrates is not
        // bounded by one core's analysis, and its miss would refuse a core
        // for a reason that is not the candidate's.
        let judged = |callback: &str| {
            node_of.get(callback).is_some_and(|n| {
                members.contains(n)
                    || pinned
                        .iter()
                        .any(|(c, b)| *c == Some(core) && b.members.iter().any(|m| m.node == *n))
            })
        };
        // A judged callback the analysis cannot bound refuses the core as a
        // miss does: "no miss found" over an unbounded interferer is no answer.
        let refusals: Vec<String> = verdicts
            .iter()
            .filter(|v| judged(&v.callback))
            .filter_map(|v| match &v.outcome {
                crate::rta::Outcome::Misses { why, .. } => Some(format!("`{}`: {why}", v.callback)),
                crate::rta::Outcome::Unbounded { .. }
                    if served_unstated.contains(v.callback.as_str()) =>
                {
                    None
                }
                // GitHub #6456: a callback that holds, or is blocked by, an RMW
                // lock across a socket write is refused on every core alike,
                // so it says nothing about this one. Refusing the core would
                // leave every image on such an RMW with no placement; its
                // verdict stays refused and its gap is carried below.
                // The gap that carries the refusal's construct names it: a
                // verdict refused on something else keeps refusing the core.
                crate::rta::Outcome::Refused { construct, .. }
                    if v.gaps
                        .iter()
                        .any(|g| g.dim == "rmw-lock-io" && g.reason == *construct) =>
                {
                    None
                }
                o @ (crate::rta::Outcome::Unbounded { .. }
                | crate::rta::Outcome::Refused { .. }) => Some(format!(
                    "`{}`: not bounded: {}",
                    v.callback,
                    o.no_bound().unwrap_or_default()
                )),
                // A tolerated miss pattern is a met requirement (S7.R8-wh).
                crate::rta::Outcome::Meets { .. } | crate::rta::Outcome::MeetsWeaklyHard { .. } => {
                    None
                }
            })
            .collect();
        let mut gaps: Vec<crate::rta::Gap> = verdicts
            .iter()
            .filter(|v| judged(&v.callback))
            .flat_map(|v| v.gaps.iter().cloned())
            .collect();
        for v in verdicts.iter().filter(|v| {
            judged(&v.callback)
                && served_unstated.contains(v.callback.as_str())
                && matches!(v.outcome, crate::rta::Outcome::Unbounded { .. })
        }) {
            gaps.push(crate::rta::Gap {
                dim: "served-release",
                reason: format!(
                    "`{}` is served by a budget and states no release of its own, so its own \
                     response is not bounded (its load on the others is)",
                    v.callback
                ),
            });
        }
        // #6457: a bound is only as strong as the execution times it used,
        // and one resting on a C stated by hand is a premise, not a fact.
        for v in verdicts.iter().filter(|v| {
            judged(&v.callback)
                && matches!(v.outcome, crate::rta::Outcome::Meets { .. })
                && v.evidence < crate::evidence::Evidence::Measured
        }) {
            gaps.push(crate::rta::Gap {
                dim: "execution-time-evidence",
                reason: format!(
                    "`{}`'s bound uses an execution time at `{}` evidence, stated by hand \
                     rather than measured on the target or bounded by a tool",
                    v.callback, v.evidence
                ),
            });
        }
        if floating {
            gaps.push(floating_gap.clone());
        }
        tried_gaps.extend(gaps.iter().cloned());
        if refusals.is_empty() {
            // GitHub #6456: a core whose judged callbacks were all skipped as
            // giving no bound was accepted without the analysis choosing it.
            let bounded = verdicts.iter().any(|v| {
                judged(&v.callback)
                    && matches!(
                        v.outcome,
                        crate::rta::Outcome::Meets { .. }
                            | crate::rta::Outcome::MeetsWeaklyHard { .. }
                    )
            });
            accepted_unbounded.insert(core, !bounded);
            accepted_gaps.extend(gaps);
            for h in crate::sensitivity::sensitivity(&input)
                .iter()
                .filter(|h| h.is_tight() && judged(&h.callback))
            {
                let limit = h.limited_by.as_deref().unwrap_or("?");
                accepted_tight.insert(format!(
                    "`{}`'s C of {} µs can grow by {} µs before `{limit}` is not shown to meet its deadline",
                    h.callback,
                    h.c_us,
                    h.headroom_us().unwrap_or(0)
                ));
            }
            Ok(())
        } else {
            Err(refusals.join("; "))
        }
    });
    let with_gaps = |g: &std::collections::BTreeSet<crate::rta::Gap>| {
        if g.is_empty() {
            String::new()
        } else {
            format!(
                ", with gaps ({}), so it is not a proof",
                g.iter()
                    .map(|g| g.reason.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        }
    };
    for (unit, refusals) in &p.not_found {
        out.degradations.push(Degradation {
            node: unit.clone(),
            dim: "placement",
            reason: format!(
                "no placement found on {n_cores} cores by the response-time analysis{}. \
                 The heuristic is not complete, so a placement may still exist; pin it by \
                 hand. {}",
                with_gaps(&tried_gaps),
                refusals
                    .iter()
                    .map(|r| format!("Core {}: {}.", r.core, r.reason))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        });
    }
    if !p.cores.is_empty() && !accepted_gaps.is_empty() {
        // #6328 B2: each kind of gap is also reported once, by the
        // `premises` pass, for the callbacks whose requirement rests on it.
        out.degradations.push(report(format!(
            "{} node(s) placed on {n_cores} cores where the response-time analysis finds no \
             miss{}",
            p.cores.len(),
            with_gaps(&accepted_gaps)
        )));
    }
    for (core, _) in accepted_unbounded
        .iter()
        .filter(|(c, unbounded)| **unbounded && p.cores.values().any(|v| v == *c))
    {
        out.degradations.push(report(format!(
            "core {core} accepted without a bounded verdict: every judged callback on it is \
             without a bound for a reason placement does not refuse (an RMW lock held across a \
             socket write, or a served release with no rate of its own), so the response-time \
             analysis did not choose this placement"
        )));
    }
    if !p.cores.is_empty() && !accepted_tight.is_empty() {
        out.degradations.push(Degradation {
            node: "<system>".to_string(),
            dim: "execution-time-headroom",
            reason: format!(
                "the placement meets its deadlines with little room for error in an execution \
                 time: {}",
                accepted_tight
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        });
    }
    out.cores = p.cores;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(name: &str, urgency: usize, utilisation: f64) -> Unit {
        Unit {
            name: name.into(),
            urgency,
            utilisation,
        }
    }

    /// An acceptance test by utilisation alone: a core passes while its
    /// members' total stays at or under one processor.
    fn by_total<'a>(
        u: &'a BTreeMap<&'a str, f64>,
    ) -> impl FnMut(u32, &[&str]) -> Result<(), String> + 'a {
        move |_, members| {
            let t: f64 = members.iter().map(|m| u[m]).sum();
            if t <= 1.0 {
                Ok(())
            } else {
                Err(format!("total {t:.2}"))
            }
        }
    }

    #[test]
    fn the_most_urgent_unit_is_placed_first_and_goes_to_the_least_loaded_core() {
        let u = BTreeMap::from([("/a", 0.5), ("/b", 0.5), ("/c", 0.2)]);
        let p = place(
            vec![unit("/c", 2, 0.2), unit("/a", 0, 0.5), unit("/b", 1, 0.5)],
            2,
            vec![],
            by_total(&u),
        );
        assert_eq!(
            p.cores,
            BTreeMap::from([("/a".into(), 0), ("/b".into(), 1), ("/c".into(), 0)])
        );
        assert!(p.not_found.is_empty());
    }

    #[test]
    fn authored_load_counts_toward_the_core_order() {
        let u = BTreeMap::from([("/a", 0.3)]);
        let p = place(vec![unit("/a", 0, 0.3)], 2, vec![0.6], by_total(&u));
        assert_eq!(
            p.cores["/a"], 1,
            "core 0 already carries 0.6 of authored work"
        );
    }

    #[test]
    fn a_refused_core_is_skipped_for_the_next() {
        // Core 0 is the least loaded, and the analysis refuses it.
        let p = place(vec![unit("/a", 0, 0.1)], 2, vec![0.0, 0.5], |core, _| {
            if core == 0 {
                Err("misses".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(p.cores["/a"], 1);
    }

    #[test]
    fn a_unit_no_core_accepts_is_reported_with_every_cores_reason() {
        let p = place(vec![unit("/a", 0, 0.1)], 2, vec![], |core, members| {
            Err(format!("core {core} with {}", members.join(",")))
        });
        assert!(p.cores.is_empty());
        assert_eq!(
            p.not_found,
            vec![(
                "/a".to_string(),
                vec![
                    CoreRefusal {
                        core: 0,
                        reason: "core 0 with /a".into()
                    },
                    CoreRefusal {
                        core: 1,
                        reason: "core 1 with /a".into()
                    },
                ]
            )]
        );
    }

    #[test]
    fn equal_urgency_places_the_larger_utilisation_first_then_by_name() {
        let mut seen = Vec::new();
        place(
            vec![unit("/z", 0, 0.1), unit("/b", 0, 0.1), unit("/a", 0, 0.4)],
            1,
            vec![],
            |_, members| {
                seen.push(members.last().unwrap().to_string());
                Ok(())
            },
        );
        assert_eq!(seen, ["/a", "/b", "/z"]);
    }

    /// A node whose one callback is served by the executor's budget (no
    /// stated release of its own) is still placed: its own bound is a gap,
    /// and its load on others is counted.
    #[test]
    fn a_budget_served_callback_is_placed() {
        use crate::callback_record::{
            CallbackKind, CallbackRecord, ReleaseKind, ReleaseSource, Rule,
        };
        let served = CallbackRecord {
            exec_refused: None,
            suspension: None,
            callback: "/s/in".into(),
            node: "/s".into(),
            kind: CallbackKind::Subscription,
            rule: Rule::S1R2,
            release_rule: Some(Rule::S1R3),
            release: ReleaseKind::Served,
            source: ReleaseSource::Budget,
            reason: None,
            period_us: None,
            jitter_us: None,
            deadline_us: Some(1_000_000),
            deadline_stated: true,
            exec_us: Some(1_000),
            exec_evidence: None,
            budget_us: Some(2_000),
            budget_period_us: Some(100_000),
            inherited_from: vec![],
            service_peers: Vec::new(),
            queue_depth: None,
            queue_shared_by: None,
            miss: None,
        };
        let free = [crate::levels::LevelNode {
            node: "/s".into(),
            groups: Vec::new(),
            priority: 5,
            protected: None,
        }];
        // The pass's own work stated, so the callback alone decides.
        let tail = crate::rta::stated::pieces(&["/s"]);
        let executors = crate::rta::stated::executors(&["/s"]);
        let a = Analysis {
            executors: Some(&executors),
            tail: &tail,
            reaction_hook: &Default::default(),
            m1: std::slice::from_ref(&served),
            max_levels: 8,
            cap_source: "test",
            low_number_is_high: false,
            time_slicing: false,
            ranked_priorities: &[5],
            budget_native: false,
            slot_rmw: Some(false),
            overheads: crate::rta::stated::overheads(crate::rta::Overheads::default()),
            rmw: Default::default(),
        };
        let p = place_by_analysis(&free, &[], 2, &a);
        assert_eq!(p.cores.get("/s"), Some(&0), "{:#?}", p.degradations);
        // Its own bound is reported as a gap of the placement, never as met.
        assert!(
            p.degradations.iter().any(|d| d
                .reason
                .contains("served by a budget and states no release")),
            "{:#?}",
            p.degradations
        );
        // GitHub #7443 -- a trigger that leaves the node without a bound does
        // so on every core, so the node is placed all the same, and the
        // placement says why no bound holds.
        let mut narrow = executors.clone();
        narrow.get_mut("/s").unwrap().narrow_trigger = true;
        let mut plain = served.clone();
        (plain.release, plain.source) = (ReleaseKind::Sporadic, ReleaseSource::MaxRate);
        (plain.period_us, plain.jitter_us) = (Some(1_000_000), Some(0));
        (plain.budget_us, plain.budget_period_us) = (None, None);
        plain.suspension = Some(crate::rta::Suspension::None);
        let a = Analysis {
            executors: Some(&narrow),
            m1: std::slice::from_ref(&plain),
            ..a
        };
        let p = place_by_analysis(&free, &[], 2, &a);
        assert_eq!(p.cores.get("/s"), Some(&0), "{:#?}", p.degradations);
        assert!(
            p.degradations.iter().any(|d| d.reason.contains("trigger")),
            "{:#?}",
            p.degradations
        );
        // Its own record, keyed by its dim, is the `premises` pass's (#6328).
        // A budget the server cannot be (Q > P) still refuses the core.
        let mut starved = served.clone();
        starved.budget_us = Some(200_000);
        let a = Analysis {
            m1: std::slice::from_ref(&starved),
            ..a
        };
        let p = place_by_analysis(&free, &[], 2, &a);
        assert!(p.cores.is_empty(), "{:#?}", p.degradations);
    }

    /// GitHub #6456: on an RMW whose every callback holds a lock across a
    /// socket write, each judged verdict is unanalysable on every core
    /// alike. The node is still placed (refusing would leave such an image
    /// with no placement), its verdict's gap is carried, and the placement
    /// says it was not chosen by the analysis.
    #[test]
    fn a_core_accepted_with_every_judged_callback_io_unanalysable_says_so() {
        use crate::{
            callback_record::{CallbackKind, CallbackRecord, ReleaseKind, ReleaseSource, Rule},
            rta::{CallbackClass, Holder, HolderUse, LockProtocol, RmwLockFact},
        };
        let tick = CallbackRecord {
            exec_refused: None,
            suspension: None,
            callback: "/p/tick".into(),
            node: "/p".into(),
            kind: CallbackKind::Timer,
            rule: Rule::S1R1,
            release_rule: None,
            release: ReleaseKind::Periodic,
            source: ReleaseSource::TimerRate,
            reason: None,
            period_us: Some(10_000),
            jitter_us: Some(0),
            deadline_us: Some(10_000),
            deadline_stated: true,
            exec_us: Some(100),
            exec_evidence: None,
            budget_us: None,
            budget_period_us: None,
            inherited_from: vec![],
            service_peers: Vec::new(),
            miss: None,
            queue_depth: None,
            queue_shared_by: None,
        };
        let free = [crate::levels::LevelNode {
            node: "/p".into(),
            groups: Vec::new(),
            priority: 5,
            protected: None,
        }];
        let tx = [RmwLockFact {
            name: "zp.tx".into(),
            protocol: Some(LockProtocol::Inheritance),
            io: true,
            nests: Some(false),
            evidence: crate::evidence::Evidence::Declared,
            users: vec![HolderUse {
                holder: Holder::Callbacks {
                    class: CallbackClass::Callbacks,
                },
                cs_us: 0,
            }],
        }];
        let quiet = crate::rta::ReactionHook::default();
        // The pass's own work stated, so the lock alone decides.
        let tail = crate::rta::stated::pieces(&["/p"]);
        let executors = crate::rta::stated::executors(&["/p"]);
        let analysis = |locks| Analysis {
            executors: Some(&executors),
            tail: &tail,
            reaction_hook: &quiet,
            m1: std::slice::from_ref(&tick),
            max_levels: 8,
            cap_source: "test",
            low_number_is_high: false,
            time_slicing: false,
            ranked_priorities: &[5],
            budget_native: false,
            slot_rmw: Some(false),
            overheads: crate::rta::stated::overheads(crate::rta::Overheads::default()),
            rmw: crate::rta::RmwFacts { locks, tasks: None },
        };
        let unchosen = |p: &Placed| {
            p.degradations
                .iter()
                .any(|d| d.reason.contains("accepted without a bounded verdict"))
        };
        let p = place_by_analysis(&free, &[], 2, &analysis(Some(&tx)));
        assert_eq!(p.cores.get("/p"), Some(&0), "{:#?}", p.degradations);
        assert!(unchosen(&p), "{:#?}", p.degradations);
        assert!(
            p.degradations
                .iter()
                .any(|d| d.reason.contains("socket write")),
            "the gap is carried: {:#?}",
            p.degradations
        );
        // Without the io lock the analysis bounds it, and says nothing of
        // the kind.
        let p = place_by_analysis(&free, &[], 2, &analysis(None));
        assert_eq!(p.cores.get("/p"), Some(&0), "{:#?}", p.degradations);
        assert!(!unchosen(&p), "{:#?}", p.degradations);
    }

    // GitHub #6812.
    /// A sampled subscription whose release only the fixed point derives is
    /// unbounded to the placement trial, which runs before it. Free, it
    /// leaves the placement underived, naming it; pinned to a core, that core
    /// is refused, never judged to fit by ignoring its load. The same
    /// callback with its least publisher spacing as a sporadic release (the
    /// under-bound the mark replaced) would be placed both times.
    #[test]
    fn a_core_holding_a_derived_release_is_never_judged_to_fit_by_ignoring_it() {
        use crate::callback_record::{
            CallbackKind, CallbackRecord, DERIVED_LATER, ReleaseKind, ReleaseSource, Rule,
        };
        let tick = CallbackRecord {
            suspension: None,
            callback: "/p/tick".into(),
            node: "/p".into(),
            kind: CallbackKind::Timer,
            rule: Rule::S1R1,
            release_rule: None,
            release: ReleaseKind::Periodic,
            source: ReleaseSource::TimerRate,
            reason: None,
            period_us: Some(10_000),
            jitter_us: Some(0),
            deadline_us: Some(10_000),
            deadline_stated: true,
            exec_us: Some(100),
            exec_evidence: None,
            budget_us: None,
            budget_period_us: None,
            inherited_from: vec![],
            service_peers: Vec::new(),
            miss: None,
            exec_refused: None,
            queue_depth: None,
            queue_shared_by: None,
        };
        let derived = CallbackRecord {
            callback: "/r/x".into(),
            node: "/r".into(),
            kind: CallbackKind::Subscription,
            rule: Rule::S1R2,
            release_rule: Some(Rule::S1R7),
            release: ReleaseKind::Unanalysable,
            source: ReleaseSource::Publishers,
            reason: Some(DERIVED_LATER.into()),
            period_us: None,
            jitter_us: None,
            deadline_stated: false,
            exec_us: Some(500),
            inherited_from: vec!["/src/fast".into()],
            service_peers: Vec::new(),
            ..tick.clone()
        };
        assert!(derived.release_derived_later());
        let least_spacing = CallbackRecord {
            release: ReleaseKind::Sporadic,
            reason: None,
            period_us: Some(10_000),
            ..derived.clone()
        };
        let node = |n: &str, priority| crate::levels::LevelNode {
            node: n.into(),
            groups: Vec::new(),
            priority,
            protected: None,
        };
        // GitHub #6820 -- a pass tail that costs nothing, stated for every
        // node, so the bound is about the release alone.
        use crate::rta::{ExecutorFacts, Handoff, PassTail, TailLock, Term, TermEvidence};
        let free = || {
            Some(Term {
                us: 0,
                evidence: TermEvidence::Stated,
            })
        };
        let overheads = crate::rta::Overheads {
            pass_chores: free(),
            idle_poll: free(),
            monitor_check: free(),
            ..Default::default()
        };
        let nodes = ["/p", "/q", "/r"];
        let mut executors = ExecutorFacts::new();
        for n in nodes {
            executors.entry(n.into()).or_default().pass_tail = Some(PassTail {
                tail: TailLock::PerPiece,
                handoff: Handoff::PriorityHandoff,
            });
        }
        let tail = crate::rta::stated::pieces(&nodes);
        let quiet = crate::rta::ReactionHook::default();
        let analysis = |m1| Analysis {
            executors: Some(&executors),
            m1,
            max_levels: 8,
            cap_source: "test",
            low_number_is_high: false,
            time_slicing: false,
            ranked_priorities: &[1, 5, 9],
            budget_native: false,
            slot_rmw: Some(false),
            overheads: overheads.clone(),
            rmw: Default::default(),
            tail: &tail,
            reaction_hook: &quiet,
        };
        let internal = |p: &Placed| {
            p.degradations
                .iter()
                .any(|d| d.reason.contains(DERIVED_LATER))
        };

        // Free: nothing is placed, and the reason names it.
        let free = [node("/p", 5), node("/r", 9)];
        let records = [tick.clone(), derived.clone()];
        let p = place_by_analysis(&free, &[], 2, &analysis(&records));
        assert!(p.cores.is_empty(), "{:#?}", p.cores);
        assert!(
            p.degradations
                .iter()
                .any(|d| d.dim == "placement" && d.reason.contains("/r/x")),
            "{:#?}",
            p.degradations
        );
        assert!(!internal(&p), "{:#?}", p.degradations);
        let under = [tick.clone(), least_spacing.clone()];
        let p = place_by_analysis(&free, &[], 2, &analysis(&under));
        assert!(!p.cores.is_empty(), "{:#?}", p.degradations);

        // Pinned to core 0, which is the less loaded (core 1 carries `/q`,
        // half a processor): the trial refuses core 0 for `/p`.
        let busy = CallbackRecord {
            callback: "/q/tick".into(),
            node: "/q".into(),
            exec_us: Some(5_000),
            ..tick.clone()
        };
        let band = |name: &str, n: &str, priority| crate::levels::PinnedBand {
            sched_task: name.into(),
            priority,
            members: vec![node(n, priority)],
        };
        let pinned = [
            (Some(0), band("rt", "/r", 9)),
            (Some(1), band("bg", "/q", 1)),
        ];
        let free = [node("/p", 5)];
        let records = [tick.clone(), derived.clone(), busy.clone()];
        let p = place_by_analysis(&free, &pinned, 2, &analysis(&records));
        assert_eq!(p.cores.get("/p"), Some(&1), "{:#?}", p.degradations);
        assert!(!internal(&p), "{:#?}", p.degradations);
        let under = [tick.clone(), least_spacing.clone(), busy.clone()];
        let p = place_by_analysis(&free, &pinned, 2, &analysis(&under));
        assert_eq!(p.cores.get("/p"), Some(&0), "{:#?}", p.degradations);
    }

    #[test]
    fn identical_inputs_give_an_identical_placement() {
        let u = BTreeMap::from([("/a", 0.4), ("/b", 0.4), ("/c", 0.4), ("/d", 0.4)]);
        let units = || {
            vec![
                unit("/d", 0, 0.4),
                unit("/c", 0, 0.4),
                unit("/b", 0, 0.4),
                unit("/a", 0, 0.4),
            ]
        };
        let one = place(units(), 3, vec![], by_total(&u));
        let two = place(units().into_iter().rev().collect(), 3, vec![], by_total(&u));
        assert_eq!(one, two);
    }
}
