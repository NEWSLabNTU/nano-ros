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
    derive::{DerivedSchedule, ImageFacts},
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

/// How to compile.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The image's `[lints]` table, checked ([`lint_table`]). It outranks the
    /// safety profile and the defaults; it cannot lower a `forbid` or a hard
    /// error.
    pub lints: Vec<(String, Level)>,
    /// Run each level's validator in a release build too. A debug build and
    /// every test run them always; a release build only when asked, so a
    /// compiler bug the validator would catch cannot stop a build that did
    /// not ask.
    pub validate_levels: bool,
}

/// Check a `system.toml`'s `[lints]` table (`origin` names the file): every
/// name must be a lint some code has, and every level one of `allow`, `warn`,
/// `deny` or `forbid`. A misspelled lint is refused rather than ignored, so
/// a table can never silently do nothing.
pub fn lint_table(
    raw: &BTreeMap<String, String>,
    origin: &str,
) -> Result<Vec<(String, Level)>, String> {
    let known: Vec<&str> = nros_diagnostic_codes::ALL
        .iter()
        .filter(|e| e.is_live())
        .filter_map(|e| e.lint.map(|l| l.name))
        .collect();
    raw.iter()
        .map(|(name, level)| {
            if !known.contains(&name.as_str()) {
                return Err(format!(
                    "{origin}: `[lints] {name}` names no lint; the lints are: {}",
                    known.join(", ")
                ));
            }
            let l = Level::parse(level).ok_or_else(|| {
                format!(
                    "{origin}: `[lints] {name} = \"{level}\"` is not a level; use \"allow\", \
                     \"warn\", \"deny\" or \"forbid\""
                )
            })?;
            Ok((name.clone(), l))
        })
        .collect()
}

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
    /// What to state or change to clear it, when the dimension says
    /// ([`help_for`]); the code's remedy otherwise.
    pub help: Option<&'static str>,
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
    /// The levels the schedule was lowered through.
    pub ir: nros_rt_passes::Ir,
    /// Each pass's result, by name.
    pub results: nros_rt_passes::Results,
}

/// The lints a safety image raises to `deny`: a guarantee it relies on is
/// shown broken or unbounded, rests on a fact nobody stated, or assumes a
/// construct the board does not realize. The user's ruling of 2026-12-13
/// (RFC-0151 Q8): stop on unchecked assumptions and on build-versus-analysis
/// mismatches, accepting that every safety image stops until its premises are
/// stated. An execution time stated by hand is an unchecked assumption too,
/// so `rt-evidence` is denied. `rt-level-merge` stays a warning: a merge is
/// analysed, not assumed.
pub const SAFETY_DENY: &[&str] = &[
    "rt-unbounded-release",
    "rt-deadline-infeasible",
    "rt-premise",
    "rt-realization",
    // #6457: a safety verdict needs an execution time measured or bounded.
    "rt-evidence",
];

/// What to state or change to clear a finding of this dimension. Users meet
/// these on a safety image as a stopped build, so each names the fact and
/// where it goes, not only what is wrong.
#[must_use]
pub fn help_for(dim: &str) -> Option<&'static str> {
    Some(match dim {
        "kernel-overhead" => {
            "state each kernel overhead the reason names in the timing profile this image \
             selects (`release_us`, `scheduling_us`, `context_switch_us`, `tick_handler_us`, \
             `interrupt_us`, `crpd_us` under `[timing.profiles.<name>]` in `system.toml`); a \
             release from another core is not charged yet, so accept that one for the image"
        }
        "tick" => {
            "state the kernel's tick period, `tick_us`, in the timing profile this image \
             selects: `[timing.profiles.<name>]` and `[timing.select]` in `system.toml`"
        }
        "interrupts" => {
            "state each interrupt source's rate and handler cost for this board in its timing \
             profile"
        }
        "rmw-backend" => {
            "state the RMW backend's own work, its tasks' costs and releases, in its \
             `nros-rmw.toml` `[rmw.realtime]`"
        }
        "rmw-locks" => {
            "state each RMW lock's protocol and longest hold, measured through the platform's \
             mutex functions, or run the RMW executor-polled so its locks are not shared \
             across priorities"
        }
        "slot-rmw" => {
            "state whether an arrival waits one more pass, `arrival_waits_a_pass` under the RMW \
             backend's `[rmw.facts]` in its `nros-rmw.toml`"
        }
        "pass-facts" => {
            "state whether an arrival waits one more pass of its level for each callback the \
             reason names: its trigger's semantics in the contract"
        }
        "served-release" => {
            "state the served callback's own release on its input in the contract: \
             `arrival_curve: { min_interarrival }` or `max_rate`"
        }
        "self-suspension" => {
            "remove the blocking call from the callback, or declare the suspension and its \
             longest wait"
        }
        "queue-depth" => {
            "state the input's queue depth (QoS `depth`) and the arrival bound that sizes it"
        }
        "floating-work" => "pin each authored sched task the reason names to a core",
        "level-order" => {
            "the searched level order moved this node from its chain-aware rank to keep every \
             deadline, and its chains are not checked against the new order; raise the node's \
             contract priority to place it there yourself, so the chain-aware order holds"
        }
        "priority" => {
            "configure the kernel with priorities above the transport, or drop \
             `above = \"transport\"` from the sched task"
        }
        "deadline" => {
            "use a kernel with deadline ordering (Zephyr orders equal priorities by deadline), \
             or accept deadline-monotonic priority for this image"
        }
        "execution-time-evidence" => {
            "bound the execution time in the board's WCET profile: measure it on the target \
             with a stated margin, or name the tool that bounded it"
        }
        "execution-time-headroom" => {
            "bound the execution time the reason names, or make it cheaper, or give the \
             callback that misses first a longer deadline or a more urgent level"
        }
        "budget" => "give the served callback a level of its own, or use a kernel server",
        "placement" => "pin the nodes the reason names to cores, or use a port with core affinity",
        "cores" => "make the board descriptor's core count match the image's build",
        "sched_task" | "no_task_binding" => {
            "bind the group to a sched task, `[tasks.<name>]`, on a target with an RTOS family"
        }
        _ => return None,
    })
}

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
        | "served-release" | "rmw-locks" | "self-suspension" | "interrupts" | "queue-depth"
        | "level-order" | "tick" => Diag::RtPremiseUnstated,
        "execution-time-evidence" => Diag::RtEvidenceWeak,
        "execution-time-headroom" => Diag::RtHeadroomTight,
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
                let lint = d
                    .diag
                    .entry()
                    .lint
                    .filter(|l| l.default != Level::Forbid)
                    .map(|l| {
                        format!(
                            "\n  or, if it cannot be stated yet, accept it for this image in \
                             system.toml: `[lints] {} = \"warn\"`",
                            l.name
                        )
                    })
                    .unwrap_or_default();
                errors.push(format!(
                    "{}\n  help: {}{lint}",
                    d.line(),
                    d.help.unwrap_or(d.diag.entry().remedy)
                ));
            }
        }
        if !errors.is_empty() {
            let why = if self.safety {
                "this image supervises a deadline, so "
            } else {
                ""
            };
            out.error = Some(format!(
                "{road}: {why}{} finding(s) at `deny` stop the build:\n{}",
                errors.len(),
                errors.join("\n")
            ));
        }
        out
    }
}

/// Code and level the findings: every degradation of the lowering, then each
/// validator's and pass's finding in run order.
fn diagnostics_of(
    schedule: &DerivedSchedule,
    findings: &[nros_rt_passes::Finding],
    safety: bool,
    opts: &Options,
) -> Vec<Diagnostic> {
    let deny: &[&str] = if safety { SAFETY_DENY } else { &[] };
    let table: Vec<(&str, Level)> = opts.lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    let leveled = |diag: Diag, subject: String, message: String, help| Diagnostic {
        diag,
        level: nros_diagnostic_codes::level(diag.entry(), &table, deny),
        subject,
        message,
        help,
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
            help_for(d.dim),
        ));
    }
    for f in findings {
        out.push(leveled(
            f.diag,
            f.subject.clone(),
            f.message.clone(),
            f.help,
        ));
    }
    out
}

/// Compile one image's schedule.
pub fn compile(inputs: &Inputs<'_>, target: &Target<'_>, opts: &Options) -> Compilation {
    let projected;
    let plan = match target.priority_plan {
        Some(p) => p,
        None => {
            projected = PriorityPlan::for_target(target.rtos);
            &projected
        }
    };
    let (schedule, ir) = nros_rt_passes::lower(
        inputs.model,
        target.rtos,
        inputs.callback_groups,
        plan,
        inputs.facts,
    );
    // A validator's finding is a bug in the compiler; it is reported in the
    // same stream, before the passes that read the level.
    let mut findings = if opts.validate_levels || cfg!(debug_assertions) {
        ir.validate()
    } else {
        Vec::new()
    };
    // The registry is fixed at build time and `the_registry_is_well_formed`
    // orders it, so an order error cannot reach a user's build.
    let (results, pass_findings) = nros_rt_passes::run(nros_rt_passes::registry(), &ir)
        .unwrap_or_else(|e| panic!("the real-time passes cannot be ordered: {e}"));
    findings.extend(pass_findings);
    let safety = ir.safety;
    let diagnostics = diagnostics_of(&schedule, &findings, safety, opts);
    Compilation {
        schedule,
        safety,
        diagnostics,
        ir,
        results,
    }
}

#[cfg(test)]
mod tests;
