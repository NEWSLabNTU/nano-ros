use super::*;
use crate::{
    callback_record::{CallbackKind, ReleaseKind, ReleaseSource, Rule},
    ftti_budget::{LevelBudget, Reaction},
    levels::{Level, LevelMember, LevelMethod},
    rta::{Evidence, Term, TermEvidence},
};

fn record(callback: &str, node: &str, kind: CallbackKind, release: ReleaseKind) -> CallbackRecord {
    CallbackRecord {
        exec_refused: None,
        suspension: None,
        callback: callback.into(),
        node: node.into(),
        kind,
        rule: Rule::S1R1,
        release_rule: None,
        release,
        source: ReleaseSource::TimerRate,
        reason: None,
        period_us: Some(10_000),
        jitter_us: Some(0),
        deadline_us: Some(10_000),
        deadline_stated: true,
        miss: None,
        exec_us: Some(1_000),
        exec_evidence: Some(Evidence::Measured),
        budget_us: None,
        budget_period_us: None,
        inherited_from: vec![],
        service_peers: Vec::new(),
        queue_depth: None,
        queue_shared_by: None,
    }
}

/// `/react` alone on level 0, `/mon` (which takes the guard topic) and
/// `/busy` on level 1.
fn plan() -> LevelPlan {
    let member = |node: &str, rank| LevelMember {
        node: node.into(),
        groups: Vec::new(),
        rank,
        priority: 0,
        sched_task: None,
    };
    let level = |index, members| Level {
        index,
        priority: 0,
        threshold: 0,
        members,
        sched_tasks: vec![],
        best_effort: vec![],
    };
    LevelPlan {
        core: Some(0),
        max_levels: 4,
        cap_source: "platform",
        method: LevelMethod::PerRank,
        levels: vec![
            level(0, vec![member("/react", 0)]),
            level(1, vec![member("/mon", 1), member("/busy", 2)]),
        ],
        degradations: vec![],
    }
}

/// The nodes [`plan`] places.
const NODES: [&str; 3] = ["/react", "/mon", "/busy"];

fn records() -> Vec<CallbackRecord> {
    vec![
        record(
            "/react/stop",
            "/react",
            CallbackKind::Subscription,
            ReleaseKind::Sporadic,
        ),
        record(
            "/mon/g",
            "/mon",
            CallbackKind::Subscription,
            ReleaseKind::Sporadic,
        ),
        record(
            "/busy/tick",
            "/busy",
            CallbackKind::Timer,
            ReleaseKind::Periodic,
        ),
    ]
}

fn meets(callback: &str, r_us: u64) -> Verdict {
    Verdict {
        callback: callback.into(),
        rule: "S7.R1",
        outcome: Outcome::Meets { r_us },
        evidence: Evidence::Measured,
        gaps: vec![],
        findings: vec![],
        runs: vec![],
        weakest: None,
    }
}

fn verdicts(react: Outcome, busy: Outcome) -> Vec<CoreVerdicts> {
    let mut stop = meets("/react/stop", 0);
    stop.outcome = react;
    let mut tick = meets("/busy/tick", 0);
    tick.outcome = busy;
    vec![CoreVerdicts {
        core: Some(0),
        verdicts: vec![stop, meets("/mon/g", 2_000), tick],
        backend: Vec::new(),
    }]
}

fn stated(us: u64) -> Option<Term> {
    Some(Term {
        us,
        evidence: TermEvidence::Stated,
    })
}

fn overheads() -> Overheads {
    let mut o = Overheads::zero();
    o.tick = stated(1_000);
    o.monitor_check = stated(50);
    o
}

fn carries() -> BTreeSet<(String, String)> {
    [("/react/stop".to_string(), "/react/stop_path".to_string())]
        .into_iter()
        .collect()
}

fn budget(rule: &'static str, bound_ms: f64, ftti_ms: f64) -> HazardBudget {
    let endpoint = if rule == "min-rate-runtime" {
        "/mon/out"
    } else {
        "/mon/g"
    };
    HazardBudget {
        hazard: "/h".into(),
        ftti_ms: Some(ftti_ms),
        detection: Some(Detector {
            topic: "/g".into(),
            rule,
            endpoint: endpoint.into(),
            bound_ms,
            also: Vec::new(),
        }),
        unobserved: vec![],
        detector_remedy: vec![],
        reaction: None,
        levels: vec![LevelBudget {
            level: "stop".into(),
            role: LevelRole::Mrc,
            reaction: Some(Reaction {
                path: "/react/stop_path".into(),
                via_mode: None,
                max_latency_ms: Some(20.0),
                release: None,
                release_unknown: None,
            }),
            route: None,
            settle_ms: 0.0,
            waited_ms: Some(0.0),
            dwell_ms: None,
            within_ms: None,
            total_ms: None,
        }],
    }
}

fn realized_with(
    b: &HazardBudget,
    recs: &[CallbackRecord],
    v: &[CoreVerdicts],
    o: &Overheads,
) -> RealizedFtti {
    let c = carries();
    let plans = [plan()];
    // The pass's own work stated, so the terms under test alone decide.
    let tail = crate::rta::stated::pieces(&NODES);
    let executors = crate::rta::stated::executors(&NODES);
    realize(
        b,
        &Inputs {
            executors: Some(&executors),
            tail: &tail,
            reaction_hook: &Default::default(),
            carries: &c,
            records: recs,
            verdicts: v,
            plans: &plans,
            kernel_budget: false,
            arrival_waits_a_pass: Some(false),
            deadline_detection: None,
            overheads: o,
            n_cores: 1,
            rmw: Default::default(),
            clock_offsets: &[],
            hops: &[],
        },
    )
}

fn realized(b: &HazardBudget, v: &[CoreVerdicts], o: &Overheads) -> RealizedFtti {
    realized_with(b, &records(), v, o)
}

fn met() -> Vec<CoreVerdicts> {
    verdicts(
        Outcome::Meets { r_us: 3_000 },
        Outcome::Meets { r_us: 4_000 },
    )
}

fn unstated_dims(r: &RealizedFtti) -> BTreeSet<&'static str> {
    r.missing()
        .into_iter()
        .filter_map(|(_, _, f)| match f {
            Fact::Unstated { dim, .. } => Some(*dim),
            _ => None,
        })
        .collect()
}

/// A rate row has every term bounded (no flight, no take), so the level is
/// judged: two 5 s windows cannot fit a 200 ms FTTI, and fit a 20 s one.
#[test]
fn a_rate_detector_is_judged_and_a_long_window_misses_a_short_ftti() {
    let r = realized(
        &budget("min-rate-runtime", 10_000.0, 200.0),
        &met(),
        &overheads(),
    );
    let d = r.detection.as_ref().unwrap();
    assert_eq!(d.transport.us(), Some(0), "{:?}", d.transport);
    assert_eq!(d.take.us(), Some(0), "{:?}", d.take);
    let check = d.check.us().expect("the check is analysed");
    assert!(
        check >= 50,
        "R_mon covers at least the check's cost: {check}"
    );
    let total = r.levels[0].total_us.expect("every term bounded");
    assert_eq!(total, 10_000_000 + check + 3_000, "W + R_mon + R_κ");
    assert_eq!(r.misses().len(), 1, "{:?}", r.judgements());

    let r = realized(
        &budget("min-rate-runtime", 10_000.0, 20_000.0),
        &met(),
        &overheads(),
    );
    assert!(r.misses().is_empty());
    assert_eq!(r.judgements().len(), 1);
}

/// A take-based row: the flight has no producer yet, so the level is not
/// judged, and the missing term carries the dimension that names where it is
/// stated. Unstated tick and check cost are premises of their own.
#[test]
fn an_unstated_fact_is_a_premise_with_its_dimension() {
    let r = realized(
        &budget("silence-runtime", 50.0, 200.0),
        &met(),
        &overheads(),
    );
    assert!(r.judgements().is_empty(), "not judged on an unstated L");
    assert_eq!(unstated_dims(&r), ["transport-delay"].into_iter().collect());
    // R_take: the slowest callback of the level that takes the input.
    assert_eq!(r.detection.as_ref().unwrap().take.us(), Some(4_000));

    let mut bare = overheads();
    bare.tick = None;
    bare.monitor_check = None;
    let r = realized(&budget("silence-runtime", 50.0, 200.0), &met(), &bare);
    assert_eq!(
        unstated_dims(&r),
        ["monitor-check-cost", "transport-delay", "wake-granularity"]
            .into_iter()
            .collect()
    );
}

/// R_take is a maximum over every callback of the level: one unbounded
/// member leaves it unbounded, named, never the max of the bounded ones.
#[test]
fn an_unbounded_level_mate_leaves_the_take_unbounded() {
    let v = verdicts(
        Outcome::Meets { r_us: 3_000 },
        Outcome::Unbounded {
            missing: vec![crate::rta::Gap {
                dim: "release",
                reason: "no rate".into(),
            }],
        },
    );
    let r = realized(&budget("silence-runtime", 50.0, 200.0), &v, &overheads());
    match &r.detection.as_ref().unwrap().take {
        Fact::Unbounded { subject, .. } => assert_eq!(subject, "/busy/tick"),
        f => panic!("{f:?}"),
    }
}

/// A reaction no single callback carries (an event chain) and a reaction
/// whose verdict only tolerates misses have no realized bound.
#[test]
fn an_event_chain_or_a_weakly_hard_reaction_is_not_shown() {
    let mut b = budget("min-rate-runtime", 10_000.0, 20_000.0);
    b.levels[0].reaction.as_mut().unwrap().path = "/chain/across".into();
    let r = realized(&b, &met(), &overheads());
    assert!(matches!(r.levels[0].response, Fact::Unbounded { .. }));
    assert!(r.judgements().is_empty());

    let v = verdicts(
        Outcome::MeetsWeaklyHard {
            r_us: 3_000,
            misses_in_k: Some((1, 10)),
            consecutive: None,
        },
        Outcome::Meets { r_us: 4_000 },
    );
    let r = realized(
        &budget("min-rate-runtime", 10_000.0, 20_000.0),
        &v,
        &overheads(),
    );
    assert!(matches!(r.levels[0].response, Fact::Unbounded { .. }));
    assert!(r.judgements().is_empty());
}

/// A timer κ waits its period T, and its jitter is inside R_κ (rta counts R
/// from the nominal release): the realized route is T + R_κ, never the
/// declared release's T + J on top of R_κ.
#[test]
fn a_timer_reactions_jitter_is_charged_once() {
    let mut b = budget("min-rate-runtime", 10_000.0, 20_000.0);
    b.levels[0].reaction.as_mut().unwrap().release =
        Some((10.5, "its timer period plus stated jitter".into()));
    let mut recs = records();
    recs[0].release = ReleaseKind::Periodic;
    recs[0].kind = CallbackKind::Timer;
    recs[0].jitter_us = Some(500);
    let r = realized_with(&b, &recs, &met(), &overheads());
    assert_eq!(r.levels[0].release.us(), Some(10_000), "T, not T + J");
    assert_eq!(r.levels[0].response.us(), Some(3_000));
}

/// R_mon waits for the pass of its own level already running, all of it: the
/// check runs at the front of a pass and nowhere else (GitHub #7428). With
/// `/mon/g` and `/busy/tick` (C = 1 ms each) on the level, a window that
/// closes just after that front waits for both, then for the check's own
/// 50 us. It was charged one of them, so a fault could be reported a
/// callback later than the budget allowed for.
#[test]
fn the_check_waits_for_the_rest_of_the_running_pass() {
    let v = crate::rta::check_response(
        &[plan()],
        &records(),
        false,
        Some(false),
        &overheads(),
        1,
        Default::default(),
        Some(&crate::rta::stated::executors(&NODES)),
        &crate::rta::stated::pieces(&NODES),
        &Default::default(),
        "/mon",
        "/mon/g",
        50_000,
    )
    .expect("the level is placed");
    let r = match v.outcome {
        Outcome::Meets { r_us } => r_us,
        o => panic!("{o:?}"),
    };
    // Its release's 1 ms tick; both callbacks; the check's own work;
    // `/react/stop` (1 ms) preempting; the check at the front of the pass that
    // each of the 33 built-in service streams and `/react/stop` may wake; and,
    // since GitHub #7475, a pass's tail once more than the smaller of the
    // jobs competing with the check released before it starts and twice those
    // of its own level (rlm's `RlmProofs.Rta.order_of_passes_min`), where it was charged
    // once: the service streams are not of its level, so only two passes
    // more, + 100. It was 5 800 under the unproved count. Since GitHub
    // #7796 each of the level's callbacks also waits for the check at the head
    // of the pass its own release wakes, so their bounds grow by its 50 us
    // (`/mon/g` 4 850 to 4 900, `/busy/tick` 6 100 to 6 150), and how much of
    // a member can fall in the check's window rests on its bound
    // (`Member::within`): one more of its 1 ms jobs, + 1 000. It was 5 900.
    assert_eq!(r, 6_900, "R_mon = {r}");
}

/// The check itself never waits mid-run (nano-ros's own code, kept so by a
/// source test in nros-node), so a level whose callbacks state their waits
/// leaves the check's verdict no self-suspension gap.
#[test]
fn the_check_states_that_it_never_waits() {
    let mut recs = records();
    for r in &mut recs {
        r.suspension = Some(crate::rta::Suspension::None);
    }
    let v = crate::rta::check_response(
        &[plan()],
        &recs,
        false,
        Some(false),
        &overheads(),
        1,
        Default::default(),
        None,
        &[],
        &Default::default(),
        "/mon",
        "/mon/g",
        50_000,
    )
    .expect("the level is placed");
    assert!(
        v.gaps.iter().all(|g| g.dim != "self-suspension"),
        "{:?}",
        v.gaps
    );
}

/// A lateness detector judges a stamp, so its detection carries the offset
/// between the clock that wrote it and the monitor's: a bound from the
/// image's networks, zero when the stamp is the image's own, and a premise
/// with its dimension when nobody states one. The other rules read local
/// take times and carry none.
#[test]
fn a_lateness_detector_carries_the_clock_offset_of_its_stamps() {
    use crate::clock_offset::{OffsetFact, StampCrossing};
    let late = budget("late-take-runtime", 50.0, 200.0);
    let realize_with_offsets = |b: &HazardBudget, x: &[StampCrossing]| {
        let c = carries();
        let recs = records();
        let plans = [plan()];
        let o = overheads();
        let v = met();
        realize(
            b,
            &Inputs {
                executors: None,
                tail: &[],
                reaction_hook: &Default::default(),
                carries: &c,
                records: &recs,
                verdicts: &v,
                plans: &plans,
                kernel_budget: false,
                arrival_waits_a_pass: Some(false),
                deadline_detection: None,
                overheads: &o,
                n_cores: 1,
                rmw: Default::default(),
                clock_offsets: x,
                hops: &[],
            },
        )
    };
    let crossing = |bound| StampCrossing {
        topic: "/g".into(),
        foreign: vec![crate::clock_offset::Foreign::Outside {
            topic: "/raw".into(),
        }],
        bound,
    };

    let r = realize_with_offsets(
        &late,
        &[crossing(OffsetFact::Bounded {
            us: 300,
            source: "network `ctrl` (gptp, 300 us)".into(),
        })],
    );
    assert_eq!(r.detection.as_ref().unwrap().offset.us(), Some(300));

    let r = realize_with_offsets(&late, &[crossing(OffsetFact::OneClock)]);
    assert_eq!(r.detection.as_ref().unwrap().offset.us(), Some(0));

    let r = realize_with_offsets(&late, &[]);
    assert!(
        unstated_dims(&r).contains("clock-offset"),
        "{:?}",
        r.missing()
    );

    let r = realize_with_offsets(&budget("silence-runtime", 50.0, 200.0), &[]);
    assert!(matches!(
        r.detection.as_ref().unwrap().offset,
        Fact::NotApplicable { .. }
    ));
    assert!(!unstated_dims(&r).contains("clock-offset"));
}

/// The offset adds to the detection total exactly once.
#[test]
fn the_offset_is_added_to_detection_once() {
    let d = Detection {
        rule: "late-take-runtime",
        topic: "/g".into(),
        window: Fact::known(50_000, "w"),
        transport: Fact::known(100, "l"),
        take: Fact::known(2_000, "t"),
        granularity: Fact::known(1_000, "g"),
        check: Fact::known(1_050, "c"),
        offset: Fact::known(300, "e"),
    };
    assert_eq!(d.total_us(), Some(50_000 + 100 + 2_000 + 300 + 1_050));
}

/// #6597: a lowered hop of the guard topic to the detector is `L`; the worst
/// publisher's, and any hop that is a gap keeps it a gap.
#[test]
fn a_lowered_hop_is_l_and_a_gap_stays_a_gap() {
    use crate::guard_hops::{HopDelay, ResolvedHop};
    let hop = |p: &str, delay| ResolvedHop {
        topic: "/g".into(),
        publisher: p.into(),
        subscriber: "/mon/g".into(),
        delay,
    };
    let known = |d| HopDelay::Known {
        dmin_us: 1,
        dmax_us: d,
        stages: vec!["link".into()],
    };
    let b = budget("silence-runtime", 50.0, 200.0);
    let v = met();
    let o = overheads();
    let (c, plans, recs) = (carries(), [plan()], records());
    let with = |hops: &[ResolvedHop]| {
        realize(
            &b,
            &Inputs {
                carries: &c,
                records: &recs,
                verdicts: &v,
                plans: &plans,
                kernel_budget: false,
                arrival_waits_a_pass: Some(false),
                deadline_detection: None,
                overheads: &o,
                n_cores: 1,
                clock_offsets: &[],
                rmw: Default::default(),
                executors: None,
                tail: &[],
                reaction_hook: &Default::default(),
                hops,
            },
        )
    };
    let r = with(&[hop("/a", known(700)), hop("/b", known(900))]);
    assert_eq!(r.detection.as_ref().unwrap().transport.us(), Some(900));
    assert!(unstated_dims(&r).is_empty(), "{:?}", r.missing());

    let r = with(&[
        hop("/a", known(700)),
        hop(
            "/outside",
            HopDelay::Unstated {
                reason: "no `nros-link.toml` for `tcp`".into(),
            },
        ),
    ]);
    assert_eq!(unstated_dims(&r), ["transport-delay"].into_iter().collect());
}

/// A realized FTTI with the guard topic's hop stated (900 µs) and the image's
/// deadline detection as given, so the terms under test alone decide.
fn realized_qos(
    b: &HazardBudget,
    deadline_detection: Option<crate::image_facts::DeadlineDetection>,
) -> RealizedFtti {
    use crate::guard_hops::{HopDelay, ResolvedHop};
    let hops = [ResolvedHop {
        topic: "/g".into(),
        publisher: "/a".into(),
        subscriber: "/mon/g".into(),
        delay: HopDelay::Known {
            dmin_us: 1,
            dmax_us: 900,
            stages: vec!["link".into()],
        },
    }];
    let (v, o) = (met(), overheads());
    let (c, plans, recs) = (carries(), [plan()], records());
    // The pass's own work stated, so the terms under test alone decide.
    let tail = crate::rta::stated::pieces(&NODES);
    let executors = crate::rta::stated::executors(&NODES);
    realize(
        b,
        &Inputs {
            carries: &c,
            records: &recs,
            verdicts: &v,
            plans: &plans,
            kernel_budget: false,
            arrival_waits_a_pass: Some(false),
            deadline_detection,
            overheads: &o,
            n_cores: 1,
            clock_offsets: &[],
            rmw: Default::default(),
            executors: Some(&executors),
            tail: &tail,
            reaction_hook: &Default::default(),
            hops: &hops,
        },
    )
}

/// GitHub #7573 -- a QoS deadline detector: L + R_take + deadline + the
/// tick, and never 0. Unstated detection is a premise, `deadline-detection`
/// (an `rt-premise` gap: denied on a safety image, a warning elsewhere),
/// never a refusal. Anchored at arrival, the take does not apply; anchored at
/// the take, it is the end of the pass that takes the sample.
#[test]
fn a_qos_deadline_detector_is_charged_its_deadline_its_take_and_the_tick() {
    use crate::{
        ftti_budget::QOS_DEADLINE_RULE,
        image_facts::{DeadlineAnchor, DeadlineDetection},
    };
    let b = budget(QOS_DEADLINE_RULE, 50.0, 200.0);

    let r = realized_qos(&b, None);
    assert_eq!(
        unstated_dims(&r),
        ["deadline-detection"].into_iter().collect()
    );
    assert!(
        r.judgements().is_empty(),
        "not judged on an unstated premise"
    );

    let at = |anchor| Some(DeadlineDetection { anchor });
    let r = realized_qos(&b, at(DeadlineAnchor::Take));
    let d = r.detection.as_ref().unwrap();
    assert!(unstated_dims(&r).is_empty(), "{:?}", r.missing());
    assert_eq!(d.take.us(), Some(4_000), "R_take: the pass that takes it");
    assert_eq!(d.check.us(), Some(1_000), "the expiry waits for the tick");
    assert_eq!(d.total_us(), Some(900 + 4_000 + 50_000 + 1_000));

    // The executor keeps the deadline and restarts it at the take whatever
    // the backend's anchor, so an arrival anchor is charged the take too.
    let r = realized_qos(&b, at(DeadlineAnchor::Arrival));
    let d = r.detection.as_ref().unwrap();
    assert_eq!(d.take.us(), Some(4_000), "{:?}", d.take);
    assert_eq!(d.total_us(), Some(900 + 4_000 + 50_000 + 1_000));
}

/// GitHub #7573 -- the realized charge is at least what the runtime can take
/// when several callbacks of the subscriber's level are ready together, with
/// the verdicts computed by the analysis itself, not stated. The runtime's
/// worst case: the restart waits behind every other member of the level
/// (non-preemptive spin, re-armed at the start of the take's dispatch), the
/// deadline runs, the expiry waits for the tick, then behind every member but
/// the reaction, then the reaction runs:
/// `L + B_take + W + tick + B_expiry + C_reaction`.
#[test]
fn a_qos_deadline_charge_covers_a_level_of_callbacks_ready_together() {
    use crate::{
        ftti_budget::QOS_DEADLINE_RULE,
        guard_hops::{HopDelay, ResolvedHop},
        image_facts::{DeadlineAnchor, DeadlineDetection},
    };
    let member = |node: &str, rank| LevelMember {
        node: node.into(),
        groups: Vec::new(),
        rank,
        priority: 0,
        sched_task: None,
    };
    let plans = [LevelPlan {
        core: Some(0),
        max_levels: 4,
        cap_source: "platform",
        method: LevelMethod::PerRank,
        levels: vec![Level {
            index: 0,
            priority: 0,
            threshold: 0,
            members: vec![member("/mon", 0), member("/busy", 1), member("/extra", 2)],
            sched_tasks: vec![],
            best_effort: vec![],
        }],
        degradations: vec![],
    }];
    const NODES3: [&str; 3] = ["/mon", "/busy", "/extra"];
    let (l_us, w_us, tick_us) = (900, 30_000, 1_000);
    let costed = |cb: &str, node: &str, kind, release, period_us: u64, c_us: u64| CallbackRecord {
        period_us: Some(period_us),
        deadline_us: Some(period_us),
        exec_us: Some(c_us),
        ..record(cb, node, kind, release)
    };
    // C: the subscription 2 ms, two timers 3 and 4 ms, the reaction 1 ms.
    let (c_sub, c_busy, c_extra, c_react) = (2_000, 3_000, 4_000, 1_000);
    let recs = vec![
        costed(
            "/mon/g",
            "/mon",
            CallbackKind::Subscription,
            ReleaseKind::Sporadic,
            100_000,
            c_sub,
        ),
        costed(
            "/mon/stop",
            "/mon",
            CallbackKind::Timer,
            ReleaseKind::Periodic,
            w_us,
            c_react,
        ),
        costed(
            "/busy/tick",
            "/busy",
            CallbackKind::Timer,
            ReleaseKind::Periodic,
            100_000,
            c_busy,
        ),
        costed(
            "/extra/tick",
            "/extra",
            CallbackKind::Timer,
            ReleaseKind::Periodic,
            100_000,
            c_extra,
        ),
    ];
    let mut o = Overheads::zero();
    o.tick = stated(tick_us);
    let tail = crate::rta::stated::pieces(&NODES3);
    let executors = crate::rta::stated::executors(&NODES3);
    let v = crate::rta::analyse_levels(
        &plans,
        &recs,
        false,
        Some(false),
        &o,
        1,
        Default::default(),
        Some(&executors),
        &tail,
        &Default::default(),
    );
    for cv in &v {
        for x in &cv.verdicts {
            assert!(matches!(x.outcome, Outcome::Meets { .. }), "{x:?}");
        }
    }
    let mut b = budget(QOS_DEADLINE_RULE, 30.0, 500.0);
    b.levels[0].reaction.as_mut().unwrap().path = "/mon/stop_path".into();
    let c: BTreeSet<(String, String)> = [("/mon/stop".to_string(), "/mon/stop_path".to_string())]
        .into_iter()
        .collect();
    let hops = [ResolvedHop {
        topic: "/g".into(),
        publisher: "/a".into(),
        subscriber: "/mon/g".into(),
        delay: HopDelay::Known {
            dmin_us: 1,
            dmax_us: l_us,
            stages: vec!["link".into()],
        },
    }];
    let r = realize(
        &b,
        &Inputs {
            carries: &c,
            records: &recs,
            verdicts: &v,
            plans: &plans,
            kernel_budget: false,
            arrival_waits_a_pass: Some(false),
            deadline_detection: Some(DeadlineDetection {
                anchor: DeadlineAnchor::Take,
            }),
            overheads: &o,
            n_cores: 1,
            clock_offsets: &[],
            rmw: Default::default(),
            executors: Some(&executors),
            tail: &tail,
            reaction_hook: &Default::default(),
            hops: &hops,
        },
    );
    let d = r.detection.as_ref().unwrap();
    let take = d.take.us().expect("the take is bounded");
    let b_take = c_react + c_busy + c_extra;
    assert!(take > c_extra, "more than the slowest one callback: {take}");
    assert!(take >= b_take, "R_take {take} < B_take {b_take}");
    let react = r.levels[0].response.us().expect("the reaction is bounded");
    let b_expiry = c_sub + c_busy + c_extra;
    assert!(react >= b_expiry + c_react, "R_reaction {react}");
    let charged = d.total_us().unwrap() + react;
    let runtime = l_us + b_take + w_us + tick_us + b_expiry + c_react;
    assert!(charged >= runtime, "charged {charged} < runtime {runtime}");
}

/// GitHub #7573 -- every detector of the topic fires, so when the fastest
/// declared one (here a QoS deadline whose detection nobody states) has no
/// bound, a bounded silence monitor on the same topic still bounds the
/// detection: a hazard that was shown before is not turned into a gap.
#[test]
fn a_bounded_detector_of_the_topic_stands_in_for_one_with_no_bound() {
    use crate::ftti_budget::QOS_DEADLINE_RULE;
    let mut b = budget(QOS_DEADLINE_RULE, 50.0, 200.0);
    b.detection.as_mut().unwrap().also = vec![Detector {
        topic: "/g".into(),
        rule: "silence-runtime",
        endpoint: "/mon/g".into(),
        bound_ms: 80.0,
        also: Vec::new(),
    }];
    let r = realized_qos(&b, None);
    let d = r.detection.as_ref().unwrap();
    assert_eq!(
        d.rule, "silence-runtime",
        "the bounded one stands in: {d:?}"
    );
    assert!(unstated_dims(&r).is_empty(), "{:?}", r.missing());
    assert_eq!(r.judgements().len(), 1, "the level is judged");

    // A bounded primary keeps today's choice.
    let r = realized_qos(
        &b,
        Some(crate::image_facts::DeadlineDetection {
            anchor: crate::image_facts::DeadlineAnchor::Take,
        }),
    );
    assert_eq!(r.detection.as_ref().unwrap().rule, QOS_DEADLINE_RULE);
}
