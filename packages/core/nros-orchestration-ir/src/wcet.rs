//! A declared execution-time bound, keyed on a named measurement
//! profile.
//!
//! This is the DECLARATION half. The bench defines the measurement artifact
//! (`nros.wcet.measurements/1`); the two are different objects and keeping them
//! apart is the spine of the design. A measurement is evidence produced by a
//! bench on one part; a declaration is a claim a project makes about a context,
//! reviewable on its own terms.
//!
//! # A measured maximum is NOT a WCET, and this module refuses to pretend
//!
//! The literature is unambiguous: the longest time observed over N runs is a
//! **high-water mark**, not a bound. "As it is generally impossible to observe
//! all potential executions of a real-world program, this approach cannot
//! provide any guarantees about the calculated WCET estimate" (Wilhelm et al.,
//! *The Worst-Case Execution Time Problem*). Measurement-based estimates are
//! optimistic by an unknown amount.
//!
//! An earlier version of this module converted max_cycles straight into
//! `exec_ms` and called the result a WCET. That is the absent-number failure wearing
//! better clothes: that one is about an ABSENT number counted as zero, and this
//! would have been an UNDER-estimate counted as measured. Both make a chain
//! look more feasible than the evidence supports, and the second is worse for
//! being hard to see.
//!
//! So the observation and the bound are different fields, and observation alone
//! yields NOTHING:
//!
//! * `max_observed_cycles` — what the bench saw. Evidence, never a bound.
//! * `bound_cycles` — an explicit upper bound, e.g. from static analysis.
//! * `margin_percent` — the industrial practice of inflating the high-water
//!   mark (commonly ~20%, a figure with "very little justification … save for
//!   historical confidence"). Declaring it is how a project says which
//!   unjustified number it chose.
//!
//! A profile that declares neither a bound nor a margin produces no `exec_ms`.
//! That is the point: it still records the measurement, and it refuses to let
//! the measurement masquerade as a guarantee.
//!
//! # Why cycles, converted here
//!
//! `ros-launch-manifest-sched` takes `MapperPath::exec_ms` in MILLISECONDS by
//! cross-repo design agreement ("no invented WCET"), while the bench measures
//! cycles. So a declaration carries cycles PLUS the profile's `clock_hz` and
//! the conversion happens here — a named, testable step rather than arithmetic
//! in a human's head. Eclipse AMALTHEA/APP4MC reached the same shape
//! independently: demand is declared in ticks, and "to obtain execution times,
//! the number of ticks is divided by the individual frequency of each
//! processing unit."
//!
//! # The invariant that outranks the rest
//!
//! **Absent stays representable and stays the DEFAULT.** No boundary acquires a
//! bound by omission, inheritance, or a family fallback.
//! `ChainFeasibleWithoutWcet` firing for an undeclared boundary is the CORRECT
//! output; success is that it names fewer boundaries over time, never that it
//! goes quiet.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::evidence::Evidence;

/// What a bench observed at one boundary, plus optionally a BOUND derived from
/// it.
///
/// The two are separate fields on purpose. `max_observed_cycles` is evidence;
/// `bound_cycles` is a claim. Conflating them is what lets a high-water mark
/// become a scheduling input without anyone deciding that it should.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoundaryWcet {
    /// Shortest run seen. Carried for audit: a maximum with no spread is not
    /// reviewable.
    pub min_observed_cycles: u64,
    /// Longest run seen — the high-water mark. NOT a bound.
    pub max_observed_cycles: u64,
    /// How many runs the maximum is a maximum OF. A high-water mark over 3
    /// samples and over 3 million are different claims.
    pub iterations: u64,
    /// An explicit upper bound, when one exists — typically from static
    /// analysis, which is the only method that can produce a guarantee. When
    /// present this is what converts, and `margin_percent` is not consulted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_cycles: Option<u64>,
    /// How `bound_cycles` was obtained. A bound that names no method is one
    /// somebody wrote down, so it is `declared` evidence whatever its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_method: Option<BoundMethod>,
    /// Whether this code waits in the middle of its run (a synchronous call,
    /// a blocking read, socket I/O): `"none"`, `"unbounded"`, or
    /// `{ s_us = N }`, the most it waits in all per run, in microseconds. A
    /// wait is not in the cycles above, so it is stated beside them. Absent
    /// is unstated, which the response-time analysis reports as a gap.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::rta::stated_suspension"
    )]
    pub suspension: Option<crate::rta::Suspension>,
}

/// How an explicit bound was obtained: the tool that produced it, so a
/// reviewer can rerun it.
// #6457: the method fixes the bound's evidence level (RFC-0150 §6.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum BoundMethod {
    /// Static analysis of the binary for the target (aiT, OTAWA, ...).
    Static { tool: String },
    /// A measurement-based probabilistic bound (pWCET), exceeded with at
    /// most `exceedance` probability per run.
    Probabilistic { tool: String, exceedance: f64 },
}

impl BoundMethod {
    /// The evidence level a bound obtained this way carries.
    #[must_use]
    pub fn evidence(&self) -> Evidence {
        match self {
            BoundMethod::Static { .. } => Evidence::Static,
            BoundMethod::Probabilistic { .. } => Evidence::Probabilistic,
        }
    }
}

/// A named measurement context, and the boundaries measured in it.
///
/// The name (`stm32f4-168mhz-release`) is the load-bearing part: a bound
/// belongs to a CONTEXT, not to code. A board id would be a profile with one
/// member; a platform family would be a profile that omits the clock rate it
/// needs anyway.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WcetProfile {
    pub cpu: String,
    /// `Option` because the bench artifact cannot read the part's clock and
    /// says so (`convertible_to_time: false`). A profile without it is still
    /// valid and still auditable — it simply yields no `exec_ms`, which is a
    /// different thing from yielding zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_hz: Option<u64>,
    pub profile: String,
    /// The commit the measurement was taken at. Recorded so a reviewer CAN ask
    /// whether it still describes this callback; the WCET design deliberately does not
    /// claim to decide that automatically, because nothing in a file can know.
    pub measured_at_commit: String,
    /// Carried even though 0403's bench refuses to emit measurements from a
    /// dead counter — so a HAND-written declaration cannot quietly claim to be
    /// measured when it was not.
    pub counter_valid: bool,
    /// Where the numbers came from, e.g. `nros.wcet.measurements/1`.
    pub source: String,
    /// Percentage added to `max_observed_cycles` to obtain a bound, when no
    /// `bound_cycles` is declared. ~20% is the common industrial figure, and
    /// the literature is blunt that it has "very little justification … save
    /// for historical confidence". Requiring it to be WRITTEN DOWN does not
    /// make it justified; it makes it visible and reviewable, which is the most
    /// this schema can honestly offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_percent: Option<f64>,
    /// What the measurement run actually exercised — input classes, cache
    /// state, worst path if known. Free text, because anything structured here
    /// would imply a rigour the bench does not have.
    ///
    /// `None` is an admission, not an omission: measurement-based estimation is
    /// only as good as its coverage, and this tree's bench runs fixed synthetic
    /// inputs. A reviewer reading `None` should discount accordingly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<String>,
    /// Keyed `"<node_fqn>/<path_name>"` — rlm's own boundary identity, so its
    /// `boundaries_without_wcet` list and these declarations join by set
    /// difference rather than by judgement.
    #[serde(default)]
    pub boundaries: BTreeMap<String, BoundaryWcet>,
    /// The cost of each node's pass-tail pieces, keyed by the node's FQN:
    /// `[pieces."/n".tick]`, `[pieces."/n".parameters]`,
    /// `[pieces."/n".lifecycle]`, each entry shaped as a boundary's. A
    /// separate table, because a boundary key is `<node_fqn>/<path_name>` and
    /// a path may be named anything, `tick` included: a piece keyed into that
    /// space could not be told from a path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pieces: BTreeMap<String, NodePieces>,
    /// The cost of the application's hooks the executor calls under its
    /// lock, outside any callback's own code: `[hooks.reaction]`, shaped as a
    /// boundary's. Not keyed by node: an executor, not a node, holds a hook.
    #[serde(default, skip_serializing_if = "Hooks::is_empty")]
    pub hooks: Hooks,
}

/// The application's hooks in a [`WcetProfile`], each stated as a boundary
/// is. An entry left out is unstated, never zero.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hooks {
    /// One run of the reaction hook the contract monitors call when a
    /// supervised route passes its deadline or a hazard is detected: the
    /// longest over every reaction it starts. Every executor the image's
    /// entry installs a hook on runs the same application function, so one
    /// entry states them all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction: Option<BoundaryWcet>,
}

impl Hooks {
    /// Whether it states no hook.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reaction.is_none()
    }
}

/// One node's pass-tail pieces in a [`WcetProfile`], each stated as a
/// boundary is. An entry left out is unstated, never zero.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodePieces {
    /// The component's `tick`, once at the end of a pass in which one of
    /// its own callbacks ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<BoundaryWcet>,
    /// One set-parameter request: the sum of its on-set callbacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<BoundaryWcet>,
    /// One lifecycle request with its transition callback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<BoundaryWcet>,
}

impl NodePieces {
    /// The entry for `kind`, if stated.
    #[must_use]
    pub fn get(&self, kind: crate::rta::PieceKind) -> Option<&BoundaryWcet> {
        use crate::rta::PieceKind;
        match kind {
            PieceKind::Tick => self.tick.as_ref(),
            PieceKind::Parameters => self.parameters.as_ref(),
            PieceKind::Lifecycle => self.lifecycle.as_ref(),
        }
    }
}

/// What a [`WcetProfile`] states for one entry: its bound in milliseconds,
/// the evidence of that bound, and its wait mid-run. Each is `None` when the
/// entry does not state it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatedCost {
    pub exec_ms: Option<f64>,
    pub evidence: Option<Evidence>,
    pub suspension: Option<crate::rta::Suspension>,
}

// RFC-0078 amendment 2026-10-07; populated by the phase-463 W7 profiler.
/// The host profile convention: `host-<arch>-<profile>`
/// (`host-x86_64-release`), `clock_hz = 0` (a host clock is not a fact of any
/// image, so nothing converts), populated by the host profiler and selectable
/// by the native image alone.
pub fn is_host_wcet_profile(name: &str) -> bool {
    name.starts_with("host-")
}

/// Why a declaration was rejected. Each variant is a claim that cannot be true
/// of a measured number, so accepting it would launder a guess into evidence.
#[derive(Clone, Debug, PartialEq)]
pub enum WcetError {
    /// A rate of zero converts every cycle count to infinity.
    ClockRateZero,
    /// 0403's bench refuses to emit measurements when the counter is dead, so
    /// this can only be reached by hand.
    CounterNotValid,
    /// A worst case below the best case is not a measurement of anything.
    MaxBelowMin {
        boundary: String,
        min: u64,
        max: u64,
    },
    /// A maximum over no samples.
    NoIterations { boundary: String },
    /// Not `node/path`, so it can never join rlm's boundary list — a
    /// declaration that silently applies to nothing.
    MalformedBoundaryKey { boundary: String },
    /// A `[pieces]` key that is not a node FQN, so it names no node.
    MalformedPieceNode { node: String },
    /// A bound below what was already OBSERVED. The observation is a witness:
    /// the code demonstrably took that long at least once.
    BoundBelowObserved {
        boundary: String,
        observed: u64,
        bound: u64,
    },
    /// A margin that shrinks the high-water mark rather than inflating it.
    /// A margin that is negative, NaN or infinite.
    MarginOutOfRange { margin_percent: f64 },
    /// A method named for a bound that is not there.
    MethodWithoutBound { boundary: String },
    /// An exceedance probability outside (0, 1).
    ExceedanceOutOfRange { boundary: String, exceedance: f64 },
}

impl std::fmt::Display for WcetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClockRateZero => write!(
                f,
                "clock_hz is 0 — every cycle count would convert to an infinite exec_ms"
            ),
            Self::CounterNotValid => write!(
                f,
                // issue 0403
                "counter_valid is false — the bench refuses to emit measurements from a dead \
                 cycle counter, so these numbers were not produced by it"
            ),
            Self::MaxBelowMin { boundary, min, max } => write!(
                f,
                "{boundary}: max_observed_cycles {max} is below min_observed_cycles {min} \
                 — not a measurement"
            ),
            Self::NoIterations { boundary } => {
                write!(f, "{boundary}: iterations is 0 — a maximum over no samples")
            }
            Self::MalformedBoundaryKey { boundary } => write!(
                f,
                "{boundary}: not `node/path`, so it can never match a boundary rlm reports \
                 and would apply to nothing"
            ),
            Self::MalformedPieceNode { node } => write!(
                f,
                "pieces.\"{node}\": not a node name (`/` then the node's path), so it \
                 states the cost of no node's pieces"
            ),
            Self::BoundBelowObserved {
                boundary,
                observed,
                bound,
            } => write!(
                f,
                "{boundary}: bound_cycles {bound} is below max_observed_cycles {observed} \
                 — the code was already seen taking longer than the bound claims it can"
            ),
            Self::MarginOutOfRange { margin_percent } => write!(
                f,
                "margin_percent {margin_percent} is not a finite, non-negative percentage — a \
                 margin inflates the high-water mark, it does not shrink it"
            ),
            Self::MethodWithoutBound { boundary } => write!(
                f,
                "{boundary}: bound_method names how a bound was obtained, and bound_cycles \
                 states no bound"
            ),
            Self::ExceedanceOutOfRange {
                boundary,
                exceedance,
            } => write!(
                f,
                "{boundary}: exceedance {exceedance} is not a probability above 0 and below 1"
            ),
        }
    }
}

impl WcetProfile {
    /// Every reason this declaration cannot be believed, not just the first.
    ///
    /// All of them, because a declaration is reviewed as a whole: reporting one
    /// error per edit-and-retry cycle is how a reviewer gives up and stops
    /// reading.
    pub fn validate(&self) -> Vec<WcetError> {
        let mut out = Vec::new();
        if self.clock_hz == Some(0) {
            out.push(WcetError::ClockRateZero);
        }
        if !self.counter_valid {
            out.push(WcetError::CounterNotValid);
        }
        // GitHub #6763 -- NaN compares false both ways, so the range is
        // checked as what a margin must be, not what it must not be.
        if let Some(m) = self.margin_percent
            && !(m.is_finite() && m >= 0.0)
        {
            out.push(WcetError::MarginOutOfRange { margin_percent: m });
        }
        for (boundary, b) in &self.boundaries {
            // The key is `<node_fqn>/<path_name>`, and a node FQN is a ROS
            // name: it BEGINS with `/` and may carry namespaces, so
            // `/perception/front/on_scan` is node `/perception/front`, path
            // `on_scan`. An earlier version required exactly two segments and
            // would have rejected every real boundary in the tree — caught by
            // testing against `mapper_input`'s own fixture.
            let malformed = match boundary.rsplit_once('/') {
                Some((node, path)) => node.is_empty() || path.is_empty() || node == "/",
                None => true,
            };
            if malformed {
                out.push(WcetError::MalformedBoundaryKey {
                    boundary: boundary.clone(),
                });
            }
            validate_entry(boundary, b, &mut out);
        }
        for (node, pieces) in &self.pieces {
            // GitHub #6820 -- a node FQN: `/` and at least one more
            // character, never ending in `/`.
            if !(node.starts_with('/') && node.len() > 1 && !node.ends_with('/')) {
                out.push(WcetError::MalformedPieceNode { node: node.clone() });
            }
            for kind in crate::rta::PieceKind::ALL {
                if let Some(b) = pieces.get(kind) {
                    let label = format!("pieces.\"{node}\".{}", kind.key());
                    validate_entry(&label, b, &mut out);
                }
            }
        }
        if let Some(b) = &self.hooks.reaction {
            validate_entry("hooks.reaction", b, &mut out);
        }
        out
    }

    /// Whether cycles can become milliseconds at all.
    ///
    /// Mirrors the artifact's own `convertible_to_time` field. A consumer that
    /// needs `ms` must check this rather than assume a rate — inventing one is
    /// the manufactured-WCET failure this flag exists to prevent.
    #[must_use]
    pub fn is_convertible_to_time(&self) -> bool {
        matches!(self.clock_hz, Some(hz) if hz > 0)
    }

    /// This boundary's declared BOUND in cycles, or `None` when the declaration
    /// only carries an observation.
    ///
    /// `bound_cycles` wins when present — an explicit bound, typically from
    /// static analysis, is a stronger claim than an inflated high-water mark
    /// and should not be silently overridden by a margin.
    #[must_use]
    pub fn bound_cycles(&self, boundary: &str) -> Option<u64> {
        self.entry_bound_cycles(self.boundaries.get(boundary)?)
    }

    /// [`Self::bound_cycles`] of one entry, a boundary or a piece.
    fn entry_bound_cycles(&self, b: &BoundaryWcet) -> Option<u64> {
        if let Some(explicit) = b.bound_cycles {
            return Some(explicit);
        }
        let margin = self.margin_percent?;
        let inflated = (b.max_observed_cycles as f64) * (1.0 + margin / 100.0);
        Some(crate::callback_record::ceil_up(inflated))
    }

    /// This boundary's `exec_ms`, or `None`.
    ///
    /// `None` covers four situations on purpose, and none of them is zero: the
    /// boundary is not declared, the profile has no clock rate, the rate is
    /// unusable, or — the one this module exists to enforce — the declaration
    /// carries an OBSERVATION but no bound. The caller propagates `None` into
    /// `MapperPath::exec_ms`, where rlm counts the boundary as undeclared and
    /// says so.
    #[must_use]
    pub fn exec_ms(&self, boundary: &str) -> Option<f64> {
        self.entry_exec_ms(self.boundaries.get(boundary)?)
    }

    /// [`Self::exec_ms`] of one entry, a boundary or a piece.
    fn entry_exec_ms(&self, b: &BoundaryWcet) -> Option<f64> {
        let hz = self.clock_hz.filter(|hz| *hz > 0)?;
        let cycles = self.entry_bound_cycles(b)?;
        Some((cycles as f64) / (hz as f64) * 1000.0)
    }

    /// Whether this boundary waits mid-run, `None` when it is not declared or
    /// does not say.
    #[must_use]
    pub fn suspension(&self, boundary: &str) -> Option<crate::rta::Suspension> {
        self.boundaries.get(boundary)?.suspension
    }

    /// The evidence level of this boundary's bound, `None` when it has none
    /// ([`Self::exec_ms`] is `None`).
    ///
    /// An explicit bound carries its method's level, or `declared` when it
    /// names none. An inflated high-water mark is `measured`: observed on the
    /// target, with a margin somebody chose. A high-water mark alone is no
    /// bound, so it has no level here.
    #[must_use]
    pub fn exec_evidence(&self, boundary: &str) -> Option<Evidence> {
        self.entry_evidence(self.boundaries.get(boundary)?)
    }

    /// [`Self::exec_evidence`] of one entry, a boundary or a piece.
    fn entry_evidence(&self, b: &BoundaryWcet) -> Option<Evidence> {
        self.entry_exec_ms(b)?;
        Some(match (&b.bound_cycles, &b.bound_method) {
            (Some(_), Some(m)) => m.evidence(),
            (Some(_), None) => Evidence::Declared,
            (None, _) => Evidence::Measured,
        })
    }

    /// What the profile states for `node`'s pass-tail piece of `kind`, from
    /// its `[pieces]` table; `None` when it has no entry. Read as a boundary
    /// is: no bound without a stated bound or margin, and no time without a
    /// clock rate.
    #[must_use]
    pub fn piece(&self, node: &str, kind: crate::rta::PieceKind) -> Option<StatedCost> {
        self.stated(self.pieces.get(node)?.get(kind)?)
    }

    /// What the profile states for one run of the reaction hook
    /// (`[hooks.reaction]`); `None` when it has no entry. Read as a boundary
    /// is.
    #[must_use]
    pub fn reaction_hook(&self) -> Option<StatedCost> {
        self.stated(self.hooks.reaction.as_ref()?)
    }

    /// What one entry states, read as a boundary is.
    fn stated(&self, b: &BoundaryWcet) -> Option<StatedCost> {
        Some(StatedCost {
            exec_ms: self.entry_exec_ms(b),
            evidence: self.entry_evidence(b),
            suspension: b.suspension,
        })
    }
}

/// The checks every entry of a profile gets, a boundary or a piece, under the
/// name a reader finds it by.
fn validate_entry(boundary: &str, b: &BoundaryWcet, out: &mut Vec<WcetError>) {
    if b.max_observed_cycles < b.min_observed_cycles {
        out.push(WcetError::MaxBelowMin {
            boundary: boundary.to_string(),
            min: b.min_observed_cycles,
            max: b.max_observed_cycles,
        });
    }
    if b.iterations == 0 {
        out.push(WcetError::NoIterations {
            boundary: boundary.to_string(),
        });
    }
    if b.bound_method.is_some() && b.bound_cycles.is_none() {
        out.push(WcetError::MethodWithoutBound {
            boundary: boundary.to_string(),
        });
    }
    if let Some(BoundMethod::Probabilistic { exceedance, .. }) = &b.bound_method
        && !(*exceedance > 0.0 && *exceedance < 1.0)
    {
        out.push(WcetError::ExceedanceOutOfRange {
            boundary: boundary.to_string(),
            exceedance: *exceedance,
        });
    }
    if let Some(bound) = b.bound_cycles
        && bound < b.max_observed_cycles
    {
        out.push(WcetError::BoundBelowObserved {
            boundary: boundary.to_string(),
            observed: b.max_observed_cycles,
            bound,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(min: u64, max: u64, iters: u64) -> BoundaryWcet {
        BoundaryWcet {
            min_observed_cycles: min,
            max_observed_cycles: max,
            iterations: iters,
            bound_cycles: None,
            bound_method: None,
            suspension: None,
        }
    }

    fn profile(clock_hz: Option<u64>) -> WcetProfile {
        WcetProfile {
            cpu: "cortex-m4f".into(),
            clock_hz,
            profile: "release".into(),
            measured_at_commit: "a1b2c3d4e5f6".into(),
            counter_valid: true,
            source: "nros.wcet.measurements/1".into(),
            margin_percent: None,
            coverage: None,
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: BTreeMap::from([(
                "/perception_node/on_scan".to_string(),
                observed(41_120, 68_940, 1000),
            )]),
        }
    }

    /// The finding this redesign exists for: a high-water mark is evidence, not
    /// a bound, and must not reach the scheduler on its own.
    #[test]
    fn an_observation_without_a_bound_yields_no_exec_ms() {
        let p = profile(Some(168_000_000));
        assert!(p.validate().is_empty(), "the declaration itself is fine");
        assert!(p.is_convertible_to_time(), "the rate is there");
        assert_eq!(
            p.exec_ms("/perception_node/on_scan"),
            None,
            "max_observed is a high-water mark; converting it would hand the \
             scheduler an under-estimate wearing the clothes of a measurement"
        );
    }

    #[test]
    fn a_declared_margin_turns_an_observation_into_a_bound() {
        let mut p = profile(Some(1_000_000));
        p.margin_percent = Some(20.0);
        // 68_940 * 1.20 = 82_728 cycles at 1 MHz = 82.728 ms
        assert_eq!(p.bound_cycles("/perception_node/on_scan"), Some(82_728));
        let ms = p.exec_ms("/perception_node/on_scan").unwrap();
        assert!((ms - 82.728).abs() < 1e-6, "got {ms}");
    }

    #[test]
    fn an_explicit_bound_wins_over_a_margin() {
        // Static analysis is the only method that yields a guarantee, so an
        // explicit bound must not be silently overridden by an inflated
        // high-water mark.
        let mut p = profile(Some(1_000_000));
        p.margin_percent = Some(20.0);
        p.boundaries
            .get_mut("/perception_node/on_scan")
            .unwrap()
            .bound_cycles = Some(100_000);
        assert_eq!(p.bound_cycles("/perception_node/on_scan"), Some(100_000));
        let ms = p.exec_ms("/perception_node/on_scan").unwrap();
        assert!((ms - 100.0).abs() < 1e-9, "got {ms}");
    }

    #[test]
    fn a_bound_below_what_was_observed_is_rejected() {
        let mut p = profile(Some(168_000_000));
        p.boundaries
            .get_mut("/perception_node/on_scan")
            .unwrap()
            .bound_cycles = Some(1_000);
        assert!(p.validate().iter().any(|e| matches!(
            e,
            WcetError::BoundBelowObserved { observed, bound, .. }
                if *observed == 68_940 && *bound == 1_000
        )));
    }

    #[test]
    fn a_negative_or_non_finite_margin_is_rejected() {
        for m in [-10.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut p = profile(Some(168_000_000));
            p.margin_percent = Some(m);
            assert!(
                p.validate()
                    .iter()
                    .any(|e| matches!(e, WcetError::MarginOutOfRange { .. })),
                "{m}"
            );
        }
        // A bound computed from one anyway never shrinks to zero.
        let mut p = profile(Some(168_000_000));
        p.margin_percent = Some(f64::NAN);
        let any = p.boundaries.keys().next().cloned().unwrap();
        if p.boundaries[&any].bound_cycles.is_none() {
            assert_eq!(p.bound_cycles(&any), Some(u64::MAX));
        }
    }

    #[test]
    fn no_clock_rate_yields_no_time_and_never_a_zero() {
        let mut p = profile(None);
        p.margin_percent = Some(20.0);
        assert!(!p.is_convertible_to_time());
        assert_eq!(
            p.exec_ms("/perception_node/on_scan"),
            None,
            "a zero here would claim the callback is free, which is the most \
             optimistic value a bound can take"
        );
        assert!(
            p.validate().is_empty(),
            "not convertible is not unbelievable"
        );
    }

    #[test]
    fn an_undeclared_boundary_is_absent_not_zero() {
        let mut p = profile(Some(168_000_000));
        p.margin_percent = Some(20.0);
        assert_eq!(p.exec_ms("/perception_node/on_image"), None);
        assert_eq!(p.exec_ms("/other_node/on_scan"), None);
        assert_eq!(p.bound_cycles("/perception_node/on_image"), None);
    }

    #[test]
    fn a_zero_rate_is_rejected_rather_than_dividing_by_it() {
        let mut p = profile(Some(0));
        p.margin_percent = Some(20.0);
        assert!(p.validate().contains(&WcetError::ClockRateZero));
        assert!(!p.is_convertible_to_time());
        assert_eq!(p.exec_ms("/perception_node/on_scan"), None);
    }

    #[test]
    fn a_dead_counter_cannot_be_declared_as_measured() {
        let mut p = profile(Some(168_000_000));
        p.counter_valid = false;
        assert!(
            p.validate().contains(&WcetError::CounterNotValid),
            "0403's bench refuses to emit from a dead counter, so this can only \
             have been written by hand"
        );
    }

    #[test]
    fn a_max_below_its_min_is_not_a_measurement() {
        let mut p = profile(Some(168_000_000));
        p.boundaries.insert("/n/p".into(), observed(900, 100, 10));
        assert!(p.validate().iter().any(|e| matches!(
            e,
            WcetError::MaxBelowMin { boundary, .. } if boundary == "/n/p"
        )));
    }

    #[test]
    fn a_maximum_over_no_samples_is_rejected() {
        let mut p = profile(Some(168_000_000));
        p.boundaries.insert("/n/p".into(), observed(10, 20, 0));
        assert!(p.validate().iter().any(|e| matches!(
            e,
            WcetError::NoIterations { boundary } if boundary == "/n/p"
        )));
    }

    #[test]
    fn a_key_that_cannot_join_rlms_boundary_list_is_rejected() {
        for bad in ["on_scan", "trailing/", "/", "/leading"] {
            let mut p = profile(Some(168_000_000));
            p.boundaries.clear();
            p.boundaries.insert(bad.into(), observed(1, 2, 3));
            assert!(
                p.validate().iter().any(|e| matches!(
                    e,
                    WcetError::MalformedBoundaryKey { boundary } if boundary == bad
                )),
                "{bad} should not be accepted as a node/path boundary key"
            );
        }
    }

    #[test]
    fn a_namespaced_node_fqn_is_accepted() {
        // `/perception/front/on_scan` is node `/perception/front`, path
        // `on_scan` — the shape the two-segment rule used to reject.
        let mut p = profile(Some(168_000_000));
        p.boundaries.clear();
        p.boundaries
            .insert("/perception/front/on_scan".into(), observed(1, 2, 3));
        assert!(p.validate().is_empty(), "{:?}", p.validate());
    }

    #[test]
    fn validate_reports_every_reason_not_just_the_first() {
        let mut p = profile(Some(0));
        p.counter_valid = false;
        p.margin_percent = Some(-5.0);
        p.boundaries.insert("bad".into(), observed(9, 1, 0));
        let errs = p.validate();
        assert!(errs.len() >= 5, "expected all reasons, got {errs:?}");
    }

    #[test]
    fn a_declaration_round_trips_through_serde() {
        let mut p = profile(Some(168_000_000));
        p.margin_percent = Some(20.0);
        p.coverage = Some("fixed synthetic inputs; worst path not established".into());
        let json = serde_json::to_string(&p).expect("serialize");
        let back: WcetProfile = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(p, back);
    }

    // #6457: the bound's evidence level.
    #[test]
    fn a_bound_carries_the_evidence_of_how_it_was_obtained() {
        let key = "/perception_node/on_scan";
        let mut p = profile(Some(1_000_000));
        assert_eq!(
            p.exec_evidence(key),
            None,
            "a high-water mark alone is no bound"
        );
        p.margin_percent = Some(20.0);
        assert_eq!(p.exec_evidence(key), Some(Evidence::Measured));
        let b = p.boundaries.get_mut(key).unwrap();
        b.bound_cycles = Some(100_000);
        assert_eq!(
            p.exec_evidence(key),
            Some(Evidence::Declared),
            "a bound that names no method is one somebody wrote down"
        );
        let b = p.boundaries.get_mut(key).unwrap();
        b.bound_method = Some(BoundMethod::Probabilistic {
            tool: "mbpta".into(),
            exceedance: 1e-9,
        });
        assert_eq!(p.exec_evidence(key), Some(Evidence::Probabilistic));
        let b = p.boundaries.get_mut(key).unwrap();
        b.bound_method = Some(BoundMethod::Static {
            tool: "otawa".into(),
        });
        assert_eq!(p.exec_evidence(key), Some(Evidence::Static));
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        assert!(
            Evidence::ALL
                .into_iter()
                .filter(|e| !e.holds_an_execution_time())
                .all(|e| e != Evidence::Static && e != Evidence::Probabilistic),
        );
    }

    #[test]
    fn a_method_without_a_bound_and_a_bad_exceedance_are_rejected() {
        let key = "/perception_node/on_scan";
        let mut p = profile(Some(1_000_000));
        p.boundaries.get_mut(key).unwrap().bound_method = Some(BoundMethod::Probabilistic {
            tool: "mbpta".into(),
            exceedance: 1.5,
        });
        let errs = p.validate();
        assert!(
            errs.iter()
                .any(|e| matches!(e, WcetError::MethodWithoutBound { .. }))
        );
        assert!(
            errs.iter()
                .any(|e| matches!(e, WcetError::ExceedanceOutOfRange { .. }))
        );
    }

    #[test]
    fn a_bound_method_reads_from_json() {
        let m: BoundMethod =
            serde_json::from_str(r#"{"kind":"probabilistic","tool":"mbpta","exceedance":1e-9}"#)
                .expect("parse");
        assert_eq!(m.evidence(), Evidence::Probabilistic);
        let m: BoundMethod =
            serde_json::from_str(r#"{"kind":"static","tool":"ait"}"#).expect("parse");
        assert_eq!(m.evidence(), Evidence::Static);
    }

    // GitHub #6820 -- the pieces table, outside the path key space.
    const WITH_PIECES: &str = r#"
cpu = "cortex-m7"
clock_hz = 1000000
profile = "release"
measured_at_commit = "c0ffee"
counter_valid = true
source = "nros.wcet.measurements/1"

[boundaries."/n/tick"]
min_observed_cycles = 1
max_observed_cycles = 2
iterations = 3
bound_cycles = 900

[pieces."/n".tick]
min_observed_cycles = 10
max_observed_cycles = 20
iterations = 30
bound_cycles = 40
suspension = "none"

[pieces."/n".lifecycle]
min_observed_cycles = 10
max_observed_cycles = 20
iterations = 30
"#;

    #[test]
    fn a_piece_is_read_from_its_own_table_not_from_a_boundary() {
        use crate::rta::{PieceKind, Suspension};
        let p: WcetProfile = toml::from_str(WITH_PIECES).expect("parse");
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        let tick = p.piece("/n", PieceKind::Tick).expect("stated");
        assert_eq!(tick.exec_ms, Some(0.04));
        assert_eq!(tick.evidence, Some(Evidence::Declared));
        assert_eq!(tick.suspension, Some(Suspension::None));
        // An entry with only an observation is stated, and bounds nothing.
        let lc = p.piece("/n", PieceKind::Lifecycle).expect("stated");
        assert_eq!((lc.exec_ms, lc.evidence, lc.suspension), (None, None, None));
        assert_eq!(p.piece("/n", PieceKind::Parameters), None);
        assert_eq!(p.piece("/other", PieceKind::Tick), None);
        // The boundary of a path named `tick` stays that path's.
        assert_eq!(p.exec_ms("/n/tick"), Some(0.9));
    }

    #[test]
    fn a_profile_with_pieces_round_trips() {
        let p: WcetProfile = toml::from_str(WITH_PIECES).expect("parse");
        let back: WcetProfile = toml::from_str(&toml::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, back);
        let json: WcetProfile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, json);
    }

    /// The table is an addition a reader without it skips: a profile that
    /// states no pieces writes no `pieces` key, so it reads as it did, and the
    /// profile itself takes unknown keys (an older reader ignores the table,
    /// which leaves every piece unstated). A piece kind it does not know is
    /// refused, never read as no piece.
    #[test]
    fn the_pieces_table_is_optional_and_its_kinds_are_closed() {
        let p = profile(Some(1_000_000));
        let text = toml::to_string(&p).unwrap();
        assert!(!text.contains("pieces"), "{text}");
        let back: WcetProfile = toml::from_str(&text).unwrap();
        assert!(back.pieces.is_empty());
        let typo = WITH_PIECES.replace("[pieces.\"/n\".tick]", "[pieces.\"/n\".tik]");
        let err = toml::from_str::<WcetProfile>(&typo).unwrap_err();
        assert!(err.to_string().contains("tik"), "{err}");
    }

    #[test]
    fn a_piece_entry_is_validated_as_a_boundary_is() {
        let mut p: WcetProfile = toml::from_str(WITH_PIECES).expect("parse");
        let n = p.pieces.remove("/n").unwrap();
        let mut bad = n.clone();
        bad.tick.as_mut().unwrap().iterations = 0;
        p.pieces.insert("/n".into(), bad);
        p.pieces.insert("n".into(), n.clone());
        p.pieces.insert("/".into(), n);
        let errs = p.validate();
        assert!(errs.iter().any(|e| matches!(
            e,
            WcetError::NoIterations { boundary } if boundary == "pieces.\"/n\".tick"
        )));
        for node in ["n", "/"] {
            assert!(
                errs.contains(&WcetError::MalformedPieceNode { node: node.into() }),
                "{node}: {errs:?}"
            );
        }
    }

    // GitHub #6820 R6 -- the reaction hook, an executor's, keyed by no node.
    #[test]
    fn the_reaction_hook_is_read_from_its_own_entry_and_validated() {
        let text = format!(
            "{WITH_PIECES}\n[hooks.reaction]\nmin_observed_cycles = 1\nmax_observed_cycles = \
             2\niterations = 3\nbound_cycles = 250\n"
        );
        let mut p: WcetProfile = toml::from_str(&text).expect("parse");
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        let hook = p.reaction_hook().expect("stated");
        assert_eq!(hook.exec_ms, Some(0.25));
        assert_eq!(hook.suspension, None);
        let back: WcetProfile = toml::from_str(&toml::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, back);
        p.hooks.reaction.as_mut().unwrap().iterations = 0;
        assert!(p.validate().contains(&WcetError::NoIterations {
            boundary: "hooks.reaction".into()
        }));
        // A profile with no hook writes no `hooks` key; a hook it does not
        // know is refused.
        assert!(
            !toml::to_string(&profile(Some(1)))
                .unwrap()
                .contains("hooks")
        );
        let typo = text.replace("[hooks.reaction]", "[hooks.reactoin]");
        let err = toml::from_str::<WcetProfile>(&typo).unwrap_err();
        assert!(err.to_string().contains("reactoin"), "{err}");
    }

    #[test]
    fn a_boundary_states_its_wait_beside_its_bound() {
        let row = |extra: &str| {
            toml::from_str::<BoundaryWcet>(&format!(
                "min_observed_cycles = 1\nmax_observed_cycles = 2\niterations = 3\n{extra}"
            ))
        };
        use crate::rta::Suspension;
        assert_eq!(row("").unwrap().suspension, None);
        assert_eq!(
            row("suspension = \"none\"\n").unwrap().suspension,
            Some(Suspension::None)
        );
        assert_eq!(
            row("suspension = \"unbounded\"\n").unwrap().suspension,
            Some(Suspension::Unbounded)
        );
        let bounded = row("suspension = { s_us = 40 }\n").unwrap();
        assert_eq!(bounded.suspension, Some(Suspension::Bounded { s_us: 40 }));
        // It writes back the way it was read.
        let again: BoundaryWcet = toml::from_str(&toml::to_string(&bounded).unwrap()).unwrap();
        assert_eq!(again, bounded);
        let bad = row("suspension = \"sometimes\"\n").unwrap_err();
        assert!(bad.to_string().contains("s_us = N"), "{bad}");
    }
}
