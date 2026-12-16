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
    model
        .structure
        .nodes
        .iter()
        .filter_map(|(fqn, n)| {
            let key = component_key(n.pkg.as_deref()?, n.exec.as_deref()?);
            by_component.get(&key).map(|p| (fqn.clone(), p.clone()))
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
        core.pass_tail = None;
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
    // GitHub #6832 -- the same for the wake sources: stated only when every
    // node's executor states them, and the union when they differ.
    core.pass_wake = nodes
        .iter()
        .map(|n| facts.get(*n).and_then(|p| p.pass_wake.clone()))
        .collect::<Option<Vec<_>>>()
        .and_then(|all| all.into_iter().reduce(super::PassWake::worst));
    let mut why = Vec::new();
    let mut lets = false;
    for node in nodes {
        match facts.get(node) {
            None => why.push(format!(
                "the settings of the executor that runs `{node}` were not observed"
            )),
            Some(p) if p.opens_own_executor => why.push(format!(
                "the component that launches `{node}` opens an executor of its own, so the \
                 settings its code set cannot be attributed to the executor that runs `{node}`"
            )),
            Some(p) if p.narrow_trigger => why.push(format!(
                "the executor that runs `{node}` has a trigger that can hold a ready \
                 callback back, which the analysis does not bound"
            )),
            Some(p) if p.logical_execution_time => lets = true,
            Some(_) => {}
        }
    }
    let gaps: BTreeMap<usize, String> = if why.is_empty() {
        BTreeMap::new()
    } else {
        let why = why.join("; ");
        levels.into_iter().map(|l| (l, why.clone())).collect()
    };
    if lets && gaps.is_empty() {
        for t in &mut core.tasks {
            t.extra_pass = true;
        }
    }
    core.pass_facts = Some(gaps);
}
