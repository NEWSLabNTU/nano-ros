//! The kinds of source a chain may start from, and the facts each must
//! state: the table the missing-fact report quotes.
//!
//! Each row says which contract keys bound the source's load on other
//! callbacks (interference), which bound a chain's reaction time and data
//! age, and which are reported when absent. The keys are the contract's,
//! read on the receiving subscription for a source outside the image.

// RFC-0154 D4 (#6650).

use serde::Serialize;

/// What starts a chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// A timer.
    Periodic,
    /// Messages from no publisher in the image: sporadic or event-triggered
    /// from outside.
    External,
    /// A source its contract states is aperiodic.
    Aperiodic,
    /// The reaction to a `max_outage` or `min_rate` fault.
    FaultTriggered,
    /// A service or action request.
    Request,
    /// A path that runs once.
    Once,
}

/// One row of the table: what a source kind must state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SourceFacts {
    /// The kind.
    pub kind: SourceKind,
    /// What bounds its load on other callbacks.
    pub interference: &'static str,
    /// What bounds a chain's reaction time and data age from it.
    pub reaction: &'static str,
    /// What the report names when it is not stated; empty when nothing is
    /// required.
    pub missing: &'static [&'static str],
    /// Why the reaction needs it, in the report's words.
    pub why: &'static str,
}

/// The table, one row per kind, in [`SourceKind`] order.
pub const SOURCE_FACTS: &[SourceFacts] = &[
    SourceFacts {
        kind: SourceKind::Periodic,
        interference: "rate",
        reaction: "rate, jitter",
        missing: &[],
        why: "a timer states its period; an unstated jitter is 0",
    },
    SourceFacts {
        kind: SourceKind::External,
        interference: "arrival_curve.min_interarrival or max_rate",
        reaction: "min_rate",
        missing: &["min_rate", "max_rate"],
        why: "a source outside the image needs its longest gap, or a reader of it that may \
              fall silent has no age bound",
    },
    SourceFacts {
        kind: SourceKind::Aperiodic,
        interference: "arrival_curve.min_interarrival or max_rate",
        reaction: "min_rate",
        missing: &["min_rate", "max_rate"],
        why: "an aperiodic source needs its longest gap and its shortest distance, both named",
    },
    SourceFacts {
        kind: SourceKind::FaultTriggered,
        interference: "the detection's rate",
        reaction: "the monitor's period and its response time",
        missing: &["the monitor's period"],
        why: "a fault's reaction starts when the monitor detects it",
    },
    SourceFacts {
        kind: SourceKind::Request,
        interference: "the client's rate",
        reaction: "the client's rate and the server's response time",
        missing: &["the client's rate"],
        why: "a request arrives at the rate its client sends it",
    },
    SourceFacts {
        kind: SourceKind::Once,
        interference: "none",
        reaction: "out of the steady-state analysis",
        missing: &[],
        why: "a path that runs once is covered by the start-up analysis, not the steady state",
    },
];

impl SourceKind {
    /// This kind's row of [`SOURCE_FACTS`].
    #[must_use]
    pub fn facts(self) -> &'static SourceFacts {
        SOURCE_FACTS
            .iter()
            .find(|r| r.kind == self)
            .expect("every source kind has a row")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_one_row_in_kind_order() {
        let kinds = [
            SourceKind::Periodic,
            SourceKind::External,
            SourceKind::Aperiodic,
            SourceKind::FaultTriggered,
            SourceKind::Request,
            SourceKind::Once,
        ];
        assert_eq!(
            SOURCE_FACTS.iter().map(|r| r.kind).collect::<Vec<_>>(),
            kinds
        );
        for k in kinds {
            assert_eq!(k.facts().kind, k);
        }
    }

    #[test]
    fn an_external_source_names_min_rate_for_its_reaction() {
        let row = SourceKind::External.facts();
        assert_eq!(row.reaction, "min_rate");
        assert!(row.missing.contains(&"min_rate"));
    }

    #[test]
    fn no_row_names_a_build_knob() {
        for r in SOURCE_FACTS {
            for text in [r.interference, r.reaction, r.why]
                .into_iter()
                .chain(r.missing.iter().copied())
            {
                assert!(!text.contains("NROS_"), "{text}");
                assert!(!text.contains("CONFIG_"), "{text}");
            }
        }
    }
}
