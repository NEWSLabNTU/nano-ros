//! A chain route's bound, segment by segment, and its verdict.
//!
//! Every term of a segment is either known, with the evidence it rests on,
//! or a [`Gap`] that says why it is not. [`RouteVerdict::new`] sums the known
//! terms and decides the verdict from the gaps, so a route is `Bounded` only
//! when no term is missing: no verdict is `Bounded` with an absent premise,
//! which [`RouteVerdict::check`] re-checks on any value, however built.

// RFC-0154 D1 and D5 (#6650).

use serde::Serialize;

use crate::merge::{Absent, CallbackRef, Hop, Premised};

/// Why a term has no bound.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Gap {
    /// A fact nobody states: what the missing-fact report lists. Stating it
    /// closes the gap.
    Fact(Absent),
    /// The arrivals and response times did not settle within the fixed
    /// point's round cap, so this term kept growing.
    Unsettled,
    /// The step's response-time analysis gives no bound: it is not shown
    /// to meet its deadline, or its own analysis has no rule for it. `why` is that
    /// analysis's reason.
    Step {
        /// The step.
        step: CallbackRef,
        /// Why its analysis gives no bound.
        why: String,
    },
    /// The step's queue can overwrite an unread message, so a message on the
    /// hop may never be taken (S3.R7): the hop is not bounded by the step's
    /// response time.
    Overwrite {
        /// The step.
        step: CallbackRef,
        /// The subscription whose queue overwrites.
        endpoint: String,
        /// The queue analysis's reason, with its depth and backlog.
        why: String,
    },
    /// The step runs outside this image, so the hop into it crosses a
    /// transport this build does not analyse yet. No contract key closes
    /// this gap.
    NotAnalysed {
        /// The step.
        step: CallbackRef,
        /// What is not analysed.
        what: String,
    },
}

impl Gap {
    /// The contract fact this gap asks for, when stating one would close it.
    #[must_use]
    pub fn missing_fact(&self) -> Option<&Absent> {
        match self {
            Gap::Fact(a) => Some(a),
            _ => None,
        }
    }
}

/// One term of a segment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Term {
    /// What it is: `source-gap`, `sampling`, `sync-wait`, `timeout`,
    /// `response`.
    pub name: &'static str,
    /// Its bound, or why it has none. On the wire, `{"known": …}` or
    /// `{"gap": …}`, never Rust's `Ok`/`Err`.
    #[serde(serialize_with = "wire_value")]
    pub value: Result<Premised, Gap>,
    /// For a term with a gap, what it would add once the gap is closed: an
    /// analysis's number held back because it rests on an unstated premise.
    /// A term whose number is already held by another (a second premise of
    /// one response time) holds 0. `None` when nothing is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Premised>,
}

/// A term's value as its wire form names it.
fn wire_value<S: serde::Serializer>(v: &Result<Premised, Gap>, s: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Wire<'a> {
        Known(&'a Premised),
        Gap(&'a Gap),
    }
    match v {
        Ok(p) => Wire::Known(p).serialize(s),
        Err(g) => Wire::Gap(g).serialize(s),
    }
}

impl Term {
    /// A known term.
    #[must_use]
    pub fn known(name: &'static str, p: Premised) -> Self {
        Self {
            name,
            value: Ok(p),
            held: None,
        }
    }

    /// A term with no bound.
    #[must_use]
    pub fn gap(name: &'static str, g: Gap) -> Self {
        Self {
            name,
            value: Err(g),
            held: None,
        }
    }

    /// A term with no bound, whose number `held` is held back until `g` is
    /// closed.
    #[must_use]
    pub fn held(name: &'static str, g: Gap, held: Premised) -> Self {
        Self {
            name,
            value: Err(g),
            held: Some(held),
        }
    }
}

/// One step of a route with the hop into it, bounded by the lemma that
/// matches the hop (D5 step 3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Segment {
    /// The step.
    pub step: CallbackRef,
    /// The hop into it.
    pub hop: Hop,
    /// Its terms, summed.
    pub terms: Vec<Term>,
}

/// A construct the composition has no sound rule for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refusal {
    /// What it is, in the user's words.
    pub construct: String,
    /// The rule that refuses it.
    pub rule: String,
}

/// A route's verdict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Verdict {
    /// Every reaction and every data age along the route is at most
    /// `bound`.
    Bounded {
        /// The bound, µs, with the weakest evidence of its terms.
        bound: Premised,
    },
    /// No finite bound follows from what is stated.
    Unbounded {
        /// Every term with no bound: its segment's index and the gap.
        gaps: Vec<(usize, Gap)>,
        /// What the bound would be once every gap is stated, when each gap's
        /// term holds a number: never a bound, only what stating the
        /// missing facts would show.
        #[serde(skip_serializing_if = "Option::is_none")]
        would_be: Option<Premised>,
    },
    /// The route holds a construct the analysis has no sound rule for.
    Unanalysable(Refusal),
}

/// What the chain requires of the route, and whether the bound keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Judged {
    /// The chain states no `max_latency`.
    NoRequirement,
    /// The bound is at most the requirement.
    Meets {
        /// The requirement, µs.
        max_latency_us: u64,
    },
    /// The bound exceeds the requirement.
    Misses {
        /// The requirement, µs.
        max_latency_us: u64,
    },
    /// The route has no bound to judge.
    NotShown {
        /// The requirement, µs.
        max_latency_us: u64,
    },
}

/// One input route of an event chain, bounded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteVerdict {
    /// The `event_chains` entry.
    pub chain: String,
    /// Which of the chain's input routes, from 0.
    pub input_route_index: usize,
    /// The premises of answering reaction time and data age with one bound
    /// (Günzel et al., ECRTS 2023), recorded with the verdict.
    pub premises: Vec<&'static str>,
    /// Each step with its terms, source first.
    pub segments: Vec<Segment>,
    /// The verdict.
    pub verdict: Verdict,
    /// The chain's `max_latency`, µs, when it states one.
    pub max_latency_us: Option<u64>,
    /// The chain's `miss` requirement, when it states one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<crate::merge::ChainMiss>,
}

// GitHub #6329 (RFC-0150 S7.R8 on a chain).
/// A chain's `miss` requirement, judged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MissJudged {
    /// The bound is within `max_latency`, so no job misses (S7.R8: Meets
    /// implies zero misses), and any `miss` requirement holds.
    Holds,
    /// The bound is above `max_latency`. Whether at most m of K jobs miss
    /// needs a weakly-hard analysis of the chain, which is not made, so the
    /// requirement is not shown.
    NotAnalysed,
    /// The route has no bound, or the chain states no `max_latency` to miss.
    NotShown,
}

/// The premises under which one bound answers both metrics.
pub const ONE_BOUND_PREMISES: &[&str] = &[
    "each step reads the latest value its hop delivers (no message is skipped by a queue)",
    "the source keeps producing within its longest gap",
];

impl RouteVerdict {
    /// The route's verdict from its segments: `Unanalysable` with
    /// `refusal`, else `Unbounded` naming every gap, else `Bounded` by the
    /// sum of every term.
    #[must_use]
    pub fn new(
        chain: impl Into<String>,
        input_route_index: usize,
        segments: Vec<Segment>,
        refusal: Option<Refusal>,
        max_latency_us: Option<u64>,
    ) -> Self {
        let verdict = verdict_of(&segments, refusal);
        Self {
            chain: chain.into(),
            input_route_index,
            premises: ONE_BOUND_PREMISES.to_vec(),
            segments,
            verdict,
            max_latency_us,
            miss: None,
        }
    }

    /// The route with the chain's `miss` requirement.
    #[must_use]
    pub fn with_miss(mut self, miss: Option<crate::merge::ChainMiss>) -> Self {
        self.miss = miss;
        self
    }

    /// The chain's `miss` requirement judged, when it states one.
    #[must_use]
    pub fn miss_judged(&self) -> Option<MissJudged> {
        self.miss?;
        Some(match self.judged() {
            Judged::Meets { .. } => MissJudged::Holds,
            Judged::Misses { .. } => MissJudged::NotAnalysed,
            Judged::NotShown { .. } | Judged::NoRequirement => MissJudged::NotShown,
        })
    }

    /// The bound, when the route has one.
    #[must_use]
    pub fn bound(&self) -> Option<Premised> {
        match self.verdict {
            Verdict::Bounded { bound } => Some(bound),
            _ => None,
        }
    }

    /// The bound against the chain's `max_latency`.
    #[must_use]
    pub fn judged(&self) -> Judged {
        let Some(max_latency_us) = self.max_latency_us else {
            return Judged::NoRequirement;
        };
        match self.bound() {
            Some(b) if b.us <= max_latency_us => Judged::Meets { max_latency_us },
            Some(_) => Judged::Misses { max_latency_us },
            None => Judged::NotShown { max_latency_us },
        }
    }

    /// The facts that would close this route's gaps, deduplicated, in
    /// order: the missing-fact report.
    #[must_use]
    pub fn missing(&self) -> Vec<&Absent> {
        let mut out: Vec<&Absent> = Vec::new();
        if let Verdict::Unbounded { gaps, .. } = &self.verdict {
            for (_, g) in gaps {
                if let Some(a) = g.missing_fact()
                    && !out.contains(&a)
                {
                    out.push(a);
                }
            }
        }
        out
    }

    /// Whether the verdict follows from the segments: a `Bounded` route has
    /// no gap and its bound is the sum of its terms; an `Unbounded` one names
    /// exactly the gaps of its terms. `Err` names the broken rule.
    pub fn check(&self) -> Result<(), String> {
        let gaps = gaps_of(&self.segments);
        match &self.verdict {
            Verdict::Bounded { bound } => {
                if let Some((i, g)) = gaps.first() {
                    return Err(format!(
                        "it is bounded, and segment {i} has a term with no bound: {g:?}"
                    ));
                }
                let sum = sum_of(&self.segments).map(|p| p.us);
                if sum != Some(bound.us) {
                    return Err(format!(
                        "its bound {} µs is not the sum of its terms ({sum:?})",
                        bound.us
                    ));
                }
                Ok(())
            }
            Verdict::Unbounded { gaps: stated, .. } => {
                if stated.is_empty() {
                    return Err("it is unbounded, and names no gap".to_string());
                }
                if *stated != gaps {
                    return Err(format!(
                        "it names the gaps {stated:?}, and its terms have {gaps:?}"
                    ));
                }
                Ok(())
            }
            Verdict::Unanalysable(_) => Ok(()),
        }
    }
}

/// Every term with no bound, by segment.
fn gaps_of(segments: &[Segment]) -> Vec<(usize, Gap)> {
    segments
        .iter()
        .enumerate()
        .flat_map(|(i, s)| {
            s.terms
                .iter()
                .filter_map(move |t| t.value.as_ref().err().map(|g| (i, g.clone())))
        })
        .collect()
}

/// The sum of every term, with the weakest evidence; `None` when a term has
/// no bound.
fn sum_of(segments: &[Segment]) -> Option<Premised> {
    let mut us: u64 = 0;
    let mut evidence = Vec::new();
    for t in segments.iter().flat_map(|s| &s.terms) {
        let p = t.value.as_ref().ok()?;
        us = us.saturating_add(p.us);
        evidence.push(p.evidence);
    }
    Some(Premised::new(
        us,
        nros_orchestration_ir::evidence::Evidence::weakest(evidence)
            .unwrap_or(nros_orchestration_ir::evidence::Evidence::Declared),
    ))
}

/// The sum of every term's bound or held number; `None` when a term with a
/// gap holds none.
fn would_be(segments: &[Segment]) -> Option<Premised> {
    let mut us: u64 = 0;
    let mut evidence = Vec::new();
    for t in segments.iter().flat_map(|s| &s.terms) {
        let p = match &t.value {
            Ok(p) => *p,
            Err(_) => t.held?,
        };
        us = us.saturating_add(p.us);
        evidence.push(p.evidence);
    }
    Some(Premised::new(
        us,
        nros_orchestration_ir::evidence::Evidence::weakest(evidence)
            .unwrap_or(nros_orchestration_ir::evidence::Evidence::Declared),
    ))
}

fn verdict_of(segments: &[Segment], refusal: Option<Refusal>) -> Verdict {
    if let Some(r) = refusal {
        return Verdict::Unanalysable(r);
    }
    let gaps = gaps_of(segments);
    if !gaps.is_empty() {
        return Verdict::Unbounded {
            gaps,
            would_be: would_be(segments),
        };
    }
    match sum_of(segments) {
        Some(bound) => Verdict::Bounded { bound },
        None => unreachable!("a route with no gap has a bound on every term"),
    }
}

#[cfg(test)]
mod tests {
    use nros_orchestration_ir::evidence::Evidence;

    use super::*;
    use crate::merge::InputKind;

    fn step(name: &str, terms: Vec<Term>) -> Segment {
        Segment {
            step: CallbackRef {
                node: "/n".into(),
                callback: name.into(),
            },
            hop: Hop {
                topic: format!("/{name}/in"),
                kind: InputKind::Triggering,
            },
            terms,
        }
    }

    fn us(v: u64, e: Evidence) -> Premised {
        Premised::new(v, e)
    }

    #[test]
    fn a_route_whose_terms_are_all_known_is_bounded_by_their_sum() {
        let r = RouteVerdict::new(
            "c",
            0,
            vec![
                step(
                    "a",
                    vec![
                        Term::known("source-gap", us(10_000, Evidence::Declared)),
                        Term::known("response", us(500, Evidence::Measured)),
                    ],
                ),
                step(
                    "b",
                    vec![Term::known("response", us(700, Evidence::Measured))],
                ),
            ],
            None,
            Some(11_000),
        );
        assert_eq!(r.bound(), Some(us(11_200, Evidence::Declared)));
        assert_eq!(
            r.judged(),
            Judged::Misses {
                max_latency_us: 11_000
            }
        );
        r.check().unwrap();
    }

    #[test]
    fn one_missing_term_makes_the_route_unbounded_and_names_every_gap() {
        let min_rate = Absent::on("/ext", "min_rate", "its longest gap");
        let r = RouteVerdict::new(
            "c",
            0,
            vec![
                step(
                    "a",
                    vec![
                        Term::gap("source-gap", Gap::Fact(min_rate.clone())),
                        Term::known("response", us(500, Evidence::Measured)),
                    ],
                ),
                step("b", vec![Term::gap("response", Gap::Unsettled)]),
            ],
            None,
            Some(50_000),
        );
        assert_eq!(r.bound(), None);
        assert_eq!(
            r.judged(),
            Judged::NotShown {
                max_latency_us: 50_000
            }
        );
        assert_eq!(r.missing(), vec![&min_rate]);
        let Verdict::Unbounded { gaps, .. } = &r.verdict else {
            panic!("{:?}", r.verdict)
        };
        assert_eq!(gaps.len(), 2);
        r.check().unwrap();
    }

    #[test]
    fn a_gap_that_no_contract_key_closes_is_not_a_missing_fact() {
        let r = RouteVerdict::new(
            "c",
            0,
            vec![step(
                "a",
                vec![Term::gap(
                    "response",
                    Gap::NotAnalysed {
                        step: CallbackRef {
                            node: "/far".into(),
                            callback: "p".into(),
                        },
                        what: "the transport hop out of this image".into(),
                    },
                )],
            )],
            None,
            None,
        );
        assert!(matches!(r.verdict, Verdict::Unbounded { .. }));
        assert!(r.missing().is_empty());
    }

    #[test]
    fn a_refusal_wins_over_gaps_and_bounds() {
        let r = RouteVerdict::new(
            "c",
            0,
            vec![step("a", vec![Term::gap("response", Gap::Unsettled)])],
            Some(Refusal {
                construct: "a one-shot source".into(),
                rule: "out of the steady-state analysis".into(),
            }),
            None,
        );
        assert!(matches!(r.verdict, Verdict::Unanalysable(_)));
        assert_eq!(r.judged(), Judged::NoRequirement);
    }

    #[test]
    fn check_refuses_a_bounded_verdict_resting_on_an_absent_premise() {
        let mut r = RouteVerdict::new(
            "c",
            0,
            vec![step(
                "a",
                vec![Term::known("response", us(5, Evidence::Measured))],
            )],
            None,
            None,
        );
        r.check().unwrap();
        r.segments[0].terms.push(Term::gap(
            "source-gap",
            Gap::Fact(Absent::on("/ext", "min_rate", "its longest gap")),
        ));
        let e = r.check().unwrap_err();
        assert!(e.contains("no bound"), "{e}");
    }

    #[test]
    fn check_refuses_a_bound_that_is_not_the_sum_or_an_empty_unbounded() {
        let mut r = RouteVerdict::new(
            "c",
            0,
            vec![step(
                "a",
                vec![Term::known("response", us(5, Evidence::Measured))],
            )],
            None,
            None,
        );
        r.verdict = Verdict::Bounded {
            bound: us(4, Evidence::Measured),
        };
        assert!(r.check().unwrap_err().contains("not the sum"));
        r.verdict = Verdict::Unbounded {
            gaps: vec![],
            would_be: None,
        };
        assert!(r.check().unwrap_err().contains("names no gap"));
    }
}
