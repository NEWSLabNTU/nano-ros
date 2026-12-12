//! A board's timing profile: the kernel facts the response-time analysis
//! needs about one board, under one build.
//!
//! These are facts about what runs on the board, not about what the board is,
//! so they live beside the execution-time profiles (`[wcet]`) and not in the
//! board descriptor. A project states them in `system.toml`:
//!
//! ```toml
//! [timing.profiles.an385-freertos-1khz]
//! board = "mps2-an385"
//! source = "stated"
//! tick_us = 1000
//! release_us = 4
//! scheduling_us = 2
//! context_switch_us = 3
//! tick_handler_us = 2
//! interrupt_us = 1
//! crpd_us = 0
//!
//! [timing.select]
//! talker = "an385-freertos-1khz"
//! ```
//!
//! The kernel's overheads are decomposed, one key per mechanism, because one
//! number per release cannot be checked against a measurement and hides which
//! mechanism costs what. [`crate::timing_profile::TimingProfile::overheads`]
//! hands them to the response-time analysis, which charges each where it
//! occurs ([`crate::rta`]). Every key is in microseconds:
//!
//! | Key | The cost of | Charged |
//! | --- | --- | --- |
//! | `tick_us` | (the tick period) | as release jitter on every timer |
//! | `release_us` | a timer or event making a job ready | once per job |
//! | `scheduling_us` | one scheduling decision | once per job, and once per preemption |
//! | `context_switch_us` | one context switch | once per job, and once per preemption |
//! | `tick_handler_us` | the tick handler | once per tick, above every level |
//! | `interrupt_us` | an interrupt's entry and exit | once per interrupt |
//! | `ipi_us` | an inter-processor interrupt | not yet: a gap on a multi-core image |
//! | `crpd_us` | reloading the cache after one preemption | once per preemption |
//!
//! A core without caches states `crpd_us = 0`.
//!
//! Absent stays the default. A field nobody states is `None`, and the
//! analysis reports it as a gap; nothing fills it in from a kernel's usual
//! configuration, because a default that is wrong for the board is worse than
//! a fact reported missing.

// RFC-0151 D8, D9 and Q5 (ruled (b): a per-board profile beside the WCET
// profile); #6305 adds the tick.

use serde::{Deserialize, Serialize};

/// Where a profile's facts come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimingSource {
    /// Written by hand, from the kernel's configuration.
    Stated,
    /// Measured on the board by a run that `run` names.
    Measured,
}

/// One board's timing facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingProfile {
    /// The board these facts hold for. An image on another board may not
    /// select the profile.
    pub board: String,
    pub source: TimingSource,
    /// The measuring run: required when `source = "measured"`, so a verdict
    /// that rests on a measured fact can name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The kernel's tick period in microseconds (a tickless kernel: its
    /// timer's resolution). A timer release is rounded to the tick, which adds
    /// up to one tick of release jitter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_us: Option<u64>,
    /// A release: from the timer or event to the job being ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_us: Option<u64>,
    /// One scheduling decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduling_us: Option<u64>,
    /// One context switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_switch_us: Option<u64>,
    /// The tick handler, once per tick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_handler_us: Option<u64>,
    /// An interrupt's entry and exit, beside its handler.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_us: Option<u64>,
    /// An inter-processor interrupt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipi_us: Option<u64>,
    /// The cache-related preemption delay: a bound on reloading the cache
    /// after one preemption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crpd_us: Option<u64>,
}

/// Why a timing profile cannot be believed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimingError {
    /// `source = "measured"` with no `run`.
    MeasuredWithoutRun,
    /// `tick_us = 0`: a tickless kernel states its timer's resolution.
    ZeroTick,
}

impl std::fmt::Display for TimingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MeasuredWithoutRun => write!(
                f,
                "`source = \"measured\"` names no `run`; say which measuring run the facts \
                 come from, or state them with `source = \"stated\"`"
            ),
            Self::ZeroTick => write!(
                f,
                "`tick_us = 0` is not a tick period; a tickless kernel states its timer's \
                 resolution"
            ),
        }
    }
}

impl TimingProfile {
    /// Every reason the profile cannot be believed; empty when it can.
    #[must_use]
    pub fn validate(&self) -> Vec<TimingError> {
        let mut errors = Vec::new();
        if self.source == TimingSource::Measured && self.run.is_none() {
            errors.push(TimingError::MeasuredWithoutRun);
        }
        if self.tick_us == Some(0) {
            errors.push(TimingError::ZeroTick);
        }
        errors
    }

    /// The kernel's facts as the response-time analysis charges them, each
    /// term carrying the profile's evidence: a measured profile's run is
    /// named on every verdict that charges one of its terms.
    #[must_use]
    pub fn overheads(&self) -> crate::rta::Overheads {
        use crate::rta::{Term, TermEvidence};
        let evidence = match (&self.source, &self.run) {
            (TimingSource::Measured, Some(run)) => TermEvidence::Measured { run: run.clone() },
            // A measured profile with no run does not validate; nothing
            // measured is claimed for it.
            _ => TermEvidence::Stated,
        };
        let term = |v: Option<u64>| {
            v.map(|us| Term {
                us,
                evidence: evidence.clone(),
            })
        };
        crate::rta::Overheads {
            tick: term(self.tick_us),
            release: term(self.release_us),
            scheduling: term(self.scheduling_us),
            context_switch: term(self.context_switch_us),
            tick_handler: term(self.tick_handler_us),
            interrupt: term(self.interrupt_us),
            ipi: term(self.ipi_us),
            crpd: term(self.crpd_us),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(toml_body: &str) -> Result<TimingProfile, toml::de::Error> {
        toml::from_str(toml_body)
    }

    #[test]
    fn a_stated_tick_parses_and_validates() {
        let p = profile("board = \"mps2-an385\"\nsource = \"stated\"\ntick_us = 1000\n").unwrap();
        assert_eq!(p.tick_us, Some(1000));
        assert_eq!(p.validate(), []);
    }

    #[test]
    fn an_absent_tick_stays_absent() {
        let p = profile("board = \"b\"\nsource = \"stated\"\n").unwrap();
        assert_eq!(p.tick_us, None);
        assert_eq!(p.validate(), []);
    }

    #[test]
    fn a_measured_profile_names_its_run_and_a_tick_is_not_zero() {
        let p = profile("board = \"b\"\nsource = \"measured\"\ntick_us = 0\n").unwrap();
        assert_eq!(
            p.validate(),
            [TimingError::MeasuredWithoutRun, TimingError::ZeroTick]
        );
        let p = profile("board = \"b\"\nsource = \"measured\"\nrun = \"r1\"\n").unwrap();
        assert_eq!(p.validate(), []);
    }

    #[test]
    fn each_overhead_is_its_own_term_with_the_profiles_evidence() {
        use crate::rta::{Term, TermEvidence};
        let p = profile(
            "board = \"b\"\nsource = \"measured\"\nrun = \"r7\"\nrelease_us = 4\n\
             context_switch_us = 3\ncrpd_us = 0\n",
        )
        .unwrap();
        let o = p.overheads();
        let measured = |us| {
            Some(Term {
                us,
                evidence: TermEvidence::Measured { run: "r7".into() },
            })
        };
        assert_eq!(o.release, measured(4));
        assert_eq!(o.context_switch, measured(3));
        assert_eq!(o.crpd, measured(0), "a stated zero is not an absent term");
        assert_eq!(o.scheduling, None);
        assert_eq!(o.tick, None);

        let p = profile("board = \"b\"\nsource = \"stated\"\ntick_us = 1000\n").unwrap();
        assert_eq!(
            p.overheads().tick,
            Some(Term {
                us: 1000,
                evidence: TermEvidence::Stated
            })
        );
    }

    #[test]
    fn an_unknown_key_is_refused() {
        assert!(profile("board = \"b\"\nsource = \"stated\"\ntick_hz = 1000\n").is_err());
    }
}
