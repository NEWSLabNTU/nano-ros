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

mod calls;
mod contract;
mod emit;
pub use calls::{check_calls, plain_subscription_level, plain_subscription_level_for};
pub use contract::{Checked, check_contract};
mod not_analysed;
pub use emit::{Emit, Emitted, LevelsTo, SCHEMA_VERSION, render_text};
pub use not_analysed::{DeclineReport, declined};

use std::collections::BTreeMap;

pub use nros_diagnostic_codes::{Diag, Level};
// RFC-0154 D1 (#6650): the chain verdicts `chain-compose` returns.
use nros_orchestration_ir::{
    CallbackGroupDecl,
    derive::{DerivedSchedule, ImageFacts},
    priority_plan::PriorityPlan,
    ros_launch_manifest_model::SystemModel,
};
pub use nros_rt_passes::chain;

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
    let mut rows = Vec::new();
    let mut groups = Vec::new();
    for (name, level) in raw {
        let l = Level::parse(level).ok_or_else(|| {
            format!(
                "{origin}: `[lints] {name} = \"{level}\"` is not a level; use \"allow\", \
                 \"warn\", \"deny\" or \"forbid\""
            )
        })?;
        // GitHub #6327 (RFC-0151 D15): a group's row sets each member that
        // has no row of its own.
        if let Some(g) = nros_diagnostic_codes::group(name) {
            groups.push((g, l));
        } else if known.contains(&name.as_str()) {
            rows.push((name.clone(), l));
        } else {
            return Err(format!(
                "{origin}: `[lints] {name}` names no lint or lint group; the groups are: {}; \
                 the lints are: {}",
                nros_diagnostic_codes::GROUPS
                    .iter()
                    .map(|g| g.name)
                    .collect::<Vec<_>>()
                    .join(", "),
                known.join(", ")
            ));
        }
    }
    for (g, l) in groups {
        for member in g.members {
            if !rows.iter().any(|(n, _)| n == member) {
                rows.push(((*member).to_string(), l));
            }
        }
    }
    Ok(rows)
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

impl Report {
    /// Print the lines to stderr, as every road shows a finding; the error,
    /// when there is one, for the road to stop on.
    ///
    /// # Errors
    ///
    /// The report's error: a finding at `deny` or `forbid`.
    pub fn print(&self) -> Result<(), String> {
        for line in &self.lines {
            eprintln!("{line}");
        }
        self.error.clone().map_or(Ok(()), Err)
    }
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
    // #6311: a hazard's FTTI provably missed, or not shown, on the realized
    // latencies (RFC-0150 S8.R5r).
    "rt-ftti",
    // #6650: an end-to-end chain with no bound, with a construct the
    // composition refuses, or bounded above its requirement (RFC-0154 D1).
    "rt-chain-unbounded",
    "rt-chain-unanalysable",
    "rt-chain-misses",
    // GitHub #6767: a deferred write's drain time is a stated claim about
    // the link; a safety image accepts it explicitly.
    "rt-link-assumption",
    // GitHub #7058, user ruling 2026-12-22: a safety image whose response
    // times nothing analysed stops.
    "rt-not-analysed",
    // GitHub #6326, nros 142's ruling: an async client with no timeout; the
    // image's own `[lints]` may accept it.
    "rt-call-unbounded",
    // GitHub #6327, RFC-0151 D15 and Q8: the `nros::analysable` group, every
    // member (`nros_diagnostic_codes::ANALYSABLE`).
    "rt-profile-interrupts",
    "rt-profile-suspension",
    "rt-profile-lock-protocol",
    "rt-profile-pass-lock",
    "rt-profile-reaction",
    "rt-profile-split-node",
    // GitHub #7556 follow-up (manager ruling 2026-12-23): a plain
    // subscription on a protected topic is never told about a refused frame.
    "e2e-plain-subscription",
];

pub use nros_rt_passes::{diag_for, help_for};

/// Something an image's timing evidence rests on that nothing checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assumption {
    /// What is assumed, as the evidence states it.
    pub text: &'static str,
    /// The GitHub issue whose check will replace the assumption.
    pub issue: u32,
    /// The finding that reports it.
    pub diag: Diag,
}

// The user's ruling of 2026-12-16 on #6819: for this gap alone, a safety image
// builds with the assumption in its evidence instead of stopping (an exception
// to RFC-0151 Q8). Delete the row, and retire the code, when I(n) covers timers
// and guard conditions: it is a checked fact then.
/// What a safety image's evidence assumes and nothing checks.
pub const SAFETY_ASSUMPTIONS: &[Assumption] = &[Assumption {
    text: "no timer or guard condition is created after the first spin",
    issue: 6819,
    diag: Diag::RtLateCreation,
}];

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

/// One assumption a compilation's evidence rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assumed {
    /// What is assumed.
    pub text: String,
    /// The GitHub issue whose check will replace it; `None` for an
    /// assumption the image states and no check can replace (a claim about
    /// the network).
    pub issue: Option<u32>,
    /// The finding that reports it.
    pub diag: Diag,
}

// GitHub #6767 -- RFC-0151 D18.
/// The assumption a deferred write's bound rests on: the link drains the
/// socket's buffer within the stated time. `None` without a deferred write.
fn link_assumption(ir: &nros_rt_passes::Ir) -> Option<Assumed> {
    let w = ir.rir.as_ref()?.rmw_write.as_ref()?;
    let d = w.deferral_us?;
    Some(Assumed {
        text: format!("the link drains the socket's buffer within {d} µs (`deferral_us`)"),
        issue: None,
        diag: Diag::RtLinkAssumption,
    })
}

impl Compilation {
    /// The unchecked assumptions this image's evidence rests on. No `[lints]`
    /// row removes one: a row sets how loudly the build says it.
    #[must_use]
    pub fn assumptions(&self) -> Vec<Assumed> {
        let fixed = if self.safety { SAFETY_ASSUMPTIONS } else { &[] };
        fixed
            .iter()
            .map(|a| Assumed {
                text: a.text.to_string(),
                issue: Some(a.issue),
                diag: a.diag,
            })
            .chain(link_assumption(&self.ir))
            .collect()
    }

    /// What `road` prints: every diagnostic not at `allow`, one line each,
    /// prefixed with the road's name, and the error when any is at `deny` or
    /// `forbid` (a refusal of the derivation is `forbid`).
    #[must_use]
    pub fn report(&self, road: &str) -> Report {
        render(road, self.safety, &self.diagnostics)
    }
}

/// What `road` prints for `diagnostics`: every one not at `allow`, one line
/// each, prefixed with the road's name, and the error when any is at `deny`
/// or `forbid`. `safety` says the image supervises a deadline.
fn render(road: &str, safety: bool, diagnostics: &[Diagnostic]) -> Report {
    let mut out = Report::default();
    let mut errors = Vec::new();
    for d in diagnostics {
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
        let why = if safety {
            "this image supervises a deadline, so "
        } else {
            ""
        };
        out.error = Some(format!(
            "{road}: {why}{} finding(s) at `deny` or `forbid` stop the build:\n{}",
            errors.len(),
            errors.join("\n")
        ));
    }
    out
}

// GitHub #6326 -- RFC-0151 M1: no uncoded refusal reaches a user.
/// The code of a refusal of the derivation. Neither is a lint, so each is
/// `forbid`: no `[lints]` row lowers a refusal.
fn refusal_diag(kind: nros_orchestration_ir::derive::RefusalKind) -> Diag {
    use nros_orchestration_ir::derive::RefusalKind;
    match kind {
        RefusalKind::Unanalysable => Diag::RtSafetyUnbounded,
        RefusalKind::UnrealizedBound => Diag::RtSafetyUnrealized,
    }
}

/// Code and level the findings: every refusal of the derivation, every
/// degradation of the lowering, then each validator's and pass's finding in
/// run order.
fn diagnostics_of(
    schedule: &DerivedSchedule,
    findings: &[nros_rt_passes::Finding],
    safety: bool,
    link: Option<Assumed>,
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
    // A refusal of an unbounded release and the `rt-unbounded-release` lint
    // on the same callback state one fact. The refusal stops the build
    // whatever the lint's level, so the lint is not printed beside it: its
    // advice to accept it for the image could not build the image.
    let refused_unbounded = |diag: Diag, subject: &str| {
        diag == Diag::RtUnboundedRelease
            && schedule.refusals.iter().any(|r| {
                r.kind == nros_orchestration_ir::derive::RefusalKind::Unanalysable
                    && r.subject == subject
            })
    };
    let mut out = Vec::new();
    for r in &schedule.refusals {
        out.push(leveled(
            refusal_diag(r.kind),
            r.subject.clone(),
            r.reason.clone(),
            None,
        ));
    }
    for d in &schedule.degradations {
        // A dimension with no code still reaches the user, as a realization
        // finding; the test `every_dimension_has_a_code` keeps that empty.
        let diag = diag_for(d.dim).unwrap_or(Diag::RtNotRealized);
        if refused_unbounded(diag, &d.node) {
            continue;
        }
        out.push(leveled(
            diag,
            d.node.clone(),
            format!("[{}] {}", d.dim, d.reason),
            help_for(d.dim),
        ));
    }
    for f in findings {
        if refused_unbounded(f.diag, &f.subject) {
            continue;
        }
        out.push(leveled(
            f.diag,
            f.subject.clone(),
            f.message.clone(),
            f.help,
        ));
    }
    if safety {
        for a in SAFETY_ASSUMPTIONS {
            out.push(leveled(
                a.diag,
                "<system>".into(),
                format!("the timing evidence assumes, unchecked, that {}", a.text),
                None,
            ));
        }
    }
    if let Some(a) = link {
        out.push(leveled(
            a.diag,
            "<system>".into(),
            format!(
                "the timing evidence assumes, as the board states, that {}",
                a.text
            ),
            None,
        ));
    }
    out
}

/// On a safety image, the S1 refusal of every release derived later that the
/// fixed point left with no bound (none ran: none bound), added to the
/// schedule's refusals. The S1 stop skipped it because this driver follows;
/// a refusal is no lint, so an image's `[lints]` table cannot lower it, and
/// every road stops on it as on any other refusal of the derivation.
// GitHub #6812 -- 142's ruling (option b).
fn refuse_unbounded_derived_releases(
    schedule: &mut DerivedSchedule,
    results: &nros_rt_passes::Results,
) {
    let fp = results
        .get::<Option<nros_rt_passes::fixed_point::FixedPoint>>("fixed-point")
        .and_then(Option::as_ref);
    let refused = nros_orchestration_ir::derive::derived_release_refusals(&schedule.m1, |cb| {
        fp.is_none_or(|fp| !fp.bounds(cb))
    });
    schedule.refusals.extend(refused);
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
    let (mut schedule, ir) = nros_rt_passes::lower(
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
    if safety {
        refuse_unbounded_derived_releases(&mut schedule, &results);
    }
    let mut diagnostics = diagnostics_of(&schedule, &findings, safety, link_assumption(&ir), opts);
    diagnostics.extend(not_analysed::hazards_unsupervised(inputs.model, opts));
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
