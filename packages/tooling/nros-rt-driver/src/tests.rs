use super::*;
use nros_orchestration_ir::{
    callback_record::ReleaseKind, derive::derive_sched_tasks_in_plan_with_facts,
};
use serde_json::json;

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
    // Every source file, a module's own directory included (`rta/`); a
    // module's `tests.rs` builds gaps of its own to test with.
    let mut files = Vec::new();
    let mut dirs = vec![std::path::PathBuf::from(src)];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("the derivation's sources") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && path.file_name().is_some_and(|n| n != "tests.rs")
            {
                files.push(path);
            }
        }
    }
    for path in files {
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
    let diagnostics = diagnostics_of(&schedule, &findings, safety, None, &Options::default());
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

/// The user's ruling of 2026-12-16: a safety image builds on this one
/// unchecked assumption, and its evidence says so whatever `[lints]` says.
#[test]
fn a_safety_image_builds_on_a_stated_unchecked_assumption() {
    let mut c = compiled(DerivedSchedule::default(), true);
    let r = c.report("road");
    assert_eq!(r.error, None, "it does not stop the build");
    assert!(
        r.lines.len() == 1
            && r.lines[0].starts_with("road: warning[NROS-0043]")
            && r.lines[0].contains("no timer or guard condition is created after the first spin"),
        "{:?}",
        r.lines
    );
    let stated = json!([{
        "text": "no timer or guard condition is created after the first spin",
        "checked": false,
        "issue": 6819,
    }]);
    assert_eq!(c.emit_json(Emit::Report)["report"]["assumptions"], stated);
    for d in &mut c.diagnostics {
        d.level = Level::Allow;
    }
    assert!(c.report("road").lines.is_empty());
    assert_eq!(c.emit_json(Emit::Report)["report"]["assumptions"], stated);

    let plain = compiled(DerivedSchedule::default(), false);
    assert!(plain.report("road").lines.is_empty());
    assert_eq!(
        plain.emit_json(Emit::Report)["report"]["assumptions"],
        json!([])
    );
}

// GitHub #6767 -- 142's ruling (c): a deferred write's drain time is a
// stated claim about the link. A safety image stops on it until it accepts
// it explicitly, and every report lists it as an assumption.
fn linked(safety: bool, lints: &[(&str, &str)]) -> Compilation {
    use nros_orchestration_ir::timing_profile::{FullBuffer, WriteSemantics};
    let mut c = with_table(DerivedSchedule::default(), safety, lints);
    let rir = c.ir.rir.take().unwrap_or_default();
    c.ir.rir = Some(rir.with_rmw_write(Some(WriteSemantics {
        blocks: false,
        full_buffer: FullBuffer::Deferred,
        c_us: 4,
        evidence: nros_orchestration_ir::evidence::Evidence::Measured,
        deferral_us: Some(500),
        queue: Some(8),
        retry_holder: Some("flush".into()),
    })));
    let (_, _, findings) = passed(&c.schedule);
    let raw: BTreeMap<String, String> = lints
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let opts = Options {
        lints: lint_table(&raw, "system.toml").expect("a valid table"),
        ..Default::default()
    };
    c.diagnostics = diagnostics_of(
        &c.schedule,
        &findings,
        safety,
        super::link_assumption(&c.ir),
        &opts,
    );
    c
}

#[test]
fn a_safety_image_stops_on_a_link_assumption_until_it_accepts_it() {
    let text = "the link drains the socket's buffer within 500 µs (`deferral_us`)";
    let stopped = linked(true, &[]);
    let r = stopped.report("road");
    let err = r.error.expect("a safety image stops on it");
    assert!(err.contains("NROS-0046") && err.contains(text), "{err}");
    assert!(err.contains("rt-link-assumption = \"warn\""), "{err}");
    let listed = stopped.emit_json(Emit::Report)["report"]["assumptions"].clone();
    assert!(
        listed
            .as_array()
            .unwrap()
            .contains(&json!({"text": text, "checked": false, "issue": null})),
        "{listed}"
    );

    let accepted = linked(true, &[("rt-link-assumption", "warn")]);
    let r = accepted.report("road");
    assert_eq!(r.error, None, "accepted, it no longer stops the build");
    assert!(
        r.lines.iter().any(|l| l.contains("warning[NROS-0046]")),
        "{:?}",
        r.lines
    );

    // A plain image warns, and still lists it.
    let plain = linked(false, &[]);
    assert_eq!(plain.report("road").error, None);
    assert_eq!(
        plain.emit_json(Emit::Report)["report"]["assumptions"],
        json!([{"text": text, "checked": false, "issue": null}])
    );
}

/// Every dimension a safety image stops on because of this ruling says what
/// to state.
#[test]
fn every_denied_dimension_has_help() {
    for dim in [
        "kernel-overhead",
        "core-interference",
        "rmw-backend",
        "pass-facts",
        "slot-rmw",
        "floating-work",
        "served-release",
        "rmw-locks",
        "rmw-lock-io",
        "self-suspension",
        "interrupts",
        "lock-protocol",
        "pass-tail-lock",
        "core-count",
        "tick",
        "queue-depth",
        "topic-rate",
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
            exec_refused: None,
            suspension: None,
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
            service_peers: Vec::new(),
            queue_depth: None,
            queue_shared_by: None,
            miss: None,
        });
    let c = compiled(s, false);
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
    let diagnostics = diagnostics_of(&schedule, &findings, safety, None, &opts);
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
                    outcome: Outcome::Unbounded {
                        missing: vec![Gap {
                            dim: "tick",
                            reason: "the tick is not stated".into(),
                        }],
                    },
                    evidence: Evidence::Measured,
                    gaps: vec![Gap {
                        dim: "tick",
                        reason: "the kernel's tick period is not stated".into(),
                    }],
                    findings: vec![],
                    runs: vec![],
                    weakest: None,
                }],
                backend: Vec::new(),
            }])
        },
    };
    let record = CallbackRecord {
        exec_refused: None,
        suspension: None,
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
        service_peers: Vec::new(),
        miss: None,
        queue_depth: None,
        queue_shared_by: None,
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
        diagnostics_of(&schedule, &findings, false, None, &opts)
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

// RFC-0151 D7: emitting the levels.

fn timer(callback: &str) -> nros_orchestration_ir::callback_record::CallbackRecord {
    use nros_orchestration_ir::callback_record::{CallbackKind, ReleaseSource, Rule};
    nros_orchestration_ir::callback_record::CallbackRecord {
        exec_refused: None,
        suspension: None,
        callback: callback.to_string(),
        node: "/n".to_string(),
        kind: CallbackKind::Timer,
        rule: Rule::S1R1,
        release_rule: None,
        release: ReleaseKind::Periodic,
        source: ReleaseSource::TimerRate,
        reason: None,
        period_us: Some(10_000),
        jitter_us: None,
        deadline_us: Some(10_000),
        deadline_stated: false,
        miss: None,
        exec_us: None,
        exec_evidence: None,
        budget_us: None,
        budget_period_us: None,
        inherited_from: Vec::new(),
        service_peers: Vec::new(),
        queue_depth: None,
        queue_shared_by: None,
    }
}

/// A compilation that built every level, with one timer and one finding.
fn every_level() -> Compilation {
    let mut schedule = degraded("feasibility");
    schedule.callback_records = vec![timer("/n/tick")];
    let tir = nros_rt_passes::Tir::new(Default::default(), schedule.callback_records.clone());
    let ir = nros_rt_passes::Ir::new(
        false,
        tir,
        Some(Default::default()),
        Some(Default::default()),
    );
    let (results, findings) =
        nros_rt_passes::run(nros_rt_passes::registry(), &ir).expect("the passes have an order");
    let diagnostics = diagnostics_of(&schedule, &findings, false, None, &Options::default());
    Compilation {
        schedule,
        safety: false,
        diagnostics,
        ir,
        results,
    }
}

#[test]
fn an_emit_list_is_in_lowering_order_without_repeats() {
    assert_eq!(
        Emit::parse_list("report, tir,dir,tir").unwrap(),
        vec![Emit::Tir, Emit::Dir, Emit::Report]
    );
    assert_eq!(Emit::parse_list("tir,dir,rir,report").unwrap(), Emit::ALL);
}

#[test]
fn an_unknown_or_empty_emission_is_refused_naming_the_choices() {
    for bad in ["mir", "", "tir,"] {
        let e = Emit::parse_list(bad).unwrap_err();
        assert!(e.contains("tir, dir, rir, report"), "{bad:?}: {e}");
    }
}

#[test]
fn every_compilation_writes_each_level_as_a_versioned_json_file() {
    let files = every_level().level_files("img");
    let names: Vec<&str> = files.iter().map(|f| f.file_name.as_str()).collect();
    assert_eq!(
        names,
        [
            "img.tir.json",
            "img.dir.json",
            "img.rir.json",
            "img.report.json"
        ]
    );
    for f in &files {
        let v: serde_json::Value = serde_json::from_str(&f.contents).expect("valid JSON");
        assert_eq!(v["version"], SCHEMA_VERSION, "{}", f.file_name);
        assert!(v["schema"].as_str().unwrap().starts_with("nros-rt-"));
    }
}

#[test]
fn a_level_file_name_reads_back_as_its_image_and_level() {
    for e in Emit::ALL {
        assert_eq!(Emit::parse_file_name(&e.file_name("a.b")), Some(("a.b", e)));
    }
    for other in [
        "img.mir.json",
        "img.tir.txt",
        ".tir.json",
        "tir.json",
        "plan.json",
    ] {
        assert_eq!(Emit::parse_file_name(other), None, "{other}");
    }
}

/// The text a reader renders from a written file is the compilation's own
/// text, so `nros build --emit` shows exactly what the compiler built.
#[test]
fn text_rendered_from_a_written_file_is_the_compilations_own_text() {
    let c = every_level();
    for (e, f) in Emit::ALL.into_iter().zip(c.level_files("img")) {
        let v: serde_json::Value = serde_json::from_str(&f.contents).unwrap();
        assert_eq!(render_text(&v).unwrap(), c.emit_text(e), "{}", f.file_name);
    }
}

#[test]
fn text_is_refused_for_json_that_is_not_a_level_of_this_format() {
    let mut v = every_level().emit_json(Emit::Tir);
    v["version"] = serde_json::json!(SCHEMA_VERSION + 1);
    let e = render_text(&v).unwrap_err();
    assert!(e.contains("rebuild the image"), "{e}");
    let e = render_text(&serde_json::json!({"schema": "nros-plan"})).unwrap_err();
    assert!(e.contains("not a level"), "{e}");
    assert!(render_text(&serde_json::json!({"a": 1})).is_err());
}

/// The text renderer prints whatever a level holds, so a refused time
/// reads as itself, with each refusal: it interprets no fact, which is why
/// that value was added without a format change.
#[test]
fn the_text_prints_a_refused_time_verbatim() {
    let mut v = every_level().emit_json(Emit::Tir);
    v["tir"]["merges"] = serde_json::json!([{"max_gap_us": {"kind": "refused", "refusals": [
        {"origin": "/s/srv", "construct": "a request with no key", "rule": "no key states it"}
    ]}}]);
    let text = render_text(&v).expect("a level of this format");
    for want in [
        "kind: refused",
        "/s/srv",
        "a request with no key",
        "no key states it",
    ] {
        assert!(text.contains(want), "missing `{want}` in:\n{text}");
    }
}

#[test]
fn the_timing_text_names_each_callback_and_its_facts() {
    let text = every_level().emit_text(Emit::Tir);
    assert!(text.starts_with("# nano-ros real-time compiler: the timing level (tir)"));
    assert!(text.contains("callback: /n/tick"), "{text}");
    assert!(text.contains("period_us: 10000"), "{text}");
    assert!(text.contains("exec_us: none"), "{text}");
}

#[test]
fn a_level_never_built_reads_as_not_built_not_as_empty() {
    let c = compiled(DerivedSchedule::default(), false);
    assert!(c.emit_text(Emit::Dir).contains("not built"));
    assert!(c.emit_json(Emit::Rir)["rir"].is_null());
    let built = every_level();
    assert!(!built.emit_text(Emit::Dir).contains("not built"));
    assert!(built.emit_json(Emit::Dir)["dir"].is_object());
}

/// The report is the whole record: a finding the image allows is not
/// printed, but a reviewer still reads it here, at its level.
#[test]
fn the_report_records_every_finding_at_its_level_even_an_allowed_one() {
    let mut c = every_level();
    c.diagnostics[0].level = Level::Allow;
    assert!(c.report("road").lines.is_empty());
    let report = c.emit_json(Emit::Report);
    let f = &report["report"]["findings"][0];
    assert_eq!(f["code"], "NROS-0024");
    assert_eq!(f["level"], "allow");
    assert_eq!(f["subject"], "/n");
    assert!(c.emit_text(Emit::Report).contains("level: allow"));
}

/// Two compilations of one image write the same bytes, so a reviewer's diff
/// shows only what changed.
#[test]
fn two_compilations_of_one_image_emit_the_same_bytes() {
    let a = every_level().level_files("img");
    let b = every_level().level_files("img");
    assert_eq!(a, b);
}

/// A road writes each file once and leaves an unchanged one alone, so a
/// rebuild that changes nothing moves no timestamp.
#[test]
fn writing_the_levels_twice_leaves_unchanged_files_untouched() {
    let dir = std::env::temp_dir().join(format!("nros-rt-emit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let to = LevelsTo {
        dir: dir.join("nros/rt"),
        image: "img".into(),
        model_sha256: None,
    };
    let c = every_level();
    let paths = c.write_levels(&to).expect("write");
    assert_eq!(paths.len(), 4);
    let stamp = |p: &std::path::Path| std::fs::metadata(p).unwrap().modified().unwrap();
    let before: Vec<_> = paths.iter().map(|p| stamp(p)).collect();
    std::thread::sleep(std::time::Duration::from_millis(20));
    c.write_levels(&to).expect("write again");
    let after: Vec<_> = paths.iter().map(|p| stamp(p)).collect();
    assert_eq!(before, after);
    assert_eq!(
        std::fs::read_to_string(&paths[0]).unwrap(),
        c.level_files("img")[0].contents
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tir level records the sha256 of the model the levels come from, and
/// `null` when the road stated none, so a consumer can tell "unknown" from a
/// missing field of an older file; no other level carries it, and the text
/// names it (GitHub #7587).
#[test]
fn the_tir_level_records_the_models_sha256() {
    let dir = std::env::temp_dir().join(format!("nros-rt-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let hash = "ab".repeat(32);
    let to = LevelsTo {
        dir: dir.clone(),
        image: "img".into(),
        model_sha256: Some(hash.clone()),
    };
    let c = every_level();
    let paths = c.write_levels(&to).expect("write");
    let read = |p: &std::path::Path| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    };
    let tir = read(&paths[0]);
    assert_eq!(tir["schema"], "nros-rt-tir");
    assert_eq!(tir["model_sha256"], serde_json::json!(hash));
    for p in &paths[1..] {
        assert!(read(p).get("model_sha256").is_none(), "{}", p.display());
    }
    let text = render_text(&tir).expect("renders");
    assert!(text.contains(&format!("model: sha256 {hash}\n")), "{text}");
    let unstated: serde_json::Value =
        serde_json::from_str(&c.level_files("img")[0].contents).unwrap();
    assert!(unstated["model_sha256"].is_null());
    assert!(
        unstated.get("model_sha256").is_some(),
        "stated as null, not left out"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run that starts marks the image's levels as pending; writing or
/// clearing them removes the mark, and a run that stops in between leaves
/// it, so a reader can tell levels from an earlier run.
#[test]
fn a_run_that_stops_before_writing_leaves_its_mark() {
    let dir = std::env::temp_dir().join(format!("nros-rt-pending-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let to = LevelsTo {
        dir: dir.clone(),
        image: "img".into(),
        model_sha256: None,
    };
    let mark = dir.join(LevelsTo::pending_file_name("img"));
    let c = every_level();
    to.begin().unwrap();
    assert!(mark.exists());
    c.write_levels(&to).unwrap();
    assert!(!mark.exists(), "writing the levels ends the run");
    to.begin().unwrap();
    assert!(mark.exists(), "a run that stops here leaves the mark");
    assert!(dir.join("img.tir.json").exists(), "the earlier levels stay");
    to.clear().unwrap();
    assert!(!mark.exists() && !dir.join("img.tir.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The wire names of the level files' result enums, pinned as examples; the
/// walk in `tests/wire_names.rs` is what covers every enum a level reaches.
/// The levels are
/// read outside Rust (the `nros rt` views, and later other tools), so a
/// renamed variant must not change what a file says. A unit variant is a
/// snake_case string; a variant with data is an object whose `kind` is its
/// snake_case name.
#[test]
fn every_enum_in_a_level_has_a_stable_wire_name() {
    use nros_orchestration_ir::{
        clock_offset::OffsetFact,
        dispatch::GroupType,
        evidence::Evidence,
        ftti_budget::RouteSource,
        ftti_realized::Fact,
        rta::{
            CallbackClass, Gap, Holder, LevelOrder, LockProtocol, Outcome, Queue, Service,
            Suspension, TermEvidence, WorkRelease,
        },
        rtos_realizer::DimRealization,
    };
    use serde_json::{Value, json};
    fn wire<T: serde::Serialize>(v: T) -> Value {
        serde_json::to_value(v).expect("serialises")
    }
    let cases: Vec<(Value, Value)> = vec![
        (wire(Evidence::Declared), json!("declared")),
        (wire(Evidence::Derived), json!("derived")),
        (wire(Evidence::Tested), json!("tested")),
        (wire(Evidence::Measured), json!("measured")),
        (wire(Evidence::Probabilistic), json!("probabilistic")),
        (wire(Evidence::Static), json!("static")),
        (
            wire(GroupType::MutuallyExclusive),
            json!("mutually_exclusive"),
        ),
        (wire(GroupType::Reentrant), json!("reentrant")),
        (wire(RouteSource::Model), json!("model")),
        (wire(RouteSource::Path), json!("path")),
        (wire(LevelOrder::FixedPriority), json!("fixed_priority")),
        (wire(LevelOrder::Edf), json!("edf")),
        (wire(LockProtocol::Inheritance), json!("inheritance")),
        (wire(LockProtocol::Ceiling), json!("ceiling")),
        (wire(LockProtocol::SameLevel), json!("same_level")),
        (wire(LockProtocol::MrsP), json!("mrsp")),
        // GitHub #6456: a stated RMW lock's holder, carried on the RIR.
        (wire(CallbackClass::Callbacks), json!("callbacks")),
        (
            wire(Holder::Callbacks {
                class: CallbackClass::Callbacks,
            }),
            json!({"kind": "callbacks", "class": "callbacks"}),
        ),
        (
            wire(Holder::Task { name: "t".into() }),
            json!({"kind": "task", "name": "t"}),
        ),
        // GitHub #6689: when a stated backend task's work is released.
        (
            wire(WorkRelease::Periodic { period_us: 5 }),
            json!({"kind": "periodic", "period_us": 5}),
        ),
        (
            wire(WorkRelease::PerMessage),
            json!({"kind": "per_message"}),
        ),
        (
            wire(WorkRelease::Unstated { why: "w".into() }),
            json!({"kind": "unstated", "why": "w"}),
        ),
        (wire(Service::Direct), json!({"kind": "direct"})),
        (
            wire(Service::KernelServer { q: 1, p: 2 }),
            json!({"kind": "kernel_server", "q": 1, "p": 2}),
        ),
        (
            wire(Service::ExecutorServer { q: 1, p: 2 }),
            json!({"kind": "executor_server", "q": 1, "p": 2}),
        ),
        (wire(Suspension::None), json!({"kind": "none"})),
        (
            wire(Suspension::Bounded { s_us: 3 }),
            json!({"kind": "bounded", "s_us": 3}),
        ),
        (wire(Suspension::Unbounded), json!({"kind": "unbounded"})),
        (wire(Queue::NotAQueue), json!({"kind": "not_a_queue"})),
        (
            wire(Queue::KeepLast { depth: 4 }),
            json!({"kind": "keep_last", "depth": 4}),
        ),
        (wire(Queue::Unstated), json!({"kind": "unstated"})),
        (
            wire(Queue::Shared {
                depth: 4,
                streams: 2,
            }),
            json!({"kind": "shared", "depth": 4, "streams": 2}),
        ),
        (wire(TermEvidence::Stated), json!({"kind": "stated"})),
        (
            wire(TermEvidence::Measured { run: "r".into() }),
            json!({"kind": "measured", "run": "r"}),
        ),
        (
            wire(Outcome::Meets { r_us: 5 }),
            json!({"kind": "meets", "r_us": 5}),
        ),
        (
            wire(Outcome::Misses {
                r_us: None,
                why: "w".into(),
            }),
            json!({"kind": "misses", "r_us": null, "why": "w"}),
        ),
        (
            wire(Outcome::MeetsWeaklyHard {
                r_us: 5,
                misses_in_k: Some((1, 10)),
                consecutive: None,
            }),
            json!({"kind": "meets_weakly_hard", "r_us": 5, "misses_in_k": [1, 10],
                   "consecutive": null}),
        ),
        (
            wire(Outcome::Unbounded {
                missing: vec![Gap {
                    dim: "d",
                    reason: "r".into(),
                }],
            }),
            json!({"kind": "unbounded", "missing": [{"dim": "d", "reason": "r"}]}),
        ),
        (
            wire(Outcome::Refused {
                construct: "c".into(),
                rule: "r",
                also_missing: Vec::new(),
            }),
            json!({"kind": "refused", "construct": "c", "rule": "r"}),
        ),
        (wire(DimRealization::Native), json!({"kind": "native"})),
        (wire(DimRealization::Backfill), json!({"kind": "backfill"})),
        (
            wire(DimRealization::Degrade { reason: "r".into() }),
            json!({"kind": "degrade", "reason": "r"}),
        ),
        (
            wire(DimRealization::NotRequested),
            json!({"kind": "not_requested"}),
        ),
        (
            wire(Fact::Known {
                us: 1,
                source: "s".into(),
            }),
            json!({"kind": "known", "us": 1, "source": "s"}),
        ),
        (
            wire(Fact::NotApplicable { why: "w".into() }),
            json!({"kind": "not_applicable", "why": "w"}),
        ),
        (
            wire(Fact::Unstated {
                dim: "d",
                reason: "r".into(),
            }),
            json!({"kind": "unstated", "dim": "d", "reason": "r"}),
        ),
        (
            wire(Fact::Unbounded {
                subject: "s".into(),
                why: "w".into(),
            }),
            json!({"kind": "unbounded", "subject": "s", "why": "w"}),
        ),
        // #6712: a timing-level time no stated fact can give, with every
        // refusal that reaches it.
        (
            wire(nros_rt_passes::merge::Fact::refused([
                nros_rt_passes::merge::Refused::new("/s/srv", "c", "r"),
            ])),
            json!({"kind": "refused", "refusals": [
                {"origin": "/s/srv", "construct": "c", "rule": "r"}
            ]}),
        ),
        (wire(OffsetFact::OneClock), json!({"kind": "one_clock"})),
        (
            wire(OffsetFact::Bounded {
                us: 1,
                source: "s".into(),
            }),
            json!({"kind": "bounded", "us": 1, "source": "s"}),
        ),
        (
            wire(OffsetFact::Unstated { why: "w".into() }),
            json!({"kind": "unstated", "why": "w"}),
        ),
    ];
    for (got, want) in cases {
        assert_eq!(got, want);
    }
}

/// An image where `/r` samples `/x` (`sampled: true`, no key of its own),
/// which `/a/fast`, a 100 Hz timer, publishes: its release is derived later,
/// from `/a/fast`'s release and response time. No execution time is stated,
/// so the fixed point cannot bound it. With `safety`, `/r/read` supervises a
/// deadline.
fn sampled_subscription_image(safety: bool) -> SystemModel {
    let timer = |hz: u32| {
        format!("      trigger:\n        kind: timer\n        value:\n          rate_hz: {hz}\n")
    };
    let supervise = if safety {
        "      supervise:\n        route_deadline_ms: 30.0\n        reaction: /r/read\n\
         \x20       mechanism: timer\n"
    } else {
        ""
    };
    let yaml = format!(
        "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {{}}\n  nodes:\n\
         \x20   /a:\n      scope: /\n      pkg: a_pkg\n      exec: a\n\
         \x20   /r:\n      scope: /\n      pkg: r_pkg\n      exec: r\n\
         \x20 topics:\n    /x:\n      type: std_msgs/msg/Empty\n      pub: [/a/out]\n\
         \x20     sub: [/r/x]\n\
         execution: {{}}\ncontracts:\n  node_paths:\n\
         \x20   /a/fast:\n      output: [/a/out]\n{}\
         \x20   /r/read:\n      output: []\n{}{supervise}\
         \x20 sub_endpoints:\n    /r/x:\n      state: true\n",
        timer(100),
        timer(10)
    );
    SystemModel::from_yaml_str(&yaml).expect("the model parses")
}

/// [`sampled_subscription_image`] compiled with each node in group `main`,
/// under the `[lints]` table `lints`.
fn compile_sampled(safety: bool, lints: &[(&str, &str)]) -> Compilation {
    let model = sampled_subscription_image(safety);
    let groups = nros_orchestration_ir::entry_groups::model_node_groups(
        &model,
        |_| true,
        |_, _| vec!["main".to_string()],
    );
    let raw: BTreeMap<String, String> = lints
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    compile(
        &Inputs {
            model: &model,
            callback_groups: &groups,
            facts: &ImageFacts::default(),
        },
        &Target {
            rtos: "zephyr",
            priority_plan: None,
        },
        &Options {
            lints: lint_table(&raw, "system.toml").expect("a valid table"),
            ..Default::default()
        },
    )
}

// GitHub #6812.
/// A safety image whose release derived later the fixed point leaves with no
/// bound is refused by the driver with S1's own refusal, the one the S1 stop
/// skipped for it: a hard refusal, so lowering `rt-unbounded-release` in
/// `[lints]` does not build the image. The internal reason never shows.
#[test]
fn a_safety_images_unbounded_derived_release_is_refused_whatever_its_lints_say() {
    use nros_orchestration_ir::{callback_record::DERIVED_LATER, derive::RefusalKind};
    for lints in [
        &[][..],
        &[("rt-unbounded-release", "warn")][..],
        &[("rt-unbounded-release", "allow")][..],
    ] {
        let c = compile_sampled(true, lints);
        let refusals = &c.schedule.refusals;
        assert_eq!(refusals.len(), 1, "{lints:?}: {refusals:?}");
        let r = &refusals[0];
        assert_eq!(r.kind, RefusalKind::Unanalysable, "{lints:?}");
        assert!(r.subject.contains("/r/x"), "{lints:?}: {r:?}");
        assert!(
            r.reason.starts_with("no release bound on ")
                && r.reason
                    .contains("nodes.r.sub.x.arrival_curve.min_interarrival"),
            "{lints:?}: {r:?}"
        );
        // GitHub #6326: the refusal leaves as a coded diagnostic at
        // `forbid`, and the road stops on the report's error alone.
        let coded: Vec<&Diagnostic> = c
            .diagnostics
            .iter()
            .filter(|d| d.diag == Diag::RtSafetyUnbounded)
            .collect();
        assert_eq!(coded.len(), 1, "{lints:?}: {:?}", c.diagnostics);
        assert_eq!(coded[0].level, Level::Forbid, "{lints:?}");
        assert_eq!(coded[0].subject, r.subject, "{lints:?}");
        let msg = c
            .report("road")
            .error
            .unwrap_or_else(|| panic!("{lints:?}: the safety image stops"));
        assert!(
            msg.contains("error[NROS-0047]: "),
            "{lints:?}: no coded refusal: {msg}"
        );
        // The refusal and the `rt-unbounded-release` lint state one fact:
        // the lint is not printed beside it, so nothing in the error offers
        // a `[lints]` row that could not build the image.
        assert!(
            !msg.contains("rt-unbounded-release"),
            "{lints:?}: the lint the refusal covers is printed: {msg}"
        );
        assert!(
            !c.diagnostics
                .iter()
                .any(|d| d.diag == Diag::RtUnboundedRelease && d.subject == r.subject),
            "{lints:?}: {:?}",
            c.diagnostics
        );
        assert!(!msg.contains(DERIVED_LATER), "{msg}");
    }
}

// GitHub #6326.
/// Every kind of refusal the derivation makes has a code that is not a
/// lint, so it reaches a user coded and at `forbid`, whatever the image's
/// `[lints]` table says.
#[test]
fn every_refusal_kind_is_a_coded_hard_error() {
    use nros_orchestration_ir::derive::RefusalKind;
    for kind in [RefusalKind::Unanalysable, RefusalKind::UnrealizedBound] {
        let diag = super::refusal_diag(kind);
        let e = diag.entry();
        assert!(e.lint.is_none(), "{kind:?}: {} is a lint", e.code);
        assert_eq!(
            nros_diagnostic_codes::level(e, &[], SAFETY_DENY),
            Level::Forbid,
            "{kind:?}"
        );
    }
}

// GitHub #6812.
/// On an image that supervises nothing, the same unbounded release is the
/// `rt-unbounded-release` lint alone: at `warn` the image builds and says
/// so; at `allow` it builds silently.
#[test]
fn a_plain_images_unbounded_derived_release_is_the_lint_alone() {
    let warned = compile_sampled(false, &[("rt-unbounded-release", "warn")]);
    assert!(
        warned.schedule.refusals.is_empty(),
        "{:?}",
        warned.schedule.refusals
    );
    let report = warned.report("road");
    assert_eq!(report.error, None);
    assert!(
        report
            .lines
            .iter()
            .any(|l| l.starts_with("road: warning") && l.contains("rt-unbounded-release")),
        "{:?}",
        report.lines
    );

    let allowed = compile_sampled(false, &[("rt-unbounded-release", "allow")]);
    assert!(allowed.schedule.refusals.is_empty());
    let report = allowed.report("road");
    assert_eq!(report.error, None);
    assert!(
        !report
            .lines
            .iter()
            .any(|l| l.contains("rt-unbounded-release")),
        "{:?}",
        report.lines
    );
}

/// rlm K34 (#7291) -- a fault reaction the violation never starts is refused
/// through the same coded report: a path triggered by another input.
#[test]
fn the_contract_checks_code_an_unreachable_fault_reaction() {
    use nros_orchestration_ir::callback_record::FixedPointFollows;
    let m = SystemModel::from_yaml_str(
        "meta:\n  version: 1\nstructure:\n  scopes: {}\n  nodes: {}\n\
         contracts:\n  sub_endpoints:\n    /n/x:\n      max_outage_ms: 100.0\n      \
         on_violation:\n        on: [omission]\n        reaction: /n/on_y\n  \
         node_paths:\n    /n/on_y:\n      input: [/n/y]\n      output: [/n/out]\n      \
         trigger:\n        kind: input\n        value: [/n/y]\n      max_latency_ms: 1.0\n",
    )
    .expect("fixture parses");
    let checked = check_contract(&m, FixedPointFollows::No, "model `m.yaml`");
    let d = checked
        .diagnostics
        .iter()
        .find(|d| d.diag == Diag::ContractFaultReactionDisagreement)
        .unwrap_or_else(|| panic!("coded: {:?}", checked.diagnostics));
    assert_eq!(d.level, Level::Forbid);
    assert!(d.message.contains("reaction-unreachable"), "{}", d.message);
    assert!(checked.report("road").error.is_some());
}

// GitHub #6326.
/// The S1 stop is the driver's: on a safety image, with no fixed point to
/// follow, each callback whose arrivals nothing bounds is one NROS-0047 at
/// `forbid`, naming the callback and the key to state. With the driver to
/// follow, the release derived later is left to it, and nothing refuses.
#[test]
fn the_contract_checks_code_the_s1_stop_per_callback() {
    use nros_orchestration_ir::callback_record::FixedPointFollows;
    let m = sampled_subscription_image(true);
    let checked = check_contract(&m, FixedPointFollows::No, "model `m.yaml`");
    assert!(checked.safety);
    assert_eq!(checked.diagnostics.len(), 1, "{:?}", checked.diagnostics);
    let d = &checked.diagnostics[0];
    assert_eq!(
        (d.diag, d.level, d.subject.as_str()),
        (Diag::RtSafetyUnbounded, Level::Forbid, "/r/x")
    );
    assert!(d.message.contains("nodes.r.sub.x"), "{}", d.message);
    let error = checked
        .report("road")
        .error
        .expect("the safety image stops");
    assert!(
        error.starts_with("road: this image supervises a deadline, so 1 finding(s)"),
        "{error}"
    );

    let follows = check_contract(&m, FixedPointFollows::Yes, "model `m.yaml`");
    assert_eq!(follows.diagnostics, [], "left to the driver's fixed point");
    let plain = check_contract(
        &sampled_subscription_image(false),
        FixedPointFollows::No,
        "model `m.yaml`",
    );
    assert_eq!(plain.diagnostics, [], "an image that supervises nothing");
    assert_eq!(plain.report("road").error, None);
}

// GitHub #7058 item 1: a declined derivation.
mod declined_derivation {
    use super::*;
    use nros_orchestration_ir::{
        CallbackGroupDecl,
        ros_launch_manifest_model::{
            Contracts, NodeInstance, PathContract, PubContract, Structure, TopicWiring,
        },
    };

    /// Two timer nodes, `/control_node` at 100 Hz (5 ms) and `/telem_node`
    /// at 10 Hz (100 ms), whose sched tasks `hi` and `lo` author Zephyr
    /// priorities 5 and 9.
    fn model() -> SystemModel {
        use ros_launch_manifest_sched::EffectiveTrigger;
        let node = || NodeInstance {
            scope: "/".into(),
            ..Default::default()
        };
        let mut nodes = indexmap::IndexMap::new();
        nodes.insert("/control_node".to_string(), node());
        nodes.insert("/telem_node".to_string(), node());
        let mut topics = BTreeMap::new();
        for (t, p) in [
            ("/cmd", "/control_node/cmd"),
            ("/status", "/telem_node/status"),
        ] {
            topics.insert(
                t.to_string(),
                TopicWiring {
                    msg_type: "std_msgs/Int32".into(),
                    publishers: vec![p.into()],
                    subscribers: vec![],
                    ..Default::default()
                },
            );
        }
        let mut node_paths = BTreeMap::new();
        for (path, out, hz, lat) in [
            ("/control_node/loop", "/control_node/cmd", 100.0, 5.0),
            ("/telem_node/loop", "/telem_node/status", 10.0, 100.0),
        ] {
            node_paths.insert(
                path.to_string(),
                PathContract {
                    input: vec![],
                    output: vec![out.into()],
                    trigger: Some(EffectiveTrigger::Timer { rate_hz: hz }),
                    max_latency_ms: Some(lat),
                    ..Default::default()
                },
            );
        }
        let mut pub_endpoints = BTreeMap::new();
        pub_endpoints.insert("/control_node/cmd".to_string(), PubContract::default());
        pub_endpoints.insert("/telem_node/status".to_string(), PubContract::default());
        let mut m = SystemModel {
            structure: Structure {
                nodes,
                topics,
                ..Default::default()
            },
            contracts: Contracts {
                node_paths,
                pub_endpoints,
                ..Default::default()
            },
            ..Default::default()
        };
        for (t, p) in [("hi", 5), ("lo", 9)] {
            m.execution.tasks.insert(
                t.into(),
                serde_json::from_value(json!({"zephyr": {"priority": p}})).unwrap(),
            );
        }
        m
    }

    fn groups() -> BTreeMap<String, Vec<CallbackGroupDecl>> {
        let cbg = |t: &str| {
            vec![CallbackGroupDecl {
                id: "main".into(),
                r#type: "MutuallyExclusive".into(),
                sched_task: t.into(),
            }]
        };
        BTreeMap::from([
            ("control_node".to_string(), cbg("hi")),
            ("telem_node".to_string(), cbg("lo")),
        ])
    }

    fn run(why: &nros_orchestration_ir::entry_groups::Declined) -> DeclineReport {
        run_on(&model(), why)
    }

    /// [`model`] with `/control_node/loop` supervised: a safety image.
    fn supervised() -> SystemModel {
        let mut m = model();
        m.contracts
            .node_paths
            .get_mut("/control_node/loop")
            .unwrap()
            .supervise = Some(
            nros_orchestration_ir::ros_launch_manifest_model::SuperviseContract {
                route_deadline_ms: 5.0,
                reaction: "/control_node/cmd".to_string(),
                mechanism:
                    nros_orchestration_ir::ros_launch_manifest_model::SuperviseMechanism::Timer,
            },
        );
        m
    }

    fn run_on(
        m: &SystemModel,
        why: &nros_orchestration_ir::entry_groups::Declined,
    ) -> DeclineReport {
        let (g, facts) = (groups(), ImageFacts::default());
        declined(
            "road",
            &Inputs {
                model: m,
                callback_groups: &g,
                facts: &facts,
            },
            &Target {
                rtos: "zephyr",
                priority_plan: None,
            },
            why,
            &Options::default(),
        )
    }

    /// Every priority written by hand: the analysis runs over the authored
    /// levels, at the authored priorities, gives each callback a verdict, and
    /// allocates nothing.
    #[test]
    fn an_authored_image_is_analysed_as_written() {
        let why = nros_orchestration_ir::entry_groups::declined(&model(), "zephyr", &groups())
            .expect("every group's sched task is authored");
        assert!(
            matches!(
                why,
                nros_orchestration_ir::entry_groups::Declined::PlacementAuthored { .. }
            ),
            "{why:?}"
        );
        let d = run(&why);
        let c = d.analysed.expect("analysed");
        let levels: Vec<Vec<(usize, i64)>> = c
            .schedule
            .levels
            .iter()
            .map(|l| l.levels.iter().map(|x| (x.index, x.priority)).collect())
            .collect();
        assert_eq!(levels, [vec![(0, 5), (1, 9)]], "the authored priorities");
        assert!(c.schedule.sched_tasks.is_empty() && c.schedule.placements.is_empty());
        let verdicts: Vec<&str> = c
            .results
            .get::<Vec<nros_orchestration_ir::rta::CoreVerdicts>>("rta")
            .expect("the analysis ran")
            .iter()
            .flat_map(|cv| cv.verdicts.iter().map(|v| v.callback.as_str()))
            .collect();
        assert_eq!(verdicts, ["/control_node/loop", "/telem_node/loop"]);
        assert!(
            d.report.lines[0].contains("analysed as written"),
            "{:?}",
            d.report.lines
        );
        assert!(
            d.report.lines.iter().all(|l| !l.contains("NROS-0052")),
            "an analysed image is not reported unanalysed: {:?}",
            d.report.lines
        );
        assert!(d.report.error.is_none(), "{:?}", d.report);
    }

    /// GitHub #7058 ruling 1, on a safety image (a `supervise:` path): with
    /// every priority written by hand it is analysed and never reported
    /// unanalysed, so NROS-0052 cannot stop it; with no callback group the
    /// same contract stops on NROS-0052, denied by the safety profile.
    #[test]
    fn a_safety_image_stops_unanalysed_only_without_a_callback_group() {
        let m = supervised();
        let why = nros_orchestration_ir::entry_groups::declined(&m, "zephyr", &groups())
            .expect("every group's sched task is authored");
        let d = run_on(&m, &why);
        let c = d.analysed.expect("an authored safety image is analysed");
        assert!(c.safety, "the `supervise:` path makes it a safety image");
        assert!(
            d.report.lines.iter().all(|l| !l.contains("NROS-0052")),
            "{:?}",
            d.report.lines
        );
        assert!(
            d.report
                .error
                .as_deref()
                .is_none_or(|e| !e.contains("NROS-0052")),
            "{:?}",
            d.report.error
        );

        let d = run_on(
            &m,
            &nros_orchestration_ir::entry_groups::Declined::NoCallbackGroups,
        );
        assert!(d.analysed.is_none());
        let why = d
            .report
            .error
            .expect("a safety image with nothing analysed stops");
        assert!(why.contains("NROS-0052"), "{why}");
    }

    /// No callback group: nothing is analysed, and the stated latencies are
    /// reported unanalysed.
    #[test]
    fn an_image_with_no_callback_group_is_reported_unanalysed() {
        let d = run(&nros_orchestration_ir::entry_groups::Declined::NoCallbackGroups);
        assert!(d.analysed.is_none());
        assert_eq!(d.report.lines.len(), 1, "{:?}", d.report);
        assert!(d.report.lines[0].contains("NROS-0052"), "{:?}", d.report);
    }
}

// GitHub #6327 -- RFC-0151 D15: the analysable profile as a lint group.
mod analysable_group {
    use super::*;
    use nros_diagnostic_codes::ANALYSABLE;

    fn table(rows: &[(&str, &str)]) -> Result<Vec<(String, Level)>, String> {
        lint_table(
            &rows
                .iter()
                .map(|(n, l)| ((*n).to_string(), (*l).to_string()))
                .collect(),
            "system.toml",
        )
    }

    fn level_of(lint: &str, rows: &[(String, Level)], safety: bool) -> Level {
        let entry = nros_diagnostic_codes::ALL
            .iter()
            .find(|e| e.lint.is_some_and(|l| l.name == lint))
            .expect("a member is a lint");
        let t: Vec<(&str, Level)> = rows.iter().map(|(n, l)| (n.as_str(), *l)).collect();
        let deny: &[&str] = if safety { SAFETY_DENY } else { &[] };
        nros_diagnostic_codes::level(entry, &t, deny)
    }

    /// One row sets every member; a member's own row outranks it, in either
    /// order of the table.
    #[test]
    fn the_group_row_sets_every_member_and_a_members_row_outranks_it() {
        let rows = table(&[
            ("nros::analysable", "allow"),
            ("rt-profile-interrupts", "deny"),
        ])
        .expect("a valid table");
        assert_eq!(level_of("rt-profile-interrupts", &rows, true), Level::Deny);
        for m in &ANALYSABLE.members[1..] {
            assert_eq!(level_of(m, &rows, true), Level::Allow, "{m}");
        }
    }

    /// A safety image denies every member (Q8); any other image warns.
    #[test]
    fn a_safety_image_denies_the_group_and_others_warn() {
        for m in ANALYSABLE.members {
            assert!(
                SAFETY_DENY.contains(m),
                "{m} is not denied on a safety image"
            );
            assert_eq!(level_of(m, &[], true), Level::Deny, "{m}");
            assert_eq!(level_of(m, &[], false), Level::Warn, "{m}");
        }
    }

    /// A misspelled group is refused, naming the groups there are.
    #[test]
    fn a_misspelled_group_is_refused() {
        let why = table(&[("nros::analyzable", "warn")]).unwrap_err();
        assert!(why.contains("nros::analysable"), "{why}");
    }

    /// Each restriction the analysis can see maps to its member's code; a
    /// restriction it cannot see yet names the issue that will supply it.
    #[test]
    fn each_restriction_is_a_member_or_named() {
        for (dim, lint) in [
            ("interrupts", "rt-profile-interrupts"),
            ("self-suspension", "rt-profile-suspension"),
            ("lock-protocol", "rt-profile-lock-protocol"),
            ("pass-tail-lock", "rt-profile-pass-lock"),
        ] {
            let got = diag_for(dim).and_then(|d| d.entry().lint).map(|l| l.name);
            assert_eq!(got, Some(lint), "{dim}");
            assert!(ANALYSABLE.members.contains(&lint), "{lint}");
        }
        // GitHub #7291 added the eighth: every fault reaction's hop bounded,
        // raised by `check_calls`, not by a pass dimension.
        assert!(ANALYSABLE.members.contains(&"rt-profile-reaction"));
        // GitHub #7061 added the ninth: each sched task on its own executor,
        // raised by the entry's executor shape, not by a pass dimension.
        assert!(ANALYSABLE.members.contains(&"rt-profile-split-node"));
        assert_eq!(
            ANALYSABLE.members.len() + ANALYSABLE.met.len() + ANALYSABLE.unseen.len(),
            9
        );
        for (restriction, issue) in ANALYSABLE.unseen {
            assert!(issue.contains("GitHub #"), "{restriction}: {issue}");
        }
    }
}

// GitHub #6307 -- step 3, manager ruling 2026-12-23: the host board's note is
// one no safety profile denies; an unstated count elsewhere is a premise.
#[test]
fn the_host_cores_note_is_never_denied_and_an_unstated_count_is() {
    let lint = |dim: &str| diag_for(dim).and_then(|d| d.entry().lint).map(|l| l.name);
    assert_eq!(lint("cores-host"), Some("rt-cores-host"));
    assert!(!SAFETY_DENY.contains(&"rt-cores-host"));
    assert!(help_for("cores-host").is_some());
    assert!(SAFETY_DENY.contains(&lint("core-count").expect("a lint")));
}
