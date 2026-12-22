//! Step S2 of the real-time derivation: from callbacks to the dispatch structure.
//!
//! [`s2`] takes M1 ([`crate::callback_record::s1`]) to M2: for every callback
//! its callback group, the group's type, its sched task and the task's core,
//! each with the rule that decided it, plus the exclusion relation `excl`
//! and the degradations. [`np`] adds the non-preemption relation once S5 has
//! assigned levels. [`group_levels`] gives every member of a mutually
//! exclusive group one level and refuses a pin that would split the group.
//! [`outcome`] runs S1 then S2 and makes the safety refusal an output rather
//! than an error; [`outcome_with_levels`] adds the group-level step.
//!
//! # Where a callback's group comes from
//!
//! The SystemModel binds GROUPS to sched tasks (`execution.bindings`,
//! `"<node>/<group>" -> task`), but it does not say which callback is in which
//! group: that is a fact of the node's code. So S2 takes it as an input,
//! [`CodeGroups`], keyed by node, each declared group naming its members. A
//! road that has no member list (the cmake `CALLBACK_GROUPS` keyword and the
//! source-metadata sidecar carry group ids only) passes the groups with empty
//! member sets, and every callback then reaches S2.R2, the node's default
//! group.

use std::collections::{BTreeMap, BTreeSet};

use ros_launch_manifest_model::SystemModel;
use serde::Serialize;

use crate::{
    CallbackGroupDecl, DEFAULT_SCHED_TASK,
    callback_record::{CallbackKind, CallbackRecord, FixedPointFollows, M1, Rule, RuleDegradation},
    rtos_realizer::{SchedCaps, sched_caps_for},
    wcet::WcetProfile,
};

/// The target S2 places on: its sched-task key (`zephyr`, `freertos`, ...)
/// and its capability record.
#[derive(Clone, Debug)]
pub struct DispatchTarget {
    pub rtos: String,
    pub caps: SchedCaps,
}

impl DispatchTarget {
    /// The target with its platform's capability record
    /// ([`sched_caps_for`]).
    pub fn for_rtos(rtos: &str) -> Self {
        DispatchTarget {
            rtos: rtos.to_string(),
            caps: sched_caps_for(rtos),
        }
    }
}

/// The callback groups each node's code declares, with their members.
#[derive(Clone, Debug, Default)]
pub struct CodeGroups {
    /// Node FQN -> its declared groups, in declaration order.
    pub nodes: BTreeMap<String, Vec<DeclaredGroup>>,
}

/// One declared callback group.
#[derive(Clone, Debug)]
pub struct DeclaredGroup {
    pub decl: CallbackGroupDecl,
    /// The callbacks in it, by local name (the endpoint or path name, without
    /// the node prefix).
    pub members: BTreeSet<String>,
}

/// A callback group's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupType {
    MutuallyExclusive,
    Reentrant,
}

/// The sched task a callback runs on.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub enum TaskRef {
    /// An authored sched task, a pin (S2.R3).
    Authored(String),
    /// The derived task S5 assigns (S2.R4); its name is S5's.
    Derived,
    /// The default sched task, by degradation (S2.R5).
    Default,
}

/// One callback's place in the dispatch structure.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Dispatch {
    pub node: String,
    /// `"<node FQN>/<group id>"`; the node's default group is
    /// `"<node FQN>/default"`.
    pub group: String,
    pub group_type: GroupType,
    pub task: TaskRef,
    /// The core, when the task states one; `None` is unpinned.
    pub core: Option<u32>,
    /// The S2 rules that fired for this callback, in rule order.
    pub rules: Vec<Rule>,
}

/// S2's output, M2.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct M2 {
    /// Callback -> its dispatch.
    pub dispatch: BTreeMap<String, Dispatch>,
    /// excl(κ, κ'), both orders of every pair (the relation is symmetric).
    pub excl: BTreeSet<(String, String)>,
    pub degradations: Vec<RuleDegradation>,
}

/// The id of a node's default group, the group a callback in no declared
/// group belongs to. It is the id a bare `"<node>"` model binding binds
/// ([`crate::entry_groups::node_group_bindings`]).
pub const DEFAULT_GROUP: &str = DEFAULT_SCHED_TASK;

fn local(callback: &str) -> &str {
    callback
        .rsplit_once('/')
        .map(|(_, l)| l)
        .unwrap_or(callback)
}

fn group_type(decl: &CallbackGroupDecl) -> GroupType {
    if decl.r#type == "Reentrant" {
        GroupType::Reentrant
    } else {
        GroupType::MutuallyExclusive
    }
}

/// The derivation's callback-group map, the shape every road feeds
/// [`crate::entry_groups::declined`]: bare node name -> its rows.
fn derivation_groups(
    model: &SystemModel,
    m1: &M1,
    groups: &CodeGroups,
) -> BTreeMap<String, Vec<CallbackGroupDecl>> {
    let nodes: BTreeSet<&str> = model
        .structure
        .nodes
        .keys()
        .map(String::as_str)
        .chain(m1.callbacks.iter().map(|c| c.node.as_str()))
        .collect();
    let mut out = BTreeMap::new();
    for fqn in nodes {
        let declared: Vec<String> = groups
            .nodes
            .get(fqn)
            .into_iter()
            .flatten()
            .map(|g| g.decl.id.clone())
            .collect();
        let rows = crate::entry_groups::node_callback_groups(
            &declared,
            &crate::entry_groups::node_group_bindings(model, fqn),
        );
        if !rows.is_empty() {
            out.insert(local(fqn).to_string(), rows);
        }
    }
    out
}

/// Step S2 with no declared groups: every callback in its node's default
/// group (S2.R2).
pub fn s2(m1: &M1, model: &SystemModel, target: &DispatchTarget) -> M2 {
    s2_with_groups(m1, model, target, &CodeGroups::default())
}

/// Step S2: M1, the groups the code declares, the model's bindings and
/// sched tasks, and the target's capabilities, to M2.
pub fn s2_with_groups(
    m1: &M1,
    model: &SystemModel,
    target: &DispatchTarget,
    groups: &CodeGroups,
) -> M2 {
    let derivation = derivation_groups(model, m1, groups);
    // "The image derives its schedule": the shared predicate every road asks.
    let derives = crate::entry_groups::declined(model, &target.rtos, &derivation).is_none();

    let mut out = M2::default();
    let mut members: BTreeMap<String, (GroupType, Vec<String>)> = BTreeMap::new();

    for cb in &m1.callbacks {
        let node = cb.node.as_str();
        let mut rules = Vec::new();
        let declared = groups.nodes.get(node).into_iter().flatten();
        // RFC-0150 S2.R1 - a group the node's code declares for the entity.
        // A callback named by two declared groups takes the first.
        let found = declared
            .clone()
            .find(|g| g.members.contains(local(&cb.callback)));
        let (group_id, gtype, code_task) = match found {
            Some(g) => {
                rules.push(Rule::S2R1);
                (
                    g.decl.id.clone(),
                    group_type(&g.decl),
                    Some(g.decl.sched_task.clone()),
                )
            }
            None => {
                // RFC-0150 S2.R2 - the node's default group, mutually
                // exclusive. Also where every callback lands when the code's
                // groups carry no member list: the model alone cannot
                // attribute a callback to a group.
                rules.push(Rule::S2R2);
                (
                    DEFAULT_GROUP.to_string(),
                    GroupType::MutuallyExclusive,
                    None,
                )
            }
        };

        // The group's task binding: the model's, else the code's own.
        let bound = crate::entry_groups::node_group_bindings(model, node)
            .get(&group_id)
            .cloned()
            .or(code_task)
            .filter(|t| t != DEFAULT_SCHED_TASK);
        let in_derivation = derivation
            .get(local(node))
            .is_some_and(|rows| rows.iter().any(|r| r.id == group_id));
        let (task, task_def) = match bound
            .as_ref()
            .and_then(|t| model.execution.tasks.get(t).map(|d| (t, d)))
        {
            Some((name, def)) => {
                // RFC-0150 S2.R3 - an authored sched task: a pin.
                rules.push(Rule::S2R3);
                (TaskRef::Authored(name.clone()), Some(def))
            }
            // A binding naming no `[tasks.*]` entry is refused before this
            // runs (`apply_model_execution`); here it reads as unbound.
            None if derives && in_derivation => {
                // RFC-0150 S2.R4 - the derived task of S5.
                rules.push(Rule::S2R4);
                (TaskRef::Derived, None)
            }
            None => {
                // RFC-0150 S2.R5 - degrade to the default task.
                rules.push(Rule::S2R5);
                out.degradations.push(RuleDegradation {
                    subject: cb.callback.clone(),
                    rule: Rule::S2R5,
                    dim: "no_task_binding".to_string(),
                    reason: format!(
                        "no task binding: group `{node}/{group_id}` names no sched task and \
                         the image derives none for it, so it runs on the default sched task"
                    ),
                });
                (TaskRef::Default, None)
            }
        };

        // The core: only a task that states one reaches S2.R6/R7. A derived
        // task is unpinned until the realizer places it (it places nothing
        // while `SchedCaps::n_cores` is unknown).
        let stated_core = task_def
            .and_then(|d| d.platform(&target.rtos))
            .and_then(|p| p.core);
        let core = match stated_core {
            Some(k) if target.caps.affinity => {
                // RFC-0150 S2.R6 - the stated core.
                rules.push(Rule::S2R6);
                Some(k)
            }
            Some(k) => {
                // RFC-0150 S2.R7 - degrade to the boot core.
                rules.push(Rule::S2R7);
                out.degradations.push(RuleDegradation {
                    subject: cb.callback.clone(),
                    rule: Rule::S2R7,
                    dim: "placement".to_string(),
                    reason: format!(
                        "placement not realized: its sched task states core {k}, and \
                         `{}` has no core affinity, so it runs on the boot core",
                        target.rtos
                    ),
                });
                Some(0)
            }
            None => None,
        };

        let group = format!("{node}/{group_id}");
        members
            .entry(group.clone())
            .or_insert((gtype, Vec::new()))
            .1
            .push(cb.callback.clone());
        out.dispatch.insert(
            cb.callback.clone(),
            Dispatch {
                node: node.to_string(),
                group,
                group_type: gtype,
                task,
                core,
                rules,
            },
        );
    }

    for (gtype, cbs) in members.values() {
        if cbs.len() < 2 {
            continue;
        }
        let rule = match gtype {
            // RFC-0150 S2.R8 - a mutually exclusive group excludes its
            // members pairwise.
            GroupType::MutuallyExclusive => Rule::S2R8,
            // RFC-0150 S2.R9 - so does a reentrant one, conservatively: the
            // executor treats every group as mutually exclusive within its
            // task.
            GroupType::Reentrant => Rule::S2R9,
        };
        for a in cbs {
            for b in cbs {
                if a != b {
                    out.excl.insert((a.clone(), b.clone()));
                }
            }
            if let Some(d) = out.dispatch.get_mut(a) {
                d.rules.push(rule);
            }
        }
    }
    out
}

/// The non-preemption relation NP, once S5 has assigned levels
/// (`callback -> level`, 0 the most urgent).
///
/// A callback with no level is in no pair: its urgency is not known yet.
pub fn np(m2: &M2, levels: &BTreeMap<String, u8>) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for (a, da) in &m2.dispatch {
        let Some(la) = levels.get(a) else { continue };
        for (b, db) in &m2.dispatch {
            if a == b {
                continue;
            }
            let Some(lb) = levels.get(b) else { continue };
            // RFC-0150 S2.R10 - one worker runs a level on a core; a started
            // callback runs to completion.
            if la == lb && da.core == db.core {
                out.insert((a.clone(), b.clone()));
            }
            // RFC-0150 S2.R11 - a less urgent member of κ's exclusive group
            // holds the group.
            if lb > la && m2.excl.contains(&(a.clone(), b.clone())) {
                out.insert((a.clone(), b.clone()));
            }
        }
    }
    out
}

/// One callback the build refuses: an unanalysable callback on a safety
/// image, or a member of a mutually exclusive group a pin would split.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Refusal {
    pub callback: String,
    pub kind: CallbackKind,
    /// The rule that refused it: S1.R6, R7, R8 or R10 (unanalysable), or
    /// S2.R12 (a split group).
    pub rule: Rule,
    /// Why, in one line.
    pub reason: String,
    /// The contract keys that would bound it; empty when no key can (an
    /// action, a split group).
    pub missing_keys: Vec<String>,
}

/// Every unanalysable callback of `m1`, as the refusal a safety image (a
/// path carries `supervise:`) makes of it: the rule, the reason and the
/// contract keys that would bound it. With [`FixedPointFollows::Yes`] a
/// release derived later is left to the fixed point that follows.
#[must_use]
pub fn safety_refusals(m1: &M1, follows: FixedPointFollows) -> Vec<Refusal> {
    m1.callbacks
        .iter()
        .filter(|r| follows.stops(r))
        .map(|r| Refusal {
            callback: r.callback.clone(),
            kind: r.kind,
            rule: r.release_rule.unwrap_or(r.rule),
            reason: unanalysable_reason(r),
            missing_keys: crate::callback_record::missing_keys(m1, r),
        })
        .collect()
}

/// The reason an unanalysable callback is refused on a safety image.
fn unanalysable_reason(r: &CallbackRecord) -> String {
    match r.release_rule.unwrap_or(r.rule) {
        // The contract grammar has no release key for an action yet (#6069).
        Rule::S1R8 => "no release key for actions".to_string(),
        Rule::S1R10 => match r.reason.as_deref() {
            Some(why) => format!("no release bound on {} ({why})", r.callback),
            None => format!("no release bound on {}", r.callback),
        },
        Rule::S1R6 => format!("no release bound on {}", r.callback),
        // GitHub #6812 -- its record's reason is internal to the analysis.
        Rule::S1R7 if r.release_derived_later() => format!(
            "no release bound on {} before the realized-level analysis, which derives it \
             from {}",
            r.callback,
            r.derived_from()
        ),
        _ => r
            .reason
            .clone()
            .unwrap_or_else(|| format!("no release bound on {}", r.callback)),
    }
}

/// What S2.R12 reads: the levels S5 ranks the callbacks at, and the levels
/// an authored binding pins some of them to. Both keyed by callback, 0 the
/// most urgent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LevelInputs {
    /// A callback's rank, when the derivation has one for it.
    pub ranks: BTreeMap<String, u8>,
    /// A callback's authored level (an authored task or level binding).
    /// A pin stands in place of the callback's rank.
    pub pins: BTreeMap<String, u8>,
}

/// Every callback's level once the mutually exclusive groups are kept
/// whole: a member of such a group takes the group's level, the most
/// urgent among its members' pins and ranks; any other callback keeps its
/// own pin or rank. A callback with neither gets no level, unless its
/// group has one.
///
/// Refused, one [`Refusal`] per member of each group it would split, when a
/// pin names a level other than its group's, or when the group's members
/// sit on different cores. `m2` is [`s2_with_groups`]'s output over `m1`;
/// a dispatch entry with no callback in `m1` is not read.
pub fn group_levels(
    m1: &M1,
    m2: &M2,
    levels: &LevelInputs,
) -> Result<BTreeMap<String, u8>, Vec<Refusal>> {
    let own = |cb: &str| levels.pins.get(cb).or(levels.ranks.get(cb)).copied();
    let mut out = BTreeMap::new();
    let mut exclusive: BTreeMap<&str, Vec<(&CallbackRecord, &Dispatch)>> = BTreeMap::new();
    for r in &m1.callbacks {
        let Some(d) = m2.dispatch.get(&r.callback) else {
            continue;
        };
        if d.group_type == GroupType::MutuallyExclusive {
            exclusive.entry(d.group.as_str()).or_default().push((r, d));
        } else if let Some(l) = own(&r.callback) {
            out.insert(r.callback.clone(), l);
        }
    }

    let mut refusals = Vec::new();
    for (group, members) in exclusive {
        // RFC-0150 S2.R12 - a mutually exclusive group takes ONE level, the
        // most urgent among its members, and one core. The executor does not
        // check the group when it dispatches; sharing one level and one core
        // (one worker) is what keeps its members apart, so a pin that would
        // move one member elsewhere is refused, never applied.
        let level = members.iter().filter_map(|(r, _)| own(&r.callback)).min();
        let moved: Vec<String> = members
            .iter()
            .filter_map(|(r, _)| {
                let pin = *levels.pins.get(&r.callback)?;
                (Some(pin) != level).then(|| format!("{} pinned to level {pin}", r.callback))
            })
            .collect();
        let cores: BTreeSet<Option<u32>> = members.iter().map(|(_, d)| d.core).collect();
        let mut why = Vec::new();
        if !moved.is_empty() {
            why.push(format!(
                "the group runs at level {}, and {}",
                level.map_or("-".to_string(), |l| l.to_string()),
                moved.join(", ")
            ));
        }
        if cores.len() > 1 {
            why.push(format!(
                "its members sit on {}",
                members
                    .iter()
                    .map(|(r, d)| format!(
                        "{} on core {}",
                        r.callback,
                        d.core.map_or("unpinned".to_string(), |c| c.to_string())
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if why.is_empty() {
            if let Some(l) = level {
                for (r, _) in &members {
                    out.insert(r.callback.clone(), l);
                }
            }
            continue;
        }
        let names: Vec<&str> = members.iter().map(|(r, _)| r.callback.as_str()).collect();
        let reason = format!(
            "mutually exclusive group `{group}` ({}) would be split across levels or cores: \
             {}; its members must share one level and one core",
            names.join(", "),
            why.join("; ")
        );
        for (r, _) in &members {
            refusals.push(Refusal {
                callback: r.callback.clone(),
                kind: r.kind,
                rule: Rule::S2R12,
                reason: reason.clone(),
                missing_keys: Vec::new(),
            });
        }
    }
    if refusals.is_empty() {
        Ok(out)
    } else {
        refusals.sort_by(|a, b| a.callback.cmp(&b.callback));
        Err(refusals)
    }
}

/// The outcome of S1 then S2: a refusal is an output, not an error.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// A safety image (a path carries `supervise:`) with an unanalysable
    /// callback.
    Refused {
        /// The nodes whose contract supervises a deadline.
        supervised: BTreeSet<String>,
        refusals: Vec<Refusal>,
    },
    Ok {
        m1: M1,
        m2: M2,
        /// S1's reports ([`crate::callback_record::s1_degradations`]); S2's
        /// are in `m2`.
        s1_degradations: Vec<RuleDegradation>,
        /// Every callback's level after [`group_levels`], when the caller
        /// gave levels ([`outcome_with_levels`]).
        #[serde(skip_serializing_if = "Option::is_none")]
        levels: Option<BTreeMap<String, u8>>,
    },
}

/// Steps S1 then S2, with the safety refusal as an output.
///
/// On a safety image every unanalysable callback is refused, naming the keys
/// that would bound it; on any other image it is one of
/// `s1_degradations`.
pub fn outcome(
    model: &SystemModel,
    wcet: Option<&WcetProfile>,
    target: &DispatchTarget,
    groups: &CodeGroups,
) -> Outcome {
    outcome_with_levels(model, wcet, target, groups, None)
}

/// [`outcome`], then, when `levels` is given, [`group_levels`]: a pin that
/// would split a mutually exclusive group refuses the build on any image.
pub fn outcome_with_levels(
    model: &SystemModel,
    wcet: Option<&WcetProfile>,
    target: &DispatchTarget,
    groups: &CodeGroups,
    levels: Option<&LevelInputs>,
) -> Outcome {
    let m1 = crate::callback_record::s1(model, wcet);
    let supervised = crate::derive::supervised_nodes(model);
    if !supervised.is_empty() {
        // #6264 - a build road does not call this yet, so the refusal does
        // not stop a build; `derive` prints it as "would refuse this build".
        // Steps S1 and S2 alone run no fixed point after them.
        let refusals = safety_refusals(&m1, FixedPointFollows::No);
        if !refusals.is_empty() {
            return Outcome::Refused {
                supervised,
                refusals,
            };
        }
    }
    let m2 = s2_with_groups(&m1, model, target, groups);
    let levels = match levels.map(|l| group_levels(&m1, &m2, l)).transpose() {
        Ok(levels) => levels,
        Err(refusals) => {
            return Outcome::Refused {
                supervised,
                refusals,
            };
        }
    };
    let s1_degradations = crate::callback_record::s1_degradations(&m1);
    Outcome::Ok {
        m1,
        m2,
        s1_degradations,
        levels,
    }
}
