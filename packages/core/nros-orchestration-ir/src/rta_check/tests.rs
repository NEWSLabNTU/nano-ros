// The examples of rlm's `Check/Response.lean` (namespace `ResponseExample`),
// `Check/Tail.lean` (namespace `TailExample`) and `Check/LockExample.lean`,
// each proved there by `decide`, and a differential against
// `lake exe rta-check` on generated cases.

use super::*;

/// `⟨level, rank, threshold, cost, period, jitter⟩`, every premise stated
/// false.
fn t(level: u64, rank: u64, threshold: u64, cost: u64, period: u64, jitter: u64) -> TaskFacts {
    TaskFacts {
        task: Task {
            level,
            rank,
            threshold,
            cost,
            period,
            jitter,
        },
        budgeted: Some(false),
        suspends: Some(false),
        waits: Some(false),
        bursts: Some(false),
    }
}

/// `ResponseExample.facts`: `Rta.Example.core`, nothing excluded.
fn facts() -> CoreFacts {
    CoreFacts {
        tasks: vec![
            t(0, 0, 0, 1, 4, 0),
            t(1, 0, 1, 2, 10, 3),
            t(1, 1, 1, 3, 20, 0),
        ],
        locks: Some(false),
        tail: Some(false),
        slot: Some(vec![0, 1, 2]),
        lock_facts: Vec::new(),
        nested: None,
    }
}

fn fd(blocking: u64, length: u64, starts: &[u64], ends: &[u64]) -> Found {
    Found {
        blocking,
        length,
        starts: starts.to_vec(),
        ends: ends.to_vec(),
    }
}

/// `ResponseExample.found`.
fn found() -> Found {
    fd(3, 10, &[5, 7], &[7, 10])
}

fn with(mut f: CoreFacts, edit: impl Fn(usize, &mut TaskFacts)) -> CoreFacts {
    for (m, t) in f.tasks.iter_mut().enumerate() {
        edit(m, t);
    }
    f
}

use Answer::{Bounded, NotShown, Unanalysable};
use Origin::{Actual, Nominal};

#[test]
fn the_examples_of_answer() {
    let f = facts();
    let a = |f: &CoreFacts, i, w: &Found, o, r| answer(f, i, w, o, r).unwrap();
    assert_eq!(a(&f, 1, &found(), Nominal, 10), Bounded);
    // From the actual release it is shorter: the jitter of 3 is not in it.
    assert_eq!(a(&f, 1, &found(), Actual, 7), Bounded);
    assert_eq!(a(&f, 1, &found(), Actual, 6), NotShown);
    // A bound one too small.
    assert_eq!(a(&f, 1, &found(), Nominal, 9), NotShown);
    // A start before what is ahead of it is done.
    assert_eq!(
        a(&f, 1, &fd(3, 10, &[4, 7], &[7, 10]), Nominal, 10),
        NotShown
    );
    // A second job left out.
    assert_eq!(a(&f, 1, &fd(3, 10, &[5], &[7]), Nominal, 10), NotShown);
    // Larger numbers than needed pass, with a larger bound.
    assert_eq!(
        a(&f, 1, &fd(4, 12, &[7, 9], &[10, 12]), Nominal, 13),
        Bounded
    );
}

#[test]
fn a_callback_that_waits_one_more_pass_is_checked_by_the_pass_count() {
    let waits2 = with(facts(), |m, t| t.waits = Some(m == 2));
    let a = |f: &CoreFacts, i, w: &Found, r| answer(f, i, w, Nominal, r).unwrap();
    // Task 2 may start once more than the 6 competing jobs a busy period of
    // 10 holds, 3 each: no numbers pass task 1.
    assert_eq!(a(&waits2, 1, &found(), 10), NotShown);
    // Task 2 itself has nothing behind it.
    assert_eq!(a(&waits2, 2, &fd(0, 10, &[4], &[7]), 7), Bounded);
    // Task 0 is alone on its level.
    assert_eq!(a(&waits2, 0, &fd(0, 1, &[0], &[1]), 1), Bounded);
    // And a callback alone on its level waits for no other.
    let waits0 = with(facts(), |m, t| t.waits = Some(m == 0));
    assert_eq!(a(&waits0, 0, &fd(0, 1, &[0], &[1]), 1), Bounded);
}

#[test]
fn a_premise_broken_or_unstated_is_unanalysable() {
    let a = |f: &CoreFacts, i, w: &Found, r| answer(f, i, w, Nominal, r).unwrap();
    let bursts2 = with(facts(), |m, t| t.bursts = Some(m == 2));
    assert_eq!(a(&bursts2, 1, &found(), 10), Unanalysable(Why::Burst));
    let mut no_locks = facts();
    no_locks.locks = None;
    assert_eq!(a(&no_locks, 1, &found(), 10), Unanalysable(Why::Lock));
    let mut no_slot = facts();
    no_slot.slot = None;
    assert_eq!(a(&no_slot, 1, &found(), 10), Unanalysable(Why::Queue));
    // Task 0 is alone on its level and shares nothing.
    assert_eq!(a(&no_slot, 0, &fd(0, 1, &[0], &[1]), 1), Bounded);
    // Tasks 1 and 2 of one queue would differ in rank.
    let mut one_queue = facts();
    one_queue.slot = Some(vec![0, 1, 1]);
    assert_eq!(a(&one_queue, 1, &found(), 10), Unanalysable(Why::Invalid));
}

/// `ResponseExample.foundAll`.
fn found_all() -> Vec<Found> {
    vec![fd(0, 1, &[0], &[1]), found(), fd(0, 10, &[4], &[7])]
}

#[test]
fn the_examples_of_answer_all() {
    let bursts2 = with(facts(), |m, t| t.bursts = Some(m == 2));
    let aa = |f: &CoreFacts, r: &[u64], i| answer_all(f, &found_all(), Nominal, r, i).unwrap();
    assert_eq!(aa(&bursts2, &[1, 10, 7], 1), Bounded);
    // Task 2's bound equal to its period is not enough: a message done just
    // as the next arrives lets the same dispatch take that one too.
    assert_eq!(aa(&bursts2, &[1, 10, 20], 1), NotShown);
    // A callback of the level that also waits one more pass: by the pass
    // count, too large here.
    let both = with(facts(), |m, t| {
        t.bursts = Some(m == 2);
        t.waits = Some(m == 1);
    });
    assert_eq!(aa(&both, &[1, 10, 7], 1), NotShown);
}

/// `ResponseExample.slack`.
fn slack() -> CoreFacts {
    let mut f = facts();
    f.tasks = vec![
        t(0, 0, 0, 1, 10, 0),
        t(1, 0, 1, 1, 20, 0),
        t(1, 1, 1, 1, 20, 0),
    ];
    with(f, |m, t| t.bursts = Some(m == 2))
}

#[test]
fn a_burst_level_is_judged_by_the_pass_count_where_a_callback_waits() {
    let w = vec![
        fd(0, 1, &[0], &[1]),
        fd(1, 6, &[5], &[6]),
        fd(0, 3, &[2], &[3]),
    ];
    let bounds = |r2| [1, 6, r2];
    let aa = |f: &CoreFacts, r: &[u64], i| answer_all(f, &w, Nominal, r, i).unwrap();
    assert_eq!(aa(&slack(), &bounds(3), 1), Bounded);
    let waits1 = with(slack(), |m, t| t.waits = Some(m == 1));
    assert_eq!(aa(&waits1, &bounds(3), 1), Bounded);
    assert_eq!(aa(&waits1, &bounds(3), 2), Bounded);
    // Not with task 2's bound at its period.
    assert_eq!(aa(&waits1, &bounds(20), 1), NotShown);
}

#[test]
fn numbers_past_u128_are_too_large_never_a_pass() {
    let mut f = facts();
    for t in &mut f.tasks {
        t.task.cost = u64::MAX;
        t.task.period = 1;
    }
    let w = fd(u64::MAX, u64::MAX, &[u64::MAX], &[u64::MAX]);
    assert_eq!(
        answer(&f, 1, &w, Nominal, u64::MAX),
        Err(CheckError::TooLarge)
    );
}

#[test]
fn a_case_decodes_as_rta_check_reads_it() {
    let line = r#"{"format":1,"id":"x","facts":{"tasks":[{"level":0,"rank":0,"threshold":0,"cost":2,"period":10,"jitter":0,"budgeted":false,"suspends":false,"waits":false,"bursts":false}],"locks":false,"tail":false,"slot":[0]},"origin":"nominal","check":"answer","claims":[{"task":0,"R":2,"found":{"blocking":0,"length":2,"starts":[0],"ends":[2]}}]}"#;
    assert_eq!(
        check_lines(line),
        [json!({"id": "x", "task": 0, "answer": "bounded"})]
    );
    let twice = line.replace(
        r#""claims":[{"task":0,"R":2,"found":{"blocking":0,"length":2,"starts":[0],"ends":[2]}}]"#,
        r#""claims":[{"task":0,"R":2,"found":{"blocking":0,"length":2,"starts":[0],"ends":[2]}},{"task":0,"R":2,"found":{"blocking":0,"length":2,"starts":[0],"ends":[2]}}]"#,
    );
    assert!(check_lines(&twice)[0]["error"].is_string());
    // Formats 2 and 3 read a format 1 case as it was; a format nobody wrote
    // is refused.
    for later in [r#""format":2"#, r#""format":3"#] {
        assert_eq!(
            check_lines(&line.replace(r#""format":1"#, later)),
            [json!({"id": "x", "task": 0, "answer": "bounded"})]
        );
    }
    assert!(check_lines(&line.replace(r#""format":1"#, r#""format":4"#))[0]["error"].is_string());
}

/// The differential: every case of `tests/data/rta_check/cases.jsonl`,
/// answered by `lake exe rta-check` into `lean-answers.jsonl`, gets the same
/// answer from the port. The README there says how both were made.
#[test]
fn the_port_answers_every_generated_case_as_the_lean_checker_does() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rta_check");
    let cases = std::fs::read_to_string(dir.join("cases.jsonl")).expect("cases.jsonl");
    let lean = std::fs::read_to_string(dir.join("lean-answers.jsonl")).expect("lean-answers.jsonl");
    let lean: Vec<Value> = lean
        .lines()
        .map(|l| serde_json::from_str(l).expect("a Lean answer line"))
        .collect();
    let readme = std::fs::read_to_string(dir.join("README.md")).expect("README.md");
    assert!(
        readme.contains(&format!("rlm commit `{RLM_REVISION}`")),
        "the README must name the rlm revision the answers were made at"
    );
    let ours = check_lines(&cases);
    assert_eq!(ours.len(), lean.len(), "one answer per claim on both sides");
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    for (o, l) in ours.iter().zip(&lean) {
        assert_eq!(o, l, "the port and the Lean checker disagree");
        *kinds.entry(l["answer"].to_string()).or_default() += 1;
    }
    // The cases must reach every answer, or the agreement says little.
    for k in [
        "\"bounded\"",
        "\"not_shown\"",
        r#"{"unanalysable":"burst"}"#,
        r#"{"unanalysable":"queue"}"#,
        r#"{"unanalysable":"invalid"}"#,
        r#"{"unanalysable":"tail"}"#,
    ] {
        assert!(
            kinds.get(k).copied().unwrap_or(0) > 0,
            "no case answers {k}: {kinds:?}"
        );
    }
    // And the charged tail (format 2) must reach bounded, not shown and a
    // refused tail on its own, or the agreement says nothing about it.
    let charged: std::collections::BTreeSet<String> = cases
        .lines()
        .filter_map(|l| Case::parse(l).ok())
        .filter(|c| c.tail_cost.is_some() && c.facts.tail == Some(true))
        .map(|c| c.id)
        .collect();
    let mut tail_kinds = std::collections::BTreeMap::<String, usize>::new();
    for l in lean
        .iter()
        .filter(|l| charged.contains(l["id"].as_str().unwrap_or("")))
    {
        *tail_kinds.entry(l["answer"].to_string()).or_default() += 1;
    }
    for k in ["\"bounded\"", "\"not_shown\"", r#"{"unanalysable":"tail"}"#] {
        assert!(
            tail_kinds.get(k).copied().unwrap_or(0) > 0,
            "no charged-tail case answers {k}: {tail_kinds:?}"
        );
    }
    // And the stated locks (format 3) must reach bounded, not shown and a
    // refused lock, under each protocol that can be judged.
    for protocol in [Protocol::Ceiling, Protocol::Inherit] {
        let locked: std::collections::BTreeSet<String> = cases
            .lines()
            .filter_map(|l| Case::parse(l).ok())
            .filter(|c| {
                c.facts.locks == Some(true)
                    && c.facts.lock_facts.iter().any(|k| k.protocol == protocol)
            })
            .map(|c| c.id)
            .collect();
        let mut lock_kinds = std::collections::BTreeMap::<String, usize>::new();
        for l in lean
            .iter()
            .filter(|l| locked.contains(l["id"].as_str().unwrap_or("")))
        {
            *lock_kinds.entry(l["answer"].to_string()).or_default() += 1;
        }
        for k in ["\"bounded\"", "\"not_shown\"", r#"{"unanalysable":"lock"}"#] {
            assert!(
                lock_kinds.get(k).copied().unwrap_or(0) > 0,
                "no {protocol:?} lock case answers {k}: {lock_kinds:?}"
            );
        }
    }
}

// The examples of rlm's `Check/Tail.lean` (namespace `TailExample`), each
// proved there by `decide`.
#[test]
fn the_examples_of_answer_tail() {
    let f = CoreFacts {
        tail: Some(true),
        ..facts()
    };
    let at = |tc: Option<&TailCost>, r| answer_tail(&f, tc, 1, &found(), Nominal, r).unwrap();
    // A tail with no cost stays refused.
    assert_eq!(at(None, 10), Unanalysable(Why::Tail));
    // A tail of cost 0 on every level is the core without one.
    let zero = TailCost::new(vec![(0, 0), (1, 0)]).unwrap();
    assert_eq!(at(Some(&zero), 10), Bounded);
    // Unlisted levels cost 0 too.
    assert_eq!(at(Some(&TailCost::default()), 10), Bounded);
    // A tail costs the bound: task 1's numbers, which pass without one, do
    // not pass with a tail of 1 charged to every job.
    let one = TailCost::new(vec![(0, 1), (1, 1)]).unwrap();
    assert_eq!(at(Some(&one), 10), NotShown);
}

#[test]
fn a_tail_cost_is_read_only_where_a_tail_is_stated() {
    let one = TailCost::new(vec![(0, 1), (1, 1)]).unwrap();
    // No tail stated as present: the costs are not read, the answer is
    // `answer`'s.
    for tail in [Some(false), None] {
        let f = CoreFacts { tail, ..facts() };
        assert_eq!(
            answer_tail(&f, Some(&one), 1, &found(), Nominal, 10).unwrap(),
            answer(&f, 1, &found(), Nominal, 10).unwrap()
        );
    }
}

#[test]
fn a_charged_level_whose_task_holds_a_level_above_is_refused() {
    // Task 2 holds level 0 while it runs, so a tail after it would hold
    // level 0 too: not the premise the charge rests on.
    let f = with(
        CoreFacts {
            tail: Some(true),
            ..facts()
        },
        |m, t| {
            if m == 2 {
                t.task.threshold = 0;
            }
        },
    );
    let on_1 = TailCost::new(vec![(1, 1)]).unwrap();
    assert_eq!(
        answer_tail(&f, Some(&on_1), 1, &found(), Nominal, 10).unwrap(),
        Unanalysable(Why::Tail)
    );
    // With level 1 uncharged the level holds no tail, and the hold is not
    // asked.
    let on_0 = TailCost::new(vec![(0, 0)]).unwrap();
    assert_ne!(
        answer_tail(&f, Some(&on_0), 1, &found(), Nominal, 10).unwrap(),
        Unanalysable(Why::Tail)
    );
}

#[test]
fn a_charge_past_u64_is_too_large_never_a_pass() {
    let f = CoreFacts {
        tail: Some(true),
        ..facts()
    };
    let huge = TailCost::new(vec![(1, u64::MAX)]).unwrap();
    assert_eq!(
        answer_tail(&f, Some(&huge), 1, &found(), Nominal, 10),
        Err(CheckError::TooLarge)
    );
}

#[test]
fn a_tail_cost_decodes_only_in_format_2_and_once_per_level() {
    let case = |format: u64, tail_cost: &str| {
        format!(
            r#"{{"format":{format},"id":"t","facts":{{"tasks":[{{"level":0,"rank":0,"threshold":0,"cost":1,"period":4,"jitter":0,"budgeted":false,"suspends":false,"waits":false,"bursts":false}}],"locks":false,"tail":true,"slot":[0]{tail_cost}}},"origin":"nominal","check":"answer","claims":[{{"task":0,"R":2,"found":{{"blocking":0,"length":2,"starts":[0],"ends":[2]}}}}]}}"#
        )
    };
    let c = Case::parse(&case(2, r#","tail_cost":[{"level":0,"cost":1}]"#)).unwrap();
    assert_eq!(c.tail_cost.as_ref().map(|t| t.of(0)), Some(1));
    assert_eq!(c.check()[0].1, Ok(Bounded));
    // A null tail cost is none, in either format.
    assert!(
        Case::parse(&case(1, r#","tail_cost":null"#))
            .unwrap()
            .tail_cost
            .is_none()
    );
    // Format 1 has none to state.
    let e = Case::parse(&case(1, r#","tail_cost":[{"level":0,"cost":1}]"#)).unwrap_err();
    assert!(e.contains("format 1 has no tail cost"), "{e}");
    // A level costed twice.
    let e = Case::parse(&case(
        2,
        r#","tail_cost":[{"level":0,"cost":1},{"level":0,"cost":2}]"#,
    ))
    .unwrap_err();
    assert!(e.contains("level 0 already has a tail cost"), "{e}");
    // Format 3 reads a tail cost as format 2 does.
    let c = Case::parse(&case(3, r#","tail_cost":[{"level":0,"cost":1}]"#)).unwrap();
    assert_eq!(c.tail_cost.as_ref().map(|t| t.of(0)), Some(1));
    // A format this port does not know.
    assert!(Case::parse(&case(4, "")).is_err());
}

// ---------------------------------------------------------------------------
// Lock facts (rlm #124, format 3).

/// `LockExample.facts`: task 1 holds a ceiling-0 lock for at most 2; task 0
/// takes it for no time.
fn lock_facts() -> CoreFacts {
    CoreFacts {
        tasks: vec![t(0, 0, 0, 1, 4, 0), t(1, 0, 1, 3, 4, 0)],
        locks: Some(true),
        tail: Some(false),
        slot: Some(vec![0, 1]),
        lock_facts: vec![LockFacts {
            protocol: Protocol::Ceiling,
            ceiling: 0,
            takers: vec![(0, Some(0)), (1, Some(2))],
        }],
        nested: Some(false),
    }
}

#[test]
fn the_examples_of_lock_example() {
    let f = lock_facts();
    let a = |w: &Found, r| answer(&f, 0, w, Nominal, r).unwrap();
    let w = fd(2, 3, &[2], &[3]);
    assert_eq!(a(&w, 3), Bounded);
    // One less is not shown: the section is charged.
    assert_eq!(a(&w, 2), NotShown);
    // A blocking term below the section is not shown either.
    assert_eq!(a(&fd(1, 3, &[2], &[3]), 3), NotShown);
}

#[test]
fn a_lock_is_judged_only_when_every_premise_of_locks_judged_is_stated() {
    let w = fd(2, 3, &[2], &[3]);
    let a = |f: &CoreFacts| answer(f, 0, &w, Nominal, 3).unwrap();
    let lock = Unanalysable(Why::Lock);
    let mut f = lock_facts();
    f.lock_facts[0].protocol = Protocol::Plain;
    assert_eq!(a(&f), lock, "a plain lock");
    let mut f = lock_facts();
    f.lock_facts[0].takers[1].1 = None;
    assert_eq!(a(&f), lock, "a section not stated");
    for nested in [Some(true), None] {
        let f = CoreFacts {
            nested,
            ..lock_facts()
        };
        assert_eq!(a(&f), lock, "nested {nested:?}");
    }
    let f = CoreFacts {
        lock_facts: Vec::new(),
        ..lock_facts()
    };
    assert_eq!(a(&f), lock, "locks with no lock facts");
    let f = CoreFacts {
        locks: None,
        ..lock_facts()
    };
    assert_eq!(a(&f), lock, "locks not stated");
    // A ceiling less urgent than a taker: task 0 takes a lock of ceiling 1.
    let mut f = lock_facts();
    f.lock_facts[0].ceiling = 1;
    assert_eq!(a(&f), lock, "a ceiling below a taker");
    // `locks = false` needs no lock facts, as before rlm #124.
    let f = CoreFacts {
        locks: Some(false),
        lock_facts: Vec::new(),
        nested: None,
        ..lock_facts()
    };
    assert_eq!(a(&f), Bounded, "no lock");
}

#[test]
fn a_section_counts_only_on_a_lock_whose_ceiling_is_the_claim_level_or_above() {
    // Task 1's section is on a lock of ceiling 1: it never holds level 0, so
    // task 0 is not blocked by it, and a blocking of 0 passes.
    let mut f = lock_facts();
    f.lock_facts[0].ceiling = 1;
    f.lock_facts[0].takers = vec![(1, Some(2))];
    assert_eq!(
        answer(&f, 0, &fd(0, 1, &[0], &[1]), Nominal, 1).unwrap(),
        Bounded
    );
    // On the ceiling-0 lock it is charged: blocking 0 is not shown.
    assert_eq!(
        answer(&lock_facts(), 0, &fd(0, 1, &[0], &[1]), Nominal, 1).unwrap(),
        NotShown
    );
}

#[test]
fn priority_inheritance_charges_the_sum_of_every_task_behind() {
    // Three levels; tasks 1 and 2 each hold an inheriting lock of ceiling 0
    // for 2. Under a ceiling protocol only one section blocks task 0 (2);
    // under inheritance both can, one per task (4).
    let f = |protocol| CoreFacts {
        tasks: vec![
            t(0, 0, 0, 1, 40, 0),
            t(1, 0, 1, 4, 40, 0),
            t(2, 0, 2, 4, 40, 0),
        ],
        locks: Some(true),
        tail: Some(false),
        slot: Some(vec![0, 1, 2]),
        lock_facts: vec![LockFacts {
            protocol,
            ceiling: 0,
            takers: vec![(0, Some(1)), (1, Some(2)), (2, Some(2))],
        }],
        nested: Some(false),
    };
    let a = |p, b: u64| answer(&f(p), 0, &fd(b, b + 1, &[b], &[b + 1]), Nominal, b + 1).unwrap();
    assert_eq!(a(Protocol::Ceiling, 2), Bounded);
    assert_eq!(a(Protocol::Inherit, 2), NotShown);
    assert_eq!(a(Protocol::Inherit, 4), Bounded);
}

#[test]
fn a_taker_past_the_core_is_an_error_never_an_answer() {
    let mut f = lock_facts();
    f.lock_facts[0].takers.push((2, Some(1)));
    assert_eq!(
        answer(&f, 0, &fd(2, 3, &[2], &[3]), Nominal, 3),
        Err(CheckError::NoTaker(2, 2))
    );
}

#[test]
fn lock_facts_decode_only_in_format_3() {
    let case = |format: u64, extra: &str| {
        format!(
            r#"{{"format":{format},"id":"l","facts":{{"tasks":[{{"level":0,"rank":0,"threshold":0,"cost":1,"period":4,"jitter":0,"budgeted":false,"suspends":false,"waits":false,"bursts":false}},{{"level":1,"rank":0,"threshold":1,"cost":3,"period":4,"jitter":0,"budgeted":false,"suspends":false,"waits":false,"bursts":false}}],"locks":true,"tail":false,"slot":[0,1]{extra}}},"origin":"nominal","check":"answer","claims":[{{"task":0,"R":3,"found":{{"blocking":2,"length":3,"starts":[2],"ends":[3]}}}}]}}"#
        )
    };
    let locks = r#","lock_facts":[{"protocol":"ceiling","ceiling":0,"takers":[{"task":0,"section":0},{"task":1,"section":2}]}],"nested":false"#;
    let c = Case::parse(&case(3, locks)).unwrap();
    assert_eq!(c.facts, lock_facts());
    assert_eq!(c.check()[0].1, Ok(Bounded));
    // Formats 1 and 2 have none to state, nor `nested`.
    for format in [1, 2] {
        let e = Case::parse(&case(format, locks)).unwrap_err();
        assert!(e.contains("formats 1 and 2 have no lock facts"), "{e}");
        let e = Case::parse(&case(format, r#","nested":false"#)).unwrap_err();
        assert!(e.contains("facts.nested"), "{e}");
    }
    // A null section is not stated; a taker past the core is refused.
    let c = Case::parse(&case(
        3,
        r#","lock_facts":[{"protocol":"inherit","ceiling":0,"takers":[{"task":1,"section":null}]}],"nested":false"#,
    ))
    .unwrap();
    assert_eq!(c.facts.lock_facts[0].takers, [(1, None)]);
    assert_eq!(c.check()[0].1, Ok(Unanalysable(Why::Lock)));
    let e = Case::parse(&case(
        3,
        r#","lock_facts":[{"protocol":"ceiling","ceiling":0,"takers":[{"task":2,"section":1}]}]"#,
    ))
    .unwrap_err();
    assert!(e.contains("takers[0].task: 2 is not < 2"), "{e}");
    // A protocol nobody wrote.
    assert!(
        Case::parse(&case(
            3,
            r#","lock_facts":[{"protocol":"spin","ceiling":0,"takers":[]}]"#
        ))
        .is_err()
    );
}
