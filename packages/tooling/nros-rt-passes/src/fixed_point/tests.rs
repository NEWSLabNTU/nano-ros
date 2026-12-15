use super::*;
use nros_orchestration_ir::{
    callback_record::{CallbackKind, ReleaseSource, Rule},
    levels::{Level as Band, LevelMember, LevelMethod, LevelPlan},
    ros_launch_manifest_model::SystemModel,
};
use nros_rt_ir::{
    Dir, Rir, Tir,
    merge::{Clock, MergeInput, SyncPolicy},
};

const D: Evidence = Evidence::Measured;

/// A timer callback `<node>/tick`, which is its own path.
fn timer_rec(node: &str, t: u64, j: u64, c: u64, d: u64) -> CallbackRecord {
    CallbackRecord {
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
    }
}

/// A subscription callback `<node>/<endpoint>`, released at its stated
/// minimum distance `t` until the iteration gives it its arrivals.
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

/// A triggering input of a path: the subscription callback, its topic, its
/// publishing paths and the model the timing level states for it.
fn trig(callback: &str, topic: &str, publishers: &[CallbackRef], source: EventModel) -> MergeInput {
    MergeInput {
        callback: callback.into(),
        topic: topic.into(),
        kind: InputKind::Triggering,
        source,
        publishers: publishers.to_vec(),
        queue_depth: None,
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

/// One core, one level per record's node in record order, most urgent first;
/// `carries` is the (callback, path key) relation.
fn ir(records: Vec<CallbackRecord>, carries: &[(&str, &str)], merges: Vec<CallbackMerge>) -> Ir {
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
    Ir::new(
        false,
        tir,
        Some(Dir::new(vec![plan], vec![], vec![])),
        Some(Rir::default()),
    )
}

fn r_of(fp: &FixedPoint, callback: &str) -> Option<u64> {
    fp.verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback)
        .and_then(bounded_response)
        .map(|p| p.us)
}

/// timer `/a/tick` → `/x` → `/b/sub_x` runs `/b/p` → `/y` → `/c/sub_y` runs
/// `/c/q`: a three-step event chain, each step with one input.
fn chain() -> Ir {
    ir(
        vec![
            timer_rec("/a", 10_000, 500, 1_000, 10_000),
            sub_rec("/b", "sub_x", 10_000, 2_000, 10_000),
            sub_rec("/c", "sub_y", 10_000, 2_000, 10_000),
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
    )
}

#[test]
fn with_no_merge_it_is_one_round_of_the_plain_analysis() {
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 1_000, 10_000),
            sub_rec("/b", "sub_x", 10_000, 2_000, 10_000),
        ],
        &[],
        vec![],
    );
    let fp = iterate(&ir).expect("both levels built");
    assert!(fp.settled);
    assert_eq!(fp.rounds.len(), 1);
    let (dir, rir) = (ir.dir.as_ref().unwrap(), ir.rir.as_ref().unwrap());
    assert_eq!(
        fp.verdicts,
        rta::analyse_levels(
            &dir.levels,
            &ir.tir.callback_records,
            rir.kernel_budget,
            rir.arrival_waits_a_pass,
            &rir.overheads,
            1,
            rir.rmw(),
            None,
        )
    );
}

#[test]
fn every_hop_of_a_single_input_chain_carries_its_publishers_jitter_and_response() {
    let fp = iterate(&chain()).expect("built");
    assert!(fp.settled, "{fp:?}");
    let (r_a, r_b) = (
        r_of(&fp, "/a/tick").unwrap(),
        r_of(&fp, "/b/sub_x").unwrap(),
    );
    let Some(Released::Model { release: b, .. }) = fp.release_of(&path("/b", "p")) else {
        panic!("bounded: {fp:?}");
    };
    assert_eq!(b.period_us.unwrap().us, 10_000);
    assert_eq!(b.jitter_us.unwrap().us, 500 + r_a, "J + R⁺ − 0");
    let Some(Released::Model { release: c, .. }) = fp.release_of(&path("/c", "q")) else {
        panic!("bounded: {fp:?}");
    };
    assert_eq!(
        c.jitter_us.unwrap().us,
        500 + r_a + r_b,
        "the second hop adds R_b"
    );
    let n = fp.rounds.len();
    assert_eq!(fp.rounds[n - 1], fp.rounds[n - 2], "the last round repeats");
}

// GitHub #6718: a guard hop's publisher is taken at its settled release.
#[test]
fn a_publishers_settled_release_carries_every_upstream_response() {
    let ir = chain();
    let fp = iterate(&ir).expect("built");
    let (r_a, r_b) = (
        r_of(&fp, "/a/tick").unwrap(),
        r_of(&fp, "/b/sub_x").unwrap(),
    );
    assert_eq!(
        settled_release(&ir, Some(&fp), "/c/sub_y"),
        SettledRelease::Release {
            period_us: Some(10_000),
            jitter_us: 500 + r_a + r_b,
        },
        "the record states 0; the hop must see J + R_a + R_b"
    );
    // A timer carries no merging path: its record's release stands.
    assert_eq!(
        settled_release(&ir, Some(&fp), "/a/tick"),
        SettledRelease::Stated
    );
    // A missing release leaves the hop unbounded, naming the fact.
    let mut miss = chain();
    miss.tir.callback_records[0].deadline_us = Some(500);
    miss.tir.m1.callbacks[0].deadline_us = Some(500);
    let fp = iterate(&miss).expect("built");
    let SettledRelease::Unbounded(why) = settled_release(&miss, Some(&fp), "/c/sub_y") else {
        panic!("unbounded")
    };
    assert!(why.contains("/y"), "{why}");
}

#[test]
fn every_round_is_at_least_as_loose_as_the_one_before() {
    let fp = iterate(&chain()).expect("built");
    for w in fp.rounds.windows(2) {
        for ((c, a), (_, b)) in w[0].releases.iter().zip(&w[1].releases) {
            assert!(a.leq(b), "{c:?}: {a:?} then {b:?}");
        }
    }
}

#[test]
fn a_two_input_sum_charges_each_input_callback_once_per_message() {
    // `/b/p` is run by both of its subscriptions, each on its own topic.
    let ir = ir(
        vec![
            sub_rec("/b", "sub_x", 10_000, 2_000, 10_000),
            sub_rec("/b", "sub_y", 10_000, 2_000, 10_000),
        ],
        &[("/b/sub_x", "/b/p"), ("/b/sub_y", "/b/p")],
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![
                trig("/b/sub_x", "/x", &[], periodic("/x", 10_000, 0)),
                trig("/b/sub_y", "/y", &[], periodic("/y", 10_000, 0)),
            ],
        )],
    );
    let fp = iterate(&ir).expect("built");
    // Both may arrive at once, so one waits for the other.
    let worst = r_of(&fp, "/b/sub_x")
        .unwrap()
        .max(r_of(&fp, "/b/sub_y").unwrap());
    assert!(worst >= 4_000, "{fp:?}");
}

#[test]
fn a_topic_with_two_publishers_is_two_streams_and_one_verdict() {
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 500, 10_000),
            timer_rec("/z", 10_000, 0, 500, 10_000),
            sub_rec("/b", "sub_x", 10_000, 2_000, 10_000),
        ],
        &[
            ("/a/tick", "/a/tick"),
            ("/z/tick", "/z/tick"),
            ("/b/sub_x", "/b/p"),
        ],
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![trig(
                "/b/sub_x",
                "/x",
                &[path("/a", "tick"), path("/z", "tick")],
                periodic("/x", 10_000, 0),
            )],
        )],
    );
    let fp = iterate(&ir).expect("built");
    assert!(fp.settled);
    let named = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .filter(|v| v.callback == "/b/sub_x")
        .count();
    assert_eq!(named, 1, "one verdict per callback");
    assert!(r_of(&fp, "/b/sub_x").unwrap() >= 4_000, "{fp:?}");
}

#[test]
fn a_publisher_that_misses_leaves_its_reader_unbounded_and_reported() {
    // /a cannot meet 500 µs with 1 ms of work.
    let mut ir = chain();
    ir.tir.callback_records[0].deadline_us = Some(500);
    ir.tir.m1.callbacks[0].deadline_us = Some(500);
    let fp = iterate(&ir).expect("built");
    assert!(fp.settled);
    let Some(Released::Missing { facts }) = fp.release_of(&path("/b", "p")) else {
        panic!("unbounded: {fp:?}");
    };
    assert_eq!(facts[0].endpoint.as_deref(), Some("/x"));
    assert_eq!(r_of(&fp, "/b/sub_x"), None, "its callback has no bound");
    assert!(
        matches!(
            fp.release_of(&path("/c", "q")),
            Some(Released::Missing { .. })
        ),
        "nor does anything downstream"
    );
    let (_, findings) = crate::run(crate::registry(), &ir).expect("an order");
    assert!(
        findings
            .iter()
            .any(|f| f.subject == "/b/p" && f.message.starts_with("[merge-release]")),
        "{findings:?}"
    );
}

/// The reason of `callback`'s verdict when it has no bound.
fn unbounded_reason(fp: &FixedPoint, callback: &str) -> String {
    let v = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback)
        .unwrap();
    v.outcome
        .no_bound()
        .unwrap_or_else(|| panic!("`{callback}` is bounded: {:?}", v.outcome))
}

// GitHub #6705: a derived unbounded release names the callback it comes
// from, at every hop downstream of it.
#[test]
fn an_unbounded_release_names_its_root_cause_at_every_hop() {
    let mut ir = chain();
    ir.tir.callback_records[0].deadline_us = Some(500);
    ir.tir.m1.callbacks[0].deadline_us = Some(500);
    let fp = iterate(&ir).expect("built");
    for p in [path("/b", "p"), path("/c", "q")] {
        let Some(Released::Missing { facts }) = fp.release_of(&p) else {
            panic!("unbounded: {fp:?}");
        };
        let cause = facts[0].cause.as_ref().expect("a root cause");
        assert_eq!(cause.callback, "/a/tick", "{p:?}");
        assert!(
            cause.reason.starts_with("it misses its deadline"),
            "{cause:?}"
        );
        assert!(cause.gaps.is_empty(), "a miss is refused by no gap");
    }
    for sub in ["/b/sub_x", "/c/sub_y"] {
        let reason = unbounded_reason(&fp, sub);
        assert!(
            reason.contains("`/a/tick` has no bound: it misses its deadline"),
            "{sub}: {reason}"
        );
    }
}

// A publisher refused by a gap names that gap's dimension, and only it.
#[test]
fn a_root_cause_names_the_gap_that_refused_it() {
    use nros_orchestration_ir::rta::{CallbackClass, Holder, HolderUse, RmwLockFact};
    let mut ir = chain();
    ir.rir.as_mut().unwrap().rmw_locks = Some(vec![RmwLockFact {
        name: "tx".into(),
        protocol: Some(rta::LockProtocol::Inheritance),
        io: true,
        evidence: D,
        users: vec![HolderUse {
            holder: Holder::Callbacks {
                class: CallbackClass::Callbacks,
            },
            cs_us: 0,
        }],
    }]);
    let fp = iterate(&ir).expect("built");
    let Some(Released::Missing { facts }) = fp.release_of(&path("/b", "p")) else {
        panic!("unbounded: {fp:?}");
    };
    let cause = facts[0].cause.as_ref().expect("a root cause");
    assert_eq!(cause.callback, "/a/tick");
    assert_eq!(cause.gaps, vec!["rmw-lock-io".to_string()]);
    // `/c/sub_y` holds the lock too, so it is refused on its own: a
    // refusal wins over the arrivals it is missing (#6711).
    let reason = unbounded_reason(&fp, "/c/sub_y");
    assert!(
        reason.contains("`/c/sub_y` holding RMW lock `tx` across a socket write"),
        "{reason}"
    );
}

#[test]
fn a_timer_path_that_samples_keeps_its_timer_and_checks_its_queue() {
    // `/b/tick` reads `/s` every 10 ms from a queue of 4 while `/s` arrives
    // every 1 ms.
    let mut m = merge(
        path("/b", "tick"),
        MergeRule::Sum,
        vec![MergeInput {
            kind: InputKind::Sampled {
                buffer: Buffer::Queue { depth: 4 },
            },
            ..trig("/b/sub_s", "/s", &[], periodic("/s", 1_000, 0))
        }],
    );
    m.timer = Some(periodic("/b/tick", 10_000, 0));
    let ir = ir(
        vec![timer_rec("/b", 10_000, 0, 1_000, 10_000)],
        &[("/b/tick", "/b/tick")],
        vec![m],
    );
    let fp = iterate(&ir).expect("built");
    let Some(Released::Model { release, .. }) = fp.release_of(&path("/b", "tick")) else {
        panic!("bounded: {fp:?}");
    };
    assert_eq!(release, &periodic("/b/tick", 10_000, 0), "its own timer");
    let v = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == "/b/tick")
        .unwrap();
    assert!(
        v.findings
            .iter()
            .any(|f| f.dim == "queue-depth" && f.reason.contains("depth 4")),
        "{v:?}"
    );
}

#[test]
fn a_sampled_input_from_a_slow_publisher_counts_its_moved_arrivals() {
    // `/a/tick` publishes `/s` every 10 ms but takes 6 ms or more, so `/s`
    // arrives with that much jitter. `/b/tick` reads it every 10 ms from a
    // queue of 2. As stated (no jitter) two samples land between reads; on the
    // arrivals the publisher's response time moves, three do.
    let mut m = merge(
        path("/b", "tick"),
        MergeRule::Sum,
        vec![MergeInput {
            kind: InputKind::Sampled {
                buffer: Buffer::Queue { depth: 2 },
            },
            ..trig(
                "/b/sub_s",
                "/s",
                &[path("/a", "tick")],
                periodic("/s", 10_000, 0),
            )
        }],
    );
    m.timer = Some(periodic("/b/tick", 10_000, 0));
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 6_000, 10_000),
            timer_rec("/b", 10_000, 0, 1_000, 20_000),
            sub_rec("/b", "sub_s", 10_000, 500, 20_000),
        ],
        &[
            ("/a/tick", "/a/tick"),
            ("/b/tick", "/b/tick"),
            ("/b/sub_s", "/b/sub_s"),
        ],
        vec![m],
    );
    let fp = iterate(&ir).expect("built");
    assert!(fp.settled, "{fp:?}");
    let r_a = r_of(&fp, "/a/tick").expect("bounded");
    assert!(r_a >= 6_000);
    let v = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == "/b/tick")
        .unwrap();
    assert!(
        v.findings
            .iter()
            .any(|f| f.dim == "queue-depth" && f.reason.starts_with("up to 3 sample(s)")),
        "{v:?}"
    );
}

fn approx(emit_us: Option<Premised>) -> MergeRule {
    MergeRule::SyncMin {
        policy: SyncPolicy::Approximate {
            window_us: 8_000,
            emit_us,
        },
        clock: Clock::Same,
    }
}

/// Two timers into an approximate sync wide enough to match.
fn synced(rule: MergeRule) -> Ir {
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
            rule,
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
    )
}

#[test]
fn an_approximate_sync_is_unbounded_until_its_emission_delay_is_stated() {
    let fp = iterate(&synced(approx(None))).expect("built");
    assert!(fp.settled);
    let Some(Released::Missing { facts }) = fp.release_of(&path("/c", "p")) else {
        panic!("unbounded: {fp:?}");
    };
    assert_eq!(facts.len(), 1, "only the emission delay: {facts:?}");
    assert!(facts[0].field.contains("emission delay"), "{facts:?}");
    // Its subscriptions are still released once per message, and bounded.
    assert!(r_of(&fp, "/c/sub_x").is_some());
}

#[test]
fn a_stated_emission_delay_bounds_the_sync_on_arrivals() {
    let fp = iterate(&synced(approx(Some(Premised::new(300, D))))).expect("built");
    assert!(fp.settled);
    let Some(Released::Model { release, load }) = fp.release_of(&path("/c", "p")) else {
        panic!("bounded: {fp:?}");
    };
    let spread = r_of(&fp, "/a/tick")
        .unwrap()
        .max(r_of(&fp, "/z/tick").unwrap());
    // Jₛ + W on stamps (0 + 8 ms), then the arrival spread and the delay.
    assert_eq!(release.jitter_us.unwrap().us, 8_000 + spread + 300);
    assert_eq!(release.period_us.unwrap().us, 10_000);
    assert_eq!(load.len(), 2, "charged per arrival of each input");
}

#[test]
fn an_approximate_sync_over_an_outside_input_names_its_latency() {
    let mut ir = synced(approx(Some(Premised::new(0, D))));
    for i in &mut ir.tir.merges[0].inputs {
        i.publishers.clear();
    }
    let fp = iterate(&ir).expect("built");
    let Some(Released::Missing { facts }) = fp.release_of(&path("/c", "p")) else {
        panic!("unbounded: {fp:?}");
    };
    let latencies: Vec<_> = facts
        .iter()
        .filter(|a| a.field.contains("latency"))
        .filter_map(|a| a.endpoint.as_deref())
        .collect();
    assert_eq!(latencies, ["/x", "/y"], "{facts:?}");
}

#[test]
fn the_rta_pass_hands_on_the_last_rounds_verdicts() {
    let ir = chain();
    let (results, _) = crate::run(crate::registry(), &ir).expect("an order");
    let fp = results
        .get::<Option<FixedPoint>>("fixed-point")
        .and_then(Option::as_ref)
        .expect("ran");
    assert_eq!(results.get::<Vec<CoreVerdicts>>("rta"), Some(&fp.verdicts));
}

// RFC-0154 D1, GitHub #6711: a path whose arrivals have no bound because its
// publisher was refused is refused too, with the publisher's construct and
// rule, transitively; it never asks for the publisher's response as a fact to
// state.
#[test]
fn a_path_behind_a_refused_publisher_is_refused_too() {
    let base = chain();
    // The timer is the least urgent level, so it interferes with nobody, and
    // its period is invalid, so its own verdict is refused.
    let mut records = base.tir.callback_records.clone();
    records.rotate_left(1);
    records[2].period_us = Some(0);
    let carries: Vec<(String, String)> = base.tir.m1.carries.clone().into_iter().collect();
    let carries: Vec<(&str, &str)> = carries
        .iter()
        .map(|(c, p)| (c.as_str(), p.as_str()))
        .collect();
    let fp = iterate(&ir(records, &carries, base.tir.merges.clone())).expect("built");
    let outcome = |callback: &str| {
        fp.verdicts
            .iter()
            .flat_map(|c| &c.verdicts)
            .find(|v| v.callback == callback)
            .map(|v| v.outcome.clone())
            .unwrap_or_else(|| panic!("{callback}: no verdict"))
    };
    let refused = outcome("/a/tick");
    assert!(
        matches!(&refused, Outcome::Refused { construct, .. } if construct.contains("period")),
        "{refused:?}"
    );
    for downstream in ["/b/sub_x", "/c/sub_y"] {
        assert_eq!(outcome(downstream), refused, "{downstream}");
    }
}

// 241's review of #6723: a refusal reaches the tail of a deep chain, not one
// hop per round, so the outer iteration settling first cannot leave the tail
// unbounded. Four hops behind a refused timer.
#[test]
fn a_refusal_reaches_the_last_hop_of_a_deep_chain() {
    let hops = ["/b", "/c", "/d", "/e"];
    // The timer is the least urgent level, so it interferes with nobody, and
    // its period is invalid, so its own verdict is refused.
    let mut records: Vec<CallbackRecord> = hops
        .iter()
        .map(|n| sub_rec(n, "sub", 10_000, 1_000, 10_000))
        .collect();
    let mut timer = timer_rec("/a", 10_000, 500, 1_000, 10_000);
    timer.period_us = Some(0);
    records.push(timer);
    let carries: Vec<(String, String)> = hops
        .iter()
        .map(|n| (format!("{n}/sub"), format!("{n}/p")))
        .chain([("/a/tick".to_string(), "/a/tick".to_string())])
        .collect();
    let carries: Vec<(&str, &str)> = carries
        .iter()
        .map(|(c, p)| (c.as_str(), p.as_str()))
        .collect();
    let mut upstream = path("/a", "tick");
    let mut merges = Vec::new();
    for n in hops {
        let topic = format!("{n}/in");
        merges.push(merge(
            path(n, "p"),
            MergeRule::Sum,
            vec![trig(
                &format!("{n}/sub"),
                &topic,
                &[upstream],
                periodic(&topic, 10_000, 500),
            )],
        ));
        upstream = path(n, "p");
    }
    // Tail first, so no single pass in merge order carries it all the way.
    merges.reverse();
    let fp = iterate(&ir(records, &carries, merges)).expect("built");
    let outcome = |callback: &str| {
        fp.verdicts
            .iter()
            .flat_map(|c| &c.verdicts)
            .find(|v| v.callback == callback)
            .map(|v| v.outcome.clone())
            .unwrap_or_else(|| panic!("{callback}: no verdict"))
    };
    let refused = outcome("/a/tick");
    assert!(matches!(refused, Outcome::Refused { .. }), "{refused:?}");
    for n in hops {
        assert_eq!(outcome(&format!("{n}/sub")), refused, "{n}");
    }
}

// ---- a sampled subscription's arrivals from its in-image publishers ----

/// The model of an image where node `/a` publishes `/x` from each timer path
/// `(name, hz, jitter_ms)` of `publishers`, and `/r` samples `/x`
/// (`sampled: true`) and reads it from a 10 Hz timer path `/r/read`. `rate` is
/// the topic's stated rate.
fn sampled_model(publishers: &[(&str, f64, f64)], rate: Option<f64>) -> SystemModel {
    let mut yaml = String::from(
        "meta:\n  version: 1\nstructure:\n  topics:\n    /x:\n      type: std_msgs/msg/Empty\n",
    );
    if !publishers.is_empty() {
        let pubs: Vec<String> = publishers
            .iter()
            .map(|(p, ..)| format!("/a/{p}_out"))
            .collect();
        yaml.push_str(&format!("      pub: [{}]\n", pubs.join(", ")));
    }
    yaml.push_str("      sub: [/r/x]\ncontracts:\n  node_paths:\n");
    let timer = |hz: f64| {
        format!("      trigger:\n        kind: timer\n        value:\n          rate_hz: {hz}\n")
    };
    for (p, hz, j) in publishers {
        yaml.push_str(&format!(
            "    /a/{p}:\n      output: [/a/{p}_out]\n      timer_jitter_ms: {j}\n{}",
            timer(*hz)
        ));
    }
    yaml.push_str(&format!("    /r/read:\n      output: []\n{}", timer(10.0)));
    yaml.push_str("  sub_endpoints:\n    /r/x:\n      state: true\n");
    if let Some(hz) = rate {
        yaml.push_str(&format!("  topics:\n    /x:\n      rate_hz: {hz}\n"));
    }
    SystemModel::from_yaml_str(&yaml).expect("fixture parses")
}

/// [`sampled_model`] through S1 and the merge lowering, each publisher path
/// costing 1 ms, `/r/read` 2 ms and `/r/x` 0.5 ms: `/a` most urgent, then `/r`.
fn sampled_image(publishers: &[(&str, f64, f64)], rate: Option<f64>) -> Ir {
    sampled_image_with(publishers, rate, Vec::new())
}

/// [`sampled_image`] with the timer callbacks `below`, each its own path,
/// on levels less urgent than `/r`'s, in order.
fn sampled_image_with(
    publishers: &[(&str, f64, f64)],
    rate: Option<f64>,
    below: Vec<CallbackRecord>,
) -> Ir {
    use nros_orchestration_ir::{
        callback_record::s1,
        wcet::{BoundaryWcet, WcetProfile},
    };
    let model = sampled_model(publishers, rate);
    let bound = |us: u64| BoundaryWcet {
        suspension: None,
        min_observed_cycles: us,
        max_observed_cycles: us,
        iterations: 1,
        bound_cycles: Some(us),
        bound_method: None,
    };
    let mut boundaries: BTreeMap<String, BoundaryWcet> = publishers
        .iter()
        .map(|(p, ..)| (format!("/a/{p}"), bound(1_000)))
        .collect();
    boundaries.insert("/r/read".into(), bound(2_000));
    let wcet = WcetProfile {
        cpu: "cortex-m7".into(),
        clock_hz: Some(1_000_000),
        profile: "release".into(),
        measured_at_commit: "a1b2c3d4e5f6".into(),
        counter_valid: true,
        source: "nros.wcet.measurements/1".into(),
        margin_percent: Some(0.0),
        coverage: None,
        boundaries,
    };
    let m1 = s1(&model, Some(&wcet));
    let (merges, _) = crate::merges::lower(&model, &m1, crate::merges::ROUTES);
    // A sampled subscription carries no path, so S1 states no C for it.
    let records: Vec<CallbackRecord> = m1
        .callbacks
        .iter()
        .cloned()
        .map(|mut r| {
            if r.callback == "/r/x" {
                r.exec_us = Some(500);
                r.exec_evidence = Some(Evidence::Declared);
            }
            r
        })
        .chain(below.iter().cloned())
        .collect();
    let carries: Vec<(&str, &str)> = m1
        .carries
        .iter()
        .map(|(c, p)| (c.as_str(), p.as_str()))
        .chain(
            below
                .iter()
                .map(|r| (r.callback.as_str(), r.callback.as_str())),
        )
        .collect();
    ir(records, &carries, merges)
}

/// The arrivals the last round settled on, as the next round computes them.
fn settled_arrivals(ir: &Ir, fp: &FixedPoint) -> Arrivals {
    let f = Facts::new(ir);
    let prev = fp
        .rounds
        .last()
        .expect("round 0")
        .releases
        .iter()
        .map(|(c, r)| (key(c), r.clone()))
        .collect();
    round(&f, &prev, Some(&fp.verdicts), &Arrivals::new()).1
}

/// `/r/x`'s arrival streams, each as (period, jitter).
fn sampled_streams(ir: &Ir, fp: &FixedPoint) -> Vec<(u64, u64)> {
    match settled_arrivals(ir, fp).get("/r/x") {
        Some(Ok(s)) => periods(s).expect("every stream is bounded"),
        other => panic!("`/r/x` has no bounded arrivals: {other:?}"),
    }
}

fn outcome_of(fp: &FixedPoint, callback: &str) -> Outcome {
    fp.verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback)
        .map(|v| v.outcome.clone())
        .unwrap_or_else(|| panic!("{callback}: no verdict"))
}

#[test]
fn a_sampled_subscription_arrives_at_its_publishers_period_with_its_jitter_and_response() {
    let ir = sampled_image(&[("fast", 100.0, 0.5)], None);
    let fp = iterate(&ir).expect("built");
    assert!(fp.settled, "{fp:?}");
    let r_fast = r_of(&fp, "/a/fast").expect("the publisher is bounded");
    assert!(r_fast >= 1_000);
    assert_eq!(sampled_streams(&ir, &fp), vec![(10_000, 500 + r_fast)]);
    // It is analysed on them: bounded, and so is what it interferes with.
    assert!(r_of(&fp, "/r/x").is_some(), "{:?}", outcome_of(&fp, "/r/x"));
    assert!(
        r_of(&fp, "/r/read").is_some(),
        "{:?}",
        outcome_of(&fp, "/r/read")
    );
}

#[test]
fn two_in_image_publishers_are_two_summed_streams() {
    let ir = sampled_image(&[("fast", 100.0, 0.5), ("slow", 40.0, 0.0)], None);
    let fp = iterate(&ir).expect("built");
    let (r_fast, r_slow) = (
        r_of(&fp, "/a/fast").expect("bounded"),
        r_of(&fp, "/a/slow").expect("bounded"),
    );
    assert_eq!(
        sampled_streams(&ir, &fp),
        vec![(10_000, 500 + r_fast), (25_000, r_slow)]
    );
    assert!(r_of(&fp, "/r/x").is_some(), "{:?}", outcome_of(&fp, "/r/x"));
}

#[test]
fn a_stated_rate_at_least_as_frequent_as_the_publishers_leaves_their_arrivals() {
    for rate in [100.0, 200.0] {
        let ir = sampled_image(&[("fast", 100.0, 0.5)], Some(rate));
        let fp = iterate(&ir).expect("built");
        let r_fast = r_of(&fp, "/a/fast").expect("bounded");
        assert_eq!(
            sampled_streams(&ir, &fp),
            vec![(10_000, 500 + r_fast)],
            "{rate} Hz"
        );
        assert!(
            r_of(&fp, "/r/x").is_some(),
            "{rate} Hz: {:?}",
            outcome_of(&fp, "/r/x")
        );
    }
}

#[test]
fn a_stated_rate_slower_than_the_in_image_publishers_is_refused_naming_both() {
    let ir = sampled_image(&[("fast", 100.0, 0.5)], Some(50.0));
    let fp = iterate(&ir).expect("built");
    let Outcome::Refused { construct, .. } = outcome_of(&fp, "/r/x") else {
        panic!("refused: {:?}", outcome_of(&fp, "/r/x"));
    };
    assert!(
        construct.contains("`topics./x.rate`, one message every 20000 µs"),
        "{construct}"
    );
    assert!(
        construct.contains("`/a/fast` every 10000 µs"),
        "{construct}"
    );
    // The publishers it leaves out are summed: two at 30 Hz are 60 a second,
    // so a stated 50 Hz is below them though each alone is not.
    let ir = sampled_image(&[("one", 30.0, 0.0), ("two", 30.0, 0.0)], Some(50.0));
    let fp = iterate(&ir).expect("built");
    let Outcome::Refused { construct, .. } = outcome_of(&fp, "/r/x") else {
        panic!("refused: {:?}", outcome_of(&fp, "/r/x"));
    };
    assert!(
        construct.contains("`/a/one` every 33333 µs, `/a/two` every 33333 µs"),
        "{construct}"
    );
}

#[test]
fn a_sampled_subscription_published_from_outside_with_no_rate_is_a_gap() {
    let ir = sampled_image(&[], None);
    let fp = iterate(&ir).expect("built");
    let Outcome::Unbounded { missing } = outcome_of(&fp, "/r/x") else {
        panic!("unbounded: {:?}", outcome_of(&fp, "/r/x"));
    };
    assert!(
        missing
            .iter()
            .any(|g| g.dim == "release" && g.reason.contains("`max_rate` on `/r/x`")),
        "{missing:?}"
    );
}

#[test]
fn a_sampled_subscription_published_from_outside_arrives_at_the_stated_rate() {
    let ir = sampled_image(&[], Some(50.0));
    let fp = iterate(&ir).expect("built");
    assert_eq!(sampled_streams(&ir, &fp), vec![(20_000, 0)]);
    assert!(r_of(&fp, "/r/x").is_some(), "{:?}", outcome_of(&fp, "/r/x"));
}

#[test]
fn an_inherited_release_no_path_carries_arrivals_to_is_not_bounded() {
    // As if no path of `/r` read `/x`: no merge carries the publisher's
    // J + R to `/r/x`, so its inherited spacing alone bounds nothing.
    let mut ir = sampled_image(&[("fast", 100.0, 0.5)], None);
    ir.tir.merges.clear();
    let fp = iterate(&ir).expect("built");
    let Outcome::Unbounded { missing } = outcome_of(&fp, "/r/x") else {
        panic!("unbounded: {:?}", outcome_of(&fp, "/r/x"));
    };
    assert!(
        missing
            .iter()
            .any(|g| g.dim == "release" && g.reason.contains("no path of its node reads it")),
        "{missing:?}"
    );
}

#[test]
fn a_triggering_reader_of_a_topic_stated_slower_than_its_publisher_is_refused() {
    // `/c/sub_y` triggers `/c/q`; `/y` is stated at 50 Hz, and `/b/p`
    // publishes it every 10 ms.
    let mut ir = chain();
    ir.tir.merges[1].inputs[0].topic_period_us = Some(20_000);
    let fp = iterate(&ir).expect("built");
    let Outcome::Refused { construct, .. } = outcome_of(&fp, "/c/sub_y") else {
        panic!("refused: {:?}", outcome_of(&fp, "/c/sub_y"));
    };
    assert!(
        construct.contains("`topics./y.rate`, one message every 20000 µs")
            && construct.contains("`/b/p` every 10000 µs"),
        "{construct}"
    );
}

/// timers `/a/tick` and `/d/tick` publish `/x` and `/w`, which `/b/sub_x`
/// and `/b/sub_w` read to trigger `/b/p` under `rule`; `/b/p` publishes
/// `/y`, stated at 50 Hz, which `/c/sub_y` reads to trigger `/c/q`.
fn stated_behind_a_merge(rule: MergeRule) -> Ir {
    ir(
        vec![
            timer_rec("/a", 10_000, 0, 500, 10_000),
            timer_rec("/d", 10_000, 0, 500, 10_000),
            sub_rec("/b", "sub_x", 10_000, 500, 10_000),
            sub_rec("/b", "sub_w", 10_000, 500, 10_000),
            sub_rec("/c", "sub_y", 20_000, 500, 20_000),
        ],
        &[
            ("/a/tick", "/a/tick"),
            ("/d/tick", "/d/tick"),
            ("/b/sub_x", "/b/p"),
            ("/b/sub_w", "/b/p"),
            ("/c/sub_y", "/c/q"),
        ],
        vec![
            merge(
                path("/b", "p"),
                rule,
                vec![
                    trig(
                        "/b/sub_x",
                        "/x",
                        &[path("/a", "tick")],
                        periodic("/x", 10_000, 0),
                    ),
                    trig(
                        "/b/sub_w",
                        "/w",
                        &[path("/d", "tick")],
                        periodic("/w", 10_000, 0),
                    ),
                ],
            ),
            merge(
                path("/c", "q"),
                MergeRule::Sum,
                vec![MergeInput {
                    topic_period_us: Some(20_000),
                    ..trig(
                        "/c/sub_y",
                        "/y",
                        &[path("/b", "p")],
                        periodic("/y", 20_000, 0),
                    )
                }],
            ),
        ],
    )
}

fn topic_rate_gaps(fp: &FixedPoint, callback: &str) -> Vec<String> {
    fp.verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .filter(|v| v.callback == callback)
        .flat_map(|v| &v.gaps)
        .filter(|g| g.dim == "topic-rate")
        .map(|g| g.reason.clone())
        .collect()
}

#[test]
fn a_publisher_whose_events_may_coincide_stays_unbounded_under_a_stated_rate() {
    // Two inputs summed release `/b/p` at distance 0, so its messages may
    // coincide: the stated 50 Hz does not stand in for that model, and the
    // comparison with it cannot run.
    let ir = stated_behind_a_merge(MergeRule::Sum);
    let fp = iterate(&ir).expect("built");
    // The publisher is bounded: what leaves the reader unbounded is the
    // distance 0, not a response time.
    for c in ["/b/sub_x", "/b/sub_w"] {
        assert!(r_of(&fp, c).is_some(), "{c}: {:?}", outcome_of(&fp, c));
    }
    let Outcome::Unbounded { missing } = outcome_of(&fp, "/c/sub_y") else {
        panic!("unbounded: {:?}", outcome_of(&fp, "/c/sub_y"));
    };
    assert!(
        missing
            .iter()
            .any(|g| g.reason.contains("may arrive twice at once")),
        "{missing:?}"
    );
    assert_eq!(
        topic_rate_gaps(&fp, "/c/sub_y"),
        vec!["the stated rate of `/y` is unchecked: `/b/p` has no decidable rate".to_string()]
    );
}

#[test]
fn a_publisher_with_no_bounded_release_leaves_the_stated_rate_a_named_gap() {
    // `exact` gives `/b/p` no release: the stated rate is neither refused
    // nor taken as checked.
    let ir = stated_behind_a_merge(MergeRule::SyncMin {
        policy: SyncPolicy::Exact,
        clock: Clock::Same,
    });
    let fp = iterate(&ir).expect("built");
    assert!(
        !matches!(outcome_of(&fp, "/c/sub_y"), Outcome::Refused { .. }),
        "{:?}",
        outcome_of(&fp, "/c/sub_y")
    );
    assert_eq!(
        topic_rate_gaps(&fp, "/c/sub_y"),
        vec!["the stated rate of `/y` is unchecked: `/b/p` has no decidable rate".to_string()]
    );
}

/// The stated-rate check is exact over the integer µs: a stated period equal
/// to what the publishers sum to passes, and one µs short of it refuses,
/// with no epsilon deciding either.
#[test]
fn a_stated_rate_exactly_equal_to_its_publishers_passes_and_one_microsecond_less_refuses() {
    // One publisher at the stated period: equal.
    assert_eq!(stated_rate_covers(10_000, [10_000].into_iter()), Some(true));
    assert_eq!(stated_rate_covers(10_000, [9_999].into_iter()), Some(false));
    // Three publishers each a third as frequent: 1/3 + 1/3 + 1/3 = 1 exactly,
    // which a float sum need not give.
    assert_eq!(
        stated_rate_covers(10_000, [30_000, 30_000, 30_000].into_iter()),
        Some(true)
    );
    assert_eq!(
        stated_rate_covers(10_000, [30_000, 30_000, 29_999].into_iter()),
        Some(false)
    );
    // Periods whose common multiple does not fit: unchecked, never guessed.
    let primes = [
        1_000_003u64,
        1_000_033,
        1_000_037,
        1_000_039,
        1_000_081,
        1_000_099,
        1_000_117,
    ];
    assert_eq!(stated_rate_covers(10, primes.into_iter()), None);
    assert_eq!(stated_rate_covers(10, [0].into_iter()), None);
}

// ---- a release derived later (GitHub #6812) ----

/// S1 states no release for a sampled subscription whose in-image publishers
/// are bounded; the fixed point analyses one sporadic record per publisher
/// stream, so a callback below it is charged both streams. The record S1 had
/// before, one sporadic release at the least spacing, charges one, and gives
/// that callback a smaller response time than the image can have.
#[test]
fn a_sampled_subscriptions_interference_counts_every_publishers_stream() {
    let ir = sampled_image_with(
        &[("fast", 100.0, 0.5), ("slow", 40.0, 0.0)],
        None,
        vec![timer_rec("/z", 100_000, 0, 1_000, 100_000)],
    );
    let base = ir
        .tir
        .callback_records
        .iter()
        .find(|r| r.callback == "/r/x")
        .expect("its record");
    assert!(base.release_derived_later(), "{base:?}");
    let fp = iterate(&ir).expect("built");
    let streams: Vec<(ReleaseKind, Option<u64>)> = fp
        .records
        .iter()
        .filter(|r| r.callback.starts_with("/r/x"))
        .map(|r| (r.release, r.period_us))
        .collect();
    assert_eq!(
        streams,
        [
            (ReleaseKind::Sporadic, Some(10_000)),
            (ReleaseKind::Sporadic, Some(25_000))
        ]
    );
    let r_z = r_of(&fp, "/z/tick").expect("bounded");

    // The least-spacing record alone: the fast publisher's stream only.
    let mut least = settled_arrivals(&ir, &fp);
    if let Some(Ok(s)) = least.get_mut("/r/x") {
        s.truncate(1);
    }
    let (dir, rir) = (ir.dir.as_ref().unwrap(), ir.rir.as_ref().unwrap());
    let one = one_per_callback(rta::analyse_levels(
        &dir.levels,
        &records_for(&ir.tir.callback_records, &least),
        rir.kernel_budget,
        rir.arrival_waits_a_pass,
        &rir.overheads,
        rir.cores.n_cores.unwrap_or(1),
        rir.rmw(),
        rir.executors.as_ref(),
    ));
    let r_one = one
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == "/z/tick")
        .and_then(bounded_response)
        .expect("bounded")
        .us;
    assert!(
        r_z >= r_one + 500,
        "both streams charge `/r/x`'s 500 µs at least once more: {r_z} vs {r_one}"
    );
}

/// What the compiler's passes find on `ir` as a safety image.
fn safety_findings(mut ir: Ir) -> (Vec<crate::Finding>, crate::Results) {
    ir.safety = true;
    let (results, findings) = crate::run(crate::registry(), &ir).expect("the passes have an order");
    (findings, results)
}

/// A sampled subscription the fixed point bounds leaves no trace of the
/// internal "derived later" reason, and no unbounded release, in anything the
/// passes report on a safety image.
#[test]
fn a_bounded_sampled_subscription_reports_no_derived_release() {
    use nros_orchestration_ir::callback_record::DERIVED_LATER;
    let (findings, results) = safety_findings(sampled_image(&[("fast", 100.0, 0.5)], None));
    assert!(
        findings.iter().all(
            |f| f.diag != crate::Diag::RtUnboundedRelease && !f.message.contains(DERIVED_LATER)
        ),
        "{findings:#?}"
    );
    let cores = results.get::<Vec<CoreVerdicts>>("rta").expect("rta ran");
    let x = cores
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == "/r/x")
        .expect("a verdict");
    assert!(bounded_response(x).is_some(), "{:?}", x.outcome);
    assert!(
        cores
            .iter()
            .flat_map(|c| &c.verdicts)
            .flat_map(|v| &v.gaps)
            .all(|g| !g.reason.contains(DERIVED_LATER))
    );
}

/// A sampled subscription the fixed point cannot bound is an unbounded
/// release, the code a safety image denies, on an image where nothing it
/// delays states a requirement: the S1 stop that left it to the fixed point
/// does not let it pass.
#[test]
fn a_sampled_subscription_the_fixed_point_cannot_bound_is_an_unbounded_release() {
    use nros_orchestration_ir::callback_record::DERIVED_LATER;
    let mut ir = sampled_image(&[("fast", 100.0, 0.5)], None);
    ir.tir.merges.clear();
    assert!(
        ir.tir
            .callback_records
            .iter()
            .all(|r| !r.deadline_stated && r.miss.is_none()),
        "no requirement"
    );
    let (findings, _) = safety_findings(ir);
    let found: Vec<_> = findings
        .iter()
        .filter(|f| f.diag == crate::Diag::RtUnboundedRelease)
        .collect();
    assert_eq!(found.len(), 1, "{findings:#?}");
    assert_eq!(found[0].subject, "/r/x");
    assert!(
        found[0].message.contains("no path of its node reads it")
            && !found[0].message.contains(DERIVED_LATER),
        "{}",
        found[0].message
    );
}
