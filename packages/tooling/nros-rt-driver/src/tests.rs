use super::*;
use nros_orchestration_ir::{
    callback_record::ReleaseKind, derive::derive_sched_tasks_in_plan_with_facts,
};

/// Every degradation dimension the derivation writes as a literal has a
/// code, so no finding reaches a user uncoded. Reads the derivation's
/// sources, the way the rt-driver-roads gate does, so a new dimension fails
/// here rather than falling back silently.
#[test]
fn every_dimension_has_a_code() {
    let src = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../core/nros-orchestration-ir/src"
    );
    let mut unmapped = Vec::new();
    for entry in std::fs::read_dir(src).expect("the derivation's sources") {
        let path = entry.expect("a directory entry").path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a source file");
        for (at, _) in text.match_indices("dim: \"") {
            let rest = &text[at + "dim: \"".len()..];
            let dim = &rest[..rest.find('"').expect("a closing quote")];
            if diag_for(dim).is_none() {
                unmapped.push(format!("{}: {dim}", path.display()));
            }
        }
    }
    assert!(
        unmapped.is_empty(),
        "degradation dimensions with no code in diag_for: {unmapped:?}"
    );
}

fn degraded(dim: &'static str) -> DerivedSchedule {
    DerivedSchedule {
        degradations: vec![nros_orchestration_ir::rtos_realizer::Degradation {
            node: "/n".into(),
            dim,
            reason: "why".into(),
        }],
        ..Default::default()
    }
}

/// The schedule's records as a timing level, through the compiler's passes.
fn passed(
    schedule: &DerivedSchedule,
) -> (
    nros_rt_passes::Ir,
    nros_rt_passes::Results,
    Vec<nros_rt_passes::Finding>,
) {
    let tir = nros_rt_passes::Tir::new(Default::default(), schedule.callback_records.clone());
    let ir = nros_rt_passes::Ir::new(false, tir, None, None);
    let (results, findings) =
        nros_rt_passes::run(nros_rt_passes::registry(), &ir).expect("the passes have an order");
    (ir, results, findings)
}

fn compiled(schedule: DerivedSchedule, safety: bool) -> Compilation {
    let (ir, results, findings) = passed(&schedule);
    let diagnostics = diagnostics_of(&schedule, &findings, safety, &Options::default());
    Compilation {
        schedule,
        safety,
        diagnostics,
        ir,
        results,
    }
}

#[test]
fn a_finding_warns_on_a_plain_image_and_stops_a_safety_image() {
    let plain = compiled(degraded("feasibility"), false).report("road");
    assert_eq!(plain.lines.len(), 1);
    assert!(
        plain.lines[0].starts_with("road: warning[NROS-0024]: /n: [feasibility] why"),
        "{}",
        plain.lines[0]
    );
    assert!(plain.lines[0].contains("lint rt-deadline-infeasible"));
    assert_eq!(plain.error, None);

    let safety = compiled(degraded("feasibility"), true).report("road");
    assert!(safety.lines[0].starts_with("road: error[NROS-0024]"));
    let err = safety.error.expect("a safety image stops");
    assert!(err.contains("supervises a deadline"), "{err}");
    assert!(err.contains("help:"), "{err}");
}

#[test]
fn a_merged_level_only_warns_on_a_safety_image() {
    let r = compiled(degraded("level-cap"), true).report("road");
    assert!(
        r.lines[0].starts_with("road: warning[NROS-0025]"),
        "{}",
        r.lines[0]
    );
    assert_eq!(r.error, None);
}

/// The user's ruling of 2026-12-13: a safety image stops on an unstated
/// premise and on an unrealized parameter, and the refusal says what to
/// state, and how to accept it for one image when it cannot be stated yet.
#[test]
fn a_safety_image_stops_on_a_premise_and_says_what_to_state() {
    let premise = compiled(degraded("kernel-overhead"), true).report("road");
    let err = premise.error.expect("a safety image stops on a premise");
    assert!(err.contains("error[NROS-0027]"), "{err}");
    assert!(
        err.contains("each kernel overhead the reason names"),
        "{err}"
    );
    assert!(err.contains("`[lints] rt-premise = \"warn\"`"), "{err}");

    let realized = compiled(degraded("budget"), true).report("road");
    let err = realized.error.expect("a safety image stops on realization");
    assert!(
        err.contains("error[NROS-0026]") && err.contains("a level of its own"),
        "{err}"
    );

    assert_eq!(
        compiled(degraded("kernel-overhead"), false)
            .report("road")
            .error,
        None
    );
}

/// Every dimension a safety image stops on because of this ruling says what
/// to state.
#[test]
fn every_denied_dimension_has_help() {
    for dim in [
        "kernel-overhead",
        "rmw-backend",
        "pass-facts",
        "slot-rmw",
        "floating-work",
        "served-release",
        "rmw-locks",
        "self-suspension",
        "interrupts",
        "tick",
        "queue-depth",
        "priority",
        "deadline",
        "budget",
        "placement",
        "cores",
        "sched_task",
        "no_task_binding",
        "level-order",
        "execution-time-evidence",
    ] {
        let lint = diag_for(dim)
            .expect("mapped")
            .entry()
            .lint
            .expect("a lint")
            .name;
        assert!(SAFETY_DENY.contains(&lint), "{dim}");
        assert!(
            help_for(dim).is_some(),
            "{dim} stops a safety image with no help"
        );
    }
}

#[test]
fn an_allowed_finding_is_not_printed() {
    let mut s = DerivedSchedule::default();
    s.callback_records
        .push(nros_orchestration_ir::callback_record::CallbackRecord {
            callback: "/n/load".into(),
            node: "/n".into(),
            kind: nros_orchestration_ir::callback_record::CallbackKind::Once,
            rule: nros_orchestration_ir::callback_record::Rule::S1R9,
            release_rule: None,
            release: ReleaseKind::OneShot,
            source: nros_orchestration_ir::callback_record::ReleaseSource::Once,
            reason: None,
            period_us: None,
            jitter_us: None,
            deadline_us: None,
            deadline_stated: false,
            exec_us: None,
            exec_evidence: None,
            budget_us: None,
            budget_period_us: None,
            inherited_from: vec![],
            miss: None,
        });
    let c = compiled(s, true);
    assert_eq!(c.diagnostics.len(), 1);
    assert_eq!(c.diagnostics[0].diag, Diag::RtOutOfAnalysis);
    assert_eq!(c.diagnostics[0].level, Level::Allow);
    assert_eq!(c.report("road"), Report::default());
}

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
        let want = derive_sched_tasks_in_plan_with_facts(&model, "zephyr", &groups, &plan, &facts);
        assert_eq!(format!("{:?}", got.schedule), format!("{want:?}"));
    }
}

fn with_table(schedule: DerivedSchedule, safety: bool, lints: &[(&str, &str)]) -> Compilation {
    let raw: BTreeMap<String, String> = lints
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let opts = Options {
        lints: lint_table(&raw, "system.toml").expect("a valid table"),
        ..Default::default()
    };
    let (ir, results, findings) = passed(&schedule);
    let diagnostics = diagnostics_of(&schedule, &findings, safety, &opts);
    Compilation {
        schedule,
        safety,
        diagnostics,
        ir,
        results,
    }
}

/// The acceptance case of RFC-0151 M1: one finding, warned on a plain image,
/// an error on a safety image, and the table outranks both.
#[test]
fn the_lints_table_outranks_the_profile_and_the_default() {
    let accepted = with_table(
        degraded("feasibility"),
        true,
        &[("rt-deadline-infeasible", "warn")],
    );
    assert_eq!(accepted.report("road").error, None);

    let raised = with_table(degraded("level-cap"), false, &[("rt-level-merge", "deny")]);
    let err = raised.report("road").error.expect("raised to deny");
    assert!(!err.contains("supervises a deadline"), "{err}");

    let silenced = with_table(degraded("budget"), false, &[("rt-realization", "allow")]);
    assert_eq!(silenced.report("road"), Report::default());
}

#[test]
fn a_misspelled_lint_or_level_is_refused() {
    let raw = |k: &str, v: &str| BTreeMap::from([(k.to_string(), v.to_string())]);
    let e = lint_table(&raw("rt-deadline", "warn"), "s.toml").unwrap_err();
    assert!(
        e.contains("names no lint") && e.contains("rt-deadline-infeasible"),
        "{e}"
    );
    let e = lint_table(&raw("rt-premise", "error"), "s.toml").unwrap_err();
    assert!(e.contains("is not a level"), "{e}");
}

/// Silencing a gap's warning leaves the gap in the analysis's result: the
/// lint table levels the finding, never the fact (#6328).
#[test]
fn a_silenced_gap_is_still_in_the_result() {
    use nros_orchestration_ir::{
        callback_record::{CallbackKind, CallbackRecord, ReleaseSource, Rule},
        evidence::Evidence,
        rta::{CoreVerdicts, Gap, Outcome, Verdict},
    };
    // The analysis's result, stated, so the test holds the gap fixed.
    const RTA: nros_rt_passes::Pass = nros_rt_passes::Pass {
        name: "rta",
        level: nros_rt_passes::Level::Realized,
        needs: &[],
        run: |_, _, _| {
            Box::new(vec![CoreVerdicts {
                core: Some(0),
                verdicts: vec![Verdict {
                    callback: "/n/in".into(),
                    rule: "S7.R4",
                    outcome: Outcome::Unanalysable {
                        reason: "the tick is not stated".into(),
                    },
                    evidence: Evidence::Measured,
                    gaps: vec![Gap {
                        dim: "tick",
                        reason: "the kernel's tick period is not stated".into(),
                    }],
                    findings: vec![],
                    runs: vec![],
                }],
            }])
        },
    };
    let record = CallbackRecord {
        callback: "/n/in".into(),
        node: "/n".into(),
        kind: CallbackKind::Subscription,
        rule: Rule::S1R2,
        release_rule: Some(Rule::S1R3),
        release: ReleaseKind::Sporadic,
        source: ReleaseSource::Budget,
        reason: None,
        period_us: Some(10_000),
        jitter_us: None,
        deadline_us: Some(10_000),
        deadline_stated: true,
        exec_us: Some(1_000),
        exec_evidence: Some(Evidence::Measured),
        budget_us: None,
        budget_period_us: None,
        inherited_from: vec![],
        miss: None,
    };
    let schedule = DerivedSchedule {
        callback_records: vec![record.clone()],
        ..Default::default()
    };
    let ir = nros_rt_passes::Ir::new(
        false,
        nros_rt_passes::Tir::new(Default::default(), vec![record]),
        None,
        Some(nros_rt_passes::Rir::new(
            vec![],
            Default::default(),
            Default::default(),
        )),
    );
    let (results, findings) =
        nros_rt_passes::run(&[RTA, nros_rt_passes::PREMISES], &ir).expect("an order");
    let level_of = |lints: &[(&str, &str)]| {
        let raw: BTreeMap<String, String> = lints
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let opts = Options {
            lints: lint_table(&raw, "system.toml").expect("a valid table"),
            ..Default::default()
        };
        diagnostics_of(&schedule, &findings, false, &opts)
    };
    let warned = level_of(&[]);
    assert_eq!(warned.len(), 1, "{warned:#?}");
    assert_eq!(warned[0].level, Level::Warn);
    let silenced = level_of(&[("rt-premise", "allow")]);
    assert!(
        silenced.iter().all(|d| d.level == Level::Allow),
        "{silenced:#?}"
    );
    let gaps: Vec<&str> = results
        .get::<Vec<CoreVerdicts>>("rta")
        .expect("the analysis ran")
        .iter()
        .flat_map(|c| &c.verdicts)
        .flat_map(|v| v.gaps.iter().map(|g| g.dim))
        .collect();
    assert_eq!(gaps, ["tick"]);
}
