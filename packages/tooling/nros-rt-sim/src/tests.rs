use std::collections::BTreeMap;

use super::*;
use nros_orchestration_ir::rta::{
    self, Arrival, Core, LockProtocol, LockUse, RmwLock, STREAM, Term, TermEvidence,
    test_support::{core, task},
};
use proptest::prelude::*;

fn stated(us: u64) -> Option<Term> {
    Some(Term {
        us,
        evidence: TermEvidence::Stated,
    })
}

fn bound(core: &Core, name: &str) -> u64 {
    let v = rta::analyse(core);
    let v = v.iter().find(|v| v.callback == name).expect("a verdict");
    oracle::claimed_us(v).unwrap_or_else(|| panic!("no bound for {name}: {v:?}"))
}

fn critical(core: &Core, horizon_us: u64) -> Trace {
    simulate(
        core,
        &Scenario {
            horizon_us,
            choices: BTreeMap::new(),
        },
    )
    .expect("modelled")
}

#[test]
fn one_callback_alone_responds_in_its_c() {
    let c = core(vec![task("a", 0, 0, 3, 10, 10)]);
    let t = critical(&c, 100);
    assert_eq!(t.max_response_us("a"), Some(3));
    assert_eq!(bound(&c, "a"), 3);
}

#[test]
fn a_more_urgent_level_preempts_and_the_critical_instant_reaches_the_bound() {
    // Classic RTA: hi (C 1, T 4) above lo (C 2, T 10): R_lo = 3.
    let c = core(vec![task("hi", 0, 0, 1, 4, 4), task("lo", 1, 0, 2, 10, 10)]);
    let t = critical(&c, 40);
    assert_eq!(t.max_response_us("lo"), Some(3));
    assert_eq!(bound(&c, "lo"), 3);
}

#[test]
fn a_level_runs_to_completion_by_rank_so_an_urgent_rank_waits_for_a_started_one() {
    // Same level, `fast` ranked first; `slow` starts at 0 because `fast` is
    // released at 1: `fast` waits for `slow` to finish (blocking).
    let c = core(vec![
        task("fast", 0, 0, 1, 10, 10),
        task("slow", 0, 1, 5, 10, 10),
    ]);
    let mut ch = BTreeMap::new();
    ch.insert(
        "fast".to_string(),
        Choices {
            phase_us: 1,
            ..Choices::default()
        },
    );
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 10,
            choices: ch,
        },
    )
    .unwrap();
    // Released at 1, starts at 5, finishes at 6: R = 5.
    assert_eq!(t.max_response_us("fast"), Some(5));
    assert!(bound(&c, "fast") >= 5);
}

#[test]
fn np_with_keeps_an_urgent_callback_from_preempting_the_one_it_names() {
    let mut hi = task("hi", 0, 0, 1, 10, 10);
    hi.np_with = vec!["lo".into()];
    let c = core(vec![hi, task("lo", 1, 0, 4, 20, 20)]);
    let mut ch = BTreeMap::new();
    ch.insert(
        "hi".to_string(),
        Choices {
            phase_us: 1,
            ..Choices::default()
        },
    );
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 10,
            choices: ch,
        },
    )
    .unwrap();
    // `lo` runs 0..4 unpreempted; `hi` released at 1 runs 4..5: R = 4.
    assert_eq!(t.max_response_us("hi"), Some(4));
    assert!(bound(&c, "hi") >= 4);
}

#[test]
fn a_tick_released_job_is_made_ready_at_the_next_tick_and_measured_from_its_nominal_release() {
    let mut a = task("a", 0, 0, 1, 10, 10);
    a.tick_released = true;
    let mut c = core(vec![a]);
    c.overheads.tick = stated(4);
    c.overheads.tick_handler = stated(0);
    let mut ch = BTreeMap::new();
    ch.insert(
        "a".to_string(),
        Choices {
            phase_us: 1,
            ..Choices::default()
        },
    );
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 10,
            choices: ch,
        },
    )
    .unwrap();
    // Nominal 1, ready at the tick 4, done at 5: R = 4 = C + one tick - 1.
    assert_eq!(t.max_response_us("a"), Some(4));
    assert!(bound(&c, "a") >= 4);
}

#[test]
fn kernel_overheads_are_paid_per_job_and_per_preemption() {
    let mut c = core(vec![
        task("hi", 0, 0, 1, 10, 10),
        task("lo", 1, 0, 2, 40, 40),
    ]);
    c.overheads.release = stated(1);
    c.overheads.scheduling = stated(1);
    c.overheads.context_switch = stated(1);
    c.overheads.crpd = stated(1);
    let mut ch = BTreeMap::new();
    ch.insert(
        "hi".to_string(),
        Choices {
            phase_us: 1,
            ..Choices::default()
        },
    );
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 20,
            choices: ch,
        },
    )
    .unwrap();
    let observed = t.max_response_us("lo").unwrap();
    assert!(
        observed <= bound(&c, "lo"),
        "{observed} > {}",
        bound(&c, "lo")
    );
}

#[test]
fn what_the_simulator_does_not_model_is_refused_by_name() {
    let mut a = task("a", 0, 0, 1, 10, 10);
    a.suspension = None;
    let e = simulate(&core(vec![a]), &Scenario::default()).unwrap_err();
    assert!(e.0.contains("suspension"), "{e}");
}

// GitHub #7449 -- one dispatch of a subscription takes every message that
// waits. Three of `l`, late enough to arrive together, run ahead of the urgent
// `h`: 13, where one of them would give 5. The analysis claims no bound for it.
#[test]
fn a_burst_holds_up_an_urgent_callback_and_no_bound_is_claimed() {
    let mut l = task("l", 0, 1, 4, 20, 100);
    l.arrival = Some(Arrival {
        period_us: 20,
        jitter_us: 40,
    });
    l.bursts = true;
    let c = core(vec![task("h", 0, 0, 1, 100, 100), l]);
    let at = |phase_us, delay_us: Vec<u64>| Choices {
        phase_us,
        delay_us,
        ..Choices::default()
    };
    let s = Scenario {
        horizon_us: 60,
        choices: BTreeMap::from([
            ("l".to_string(), at(0, vec![40, 20, 0])),
            ("h".to_string(), at(41, vec![])),
        ]),
    };
    let t = simulate(&c, &s).unwrap();
    assert_eq!(
        t.max_response_us("h"),
        Some(12),
        "due 1 after the first starts"
    );
    let v = rta::analyse(&c);
    assert!(oracle::soundness(&v, &t).is_empty(), "{v:?}");
    assert!(v.iter().all(|v| oracle::claimed_us(v).is_none()), "{v:?}");
}

// GitHub #7428 -- an urgent timer due just after the front of a pass waits
// for the rest of it, however urgent: three less urgent callbacks of 4 run
// first, then it.
#[test]
fn a_timer_due_mid_pass_waits_for_the_rest_of_the_pass_and_its_bound_holds() {
    let mut h = task("h", 0, 0, 1, 100, 100);
    h.extra_pass = true;
    let mut tasks = vec![h];
    for (i, n) in ["a", "b", "c"].into_iter().enumerate() {
        tasks.push(task(n, 0, 1 + i, 4, 100, 100));
    }
    let c = core(tasks);
    let s = Scenario {
        horizon_us: 100,
        choices: BTreeMap::from([(
            "h".to_string(),
            Choices {
                phase_us: 1,
                ..Choices::default()
            },
        )]),
    };
    let t = simulate(&c, &s).unwrap();
    assert_eq!(t.max_response_us("h"), Some(12));
    let v = rta::analyse(&c);
    assert!(oracle::soundness(&v, &t).is_empty());
    assert_eq!(bound(&c, "h"), 13);
    // GitHub #7475 -- the passes before `h`, as the trace reports them: none of
    // its own jobs before it, and each callback behind it started once.
    assert_eq!(
        t.passes_before("h", 0, &[], &["a", "b", "c"]),
        Some((0, 1, 1))
    );
    assert_eq!(t.jobs["h"][0].start_us, 12);
}

#[test]
fn the_soundness_oracle_catches_a_bound_one_microsecond_too_small() {
    // The negative control: an analysis that under-claimed by one is found
    // at the critical instant, so a green search means something.
    let c = core(vec![task("hi", 0, 0, 1, 4, 4), task("lo", 1, 0, 2, 10, 10)]);
    let mut v = rta::analyse(&c);
    for v in &mut v {
        if let rta::Outcome::Meets { r_us } = &mut v.outcome {
            *r_us -= 1;
        }
    }
    let t = critical(&c, 40);
    let bad = oracle::soundness(&v, &t);
    assert_eq!(bad.len(), 2, "{bad:?}");
    assert!(oracle::fitness_permille(&v, &t) > 1000);
}

fn lock(
    name: &str,
    protocol: Option<LockProtocol>,
    nests: Option<bool>,
    users: &[(&str, u64)],
) -> RmwLock {
    RmwLock {
        name: name.into(),
        protocol,
        io: false,
        nests,
        evidence: nros_orchestration_ir::evidence::Evidence::Measured,
        users: users
            .iter()
            .map(|&(h, cs)| LockUse {
                holder: h.into(),
                cs_us: cs,
            })
            .collect(),
    }
}

#[test]
fn a_less_urgent_holder_blocks_an_urgent_job_for_its_section_under_inheritance() {
    // `lo` holds L for 3 from 0; `hi`, released at 1, needs L at its start:
    // it waits until 3, then runs 3..4: R = 3 = C + the section left.
    let mut c = core(vec![
        task("hi", 0, 0, 1, 20, 20),
        task("lo", 1, 0, 4, 40, 40),
    ]);
    c.rmw_locks = Some(vec![lock(
        "l",
        Some(LockProtocol::Inheritance),
        Some(false),
        &[("hi", 1), ("lo", 3)],
    )]);
    let mut ch = BTreeMap::new();
    ch.insert(
        "hi".to_string(),
        Choices {
            phase_us: 1,
            ..Choices::default()
        },
    );
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 20,
            choices: ch,
        },
    )
    .unwrap();
    assert_eq!(t.max_response_us("hi"), Some(3));
    assert!(!t.deadlocked);
    assert!(bound(&c, "hi") >= 3, "{}", bound(&c, "hi"));
}

#[test]
fn inheritance_lifts_the_holder_above_a_middle_level_so_it_cannot_starve_it() {
    // Mars Pathfinder's shape: `lo` holds L, `hi` waits on it, and `mid`
    // (between them, no lock) is released meanwhile. With inheritance `lo`
    // runs at `hi`'s level, so `mid` does not delay `hi`.
    let mut c = core(vec![
        task("hi", 0, 0, 1, 50, 50),
        task("mid", 1, 0, 10, 50, 50),
        task("lo", 2, 0, 4, 100, 100),
    ]);
    c.rmw_locks = Some(vec![lock(
        "l",
        Some(LockProtocol::Inheritance),
        Some(false),
        &[("hi", 1), ("lo", 3)],
    )]);
    let mut ch = BTreeMap::new();
    for (n, p) in [("hi", 1), ("mid", 2)] {
        ch.insert(
            n.to_string(),
            Choices {
                phase_us: p,
                ..Choices::default()
            },
        );
    }
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 50,
            choices: ch.clone(),
        },
    )
    .unwrap();
    assert_eq!(t.max_response_us("hi"), Some(3));
    // Without a protocol, `mid` gets in: `hi` waits for all of it.
    c.rmw_locks = Some(vec![lock("l", None, Some(false), &[("hi", 1), ("lo", 3)])]);
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 50,
            choices: ch,
        },
    )
    .unwrap();
    assert_eq!(t.max_response_us("hi"), Some(13));
}

// ── Was finding F1 (GitHub #6883, the first the search made): a lock's
// blocking omitted the holder's resume on a non-zero kernel. The urgent job
// runs its own release, finds the lock held and blocks; the holder,
// preempted inside its section, resumes (a decision, a switch back and its
// cache reload) before it can finish the section and release. rta now
// charges each section with that hand-off, so this is a plain seed. ──
#[test]
fn lock_blocking_charges_the_holders_resume_on_a_non_zero_kernel() {
    let c = {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 30, 30),
            task("lo", 1, 0, 2, 60, 60),
        ]);
        for o in [
            &mut c.overheads.release,
            &mut c.overheads.scheduling,
            &mut c.overheads.context_switch,
            &mut c.overheads.crpd,
        ] {
            *o = stated(2);
        }
        c.rmw_locks = Some(vec![lock(
            "l",
            Some(LockProtocol::Inheritance),
            Some(false),
            &[("hi", 1), ("lo", 2)],
        )]);
        c
    };
    // `lo` starts at 0 (6 of kernel, then its section from 6 to 8); `hi`
    // arrives at 7, inside it.
    let mut ch = BTreeMap::new();
    ch.insert(
        "hi".to_string(),
        Choices {
            phase_us: 7,
            ..Choices::default()
        },
    );
    let t = simulate(
        &c,
        &Scenario {
            horizon_us: 30,
            choices: ch,
        },
    )
    .unwrap();
    let v = rta::analyse(&c);
    // hi: its own 6 of kernel and 1 of body (7), the holder's resume (6)
    // and the section left (1): 14, within the bound.
    assert_eq!(t.max_response_us("hi"), Some(14));
    assert!(oracle::soundness(&v, &t).is_empty());
    assert!(bound(&c, "hi") >= 14, "{}", bound(&c, "hi"));
}

// ── Was finding F2 (GitHub #6884, 118's seed (ii)): `hi` waits on A, held
// by `mid`, which inside A waits on B, held by `lo`. B has no holder at
// `hi`'s level, so `lo`'s section is in no term of `hi`'s bound, yet `hi`
// waits for it (observed 6, A's own section gives 5). rta now asks the lock
// to state the premise that makes its own sections enough: unstated is a
// missing fact, stated nesting is refused, and stated absence is charged.
// A zero kernel: this is not F1. ──
fn nested_chain(a_nests: Option<bool>) -> Core {
    let mut c = core(vec![
        task("hi", 0, 0, 1, 100, 100),
        task("mid", 1, 0, 4, 100, 100),
        task("lo", 2, 0, 3, 100, 100),
    ]);
    c.rmw_locks = Some(vec![
        lock(
            "a",
            Some(LockProtocol::Inheritance),
            a_nests,
            &[("hi", 1), ("mid", 4)],
        ),
        lock(
            "b",
            Some(LockProtocol::Inheritance),
            // Unstated: the simulator keeps every section of a job apart
            // once any of its locks is stated not to nest, so stating B
            // would hide the chain whatever A says.
            None,
            &[("mid", 2), ("lo", 3)],
        ),
    ]);
    c
}

/// `lo` takes B at 0; `mid` (1) takes A, then B inside it if it may; `hi`
/// (2) needs A.
fn nested_chain_run(c: &Core) -> Trace {
    let mut ch = BTreeMap::new();
    ch.insert(
        "mid".to_string(),
        Choices {
            phase_us: 1,
            nest: true,
            ..Choices::default()
        },
    );
    ch.insert(
        "hi".to_string(),
        Choices {
            phase_us: 2,
            ..Choices::default()
        },
    );
    simulate(
        c,
        &Scenario {
            horizon_us: 100,
            choices: ch,
        },
    )
    .unwrap()
}

#[test]
fn a_nested_chain_unstated_or_stated_to_nest_claims_no_bound_the_run_could_exceed() {
    for nests in [None, Some(true)] {
        let c = nested_chain(nests);
        let t = nested_chain_run(&c);
        assert!(!t.deadlocked);
        // The chain forms: hi waits for mid's A (4) and lo's B left (1).
        assert_eq!(t.max_response_us("hi"), Some(6));
        let v = rta::analyse(&c);
        let hi = v.iter().find(|v| v.callback == "hi").unwrap();
        assert_eq!(oracle::claimed_us(hi), None, "{nests:?}: {:?}", hi.outcome);
        match nests {
            None => assert!(
                matches!(&hi.outcome, rta::Outcome::Unbounded { missing }
                    if missing.iter().any(|g| g.dim == "rmw-locks"
                        && g.reason.contains("`a`") && g.reason.contains("`nests`"))),
                "{:?}",
                hi.outcome
            ),
            _ => assert!(
                matches!(&hi.outcome, rta::Outcome::Refused { construct, .. }
                    if construct.contains("`a`")),
                "{:?}",
                hi.outcome
            ),
        }
    }
}

#[test]
fn a_lock_stated_not_to_nest_is_never_nested_under_and_its_bound_holds() {
    let c = nested_chain(Some(false));
    let t = nested_chain_run(&c);
    assert!(!t.deadlocked);
    // `mid` asked to nest and may not: B would come after A, and A's
    // section fills `mid`'s C, so B is never taken. `mid` (1) runs A to 5
    // at `hi`'s priority; `hi` (2) runs 5..6.
    assert_eq!(t.max_response_us("hi"), Some(4));
    assert!(oracle::soundness(&rta::analyse(&c), &t).is_empty());
    assert_eq!(bound(&c, "hi"), 5);
}

// ── DP6: the multi-job level-i busy period (Davis, Burns, Bril and Lukkien
// 2007; Bril et al. 2009). Non-preemptive work inside one level: the worst
// response of a less urgent rank is not always its first job's. Davis et
// al.'s CAN example, times x2: three messages on one bus (one level, run to
// completion), A (C 2, T 5), B (C 2, T 7), C (C 2, T 7). ──
#[test]
fn the_multi_job_busy_period_seed_holds_against_the_analysis() {
    let c = core(vec![
        task("a", 0, 0, 2, 5, 5),
        task("b", 0, 1, 2, 7, 7),
        task("c", 0, 2, 2, 7, 7),
    ]);
    let v = rta::analyse(&c);
    // Exhaust the phases: every combination of first releases in [0, T).
    let mut worst = 0;
    for pa in 0..5 {
        for pb in 0..7 {
            for pc in 0..7 {
                let mut ch = BTreeMap::new();
                for (n, p) in [("a", pa), ("b", pb), ("c", pc)] {
                    ch.insert(
                        n.to_string(),
                        Choices {
                            phase_us: p,
                            ..Choices::default()
                        },
                    );
                }
                let t = simulate(
                    &c,
                    &Scenario {
                        horizon_us: 140,
                        choices: ch,
                    },
                )
                .unwrap();
                assert!(
                    oracle::soundness(&v, &t).is_empty(),
                    "{:?}",
                    oracle::soundness(&v, &t)
                );
                worst = worst.max(t.max_response_us("c").unwrap_or(0));
            }
        }
    }
    // The analysis must cover the worst over every phase, not only the first
    // job at the critical instant.
    assert!(bound(&c, "c") >= worst, "{} < {worst}", bound(&c, "c"));
}

// ── D13's search: random small cores, adversarial phases, delays and
// execution times. Any run above a claimed bound is a soundness finding,
// which proptest shrinks to a minimal core and scenario. ──

fn arb_core() -> impl Strategy<Value = Core> {
    let one = (
        0usize..3,
        0usize..3,
        1u64..6,
        4u64..30,
        // Late enough, sometimes, for its messages to wait together.
        prop_oneof![3 => 0u64..4, 1 => 0u64..40],
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        // A second publisher of the callback before it, when that is one.
        proptest::bool::weighted(0.25),
    );
    (proptest::collection::vec(one, 1..5), 0u64..3, 0u64..3).prop_map(|(ts, ovh, tick)| {
        let streams: Vec<bool> = ts.iter().map(|t| t.8).collect();
        let mut tasks: Vec<Task> = ts
            .into_iter()
            .enumerate()
            .map(
                |(i, (level, rank, c, t, j, tick_rel, front_only, bursts, _))| {
                    let mut x = task(&format!("t{i}"), level, rank, c, t, t * 4);
                    x.arrival = Some(Arrival {
                        period_us: t,
                        jitter_us: j,
                    });
                    x.tick_released = tick_rel && tick > 0;
                    x.extra_pass = front_only;
                    x.bursts = bursts;
                    x
                },
            )
            .collect();
        // GitHub #7449 -- two publishers of one topic: the same callback, so
        // the same place, cost and dispatch, with arrivals of its own.
        for i in 1..tasks.len() {
            let first = tasks[i - 1].clone();
            if streams[i] && first.bursts && !first.name.contains(STREAM) {
                let x = &mut tasks[i];
                x.name = format!("{}{STREAM}1", first.name);
                (x.level, x.rank, x.c_us) = (first.level, first.rank, first.c_us);
                (x.bursts, x.extra_pass) = (true, first.extra_pass);
                x.tick_released = first.tick_released;
            }
        }
        let mut c = core(tasks);
        c.overheads.release = stated(ovh);
        c.overheads.scheduling = stated(ovh);
        c.overheads.context_switch = stated(ovh);
        c.overheads.crpd = stated(ovh);
        if tick > 0 {
            c.overheads.tick = stated(tick * 3);
            c.overheads.tick_handler = stated(0);
        }
        c
    })
}

fn arb_choices() -> impl Strategy<Value = Choices> {
    (
        0u64..30,
        proptest::collection::vec(0u64..5, 0..4),
        proptest::collection::vec(0u16..=1000, 0..4),
        proptest::collection::vec((0u16..=1000, 0u16..=1000), 0..4),
        any::<bool>(),
    )
        .prop_map(
            |(phase_us, delay_us, exec_permille, sections, nest)| Choices {
                phase_us,
                delay_us,
                exec_permille,
                sections: sections
                    .into_iter()
                    .map(|(offset_permille, len_permille)| Section {
                        offset_permille,
                        len_permille,
                    })
                    .collect(),
                nest,
            },
        )
}

/// Up to two locks over the core's callbacks, each holder's section no
/// longer than its C, under either protocol and any nesting premise.
/// Per lock: under a ceiling, its `nests` premise, and its (holder index,
/// section) uses.
type LockSpec = (bool, Option<bool>, Vec<(usize, u64)>);

fn with_locks(c: Core, spec: Vec<LockSpec>) -> Core {
    let mut c = c;
    let n = c.tasks.len();
    let locks = spec
        .into_iter()
        .enumerate()
        .map(|(i, (ceiling, nests, users))| {
            let mut seen = std::collections::BTreeSet::new();
            let users: Vec<(String, u64)> = users
                .into_iter()
                .filter(|(t, _)| seen.insert(t % n))
                .map(|(t, cs)| {
                    let t = &c.tasks[t % n];
                    (t.name.clone(), cs.min(t.c_us.unwrap_or(0)))
                })
                .collect();
            let users: Vec<(&str, u64)> = users.iter().map(|(h, cs)| (h.as_str(), *cs)).collect();
            lock(
                &format!("l{i}"),
                Some(if ceiling {
                    LockProtocol::Ceiling
                } else {
                    LockProtocol::Inheritance
                }),
                nests,
                &users,
            )
        })
        .collect();
    c.rmw_locks = Some(locks);
    c
}

/// The search's inputs: a core, up to two locks over it (with each lock's
/// `nests` premise), and each entity's adversarial choices.
fn arb_case() -> impl Strategy<Value = (Core, Vec<LockSpec>, Vec<Choices>)> {
    (
        arb_core(),
        proptest::collection::vec(
            (
                any::<bool>(),
                proptest::option::of(any::<bool>()),
                proptest::collection::vec((0usize..5, 0u64..6), 0..4),
            ),
            0..3,
        ),
        proptest::collection::vec(arb_choices(), 5),
    )
}

/// One search case: no run within the model exceeds a bound the analysis
/// claims for it.
fn no_run_exceeds_a_claimed_bound(
    (c, locks, ch): (Core, Vec<LockSpec>, Vec<Choices>),
) -> Result<(), TestCaseError> {
    let c = with_locks(c, locks);
    let choices = c
        .tasks
        .iter()
        .zip(ch)
        .map(|(t, ch)| (t.name.clone(), ch))
        .collect();
    let s = Scenario {
        horizon_us: 400,
        choices,
    };
    let v = rta::analyse(&c);
    // Not vacuous: a case where the analysis claims no bound checks
    // nothing, so it is rejected, and proptest fails the run when too
    // many are.
    prop_assume!(v.iter().any(|v| oracle::claimed_us(v).is_some()));
    let t = simulate(&c, &s).expect("modelled");
    prop_assume!(!t.deadlocked);
    let bad = oracle::soundness(&v, &t);
    prop_assert!(
        bad.is_empty(),
        "unsound: {:?}\ncore: {:?}\nscenario: {:?}",
        bad,
        c,
        s
    );
    Ok(())
}

// The search, sized for a hosted unit-test lane: 1000 cases. Since the
// analysis refuses an overloaded core before it iterates (GitHub #6923), a
// case takes well under a millisecond: 0.4 to 0.5 s for the 1000 in a debug
// build with two test threads, measured 2026-12-17. About a quarter of the
// generated cases claim no bound and are rejected, so the reject budget is
// raised past proptest's default of 1024.
proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1000,
        max_global_rejects: 4096,
        ..ProptestConfig::default()
    })]
    #[test]
    fn no_run_exceeds_a_bound_the_analysis_claims(case in arb_case()) {
        no_run_exceeds_a_claimed_bound(case)?;
    }
}

// The long search: the same check over 10000 cases. It runs nightly in
// `host-tests.yml`'s `just test-ignored` step (cron 0 3), under its own
// nextest budget in `.config/nextest.toml`. Locally:
// `cargo test -p nros-rt-sim -- --ignored`. About 4 s in a debug build with
// two test threads, measured 2026-12-17.
proptest! {
    #![proptest_config(ProptestConfig {
        cases: 10000,
        max_global_rejects: 16384,
        ..ProptestConfig::default()
    })]
    #[test]
    #[ignore = "the long search: 10000 cases; runs nightly, or with --ignored"]
    fn no_run_exceeds_a_bound_the_analysis_claims_long_search(case in arb_case()) {
        no_run_exceeds_a_claimed_bound(case)?;
    }
}

// ── #6942's seed, from the long search: a more urgent job that blocks on a
// lock a less urgent holder took pays two switches to hand the lock over,
// and that time is inside the holder's window too. `t1` (level 0) and `t0`
// (level 1) share an inheritance lock; `t0` holds it for 2 of its 5. ──
fn handoff_core(t1_period: u64) -> Core {
    let mut c = core(vec![
        task("t0", 1, 0, 5, 13, 52),
        task("t1", 0, 0, 1, t1_period, t1_period * 4),
    ]);
    c.overheads.release = stated(1);
    c.overheads.scheduling = stated(1);
    c.overheads.context_switch = stated(1);
    c.overheads.crpd = stated(1);
    c.rmw_locks = Some(vec![lock(
        "l0",
        Some(LockProtocol::Inheritance),
        None,
        &[("t1", 1), ("t0", 2)],
    )]);
    c
}

#[test]
fn a_holder_is_charged_the_hand_offs_of_the_jobs_that_block_on_it() {
    // The shrunk case: `t0` reaches 20 µs, past the 17 the analysis claimed
    // when the hand-offs were charged to `t1` alone. Charged to every level
    // below `t1` as well, `t0`'s load passes 1 and no bound is claimed.
    let c = handoff_core(19);
    let t = critical(&c, 400);
    assert_eq!(t.max_response_us("t0"), Some(20));
    let v = rta::analyse(&c);
    assert!(
        oracle::soundness(&v, &t).is_empty(),
        "{:?}",
        oracle::soundness(&v, &t)
    );
    // Slower `t1`: a bound is claimed, and no phase of either exceeds it.
    let c = handoff_core(40);
    let v = rta::analyse(&c);
    let b = bound(&c, "t0");
    let mut worst = 0;
    for p0 in 0..13 {
        for p1 in 0..40 {
            let mut ch = BTreeMap::new();
            for (n, p) in [("t0", p0), ("t1", p1)] {
                ch.insert(
                    n.to_string(),
                    Choices {
                        phase_us: p,
                        ..Choices::default()
                    },
                );
            }
            let t = simulate(
                &c,
                &Scenario {
                    horizon_us: 520,
                    choices: ch,
                },
            )
            .unwrap();
            assert!(
                oracle::soundness(&v, &t).is_empty(),
                "{:?}",
                oracle::soundness(&v, &t)
            );
            worst = worst.max(t.max_response_us("t0").unwrap_or(0));
        }
    }
    assert!(b >= worst, "{b} < {worst}");
}

// ── Oracle 2, honest gaps: a fact the analysis was not given must not be
// silently read as zero. Drop one overhead term; wherever the analysis still
// claims a gap-free bound, the schedule with that term back at its value
// (and at three times it) must stay within that bound. A violation means the
// analysis took an unstated cost as free. ──

/// The core's overhead term `which` (a fixed order), to read or rewrite.
fn term_mut(c: &mut Core, which: usize) -> &mut Option<Term> {
    let o = &mut c.overheads;
    [
        &mut o.tick,
        &mut o.release,
        &mut o.scheduling,
        &mut o.context_switch,
        &mut o.tick_handler,
        &mut o.interrupt,
        &mut o.crpd,
    ]
    .into_iter()
    .nth(which)
    .expect("a term")
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]
    #[test]
    fn an_unstated_overhead_is_never_read_as_free(
        c in arb_core(),
        which in 0usize..7,
        extra in 1u64..6,
        ch in proptest::collection::vec(arb_choices(), 5),
    ) {
        let mut dropped = c.clone();
        *term_mut(&mut dropped, which) = None;
        let v = rta::analyse(&dropped);
        let claims: Vec<_> = v
            .iter()
            .filter_map(|v| oracle::claimed_us(v).map(|b| (v.callback.clone(), b)))
            .collect();
        // Today the analysis claims nothing once any charged term is
        // unstated (the deterministic test below pins that); should it ever
        // exempt a term it judges irrelevant, its claims are checked here.
        if claims.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = c.tasks.iter().map(|t| t.name.clone()).collect();
        let s = Scenario {
            horizon_us: 400,
            choices: names.into_iter().zip(ch).collect(),
        };
        // The schedule with the unstated term at a real, non-zero value (the
        // tick is a period, so only its handler and the costs are raised; a
        // tick the core never had stays absent).
        let mut real = c.clone();
        if which != 0 {
            let t = term_mut(&mut real, which);
            *t = stated(t.as_ref().map_or(0, |t| t.us) + extra);
        }
        let t = simulate(&real, &s).expect("modelled");
        for (name, b) in &claims {
            if let Some(r) = t.max_response_us(name) {
                prop_assert!(
                    r <= *b,
                    "term {which} unstated: `{name}` claimed {b}, observed {r} with it at its value"
                );
            }
        }
    }
}

#[test]
fn every_charged_overhead_left_unstated_is_reported_as_a_gap_on_every_verdict() {
    let mut c = core(vec![
        task("hi", 0, 0, 1, 10, 10),
        task("lo", 1, 0, 2, 20, 20),
    ]);
    for which in 0..7 {
        *term_mut(&mut c, which) = stated(1);
    }
    c.overheads.tick = stated(5);
    for which in 0..7 {
        let mut d = c.clone();
        *term_mut(&mut d, which) = None;
        for v in rta::analyse(&d) {
            assert!(
                oracle::claimed_us(&v).is_none(),
                "term {which} unstated, yet `{}` has a gap-free bound: {v:?}",
                v.callback
            );
            assert!(
                !v.gaps.is_empty() || !matches!(v.outcome, rta::Outcome::Meets { .. }),
                "term {which}: `{}` names no gap",
                v.callback
            );
        }
    }
}

// ── Was finding F3 (GitHub #6894, oracle 2): with the tick period unstated,
// rta charged no tick handler even when a non-zero handler cost WAS stated,
// and named no gap. A stated handler cost says a tick runs, and on a ticking
// kernel the handler interferes with every job. rta now names the tick as a
// gap, so this is a plain seed: `hi` claims no gap-free bound, and the run
// with the tick at 5 (observed 5) is within anything it does claim. ──
#[test]
fn an_unstated_tick_with_a_stated_handler_is_a_tick_gap() {
    let mut c = core(vec![
        task("hi", 0, 0, 1, 10, 10),
        task("lo", 1, 0, 2, 20, 20),
    ]);
    for which in 1..7 {
        *term_mut(&mut c, which) = stated(1);
    }
    c.overheads.tick = stated(5);
    let mut no_tick = c.clone();
    no_tick.overheads.tick = None;
    let v = rta::analyse(&no_tick);
    let hi = v.iter().find(|v| v.callback == "hi").unwrap();
    assert_eq!(oracle::claimed_us(hi), None, "{:?}", hi.outcome);
    assert!(
        hi.gaps.iter().any(|g| g.dim == "tick")
            || matches!(&hi.outcome, rta::Outcome::Unbounded { missing }
                if missing.iter().any(|g| g.dim == "tick")),
        "`hi` names no tick gap: {hi:?}"
    );
    let t = critical(&c, 100);
    assert!(oracle::soundness(&v, &t).is_empty());
}

// ── GitHub #7475's search: a level where callbacks wait for the rest of the
// pass, aimed at the window `rta`'s `waiting_jobs` leaves unproved. Timers
// that wait sit at the most urgent ranks; the analysed callback `a` is
// released late, with jitter; cheap callbacks behind it can start once a
// pass; heavy ones behind those open the busy interval well before `a`'s
// release. Each restart draws a case and climbs on it, alternately toward
// `a`'s observed response over its bound and toward the most passes before
// one of `a`'s jobs beyond the `q + 1` that `waiting_jobs` charges. ──
mod waiting_level_search {
    use super::*;

    /// xorshift64: the search must replay from its seed alone.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn range(&mut self, lo: u64, hi: u64) -> u64 {
            lo + self.next() % (hi - lo)
        }
    }

    /// One callback: name, rank, C, T, J, and whether it waits for the rest
    /// of the pass. All on level 0.
    type Callback = (String, usize, u64, u64, u64, bool);

    #[derive(Clone, Debug)]
    struct Case {
        callbacks: Vec<Callback>,
        choices: Vec<Choices>,
    }

    const HORIZON_US: u64 = 800;

    fn choice(r: &mut Rng, t: u64, j: u64) -> Choices {
        Choices {
            phase_us: r.range(0, t),
            delay_us: (0..r.range(0, 6))
                .map(|_| if j == 0 { 0 } else { r.range(0, j + 1) })
                .collect(),
            exec_permille: (0..r.range(0, 3))
                .map(|_| {
                    if r.next().is_multiple_of(4) {
                        r.range(0, 1001) as u16
                    } else {
                        1000
                    }
                })
                .collect(),
            sections: vec![],
            nest: false,
        }
    }

    fn draw(r: &mut Rng) -> Case {
        let mut callbacks = Vec::new();
        let timers = r.range(1, 5) as usize;
        for i in 0..timers {
            callbacks.push((
                format!("tm{i}"),
                i,
                r.range(1, 4),
                r.range(6, 40),
                r.range(0, 4),
                true,
            ));
        }
        let ta = r.range(20, 120);
        callbacks.push((
            "a".to_string(),
            timers,
            r.range(1, 8),
            ta,
            r.range(0, ta),
            r.next().is_multiple_of(3),
        ));
        let cheap = r.range(1, 3) as usize;
        for i in 0..cheap {
            callbacks.push((
                format!("b{i}"),
                timers + 1 + i,
                1,
                r.range(2, 10),
                r.range(0, 3),
                false,
            ));
        }
        for i in 0..r.range(0, 3) as usize {
            let rank = timers + 1 + cheap + i;
            callbacks.push((
                format!("h{i}"),
                rank,
                r.range(3, 15),
                r.range(40, 150),
                r.range(0, 10),
                false,
            ));
        }
        let choices = callbacks.iter().map(|c| choice(r, c.3, c.4)).collect();
        Case { callbacks, choices }
    }

    fn mutate(r: &mut Rng, case: &Case) -> Case {
        let mut c = case.clone();
        let i = r.range(0, c.callbacks.len() as u64) as usize;
        let (t, j) = (c.callbacks[i].3, c.callbacks[i].4);
        match r.next() % 3 {
            0 => c.choices[i] = choice(r, t, j),
            1 => c.choices[i].phase_us = r.range(0, t),
            _ => {
                c.choices[i].delay_us = (0..4)
                    .map(|_| if j == 0 { 0 } else { r.range(0, j + 1) })
                    .collect()
            }
        }
        c
    }

    fn core_of(case: &Case) -> Core {
        let tasks = case
            .callbacks
            .iter()
            .map(|(n, rank, c, t, j, waits)| {
                let mut x = task(n, 0, *rank, *c, *t, *t * 8);
                x.arrival = Some(Arrival {
                    period_us: *t,
                    jitter_us: *j,
                });
                x.extra_pass = *waits;
                x
            })
            .collect();
        let mut c = core(tasks);
        c.overheads.release = stated(0);
        c.overheads.scheduling = stated(0);
        c.overheads.context_switch = stated(0);
        c.overheads.crpd = stated(0);
        c
    }

    fn scenario_of(case: &Case) -> Scenario {
        Scenario {
            horizon_us: HORIZON_US,
            choices: case
                .callbacks
                .iter()
                .zip(&case.choices)
                .map(|(c, ch)| (c.0.clone(), ch.clone()))
                .collect(),
        }
    }

    /// What one case shows: `a`'s response over its bound in per-mille, and
    /// the most passes before one of its jobs beyond `q + 1`.
    struct Seen {
        ratio_permille: u64,
        excess: u64,
        /// Jobs of `a` before which a callback behind started as often as the
        /// competing jobs of the level released in the window, and more often.
        at_once_more: u64,
        above_once_more: u64,
    }

    /// Runs one case. `Err` is a finding: a run above a claimed bound.
    fn run_case(case: &Case) -> Result<Option<Seen>, String> {
        let c = core_of(case);
        let v = rta::analyse(&c);
        let Some(claimed) = v
            .iter()
            .find(|v| v.callback == "a")
            .and_then(oracle::claimed_us)
        else {
            return Ok(None);
        };
        let s = scenario_of(case);
        let t = simulate(&c, &s).expect("modelled");
        let bad = oracle::soundness(&v, &t);
        if !bad.is_empty() {
            return Err(format!("unsound: {bad:?}\ncore: {c:?}\nscenario: {s:?}"));
        }
        let rank_a = case
            .callbacks
            .iter()
            .find(|c| c.0 == "a")
            .map_or(0, |c| c.1);
        let named = |ahead: bool| -> Vec<&str> {
            case.callbacks
                .iter()
                .filter(|c| c.1 != rank_a && (c.1 < rank_a) == ahead)
                .map(|c| c.0.as_str())
                .collect()
        };
        let (ahead, behind) = (named(true), named(false));
        // A job of `a` near the horizon may run beside an urgent job that
        // never finished, which the trace does not list: leave the last
        // stretch out.
        let jobs: Vec<usize> = t.jobs.get("a").map_or(vec![], |js| {
            (0..js.len())
                .filter(|&k| js[k].finish_us + 200 < HORIZON_US)
                .collect()
        });
        let mut excess = 0;
        let (mut at_once_more, mut above_once_more) = (0u64, 0u64);
        for k in jobs {
            let Some((q, starts, competing)) = t.passes_before("a", k, &ahead, &behind) else {
                continue;
            };
            // rlm's proved count, which `waiting_jobs` charges, on a core of
            // one level: once more than twice the competing jobs of the level.
            // A run above it is a finding.
            if starts > 2 * competing + 1 {
                return Err(format!(
                    "job {k} of `a`: a callback behind started {starts} times, more than once \
                     more than twice the {competing} competing jobs\ncore: {c:?}\nscenario: {s:?}"
                ));
            }
            // The window opens on a competing release, so `competing` already
            // holds the proof's "once more": starts up to `competing` is the
            // count without the factor 2, what both simulators have seen at
            // most. It is not proved, so it is counted, not asserted.
            at_once_more += u64::from(starts == competing);
            above_once_more += u64::from(starts > competing);
            excess = excess.max(starts.saturating_sub(q + 1));
        }
        let ratio_permille = t
            .max_response_us("a")
            .map_or(0, |r| r * 1000 / claimed.max(1));
        Ok(Some(Seen {
            ratio_permille,
            excess,
            at_once_more,
            above_once_more,
        }))
    }

    /// The night's seed: the day, so each night searches new cases.
    fn seed() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() / 86_400)
    }

    /// Up to `cases` cases, stopping early after `budget`.
    fn search(seed: u64, cases: u64, budget: std::time::Duration) {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let start = std::time::Instant::now();
        let (mut done, mut best_ratio, mut best_excess, mut beyond) = (0u64, 0u64, 0u64, 0u64);
        let (mut at_once_more, mut above_once_more) = (0u64, 0u64);
        let mut restart = 0u64;
        let mut widest: Option<Case> = None;
        while done < cases && start.elapsed() < budget {
            let toward_excess = restart % 2 == 1;
            restart += 1;
            let mut case = draw(&mut r);
            let mut fit = 0u64;
            for step in 0..30 {
                if done >= cases {
                    break;
                }
                let next = if step == 0 {
                    case.clone()
                } else {
                    mutate(&mut r, &case)
                };
                done += 1;
                let seen = match run_case(&next) {
                    Ok(Some(seen)) => seen,
                    Ok(None) => continue,
                    Err(finding) => panic!(
                        "GitHub #7475 search, seed {seed}, case {done}:\n{finding}\n{next:?}"
                    ),
                };
                best_ratio = best_ratio.max(seen.ratio_permille);
                if seen.excess > best_excess {
                    best_excess = seen.excess;
                    widest = Some(next.clone());
                }
                beyond += u64::from(seen.excess > 0);
                at_once_more += seen.at_once_more;
                above_once_more += seen.above_once_more;
                let f = if toward_excess {
                    seen.excess
                } else {
                    seen.ratio_permille
                };
                if step == 0 || f >= fit {
                    fit = f;
                    case = next;
                }
            }
        }
        println!(
            "GitHub #7475 search, seed {seed}: {done} cases in {:.0?}; `a` reached {best_ratio} per mille \
             of its bound at most; {beyond} cases started a callback behind it more than q + 1 times, \
             at most q + 1 + {best_excess}; as many starts as competing jobs of the level, \
             counting the one that opens the window, before {at_once_more} jobs, more before \
             {above_once_more} (proved: up to twice them, less one)",
            start.elapsed()
        );
        if let Some(case) = widest {
            println!("the case with the most passes before a job of `a`: {case:?}");
        }
    }

    fn ch(phase_us: u64, delay_us: &[u64], exec_permille: &[u16]) -> Choices {
        Choices {
            phase_us,
            delay_us: delay_us.to_vec(),
            exec_permille: exec_permille.to_vec(),
            sections: vec![],
            nest: false,
        }
    }

    // The case the search found with the most passes before a job of `a`
    // (seed 99): three timers that wait ahead of it, at a utilisation of
    // about 0.78 with `a`, keep its busy interval long, and the cheap
    // callbacks behind it start once in every pass. A callback behind starts
    // far more than the q + 1 times `waiting_jobs` used to charge, and within
    // rlm's count, which it charges now; no response exceeds its bound.
    #[test]
    fn a_callback_behind_starts_more_than_q_plus_one_times_but_within_rlms_count() {
        let cb = |n: &str, rank, c, t, j, waits| (n.to_string(), rank, c, t, j, waits);
        let case = Case {
            callbacks: vec![
                cb("tm0", 0, 3, 6, 2, true),
                cb("tm1", 1, 2, 12, 3, true),
                cb("tm2", 2, 1, 13, 3, true),
                cb("a", 3, 3, 85, 29, false),
                cb("b0", 4, 1, 8, 0, false),
                cb("b1", 5, 1, 7, 2, false),
                cb("h0", 6, 6, 96, 0, false),
                cb("h1", 7, 9, 137, 4, false),
            ],
            choices: vec![
                ch(3, &[1], &[1000]),
                ch(10, &[0, 3, 3, 2, 1], &[118]),
                ch(7, &[3, 2], &[1000, 1000]),
                ch(46, &[20, 27, 24, 14], &[528, 745]),
                ch(1, &[0, 0, 0, 0], &[1000, 555]),
                ch(2, &[1, 0, 0, 1], &[1000, 1000]),
                ch(10, &[0, 0, 0, 0], &[1000, 1000]),
                ch(55, &[0, 3, 1, 0], &[468]),
            ],
        };
        let seen = run_case(&case)
            .expect("no run above a bound, and within rlm's count")
            .expect("`a` has a bound");
        assert!(seen.ratio_permille <= 1000);
        assert!(seen.excess > 0, "q + 1 is exceeded in this run");
    }

    // Found by the search (seed 20809): before the members' bounds are known,
    // every other callback is behind `tm0` and charged once more than its
    // releases, which fills the level exactly, plus a constant. Such a window
    // never closes, and the analysis climbed to its one-hour horizon step by
    // step, about 5 s in a release build, before the next round settled; it
    // is refused at once now, and the verdicts are the same.
    #[test]
    fn a_level_filled_exactly_by_starts_behind_is_refused_at_once() {
        let cb = |n: &str, rank, c, t, j, waits| (n.to_string(), rank, c, t, j, waits);
        let case = Case {
            callbacks: vec![
                cb("tm0", 0, 1, 10, 0, true),
                cb("tm1", 1, 3, 34, 2, true),
                cb("tm2", 2, 2, 10, 2, true),
                cb("a", 3, 3, 26, 22, false),
                cb("b0", 4, 1, 3, 1, false),
            ],
            choices: vec![],
        };
        let v = rta::analyse(&core_of(&case));
        let r = |n: &str| {
            v.iter()
                .find(|v| v.callback == n)
                .map(|v| v.outcome.clone())
        };
        for (n, us) in [("tm0", 28), ("tm1", 32), ("tm2", 27), ("a", 42), ("b0", 17)] {
            assert_eq!(r(n), Some(rta::Outcome::Meets { r_us: us }), "{n}");
        }
    }

    // A short run on every unit-test pass, so the search itself cannot rot.
    // A fixed seed: a unit test answers the same every time.
    #[test]
    fn a_short_waiting_level_search_finds_no_run_above_a_bound() {
        search(7475, 100, std::time::Duration::from_secs(60));
    }

    // The nightly search: up to 60,000 cases or about four minutes, whichever
    // comes first, with a new seed each day. It runs in `host-tests.yml`'s
    // `just test-ignored` step, under its own budget in
    // `.config/nextest.toml`. A finding prints its seed and the whole case,
    // which is what to keep as a fixed test; `search(<seed>, ..)` replays the
    // night's sequence.
    #[test]
    #[ignore = "the nightly #7475 search: up to 60,000 cases or about 4 minutes"]
    fn no_run_on_a_waiting_level_exceeds_a_bound_nightly() {
        search(seed(), 60_000, std::time::Duration::from_secs(240));
    }
}

// GitHub #7475 -- the reopen attempt of #7519's test (rank 0 on a level of
// three 200 ms callbacks that wait for the rest of a pass, 50 ms, re-armed
// every 1 s), as `charge_reconnect` builds it. rlm's count charges each
// callback one attempt, not the two the unproved count did: 650 ms. A bound
// that goes DOWN needs a run that reaches it, so the phases are swept (the
// attempt against every offset of the pass), and the worst run observed is
// the bound exactly. A future count below it is unsound by this test.
#[test]
fn a_reopen_attempt_on_a_level_of_three_is_met_once_and_a_run_reaches_its_bound() {
    let mut att = task("attempt", 0, 0, 50_000, 1_000_000, 1_000_000);
    att.extra_pass = true;
    let mut tasks = vec![att];
    for (rank, n) in ["a", "b", "c"].into_iter().enumerate() {
        let mut t = task(n, 0, rank, 200_000, 10_000_000, 10_000_000);
        t.extra_pass = true;
        tasks.push(t);
    }
    let c = core(tasks);
    let v = rta::analyse(&c);
    for n in ["attempt", "a", "b", "c"] {
        assert_eq!(bound(&c, n), 3 * 200_000 + 50_000, "{n}");
    }
    let offsets = [0u64, 1, 49_999, 50_000, 199_999, 200_000, 400_000, 600_000];
    let mut worst = 0;
    for p in (0..1_000_000u64).step_by(50_000).chain([1, 999_999]) {
        for &oa in &offsets {
            for &ob in &offsets {
                for &oc in &offsets {
                    let at = |phase_us| Choices {
                        phase_us,
                        ..Choices::default()
                    };
                    let s = Scenario {
                        horizon_us: 2_500_000,
                        choices: BTreeMap::from([
                            ("attempt".to_string(), at(p)),
                            ("a".to_string(), at(oa)),
                            ("b".to_string(), at(ob)),
                            ("c".to_string(), at(oc)),
                        ]),
                    };
                    let t = simulate(&c, &s).unwrap();
                    assert!(oracle::soundness(&v, &t).is_empty(), "p={p} {oa} {ob} {oc}");
                    for n in ["attempt", "a", "b", "c"] {
                        worst = worst.max(t.max_response_us(n).unwrap_or(0));
                    }
                }
            }
        }
    }
    assert_eq!(worst, 650_000, "the worst simulated response is the bound");
}
// GitHub #7564 -- a service server shared by two clients: one request a
// dispatch (it never bursts), the clients' requests on one FIFO queue. Client
// B floods (a release jitter that queues six at once), client A sends one.
// Each of B's queued requests ahead of A's costs A a whole pass (`x`, one
// request, `y`), so A responds at 22. The analysis claimed 16 while it
// treated the two streams as separate slots. The count of passes is not
// proved for a slot shared that way, so the level is refused, every callback
// on it, naming the slot; a level whose shared slot bursts is unchanged.
#[test]
fn a_shared_server_request_waits_a_pass_per_request_ahead_and_its_level_is_refused() {
    let shared = |bursts: bool| {
        let x = task("x", 0, 0, 2, 6, 60);
        let y = task("y", 0, 2, 2, 6, 60);
        let mut a = task("srv", 0, 1, 1, 400, 400);
        a.bursts = bursts;
        let mut b = task(&format!("srv{STREAM}1"), 0, 1, 1, 12, 400);
        b.arrival = Some(Arrival {
            period_us: 12,
            jitter_us: 60,
        });
        b.bursts = bursts;
        core(vec![x, y, a, b])
    };
    let c = shared(false);
    let sc = Scenario {
        horizon_us: 400,
        choices: BTreeMap::from([
            (
                "srv".to_string(),
                Choices {
                    phase_us: 61,
                    ..Choices::default()
                },
            ),
            (
                format!("srv{STREAM}1"),
                Choices {
                    delay_us: vec![60, 48, 36, 24, 12, 0],
                    ..Choices::default()
                },
            ),
        ]),
    };
    let t = simulate(&c, &sc).unwrap();
    assert_eq!(
        t.max_response_us("srv"),
        Some(22),
        "six passes behind B's requests"
    );
    let v = rta::analyse(&c);
    assert!(oracle::soundness(&v, &t).is_empty(), "{v:?}");
    for n in ["x", "y", "srv"] {
        let x = v.iter().find(|v| v.callback == n).unwrap();
        match &x.outcome {
            rta::Outcome::Refused {
                construct, rule, ..
            } => {
                assert!(construct.contains("`srv`"), "{n}: {construct}");
                assert_eq!(*rule, rta::SHARED_SLOT_RULE, "{n}");
            }
            o => panic!("{n} must be refused: {o:?}"),
        }
    }
    // The same streams, taken together by one dispatch: the proved case, and
    // every callback keeps a bound (B spaced so its own burst rule holds).
    let mut c = shared(true);
    c.tasks[3].arrival = Some(Arrival {
        period_us: 40,
        jitter_us: 0,
    });
    let v = rta::analyse(&c);
    for n in ["x", "y", "srv"] {
        let x = v.iter().find(|v| v.callback == n).unwrap();
        assert!(oracle::claimed_us(x).is_some(), "{n}: {x:?}");
    }
}

// GitHub #6814 -- a service round trip, checked against the analysis.
//
// The fixed point gives a server's request stream the jitter J_issuer +
// R_issuer, and a client's response stream J_server_stream + R_server (an
// `after` hop each, rlm's `Check/Arrivals.lean`). The simulator models no
// causality, so the probe imposes it: each downstream job's delay after its
// nominal release is the upstream job's measured finish after the same
// nominal, iterated until the run repeats. A delay the derivation's jitter
// does not cover fails the probe (the simulator would clamp it, hiding the
// defect), and so does any response above its bound.

/// `tasks` with each named task's jitter set.
fn with_jitter(mut tasks: Vec<rta::Task>, jitter: &BTreeMap<&str, u64>) -> Core {
    for t in &mut tasks {
        if let (Some(j), Some(a)) = (jitter.get(t.name.as_str()), t.arrival.as_mut()) {
            a.jitter_us = *j;
        }
    }
    core(tasks)
}

/// The derivation, by hand: each `(downstream, upstream)` link's jitter is
/// the upstream's jitter plus its response, to the fixed point.
fn derived_jitter<'a>(tasks: &[rta::Task], links: &[(&'a str, &'a str)]) -> BTreeMap<&'a str, u64> {
    let mut jitter: BTreeMap<&str, u64> = links.iter().map(|(d, _)| (*d, 0)).collect();
    for _ in 0..32 {
        let c = with_jitter(tasks.to_vec(), &jitter);
        let mut next = jitter.clone();
        for (down, up) in links {
            let j_up = jitter.get(up).copied().unwrap_or(0);
            next.insert(down, j_up + bound(&c, up));
        }
        if next == jitter {
            return jitter;
        }
        jitter = next;
    }
    panic!("the derivation did not settle: {jitter:?}");
}

/// The worst response of each task over a grid of phases of the sources,
/// with causality imposed along `links`; panics on a delay the jitter does
/// not cover. `sources` are `(name, period)` of the tasks whose phase the
/// adversary picks; every linked task shares its upstream's nominal release.
fn causal_worst(
    c: &Core,
    jitter: &BTreeMap<&str, u64>,
    sources: &[(&str, u64)],
    links: &[(&str, &str)],
    horizon_us: u64,
) -> BTreeMap<String, u64> {
    let root = |n: &str| {
        let mut n = n.to_string();
        while let Some((_, up)) = links.iter().find(|(d, _)| *d == n) {
            n = (*up).to_string();
        }
        n
    };
    let mut worst: BTreeMap<String, u64> = BTreeMap::new();
    let grid = |t: u64| (0..t).step_by(usize::try_from((t / 5).max(1)).unwrap());
    let phases: Vec<Vec<u64>> = sources.iter().fold(vec![vec![]], |acc, (_, t)| {
        acc.iter()
            .flat_map(|p| grid(*t).map(move |x| [p.clone(), vec![x]].concat()))
            .collect()
    });
    for phase in phases {
        for exec in [1000u16, 600] {
            let phase_of = |n: &str| {
                let r = root(n);
                sources
                    .iter()
                    .position(|(s, _)| *s == r)
                    .map_or(0, |i| phase[i])
            };
            let mut delays: BTreeMap<String, Vec<u64>> = BTreeMap::new();
            let mut trace = None;
            for _ in 0..16 {
                let choices = c
                    .tasks
                    .iter()
                    .map(|t| {
                        (
                            t.name.clone(),
                            Choices {
                                phase_us: phase_of(&t.name),
                                delay_us: delays.get(&t.name).cloned().unwrap_or_default(),
                                exec_permille: vec![exec],
                                ..Choices::default()
                            },
                        )
                    })
                    .collect();
                let t = simulate(
                    c,
                    &Scenario {
                        horizon_us,
                        choices,
                    },
                )
                .expect("modelled");
                let mut next = delays.clone();
                for (down, up) in links {
                    let lag: Vec<u64> = t.jobs[*up]
                        .iter()
                        .map(|j| j.finish_us - j.nominal_us)
                        .collect();
                    for (k, l) in lag.iter().enumerate() {
                        assert!(
                            *l <= jitter[down],
                            "`{down}` job {k} needs a delay of {l} µs, above the derived \
                             jitter {} µs (phase {phase:?})",
                            jitter[down]
                        );
                    }
                    next.insert((*down).to_string(), lag);
                }
                let stable = next == delays;
                delays = next;
                trace = Some(t);
                if stable {
                    break;
                }
            }
            let t = trace.expect("one run");
            for task in &c.tasks {
                if let Some(r) = t.max_response_us(&task.name) {
                    let w = worst.entry(task.name.clone()).or_default();
                    *w = (*w).max(r);
                }
            }
        }
    }
    worst
}

/// An issuer, its server and the client's response, behind a competing
/// timer: every observed response is within its bound, and the client's is
/// the round trip's (it ends after the issuer, the server and its own C).
#[test]
fn a_service_round_trip_stays_within_the_derived_bounds() {
    let tasks = vec![
        task("x", 0, 0, 2, 7, 7),
        task("a", 1, 0, 1, 20, 20),
        task("s", 2, 0, 2, 20, 20),
        task("c", 3, 0, 1, 20, 40),
    ];
    let links = [("s", "a"), ("c", "s")];
    let jitter = derived_jitter(&tasks, &links);
    let c = with_jitter(tasks, &jitter);
    let worst = causal_worst(&c, &jitter, &[("x", 7), ("a", 20)], &links, 280);
    for (name, w) in &worst {
        let b = bound(&c, name);
        eprintln!("round trip: {name}: worst observed {w} µs, bound {b} µs");
        assert!(*w <= b, "{name}: observed {w} above its bound {b}");
    }
    assert!(
        // The issuer's C, the server's and the client's own.
        worst["c"] >= [1, 2, 1].iter().sum::<u64>(),
        "the client waits for the whole round trip"
    );
}
