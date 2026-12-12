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
//!
//! [timing.select]
//! talker = "an385-freertos-1khz"
//! ```
//!
//! Today the profile holds the kernel tick alone. The decomposed kernel
//! overheads and the interrupt sources join it, measured by an on-board
//! timing suite that writes the profile.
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
    fn an_unknown_key_is_refused() {
        assert!(profile("board = \"b\"\nsource = \"stated\"\ntick_hz = 1000\n").is_err());
    }
}
