//! Property tests over generated images ([`crate::generators`]): totality and
//! determinism of S1 and S2, and the lemmas the RFC states for them, each
//! test named by what it checks and by the lemma where one applies.

use std::collections::{BTreeMap, BTreeSet};

use nros_orchestration_ir::{
    callback_record::{M1, Rule, s1},
    dispatch::{
        GroupType, LevelInputs, M2, Outcome, TaskRef, group_levels, outcome, outcome_with_levels,
        s2_with_groups,
    },
};
use proptest::prelude::*;
use ros_launch_manifest_sched::EffectiveTrigger;

use crate::{
    generators::{Case, case, reversed},
    spec::ModelSpec,
};

const CASES: u32 = 256;

fn m1_of(spec: &ModelSpec) -> M1 {
    s1(&spec.model(), Some(&spec.wcet()))
}

fn m2_of(spec: &ModelSpec, m1: &M1) -> M2 {
    s2_with_groups(m1, &spec.model(), &spec.dispatch_target(), &spec.groups())
}

/// Each callback's rank, projected from the paths it carries: the most
/// urgent among them. A callback carrying no ranked path has none.
fn projected_ranks(m1: &M1, path_ranks: &BTreeMap<String, u8>) -> BTreeMap<String, u8> {
    m1.callbacks
        .iter()
        .filter_map(|r| {
            m1.carried(&r.callback)
                .filter_map(|p| path_ranks.get(p).copied())
                .min()
                .map(|l| (r.callback.clone(), l))
        })
        .collect()
}

fn level_inputs(c: &Case, m1: &M1) -> LevelInputs {
    LevelInputs {
        ranks: projected_ranks(m1, &c.path_ranks),
        pins: c.pins.clone(),
    }
}

/// The outcome, with levels, as the golden files would hold it.
fn render(spec: &ModelSpec, levels: &LevelInputs) -> String {
    let out = outcome_with_levels(
        &spec.model(),
        Some(&spec.wcet()),
        &spec.dispatch_target(),
        &spec.groups(),
        Some(levels),
    );
    serde_yaml_ng::to_string(&out).expect("an outcome serialises")
}

/// The core the task of `d` states on the spec's target, if any.
fn task_core(spec: &ModelSpec, task: &TaskRef) -> Option<u32> {
    match task {
        TaskRef::Authored(t) => spec.tasks.iter().find(|x| &x.name == t)?.core,
        TaskRef::Derived | TaskRef::Default => None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(CASES))]

    /// S1 and S2 are total: no step panics, every callback records exactly
    /// one building rule, every input one release rule, and every dispatch
    /// one group rule, one task rule, and a core rule exactly when its task
    /// states a core.
    #[test]
    fn totality_every_callback_records_exactly_one_rule_per_choice(c in case()) {
        let spec = &c.spec;
        let m1 = m1_of(spec);
        for r in &m1.callbacks {
            prop_assert!(
                matches!(r.rule, Rule::S1R1 | Rule::S1R2 | Rule::S1R7 | Rule::S1R8 | Rule::S1R9
                    | Rule::S1R10),
                "{}: building rule {:?}", r.callback, r.rule
            );
            if r.rule == Rule::S1R2 {
                prop_assert!(
                    matches!(r.release_rule, Some(Rule::S1R3 | Rule::S1R4 | Rule::S1R5
                        | Rule::S1R6)),
                    "{}: release rule {:?}", r.callback, r.release_rule
                );
            } else {
                prop_assert_eq!(r.release_rule, None, "{}", &r.callback);
            }
        }
        let m2 = m2_of(spec, &m1);
        let ids: Vec<&String> = m1.callbacks.iter().map(|r| &r.callback).collect();
        prop_assert_eq!(m2.dispatch.keys().collect::<Vec<_>>(), ids);
        for (cb, d) in &m2.dispatch {
            let count = |f: fn(&Rule) -> bool| d.rules.iter().filter(|r| f(r)).count();
            prop_assert_eq!(count(|r| matches!(r, Rule::S2R1 | Rule::S2R2)), 1, "{}", cb);
            prop_assert_eq!(
                count(|r| matches!(r, Rule::S2R3 | Rule::S2R4 | Rule::S2R5)), 1, "{}", cb
            );
            let states_core = task_core(spec, &d.task).is_some();
            prop_assert_eq!(
                count(|r| matches!(r, Rule::S2R6 | Rule::S2R7)),
                usize::from(states_core),
                "{}: {:?}", cb, d
            );
        }
        let levels = level_inputs(&c, &m1);
        let _ = group_levels(&m1, &m2, &levels);
        let _ = outcome(&spec.model(), Some(&spec.wcet()), &spec.dispatch_target(), &spec.groups());
        let _ = render(spec, &levels);
    }

    /// The same spec gives the same bytes, and so does the same spec
    /// declared in another order.
    #[test]
    fn determinism_declaration_order_does_not_change_the_outcome(c in case()) {
        let m1 = m1_of(&c.spec);
        let levels = level_inputs(&c, &m1);
        let once = render(&c.spec, &levels);
        prop_assert_eq!(&once, &render(&c.spec, &levels));
        let other = reversed(&c.spec);
        prop_assert_eq!(&once, &render(&other, &levels));
    }

    /// L1.1: every timer, subscription, server, client and action entity
    /// yields exactly one callback, and every Timer or Input path is carried:
    /// once for a timer or a single input, once per input otherwise.
    #[test]
    fn l1_1_every_dispatchable_entity_yields_one_callback(c in case()) {
        let model = c.spec.model();
        let m1 = m1_of(&c.spec);
        let mut entities: Vec<String> = Vec::new();
        for w in model.structure.topics.values() {
            entities.extend(w.subscribers.iter().cloned());
        }
        for w in model.structure.services.values() {
            entities.extend(w.server.iter().cloned());
            entities.extend(w.client.iter().cloned());
        }
        for w in model.structure.actions.values() {
            entities.extend(w.server.iter().cloned());
            entities.extend(w.client.iter().cloned());
        }
        for (k, p) in &model.contracts.node_paths {
            if !matches!(p.effective_trigger(), EffectiveTrigger::Input(_)) {
                entities.push(k.clone());
            }
        }
        entities.sort();
        let ids: Vec<String> = m1.callbacks.iter().map(|r| r.callback.clone()).collect();
        prop_assert_eq!(&ids, &entities);

        for (k, p) in &model.contracts.node_paths {
            let carriers = m1.carries.iter().filter(|(_, q)| q == k).count();
            match p.effective_trigger() {
                EffectiveTrigger::Timer { .. } => prop_assert_eq!(carriers, 1, "{}", k),
                EffectiveTrigger::Input(_) => {
                    let inputs: BTreeSet<&String> = p.input.iter().collect();
                    prop_assert!(carriers >= 1, "{} is carried", k);
                    prop_assert_eq!(carriers, inputs.len(), "{}: one per input", k);
                }
                _ => {}
            }
        }
    }

    /// L1.3: a callback's deadline is never looser than the latency of a
    /// path it carries.
    #[test]
    fn l1_3_a_deadline_is_never_looser_than_a_carried_latency(c in case()) {
        let model = c.spec.model();
        let m1 = m1_of(&c.spec);
        for r in &m1.callbacks {
            for p in m1.carried(&r.callback) {
                let Some(l) = model.contracts.node_paths.get(p).and_then(|q| q.max_latency_ms)
                else {
                    continue;
                };
                let d = r.deadline_us;
                prop_assert!(
                    d.is_some_and(|d| d as f64 <= l * 1000.0),
                    "{}: D = {:?} us, carried {} states L = {} ms", r.callback, d, p, l
                );
            }
        }
    }

    /// L1.4: a callback's cost is the sum of its carried paths' costs when
    /// every one is known, and unknown otherwise (also when it carries
    /// nothing).
    #[test]
    fn l1_4_a_cost_is_the_sum_over_carried_paths(c in case()) {
        let m1 = m1_of(&c.spec);
        for r in &m1.callbacks {
            let carried: Vec<&str> = m1.carried(&r.callback).collect();
            let want = if carried.is_empty() {
                None
            } else {
                carried.iter().map(|p| c.spec.wcet_us.get(*p).copied()).sum::<Option<u64>>()
            };
            prop_assert_eq!(r.exec_us, want, "{} carries {:?}", &r.callback, carried);
        }
    }

    /// L2.1: every callback has exactly one group, one task, and at most
    /// one core, which it has only when its task states one.
    #[test]
    fn l2_1_every_callback_has_one_group_one_task_at_most_one_core(c in case()) {
        let m1 = m1_of(&c.spec);
        let m2 = m2_of(&c.spec, &m1);
        let mut homes: BTreeMap<&str, usize> = BTreeMap::new();
        for r in &m1.callbacks {
            *homes.entry(r.callback.as_str()).or_default() += 1;
        }
        prop_assert!(homes.values().all(|n| *n == 1));
        for (cb, d) in &m2.dispatch {
            prop_assert!(d.group.starts_with(&format!("{}/", d.node)), "{}: {}", cb, d.group);
            let stated = task_core(&c.spec, &d.task);
            match stated {
                Some(k) if c.spec.affinity => prop_assert_eq!(d.core, Some(k), "{}", cb),
                Some(_) => prop_assert_eq!(d.core, Some(0), "{}: boot core", cb),
                None => prop_assert_eq!(d.core, None, "{}", cb),
            }
        }
    }

    /// Projecting path ranks onto callbacks never lowers urgency: with no
    /// pins, a callback's level after the group step is at least as urgent
    /// as every ranked path it carries.
    ///
    /// No step projects path ranks onto callbacks yet (ranks are per node
    /// today), so the projection here is the RFC's: the most urgent carried
    /// rank, then the group step's.
    #[test]
    fn projection_never_lowers_urgency(c in case()) {
        let m1 = m1_of(&c.spec);
        let m2 = m2_of(&c.spec, &m1);
        let levels = LevelInputs {
            ranks: projected_ranks(&m1, &c.path_ranks),
            pins: BTreeMap::new(),
        };
        let got = group_levels(&m1, &m2, &levels);
        // With no pin, a group can be split only by its cores, and S2 binds
        // a whole group to one task, so the step never refuses.
        prop_assert!(got.is_ok(), "{:?}", got);
        let got = got.unwrap();
        for r in &m1.callbacks {
            for p in m1.carried(&r.callback) {
                if let Some(rank) = c.path_ranks.get(p) {
                    let level = got.get(&r.callback);
                    prop_assert!(
                        level.is_some_and(|l| l <= rank),
                        "{}: level {:?}, carried {} at rank {}", r.callback, level, p, rank
                    );
                }
            }
        }
    }

    /// L2.2 with S2.R12: excl is symmetric and irreflexive; the members of
    /// a mutually exclusive group take one level and one core; and a pin
    /// that would split such a group is refused, never applied.
    #[test]
    fn l2_2_no_hidden_concurrency_an_exclusive_group_runs_at_one_level(c in case()) {
        let m1 = m1_of(&c.spec);
        let m2 = m2_of(&c.spec, &m1);
        for (a, b) in &m2.excl {
            prop_assert!(a != b, "irreflexive: {}", a);
            prop_assert!(m2.excl.contains(&(b.clone(), a.clone())), "symmetric: {} {}", a, b);
        }
        let levels = level_inputs(&c, &m1);
        // The oracle: per mutually exclusive group, the most urgent pin or
        // rank, and whether some pin names another level.
        let own = |cb: &str| levels.pins.get(cb).or(levels.ranks.get(cb)).copied();
        let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (cb, d) in &m2.dispatch {
            if d.group_type == GroupType::MutuallyExclusive {
                groups.entry(d.group.as_str()).or_default().push(cb.as_str());
            }
        }
        let split: BTreeSet<&str> = groups
            .iter()
            .filter(|(_, members)| {
                let level = members.iter().filter_map(|m| own(m)).min();
                members
                    .iter()
                    .any(|m| levels.pins.get(*m).is_some_and(|p| Some(*p) != level))
            })
            .map(|(g, _)| *g)
            .collect();
        match group_levels(&m1, &m2, &levels) {
            Ok(got) => {
                prop_assert!(split.is_empty(), "a split pin was accepted: {:?}", split);
                for (a, b) in &m2.excl {
                    let (da, db) = (&m2.dispatch[a], &m2.dispatch[b]);
                    if da.group == db.group && da.group_type == GroupType::MutuallyExclusive {
                        prop_assert_eq!(got.get(a), got.get(b), "{} {}: one level", a, b);
                        prop_assert_eq!(da.core, db.core, "{} {}: one core", a, b);
                    }
                }
                // Checks that do not restate group_levels' formula, so a
                // misreading of the rule cannot pass both sides: a pin is
                // honoured as written, and every member is at least as urgent
                // as each member's own level request, its pin or else its rank
                // (lower is more urgent).
                for (cb, pin) in &levels.pins {
                    if m2.dispatch.contains_key(cb) {
                        prop_assert_eq!(got.get(cb), Some(pin), "{}: pinned level kept", cb);
                    }
                }
                for members in groups.values() {
                    for a in members {
                        for b in members {
                            if let Some(ob) = levels.pins.get(*b).or(levels.ranks.get(*b)) {
                                prop_assert!(
                                    got.get(*a).is_some_and(|la| la <= ob),
                                    "{}: level {:?} is less urgent than member {} at {}",
                                    a, got.get(*a), b, ob
                                );
                            }
                        }
                    }
                }
            }
            Err(refusals) => {
                prop_assert!(!split.is_empty(), "refused with no split: {:?}", refusals);
                let refused: BTreeSet<&str> = refusals
                    .iter()
                    .map(|r| m2.dispatch[&r.callback].group.as_str())
                    .collect();
                prop_assert_eq!(&refused, &split);
                for r in &refusals {
                    let named = format!("`{}`", m2.dispatch[&r.callback].group);
                    prop_assert_eq!(r.rule, Rule::S2R12);
                    prop_assert!(r.reason.contains(&named), "{}", r.reason);
                }
            }
        }
        // Through the outcome, a split is a refusal on any image.
        let out = outcome_with_levels(
            &c.spec.model(),
            Some(&c.spec.wcet()),
            &c.spec.dispatch_target(),
            &c.spec.groups(),
            Some(&levels),
        );
        if let Outcome::Ok { .. } = out {
            prop_assert!(split.is_empty(), "the outcome accepted a split: {:?}", split);
        }
    }
}
