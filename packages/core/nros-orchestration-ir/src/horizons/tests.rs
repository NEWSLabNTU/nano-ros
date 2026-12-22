use super::*;
use crate::{
    callback_record::{CallbackKind, ReleaseSource, Rule},
    rta::{Evidence, Verdict},
};

fn record(callback: &str, release: ReleaseKind, period_us: u64) -> CallbackRecord {
    CallbackRecord {
        exec_refused: None,
        suspension: None,
        callback: callback.into(),
        node: "/n".into(),
        kind: if release == ReleaseKind::Periodic {
            CallbackKind::Timer
        } else {
            CallbackKind::Subscription
        },
        rule: Rule::S1R1,
        release_rule: None,
        release,
        source: ReleaseSource::TimerRate,
        reason: None,
        period_us: Some(period_us),
        jitter_us: Some(0),
        deadline_us: Some(period_us),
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

fn verdict(callback: &str, outcome: Outcome) -> Verdict {
    Verdict {
        callback: callback.into(),
        rule: "S7.R1",
        outcome,
        evidence: Evidence::Measured,
        gaps: vec![],
        findings: vec![],
        runs: vec![],
        weakest: None,
    }
}

/// A 100 ms timer (R 4 ms) and a subscription (R 30 ms).
fn image() -> (Vec<CallbackRecord>, Vec<CoreVerdicts>) {
    (
        vec![
            record("/n/tick", ReleaseKind::Periodic, 100_000),
            record("/n/scan", ReleaseKind::Sporadic, 50_000),
        ],
        vec![CoreVerdicts {
            core: Some(0),
            verdicts: vec![
                verdict("/n/tick", Outcome::Meets { r_us: 4_000 }),
                verdict("/n/scan", Outcome::Meets { r_us: 30_000 }),
            ],
            backend: Vec::new(),
        }],
    )
}

fn facts() -> StartupFacts {
    StartupFacts {
        session_us: Some(200_000),
        discovery_us: Some(500_000),
        lifecycle_activation_us: Some(10_000),
    }
}

fn dims(h: &Horizon) -> Vec<&'static str> {
    h.missing()
        .into_iter()
        .filter_map(|(_, f)| match f {
            Fact::Unstated { dim, .. } => Some(*dim),
            _ => None,
        })
        .collect()
}

/// The start-up horizon adds the session, discovery and the latest first
/// covered completion: a timer's first fire is one period after start, so
/// its 100 ms plus 4 ms beats the subscription's 30 ms. Activation counts
/// only with a managed node.
#[test]
fn startup_is_session_discovery_and_the_latest_first_completion() {
    let (recs, cores) = image();
    let h = startup(&facts(), &[], &recs, &cores);
    assert_eq!(h.us(), Some(200_000 + 500_000 + 104_000), "{h:?}");
    let h = startup(&facts(), &["/managed".into()], &recs, &cores);
    assert_eq!(h.us(), Some(200_000 + 500_000 + 10_000 + 104_000));
}

/// Each unstated start-up fact is a gap of the `startup` dimension; the
/// activation is asked for only when the image has a managed node.
#[test]
fn an_unstated_startup_fact_is_a_gap() {
    let (recs, cores) = image();
    let none = StartupFacts::default();
    let h = startup(&none, &[], &recs, &cores);
    assert_eq!(h.us(), None);
    assert_eq!(dims(&h), ["startup", "startup"]);
    let h = startup(&none, &["/managed".into()], &recs, &cores);
    assert_eq!(dims(&h), ["startup", "startup", "startup"]);
}

/// A callback without a bounded verdict leaves the horizon unbounded,
/// naming it: never the maximum over the bounded ones.
#[test]
fn an_unbounded_callback_leaves_the_horizon_unbounded() {
    let (recs, mut cores) = image();
    cores[0].verdicts[1].outcome = Outcome::Unbounded {
        missing: vec![crate::rta::Gap {
            dim: "release",
            reason: "no rate".into(),
        }],
    };
    let h = startup(&facts(), &[], &recs, &cores);
    assert_eq!(h.us(), None);
    match h.missing()[0].1 {
        Fact::Unbounded { subject, .. } => assert_eq!(subject, "/n/scan"),
        f => panic!("{f:?}"),
    }
}

/// A switch takes at most the longest spin period plus the callback running
/// at the request (the largest R), then the later of the old mode's drain
/// (its largest R) and the new mode's first covered completion.
#[test]
fn a_mode_change_is_the_switch_then_the_later_of_drain_and_first_completion() {
    let (recs, cores) = image();
    let sched = [
        ("rt".to_string(), Some(10_000)),
        ("bg".to_string(), Some(50_000)),
    ];
    let h = mode_change("degraded", &sched, &recs, &cores);
    assert_eq!(h.mode.as_deref(), Some("degraded"));
    // Running 30 ms, then drain 30 ms < first completion 104 ms.
    assert_eq!(h.us(), Some(50_000 + 30_000 + 104_000), "{h:?}");

    // A sched task with no period leaves the switch unbounded.
    let sched = [("rt".to_string(), None)];
    let h = mode_change("degraded", &sched, &recs, &cores);
    assert_eq!(dims(&h), ["mode-change"]);
}

/// With only input-released callbacks the drain can be the later side.
#[test]
fn the_drain_wins_when_it_is_later() {
    let recs = vec![record("/n/scan", ReleaseKind::Sporadic, 50_000)];
    let cores = vec![CoreVerdicts {
        core: Some(0),
        verdicts: vec![verdict("/n/scan", Outcome::Meets { r_us: 30_000 })],
        backend: Vec::new(),
    }];
    let h = mode_change("m", &[("rt".to_string(), Some(10_000))], &recs, &cores);
    assert_eq!(h.us(), Some(10_000 + 30_000 + 30_000));
}

/// A callback that runs once has no verdict by design: neither horizon
/// counts it, so start-up work beside a timer leaves both bounded.
#[test]
fn a_callback_that_runs_once_is_out_of_both_horizons() {
    let (mut recs, cores) = image();
    recs.push(record("/n/init", ReleaseKind::OneShot, 0));
    let h = startup(&facts(), &[], &recs, &cores);
    assert_eq!(h.us(), Some(200_000 + 500_000 + 104_000), "{h:?}");
    let h = mode_change("m", &[("rt".to_string(), Some(10_000))], &recs, &cores);
    assert!(h.us().is_some(), "{h:?}");
}

/// Any other callback without a verdict is named, never skipped.
#[test]
fn a_callback_with_no_verdict_is_named() {
    let (mut recs, cores) = image();
    recs.push(record("/n/unplaced", ReleaseKind::Sporadic, 10_000));
    let h = startup(&facts(), &[], &recs, &cores);
    match h.missing()[0].1 {
        Fact::Unbounded { subject, why } => {
            assert_eq!(subject, "/n/unplaced");
            assert!(why.contains("no verdict"), "{why}");
        }
        f => panic!("{f:?}"),
    }
}
