use super::*;

fn noop(_: &Ir, _: &Results, _: &mut Vec<Finding>) -> Box<dyn Any> {
    Box::new(())
}

const fn pass(name: &'static str, level: Level, needs: &'static [&'static str]) -> Pass {
    Pass {
        name,
        level,
        needs,
        run: noop,
    }
}

fn names(passes: &[Pass]) -> Vec<&'static str> {
    order(passes)
        .expect("an order")
        .into_iter()
        .map(|i| passes[i].name)
        .collect()
}

#[test]
fn the_registry_is_well_formed() {
    order(registry()).expect("the compiler's passes have an order");
}

#[test]
fn a_pass_runs_after_what_it_needs_and_levels_run_in_order() {
    let passes = [
        pass("why", Level::Realized, &["rta"]),
        pass("rta", Level::Realized, &[]),
        pass("backlog", Level::Timing, &[]),
        pass("levels", Level::Dispatch, &["backlog"]),
    ];
    assert_eq!(names(&passes), ["backlog", "levels", "rta", "why"]);
}

#[test]
fn a_badly_formed_set_is_refused_with_its_reason() {
    assert_eq!(
        order(&[
            pass("a", Level::Timing, &[]),
            pass("a", Level::Realized, &[])
        ]),
        Err(OrderError::Duplicate("a"))
    );
    assert_eq!(
        order(&[pass("a", Level::Timing, &["b"])]),
        Err(OrderError::UnknownNeed {
            pass: "a",
            need: "b"
        })
    );
    assert_eq!(
        order(&[
            pass("a", Level::Timing, &["b"]),
            pass("b", Level::Realized, &[])
        ]),
        Err(OrderError::NeedsLowerLevel {
            pass: "a",
            need: "b"
        })
    );
    assert_eq!(
        order(&[
            pass("a", Level::Timing, &["b"]),
            pass("b", Level::Timing, &["a"])
        ]),
        Err(OrderError::Cycle(vec!["a", "b"]))
    );
}

#[test]
fn a_pass_on_a_level_not_built_does_not_run_nor_does_what_needs_it() {
    fn count(_: &Ir, r: &Results, _: &mut Vec<Finding>) -> Box<dyn Any> {
        Box::new(r.names().count())
    }
    let passes = [
        Pass {
            name: "rta",
            level: Level::Realized,
            needs: &[],
            run: count,
        },
        Pass {
            name: "why",
            level: Level::Realized,
            needs: &["rta"],
            run: count,
        },
        Pass {
            name: "backlog",
            level: Level::Timing,
            needs: &[],
            run: count,
        },
    ];
    let ir = Ir::new(false, Tir::default(), Some(Dir::default()), None);
    let (results, _) = run(&passes, &ir).expect("an order");
    assert_eq!(results.names().collect::<Vec<_>>(), ["backlog"]);
    // A later pass reads an earlier one's result by name and type.
    let ir = Ir::new(
        false,
        Tir::default(),
        Some(Dir::default()),
        Some(Rir::default()),
    );
    let (results, _) = run(&passes, &ir).expect("an order");
    assert_eq!(results.get::<usize>("why"), Some(&2));
    assert_eq!(results.get::<String>("why"), None);
}

use nros_orchestration_ir::{
    callback_record::{CallbackKind, CallbackRecord, ReleaseSource, Rule},
    evidence::Evidence,
    rta::{CoreVerdicts, Finding as Loss, Gap, Outcome, Verdict},
};

fn record(callback: &str, deadline_stated: bool) -> CallbackRecord {
    CallbackRecord {
        exec_refused: None,
        suspension: None,
        callback: callback.into(),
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
        deadline_stated,
        exec_us: Some(1_000),
        exec_evidence: Some(Evidence::Measured),
        budget_us: None,
        budget_period_us: None,
        inherited_from: vec![],
        service_peers: Vec::new(),
        queue_depth: None,
        queue_shared_by: None,
        miss: None,
    }
}

fn verdict(callback: &str, gaps: &[(&'static str, &str)]) -> Verdict {
    Verdict {
        callback: callback.into(),
        rule: "S7.R4",
        outcome: Outcome::Unbounded {
            missing: vec![Gap {
                dim: "execution-time",
                reason: "a fact is missing".into(),
            }],
        },
        evidence: Evidence::Measured,
        gaps: gaps
            .iter()
            .map(|(dim, reason)| Gap {
                dim,
                reason: (*reason).to_string(),
            })
            .collect(),
        findings: vec![],
        runs: vec![],
        weakest: None,
    }
}

/// Run only `premises`, over `records` and a stated `rta` result.
fn premises(records: Vec<CallbackRecord>, cores: Vec<CoreVerdicts>) -> (Results, Vec<Finding>) {
    let ir = Ir::new(false, Tir::new(Default::default(), records), None, None);
    let mut results = Results::default();
    results.by_name.insert("rta", Box::new(cores));
    let mut findings = Vec::new();
    let r = (PREMISES.run)(&ir, &results, &mut findings);
    results.by_name.insert(PREMISES.name, r);
    (results, findings)
}

/// One finding per kind of gap on the image, naming every callback whose
/// requirement rests on it; a callback with no requirement adds none.
#[test]
fn a_gap_is_one_finding_per_kind_for_the_callbacks_that_require_it() {
    let tick = ("tick", "the kernel's tick period is not stated");
    let locks = ("rmw-locks", "the RMW's locks are not stated");
    let (results, findings) = premises(
        vec![record("/a", true), record("/b", true), record("/c", false)],
        vec![CoreVerdicts {
            core: Some(0),
            verdicts: vec![
                verdict("/a", &[tick, locks]),
                verdict("/b", &[tick]),
                verdict("/c", &[("interrupts", "no interrupt is stated")]),
            ],
            backend: Vec::new(),
        }],
    );
    assert_eq!(findings.len(), 2, "{findings:#?}");
    let tick_finding = findings
        .iter()
        .find(|f| f.message.starts_with("[tick]"))
        .expect("a tick finding");
    assert_eq!(tick_finding.diag, Diag::RtPremiseUnstated);
    assert_eq!(tick_finding.subject, "<system>");
    assert!(
        tick_finding.message.contains("`/a`, `/b`"),
        "{}",
        tick_finding.message
    );
    assert_eq!(tick_finding.message.matches("tick period").count(), 1);
    assert_eq!(tick_finding.help, help_for("tick"));
    assert!(!findings.iter().any(|f| f.message.contains("interrupt")));
    assert_eq!(
        results.get::<Vec<&'static str>>("premises"),
        Some(&vec!["rmw-locks", "tick"])
    );
}

// GitHub #6761 -- a bound resting on a backend task's host figure names the
// task and part, and points at the board's table; a board that measured
// every charged part leaves no evidence gap.
#[test]
fn a_bound_weakened_by_a_backend_task_names_it_and_the_board_table() {
    use nros_orchestration_ir::rta::Weakest;
    let met = |evidence, weakest| {
        let mut v = verdict("/a", &[]);
        v.outcome = Outcome::Meets { r_us: 10 };
        v.evidence = evidence;
        v.weakest = weakest;
        v
    };
    let run = |v: Verdict| {
        premises(
            vec![record("/a", true)],
            vec![CoreVerdicts {
                core: Some(0),
                verdicts: vec![v],
                backend: Vec::new(),
            }],
        )
        .1
    };
    let host = run(met(
        Evidence::Declared,
        Some(Weakest::BackendTask {
            task: "zpico_exec".into(),
            part: "keep-alive".into(),
        }),
    ));
    let gap = host
        .iter()
        .find(|f| f.message.starts_with("[execution-time-evidence]"))
        .expect("an evidence gap");
    assert!(
        gap.message
            .contains("backend task `zpico_exec` (its `keep-alive` work)")
            && gap
                .message
                .contains("[timing.profiles.<p>.rmw.<backend>] tasks"),
        "{}",
        gap.message
    );
    let measured = run(met(Evidence::Measured, None));
    assert!(
        !measured
            .iter()
            .any(|f| f.message.starts_with("[execution-time-evidence]")),
        "{measured:#?}"
    );
}

/// A stated miss tolerance is a requirement too; a loss is reported by its
/// own dim; and work with no core beside placed work is a gap.
#[test]
fn a_miss_tolerance_a_loss_and_floating_work_are_reported() {
    let mut wh = record("/wh", false);
    wh.miss = Some(nros_orchestration_ir::rta::MissTolerance {
        in_window: Some((1, 10)),
        consecutive: None,
    });
    let mut v = verdict("/wh", &[]);
    v.findings.push(Loss {
        dim: "queue-depth",
        reason: "the queue overwrites".into(),
    });
    let (_, findings) = premises(
        vec![wh],
        vec![
            CoreVerdicts {
                core: Some(0),
                verdicts: vec![v],
                backend: Vec::new(),
            },
            CoreVerdicts {
                core: None,
                verdicts: vec![],
                backend: Vec::new(),
            },
        ],
    );
    let heads: Vec<&str> = findings
        .iter()
        .map(|f| f.message.split(']').next().unwrap())
        .collect();
    assert_eq!(heads, ["[floating-work", "[queue-depth"], "{findings:#?}");
    assert!(findings[1].message.contains("shows a loss"));
}

/// A bound on a C stated by hand is a gap of its evidence; a measured one
/// is not.
#[test]
fn a_bound_on_a_c_stated_by_hand_is_a_gap_of_its_evidence() {
    let met = |evidence| Verdict {
        outcome: Outcome::Meets { r_us: 2_000 },
        evidence,
        ..verdict("/a", &[])
    };
    for (evidence, want) in [(Evidence::Declared, 1), (Evidence::Measured, 0)] {
        let (_, findings) = premises(
            vec![record("/a", true)],
            vec![CoreVerdicts {
                core: Some(0),
                verdicts: vec![met(evidence)],
                backend: Vec::new(),
            }],
        );
        assert_eq!(findings.len(), want, "{evidence}: {findings:#?}");
        if want == 1 {
            assert_eq!(findings[0].diag, Diag::RtEvidenceWeak);
            assert!(findings[0].message.contains("`declared` evidence"));
        }
    }
}

/// A served callback with a budget the server can be, and no release of
/// its own, has its own response reported as a gap.
#[test]
fn a_budget_served_callback_reports_its_own_response_as_a_gap() {
    let mut s = record("/s", true);
    s.release = ReleaseKind::Served;
    s.period_us = None;
    s.budget_us = Some(2_000);
    s.budget_period_us = Some(100_000);
    let (_, findings) = premises(
        vec![s],
        vec![CoreVerdicts {
            core: Some(0),
            verdicts: vec![verdict("/s", &[])],
            backend: Vec::new(),
        }],
    );
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert!(findings[0].message.starts_with("[served-release]"));
    assert!(
        findings[0]
            .message
            .contains("served by a budget and states no release")
    );
}

/// A hazard on TIR reaches the realized FTTI pass: an unstated fact is an
/// `RtPremiseUnstated` finding under its own dimension (the `premises`
/// shape), and a term with no bound is `RtFttiRealized`, naming it.
#[test]
fn a_hazards_realized_gaps_reach_their_codes() {
    use nros_orchestration_ir::{
        ftti_budget::{Detector, HazardBudget},
        rta::{Overheads, Term, TermEvidence},
    };
    let hazard = |name: &str, rule: &'static str, bound_ms: f64| HazardBudget {
        hazard: name.into(),
        ftti_ms: Some(200.0),
        detection: Some(Detector {
            topic: "/g".into(),
            rule,
            endpoint: "/mon/g".into(),
            bound_ms,
            also: Vec::new(),
        }),
        unobserved: vec![],
        detector_remedy: vec![],
        reaction: None,
        levels: vec![],
    };
    let tir = Tir::new(Default::default(), vec![]).with_hazards(vec![
        hazard("/silent", "silence-runtime", 50.0),
        hazard("/slow", "min-rate-runtime", 10_000.0),
    ]);
    let stated = |us| {
        Some(Term {
            us,
            evidence: TermEvidence::Stated,
        })
    };
    let overheads = Overheads {
        tick: stated(1_000),
        monitor_check: stated(50),
        ..Overheads::default()
    };
    let rir = Rir::new(vec![], Default::default(), Default::default()).with_kernel(
        false,
        Some(false),
        overheads,
        None,
    );
    let ir = Ir::new(true, tir, Some(Dir::new(vec![], vec![], vec![])), Some(rir));
    let mut results = Results::default();
    results
        .by_name
        .insert("rta", Box::new(Vec::<CoreVerdicts>::new()));
    let mut findings = Vec::new();
    let _ = (FTTI_REALIZED.run)(&ir, &results, &mut findings);
    let premise = findings
        .iter()
        .find(|f| f.diag == Diag::RtPremiseUnstated)
        .expect("the silent hazard's flight is a premise");
    assert_eq!(premise.subject, "/silent");
    assert!(
        premise.message.starts_with("[transport-delay]"),
        "{}",
        premise.message
    );
    assert_eq!(premise.help, help_for("transport-delay"));
    assert!(
        findings
            .iter()
            .any(|f| f.diag == Diag::RtFttiRealized && f.subject == "/slow"),
        "no level plan places the node, so the check has no bound: {findings:?}"
    );
}

/// The realized level carries a crossing for every age-monitored topic: the
/// image's own clock when every node upstream is in the image, the networks'
/// bound when a stamp may arrive from outside.
#[test]
fn every_age_monitored_topic_has_a_clock_crossing() {
    use nros_orchestration_ir::clock_offset::{ClockMethod, ClockSync, OffsetFact};
    let model = |sensor_sub: &str| {
        SystemModel::from_yaml_str(&format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    demo.launch.xml:\n      \
             file: demo.launch.xml\n  nodes:\n    /sensor:\n      scope: demo.launch.xml\n      \
             pkg: demo\n      exec: sensor\n      node_name: sensor\n      namespace: /\n    \
             /handler:\n      scope: demo.launch.xml\n      pkg: demo\n      exec: handler\n      \
             node_name: handler\n      namespace: /\n  topics:\n    /scan:\n      \
             type: std_msgs/msg/Header\n      pub: [/sensor/scan]\n      sub: [/handler/scan]\n\
             {sensor_sub}contracts:\n  sub_endpoints:\n    /handler/scan:\n      \
             max_latency_ms: 100.0\n"
        ))
        .expect("fixture parses")
    };
    let facts = ImageFacts {
        clocks: nros_orchestration_ir::clock_offset::ClockFacts {
            networks: Some(
                [(
                    "ctrl".to_string(),
                    Some(ClockSync {
                        sync: ClockMethod::Gptp,
                        offset_bound_us: Some(7),
                    }),
                )]
                .into(),
            ),
            alongside: Some(vec![]),
        },
        ..ImageFacts::default()
    };
    let x = stamped_topics_offsets(&model(""), &[], &facts);
    assert_eq!(x.len(), 1);
    assert_eq!(
        (x[0].topic.as_str(), &x[0].bound),
        ("/scan", &OffsetFact::OneClock)
    );

    let outside = "    /raw:\n      type: std_msgs/msg/Header\n      sub: [/sensor/raw]\n";
    let x = stamped_topics_offsets(&model(outside), &[], &facts);
    assert_eq!(x[0].bound.us(), Some(7), "{x:?}");
    let x = stamped_topics_offsets(&model(outside), &[], &ImageFacts::default());
    assert!(matches!(x[0].bound, OffsetFact::Unstated { .. }));
}

/// The horizons pass reports each unstated start-up fact and each unbounded
/// mode switch as a premise under its own dimension, on an image with a
/// requirement only (#6328 B2); the horizons are in its result either way,
/// and a plain image with no deadline prints nothing new.
#[test]
fn the_horizons_name_what_their_onset_rests_on() {
    use nros_orchestration_ir::horizons::{Horizon, StartupFacts};
    let run = |tir: Tir, startup: StartupFacts| {
        let rir = Rir::new(vec![], Default::default(), Default::default()).with_startup(startup);
        let ir = Ir::new(true, tir, Some(Dir::new(vec![], vec![], vec![])), Some(rir));
        let mut met = verdict("/a/cb", &[]);
        met.outcome = Outcome::Meets { r_us: 1_000 };
        let mut results = Results::default();
        results.by_name.insert(
            "rta",
            Box::new(vec![CoreVerdicts {
                core: Some(0),
                verdicts: vec![met],
                backend: Vec::new(),
            }]),
        );
        let mut findings = Vec::new();
        let out = (HORIZONS.run)(&ir, &results, &mut findings);
        let n = out.downcast_ref::<Vec<Horizon>>().map_or(0, Vec::len);
        (n, findings)
    };
    let required = || vec![record("/a/cb", true)];
    let plain = || vec![record("/a/cb", false)];
    let stated = StartupFacts {
        session_us: Some(1),
        discovery_us: Some(2),
        lifecycle_activation_us: None,
    };
    let (n, f) = run(Tir::new(Default::default(), required()), stated.clone());
    assert_eq!((n, f.len()), (1, 0), "{f:?}");

    let (_, f) = run(
        Tir::new(Default::default(), required()),
        StartupFacts::default(),
    );
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(f.iter().all(|x| x.diag == Diag::RtPremiseUnstated
        && x.message.starts_with("[startup]")
        && x.help == help_for("startup")));

    // The other side: the same gaps on an image with no requirement are in
    // the result and print nothing.
    let tir = Tir::new(Default::default(), plain())
        .with_modes(vec!["degraded".into()], vec!["/managed".into()]);
    let (n, f) = run(tir, StartupFacts::default());
    assert_eq!((n, f.len()), (2, 0), "{f:?}");

    // A managed node asks for its activation; a mode with no sched task to
    // bound its switch is a mode-change premise.
    let tir = Tir::new(Default::default(), required())
        .with_modes(vec!["degraded".into()], vec!["/managed".into()]);
    let (n, f) = run(tir, stated);
    assert_eq!(n, 2);
    let dims: Vec<&str> = f
        .iter()
        .map(|x| &x.message[1..x.message.find(']').unwrap()])
        .collect();
    assert_eq!(dims, ["startup", "mode-change"], "{f:?}");
}

/// A callback without a bounded verdict leaves the horizon unbounded and is
/// named, on an image with a requirement; a plain image prints nothing.
#[test]
fn a_horizon_names_a_callback_without_a_bound() {
    use nros_orchestration_ir::horizons::StartupFacts;
    let stated = StartupFacts {
        session_us: Some(1),
        discovery_us: Some(2),
        lifecycle_activation_us: None,
    };
    let run = |deadline_stated: bool| {
        let tir = Tir::new(Default::default(), vec![record("/a/cb", deadline_stated)]);
        let rir =
            Rir::new(vec![], Default::default(), Default::default()).with_startup(stated.clone());
        let ir = Ir::new(true, tir, Some(Dir::new(vec![], vec![], vec![])), Some(rir));
        let mut results = Results::default();
        // `verdict` is Unbounded.
        results.by_name.insert(
            "rta",
            Box::new(vec![CoreVerdicts {
                core: Some(0),
                verdicts: vec![verdict("/a/cb", &[])],
                backend: Vec::new(),
            }]),
        );
        let mut findings = Vec::new();
        let _ = (HORIZONS.run)(&ir, &results, &mut findings);
        findings
    };
    let f = run(true);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].subject, "/a/cb");
    assert!(f[0].message.starts_with("[startup]"), "{}", f[0].message);
    assert!(
        f[0].help
            .is_some_and(|h| h.contains("response-time verdict"))
    );
    assert!(run(false).is_empty());
}

/// A refused verdict reaches a denied code on an image with a requirement,
/// as an unbounded one does: the start-up horizon names it under
/// `RtPremiseUnstated`, which a safety image denies. A service client whose
/// response arrivals are not derived is refused (GitHub #6813), so this is
/// what keeps it from passing silently.
#[test]
fn a_refused_verdict_is_named_by_the_horizon_under_a_denied_code() {
    use nros_orchestration_ir::horizons::StartupFacts;
    let stated = StartupFacts {
        session_us: Some(1),
        discovery_us: Some(2),
        lifecycle_activation_us: None,
    };
    let tir = Tir::new(Default::default(), vec![record("/a/cb", true)]);
    let rir = Rir::new(vec![], Default::default(), Default::default()).with_startup(stated);
    let ir = Ir::new(true, tir, Some(Dir::new(vec![], vec![], vec![])), Some(rir));
    let mut refused = verdict("/a/cb", &[]);
    refused.outcome = Outcome::Refused {
        construct: "the response arrivals of the service client `/a/cb`".into(),
        rule: nros_orchestration_ir::rta::CLIENT_RESPONSE_RULE,
        also_missing: Vec::new(),
    };
    let mut results = Results::default();
    results.by_name.insert(
        "rta",
        Box::new(vec![CoreVerdicts {
            core: Some(0),
            verdicts: vec![refused],
            backend: Vec::new(),
        }]),
    );
    let mut findings = Vec::new();
    let _ = (HORIZONS.run)(&ir, &results, &mut findings);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].subject, "/a/cb");
    assert_eq!(findings[0].diag, Diag::RtPremiseUnstated);
    assert!(
        findings[0].message.contains("refused"),
        "{}",
        findings[0].message
    );
}

/// `ir` with every node of its levels' executors stating a pass tail that
/// costs nothing: released per piece with priority handoff, each piece, the
/// chores, the idle polls and the monitor check stated at 0 µs, each built-in
/// service's requests a second apart, and P-wake stated with no periodic
/// source. A fixture about something other than the tail states it so, and
/// keeps its bounds.
pub(crate) fn with_a_free_pass_tail(mut ir: Ir) -> Ir {
    use nros_orchestration_ir::rta::{
        Handoff, PassTail, PieceKind, Suspension, TailLock, TailPiece, Term, TermEvidence,
    };
    let nodes: Vec<String> = ir
        .dir
        .iter()
        .flat_map(|d| &d.levels)
        .flat_map(|p| &p.levels)
        .flat_map(|l| &l.members)
        .map(|m| m.node.clone())
        .collect();
    let free = || {
        Some(Term {
            us: 0,
            evidence: TermEvidence::Stated,
        })
    };
    let rir = ir.rir.as_mut().expect("a realized level");
    rir.overheads.pass_chores = free();
    rir.overheads.idle_poll = free();
    rir.overheads.monitor_check = free();
    let executors = rir.executors.get_or_insert_with(Default::default);
    for n in &nodes {
        let e = executors.entry(n.clone()).or_default();
        e.pass_tail = Some(PassTail {
            tail: TailLock::PerPiece,
            handoff: Handoff::PriorityHandoff,
        });
    }
    ir.tir.tail = nodes
        .iter()
        .flat_map(|n| {
            PieceKind::ALL.map(|kind| {
                let mut p = TailPiece {
                    c_us: Some(0),
                    suspension: Some(Suspension::None),
                    ..TailPiece::unstated(n, kind)
                };
                for r in &mut p.requests {
                    r.min_interarrival_us = Some(1_000_000);
                }
                p
            })
        })
        .collect();
    ir
}
