use super::*;
use nros_orchestration_ir::{
    callback_record::{CallbackKind, ReleaseSource, Rule},
    levels::{Level as Band, LevelMember, LevelMethod, LevelPlan},
    ros_launch_manifest_model::SystemModel,
};
use nros_rt_ir::{
    Dir, Rir, Tir,
    merge::{Clock, MergeInput, Refused, SyncPolicy},
};

const D: Evidence = Evidence::Measured;

/// A timer callback `<node>/tick`, which is its own path.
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
            rir.executors.as_ref(),
            &ir.tir.tail,
            &ir.tir.reaction_hook,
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

/// GitHub #6764: `/b/sub_x` with a stated KEEP_LAST depth of 4, fed by the
/// timers of `pubs`, and the `queue-depth` gaps on its one verdict.
fn queue_depth_gaps(pubs: &[&str]) -> Vec<String> {
    queue_depth(pubs, 4).0
}

/// `/b/sub_x` with a stated KEEP_LAST depth of `depth`, fed by the timers
/// of `pubs`: the `queue-depth` gaps and findings on its one verdict.
fn queue_depth(pubs: &[&str], depth: u32) -> (Vec<String>, Vec<String>) {
    let mut records: Vec<CallbackRecord> = pubs
        .iter()
        .map(|n| timer_rec(n, 10_000, 0, 500, 10_000))
        .collect();
    let mut sub = sub_rec("/b", "sub_x", 10_000, 2_000, 10_000);
    sub.queue_depth = Some(depth);
    records.push(sub);
    let carries: Vec<(String, String)> = pubs
        .iter()
        .map(|n| (format!("{n}/tick"), format!("{n}/tick")))
        .chain([("/b/sub_x".to_string(), "/b/p".to_string())])
        .collect();
    let carries: Vec<(&str, &str)> = carries
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let publishers: Vec<CallbackRef> = pubs.iter().map(|n| path(n, "tick")).collect();
    let ir = ir(
        records,
        &carries,
        vec![merge(
            path("/b", "p"),
            MergeRule::Sum,
            vec![trig(
                "/b/sub_x",
                "/x",
                &publishers,
                periodic("/x", 10_000, 0),
            )],
        )],
    );
    let fp = iterate(&ir).expect("built");
    let v = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == "/b/sub_x")
        .expect("a verdict");
    assert!(bounded_response(v).is_some(), "{v:?}");
    let gaps = v
        .gaps
        .iter()
        .filter(|g| g.dim == "queue-depth")
        .map(|g| g.reason.clone())
        .collect();
    let findings = v
        .findings
        .iter()
        .filter(|f| f.dim == "queue-depth")
        .map(|f| f.reason.clone())
        .collect();
    (gaps, findings)
}

// GitHub #6784 -- a depth two publishers' streams share is judged by their
// summed backlog: four slots hold both streams' samples within the
// reader's response.
#[test]
fn a_depth_shared_by_two_publishers_streams_that_holds_their_sum_is_judged_with_no_gap() {
    assert_eq!(queue_depth(&["/a", "/z"], 4), (Vec::new(), Vec::new()));
}

// One slot holds either stream's one sample, but not both: the summed
// backlog overflows it, a finding, though no one stream would.
#[test]
fn a_depth_each_stream_fits_but_their_sum_does_not_is_a_queue_depth_finding() {
    assert_eq!(
        queue_depth(&["/a"], 1),
        (Vec::new(), Vec::new()),
        "one stream fits"
    );
    let (gaps, findings) = queue_depth(&["/a", "/z"], 1);
    assert!(gaps.is_empty(), "{gaps:?}");
    assert!(
        findings
            .iter()
            .any(|f| f.contains("on the 2 publishers' streams of `/b/sub_x`")),
        "{findings:?}"
    );
}

#[test]
fn a_depth_one_publisher_fills_is_judged_with_no_queue_depth_gap() {
    assert_eq!(queue_depth_gaps(&["/a"]), Vec::<String>::new());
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
            cause
                .reason
                .starts_with("it is not shown to meet its deadline"),
            "{cause:?}"
        );
        assert!(cause.gaps.is_empty(), "a miss is refused by no gap");
    }
    for sub in ["/b/sub_x", "/c/sub_y"] {
        let reason = unbounded_reason(&fp, sub);
        assert!(
            reason.contains("`/a/tick` has no bound: it is not shown to meet its deadline"),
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
        nests: None,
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
    // `/a/tick` publishes `/s` every 10 ms but takes 3.5 ms or more, so `/s`
    // arrives with that much jitter. `/b/tick` reads it every 10 ms from a
    // queue of 2. As stated (no jitter) two samples land between reads; on the
    // arrivals the publisher's response time moves, three do. The subscription
    // itself keeps up (8.5 ms), so its messages never wait together there.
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
    m.timer = Some(periodic("/b/tick", 10_000, 2_000));
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 3_500, 10_000),
            timer_rec("/b", 10_000, 2_000, 1_000, 20_000),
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
    assert!(r_a >= 3_500);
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

/// `ir` on a kernel whose timing profile states a `tick_us` tick.
fn on_a_tick(mut ir: Ir, tick_us: u64) -> Ir {
    // Only the tick: the rest of the kernel's overheads (a free pass tail)
    // stay as the fixture states them.
    ir.rir.as_mut().expect("realized").overheads.tick = stated_tick(tick_us).tick;
    ir
}

#[test]
fn an_arrival_derived_from_a_timer_publisher_carries_the_kernel_tick() {
    // Fire: `/a/tick` (J = 500 µs) on a 1000 µs tick hands `/b/sub_x` a
    // jitter of J + tick + R_a.
    let fp = iterate(&on_a_tick(chain(), 1_000)).expect("built");
    let r_a = r_of(&fp, "/a/tick").unwrap();
    let Some(Released::Model { release: b, .. }) = fp.release_of(&path("/b", "p")) else {
        panic!("bounded: {fp:?}");
    };
    assert_eq!(b.jitter_us.unwrap().us, 500 + 1_000 + r_a);
}

#[test]
fn a_timers_base_release_agrees_with_rtas_tick_charge() {
    for tick in [FIXTURE_TICK_US, 1_000] {
        let ir = on_a_tick(chain(), tick);
        let f = Facts::new(&ir);
        let model = f.base_release(&path("/a", "tick")).expect("a timer");
        let ov = ir.rir.as_ref().unwrap().overheads.clone();
        let r = &ir.tir.callback_records[0];
        agrees_with_rta(r, &ov, &model).unwrap();
        assert_eq!(model.jitter_us.unwrap().us, 500 + tick, "tick {tick}");
        // The mutant fails exactly when the tick charges something.
        let bare = periodic("/a/tick", 10_000, 500);
        assert_eq!(agrees_with_rta(r, &ov, &bare).is_err(), tick > 0);
    }
}

// 241's review of #6793: an unstated tick is a missing fact, never 0.
#[test]
fn a_timers_base_release_on_an_unstated_tick_is_absent_naming_the_tick() {
    let ir = without_a_tick(chain());
    let f = Facts::new(&ir);
    let model = f.base_release(&path("/a", "tick")).expect("a timer");
    assert_eq!(model.jitter_us, None, "{model:?}");
    let Fact::Absent(a) = &model.max_gap_us else {
        panic!("an unstated tick has no longest gap: {model:?}");
    };
    assert_eq!(a.field, "tick_us");
    assert_eq!(a.endpoint.as_deref(), Some("/a/tick"));
    // rta analyses the timer without the tick, so there is nothing to agree
    // on: the check holds only on a stated tick.
    let ov = ir.rir.as_ref().unwrap().overheads.clone();
    assert!(agrees_with_rta(&ir.tir.callback_records[0], &ov, &model).is_err());
    // Nor are the arrivals it hands on bounded: they name the tick too.
    let fp = iterate(&ir).expect("built");
    let Some(Released::Model { release: b, .. }) = fp.release_of(&path("/b", "p")) else {
        panic!("{:?}", fp.release_of(&path("/b", "p")))
    };
    assert_eq!(b.jitter_us, None, "{b:?}");
    assert!(
        matches!(&b.max_gap_us, Fact::Absent(a) if a.field == "tick_us"),
        "{b:?}"
    );
}

fn refused_gap(origin: &str) -> Fact {
    Fact::refused([Refused::new(
        origin,
        "a request from outside the image has no longest-gap key",
        "no key states the longest gap of such a request",
    )])
}

#[test]
fn a_refused_longest_gap_leaves_the_load_analysable_on_a_stated_minimum_distance() {
    // A load reads the minimum distance only: a request's stated
    // `min_interarrival` bounds it whatever its longest gap.
    let stated = EventModel::sporadic(
        "/s/srv",
        Fact::Known(Premised::new(10_000, Evidence::Declared)),
        refused_gap("/s/srv"),
    );
    assert_eq!(periods(&[stated]), Ok(vec![(10_000, 0)]));
}

#[test]
fn a_request_with_no_minimum_interarrival_is_still_a_missing_fact_for_load() {
    // The refusal of the longest gap does not hide the absent minimum
    // distance: stating `min_interarrival` would bound the load.
    let unstated = EventModel::sporadic(
        "/s/srv",
        Fact::Absent(Absent::on(
            "/s/srv",
            "min_interarrival",
            "its load on others",
        )),
        refused_gap("/s/srv"),
    );
    let why = periods(&[unstated]).expect_err("no load bound");
    assert!(why.contains("min_interarrival"), "{why}");
    assert!(!why.contains("longest-gap"), "{why}");
}

#[test]
fn a_response_time_never_turns_a_refused_time_into_a_bound() {
    let r = Premised::new(500, Evidence::Declared);
    let m = EventModel::sporadic("/s/srv", refused_gap("/s/srv"), refused_gap("/s/srv"));
    let moved = behind(&m, "/x", r);
    assert_eq!(moved.d_min_us, refused_gap("/s/srv"));
    assert_eq!(moved.max_gap_us, refused_gap("/s/srv"));
}

// GitHub #6852 -- the boot level's session drain.

/// The cost of one drain in [`drained`]'s images.
const DRAIN_US: u64 = 200;

/// An urgent level 0 whose subscription `/u/sub_ext` is fed from outside the
/// image, and the boot level 1 (the least urgent) with a timer of cost
/// `boot_c` and a subscription of its own, `/boot/sub_own`, both fed from
/// outside too, read under `drive`.
fn drained(boot_c: u64, drive: Option<SessionDrive>) -> Ir {
    let mut ir = ir(
        vec![
            sub_rec("/u", "sub_ext", 10_000, 1_000, 10_000),
            timer_rec("/boot", 20_000, 0, boot_c, 20_000),
            sub_rec("/boot", "sub_own", 20_000, 500, 20_000),
        ],
        &[],
        vec![],
    );
    ir.rir = ir.rir.map(|r| r.with_session_drive(drive));
    ir
}

/// The least frame distance of [`caller`]'s one session's link.
const FRAME_GAP_US: u64 = 10_000;

fn caller(c_us: Option<u64>) -> Option<SessionDrive> {
    caller_on(c_us, &[Some(FRAME_GAP_US)])
}

/// The boot worker drives one session per entry of `gaps`, each link with
/// that least frame distance.
fn caller_on(c_us: Option<u64>, gaps: &[Option<u64>]) -> Option<SessionDrive> {
    Some(SessionDrive::Caller {
        c: c_us.map(|us| rta::Term {
            us,
            evidence: rta::TermEvidence::Stated,
        }),
        fact: "zenoh.drive_io_cost".into(),
        sessions: gaps
            .iter()
            .enumerate()
            .map(|(i, g)| rta::SessionLink {
                session: format!("s{i}"),
                fact: "zenoh.drive_io_cost".into(),
                min_frame_gap_us: *g,
                unknown: g
                    .is_none()
                    .then(|| format!("link `s{i}` states no `[net]` table")),
            })
            .collect(),
        link_callback: None,
        session_deadline_us: None,
        session_deadline_unrated: None,
        reconnect: Some(rta::SessionReconnect::Off),
    })
}

fn verdict<'a>(fp: &'a FixedPoint, callback: &str) -> &'a Verdict {
    fp.verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback)
        .expect("a verdict")
}

#[test]
fn an_urgent_input_driven_by_the_boot_worker_waits_for_its_drain() {
    let thread = iterate(&drained(1_000, Some(SessionDrive::Task))).unwrap();
    let light = iterate(&drained(1_000, caller(Some(DRAIN_US)))).unwrap();
    let heavy = iterate(&drained(4_000, caller(Some(DRAIN_US)))).unwrap();
    assert!(light.settled && heavy.settled);
    let r = |fp: &FixedPoint| r_of(fp, "/u/sub_ext").expect("bounded");
    // The drain's response is at least its own cost plus the boot callback
    // already running when it is released (the boot level's blocking).
    assert!(r(&light) >= r(&thread) + DRAIN_US + 1_000, "{light:?}");
    // Loading the boot level lengthens the drain, and so the urgent bound:
    // by the 3 ms more the running boot callback blocks it, and by one more
    // urgent job that the grown jitter fits into the drain's window (the
    // fixed point: J + R on both sides).
    assert_eq!(r(&heavy) - r(&light), 3_000 + 1_000, "{heavy:?}");
}

#[test]
fn a_task_read_session_adds_no_drain() {
    let light = iterate(&drained(1_000, Some(SessionDrive::Task))).unwrap();
    let heavy = iterate(&drained(4_000, Some(SessionDrive::Task))).unwrap();
    assert_eq!(
        r_of(&light, "/u/sub_ext"),
        r_of(&heavy, "/u/sub_ext"),
        "the boot level's load reaches the urgent level only through the drain"
    );
    assert!(light.settled && light.rounds.len() == 1);
}

#[test]
fn a_boot_level_input_pays_the_drain_in_its_own_pass() {
    let thread = iterate(&drained(1_000, Some(SessionDrive::Task))).unwrap();
    let caller = iterate(&drained(1_000, caller(Some(DRAIN_US)))).unwrap();
    // No drain jitter on the boot level's own subscription: its message is
    // drained in the pass that dispatches it. The drain is still a job of its
    // level, charged once per drain release in its window.
    let (t, c) = (
        r_of(&thread, "/boot/sub_own").unwrap(),
        r_of(&caller, "/boot/sub_own").unwrap(),
    );
    assert!(c >= t + DRAIN_US, "thread {t}, caller {c}");
}

/// An urgent timer `/v/tick` (fed by nothing), the urgent subscription
/// `/u/sub_ext` the drain feeds, and the boot level's timer, read with a
/// drain of cost `c_drain`.
fn drain_loaded(c_drain: Option<SessionDrive>) -> FixedPoint {
    let mut ir = ir(
        vec![
            timer_rec("/v", 10_000, 0, 500, 10_000),
            sub_rec("/u", "sub_ext", 10_000, 1_000, 10_000),
            timer_rec("/boot", 20_000, 0, 1_000, 20_000),
        ],
        &[],
        vec![],
    );
    ir.rir = ir.rir.map(|r| r.with_session_drive(c_drain));
    iterate(&ir).unwrap()
}

#[test]
fn the_drain_loads_the_boot_level_and_blocks_the_more_urgent_ones() {
    let thread = drain_loaded(Some(SessionDrive::Task));
    let light = drain_loaded(caller(Some(DRAIN_US)));
    let heavy = drain_loaded(caller(Some(2 * DRAIN_US)));
    assert!(light.settled && heavy.settled);
    let r = |fp: &FixedPoint, cb: &str| r_of(fp, cb).expect("bounded");
    // A more urgent level, fed by nothing, waits for one drain already
    // started under the executor's hold: its blocking is one drain's cost.
    assert_eq!(r(&light, "/v/tick"), r(&thread, "/v/tick") + DRAIN_US);
    assert_eq!(r(&heavy, "/v/tick") - r(&light, "/v/tick"), DRAIN_US);
    // The boot level's own callback pays each drain released in its window.
    assert!(
        r(&heavy, "/boot/tick") >= r(&light, "/boot/tick") + DRAIN_US,
        "light {}, heavy {}",
        r(&light, "/boot/tick"),
        r(&heavy, "/boot/tick")
    );
    assert!(r(&light, "/boot/tick") >= r(&thread, "/boot/tick") + DRAIN_US);
    // The drain's own verdict is not a callback's.
    assert!(
        light
            .verdicts
            .iter()
            .flat_map(|c| &c.verdicts)
            .all(|v| v.callback != rta::DRAIN)
    );
    // Unstated, every callback it is charged to names the board fact.
    let unstated = drain_loaded(caller(None));
    for cb in ["/v/tick", "/boot/tick"] {
        let why = verdict(&unstated, cb)
            .outcome
            .no_bound()
            .expect("unbounded");
        assert!(why.contains("`zenoh.drive_io_cost`"), "{cb}: {why}");
    }
}

#[test]
fn an_unstated_drive_is_the_boot_workers() {
    let fp = iterate(&drained(1_000, None)).unwrap();
    let v = verdict(&fp, "/u/sub_ext");
    assert!(
        matches!(v.outcome, Outcome::Unbounded { .. }),
        "an unstated drive is read as the boot worker's, with no cost: {v:?}"
    );
    // The same verdicts as the boot worker with no stated cost, but for the
    // fact the reason names. Nor is an unknown backend's reopen stated
    // (GitHub #7203).
    let unstated_reconnect = caller(None).map(|d| match d {
        SessionDrive::Caller {
            c,
            fact,
            sessions,
            link_callback,
            session_deadline_us,
            session_deadline_unrated,
            ..
        } => SessionDrive::Caller {
            c,
            fact,
            sessions,
            link_callback,
            session_deadline_us,
            session_deadline_unrated,
            reconnect: None,
        },
        other => other,
    });
    let stated = iterate(&drained(1_000, unstated_reconnect)).unwrap();
    assert_eq!(
        fp.verdicts
            .iter()
            .flat_map(|c| &c.verdicts)
            .map(|v| std::mem::discriminant(&v.outcome))
            .collect::<Vec<_>>(),
        stated
            .verdicts
            .iter()
            .flat_map(|c| &c.verdicts)
            .map(|v| std::mem::discriminant(&v.outcome))
            .collect::<Vec<_>>(),
    );
    // A task-read session bounds it.
    assert!(
        r_of(
            &iterate(&drained(1_000, Some(SessionDrive::Task))).unwrap(),
            "/u/sub_ext"
        )
        .is_some()
    );
}

#[test]
fn an_unstated_drain_cost_is_named() {
    let fp = iterate(&drained(1_000, caller(None))).unwrap();
    let v = verdict(&fp, "/u/sub_ext");
    let why = v.outcome.no_bound().expect("unbounded");
    assert!(
        why.contains("drain") && why.contains("`zenoh.drive_io_cost`"),
        "{why}"
    );
}

#[test]
fn a_sample_published_inside_the_image_skips_the_drain() {
    // `/u/sub_x` takes `/x` from `/boot/tick`'s path, delivered in the
    // publish call: its jitter is the publisher's J + R, and nothing more.
    let ir_of = |drive| {
        let mut ir = ir(
            vec![
                sub_rec("/u", "sub_x", 20_000, 1_000, 20_000),
                timer_rec("/boot", 20_000, 0, 1_000, 20_000),
            ],
            &[("/boot/tick", "/boot/tick"), ("/u/sub_x", "/u/p")],
            vec![merge(
                path("/u", "p"),
                MergeRule::Sum,
                vec![trig(
                    "/u/sub_x",
                    "/x",
                    &[path("/boot", "tick")],
                    periodic("/x", 20_000, 0),
                )],
            )],
        );
        ir.rir = ir.rir.map(|r| r.with_session_drive(drive));
        ir
    };
    let thread = iterate(&ir_of(Some(SessionDrive::Task))).unwrap();
    let caller = iterate(&ir_of(caller(None))).unwrap();
    assert_eq!(r_of(&thread, "/u/sub_x"), r_of(&caller, "/u/sub_x"));
    assert!(r_of(&caller, "/u/sub_x").is_some());
}

/// Only the boot level takes messages from outside the image, and a more
/// urgent timer is fed by nothing: no input waits for the drain, but every
/// frame the link delivers is still one drain on the boot level.
fn boot_fed_only(drive: Option<SessionDrive>) -> FixedPoint {
    let mut ir = ir(
        vec![
            timer_rec("/v", 10_000, 0, 500, 10_000),
            sub_rec("/boot", "sub_own", 20_000, 500, 20_000),
            timer_rec("/boot", 20_000, 0, 1_000, 20_000),
        ],
        &[],
        vec![],
    );
    ir.rir = ir.rir.map(|r| r.with_session_drive(drive));
    iterate(&ir).unwrap()
}

#[test]
fn a_drain_is_released_by_every_link_frame_not_only_by_the_inputs_it_feeds() {
    let thread = boot_fed_only(Some(SessionDrive::Task));
    let slow = boot_fed_only(caller_on(Some(DRAIN_US), &[Some(10_000)]));
    let fast = boot_fed_only(caller_on(Some(DRAIN_US), &[Some(1_000)]));
    let r = |fp: &FixedPoint, cb: &str| r_of(fp, cb).expect("bounded");
    // No callback off the boot level takes a session's message, yet the
    // boot level drains: the urgent timer is blocked by one drain.
    assert_eq!(r(&slow, "/v/tick"), r(&thread, "/v/tick") + DRAIN_US);
    // A link that delivers frames ten times as often releases ten times as
    // many drains into the boot level's window.
    let (s, f) = (r(&slow, "/boot/tick"), r(&fast, "/boot/tick"));
    assert!(s >= r(&thread, "/boot/tick") + DRAIN_US, "thread, slow {s}");
    assert!(f >= s + DRAIN_US, "slow {s}, fast {f}");
    // Two sessions' frames both release it: as often as their summed rates.
    let two = boot_fed_only(caller_on(Some(DRAIN_US), &[Some(2_000), Some(2_000)]));
    assert_eq!(r(&two, "/boot/tick"), f);
}

// GitHub #6861: the gap names each session whose link is unknown, with
// the fact that would state it (`caller_on`'s reason names its link's
// `[net]` table), and a session whose link is known is not named; with no
// session at all, it says so.
#[test]
fn an_unstated_link_rate_is_a_wake_rate_gap_naming_the_link() {
    for (gaps, named, not) in [
        (&[][..], "names no session", None),
        (
            &[Some(FRAME_GAP_US), None][..],
            "session `s1`: link `s1` states no `[net]` table",
            Some("session `s0`"),
        ),
    ] {
        let fp = iterate(&drained(1_000, caller_on(Some(DRAIN_US), gaps))).unwrap();
        for cb in ["/u/sub_ext", "/boot/tick"] {
            let why = verdict(&fp, cb).outcome.no_bound().expect("unbounded");
            assert!(why.contains(named), "{gaps:?} {cb}: {why}");
            assert!(not.is_none_or(|n| !why.contains(n)), "{gaps:?} {cb}: {why}");
        }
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
        pieces: BTreeMap::new(),
        hooks: Default::default(),
    };
    let m1 = s1(&model, Some(&wcet));
    let (merges, _) = crate::merges::lower(
        &model,
        &m1,
        &nros_orchestration_ir::rta::Overheads::default(),
        crate::merges::ROUTES,
    );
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
        &ir.tir.tail,
        &ir.tir.reaction_hook,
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

/// `/h/tick` (C = `h_c`), `/n/tick` and `/lo/tick`, each on its own level,
/// most urgent first; `/n`'s component tick costs 500 µs, every other piece
/// nothing.
fn ticking(h_c: u64) -> Ir {
    use nros_orchestration_ir::rta::PieceKind;
    let mut ir = ir(
        vec![
            timer_rec("/h", 10_000, 0, h_c, 10_000),
            timer_rec("/n", 10_000, 0, 1_000, 10_000),
            timer_rec("/lo", 100_000, 0, 5_000, 100_000),
        ],
        &[],
        vec![],
    );
    for p in ir
        .tir
        .tail
        .iter_mut()
        .filter(|p| p.node == "/n" && p.kind == PieceKind::Tick)
    {
        p.c_us = Some(500);
    }
    ir
}

// GitHub #6820 (142's ruling of 2026-12-19): a tick runs in the same hold
// straight after its callback, so it is part of that callback's job: it
// delays the callback's later jobs and the less urgent levels at the
// callback's own release, and never the job that released it.
#[test]
fn a_tick_is_part_of_its_callbacks_job_and_never_delays_that_job() {
    let fp = iterate(&ticking(1_000)).expect("built");
    assert!(fp.settled, "{fp:?}");
    // No response is a term in another's release: one round.
    assert_eq!(fp.rounds.len(), 1);
    // R(/n/tick) = 1 ms of `/h` + its own 1 ms; its 0.5 ms tick runs after.
    assert_eq!(r_of(&fp, "/n/tick"), Some(2_000));
    // `/lo`: 5 + 1 + 1 ms and one tick of `/n`.
    assert_eq!(r_of(&fp, "/lo/tick"), Some(7_500));
    // `/h` slower moves `/n`'s response, and nothing else of `/n`'s tick:
    // no R in its jitter, so still one tick in `/lo`'s window.
    let fp = iterate(&ticking(3_000)).expect("built");
    assert!(fp.settled, "{fp:?}");
    assert_eq!(r_of(&fp, "/n/tick"), Some(4_000));
    assert_eq!(r_of(&fp, "/lo/tick"), Some(9_500));
}

/// `/h/tick` (C = `h_c`), `/n/tick` and `/lo/tick`, each on its own level,
/// most urgent first; a pass's own chores cost 200 µs per wake, every piece
/// nothing, and no request reaches a built-in service.
fn chores(h_c: u64) -> Ir {
    let mut ir = ir(
        vec![
            timer_rec("/h", 10_000, 0, h_c, 10_000),
            timer_rec("/n", 10_000, 0, 1_000, 10_000),
            timer_rec("/lo", 100_000, 0, 5_000, 100_000),
        ],
        &[],
        vec![],
    );
    ir.rir
        .as_mut()
        .expect("a realized level")
        .overheads
        .pass_chores = Some(nros_orchestration_ir::rta::Term {
        us: 200,
        evidence: nros_orchestration_ir::rta::TermEvidence::Stated,
    });
    for p in &mut ir.tir.tail {
        p.requests.clear();
    }
    ir
}

// GitHub #6820: the pass's own work per callback wake is part of that
// callback's job, as its tick is.
#[test]
fn a_pass_work_is_part_of_its_callbacks_job_and_never_delays_that_job() {
    let fp = iterate(&chores(1_000)).expect("built");
    assert!(fp.settled, "{fp:?}");
    assert_eq!(fp.rounds.len(), 1);
    // R(/h) = 1 ms + 0.2 blocked by a less urgent level's hold; its own
    // wake's chores run after it.
    assert_eq!(r_of(&fp, "/h/tick"), Some(1_200));
    // R(/n) = 1 + 1 ms, `/h`'s wake and the hold it is blocked by.
    assert_eq!(r_of(&fp, "/n/tick"), Some(2_400));
    // `/lo`: 5 + 1 + 1 ms and the chores of `/h`'s and `/n`'s wakes.
    assert_eq!(r_of(&fp, "/lo/tick"), Some(7_400));
    let fp = iterate(&chores(3_000)).expect("built");
    assert!(fp.settled, "{fp:?}");
    assert_eq!(r_of(&fp, "/h/tick"), Some(3_200));
    assert_eq!(r_of(&fp, "/lo/tick"), Some(9_400));
}

// GitHub #7174: a cause carried into the next round's arrivals names the
// missing facts, and a refusal's rule and construct, never another
// verdict's reasons, so it is the same in every round (142's ruling). `/a`
// can wait mid-run with no bound, so it is refused, and `/b/p`'s release
// carries that cause through every round of the chain.
#[test]
fn a_refused_publishers_carried_cause_is_the_same_in_every_round() {
    let mut ir = chain();
    ir.tir.callback_records[0].suspension = Some(rta::Suspension::Unbounded);
    let fp = iterate(&ir).expect("built");
    let causes: Vec<String> = fp
        .rounds
        .iter()
        .filter_map(|r| {
            r.releases
                .iter()
                .find(|(c, _)| *c == path("/b", "p"))
                .and_then(|(_, rel)| match rel {
                    Released::Missing { facts } => facts
                        .iter()
                        .find_map(|a| a.cause.as_ref().map(|c| c.reason.clone())),
                    _ => None,
                })
        })
        .collect();
    assert!(
        causes.len() > 1,
        "a cause in more than one round: {causes:#?}"
    );
    assert!(
        causes.iter().all(|c| *c == causes[0]),
        "the cause moved between rounds: {causes:#?}"
    );
    assert!(
        causes[0].starts_with("the analysis has no rule for it: ")
            && causes[0].contains("(`/a/tick` waits mid-run with no bound on the wait)"),
        "{}",
        causes[0]
    );
}

// GitHub #7174: a cause is carried into the next round's arrivals, so it
// names the facts that stopped the verdict and never quotes their reasons.
#[test]
fn a_root_cause_names_its_missing_facts_and_never_quotes_their_reasons() {
    let long = "x".repeat(100_000);
    let fp = iterate(&chain()).expect("built");
    let mut v = fp
        .verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == "/a/tick")
        .expect("a verdict")
        .clone();
    v.outcome = Outcome::Unbounded {
        missing: vec![
            rta::Gap {
                dim: "release",
                reason: long.clone(),
            },
            rta::Gap {
                dim: "execution-time",
                reason: long,
            },
        ],
    };
    let cause = cause_of_verdict(&v).expect("unbounded");
    assert_eq!(
        cause.reason,
        "it has no bound until these are stated: execution-time, release"
    );
    assert_eq!(cause.gaps, ["execution-time", "release"]);
}

// GitHub #6814 -- a service client's response arrivals, and a server's
// request arrivals, derived in the fixed point.

/// A service client `<node>/<endpoint>` whose requests the callbacks
/// `issuers` issue, answered by `servers`: S1 leaves it unanalysable with I.
fn client_rec(node: &str, endpoint: &str, issuers: &[&str], servers: &[&str]) -> CallbackRecord {
    CallbackRecord {
        callback: format!("{node}/{endpoint}"),
        kind: CallbackKind::ServiceClient,
        rule: Rule::S1R7,
        release_rule: None,
        release: ReleaseKind::Unanalysable,
        source: ReleaseSource::Request,
        reason: Some("its response arrivals are not derived yet".into()),
        period_us: None,
        jitter_us: None,
        inherited_from: issuers.iter().map(|s| (*s).to_string()).collect(),
        service_peers: servers.iter().map(|s| (*s).to_string()).collect(),
        ..timer_rec(node, 1, 0, 300, 100_000)
    }
}

/// A service server `<node>/<endpoint>` of `clients`, released at a stated
/// minimum distance, or unanalysable (no key) for the fixed point to derive.
fn server_rec(node: &str, endpoint: &str, clients: &[&str], stated: Option<u64>) -> CallbackRecord {
    CallbackRecord {
        callback: format!("{node}/{endpoint}"),
        kind: CallbackKind::ServiceServer,
        rule: Rule::S1R2,
        release_rule: Some(Rule::S1R6),
        release: if stated.is_some() {
            ReleaseKind::Sporadic
        } else {
            ReleaseKind::Unanalysable
        },
        source: ReleaseSource::None,
        period_us: stated,
        jitter_us: None,
        service_peers: clients.iter().map(|s| (*s).to_string()).collect(),
        ..timer_rec(node, 1, 0, 1_000, 50_000)
    }
}

/// A stream record's (T, J, queue sharers, release kind).
type StreamFacts = (Option<u64>, Option<u64>, Option<u32>, ReleaseKind);

fn streams_of<'a>(fp: &'a FixedPoint, callback: &str) -> Vec<&'a CallbackRecord> {
    fp.records
        .iter()
        .filter(|r| {
            r.callback == callback || r.callback.starts_with(&format!("{callback}{STREAM}"))
        })
        .collect()
}

/// One issuer: the client's one stream has the issuer's period and a jitter
/// of the issuer's J + R plus the server's R.
#[test]
fn a_client_response_is_released_after_its_issuer_and_the_server() {
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 200, 500, 10_000),
            server_rec("/s", "srv", &["/c/cli"], Some(10_000)),
            client_rec("/c", "cli", &["/a/tick"], &["/s/srv"]),
        ],
        &[("/a/tick", "/a/tick")],
        vec![],
    );
    let fp = iterate(&ir).expect("built");
    assert!(fp.settled, "{fp:?}");
    let (r_a, r_s) = (r_of(&fp, "/a/tick").unwrap(), r_of(&fp, "/s/srv").unwrap());
    let s = streams_of(&fp, "/c/cli");
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].release, ReleaseKind::Sporadic);
    assert_eq!(s[0].period_us, Some(10_000));
    assert_eq!(s[0].jitter_us, Some(200 + r_a + r_s), "J_a + R_a + R_s");
    assert!(
        r_of(&fp, "/c/cli").is_some(),
        "the client response is bounded: {fp:?}"
    );
}

/// Two issuers would give the client two streams on its one slot, which
/// takes one response per dispatch: refused, naming it, until the analysis
/// charges the passes the queued responses ahead cost (never a bound at the
/// least spacing of the two either).
#[test]
fn two_issuers_leave_a_client_response_refused_on_its_shared_slot() {
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 500, 10_000),
            timer_rec("/z", 20_000, 0, 700, 20_000),
            server_rec("/s", "srv", &["/c/cli"], Some(5_000)),
            client_rec("/c", "cli", &["/a/tick", "/z/tick"], &["/s/srv"]),
        ],
        &[("/a/tick", "/a/tick"), ("/z/tick", "/z/tick")],
        vec![],
    );
    let fp = iterate(&ir).expect("built");
    let s = streams_of(&fp, "/c/cli");
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].release, ReleaseKind::Unanalysable);
    let why = s[0].reason.clone().unwrap_or_default();
    assert!(
        why.contains("several streams share its one dispatch slot"),
        "{why}"
    );
    assert_eq!(r_of(&fp, "/c/cli"), None);
}

/// A server in another image, and an issuer with no bounded release, leave
/// the client unanalysable, naming each.
#[test]
fn a_client_with_a_server_in_another_image_is_unanalysable_naming_it() {
    let ir = ir(
        vec![
            timer_rec("/a", 10_000, 0, 500, 10_000),
            client_rec("/c", "cli", &["/a/tick"], &["/far/srv"]),
        ],
        &[("/a/tick", "/a/tick")],
        vec![],
    );
    let fp = iterate(&ir).expect("built");
    let s = streams_of(&fp, "/c/cli");
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].release, ReleaseKind::Unanalysable);
    let why = s[0].reason.clone().unwrap_or_default();
    assert!(
        why.contains("/far/srv") && why.contains("another image"),
        "{why}"
    );
    assert_eq!(r_of(&fp, "/c/cli"), None);
}

/// A server with no stated release and one client is released by that
/// client's issuer stream, at its period and its J + R; the client follows.
/// Shared by two clients it would take two streams on one slot: refused.
#[test]
fn a_keyless_server_takes_its_one_clients_issuer_stream_and_refuses_two() {
    let one = ir(
        vec![
            timer_rec("/a", 10_000, 0, 500, 10_000),
            server_rec("/s", "srv", &["/c/cli"], None),
            client_rec("/c", "cli", &["/a/tick"], &["/s/srv"]),
        ],
        &[("/a/tick", "/a/tick")],
        vec![],
    );
    let fp = iterate(&one).expect("built");
    assert!(fp.settled, "{fp:?}");
    let r_a = r_of(&fp, "/a/tick").unwrap();
    let s = streams_of(&fp, "/s/srv");
    let got: Vec<StreamFacts> = s
        .iter()
        .map(|r| (r.period_us, r.jitter_us, r.queue_shared_by, r.release))
        .collect();
    assert_eq!(
        got,
        [(Some(10_000), Some(r_a), None, ReleaseKind::Sporadic)]
    );
    let r_s = r_of(&fp, "/s/srv").expect("the server is bounded");
    assert_eq!(streams_of(&fp, "/c/cli")[0].jitter_us, Some(r_a + r_s));

    let two = ir(
        vec![
            timer_rec("/a", 10_000, 0, 500, 10_000),
            timer_rec("/z", 20_000, 0, 700, 20_000),
            server_rec("/s", "srv", &["/c/cli", "/d/cli"], None),
            client_rec("/c", "cli", &["/a/tick"], &["/s/srv"]),
            client_rec("/d", "cli", &["/z/tick"], &["/s/srv"]),
        ],
        &[("/a/tick", "/a/tick"), ("/z/tick", "/z/tick")],
        vec![],
    );
    let fp = iterate(&two).expect("built");
    let s = streams_of(&fp, "/s/srv");
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].release, ReleaseKind::Unanalysable);
    assert!(
        s[0].reason
            .as_deref()
            .unwrap_or("")
            .contains("several streams share"),
        "{s:?}"
    );
    // Each client then names its server's missing response.
    assert_eq!(r_of(&fp, "/c/cli"), None);
}
