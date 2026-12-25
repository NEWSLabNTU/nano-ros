// GitHub #6713 -- the executors' pass facts, from the code that sets them.
//! What each executor's code set that decides whether an arrival waits one
//! more pass of its level: logical execution time, which samples every input
//! at the start of a pass, and a trigger that can hold a ready callback back.
//!
//! The facts are per executor, and an executor is per CORE, not per level: a
//! level runner opens one executor per core and every level on that core
//! dispatches over it, and an image with no sched tasks is one executor on
//! one thread (the entry codegen's lowering and the boards' `run_levels`). Logical execution time and the trigger are executor-wide,
//! so whatever any node's code set reaches every level on the core.
//!
//! So a core is stated only when every node on it states its executor's
//! settings; logical execution time set by any of them makes every arrival on
//! the core wait one more pass; a narrow trigger is not analysed, so every
//! level on the core keeps the gap and names it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::Core;
use crate::callback_record::CallbackRecord;

/// What one node's code set on the executor that runs it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorPass {
    /// Its executor samples every input at the start of a pass.
    pub logical_execution_time: bool,
    /// Its executor runs a trigger other than the any-trigger.
    pub narrow_trigger: bool,
    /// Its component's code opened an executor of its own while it
    /// registered, so the settings seen cannot be attributed to the executor
    /// that runs this node.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opens_own_executor: bool,
    // GitHub #7140.
    /// Its node's code registered a wake source on an executor, whose
    /// next-deadline function the executor calls on every pass under its
    /// lock: application code no timing profile measures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub registers_wake_source: bool,
    // GitHub #6820 -- an executor fact read through this channel: the
    // executor states it, not the node's code, so it is the same for every
    // node one executor runs.
    /// How the executor that runs it holds its lock across a pass's tail, as
    /// that executor states it; `None` when it states nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_tail: Option<super::PassTail>,
    // GitHub #6832 -- an executor fact read through this channel, as
    // `pass_tail` is.
    /// The sources of wakes that release no member, as the executor that runs
    /// it states them; `None` when it states nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_wake: Option<super::PassWake>,
    // GitHub #6820 -- an image fact, not the probe's: the road sets it from
    // the image's knob `executor.measure_whole_tail`.
    /// The image that runs it is built for measurement, holding the lock
    /// across a pass's whole tail whatever [`Self::pass_tail`] says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measure_whole_tail: bool,
    // GitHub #7802 -- an image fact, as `measure_whole_tail` is: the road
    // sets it from the image's knob `executor.max_cbs`.
    /// The capacity of the executor that runs it, when the image states one;
    /// `None` when the image derives it from what it registers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_capacity: Option<u64>,
}

/// Each node's [`ExecutorPass`], by node FQN; a node absent states nothing.
pub type ExecutorFacts = BTreeMap<String, ExecutorPass>;

/// The key a component's [`ExecutorPass`] is stated under: its package and
/// executable, the pair a launched node names it by.
#[must_use]
pub fn component_key(package: &str, executable: &str) -> String {
    format!("{package}/{executable}")
}

/// Each of `model`'s launched nodes with the [`ExecutorPass`] its component
/// states in `by_component` ([`component_key`]); a node whose component
/// states nothing is left out.
///
/// A component's settings are those of the executor its nodes run on: its
/// code reaches only the executor its nodes are handed, and a component that
/// opens one of its own is observed doing so by the probe and carries
/// [`ExecutorPass::opens_own_executor`], which keeps its levels a gap.
#[must_use]
pub fn executors_by_node(
    model: &ros_launch_manifest_model::SystemModel,
    by_component: &BTreeMap<String, ExecutorPass>,
) -> ExecutorFacts {
    // GitHub #6832 -- a wake source that fires per contract row is resolved
    // against the rows of the node it runs. Rows the model cannot give leave
    // it unresolved, which the analysis names as a gap.
    let rows = crate::contract_monitors::monitor_rows(model)
        .ok()
        .zip(crate::contract_monitors::age_rows(model).ok());
    model
        .structure
        .nodes
        .iter()
        .filter_map(|(fqn, n)| {
            let key = component_key(n.pkg.as_deref()?, n.exec.as_deref()?);
            by_component.get(&key).map(|p| {
                let mut p = p.clone();
                if let Some((rows, ages)) = &rows {
                    let mine = |row: &str| crate::contract_monitors::row_node_fqn(row) == fqn;
                    let own: Vec<_> = rows.iter().filter(|r| mine(&r.fqn)).collect();
                    let own_ages: Vec<_> = ages.iter().filter(|a| mine(&a.fqn)).collect();
                    // A route's trigger is this node's subscriber on its
                    // trigger topic, whose endpoint ref is the callback's id.
                    let trigger_of = |topic: &str| {
                        model
                            .structure
                            .topics
                            .get(topic)?
                            .subscribers
                            .iter()
                            .find(|s| mine(s))
                            .cloned()
                    };
                    p.pass_wake = p
                        .pass_wake
                        .map(|w| super::resolve_rows(w, &own, &own_ages, &trigger_of));
                }
                (fqn.clone(), p)
            })
        })
        .collect()
}

// GitHub #6820 -- 142's review of the FreeRTOS follow-up: an image whose
// core count nobody stated is not assumed to be single-core.
/// Whether a port's same-core lock handoff (`SchedCaps::same_core_lock_handoff`)
/// is credited on an image with `n_cores` cores: only when the port states it
/// and the image states exactly one core. The handoff holds only for a waiter
/// on the holder's core, so an unstated core count withholds it and the tail is
/// charged whole.
#[must_use]
pub fn port_handoff_applies(port_states_handoff: bool, n_cores: Option<u16>) -> bool {
    port_states_handoff && n_cores == Some(1)
}

// GitHub #6820 -- RFC-0150 P-lock's handoff half, from the port.
/// `facts` with the port's handoff applied to each executor's stated pass
/// tail. The executor states whether it gives its lock up between the pieces
/// of a tail; whether a release hands the lock to the waiter is the port's
/// mutex's. `same_core_handoff` is the port's statement
/// ([`crate::rtos_realizer::SchedCaps::same_core_lock_handoff`]), and holds
/// only where the holder and the waiter share a core, so a caller passes it
/// only for an image on one core. A tail held whole, or not stated, is left
/// as it is.
#[must_use]
pub fn with_port_handoff(facts: &ExecutorFacts, same_core_handoff: bool) -> ExecutorFacts {
    facts
        .iter()
        .map(|(node, pass)| {
            let mut pass = pass.clone();
            if let Some(t) = pass.pass_tail.as_mut()
                && t.tail == super::TailLock::PerPiece
            {
                t.handoff = if same_core_handoff {
                    super::Handoff::PriorityHandoff
                } else {
                    super::Handoff::None
                };
            }
            (node.clone(), pass)
        })
        .collect()
}

/// Fill `core`'s pass facts from `facts`, over the core's one executor (see
/// the module docs): every level takes the same answer. `None` leaves every
/// level unstated, as nobody states them.
pub fn apply_executor_facts(
    core: &mut Core,
    records: &[CallbackRecord],
    facts: Option<&ExecutorFacts>,
) {
    let Some(facts) = facts else {
        core.pass_facts = None;
        core.pass_unbounded = Vec::new();
        core.pass_tail = None;
        core.pass_tail_measured = false;
        core.executor_capacity = None;
        core.pass_wake = None;
        return;
    };
    let node_of = |task: &str| {
        records
            .iter()
            .find(|r| r.callback == task)
            .map(|r| r.node.as_str())
    };
    // Every node on the core, and every level; a task no record carries (the
    // monitor check) is the executor's own.
    let mut nodes: BTreeSet<&str> = BTreeSet::new();
    let mut levels: BTreeSet<usize> = BTreeSet::new();
    for t in &core.tasks {
        levels.insert(t.level);
        if let Some(n) = node_of(&t.name) {
            nodes.insert(n);
        }
    }
    // The pass tail is stated only when every node's executor states it; the
    // core runs one executor, so a disagreement takes the worse statement.
    core.pass_tail = nodes
        .iter()
        .map(|n| facts.get(*n).and_then(|p| p.pass_tail))
        .collect::<Option<Vec<_>>>()
        .and_then(|all| all.into_iter().reduce(super::PassTail::worst));
    // GitHub #6820 -- one node built for measurement is enough: the core runs
    // one executor, built once.
    core.pass_tail_measured = nodes
        .iter()
        .any(|n| facts.get(*n).is_some_and(|p| p.measure_whole_tail));
    // GitHub #7802 -- the image's executor capacity, which every node on the
    // core states alike; the largest when they differ.
    core.executor_capacity = nodes
        .iter()
        .filter_map(|n| facts.get(*n).and_then(|p| p.executor_capacity))
        .max();
    // GitHub #6832 -- the same for the wake sources: stated only when every
    // node's executor states them, and the union when they differ.
    core.pass_wake = nodes
        .iter()
        .map(|n| facts.get(*n).and_then(|p| p.pass_wake.clone()))
        .collect::<Option<Vec<_>>>()
        .and_then(|all| all.into_iter().reduce(super::PassWake::worst));
    // GitHub #7443 -- what a node's code was seen to set and the analysis has
    // no charge for: a number beside it is no bound. A setting nobody saw is a
    // premise, which leaves the number with a gap.
    let mut unbounded = Vec::new();
    let mut why = Vec::new();
    let mut lets = false;
    for node in nodes {
        // Known whatever else is known of the node, or of another one.
        lets |= facts.get(node).is_some_and(|p| p.logical_execution_time);
        match facts.get(node) {
            None => why.push(format!(
                "the settings of the executor that runs `{node}` were not observed"
            )),
            Some(p) if p.opens_own_executor => why.push(format!(
                "the component that launches `{node}` opens an executor of its own, so the \
                 settings its code set cannot be attributed to the executor that runs `{node}`"
            )),
            Some(p) if p.narrow_trigger => unbounded.push(format!(
                "the executor that runs `{node}` has a trigger that can hold a ready \
                 callback back, which the analysis does not bound"
            )),
            // GitHub #7140 -- the function runs in every pass of every level on
            // the core, so its cost is in every level's response time.
            Some(p) if p.registers_wake_source => unbounded.push(format!(
                "the code of `{node}` registers a wake source, whose next-deadline \
                 function the executor calls on every pass under its lock: a cost no \
                 timing profile states"
            )),
            Some(_) => {}
        }
    }
    let gaps: BTreeMap<usize, String> = if why.is_empty() {
        BTreeMap::new()
    } else {
        let why = why.join("; ");
        levels.into_iter().map(|l| (l, why.clone())).collect()
    };
    if lets {
        for t in &mut core.tasks {
            t.extra_pass = true;
        }
    }
    core.pass_facts = Some(gaps);
    core.pass_unbounded = unbounded;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ftti_budget::tests::{AGE_100, HAZARD, model_yaml, parse},
        rta::{PassWake, PerRow, WakeEffect, WakeLevel, WakeSource},
    };

    // GitHub #6832.
    /// A per-row wake source becomes one source per contract row of the node
    /// the executor runs: `/sensor` publishes a 10 Hz rate row, `/handler`
    /// subscribes with an age bound.
    #[test]
    fn a_per_row_wake_source_is_read_against_each_nodes_rows() {
        let m = parse(&model_yaml(AGE_100, "", HAZARD, ""));
        let window = PassWake {
            complete: true,
            unattributed: Vec::new(),
            sources: vec![WakeSource {
                name: "monitor window".into(),
                on: WakeLevel::Boot,
                effect: WakeEffect::Turn,
                period_us: None,
                call_site: None,
                per_row: Some(PerRow::MonitorWindow),
                trigger: None,
            }],
        };
        let stated = ExecutorPass {
            pass_wake: Some(window),
            ..ExecutorPass::default()
        };
        let by_component = BTreeMap::from([
            (component_key("demo", "sensor"), stated.clone()),
            (component_key("demo", "handler"), stated),
        ]);
        let facts = executors_by_node(&m, &by_component);
        let sources = |n: &str| facts[n].pass_wake.as_ref().unwrap().sources.clone();
        let sensor = sources("/sensor");
        assert_eq!(sensor.len(), 1, "{sensor:?}");
        assert_eq!(sensor[0].name, "monitor window of `/sensor/scan`");
        assert_eq!(sensor[0].period_us, Some(100_000));
        assert_eq!(sensor[0].per_row, None);
        // `/handler` subscribes with a 100 ms age bound and a reaction: its
        // silence window.
        let handler = sources("/handler");
        assert_eq!(handler.len(), 1, "{handler:?}");
        assert_eq!(handler[0].name, "monitor window of `/handler/scan`");
        assert_eq!(handler[0].period_us, Some(100_000));
    }

    // GitHub #6820.
    #[test]
    fn a_port_handoff_reaches_only_a_tail_given_up_between_pieces() {
        use super::super::{Handoff, PassTail, TailLock};
        let stated = |tail| ExecutorPass {
            pass_tail: Some(PassTail {
                tail,
                handoff: Handoff::None,
            }),
            ..ExecutorPass::default()
        };
        let facts: ExecutorFacts = [
            ("/pieces".to_string(), stated(TailLock::PerPiece)),
            ("/whole".to_string(), stated(TailLock::WholeTail)),
            ("/silent".to_string(), ExecutorPass::default()),
        ]
        .into();
        let tail = |f: &ExecutorFacts, n: &str| f[n].pass_tail.map(|t| t.handoff);

        let on = with_port_handoff(&facts, true);
        assert_eq!(tail(&on, "/pieces"), Some(Handoff::PriorityHandoff));
        assert_eq!(
            tail(&on, "/whole"),
            Some(Handoff::None),
            "nothing to hand over"
        );
        assert_eq!(
            tail(&on, "/silent"),
            None,
            "a tail nobody states stays unstated"
        );

        let off = with_port_handoff(&on, false);
        assert_eq!(tail(&off, "/pieces"), Some(Handoff::None));
    }

    // GitHub #6820 -- 142's review: an unstated core count is not one core.
    #[test]
    fn a_port_handoff_is_credited_only_on_an_image_of_one_stated_core() {
        assert!(
            port_handoff_applies(true, Some(1)),
            "one stated core: one piece"
        );
        assert!(
            !port_handoff_applies(true, None),
            "unstated: charged the whole tail"
        );
        assert!(!port_handoff_applies(true, Some(2)), "several cores");
        assert!(
            !port_handoff_applies(false, Some(1)),
            "a port that states none"
        );
    }
}
