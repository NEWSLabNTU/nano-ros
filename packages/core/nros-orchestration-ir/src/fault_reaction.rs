//! A subscriber's fault reaction, as this image runs it: how the violation
//! starts the path the subscriber names, and how long that hop takes.
//!
//! rlm defines both (contract-semantics.md 4.3 `fault_reaction.reaction`,
//! register K34, v0.3.44): the reaction is a path on the subscriber's own
//! node, and either
//!
//! - its trigger includes the subscription: the detection releases it, and
//!   the hop costs the path's `max_latency`. Not for a silence only the
//!   node's own clock notices (mechanism `application`, register K46): an
//!   input that went silent releases nothing; or
//! - it is a timer path that evaluates the subscription on its tick (a
//!   watchdog, a *polled* reaction): a violation detected at t releases it by
//!   t + one period + the timer's release jitter, and that wait is charged to
//!   the hop once, on top of `max_latency` (`consequence::sampling_cost_ms`,
//!   the formula play_launch's `reaction_hop_ms` charges too); or
//! - it is an input path that `reads:` the subscription (rlm v0.3.61, register
//!   K42): the violation waits for the path's next release by its own trigger.
//!
//! A timer path evaluates a `sampled: true` subscription only when it reads
//! it: its `reads:` names it, or no path's does and it states none. For any
//! other subscription `reads:` cannot say, and the path is taken at its word.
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
//! release wait follows), and so is a `max_latency_ms` a path does not state.
//! The terms that are stated are still a floor under the hop: a floor over
//! `within` refuses as a design misfit, and a floor within it is reported
//! unverified. rlm 0.3.65 leaves such a hop unverified either way; its owner
//! has adopted the floor for a later tag, so until nano-ros pins that tag it
//! refuses a few contracts play_launch reports unverified.

use std::fmt;

use ros_launch_manifest_model::{
    DetectMechanism, FaultKind, PathContract, SubContract, SystemModel,
};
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
    /// An input path that `reads:` the subscription: detection waits for the
    /// path's next release. `wait_ms` is the `max_outage` of its one trigger,
    /// `None` when that is not stated or the path has several triggers.
    Read { wait_ms: Option<f64> },
    /// None of these: the violation would never start it.
    Unreachable,
}

impl ReactionStart {
    /// The wait between the detection and the path's release, ms: 0 for a
    /// triggered path, one period plus the jitter for a polled one (rlm's
    /// `sampling_cost_ms`), the trigger's worst gap for a reading one. `None`
    /// when a term is unknown, or the path is unreachable.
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
            ReactionStart::Read { wait_ms } => *wait_ms,
        }
    }

    /// The part of the wait that is known, ms: a timer's period when its
    /// jitter is not stated. Never more than the wait itself.
    fn sampling_floor_ms(&self) -> f64 {
        match self {
            ReactionStart::Polled {
                period_ms,
                jitter_ms: None,
            } => *period_ms,
            _ => self.sampling_ms().unwrap_or(0.0),
        }
    }
}

/// Two endpoint refs name the same endpoint: the resolved model and the
/// authoring side may differ by a leading slash (the rule
/// [`crate::violation_agreement::node_actions`] joins by).
fn same_ref(a: &str, b: &str) -> bool {
    a.trim_start_matches('/') == b.trim_start_matches('/')
}

/// The node an endpoint or path ref belongs to (`<node FQN>/<name>`).
fn node_of(r: &str) -> &str {
    r.trim_start_matches('/')
        .rsplit_once('/')
        .map_or("", |(n, _)| n)
}

/// Whether the timer path `path` can evaluate `subscriber` on its tick, as
/// far as the contract says: rlm's `consequence::timer_polls` over the model.
///
/// - A sampled subscription (`sampled: true`, the model's `state`): only the
///   paths that read it do, the ones whose `reads` name it, else the timer
///   paths that state no `reads`.
/// - Any other: `reads` cannot name it, so the path is taken at its word. It
///   is a watchdog whose input's own callback stores the arrival time.
fn timer_polls(model: &SystemModel, path: &PathContract, subscriber: &str) -> bool {
    let c = &model.contracts;
    let sampled = c
        .sub_endpoints
        .iter()
        .any(|(r, s)| same_ref(r, subscriber) && s.state);
    let names = |p: &PathContract| p.reads.iter().any(|r| same_ref(r, subscriber));
    let node = node_of(subscriber);
    !sampled
        || names(path)
        || (!path.reads_stated
            && !c
                .node_paths
                .iter()
                .any(|(r, p)| node_of(r) == node && names(p)))
}

/// The trigger in effect for `path`.
///
/// A model written before the path's `trigger` was carried has none; then
/// a non-empty `input` is the trigger, the rule the checker resolves a
/// contract's legacy `input:` by (`PathDecl::effective_trigger`).
fn trigger_of(path: &PathContract) -> EffectiveTrigger {
    // The `trigger` field came with rlm design issue 0052.
    match &path.trigger {
        None if !path.input.is_empty() => EffectiveTrigger::Input(path.input.clone()),
        _ => path.effective_trigger(),
    }
}

/// Whether `subscriber` is one of the inputs that trigger `path`.
fn triggers(path: &PathContract, subscriber: &str) -> bool {
    matches!(trigger_of(path), EffectiveTrigger::Input(eps)
        if eps.iter().any(|e| same_ref(e, subscriber)))
}

/// Whether the reaction has to cover a silence that only the node's own clock
/// notices: rlm's `consequence::silence_is_noticed_by_the_node` (register K46)
/// over the model. The mechanism is `application`, and `on` names `omission`
/// or `loss`, or is omitted while the subscriber states a `max_outage`.
fn silent(sub: &SubContract) -> bool {
    sub.on_violation.as_ref().is_some_and(|ov| {
        ov.mechanism == DetectMechanism::Application
            && if ov.on.is_empty() {
                sub.max_outage_ms.is_some()
            } else {
                ov.on
                    .iter()
                    .any(|k| matches!(k, FaultKind::Omission | FaultKind::Loss))
            }
    })
}

/// What an unreachable reaction tells the author when [`silent`] is why:
/// rlm's `consequence::SILENT_INPUT_HELP`.
const SILENT_INPUT_HELP: &str = "the path is released by the input it reacts to, and an input \
     that went silent releases nothing: name the path that evaluates the timeout, a timer path or \
     one that `reads:` the input";

/// How `path`, named by `subscriber`'s fault reaction, starts: the model's
/// counterpart of rlm's `consequence::reaction_start`, which reads a
/// contract's `PathDecl` where this reads the resolved `PathContract`.
pub fn reaction_start(model: &SystemModel, path: &PathContract, subscriber: &str) -> ReactionStart {
    match trigger_of(path) {
        EffectiveTrigger::Input(eps) if eps.iter().any(|e| same_ref(e, subscriber)) => {
            let silent = model
                .contracts
                .sub_endpoints
                .iter()
                .any(|(r, s)| same_ref(r, subscriber) && silent(s));
            if silent {
                ReactionStart::Unreachable
            } else {
                ReactionStart::Triggered
            }
        }
        EffectiveTrigger::Input(eps) if path.reads.iter().any(|r| same_ref(r, subscriber)) => {
            let wait_ms = match eps.as_slice() {
                [one] => model
                    .contracts
                    .sub_endpoints
                    .iter()
                    .find(|(r, _)| same_ref(r, one))
                    .and_then(|(_, s)| s.max_outage_ms),
                _ => None,
            };
            ReactionStart::Read { wait_ms }
        }
        EffectiveTrigger::Timer { rate_hz }
            if rate_hz > 0.0 && timer_polls(model, path, subscriber) =>
        {
            ReactionStart::Polled {
                period_ms: 1000.0 / rate_hz,
                jitter_ms: path.timer_jitter_ms,
            }
        }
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
    /// The path is unreachable because the input that triggers it is the one
    /// that went silent.
    pub silent_input: bool,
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

    /// The least the hop can be, ms: every stated term, an unstated one as 0.
    pub fn hop_floor_ms(&self) -> f64 {
        self.max_latency_ms.unwrap_or(0.0) + self.start.sampling_floor_ms()
    }

    /// The terms the floor is made of, and the ones it leaves out because
    /// this target or the contract does not state them.
    fn floor_terms(&self) -> (Vec<&'static str>, Vec<&'static str>) {
        let (mut stated, mut unstated) = (Vec::new(), Vec::new());
        match &self.start {
            ReactionStart::Polled { jitter_ms, .. } => {
                stated.push("the period");
                if jitter_ms.is_some() {
                    stated.push("the jitter");
                } else {
                    unstated.push("jitter");
                }
            }
            ReactionStart::Read { wait_ms } => {
                if wait_ms.is_some() {
                    stated.push("the trigger's max_outage");
                } else {
                    unstated.push("read wait");
                }
            }
            ReactionStart::Triggered | ReactionStart::Unreachable => {}
        }
        if self.max_latency_ms.is_some() {
            stated.push("max_latency");
        } else {
            unstated.push("max_latency");
        }
        if stated.is_empty() {
            stated.push("nothing stated");
        }
        (stated, unstated)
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
            (ReactionStart::Read { wait_ms: None }, _) => Some(format!(
                "`{}` reads the subscription when its own trigger releases it, and that \
                 trigger is not one subscription with a `max_outage`",
                self.reaction
            )),
            _ => None,
        }
    }

    /// The hop is provably over its `within`: its floor is, which is the hop
    /// itself when every term is stated.
    pub fn exceeds_within(&self) -> bool {
        self.start != ReactionStart::Unreachable
            && self.within_ms.is_some_and(|w| self.hop_floor_ms() > w)
    }
}

impl fmt::Display for ReactionHop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` -> `{}`: ", self.endpoint, self.reaction)?;
        match &self.start {
            ReactionStart::Unreachable if self.silent_input => {
                return write!(f, "{SILENT_INPUT_HELP}");
            }
            ReactionStart::Unreachable => {
                return write!(
                    f,
                    "the path's trigger does not include the subscription and the path does \
                     not read it, so the violation would never start it"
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
                None => write!(
                    f,
                    "polled on the path's timer, waiting {period_ms:.2} ms (one period) + its \
                     release jitter (not stated)"
                )?,
            },
            ReactionStart::Read { wait_ms: Some(w) } => write!(
                f,
                "read at the path's next release, waiting {w:.2} ms (its trigger's max_outage)"
            )?,
            ReactionStart::Read { wait_ms: None } => {
                write!(f, "read at the path's next release, wait not known")?
            }
        }
        match self.max_latency_ms {
            Some(l) => write!(f, ", then max_latency {l:.2} ms")?,
            None => write!(f, ", max_latency not stated")?,
        }
        match (self.hop_ms(), self.within_ms) {
            (Some(h), Some(w)) => write!(f, " = {h:.2} ms against within {w:.2} ms"),
            (Some(h), None) => write!(f, " = {h:.2} ms (no within stated)"),
            (None, Some(w)) => {
                let (stated, unstated) = self.floor_terms();
                let floor = self.hop_floor_ms();
                write!(
                    f,
                    ": at least {floor:.2} ms, from {}; {} unstated",
                    stated.join(" and "),
                    unstated.join(" and ")
                )?;
                if floor > w {
                    write!(f, ", over within {w:.2} ms (design misfit)")
                } else {
                    write!(f, ", against within {w:.2} ms: unverified")
                }
            }
            (None, None) => write!(f, ": hop unknown"),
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
                 subscription triggers, or a path that reads it. Name such a path, or give \
                 the path the subscription as its trigger or in its `reads:`.",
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
        let start = reaction_start(model, path, ep_ref);
        out.push(ReactionHop {
            endpoint: ep_ref.clone(),
            reaction: path_ref.clone(),
            silent_input: start == ReactionStart::Unreachable
                && silent(sub)
                && triggers(path, ep_ref),
            start,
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

    /// A timer that states no jitter still waits its period: 100 + 40 ms is
    /// a floor, and one over `within` refuses.
    #[test]
    fn an_unstated_jitter_still_refuses_a_floor_over_within() {
        let err = check_model(&model(DECIDE, "        within_ms: 1.0\n", &timer(None)))
            .expect_err("at least 140 ms against 1 ms");
        let text = err.to_string();
        assert!(matches!(err, FaultReactionError::Exceeded(_)), "{text}");
        assert!(
            text.contains(
                "at least 140.00 ms, from the period and max_latency; jitter unstated, \
                 over within 1.00 ms (design misfit)"
            ),
            "{text}"
        );
    }

    /// An unstated `max_latency` leaves the period as the floor.
    #[test]
    fn an_unstated_latency_still_refuses_a_period_over_within() {
        let mut m = model(DECIDE, "        within_ms: 99.0\n", &timer(Some(0.0)));
        m.contracts
            .node_paths
            .get_mut(DECIDE)
            .expect("the path")
            .max_latency_ms = None;
        assert!(matches!(
            check_model(&m),
            Err(FaultReactionError::Exceeded(_))
        ));
    }

    /// A timer path is a reaction only when it polls the input: every shape a
    /// node can give the watched subscription, as rlm tests them.
    #[test]
    fn a_timer_path_that_does_not_read_a_sampled_input_is_unreachable() {
        const AVAILABILITY: &str = "/system/mrm_handler/availability";
        let odom: &[&str] = &["/system/mrm_handler/odom"];
        // The reads of the reaction path (`None`: not stated), and of another.
        let polls = |sampled: bool, own: Option<&[&str]>, other: &[&str]| {
            let list = |r: &[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let mut m = model(DECIDE, "", &timer(Some(0.0)));
            let c = &mut m.contracts;
            c.sub_endpoints.get_mut(AVAILABILITY).expect("sub").state = sampled;
            let p = c.node_paths.get_mut(DECIDE).expect("path");
            p.reads = list(own.unwrap_or_default());
            p.reads_stated = own.is_some();
            c.node_paths
                .get_mut("/system/mrm_handler/on_gear")
                .expect("path")
                .reads = list(other);
            match check_model(&m) {
                Ok(h) => {
                    assert!(matches!(h[0].start, ReactionStart::Polled { .. }));
                    true
                }
                Err(e) => {
                    assert!(matches!(e, FaultReactionError::Unreachable(_)), "{e}");
                    false
                }
            }
        };
        // Sampled: read by name, or by default.
        assert!(polls(true, Some(&[AVAILABILITY]), &[]));
        assert!(polls(true, None, &[]));
        // The path says what it reads, and the input is not in it.
        assert!(!polls(true, Some(odom), &[]));
        assert!(!polls(true, Some(&[]), &[]));
        // The path says nothing, and another path is the reader.
        assert!(!polls(true, None, &[AVAILABILITY]));
        // Not sampled: what the path does read says nothing about the input.
        assert!(polls(false, Some(odom), &[]));
        assert!(polls(false, None, &[]));
    }

    /// Under `application` only the node's own clock notices a silence, so a
    /// path the silent input triggers is no reaction to one. Every other
    /// mechanism and fault class keeps its start, as rlm tests them.
    #[test]
    fn a_path_released_by_the_silent_input_is_unreachable() {
        use DetectMechanism as M;
        use FaultKind as F;
        const ON_INPUT: &str = "/system/mrm_handler/on_availability";
        let judged = |reaction: &str, on: &[F], mechanism: M, outage: bool, both: bool| {
            let mut m = model(reaction, "", &timer(Some(0.0)));
            let c = &mut m.contracts;
            let sub = c
                .sub_endpoints
                .get_mut("/system/mrm_handler/availability")
                .expect("sub");
            if !outage {
                sub.max_outage_ms = None;
            }
            let ov = sub.on_violation.as_mut().expect("reaction");
            ov.on = on.to_vec();
            ov.mechanism = mechanism;
            if both {
                let p = c.node_paths.get_mut(ON_INPUT).expect("path");
                p.input.push("/system/mrm_handler/gear".into());
                p.trigger = Some(EffectiveTrigger::Input(p.input.clone()));
            }
            check_model(&m).map(|h| h[0].start.clone())
        };
        let refused = |r: Result<ReactionStart, FaultReactionError>| {
            let text = r.expect_err("refused").to_string();
            assert!(text.contains(SILENT_INPUT_HELP), "{text}");
        };
        for on in [&[F::Omission][..], &[F::Loss], &[F::Late, F::Omission], &[]] {
            refused(judged(ON_INPUT, on, M::Application, true, false));
            // Another trigger input: its wait is not stated either.
            refused(judged(ON_INPUT, on, M::Application, true, true));
            // An event callback or the updater can start it.
            for m in [M::Qos, M::Diagnostics] {
                assert_eq!(
                    judged(ON_INPUT, on, m, true, false),
                    Ok(ReactionStart::Triggered),
                    "{on:?}"
                );
            }
            // The path that evaluates the timeout, its period counted.
            assert!(matches!(
                judged(DECIDE, on, M::Application, true, false),
                Ok(ReactionStart::Polled { .. })
            ));
        }
        // Noticed on a message that arrives.
        for k in [
            F::Late,
            F::Reported,
            F::Repetition,
            F::Resequencing,
            F::Insertion,
        ] {
            assert_eq!(
                judged(ON_INPUT, &[k], M::Application, true, false),
                Ok(ReactionStart::Triggered),
                "{k:?}"
            );
        }
        // No `on` and no `max_outage`: no silence is claimed.
        assert_eq!(
            judged(ON_INPUT, &[], M::Application, false, false),
            Ok(ReactionStart::Triggered)
        );
    }

    /// An input path that reads the faulty input reacts at its next release:
    /// its trigger's `max_outage` is the wait, and an unstated one is unknown.
    #[test]
    fn an_input_path_that_reads_the_input_waits_for_its_trigger() {
        const GEAR: &str = "/system/mrm_handler/on_gear";
        let mut m = model(GEAR, "        within_ms: 50.0\n", &timer(Some(0.0)));
        m.contracts.node_paths.get_mut(GEAR).expect("path").reads =
            vec!["/system/mrm_handler/availability".into()];
        let hops = check_model(&m).expect("a 5 ms floor fits 50 ms");
        assert_eq!(hops[0].start, ReactionStart::Read { wait_ms: None });
        assert_eq!(hops[0].hop_ms(), None);
        assert!(hops[0].unknown().is_some());

        let mut gear = m.contracts.sub_endpoints["/system/mrm_handler/availability"].clone();
        gear.on_violation = None;
        gear.max_outage_ms = Some(60.0);
        m.contracts
            .sub_endpoints
            .insert("/system/mrm_handler/gear".into(), gear);
        let err = check_model(&m).expect_err("60 + 5 ms misses 50 ms");
        assert!(err.to_string().contains("65.00 ms"), "{err}");
    }

    /// A timer that states no jitter is an unknown term, never 0 ms: a hop
    /// whose floor fits its `within` is reported unknown, not passed.
    #[test]
    fn an_unstated_timer_jitter_leaves_the_hop_unknown() {
        let m = model(DECIDE, WITHIN_140, &timer(None));
        let text = check_model(&m).expect("a floor within, so not refused")[0].to_string();
        assert!(
            text.ends_with("against within 140.00 ms: unverified"),
            "{text}"
        );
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
