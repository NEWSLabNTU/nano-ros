//! A subscriber's fault reaction, as this image runs it: how the violation
//! starts the path the subscriber names, and how long that hop takes.
//!
//! rlm defines both (contract-semantics.md 4.3 `fault_reaction.reaction`,
//! register K34, v0.3.44): the reaction is a path on the subscriber's own
//! node, and either
//!
//! - its trigger includes the subscription: the detection releases it, and
//!   the hop costs the path's `max_latency`; or
//! - it is a timer path that evaluates the subscription on its tick (a
//!   watchdog, a *polled* reaction): a violation detected at t releases it by
//!   t + one period + the timer's release jitter, and that wait is charged to
//!   the hop once, on top of `max_latency` (`consequence::sampling_cost_ms`,
//!   the formula play_launch's `reaction_hop_ms` charges too).
//!
//! Any other path is never started by the violation (`reaction-unreachable`),
//! and `fault_reaction.within` (the model's `on_violation.within_ms`) bounds
//! the hop (`reaction-within`). Autoware 2.1.0's watchdogs are polled:
//! `mrm_handler`'s availability timeout and `vehicle_cmd_gate`'s heartbeat
//! check both run in their node's timer.
//!
//! # What this refuses, and when it abstains
//!
//! A reaction the violation cannot start refuses: the image would carry the
//! promise and never run it. A hop provably over its `within` refuses,
//! naming every term. A timer whose release jitter this target does not
//! state is an unknown term, never 0 ms (the rule [`crate::ftti_budget`]'s
// The release-wait rule above is nano-ros #6636.
//! release wait follows), so its hop is reported unknown and not
//! judged; so is a path that states no `max_latency_ms`.
//!
//! A path that `reads:` the subscription without being triggered by it
//! (rlm v0.3.61, register K42) is a later tag's reaction; at the tag this
//! crate pins it is unreachable, as rlm v0.3.52 defines it.

use std::fmt;

use ros_launch_manifest_model::{PathContract, SystemModel};
use ros_launch_manifest_sched::EffectiveTrigger;
use ros_launch_manifest_types::consequence::sampling_cost_ms;

/// How a subscriber's fault reaction path starts (rlm K34).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ReactionStart {
    /// The path's trigger includes the subscription: the detection starts it.
    Triggered,
    /// A timer path that evaluates the subscription on its tick: detection
    /// waits for the next release, one period plus the release jitter.
    /// `jitter_ms` is `None` when this target states none (unknown).
    Polled {
        period_ms: f64,
        jitter_ms: Option<f64>,
    },
    /// Neither: the violation would never start it.
    Unreachable,
}

impl ReactionStart {
    /// The wait between the detection and the path's release, ms: 0 for a
    /// triggered path, one period plus the jitter for a polled one (rlm's
    /// `sampling_cost_ms`). `None` when the jitter is unknown, or the path
    /// is unreachable.
    pub fn sampling_ms(&self) -> Option<f64> {
        match self {
            ReactionStart::Triggered => Some(0.0),
            ReactionStart::Polled {
                period_ms,
                jitter_ms: Some(j),
            } => Some(sampling_cost_ms(1000.0 / period_ms, Some(*j))),
            ReactionStart::Polled {
                jitter_ms: None, ..
            }
            | ReactionStart::Unreachable => None,
        }
    }
}

/// Two endpoint refs name the same endpoint: the resolved model and the
/// authoring side may differ by a leading slash (the rule
/// [`crate::violation_agreement::node_actions`] joins by).
fn same_ref(a: &str, b: &str) -> bool {
    a.trim_start_matches('/') == b.trim_start_matches('/')
}

/// How `path`, named by `subscriber`'s fault reaction, starts: the model's
/// counterpart of rlm's `consequence::reaction_start`, which reads a
/// contract's `PathDecl` where this reads the resolved `PathContract`.
///
/// A model written before the path's `trigger` was carried has none; then
/// a non-empty `input` is the trigger, the rule the checker resolves a
/// contract's legacy `input:` by (`PathDecl::effective_trigger`).
pub fn reaction_start(path: &PathContract, subscriber: &str) -> ReactionStart {
    // The `trigger` field came with rlm design issue 0052.
    let trigger = match &path.trigger {
        None if !path.input.is_empty() => EffectiveTrigger::Input(path.input.clone()),
        _ => path.effective_trigger(),
    };
    match trigger {
        EffectiveTrigger::Input(eps) if eps.iter().any(|e| same_ref(e, subscriber)) => {
            ReactionStart::Triggered
        }
        EffectiveTrigger::Timer { rate_hz } if rate_hz > 0.0 => ReactionStart::Polled {
            period_ms: 1000.0 / rate_hz,
            jitter_ms: path.timer_jitter_ms,
        },
        _ => ReactionStart::Unreachable,
    }
}

/// One subscriber's fault reaction, as this image runs it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ReactionHop {
    /// The subscriber (`<node FQN>/<endpoint>`).
    pub endpoint: String,
    /// The reaction path's ref.
    pub reaction: String,
    pub start: ReactionStart,
    /// The path's `max_latency_ms`; `None` when it states none.
    pub max_latency_ms: Option<f64>,
    /// `fault_reaction.within`, ms, when stated.
    pub within_ms: Option<f64>,
}

impl ReactionHop {
    /// The hop `within` bounds, ms: the path's `max_latency` plus, for a
    /// polled reaction, its sampling wait. `None` when a term is unknown.
    pub fn hop_ms(&self) -> Option<f64> {
        Some(self.max_latency_ms? + self.start.sampling_ms()?)
    }

    /// Why the hop is unknown, when it is.
    pub fn unknown(&self) -> Option<String> {
        match (&self.start, self.max_latency_ms) {
            (ReactionStart::Unreachable, _) => None,
            (_, None) => Some(format!("`{}` states no `max_latency_ms`", self.reaction)),
            (
                ReactionStart::Polled {
                    period_ms,
                    jitter_ms: None,
                },
                _,
            ) => Some(format!(
                "`{}` is a timer path (period {period_ms:.2} ms) whose release jitter this \
                 target does not state: give the timer a `jitter` in the target's platform \
                 file (`measured: {{ timers: ... }}`)",
                self.reaction
            )),
            _ => None,
        }
    }

    /// The hop is provably over its `within`.
    pub fn exceeds_within(&self) -> bool {
        matches!((self.hop_ms(), self.within_ms), (Some(h), Some(w)) if h > w)
    }
}

impl fmt::Display for ReactionHop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` -> `{}`: ", self.endpoint, self.reaction)?;
        match &self.start {
            ReactionStart::Unreachable => {
                return write!(
                    f,
                    "the path's trigger does not include the subscription and it is not a \
                     timer path that polls it, so the violation would never start it"
                );
            }
            ReactionStart::Triggered => write!(f, "triggered by the subscription")?,
            ReactionStart::Polled {
                period_ms,
                jitter_ms,
            } => match jitter_ms {
                Some(j) => write!(
                    f,
                    "polled on the path's timer, waiting {period_ms:.2} ms (one period) + \
                     {j:.2} ms (its release jitter)"
                )?,
                None => write!(f, "polled on the path's timer, period {period_ms:.2} ms")?,
            },
        }
        match self.max_latency_ms {
            Some(l) => write!(f, ", then max_latency {l:.2} ms")?,
            None => write!(f, ", max_latency not stated")?,
        }
        match (self.hop_ms(), self.within_ms) {
            (Some(h), Some(w)) => write!(f, " = {h:.2} ms against within {w:.2} ms"),
            (Some(h), None) => write!(f, " = {h:.2} ms (no within stated)"),
            (None, _) => write!(f, ": hop unknown"),
        }
    }
}

/// Every way the fault reactions refuse an image.
#[derive(Debug, Clone, PartialEq)]
pub enum FaultReactionError {
    /// Reactions the violation would never start (`reaction-unreachable`).
    Unreachable(Vec<ReactionHop>),
    /// Reactions whose hop is provably over their `within` (`reaction-within`).
    Exceeded(Vec<ReactionHop>),
}

impl fmt::Display for FaultReactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (hops, head) = match self {
            FaultReactionError::Unreachable(hs) => (
                hs,
                "fault reaction(s) the violation would never start (`reaction-unreachable`, \
                 rlm 4.3 `fault_reaction.reaction`, K34): a reaction is a path the \
                 subscription triggers, or a timer path that polls it. Name such a path, or \
                 give the path the subscription as its trigger.",
            ),
            FaultReactionError::Exceeded(hs) => (
                hs,
                "fault reaction(s) slower than their `within` (`reaction-within`, rlm 4.3, \
                 K34): the hop is the path's `max_latency`, plus one period and the timer's \
                 release jitter for a polled reaction. Shorten a term (a faster timer, a \
                 shorter path) or relax `within`.",
            ),
        };
        write!(f, "{} {head}", hops.len())?;
        for h in hops {
            write!(f, "\n  {h}")?;
        }
        Ok(())
    }
}

impl std::error::Error for FaultReactionError {}

/// Every subscriber's fault reaction in `model`, in endpoint order. A
/// reaction that names no path in the model is skipped here: that refusal is
/// [`crate::violation_agreement`]'s.
pub fn reaction_hops(model: &SystemModel) -> Vec<ReactionHop> {
    let mut out = Vec::new();
    for (ep_ref, sub) in &model.contracts.sub_endpoints {
        let Some(ov) = sub.on_violation.as_ref() else {
            continue;
        };
        let Some((path_ref, path)) = model
            .contracts
            .node_paths
            .get_key_value(ov.reaction.as_str())
            .or_else(|| {
                model
                    .contracts
                    .node_paths
                    .get_key_value(ov.reaction.trim_start_matches('/'))
            })
        else {
            continue;
        };
        out.push(ReactionHop {
            endpoint: ep_ref.clone(),
            reaction: path_ref.clone(),
            start: reaction_start(path, ep_ref),
            max_latency_ms: path.max_latency_ms,
            within_ms: ov.within_ms,
        });
    }
    out
}

/// The build-time verdict: refuses an unreachable reaction first, then a hop
/// provably over its `within`; otherwise every hop, the unknown ones
/// included, for a reader that reports them.
pub fn check_model(model: &SystemModel) -> Result<Vec<ReactionHop>, FaultReactionError> {
    let hops = reaction_hops(model);
    let unreachable: Vec<ReactionHop> = hops
        .iter()
        .filter(|h| h.start == ReactionStart::Unreachable)
        .cloned()
        .collect();
    if !unreachable.is_empty() {
        return Err(FaultReactionError::Unreachable(unreachable));
    }
    let over: Vec<ReactionHop> = hops
        .iter()
        .filter(|h| h.exceeds_within())
        .cloned()
        .collect();
    if !over.is_empty() {
        return Err(FaultReactionError::Exceeded(over));
    }
    Ok(hops)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Autoware 2.1.0 shape: `mrm_handler` stores the availability
    /// message and decides on its 10 Hz timer. `reaction` names the path the
    /// watchdog starts; `path` is that path's trigger and facts.
    fn model(reaction: &str, within: &str, path: &str) -> SystemModel {
        let yaml = format!(
            "meta:\n  version: 1\n\
             structure:\n  scopes: {{}}\n  nodes: {{}}\n\
             contracts:\n  sub_endpoints:\n    /system/mrm_handler/availability:\n      \
             max_outage_ms: 500.0\n      on_violation:\n        on: [omission]\n        \
             reaction: {reaction}\n{within}\
             \n  node_paths:\n    /system/mrm_handler/decide:\n      output: \
             [/system/mrm_handler/operate]\n      max_latency_ms: 40.0\n{path}\
             \n    /system/mrm_handler/on_availability:\n      input: \
             [/system/mrm_handler/availability]\n      output: [/system/mrm_handler/operate]\n      \
             trigger:\n        kind: input\n        value: [/system/mrm_handler/availability]\n      \
             max_latency_ms: 5.0\n    /system/mrm_handler/on_gear:\n      input: \
             [/system/mrm_handler/gear]\n      output: [/system/mrm_handler/operate]\n      \
             trigger:\n        kind: input\n        value: [/system/mrm_handler/gear]\n      \
             max_latency_ms: 5.0\n"
        );
        SystemModel::from_yaml_str(&yaml).expect("fixture parses")
    }

    const DECIDE: &str = "/system/mrm_handler/decide";
    const WITHIN_140: &str = "        within_ms: 140.0\n";

    fn timer(jitter: Option<f64>) -> String {
        let j = jitter.map_or(String::new(), |j| format!("      timer_jitter_ms: {j}\n"));
        format!("      trigger:\n        kind: timer\n        value:\n          rate_hz: 10.0\n{j}")
    }

    /// K34: a timer reaction is polled, and its hop is one period plus the
    /// jitter on top of its `max_latency`: 100 + 0.31 + 40.
    #[test]
    fn a_timer_reaction_is_polled_and_charged_its_period_and_jitter() {
        let m = model(DECIDE, "", &timer(Some(0.31)));
        let hops = check_model(&m).expect("no within: nothing to refuse");
        assert_eq!(hops.len(), 1);
        assert_eq!(
            hops[0].start,
            ReactionStart::Polled {
                period_ms: 100.0,
                jitter_ms: Some(0.31)
            }
        );
        let hop = hops[0].hop_ms().expect("every term known");
        assert!((hop - 140.31).abs() < 1e-9, "{hop}");
    }

    /// The same hop against a `within` it fits, and one it misses by the
    /// jitter alone: the refusal names the wait and the latency.
    #[test]
    fn a_polled_hop_over_its_within_refuses_naming_each_term() {
        check_model(&model(DECIDE, WITHIN_140, &timer(Some(0.0)))).expect("140 ms fits 140 ms");
        let err = check_model(&model(DECIDE, WITHIN_140, &timer(Some(0.31))))
            .expect_err("140.31 ms misses 140 ms");
        let text = err.to_string();
        assert!(matches!(err, FaultReactionError::Exceeded(_)), "{text}");
        for term in [
            "reaction-within",
            "100.00 ms (one period)",
            "0.31 ms",
            "40.00",
            "140.31",
        ] {
            assert!(text.contains(term), "names {term}: {text}");
        }
    }

    /// A timer that states no jitter is an unknown term, never 0 ms: the hop
    /// is reported unknown and not judged, even against a tight `within`.
    #[test]
    fn an_unstated_timer_jitter_leaves_the_hop_unknown() {
        let m = model(DECIDE, "        within_ms: 1.0\n", &timer(None));
        let hops = check_model(&m).expect("unknown, so not refused");
        assert_eq!(hops[0].hop_ms(), None);
        let why = hops[0].unknown().expect("says why");
        assert!(why.contains("jitter"), "{why}");
    }

    /// A path the subscription triggers costs its `max_latency` alone.
    #[test]
    fn a_triggered_reaction_costs_its_latency_alone() {
        let m = model(
            "/system/mrm_handler/on_availability",
            WITHIN_140,
            &timer(None),
        );
        let hops = check_model(&m).expect("5 ms fits");
        assert_eq!(hops[0].start, ReactionStart::Triggered);
        assert_eq!(hops[0].hop_ms(), Some(5.0));
    }

    /// A model that carries no `trigger` (written before rlm design issue
    /// 0052) reads its `input` as the trigger, as the checker does.
    #[test]
    fn a_legacy_path_without_a_trigger_reads_its_input() {
        let yaml = "meta:\n  version: 1\nstructure:\n  scopes: {}\n  nodes: {}\n\
                    contracts:\n  sub_endpoints:\n    /listener/chatter:\n      \
                    max_outage_ms: 150.0\n      on_violation:\n        on: [omission]\n        \
                    reaction: /listener/react\n  node_paths:\n    /listener/react:\n      \
                    input: [/listener/chatter]\n      output: [/talker/chatter]\n";
        let m = SystemModel::from_yaml_str(yaml).expect("parses");
        let hops = check_model(&m).expect("reachable");
        assert_eq!(hops[0].start, ReactionStart::Triggered);
    }

    /// The negative control: a path another input triggers is never started
    /// by this violation, and refuses.
    #[test]
    fn a_path_triggered_by_another_input_is_unreachable() {
        let err = check_model(&model("/system/mrm_handler/on_gear", "", &timer(Some(0.0))))
            .expect_err("unreachable");
        assert!(matches!(err, FaultReactionError::Unreachable(_)));
        let text = err.to_string();
        assert!(text.contains("reaction-unreachable"), "{text}");
        assert!(text.contains("/system/mrm_handler/on_gear"), "{text}");
    }

    /// The sampling wait is rlm's formula: `sampling_cost_ms` at the same
    /// rate and jitter.
    #[test]
    fn the_sampling_wait_is_rlms_formula() {
        let s = ReactionStart::Polled {
            period_ms: 100.0,
            jitter_ms: Some(2.0),
        };
        assert_eq!(s.sampling_ms(), Some(sampling_cost_ms(10.0, Some(2.0))));
    }
}
