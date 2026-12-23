// RFC-0150 §6.3 and §6.8, S8.R5r's L; RFC-0151 D8; #6597.

//! The hop each guard topic's last sample travels, and its delay bound: the
//! `L` of a hazard's detection (`L + R_take + W + R_mon`).
//!
//! A guard hop is one (topic, publisher, subscriber) row: the publisher's
//! transmit components, the link, the subscriber's receive components, in hop
//! order, each with every parameter the build resolves. They live on the
//! realized level ([`GuardHop`]), as pure facts. The half that needs the
//! response-time analysis, a server stage's response time and the
//! publisher's output jitter, is resolved by [`resolve_hops`], a pure
//! function: the `hop-bounds` pass calls it once, and an analysis that feeds
//! `L` back into the arrivals can call it every round.
//!
//! Never zero by assumption:
//!
//! - a hop with no stated stage, or one whose component nobody states, is
//!   unstated ([`HopDelay::Unstated`]), naming what is missing;
//! - a publisher in the same image is not `L = 0`: local delivery is the
//!   RMW's, and its profile states it (`[[rmw.realtime.local]]`) or it is a
//!   gap. A backend that delivers inside the publish call
//!   ([`HopStage::ServerInPublisher`]) still takes up to the publishing
//!   callback's response time: the callback can be preempted between the call
//!   and the delivery, so a sample sent before a fault can land after it;
//! - a topic no publisher of this image writes arrives from outside, over a
//!   link the image's facts must state.
//!
//! The receive side's level pass is not charged twice. The response-time
//! analysis already charges a subscriber "one more pass of its level" when
//! the RMW makes an arrival wait one (`extra_pass`), inside the subscriber's
//! `R`, which the detection's take term carries. So a server the
//! subscriber's own executor polls ([`HopStage::ServerInLevel`]) adds 0 here,
//! and only a server run by a task of its own ([`HopStage::ServerTask`]) is
//! part of `L`.

use std::collections::{BTreeMap, BTreeSet};

use ros_launch_manifest_model::SystemModel;
use serde::{Deserialize, Serialize};

use crate::{
    callback_record::CallbackRecord,
    ftti_budget::HazardBudget,
    rta::{CoreVerdicts, Outcome, Verdict},
    transport_delay::{self as td, Arrival, Bound, Framing, HopInput, OnFull, RoundTime, Stage},
};

/// How a queue that is full treats the next message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueFull {
    OverwriteOldest,
    RefuseWrite,
    Block,
}

impl From<QueueFull> for OnFull {
    fn from(q: QueueFull) -> Self {
        match q {
            QueueFull::OverwriteOldest => OnFull::OverwriteOldest,
            QueueFull::RefuseWrite => OnFull::RefuseWrite,
            QueueFull::Block => OnFull::Block,
        }
    }
}

/// One component of a hop, every parameter resolved by the build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HopStage {
    Queue {
        depth: u64,
        on_full: QueueFull,
    },
    /// A server run by a task of its own: its delay is that task's response
    /// time, from the response-time analysis.
    ServerTask {
        task: String,
        rmin_us: u64,
    },
    /// A server the subscriber's own executor polls. Its wait is the level
    /// pass the subscriber's response time already charges, so it adds 0 to
    /// `L` (see the module notes).
    ServerInLevel {},
    /// Work the publishing callback does inside its publish call: at most that
    /// callback's response time, from the response-time analysis. It adds
    /// nothing to an arrival model, whose release jitter already holds it.
    // GitHub #6688.
    ServerInPublisher {},
    Fragment {
        /// Message bytes one frame carries.
        payload: u64,
    },
    /// A point-to-point link, with every other flow on it.
    Link {
        /// Payload-free byte rate, bytes a second.
        byte_rate: u64,
        /// The most wire bytes a frame takes: `w · payload + c`.
        worst_w: u64,
        worst_c: u64,
        /// The least, which feeds δmin; unstated: δmin is 0.
        min_w: Option<u64>,
        min_c: Option<u64>,
        /// The most consecutive frames the link loses; unstated: `None`.
        max_consecutive_loss: Option<u64>,
        /// Every other flow on the link: bytes, period and jitter.
        others: Vec<LinkFlow>,
    },
    Retransmit {
        round_us: u64,
        limit: Option<u64>,
    },
    Relay {
        turnaround_us: Option<u64>,
    },
    BlackBox {
        min_us: u64,
        max_us: Option<u64>,
    },
    /// A component the hop has, whose presence or parameters nobody states.
    Unstated {
        component: String,
        missing: Vec<String>,
    },
}

/// Another flow on a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkFlow {
    pub bytes: u64,
    pub period_us: u64,
    pub jitter_us: u64,
}

/// A message's wire bound, or why the sizing descriptor states none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageSize {
    Known { bytes: u64 },
    Unstated { reason: String },
}

/// The message a hop carries and how its publisher releases it, before the
/// response-time analysis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HopMessage {
    /// The message's wire bound.
    pub size: MessageSize,
    /// The publishing callback's period and release jitter; `None` when it
    /// has no period (an event-driven publisher whose rate nobody states).
    pub period_us: Option<u64>,
    /// `None` when a timer publisher states no jitter, or its kernel no
    /// tick: unknown, never 0.
    pub jitter_us: Option<u64>,
    /// Which fact `jitter_us` is missing when it is `None`
    /// ([`crate::rta::release_jitter_us`]); a `None` jitter that names none
    /// is missing the jitter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jitter_unstated: Option<crate::rta::ReleaseUnstated>,
    /// The publishing callback, whose response time widens the jitter of
    /// what it sends; `None` for a publisher outside this image.
    pub callback: Option<String>,
    pub reliable: bool,
}

/// One guard hop: a guard topic from one publisher to one subscriber.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GuardHop {
    pub topic: String,
    /// The publishing node, or `<outside>` for a topic no node of this
    /// image publishes.
    pub publisher: String,
    /// The subscribing endpoint: the detector that takes the guard topic.
    pub subscriber: String,
    pub message: HopMessage,
    /// The components in hop order: transmit, link, receive.
    pub stages: Vec<HopStage>,
}

/// A hop's delay bound, once the response times are known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HopDelay {
    Known {
        dmin_us: u64,
        dmax_us: u64,
        /// The stage kinds the bound sums, in hop order.
        stages: Vec<String>,
    },
    /// A fact nobody stated: a premise (dimension `transport-delay`).
    Unstated { reason: String },
    /// A stated hop with no bound (a stage whose own rule is unbounded).
    Unbounded { why: String },
}

/// A guard hop with its bound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedHop {
    pub topic: String,
    pub publisher: String,
    pub subscriber: String,
    pub delay: HopDelay,
}

/// Why a response time is not a bound.
enum NoBound {
    /// The analysis gives it no verdict: a fact nobody stated.
    Gap(String),
    /// Its verdict is not shown to meet its deadline, unbounded or refused: the hop has no bound (RFC-0151
    /// D7 step 4, as the fixed point reads a missing producer), never a gap
    /// that reads as bounded once stated.
    Unbounded(String),
}

/// A verdict's response-time bound: only a met one is a bound (a weakly-hard
/// met one included).
fn bound_of(v: &Verdict, name: &str) -> Result<u64, NoBound> {
    match &v.outcome {
        Outcome::Meets { r_us } | Outcome::MeetsWeaklyHard { r_us, .. } => Ok(*r_us),
        Outcome::Misses { why, .. } => Err(NoBound::Unbounded(format!(
            "`{name}` is not shown to meet its deadline: {why}"
        ))),
        // A missing fact or a refusal: either way the hop has no bound here,
        // as before the two were told apart (#6711).
        o @ (Outcome::Unbounded { .. } | Outcome::Refused { .. }) => {
            Err(NoBound::Unbounded(format!(
                "`{name}` has no response-time bound: {}",
                o.no_bound().unwrap_or_default()
            )))
        }
    }
}

/// A callback's response-time bound from the verdicts.
fn response_us(verdicts: &[CoreVerdicts], callback: &str) -> Result<u64, NoBound> {
    let v = verdicts
        .iter()
        .flat_map(|c| &c.verdicts)
        .find(|v| v.callback == callback)
        .ok_or_else(|| {
            NoBound::Gap(format!(
                "the response-time analysis gives `{callback}` no verdict"
            ))
        })?;
    bound_of(v, callback)
}

/// An RMW backend task's response-time bound, from the verdicts the backend's
/// stated tasks get (`CoreVerdicts::backend`, named for the task).
///
/// A multi-core image has one such verdict per core and nothing yet states
/// which core runs the task, so this takes the worst of them: any unbounded
/// one makes the stage unbounded, otherwise the largest response time.
// #6707 states the task's core; then this reads that core's verdict only.
fn task_response_us(verdicts: &[CoreVerdicts], task: &str) -> Result<u64, NoBound> {
    let mut found = false;
    let mut worst = 0u64;
    for v in verdicts
        .iter()
        .flat_map(|c| &c.backend)
        .filter(|v| v.callback == task)
    {
        found = true;
        worst = worst.max(bound_of(v, task)?);
    }
    if found {
        Ok(worst)
    } else {
        Err(NoBound::Gap(format!(
            "the response-time analysis gives the RMW task `{task}` no verdict"
        )))
    }
}

/// The release of a hop's publishing callback, as the analysis settled it.
// GitHub #6718.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettledRelease {
    /// Nothing settled it (a timer, whose record's release is its timer):
    /// the hop's own [`HopMessage`] period and jitter stand.
    Stated,
    /// The settled release: its period (`None` keeps the message's stated
    /// one) and its release jitter, which already carries every upstream
    /// publisher's response time.
    Release {
        period_us: Option<u64>,
        jitter_us: u64,
    },
    /// The release has no bound, and why.
    Unbounded(String),
}

/// Every guard hop's delay bound, from the realized level's hops and the
/// response-time verdicts, each publisher at its record's release.
#[must_use]
pub fn resolve_hops(hops: &[GuardHop], verdicts: &[CoreVerdicts]) -> Vec<ResolvedHop> {
    resolve_hops_settled(hops, verdicts, &|_| SettledRelease::Stated)
}

/// [`resolve_hops`], with each publishing callback's release as `settled`
/// says. The publisher's output jitter is its release jitter plus its
/// response time (S3.R1); for a callback released by its inputs, that
/// release jitter is the settled one, `J + R⁺` of every hop upstream, never
/// the record's round-0 value, which under-states it.
#[must_use]
pub fn resolve_hops_settled(
    hops: &[GuardHop],
    verdicts: &[CoreVerdicts],
    settled: &dyn Fn(&str) -> SettledRelease,
) -> Vec<ResolvedHop> {
    hops.iter()
        .map(|h| ResolvedHop {
            topic: h.topic.clone(),
            publisher: h.publisher.clone(),
            subscriber: h.subscriber.clone(),
            delay: resolve(h, verdicts, settled),
        })
        .collect()
}

fn resolve(
    h: &GuardHop,
    verdicts: &[CoreVerdicts],
    settled: &dyn Fn(&str) -> SettledRelease,
) -> HopDelay {
    let mut missing = Vec::new();
    let mut unbounded = Vec::new();
    if h.stages.is_empty() {
        missing.push("no transmit, link or receive component is stated for this hop".to_string());
    }
    let bytes = match &h.message.size {
        MessageSize::Known { bytes } => Some(*bytes),
        MessageSize::Unstated { reason } => {
            missing.push(format!("message-size: {reason}"));
            None
        }
    };
    let (stated_period, release_jitter) = match h.message.callback.as_deref().map(settled) {
        None | Some(SettledRelease::Stated) => {
            if h.message.jitter_us.is_none() {
                let fact = h
                    .message
                    .jitter_unstated
                    .unwrap_or(crate::rta::ReleaseUnstated::Jitter);
                let what = match fact {
                    crate::rta::ReleaseUnstated::Jitter => "the release jitter of",
                    crate::rta::ReleaseUnstated::Tick => "the kernel tick that releases",
                };
                missing.push(format!(
                    "{what} `{}` (`{}`) is not stated",
                    h.publisher,
                    fact.field()
                ));
            }
            (h.message.period_us, h.message.jitter_us)
        }
        Some(SettledRelease::Release {
            period_us,
            jitter_us,
        }) => (period_us.or(h.message.period_us), Some(jitter_us)),
        Some(SettledRelease::Unbounded(why)) => {
            unbounded.push(format!("the publisher's release: {why}"));
            (h.message.period_us, None)
        }
    };
    let period = stated_period.or_else(|| {
        missing.push(format!(
            "the rate of `{}`'s publications on `{}` is not stated",
            h.publisher, h.topic
        ));
        None
    });
    let jitter = match (&h.message.callback, release_jitter) {
        (_, None) => None,
        (None, Some(j)) => Some(j),
        (Some(cb), Some(j)) => match response_us(verdicts, cb) {
            // GitHub #6786: counts a timer's tick twice (in `j` and in `r`,
            // measured from the nominal release); sound, and removed with
            // `fixed_point::behind`'s once R- exists (RFC-0154 D5).
            Ok(r) => Some(j + r),
            Err(NoBound::Gap(why)) => {
                missing.push(format!("the publisher's output jitter: {why}"));
                None
            }
            Err(NoBound::Unbounded(why)) => {
                unbounded.push(format!("the publisher's output jitter: {why}"));
                None
            }
        },
    };
    let mut stages = Vec::new();
    for s in &h.stages {
        match s {
            HopStage::Unstated {
                component,
                missing: m,
            } => {
                missing.push(format!("{component}: {}", m.join(", ")));
            }
            HopStage::ServerInLevel {} => {}
            HopStage::ServerInPublisher {} => match &h.message.callback {
                None => missing.push(format!(
                    "the callback of `{}` that publishes `{}`, which delivers the sample itself",
                    h.publisher, h.topic
                )),
                // With no bound, the publisher's output jitter above says why.
                Some(cb) => {
                    if let Ok(r_us) = response_us(verdicts, cb) {
                        stages.push(Stage::ServerPublisher { r_us });
                    }
                }
            },
            HopStage::ServerTask { task, rmin_us } => match task_response_us(verdicts, task) {
                Ok(r) => stages.push(Stage::ServerTask {
                    r_us: Some(r),
                    rmin_us: *rmin_us,
                }),
                Err(NoBound::Gap(why)) => missing.push(format!("server task: {why}")),
                Err(NoBound::Unbounded(why)) => unbounded.push(format!("server task: {why}")),
            },
            HopStage::Queue { depth, on_full } => stages.push(Stage::Queue {
                on_full: (*on_full).into(),
                depth: *depth,
            }),
            HopStage::Fragment { payload } => stages.push(Stage::Fragment { payload: *payload }),
            HopStage::Link {
                byte_rate,
                worst_w,
                worst_c,
                min_w,
                min_c,
                max_consecutive_loss,
                others,
            } => stages.push(Stage::Link {
                byte_rate: Some(*byte_rate),
                worst: Some(Framing {
                    w: *worst_w,
                    c: *worst_c,
                }),
                min: min_w.zip(*min_c).map(|(w, c)| Framing { w, c }),
                max_consecutive_loss: *max_consecutive_loss,
                others: others
                    .iter()
                    .map(|f| td::Flow {
                        bytes: f.bytes,
                        arrival: Arrival {
                            period_us: f.period_us,
                            jitter_us: f.jitter_us,
                        },
                    })
                    .collect(),
            }),
            HopStage::Retransmit { round_us, limit } => stages.push(Stage::Retransmit {
                round: RoundTime::Constant(*round_us),
                limit: *limit,
            }),
            HopStage::Relay { turnaround_us } => stages.push(Stage::Relay {
                turnaround_us: *turnaround_us,
            }),
            HopStage::BlackBox { min_us, max_us } => stages.push(Stage::BlackBox {
                min_us: *min_us,
                max_us: *max_us,
            }),
        }
    }
    if !unbounded.is_empty() {
        return HopDelay::Unbounded {
            why: format!(
                "the hop of `{}` from `{}` to `{}`: {}",
                h.topic,
                h.publisher,
                h.subscriber,
                unbounded.join("; ")
            ),
        };
    }
    let (Some(bytes), Some(period_us), Some(jitter_us), true) =
        (bytes, period, jitter, missing.is_empty())
    else {
        return HopDelay::Unstated {
            reason: format!(
                "the hop of `{}` from `{}` to `{}` is not stated: {}",
                h.topic,
                h.publisher,
                h.subscriber,
                missing.join("; ")
            ),
        };
    };
    let input = HopInput {
        bytes,
        arrival: Arrival {
            period_us,
            jitter_us,
        },
        reliable: h.message.reliable,
    };
    let bound = td::hop_bound(&input, &stages);
    match bound.dmax {
        Bound::Us(dmax_us) => HopDelay::Known {
            dmin_us: bound.dmin_us,
            dmax_us,
            stages: bound.stages.iter().map(|s| s.kind.to_string()).collect(),
        },
        Bound::Unbounded(why) => HopDelay::Unbounded {
            why: format!(
                "the hop of `{}` from `{}` to `{}`: {why}",
                h.topic, h.publisher, h.subscriber
            ),
        },
    }
}

// GitHub #6690 -- δmin was the worst hop's own, which understates the
// spread when another publisher's hop is faster.
/// `L` for one detector over the hops that reach it on its topic: δmax is the
/// largest over those hops and δmin the least, so δmax − δmin spans every
/// publisher's hop. The stages are the worst hop's, the ones that set δmax.
/// Unstated when any hop is, or when no hop reaches it.
#[must_use]
pub fn transport_delay_for(hops: &[ResolvedHop], topic: &str, subscriber: &str) -> HopDelay {
    let mine: Vec<&ResolvedHop> = hops
        .iter()
        .filter(|h| h.topic == topic && h.subscriber == subscriber)
        .collect();
    if mine.is_empty() {
        return HopDelay::Unstated {
            reason: format!("no hop of `{topic}` to `{subscriber}` is lowered"),
        };
    }
    let mut worst: Option<(u64, &ResolvedHop)> = None;
    let mut least_dmin: Option<u64> = None;
    let mut unstated = Vec::new();
    for h in &mine {
        match &h.delay {
            HopDelay::Unstated { reason } => unstated.push(reason.clone()),
            HopDelay::Unbounded { why } => return HopDelay::Unbounded { why: why.clone() },
            HopDelay::Known {
                dmin_us, dmax_us, ..
            } => {
                if worst.is_none_or(|(w, _)| *dmax_us > w) {
                    worst = Some((*dmax_us, h));
                }
                least_dmin = Some(least_dmin.map_or(*dmin_us, |m| m.min(*dmin_us)));
            }
        }
    }
    if !unstated.is_empty() {
        return HopDelay::Unstated {
            reason: unstated.join("; "),
        };
    }
    let (dmax_us, h) = worst.expect("a hop, all known");
    let dmin_us = least_dmin.expect("a hop, all known");
    match &h.delay {
        HopDelay::Known { stages, .. } => HopDelay::Known {
            dmin_us,
            dmax_us,
            stages: stages.clone(),
        },
        _ => unreachable!("chosen from the known hops"),
    }
}

/// What the image's RMW and links state about a hop, as the road resolves
/// them from the RMW profile (`[rmw.realtime]`) and the link profiles
/// (`nros-link.toml`). Each list is in hop order; an empty list states no
/// component, which is a gap.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportFacts {
    /// A sample from a publisher in this image to a subscriber in it.
    #[serde(default)]
    pub local: Vec<HopStage>,
    /// A sample from outside the image: the sender's transmit components,
    /// the link, and this image's receive components.
    #[serde(default)]
    pub remote: Vec<HopStage>,
    /// Each topic's wire bound from the sizing descriptor; a topic it does
    /// not size is absent.
    #[serde(default)]
    pub message_bytes: BTreeMap<String, MessageSize>,
}

/// The publisher node a guard hop names for a topic no node of this image
/// publishes.
pub const OUTSIDE: &str = "<outside>";

/// The callbacks that publish through endpoint `ep`: those that carry a path
/// whose output is `ep`, and a path that is its own callback (a timer's).
fn publishing_callbacks(
    model: &SystemModel,
    carries: &BTreeSet<(String, String)>,
    records: &[CallbackRecord],
    ep: &str,
) -> Vec<String> {
    let paths: BTreeSet<&str> = model
        .contracts
        .node_paths
        .iter()
        .filter(|(_, p)| p.output.iter().any(|o| o == ep))
        .map(|(k, _)| k.as_str())
        .collect();
    let mut out: BTreeSet<String> = carries
        .iter()
        .filter(|(_, p)| paths.contains(p.as_str()))
        .map(|(k, _)| k.clone())
        .collect();
    out.extend(
        records
            .iter()
            .filter(|r| paths.contains(r.callback.as_str()))
            .map(|r| r.callback.clone()),
    );
    out.into_iter().collect()
}

/// The guard hops of an image: for every hazard whose detector takes its
/// guard topic (every rule but `min-rate-runtime`), one row per publishing
/// callback of the topic in this image, and one from [`OUTSIDE`] when a
/// sample may come from elsewhere: no node of the image publishes it, a
/// publisher is not a node of this model, or another image may run alongside
/// (`alongside_unknown_or_some`, as [`crate::clock_offset`] reads it).
///
/// `transport` is what the road states; `None`, a road that states nothing,
/// leaves every hop a gap that says so. `overheads` are the kernel's facts: a
/// timer publisher's release jitter carries the tick they state.
#[must_use]
pub fn lower(
    model: &SystemModel,
    hazards: &[HazardBudget],
    records: &[CallbackRecord],
    carries: &BTreeSet<(String, String)>,
    transport: Option<&TransportFacts>,
    overheads: &crate::rta::Overheads,
    alongside_unknown_or_some: bool,
) -> Vec<GuardHop> {
    let unstated = |what: &str| {
        vec![HopStage::Unstated {
            component: what.to_string(),
            missing: vec!["the road that built this image states no transport facts".to_string()],
        }]
    };
    let stages = |local: bool| match transport {
        None => unstated(if local {
            "local delivery"
        } else {
            "the hop from outside"
        }),
        Some(t) if local && t.local.is_empty() => vec![HopStage::Unstated {
            component: "local delivery".to_string(),
            missing: vec![
                "the RMW profile states no path for a sample published in the same image \
                 (`[[rmw.realtime.local]]`)"
                    .to_string(),
            ],
        }],
        Some(t) if !local && t.remote.is_empty() => vec![HopStage::Unstated {
            component: "the hop from outside".to_string(),
            missing: vec![
                "no transmit, link or receive component is resolved (`[rmw.realtime]`, \
                 `nros-link.toml`)"
                    .to_string(),
            ],
        }],
        Some(t) => {
            if local {
                t.local.clone()
            } else {
                t.remote.clone()
            }
        }
    };
    let size = |topic: &str| {
        transport
            .and_then(|t| t.message_bytes.get(topic))
            .cloned()
            .unwrap_or_else(|| MessageSize::Unstated {
                reason: format!("the sizing descriptor states no wire bound for `{topic}`"),
            })
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for d in hazards.iter().filter_map(|h| h.detection.as_ref()) {
        if d.rule == "min-rate-runtime" || !seen.insert((d.topic.clone(), d.endpoint.clone())) {
            continue;
        }
        let msg_size = size(&d.topic);
        let reliable = false; // TODO(#6597 part 2): the endpoint's QoS reliability.
        let publishers = model
            .structure
            .topics
            .get(&d.topic)
            .map(|w| w.publishers.clone())
            .unwrap_or_default();
        let mut local_rows = 0;
        let mut foreign = false;
        for ep in &publishers {
            let node = crate::contract_monitors::row_node_fqn(ep);
            if !model.structure.nodes.contains_key(node) {
                foreign = true;
                continue;
            }
            let callbacks = publishing_callbacks(model, carries, records, ep);
            let message = |callback: Option<&str>| {
                let rec = callback.and_then(|c| records.iter().find(|r| r.callback == c));
                // GitHub #6786: a timer's release jitter with the kernel
                // tick in it, as rta charges it; an unstated jitter or tick
                // is missing, never 0 (241's review of #6793).
                let jitter = rec.map_or(Ok(0), |r| crate::rta::release_jitter_us(r, overheads));
                HopMessage {
                    size: msg_size.clone(),
                    period_us: rec.and_then(|r| r.period_us),
                    jitter_us: jitter.ok(),
                    jitter_unstated: jitter.err(),
                    callback: callback.map(str::to_string),
                    reliable,
                }
            };
            if callbacks.is_empty() {
                out.push(GuardHop {
                    topic: d.topic.clone(),
                    publisher: node.to_string(),
                    subscriber: d.endpoint.clone(),
                    message: message(None),
                    stages: stages(true),
                });
            }
            for cb in &callbacks {
                out.push(GuardHop {
                    topic: d.topic.clone(),
                    publisher: cb.clone(),
                    subscriber: d.endpoint.clone(),
                    message: message(Some(cb)),
                    stages: stages(true),
                });
            }
            local_rows += 1;
        }
        if local_rows == 0 || foreign || alongside_unknown_or_some {
            out.push(GuardHop {
                topic: d.topic.clone(),
                publisher: OUTSIDE.to_string(),
                subscriber: d.endpoint.clone(),
                message: HopMessage {
                    size: msg_size,
                    period_us: None,
                    jitter_us: Some(0),
                    jitter_unstated: None,
                    callback: None,
                    reliable,
                },
                stages: stages(false),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests;
