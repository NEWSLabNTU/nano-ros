//! The arrivals and response times of an image, to their joint fixed point.
//!
//! A subscription released by another path's output is released with that
//! path's release jitter plus its response time, and every response time
//! depends on the releases of everything that interferes with it. So the
//! response times need the arrivals and the arrivals need the response times.
//! This pass iterates the two to their least fixed point, inside one pass, so
//! the pass manager never needs a cycle:
//!
//! 1. start every input at the arrival model the timing level states for it
//!    (its publishers' own releases);
//! 2. give each subscription callback its input's arrivals, and each path its
//!    release from its inputs, and run the response-time analysis;
//! 3. move every input to its publishers' releases plus their response
//!    times, `J + R⁺ − R⁻` (`R⁻` is 0 until a best-case analysis exists,
//!    which only widens the jitter);
//! 4. repeat until nothing changes.
//!
//! When the executor's boot worker reads the RMW sessions, a callback of
//! another level released by a session's message is also released behind the
//! boot level's drain: its jitter grows by the drain's response time, which
//! depends on the jitters it grows, so the drain joins the same iteration.
//!
//! A component's tick is released at the completion of the callback whose
//! pass it ends, so its release jitter is that callback's `J + R` too: each
//! round charges it at the response time of the round before, from 0 in
//! round 0, and it settles or grows without bound with the rest.
//!
//! Every step is monotone non-decreasing in the jitters, and a release that
//! has no bound is the top of the order, so the iteration settles. A response
//! time that grows without bound ends as an unbounded verdict, which makes
//! the releases it feeds unbounded too. A round cap stops a loop that would
//! take longer than that, and reports it.
//!
//! The units are the timing level's: a merge is a node PATH, released by its
//! triggering inputs (or its own timer); each triggering input is a
//! subscription CALLBACK that carries the path, and is released once per
//! message of its topic (M6). A path's response time is the longest of the
//! callbacks that run it. An image whose timing level states no merge runs
//! one round, which is the plain response-time analysis.

// RFC-0154 D7 and RFC-0151 "Fixed points are passes too" (#6649); the seam
// with C1 is #6648 comment 7693790227, as amended in #6698.

use std::collections::{BTreeMap, BTreeSet};

use nros_orchestration_ir::{
    callback_record::{CallbackKind, CallbackRecord, ReleaseKind, ReleaseSource},
    evidence::Evidence,
    guard_hops::SettledRelease,
    rta::{self, CoreVerdicts, Outcome, Overheads, SessionDrive, Verdict},
};
use nros_rt_ir::{
    Ir,
    merge::{
        Absent, Buffer, CallbackMerge, CallbackRef, Cause, EventModel, Fact, InputKind, MergeRule,
        Premised, Released, SyncPolicy, release_model,
    },
};

/// Most rounds before the iteration is called unsettled.
pub const MAX_ROUNDS: usize = 64;

/// One round of the iteration: every merging path's release, in timing
/// level order.
#[derive(Clone, Debug, PartialEq)]
pub struct Round {
    /// Each merging path and its release in this round.
    pub releases: Vec<(CallbackRef, Released)>,
}

/// The pass's result.
#[derive(Clone, Debug, PartialEq)]
pub struct FixedPoint {
    /// Every round, the first one included.
    pub rounds: Vec<Round>,
    /// The response-time verdicts of the last round, one per core.
    pub verdicts: Vec<CoreVerdicts>,
    /// Whether the iteration settled within [`MAX_ROUNDS`].
    pub settled: bool,
    /// The records the last round's verdicts were analysed on: one per arrival
    /// stream of a subscription, and every release derived later resolved.
    pub records: Vec<CallbackRecord>,
    // GitHub #6330 (RFC-0151 M6): the sensitivity view.
    /// Per core, how far each stated C can grow before a verdict that holds
    /// is lost, on the last round's task set. A row whose callback's final
    /// verdict does not hold (a refusal the fixed point added) is dropped.
    pub sensitivity: Vec<nros_orchestration_ir::sensitivity::CoreHeadroom>,
}

impl FixedPoint {
    /// The release of the path `path` in the last round.
    #[must_use]
    pub fn release_of(&self, path: &CallbackRef) -> Option<&Released> {
        self.rounds
            .last()?
            .releases
            .iter()
            .find(|(c, _)| c == path)
            .map(|(_, r)| r)
    }

    /// Whether the last round bounds `callback`'s release: it has a record
    /// there, and every arrival stream's record is bounded.
    #[must_use]
    pub fn bounds(&self, callback: &str) -> bool {
        let mut streams = self
            .records
            .iter()
            .filter(|r| r.callback == callback)
            .peekable();
        streams.peek().is_some() && streams.all(|r| r.release != ReleaseKind::Unanalysable)
    }
}

/// A path's key, `"<node FQN>/<path>"`, as M1's carries relation spells it.
pub(crate) fn key(path: &CallbackRef) -> String {
    format!("{}/{}", path.node, path.callback)
}

/// Each triggering subscription callback's arrival streams, or why it has
/// none.
type Arrivals = BTreeMap<String, ArrivalStreams>;

/// One callback's arrival streams, or what leaves them unbounded.
type ArrivalStreams = Result<Vec<EventModel>, Vec<Absent>>;

/// The image's facts this pass reads, indexed once.
struct Facts<'a> {
    ir: &'a Ir,
    /// Path key to the callbacks that carry it.
    carriers: BTreeMap<String, Vec<String>>,
    /// Callback id to its record.
    records: BTreeMap<&'a str, &'a CallbackRecord>,
    /// The kernel facts a timer's release is rounded by.
    overheads: Overheads,
}

impl<'a> Facts<'a> {
    fn new(ir: &'a Ir) -> Self {
        let mut carriers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (callback, path) in &ir.tir.m1.carries {
            carriers
                .entry(path.clone())
                .or_default()
                .push(callback.clone());
        }
        let records = ir
            .tir
            .callback_records
            .iter()
            .map(|r| (r.callback.as_str(), r))
            .collect();
        Self {
            ir,
            carriers,
            records,
            overheads: overheads_of(ir),
        }
    }

    /// The callbacks that run `path`: those that carry it, else the record of
    /// that id (a timer path is its own callback).
    fn runners(&self, path: &CallbackRef) -> Vec<String> {
        let k = key(path);
        match self.carriers.get(&k) {
            Some(c) if !c.is_empty() => c.clone(),
            _ => self
                .records
                .contains_key(k.as_str())
                .then_some(k)
                .into_iter()
                .collect(),
        }
    }

    /// The least spacing of `path`'s releases before any response time moves
    /// them: a merging path's release on the timing level, any other path's
    /// from its record. Its period when periodic, else its least distance;
    /// `None` when neither is known and positive.
    fn publisher_period(&self, path: &CallbackRef) -> Option<u64> {
        let release = match self.ir.tir.merges.iter().find(|m| &m.callback == path) {
            Some(m) => match m.release() {
                Released::Model { release, .. } => release,
                Released::Missing { .. } | Released::Refused { .. } => return None,
            },
            None => self.base_release(path)?,
        };
        release
            .period_us
            .or_else(|| release.d_min_us.known())
            .map(|p| p.us)
            .filter(|t| *t > 0)
    }

    /// The release of a path that is not a merge, from its runner's record:
    /// a timer's period and jitter, or a sporadic release at its stated
    /// minimum distance. `None` when no record states one.
    fn base_release(&self, path: &CallbackRef) -> Option<EventModel> {
        let k = key(path);
        let r = self
            .runners(path)
            .iter()
            .find_map(|c| self.records.get(c.as_str()).copied())?;
        let t = r.period_us?;
        let ev = Evidence::Declared;
        if let Some(timer) = timer_model(k.as_str(), r, &self.overheads) {
            return Some(timer);
        }
        Some(EventModel::sporadic(
            k.as_str(),
            Fact::Known(Premised::new(t, ev)),
            Fact::Absent(Absent::on(k.as_str(), "min_rate", "its longest gap")),
        ))
    }
}

/// The kernel facts of `ir`'s realized level; none stated when it has none.
pub(crate) fn overheads_of(ir: &Ir) -> Overheads {
    ir.rir
        .as_ref()
        .map(|r| r.overheads.clone())
        .unwrap_or_default()
}

/// The release model of a tick-released record `r`, named `source`: its
/// period, and its jitter with the kernel tick in it, as the response-time
/// analysis charges it ([`rta::timer_release`]). A record that states no
/// jitter, or whose kernel states no tick, has no bound: its model names the
/// missing fact (`timer_jitter_ms` or `tick_us`), never 0. `None` for any
/// other record, or one that states no period.
// GitHub #6786: every chain-path model of a timer's release is built here.
pub(crate) fn timer_model(
    source: &str,
    r: &CallbackRecord,
    overheads: &Overheads,
) -> Option<EventModel> {
    let ev = Evidence::Declared;
    Some(match rta::timer_release(r, overheads)? {
        Ok(a) => EventModel::periodic(
            source,
            Premised::new(a.period_us, ev),
            Premised::new(a.jitter_us, ev),
        ),
        // 241's review of #6793: an unstated tick is missing, as an unstated
        // jitter is, never charged as 0.
        Err(missing) => {
            let a = Absent::on(
                r.callback.as_str(),
                missing.field(),
                "the release of a timer: its least distance and longest gap",
            );
            EventModel::sporadic(source, Fact::Absent(a.clone()), Fact::Absent(a))
        }
    })
}

// GitHub #6789, as ruled by the rta owner.
/// Why a topic's stated `rate` below its in-image publishers' releases is
/// refused rather than taken: their messages arrive whatever it says.
const STATED_RATE_RULE: &str = "a topic's stated rate holds only when it is at least as \
                                frequent as the releases of its in-image publishers, whose \
                                messages arrive whatever it states";

/// An input whose topic states a `rate` LESS frequent than its in-image
/// publishers release (the sum of their rates) states a wrong fact: its
/// subscription callback's verdict is refused, naming the stated rate and
/// each publisher with its period. A stated rate at least as frequent
/// stands, and the arrivals stay the publishers', the tighter true model.
/// The rates are read before any response time moves them (a response time
/// widens a stream's jitter, never its rate), so the check is the same in
/// every round. A publisher whose rate cannot be decided (no bounded
/// release, or one whose events may coincide) leaves the comparison unable
/// to run: the callback gets a `topic-rate` gap naming it, a missing fact,
/// never a refusal and never a silent pass. Its arrivals stay the
/// publishers' either way, so a stated rate never replaces a derived model,
/// an unbounded one included.
fn check_stated_rates(f: &Facts<'_>, cores: &mut [CoreVerdicts]) {
    for i in f.ir.tir.merges.iter().flat_map(|m| &m.inputs) {
        let Some(stated) = i.topic_period_us.filter(|_| !i.publishers.is_empty()) else {
            continue;
        };
        let periods: Vec<(String, Option<u64>)> = i
            .publishers
            .iter()
            .map(|p| (key(p), f.publisher_period(p)))
            .collect();
        let undecided: Vec<&str> = periods
            .iter()
            .filter(|(_, t)| t.is_none())
            .map(|(p, _)| p.as_str())
            .collect();
        if !undecided.is_empty() {
            let gap = rta::Gap {
                dim: "topic-rate",
                reason: format!(
                    "the stated rate of `{}` is unchecked: {} no decidable rate",
                    i.topic,
                    match undecided.as_slice() {
                        [one] => format!("`{one}` has"),
                        many => format!(
                            "{} have",
                            many.iter()
                                .map(|p| format!("`{p}`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    }
                ),
            };
            for v in cores
                .iter_mut()
                .flat_map(|c| &mut c.verdicts)
                .filter(|v| v.callback == i.callback)
                .filter(|v| !v.gaps.contains(&gap))
            {
                v.gaps.push(gap.clone());
            }
            continue;
        }
        let periods: Vec<(String, u64)> = periods
            .into_iter()
            .filter_map(|(p, t)| t.map(|t| (p, t)))
            .collect();
        // Messages per stated period, summed over the publishers, compared
        // exactly: a refusal is never decided by a float's rounding.
        match stated_rate_covers(stated, periods.iter().map(|(_, t)| *t)) {
            Some(true) => continue,
            Some(false) => {}
            None => {
                let gap = rta::Gap {
                    dim: "topic-rate",
                    reason: format!(
                        "the stated rate of `{}` is unchecked: its publishers' periods are too \
                         large to compare exactly",
                        i.topic
                    ),
                };
                for v in cores
                    .iter_mut()
                    .flat_map(|c| &mut c.verdicts)
                    .filter(|v| v.callback == i.callback)
                    .filter(|v| !v.gaps.contains(&gap))
                {
                    v.gaps.push(gap.clone());
                }
                continue;
            }
        }
        let publishers = periods
            .iter()
            .map(|(p, t)| format!("`{p}` every {t} µs"))
            .collect::<Vec<_>>()
            .join(", ");
        let refused = Outcome::Refused {
            construct: format!(
                "`topics.{topic}.rate`, one message every {stated} µs, less frequent than the \
                 in-image publishers of `{topic}` release it: {publishers}",
                topic = i.topic
            ),
            rule: STATED_RATE_RULE,
            also_missing: Vec::new(),
        };
        for v in cores
            .iter_mut()
            .flat_map(|c| &mut c.verdicts)
            .filter(|v| v.callback == i.callback)
        {
            v.rule = "S3.R2";
            v.outcome = refused.clone();
        }
    }
}

/// Whether a stated topic period `stated` (µs) admits publishers with
/// `periods` (µs): Σ stated/Tᵢ ≤ 1, decided exactly over the integers as
/// Σ stated·(L/Tᵢ) ≤ L with L the periods' least common multiple. `None`
/// when that does not fit in a `u128`, or a period is 0.
// GitHub #6789 -- 241's review: no epsilon decides a refusal.
fn stated_rate_covers(stated: u64, periods: impl Iterator<Item = u64> + Clone) -> Option<bool> {
    fn gcd(a: u128, b: u128) -> u128 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let mut l: u128 = 1;
    for t in periods.clone() {
        let t = u128::from(t);
        if t == 0 {
            return None;
        }
        l = (l / gcd(l, t)).checked_mul(t)?;
    }
    let mut sum: u128 = 0;
    for t in periods {
        sum = sum.checked_add(u128::from(stated).checked_mul(l / u128::from(t))?)?;
    }
    Some(sum <= l)
}

/// A bounded response time, with the evidence of the execution times it rests
/// on; `None` when the verdict gives no bound, or is not shown to meet its
/// deadline (then
/// nothing downstream is bounded either, RFC-0154 D7 step 4).
fn bounded_response(v: &Verdict) -> Option<Premised> {
    match v.outcome {
        Outcome::Meets { r_us } | Outcome::MeetsWeaklyHard { r_us, .. } => {
            Some(Premised::new(r_us, v.evidence))
        }
        Outcome::Misses { .. } | Outcome::Unbounded { .. } | Outcome::Refused { .. } => None,
    }
}

// RFC-0154 D1, GitHub #6711.
/// A verdict whose arrivals have no bound because a path upstream was
/// refused is refused too, with the same construct and rule: telling its
/// reader to state the missing response would ask for a fact that cannot
/// help. A refusal does not depend on the round, so it is read off `cores`
/// itself and carried to a fixed point here, however many hops deep, rather
/// than one hop per round of the outer iteration (241's review of #6723).
fn inherit_refusals(f: &Facts<'_>, arrivals: &Arrivals, cores: &mut [CoreVerdicts]) {
    loop {
        let mut moved = false;
        for m in &f.ir.tir.merges {
            for i in &m.inputs {
                if !matches!(arrivals.get(&i.callback), Some(Err(_))) {
                    continue;
                }
                let refusal = i.publishers.iter().find_map(|p| {
                    f.runners(p).into_iter().find_map(|c| {
                        cores
                            .iter()
                            .flat_map(|core| &core.verdicts)
                            .find(|v| v.callback == c)
                            .filter(|v| matches!(v.outcome, Outcome::Refused { .. }))
                            .map(|v| (v.rule, v.outcome.clone()))
                    })
                });
                let Some((rule, refused)) = refusal else {
                    continue;
                };
                for v in cores
                    .iter_mut()
                    .flat_map(|c| &mut c.verdicts)
                    .filter(|v| v.callback == i.callback)
                    .filter(|v| matches!(v.outcome, Outcome::Unbounded { .. }))
                {
                    v.rule = rule;
                    v.outcome = refused.clone();
                    moved = true;
                }
            }
        }
        // Each pass turns at least one Unbounded verdict into a refusal, so
        // it ends within the number of verdicts.
        if !moved {
            break;
        }
    }
}

/// The response time of `path`: the longest of the callbacks that run it.
/// `None` when any of them has no bound, or none has a verdict.
fn path_response(f: &Facts<'_>, cores: &[CoreVerdicts], path: &CallbackRef) -> Option<Premised> {
    let mut worst: Option<Premised> = None;
    for c in f.runners(path) {
        let v = cores
            .iter()
            .flat_map(|core| &core.verdicts)
            .find(|v| v.callback == c)?;
        let r = bounded_response(v)?;
        let evidence = worst.map_or(r.evidence, |w| {
            Evidence::weakest([w.evidence, r.evidence]).unwrap_or(Evidence::Declared)
        });
        let us = worst.map_or(r.us, |w| w.us.max(r.us));
        worst = Some(Premised::new(us, evidence));
    }
    worst
}

// GitHub #6767 -- RFC-0151 D18.
/// How long a deferred write waits before it is sent: the board's stated
/// `deferral_us`, an assumption about the link, plus the response time of the
/// backend task that sends it. `None` when the board states no deferred
/// write; `Err` with the holder's name when its response has no bound. One
/// helper for the fixed point's arrivals and the routes' terms.
// GitHub #6767 (142's review): the one reading of "this image writes it",
// for the deferral queue's residence and for its count alike.
/// Whether `path` runs in this image, so its writes go through this image's
/// RMW session: a callback carries it, it is a callback of its own (a timer
/// path), or the image merges it.
pub(crate) fn writes_in_image(ir: &Ir, path: &CallbackRef) -> bool {
    let k = key(path);
    ir.tir.m1.carries.iter().any(|(_, p)| *p == k)
        || ir.tir.callback_records.iter().any(|r| r.callback == k)
        || ir.tir.merges.iter().any(|m| key(&m.callback) == k)
}

pub(crate) fn deferral(
    write: Option<&nros_orchestration_ir::timing_profile::WriteSemantics>,
    cores: &[CoreVerdicts],
) -> Option<Result<Premised, String>> {
    let w = write?;
    let (Some(d), Some(holder)) = (w.deferral_us, &w.retry_holder) else {
        return None;
    };
    let retry = cores
        .iter()
        .flat_map(|c| &c.backend)
        .filter(|v| &v.callback == holder)
        .map(bounded_response)
        .collect::<Option<Vec<_>>>()
        .and_then(|rs| rs.into_iter().max_by_key(|p| p.us));
    Some(match retry {
        Some(r) => Ok(Premised::new(d.saturating_add(r.us), Evidence::Declared)),
        None => Err(holder.clone()),
    })
}

/// `model` behind a path whose response time is `r`: its jitter grows by `r`
/// (`R⁻` is 0), so a periodic model keeps its period, and a sporadic one's
/// minimum distance shrinks and its longest gap grows by `r`.
///
/// `r` covers a delivery the path's callback makes inside its publish call
/// (`HopStage::ServerInPublisher`). Only a hop's delay bound charges that
/// stage; if hop delays ever join the arrivals here, skip it, or `r` counts
/// twice.
// GitHub #6688.
// GitHub #6786: `r` is measured from the nominal release, so a timer's tick
// is counted here and in the release jitter: a sound over-approximation,
// removed together with the guard hop's `j + r` once R- exists (RFC-0154
// D5), never by dropping the tick from the release.
fn behind(model: &EventModel, source: &str, r: Premised) -> EventModel {
    let weak = |e: Evidence| Evidence::weakest([e, r.evidence]).unwrap_or(Evidence::Declared);
    let add = |p: Premised| Premised::new(p.us.saturating_add(r.us), weak(p.evidence));
    match (model.period_us, model.jitter_us) {
        (Some(t), Some(j)) => EventModel::periodic(source, t, add(j)),
        _ => {
            let d_min = match &model.d_min_us {
                Fact::Known(p) => {
                    Fact::Known(Premised::new(p.us.saturating_sub(r.us), weak(p.evidence)))
                }
                // No minimum distance stays none, absent or refused.
                other @ (Fact::Absent(_) | Fact::Refused { .. }) => other.clone(),
            };
            let max_gap = match &model.max_gap_us {
                Fact::Known(p) => Fact::Known(add(*p)),
                // No longest gap stays none: a response time cannot give one.
                other @ (Fact::Absent(_) | Fact::Refused { .. }) => other.clone(),
            };
            EventModel::sporadic(source, d_min, max_gap)
        }
    }
}

/// A missing fact, in the words of the report.
pub(crate) fn describe(a: &Absent) -> String {
    let fact = match &a.endpoint {
        Some(e) => format!("`{}` on `{e}` would bound {}", a.field, a.bounds),
        None => format!("{} would bound {}", a.field, a.bounds),
    };
    match &a.cause {
        None => fact,
        Some(c) if c.gaps.is_empty() => {
            format!("{fact}; `{}` has no bound: {}", c.callback, c.reason)
        }
        Some(c) => format!(
            "{fact}; `{}` has no bound ({}): {}",
            c.callback,
            c.gaps.join(", "),
            c.reason
        ),
    }
}

/// Why `v` gives no bound, as a root cause: the dimensions of the gaps that
/// refused it, and its reason. `None` when it is bounded.
fn cause_of_verdict(v: &Verdict) -> Option<Cause> {
    // The gaps that stopped it: an unbounded verdict's missing facts, or the
    // gaps that carry a refusal's construct (or a `Misses` verdict's reason) as theirs;
    // the others are every verdict's (an unstated kernel term, say) and
    // explain nothing.
    let carrying = |text: &str| -> Vec<String> {
        v.gaps
            .iter()
            .filter(|g| g.reason == text)
            .map(|g| g.dim.to_string())
            .collect()
    };
    let (reason, mut gaps) = match &v.outcome {
        Outcome::Meets { .. } | Outcome::MeetsWeaklyHard { .. } => return None,
        Outcome::Misses { why, .. } => {
            let reason = format!("it is not shown to meet its deadline: {why}");
            let gaps = carrying(&reason);
            (reason, gaps)
        }
        // GitHub #7174: a cause is carried into the next round's arrivals,
        // so it names the missing facts and never quotes their reasons.
        o @ Outcome::Unbounded { missing } => (
            o.no_bound_facts().unwrap_or_default(),
            missing.iter().map(|g| g.dim.to_string()).collect(),
        ),
        o @ Outcome::Refused { construct, .. } => {
            (o.no_bound_facts().unwrap_or_default(), carrying(construct))
        }
    };
    gaps.sort();
    gaps.dedup();
    Some(Cause {
        callback: v.callback.clone(),
        gaps,
        reason,
    })
}

/// The root cause of `path` having no bounded response: the first of its
/// callbacks without a bound, or, when that callback is itself unbounded
/// only because its arrivals are (`upstream`), the cause those carry.
// GitHub #6705: a derived Unanalysable names the callback it comes from.
fn cause_of(
    f: &Facts<'_>,
    cores: &[CoreVerdicts],
    upstream: &Arrivals,
    path: &CallbackRef,
) -> Option<Cause> {
    f.runners(path).into_iter().find_map(|c| {
        let v = cores
            .iter()
            .flat_map(|core| &core.verdicts)
            .find(|v| v.callback == c)?;
        let own = cause_of_verdict(v)?;
        let inherited = match upstream.get(&c) {
            Some(Err(facts)) => facts.iter().find_map(|a| a.cause.as_deref().cloned()),
            _ => None,
        };
        Some(inherited.unwrap_or(own))
    })
}

/// One input this round, of any kind: what its subscription callback is
/// released by (one stream per publisher), the stamp and arrival models of
/// the input as a whole, and its latency from stamp to arrival (`L⁺`; `L⁻` is
/// 0), absent for a source outside the image.
struct Input {
    streams: Result<Vec<EventModel>, Vec<Absent>>,
    stamps: Option<EventModel>,
    arrivals: Option<EventModel>,
    latency: Option<Premised>,
}

/// A model of `source` whose minimum distance and longest gap are both
/// `refusals`: what a refused release arrives as.
pub(crate) fn refused_model(source: &str, refusals: &[nros_rt_ir::merge::Refused]) -> EventModel {
    let refused = || Fact::refused(refusals.iter().cloned());
    EventModel::sporadic(source, refused(), refused())
}

/// The sum of `models` as one model named `source`; the model itself when
/// there is one. A sum of several publishers' streams is not periodic, so a
/// synchronised merge over such a topic finds no rate to match on and names
/// it as missing: conservative, by intent.
fn summed(models: &[EventModel], source: &str) -> Option<EventModel> {
    let one = match models {
        [] => return None,
        [one] => one.clone(),
        many => match release_model(&MergeRule::Sum, many) {
            Released::Model { release, .. } => release,
            // A sum of streams always has a model (a refused time stays in
            // it); these arms only keep the match total.
            Released::Missing { .. } | Released::Refused { .. } => return None,
        },
    };
    Some(EventModel {
        source: source.to_string(),
        ..one
    })
}

/// The synchroniser's emission delay: from the arrival that completes a set
/// to the path's release, as the merge's `sync:` states it
/// ([`SyncPolicy::Approximate::emit_us`]). `None` when nobody states it, and
/// then a synchronised release over several inputs is not bounded.
// RFC-0154 M4 as ruled in #6672 comment 7702674879: 0 for a policy that emits
// on completion, absent for message_filters' ApproximateTime.
fn emit_delay(m: &CallbackMerge) -> Option<Premised> {
    match m.rule {
        MergeRule::SyncMin {
            policy: SyncPolicy::Approximate { emit_us, .. },
            ..
        } => emit_us,
        _ => None,
    }
}

/// This round's inputs of `m`, one per entry of `m.inputs` and in its order.
/// Every kind is built, because a sampled input's subscription callback still
/// runs on every message of its topic and is charged as interference on its
/// arrivals; only the triggering ones release the path ([`release_of`]). With
/// `cores` `None` (round 0) every input is as the timing level states it.
fn inputs_of(
    f: &Facts<'_>,
    m: &CallbackMerge,
    prev: &BTreeMap<String, Released>,
    cores: Option<&[CoreVerdicts]>,
    upstream: &Arrivals,
) -> Vec<Input> {
    m.inputs
        .iter()
        .map(|i| {
            let Some(cores) = cores.filter(|_| !i.publishers.is_empty()) else {
                // From outside the image, or round 0: the stated model, and
                // no latency known from outside.
                return Input {
                    streams: Ok(vec![i.source.clone()]),
                    stamps: Some(i.source.clone()),
                    arrivals: Some(i.source.clone()),
                    latency: (!i.publishers.is_empty())
                        .then_some(Premised::new(0, Evidence::Declared)),
                };
            };
            let mut stamps = Vec::new();
            let mut arrivals = Vec::new();
            let mut missing = Vec::new();
            let mut latency: Option<Premised> = None;
            for p in &i.publishers {
                // A merging publisher releases as its own merge says; any
                // other as its record states.
                let (release, cause) = match prev.get(&key(p)) {
                    Some(Released::Model { release, .. }) => (Some(release.clone()), None),
                    // A refused release is an arrival model whose times are
                    // refused: the refusal flows on through the merges, and
                    // no response time could bound it, so none is asked for.
                    Some(Released::Refused { refusals }) => {
                        let refused = refused_model(&key(p), refusals);
                        arrivals.push(refused.clone());
                        stamps.push(refused);
                        continue;
                    }
                    Some(Released::Missing { facts }) => {
                        (None, facts.iter().find_map(|a| a.cause.as_deref().cloned()))
                    }
                    None => (f.base_release(p), None),
                };
                let Some(release) = release else {
                    missing.push(
                        Absent::on(
                            i.topic.clone(),
                            &format!("a bounded release of its publisher `{}`", key(p)),
                            &format!("the release of `{}`", i.callback),
                        )
                        .because(cause),
                    );
                    continue;
                };
                let Some(r) = path_response(f, cores, p) else {
                    missing.push(
                        Absent::on(
                            i.topic.clone(),
                            &format!("a response time of `{}` within its deadline", key(p)),
                            &format!("the release jitter of `{}`", i.callback),
                        )
                        .because(cause_of(f, cores, upstream, p)),
                    );
                    continue;
                };
                // GitHub #6767 -- a deferred write waits in the session's
                // queue for the link to drain and its retry holder to send
                // it: the next hop's jitter grows by that residence too. Only
                // a write this image makes waits in its queue.
                let write =
                    f.ir.rir
                        .as_ref()
                        .and_then(|r| r.rmw_write.as_ref())
                        .filter(|_| writes_in_image(f.ir, p));
                let r = match deferral(write, cores) {
                    None => r,
                    Some(Ok(d)) => Premised::new(
                        r.us.saturating_add(d.us),
                        Evidence::weakest([r.evidence, d.evidence]).unwrap_or(Evidence::Declared),
                    ),
                    Some(Err(holder)) => {
                        missing.push(Absent::on(
                            i.topic.clone(),
                            &format!("a response time of the retry holder `{holder}`"),
                            &format!("the release jitter of `{}`", i.callback),
                        ));
                        continue;
                    }
                };
                if latency.is_none_or(|l| r.us > l.us) {
                    latency = Some(r);
                }
                arrivals.push(behind(&release, &i.topic, r));
                stamps.push(release);
            }
            if !missing.is_empty() {
                return Input {
                    streams: Err(missing),
                    stamps: None,
                    arrivals: None,
                    latency: None,
                };
            }
            Input {
                stamps: summed(&stamps, &i.topic),
                arrivals: summed(&arrivals, &i.topic),
                streams: Ok(arrivals),
                latency,
            }
        })
        .collect()
}

/// `m`'s release from this round's inputs. A synchronised merge
/// (`approximate`) matches on stamps, so its release is computed on the stamp
/// models and then moved onto arrivals: the inputs' largest latency and the
/// emission delay are added to its jitter, and its load is the arrivals.
/// Every other merge is released on arrivals; a timer path by its timer.
/// `all` is [`inputs_of`]'s answer; only the triggering inputs release.
fn release_of(m: &CallbackMerge, all: &[Input]) -> Released {
    if m.timer.is_some() {
        return m.release();
    }
    let (topics, inputs): (Vec<&String>, Vec<&Input>) = m
        .inputs
        .iter()
        .zip(all)
        .filter(|(i, _)| i.kind == InputKind::Triggering)
        .map(|(i, input)| (&i.topic, input))
        .unzip();
    let mut facts: Vec<Absent> = inputs
        .iter()
        .filter_map(|i| i.streams.as_ref().err())
        .flatten()
        .cloned()
        .collect();
    let (Some(arrivals), Some(stamps)) = (
        inputs
            .iter()
            .map(|i| i.arrivals.clone())
            .collect::<Option<Vec<_>>>(),
        inputs
            .iter()
            .map(|i| i.stamps.clone())
            .collect::<Option<Vec<_>>>(),
    ) else {
        return Released::Missing { facts };
    };
    let synchronised = inputs.len() > 1
        && matches!(
            m.rule,
            MergeRule::SyncMin {
                policy: SyncPolicy::Approximate { .. },
                ..
            }
        );
    if !synchronised {
        return release_model(&m.rule, &arrivals);
    }
    let release = match release_model(&m.rule, &stamps) {
        Released::Model { release, .. } => release,
        stop @ (Released::Missing { .. } | Released::Refused { .. }) => return stop,
    };
    let mut spread: Option<Premised> = None;
    for (i, topic) in inputs.iter().zip(topics) {
        match i.latency {
            Some(l) if spread.is_none_or(|s| l.us > s.us) => spread = Some(l),
            Some(_) => {}
            None => facts.push(Absent::on(
                topic.clone(),
                "its latency from stamp to arrival",
                &format!("the release jitter of `{}`", key(&m.callback)),
            )),
        }
    }
    let emit = emit_delay(m);
    if emit.is_none() {
        facts.push(Absent::of_merge(
            "the synchroniser's emission delay",
            format!("the release jitter of `{}`", key(&m.callback)),
        ));
    }
    let (Some(spread), Some(emit), Some(t), Some(j), true) = (
        spread,
        emit,
        release.period_us,
        release.jitter_us,
        facts.is_empty(),
    ) else {
        return Released::Missing { facts };
    };
    let us = j.us.saturating_add(spread.us).saturating_add(emit.us);
    let evidence = Evidence::weakest([j.evidence, spread.evidence, emit.evidence])
        .unwrap_or(Evidence::Declared);
    Released::Model {
        release: EventModel::periodic(release.source.clone(), t, Premised::new(us, evidence)),
        load: arrivals,
    }
}

/// One round: each merging path's release, and each input's subscription
/// callback's arrival streams, sampled ones included. With `cores` `None` it is round 0.
/// `upstream` is the arrivals `cores` was analysed with.
fn round(
    f: &Facts<'_>,
    prev: &BTreeMap<String, Released>,
    cores: Option<&[CoreVerdicts]>,
    upstream: &Arrivals,
) -> (Vec<(CallbackRef, Released)>, Arrivals) {
    let mut releases = Vec::new();
    let mut arrivals = Arrivals::new();
    for m in &f.ir.tir.merges {
        let inputs = inputs_of(f, m, prev, cores, upstream);
        for (i, input) in m.inputs.iter().zip(&inputs) {
            // A callback that carries several paths takes one topic: its
            // arrivals are the same from each.
            arrivals
                .entry(i.callback.clone())
                .or_insert_with(|| input.streams.clone());
        }
        releases.push((m.callback.clone(), release_of(m, &inputs)));
    }
    // GitHub #6814 -- a service client's response arrivals, from this
    // round's verdicts and its issuers' arrivals.
    if let Some(cores) = cores {
        let servers = server_arrivals(f, cores, &arrivals);
        let clients = client_arrivals(f, cores, &arrivals);
        arrivals.extend(servers);
        arrivals.extend(clients);
    }
    (releases, arrivals)
}

// GitHub #6814 (RFC-0150 S1.R7, the fixed-point half agreed on #6812).
/// Whether `r` is a service client's response whose arrivals the fixed point
/// derives: S1 leaves it unanalysable with its issuers named.
pub(crate) fn client_response_derived(r: &CallbackRecord) -> bool {
    r.kind == CallbackKind::ServiceClient
        && r.release == ReleaseKind::Unanalysable
        && r.source == ReleaseSource::Request
        && !r.inherited_from.is_empty()
}

// GitHub #7564 -- several arrival streams on one dispatch slot that takes
// one message per dispatch (a server's requests, a client's responses) are
// under-charged by the analysis today, and rlm does not prove that case yet:
// refused until it does.
/// Why more than one stream on a slot that takes one message per dispatch is
/// not bounded.
const SHARED_SLOT_GAP: &str = "one arrival stream at a time: several streams share its one \
     dispatch slot, which takes one message per dispatch, and the passes the queued messages \
     ahead of each one cost are not analysed yet";

/// `streams` as the arrivals of `callback`, refused when there is more than
/// one ([`SHARED_SLOT_GAP`]).
fn one_stream_only(callback: &str, streams: Vec<EventModel>, bounds: &str) -> ArrivalStreams {
    if streams.len() > 1 {
        Err(vec![Absent::on(
            callback.to_string(),
            SHARED_SLOT_GAP,
            bounds,
        )])
    } else {
        Ok(streams)
    }
}

/// Whether `r` is a service server whose request arrivals the fixed point
/// derives: S1 states no release for it (no `min_interarrival` or budget),
/// and every client of its service is in this image, so every request comes
/// from an issuer the image analyses. With a client in another image, S1's
/// answer stands.
fn server_requests_derived(f: &Facts<'_>, r: &CallbackRecord) -> bool {
    r.kind == CallbackKind::ServiceServer
        && r.release == ReleaseKind::Unanalysable
        && !r.service_peers.is_empty()
        && r.service_peers
            .iter()
            .all(|c| f.records.contains_key(c.as_str()))
}

/// The request streams `client`'s issuers send: one per stream of each
/// issuer, at its period and a jitter of its `J + R` plus `extra` (the
/// session's deferral on the request). `Err` names what is missing.
fn request_streams(
    f: &Facts<'_>,
    cores: &[CoreVerdicts],
    upstream: &Arrivals,
    client: &CallbackRecord,
    extra: Premised,
    bounds: &str,
) -> Result<Vec<(u64, Premised)>, Vec<Absent>> {
    let verdict = |c: &str| {
        cores
            .iter()
            .flat_map(|core| &core.verdicts)
            .find(|v| v.callback == c)
    };
    let weak = |a: Evidence, b: Evidence| Evidence::weakest([a, b]).unwrap_or(Evidence::Declared);
    let mut missing = Vec::new();
    let mut out = Vec::new();
    if client.inherited_from.is_empty() {
        missing.push(Absent::on(
            client.callback.clone(),
            "a path that issues its requests",
            bounds,
        ));
    }
    for i in &client.inherited_from {
        let own: Result<Vec<(u64, u64)>, String> = match upstream.get(i.as_str()) {
            Some(Ok(models)) => periods(models),
            Some(Err(m)) => Err(m.iter().map(describe).collect::<Vec<_>>().join("; ")),
            // A timer issuer's release carries the kernel tick, read through
            // the one helper; a sporadic one is released at its minimum
            // distance with no jitter of its own.
            None => match f.records.get(i.as_str()) {
                Some(rec) => match timer_model(i.as_str(), rec, &f.overheads) {
                    Some(model) => periods(std::slice::from_ref(&model)),
                    None => match (rec.release, rec.period_us) {
                        (ReleaseKind::Sporadic, Some(t)) => Ok(vec![(t, 0)]),
                        _ => Err(format!("`{i}` has no bounded release")),
                    },
                },
                None => Err(format!("`{i}` is not a callback of this image")),
            },
        };
        let own = match own {
            Ok(o) => o,
            Err(why) => {
                missing.push(Absent::on(
                    i.clone(),
                    &format!("a bounded release of the issuer `{i}` ({why})"),
                    bounds,
                ));
                continue;
            }
        };
        let Some(ri) = verdict(i).and_then(bounded_response) else {
            missing.push(
                Absent::on(
                    i.clone(),
                    &format!("a response time of the issuer `{i}` within its deadline"),
                    bounds,
                )
                .because(verdict(i).and_then(cause_of_verdict)),
            );
            continue;
        };
        let ev = weak(ri.evidence, extra.evidence);
        for (t, j) in own {
            out.push((
                t,
                Premised::new(j.saturating_add(ri.us).saturating_add(extra.us), ev),
            ));
        }
    }
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

/// Each derived server's request arrivals: one stream per request stream of
/// each of its clients ([`request_streams`]), all on the server's one
/// dispatch slot, so the analysis charges them as siblings of one queue
/// (a server takes one request per dispatch and never bursts).
fn server_arrivals(
    f: &Facts<'_>,
    cores: &[CoreVerdicts],
    upstream: &Arrivals,
) -> Vec<(String, ArrivalStreams)> {
    let write = f.ir.rir.as_ref().and_then(|r| r.rmw_write.as_ref());
    let mut out = Vec::new();
    for r in
        f.ir.tir
            .callback_records
            .iter()
            .filter(|r| server_requests_derived(f, r))
    {
        let server = r.callback.as_str();
        let bounds = format!("the request arrivals of `{server}`");
        let mut missing = Vec::new();
        let deferred = match deferral(write, cores) {
            None => Premised::new(0, Evidence::Declared),
            Some(Ok(d)) => d,
            Some(Err(holder)) => {
                missing.push(Absent::on(
                    server.to_string(),
                    &format!("a response time of the retry holder `{holder}`"),
                    &bounds,
                ));
                Premised::new(0, Evidence::Declared)
            }
        };
        let mut streams = Vec::new();
        for c in &r.service_peers {
            let client = f.records[c.as_str()];
            match request_streams(f, cores, upstream, client, deferred, &bounds) {
                Ok(s) => streams.extend(s.into_iter().map(|(t, j)| {
                    EventModel::periodic(server, Premised::new(t, Evidence::Declared), j)
                })),
                Err(m) => missing.extend(m),
            }
        }
        out.push((
            server.to_string(),
            if missing.is_empty() {
                one_stream_only(server, streams, &bounds)
            } else {
                Err(missing)
            },
        ));
    }
    out
}

/// Each service client response's arrivals: one stream per stream of each
/// issuer, at the issuer's period and a jitter of the issuer's
/// `J + R`, plus the server's `R` (the request and the reply are in-image
/// hops, whose delivery each response time already charges), plus the
/// session's deferral on each of the two writes when the board states one.
/// `Err` names what is missing: an issuer's bounded release or response, a
/// server's response, or a server in another image, whose response this
/// build does not analyse.
fn client_arrivals(
    f: &Facts<'_>,
    cores: &[CoreVerdicts],
    upstream: &Arrivals,
) -> Vec<(String, ArrivalStreams)> {
    let verdict = |c: &str| {
        cores
            .iter()
            .flat_map(|core| &core.verdicts)
            .find(|v| v.callback == c)
    };
    let weak = |a: Evidence, b: Evidence| Evidence::weakest([a, b]).unwrap_or(Evidence::Declared);
    let write = f.ir.rir.as_ref().and_then(|r| r.rmw_write.as_ref());
    let mut out = Vec::new();
    for r in
        f.ir.tir
            .callback_records
            .iter()
            .filter(|r| client_response_derived(r))
    {
        let client = r.callback.as_str();
        let mut missing: Vec<Absent> = Vec::new();
        // R of the server: the worst in-image server of the service.
        let mut server: Option<Premised> = None;
        if r.service_peers.is_empty() {
            missing.push(Absent::on(
                client.to_string(),
                "a server of its service",
                &format!("the response arrivals of `{client}`"),
            ));
        }
        for s in &r.service_peers {
            if !f.records.contains_key(s.as_str()) {
                missing.push(Absent::on(
                    s.clone(),
                    "a response time of the server, which runs in another image and is not \
                     analysed",
                    &format!("the response arrivals of `{client}`"),
                ));
                continue;
            }
            match verdict(s).and_then(bounded_response) {
                Some(p) => {
                    server = Some(match server {
                        Some(w) if w.us >= p.us => {
                            Premised::new(w.us, weak(w.evidence, p.evidence))
                        }
                        Some(w) => Premised::new(p.us, weak(w.evidence, p.evidence)),
                        None => p,
                    });
                }
                None => missing.push(
                    Absent::on(
                        s.clone(),
                        &format!("a response time of the server `{s}` within its deadline"),
                        &format!("the response arrivals of `{client}`"),
                    )
                    .because(verdict(s).and_then(cause_of_verdict)),
                ),
            }
        }
        // The session's deferral, once for the request and once for the
        // reply.
        let deferred = match deferral(write, cores) {
            None => Premised::new(0, Evidence::Declared),
            Some(Ok(d)) => d,
            Some(Err(holder)) => {
                missing.push(Absent::on(
                    client.to_string(),
                    &format!("a response time of the retry holder `{holder}`"),
                    &format!("the response arrivals of `{client}`"),
                ));
                Premised::new(0, Evidence::Declared)
            }
        };
        let mut streams = Vec::new();
        let bounds = format!("the response arrivals of `{client}`");
        match request_streams(f, cores, upstream, r, deferred, &bounds) {
            Err(m) => missing.extend(m),
            Ok(reqs) => {
                if let Some(rs) = server {
                    for (t, j) in reqs {
                        // The reply: the server's response, and the session's
                        // deferral on its write.
                        streams.push(EventModel::periodic(
                            client,
                            Premised::new(t, Evidence::Declared),
                            Premised::new(
                                j.us.saturating_add(rs.us).saturating_add(deferred.us),
                                weak(weak(j.evidence, rs.evidence), deferred.evidence),
                            ),
                        ));
                    }
                }
            }
        }
        out.push((
            client.to_string(),
            if missing.is_empty() {
                one_stream_only(
                    client,
                    streams,
                    &format!("the response arrivals of `{client}`"),
                )
            } else {
                Err(missing)
            },
        ));
    }
    out
}

/// The arrival streams a subscription callback is analysed with, each as a
/// period and a jitter. `Err` names what is missing.
fn periods(streams: &[EventModel]) -> Result<Vec<(u64, u64)>, String> {
    streams
        .iter()
        .map(|m| match (m.period_us, m.jitter_us, &m.d_min_us) {
            (Some(t), Some(j), _) if t.us > 0 => Ok((t.us, j.us)),
            (None, _, Fact::Known(d)) if d.us > 0 => Ok((d.us, 0)),
            (_, _, Fact::Absent(a)) => Err(describe(a)),
            // A load needs the minimum distance, a LOWER bound. Only a
            // longest gap is ever refused today (a request with no
            // longest-gap key): its minimum distance is the stated
            // `min_interarrival`, or absent, so the load stays analysable.
            // A refused minimum distance is no load bound either.
            (_, _, Fact::Refused { refusals }) => Err(refusals
                .iter()
                .map(|r| format!("{} on `{}`: {}", r.construct, r.origin, r.rule))
                .collect::<Vec<_>>()
                .join("; ")),
            _ => Err(format!(
                "`{}` may arrive twice at once: state its minimum inter-arrival time",
                m.source
            )),
        })
        .collect()
}

/// What separates a callback's id from the index of its extra stream, in the
/// records the analysis runs on; never in a verdict this pass returns.
const STREAM: &str = rta::STREAM;

/// The records the response-time analysis runs on this round: each
/// subscription callback's record replaced by one record per
/// arrival stream (one per publisher of its topic), or by an unanalysable
/// one when its arrivals have no bound.
///
/// A release derived later (a sampled subscription that inherits its
/// in-image publishers', which S1 leaves unanalysable) is resolved here:
/// each stream is a sporadic release at that stream's period and jitter, so
/// the analysis charges the sum of the streams, or it stays unanalysable
/// with what is missing, and is derived later no more.
fn records_for(base: &[CallbackRecord], arrivals: &Arrivals) -> Vec<CallbackRecord> {
    let mut out = Vec::with_capacity(base.len());
    // GitHub #6814 -- a server the fixed point derives has an arrivals entry
    // (only [`server_arrivals`] writes one for a server).
    let derived_server = |r: &CallbackRecord| {
        r.kind == CallbackKind::ServiceServer
            && r.release == ReleaseKind::Unanalysable
            && arrivals.contains_key(&r.callback)
    };
    for r in base {
        // GitHub #6812 -- the fixed point has run, so its verdict on a
        // release derived later is final: sporadic per stream, or a plain
        // unanalysable one.
        let source = if r.release_derived_later() || client_response_derived(r) || derived_server(r)
        {
            ReleaseSource::None
        } else {
            r.source
        };
        let unanalysable = |why: String| CallbackRecord {
            release: ReleaseKind::Unanalysable,
            source,
            reason: Some(format!("its arrivals have no bound: {why}")),
            period_us: None,
            jitter_us: None,
            ..r.clone()
        };
        let Some(a) = arrivals.get(&r.callback) else {
            // GitHub #6789: an inherited release states its publishers'
            // spacing only; their J + R reach it as arrivals, through a merge
            // of its node's paths. With none, its jitter is not known.
            out.push(if r.source == ReleaseSource::Publishers {
                unanalysable(
                    "no path of its node reads it, so its publishers' jitter and response \
                     times are not carried to it"
                        .to_string(),
                )
            } else {
                r.clone()
            });
            continue;
        };
        let streams = a
            .as_ref()
            .map_err(|m| m.iter().map(describe).collect::<Vec<_>>().join("; "))
            .and_then(|s| periods(s));
        match streams {
            Err(why) => out.push(unanalysable(why)),
            Ok(s) => {
                // GitHub #6764 -- the streams fill one queue together.
                let shared = u32::try_from(s.len()).ok().filter(|&n| n > 1);
                out.extend(s.into_iter().enumerate().map(|(k, (t, j))| {
                    let mut stream = CallbackRecord {
                        // Each stream after the first is its own task, so the
                        // analysis charges it as interference on the others; the
                        // verdicts are joined again under the callback's id.
                        callback: if k == 0 {
                            r.callback.clone()
                        } else {
                            format!("{}{STREAM}{k}", r.callback)
                        },
                        period_us: Some(t),
                        jitter_us: Some(j),
                        queue_shared_by: shared,
                        ..r.clone()
                    };
                    if r.release_derived_later() || client_response_derived(r) || derived_server(r)
                    {
                        // GitHub #6812 -- each publisher's stream is a sporadic
                        // release at its (T, J + R); GitHub #6814 -- each
                        // issuer's, for a client response.
                        stream.release = ReleaseKind::Sporadic;
                        stream.reason = None;
                    }
                    stream
                }))
            }
        }
    }
    out
}

/// How bad an outcome is, for picking a callback's verdict among its streams'.
fn severity(o: &Outcome) -> (u8, u64) {
    match o {
        Outcome::Meets { r_us } => (0, *r_us),
        Outcome::MeetsWeaklyHard { r_us, .. } => (1, *r_us),
        Outcome::Misses { r_us, .. } => (2, r_us.unwrap_or(u64::MAX)),
        Outcome::Unbounded { .. } => (3, 0),
        Outcome::Refused { .. } => (4, 0),
    }
}

/// One verdict per callback: a callback analysed as several streams keeps the
/// worst outcome and every gap and finding of any of them.
fn one_per_callback(cores: Vec<CoreVerdicts>) -> Vec<CoreVerdicts> {
    cores
        .into_iter()
        .map(|c| {
            let mut out: Vec<Verdict> = Vec::with_capacity(c.verdicts.len());
            for mut v in c.verdicts {
                if let Some(at) = v.callback.find(STREAM) {
                    v.callback.truncate(at);
                }
                match out.iter_mut().find(|o| o.callback == v.callback) {
                    None => out.push(v),
                    Some(o) => {
                        let worse = severity(&v.outcome) > severity(&o.outcome);
                        let mut gaps = std::mem::take(&mut o.gaps);
                        let mut findings = std::mem::take(&mut o.findings);
                        let mut runs = std::mem::take(&mut o.runs);
                        gaps.extend(v.gaps.iter().cloned());
                        findings.extend(v.findings.iter().cloned());
                        runs.extend(v.runs.iter().cloned());
                        let evidence = o.evidence.min(v.evidence);
                        if worse {
                            *o = v;
                        }
                        gaps.sort();
                        gaps.dedup();
                        findings.sort();
                        findings.dedup();
                        runs.sort();
                        runs.dedup();
                        o.gaps = gaps;
                        o.findings = findings;
                        o.runs = runs;
                        o.evidence = evidence;
                    }
                }
            }
            CoreVerdicts {
                core: c.core,
                verdicts: out,
                // The backend's verdicts name its own parts, never a stream.
                backend: c.backend,
            }
        })
        .collect()
}

/// S3.R7 on a sampled queue: the samples that may arrive between two reads of
/// the path against the queue's depth, as a finding on the verdict of each
/// callback that runs the path, or a gap when the path's longest gap is not
/// stated. The samples are counted on the input's settled arrivals, one stream
/// per publisher, so a publisher's response time widens them.
fn sampled_backlog(f: &Facts<'_>, arrivals: &Arrivals, fp: &mut FixedPoint) {
    for m in &f.ir.tir.merges {
        let Some(Released::Model { release, .. }) = fp.release_of(&m.callback).cloned() else {
            continue;
        };
        let runners: BTreeSet<String> = f.runners(&m.callback).into_iter().collect();
        for input in &m.inputs {
            let InputKind::Sampled {
                buffer: Buffer::Queue { depth },
            } = input.kind
            else {
                continue;
            };
            for v in fp
                .verdicts
                .iter_mut()
                .flat_map(|c| &mut c.verdicts)
                .filter(|v| runners.contains(&v.callback))
            {
                let id = v.callback.clone();
                let r = bounded_response(v).map_or(0, |p| p.us);
                let window = match &release.max_gap_us {
                    Fact::Known(g) => g.us.saturating_add(r),
                    // A refused gap has no window either. The verdict
                    // records it as this queue's gap; turning a refused
                    // time into a refused verdict comes with the first
                    // producer of one (#6712's request row).
                    Fact::Refused { refusals } => {
                        v.gaps.push(rta::Gap {
                            dim: "queue-depth",
                            reason: format!(
                                "`{id}` samples `{}` from a queue of depth {depth}, and the \
                                 longest gap between its reads is refused: {}",
                                input.topic,
                                refusals
                                    .iter()
                                    .map(|r| format!(
                                        "{} on `{}`: {}",
                                        r.construct, r.origin, r.rule
                                    ))
                                    .collect::<Vec<_>>()
                                    .join("; ")
                            ),
                        });
                        continue;
                    }
                    Fact::Absent(a) => {
                        v.gaps.push(rta::Gap {
                            dim: "queue-depth",
                            reason: format!(
                                "`{id}` samples `{}` from a queue of depth {depth}, and the \
                                 longest gap between its reads is not stated: {}",
                                input.topic,
                                describe(a)
                            ),
                        });
                        continue;
                    }
                };
                let streams = match arrivals.get(&input.callback) {
                    Some(Ok(s)) => periods(s),
                    Some(Err(m)) => Err(m.iter().map(describe).collect::<Vec<_>>().join("; ")),
                    None => periods(std::slice::from_ref(&input.source)),
                };
                let arriving = match streams {
                    // Each stream is periodic (`t`, `j`), or sporadic with its
                    // minimum inter-arrival time as `t` and no jitter.
                    Ok(s) => s
                        .iter()
                        .map(|&(t, j)| (window + j) / t + 1)
                        .fold(0u64, u64::saturating_add),
                    Err(why) => {
                        v.gaps.push(rta::Gap {
                            dim: "queue-depth",
                            reason: format!(
                                "`{}` is sampled from a queue of depth {depth} by `{id}`, and \
                                 its arrivals have no bound: {why}",
                                input.topic
                            ),
                        });
                        continue;
                    }
                };
                if arriving > u64::from(depth) {
                    v.findings.push(rta::Finding {
                        dim: "queue-depth",
                        reason: format!(
                            "up to {arriving} sample(s) of `{}` arrive between two reads of \
                             `{id}` ({window} µs apart at most) against a queue of depth \
                             {depth}: up to {} are overwritten unread",
                            input.topic,
                            arriving - u64::from(depth)
                        ),
                    });
                }
            }
        }
    }
}

// GitHub #6718.
/// The settled release of `callback`, for a guard hop it publishes on: the
/// worst over the merging paths it carries (the largest jitter, the shortest
/// period), since the hop does not say which of them publishes. A callback
/// that carries no merging path (a timer) keeps its record's release
/// ([`SettledRelease::Stated`]); one with a path whose release is missing, or
/// absent from the fixed point, has none ([`SettledRelease::Unbounded`],
/// naming why). A sporadic release
/// is taken at its least distance with no jitter, which is never sparser.
#[must_use]
pub fn settled_release(ir: &Ir, fp: Option<&FixedPoint>, callback: &str) -> SettledRelease {
    let Some(fp) = fp else {
        return SettledRelease::Stated;
    };
    let mut period: Option<u64> = None;
    let mut jitter: Option<u64> = None;
    for (_, path) in ir.tir.m1.carries.iter().filter(|(c, _)| c == callback) {
        let Some(m) = ir.tir.merges.iter().find(|m| &key(&m.callback) == path) else {
            continue;
        };
        let (t, j) = match fp.release_of(&m.callback) {
            // Every merge has a release in the last round; one without is a
            // broken invariant, and falling back to the record would charge
            // the round-0 jitter this function exists to replace.
            None => {
                return SettledRelease::Unbounded(format!(
                    "the fixed point gives `{path}` no release"
                ));
            }
            Some(Released::Missing { facts }) => {
                return SettledRelease::Unbounded(
                    facts.iter().map(describe).collect::<Vec<_>>().join("; "),
                );
            }
            // A guard hop reads any release with no bound as unbounded (as
            // `guard_hops` does a refused verdict); the reason keeps each
            // refusal and where it started.
            Some(Released::Refused { refusals }) => {
                return SettledRelease::Unbounded(
                    refusals
                        .iter()
                        .map(|r| format!("{} on `{}`: {}", r.construct, r.origin, r.rule))
                        .collect::<Vec<_>>()
                        .join("; "),
                );
            }
            Some(Released::Model { release, .. }) => {
                match (release.period_us, release.jitter_us, &release.d_min_us) {
                    (Some(t), Some(j), _) => (t.us, j.us),
                    (_, _, Fact::Known(d)) => (d.us, 0),
                    _ => {
                        return SettledRelease::Unbounded(format!(
                            "the release of `{path}` states no least distance between two of \
                         its jobs"
                        ));
                    }
                }
            }
        };
        period = Some(period.map_or(t, |p| p.min(t)));
        jitter = Some(jitter.map_or(j, |x| x.max(j)));
    }
    match jitter {
        None => SettledRelease::Stated,
        Some(jitter_us) => SettledRelease::Release {
            period_us: period,
            jitter_us,
        },
    }
}

// GitHub #6852 (RFC-0150 S7.R1, "Session drain").
/// Each level plan's session drain this round, by the plan's index in the
/// dispatch level: its response time, or why it has none. A plan whose drain
/// feeds no callback has no entry.
type Drains = BTreeMap<usize, Result<Premised, String>>;

// GitHub #6852.
/// Whether a callback of `kind` is released by a message that reaches the
/// image through an RMW session.
fn released_by_a_session(kind: CallbackKind) -> bool {
    matches!(
        kind,
        CallbackKind::Subscription
            | CallbackKind::ServiceServer
            | CallbackKind::ServiceClient
            | CallbackKind::ActionServer
            | CallbackKind::ActionClient
    )
}

// GitHub #6852.
/// The callbacks each plan's session drain feeds, by plan index; empty when a
/// task of the backend's own reads the sessions.
///
/// When the executor's boot worker reads them (or nobody states who does,
/// read so), a message for a callback of another level is taken off the
/// session by the drain at the front of the boot level's pass, and only then
/// can that level dispatch it. So the drain feeds every callback released by
/// a session's message (a sample, a request, a response, an action's) whose
/// node runs on a level other than the boot level, the least urgent
/// ([`rta::drain_response`]), except:
///
/// - a callback on the boot level itself: its message is in the session until
///   its own level's pass drains it, which is the pass it is dispatched in;
/// - a subscription whose every input is published inside the image: the
///   backend delivers a local sample inside the publish call, never through
///   the session (zenoh's `[[rmw.realtime.local]]`), and its release jitter
///   is already its publishers' `J + R`;
/// - a served callback, whose release is its server's budget, not its
///   message's arrival.
///
/// It also gives the plans whose boot worker drains at all: those with any
/// such callback on any level, the boot level's included. Each frame a
/// session delivers is one drain, whoever its message is for.
fn drain_fed(
    ir: &Ir,
    dir: &nros_rt_ir::Dir,
) -> (BTreeMap<usize, BTreeSet<String>>, BTreeSet<usize>) {
    let none = || (BTreeMap::new(), BTreeSet::new());
    let Some(rir) = ir.rir.as_ref() else {
        return none();
    };
    if rir.session_drive == Some(SessionDrive::Task) {
        return none();
    }
    let mut via_session: BTreeSet<&str> = BTreeSet::new();
    let mut local: BTreeSet<&str> = BTreeSet::new();
    for i in ir.tir.merges.iter().flat_map(|m| &m.inputs) {
        if i.publishers.is_empty() {
            via_session.insert(i.callback.as_str());
        } else {
            local.insert(i.callback.as_str());
        }
    }
    let mut out: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let mut drained = BTreeSet::new();
    for (pi, plan) in dir.levels.iter().enumerate() {
        let Some(boot) = plan.levels.iter().map(|l| l.index).max() else {
            continue;
        };
        for r in &ir.tir.callback_records {
            let off_boot = plan
                .levels
                .iter()
                .any(|l| l.index != boot && l.members.iter().any(|m| m.node == r.node));
            let on_plan = plan
                .levels
                .iter()
                .any(|l| l.members.iter().any(|m| m.node == r.node));
            let only_local =
                local.contains(r.callback.as_str()) && !via_session.contains(r.callback.as_str());
            let session_fed =
                released_by_a_session(r.kind) && r.release != ReleaseKind::Served && !only_local;
            if on_plan && session_fed {
                drained.insert(pi);
            }
            if off_boot && session_fed {
                out.entry(pi).or_default().insert(r.callback.clone());
            }
        }
    }
    (out, drained)
}

/// The callback a record of [`records_for`] stands for: its id without the
/// stream suffix.
fn base_id(callback: &str) -> &str {
    callback.find(STREAM).map_or(callback, |at| &callback[..at])
}

// GitHub #6852.
/// `records` with each fed callback released behind its plan's drain: its
/// release jitter grows by the drain's response time (`R⁻` is 0), like a
/// publisher's `J + R`; a drain with no bound leaves it unanalysable, naming
/// why.
fn behind_drains(
    mut records: Vec<CallbackRecord>,
    drains: &Drains,
    fed: &BTreeMap<usize, BTreeSet<String>>,
) -> Vec<CallbackRecord> {
    for r in &mut records {
        let Some(drain) = fed
            .iter()
            .find(|(_, f)| f.contains(base_id(&r.callback)))
            .and_then(|(pi, _)| drains.get(pi))
        else {
            continue;
        };
        if !matches!(r.release, ReleaseKind::Periodic | ReleaseKind::Sporadic) {
            continue;
        }
        // GitHub #6786: a record's own jitter is read through the one helper,
        // so an unstated tick-released jitter stays unknown, never 0.
        match (drain, rta::stated_jitter_us(r)) {
            (Ok(d), Some(j)) => r.jitter_us = Some(j.saturating_add(d.us)),
            (Ok(_), None) => {}
            (Err(why), _) => {
                r.release = ReleaseKind::Unanalysable;
                r.reason = Some(format!(
                    "its arrivals have no bound: its message waits for the boot level's session \
                     drain, which has no bound: {why}"
                ));
                r.period_us = None;
                r.jitter_us = None;
            }
        }
    }
    records
}

// GitHub #6852.
/// Each draining plan's session drain: its cost and the fact that states it,
/// and its least release distance, one release per link frame of any session
/// the executor drives ([`rta::drain_period_us`]). Counting releases by the
/// inputs a drain feeds would miss the frames no fed callback waits for
/// (the boot level's own messages, keepalives, declarations), each of which
/// is a drain too.
fn drain_loads(rir: &nros_rt_ir::Rir, drained: &BTreeSet<usize>) -> BTreeMap<usize, rta::Drain> {
    let (
        c,
        fact,
        period_us,
        period_unknown,
        link_callback,
        session_deadline_us,
        session_deadline_unrated,
        reconnect,
    ) = match &rir.session_drive {
        Some(SessionDrive::Caller {
            c,
            fact,
            sessions,
            link_callback,
            session_deadline_us,
            session_deadline_unrated,
            reconnect,
        }) => (
            c.clone(),
            fact.clone(),
            rta::drain_period_us(sessions),
            rta::drain_period_unknown(sessions),
            *link_callback,
            *session_deadline_us,
            session_deadline_unrated.clone(),
            reconnect.clone(),
        ),
        Some(SessionDrive::Task) => return BTreeMap::new(),
        None => (
            None,
            "the session drive cost the RMW's `[[rmw.realtime.rx]]` server names".to_string(),
            None,
            rta::drain_period_unknown(&[]),
            None,
            None,
            None,
            None,
        ),
    };
    drained
        .iter()
        .map(|pi| {
            (
                *pi,
                rta::Drain {
                    c: c.clone(),
                    fact: fact.clone(),
                    period_us,
                    period_unknown: period_unknown.clone(),
                    link_callback,
                    session_deadline_us,
                    session_deadline_unrated: session_deadline_unrated.clone(),
                    reconnect: reconnect.clone(),
                },
            )
        })
        .collect()
}

// GitHub #6852.
/// Each plan's drain response over `records` ([`drain_loads`]). A drain that
/// had no bound keeps none: the iteration only climbs.
fn drains_of(
    dir: &nros_rt_ir::Dir,
    rir: &nros_rt_ir::Rir,
    tir: &nros_rt_ir::Tir,
    records: &[CallbackRecord],
    drained: &BTreeSet<usize>,
    prev: &Drains,
) -> Drains {
    let mut out = Drains::new();
    for (pi, drain) in drain_loads(rir, drained) {
        if let Some(Err(why)) = prev.get(&pi) {
            out.insert(pi, Err(why.clone()));
            continue;
        }
        let Some(v) = rta::drain_response(
            &dir.levels[pi],
            records,
            rir.kernel_budget,
            rir.arrival_waits_a_pass,
            &rir.overheads,
            rir.cores.n_cores.unwrap_or(1),
            rir.rmw(),
            rir.executors.as_ref(),
            &tir.tail,
            &tir.reaction_hook,
            &drain,
        ) else {
            continue;
        };
        let bounded = bounded_response(&v)
            .ok_or_else(|| cause_of_verdict(&v).map(|c| c.reason).unwrap_or_default());
        out.insert(pi, bounded);
    }
    out
}

/// Iterate the arrivals and the response times of `ir` to their fixed point.
/// `None` when the dispatch or realized level was not built.
#[must_use]
pub fn iterate(ir: &Ir) -> Option<FixedPoint> {
    let (dir, rir) = (ir.dir.as_ref()?, ir.rir.as_ref()?);
    let f = Facts::new(ir);
    // GitHub #6852: the callbacks a session drain on the boot level feeds.
    let (fed, drained) = drain_fed(ir, dir);
    let records_of = |arrivals: &Arrivals, drains: &Drains| {
        behind_drains(
            records_for(&ir.tir.callback_records, arrivals),
            drains,
            &fed,
        )
    };
    let sensitivity_of = |arrivals: &Arrivals, drains: &Drains| {
        rta::sensitivity_levels_charged(
            &dir.levels,
            &records_of(arrivals, drains),
            rir.kernel_budget,
            rir.arrival_waits_a_pass,
            &rir.overheads,
            rir.cores.n_cores.unwrap_or(1),
            rir.rmw(),
            rir.executors.as_ref(),
            &ir.tir.tail,
            &ir.tir.reaction_hook,
            &drain_loads(rir, &drained),
        )
    };
    let analyse = |arrivals: &Arrivals, drains: &Drains| {
        let records = records_of(arrivals, drains);
        // GitHub #6852: each drain is load on its executor too, charged to
        // the boot level's callbacks and blocking the more urgent levels'.
        let loads = drain_loads(rir, &drained);
        let mut cores = one_per_callback(rta::analyse_levels_charged(
            &dir.levels,
            &records,
            rir.kernel_budget,
            rir.arrival_waits_a_pass,
            &rir.overheads,
            rir.cores.n_cores.unwrap_or(1),
            rir.rmw(),
            rir.executors.as_ref(),
            &ir.tir.tail,
            &ir.tir.reaction_hook,
            &loads,
        ));
        check_stated_rates(&f, &mut cores);
        inherit_refusals(&f, arrivals, &mut cores);
        cores
    };
    let next_drains = |arrivals: &Arrivals, drains: &Drains| {
        drains_of(
            dir,
            rir,
            &ir.tir,
            &records_of(arrivals, drains),
            &drained,
            drains,
        )
    };
    let as_map = |r: &[(CallbackRef, Released)]| -> BTreeMap<String, Released> {
        r.iter().map(|(c, rel)| (key(c), rel.clone())).collect()
    };
    // Round 0: every input as the timing level states it, and each drain
    // against those inputs.
    let (first, mut arrivals) = round(&f, &BTreeMap::new(), None, &Arrivals::new());
    let mut drains = next_drains(&arrivals, &Drains::new());
    let mut verdicts = analyse(&arrivals, &drains);
    let mut rounds = vec![Round { releases: first }];
    // GitHub #6814: a client response's arrivals need a round of verdicts.
    let mut settled = ir.tir.merges.is_empty()
        && fed.is_empty()
        && !ir
            .tir
            .callback_records
            .iter()
            .any(|r| client_response_derived(r) || server_requests_derived(&f, r));
    while !settled && rounds.len() < MAX_ROUNDS {
        let prev = &rounds.last().expect("round 0").releases;
        let (next, next_arrivals) = round(&f, &as_map(prev), Some(&verdicts), &arrivals);
        let moved_drains = next_drains(&next_arrivals, &drains);
        settled = &next == prev && next_arrivals == arrivals && moved_drains == drains;
        if !settled {
            verdicts = analyse(&next_arrivals, &moved_drains);
        }
        arrivals = next_arrivals;
        drains = moved_drains;
        rounds.push(Round { releases: next });
    }
    if !settled {
        // Unsettled: every release and arrival still moving is unbounded, and
        // analysed so.
        let cap = || {
            vec![Absent::of_merge(
                format!("arrivals that settle within {MAX_ROUNDS} rounds"),
                "the release jitter, which kept growing",
            )]
        };
        let last = rounds.len() - 1;
        let capped: Vec<(CallbackRef, Released)> = rounds[last - 1]
            .releases
            .iter()
            .zip(&rounds[last].releases)
            .map(|((c, a), (_, b))| {
                let r = if a == b {
                    b.clone()
                } else {
                    Released::Missing { facts: cap() }
                };
                (c.clone(), r)
            })
            .collect();
        let (_, again) = round(
            &f,
            &as_map(&rounds[last].releases),
            Some(&verdicts),
            &arrivals,
        );
        let again_drains = next_drains(&arrivals, &drains);
        arrivals = arrivals
            .into_iter()
            .map(|(cb, a)| {
                let moved = again.get(&cb) != Some(&a);
                (cb, if moved { Err(cap()) } else { a })
            })
            .collect();
        drains = drains
            .into_iter()
            .map(|(pi, d)| {
                let moved = again_drains.get(&pi) != Some(&d);
                let why = format!(
                    "its response did not settle within {MAX_ROUNDS} rounds: it kept growing"
                );
                (pi, if moved { Err(why) } else { d })
            })
            .collect();
        verdicts = analyse(&arrivals, &drains);
        rounds.push(Round { releases: capped });
    }
    let holds = |cb: &str| {
        verdicts.iter().flat_map(|c| &c.verdicts).any(|v| {
            v.callback == cb
                && matches!(
                    v.outcome,
                    rta::Outcome::Meets { .. } | rta::Outcome::MeetsWeaklyHard { .. }
                )
        })
    };
    let sensitivity = sensitivity_of(&arrivals, &drains)
        .into_iter()
        .map(|mut c| {
            c.rows.retain(|h| holds(&h.callback));
            c
        })
        .collect();
    let mut fp = FixedPoint {
        rounds,
        verdicts,
        settled,
        records: records_for(&ir.tir.callback_records, &arrivals),
        sensitivity,
    };
    sampled_backlog(&f, &arrivals, &mut fp);
    Some(fp)
}

/// A kernel whose timing profile states a `us` tick and nothing else.
/// The kernel tick the test fixtures' images state, µs: STATED, because a
/// timer's release outside rta has no bound on an unstated one (241's review
/// of #6793), and 0, a timer released exactly, so a test of other arithmetic
/// is not moved by it. A test of the tick states its own (`on_a_tick`), and a
/// test of an unstated one removes it (`without_a_tick`).
#[cfg(test)]
pub(crate) const FIXTURE_TICK_US: u64 = 0;

/// `ir` on a kernel whose timing profile states no tick.
#[cfg(test)]
pub(crate) fn without_a_tick(mut ir: Ir) -> Ir {
    if let Some(rir) = ir.rir.as_mut() {
        rir.overheads.tick = None;
    }
    ir
}

#[cfg(test)]
pub(crate) fn stated_tick(us: u64) -> Overheads {
    Overheads {
        tick: Some(rta::Term {
            us,
            evidence: rta::TermEvidence::Stated,
        }),
        ..Overheads::default()
    }
}

/// `Ok` when `model` is the release rta analyses the record `r` with on a
/// kernel with `overheads`: the same period and jitter, the tick included.
/// Every chain-path model of a timer's release is held to it. Defined only
/// on a stated tick: rta analyses a timer on an unstated one without it (and
/// reports the tick as its own gap), while the chain path has no model.
// GitHub #6786: a model built from the record's bare jitter fails it.
#[cfg(test)]
pub(crate) fn agrees_with_rta(
    r: &CallbackRecord,
    overheads: &Overheads,
    model: &EventModel,
) -> Result<(), String> {
    if r.tick_released() && overheads.tick.is_none() {
        return Err(format!(
            "`{}`: no tick stated, nothing to agree on",
            r.callback
        ));
    }
    let a = rta::analysed_release(r, overheads)
        .ok_or_else(|| format!("rta gives `{}` no release", r.callback))?;
    let got = (model.period_us.map(|p| p.us), model.jitter_us.map(|j| j.us));
    if got == (Some(a.period_us), Some(a.jitter_us)) {
        Ok(())
    } else {
        Err(format!(
            "`{}`: the model states (T, J) = {got:?}, rta analyses ({}, {})",
            r.callback, a.period_us, a.jitter_us
        ))
    }
}

#[cfg(test)]
mod tests;
