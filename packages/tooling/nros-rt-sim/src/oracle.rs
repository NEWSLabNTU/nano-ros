// RFC-0155 D13's oracles.
//! The search's oracles over a [`Trace`]: what counts as a finding.

use nros_orchestration_ir::rta::{Outcome, Verdict};

use crate::Trace;

/// A run within the model that exceeds a bound the analysis claimed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsound {
    pub callback: String,
    pub claimed_us: u64,
    pub observed_us: u64,
}

/// The bound a verdict claims, when it claims one and nothing was left out
/// of it: a verdict with a gap is not a guarantee, so it is not held to one.
#[must_use]
pub fn claimed_us(v: &Verdict) -> Option<u64> {
    if !v.gaps.is_empty() {
        return None;
    }
    match v.outcome {
        Outcome::Meets { r_us }
        | Outcome::MeetsWeaklyHard { r_us, .. }
        | Outcome::Misses {
            r_us: Some(r_us), ..
        } => Some(r_us),
        _ => None,
    }
}

/// Oracle 1, soundness: every callback whose observed response exceeds the
/// bound its verdict claims.
#[must_use]
pub fn soundness(verdicts: &[Verdict], trace: &Trace) -> Vec<Unsound> {
    verdicts
        .iter()
        .filter_map(|v| {
            let claimed = claimed_us(v)?;
            let observed = trace.max_response_us(&v.callback)?;
            (observed > claimed).then(|| Unsound {
                callback: v.callback.clone(),
                claimed_us: claimed,
                observed_us: observed,
            })
        })
        .collect()
}

/// The search's fitness: the largest ratio of observed to claimed response
/// over the callbacks with a claimed bound, in per-mille. Above 1000 is a
/// finding; the search climbs toward it.
#[must_use]
pub fn fitness_permille(verdicts: &[Verdict], trace: &Trace) -> u64 {
    verdicts
        .iter()
        .filter_map(|v| {
            let claimed = claimed_us(v)?.max(1);
            let observed = trace.max_response_us(&v.callback)?;
            Some(observed * 1000 / claimed)
        })
        .max()
        .unwrap_or(0)
}
