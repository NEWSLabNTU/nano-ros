//! The real-time compiler's one driver (RFC-0151 D6).
//!
//! Every road that builds an image's schedule calls [`compile`]: the C/C++
//! entry road (`nros codegen entry`), the system bake (`nros
//! codegen-system`) and the `nros::main!` proc macro. A road only renders the
//! [`Compilation`]: it decides no severity, filters no finding and calls no
//! derivation itself, so the three cannot derive one image two ways (rlm's
//! design issue 52). `check-rt-driver-roads` keeps every road on this
//! function.
//!
//! This first step wraps today's derivation unchanged. Coded diagnostics with
//! lint levels, origins, and the readable levels arrive in later steps behind
//! the same signature.

// RFC-0151 M1 (#6326).

use std::collections::BTreeMap;

use nros_orchestration_ir::{
    CallbackGroupDecl,
    derive::{DerivedSchedule, ImageFacts, derive_sched_tasks_in_plan_with_facts},
    priority_plan::PriorityPlan,
    ros_launch_manifest_model::SystemModel,
};

/// What the image is built from.
#[derive(Clone, Copy, Debug)]
pub struct Inputs<'a> {
    /// The resolved model, its overlay already applied by the caller.
    pub model: &'a SystemModel,
    /// Each node's declared callback groups, keyed by node.
    pub callback_groups: &'a BTreeMap<String, Vec<CallbackGroupDecl>>,
    /// What the road resolved about the image that the model does not carry.
    pub facts: &'a ImageFacts,
}

/// What the image is built for.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    /// The sched-task RTOS key (`zephyr`, `freertos`, `posix`, ...).
    pub rtos: &'a str,
    /// The image's own priority plan, when the road has it (a Zephyr image's
    /// `.config`, or a board's RTIC plan). `None` projects the plan for
    /// [`Self::rtos`] ([`PriorityPlan::for_target`]).
    pub priority_plan: Option<&'a PriorityPlan>,
}

/// How to compile. Empty in this step; lint levels and `--emit` join it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {}

/// The result every road renders.
#[derive(Debug)]
pub struct Compilation {
    /// The derived schedule: the sched tasks, overrides and placements the
    /// roads emit, and the findings they surface.
    pub schedule: DerivedSchedule,
}

/// Compile one image's schedule.
pub fn compile(inputs: &Inputs<'_>, target: &Target<'_>, _opts: &Options) -> Compilation {
    let projected;
    let plan = match target.priority_plan {
        Some(p) => p,
        None => {
            projected = PriorityPlan::for_target(target.rtos);
            &projected
        }
    };
    Compilation {
        schedule: derive_sched_tasks_in_plan_with_facts(
            inputs.model,
            target.rtos,
            inputs.callback_groups,
            plan,
            inputs.facts,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The driver is today's derivation, unchanged: an empty model derives
    /// nothing either way, with or without a plan.
    #[test]
    fn compile_is_the_derivation() {
        let model = SystemModel::default();
        let groups = BTreeMap::new();
        let facts = ImageFacts::default();
        let inputs = Inputs {
            model: &model,
            callback_groups: &groups,
            facts: &facts,
        };
        let plan = PriorityPlan::for_target("zephyr");
        for pp in [None, Some(&plan)] {
            let got = compile(
                &inputs,
                &Target {
                    rtos: "zephyr",
                    priority_plan: pp,
                },
                &Options::default(),
            );
            let want =
                derive_sched_tasks_in_plan_with_facts(&model, "zephyr", &groups, &plan, &facts);
            assert_eq!(format!("{:?}", got.schedule), format!("{want:?}"));
        }
    }
}
