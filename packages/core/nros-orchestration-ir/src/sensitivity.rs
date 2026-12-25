// #6310, RFC-0151 D8 at L4: the sensitivity of each verdict to each C,
// RFC-0150 S7.R10.

//! How far each callback's execution time can grow before a verdict changes.
//!
//! Most execution times are stated by hand, the weakest evidence, so a
//! `Meets` says little until the reviewer knows how close it is. For every
//! callback with a stated C this pass finds the largest C that keeps every
//! verdict that holds today: a callback that meets its deadline still meets
//! it, and one that meets a miss requirement (`MeetsWeaklyHard`) still meets
//! that requirement or its deadline, with every other C held where it is.
//! The difference is the callback's headroom.
//!
//! The search is a binary search over [`crate::rta::analyse`]. It returns the
//! largest such C because the bound is monotone in each C: every term of the
//! response time (the job's own run, the releases counted before and after it
//! starts, the blocking term, a server's carried-in job) is non-decreasing in
//! every C, and a larger C never shortens a busy period, so a job's misses
//! in any window only grow. A verdict that misses or cannot be analysed is
//! not kept by the search, because a larger C cannot make it hold.

use serde::Serialize;

use crate::rta::{Core, Outcome, Verdict, analyse};

/// The largest window the analysis works in (one hour, in µs): a C beyond it
/// is not a bound anyone can use, so the search stops there.
const MAX_C_US: u64 = 3_600_000_000;

/// A headroom below this share of C is tight: an execution time stated by
/// hand is routinely wrong by more than that.
pub const TIGHT_HEADROOM_PERCENT: u64 = 20;

// GitHub #6330 (RFC-0151 M6): the sensitivity view's rows, per core.
/// One core's sensitivity: a row per callback with a stated C.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CoreHeadroom {
    /// The core, or `None` on an image whose work is not placed on a core.
    pub core: Option<u32>,
    /// One row per callback with a stated C, in the order the core lists
    /// them.
    pub rows: Vec<Headroom>,
}

/// One callback's sensitivity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Headroom {
    pub callback: String,
    /// Its C as stated.
    pub c_us: u64,
    /// The largest C that keeps every verdict that holds; `None` when none
    /// depends on it below the search's one-hour limit.
    pub max_c_us: Option<u64>,
    /// The callback whose verdict is lost first above `max_c_us`.
    pub limited_by: Option<String>,
}

impl Headroom {
    /// How much C can grow, in µs.
    pub fn headroom_us(&self) -> Option<u64> {
        self.max_c_us.map(|m| m - self.c_us)
    }

    /// Whether the headroom is under [`TIGHT_HEADROOM_PERCENT`] of C.
    pub fn is_tight(&self) -> bool {
        self.headroom_us().is_some_and(|h| {
            h.saturating_mul(100) < self.c_us.saturating_mul(TIGHT_HEADROOM_PERCENT)
        })
    }
}

/// The headroom of every callback on the core that states a C.
pub fn sensitivity(core: &Core) -> Vec<Headroom> {
    let held: Vec<(String, Holds)> = analyse(core)
        .into_iter()
        .filter_map(|v| holds(&v.outcome).map(|h| (v.callback, h)))
        .collect();
    core.tasks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| t.c_us.map(|c| (i, t.name.clone(), c)))
        .map(|(i, name, c)| headroom_of(core, i, name, c, &held))
        .collect()
}

/// What a verdict that holds must keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holds {
    /// Its deadline, every job.
    Hard,
    /// Its miss requirement: a `MeetsWeaklyHard`, or better.
    WeaklyHard,
}

fn holds(o: &Outcome) -> Option<Holds> {
    match o {
        Outcome::Meets { .. } => Some(Holds::Hard),
        Outcome::MeetsWeaklyHard { .. } => Some(Holds::WeaklyHard),
        Outcome::Misses { .. } | Outcome::Unbounded { .. } | Outcome::Refused { .. } => None,
    }
}

/// The first callback of `held` whose verdict no longer holds with task
/// `i`'s C set to `c`, if any.
fn lost(core: &Core, i: usize, c: u64, held: &[(String, Holds)]) -> Option<String> {
    let mut trial = core.clone();
    trial.tasks[i].c_us = Some(c);
    let verdicts: Vec<Verdict> = analyse(&trial);
    held.iter()
        .find(|(name, need)| {
            let now = verdicts
                .iter()
                .find(|v| v.callback == *name)
                .and_then(|v| holds(&v.outcome));
            !matches!(
                (need, now),
                (Holds::Hard, Some(Holds::Hard)) | (Holds::WeaklyHard, Some(_))
            )
        })
        .map(|(name, _)| name.clone())
}

fn headroom_of(core: &Core, i: usize, name: String, c: u64, held: &[(String, Holds)]) -> Headroom {
    let none = |name| Headroom {
        callback: name,
        c_us: c,
        max_c_us: None,
        limited_by: None,
    };
    if held.is_empty() || c >= MAX_C_US {
        return none(name);
    }
    // Grow until a verdict is lost, doubling the step: `lo` keeps every one,
    // `hi` loses one.
    let mut lo = c;
    let mut step = c.max(1);
    let (mut hi, mut first) = loop {
        let probe = lo.saturating_add(step).min(MAX_C_US);
        if let Some(m) = lost(core, i, probe, held) {
            break (probe, m);
        }
        if probe == MAX_C_US {
            return none(name);
        }
        lo = probe;
        step = step.saturating_mul(2);
    };
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        match lost(core, i, mid, held) {
            Some(m) => {
                hi = mid;
                first = m;
            }
            None => lo = mid,
        }
    }
    Headroom {
        callback: name,
        c_us: c,
        max_c_us: Some(lo),
        limited_by: Some(first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rta::{Arrival, Evidence, Queue, Service, Suspension, Task};

    fn task(name: &str, level: usize, c: u64, t: u64, d: u64) -> Task {
        Task {
            refused: None,
            name: name.into(),
            level,
            rank: 0,
            c_us: Some(c),
            suspension: Some(Suspension::None),
            queue: Queue::NotAQueue,
            evidence: Evidence::Declared,
            arrival: Some(Arrival {
                period_us: t,
                jitter_us: 0,
            }),
            d_us: Some(d),
            service: Service::Direct,
            unbounded: None,
            np_with: vec![],
            extra_pass: false,
            bursts: false,
            tick_released: false,
            miss: None,
            c_unstated: None,
        }
    }

    fn core(tasks: Vec<Task>) -> Core {
        Core {
            tasks,
            level_order: vec![],
            backend: Some(vec![]),
            backend_unstated: None,
            overheads: crate::rta::Overheads::zero(),
            spans_cores: false,
            pass_facts: Some(std::collections::BTreeMap::new()),
            pass_unbounded: Vec::new(),
            slot_rmw_unstated: false,
            rmw_locks: Some(vec![]),
            interrupts: Some(vec![]),
            pass_tail: None,
            pass_tail_measured: false,
            executor_capacity: None,
            tail_pieces: Vec::new(),
            boot_level: None,
            drain_link: None,
            pass_wake: None,
            reaction_hook: Default::default(),
        }
    }

    fn of<'a>(h: &'a [Headroom], name: &str) -> &'a Headroom {
        h.iter().find(|x| x.callback == name).unwrap()
    }

    // By hand: A (C 1, T 4), B (C 2, T 6), C (C 3, T 12), one per level,
    // deadlines equal to periods; R_C = 10.
    // C alone: R_C = C_C + ⌈R/4⌉ + 2⌈R/6⌉. With C_C = 5, R = 12 (5+3+4) meets
    // 12; with C_C = 6, R reaches 13, past 12. So C's max is 5.
    // A, holding B and C where they are: with C_A = 2, R_C iterates
    // 3 + 2⌈R/4⌉ + 2⌈R/6⌉ through 7, 11, 13, past 12. So A's max is 1, no
    // headroom at all, and C is what limits it.
    #[test]
    fn golden_headroom_by_hand() {
        let h = sensitivity(&core(vec![
            task("a", 0, 1, 4, 4),
            task("b", 1, 2, 6, 6),
            task("c", 2, 3, 12, 12),
        ]));
        let c = of(&h, "c");
        assert_eq!(c.max_c_us, Some(5));
        assert_eq!(c.limited_by.as_deref(), Some("c"));
        assert_eq!(c.headroom_us(), Some(2));
        let a = of(&h, "a");
        assert_eq!(a.max_c_us, Some(1));
        assert_eq!(a.limited_by.as_deref(), Some("c"));
        assert!(a.is_tight());
        assert!(!c.is_tight());
    }

    // The search's answer is a boundary: the max keeps every Meets and one
    // more microsecond loses one.
    #[test]
    fn the_answer_is_the_boundary() {
        let k = core(vec![
            task("a", 0, 7, 50, 50),
            task("b", 1, 11, 80, 60),
            task("c", 2, 13, 200, 190),
        ]);
        let held: Vec<(String, Holds)> = analyse(&k)
            .into_iter()
            .filter_map(|v| holds(&v.outcome).map(|h| (v.callback, h)))
            .collect();
        assert_eq!(held.len(), 3);
        for (i, h) in sensitivity(&k).iter().enumerate() {
            let m = h.max_c_us.unwrap();
            assert!(lost(&k, i, m, &held).is_none(), "{h:?}");
            assert!(lost(&k, i, m + 1, &held).is_some(), "{h:?}");
        }
    }

    // The monotonicity the search rests on, sampled: a larger C never turns
    // a lost Meets back.
    #[test]
    fn a_lost_meets_stays_lost_as_c_grows() {
        let k = core(vec![
            task("a", 0, 3, 20, 20),
            task("b", 0, 4, 30, 30),
            task("c", 1, 5, 40, 40),
        ]);
        let held: Vec<(String, Holds)> = ["a", "b", "c"]
            .map(|n| (n.to_string(), Holds::Hard))
            .to_vec();
        for i in 0..3 {
            let mut was_lost = false;
            for c in 1..60 {
                let now = lost(&k, i, c, &held).is_some();
                assert!(!was_lost || now, "task {i}, C {c}");
                was_lost = now;
            }
        }
    }

    // A met miss requirement is a verdict too: the search keeps it, and its
    // own headroom ends where the requirement stops holding, not at the
    // deadline it already misses.
    #[test]
    fn a_met_miss_requirement_is_kept() {
        // The set of the (m, K) rule's own golden: k (C 6, T 10, D 11) under
        // h (C 5, T 14) misses only the second job of a busy period, which
        // "at most 2 in any 3" tolerates.
        let mut b = task("b", 1, 6, 10, 11);
        b.miss = Some(crate::rta::MissTolerance {
            in_window: Some((2, 3)),
            consecutive: None,
        });
        let k = core(vec![task("a", 0, 5, 14, 14), b]);
        let base = analyse(&k);
        assert!(
            matches!(
                base.iter().find(|v| v.callback == "b").unwrap().outcome,
                Outcome::MeetsWeaklyHard { .. }
            ),
            "{base:?}"
        );
        let held: Vec<(String, Holds)> = base
            .into_iter()
            .filter_map(|v| holds(&v.outcome).map(|h| (v.callback, h)))
            .collect();
        let h = sensitivity(&k);
        let hb = of(&h, "b");
        let m = hb.max_c_us.expect("a limit");
        assert!(m >= 6, "{hb:?}");
        assert!(lost(&k, 1, m, &held).is_none(), "{hb:?}");
        assert_eq!(lost(&k, 1, m + 1, &held).as_deref(), Some("b"), "{hb:?}");
    }

    // Nothing meets, so nothing limits a C.
    #[test]
    fn no_meets_no_limit() {
        let h = sensitivity(&core(vec![task("a", 0, 9, 10, 5)]));
        assert_eq!(h[0].max_c_us, None);
        assert_eq!(h[0].limited_by, None);
        assert!(!h[0].is_tight());
    }

    // A callback with no stated C has no headroom to report.
    #[test]
    fn an_unstated_c_is_skipped() {
        let mut b = task("b", 1, 1, 10, 10);
        b.c_us = None;
        let h = sensitivity(&core(vec![task("a", 0, 1, 10, 10), b]));
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].callback, "a");
    }
}
