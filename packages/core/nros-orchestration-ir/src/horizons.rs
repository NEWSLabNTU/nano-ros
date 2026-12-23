//! When an image's steady-state guarantees begin: at start-up, and after a
//! contract mode change.
//!
//! The response-time verdicts are steady-state: they hold for a fixed task
//! set whose sessions are up. Two transients sit outside them:
//!
//! - **Start-up.** Until the RMW's session is open and its peers are
//!   discovered, early messages are lost or late, and a managed (lifecycle)
//!   node does nothing until it is activated. The start-up horizon is the time
//!   after boot by which every callback's first covered job has completed:
//!
//!   ```text
//!   H_start = session + discovery + activation + max over κ (first(κ) + R(κ))
//!   ```
//!
//!   where `first(κ)` is the earliest κ can be released once the session is
//!   up (a timer's period, since a timer first fires one period after it is
//!   created; an input-released callback's first possible arrival, zero) and
//!   R(κ) is its S7 response time. `activation` is charged only when the
//!   image has a managed node.
//! - **A mode change.** An executor enters a requested mode at its next spin,
//!   which comes at most L_sw (the longest spin period among its sched tasks)
//!   after the request, plus the response time of a callback already running
//!   when it arrives, since a spin starts only once that callback returns.
//!   Old-mode work already released drains within its response time, and
//!   new-mode work is covered from its first release:
//!
//!   ```text
//!   H(→ m) = L_sw + max R + max(max R, max (first(κ) + R(κ)))
//!   ```
//!
//!   Each maximum is over every callback record: until each mode is analysed
//!   on its own, the old mode, the new mode and the running callback all use
//!   the analysis of the union of every mode's callbacks, which is sound
//!   (R_union ≥ R_mode) but pessimistic.
//!
//! A callback that runs once (`OneShot`) is out of the steady-state analysis
//! and has no verdict by design, so neither horizon covers it.
//!
//! Every term comes back as a [`Fact`] with its source. A fact nobody states
//! is a gap with its dimension, never zero.

// RFC-0150 S7.R11 and S7.R12; RFC-0151 D16; #6309.

use serde::{Deserialize, Serialize};

use crate::{
    callback_record::{CallbackRecord, ReleaseKind},
    ftti_realized::Fact,
    rta::{CoreVerdicts, Outcome},
};

/// What a road knows about an image's start-up. Each field `None` is unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupFacts {
    /// The RMW's session set-up, µs: `[rmw.realtime.startup] session_us` in
    /// its `nros-rmw.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_us: Option<u64>,
    /// The RMW's discovery of the image's peers, µs: `[rmw.realtime.startup]
    /// discovery_us`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_us: Option<u64>,
    /// The activation of the image's managed nodes, µs: `[image.<id>.startup]
    /// lifecycle_activation_us` in `system.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_activation_us: Option<u64>,
}

/// One horizon, with its terms in breakdown order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Horizon {
    /// The mode it enters; `None` for start-up.
    pub mode: Option<String>,
    /// Each term, with its name.
    pub terms: Vec<(&'static str, Fact)>,
}

impl Horizon {
    /// The horizon, µs; `None` when any term has no bound.
    #[must_use]
    pub fn us(&self) -> Option<u64> {
        self.terms
            .iter()
            .try_fold(0u64, |acc, (_, f)| Some(acc.saturating_add(f.us()?)))
    }

    /// Every term without a bound, with its name.
    #[must_use]
    pub fn missing(&self) -> Vec<(&'static str, &Fact)> {
        self.terms
            .iter()
            .filter(|(_, f)| f.us().is_none())
            .map(|(n, f)| (*n, f))
            .collect()
    }
}

/// The verdict of `callback`, bounded only by a met hard deadline.
fn response(cores: &[CoreVerdicts], callback: &str) -> Fact {
    let v = cores
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback);
    match v.map(|v| &v.outcome) {
        Some(Outcome::Meets { r_us }) => Fact::Known {
            us: *r_us,
            source: format!("S7's response time of `{callback}`"),
        },
        Some(o) => Fact::Unbounded {
            subject: callback.to_string(),
            why: format!("its verdict has no bound ({})", outcome_word(o)),
        },
        None => Fact::Unbounded {
            subject: callback.to_string(),
            why: "the analysis gives it no verdict: no level plan places its node".to_string(),
        },
    }
}

fn outcome_word(o: &Outcome) -> &'static str {
    match o {
        Outcome::Meets { .. } => "meets",
        Outcome::Misses { .. } => "not shown to meet its deadline",
        Outcome::MeetsWeaklyHard { .. } => "meets only weakly-hard",
        Outcome::Unbounded { .. } => "unbounded",
        Outcome::Refused { .. } => "refused",
    }
}

/// The earliest `r` can be released once the session is up, µs.
fn first_release(r: &CallbackRecord) -> u64 {
    match r.release {
        ReleaseKind::Periodic => r.period_us.unwrap_or(0),
        _ => 0,
    }
}

/// The largest of `first(κ) + R(κ)` (or `R(κ)` alone when `with_first` is
/// false) over `records`: unbounded, naming the callback, when any is. A
/// callback that runs once has no verdict by design and is left out.
fn worst(records: &[CallbackRecord], cores: &[CoreVerdicts], with_first: bool) -> Fact {
    let mut best: Option<(u64, String)> = None;
    for r in records.iter().filter(|r| r.release != ReleaseKind::OneShot) {
        let resp = response(cores, &r.callback);
        let Some(us) = resp.us() else {
            return resp;
        };
        let first = if with_first { first_release(r) } else { 0 };
        let total = first.saturating_add(us);
        if best.as_ref().is_none_or(|(b, _)| total > *b) {
            best = Some((total, r.callback.clone()));
        }
    }
    match best {
        Some((us, cb)) => Fact::Known {
            us,
            source: if with_first {
                format!("`{cb}`'s first release plus its response time")
            } else {
                format!("`{cb}`'s response time")
            },
        },
        None => Fact::NotApplicable {
            why: "the image has no callbacks".to_string(),
        },
    }
}

/// A fact the image states, or the gap of `dim` naming where it goes.
fn stated(v: Option<u64>, source: &str, dim: &'static str, reason: &str) -> Fact {
    match v {
        Some(us) => Fact::Known {
            us,
            source: source.to_string(),
        },
        None => Fact::Unstated {
            dim,
            reason: reason.to_string(),
        },
    }
}

/// The start-up horizon. `managed` are the image's lifecycle nodes.
#[must_use]
pub fn startup(
    facts: &StartupFacts,
    managed: &[String],
    records: &[CallbackRecord],
    cores: &[CoreVerdicts],
) -> Horizon {
    let activation = if managed.is_empty() {
        Fact::NotApplicable {
            why: "the image has no managed node".to_string(),
        }
    } else {
        stated(
            facts.lifecycle_activation_us,
            "the image's stated lifecycle activation",
            "startup",
            &format!(
                "the activation of the image's managed node(s) {} is not stated",
                managed.join(", ")
            ),
        )
    };
    Horizon {
        mode: None,
        terms: vec![
            (
                "session",
                stated(
                    facts.session_us,
                    "the RMW's stated session set-up",
                    "startup",
                    "the RMW's session set-up time is not stated",
                ),
            ),
            (
                "discovery",
                stated(
                    facts.discovery_us,
                    "the RMW's stated discovery",
                    "startup",
                    "the RMW's discovery time is not stated",
                ),
            ),
            ("activation", activation),
            ("first response", worst(records, cores, true)),
        ],
    }
}

/// The horizon of a switch into `mode`, over the union analysis. `sched` is
/// each realized sched task's name and period, whose longest bounds the
/// switch.
#[must_use]
pub fn mode_change(
    mode: &str,
    sched: &[(String, Option<u64>)],
    records: &[CallbackRecord],
    cores: &[CoreVerdicts],
) -> Horizon {
    let switch = match sched.iter().find(|(_, p)| p.is_none()) {
        Some((name, _)) => Fact::Unstated {
            dim: "mode-change",
            reason: format!(
                "sched task `{}` states no period, so its next spin, where it enters the mode, \
                 is unbounded",
                name
            ),
        },
        None => match sched.iter().filter_map(|(n, p)| p.map(|p| (p, n))).max() {
            Some((us, name)) => Fact::Known {
                us,
                source: format!("the longest spin period, sched task `{name}`"),
            },
            None => Fact::Unstated {
                dim: "mode-change",
                reason: "the image realizes no sched task, so nothing bounds when it enters the \
                         mode"
                    .to_string(),
            },
        },
    };
    // A spin starts only once the callback running at the request returns.
    let running = worst(records, cores, false);
    let drain = worst(records, cores, false);
    let fresh = worst(records, cores, true);
    // The later of the two, by bound; an unbounded side wins.
    let settle = match (drain.us(), fresh.us()) {
        (Some(d), Some(f)) if d > f => drain,
        (Some(_), Some(_)) => fresh,
        (None, _) => drain,
        (_, None) => fresh,
    };
    Horizon {
        mode: Some(mode.to_string()),
        terms: vec![("switch", switch), ("running", running), ("settle", settle)],
    }
}

#[cfg(test)]
mod tests;
