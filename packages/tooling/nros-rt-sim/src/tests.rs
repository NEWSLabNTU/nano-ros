use super::*;
use nros_orchestration_ir::rta::{
    self, Arrival, Core, Term, TermEvidence,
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
    a.extra_pass = true;
    let e = simulate(&core(vec![a]), &Scenario::default()).unwrap_err();
    assert!(e.0.contains("extra pass"), "{e}");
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
        0u64..4,
        any::<bool>(),
    );
    (proptest::collection::vec(one, 1..5), 0u64..3, 0u64..3).prop_map(|(ts, ovh, tick)| {
        let tasks = ts
            .into_iter()
            .enumerate()
            .map(|(i, (level, rank, c, t, j, tick_rel))| {
                let mut x = task(&format!("t{i}"), level, rank, c, t, t * 4);
                x.arrival = Some(Arrival {
                    period_us: t,
                    jitter_us: j,
                });
                x.tick_released = tick_rel && tick > 0;
                x
            })
            .collect();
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
    )
        .prop_map(|(phase_us, delay_us, exec_permille)| Choices {
            phase_us,
            delay_us,
            exec_permille,
        })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 500, ..ProptestConfig::default() })]
    #[test]
    fn no_run_exceeds_a_bound_the_analysis_claims(
        c in arb_core(),
        ch in proptest::collection::vec(arb_choices(), 5),
    ) {
        let choices = c
            .tasks
            .iter()
            .zip(ch)
            .map(|(t, ch)| (t.name.clone(), ch))
            .collect();
        let s = Scenario { horizon_us: 400, choices };
        let v = rta::analyse(&c);
        // Not vacuous: a case where the analysis claims no bound checks
        // nothing, so it is rejected, and proptest fails the run when too
        // many are.
        prop_assume!(v.iter().any(|v| oracle::claimed_us(v).is_some()));
        let t = simulate(&c, &s).expect("modelled");
        let bad = oracle::soundness(&v, &t);
        prop_assert!(bad.is_empty(), "unsound: {:?}\ncore: {:?}\nscenario: {:?}", bad, c, s);
    }
}
