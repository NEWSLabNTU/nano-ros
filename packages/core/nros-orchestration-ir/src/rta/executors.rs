// GitHub #6713 -- the executors' pass facts, from the code that sets them.
//! What each executor's code set that decides whether an arrival waits one
//! more pass of its level: logical execution time, which samples every input
//! at the start of a pass, and a trigger that can hold a ready callback back.
//!
//! The facts are per executor, so per level: a level's executor is set by the
//! code of the nodes it runs. A level is stated only when every node on it
//! states its executor's settings; a level whose executor takes logical
//! execution time makes each of its arrivals wait one more pass; a narrow
//! trigger is not analysed, so its level keeps the gap and names it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::Core;
use crate::callback_record::CallbackRecord;

/// What one node's code set on the executor that runs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
            by_component.get(&key).map(|p| (fqn.clone(), *p))
        })
        .collect()
}

/// Fill `core`'s pass facts from `facts`, per level. `None` leaves every
/// level unstated, as nobody states them.
pub fn apply_executor_facts(
    core: &mut Core,
    records: &[CallbackRecord],
    facts: Option<&ExecutorFacts>,
) {
    let Some(facts) = facts else {
        core.pass_facts = None;
        return;
    };
    let node_of = |task: &str| {
        records
            .iter()
            .find(|r| r.callback == task)
            .map(|r| r.node.as_str())
    };
    let mut nodes: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
    for t in &core.tasks {
        // A task no record carries (the monitor check) is the executor's own.
        if let Some(n) = node_of(&t.name) {
            nodes.entry(t.level).or_default().insert(n);
        }
    }
    let mut gaps = BTreeMap::new();
    let mut lets = BTreeSet::new();
    for (level, members) in nodes {
        let mut why = Vec::new();
        for node in members {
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
                Some(p) if p.logical_execution_time => {
                    lets.insert(level);
                }
                Some(_) => {}
            }
        }
        if !why.is_empty() {
            gaps.insert(level, why.join("; "));
        }
    }
    for t in &mut core.tasks {
        if lets.contains(&t.level) && !gaps.contains_key(&t.level) {
            t.extra_pass = true;
        }
    }
    core.pass_facts = Some(gaps);
}
