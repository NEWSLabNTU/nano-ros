//! One test per RFC-0150 S1 rule, named by its id.

use nros_orchestration_ir::{
    callback_record::{CallbackKind, CallbackRecord, M1, ReleaseKind, ReleaseSource, Rule, s1},
    dispatch::{Outcome, outcome},
};

use crate::spec::{InputSpec, ModelSpec, NodeSpec, PathSpec, Trigger};

fn m1(spec: &ModelSpec) -> M1 {
    s1(&spec.model(), Some(&spec.wcet()))
}

fn get<'a>(m: &'a M1, cb: &str) -> &'a CallbackRecord {
    m.get(cb)
        .unwrap_or_else(|| panic!("no callback {cb}: {:#?}", m.callbacks))
}

fn carried(m: &M1, cb: &str) -> Vec<String> {
    m.carried(cb).map(str::to_string).collect()
}

#[test]
fn s1_r1_timer_gives_periodic_with_its_jitter() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .path(PathSpec::timer("tick", 20.0).jitter(2.0))
            .path(PathSpec::timer("calm", 5.0)),
    );
    let m = m1(&spec);
    let t = get(&m, "/n/tick");
    assert_eq!(
        (t.kind, t.rule, t.release, t.source),
        (
            CallbackKind::Timer,
            Rule::S1R1,
            ReleaseKind::Periodic,
            ReleaseSource::TimerRate
        )
    );
    assert_eq!((t.period_us, t.jitter_us), (Some(50_000), Some(2_000)));
    // An absent jitter reads as 0.
    assert_eq!(get(&m, "/n/calm").jitter_us, Some(0));
    assert_eq!(carried(&m, "/n/tick"), ["/n/tick"]);
}

#[test]
fn s1_r2_each_input_endpoint_builds_one_callback_carrying_its_input_paths() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(InputSpec::sub("a", "/a").min_interarrival(10.0))
            .input(InputSpec::server("s", "/s").min_interarrival(10.0))
            .path(PathSpec::on("p", &["a"]))
            .path(PathSpec::on("q", &["a"]))
            .path(PathSpec::on("r", &["s"])),
    );
    let m = m1(&spec);
    assert_eq!(get(&m, "/n/a").rule, Rule::S1R2);
    assert_eq!(get(&m, "/n/a").kind, CallbackKind::Subscription);
    assert_eq!(get(&m, "/n/s").kind, CallbackKind::ServiceServer);
    assert_eq!(carried(&m, "/n/a"), ["/n/p", "/n/q"]);
    assert_eq!(carried(&m, "/n/s"), ["/n/r"]);
    // An input path builds no callback of its own.
    assert!(m.get("/n/p").is_none());
}

/// L1.1: a path with several inputs is carried once per input.
#[test]
fn s1_r2_a_path_with_several_inputs_is_carried_by_each() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(InputSpec::sub("a", "/a").min_interarrival(10.0))
            .input(InputSpec::sub("b", "/b").min_interarrival(20.0))
            .path(PathSpec::on("fuse", &["a", "b"]).sync()),
    );
    let m = m1(&spec);
    let carriers: Vec<&str> = m
        .carries
        .iter()
        .filter(|(_, p)| p == "/n/fuse")
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(carriers, ["/n/a", "/n/b"]);
}

#[test]
fn s1_r3_reservation_gives_served() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n").input(
            InputSpec::sub("a", "/a")
                .reservation(2.0, 40.0)
                .min_interarrival(10.0),
        ),
    );
    let t = get(&m1(&spec), "/n/a").clone();
    assert_eq!(
        (t.release_rule, t.release, t.source),
        (Some(Rule::S1R3), ReleaseKind::Served, ReleaseSource::Budget)
    );
    assert_eq!(
        (t.budget_us, t.budget_period_us, t.deadline_us),
        (Some(2_000), Some(40_000), Some(40_000))
    );
}

#[test]
fn s1_r4_min_interarrival_gives_sporadic() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n").input(
            InputSpec::sub("a", "/a")
                .min_interarrival(25.0)
                .max_rate(100.0),
        ),
    );
    let t = get(&m1(&spec), "/n/a").clone();
    assert_eq!(
        (t.release_rule, t.release, t.source, t.period_us),
        (
            Some(Rule::S1R4),
            ReleaseKind::Sporadic,
            ReleaseSource::MinInterarrival,
            Some(25_000)
        )
    );
}

#[test]
fn s1_r5_max_rate_else_topic_rate_gives_sporadic() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(
                InputSpec::sub("capped", "/a")
                    .max_rate(4.0)
                    .topic_rate(50.0),
            )
            .input(InputSpec::sub("topic", "/b").topic_rate(20.0)),
    );
    let m = m1(&spec);
    let capped = get(&m, "/n/capped");
    assert_eq!(
        (capped.release_rule, capped.source, capped.period_us),
        (Some(Rule::S1R5), ReleaseSource::MaxRate, Some(250_000))
    );
    let topic = get(&m, "/n/topic");
    assert_eq!(
        (topic.release_rule, topic.source, topic.period_us),
        (Some(Rule::S1R5), ReleaseSource::TopicRate, Some(50_000))
    );
}

#[test]
fn s1_r6_no_bound_gives_unanalysable() {
    let spec = ModelSpec::new().node(NodeSpec::new("/n").input(InputSpec::sub("a", "/a")));
    let t = get(&m1(&spec), "/n/a").clone();
    assert_eq!(
        (t.release_rule, t.release, t.period_us, t.deadline_us),
        (Some(Rule::S1R6), ReleaseKind::Unanalysable, None, None)
    );
    assert_eq!(t.reason.as_deref(), Some("no release bound on /n/a"));
}

// GitHub #6813 -- the least spacing among the issuers, with no jitter,
// under-bounds the responses, so a client with bounded issuers keeps them in
// `inherited_from` and states no release until its arrivals are derived.
#[test]
fn s1_r7_client_with_bounded_issuers_names_them_and_states_no_release() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(InputSpec::sub("a", "/a").min_interarrival(30.0))
            .path(PathSpec::timer("slow", 10.0).outputs(&["ask"]))
            .path(PathSpec::on("fast", &["a"]).outputs(&["ask"]))
            .client("ask", "/s"),
    );
    let m = m1(&spec);
    let ask = get(&m, "/n/ask");
    assert_eq!(
        (ask.rule, ask.release, ask.source, ask.period_us),
        (
            Rule::S1R7,
            ReleaseKind::Unanalysable,
            ReleaseSource::Request,
            None
        )
    );
    assert_eq!(ask.inherited_from, ["/n/a", "/n/slow"]);
}

#[test]
fn s1_r7_client_with_no_issuer_or_an_unbounded_one_is_unanalysable() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(InputSpec::sub("free", "/a"))
            .path(PathSpec::on("p", &["free"]).outputs(&["ask"]))
            .client("ask", "/s")
            .client("idle", "/t"),
    );
    let m = m1(&spec);
    assert_eq!(get(&m, "/n/ask").release, ReleaseKind::Unanalysable);
    assert_eq!(get(&m, "/n/ask").inherited_from, ["/n/free"]);
    let idle = get(&m, "/n/idle");
    assert_eq!(
        (idle.rule, idle.release),
        (Rule::S1R7, ReleaseKind::Unanalysable)
    );
    assert!(idle.inherited_from.is_empty());
}

#[test]
fn s1_r8_action_endpoint_is_unanalysable() {
    let spec = ModelSpec::new()
        .node(NodeSpec::new("/a").action("go", "/go", true))
        .node(NodeSpec::new("/b").action("go", "/go", false));
    let m = m1(&spec);
    for (cb, kind) in [
        ("/a/go", CallbackKind::ActionServer),
        ("/b/go", CallbackKind::ActionClient),
    ] {
        let t = get(&m, cb);
        assert_eq!(
            (t.kind, t.rule, t.release),
            (kind, Rule::S1R8, ReleaseKind::Unanalysable)
        );
    }
}

#[test]
fn s1_r9_once_gives_one_shot_and_is_reported() {
    let spec =
        ModelSpec::new().node(NodeSpec::new("/n").path(PathSpec::new("load", Trigger::Once)));
    let m = m1(&spec);
    let t = get(&m, "/n/load");
    assert_eq!(
        (t.kind, t.rule, t.release),
        (CallbackKind::Once, Rule::S1R9, ReleaseKind::OneShot)
    );
    assert_eq!(carried(&m, "/n/load"), ["/n/load"]);
    let d = nros_orchestration_ir::callback_record::s1_degradations(&m);
    assert_eq!(d.len(), 1);
    assert_eq!(
        (d[0].rule, d[0].dim.as_str()),
        (Rule::S1R9, "out_of_analysis")
    );
}

#[test]
fn s1_r10_aperiodic_and_unclassified_degrade_to_unanalysable() {
    // An E2E-verdict path (ros-contract v0.3.70) has no release rule yet
    // either, so it degrades the same way.
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .path(PathSpec::new("poke", Trigger::Aperiodic))
            .path(PathSpec::new("legacy", Trigger::Unclassified))
            .path(PathSpec::new("verdict", Trigger::E2eVerdict)),
    );
    let m = m1(&spec);
    for cb in ["/n/poke", "/n/legacy", "/n/verdict"] {
        let t = get(&m, cb);
        assert_eq!(
            (t.kind, t.rule, t.release),
            (
                CallbackKind::External,
                Rule::S1R10,
                ReleaseKind::Unanalysable
            )
        );
        assert_eq!(carried(&m, cb), [cb]);
    }
}

/// L1.3: D is the least stated latency among the carried paths, and a
/// server's `max_response` takes part.
#[test]
fn s1_deadline_is_the_least_stated_latency_of_the_carried_paths() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(InputSpec::sub("a", "/a").min_interarrival(100.0))
            .input(
                InputSpec::server("s", "/s")
                    .min_interarrival(100.0)
                    .max_response(3.0),
            )
            .path(PathSpec::on("p", &["a"]).max_latency(40.0))
            .path(PathSpec::on("q", &["a"]).max_latency(25.0))
            .path(PathSpec::on("r", &["s"]).max_latency(8.0)),
    );
    let m = m1(&spec);
    let a = get(&m, "/n/a");
    assert_eq!((a.deadline_us, a.deadline_stated), (Some(25_000), true));
    assert_eq!(get(&m, "/n/s").deadline_us, Some(3_000));
}

/// L1.4: C is the sum over the carried paths, and absent when any is.
#[test]
fn s1_cost_is_the_sum_over_the_carried_paths_when_all_are_known() {
    let base = ModelSpec::new()
        .node(
            NodeSpec::new("/n")
                .input(InputSpec::sub("a", "/a").min_interarrival(100.0))
                .path(PathSpec::on("p", &["a"]))
                .path(PathSpec::on("q", &["a"])),
        )
        .exec("/n/p", 100);
    assert_eq!(get(&m1(&base), "/n/a").exec_us, None);
    let full = base.exec("/n/q", 250);
    assert_eq!(get(&m1(&full), "/n/a").exec_us, Some(350));
}

#[test]
fn s1_refusal_on_a_safety_image_names_the_missing_keys() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .input(InputSpec::sub("free", "/a"))
            .path(PathSpec::timer("watch", 10.0).supervise(20.0)),
    );
    let out = outcome(&spec.model(), None, &spec.dispatch_target(), &spec.groups());
    let Outcome::Refused {
        supervised,
        refusals,
    } = out
    else {
        panic!("a safety image refuses: {out:#?}")
    };
    assert_eq!(supervised.into_iter().collect::<Vec<_>>(), ["/n"]);
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].callback, "/n/free");
    assert_eq!(refusals[0].rule, Rule::S1R6);
    assert_eq!(refusals[0].reason, "no release bound on /n/free");
    assert_eq!(
        refusals[0].missing_keys,
        [
            "nodes.n.sub.free.arrival_curve.min_interarrival",
            "nodes.n.sub.free.max_rate"
        ]
    );
}

/// Every refusal says why: an action has no release key, an external path
/// has no release bound.
#[test]
fn s1_refusal_reasons_name_what_is_missing() {
    let spec = ModelSpec::new().node(
        NodeSpec::new("/n")
            .action("go", "/go", true)
            .path(PathSpec::new("poke", Trigger::Aperiodic))
            .path(PathSpec::timer("watch", 10.0).supervise(20.0)),
    );
    let out = outcome(&spec.model(), None, &spec.dispatch_target(), &spec.groups());
    let Outcome::Refused { refusals, .. } = out else {
        panic!("a safety image refuses: {out:#?}")
    };
    let by: Vec<(&str, Rule, &str, usize)> = refusals
        .iter()
        .map(|r| {
            (
                r.callback.as_str(),
                r.rule,
                r.reason.as_str(),
                r.missing_keys.len(),
            )
        })
        .collect();
    assert_eq!(
        by,
        [
            ("/n/go", Rule::S1R8, "no release key for actions", 0),
            (
                "/n/poke",
                Rule::S1R10,
                "no release bound on /n/poke (an aperiodic trigger)",
                1
            ),
        ]
    );
}

#[test]
fn s1_unanalysable_on_a_non_safety_image_is_a_listed_degradation() {
    let spec = ModelSpec::new().node(NodeSpec::new("/n").input(InputSpec::sub("free", "/a")));
    let out = outcome(&spec.model(), None, &spec.dispatch_target(), &spec.groups());
    let Outcome::Ok {
        s1_degradations, ..
    } = out
    else {
        panic!("reported, not refused: {out:#?}")
    };
    assert_eq!(s1_degradations.len(), 1);
    assert_eq!(
        (s1_degradations[0].subject.as_str(), s1_degradations[0].rule),
        ("/n/free", Rule::S1R6)
    );
}

/// L1.1 on a small image: every dispatchable entity yields exactly one
/// callback, every timer or input path is carried.
#[test]
fn s1_coverage_every_entity_one_callback_every_path_carried() {
    let spec = crate::fixtures::timer_fan_out();
    let model = spec.model();
    let m = m1(&spec);
    let mut entities: Vec<String> = Vec::new();
    for w in model.structure.topics.values() {
        entities.extend(w.subscribers.iter().cloned());
    }
    for w in model.structure.services.values() {
        entities.extend(w.server.iter().cloned());
        entities.extend(w.client.iter().cloned());
    }
    for (k, p) in &model.contracts.node_paths {
        if !matches!(
            p.effective_trigger(),
            ros_launch_manifest_sched::EffectiveTrigger::Input(_)
        ) {
            entities.push(k.clone());
        }
    }
    entities.sort();
    let ids: Vec<String> = m.callbacks.iter().map(|c| c.callback.clone()).collect();
    assert_eq!(ids, entities);
    for k in model.contracts.node_paths.keys() {
        assert!(m.carries.iter().any(|(_, p)| p == k), "{k} is carried");
    }
}
