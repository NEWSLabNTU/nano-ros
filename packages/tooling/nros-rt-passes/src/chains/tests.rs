use super::*;
use nros_orchestration_ir::{
    callback_record::{CallbackKind, ReleaseSource, Rule},
    levels::{Level as Band, LevelMember, LevelMethod, LevelPlan},
    rta::{Finding as RtaFinding, SessionDrive},
};
use nros_rt_ir::{
    Diag, Dir, Rir, Tir,
    merge::{Buffer, Clock, Hop, MergeInput},
};

use crate::fixed_point::{FIXTURE_TICK_US, agrees_with_rta, iterate, stated_tick, without_a_tick};

const D: Evidence = Evidence::Measured;

fn timer_rec(node: &str, t: u64, j: u64, c: u64, d: u64) -> CallbackRecord {
    CallbackRecord {
        exec_refused: None,
        suspension: None,
        callback: format!("{node}/tick"),
        node: node.into(),
        kind: CallbackKind::Timer,
        rule: Rule::S1R1,
        release_rule: None,
        release: ReleaseKind::Periodic,
        source: ReleaseSource::TimerRate,
        reason: None,
        period_us: Some(t),
        jitter_us: Some(j),
        deadline_us: Some(d),
        deadline_stated: true,
        miss: None,
        exec_us: Some(c),
        exec_evidence: Some(D),
        budget_us: None,
        budget_period_us: None,
        inherited_from: vec![],
        service_peers: Vec::new(),
        queue_depth: None,
        queue_shared_by: None,
    }
}

fn sub_rec(node: &str, endpoint: &str, t: u64, c: u64, d: u64) -> CallbackRecord {
    CallbackRecord {
        callback: format!("{node}/{endpoint}"),
        kind: CallbackKind::Subscription,
        rule: Rule::S1R2,
        release_rule: Some(Rule::S1R3),
        release: ReleaseKind::Sporadic,
        source: ReleaseSource::TopicRate,
        jitter_us: None,
        ..timer_rec(node, t, 0, c, d)
    }
}

fn path(node: &str, p: &str) -> CallbackRef {
    CallbackRef {
        node: node.into(),
        callback: p.into(),
    }
}

fn periodic(src: &str, t: u64, j: u64) -> EventModel {
    EventModel::periodic(src, Premised::new(t, D), Premised::new(j, D))
}

fn trig(callback: &str, topic: &str, publishers: &[CallbackRef], source: EventModel) -> MergeInput {
    MergeInput {
        callback: callback.into(),
        topic: topic.into(),
        kind: InputKind::Triggering,
        source,
        publishers: publishers.to_vec(),
        queue_depth: Some(4),
        topic_period_us: None,
    }
}

fn merge(at: CallbackRef, rule: MergeRule, inputs: Vec<MergeInput>) -> CallbackMerge {
    CallbackMerge {
        callback: at,
        rule,
        inputs,
        timer: None,
        downstream_min_period_us: None,
    }
}

fn hop(topic: &str, kind: InputKind) -> Hop {
    Hop {
        topic: topic.into(),
        kind,
    }
}

fn route(steps: &[CallbackRef], hops: Vec<Hop>, max_latency_us: Option<u64>) -> Route {
    Route {
        chain: "c".into(),
        input_route_index: 0,
        steps: steps.to_vec(),
        hops,
        max_latency_us,
        miss: None,
    }
}

/// One core, one level per record's node in record order, most urgent first.
fn ir(
    records: Vec<CallbackRecord>,
    carries: &[(&str, &str)],
    merges: Vec<CallbackMerge>,
    routes: Vec<Route>,
) -> Ir {
    let mut nodes: Vec<String> = Vec::new();
    for r in &records {
        if !nodes.contains(&r.node) {
            nodes.push(r.node.clone());
        }
    }
    let levels = nodes
        .iter()
        .enumerate()
        .map(|(k, n)| Band {
            index: k,
            priority: 100 - k as i64,
            threshold: k as u8,
            members: vec![LevelMember {
                node: n.clone(),
                groups: Vec::new(),
                rank: k as u8,
                priority: 100 - k as i64,
                sched_task: None,
            }],
            sched_tasks: vec![],
            best_effort: vec![],
        })
        .collect();
    let plan = LevelPlan {
        core: None,
        max_levels: 32,
        cap_source: "platform",
        method: LevelMethod::PerRank,
        levels,
        degradations: vec![],
    };
    let mut tir = Tir::default();
    tir.m1.carries = carries
        .iter()
        .map(|(c, p)| ((*c).to_string(), (*p).to_string()))
        .collect();
    tir.m1.callbacks = records.clone();
    tir.callback_records = records;
    tir.merges = merges;
    tir.routes = routes;
    crate::tests::with_a_free_pass_tail(Ir::new(
        false,
        tir,
        Some(Dir::new(vec![plan], vec![], vec![])),
        // GitHub #6852: the backend's own task reads the sessions, so no
        // drain; a test of the drain states its drive itself.
        Some(
            Rir::default()
                .with_kernel(false, None, stated_tick(FIXTURE_TICK_US), None)
                .with_session_drive(Some(SessionDrive::Task)),
        ),
    ))
}

fn r_of(fp: &FixedPoint, callback: &str) -> u64 {
    match fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback)
        .map(|v| &v.outcome)
    {
        Some(Outcome::Meets { r_us }) => *r_us,
        o => panic!("{callback}: {o:?}"),
    }
}

/// `fp` with every premise of its verdicts stated: the level road leaves
/// the backend, interrupts and pass facts unstated on every image (and these
/// fixtures state no timing profile), so a test of the composition's
/// arithmetic states them here, and the tests of the premises themselves
/// leave one out.
fn stated(mut fp: FixedPoint) -> FixedPoint {
    for v in fp.verdicts.iter_mut().flat_map(|c| &mut c.verdicts) {
        v.gaps.clear();
    }
    fp
}

fn composed(ir: &Ir) -> (FixedPoint, Vec<RouteVerdict>) {
    let fp = stated(iterate(ir).expect("both levels built"));
    let routes = compose(ir, &fp);
    for r in &routes {
        r.check().expect("a verdict that follows from its segments");
    }
    (fp, routes)
}

/// timer `/a/tick` (10 ms, 500 µs jitter) → `/x` → `/b/sub_x` runs `/b/p`
/// → `/y` → `/c/sub_y` runs `/c/q`.
fn chain(max_latency_us: Option<u64>) -> Ir {
    ir(
        vec![
            timer_rec("/a", 10_000, 500, 1_000, 10_000),
            sub_rec("/b", "sub_x", 10_000, 2_000, 20_000),
            sub_rec("/c", "sub_y", 10_000, 2_000, 20_000),
        ],
        &[
            ("/a/tick", "/a/tick"),
            ("/b/sub_x", "/b/p"),
            ("/c/sub_y", "/c/q"),
        ],
        vec![
            merge(
                path("/b", "p"),
                MergeRule::Sum,
                vec![trig(
                    "/b/sub_x",
                    "/x",
                    &[path("/a", "tick")],
                    periodic("/x", 10_000, 500),
                )],
            ),
            merge(
                path("/c", "q"),
                MergeRule::Sum,
                vec![trig(
                    "/c/sub_y",
                    "/y",
                    &[path("/b", "p")],
                    periodic("/y", 10_000, 500),
                )],
            ),
        ],
        vec![route(
            &[path("/b", "p"), path("/c", "q")],
            vec![
                hop("/x", InputKind::Triggering),
                hop("/y", InputKind::Triggering),
            ],
            max_latency_us,
        )],
    )
}

fn names(r: &RouteVerdict) -> Vec<Vec<&'static str>> {
    r.segments
        .iter()
        .map(|s| s.terms.iter().map(|t| t.name).collect())
        .collect()
}

#[test]
fn a_timer_sourced_chain_is_bounded_by_the_timers_gap_and_each_response() {
    let (fp, routes) = composed(&chain(None));
    let r = &routes[0];
    assert_eq!(names(r), [vec!["source-gap", "response"], vec!["response"]]);
    let want = 10_500 + r_of(&fp, "/b/sub_x") + r_of(&fp, "/c/sub_y");
    assert_eq!(r.bound().map(|b| b.us), Some(want), "{r:?}");
    assert_eq!(r.judged(), Judged::NoRequirement);
}

#[test]
fn the_source_gap_is_a_term_of_the_bound_not_only_a_premise() {
    // Fire: the bound counts the timer's T + J (10.5 ms) on top of the
    // responses, so a requirement at the responses alone is missed.
    let (fp, routes) = composed(&chain(None));
    let responses = r_of(&fp, "/b/sub_x") + r_of(&fp, "/c/sub_y");
    let (_, routes_req) = composed(&chain(Some(responses)));
    assert!(routes[0].bound().unwrap().us > responses);
    assert_eq!(
        routes_req[0].judged(),
        Judged::Misses {
            max_latency_us: responses
        }
    );
    let mut findings = Vec::new();
    report(&routes_req, &mut findings);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].diag, Diag::RtChainMisses);
    assert!(
        findings[0].message.contains("source-gap 10500 µs"),
        "{}",
        findings[0].message
    );
    // No fire: with the gap counted, the requirement is met and nothing is
    // reported.
    let (_, met) = composed(&chain(Some(responses + 10_500)));
    assert_eq!(
        met[0].judged(),
        Judged::Meets {
            max_latency_us: responses + 10_500
        }
    );
    let mut none = Vec::new();
    report(&met, &mut none);
    assert!(none.is_empty(), "{none:?}");
}

/// An input from outside the image into `/b/sub_e`, which runs `/b/p`; its
/// longest gap stated or not.
fn external(max_gap: Option<u64>) -> Ir {
    let gap = match max_gap {
        Some(us) => Fact::Known(Premised::new(us, Evidence::Declared)),
        None => Fact::Absent(Absent::on("/b/sub_e", "min_rate", "its longest gap")),
    };
    let source = EventModel::sporadic(
        "/e",
        Fact::Known(Premised::new(20_000, Evidence::Declared)),
        gap,
    );
    ir(
        vec![sub_rec("/b", "sub_e", 20_000, 1_000, 10_000)],
        &[("/b/sub_e", "/b/p")],
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![trig("/b/sub_e", "/e", &[], source)],
        )],
        vec![route(
            &[path("/b", "p")],
            vec![hop("/e", InputKind::Triggering)],
            Some(1_000_000),
        )],
    )
}

#[test]
fn an_external_source_without_min_rate_is_unbounded_naming_min_rate() {
    let (_, routes) = composed(&external(None));
    let r = &routes[0];
    assert!(matches!(r.verdict, Verdict::Unbounded { .. }), "{r:?}");
    let missing = r.missing();
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert_eq!(missing[0].field, "min_rate");
    assert_eq!(missing[0].endpoint.as_deref(), Some("/b/sub_e"));
    let mut findings = Vec::new();
    report(&routes, &mut findings);
    assert_eq!(findings[0].diag, Diag::RtChainUnbounded);
    assert!(
        findings[0]
            .message
            .contains("missing: `min_rate` on `/b/sub_e`"),
        "{}",
        findings[0].message
    );
}

#[test]
fn an_external_sources_stated_min_rate_is_its_first_term() {
    let (fp, routes) = composed(&external(Some(500_000)));
    let r = &routes[0];
    assert_eq!(
        r.bound().map(|b| b.us),
        Some(500_000 + r_of(&fp, "/b/sub_e")),
        "{r:?}"
    );
    assert_eq!(r.segments[0].terms[0].name, "source-gap");
}

/// Two timers into an approximate sync at `/c/p`, the route entering by
/// `/x`.
fn synced(emit_us: Option<Premised>) -> Ir {
    ir(
        vec![
            timer_rec("/a", 10_000, 0, 1_000, 10_000),
            timer_rec("/z", 10_000, 0, 1_000, 10_000),
            sub_rec("/c", "sub_x", 10_000, 1_000, 10_000),
            sub_rec("/c", "sub_y", 10_000, 1_000, 10_000),
        ],
        &[
            ("/a/tick", "/a/tick"),
            ("/z/tick", "/z/tick"),
            ("/c/sub_x", "/c/p"),
            ("/c/sub_y", "/c/p"),
        ],
        vec![merge(
            path("/c", "p"),
            MergeRule::SyncMin {
                policy: SyncPolicy::Approximate {
                    window_us: 8_000,
                    emit_us,
                },
                clock: Clock::Same,
            },
            vec![
                trig(
                    "/c/sub_x",
                    "/x",
                    &[path("/a", "tick")],
                    periodic("/x", 10_000, 0),
                ),
                trig(
                    "/c/sub_y",
                    "/y",
                    &[path("/z", "tick")],
                    periodic("/y", 10_000, 0),
                ),
            ],
        )],
        vec![route(
            &[path("/c", "p")],
            vec![hop("/x", InputKind::Triggering)],
            None,
        )],
    )
}

#[test]
fn an_approximate_sync_with_no_emission_delay_names_it_and_never_counts_it_as_zero() {
    let (_, routes) = composed(&synced(None));
    let r = &routes[0];
    assert!(matches!(r.verdict, Verdict::Unbounded { .. }), "{r:?}");
    assert!(
        r.missing()
            .iter()
            .any(|a| a.endpoint.is_none() && a.field.contains("emission delay")),
        "{:?}",
        r.missing()
    );
}

#[test]
fn a_stated_emission_delay_bounds_the_wait_for_the_set() {
    let (fp, routes) = composed(&synced(Some(Premised::new(300, D))));
    let r = &routes[0];
    assert_eq!(
        names(r),
        [vec![
            "source-gap",
            "sync-window",
            "sync-spread",
            "sync-emit",
            "response"
        ]]
    );
    let spread = r_of(&fp, "/a/tick").max(r_of(&fp, "/z/tick"));
    let response = r_of(&fp, "/c/sub_x").max(r_of(&fp, "/c/sub_y"));
    assert_eq!(
        r.bound().map(|b| b.us),
        Some(10_000 + 8_000 + spread + 300 + response),
        "{r:?}"
    );
}

#[test]
fn a_sampled_hop_waits_one_reader_period_and_its_jitter() {
    // `/a/tick` publishes `/s`; `/b/tick` (20 ms, 1 ms jitter) reads it.
    let mut m = merge(
        path("/b", "tick"),
        MergeRule::Sum,
        vec![MergeInput {
            kind: InputKind::Sampled {
                buffer: Buffer::Latest,
            },
            ..trig(
                "/b/sub_s",
                "/s",
                &[path("/a", "tick")],
                periodic("/s", 10_000, 0),
            )
        }],
    );
    m.timer = Some(periodic("/b/tick", 20_000, 1_000));
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 1_000, 10_000),
            timer_rec("/b", 20_000, 1_000, 2_000, 20_000),
            sub_rec("/b", "sub_s", 10_000, 100, 10_000),
        ],
        &[("/a/tick", "/a/tick"), ("/b/tick", "/b/tick")],
        vec![m],
        vec![route(
            &[path("/b", "tick")],
            vec![hop(
                "/s",
                InputKind::Sampled {
                    buffer: Buffer::Latest,
                },
            )],
            None,
        )],
    );
    let (fp, routes) = composed(&ir);
    let r = &routes[0];
    assert_eq!(names(r), [vec!["source-gap", "sampling", "response"]]);
    assert_eq!(
        r.bound().map(|b| b.us),
        Some(10_000 + 21_000 + r_of(&fp, "/b/tick")),
        "{r:?}"
    );
}

#[test]
fn a_step_outside_the_image_is_not_analysed_and_is_no_missing_fact() {
    let mut ir = chain(None);
    ir.tir.routes[0].steps.push(path("/far", "q"));
    ir.tir.routes[0].hops.push(hop("/z", InputKind::Triggering));
    let (_, routes) = composed(&ir);
    let r = &routes[0];
    let Verdict::Unbounded { gaps, .. } = &r.verdict else {
        panic!("{r:?}")
    };
    assert!(
        gaps.iter()
            .any(|(i, g)| *i == 2 && matches!(g, Gap::NotAnalysed { .. })),
        "{gaps:?}"
    );
    assert!(r.missing().is_empty(), "{:?}", r.missing());
    let mut findings = Vec::new();
    report(&routes, &mut findings);
    assert!(
        findings[0].message.contains("not analysed yet at `/far/q`"),
        "{}",
        findings[0].message
    );
    assert!(!findings[0].message.contains("missing:"));
}

#[test]
fn a_one_shot_source_is_unanalysable() {
    let mut ir = chain(None);
    ir.tir.callback_records[0].release = ReleaseKind::OneShot;
    let fp = iterate(&ir).expect("built");
    let routes = compose(&ir, &fp);
    let Verdict::Unanalysable(r) = &routes[0].verdict else {
        panic!("{:?}", routes[0].verdict)
    };
    assert!(r.construct.contains("/a/tick"), "{r:?}");
}

#[test]
fn a_queue_with_no_stated_depth_leaves_the_triggering_hop_unbounded() {
    let mut ir = chain(None);
    ir.tir.merges[0].inputs[0].queue_depth = None;
    let (_, routes) = composed(&ir);
    let r = &routes[0];
    assert!(
        r.missing()
            .iter()
            .any(|a| a.field == "qos.depth" && a.endpoint.as_deref() == Some("/b/sub_x")),
        "{r:?}"
    );
}

#[test]
fn a_queue_too_shallow_for_its_burst_overwrites_and_a_deep_one_does_not() {
    // Fire: `/x` arrives every 1 ms with 950 µs of jitter into a queue of 1
    // whose reader takes 300 µs: two messages can be waiting.
    let fast = |depth: u32| {
        let mut ir = chain(None);
        let a = &mut ir.tir.callback_records[0];
        (a.period_us, a.jitter_us, a.exec_us, a.deadline_us) =
            (Some(1_000), Some(850), Some(100), Some(1_000));
        let b = &mut ir.tir.callback_records[1];
        (b.period_us, b.exec_us, b.deadline_us) = (Some(1_000), Some(200), Some(100_000));
        let c = &mut ir.tir.callback_records[2];
        (c.period_us, c.exec_us, c.deadline_us) = (Some(1_000), Some(100), Some(100_000));
        ir.tir.merges[0].inputs[0].source = periodic("/x", 1_000, 850);
        ir.tir.merges[1].inputs[0].source = periodic("/y", 1_000, 850);
        ir.tir.merges[0].inputs[0].queue_depth = Some(depth);
        ir.tir.merges[1].inputs[0].queue_depth = Some(64);
        ir
    };
    let (_, shallow) = composed(&fast(1));
    let Verdict::Unbounded { gaps, .. } = &shallow[0].verdict else {
        panic!("{:?}", shallow[0].verdict)
    };
    assert!(
        gaps.iter()
            .any(|(_, g)| matches!(g, Gap::Overwrite { endpoint, .. } if endpoint == "/b/sub_x")),
        "{gaps:?}"
    );
    // No fire: a queue deep enough for every message within the response.
    let (_, deep) = composed(&fast(64));
    assert!(
        !matches!(&deep[0].verdict, Verdict::Unbounded { gaps, .. }
            if gaps.iter().any(|(_, g)| matches!(g, Gap::Overwrite { .. }))),
        "{:?}",
        deep[0].verdict
    );
}

// GitHub #7192 -- #6, the queue term's two η calls (an external source's
// stated arrivals, and each in-image publisher's), at a window of exactly
// k·T. A message leaves the queue at its reader's job start, no later than
// its arrival + R − C with C ≥ 1 µs, so the messages a later arrival finds
// arrived in [a₀, a₀ + R − C]: the half-open η(R) holds them, the same
// argument as S3.R7's. Over R = 20: releases at 0 and 10, two, for a
// periodic stream and for one stated by its least spacing alike.
#[test]
fn the_queue_term_counts_a_half_open_window_at_a_whole_number_of_periods() {
    assert_eq!(eta(&periodic("/x", 10, 0), 20), Ok(2));
    assert_eq!(eta(&periodic("/x", 10, 0), 21), Ok(3));
    let spaced = EventModel {
        period_us: None,
        jitter_us: None,
        d_min_us: Fact::Known(Premised::new(10, Evidence::Declared)),
        ..periodic("/x", 10, 0)
    };
    assert_eq!(eta(&spaced, 20), Ok(2));
}

#[test]
fn the_queue_analysis_verdict_wins_when_it_judged_the_queue() {
    let ir = chain(None);
    let mut fp = stated(iterate(&ir).expect("built"));
    for v in fp.verdicts.iter_mut().flat_map(|c| &mut c.verdicts) {
        if v.callback == "/b/sub_x" {
            v.findings.push(RtaFinding {
                dim: "queue-depth",
                reason: "up to 3 sample(s) against a depth of 1".into(),
            });
        }
    }
    let routes = compose(&ir, &fp);
    let Verdict::Unbounded { gaps, .. } = &routes[0].verdict else {
        panic!("{:?}", routes[0].verdict)
    };
    assert!(
        gaps.iter()
            .any(|(_, g)| matches!(g, Gap::Overwrite { why, .. } if why.contains("depth of 1"))),
        "{gaps:?}"
    );
}

#[test]
fn an_unsettled_fixed_point_is_its_own_gap_not_a_missing_fact() {
    let ir = chain(None);
    let mut fp = stated(iterate(&ir).expect("built"));
    let cap = Absent::of_merge(
        format!("arrivals that settle within {MAX_ROUNDS} rounds"),
        "the release jitter, which kept growing",
    );
    fp.settled = false;
    for (c, r) in &mut fp.rounds.last_mut().unwrap().releases {
        if c == &path("/c", "q") {
            *r = Released::Missing {
                facts: vec![cap.clone()],
            };
        }
    }
    let routes = compose(&ir, &fp);
    let Verdict::Unbounded { gaps, .. } = &routes[0].verdict else {
        panic!("{:?}", routes[0].verdict)
    };
    assert!(
        gaps.iter().any(|(i, g)| *i == 1 && *g == Gap::Unsettled),
        "{gaps:?}"
    );
    assert!(routes[0].missing().is_empty());
}

#[test]
fn the_pass_runs_after_the_fixed_point_and_reports_each_route() {
    let ir = external(None);
    let (results, findings) = crate::run(crate::registry(), &ir).expect("an order");
    let routes = results
        .get::<Vec<RouteVerdict>>("chain-compose")
        .expect("ran");
    assert_eq!(routes.len(), 1);
    assert!(
        findings
            .iter()
            .any(|f| f.diag == Diag::RtChainUnbounded && f.subject == "c"),
        "{findings:?}"
    );
}

#[test]
fn a_step_with_no_stated_execution_time_names_it_as_a_missing_fact() {
    let mut ir = chain(None);
    ir.tir.callback_records[2].exec_us = None;
    ir.tir.m1.callbacks[2].exec_us = None;
    let (_, routes) = composed(&ir);
    let r = &routes[0];
    assert!(
        r.missing()
            .iter()
            .any(|a| a.field == "the `execution-time` fact"
                && a.endpoint.as_deref() == Some("/c/sub_y")),
        "{r:?}"
    );
    // Named as a fact, not as an opaque step gap.
    let Verdict::Unbounded { gaps, .. } = &r.verdict else {
        panic!("{:?}", r.verdict)
    };
    assert!(
        !gaps.iter().any(|(_, g)| matches!(g, Gap::Step { .. })),
        "{gaps:?}"
    );
}

#[test]
fn a_service_source_with_no_stated_gap_is_a_missing_fact_never_zero() {
    // `/s/srv` is a service server publishing `/x` with no stated rate;
    // `/b/sub_x` runs `/b/p`.
    let mut srv = sub_rec("/s", "srv", 10_000, 500, 10_000);
    srv.kind = CallbackKind::ServiceServer;
    srv.period_us = None;
    let ir = ir(
        vec![srv, sub_rec("/b", "sub_x", 10_000, 1_000, 20_000)],
        &[("/s/srv", "/s/srv"), ("/b/sub_x", "/b/p")],
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![trig(
                "/b/sub_x",
                "/x",
                &[path("/s", "srv")],
                periodic("/x", 10_000, 0),
            )],
        )],
        vec![route(
            &[path("/b", "p")],
            vec![hop("/x", InputKind::Triggering)],
            Some(1_000_000),
        )],
    );
    let fp = iterate(&ir).expect("built");
    let routes = compose(&ir, &fp);
    let r = &routes[0];
    r.check().unwrap();
    // No fire: never bounded without the source's longest gap.
    assert_eq!(r.bound(), None, "{r:?}");
    let first = &r.segments[0].terms[0];
    assert_eq!(first.name, "source-gap");
    assert!(
        matches!(&first.value, Err(Gap::Fact(a)) if a.field == "min_rate"
            && a.endpoint.as_deref() == Some("/s/srv")),
        "{first:?}"
    );
}

/// `chain`'s fixed point with every premise stated but, on `/b/sub_x`, the
/// kernel tick when `tick_unstated`.
fn with_tick(tick_unstated: bool) -> (Ir, FixedPoint) {
    let ir = chain(None);
    let mut fp = stated(iterate(&ir).expect("built"));
    if tick_unstated {
        for v in fp.verdicts.iter_mut().flat_map(|c| &mut c.verdicts) {
            if v.callback == "/b/sub_x" {
                v.gaps.push(nros_orchestration_ir::rta::Gap {
                    dim: "tick",
                    reason: "the board's timing profile states no kernel tick".into(),
                });
            }
        }
    }
    (ir, fp)
}

#[test]
fn a_met_response_on_an_unstated_tick_is_no_bound_and_names_the_tick() {
    // Fire: `/b/sub_x` meets its deadline, but on an unstated tick.
    let (ir, fp) = with_tick(true);
    let routes = compose(&ir, &fp);
    let r = &routes[0];
    r.check().unwrap();
    let Verdict::Unbounded { would_be, .. } = &r.verdict else {
        panic!("{:?}", r.verdict)
    };
    assert!(
        r.missing()
            .iter()
            .any(|a| a.field == "the `tick` fact" && a.endpoint.as_deref() == Some("/b/sub_x")),
        "{:?}",
        r.missing()
    );
    // The number is held back, not lost: it is what stating the tick shows.
    let (_, stated_fp) = with_tick(false);
    let want = 10_500 + r_of(&stated_fp, "/b/sub_x") + r_of(&stated_fp, "/c/sub_y");
    assert_eq!(would_be.map(|b| b.us), Some(want));
    let mut findings = Vec::new();
    report(&routes, &mut findings);
    assert!(
        findings[0]
            .message
            .contains(&format!("would be bounded at {want} µs")),
        "{}",
        findings[0].message
    );
}

#[test]
fn a_met_response_with_its_tick_stated_is_bounded() {
    // No fire: the same chain with the tick stated.
    let (ir, fp) = with_tick(false);
    let routes = compose(&ir, &fp);
    assert!(
        matches!(routes[0].verdict, Verdict::Bounded { .. }),
        "{:?}",
        routes[0].verdict
    );
}

#[test]
fn a_missing_fact_two_chains_share_names_both_once() {
    let (mut ir, fp) = with_tick(true);
    let mut second = ir.tir.routes[0].clone();
    second.chain = "d".into();
    ir.tir.routes.push(second);
    let routes = compose(&ir, &fp);
    let mut findings = Vec::new();
    report(&routes, &mut findings);
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(
        findings[0].message.contains("(it also blocks `d`)"),
        "{}",
        findings[0].message
    );
    assert!(
        findings[1].message.contains("(it also blocks `c`)"),
        "{}",
        findings[1].message
    );
}

// RFC-0154 D1, GitHub #6711: a step whose response the analysis refuses
// makes the route unanalysable with that construct and rule, never unbounded
// on a fact that cannot help.
#[test]
fn a_refused_step_refuses_the_route_with_its_construct() {
    let ir = chain(None);
    let mut fp = stated(iterate(&ir).expect("both levels built"));
    for v in fp
        .verdicts
        .iter_mut()
        .flat_map(|c| &mut c.verdicts)
        .filter(|v| v.callback == "/c/sub_y")
    {
        v.outcome = Outcome::Refused {
            construct: "a level ordered by earliest deadline".into(),
            rule: "the level analysis covers fixed-priority levels only",
            also_missing: Vec::new(),
        };
    }
    let routes = compose(&ir, &fp);
    routes[0]
        .check()
        .expect("a verdict that follows from its segments");
    let Verdict::Unanalysable(Refusal { construct, rule }) = &routes[0].verdict else {
        panic!("{:?}", routes[0].verdict)
    };
    assert_eq!(construct, "a level ordered by earliest deadline");
    assert_eq!(rule, "the level analysis covers fixed-priority levels only");
    assert!(routes[0].missing().is_empty(), "{:?}", routes[0]);
}

/// `ir` on a kernel whose timing profile states a `tick_us` tick.
fn on_a_tick(mut ir: Ir, tick_us: u64) -> Ir {
    // Only the tick: the rest of the kernel's overheads (a free pass tail)
    // stay as the fixture states them.
    ir.rir.as_mut().expect("realized").overheads.tick = stated_tick(tick_us).tick;
    ir
}

/// The minimal case of a timer released on a tick: `/a/tick` (T = 1500 µs,
/// J = 0) → `/x` → `/b/sub_x` runs `/b/p`. On a 1000 µs tick its nominal
/// releases 0, 1500, 3000, 4500 are made ready at the ticks 0, 2000, 3000,
/// 5000, so two of them lie 2000 µs apart.
fn minimal_timer_chain() -> Ir {
    ir(
        vec![
            timer_rec("/a", 1_500, 0, 100, 1_500),
            sub_rec("/b", "sub_x", 1_500, 100, 3_000),
        ],
        &[("/a/tick", "/a/tick"), ("/b/sub_x", "/b/p")],
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![trig(
                "/b/sub_x",
                "/x",
                &[path("/a", "tick")],
                periodic("/x", 1_500, 0),
            )],
        )],
        vec![route(
            &[path("/b", "p")],
            vec![hop("/x", InputKind::Triggering)],
            None,
        )],
    )
}

/// A longest gap or a minimum distance no stated fact can give.
fn refused_fact(origin: &str) -> Fact {
    Fact::refused([Refused::new(
        origin,
        "a request from outside the image has no longest-gap key",
        "no key states the longest gap of such a request",
    )])
}

/// `external`, with the source's facts given outright.
fn external_with(d_min: Fact, max_gap: Fact) -> Ir {
    let source = EventModel::sporadic("/e", d_min, max_gap);
    ir(
        vec![sub_rec("/b", "sub_e", 20_000, 1_000, 10_000)],
        &[("/b/sub_e", "/b/p")],
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![trig("/b/sub_e", "/e", &[], source)],
        )],
        vec![route(
            &[path("/b", "p")],
            vec![hop("/e", InputKind::Triggering)],
            Some(1_000_000),
        )],
    )
}

fn term_us(r: &RouteVerdict, name: &str) -> u64 {
    let t = r
        .segments
        .iter()
        .flat_map(|s| &s.terms)
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no `{name}` term: {r:?}"));
    t.value.as_ref().expect("a known term").us
}

#[test]
fn a_timers_source_gap_carries_the_kernel_tick() {
    // Fire: a 1000 µs tick makes a 2000 µs gap of a 1500 µs timer, so the
    // source gap is T + J + tick, never T + J.
    let (_, routes) = composed(&on_a_tick(minimal_timer_chain(), 1_000));
    assert_eq!(term_us(&routes[0], "source-gap"), 1_500 + 1_000);
}

#[test]
fn a_timers_source_gap_on_a_tick_of_zero_is_its_period_and_jitter() {
    // No fire: a stated tick of 0 widens nothing.
    let (_, routes) = composed(&on_a_tick(minimal_timer_chain(), 0));
    assert_eq!(term_us(&routes[0], "source-gap"), 1_500);
}

// 241's review of #6793: an unstated tick is a missing fact outside rta
// too, never charged as 0.
#[test]
fn a_timers_source_gap_on_an_unstated_tick_is_a_gap_naming_the_tick() {
    let ir = without_a_tick(minimal_timer_chain());
    let routes = compose(&ir, &stated(iterate(&ir).expect("built")));
    routes[0].check().unwrap();
    let gap = routes[0]
        .segments
        .iter()
        .flat_map(|s| &s.terms)
        .find(|t| t.name == "source-gap")
        .expect("a source-gap term");
    assert!(
        matches!(&gap.value, Err(Gap::Fact(a)) if a.field == "tick_us"
            && a.endpoint.as_deref() == Some("/a/tick")),
        "{gap:?}"
    );
    assert!(
        matches!(routes[0].verdict, Verdict::Unbounded { .. }),
        "{:?}",
        routes[0].verdict
    );
}

#[test]
fn a_sampling_readers_timer_wait_carries_the_kernel_tick() {
    // `/a/tick` publishes `/s`; `/b/tick` (T = 1500 µs, J = 0) samples it.
    // Both are timers on a 1000 µs tick: each wait is T + J + tick.
    let ov = stated_tick(1_000);
    let reader = timer_rec("/b", 1_500, 0, 100, 1_500);
    let mut m = merge(
        path("/b", "tick"),
        MergeRule::Sum,
        vec![MergeInput {
            kind: InputKind::Sampled {
                buffer: Buffer::Latest,
            },
            ..trig(
                "/b/sub_s",
                "/s",
                &[path("/a", "tick")],
                periodic("/s", 1_500, 0),
            )
        }],
    );
    // As `merges::lower` builds a timer path's release.
    m.timer = timer_model("/b/tick", &reader, &ov);
    let ir = on_a_tick(
        ir(
            vec![
                timer_rec("/a", 1_500, 0, 100, 1_500),
                reader,
                sub_rec("/b", "sub_s", 1_500, 100, 1_500),
            ],
            &[("/a/tick", "/a/tick"), ("/b/tick", "/b/tick")],
            vec![m],
            vec![route(
                &[path("/b", "tick")],
                vec![hop(
                    "/s",
                    InputKind::Sampled {
                        buffer: Buffer::Latest,
                    },
                )],
                None,
            )],
        ),
        1_000,
    );
    let (_, routes) = composed(&ir);
    assert_eq!(term_us(&routes[0], "source-gap"), 2_500);
    assert_eq!(term_us(&routes[0], "sampling"), 2_500);
}

#[test]
fn a_timer_sources_release_agrees_with_rtas_and_a_bare_jitter_model_does_not() {
    let ir = on_a_tick(minimal_timer_chain(), 1_000);
    let fp = stated(iterate(&ir).expect("built"));
    let f = Facts::new(&ir, &fp);
    let Ok(Released::Model { release, .. }) = f.release(&path("/a", "tick")) else {
        panic!("a timer has a release");
    };
    let r = &ir.tir.callback_records[0];
    let ov = stated_tick(1_000);
    agrees_with_rta(r, &ov, &release).unwrap();
    // The mutant: the record's bare jitter, as the chain path built it
    // before it read the tick.
    let bare = periodic("/a/tick", 1_500, r.jitter_us.unwrap());
    assert!(agrees_with_rta(r, &ov, &bare).is_err());
}

#[test]
fn a_timer_source_that_states_no_jitter_is_a_gap_naming_it_never_zero() {
    let mut ir = on_a_tick(minimal_timer_chain(), 1_000);
    ir.tir.callback_records[0].jitter_us = None;
    ir.tir.m1.callbacks[0].jitter_us = None;
    let fp = stated(iterate(&ir).expect("built"));
    let routes = compose(&ir, &fp);
    let gap = routes[0]
        .segments
        .iter()
        .flat_map(|s| &s.terms)
        .find(|t| t.name == "source-gap")
        .expect("a source-gap term");
    assert!(
        matches!(&gap.value, Err(Gap::Fact(a)) if a.field == "timer_jitter_ms"
            && a.endpoint.as_deref() == Some("/a/tick")),
        "{gap:?}"
    );
}

// GitHub #6786 (g): one timer term, so the bound moves by exactly one tick
// beyond what rta's own response times move by.
#[test]
fn a_one_timer_chains_bound_moves_by_one_tick_per_timer_term() {
    let at = |tick_us: u64| {
        let ir = on_a_tick(minimal_timer_chain(), tick_us);
        let (fp, routes) = composed(&ir);
        let Verdict::Bounded { bound } = routes[0].verdict else {
            panic!("{:?}", routes[0].verdict)
        };
        let response = term_us(&routes[0], "response");
        assert_eq!(
            response,
            r_of(&fp, "/b/sub_x"),
            "the response term is rta's"
        );
        (bound.us, response)
    };
    let (b0, r0) = at(0);
    for t in [1, 250, 1_000] {
        let (b, r) = at(t);
        assert_eq!(b - b0, t + (r - r0), "tick {t}: one timer term, one tick");
    }
}

/// `fp` with every premise stated but the kernel tick: rta's own `tick`
/// gaps are kept.
fn stated_but_the_tick(mut fp: FixedPoint) -> FixedPoint {
    for v in fp.verdicts.iter_mut().flat_map(|c| &mut c.verdicts) {
        v.gaps.retain(|g| g.dim == "tick");
    }
    fp
}

// GitHub #6786 (b): an unstated tick is a missing fact, never 0, end to end:
// rta's gap, not one planted on the fixed point.
#[test]
fn an_unstated_tick_refuses_a_timer_chain_bounded_and_names_the_tick() {
    let ir = without_a_tick(minimal_timer_chain());
    let routes = compose(&ir, &stated_but_the_tick(iterate(&ir).expect("built")));
    routes[0].check().unwrap();
    assert!(
        matches!(routes[0].verdict, Verdict::Unbounded { .. }),
        "{:?}",
        routes[0].verdict
    );
    assert!(
        routes[0]
            .missing()
            .iter()
            .any(|a| a.field == "the `tick` fact"),
        "{:?}",
        routes[0].missing()
    );
    // And the chain path's own model of the timer names it too (#6793).
    assert!(
        routes[0].missing().iter().any(|a| a.field == "tick_us"),
        "{:?}",
        routes[0].missing()
    );

    // The control: the same chain with a stated tick is bounded.
    let ir = on_a_tick(minimal_timer_chain(), 1_000);
    let routes = compose(&ir, &stated_but_the_tick(iterate(&ir).expect("built")));
    assert!(
        matches!(routes[0].verdict, Verdict::Bounded { .. }),
        "{:?}",
        routes[0].verdict
    );
}

#[test]
fn a_refused_source_gap_refuses_the_route_naming_where_it_started() {
    let known = Fact::Known(Premised::new(20_000, Evidence::Declared));
    let (_, routes) = composed(&external_with(known, refused_fact("/b/sub_e")));
    let Verdict::Unanalysable(r) = &routes[0].verdict else {
        panic!("a refused source is a refusal, never a missing fact: {routes:?}");
    };
    assert!(r.construct.contains("on `/b/sub_e`"), "{r:?}");
    assert!(r.rule.contains("no key states the longest gap"), "{r:?}");
    assert!(routes[0].missing().is_empty(), "{routes:?}");
}

#[test]
fn a_refused_minimum_distance_refuses_the_arrival_count() {
    // The queue's arrival count needs the LOWER bound; with none that any
    // fact could give, the count is refused, not reported missing. (A step
    // whose own arrivals are refused gets no met verdict for the queue term
    // to read; carrying a refused time into the verdict comes with the first
    // producer of one: #6712's request row.)
    let gap = Fact::Known(Premised::new(500_000, Evidence::Declared));
    let stream = EventModel::sporadic("/e", refused_fact("/b/sub_e"), gap);
    match eta(&stream, 10_000) {
        Err(Err(r)) => assert!(r.construct.contains("on `/b/sub_e`"), "{r:?}"),
        other => panic!("a refused minimum distance is a refusal: {other:?}"),
    }
    let absent = EventModel::sporadic(
        "/e",
        Fact::Absent(Absent::on("/b/sub_e", "max_rate", "a bound")),
        Fact::Known(Premised::new(500_000, Evidence::Declared)),
    );
    assert!(matches!(eta(&absent, 10_000), Err(Ok(Gap::Fact(_)))));
}

/// `/a/p` takes two inputs from outside the image whose longest gaps are
/// both refused, and publishes `/x` into `/b/q`; the route starts at `/x`.
fn refused_upstream() -> Ir {
    let known = || Fact::Known(Premised::new(20_000, Evidence::Declared));
    let src = |t: &str, origin: &str| EventModel::sporadic(t, known(), refused_fact(origin));
    ir(
        vec![
            sub_rec("/a", "sub_z", 20_000, 1_000, 10_000),
            sub_rec("/a", "sub_m", 20_000, 1_000, 10_000),
            sub_rec("/b", "sub_x", 20_000, 1_000, 10_000),
        ],
        &[
            ("/a/sub_z", "/a/p"),
            ("/a/sub_m", "/a/p"),
            ("/b/sub_x", "/b/q"),
        ],
        vec![
            merge(
                path("/a", "p"),
                MergeRule::Sum,
                vec![
                    trig("/a/sub_z", "/z", &[], src("/z", "/a/sub_z")),
                    trig("/a/sub_m", "/m", &[], src("/m", "/a/sub_m")),
                ],
            ),
            merge(
                path("/b", "q"),
                MergeRule::Sum,
                vec![trig(
                    "/b/sub_x",
                    "/x",
                    &[path("/a", "p")],
                    periodic("/x", 20_000, 0),
                )],
            ),
        ],
        vec![route(
            &[path("/b", "q")],
            vec![hop("/x", InputKind::Triggering)],
            Some(1_000_000),
        )],
    )
}

#[test]
fn a_refusal_upstream_reaches_a_route_downstream_with_every_origin() {
    let (_, routes) = composed(&refused_upstream());
    let Verdict::Unanalysable(r) = &routes[0].verdict else {
        panic!("an inherited refusal stays a refusal downstream: {routes:?}");
    };
    // Both origins, sorted, so the output is deterministic.
    let m = r.construct.find("`/a/sub_m`").expect("names /a/sub_m");
    let z = r.construct.find("`/a/sub_z`").expect("names /a/sub_z");
    assert!(m < z, "{r:?}");
}

/// `/a/p` synchronises (`approximate`) a timer's `/t` with an outside input
/// `/s` whose longest gap is refused, and publishes `/x` into `/b/q`.
fn refused_sync() -> Ir {
    let known = || Fact::Known(Premised::new(20_000, Evidence::Declared));
    let approximate = MergeRule::SyncMin {
        policy: SyncPolicy::Approximate {
            window_us: 50_000,
            emit_us: Some(Premised::new(0, Evidence::Declared)),
        },
        clock: Clock::Same,
    };
    ir(
        vec![
            timer_rec("/t", 10_000, 0, 1_000, 10_000),
            sub_rec("/a", "sub_t", 10_000, 1_000, 10_000),
            sub_rec("/a", "sub_s", 20_000, 1_000, 10_000),
            sub_rec("/b", "sub_x", 20_000, 1_000, 10_000),
        ],
        &[
            ("/a/sub_t", "/a/p"),
            ("/a/sub_s", "/a/p"),
            ("/b/sub_x", "/b/q"),
        ],
        vec![
            merge(
                path("/a", "p"),
                approximate,
                vec![
                    trig(
                        "/a/sub_t",
                        "/tt",
                        &[path("/t", "tick")],
                        periodic("/tt", 10_000, 0),
                    ),
                    trig(
                        "/a/sub_s",
                        "/s",
                        &[],
                        EventModel::sporadic("/s", known(), refused_fact("/a/sub_s")),
                    ),
                ],
            ),
            merge(
                path("/b", "q"),
                MergeRule::Sum,
                vec![trig(
                    "/b/sub_x",
                    "/x",
                    &[path("/a", "p")],
                    periodic("/x", 20_000, 0),
                )],
            ),
        ],
        vec![route(
            &[path("/b", "q")],
            vec![hop("/x", InputKind::Triggering)],
            Some(1_000_000),
        )],
    )
}

#[test]
fn a_sync_over_a_refused_input_refuses_the_routes_behind_it() {
    let (_, routes) = composed(&refused_sync());
    let Verdict::Unanalysable(r) = &routes[0].verdict else {
        panic!("a refused sync input is refused downstream, never a missing rate: {routes:?}");
    };
    assert!(r.construct.contains("on `/a/sub_s`"), "{r:?}");
    assert!(
        routes[0].missing().iter().all(|a| a.field != "rate"),
        "{routes:?}"
    );
}

#[test]
fn one_refused_publisher_refuses_the_source_over_another_ones_missing_gap() {
    // The source's gap is the worst of its publishers' (a maximum of upper
    // bounds): a refusal dominates a missing fact there. `/x` has two
    // publishers: `/a/p`, whose gap is refused, and `/c/r`, whose gap is only
    // missing.
    let known = || Fact::Known(Premised::new(20_000, Evidence::Declared));
    let ir = ir(
        vec![
            sub_rec("/a", "sub_s", 20_000, 1_000, 10_000),
            sub_rec("/c", "sub_w", 20_000, 1_000, 10_000),
            sub_rec("/b", "sub_x", 20_000, 1_000, 10_000),
        ],
        &[
            ("/a/sub_s", "/a/p"),
            ("/c/sub_w", "/c/r"),
            ("/b/sub_x", "/b/q"),
        ],
        vec![
            merge(
                path("/a", "p"),
                MergeRule::Sum,
                vec![trig(
                    "/a/sub_s",
                    "/s",
                    &[],
                    EventModel::sporadic("/s", known(), refused_fact("/a/sub_s")),
                )],
            ),
            merge(
                path("/c", "r"),
                MergeRule::Sum,
                vec![trig(
                    "/c/sub_w",
                    "/w",
                    &[],
                    EventModel::sporadic(
                        "/w",
                        known(),
                        Fact::Absent(Absent::on("/c/sub_w", "min_rate", "its longest gap")),
                    ),
                )],
            ),
            merge(
                path("/b", "q"),
                MergeRule::Sum,
                vec![trig(
                    "/b/sub_x",
                    "/x",
                    &[path("/a", "p"), path("/c", "r")],
                    periodic("/x", 20_000, 0),
                )],
            ),
        ],
        vec![route(
            &[path("/b", "q")],
            vec![hop("/x", InputKind::Triggering)],
            Some(1_000_000),
        )],
    );
    let (_, routes) = composed(&ir);
    let Verdict::Unanalysable(r) = &routes[0].verdict else {
        panic!("a refusal dominates a missing fact at the worst gap: {routes:?}");
    };
    assert!(r.construct.contains("on `/a/sub_s`"), "{r:?}");
}

// GitHub #6767 -- RFC-0151 D18: what a write under the RMW's socket-writing
// lock does on the board reaches every hop this image writes.
fn written(
    ir: Ir,
    full: nros_orchestration_ir::timing_profile::FullBuffer,
    queue: u32,
    retry: Option<Vec<nros_orchestration_ir::rta::BackendTaskFact>>,
) -> Ir {
    use nros_orchestration_ir::timing_profile::{FullBuffer, WriteSemantics};
    let deferred = full == FullBuffer::Deferred;
    let write = WriteSemantics {
        blocks: false,
        full_buffer: full,
        c_us: 4,
        evidence: Evidence::Measured,
        deferral_us: deferred.then_some(500),
        queue: deferred.then_some(queue),
        retry_holder: deferred.then(|| "flush".to_string()),
    };
    let mut ir = ir;
    // The writes the image makes: each merge input's in-image publisher on
    // its topic, as `merges::writes` reads the model.
    let mut writes: Vec<nros_rt_ir::merge::Write> = ir
        .tir
        .merges
        .iter()
        .flat_map(|m| &m.inputs)
        .flat_map(|i| {
            i.publishers.iter().map(|p| nros_rt_ir::merge::Write {
                path: p.clone(),
                topic: i.topic.clone(),
            })
        })
        .collect();
    writes.sort();
    writes.dedup();
    ir.tir.writes = writes;
    let rir = ir.rir.take().expect("a realized level");
    ir.rir = Some(rir.with_rmw_write(Some(write)).with_rmw_tasks(retry));
    ir
}

/// `flush`: one 200 µs send every 50 ms, which never waits mid-run.
fn flush_task() -> Vec<nros_orchestration_ir::rta::BackendTaskFact> {
    use nros_orchestration_ir::rta::{BackendTaskFact, BackendWork, Suspension, WorkRelease};
    vec![BackendTaskFact {
        name: "flush".into(),
        evidence: Evidence::Measured,
        work: vec![BackendWork {
            name: "flush".into(),
            release: WorkRelease::Periodic { period_us: 50_000 },
            c_us: Some(200),
            suspension: Some(Suspension::None),
            evidence: None,
            run: None,
        }],
    }]
}

fn refused_rule(r: &RouteVerdict) -> (&str, &str) {
    match &r.verdict {
        Verdict::Unanalysable(Refusal { construct, rule }) => (construct, rule),
        v => panic!("{v:?}"),
    }
}

// 142's ruling (b): a dropped write is a transport loss, so the route goes
// through S7.R9's clause, which no transport-loss bound discharges yet.
#[test]
fn a_hop_written_with_dropped_writes_refuses_the_route_through_the_loss_clause() {
    use nros_orchestration_ir::timing_profile::FullBuffer;
    let ir = written(chain(None), FullBuffer::Dropped, 0, None);
    let (_, routes) = composed(&ir);
    let (construct, rule) = refused_rule(&routes[0]);
    assert!(construct.contains("`/y` from `/b/p`"), "{construct}");
    assert!(
        construct.contains("full_buffer = \"dropped\""),
        "{construct}"
    );
    assert_eq!(rule, DROPPED_RULE);
    // The hop into the first step comes from outside the route's steps: only
    // a hop this image writes is refused.
    assert!(!construct.contains("`/x`"), "{construct}");
}

// 142's correction 1: a deferred message waits `deferral_us` and then its
// retry holder's response, and that residence is the hop's term.
#[test]
fn a_deferred_write_adds_its_residence_to_the_hop_it_writes() {
    use nros_orchestration_ir::timing_profile::FullBuffer;
    let ir = written(chain(None), FullBuffer::Deferred, 8, Some(flush_task()));
    let (fp, routes) = composed(&ir);
    let r = &routes[0];
    assert!(r.bound().is_some(), "{r:?}");
    assert_eq!(names(r)[1], ["deferral", "response"]);
    let flush = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.backend)
        .find(|v| v.callback == "flush")
        .map(|v| match v.outcome {
            Outcome::Meets { r_us } => r_us,
            ref o => panic!("{o:?}"),
        })
        .expect("the retry holder's verdict");
    let deferral = r.segments[1]
        .terms
        .iter()
        .find(|t| t.name == "deferral")
        .and_then(|t| t.value.as_ref().ok())
        .map(|p| p.us);
    assert_eq!(deferral, Some(500 + flush));
}

// Correction 1 and the queue bound: every write the session's publishers
// make within the residence must fit the queue, else one finds it full and
// is dropped.
#[test]
fn a_deferral_queue_its_session_can_fill_refuses_the_route() {
    use nros_orchestration_ir::timing_profile::FullBuffer;
    let ir = written(chain(None), FullBuffer::Deferred, 1, Some(flush_task()));
    let (_, routes) = composed(&ir);
    let (construct, rule) = refused_rule(&routes[0]);
    assert!(
        construct.contains("deferral queue full") && construct.contains("`queue = 1`"),
        "{construct}"
    );
    assert_eq!(rule, DROPPED_RULE);
}

// GitHub #6767 (142's review): the queue holds every write the session
// makes: one per (path, topic), so a path on two topics writes twice, and the
// backend's own periodic sends too. Within the ~0.7 ms residence each 10 ms
// write lands once: `/a/tick` on `/x`, `/b/p` on `/y`, and `flush`'s send.
#[test]
fn the_deferral_queue_counts_each_write_of_each_path_and_the_backends_own() {
    use nros_orchestration_ir::timing_profile::FullBuffer;
    let refused = |ir: &Ir| {
        let (_, routes) = composed(ir);
        matches!(&routes[0].verdict, Verdict::Unanalysable(r)
            if r.construct.contains("deferral queue full"))
    };
    let fits = written(chain(None), FullBuffer::Deferred, 3, Some(flush_task()));
    assert!(!refused(&fits), "3 writes in a queue of 3");
    // The backend's send counts: two from the paths alone would fit 2.
    let backend = written(chain(None), FullBuffer::Deferred, 2, Some(flush_task()));
    assert!(refused(&backend), "the backend's send is the third");
    // `/b/p` also on `/z`: a fourth write.
    let mut two_topics = written(chain(None), FullBuffer::Deferred, 3, Some(flush_task()));
    two_topics.tir.writes.push(nros_rt_ir::merge::Write {
        path: path("/b", "p"),
        topic: "/z".into(),
    });
    assert!(refused(&two_topics), "a path on two topics writes twice");
    // A write the model wires for a path this image does not run is not
    // this session's.
    let mut elsewhere = written(chain(None), FullBuffer::Deferred, 3, Some(flush_task()));
    elsewhere.tir.writes.push(nros_rt_ir::merge::Write {
        path: path("/other", "p"),
        topic: "/w".into(),
    });
    assert!(!refused(&elsewhere), "another image's write");
}

// GitHub #6767 (142's review): a write released at exactly k·T after the
// window opens is still in the queue: the window is closed at both ends.
#[test]
fn a_write_at_the_end_of_the_residence_is_counted() {
    let every_100 = periodic("/x", 100, 0);
    assert_eq!(writes_within(&every_100, 200), Some(3), "at 0, 100 and 200");
    assert_eq!(writes_within(&every_100, 199), Some(2));
    // Jitter pulls a later write into the window.
    assert_eq!(writes_within(&periodic("/x", 100, 1), 199), Some(3));
}

// GitHub #6767 (142's review): the backend's own writes. A periodic part
// writes once a period, a per-message one (zenoh-pico answers a PUT request
// with a final response) once per message of each message-driven callback,
// both over the closed window; a part with no stated rate has no bound.
#[test]
fn the_backends_own_writes_count_per_period_and_per_message() {
    use nros_orchestration_ir::rta::{BackendWork, Suspension, WorkRelease};
    let part = |name: &str, release: WorkRelease| BackendWork {
        name: name.into(),
        release,
        c_us: Some(10),
        suspension: Some(Suspension::None),
        evidence: None,
        run: None,
    };
    let mut tasks = flush_task();
    // `flush` sends every 50 ms: 0 and 50 ms in a closed 50 ms window.
    assert_eq!(backend_writes(&tasks, &[], 50_000), Ok(2));
    tasks[0].work.push(part("message", WorkRelease::PerMessage));
    // Two subscriptions, every 10 ms with 0 and 1 ms of jitter: over 20 ms,
    // 3 and 3 messages.
    let mut a = sub_rec("/b", "sub_x", 10_000, 2_000, 20_000);
    a.release = ReleaseKind::Periodic;
    a.jitter_us = Some(0);
    let mut b = sub_rec("/c", "sub_y", 10_000, 2_000, 20_000);
    b.release = ReleaseKind::Periodic;
    b.jitter_us = Some(1_000);
    let records = [timer_rec("/a", 10_000, 500, 1_000, 10_000), a, b.clone()];
    assert_eq!(backend_writes(&tasks, &records, 20_000), Ok(1 + 3 + 3));
    // A message stream with no least spacing leaves the count with none.
    b.period_us = None;
    let err = backend_writes(&tasks, &[b], 20_000).unwrap_err();
    assert!(
        err.contains("`message` work") && err.contains("once per message"),
        "{err}"
    );
    // And a part released by nothing stated.
    tasks[0].work.push(part(
        "discovery",
        WorkRelease::Unstated {
            why: "discovery traffic".into(),
        },
    ));
    let err = backend_writes(&tasks, &records, 20_000).unwrap_err();
    assert!(err.contains("no stated rate"), "{err}");
}

// GitHub #6767 (142's review): the residence is added only where this
// image writes, by the one predicate the routes and the fixed point read.
#[test]
fn only_a_path_this_image_runs_writes_through_its_session() {
    let ir = chain(None);
    for p in [path("/a", "tick"), path("/b", "p"), path("/c", "q")] {
        assert!(crate::fixed_point::writes_in_image(&ir, &p), "{p:?}");
    }
    assert!(!crate::fixed_point::writes_in_image(
        &ir,
        &path("/other", "p")
    ));
}

// A retry holder with no bound leaves the residence with none.
#[test]
fn a_deferred_write_whose_retry_holder_has_no_bound_is_not_bounded() {
    use nros_orchestration_ir::timing_profile::FullBuffer;
    let ir = written(chain(None), FullBuffer::Deferred, 8, None);
    let (_, routes) = composed(&ir);
    assert!(routes[0].bound().is_none(), "{:?}", routes[0]);
    let text = format!("{:?}", routes[0]);
    assert!(text.contains("retry holder `flush`"), "{text}");
}

// 142's ruling: the next hop's jitter widens by the residence, so the
// reader's release (and every load and queue judged on it) carries it.
#[test]
fn a_deferred_write_widens_the_next_hops_jitter_by_its_residence() {
    use nros_orchestration_ir::timing_profile::FullBuffer;
    let jitter = |ir: &Ir| {
        let fp = iterate(ir).expect("both levels built");
        match fp.release_of(&path("/c", "q")) {
            Some(nros_rt_ir::merge::Released::Model { release, .. }) => {
                release.jitter_us.expect("a periodic release").us
            }
            r => panic!("{r:?}"),
        }
    };
    let plain = written(chain(None), FullBuffer::Dropped, 0, Some(flush_task()));
    let deferred = written(chain(None), FullBuffer::Deferred, 8, Some(flush_task()));
    let fp = iterate(&deferred).expect("both levels built");
    let flush = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.backend)
        .find(|v| v.callback == "flush")
        .and_then(|v| match v.outcome {
            Outcome::Meets { r_us } => Some(r_us),
            _ => None,
        })
        .expect("the retry holder's verdict");
    // The publisher's own response can differ between the two images (the
    // retry adds no load to it here), so compare against the residence.
    assert!(
        jitter(&deferred) >= jitter(&plain) + 500 + flush,
        "{} vs {} + 500 + {flush}",
        jitter(&deferred),
        jitter(&plain)
    );
}

// GitHub #6329 (RFC-0150 S7.R8 on a chain): a chain's `miss` requirement.
fn with_miss(mut ir: Ir, max: u32, window: u32) -> Ir {
    for r in &mut ir.tir.routes {
        r.miss = Some(nros_rt_ir::merge::ChainMiss {
            max: Some(max),
            window: Some(window),
            consecutive: None,
        });
    }
    ir
}

/// A bound within `max_latency` means no job misses, so any `miss`
/// requirement holds; a bound above it leaves "at most m in K" not
/// analysed, and the miss finding says the tolerance was not used; with no
/// requirement to miss, it is not shown.
#[test]
fn a_chains_miss_requirement_holds_only_under_a_bound_within_max_latency() {
    use nros_rt_ir::chain::verdict::MissJudged;
    let (fp, plain) = composed(&chain(None));
    let bound = plain[0].bound().expect("bounded").us;
    let _ = fp;

    let (_, met) = composed(&with_miss(chain(Some(bound)), 1, 10));
    assert_eq!(met[0].miss_judged(), Some(MissJudged::Holds));
    let mut none = Vec::new();
    report(&met, &mut none);
    assert!(none.is_empty(), "{none:?}");

    let (_, missed) = composed(&with_miss(chain(Some(bound - 1)), 1, 10));
    assert_eq!(missed[0].miss_judged(), Some(MissJudged::NotAnalysed));
    let mut found = Vec::new();
    report(&missed, &mut found);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diag, Diag::RtChainMisses);
    assert!(
        found[0]
            .message
            .contains("permits at most 1 miss(es) in any 10 jobs, and how many of a chain's jobs"),
        "{}",
        found[0].message
    );

    // A requirement of no miss at all adds nothing to the miss finding.
    let (_, strict) = composed(&with_miss(chain(Some(bound - 1)), 0, 10));
    let mut strict_found = Vec::new();
    report(&strict, &mut strict_found);
    assert!(
        !strict_found[0].message.contains("permits"),
        "{}",
        strict_found[0].message
    );

    let (_, no_req) = composed(&with_miss(chain(None), 1, 10));
    assert_eq!(no_req[0].miss_judged(), Some(MissJudged::NotShown));
    assert_eq!(
        plain[0].miss_judged(),
        None,
        "no `miss` stated, nothing judged"
    );
}
