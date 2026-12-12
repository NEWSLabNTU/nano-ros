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
//! The derivation's findings leave as coded [`Diagnostic`]s, each at a lint
//! level the driver decides (RFC-0151 D4): the lint's default, raised to
//! `deny` on a safety image. A road prints [`Compilation::report`] and stops
//! when it carries an error; it never decides a level itself.

// RFC-0151 M1 (#6326).

use std::collections::BTreeMap;

pub use nros_diagnostic_codes::{Diag, Level};
use nros_orchestration_ir::{
    CallbackGroupDecl,
    callback_record::ReleaseKind,
    derive::{
        DerivedSchedule, ImageFacts, derive_sched_tasks_in_plan_with_facts, supervised_nodes,
    },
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

/// How to compile. The image's `[lints]` table joins it next.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {}

/// One finding, coded and at its level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Its code.
    pub diag: Diag,
    /// The level this image gives it.
    pub level: Level,
    /// What it is about: a node, a callback, or `<system>`.
    pub subject: String,
    /// The derivation's reason.
    pub message: String,
}

/// What a road prints, and whether it must stop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// One line per diagnostic at `warn` or above, in order.
    pub lines: Vec<String>,
    /// The diagnostics at `deny` or `forbid`, rendered whole, when any.
    pub error: Option<String>,
}

/// The result every road renders.
#[derive(Debug)]
pub struct Compilation {
    /// The derived schedule: the sched tasks, overrides and placements the
    /// roads emit.
    pub schedule: DerivedSchedule,
    /// Whether the image is a safety image: its contract supervises a deadline.
    pub safety: bool,
    /// The derivation's findings, coded and leveled.
    pub diagnostics: Vec<Diagnostic>,
}

/// The lints a safety image raises to `deny`: a guarantee it relies on is
/// shown broken or unbounded. `rt-premise` and `rt-realization` stay at their
/// default for now; raising them is a ruling (RFC-0151 Q8).
pub const SAFETY_DENY: &[&str] = &["rt-unbounded-release", "rt-deadline-infeasible"];

/// The code for a degradation of this dimension, `None` for a dimension
/// nothing maps yet (the gate test below keeps that set empty).
#[must_use]
pub fn diag_for(dim: &str) -> Option<Diag> {
    Some(match dim {
        "unanalysable" => Diag::RtUnboundedRelease,
        "out_of_analysis" => Diag::RtOutOfAnalysis,
        "feasibility" | "utilization" => Diag::RtDeadlineInfeasible,
        "level" | "level-cap" => Diag::RtLevelMerged,
        "priority" | "deadline" | "budget" | "placement" | "cores" | "sched_task"
        | "no_task_binding" => Diag::RtNotRealized,
        "kernel-overhead" | "rmw-backend" | "pass-facts" | "slot-rmw" | "floating-work"
        | "served-release" | "rmw-locks" | "self-suspension" | "interrupts" | "queue-depth" => {
            Diag::RtPremiseUnstated
        }
        _ => return None,
    })
}

impl Diagnostic {
    /// One line: the head, the subject and reason, and where to read more.
    #[must_use]
    pub fn line(&self) -> String {
        let e = self.diag.entry();
        let head = if self.level.is_error() {
            "error"
        } else {
            "warning"
        };
        let lint = e
            .lint
            .map(|l| format!("lint {}; ", l.name))
            .unwrap_or_default();
        format!(
            "{head}[{}]: {}: {} ({lint}explain: nros code show {})",
            e.code, self.subject, self.message, e.code
        )
    }
}

impl Compilation {
    /// What `road` prints: every diagnostic not at `allow`, one line each,
    /// prefixed with the road's name, and the error when any is at `deny`.
    #[must_use]
    pub fn report(&self, road: &str) -> Report {
        let mut out = Report::default();
        let mut errors = Vec::new();
        for d in &self.diagnostics {
            if d.level == Level::Allow {
                continue;
            }
            out.lines.push(format!("{road}: {}", d.line()));
            if d.level.is_error() {
                errors.push(format!("{}\n  help: {}", d.line(), d.diag.entry().remedy));
            }
        }
        if !errors.is_empty() {
            out.error = Some(format!(
                "{road}: this image supervises a deadline, so {} finding(s) at `deny` stop the \
                 build:\n{}",
                errors.len(),
                errors.join("\n")
            ));
        }
        out
    }
}

/// Code and level the schedule's findings: every degradation, and every
/// callback left out of the steady-state analysis.
fn diagnostics_of(schedule: &DerivedSchedule, safety: bool) -> Vec<Diagnostic> {
    let deny: &[&str] = if safety { SAFETY_DENY } else { &[] };
    let leveled = |diag: Diag, subject: String, message: String| Diagnostic {
        diag,
        level: nros_diagnostic_codes::level(diag.entry(), &[], deny),
        subject,
        message,
    };
    let mut out = Vec::new();
    for d in &schedule.degradations {
        // A dimension with no code still reaches the user, as a realization
        // finding; the test `every_dimension_has_a_code` keeps that empty.
        let diag = diag_for(d.dim).unwrap_or(Diag::RtNotRealized);
        out.push(leveled(
            diag,
            d.node.clone(),
            format!("[{}] {}", d.dim, d.reason),
        ));
    }
    for r in &schedule.callback_records {
        if r.release == ReleaseKind::OneShot {
            out.push(leveled(
                Diag::RtOutOfAnalysis,
                r.callback.clone(),
                "it runs once, so it is out of the steady-state analysis".to_string(),
            ));
        }
    }
    out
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
    let schedule = derive_sched_tasks_in_plan_with_facts(
        inputs.model,
        target.rtos,
        inputs.callback_groups,
        plan,
        inputs.facts,
    );
    let safety = !supervised_nodes(inputs.model).is_empty();
    let diagnostics = diagnostics_of(&schedule, safety);
    Compilation {
        schedule,
        safety,
        diagnostics,
    }
}

#[cfg(test)]
mod tests;
