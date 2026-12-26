//! The callback record: one per callback, derived
//! from the contract.
//!
//! Every callback the model can see is one dispatchable slot, and each gets a
//! record of how it is RELEASED:
//!
//! | release kind | parameters | contract source |
//! | --- | --- | --- |
//! | periodic | T; D = T unless stated | a timer path's `rate`; its `max_latency` |
//! | sporadic | T_min; D | `arrival_curve.min_interarrival` on the input, or a rate (`max_rate`, the topic's `rate`) |
//! | served | Q per P; D | `budget` + `budget_period` on the input (deprecated in rlm v0.3.31: a reservation is the platform file's) |
//! | one-shot | none | a `once` path: out of the steady-state analysis |
//! | unanalysable | none | an event input with none of these, or a sampled subscription's in-image publishers (derived later) |
//!
//! This is the real-time derivation's step S1 ([`s1`](crate::callback_record::s1)): every
//! record names the rule that built it (`CallbackRecord::rule`) and, for an
//! input, the rule that gave its release (`CallbackRecord::release_rule`),
//! and M1 carries the carries relation between callbacks and paths as an
//! output.
//!
//! C (execution time) is the measurement profile's bound at the path boundary
//! (`"<node>/<path>"`), when the caller has a profile; absent otherwise, and
//! never invented ([`crate::wcet`]).
//!
//! # What counts as a callback
//!
//! What the model names, the same set [`crate::executor_sizing`] counts plus
//! the timers it cannot see there:
//!
//! - a timer: a node path whose trigger is `Timer` (the model has no timer
//!   entity; the path IS the timer);
//! - a subscription and a service server: an INPUT, the place the new keys
//!   go (rlm v0.1.68);
//! - a sampled subscription (`sampled: true`) with no release key of its
//!   own, on a topic the image itself publishes: it inherits the release of
//!   those publishing paths, as a client response does below. That release
//!   is a fixed-point fact, never an S1 one: its arrivals are the
//!   publishers' releases after their response times, which S1 does not
//!   know. Its record is unanalysable with source
//!   [`ReleaseSource::Publishers`](crate::callback_record::ReleaseSource::Publishers), the mark "derived later"
//!   ([`CallbackRecord::release_derived_later`](crate::callback_record::CallbackRecord::release_derived_later)), and keeps the publishers
//!   and the implicit D the fixed point needs. The topic's `rate` does not
//!   release it; the realized-level fixed point checks it against them;
//! - a service client: its response callback. A response follows the node's
//!   own request, so it inherits the release of the paths that issue the
//!   request (`output: [<client>]`): the least T among them, each issuing path
//!   released by its timer or by its inputs. rlm refuses the keys on `cli:`
//!   for that reason;
//! - an action server or client: the contract has no release key for an
//!   action endpoint, so its callbacks are unanalysable.
//!
//! A subscriber's `min_rate_hz` is a FLOOR (what it needs), not a bound on
//! its arrivals, so it releases nothing here.
//!
//! # The rule
//!
//! An unanalysable callback is REFUSED on a safety image, an image whose
//! contract supervises a deadline (a node path carrying `supervise:`,
//! [`crate::derive::supervised_nodes`]): [`check_model`](crate::callback_record::check_model) fails, naming each
//! callback and the two keys that would fix it. On any other image it is
//! REPORTED: [`unanalysable_degradations`](crate::callback_record::unanalysable_degradations), which the derived schedule
//! carries in its degradation record.
//!
//! A release derived later is neither: where the real-time driver runs on the
//! image after this step ([`FixedPointFollows::Yes`](crate::callback_record::FixedPointFollows::Yes)), its fixed point bounds
//! it or reports it, and on a safety image the driver makes this refusal of
//! one it leaves unbounded; elsewhere it is refused here like any other.

use std::collections::{BTreeMap, BTreeSet};

use ros_launch_manifest_model::SystemModel;
use ros_launch_manifest_sched::EffectiveTrigger;
use serde::Serialize;

use crate::{evidence::Evidence, rtos_realizer::Degradation, wcet::WcetProfile};

/// A rule of the real-time derivation, as the outputs record it: which rule
/// built a callback, which gave it its release, and which placed it.
///
/// Serialised as the RFC spells it (`S1.R4`), so a record reads back to the
/// rule text without a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Rule {
    #[serde(rename = "S1.R1")]
    S1R1,
    #[serde(rename = "S1.R2")]
    S1R2,
    #[serde(rename = "S1.R3")]
    S1R3,
    #[serde(rename = "S1.R4")]
    S1R4,
    #[serde(rename = "S1.R5")]
    S1R5,
    #[serde(rename = "S1.R6")]
    S1R6,
    #[serde(rename = "S1.R7")]
    S1R7,
    #[serde(rename = "S1.R8")]
    S1R8,
    #[serde(rename = "S1.R9")]
    S1R9,
    #[serde(rename = "S1.R10")]
    S1R10,
    // GitHub #7573.
    /// A QoS deadline the executor detects is one callback carrying its
    /// reaction path, released by the kernel's timer at most once per
    /// deadline.
    #[serde(rename = "S1.R11")]
    S1R11,
    #[serde(rename = "S2.R1")]
    S2R1,
    #[serde(rename = "S2.R2")]
    S2R2,
    #[serde(rename = "S2.R3")]
    S2R3,
    #[serde(rename = "S2.R4")]
    S2R4,
    #[serde(rename = "S2.R5")]
    S2R5,
    #[serde(rename = "S2.R6")]
    S2R6,
    #[serde(rename = "S2.R7")]
    S2R7,
    #[serde(rename = "S2.R8")]
    S2R8,
    #[serde(rename = "S2.R9")]
    S2R9,
    #[serde(rename = "S2.R10")]
    S2R10,
    #[serde(rename = "S2.R11")]
    S2R11,
    #[serde(rename = "S2.R12")]
    S2R12,
}

impl Rule {
    /// The RFC's spelling, `"S1.R4"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Rule::S1R1 => "S1.R1",
            Rule::S1R2 => "S1.R2",
            Rule::S1R3 => "S1.R3",
            Rule::S1R4 => "S1.R4",
            Rule::S1R5 => "S1.R5",
            Rule::S1R6 => "S1.R6",
            Rule::S1R7 => "S1.R7",
            Rule::S1R8 => "S1.R8",
            Rule::S1R9 => "S1.R9",
            Rule::S1R10 => "S1.R10",
            Rule::S1R11 => "S1.R11",
            Rule::S2R1 => "S2.R1",
            Rule::S2R2 => "S2.R2",
            Rule::S2R3 => "S2.R3",
            Rule::S2R4 => "S2.R4",
            Rule::S2R5 => "S2.R5",
            Rule::S2R6 => "S2.R6",
            Rule::S2R7 => "S2.R7",
            Rule::S2R8 => "S2.R8",
            Rule::S2R9 => "S2.R9",
            Rule::S2R10 => "S2.R10",
            Rule::S2R11 => "S2.R11",
            Rule::S2R12 => "S2.R12",
        }
    }
}

/// A degradation a derivation step reports, tagged with the rule that made
/// it. Serialisable, unlike [`Degradation`], so it can be part of an
/// [`crate::dispatch::Outcome`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct RuleDegradation {
    /// The callback (or callback group) the degradation is about.
    pub subject: String,
    pub rule: Rule,
    /// A short class: `unanalysable`, `out_of_analysis`, `no_task_binding`,
    /// `placement`.
    pub dim: String,
    pub reason: String,
}

/// How a callback is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseKind {
    /// A timer: period T.
    Periodic,
    /// An input with a least inter-arrival time T_min. Also a client
    /// response's inherited release (`Inherited(I)`, S1.R7): the
    /// least spacing among I, with [`ReleaseSource::Request`] and
    /// [`CallbackRecord::inherited_from`] naming I.
    Sporadic,
    /// An input with a budget Q per server period P: analysed as a periodic
    /// task (Q, P) behind a server.
    Served,
    /// A path that fires once (S1.R9): out of the steady-state
    /// analysis, and reported.
    OneShot,
    /// An event input with nothing that bounds its arrivals.
    Unanalysable,
}

impl ReleaseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReleaseKind::Periodic => "periodic",
            ReleaseKind::Sporadic => "sporadic",
            ReleaseKind::Served => "served",
            ReleaseKind::OneShot => "one_shot",
            ReleaseKind::Unanalysable => "unanalysable",
        }
    }
}

/// What the callback is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallbackKind {
    Timer,
    Subscription,
    ServiceServer,
    /// A service client's response callback.
    ServiceClient,
    ActionServer,
    ActionClient,
    /// A path that fires once (S1.R9).
    Once,
    /// A path fired by something the model does not name: an `aperiodic` or
    /// `unclassified` trigger (S1.R10).
    External,
    // GitHub #7573.
    /// A subscriber's QoS deadline the executor detects: its handler, which
    /// runs the reaction path when the deadline expires (S1.R11).
    QosDeadline,
}

impl CallbackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CallbackKind::Timer => "timer",
            CallbackKind::Subscription => "subscription",
            CallbackKind::ServiceServer => "service server",
            CallbackKind::ServiceClient => "service client",
            CallbackKind::ActionServer => "action server",
            CallbackKind::ActionClient => "action client",
            CallbackKind::Once => "one-shot path",
            CallbackKind::External => "externally triggered path",
            CallbackKind::QosDeadline => "QoS deadline handler",
        }
    }
}

/// Where the release parameter came from: the contract fact a reviewer reads
/// to check the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseSource {
    /// A timer path's `rate_hz`.
    TimerRate,
    /// The input's `min_interarrival`.
    MinInterarrival,
    /// The subscriber's `max_rate_hz`.
    MaxRate,
    /// The subscribed topic's `rate_hz`.
    TopicRate,
    /// The input's `budget` + `budget_period`.
    Budget,
    /// A client response: the release of the paths that issue the request.
    /// With an unanalysable release, the issuers are bounded but the
    /// response's arrivals are not derived, which the analysis refuses.
    Request,
    /// A sampled subscription: the release of the image's own paths that
    /// publish its topic. With an unanalysable release, those paths are
    /// bounded and only the fixed point derives its arrivals from them.
    Publishers,
    /// A `once` trigger.
    Once,
    // GitHub #7573.
    /// A subscriber's QoS `deadline_ms`: its handler fires at most once per
    /// deadline.
    QosDeadline,
    /// Nothing: the callback is unanalysable.
    None,
}

/// One callback's record. Times in microseconds.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CallbackRecord {
    /// `"<node FQN>/<path>"` for a callback built from a path (timer, once,
    /// external), the endpoint ref `"<node FQN>/<endpoint>"` for every other
    /// callback.
    pub callback: String,
    /// The node FQN.
    pub node: String,
    pub kind: CallbackKind,
    /// The derivation rule that built this callback: S1.R1, R2, R7, R8, R9 or
    /// R10.
    pub rule: Rule,
    /// For an input (S1.R2), the rule that gave it its release: S1.R3 to R6,
    /// or S1.R7 for a sampled subscription that inherits its publishers'.
    pub release_rule: Option<Rule>,
    pub release: ReleaseKind,
    pub source: ReleaseSource,
    /// Why the release is unanalysable, when it is.
    pub reason: Option<String>,
    /// T (periodic) or T_min (sporadic). `None` for served and unanalysable.
    pub period_us: Option<u64>,
    /// J: a timer's release jitter (`Periodic(T, J)`), 0 when the trigger
    /// states none. `None` for every other release.
    pub jitter_us: Option<u64>,
    /// D: the least `max_latency` of the paths the callback runs (and a
    /// server's `max_response`), else T, T_min or P (an implicit deadline).
    /// `None` when unanalysable and nothing states one.
    pub deadline_us: Option<u64>,
    /// Whether D was stated rather than implicit.
    pub deadline_stated: bool,
    /// The misses its D tolerates (the path's `miss:`), when one path states
    /// D and that path states a tolerance; `None`: D is hard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<crate::rta::MissTolerance>,
    /// C: the summed declared bounds of the paths the callback runs, when
    /// every one of them declares one.
    pub exec_us: Option<u64>,
    /// How C was obtained: the weakest evidence among the paths' bounds.
    /// `None` exactly when C is.
    pub exec_evidence: Option<Evidence>,
    /// Whether it waits mid-run, from the paths it runs
    /// ([`crate::rta::Suspension::sum`]); `None` when any path does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspension: Option<crate::rta::Suspension>,
    /// Why its cost cannot be read, when the boundary it would be read from
    /// is ambiguous; the analysis then refuses the callback with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_refused: Option<String>,
    /// Q (served only).
    pub budget_us: Option<u64>,
    /// P (served only).
    pub budget_period_us: Option<u64>,
    /// A client response's I (S1.R7): the callbacks that carry the paths
    /// issuing its requests. For a sampled subscription that inherits its
    /// release the same way, the callbacks that carry the image's own paths
    /// publishing its topic. Empty for every other callback.
    pub inherited_from: Vec<String>,
    // GitHub #6814.
    /// The other side of a service: for a client, the server callbacks
    /// (`"<node>/<endpoint>"`) of its service; for a server, its clients.
    /// The fixed point derives a client response's arrivals behind the
    /// servers' response, and a server's request arrivals from its clients'
    /// issuers. A peer with no record in the image is in another image, and
    /// not analysed. Empty for every other callback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_peers: Vec<String>,
    /// A subscription's KEEP_LAST depth, the bound of the queue it reads
    /// ([`keep_last_depth`]). `None` for every other callback, and for a
    /// subscription whose contract states none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_depth: Option<u32>,
    /// How many arrival streams (one per publisher) share that queue, on a
    /// record split per stream; `None` when one stream fills it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_shared_by: Option<u32>,
}

impl CallbackRecord {
    /// Whether the kernel's timer releases it, so the kernel rounds its
    /// release to its tick: a timer path's periodic release. The release
    /// models of [`crate::rta::release_jitter_us`] read it here.
    pub fn tick_released(&self) -> bool {
        self.release == ReleaseKind::Periodic
    }
}

impl CallbackRecord {
    // GitHub #6814: the client response.
    /// Whether its release is derived later: a sampled subscription whose
    /// in-image publishers are bounded, or a service client's response whose
    /// issuers are, whose arrivals only the realized-level
    /// fixed point derives (their releases after their response times, and a
    /// response's after the server's too). S1 states no release for it; a
    /// consumer that runs before the fixed point charges it as unbounded.
    #[must_use]
    pub fn release_derived_later(&self) -> bool {
        self.release == ReleaseKind::Unanalysable
            && match self.source {
                ReleaseSource::Publishers => true,
                ReleaseSource::Request => {
                    self.kind == CallbackKind::ServiceClient && !self.inherited_from.is_empty()
                }
                _ => false,
            }
    }

    /// What a release derived later is derived from, in words.
    #[must_use]
    pub fn derived_from(&self) -> &'static str {
        if self.kind == CallbackKind::ServiceClient {
            "its issuers' releases and response times, the server's response and the reply"
        } else {
            "its in-image publishers' releases and response times"
        }
    }
}

/// Whether the real-time driver runs on the image after a check, so a release
/// derived later is left to its realized-level fixed point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixedPointFollows {
    /// It runs on this image after the check: its fixed point bounds a
    /// release derived later, or reports it, and on a safety image the driver
    /// makes the refusal this check skipped. A caller that bakes no image
    /// says the same, leaving the stop to the road that bakes it.
    Yes,
    /// Nothing after the check derives it: it is refused like any other
    /// unanalysable release.
    No,
}

impl FixedPointFollows {
    /// [`FixedPointFollows::Yes`] when `follows`.
    #[must_use]
    pub fn when(follows: bool) -> Self {
        if follows {
            FixedPointFollows::Yes
        } else {
            FixedPointFollows::No
        }
    }

    /// Whether `t` stops the build here: unanalysable, and not a release the
    /// fixed point that follows derives.
    pub(crate) fn stops(self, t: &CallbackRecord) -> bool {
        t.release == ReleaseKind::Unanalysable
            && !(self == FixedPointFollows::Yes && t.release_derived_later())
    }
}

/// The internal reason of a release derived later. Only consumers that run
/// before the fixed point see it, and no report carries it.
// GitHub #6812 -- 142's ruling: an inherited release is a fixed-point fact.
pub const DERIVED_LATER: &str = "its arrivals are its publishers' releases after their \
                                 responses, which only the fixed point derives";

/// S1's output, M1: the callbacks, ordered by callback id, and the carries
/// relation `(callback, "<node>/<path>")`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct M1 {
    pub callbacks: Vec<CallbackRecord>,
    pub carries: BTreeSet<(String, String)>,
}

impl M1 {
    /// The record of `callback`.
    pub fn get(&self, callback: &str) -> Option<&CallbackRecord> {
        self.callbacks.iter().find(|r| r.callback == callback)
    }

    /// carried(κ): the paths `callback` carries.
    pub fn carried(&self, callback: &str) -> impl Iterator<Item = &str> {
        self.carries
            .iter()
            .filter(move |(k, _)| k == callback)
            .map(|(_, p)| p.as_str())
    }
}

// #6559 -- rounding to the nearest µs shrank upper bounds (1500.3 µs became
// 1500, under 0.5 µs became 0) and could grow lower bounds.

/// `ms` in µs, and whether it is a whole µs. A value within float noise of a
/// whole µs is that µs, so a whole-µs input never moves: the noise of
/// `ms * 1000.0` is a few ulp of the result, far below the tolerance, and the
/// tolerance is far below any fraction a duration states.
fn in_us(ms: f64) -> (f64, Option<f64>) {
    let x = ms * 1000.0;
    let whole = x.round();
    (
        x,
        ((x - whole).abs() <= x.abs() * 1e-12 + 1e-9).then_some(whole),
    )
}

/// An upper bound as a whole number, rounded up and never shrunk: NaN or a
/// negative value (which an `as` cast would make 0, an under-bound) is the
/// largest bound. GitHub #6763: every f64 upper bound on a timing path goes
/// through this.
pub(crate) fn ceil_up(x: f64) -> u64 {
    // NaN compares false, so the test is what a bound must be.
    if x >= 0.0 { x.ceil() as u64 } else { u64::MAX }
}

/// An upper bound in whole µs (an execution time, a release jitter): rounded
/// up, so the bound never shrinks. A positive bound under 1 µs is 1, never 0.
pub(crate) fn us_up(ms: f64) -> u64 {
    let (x, whole) = in_us(ms);
    // A stated duration below zero is clamped to none, as before; only a
    // value that is no number at all is the largest bound.
    if x < 0.0 {
        return 0;
    }
    match whole {
        Some(w) => w as u64,
        None => ceil_up(x),
    }
}

/// A lower bound in whole µs (a period, a minimum inter-arrival time, a
/// deadline): rounded down, so the bound never grows.
pub(crate) fn us_down(ms: f64) -> u64 {
    let (x, whole) = in_us(ms);
    whole.unwrap_or_else(|| x.floor()).max(0.0) as u64
}

/// A server's budget Q and its period P, to the nearest µs. No direction is
/// safe for both sides: a larger Q helps the served callback and hurts the
/// work it interferes with, and a smaller P the other way round. A known
/// approximation of at most half a µs.
pub(crate) fn us_nearest(ms: f64) -> u64 {
    (ms * 1000.0).round().max(0.0) as u64
}

fn node_of(ep: &str) -> &str {
    ep.rsplit_once('/').map(|(n, _)| n).unwrap_or(ep)
}

/// A release, before the deadline and the cost are attached.
#[derive(Clone)]
struct Release {
    kind: ReleaseKind,
    source: ReleaseSource,
    /// The rule that chose it (S1.R3 to R6 for an input).
    rule: Option<Rule>,
    reason: Option<String>,
    period_ms: Option<f64>,
    jitter_ms: Option<f64>,
    budget_ms: Option<f64>,
    budget_period_ms: Option<f64>,
    /// A release derived later: the least spacing it inherits, which a
    /// release that inherits from it reads in turn, and its implicit D.
    inherited_ms: Option<f64>,
}

impl Release {
    fn unanalysable(rule: Option<Rule>, reason: String) -> Release {
        Release {
            kind: ReleaseKind::Unanalysable,
            source: ReleaseSource::None,
            rule,
            reason: Some(reason),
            period_ms: None,
            jitter_ms: None,
            budget_ms: None,
            budget_period_ms: None,
            inherited_ms: None,
        }
    }

    /// A release only the fixed point derives, from bounded publishers whose
    /// least spacing is `t_ms` (S1.R7 for a sampled subscription).
    fn derived_later(t_ms: f64) -> Release {
        Release {
            source: ReleaseSource::Publishers,
            inherited_ms: Some(t_ms),
            ..Release::unanalysable(Some(Rule::S1R7), DERIVED_LATER.to_string())
        }
    }

    fn sporadic(rule: Option<Rule>, source: ReleaseSource, t_ms: f64) -> Release {
        Release {
            kind: ReleaseKind::Sporadic,
            source,
            reason: None,
            period_ms: Some(t_ms),
            ..Release::unanalysable(rule, String::new())
        }
    }

    /// The least time between two releases, for a client that inherits it:
    /// T, T_min, or a server's period (it releases at most once per P when
    /// its budget covers one callback; a looser reading would be unsafe the
    /// other way, so a served input passes its P on). A release derived later
    /// passes on the spacing it inherited.
    fn spacing_ms(&self) -> Option<f64> {
        match self.kind {
            ReleaseKind::Periodic | ReleaseKind::Sporadic => self.period_ms,
            ReleaseKind::Served => self.budget_period_ms,
            ReleaseKind::Unanalysable => self.inherited_ms,
            ReleaseKind::OneShot => None,
        }
    }
}

/// An input's release from its contract, tried in the RFC's order so exactly
/// one rule fires: a reservation, then `min_interarrival`, then a rate
/// bound, then nothing.
fn input_release(
    ep: &str,
    min_interarrival_ms: Option<f64>,
    budget: Option<(f64, f64)>,
    rate_hz: Option<(ReleaseSource, f64)>,
) -> Release {
    // RFC-0150 S1.R3 - a reservation (Q, P) makes the input served.
    // RFC-0150 finding: the RFC reads the reservation from the platform
    // file; the model carries none there yet, so this reads the contract's
    // (deprecated) `budget` + `budget_period` on the input, as before.
    if let Some((q, p)) = budget {
        return Release {
            kind: ReleaseKind::Served,
            source: ReleaseSource::Budget,
            rule: Some(Rule::S1R3),
            reason: None,
            period_ms: None,
            jitter_ms: None,
            budget_ms: Some(q),
            budget_period_ms: Some(p),
            inherited_ms: None,
        };
    }
    // RFC-0150 S1.R4 - `min_interarrival` gives Sporadic(Tmin).
    if let Some(t) = min_interarrival_ms.filter(|t| *t > 0.0) {
        return Release::sporadic(Some(Rule::S1R4), ReleaseSource::MinInterarrival, t);
    }
    // RFC-0150 S1.R5 - a rate bound (`max_rate`, else the topic's rate)
    // gives Sporadic(1/r).
    if let Some((source, hz)) = rate_hz.filter(|(_, hz)| hz.is_finite() && *hz > 0.0) {
        return Release::sporadic(Some(Rule::S1R5), source, 1000.0 / hz);
    }
    // RFC-0150 S1.R6 - none of the above: unanalysable.
    Release::unanalysable(Some(Rule::S1R6), format!("no release bound on {ep}"))
}

/// The image's own paths that publish `topic`: each path whose `output`
/// names a publisher endpoint of it, in path key order. Empty when the topic
/// is published only from outside the image.
pub fn producing_paths<'m>(model: &'m SystemModel, topic: &str) -> Vec<&'m str> {
    let Some(w) = model.structure.topics.get(topic) else {
        return Vec::new();
    };
    model
        .contracts
        .node_paths
        .iter()
        .filter(|(_, p)| p.output.iter().any(|o| w.publishers.contains(o)))
        .map(|(k, _)| k.as_str())
        .collect()
}

/// RFC-0150 S1.R7's inheritance: I, the callbacks built so far that carry
/// `paths`, and the least spacing among their releases. The spacing is `None`
/// when I is empty, when a path in `paths` is carried by no callback built so
/// far (its trigger names a client response, or an endpoint the model does
/// not wire, so it has no bounded release), or when a member of I has none.
fn inherit<P: AsRef<str>>(
    paths: &[P],
    carries: &BTreeSet<(String, String)>,
    built: &BTreeMap<String, Built>,
) -> (BTreeSet<String>, Option<f64>) {
    let wanted = |p: &str| paths.iter().any(|q| q.as_ref() == p);
    let members: BTreeSet<String> = carries
        .iter()
        .filter(|(_, p)| wanted(p))
        .map(|(k, _)| k.clone())
        .collect();
    let all_carried = paths
        .iter()
        .all(|p| carries.iter().any(|(_, q)| q == p.as_ref()));
    let spacing = if members.is_empty() || !all_carried {
        None
    } else {
        members
            .iter()
            .map(|k| built.get(k).and_then(|b| b.release.spacing_ms()))
            .collect::<Option<Vec<f64>>>()
            .and_then(|ts| ts.into_iter().reduce(f64::min))
    };
    (members, spacing)
}

/// One callback before D and C are attached.
struct Built {
    kind: CallbackKind,
    rule: Rule,
    release: Release,
    inherited_from: Vec<String>,
}

/// Step S1: from the SystemModel (and the execution-time profile, when
/// the image has one) to M1, the callbacks and the carries relation.
///
/// Every node path and every dispatchable endpoint reaches exactly one of
/// S1.R1, R2, R7, R8, R9 and R10; each record names it in
/// [`CallbackRecord::rule`].
pub fn s1(model: &SystemModel, wcet: Option<&WcetProfile>) -> M1 {
    let c = &model.contracts;
    let exec_ms = |boundary: &str| wcet.and_then(|w| w.exec_ms(boundary));
    let exec_evidence = |boundary: &str| wcet.and_then(|w| w.exec_evidence(boundary));
    let suspension = |boundary: &str| wcet.and_then(|w| w.suspension(boundary));

    let mut built: BTreeMap<String, Built> = BTreeMap::new();
    let mut carries: BTreeSet<(String, String)> = BTreeSet::new();
    // Input-triggered paths, keyed by the endpoint that releases them.
    let mut feeds: BTreeMap<&str, Vec<&str>> = BTreeMap::new();

    // Paths: R1, R9 and R10 build a callback per path; an `Input` path is
    // carried by the callbacks of its inputs (R2, and R7/R8 below).
    for (key, p) in &c.node_paths {
        match p.effective_trigger() {
            EffectiveTrigger::Timer { rate_hz } if rate_hz.is_finite() && rate_hz > 0.0 => {
                // RFC-0150 S1.R1 - a timer path is one periodic callback.
                let release = Release {
                    kind: ReleaseKind::Periodic,
                    source: ReleaseSource::TimerRate,
                    rule: None,
                    reason: None,
                    period_ms: Some(1000.0 / rate_hz),
                    // GitHub #6786: a timer's release is exact up to the
                    // kernel's release quantisation, which is charged apart,
                    // as the tick, on every tick-released record
                    // (`rta::release_jitter_us`), and an unstated tick is
                    // Absent, never 0. So this 0 default and the tick term
                    // stand or fall together: neither is dropped alone.
                    // RFC-0154 D5: "A timer's release term includes the kernel
                    // tick, a stated overhead."
                    jitter_ms: Some(p.timer_jitter_ms.unwrap_or(0.0)),
                    budget_ms: None,
                    budget_period_ms: None,
                    inherited_ms: None,
                };
                built.insert(
                    key.clone(),
                    Built {
                        kind: CallbackKind::Timer,
                        rule: Rule::S1R1,
                        release,
                        inherited_from: Vec::new(),
                    },
                );
                carries.insert((key.clone(), key.clone()));
            }
            EffectiveTrigger::Timer { .. } => {
                // RFC-0150 finding: S1.R1 assumes f > 0. A timer with no
                // positive rate has no period, so it is degraded here as
                // S1.R10 would degrade it (unanalysable, carried by itself);
                // before W4 it built no callback at all.
                built.insert(
                    key.clone(),
                    Built {
                        kind: CallbackKind::Timer,
                        rule: Rule::S1R10,
                        release: Release::unanalysable(
                            None,
                            "a timer trigger with no positive rate".to_string(),
                        ),
                        inherited_from: Vec::new(),
                    },
                );
                carries.insert((key.clone(), key.clone()));
            }
            EffectiveTrigger::Input(_) => {
                // RFC-0150 S1.R2 / R7 / R8 carry it, below. The endpoints are
                // the path's `input` refs (`"<node>/<endpoint>"`); the
                // trigger's own list names them by local name.
                // RFC-0150 finding: with `sync:` the RFC (section 2, open
                // question 5) would have one synchronizer callback carry the
                // path; S1.R2 as written, and this code, have each input
                // carry it.
                for ep in &p.input {
                    feeds.entry(ep.as_str()).or_default().push(key.as_str());
                }
            }
            EffectiveTrigger::Once => {
                // RFC-0150 S1.R9 - a `once` path: OneShot, carried by itself.
                built.insert(
                    key.clone(),
                    Built {
                        kind: CallbackKind::Once,
                        rule: Rule::S1R9,
                        release: Release {
                            kind: ReleaseKind::OneShot,
                            source: ReleaseSource::Once,
                            reason: None,
                            ..Release::unanalysable(None, String::new())
                        },
                        inherited_from: Vec::new(),
                    },
                );
                carries.insert((key.clone(), key.clone()));
            }
            t @ (EffectiveTrigger::Aperiodic | EffectiveTrigger::Unclassified) => {
                // RFC-0150 S1.R10 - degrade: unanalysable, carried by itself.
                let what = if matches!(t, EffectiveTrigger::Aperiodic) {
                    "aperiodic"
                } else {
                    "unclassified"
                };
                built.insert(
                    key.clone(),
                    Built {
                        kind: CallbackKind::External,
                        rule: Rule::S1R10,
                        release: Release::unanalysable(None, format!("an {what} trigger")),
                        inherited_from: Vec::new(),
                    },
                );
                carries.insert((key.clone(), key.clone()));
            }
            EffectiveTrigger::Event { .. } => {
                // A QoS-event path (rlm K54) is released at most once per
                // detection time, but S1 has no release rule for it yet, so
                // it degrades as S1.R10 does: unanalysable, carried by itself.
                built.insert(
                    key.clone(),
                    Built {
                        kind: CallbackKind::External,
                        rule: Rule::S1R10,
                        release: Release::unanalysable(None, "a QoS event trigger".to_string()),
                        inherited_from: Vec::new(),
                    },
                );
                carries.insert((key.clone(), key.clone()));
            }
            EffectiveTrigger::E2eVerdict(_) => {
                // An E2E-verdict path (ros-contract v0.3.70, #7776) is
                // released by a refused or reported frame, never by a take,
                // and S1 has no release rule for it yet, so it degrades as
                // the QoS-event path does: unanalysable, carried by itself.
                built.insert(
                    key.clone(),
                    Built {
                        kind: CallbackKind::External,
                        rule: Rule::S1R10,
                        release: Release::unanalysable(None, "an E2E verdict trigger".to_string()),
                        inherited_from: Vec::new(),
                    },
                );
                carries.insert((key.clone(), key.clone()));
            }
        }
    }

    // RFC-0150 S1.R2 - one callback per subscription and service server,
    // its release by S1.R3 to R6.
    // GitHub #6789: a sampled subscription whose topic the image itself
    // publishes takes no release from the topic's `rate`; with no key of its
    // own it inherits its publishers' release, below.
    let mut sampled: Vec<(String, &str)> = Vec::new();
    for (topic, w) in &model.structure.topics {
        let topic_rate = c.topics.get(topic).and_then(|t| t.rate_hz);
        let published_here = !producing_paths(model, topic).is_empty();
        for ep in &w.subscribers {
            let sc = c.sub_endpoints.get(ep);
            let inherits = published_here && sc.is_some_and(|s| s.state);
            let rate = sc
                .and_then(|s| s.max_rate_hz)
                .map(|hz| (ReleaseSource::MaxRate, hz))
                .or(topic_rate
                    .filter(|_| !inherits)
                    .map(|hz| (ReleaseSource::TopicRate, hz)));
            let release = input_release(
                ep,
                sc.and_then(|s| s.min_interarrival_ms),
                sc.and_then(|s| s.budget_ms.zip(s.budget_period_ms)),
                rate,
            );
            if inherits && release.rule == Some(Rule::S1R6) {
                sampled.push((ep.clone(), topic.as_str()));
            }
            built.insert(
                ep.clone(),
                Built {
                    kind: CallbackKind::Subscription,
                    rule: Rule::S1R2,
                    release,
                    inherited_from: Vec::new(),
                },
            );
        }
    }
    for w in model.structure.services.values() {
        for ep in &w.server {
            let sc = c.srv_endpoints.get(ep);
            let release = input_release(
                ep,
                sc.and_then(|s| s.min_interarrival_ms),
                sc.and_then(|s| s.budget_ms.zip(s.budget_period_ms)),
                None,
            );
            built.insert(
                ep.clone(),
                Built {
                    kind: CallbackKind::ServiceServer,
                    rule: Rule::S1R2,
                    release,
                    inherited_from: Vec::new(),
                },
            );
        }
    }
    // RFC-0150 S1.R8 - an action endpoint: no release key in the grammar.
    for w in model.structure.actions.values() {
        for (eps, kind) in [
            (&w.server, CallbackKind::ActionServer),
            (&w.client, CallbackKind::ActionClient),
        ] {
            for ep in eps {
                built.insert(
                    ep.clone(),
                    Built {
                        kind,
                        rule: Rule::S1R8,
                        release: Release::unanalysable(
                            None,
                            "no release key for actions".to_string(),
                        ),
                        inherited_from: Vec::new(),
                    },
                );
            }
        }
    }
    // The carries relation of every endpoint callback built so far: the
    // Input paths it releases.
    for (ep, b) in &built {
        if b.rule == Rule::S1R2 || b.rule == Rule::S1R8 {
            for p in feeds.get(ep.as_str()).into_iter().flatten() {
                carries.insert((ep.clone(), (*p).to_string()));
            }
        }
    }

    // GitHub #7573 -- S1.R11: a subscriber's QoS deadline the executor detects
    // (`ftti_budget::qos_deadline_handlers`, the same rows the runtime makes
    // its deadline slots from) is one callback carrying its reaction path, so
    // its C is that path's boundary and its D the path's. It fires at most
    // once per deadline, only while the topic is silent, and the kernel's
    // timer releases it: periodic at T = deadline bounds it, since a sporadic
    // release with that minimum spacing comes no more often.
    for h in crate::ftti_budget::qos_deadline_handlers(model) {
        let key = format!("{}#deadline", h.reaction_path);
        built.insert(
            key.clone(),
            Built {
                kind: CallbackKind::QosDeadline,
                rule: Rule::S1R11,
                release: Release {
                    kind: ReleaseKind::Periodic,
                    source: ReleaseSource::QosDeadline,
                    rule: None,
                    reason: None,
                    period_ms: Some(h.deadline_ms),
                    jitter_ms: Some(0.0),
                    budget_ms: None,
                    budget_period_ms: None,
                    inherited_ms: None,
                },
                inherited_from: Vec::new(),
            },
        );
        carries.insert((key, h.reaction_path));
    }

    // RFC-0150 S1.R7 - a service client's response inherits the release of
    // I, the callbacks that carry the paths issuing its requests: the least
    // spacing among them, unanalysable if I is empty or any member is.
    let mut issued_by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (key, p) in &c.node_paths {
        for ep in &p.output {
            issued_by.entry(ep.as_str()).or_default().push(key.as_str());
        }
    }
    let mut clients: Vec<(String, Built)> = Vec::new();
    // GitHub #6814 -- each client's servers, for the fixed point.
    let mut servers_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for w in model.structure.services.values() {
        for ep in &w.server {
            servers_of.insert(ep.clone(), w.client.clone());
        }
        for ep in &w.client {
            servers_of.insert(ep.clone(), w.server.clone());
            let issuers = issued_by.get(ep.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            let (members, spacing) = inherit(issuers, &carries, &built);
            // GitHub #6813 -- the least spacing among I, with no jitter, is
            // low: the responses are the union of every issuer's stream, each
            // late by the issuer's response, both transport hops and the
            // server's response. Only the fixed point could derive them, and
            // it does not yet (#6814), so a client whose issuers are bounded
            // is refused, never bounded from that record.
            let release = match spacing {
                Some(_) => Release {
                    source: ReleaseSource::Request,
                    ..Release::unanalysable(
                        None,
                        "its response arrivals are not derived yet: they are its issuers' \
                         releases after the request, the server's response and the reply"
                            .to_string(),
                    )
                },
                None if issuers.is_empty() => {
                    Release::unanalysable(None, "no path issues its requests".to_string())
                }
                None => Release::unanalysable(
                    None,
                    "a path issuing its requests has no bounded release".to_string(),
                ),
            };
            clients.push((
                ep.clone(),
                Built {
                    kind: CallbackKind::ServiceClient,
                    rule: Rule::S1R7,
                    release,
                    inherited_from: members.into_iter().collect(),
                },
            ));
        }
    }
    for (ep, b) in clients {
        // RFC-0150 finding: S1.R7 does not say what a client response
        // carries; a path triggered by the response (`Input` naming the
        // client) is carried by it, as the code did before W4, so that L1.1
        // coverage holds for such a path.
        for p in feeds.get(ep.as_str()).into_iter().flatten() {
            carries.insert((ep.clone(), (*p).to_string()));
        }
        built.insert(ep, b);
    }

    // GitHub #6789: a sampled subscription with no release key of its own
    // inherits, by S1.R7's rule, the release of the callbacks that carry the
    // image's own paths publishing its topic. A sampled subscription carries
    // no path unless a path names it as an input; a member of I that is one
    // still unresolved here counts as unbounded, never as bounded. The
    // realized-level fixed point then gives it one stream per publisher, each
    // moved by that publisher's J + R, and refuses a topic `rate` stated below
    // them.
    // GitHub #6812 -- S1 states no release for it: the union of several
    // streams may release twice at once, and S1 knows no R, so any S1 number
    // under-bounds what it charges. It keeps I, the source and the implicit
    // D for the fixed point, and the spacing for a release inheriting from it.
    for (ep, topic) in sampled {
        let paths = producing_paths(model, topic);
        let (members, spacing) = inherit(&paths, &carries, &built);
        let release = match spacing {
            Some(t) => Release::derived_later(t),
            None => Release::unanalysable(
                Some(Rule::S1R7),
                format!("a path publishing {topic} has no bounded release"),
            ),
        };
        if let Some(b) = built.get_mut(&ep) {
            b.release = release;
            b.inherited_from = members.into_iter().collect();
        }
    }

    // D and C are functions of carried(κ) (RFC-0150 S1, "the deadline and
    // the cost").
    let mut callbacks = Vec::with_capacity(built.len());
    for (callback, b) in built {
        let carried: Vec<&str> = carries
            .iter()
            .filter(|(k, _)| *k == callback)
            .map(|(_, p)| p.as_str())
            .collect();
        let mut stated_d = carried
            .iter()
            .filter_map(|k| c.node_paths.get(*k).and_then(|p| p.max_latency_ms))
            .reduce(f64::min);
        if b.kind == CallbackKind::ServiceServer
            && let Some(resp) = c
                .srv_endpoints
                .get(&callback)
                .and_then(|s| s.max_response_ms)
        {
            stated_d = Some(stated_d.map_or(resp, |d| d.min(resp)));
        }
        // A tolerance belongs to one path's D: it is taken only when D comes
        // from exactly one carried path, so no other stated deadline is
        // judged by a pattern it did not state.
        let mut stating = carried
            .iter()
            .filter_map(|k| c.node_paths.get(*k))
            .filter(|p| p.max_latency_ms.is_some());
        let miss = match (stating.next(), stating.next()) {
            (Some(p), None) if stated_d == p.max_latency_ms => {
                p.miss.as_ref().and_then(miss_tolerance)
            }
            _ => None,
        };
        let implicit = match b.release.kind {
            ReleaseKind::Periodic | ReleaseKind::Sporadic => b.release.period_ms,
            ReleaseKind::Served => b.release.budget_period_ms,
            // A release derived later keeps the implicit D of what it
            // inherits, which its arrival streams take in the fixed point.
            ReleaseKind::Unanalysable => b.release.inherited_ms,
            ReleaseKind::OneShot => None,
        };
        // GitHub #6788 -- a callback that carries no path (a sampled
        // subscription) has no path boundary to sum, so it states its C,
        // evidence and suspension under its own `<node_fqn>/<name>`, the key
        // shape a path uses. A path of the same name on the node would make
        // that boundary mean two things: refused, never guessed.
        let own_key: Option<String> = carried.is_empty().then(|| callback.clone());
        let own = own_key.as_deref();
        let exec_refused = own.filter(|k| c.node_paths.contains_key(*k)).map(|k| {
            format!(
                "the cost boundary `{k}` names both the callback `{k}` and a path `{k}` of \
                 its node"
            )
        });
        let own = own.filter(|_| exec_refused.is_none());
        let exec = match own {
            Some(k) => exec_ms(k),
            None if carried.is_empty() => None,
            None => carried.iter().map(|k| exec_ms(k)).sum::<Option<f64>>(),
        };
        // #6457: C is only as strong as its weakest path.
        let exec_level = exec.and_then(|_| match own {
            Some(k) => exec_evidence(k),
            None => carried
                .iter()
                .map(|k| exec_evidence(k))
                .collect::<Option<Vec<_>>>()
                .and_then(Evidence::weakest),
        });
        let own_suspension = own.and_then(suspension);
        let r = b.release;
        callbacks.push(CallbackRecord {
            node: node_of(&callback).to_string(),
            kind: b.kind,
            rule: b.rule,
            release_rule: r.rule,
            release: r.kind,
            source: r.source,
            reason: r.reason,
            period_us: r.period_ms.map(us_down),
            jitter_us: r.jitter_ms.map(us_up),
            deadline_us: stated_d.or(implicit).map(us_down),
            deadline_stated: stated_d.is_some(),
            miss,
            exec_us: exec.map(us_up),
            exec_evidence: exec_level,
            suspension: if own.is_some() {
                own_suspension
            } else {
                crate::rta::Suspension::sum(carried.iter().map(|k| suspension(k)))
            },
            exec_refused,
            budget_us: r.budget_ms.map(us_nearest),
            budget_period_us: r.budget_period_ms.map(us_nearest),
            inherited_from: b.inherited_from,
            service_peers: if matches!(
                b.kind,
                CallbackKind::ServiceClient | CallbackKind::ServiceServer
            ) {
                // Sorted: the declaration order is not a fact of the model.
                let mut peers = servers_of.get(&callback).cloned().unwrap_or_default();
                peers.sort();
                peers.dedup();
                peers
            } else {
                Vec::new()
            },
            // GitHub #6764 -- the contract's depth is the task's queue bound.
            queue_depth: match b.kind {
                CallbackKind::Subscription => {
                    keep_last_depth(c.sub_endpoints.get(&callback).and_then(|s| s.qos.as_ref()))
                }
                _ => None,
            },
            queue_shared_by: None,
            callback,
        });
    }
    // `built` is a BTreeMap, so this is already in callback order.
    M1 { callbacks, carries }
}

/// A path's `miss:` as the analysis reads it: `tolerate: "m / K"` is
/// `(tolerate_n, tolerate_w)` = (m, K). Only a missed job that runs to
/// completion is counted (S7.R8-wh), so the skip-next and abort policies, which drop
/// work the count does not see, leave D hard; so does a tolerance that states
/// neither a window nor a run.
fn miss_tolerance(m: &ros_launch_manifest_sched::MapperMiss) -> Option<crate::rta::MissTolerance> {
    use ros_launch_manifest_sched::MapperMissAction;
    if !matches!(m.action, None | Some(MapperMissAction::Continue)) {
        return None;
    }
    let tol = crate::rta::MissTolerance {
        in_window: m.tolerate_n.zip(m.tolerate_w),
        consecutive: m.consecutive,
    };
    (tol.in_window.is_some() || tol.consecutive.is_some()).then_some(tol)
}

/// The KEEP_LAST depth a subscription's QoS states: its `depth` when its
/// history is `keep_last` or unstated (ROS 2's default). `None` when no depth
/// is stated, under `keep_all` (no depth bounds that queue), and under a
/// history spelling this build does not model.
///
/// The one reader of a subscription's queue bound: the response-time
/// analysis and the chain composition both take it from here.
pub fn keep_last_depth(qos: Option<&ros_launch_manifest_model::Qos>) -> Option<u32> {
    use crate::qos_override::{QoSHistoryPolicy, parse_history};
    let q = qos?;
    match q.history.as_deref().map(parse_history) {
        None | Some(Some(QoSHistoryPolicy::KeepLast)) => q.depth,
        Some(_) => None,
    }
}

/// The callback record of every callback the model names, sorted by callback.
/// `wcet` supplies C where it declares a bound; `None` leaves C absent.
///
/// A thin wrapper over [`s1`]: the callbacks of S1.R1, R2, R7 and R8, the
/// set the derived schedule has always read. The S1.R9 and R10 callbacks
/// (`once`, `aperiodic` and `unclassified` paths) are left out here so the
/// derived schedule's degradations and refusals do not change under it;
/// [`crate::dispatch::outcome`] reads the whole of M1.
pub fn callback_records(model: &SystemModel, wcet: Option<&WcetProfile>) -> Vec<CallbackRecord> {
    s1(model, wcet)
        .callbacks
        .into_iter()
        .filter(|r| {
            matches!(
                r.rule,
                Rule::S1R1 | Rule::S1R2 | Rule::S1R7 | Rule::S1R8 | Rule::S1R11
            )
        })
        .collect()
}

// GitHub #7073 -- the trace's timer join keys on the EXACT declared period, so
// it must know whether `period_us` is that period or `us_down` of it.

/// The period of the timer callback `callback` (a node path with a timer
/// trigger), in µs: `Ok` when the declared rate gives a whole number of µs,
/// which is then exactly the record's `period_us`; `Err` with the period as
/// stated when it does not, so the record's `period_us` is it rounded down.
/// `None` when `callback` is no timer path with a positive rate.
pub fn timer_period_exact_us(model: &SystemModel, callback: &str) -> Option<Result<u64, f64>> {
    let p = model.contracts.node_paths.get(callback)?;
    match p.effective_trigger() {
        EffectiveTrigger::Timer { rate_hz } if rate_hz.is_finite() && rate_hz > 0.0 => {
            // The record's own conversion (`period_ms`, then `us_down`), so
            // `Ok` is that value and nothing else.
            let (x, whole) = in_us(1000.0 / rate_hz);
            Some(whole.map(|w| w as u64).ok_or(x))
        }
        _ => None,
    }
}

/// The contract keys that would bound an unanalysable callback, as
/// `nodes.<node>.<section>.<entity>.<key>` paths, for its refusal. A client
/// names the keys of the unanalysable members of its I; an action names none,
/// because the grammar has no such key yet.
pub fn missing_keys(m1: &M1, t: &CallbackRecord) -> Vec<String> {
    let local = t
        .callback
        .rsplit_once('/')
        .map(|(_, e)| e)
        .unwrap_or(&t.callback);
    let node = t.node.rsplit('/').next().unwrap_or(&t.node);
    match t.kind {
        CallbackKind::Subscription => {
            // A sampled subscription that inherits its publishers' release is
            // bounded by their keys too.
            let mut keys: Vec<String> = t
                .inherited_from
                .iter()
                .filter_map(|k| m1.get(k))
                .filter(|r| r.release == ReleaseKind::Unanalysable)
                .flat_map(|r| missing_keys(m1, r))
                .collect();
            keys.push(format!(
                "nodes.{node}.sub.{local}.arrival_curve.min_interarrival"
            ));
            keys.push(format!("nodes.{node}.sub.{local}.max_rate"));
            keys.sort();
            keys.dedup();
            keys
        }
        CallbackKind::ServiceServer => {
            vec![format!(
                "nodes.{node}.srv.{local}.arrival_curve.min_interarrival"
            )]
        }
        CallbackKind::ServiceClient => {
            let mut keys: Vec<String> = t
                .inherited_from
                .iter()
                .filter_map(|k| m1.get(k))
                .filter(|r| r.release == ReleaseKind::Unanalysable)
                .flat_map(|r| missing_keys(m1, r))
                .collect();
            if keys.is_empty() {
                keys.push(format!("nodes.{node}.paths.<path>.output: [{local}]"));
            }
            keys.sort();
            keys.dedup();
            keys
        }
        CallbackKind::Timer => vec![format!("nodes.{node}.paths.{local}.trigger.timer.rate")],
        CallbackKind::External => vec![format!("nodes.{node}.paths.{local}.trigger")],
        CallbackKind::ActionServer
        | CallbackKind::ActionClient
        | CallbackKind::Once
        | CallbackKind::QosDeadline => Vec::new(),
    }
}

/// S1's reports as rule-tagged degradations: one per unanalysable callback
/// (S1.R6, R7, R8, R10), and one per one-shot callback (S1.R9: out of the
/// steady-state analysis). A release derived later is no degradation of S1:
/// the fixed point bounds it or reports it.
pub fn s1_degradations(m1: &M1) -> Vec<RuleDegradation> {
    let mut out: Vec<RuleDegradation> = Vec::new();
    for t in &m1.callbacks {
        match t.release {
            ReleaseKind::Unanalysable if t.release_derived_later() => {}
            ReleaseKind::Unanalysable => out.push(RuleDegradation {
                subject: t.callback.clone(),
                rule: t.release_rule.unwrap_or(t.rule),
                dim: "unanalysable".to_string(),
                reason: format!(
                    "{}: this {} has nothing that bounds its arrivals, so it is placed \
                     best-effort. To make it analysable, {}",
                    t.reason.as_deref().unwrap_or("unanalysable"),
                    t.kind.as_str(),
                    fix_for(t)
                ),
            }),
            ReleaseKind::OneShot => out.push(RuleDegradation {
                subject: t.callback.clone(),
                rule: t.rule,
                dim: "out_of_analysis".to_string(),
                reason: "it runs once, so it is out of the steady-state analysis".to_string(),
            }),
            _ => {}
        }
    }
    out
}

/// What would fix one unanalysable callback, for its report and refusal: in
/// one line, naming the contract key to state.
#[must_use]
pub fn fix_for(t: &CallbackRecord) -> String {
    let ep = t
        .callback
        .rsplit_once('/')
        .map(|(_, e)| e)
        .unwrap_or(&t.callback);
    // The contract keys a node by its name, not its FQN.
    let node = t.node.rsplit('/').next().unwrap_or(&t.node);
    match t.kind {
        // GitHub #6812 -- only a road that runs no fixed point refuses it.
        CallbackKind::Subscription if t.release_derived_later() => format!(
            "its arrivals are the releases of the image's own paths that publish its \
             topic, after their response times, which only the realized-level analysis \
             derives, and this build does not run it for this image (no callback group \
             reaches the derived schedule, or every placement is authored): let the \
             schedule be derived, or declare `arrival_curve: {{ min_interarrival: <duration> }}` \
             (or `max_rate`) on `nodes.{node}.sub.{ep}`"
        ),
        CallbackKind::Subscription => format!(
            "declare `arrival_curve: {{ min_interarrival: <duration> }}` on \
             `nodes.{node}.sub.{ep}` (or a rate bound, `max_rate` or the topic's `rate`)"
        ),
        CallbackKind::ServiceServer => format!(
            "declare `arrival_curve: {{ min_interarrival: <duration> }}` on \
             `nodes.{node}.srv.{ep}`"
        ),
        // GitHub #6814 -- its issuers are bounded; only the realized-level
        // fixed point derives its arrivals.
        CallbackKind::ServiceClient if t.source == ReleaseSource::Request => {
            "its arrivals are its issuers' releases after the request, the server's response \
             and the reply, which only the realized-level analysis derives, and this build does \
             not run it for this image (no callback group reaches the derived schedule, or every \
             placement is authored): let the schedule be derived"
                .to_string()
        }
        CallbackKind::ServiceClient => format!(
            "its responses follow its requests: bound the paths that issue them \
             (`output: [{ep}]`), each released by a timer or by inputs that declare \
             `arrival_curve: {{ min_interarrival }}`"
        ),
        CallbackKind::ActionServer | CallbackKind::ActionClient => {
            "the contract grammar has no release bound for an action endpoint yet".to_string()
        }
        CallbackKind::Timer => "state a positive `rate` on the timer trigger".to_string(),
        CallbackKind::External => format!(
            "state the path's trigger (`trigger: {{ timer: {{ rate }} }}` or \
             `trigger: {{ input: [...] }}`) on `nodes.{node}.paths.{ep}`"
        ),
        CallbackKind::Once => unreachable!("a one-shot path is never unanalysable"),
        // GitHub #7573 -- its release is the stated deadline, always bounded.
        CallbackKind::QosDeadline => unreachable!("a QoS deadline handler is never unanalysable"),
    }
}

/// One `unanalysable` degradation per unanalysable callback:
/// what an image WITHOUT `supervise:` reports. The derived schedule reads
/// it, and the realized-level fixed point follows it, so a release derived
/// later is left to that: it reports one it cannot bound.
pub fn unanalysable_degradations(records: &[CallbackRecord]) -> Vec<Degradation> {
    records
        .iter()
        .filter(|t| FixedPointFollows::Yes.stops(t))
        .map(|t| Degradation {
            node: t.callback.clone(),
            dim: "unanalysable",
            reason: format!(
                "this {} has nothing that bounds its arrivals, so no response-time \
                 analysis can bound the interference it adds; it is placed best-effort. \
                 To make it analysable, {}",
                t.kind.as_str(),
                fix_for(t)
            ),
        })
        .collect()
}

/// The refusal [`check_model`] returns on a safety image.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{}", render_refusal(supervised, unanalysable))]
pub struct UnanalysableOnSafetyImage {
    /// The node FQNs whose contract supervises a deadline.
    pub supervised: BTreeSet<String>,
    /// Every unanalysable callback, by record.
    pub unanalysable: Vec<CallbackRecord>,
}

fn render_refusal(supervised: &BTreeSet<String>, unanalysable: &[CallbackRecord]) -> String {
    // RFC-0108 D1.
    let mut s = format!(
        "this image supervises a deadline (`supervise:` on {}), and {} \
         callback(s) have nothing that bounds their arrivals. An input with unbounded \
         arrivals adds interference no analysis can bound, which can break the \
         supervised reaction. Each one:",
        supervised
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", "),
        unanalysable.len()
    );
    for t in unanalysable {
        s.push_str(&format!(
            "\n  - `{}` ({}): {}",
            t.callback,
            t.kind.as_str(),
            fix_for(t)
        ));
    }
    s
}

/// Refuse an unanalysable callback on a safety image.
///
/// `Ok` with the records on every image that supervises nothing, or whose
/// callbacks are all analysable. The report for the first case is
/// [`unanalysable_degradations`]; the derived schedule carries it.
///
/// `follows` is the caller's road: with [`FixedPointFollows::Yes`] a release
/// derived later is not refused here, because the fixed point and the safety
/// lints that run on the image afterwards bound it or stop the build.
pub fn check_model(
    model: &SystemModel,
    follows: FixedPointFollows,
) -> Result<Vec<CallbackRecord>, UnanalysableOnSafetyImage> {
    let records = callback_records(model, None);
    let supervised = crate::derive::supervised_nodes(model);
    let unanalysable: Vec<CallbackRecord> = records
        .iter()
        .filter(|t| follows.stops(t))
        .cloned()
        .collect();
    if supervised.is_empty() || unanalysable.is_empty() {
        return Ok(records);
    }
    Err(UnanalysableOnSafetyImage {
        supervised,
        unanalysable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ros_launch_manifest_model::{
        Contracts, PathContract, ServiceWiring, SrvContract, Structure, SubContract,
        SuperviseContract, SuperviseMechanism, TopicContract, TopicWiring,
    };

    /// GitHub #7573 -- a QoS deadline handler is one S1.R11 callback per
    /// `qos_deadline_handlers` row: periodic at T = deadline (tick-released),
    /// carrying its reaction path, on the subscriber's node. No row, no
    /// record: the runtime makes no slot either.
    #[test]
    fn a_qos_deadline_handler_is_one_periodic_callback_carrying_its_reaction() {
        use crate::ftti_budget::tests::{HAZARD, model_yaml, parse};
        const QOS_40: &str = "      qos:\n        deadline_ms: 40.0\n      on_violation:\n        \
                              on: [omission]\n        reaction: /handler/stop_path\n";
        let m1 = s1(&parse(&model_yaml(QOS_40, "", HAZARD, "")), None);
        let h: Vec<&CallbackRecord> = m1
            .callbacks
            .iter()
            .filter(|r| r.rule == Rule::S1R11)
            .collect();
        assert_eq!(h.len(), 1, "{:?}", m1.callbacks);
        let h = h[0];
        assert_eq!(h.callback, "/handler/stop_path#deadline");
        assert_eq!(h.node, "/handler");
        assert_eq!(h.kind, CallbackKind::QosDeadline);
        assert_eq!(
            (h.release, h.period_us),
            (ReleaseKind::Periodic, Some(40_000))
        );
        assert!(h.tick_released(), "the kernel's timer releases it");
        assert!(
            m1.carries
                .contains(&(h.callback.clone(), "/handler/stop_path".to_string()))
        );

        let late = QOS_40.replace("on: [omission]", "on: [late]");
        let m1 = s1(&parse(&model_yaml(&late, "", HAZARD, "")), None);
        assert!(m1.callbacks.iter().all(|r| r.rule != Rule::S1R11));
    }

    fn s(v: &str) -> String {
        v.to_string()
    }

    /// One node `/n` with a 10 Hz timer path, a subscription per release
    /// kind, a server, and a client its timer path issues requests on.
    fn fixture() -> SystemModel {
        let mut m = SystemModel::default();
        let st: &mut Structure = &mut m.structure;
        for (topic, sub) in [
            ("/t_rate", "/n/by_topic_rate"),
            ("/t_gap", "/n/by_gap"),
            ("/t_budget", "/n/by_budget"),
            ("/t_none", "/n/unbounded"),
            ("/t_cap", "/n/by_max_rate"),
        ] {
            st.topics.insert(
                s(topic),
                TopicWiring {
                    msg_type: s("std_msgs/msg/Empty"),
                    subscribers: vec![s(sub)],
                    ..Default::default()
                },
            );
        }
        st.services.insert(
            s("/svc"),
            ServiceWiring {
                srv_type: s("std_srvs/srv/Trigger"),
                server: vec![s("/n/serve")],
                client: vec![s("/n/ask")],
                ..Default::default()
            },
        );
        let c: &mut Contracts = &mut m.contracts;
        c.topics.insert(
            s("/t_rate"),
            TopicContract {
                rate_hz: Some(20.0),
                ..Default::default()
            },
        );
        c.sub_endpoints.insert(
            s("/n/by_gap"),
            SubContract {
                min_rate_hz: Some(10.0),
                min_interarrival_ms: Some(50.0),
                ..Default::default()
            },
        );
        c.sub_endpoints.insert(
            s("/n/by_budget"),
            SubContract {
                budget_ms: Some(2.0),
                budget_period_ms: Some(100.0),
                ..Default::default()
            },
        );
        c.sub_endpoints.insert(
            s("/n/unbounded"),
            SubContract {
                // A floor is what the subscriber needs; it bounds nothing.
                min_rate_hz: Some(10.0),
                ..Default::default()
            },
        );
        c.sub_endpoints.insert(
            s("/n/by_max_rate"),
            SubContract {
                max_rate_hz: Some(4.0),
                ..Default::default()
            },
        );
        c.srv_endpoints.insert(
            s("/n/serve"),
            SrvContract {
                max_response_ms: Some(5.0),
                min_interarrival_ms: Some(200.0),
                ..Default::default()
            },
        );
        c.node_paths.insert(
            s("/n/tick"),
            PathContract {
                trigger: Some(EffectiveTrigger::Timer { rate_hz: 10.0 }),
                output: vec![s("/n/ask")],
                ..Default::default()
            },
        );
        c.node_paths.insert(
            s("/n/react"),
            PathContract {
                trigger: Some(EffectiveTrigger::Input(vec![s("gap")])),
                input: vec![s("/n/by_gap")],
                output: vec![s("/n/out")],
                max_latency_ms: Some(30.0),
                ..Default::default()
            },
        );
        m
    }

    fn get<'a>(r: &'a [CallbackRecord], cb: &str) -> &'a CallbackRecord {
        r.iter()
            .find(|t| t.callback == cb)
            .unwrap_or_else(|| panic!("no record for {cb}: {r:#?}"))
    }

    // GitHub #6764: a subscription's stated KEEP_LAST depth is its record's
    // queue bound; KEEP_ALL, an unknown history and no depth state none.
    #[test]
    fn a_subscriptions_keep_last_depth_reaches_its_record() {
        use ros_launch_manifest_model::Qos;
        let with = |history: Option<&str>, depth: Option<u32>| {
            let mut m = fixture();
            m.contracts.sub_endpoints.get_mut("/n/by_gap").unwrap().qos = Some(Qos {
                history: history.map(s),
                depth,
                ..Default::default()
            });
            get(&callback_records(&m, None), "/n/by_gap").queue_depth
        };
        assert_eq!(with(Some("keep_last"), Some(3)), Some(3));
        // ROS 2's default history is KEEP_LAST.
        assert_eq!(with(None, Some(3)), Some(3));
        assert_eq!(with(Some("keep_all"), Some(3)), None);
        assert_eq!(with(Some("keep_most"), Some(3)), None);
        assert_eq!(with(Some("keep_last"), None), None);
        let records = callback_records(&fixture(), None);
        assert_eq!(
            get(&records, "/n/by_gap").queue_depth,
            None,
            "no QoS stated"
        );
        // A depth is a subscription's: no other callback carries one.
        assert!(
            records
                .iter()
                .filter(|r| r.kind != CallbackKind::Subscription)
                .all(|r| r.queue_depth.is_none())
        );
    }

    /// #6458: a path's `tolerate: "m / K"` reaches the callback that runs it
    /// as (m, K), in that order, with its run; only while the missed job
    /// runs to completion, and only when that path alone states D.
    #[test]
    fn a_paths_miss_tolerance_reaches_its_callback() {
        use ros_launch_manifest_sched::{MapperMiss, MapperMissAction};
        let with = |miss: MapperMiss| {
            let mut m = fixture();
            m.contracts.node_paths.get_mut("/n/react").unwrap().miss = Some(miss);
            get(&callback_records(&m, None), "/n/by_gap").miss
        };
        let two_in_ten = MapperMiss {
            tolerate_n: Some(2),
            tolerate_w: Some(10),
            consecutive: Some(1),
            action: None,
        };
        assert_eq!(
            with(two_in_ten.clone()),
            Some(crate::rta::MissTolerance {
                in_window: Some((2, 10)),
                consecutive: Some(1),
            })
        );
        assert_eq!(
            with(MapperMiss {
                action: Some(MapperMissAction::Continue),
                ..two_in_ten.clone()
            })
            .and_then(|t| t.in_window),
            Some((2, 10))
        );
        // A skipped or aborted job is work the count does not see: D stays
        // hard.
        for action in [MapperMissAction::SkipNext, MapperMissAction::Abort] {
            assert_eq!(
                with(MapperMiss {
                    action: Some(action),
                    ..two_in_ten.clone()
                }),
                None
            );
        }
        // No window and no run: nothing tolerated.
        assert_eq!(with(MapperMiss::default()), None);
        // Untouched elsewhere.
        assert_eq!(
            get(&callback_records(&fixture(), None), "/n/by_gap").miss,
            None
        );
    }

    // GitHub #7073 -- a timer's exact period, or the stated one it rounds.
    #[test]
    fn a_timer_period_is_exact_only_when_it_is_whole_microseconds() {
        let mut m = fixture();
        assert_eq!(timer_period_exact_us(&m, "/n/tick"), Some(Ok(100_000)));
        assert_eq!(
            get(&callback_records(&m, None), "/n/tick").period_us,
            Some(100_000)
        );
        m.contracts.node_paths.get_mut("/n/tick").unwrap().trigger =
            Some(EffectiveTrigger::Timer { rate_hz: 30.0 });
        let Some(Err(stated)) = timer_period_exact_us(&m, "/n/tick") else {
            panic!("a 30 Hz timer's period is not whole microseconds");
        };
        assert!((stated - 33_333.333).abs() < 0.001, "{stated}");
        assert_eq!(
            get(&callback_records(&m, None), "/n/tick").period_us,
            Some(33_333)
        );
        assert_eq!(timer_period_exact_us(&m, "/n/react"), None);
        assert_eq!(timer_period_exact_us(&m, "/n/by_gap"), None);
    }

    /// Acceptance: each release kind is derived from a fixture contract.
    #[test]
    fn each_release_kind_is_derived_from_the_contract() {
        let r = callback_records(&fixture(), None);
        assert_eq!(r.len(), 8, "{r:#?}");

        let tick = get(&r, "/n/tick");
        assert_eq!(
            (tick.kind, tick.release, tick.source),
            (
                CallbackKind::Timer,
                ReleaseKind::Periodic,
                ReleaseSource::TimerRate
            )
        );
        assert_eq!(tick.period_us, Some(100_000));
        assert_eq!(
            (tick.deadline_us, tick.deadline_stated),
            (Some(100_000), false)
        );

        let gap = get(&r, "/n/by_gap");
        assert_eq!(
            (gap.release, gap.source),
            (ReleaseKind::Sporadic, ReleaseSource::MinInterarrival)
        );
        assert_eq!(gap.period_us, Some(50_000));
        // D is the path it runs, stated.
        assert_eq!((gap.deadline_us, gap.deadline_stated), (Some(30_000), true));

        let rate = get(&r, "/n/by_topic_rate");
        assert_eq!(
            (rate.release, rate.source, rate.period_us),
            (
                ReleaseKind::Sporadic,
                ReleaseSource::TopicRate,
                Some(50_000)
            )
        );
        let cap = get(&r, "/n/by_max_rate");
        assert_eq!(
            (cap.release, cap.source, cap.period_us),
            (ReleaseKind::Sporadic, ReleaseSource::MaxRate, Some(250_000))
        );

        let served = get(&r, "/n/by_budget");
        assert_eq!(
            (served.release, served.source),
            (ReleaseKind::Served, ReleaseSource::Budget)
        );
        assert_eq!(
            (served.budget_us, served.budget_period_us, served.period_us),
            (Some(2_000), Some(100_000), None)
        );
        assert_eq!(served.deadline_us, Some(100_000));

        let none = get(&r, "/n/unbounded");
        assert_eq!(
            (none.release, none.source, none.period_us, none.deadline_us),
            (ReleaseKind::Unanalysable, ReleaseSource::None, None, None)
        );

        let serve = get(&r, "/n/serve");
        assert_eq!(
            (serve.kind, serve.release, serve.period_us),
            (
                CallbackKind::ServiceServer,
                ReleaseKind::Sporadic,
                Some(200_000)
            )
        );
        // A server's `max_response` is its stated deadline.
        assert_eq!(
            (serve.deadline_us, serve.deadline_stated),
            (Some(5_000), true)
        );

        // The client's responses follow the 10 Hz timer's requests, but
        // their arrivals are not derived (GitHub #6813): no release, and the
        // source says the issuers are bounded.
        let ask = get(&r, "/n/ask");
        assert_eq!(
            (ask.kind, ask.release, ask.source, ask.period_us),
            (
                CallbackKind::ServiceClient,
                ReleaseKind::Unanalysable,
                ReleaseSource::Request,
                None
            )
        );
    }

    /// C is the RFC-0078 bound at the path boundary, absent without one.
    #[test]
    fn exec_time_comes_from_the_wcet_profile_and_is_never_invented() {
        use crate::wcet::{BoundaryWcet, WcetProfile};
        let profile = WcetProfile {
            cpu: s("cortex-m7"),
            clock_hz: Some(1_000_000),
            profile: s("release"),
            measured_at_commit: s("a1b2c3d4e5f6"),
            counter_valid: true,
            source: s("nros.wcet.measurements/1"),
            margin_percent: Some(0.0),
            coverage: None,
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: [(
                s("/n/react"),
                BoundaryWcet {
                    suspension: None,
                    min_observed_cycles: 100,
                    max_observed_cycles: 1_500,
                    iterations: 10,
                    bound_cycles: None,
                    bound_method: None,
                },
            )]
            .into_iter()
            .collect(),
        };
        let r = callback_records(&fixture(), Some(&profile));
        assert_eq!(get(&r, "/n/by_gap").exec_us, Some(1_500));
        assert_eq!(get(&r, "/n/tick").exec_us, None);

        // #6559: C is an upper bound, so a fraction of a µs rounds UP. A
        // 0.02 % margin makes 1500 µs 1500.3 µs: 1501, not the nearest 1500.
        let with_margin = WcetProfile {
            margin_percent: Some(0.02),
            ..profile.clone()
        };
        let r = callback_records(&fixture(), Some(&with_margin));
        assert_eq!(get(&r, "/n/by_gap").exec_us, Some(1_501));
        // 300 cycles at 1 GHz is 0.3 µs: 1, never the C = 0 the timing level
        // refuses.
        let mut fast = profile.clone();
        fast.clock_hz = Some(1_000_000_000);
        fast.boundaries
            .get_mut("/n/react")
            .unwrap()
            .max_observed_cycles = 300;
        let r = callback_records(&fixture(), Some(&fast));
        assert_eq!(get(&r, "/n/by_gap").exec_us, Some(1));
        // A path's wait comes from the same declaration; a callback whose
        // path does not say has none stated.
        assert_eq!(get(&r, "/n/by_gap").suspension, None);
        let mut waits = profile.clone();
        waits.boundaries.get_mut("/n/react").unwrap().suspension =
            Some(crate::rta::Suspension::Bounded { s_us: 40 });
        let r = callback_records(&fixture(), Some(&waits));
        assert_eq!(
            get(&r, "/n/by_gap").suspension,
            Some(crate::rta::Suspension::Bounded { s_us: 40 })
        );
        assert_eq!(get(&r, "/n/tick").suspension, None);
        assert!(
            callback_records(&fixture(), None)
                .iter()
                .all(|t| t.exec_us.is_none())
        );
    }

    /// A callback that carries no path (a sampled subscription) states its
    /// cost under its own name; a boundary that would also name a path of
    /// its node is refused, and no boundary leaves it unstated.
    #[test]
    fn a_callback_carrying_no_path_takes_its_cost_from_its_own_boundary() {
        use crate::wcet::{BoundaryWcet, WcetProfile};
        let bound = |suspension| BoundaryWcet {
            suspension,
            min_observed_cycles: 100,
            max_observed_cycles: 700,
            iterations: 10,
            bound_cycles: Some(800),
            bound_method: None,
        };
        let profile = WcetProfile {
            cpu: s("cortex-m7"),
            clock_hz: Some(1_000_000),
            profile: s("release"),
            measured_at_commit: s("a1b2c3d4e5f6"),
            counter_valid: true,
            source: s("nros.wcet.measurements/1"),
            margin_percent: None,
            coverage: None,
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: [(
                s("/n/by_topic_rate"),
                bound(Some(crate::rta::Suspension::None)),
            )]
            .into_iter()
            .collect(),
        };
        let m1 = s1(&fixture(), Some(&profile));
        assert_eq!(
            m1.carried("/n/by_topic_rate").count(),
            0,
            "it carries no path"
        );
        let r = m1.get("/n/by_topic_rate").unwrap();
        assert_eq!(r.exec_us, Some(800));
        assert!(r.exec_evidence.is_some());
        assert_eq!(r.suspension, Some(crate::rta::Suspension::None));
        assert_eq!(r.exec_refused, None);

        // No boundary of its own: nothing is stated, and nothing refused.
        let r = s1(&fixture(), None);
        let r = r.get("/n/by_topic_rate").unwrap();
        assert_eq!(
            (r.exec_us, r.suspension, r.exec_refused.is_some()),
            (None, None, false)
        );

        // A path of the same name on its node: the boundary is ambiguous.
        let mut m = fixture();
        // (a path another callback carries, so this one still carries none)
        m.contracts.node_paths.insert(
            s("/n/by_topic_rate"),
            PathContract {
                trigger: Some(EffectiveTrigger::Input(vec![s("gap")])),
                input: vec![s("/n/by_gap")],
                ..Default::default()
            },
        );
        let m1 = s1(&m, Some(&profile));
        assert_eq!(m1.carried("/n/by_topic_rate").count(), 0);
        {
            let r = m1.get("/n/by_topic_rate").unwrap();
            assert_eq!((r.exec_us, r.suspension), (None, None));
            let why = r.exec_refused.as_deref().expect("refused");
            assert!(
                why.contains("names both the callback `/n/by_topic_rate` and a path"),
                "{why}"
            );
        }
    }

    // #6559: upper bounds round up, lower bounds down, and a whole µs, float
    // noise and all, never moves.
    #[test]
    fn each_bound_rounds_to_whole_us_in_its_safe_direction() {
        // An execution time or jitter: up.
        assert_eq!(us_up(1.5003), 1_501);
        assert_eq!(us_up(0.0003), 1);
        assert_eq!(us_up(0.0), 0);
        // A period, inter-arrival or deadline: down. A 6 Hz timer.
        assert_eq!(us_down(1000.0 / 6.0), 166_666);
        assert_eq!(us_down(1.9999), 1_999);
        // A whole µs stays put in both directions, even when the float sum
        // that produced it is a few ulp off (0.1 + 0.2 ms is not 0.3 ms).
        for ms in [0.1 + 0.2, 0.3, 1.5, 100.0, 3_600_000.0, 1.0 / 1000.0] {
            let whole = (ms * 1000.0_f64).round() as u64;
            assert_eq!((us_up(ms), us_down(ms)), (whole, whole), "{ms} ms");
        }
        // A NaN or infinite upper bound is the largest one, never 0.
        assert_eq!(us_up(f64::NAN), u64::MAX);
        assert_eq!(us_up(f64::INFINITY), u64::MAX);
        assert_eq!(ceil_up(f64::NAN), u64::MAX);
        assert_eq!(ceil_up(-1.0), u64::MAX);
        assert_eq!(ceil_up(f64::NEG_INFINITY), u64::MAX);
        assert_eq!(ceil_up(1.2), 2);
        // Nothing negative reaches the analysis.
        assert_eq!((us_up(-0.5), us_down(-0.5)), (0, 0));
        // Q and P keep the nearest µs: a stated approximation.
        assert_eq!(us_nearest(1.5003), 1_500);
    }

    /// Acceptance: on an image without `supervise:`, an event input with no
    /// rate, minimum inter-arrival or budget is reported by name.
    #[test]
    fn an_unbounded_input_is_reported_by_name_without_supervise() {
        let model = fixture();
        let records = check_model(&model, FixedPointFollows::No)
            .expect("no supervise: reported, not refused");
        let d = unanalysable_degradations(&records);
        // The fixture's client is not: its response arrivals are derived
        // later, by the fixed point, which bounds them or reports them
        // (GitHub #6814).
        assert_eq!(
            d.iter().map(|d| d.node.as_str()).collect::<Vec<_>>(),
            ["/n/unbounded"],
            "{d:#?}"
        );
        assert_eq!(d[0].dim, "unanalysable");
        assert!(
            d[0].reason.contains("arrival_curve: { min_interarrival"),
            "{}",
            d[0].reason
        );
        // A reservation is the platform file's since rlm v0.3.31, so the fix
        // no longer asks for one in the contract.
        assert!(!d[0].reason.contains("budget_period"), "{}", d[0].reason);
    }

    /// Acceptance: the same input is refused by name, naming the key that
    /// would fix it, on an image whose contract supervises a deadline.
    #[test]
    fn an_unbounded_input_is_refused_by_name_on_a_safety_image() {
        let mut model = fixture();
        let react = model.contracts.node_paths.get_mut("/n/react").unwrap();
        react.supervise = Some(SuperviseContract {
            route_deadline_ms: 30.0,
            reaction: s("/n/tick"),
            mechanism: SuperviseMechanism::Timer,
        });
        let err =
            check_model(&model, FixedPointFollows::No).expect_err("a safety image refuses it");
        assert_eq!(err.supervised, BTreeSet::from([s("/n")]));
        assert_eq!(
            err.unanalysable
                .iter()
                .map(|t| t.callback.as_str())
                .collect::<Vec<_>>(),
            // GitHub #6813 -- the fixture's client, whose response arrivals
            // are not derived, is refused on a safety image as well.
            ["/n/ask", "/n/unbounded"]
        );
        let msg = err.to_string();
        for needle in [
            "`/n/unbounded` (subscription)",
            "`arrival_curve: { min_interarrival: <duration> }`",
            "`nodes.n.sub.unbounded`",
            "`supervise:` on `/n`",
        ] {
            assert!(msg.contains(needle), "missing {needle:?} in:\n{msg}");
        }

        // Declaring either key fixes it.
        model
            .contracts
            .sub_endpoints
            .get_mut("/n/unbounded")
            .unwrap()
            .min_interarrival_ms = Some(100.0);
        // The input is bounded now; what still stops the safety image on a
        // road with no fixed point is the client, whose arrivals only the
        // realized-level analysis derives (GitHub #6814).
        let err =
            check_model(&model, FixedPointFollows::No).expect_err("the client still stops it");
        assert_eq!(
            err.unanalysable
                .iter()
                .map(|t| t.callback.as_str())
                .collect::<Vec<_>>(),
            ["/n/ask"]
        );
        assert!(
            err.to_string()
                .contains("which only the realized-level analysis derives"),
            "{err}"
        );
        // Where the fixed point follows, it is left to it.
        assert!(check_model(&model, FixedPointFollows::Yes).is_ok());
    }

    /// A client whose issuing path reads an unbounded input inherits the
    /// gap, and the refusal says where to bound it.
    #[test]
    fn a_client_inherits_the_release_of_the_paths_that_issue_its_requests() {
        let mut model = fixture();
        let tick = model.contracts.node_paths.get_mut("/n/tick").unwrap();
        tick.trigger = Some(EffectiveTrigger::Input(vec![s("unbounded")]));
        tick.input = vec![s("/n/unbounded")];
        let r = callback_records(&model, None);
        assert_eq!(get(&r, "/n/ask").release, ReleaseKind::Unanalysable);
        let d = unanalysable_degradations(&r);
        let ask = d.iter().find(|d| d.node == "/n/ask").expect("reported");
        assert!(
            ask.reason.contains("bound the paths that issue them"),
            "{}",
            ask.reason
        );
        // Bound the input: the issuers are bounded, and the client is still
        // not given the least spacing among them (GitHub #6813).
        model
            .contracts
            .sub_endpoints
            .get_mut("/n/unbounded")
            .unwrap()
            .budget_ms = Some(1.0);
        model
            .contracts
            .sub_endpoints
            .get_mut("/n/unbounded")
            .unwrap()
            .budget_period_ms = Some(40.0);
        let r = callback_records(&model, None);
        let ask = get(&r, "/n/ask");
        assert_eq!(
            (ask.release, ask.source, ask.period_us),
            (ReleaseKind::Unanalysable, ReleaseSource::Request, None)
        );
        assert_eq!(ask.inherited_from, [s("/n/unbounded")]);
        // GitHub #6814 -- derived later: S1 reports nothing for it.
        assert!(ask.release_derived_later());
        let d = unanalysable_degradations(&r);
        assert!(d.iter().all(|d| d.node != "/n/ask"), "{d:#?}");
    }

    /// `/r` samples `/x` (`sampled: true`) and reads it from a 10 Hz timer
    /// path; each `(path, hz)` of `publishers` is a timer path of `/src`
    /// publishing `/x`, and `rate` is the topic's stated rate.
    fn sampled_fixture(publishers: &[(&str, f64)], rate: Option<f64>) -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            s("/x"),
            TopicWiring {
                msg_type: s("std_msgs/msg/Empty"),
                publishers: publishers
                    .iter()
                    .map(|(p, _)| format!("/src/{p}_out"))
                    .collect(),
                subscribers: vec![s("/r/x")],
                ..Default::default()
            },
        );
        let c = &mut m.contracts;
        for (p, hz) in publishers {
            c.node_paths.insert(
                format!("/src/{p}"),
                PathContract {
                    trigger: Some(EffectiveTrigger::Timer { rate_hz: *hz }),
                    output: vec![format!("/src/{p}_out")],
                    ..Default::default()
                },
            );
        }
        c.node_paths.insert(
            s("/r/read"),
            PathContract {
                trigger: Some(EffectiveTrigger::Timer { rate_hz: 10.0 }),
                ..Default::default()
            },
        );
        c.sub_endpoints.insert(
            s("/r/x"),
            SubContract {
                state: true,
                ..Default::default()
            },
        );
        if let Some(hz) = rate {
            c.topics.insert(
                s("/x"),
                TopicContract {
                    rate_hz: Some(hz),
                    ..Default::default()
                },
            );
        }
        m
    }

    /// A sampled subscription with no key of its own inherits the release of
    /// the image's paths that publish its topic, by S1.R7's rule, but S1
    /// states no release for it: its arrivals are the publishers' releases
    /// after their response times, which only the fixed point derives. It
    /// keeps the publishers, the source that marks it derived later and the
    /// implicit D of the least spacing among them. A stated topic rate does
    /// not replace them; the fixed point checks it against them.
    #[test]
    fn a_sampled_subscription_with_bounded_in_image_publishers_is_derived_later() {
        for rate in [None, Some(50.0)] {
            let r = callback_records(&sampled_fixture(&[("fast", 100.0)], rate), None);
            let x = get(&r, "/r/x");
            assert_eq!(
                (x.release, x.source, x.release_rule, x.period_us),
                (
                    ReleaseKind::Unanalysable,
                    ReleaseSource::Publishers,
                    Some(Rule::S1R7),
                    None
                ),
                "rate {rate:?}"
            );
            assert!(x.release_derived_later());
            assert_eq!(x.reason.as_deref(), Some(DERIVED_LATER));
            assert_eq!(x.inherited_from, vec![s("/src/fast")]);
            assert_eq!((x.deadline_us, x.deadline_stated), (Some(10_000), false));
        }
        let r = callback_records(
            &sampled_fixture(&[("fast", 100.0), ("slow", 40.0)], None),
            None,
        );
        let x = get(&r, "/r/x");
        assert_eq!(x.period_us, None, "no S1 number");
        assert_eq!(
            x.deadline_us,
            Some(10_000),
            "D implicit in the least spacing"
        );
        assert_eq!(x.inherited_from, vec![s("/src/fast"), s("/src/slow")]);
        // A release that inherits from it in turn reads the spacing it
        // inherited.
        assert_eq!(Release::derived_later(10.0).spacing_ms(), Some(10.0));
        assert_eq!(
            Release::unanalysable(None, String::new()).spacing_ms(),
            None
        );
    }

    /// [`sampled_fixture`] with its timer path `/r/read` supervising a
    /// deadline: a safety image.
    fn supervised_sampled_fixture(publishers: &[(&str, f64)]) -> SystemModel {
        let mut m = sampled_fixture(publishers, None);
        m.contracts.node_paths.get_mut("/r/read").unwrap().supervise = Some(SuperviseContract {
            route_deadline_ms: 30.0,
            reaction: s("/r/read"),
            mechanism: SuperviseMechanism::Timer,
        });
        m
    }

    /// The S1 safety stop leaves a release derived later to the fixed point
    /// only where the caller says one follows; elsewhere it refuses it, with a
    /// reason a user can act on, never the internal one. No S1 report carries
    /// it either way.
    #[test]
    fn the_safety_stop_leaves_a_derived_release_to_a_fixed_point_that_follows() {
        let model = supervised_sampled_fixture(&[("fast", 100.0)]);
        let records = check_model(&model, FixedPointFollows::Yes).expect("left to the fixed point");
        assert!(get(&records, "/r/x").release_derived_later());
        let err = check_model(&model, FixedPointFollows::No).expect_err("nothing derives it");
        assert_eq!(
            err.unanalysable
                .iter()
                .map(|t| t.callback.as_str())
                .collect::<Vec<_>>(),
            ["/r/x"]
        );
        let msg = err.to_string();
        assert!(msg.contains("nodes.r.sub.x"), "{msg}");
        assert!(!msg.contains(DERIVED_LATER), "{msg}");

        // The dispatch view's refusal, by the same rule.
        let m1 = s1(&model, None);
        assert!(crate::dispatch::safety_refusals(&m1, FixedPointFollows::Yes).is_empty());
        let refused = crate::dispatch::safety_refusals(&m1, FixedPointFollows::No);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(
            !refused[0].reason.contains(DERIVED_LATER),
            "{}",
            refused[0].reason
        );

        // S1's reports name nothing: the fixed point bounds it or reports it.
        assert!(unanalysable_degradations(&records).is_empty());
        assert!(s1_degradations(&m1).is_empty());

        // A publisher with no bounded release is no release derived later: it
        // stops the safety image whatever follows.
        let model = supervised_sampled_fixture(&[("dead", 0.0)]);
        let err = check_model(&model, FixedPointFollows::Yes).expect_err("nothing bounds it");
        assert!(
            err.unanalysable.iter().any(|t| t.callback == "/r/x"),
            "{err}"
        );
    }

    /// Published only from outside the image, a sampled subscription takes
    /// the topic's rate (S1.R5), and with none it stays a gap (S1.R6). An
    /// in-image publisher with no bounded release leaves it unanalysable,
    /// naming the topic; the topic's rate does not stand in for it.
    #[test]
    fn a_sampled_subscription_published_from_outside_keeps_the_topic_rate_or_the_gap() {
        let r = callback_records(&sampled_fixture(&[], Some(50.0)), None);
        let x = get(&r, "/r/x");
        assert_eq!(
            (x.release, x.source, x.release_rule, x.period_us),
            (
                ReleaseKind::Sporadic,
                ReleaseSource::TopicRate,
                Some(Rule::S1R5),
                Some(20_000)
            )
        );
        assert!(x.inherited_from.is_empty());

        let r = callback_records(&sampled_fixture(&[], None), None);
        let x = get(&r, "/r/x");
        assert_eq!(
            (x.release, x.release_rule),
            (ReleaseKind::Unanalysable, Some(Rule::S1R6))
        );

        let r = callback_records(&sampled_fixture(&[("dead", 0.0)], Some(50.0)), None);
        let x = get(&r, "/r/x");
        assert_eq!(
            (x.release, x.release_rule, x.reason.as_deref()),
            (
                ReleaseKind::Unanalysable,
                Some(Rule::S1R7),
                Some("a path publishing /x has no bounded release")
            )
        );
        let m1 = s1(&sampled_fixture(&[("dead", 0.0)], None), None);
        let keys = missing_keys(&m1, m1.get("/r/x").unwrap());
        assert!(
            keys.contains(&s("nodes.src.paths.dead.trigger.timer.rate")),
            "{keys:?}"
        );
    }
}
