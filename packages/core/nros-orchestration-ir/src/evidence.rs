//! How much a stated fact can be trusted: one scale for every claim the
//! analysis rests on, an execution time among them.
//!
//! The scale is ordered weakest first, so the weakest of several premises is
//! their minimum, and a verdict carries the minimum of the facts it used.
//!
//! A claim's kind limits the levels it may hold. An execution time is never
//! `Derived` (the source fixes no running time) and never `Tested` (an
//! emulator's clock says nothing about the board's): it is stated by hand,
//! measured on the target, bounded by a measurement-based probabilistic tool,
//! or bounded by static analysis.

// RFC-0150 §6.7 (the scale); #6457 (execution times carry it).

use serde::{Deserialize, Serialize};

/// How a fact was obtained, weakest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// The author states it.
    Declared,
    /// A tool reads it off the source: a framing overhead, a lowering row.
    Derived,
    /// A conformance test passes on an emulator.
    Tested,
    /// Observed on the target board, with a stated margin over the largest
    /// observation.
    Measured,
    /// A probabilistic bound (pWCET) at a stated exceedance probability, from
    /// a measurement-based tool.
    Probabilistic,
    /// A bound from static analysis of the binary for the target.
    Static,
}

impl Evidence {
    /// Every level, weakest first.
    pub const ALL: [Evidence; 6] = [
        Evidence::Declared,
        Evidence::Derived,
        Evidence::Tested,
        Evidence::Measured,
        Evidence::Probabilistic,
        Evidence::Static,
    ];

    /// The level's name as a profile or a diagnostic spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Evidence::Declared => "declared",
            Evidence::Derived => "derived",
            Evidence::Tested => "tested",
            Evidence::Measured => "measured",
            Evidence::Probabilistic => "probabilistic",
            Evidence::Static => "static",
        }
    }

    /// Whether an execution time may hold this level.
    #[must_use]
    pub fn holds_an_execution_time(self) -> bool {
        !matches!(self, Evidence::Derived | Evidence::Tested)
    }

    /// The weakest of `levels`, `None` when there are none.
    pub fn weakest(levels: impl IntoIterator<Item = Evidence>) -> Option<Evidence> {
        levels.into_iter().min()
    }
}

impl std::fmt::Display for Evidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_is_ordered_weakest_first() {
        let mut sorted = Evidence::ALL;
        sorted.sort();
        assert_eq!(sorted, Evidence::ALL);
        assert!(Evidence::Declared < Evidence::Measured);
        assert!(Evidence::Measured < Evidence::Probabilistic);
        assert!(Evidence::Probabilistic < Evidence::Static);
    }

    #[test]
    fn an_execution_time_is_never_derived_or_tested() {
        let held: Vec<_> = Evidence::ALL
            .into_iter()
            .filter(|e| e.holds_an_execution_time())
            .collect();
        assert_eq!(
            held,
            [
                Evidence::Declared,
                Evidence::Measured,
                Evidence::Probabilistic,
                Evidence::Static
            ]
        );
    }

    #[test]
    fn the_weakest_is_the_minimum() {
        assert_eq!(
            Evidence::weakest([Evidence::Static, Evidence::Declared, Evidence::Measured]),
            Some(Evidence::Declared)
        );
        assert_eq!(Evidence::weakest([]), None);
    }
}
