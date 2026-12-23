// #6597.

use super::*;
use crate::rta::{CoreVerdicts, Evidence, Outcome, Verdict};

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

fn core(vs: Vec<Verdict>) -> Vec<CoreVerdicts> {
    vec![CoreVerdicts {
        core: None,
        verdicts: vs,
        backend: vec![],
    }]
}

/// One core per entry: its callbacks' verdicts and its RMW tasks' verdicts.
fn cores(each: Vec<(Vec<Verdict>, Vec<Verdict>)>) -> Vec<CoreVerdicts> {
    each.into_iter()
        .enumerate()
        .map(|(i, (verdicts, backend))| CoreVerdicts {
            core: Some(u32::try_from(i).unwrap()),
            verdicts,
            backend,
        })
        .collect()
}

fn message() -> HopMessage {
    HopMessage {
        size: MessageSize::Known { bytes: 100 },
        period_us: Some(10_000),
        jitter_us: Some(0),
        jitter_unstated: None,
        callback: Some("/pub/tick".into()),
        reliable: false,
    }
}

fn hop(stages: Vec<HopStage>) -> GuardHop {
    GuardHop {
        topic: "/guard".into(),
        publisher: "/pub".into(),
        subscriber: "/mon/take".into(),
        message: message(),
        stages,
    }
}

/// 1 MB/s, 10 bytes a frame on top of the payload, the sole flow.
fn link() -> HopStage {
    HopStage::Link {
        byte_rate: 1_000_000,
        worst_w: 1,
        worst_c: 10,
        min_w: Some(1),
        min_c: Some(10),
        max_consecutive_loss: Some(0),
        others: vec![],
    }
}

#[test]
fn a_fully_stated_hop_is_bounded_by_its_stages() {
    let h = hop(vec![
        HopStage::BlackBox {
            min_us: 5,
            max_us: Some(50),
        },
        link(),
        HopStage::ServerTask {
            task: "rmw_rx".into(),
            rmin_us: 1,
        },
    ]);
    let r = resolve_hops(
        &[h],
        &cores(vec![(
            vec![meets("/pub/tick", 200)],
            vec![meets("rmw_rx", 300)],
        )]),
    );
    let HopDelay::Known {
        dmin_us,
        dmax_us,
        stages,
    } = &r[0].delay
    else {
        panic!("{:?}", r[0].delay)
    };
    // The link sends 110 wire bytes at 1 MB/s: 110 µs, as the sole flow.
    assert_eq!(*dmin_us, 5 + 110 + 1);
    assert_eq!(*dmax_us, 50 + 110 + 300);
    assert_eq!(stages, &["black box", "link", "server (task)"]);
}

#[test]
fn the_subscribers_own_level_pass_is_not_charged_twice() {
    let with = hop(vec![link(), HopStage::ServerInLevel {}]);
    let without = hop(vec![link()]);
    let v = core(vec![meets("/pub/tick", 200)]);
    assert_eq!(
        resolve_hops(&[with], &v)[0].delay,
        resolve_hops(&[without], &v)[0].delay
    );
}

#[test]
fn an_unstated_component_is_a_gap_never_zero() {
    let h = hop(vec![
        link(),
        HopStage::Unstated {
            component: "link".into(),
            missing: vec!["no `nros-link.toml` for `tcp`".into()],
        },
    ]);
    let r = resolve_hops(&[h], &core(vec![meets("/pub/tick", 200)]));
    let HopDelay::Unstated { reason } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(reason.contains("no `nros-link.toml` for `tcp`"), "{reason}");
}

#[test]
fn a_hop_with_no_stage_is_a_gap_not_local_and_free() {
    let r = resolve_hops(&[hop(vec![])], &core(vec![meets("/pub/tick", 200)]));
    let HopDelay::Unstated { reason } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(
        reason.contains("no transmit, link or receive component"),
        "{reason}"
    );
}

#[test]
fn a_server_task_with_no_verdict_is_a_gap() {
    let h = hop(vec![HopStage::ServerTask {
        task: "zpico_exec".into(),
        rmin_us: 0,
    }]);
    let r = resolve_hops(&[h], &core(vec![meets("/pub/tick", 200)]));
    let HopDelay::Unstated { reason } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(reason.contains("`zpico_exec` no verdict"), "{reason}");
}

#[test]
fn a_server_task_reads_the_backend_verdicts_not_the_callbacks() {
    let h = hop(vec![HopStage::ServerTask {
        task: "zpico_exec".into(),
        rmin_us: 0,
    }]);
    // A callback of the same name is not the backend's task.
    let r = resolve_hops(
        &[h],
        &core(vec![meets("/pub/tick", 200), meets("zpico_exec", 10)]),
    );
    assert!(
        matches!(&r[0].delay, HopDelay::Unstated { .. }),
        "{:?}",
        r[0].delay
    );
}

#[test]
fn a_server_task_takes_its_worst_verdict_across_cores() {
    let h = || {
        hop(vec![HopStage::ServerTask {
            task: "zpico_exec".into(),
            rmin_us: 0,
        }])
    };
    let r = resolve_hops(
        &[h()],
        &cores(vec![
            (vec![meets("/pub/tick", 200)], vec![meets("zpico_exec", 40)]),
            (vec![], vec![meets("zpico_exec", 90)]),
        ]),
    );
    let HopDelay::Known { dmax_us, .. } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert_eq!(*dmax_us, 90);

    // One unanalysable core's verdict makes the stage unbounded.
    let mut unanalysable = meets("zpico_exec", 0);
    unanalysable.outcome = Outcome::Refused {
        construct: "rmw-lock-io".into(),
        rule: "an RMW lock held across a socket write has no bound",
        also_missing: Vec::new(),
    };
    let r = resolve_hops(
        &[h()],
        &cores(vec![
            (vec![meets("/pub/tick", 200)], vec![meets("zpico_exec", 40)]),
            (vec![], vec![unanalysable]),
        ]),
    );
    let HopDelay::Unbounded { why } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(why.contains("rmw-lock-io"), "{why}");
}

#[test]
fn a_size_the_descriptor_refuses_is_a_message_size_gap() {
    let mut h = hop(vec![link()]);
    h.message.size = MessageSize::Unstated {
        reason: "an unbounded sequence in `Path`".into(),
    };
    let r = resolve_hops(&[h], &core(vec![meets("/pub/tick", 200)]));
    let HopDelay::Unstated { reason } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(
        reason.contains("message-size: an unbounded sequence in `Path`"),
        "{reason}"
    );
}

#[test]
fn the_publishers_response_time_widens_the_arrival() {
    // A queue-free link shared with a flow is sensitive to the arrival's
    // jitter: more jitter, more of this flow in the busy period.
    let shared = |r: u64| {
        let mut l = link();
        if let HopStage::Link { others, .. } = &mut l {
            others.push(LinkFlow {
                bytes: 2_000,
                period_us: 5_000,
                jitter_us: 0,
            });
        }
        let d = resolve_hops(&[hop(vec![l])], &core(vec![meets("/pub/tick", r)]));
        match &d[0].delay {
            HopDelay::Known { dmax_us, .. } => *dmax_us,
            other => panic!("{other:?}"),
        }
    };
    assert!(shared(30_000) > shared(0));
}

// GitHub #6718: a publisher released by its inputs is taken at its settled
// release, whose jitter already carries the upstream response times; the
// message's own (round-0) jitter is not used for it.
#[test]
fn a_settled_release_replaces_the_stated_jitter_and_an_unbounded_one_is_unbounded() {
    let shared = || {
        let mut l = link();
        if let HopStage::Link { others, .. } = &mut l {
            others.push(LinkFlow {
                bytes: 2_000,
                period_us: 5_000,
                jitter_us: 0,
            });
        }
        hop(vec![l])
    };
    let dmax = |settled: SettledRelease| {
        let d = resolve_hops_settled(&[shared()], &core(vec![meets("/pub/tick", 0)]), &|_| {
            settled.clone()
        });
        d[0].delay.clone()
    };
    let dmax_of = |d: HopDelay| match d {
        HopDelay::Known { dmax_us, .. } => dmax_us,
        other => panic!("{other:?}"),
    };
    let stated = dmax_of(dmax(SettledRelease::Stated));
    assert_eq!(
        stated,
        dmax_of(
            resolve_hops(&[shared()], &core(vec![meets("/pub/tick", 0)]))[0]
                .delay
                .clone()
        ),
        "Stated is the record's release"
    );
    let settled = dmax_of(dmax(SettledRelease::Release {
        period_us: None,
        jitter_us: 30_000,
    }));
    assert!(
        settled > stated,
        "the settled jitter reaches the hop: {settled} vs {stated}"
    );
    // A settled period replaces the message's: a denser release, more of
    // this flow in the busy period.
    let denser = dmax_of(dmax(SettledRelease::Release {
        period_us: Some(1_000),
        jitter_us: 30_000,
    }));
    assert!(
        denser > settled,
        "the settled period reaches the hop: {denser} vs {settled}"
    );
    let HopDelay::Unbounded { why } = dmax(SettledRelease::Unbounded("`x` would bound y".into()))
    else {
        panic!("an unbounded release leaves the hop unbounded")
    };
    assert!(
        why.contains("the publisher's release: `x` would bound y"),
        "{why}"
    );
}

#[test]
fn l_is_the_worst_publisher_and_any_gap_makes_it_unstated() {
    let known = |p: &str, d: u64| ResolvedHop {
        topic: "/guard".into(),
        publisher: p.into(),
        subscriber: "/mon/take".into(),
        delay: HopDelay::Known {
            dmin_us: 1,
            dmax_us: d,
            stages: vec!["link".into()],
        },
    };
    let hops = vec![known("/a", 10), known("/b", 40)];
    assert!(matches!(
        transport_delay_for(&hops, "/guard", "/mon/take"),
        HopDelay::Known { dmax_us: 40, .. }
    ));
    let mut gap = hops.clone();
    gap.push(ResolvedHop {
        delay: HopDelay::Unstated {
            reason: "outside".into(),
        },
        ..known("/c", 0)
    });
    assert!(matches!(
        transport_delay_for(&gap, "/guard", "/mon/take"),
        HopDelay::Unstated { .. }
    ));
    assert!(matches!(
        transport_delay_for(&hops, "/guard", "/other/take"),
        HopDelay::Unstated { .. }
    ));
}

// GitHub #6690.
/// δmin is the least over the publishers' hops and δmax the largest, even
/// when they come from different hops, so δmax − δmin spans them all.
#[test]
fn l_spans_the_fastest_and_the_slowest_publisher() {
    let known = |p: &str, dmin_us: u64, dmax_us: u64| ResolvedHop {
        topic: "/guard".into(),
        publisher: p.into(),
        subscriber: "/mon/take".into(),
        delay: HopDelay::Known {
            dmin_us,
            dmax_us,
            stages: vec![format!("link {p}")],
        },
    };
    for hops in [
        vec![known("/fast", 1, 10), known("/slow", 5, 40)],
        vec![known("/slow", 5, 40), known("/fast", 1, 10)],
    ] {
        let HopDelay::Known {
            dmin_us,
            dmax_us,
            stages,
        } = transport_delay_for(&hops, "/guard", "/mon/take")
        else {
            panic!("all hops are known")
        };
        assert_eq!((dmin_us, dmax_us), (1, 40), "{hops:?}");
        assert_eq!(stages, ["link /slow"], "the stages that set δmax");
    }
}

// ---- lowering (#6597) ----

use crate::ftti_budget::{Detector, HazardBudget};

fn hazard(rule: &'static str) -> HazardBudget {
    HazardBudget {
        hazard: "/h".into(),
        ftti_ms: Some(200.0),
        detection: Some(Detector {
            topic: "/cmd".into(),
            rule,
            endpoint: "/mon/cmd".into(),
            bound_ms: 50.0,
            also: Vec::new(),
        }),
        unobserved: vec![],
        detector_remedy: vec![],
        reaction: None,
        levels: vec![],
    }
}

/// `/ctl` publishes `/cmd` from a 30 Hz timer path; `/mon` takes it.
fn model() -> SystemModel {
    let yaml = "meta:\n  version: 1\nstructure:\n  scopes:\n    d.launch.xml:\n      file: d.launch.xml\n  \
         nodes:\n    /ctl:\n      scope: d.launch.xml\n      pkg: d\n      exec: ctl\n      \
         node_name: ctl\n      namespace: /\n    /mon:\n      scope: d.launch.xml\n      \
         pkg: d\n      exec: mon\n      node_name: mon\n      namespace: /\n  \
         topics:\n    /cmd:\n      type: std_msgs/msg/Empty\n      pub: [/ctl/cmd]\n      \
         sub: [/mon/cmd]\n\
         contracts:\n  node_paths:\n    /ctl/loop:\n      output: [/ctl/cmd]\n      \
         trigger:\n        kind: timer\n        value:\n          rate_hz: 30.0\n";
    SystemModel::from_yaml_str(yaml).expect("fixture parses")
}

fn records(m: &SystemModel) -> Vec<CallbackRecord> {
    crate::callback_record::s1(m, None).callbacks
}

#[test]
fn a_local_publisher_gets_its_callbacks_rate_and_the_rmws_local_path() {
    let m = model();
    let recs = records(&m);
    let t = TransportFacts {
        local: vec![HopStage::BlackBox {
            min_us: 0,
            max_us: Some(40),
        }],
        remote: vec![],
        message_bytes: [("/cmd".to_string(), MessageSize::Known { bytes: 4 })].into(),
    };
    let hops = lower(
        &m,
        &[hazard("silence-runtime")],
        &recs,
        &Default::default(),
        Some(&t),
        &Default::default(),
        false,
    );
    assert_eq!(hops.len(), 1, "{hops:?}");
    let h = &hops[0];
    assert_eq!(h.publisher, "/ctl/loop");
    assert_eq!(h.subscriber, "/mon/cmd");
    assert_eq!(h.message.callback.as_deref(), Some("/ctl/loop"));
    assert_eq!(
        h.message.period_us,
        Some(33_333),
        "the record's T for 30 Hz"
    );
    assert_eq!(h.message.size, MessageSize::Known { bytes: 4 });
    assert_eq!(h.stages, t.local);
}

#[test]
fn a_local_path_the_rmw_does_not_state_is_a_gap() {
    let m = model();
    let hops = lower(
        &m,
        &[hazard("silence-runtime")],
        &records(&m),
        &Default::default(),
        Some(&TransportFacts::default()),
        &Default::default(),
        false,
    );
    assert!(matches!(
        &hops[0].stages[..],
        [HopStage::Unstated { component, .. }] if component == "local delivery"
    ));
}

#[test]
fn a_sibling_image_adds_a_hop_from_outside_and_a_rate_row_adds_none() {
    let m = model();
    let recs = records(&m);
    let hops = lower(
        &m,
        &[hazard("silence-runtime")],
        &recs,
        &Default::default(),
        None,
        &Default::default(),
        true,
    );
    assert_eq!(
        hops.iter()
            .map(|h| h.publisher.as_str())
            .collect::<Vec<_>>(),
        ["/ctl/loop", OUTSIDE]
    );
    assert!(
        lower(
            &m,
            &[hazard("min-rate-runtime")],
            &recs,
            &Default::default(),
            None,
            &Default::default(),
            true
        )
        .is_empty()
    );
}

/// A publisher that misses is an unbounded hop, never a gap that would read
/// as bounded once stated (RFC-0151 D7); one with no verdict is a gap.
#[test]
fn a_missing_publisher_is_an_unbounded_hop() {
    let mut miss = meets("/pub/tick", 0);
    miss.outcome = Outcome::Misses {
        r_us: Some(12_000),
        why: "R > D".into(),
    };
    let r = resolve_hops(&[hop(vec![link()])], &core(vec![miss]));
    let HopDelay::Unbounded { why } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(
        why.contains("`/pub/tick` is not shown to meet its deadline"),
        "{why}"
    );

    let r = resolve_hops(&[hop(vec![link()])], &core(vec![]));
    assert!(
        matches!(r[0].delay, HopDelay::Unstated { .. }),
        "{:?}",
        r[0].delay
    );
}

/// The row's subscriber is spelled as the detector's endpoint, so `L` finds
/// the lowered hop: lower, resolve, then look up by the hazard's own terms.
#[test]
fn the_detector_finds_its_lowered_hop_by_its_own_endpoint() {
    let m = model();
    let recs = records(&m);
    let h = hazard("silence-runtime");
    let t = TransportFacts {
        local: vec![HopStage::BlackBox {
            min_us: 0,
            max_us: Some(40),
        }],
        remote: vec![],
        message_bytes: [("/cmd".to_string(), MessageSize::Known { bytes: 4 })].into(),
    };
    let hops = lower(
        &m,
        std::slice::from_ref(&h),
        &recs,
        &Default::default(),
        Some(&t),
        &crate::rta::Overheads {
            tick: Some(crate::rta::Term {
                us: 1_000,
                evidence: crate::rta::TermEvidence::Stated,
            }),
            ..Default::default()
        },
        false,
    );
    let resolved = resolve_hops(&hops, &core(vec![meets("/ctl/loop", 100)]));
    let d = h.detection.as_ref().unwrap();
    assert!(
        matches!(
            transport_delay_for(&resolved, &d.topic, &d.endpoint),
            HopDelay::Known { dmax_us: 40, .. }
        ),
        "{resolved:?}"
    );
}

// GitHub #6688.
fn local_path() -> Vec<HopStage> {
    vec![
        HopStage::ServerInPublisher {},
        HopStage::Queue {
            depth: 4,
            on_full: QueueFull::OverwriteOldest,
        },
    ]
}

/// The publishing callback can be preempted between its publish call and the
/// delivery, so a sample sent just before a fault lands up to R later.
#[test]
fn a_delivery_inside_the_publish_call_takes_up_to_the_publishers_response_time() {
    for r_us in [200, 900] {
        let r = resolve_hops(&[hop(local_path())], &core(vec![meets("/pub/tick", r_us)]));
        let HopDelay::Known {
            dmin_us,
            dmax_us,
            stages,
        } = &r[0].delay
        else {
            panic!("{:?}", r[0].delay)
        };
        assert_eq!((*dmin_us, *dmax_us), (0, r_us));
        assert_eq!(stages, &["server (publisher)", "queue"]);
    }
}

#[test]
fn a_local_hop_whose_publisher_has_no_bound_or_no_callback_has_none() {
    let mut refused = meets("/pub/tick", 0);
    refused.outcome = Outcome::Misses {
        r_us: None,
        why: "the level is overloaded".into(),
    };
    let r = resolve_hops(&[hop(local_path())], &core(vec![refused]));
    assert!(
        matches!(&r[0].delay, HopDelay::Unbounded { why } if why.contains("/pub/tick")),
        "{:?}",
        r[0].delay
    );

    let mut unknown = hop(local_path());
    unknown.message.callback = None;
    let r = resolve_hops(&[unknown], &core(vec![meets("/pub/tick", 200)]));
    assert!(
        matches!(&r[0].delay, HopDelay::Unstated { reason } if reason.contains("the callback of `/pub`")),
        "{:?}",
        r[0].delay
    );
}

/// `model`'s hop from the timer `/ctl/loop` (stated jitter `jitter_us`) on
/// a kernel with `overheads`.
fn timer_hop(jitter_us: Option<u64>, overheads: &crate::rta::Overheads) -> GuardHop {
    let m = model();
    let mut recs = records(&m);
    for r in recs.iter_mut().filter(|r| r.callback == "/ctl/loop") {
        r.jitter_us = jitter_us;
    }
    let hops = lower(
        &m,
        &[hazard("silence-runtime")],
        &recs,
        &Default::default(),
        None,
        overheads,
        false,
    );
    hops.into_iter()
        .find(|h| h.publisher == "/ctl/loop")
        .expect("the timer's hop")
}

#[test]
fn a_timer_publishers_hop_jitter_carries_the_kernel_tick() {
    let tick = crate::rta::Overheads {
        tick: Some(crate::rta::Term {
            us: 1_000,
            evidence: crate::rta::TermEvidence::Stated,
        }),
        ..Default::default()
    };
    assert_eq!(timer_hop(Some(50), &tick).message.jitter_us, Some(1_050));
}

// 241's review of #6793: an unstated tick is a missing fact, never 0.
#[test]
fn a_timer_publisher_on_an_unstated_tick_is_a_gap_naming_the_tick() {
    let mut h = timer_hop(Some(50), &Default::default());
    assert_eq!(h.message.jitter_us, None);
    assert_eq!(
        h.message.jitter_unstated,
        Some(crate::rta::ReleaseUnstated::Tick)
    );
    // On the wire: no number, and the fact it is missing.
    let wire = serde_json::to_value(&h.message).unwrap();
    assert_eq!(wire["jitter_us"], serde_json::Value::Null);
    assert_eq!(wire["jitter_unstated"], "tick");
    // A hop that is otherwise stated, so the tick is the one gap.
    h.stages = vec![HopStage::BlackBox {
        min_us: 0,
        max_us: Some(40),
    }];
    let r = resolve_hops(&[h], &core(vec![meets("/ctl/loop", 100)]));
    let HopDelay::Unstated { reason } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(
        reason.contains("the kernel tick that releases `/ctl/loop` (`tick_us`)"),
        "{reason}"
    );
}

#[test]
fn a_timer_publisher_that_states_no_jitter_is_a_gap_never_zero() {
    let mut h = timer_hop(None, &Default::default());
    assert_eq!(h.message.jitter_us, None);
    assert_eq!(
        h.message.jitter_unstated,
        Some(crate::rta::ReleaseUnstated::Jitter)
    );
    // A hop that is otherwise stated, so the jitter is the one gap.
    h.stages = vec![HopStage::BlackBox {
        min_us: 0,
        max_us: Some(40),
    }];
    let r = resolve_hops(&[h], &core(vec![meets("/ctl/loop", 100)]));
    let HopDelay::Unstated { reason } = &r[0].delay else {
        panic!("{:?}", r[0].delay)
    };
    assert!(reason.contains("timer_jitter_ms"), "{reason}");
}
