use super::{
    super::{
        BackendTask, Core, Evidence, IrqSource, LevelPiece, PieceKind, Responses, TailPiece,
        Weakest, analyse, analyse_proved,
        test_support::{core, task},
        verdict_and_claim,
    },
    *,
};

/// A callback a kernel timer releases: its releases are proved (format 5).
fn timer(name: &str, level: usize, rank: usize, c: u64, t: u64, d: u64) -> Task {
    Task {
        tick_released: true,
        ..task(name, level, rank, c, t, d)
    }
}

fn row_of<'a>(rows: &'a [ProvedRow], name: &str) -> &'a ProvedRow {
    rows.iter().find(|r| r.callback == name).expect(name)
}

/// The claim the last round makes for `name`, on the core `analyse` judges.
fn claim_of(c: &Core, name: &str) -> DirectClaim {
    let me = c.tasks.iter().find(|t| t.name == name).expect(name);
    let known: Responses = Responses::new();
    match verdict_and_claim(c, me, &known).1 {
        Claim::Direct(d) => *d,
        other => panic!("{name} is not on the direct path: {other:?}"),
    }
}

/// `hi` above `lo`, and `a` ahead of `b` on `lo`'s level, so every rlm
/// relation is used: a more urgent load, a same-level load ranked ahead and
/// a blocker.
fn plain() -> Core {
    core(vec![
        timer("hi", 0, 0, 2, 10, 10),
        timer("a", 1, 0, 1, 20, 20),
        timer("b", 1, 1, 3, 40, 40),
    ])
}

/// `/n/a` and `/n/b` on the urgent level, `lo` below; `/n`'s tick costs 100
/// µs and is released by `/n/a` alone.
fn ticking() -> Core {
    let mut c = core(vec![
        timer("/n/a", 0, 0, 10, 10_000, 10_000),
        timer("/n/b", 0, 0, 10, 20_000, 20_000),
        timer("lo", 1, 0, 10, 1_000_000, 1_000_000),
    ]);
    c.tail_pieces = vec![LevelPiece {
        level: Some(0),
        piece: TailPiece {
            c_us: Some(100),
            suspension: Some(Suspension::None),
            evidence: Some(Evidence::Measured),
            ..TailPiece::unstated("/n", PieceKind::Tick)
        },
        callbacks: vec!["/n/a".into()],
    }];
    c
}

#[test]
fn a_direct_bound_is_shown_by_rlm() {
    let (verdicts, rows) = analyse_proved(&plain());
    assert_eq!(verdicts, analyse(&plain()), "the verdicts are analyse's");
    for name in ["hi", "a", "b"] {
        let r = row_of(&rows, name);
        assert!(r.bounded, "{r:?}");
        assert_eq!(r.check, ProvedCheck::Answered(Answer::Bounded), "{r:?}");
        assert_eq!(r.cause, None);
    }
    // `a` is blocked by `b` and preempted by `hi`: each term reached rlm.
    let a = claim_of(&plain(), "a");
    assert_eq!(a.found.blocking, 3, "`b`'s C");
    assert_eq!(a.facts.tasks.len(), 1 + 1 + 1, "me, `hi`, the blocker");
    let s = proved_summary(&rows);
    assert!(s.starts_with(PROVED_SUMMARY_HEADER), "{s}");
    assert!(s.contains("fed: 3\nagree: 3\n"), "{s}");
}

// rlm #129 (ros-contract v0.3.69): with tail work the claim is format 4,
// `R` to the end of the callback, and each task's own tail is stated.
#[test]
fn a_tail_piece_is_checked_with_each_tasks_own_tail() {
    let rows = analyse_proved(&ticking()).1;
    for name in ["/n/a", "/n/b", "lo"] {
        let r = row_of(&rows, name);
        assert!(r.bounded, "{r:?}");
        assert_eq!(r.check, ProvedCheck::Answered(Answer::Bounded), "{r:?}");
        assert_eq!(r.cause, None, "{r:?}");
    }
    // `/n/a`'s tick is its own tail, never in its cost.
    let a = claim_of(&ticking(), "/n/a");
    assert_eq!(a.own, 100);
    assert_eq!(a.facts.tasks[0].task.cost, a.c);
    assert_eq!(a.tc.as_ref().map(|t| t.of(0)), Some(100));
    // `lo` meets that tick as a task whose jobs are tails alone: cost 0, its
    // tail the tick, at `/n/a`'s release.
    let lo = claim_of(&ticking(), "lo");
    let tc = lo.tc.as_ref().expect("format 4");
    let ride = (1..lo.facts.tasks.len())
        .find(|&m| tc.of(m) == 100)
        .expect("the tick rides `/n/a`'s release");
    assert_eq!(lo.facts.tasks[ride].task.cost, 0);
    assert_eq!(lo.facts.tasks[ride].task.period, 10_000);
    // Without the tails stated, rlm cannot account for the tail work.
    assert_eq!(
        check_answer(&lo),
        Ok(Answer::Unanalysable(Why::Tail)),
        "format 1 refuses the same core"
    );
}

// The format-4 claim's negative control: a start one earlier than the
// analysis found is not shown.
#[test]
fn a_tail_claim_with_a_start_one_earlier_is_not_shown() {
    let mut d = claim_of(&ticking(), "/n/a");
    assert_eq!(check(&d).0, ProvedCheck::Answered(Answer::Bounded));
    let q = d.found.starts.iter().position(|&s| s > 0).expect("a start");
    d.found.starts[q] -= 1;
    assert_eq!(
        check_all_proved(&d),
        (
            ProvedCheck::Answered(Answer::NotShown),
            Some(ProvedCause::Arithmetic),
            None
        )
    );
    // The tick releases every task, so format 5 changes nothing.
    assert_eq!(check(&d).3, None);
}

// The own-demand rule owner's comparison (2026-12-24): with the callback's
// own released work also charged on each finish, the bound grows by at most
// that work and rlm shows it.
//
// Through `analyse` a positive own always comes with a charged tail (it is a
// tick or a pass's own work), so the claim is format 4 and charges it where
// the analysis does. The claim is turned back into format 1 here, own work
// in the cost and no tail, to reach the comparison.
#[test]
fn own_work_on_the_finish_is_its_own_bucket() {
    let mut d = claim_of(&ticking(), "/n/a");
    assert_eq!(d.own, 100);
    d.tc = None;
    d.facts.tail = Some(false);
    d.facts.tasks[0].task.cost += d.own;
    let (check, cause, r_own) = check_all_proved(&d);
    assert_eq!(check, ProvedCheck::Answered(Answer::NotShown));
    assert_eq!(cause, Some(ProvedCause::OwnDemand));
    let gap = r_own.expect("R' computed") - d.r;
    assert!(gap <= d.own, "R' - R = {gap}");
    assert_eq!(gap, 100, "a lone job's finish moves by its own work");
    // Without the own work, the same terms are shown.
    let mut none = d.clone();
    none.own = 0;
    none.facts.tasks[0].task.cost -= 100;
    assert_eq!(check_answer(&none), Ok(Answer::Bounded));
}

#[test]
fn a_not_shown_bound_with_no_own_work_is_arithmetic() {
    let mut d = claim_of(&plain(), "a");
    d.r -= 1;
    let (check, cause, r_own) = check_all_proved(&d);
    assert_eq!(check, ProvedCheck::Answered(Answer::NotShown));
    assert_eq!(cause, Some(ProvedCause::Arithmetic));
    assert_eq!(r_own, None);
}

fn check_answer(d: &DirectClaim) -> Result<Answer, CheckError> {
    answer(&d.facts, 0, &d.found, Origin::Nominal, d.r)
}

// The agreement test's negative control: a start one earlier than the
// analysis found is not shown.
#[test]
fn a_start_one_earlier_is_not_shown() {
    for name in ["a", "b"] {
        let mut d = claim_of(&plain(), name);
        assert_eq!(check_answer(&d), Ok(Answer::Bounded));
        let q = d.found.starts.iter().position(|&s| s > 0).expect("a start");
        d.found.starts[q] -= 1;
        assert_eq!(check_answer(&d), Ok(Answer::NotShown), "{name}");
    }
}

#[test]
fn the_other_paths_are_not_checked() {
    let mut c = plain();
    c.tasks[2].service = Service::KernelServer { q: 3, p: 40 };
    c.tasks[0].suspension = None;
    let rows = analyse_proved(&c).1;
    assert_eq!(
        row_of(&rows, "b").check,
        ProvedCheck::NotChecked(NOT_CHECKED_KERNEL_SERVER)
    );
    assert_eq!(
        row_of(&rows, "hi").check,
        ProvedCheck::NotChecked(NOT_CHECKED_SUSPENSION)
    );
}

#[test]
fn the_bookkeeping_must_mirror_the_loads_one_for_one() {
    assert_eq!(urgent_of(3, 3, &[0, 2], 2), Some(vec![true, false, true]));
    assert_eq!(urgent_of(0, 0, &[], 0), Some(vec![]));
    // A preempting load with no index: it would be checked as a same-level
    // load, charged only up to the start.
    assert_eq!(urgent_of(3, 3, &[0], 2), None, "an index missing");
    assert_eq!(urgent_of(3, 3, &[0, 1, 2], 2), None, "an index too many");
    assert_eq!(urgent_of(3, 3, &[0, 0], 2), None, "a load named twice");
    assert_eq!(urgent_of(3, 3, &[0, 3], 2), None, "an index out of range");
    assert_eq!(urgent_of(3, 2, &[0], 1), None, "a suspension missing");
}

/// The row of `name` on [`plain`], with its verdict's outcome replaced.
fn row_with_outcome(name: &str, outcome: Outcome) -> ProvedRow {
    let c = plain();
    let me = c.tasks.iter().find(|t| t.name == name).expect(name);
    let (mut v, claim) = verdict_and_claim(&c, me, &Responses::new());
    v.outcome = outcome;
    row(&v, claim)
}

#[test]
fn a_claim_whose_r_is_not_the_verdicts_is_a_mismatch_not_an_agreement() {
    let d = claim_of(&plain(), "a");
    let r = row_with_outcome("a", Outcome::Meets { r_us: d.r + 1 });
    assert_eq!(r.check, ProvedCheck::Answered(Answer::Bounded), "{r:?}");
    assert_eq!(r.cause, Some(ProvedCause::Mismatch), "{r:?}");
    assert_eq!((r.r_us, r.verdict_r_us), (Some(d.r), Some(d.r + 1)));
    let s = proved_summary(&[r]);
    assert!(s.contains("agree: 0\n"), "{s}");
    assert!(
        s.contains("rlm bounded, cause claim R is not the verdict's R: 1\n  a (claim"),
        "{s}"
    );
}

#[test]
fn a_bound_a_later_pass_withdrew_is_reported_apart_from_the_claims_answer() {
    let withdrawn = Outcome::Unbounded { missing: vec![] };
    // rlm shows the claim; the verdict has no bound: neither agreement nor a
    // gap between the two, but a later pass's withdrawal.
    let shown = row_with_outcome("a", withdrawn.clone());
    assert_eq!(shown.check, ProvedCheck::Answered(Answer::Bounded));
    assert_eq!(shown.cause, None);
    // A claim rlm does not show stays a disagreement when the verdict later
    // has no bound (it was counted as agreement).
    let mut not_shown = shown.clone();
    not_shown.callback = "b".into();
    not_shown.check = ProvedCheck::Answered(Answer::NotShown);
    not_shown.cause = Some(ProvedCause::Arithmetic);
    let s = proved_summary(&[shown, not_shown]);
    assert!(s.contains("agree: 0\n"), "{s}");
    assert!(
        s.contains("rlm bounded, bound withdrawn by a later pass: 1\n  a (verdict: unbounded)\n"),
        "{s}"
    );
    assert!(
        s.contains("rlm not_shown, cause arithmetic: 1\n  b (verdict: unbounded)\n"),
        "{s}"
    );
}

// Format 5, 241's ruling of 2026-12-26: a release is proved when it is a
// fact of the image's own configuration, and a claim on a level where (or
// below where) one is not is `unanalysable releases`.
#[test]
fn a_subscription_refuses_its_level_and_no_rate_is_assumed_while_nothing_watches_it() {
    let mut c = plain();
    // `a` is a subscription: another node sets its rate, and no in-image
    // check watches the ceiling of its arrivals.
    c.tasks[1].tick_released = false;
    c.tasks[1].bursts = true;
    let rows = analyse_proved(&c).1;
    // `hi` is more urgent than `a`: its claim does not depend on `a`.
    let hi = row_of(&rows, "hi");
    assert_eq!(hi.check, ProvedCheck::Answered(Answer::Bounded), "{hi:?}");
    // `a` itself, and `b` behind it on the same level, are refused, with no
    // labelled result: nothing it could assume is monitored.
    for name in ["a", "b"] {
        let r = row_of(&rows, name);
        assert_eq!(
            r.check,
            ProvedCheck::Answered(Answer::Unanalysable(Why::Releases)),
            "{r:?}"
        );
        assert_eq!(r.cause, None);
        assert_eq!(r.assuming_monitored_rate, None, "{r:?}");
    }
    let s = proved_summary(&rows);
    assert!(s.contains("agree: 1\n"), "{s}");
    assert!(s.contains("unanalysable: 2\n  releases: 2\n"), "{s}");
    assert!(!s.contains(ASSUMING_MONITORED_RATE), "{s}");
}

// The labelled result, for the day a rate is monitored: the same check with
// the monitored rates (and nothing else) taken as proved.
#[test]
fn a_monitored_rate_is_assumed_only_under_its_label() {
    let mut d = claim_of(&plain(), "b");
    // `a` (the same-level load ahead of `b`) monitored.
    d.releases[1] = ReleaseBasis::Monitored;
    let (stated, cause, _, assumed) = check(&d);
    assert_eq!(
        stated,
        ProvedCheck::Answered(Answer::Unanalysable(Why::Releases))
    );
    assert_eq!(cause, None);
    let assumed = assumed.expect("the labelled result");
    assert_eq!(assumed.check, ProvedCheck::Answered(Answer::Bounded));
    // An unproved rate beside it is not assumed.
    d.releases[0] = ReleaseBasis::Unproved;
    let (_, _, _, assumed) = check(&d);
    assert_eq!(
        assumed.expect("the labelled result").check,
        ProvedCheck::Answered(Answer::Unanalysable(Why::Releases))
    );
    // The summary reports it under the label, never as agreement.
    let mut d = claim_of(&plain(), "b");
    d.releases[1] = ReleaseBasis::Monitored;
    let r = ProvedRow {
        callback: "b".into(),
        outcome: "meets",
        bounded: true,
        verdict_r_us: Some(d.r),
        check: ProvedCheck::Answered(Answer::Unanalysable(Why::Releases)),
        cause: None,
        r_us: Some(d.r),
        r_own_us: None,
        assuming_monitored_rate: check(&d).3,
    };
    let s = proved_summary(&[r]);
    assert!(s.contains("agree: 0\n"), "{s}");
    assert!(
        s.contains(&format!(
            "{ASSUMING_MONITORED_RATE} (not certified): 1 of the rows above refused for their \
             releases\n  agree: 1\n    b\n"
        )),
        "{s}"
    );
}

#[test]
fn an_interrupt_with_only_a_stated_rate_refuses_every_claim_on_its_core() {
    let mut c = plain();
    c.interrupts = Some(vec![IrqSource {
        name: "eth-rx".into(),
        c_us: 1,
        evidence: Evidence::Measured,
        arrival: Some(Arrival {
            period_us: 1_000,
            jitter_us: 0,
        }),
    }]);
    let rows = analyse_proved(&c).1;
    for name in ["hi", "a", "b"] {
        let r = row_of(&rows, name);
        assert_eq!(
            r.check,
            ProvedCheck::Answered(Answer::Unanalysable(Why::Releases)),
            "{r:?}"
        );
        assert_eq!(r.assuming_monitored_rate, None, "{r:?}");
    }
}

#[test]
fn periodic_backend_work_is_proved_and_per_message_work_is_not() {
    for (periodic, want) in [
        (true, Answer::Bounded),
        (false, Answer::Unanalysable(Why::Releases)),
    ] {
        let mut c = plain();
        c.backend = Some(vec![BackendTask {
            name: "zpico_exec".into(),
            level: 0,
            c_us: 1,
            evidence: Evidence::Measured,
            run: None,
            source: Weakest::Unnamed,
            arrival: Arrival {
                period_us: 1_000,
                jitter_us: 0,
            },
            periodic,
        }]);
        let rows = analyse_proved(&c).1;
        let hi = row_of(&rows, "hi");
        assert_eq!(
            hi.check,
            ProvedCheck::Answered(want),
            "periodic = {periodic}"
        );
        assert_eq!(hi.assuming_monitored_rate, None);
    }
}

#[test]
fn a_service_request_is_unproved() {
    let mut c = plain();
    // `a` is neither timer- nor message-released (a service server).
    c.tasks[1].tick_released = false;
    let rows = analyse_proved(&c).1;
    let a = row_of(&rows, "a");
    assert_eq!(
        a.check,
        ProvedCheck::Answered(Answer::Unanalysable(Why::Releases)),
        "{a:?}"
    );
    assert_eq!(a.assuming_monitored_rate, None);
}
