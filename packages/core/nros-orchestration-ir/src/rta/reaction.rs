// GitHub #6820 R6, finishing GitHub #6714 -- the contract monitors' reaction
// hook runs the application's code under the executor's hold: at the head of
// the boot level's pass (`run_contract_monitors`, `check_route_deadlines` in
// nros-node's `executor/spin.rs`) and after a callback whose routes are
// judged (`route_judge`). Its cost is its own entry in the WCET profile
// (`[hooks.reaction]`), never a reaction path's boundary, and every call one
// check can make is charged: R6 supersedes #6714's "at most once per pass".
// The deadline-miss check after a callback (`check_deadline_miss`) is a
// third caller: a sched context whose action is `fault` calls the hook when
// no fault handler is set (GitHub #6820, 142's R6 fix).
//! The contract monitors' reaction hook: application code the executor calls
//! under its lock, with no release between calls.
//!
//! The executor calls it from two places:
//!
//! - **at the head of the boot level's pass**, once for each detected hazard
//!   whose reaction states a safe state and once for each supervised route
//!   past its deadline. One check can find all of them at once;
//! - **after a callback**, once for each supervised route whose output that
//!   callback published past its deadline, and once more when the callback
//!   runs under a sched context whose deadline action is `fault` and it
//!   missed that deadline: with no fault handler set, the executor calls the
//!   hook in its place. Whether a fault handler is set is a fact of the
//!   application's code the model does not carry, so the analysis counts the
//!   call as made.
//!
//! A reaction runs exactly when a fault is happening, when the bound matters
//! most, so every call one check can make is charged as made. The calls at
//! the head of the pass lengthen the boot level's hold, the blocking a more
//! urgent level suffers from it. The calls after a callback lengthen that
//! callback's own hold: they are in its C, so in its own response and in the
//! blocking and interference it causes.
//!
//! The hook belongs to an executor, not to a node: `set_reaction_hook`
//! installs it on one executor, and a generated entry installs the
//! application's one hook function on every executor that holds the monitor
//! tables. So its cost is one entry of the image's WCET profile,
//! `[hooks.reaction]`; unstated, it is the missing fact `execution-time`
//! naming the hook.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{Core, Evidence, Gap, Refusal, Suspension, gap};

/// The reaction hook as the analysis charges it: its cost, and how many
/// times each place the executor calls it can call it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ReactionHook {
    /// One run's C with a bounded wait counted, µs; `None` when the WCET
    /// profile states none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    /// Its wait mid-run as its entry states it; `None` when unstated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspension: Option<Suspension>,
    /// The calls one contract-monitor check at the head of the boot level's
    /// pass can make: every supervised route, and every hazard whose reaction
    /// states a safe state.
    #[serde(skip_serializing_if = "is_zero")]
    pub at_check: u32,
    /// The calls the judging after one callback can make, by callback: the
    /// supervised routes whose output a path it runs publishes.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub after: BTreeMap<String, u32>,
    /// The callbacks a sched context whose deadline action is `fault` runs,
    /// each with that sched task's name: the deadline check after each of
    /// their jobs can call the hook once.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub on_fault: BTreeMap<String, String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl ReactionHook {
    /// Whether nothing calls it.
    #[must_use]
    pub fn is_quiet(&self) -> bool {
        self.at_check == 0 && self.after.is_empty() && self.on_fault.is_empty()
    }
}

/// The reaction hook of the image `model` describes: its cost from `wcet`'s
/// `[hooks.reaction]`, and its calls from the model's monitor rows. `m1`
/// says which callback runs which path. A model whose rows do not lower is
/// refused by every road before this, so it reads as calling nothing.
///
/// A callback's sched context is the sched task its node is bound to
/// (`execution.bindings`, by node or by one of its groups), and its deadline
/// action that task's `deadline_policy` as the contract states it or, where
/// the contract abstains, as the task table authors it. Group membership is a
/// fact of the node's code, so a node with any group bound to a `fault` task
/// has every callback counted.
#[must_use]
pub fn reaction_hook(
    model: &ros_launch_manifest_model::SystemModel,
    wcet: Option<&crate::wcet::WcetProfile>,
    m1: &crate::callback_record::M1,
) -> ReactionHook {
    use crate::contract_monitors::{age_rows, hazard_rows, monitor_rows};
    let rows = monitor_rows(model).unwrap_or_default();
    let ages = age_rows(model).unwrap_or_default();
    // The rows `route_overdue` and `route_judge` call the hook for.
    let supervised: BTreeSet<&str> = rows
        .iter()
        .filter(|r| r.route_deadline_ms > 0 && r.route_max_latency_ms > 0)
        .map(|r| r.fqn.as_str())
        .collect();
    let hazards = hazard_rows(model, &rows, &ages)
        .iter()
        .filter(|h| h.reaction_id != 0)
        .count();
    let mut judged: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for (callback, path) in &m1.carries {
        let Some(p) = model.contracts.node_paths.get(path) else {
            continue;
        };
        for out in p.output.iter().filter(|o| supervised.contains(o.as_str())) {
            judged
                .entry(callback.clone())
                .or_default()
                .insert(out.as_str());
        }
    }
    let mut hook = ReactionHook {
        at_check: u32::try_from(supervised.len() + hazards).unwrap_or(u32::MAX),
        after: judged
            .into_iter()
            .map(|(cb, outs)| (cb, u32::try_from(outs.len()).unwrap_or(u32::MAX)))
            .collect(),
        on_fault: on_fault(model, m1),
        ..ReactionHook::default()
    };
    if let Some(cost) = wcet.and_then(crate::wcet::WcetProfile::reaction_hook) {
        hook.c_us = cost.exec_ms.map(crate::callback_record::us_up);
        hook.evidence = cost.evidence;
        hook.suspension = cost.suspension;
    }
    hook
}

/// The callbacks whose sched context faults on a missed deadline, each with
/// its sched task ([`ReactionHook::on_fault`]).
fn on_fault(
    model: &ros_launch_manifest_model::SystemModel,
    m1: &crate::callback_record::M1,
) -> BTreeMap<String, String> {
    use crate::violation_agreement::{ViolationAction, bound_node, contract_deadline_policies};
    // A divergent contract refuses the build before this; read it as the
    // authored table alone.
    let contract = contract_deadline_policies(model).unwrap_or_default();
    let faults = |task: &str| {
        contract
            .get(task)
            .map(String::as_str)
            .or_else(|| {
                model
                    .execution
                    .tasks
                    .get(task)
                    .and_then(|t| t.deadline_policy.as_deref())
            })
            .and_then(ViolationAction::from_sched_task_str)
            == Some(ViolationAction::Fault)
    };
    let mut by_node: BTreeMap<&str, &str> = BTreeMap::new();
    for (key, task) in &model.execution.bindings {
        if faults(task) {
            by_node.entry(bound_node(key, model)).or_insert(task);
        }
    }
    m1.callbacks
        .iter()
        .filter_map(|c| {
            by_node
                .get(c.node.as_str())
                .map(|t| (c.callback.clone(), (*t).to_string()))
        })
        .collect()
}

/// What the head-of-pass calls add to the boot level's hold
/// ([`ReactionHook::at_check`] runs of the hook), from `core`'s hook. `Ok(0)`
/// when nothing calls it there; `Ok` with an unstated cost names it in
/// `missing`, an unstated wait in `gaps`; a wait with no bound is refused.
pub(super) fn at_check(
    core: &Core,
    missing: &mut Vec<Gap>,
    gaps: &mut Vec<Gap>,
    evidence: &mut Vec<Evidence>,
) -> Result<u64, Refusal> {
    let hook = &core.reaction_hook;
    let n = u64::from(hook.at_check);
    if n == 0 {
        return Ok(0);
    }
    let shown = format!(
        "the reaction hook, which one contract-monitor check at the head of the boot level's \
         pass can call {n} time{} (every supervised route and every hazard with a reaction \
         firing at once)",
        if n == 1 { "" } else { "s" }
    );
    match (hook.c_us, hook.suspension) {
        (_, Some(Suspension::Unbounded)) => Err(Refusal {
            construct: format!("a wait mid-run with no bound in {shown}"),
            rule: "a wait mid-run is charged as execution time, so it needs a bound",
        }),
        (None, _) => {
            missing.push(unstated(&shown));
            Ok(0)
        }
        (Some(c), s) => {
            let s_us = match s {
                Some(Suspension::Bounded { s_us }) => s_us,
                None => {
                    gaps.push(unstated_wait());
                    0
                }
                _ => 0,
            };
            evidence.push(hook.evidence.unwrap_or(Evidence::Declared));
            Ok(n * (c + s_us))
        }
    }
}

/// The missing execution time of the hook, as `shown` names its calls.
fn unstated(shown: &str) -> Gap {
    gap(
        "execution-time",
        &format!(
            "no execution time (C) is stated for {shown}: the WCET profile states no bound \
             under `[hooks.reaction]`"
        ),
    )
}

fn unstated_wait() -> Gap {
    gap(
        "self-suspension",
        "whether the reaction hook waits mid-run is not stated (`suspension` beside its bound \
         under `[hooks.reaction]`), so a wait is not in the bound",
    )
}

/// Add the hook's calls after each callback to that callback's C: each
/// callback `core.reaction_hook` names runs the hook once per supervised
/// route it can judge late, and once if its sched context faults on a missed
/// deadline, inside its own hold. With the hook's cost unstated, the
/// callback's C is unstated too, and its gap names the hook.
pub(super) fn apply_after_callbacks(core: &mut Core) {
    let hook = core.reaction_hook.clone();
    for t in &mut core.tasks {
        let routes = hook.after.get(&t.name).copied().unwrap_or(0);
        let fault = hook.on_fault.get(&t.name);
        let n = u64::from(routes) + u64::from(fault.is_some());
        if n == 0 {
            continue;
        }
        let mut why = Vec::new();
        if routes > 0 {
            why.push("once for each supervised route it publishes past its deadline".to_string());
        }
        if let Some(task) = fault {
            why.push(format!(
                "once when it misses the deadline of sched task `{task}`, whose action is \
                 `fault`, with no fault handler known to be set"
            ));
        }
        let shown = format!(
            "the reaction hook, which `{}` can call {n} time{} after it runs ({})",
            t.name,
            if n == 1 { "" } else { "s" },
            why.join("; ")
        );
        let Some(c) = hook.c_us else {
            let mut g = unstated(&shown);
            if t.c_us.is_none() && t.c_unstated.is_none() {
                g.reason = format!(
                    "`{}` states no execution time (C), and {}",
                    t.name, g.reason
                );
            }
            t.c_us = None;
            t.c_unstated = Some(g);
            continue;
        };
        t.evidence = t.evidence.min(hook.evidence.unwrap_or(Evidence::Declared));
        let calls = std::iter::repeat_n(hook.suspension, usize::try_from(n).unwrap_or(usize::MAX));
        match Suspension::sum(std::iter::once(t.suspension).chain(calls)) {
            Some(s) => {
                t.c_us = t.c_us.map(|own| own + n * c);
                t.suspension = Some(s);
            }
            // A wait unstated on either side: the stated waits are folded
            // into C, so none is lost, and the wait left unstated is the
            // core's `self-suspension` gap.
            None => {
                let s_of = |s: Option<Suspension>| match s {
                    Some(Suspension::Bounded { s_us }) => s_us,
                    _ => 0,
                };
                t.c_us = t
                    .c_us
                    .map(|own| own + s_of(t.suspension) + n * (c + s_of(hook.suspension)));
                t.suspension = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ftti_budget::tests::{AGE_100, HAZARD, model_yaml, parse};

    /// The handler's stop path states a safe state, so a hazard reacting by
    /// it has a reaction the hook starts.
    const SAFE_STATE: &str = "      safe_state:\n        emits: /handler/stop\n        \
                              settle_ms: 30.0\n";
    const SUPERVISED: &str = "      supervise:\n        route_deadline_ms: 20.0\n        \
                              reaction: /handler/stop_path\n        mechanism: executor\n";

    /// Two hazards guarded by the same topic, so one check can detect both.
    fn two_hazards() -> String {
        format!(
            "{HAZARD}      ftti_ms: 500.0\n    demo.launch.xml/scan_stale:\n{HAZARD}      \
             ftti_ms: 500.0\n"
        )
    }

    fn hook_of(path_extra: &str) -> ReactionHook {
        let m = parse(&model_yaml(AGE_100, path_extra, &two_hazards(), ""));
        let m1 = crate::callback_record::s1(&m, None);
        reaction_hook(&m, None, &m1)
    }

    /// The callbacks that run the stop path, whose output is supervised.
    fn carriers() -> Vec<String> {
        let m = parse(&model_yaml(AGE_100, SUPERVISED, &two_hazards(), ""));
        let m1 = crate::callback_record::s1(&m, None);
        m1.carries
            .iter()
            .filter(|(_, p)| p == "/handler/stop_path")
            .map(|(c, _)| c.clone())
            .collect()
    }

    #[test]
    fn every_hazard_and_route_one_check_can_fire_is_a_call() {
        let hazards = hook_of(SAFE_STATE);
        assert_eq!(hazards.at_check, 2, "{hazards:?}");
        assert!(hazards.after.is_empty(), "no supervised route: {hazards:?}");
        // A supervised route is one more call at the check, and one after
        // the callback whose path publishes its output.
        let both = hook_of(&format!("{SAFE_STATE}{SUPERVISED}"));
        assert_eq!(both.at_check, 3, "{both:?}");
        let carriers = carriers();
        assert!(!carriers.is_empty());
        assert_eq!(
            both.after,
            carriers.into_iter().map(|c| (c, 1)).collect(),
            "{both:?}"
        );
        // A hazard whose reaction states no safe state starts nothing.
        assert_eq!(hook_of("").at_check, 0);
        assert!(hook_of("").is_quiet());
    }

    /// The handler's callbacks, under a sched task whose deadline action is
    /// `policy`.
    fn on_fault_of(policy: &str) -> BTreeMap<String, String> {
        let m = parse(&model_yaml(
            AGE_100,
            "",
            &two_hazards(),
            &format!("      deadline_policy: {policy}\n"),
        ));
        let m1 = crate::callback_record::s1(&m, None);
        reaction_hook(&m, None, &m1).on_fault
    }

    // GitHub #6820 R6 fix.
    #[test]
    fn a_fault_sched_task_counts_one_call_after_each_of_its_callbacks() {
        let fault = on_fault_of("fault");
        assert!(!fault.is_empty());
        assert!(
            fault
                .iter()
                .all(|(cb, task)| cb.starts_with("/handler/") && task == "rt"),
            "{fault:?}"
        );
        for policy in ["warn", "skip", "ignore"] {
            assert!(on_fault_of(policy).is_empty(), "{policy}");
        }
    }

    #[test]
    fn the_hooks_cost_is_its_own_entry_in_the_wcet_profile() {
        let m = parse(&model_yaml(AGE_100, SAFE_STATE, &two_hazards(), ""));
        let m1 = crate::callback_record::s1(&m, None);
        let wcet: crate::wcet::WcetProfile = toml::from_str(
            "cpu = \"cortex-m7\"\nclock_hz = 1000000\nprofile = \"release\"\n\
             measured_at_commit = \"c0ffee\"\ncounter_valid = true\n\
             source = \"nros.wcet.measurements/1\"\n\n[hooks.reaction]\n\
             min_observed_cycles = 10\nmax_observed_cycles = 20\niterations = 30\n\
             bound_cycles = 400\nsuspension = \"none\"\n",
        )
        .expect("parse");
        let hook = reaction_hook(&m, Some(&wcet), &m1);
        assert_eq!(hook.c_us, Some(400));
        assert_eq!(hook.suspension, Some(Suspension::None));
        assert_eq!(hook.evidence, Some(Evidence::Declared));
        assert_eq!(reaction_hook(&m, None, &m1).c_us, None);
    }
}
