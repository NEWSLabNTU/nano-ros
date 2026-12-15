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
//! The board's interrupt sources are rows of the same profile. Each handler
//! is charged above every level, once per `min_interarrival_us`, at
//! `handler_us` plus `interrupt_us`; it is charged on every core of the image,
//! because nothing yet says which core a handler runs on. A board with none
//! states `interrupts = []`, and a profile without the key leaves interrupt
//! interference out of the bound, reported as a gap:
//!
//! ```toml
//! [[timing.profiles.an385-freertos-1khz.interrupts]]
//! name = "eth-rx"
//! handler_us = 6
//! min_interarrival_us = 100
//! ```
//!
//! A measured profile names its run and the conditions it was measured
//! under, because a measured overhead holds only under them:
//!
//! ```toml
//! [timing.profiles.an385-measured]
//! board = "mps2-an385"
//! source = "measured"
//! run = "an385-2026-12-13-a"
//! release_us = 5
//!
//! [timing.profiles.an385-measured.conditions]
//! runner = "hardware"
//! commit = "c0ffee"
//! build = "release"
//! load = "the suite alone"
//! clock_hz = 25000000
//! ```
//!
//! The timing suite's writer (`scripts/bench/timing-log-to-profile.py`)
//! writes such a table from a run on the board. A run on an emulator is
//! refused, by the writer and by
//! [`crate::timing_profile::TimingProfile::validate`] alike: the
//! emulator's timing is not the board's, so nothing it measures is claimed
//! as measured.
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
    /// The conditions the facts were measured under: required when
    /// `source = "measured"`, because a measured overhead holds only under
    /// the build and the load it was measured with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<RunConditions>,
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
    // RFC-0150 S8.R5r's C_check.
    /// The executor's contract-monitor check, run at the start of a pass
    /// before it dispatches: the cost the realized FTTI check charges a
    /// detection. Not a kernel overhead, and never charged to an ordinary
    /// task's response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_check_us: Option<u64>,
    /// The board's interrupt sources, one `[[timing.profiles.<name>.interrupts]]`
    /// row each. `interrupts = []` states that the board has none; a profile
    /// without the key leaves interrupt interference out of the bound (a gap).
    /// Each source is charged on every core of the image, because nothing
    /// yet says which core its handler runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupts: Option<Vec<InterruptSource>>,
}

/// One interrupt source of the board: the work its handler does and how
/// often it can fire. Charged above every level, as sporadic work released
/// at most once per `min_interarrival_us`.
///
/// A row carries the profile's evidence: in a measured profile its numbers
/// read as measured by the profile's run, so a row nobody measured belongs in
/// a stated profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptSource {
    /// The source, as a verdict names it (`eth-rx`).
    pub name: String,
    /// The handler's worst-case execution time, in microseconds; its entry
    /// and exit are the profile's `interrupt_us`.
    pub handler_us: u64,
    /// The least time between two of its interrupts, in microseconds.
    pub min_interarrival_us: u64,
}

/// What ran the measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunnerKind {
    /// The board itself.
    Hardware,
    /// An emulator or simulator (QEMU, Renode, an FVP). Its timing is the
    /// emulator's, not the board's, so nothing it measures is a fact about
    /// the board.
    Emulator,
}

/// The conditions a measuring run held: what a reader needs in order to ask
/// whether the facts still describe a deployment.
// RFC-0151 D9: a measured overhead holds only under the conditions it was
// measured in, so the profile records them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConditions {
    /// What ran the suite.
    pub runner: RunnerKind,
    /// The commit the suite was built from.
    pub commit: String,
    /// The build profile the suite was built with.
    pub build: String,
    /// The load the board carried while the suite ran. An overhead measured
    /// under one load holds under that load; nothing proves a deployment's
    /// load is no worse, so the premise is written down where a reviewer can
    /// read it.
    pub load: String,
    /// The kernel and its configuration, as the suite reported them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
    /// The CPU, as the suite reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<String>,
    /// The clock the suite's cycle counts were converted with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_hz: Option<u64>,
}

/// Why a timing profile cannot be believed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimingError {
    /// `source = "measured"` with no `run`.
    MeasuredWithoutRun,
    /// `source = "measured"` with no `[conditions]`.
    MeasuredWithoutConditions,
    /// `source = "measured"` from a run on an emulator.
    MeasuredOnEmulator,
    /// `tick_us = 0`: a tickless kernel states its timer's resolution.
    ZeroTick,
    /// An interrupt source with `min_interarrival_us = 0`: no bound.
    ZeroInterarrival(String),
    /// Two interrupt sources of one name.
    DuplicateInterrupt(String),
}

impl std::fmt::Display for TimingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MeasuredWithoutRun => write!(
                f,
                "`source = \"measured\"` names no `run`; say which measuring run the facts \
                 come from, or state them with `source = \"stated\"`"
            ),
            Self::MeasuredWithoutConditions => write!(
                f,
                "`source = \"measured\"` records no `conditions`; a measured overhead holds \
                 only under the build and load it was measured with, so say which (runner, \
                 commit, build, load)"
            ),
            Self::MeasuredOnEmulator => write!(
                f,
                "`source = \"measured\"` from a run on an emulator; an emulator's timing is \
                 not the board's, so measure on the board or state the facts with \
                 `source = \"stated\"`"
            ),
            Self::ZeroTick => write!(
                f,
                "`tick_us = 0` is not a tick period; a tickless kernel states its timer's \
                 resolution"
            ),
            Self::ZeroInterarrival(name) => write!(
                f,
                "interrupt `{name}` states `min_interarrival_us = 0`, which bounds nothing; \
                 state the least time between two of its interrupts"
            ),
            Self::DuplicateInterrupt(name) => write!(
                f,
                "interrupt `{name}` is stated twice; give each source one row"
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
        if self.source == TimingSource::Measured {
            match &self.conditions {
                None => errors.push(TimingError::MeasuredWithoutConditions),
                Some(c) if c.runner == RunnerKind::Emulator => {
                    errors.push(TimingError::MeasuredOnEmulator);
                }
                Some(_) => {}
            }
        }
        if self.tick_us == Some(0) {
            errors.push(TimingError::ZeroTick);
        }
        let mut seen = std::collections::BTreeSet::new();
        for i in self.interrupts.iter().flatten() {
            if i.min_interarrival_us == 0 {
                errors.push(TimingError::ZeroInterarrival(i.name.clone()));
            }
            if !seen.insert(i.name.as_str()) {
                errors.push(TimingError::DuplicateInterrupt(i.name.clone()));
            }
        }
        errors
    }

    /// The kernel's facts as the response-time analysis charges them, each
    /// term carrying the profile's evidence: a measured profile's run is
    /// named on every verdict that charges one of its terms.
    #[must_use]
    pub fn overheads(&self) -> crate::rta::Overheads {
        use crate::rta::{Term, TermEvidence};
        let evidence = match (&self.source, &self.run, &self.conditions) {
            (TimingSource::Measured, Some(run), Some(c)) if c.runner == RunnerKind::Hardware => {
                TermEvidence::Measured { run: run.clone() }
            }
            // A measured profile with no run, no conditions or an emulator
            // run does not validate; nothing measured is claimed for it.
            _ => TermEvidence::Stated,
        };
        let irq_evidence = match evidence {
            TermEvidence::Measured { .. } => crate::evidence::Evidence::Measured,
            TermEvidence::Stated => crate::evidence::Evidence::Declared,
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
            monitor_check: term(self.monitor_check_us),
            interrupts: self.interrupts.as_ref().map(|sources| {
                sources
                    .iter()
                    .map(|i| crate::rta::IrqSource {
                        name: i.name.clone(),
                        c_us: i.handler_us,
                        evidence: irq_evidence,
                        arrival: Some(crate::rta::Arrival {
                            period_us: i.min_interarrival_us,
                            jitter_us: 0,
                        }),
                    })
                    .collect()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(toml_body: &str) -> Result<TimingProfile, toml::de::Error> {
        toml::from_str(toml_body)
    }

    /// A hardware run's conditions, as a `[conditions]` table.
    const ON_HARDWARE: &str = "[conditions]\nrunner = \"hardware\"\ncommit = \"c0ffee\"\n\
                               build = \"release\"\nload = \"the suite alone\"\n";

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
            [
                TimingError::MeasuredWithoutRun,
                TimingError::MeasuredWithoutConditions,
                TimingError::ZeroTick
            ]
        );
        let p = profile(&format!(
            "board = \"b\"\nsource = \"measured\"\nrun = \"r1\"\n{ON_HARDWARE}"
        ))
        .unwrap();
        assert_eq!(p.validate(), []);
    }

    /// RFC-0151 D9 -- a measured overhead holds only under its conditions, and
    /// an emulator's timing is not the board's: a measured profile records
    /// its conditions, and one from an emulator run is refused and claims
    /// nothing measured.
    #[test]
    fn a_measured_profile_records_its_conditions_and_never_comes_from_an_emulator() {
        use crate::rta::TermEvidence;
        let bare = "board = \"b\"\nsource = \"measured\"\nrun = \"r1\"\nrelease_us = 4\n";
        let p = profile(bare).unwrap();
        assert_eq!(p.validate(), [TimingError::MeasuredWithoutConditions]);
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Stated
        );

        let emulated = format!("{bare}{}", ON_HARDWARE.replace("hardware", "emulator"));
        let p = profile(&emulated).unwrap();
        assert_eq!(p.validate(), [TimingError::MeasuredOnEmulator]);
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Stated,
            "an emulator run claims nothing measured"
        );

        let p = profile(&format!("{bare}{ON_HARDWARE}")).unwrap();
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Measured { run: "r1".into() }
        );
        let c = p.conditions.unwrap();
        assert_eq!(
            (c.runner, c.load.as_str()),
            (RunnerKind::Hardware, "the suite alone")
        );

        // Each condition the premise rests on is required, and an unknown
        // one is refused.
        for drop in ["commit", "build", "load", "runner"] {
            let t: String = ON_HARDWARE
                .lines()
                .filter(|l| !l.starts_with(drop))
                .map(|l| format!("{l}\n"))
                .collect();
            assert!(profile(&format!("{bare}{t}")).is_err(), "without `{drop}`");
        }
        assert!(profile(&format!("{bare}{ON_HARDWARE}temperature = 40\n")).is_err());
    }

    #[test]
    fn each_overhead_is_its_own_term_with_the_profiles_evidence() {
        use crate::rta::{Term, TermEvidence};
        let p = profile(&format!(
            "board = \"b\"\nsource = \"measured\"\nrun = \"r7\"\nrelease_us = 4\n\
             context_switch_us = 3\ncrpd_us = 0\n{ON_HARDWARE}"
        ))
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

    /// #6328 E1 -- the profile the timing suite's writer
    /// (`scripts/bench/timing-log-to-profile.py`) writes is one this type
    /// reads and believes. The writer's self-test writes the same file byte
    /// for byte, so the two cannot drift apart.
    #[test]
    fn the_writers_profile_parses_validates_and_names_its_run() {
        use crate::rta::TermEvidence;
        let text = include_str!("../tests/data/timing-profile-measured.toml");
        let doc: toml::Table = text.parse().unwrap();
        let p: TimingProfile = doc["timing"]["profiles"]["an385-measured"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(p.validate(), []);
        assert_eq!(p.release_us, Some(5));
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Measured {
                run: "an385-2026-12-13-a".into()
            }
        );
        assert_eq!(p.conditions.unwrap().clock_hz, Some(25_000_000));
    }

    #[test]
    fn an_unknown_key_is_refused() {
        assert!(profile("board = \"b\"\nsource = \"stated\"\ntick_hz = 1000\n").is_err());
    }

    const BOARD: &str = "board = \"mps2-an385\"\nsource = \"stated\"\n";

    #[test]
    fn interrupt_sources_become_sporadic_work_and_none_is_a_fact() {
        let p = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"eth-rx\"\nhandler_us = 6\n\
             min_interarrival_us = 100\n"
        ))
        .unwrap();
        assert_eq!(p.validate(), []);
        let irqs = p.overheads().interrupts.unwrap();
        assert_eq!(
            irqs,
            [crate::rta::IrqSource {
                name: "eth-rx".into(),
                c_us: 6,
                evidence: crate::evidence::Evidence::Declared,
                arrival: Some(crate::rta::Arrival {
                    period_us: 100,
                    jitter_us: 0,
                }),
            }]
        );
        let none = profile(&format!("{BOARD}interrupts = []\n")).unwrap();
        assert_eq!(none.overheads().interrupts, Some(vec![]));
        assert_eq!(profile(BOARD).unwrap().overheads().interrupts, None);
    }

    #[test]
    fn an_interrupt_row_refuses_what_it_does_not_read_and_what_bounds_nothing() {
        // Room for a burst count later: today it is refused, not ignored.
        let burst = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"can\"\nhandler_us = 2\n\
             min_interarrival_us = 50\nburst = 4\n"
        ))
        .unwrap_err();
        assert!(burst.to_string().contains("burst"), "{burst}");
        let no_rate = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"can\"\nhandler_us = 2\n"
        ))
        .unwrap_err();
        assert!(
            no_rate.to_string().contains("min_interarrival_us"),
            "{no_rate}"
        );
        let p = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"can\"\nhandler_us = 2\nmin_interarrival_us = 0\n\
             [[interrupts]]\nname = \"can\"\nhandler_us = 2\nmin_interarrival_us = 9\n"
        ))
        .unwrap();
        assert_eq!(
            p.validate(),
            [
                TimingError::ZeroInterarrival("can".into()),
                TimingError::DuplicateInterrupt("can".into())
            ]
        );
    }
}
