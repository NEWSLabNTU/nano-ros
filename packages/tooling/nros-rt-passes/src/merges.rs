//! The timing level's merges and routes, lowered from the contract.
//!
//! [`lower`] reads each node path's trigger, `sync:` and inputs, and each
//! subscription's stated rates, and builds the level's
//! [`CallbackMerge`]s and [`Route`]s. It runs on the timing level, before any
//! response time is known, so an input's model is its source's: a timer's
//! period and release jitter, a merge's release, or what the receiving
//! subscription states about a source outside the image.
//!
//! Two readings the contract leaves to the realizer are premises here:
//!
//! - a node's sampled subscriptions are inputs of every path of that node,
//!   because a contract does not say which path reads a `sampled: true`
//!   endpoint;
//! - the inputs of a merge are stamped on one clock when every one has a
//!   publisher in the image, and on different clocks otherwise.

// RFC-0154 D3 (M1) and D4; C1 of #6648. The realized-level fixed point that
// reads these is C2 (#6649).

use std::collections::{BTreeMap, BTreeSet};

use crate::fixed_point::timer_model;
use nros_orchestration_ir::{
    callback_record::{M1, keep_last_depth, producing_paths},
    evidence::Evidence,
    ros_launch_manifest_model::{
        BufferContract, PathContract, SubContract, SyncPolicy as Policy, SystemModel,
    },
    rta::Overheads,
};
use nros_rt_ir::{
    Diag, Finding, Tir,
    merge::{
        Absent, Buffer, CallbackMerge, CallbackRef, Clock, EventModel, Fact, Hop, InputKind,
        MergeInput, MergeRule, Premised, Released, Route, SyncPolicy, Write, release_model,
    },
};

// RFC-0154 Q2.
/// Which input routes an `event_chains` entry means at a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteSet {
    /// Every input route, sampled ones included (M1).
    EveryInputRoute,
    /// Only routes through triggering inputs, as rlm reads a chain today.
    TriggeringOnly,
}

// The RFC-0154 Q2 ruling is this one line: (a) is `EveryInputRoute`.
/// The routes this build enumerates.
pub const ROUTES: RouteSet = RouteSet::EveryInputRoute;

/// The merges and routes of `model`, over the timing records `m1`, on a
/// kernel with `overheads` (a timer's release is rounded to its tick).
///
/// A merge is a node path with two or more triggering inputs, or with a
/// sampled one, in path key order. Routes are in chain order, then in the
/// order they are found from each chain's input topics.
#[must_use]
pub fn lower(
    model: &SystemModel,
    m1: &M1,
    overheads: &Overheads,
    routes: RouteSet,
) -> (Vec<CallbackMerge>, Vec<Route>) {
    // GitHub #6786: a timer's release with the kernel tick in it, as rta
    // charges it.
    let timers: Timers = m1
        .callbacks
        .iter()
        .filter_map(|r| Some((r.callback.clone(), timer_model(&r.callback, r, overheads)?)))
        .collect();
    lower_timed(model, &timers, routes)
}

// GitHub #6767 (142's review): the deferral queue holds every write the
// image makes, not only those a merge reads.
/// Every path's output on every topic the model wires, in path and topic
/// order: S1's own reading of which paths publish a topic
/// ([`producing_paths`]).
#[must_use]
pub fn writes(model: &SystemModel) -> Vec<Write> {
    let mut out: Vec<Write> = model
        .structure
        .topics
        .keys()
        .flat_map(|topic| {
            producing_paths(model, topic).into_iter().map(|k| Write {
                path: path_ref(k),
                topic: topic.clone(),
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The timer paths' releases by path key, from S1.R1's records: period and
/// release jitter, the kernel tick in it when the tick is stated.
type Timers = BTreeMap<String, EventModel>;

/// [`lower`], over the timer paths `timers`.
fn lower_timed(
    model: &SystemModel,
    timers: &Timers,
    routes: RouteSet,
) -> (Vec<CallbackMerge>, Vec<Route>) {
    let g = Graph::new(model, timers);
    let mut models = Models::default();
    let mut merges = Vec::new();
    for (key, path) in &model.contracts.node_paths {
        let sampled = g.sampled_of(key, path);
        // Every path with an input gets a merge, a single triggering input
        // included: C2's fixed point moves the jitter of every
        // event-triggered hop (RFC-0154 D7), and it reads only these.
        if path.input.is_empty() && sampled.is_empty() {
            continue;
        }
        let triggering: Vec<EventModel> = path
            .input
            .iter()
            .map(|s| g.source_model(s, &mut models))
            .collect();
        let rule = g.rule_of(path);
        let mut inputs: Vec<MergeInput> = path
            .input
            .iter()
            .zip(triggering)
            .map(|(s, source)| MergeInput {
                callback: s.clone(),
                topic: g.topic(s).to_string(),
                kind: InputKind::Triggering,
                publishers: g.publishers_of(s),
                source,
                queue_depth: g.queue_depth(s),
                topic_period_us: g.topic_period(s),
            })
            .collect();
        for (s, buffer) in sampled {
            inputs.push(MergeInput {
                callback: s.to_string(),
                topic: g.topic(s).to_string(),
                kind: InputKind::Sampled { buffer },
                publishers: g.publishers_of(s),
                source: g.source_model(s, &mut models),
                queue_depth: g.queue_depth(s),
                topic_period_us: g.topic_period(s),
            });
        }
        merges.push(CallbackMerge {
            callback: path_ref(key),
            rule,
            inputs,
            timer: timers.get(key).cloned(),
            downstream_min_period_us: g.downstream_min_period(path),
        });
    }
    let mut out_routes = Vec::new();
    for (chain, c) in &model.contracts.event_chains {
        let mut index = 0;
        for from in &c.input {
            for to in &c.output {
                for (steps, hops) in g.routes(from, to, routes) {
                    out_routes.push(Route {
                        chain: chain.clone(),
                        input_route_index: index,
                        steps: steps.iter().map(|k| path_ref(k)).collect(),
                        hops,
                        // A requirement rounded down: never looser than
                        // stated.
                        max_latency_us: c.max_latency_ms.map(floor_us),
                        // GitHub #6329: the chain's weakly-hard requirement.
                        miss: c.miss.as_ref().and_then(|m| {
                            let miss = nros_rt_ir::merge::ChainMiss {
                                max: m.tolerate_n,
                                window: m.tolerate_w,
                                consecutive: m.consecutive,
                            };
                            (miss.max.is_some() || miss.consecutive.is_some()).then_some(miss)
                        }),
                    });
                    index += 1;
                }
            }
        }
    }
    (merges, out_routes)
}

/// M3 to M5 on every merge of `tir`: each merge's release from its
/// triggering inputs, in merge order, and a finding for
///
/// - a path released at the sum of its inputs' rates (M3): a note, or a
///   warning when a reader of its output states a lower rate;
/// - a synchronised path whose matched rate has no lower bound (M4), naming
///   each fact that would give one;
/// - a `timeout_any` path, whose output may lack an input (M5).
///
/// M4 assumes no phase relation between inputs of one rate, since no
/// contract key states one.
pub fn merge_semantics(tir: &Tir, findings: &mut Vec<Finding>) -> Vec<(CallbackRef, Released)> {
    let mut out = Vec::with_capacity(tir.merges.len());
    for m in &tir.merges {
        let subject = format!("{}/{}", m.callback.node, m.callback.callback);
        let triggering = m.triggering();
        let released = m.release();
        let topics = |kind: Option<InputKind>| {
            m.inputs
                .iter()
                .filter(|i| kind.is_none_or(|k| i.kind == k))
                .map(|i| format!("`{}`", i.topic))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match (&m.rule, &released) {
            (MergeRule::Sum, _) if triggering.len() >= 2 => {
                let rate = triggering
                    .iter()
                    .map(|i| i.period_us.map(|p| 1e6 / p.us.max(1) as f64))
                    .sum::<Option<f64>>();
                let what = match rate {
                    Some(r) => format!("{r:.3} times a second, the sum"),
                    None => "at the sum".to_string(),
                };
                let reader = m.downstream_min_period_us.map(|p| 1e6 / p.max(1) as f64);
                let base = format!(
                    "it is released {what} of its inputs' rates ({}), once per message on each, \
                     not once per set",
                    topics(Some(InputKind::Triggering))
                );
                match (rate, reader) {
                    (Some(r), Some(q)) if r > q * (1.0 + 1e-9) => findings.push(Finding {
                        diag: Diag::RtMergeRateMismatch,
                        subject,
                        message: format!(
                            "{base}, while a reader of its output states at most {q:.3} a second"
                        ),
                        help: None,
                    }),
                    _ => findings.push(Finding {
                        diag: Diag::RtMergeRateSum,
                        subject,
                        message: base,
                        help: None,
                    }),
                }
            }
            (MergeRule::SyncMin { .. }, Released::Missing { facts }) => findings.push(Finding {
                diag: Diag::RtMergeUnmatched,
                subject,
                message: format!(
                    "it cannot be shown to match every message of its slowest input, so its \
                     matched rate has no lower bound; missing: {}",
                    facts.iter().map(describe).collect::<Vec<_>>().join("; ")
                ),
                help: None,
            }),
            (MergeRule::TimeoutAny { .. }, _) if triggering.len() >= 2 => findings.push(Finding {
                diag: Diag::RtMergeMayBeAbsent,
                subject,
                message: format!(
                    "it publishes when its timeout expires, so an output may lack any of {}, \
                     whose age it then does not bound",
                    topics(Some(InputKind::Triggering))
                ),
                help: None,
            }),
            _ => {}
        }
        out.push((m.callback.clone(), released));
    }
    out
}

/// A missing fact, as the report prints it.
fn describe(a: &Absent) -> String {
    match &a.endpoint {
        Some(e) => format!("`{}` on `{e}` ({})", a.field, a.bounds),
        None => format!("{} ({})", a.field, a.bounds),
    }
}

/// A node path key, `"<node FQN>/<path>"`, as a reference.
fn path_ref(key: &str) -> CallbackRef {
    let (node, path) = key.rsplit_once('/').unwrap_or(("", key));
    CallbackRef {
        node: node.to_string(),
        callback: path.to_string(),
    }
}

/// The node an endpoint ref or path key belongs to.
fn node_of(key: &str) -> &str {
    key.rsplit_once('/').map_or("", |(n, _)| n)
}

/// `ms` in µs, rounded down: a minimum distance or a window, never larger
/// than stated.
fn floor_us(ms: f64) -> u64 {
    if ms.is_finite() && ms > 0.0 {
        (ms * 1000.0).floor() as u64
    } else {
        0
    }
}

/// `ms` in µs, rounded up: a longest gap or a timeout, never smaller than
/// stated.
fn ceil_us(ms: f64) -> u64 {
    if ms.is_finite() && ms > 0.0 {
        (ms * 1000.0).ceil() as u64
    } else {
        u64::MAX
    }
}

/// The per-subscription and per-path models built so far.
#[derive(Default)]
struct Models {
    /// By subscription endpoint ref.
    sources: BTreeMap<String, EventModel>,
    /// By path key: what the path publishes.
    outputs: BTreeMap<String, EventModel>,
    /// Paths being modelled, to cut a triggering cycle.
    visiting: BTreeSet<String>,
}

/// The contract's dataflow: who publishes and who reads each topic.
struct Graph<'a> {
    model: &'a SystemModel,
    timers: &'a Timers,
    /// Endpoint ref to topic.
    topic_of: BTreeMap<&'a str, &'a str>,
}

impl<'a> Graph<'a> {
    fn new(model: &'a SystemModel, timers: &'a Timers) -> Self {
        let mut topic_of = BTreeMap::new();
        for (topic, w) in &model.structure.topics {
            for e in w.publishers.iter().chain(&w.subscribers) {
                topic_of.insert(e.as_str(), topic.as_str());
            }
        }
        Self {
            model,
            timers,
            topic_of,
        }
    }

    /// The topic an endpoint is wired to; the endpoint itself when it is
    /// wired to none.
    fn topic(&self, endpoint: &'a str) -> &'a str {
        self.topic_of.get(endpoint).copied().unwrap_or(endpoint)
    }

    fn sub(&self, endpoint: &str) -> Option<&'a SubContract> {
        self.model.contracts.sub_endpoints.get(endpoint)
    }

    /// The sampled subscriptions of `key`'s node that `path` does not take
    /// as a trigger, with their buffers, in endpoint order.
    fn sampled_of(&self, key: &str, path: &PathContract) -> Vec<(&'a str, Buffer)> {
        let node = node_of(key);
        self.model
            .contracts
            .sub_endpoints
            .iter()
            .filter(|(e, c)| c.state && node_of(e) == node && !path.input.contains(e))
            .map(|(e, c)| (e.as_str(), buffer_of(c)))
            .collect()
    }

    /// The shortest period a reader of `path`'s output accepts: the lowest
    /// `max_rate` a subscription of it states, or the topic's `rate`, as a
    /// period rounded up. `None` when no reader states one.
    fn downstream_min_period(&self, path: &PathContract) -> Option<u64> {
        let mut rates = Vec::new();
        for o in &path.output {
            let topic = self.topic(o);
            if let Some(r) = self
                .model
                .contracts
                .topics
                .get(topic)
                .and_then(|t| t.rate_hz)
            {
                rates.push(r);
            }
            for s in self
                .model
                .structure
                .topics
                .get(topic)
                .into_iter()
                .flat_map(|w| &w.subscribers)
            {
                if let Some(r) = self.sub(s).and_then(|c| c.max_rate_hz) {
                    rates.push(r);
                }
            }
        }
        rates
            .into_iter()
            .filter(|r| r.is_finite() && *r > 0.0)
            .map(|r| ceil_us(1000.0 / r))
            .max()
    }

    /// The in-image paths publishing what subscription `s` receives, in
    /// path key order: empty when its source is outside the image.
    fn publishers_of(&self, s: &str) -> Vec<CallbackRef> {
        self.producers_of(self.topic(s))
            .into_iter()
            .map(path_ref)
            .collect()
    }

    /// The paths whose output reaches `topic`, in path key order: S1's own
    /// reading ([`producing_paths`]), so the timing level and the callback
    /// records agree on which topics the image publishes.
    fn producers_of(&self, topic: &str) -> Vec<&'a str> {
        producing_paths(self.model, topic)
    }

    /// The merge rule of `path`.
    fn rule_of(&self, path: &PathContract) -> MergeRule {
        let Some(sync) = &path.sync else {
            return MergeRule::Sum;
        };
        let clock = if path
            .input
            .iter()
            .all(|s| !self.producers_of(self.topic(s)).is_empty())
        {
            Clock::Same
        } else {
            Clock::Different
        };
        match sync.policy {
            Policy::Exact => MergeRule::SyncMin {
                policy: SyncPolicy::Exact,
                clock,
            },
            Policy::Approximate => MergeRule::SyncMin {
                // An absent window is no window: M4 then names it.
                policy: SyncPolicy::Approximate {
                    window_us: sync.max_interval_ms.map_or(0, floor_us),
                    emit_us: None,
                },
                clock,
            },
            Policy::TimeoutAny => MergeRule::TimeoutAny {
                timeout_us: sync.timeout_ms.map_or(u64::MAX, ceil_us),
            },
        }
    }

    /// What reaches the subscription `sub`: its topic's in-image publishers'
    /// models, summed, or the subscription's own facts about a source outside
    /// the image.
    fn source_model(&self, sub: &str, models: &mut Models) -> EventModel {
        if let Some(m) = models.sources.get(sub) {
            return m.clone();
        }
        let topic = self.topic(sub);
        let producers = self.producers_of(topic);
        let mut m = if producers.is_empty() {
            self.external(sub)
        } else {
            let outs: Vec<EventModel> = producers
                .iter()
                .map(|p| self.output_model(p, models))
                .collect();
            if outs.len() == 1 {
                outs.into_iter().next().unwrap_or_else(|| unreachable!())
            } else {
                released_or_absent(release_model(&MergeRule::Sum, &outs), sub)
            }
        };
        m.source = topic.to_string();
        models.sources.insert(sub.to_string(), m.clone());
        m
    }

    // RFC-0154 D4, with its correction: read on the subscription.
    /// A source outside the image, as the receiving subscription states it:
    /// its minimum distance from
    /// `arrival_curve.min_interarrival`, its arrival curve or `max_rate`,
    /// else the topic's `rate` (S1.R5's order), and its longest gap from
    /// `min_rate`.
    fn external(&self, sub: &str) -> EventModel {
        let c = self.sub(sub);
        let d = Evidence::Declared;
        let d_min = match c {
            Some(c) if c.min_interarrival_ms.is_some() => {
                Fact::Known(Premised::new(c.min_interarrival_ms.map_or(0, floor_us), d))
            }
            Some(SubContract {
                arrival_curve: Some(a),
                ..
            }) => Fact::Known(Premised::new(
                if a.burst > 1 {
                    0
                } else {
                    floor_us(1000.0 / a.rate_hz)
                },
                d,
            )),
            Some(SubContract {
                max_rate_hz: Some(r),
                ..
            }) => Fact::Known(Premised::new(floor_us(1000.0 / r), d)),
            // GitHub #6789: the topic's rate decides alone for a source
            // outside the image.
            _ => match self.topic_period(sub) {
                Some(t) => Fact::Known(Premised::new(t, d)),
                None => Fact::Absent(Absent::on(
                    sub,
                    "max_rate",
                    "its load on other callbacks (or `arrival_curve.min_interarrival`)",
                )),
            },
        };
        let max_gap = match c.and_then(|c| c.min_rate_hz) {
            Some(r) => Fact::Known(Premised::new(ceil_us(1000.0 / r), d)),
            None => Fact::Absent(Absent::on(
                sub,
                "min_rate",
                "the age of what it delivers: a source that may fall silent has no longest gap",
            )),
        };
        EventModel::sporadic(self.topic(sub), d_min, max_gap)
    }

    /// What the path `key` publishes: a timer's period and jitter, a merge's
    /// release, or, for a path with no analysable trigger, nothing known.
    fn output_model(&self, key: &str, models: &mut Models) -> EventModel {
        if let Some(m) = models.outputs.get(key) {
            return m.clone();
        }
        let unknown = |field: &str, bounds: &str| {
            let a = Absent::on(key, field, bounds);
            EventModel::sporadic(key, Fact::Absent(a.clone()), Fact::Absent(a))
        };
        if !models.visiting.insert(key.to_string()) {
            return unknown(
                "`sampled: true` on one input of the cycle",
                "the release of a path that triggers itself through its outputs",
            );
        }
        let path = &self.model.contracts.node_paths[key];
        let m = match self.timers.get(key) {
            Some(m) => m.clone(),
            _ if !path.input.is_empty() => {
                let inputs: Vec<EventModel> = path
                    .input
                    .iter()
                    .map(|s| self.source_model(s, models))
                    .collect();
                released_or_absent(release_model(&self.rule_of(path), &inputs), key)
            }
            _ => unknown("trigger", "the release of what it publishes"),
        };
        models.visiting.remove(key);
        models.outputs.insert(key.to_string(), m.clone());
        m
    }

    /// The stated `rate` of the topic `sub` receives, as a period rounded
    /// down: never longer than stated.
    fn topic_period(&self, sub: &str) -> Option<u64> {
        self.topic_rate(sub).map(|r| floor_us(1000.0 / r))
    }

    /// The stated `rate` of the topic `sub` receives, when it is positive.
    fn topic_rate(&self, sub: &str) -> Option<f64> {
        self.model
            .contracts
            .topics
            .get(self.topic(sub))
            .and_then(|t| t.rate_hz)
            .filter(|r| r.is_finite() && *r > 0.0)
    }

    /// The KEEP_LAST depth the subscription `sub` states, if any: the same
    /// reader the response-time analysis takes its queue bound from
    /// (GitHub #6764), so the two judge one depth.
    fn queue_depth(&self, sub: &str) -> Option<u32> {
        keep_last_depth(self.sub(sub)?.qos.as_ref())
    }

    /// The paths that read `topic`, and how, in endpoint then path key
    /// order. A sampled reader is left out under
    /// [`RouteSet::TriggeringOnly`].
    fn consumers(&self, topic: &str, set: RouteSet) -> Vec<(&'a str, InputKind)> {
        let mut out = Vec::new();
        let Some(w) = self.model.structure.topics.get(topic) else {
            return out;
        };
        for sub in &w.subscribers {
            let sampled = self.sub(sub).filter(|c| c.state);
            for (key, p) in &self.model.contracts.node_paths {
                if p.input.contains(sub) {
                    out.push((key.as_str(), InputKind::Triggering));
                } else if let Some(c) = sampled
                    && set == RouteSet::EveryInputRoute
                    && node_of(key) == node_of(sub)
                {
                    out.push((
                        key.as_str(),
                        InputKind::Sampled {
                            buffer: buffer_of(c),
                        },
                    ));
                }
            }
        }
        out
    }

    /// Every route from `from` to `to`: the paths along it, and the hop into
    /// each. A route ends at the first path that publishes `to`, and never
    /// visits a path twice.
    fn routes(&self, from: &str, to: &str, set: RouteSet) -> Vec<(Vec<&'a str>, Vec<Hop>)> {
        let mut out = Vec::new();
        let mut steps = Vec::new();
        let mut hops = Vec::new();
        self.walk(from, to, set, &mut steps, &mut hops, &mut out);
        out
    }

    fn walk(
        &self,
        topic: &str,
        to: &str,
        set: RouteSet,
        steps: &mut Vec<&'a str>,
        hops: &mut Vec<Hop>,
        out: &mut Vec<(Vec<&'a str>, Vec<Hop>)>,
    ) {
        for (key, kind) in self.consumers(topic, set) {
            if steps.contains(&key) {
                continue;
            }
            steps.push(key);
            hops.push(Hop {
                topic: topic.to_string(),
                kind,
            });
            let outputs: Vec<&str> = self.model.contracts.node_paths[key]
                .output
                .iter()
                .map(|o| self.topic(o))
                .collect();
            if outputs.contains(&to) {
                out.push((steps.clone(), hops.clone()));
            } else {
                for next in outputs {
                    self.walk(next, to, set, steps, hops, out);
                }
            }
            steps.pop();
            hops.pop();
        }
    }
}

/// A subscription's buffer: its queue depth from its QoS, one when unstated.
fn buffer_of(c: &SubContract) -> Buffer {
    match c.buffer.unwrap_or_default() {
        BufferContract::Latest => Buffer::Latest,
        BufferContract::Queue => Buffer::Queue {
            depth: c.qos.as_ref().and_then(|q| q.depth).unwrap_or(1),
        },
    }
}

/// A merge's release, or, when it gives none, a model whose times are absent
/// for the first fact it names.
fn released_or_absent(r: Released, subject: &str) -> EventModel {
    match r {
        Released::Model { release, .. } => release,
        Released::Missing { facts: missing } => {
            let a = missing
                .into_iter()
                .next()
                .unwrap_or_else(|| Absent::on(subject, "trigger", "its release"));
            EventModel::sporadic(subject, Fact::Absent(a.clone()), Fact::Absent(a))
        }
        // A refused release stays refused in the model it becomes.
        Released::Refused { refusals } => crate::fixed_point::refused_model(subject, &refusals),
    }
}

#[cfg(test)]
mod tests {
    use nros_orchestration_ir::ros_launch_manifest_model::{ArrivalCurve, SyncContract};

    use super::*;

    /// A model built by hand: node paths, wiring, subscriptions and timers.
    #[derive(Default)]
    struct B {
        m: SystemModel,
        timers: Timers,
    }

    impl B {
        /// `pubs` publish `topic` and `subs` read it.
        fn wire(mut self, topic: &str, pubs: &[&str], subs: &[&str]) -> Self {
            let w = self
                .m
                .structure
                .topics
                .entry(topic.to_string())
                .or_default();
            w.publishers.extend(pubs.iter().map(|s| s.to_string()));
            w.subscribers.extend(subs.iter().map(|s| s.to_string()));
            self
        }

        /// A timer path `key` of period `period_us` publishing `out`.
        fn timer(mut self, key: &str, period_us: u64, out: &str) -> Self {
            self.m.contracts.node_paths.insert(
                key.to_string(),
                PathContract {
                    output: vec![out.to_string()],
                    ..Default::default()
                },
            );
            let model = EventModel::periodic(
                key,
                Premised::new(period_us, Evidence::Declared),
                Premised::new(0, Evidence::Declared),
            );
            self.timers.insert(key.to_string(), model);
            self
        }

        /// A path `key` triggered by `inputs`, publishing `out`.
        fn input(
            mut self,
            key: &str,
            inputs: &[&str],
            out: &str,
            sync: Option<SyncContract>,
        ) -> Self {
            self.m.contracts.node_paths.insert(
                key.to_string(),
                PathContract {
                    input: inputs.iter().map(|s| s.to_string()).collect(),
                    output: vec![out.to_string()],
                    sync,
                    ..Default::default()
                },
            );
            self
        }

        fn sub(mut self, endpoint: &str, c: SubContract) -> Self {
            self.m
                .contracts
                .sub_endpoints
                .insert(endpoint.to_string(), c);
            self
        }

        fn chain(mut self, name: &str, from: &[&str], to: &[&str]) -> Self {
            self.m.contracts.event_chains.insert(
                name.to_string(),
                PathContract {
                    input: from.iter().map(|s| s.to_string()).collect(),
                    output: to.iter().map(|s| s.to_string()).collect(),
                    ..Default::default()
                },
            );
            self
        }

        fn lower(&self, set: RouteSet) -> (Vec<CallbackMerge>, Vec<Route>) {
            lower_timed(&self.m, &self.timers, set)
        }
    }

    fn approximate(window_ms: f64) -> Option<SyncContract> {
        Some(SyncContract {
            policy: Policy::Approximate,
            max_interval_ms: Some(window_ms),
            timeout_ms: None,
        })
    }

    /// Two 10 Hz sources matched by `/pair/on_pair` with `sync`.
    fn pair(sync: Option<SyncContract>) -> B {
        B::default()
            .timer("/src/on_a", 100_000, "/src/a")
            .timer("/src/on_b", 100_000, "/src/b")
            .wire("/a", &["/src/a"], &["/pair/a"])
            .wire("/b", &["/src/b"], &["/pair/b"])
            .input(
                "/pair/on_pair",
                &["/pair/a", "/pair/b"],
                "/pair/fused",
                sync,
            )
            .wire("/fused", &["/pair/fused"], &[])
    }

    #[test]
    fn an_approximate_pair_at_the_bound_matches_and_below_it_names_the_window() {
        let (merges, _) = pair(approximate(50.0)).lower(ROUTES);
        assert_eq!(merges.len(), 1);
        let m = &merges[0];
        assert_eq!(
            (m.callback.node.as_str(), m.callback.callback.as_str()),
            ("/pair", "on_pair")
        );
        assert_eq!(
            m.rule,
            MergeRule::SyncMin {
                policy: SyncPolicy::Approximate {
                    window_us: 50_000,
                    emit_us: None
                },
                clock: Clock::Same,
            },
            "both inputs are published in the image, so on one clock"
        );
        assert_eq!(
            m.inputs
                .iter()
                .map(|i| i.callback.as_str())
                .collect::<Vec<_>>(),
            vec!["/pair/a", "/pair/b"],
            "each input names the subscription callback that carries the path"
        );
        assert!(m.inputs.iter().all(|i| i.kind == InputKind::Triggering
            && i.source.period_us.map(|p| p.us) == Some(100_000)));
        assert!(matches!(
            release_model(&m.rule, &m.triggering()),
            Released::Model { .. }
        ));

        let (tight, _) = pair(approximate(20.0)).lower(ROUTES);
        let Released::Missing { facts: missing } =
            release_model(&tight[0].rule, &tight[0].triggering())
        else {
            panic!("a 20 ms window is below M4's 50 ms bound");
        };
        assert!(
            missing[0].field.contains("sync.max_interval"),
            "{missing:?}"
        );
    }

    #[test]
    fn a_single_input_path_is_a_merge_released_by_its_input_and_names_its_publishers() {
        let b = pair(None)
            .input("/tail/on_tail", &["/tail/fused"], "/tail/out", None)
            .wire("/fused", &["/pair/fused"], &["/tail/fused"]);
        let (merges, _) = b.lower(ROUTES);
        assert_eq!(merges.len(), 2, "{merges:?}");
        let pair_m = &merges[0];
        assert_eq!(pair_m.rule, MergeRule::Sum);
        let src = |n: &str| CallbackRef {
            node: "/src".into(),
            callback: n.into(),
        };
        assert_eq!(pair_m.inputs[0].publishers, vec![src("on_a")]);
        assert_eq!(pair_m.inputs[1].publishers, vec![src("on_b")]);
        let tail = &merges[1];
        assert_eq!(tail.callback.node, "/tail");
        assert_eq!(tail.triggering().len(), 1);
        assert_eq!(
            tail.inputs[0].publishers,
            vec![CallbackRef {
                node: "/pair".into(),
                callback: "on_pair".into(),
            }]
        );
        // A single input releases the path as it arrives.
        match (tail.release(), pair_m.release()) {
            (Released::Model { release, .. }, Released::Model { release: p, .. }) => {
                // The same arrivals, named by the topic that carries them.
                assert_eq!(release.source, "/fused");
                assert_eq!(
                    (
                        release.period_us,
                        release.jitter_us,
                        release.d_min_us,
                        release.max_gap_us
                    ),
                    (p.period_us, p.jitter_us, p.d_min_us, p.max_gap_us)
                );
            }
            other => panic!("{other:?}"),
        }
        // Only the pair is a merge in M3's sense.
        let tir = Tir::new(M1::default(), Vec::new()).with_merges(merges, Vec::new());
        let mut findings = Vec::new();
        merge_semantics(&tir, &mut findings);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].subject.starts_with("/pair/"), "{findings:?}");
    }

    #[test]
    fn an_input_from_outside_the_image_names_no_publisher() {
        let b = B::default()
            .input("/tail/on_tail", &["/tail/ext"], "/tail/out", None)
            .wire("/ext", &[], &["/tail/ext"]);
        let (merges, _) = b.lower(ROUTES);
        assert_eq!(merges.len(), 1, "{merges:?}");
        assert!(merges[0].inputs[0].publishers.is_empty());
    }

    #[test]
    fn a_timer_sampling_two_sources_is_a_merge_of_two_sampled_inputs() {
        let latest = SubContract {
            state: true,
            ..Default::default()
        };
        let b = B::default()
            .timer("/src/on_fast", 20_000, "/src/fast")
            .timer("/src/on_slow", 200_000, "/src/slow")
            .wire("/fast", &["/src/fast"], &["/sample/fast"])
            .wire("/slow", &["/src/slow"], &["/sample/slow"])
            .sub("/sample/fast", latest.clone())
            .sub("/sample/slow", latest)
            .timer("/sample/on_tick", 50_000, "/sample/fused");
        let (merges, _) = b.lower(ROUTES);
        assert_eq!(merges.len(), 1);
        let kinds: Vec<(&str, InputKind, Option<u64>)> = merges[0]
            .inputs
            .iter()
            .map(|i| (i.topic.as_str(), i.kind, i.source.period_us.map(|p| p.us)))
            .collect();
        let sampled = InputKind::Sampled {
            buffer: Buffer::Latest,
        };
        assert_eq!(
            kinds,
            vec![
                ("/fast", sampled, Some(20_000)),
                ("/slow", sampled, Some(200_000))
            ]
        );
        assert!(
            merges[0].triggering().is_empty(),
            "a sampled input releases nothing"
        );
    }

    #[test]
    fn an_external_source_is_read_on_its_subscription_and_names_what_is_missing() {
        let b = B::default()
            .wire("/in", &[], &["/e/in"])
            .wire("/in_unbounded", &[], &["/e/in_unbounded"])
            .wire("/in_bare", &[], &["/e/in_bare"])
            .sub(
                "/e/in",
                SubContract {
                    min_rate_hz: Some(2.0),
                    min_interarrival_ms: Some(100.0),
                    ..Default::default()
                },
            )
            .sub(
                "/e/in_unbounded",
                SubContract {
                    arrival_curve: Some(ArrivalCurve {
                        rate_hz: 10.0,
                        burst: 1,
                    }),
                    ..Default::default()
                },
            );
        let g = Graph::new(&b.m, &b.timers);
        let mut models = Models::default();

        let bounded = g.source_model("/e/in", &mut models);
        assert_eq!(bounded.period_us, None);
        assert_eq!(bounded.d_min_us.known().map(|p| p.us), Some(100_000));
        assert_eq!(bounded.max_gap_us.known().map(|p| p.us), Some(500_000));

        let unbounded = g.source_model("/e/in_unbounded", &mut models);
        assert_eq!(unbounded.d_min_us.known().map(|p| p.us), Some(100_000));
        let Fact::Absent(a) = &unbounded.max_gap_us else {
            panic!("no `min_rate`, no longest gap");
        };
        assert_eq!(
            (a.endpoint.as_deref(), a.field.as_str()),
            (Some("/e/in_unbounded"), "min_rate")
        );

        let bare = g.source_model("/e/in_bare", &mut models);
        let Fact::Absent(a) = &bare.d_min_us else {
            panic!("nothing stated, no minimum distance");
        };
        assert_eq!(a.field, "max_rate");
    }

    /// `/alive` sampled by `/diag/on_tick`: the island-shaped route.
    fn island() -> B {
        B::default()
            .timer("/alive/on_beat", 100_000, "/alive/out")
            .wire("/alive", &["/alive/out"], &["/diag/alive"])
            .sub(
                "/diag/alive",
                SubContract {
                    state: true,
                    ..Default::default()
                },
            )
            .timer("/diag/on_tick", 1_000_000, "/diag/out")
            .wire("/diag", &["/diag/out"], &[])
            .chain("alive_to_diag", &["/alive"], &["/diag"])
    }

    #[test]
    fn a_sampled_input_route_is_a_chain_and_triggering_only_drops_it() {
        let (_, routes) = island().lower(RouteSet::EveryInputRoute);
        assert_eq!(routes.len(), 1, "{routes:?}");
        let r = &routes[0];
        assert_eq!(
            (r.chain.as_str(), r.input_route_index),
            ("alive_to_diag", 0)
        );
        assert_eq!(r.steps, vec![path_ref("/diag/on_tick")]);
        assert_eq!(
            r.hops,
            vec![Hop {
                topic: "/alive".to_string(),
                kind: InputKind::Sampled {
                    buffer: Buffer::Latest
                },
            }],
            "the route keeps the sampled read it enters by"
        );

        let (_, triggering) = island().lower(RouteSet::TriggeringOnly);
        assert!(triggering.is_empty(), "{triggering:?}");
    }

    #[test]
    fn a_chain_through_a_merge_has_one_route_per_input_and_follows_hops() {
        let b = B::default()
            .timer("/src/on_x", 100_000, "/src/x")
            .timer("/src/on_y", 50_000, "/src/y")
            .wire("/x", &["/src/x"], &["/f/x"])
            .wire("/y", &["/src/y"], &["/f/y"])
            .input("/f/on_fuse", &["/f/x", "/f/y"], "/f/out", None)
            .wire("/mid", &["/f/out"], &["/g/in"])
            .input("/g/on_in", &["/g/in"], "/g/out", None)
            .wire("/end", &["/g/out"], &[])
            .chain("fused", &["/x", "/y"], &["/end"]);
        let (_, routes) = b.lower(ROUTES);
        let shape: Vec<(usize, Vec<String>)> = routes
            .iter()
            .map(|r| {
                (
                    r.input_route_index,
                    r.hops.iter().map(|h| h.topic.clone()).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (0, vec!["/x".to_string(), "/mid".to_string()]),
                (1, vec!["/y".to_string(), "/mid".to_string()]),
            ]
        );
        assert!(routes.iter().all(|r| r.steps.len() == r.hops.len()));
    }

    #[test]
    fn a_triggering_cycle_terminates_and_its_outside_input_bounds_it() {
        let b = B::default()
            .timer("/src/on_t", 100_000, "/src/t")
            .wire("/t", &["/src/t"], &["/c/t"])
            .input("/c/on_loop", &["/c/t", "/c/back"], "/c/out", None)
            .wire("/loop", &["/c/out"], &["/c/back"])
            .chain("loop", &["/t"], &["/loop"]);
        let (merges, routes) = b.lower(ROUTES);
        assert_eq!(merges.len(), 1);
        // The loop's own output is released by `/t` too, so its longest gap is
        // `/t`'s: the cycle is cut, not left unbounded.
        let back = &merges[0].inputs[1].source;
        assert_eq!(
            back.max_gap_us.known().map(|p| p.us),
            Some(100_000),
            "{back:?}"
        );
        assert_eq!(
            routes.len(),
            1,
            "the walk stops at the first path publishing `/loop`"
        );
    }

    /// The merge-semantics findings of `b`'s image, by code.
    fn judged(b: &B) -> Vec<(Diag, String)> {
        let (merges, routes) = b.lower(ROUTES);
        let tir = Tir::new(M1::default(), Vec::new()).with_merges(merges, routes);
        let mut findings = Vec::new();
        merge_semantics(&tir, &mut findings);
        findings.into_iter().map(|f| (f.diag, f.message)).collect()
    }

    fn codes(b: &B) -> Vec<Diag> {
        judged(b).into_iter().map(|(d, _)| d).collect()
    }

    #[test]
    fn m3_a_sum_is_a_note_and_a_sync_is_not_a_sum() {
        let sum = judged(&pair(None));
        assert_eq!(sum.len(), 1);
        assert_eq!(sum[0].0, Diag::RtMergeRateSum);
        assert!(sum[0].1.contains("20.000 times a second"), "{}", sum[0].1);
        assert_eq!(
            codes(&pair(approximate(50.0))),
            vec![],
            "at M4's bound: no finding"
        );
    }

    #[test]
    fn m3_a_sum_above_what_a_reader_states_is_a_mismatch() {
        let reader = |hz: f64| {
            pair(None).wire("/fused", &[], &["/r/fused"]).sub(
                "/r/fused",
                SubContract {
                    max_rate_hz: Some(hz),
                    ..Default::default()
                },
            )
        };
        assert_eq!(codes(&reader(10.0)), vec![Diag::RtMergeRateMismatch]);
        assert_eq!(
            codes(&reader(20.0)),
            vec![Diag::RtMergeRateSum],
            "20 Hz is what it gets"
        );
    }

    #[test]
    fn m4_a_window_below_the_bound_is_reported_with_its_missing_fact() {
        let tight = judged(&pair(approximate(20.0)));
        assert_eq!(tight.len(), 1);
        assert_eq!(tight[0].0, Diag::RtMergeUnmatched);
        assert!(
            tight[0]
                .1
                .contains("sync.max_interval of at least 50000 µs (it is 20000 µs)"),
            "{}",
            tight[0].1
        );
        let exact = judged(&pair(Some(SyncContract {
            policy: Policy::Exact,
            max_interval_ms: None,
            timeout_ms: None,
        })));
        assert_eq!(exact[0].0, Diag::RtMergeUnmatched);
        assert!(exact[0].1.contains("common stamp source"), "{}", exact[0].1);
    }

    #[test]
    fn m5_timeout_any_may_lack_an_input_and_m6_loads_every_input() {
        let b = pair(Some(SyncContract {
            policy: Policy::TimeoutAny,
            max_interval_ms: None,
            timeout_ms: Some(30.0),
        }));
        let found = judged(&b);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Diag::RtMergeMayBeAbsent);
        assert!(found[0].1.contains("`/a`, `/b`"), "{}", found[0].1);

        // M6: every merge is charged at every input, whatever its rule.
        for b in [b, pair(None), pair(approximate(50.0))] {
            let (merges, _) = b.lower(ROUTES);
            let Released::Model { load, .. } =
                release_model(&merges[0].rule, &merges[0].triggering())
            else {
                panic!("a model");
            };
            assert_eq!(load.len(), 2);
        }
    }

    #[test]
    fn a_sampled_merge_is_not_a_sum() {
        let b = island();
        assert_eq!(
            codes(&b),
            vec![],
            "one timer and a sampled input: no rate sum"
        );
        let (merges, _) = b.lower(ROUTES);
        let Released::Model { release, load } = merges[0].release() else {
            panic!("a timer path is released by its timer");
        };
        assert_eq!(release.period_us.map(|p| p.us), Some(1_000_000));
        assert_eq!(load.len(), 1, "the sampled arrival runs its own callback");
    }

    /// The record of the path `/src/<name>`, released `release` with
    /// period `period_us` and jitter `jitter_us`.
    fn source_record(
        name: &str,
        release: nros_orchestration_ir::callback_record::ReleaseKind,
        period_us: u64,
        jitter_us: Option<u64>,
    ) -> nros_orchestration_ir::callback_record::CallbackRecord {
        use nros_orchestration_ir::callback_record::{
            CallbackKind, CallbackRecord, ReleaseKind, ReleaseSource, Rule,
        };
        let timer = release == ReleaseKind::Periodic;
        CallbackRecord {
            exec_refused: None,
            suspension: None,
            callback: format!("/src/{name}"),
            node: "/src".into(),
            kind: if timer {
                CallbackKind::Timer
            } else {
                CallbackKind::Subscription
            },
            rule: Rule::S1R1,
            release_rule: None,
            release,
            source: ReleaseSource::TimerRate,
            reason: None,
            period_us: Some(period_us),
            jitter_us,
            deadline_us: Some(period_us),
            deadline_stated: false,
            miss: None,
            exec_us: Some(100),
            exec_evidence: None,
            budget_us: None,
            budget_period_us: None,
            inherited_from: vec![],
            service_peers: Vec::new(),
            queue_depth: None,
            queue_shared_by: None,
        }
    }

    /// The timer `/src/on_a` (T = 1500 µs, jitter `jitter_us`) publishes
    /// `/a`, which `/sink/on_a` reads, lowered from its record on a kernel
    /// with `overheads`: the input's model of `/sink/on_a`.
    fn timer_input(jitter_us: Option<u64>, overheads: &Overheads) -> EventModel {
        use nros_orchestration_ir::callback_record::ReleaseKind;
        let b = B::default()
            .timer("/src/on_a", 1_500, "/src/a")
            .wire("/a", &["/src/a"], &["/sink/a"])
            .input("/sink/on_a", &["/sink/a"], "/sink/out", None);
        let m1 = M1 {
            callbacks: vec![source_record(
                "on_a",
                ReleaseKind::Periodic,
                1_500,
                jitter_us,
            )],
            carries: Default::default(),
        };
        let (merges, _) = lower(&b.m, &m1, overheads, ROUTES);
        merges[0].inputs[0].source.clone()
    }

    #[test]
    fn a_timer_sources_model_carries_the_kernel_tick() {
        let tick = timer_input(Some(0), &crate::fixed_point::stated_tick(1_000));
        assert_eq!(tick.jitter_us.map(|j| j.us), Some(1_000));
        assert_eq!(
            tick.max_gap_us,
            Fact::Known(Premised::new(2_500, Evidence::Declared))
        );
    }

    // 241's review of #6793: an unstated tick is a missing fact, never 0.
    #[test]
    fn a_timer_source_on_an_unstated_tick_names_the_tick_and_is_never_zero() {
        let m = timer_input(Some(0), &Overheads::default());
        assert_eq!(m.jitter_us, None);
        let Fact::Absent(a) = &m.max_gap_us else {
            panic!("an unknown tick has no longest gap: {m:?}");
        };
        assert_eq!(a.field, "tick_us");
        assert_eq!(a.endpoint.as_deref(), Some("/src/on_a"));
    }

    #[test]
    fn a_timer_source_that_states_no_jitter_names_it_and_is_never_zero() {
        let m = timer_input(None, &crate::fixed_point::stated_tick(1_000));
        assert_eq!(m.jitter_us, None);
        let Fact::Absent(a) = &m.max_gap_us else {
            panic!("an unknown jitter has no longest gap: {m:?}");
        };
        assert_eq!(a.field, "timer_jitter_ms");
        assert_eq!(a.endpoint.as_deref(), Some("/src/on_a"));
    }

    // GitHub #6786 (d): the records' `Timers` map feeds each timer path's
    // output model, which is every downstream input's `source`, and so M4's
    // `window_bound` through `release_model`.
    #[test]
    fn a_sporadic_input_never_reaches_m4_as_a_periodic_input() {
        use nros_orchestration_ir::callback_record::ReleaseKind;
        let b = pair(approximate(60.0));
        let lowered = |b_release: ReleaseKind| {
            let m1 = M1 {
                callbacks: vec![
                    source_record("on_a", ReleaseKind::Periodic, 100_000, Some(0)),
                    // A sporadic record's period is its T_min, with a jitter.
                    source_record("on_b", b_release, 100_000, Some(0)),
                ],
                carries: Default::default(),
            };
            lower(&b.m, &m1, &crate::fixed_point::stated_tick(1_000), ROUTES).0
        };

        let periodic = lowered(ReleaseKind::Periodic);
        assert!(
            matches!(
                release_model(&periodic[0].rule, &periodic[0].triggering()),
                Released::Model { .. }
            ),
            "the control: two periodic 10 Hz inputs match within 60 ms"
        );

        let sporadic = lowered(ReleaseKind::Sporadic);
        let on_b = &sporadic[0].inputs[1];
        assert_eq!(on_b.callback, "/pair/b");
        assert_eq!(on_b.source.period_us, None, "{:?}", on_b.source);
        assert_eq!(on_b.source.jitter_us, None, "{:?}", on_b.source);
        let Released::Missing { facts } =
            release_model(&sporadic[0].rule, &sporadic[0].triggering())
        else {
            panic!("M4 guarantees a set only over periodic inputs");
        };
        assert!(
            facts
                .iter()
                .any(|a| a.field == "rate" && a.endpoint.as_deref() == Some("/b")),
            "{facts:?}"
        );
    }

    // 241's review of #6793: M4 refuses ON ITS OWN on an unstated tick. No
    // rta verdict is consulted here (`lower` reads the records and the
    // kernel facts only), so the refusal comes from the timer sources'
    // `Absent` tick, never from rta's `tick` gap.
    #[test]
    fn m4_refuses_two_timer_inputs_on_an_unstated_tick_naming_it() {
        use nros_orchestration_ir::callback_record::ReleaseKind;
        let b = pair(approximate(60.0));
        let lowered = |overheads: &Overheads| {
            let m1 = M1 {
                callbacks: vec![
                    source_record("on_a", ReleaseKind::Periodic, 100_000, Some(0)),
                    source_record("on_b", ReleaseKind::Periodic, 100_000, Some(0)),
                ],
                carries: Default::default(),
            };
            lower(&b.m, &m1, overheads, ROUTES).0
        };

        // The control: the same pair on a stated tick has a window.
        let stated = lowered(&crate::fixed_point::stated_tick(1_000));
        assert!(
            matches!(
                release_model(&stated[0].rule, &stated[0].triggering()),
                Released::Model { .. }
            ),
            "two periodic 10 Hz inputs on a 1 ms tick match within 60 ms"
        );

        let unstated = lowered(&Overheads::default());
        let Released::Missing { facts } =
            release_model(&unstated[0].rule, &unstated[0].triggering())
        else {
            panic!("an unstated tick bounds no window");
        };
        assert!(
            facts.iter().any(|a| a.field == "tick_us"),
            "the missing fact is the tick: {facts:?}"
        );
    }
}
