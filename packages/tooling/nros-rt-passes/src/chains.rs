//! Each event chain's input routes, bounded segment by segment.
//!
//! A route's steps are bounded on the arrivals and response times the fixed
//! point settled on, never on the timing level's first guess:
//!
//! - the source's longest gap starts the route: a source outside the image
//!   gives it by `min_rate` on its receiving subscription, a timer by its
//!   period plus jitter, any other path by its own release;
//! - a sampled hop waits at most one of its reader's release gaps (M2);
//! - a synchroniser waits for its set: the window, the inputs' largest
//!   latency from stamp to arrival, and the emission delay (M4); a
//!   `timeout_any` synchroniser waits at most its timeout (M5);
//! - each step adds its response time. A triggering hop is bounded by it only
//!   when the step's queue never overwrites an unread message (S3.R7).
//!
//! Hops inside one image add no transport term: the realized level charges
//! the RMW's delivery inside each response time, as the fixed point does. A
//! step with no verdict in this image is across a transport hop, which this
//! build does not analyse yet.

// RFC-0154 D4 and D5 (#6650); the seam with C2 is #6674, read through
// `FixedPoint::release_of` and its verdicts as 241 set out.

use std::collections::BTreeMap;

use nros_orchestration_ir::{
    callback_record::{CallbackRecord, ReleaseKind},
    evidence::Evidence,
    rta::{
        Arrival, CoreVerdicts, Gap as RtaGap, Outcome, Overheads, Verdict as RtaVerdict,
        WorkRelease, message_streams,
    },
    timing_profile::{FullBuffer, WriteSemantics},
};
use nros_rt_ir::{
    Ir,
    chain::{
        facts::SourceKind,
        verdict::{Gap, Judged, Refusal, RouteVerdict, Segment, Term, Verdict},
    },
    merge::{
        Absent, CallbackMerge, CallbackRef, EventModel, Fact, InputKind, MergeRule, Premised,
        Refused, Released, Route, SyncPolicy,
    },
};

use crate::fixed_point::{FixedPoint, MAX_ROUNDS, key, overheads_of, timer_model};

/// The image's facts the composition reads, indexed once.
struct Facts<'a> {
    ir: &'a Ir,
    fp: &'a FixedPoint,
    /// Path key to the callbacks that carry it.
    carriers: BTreeMap<String, Vec<String>>,
    records: BTreeMap<&'a str, &'a CallbackRecord>,
    merges: BTreeMap<String, &'a CallbackMerge>,
    verdicts: BTreeMap<&'a str, &'a RtaVerdict>,
    /// The kernel facts a timer's release is rounded by.
    overheads: Overheads,
    // GitHub #6767.
    /// What a write under the RMW's socket-writing lock does on the board.
    write: Option<&'a WriteSemantics>,
}

impl<'a> Facts<'a> {
    fn new(ir: &'a Ir, fp: &'a FixedPoint) -> Self {
        let mut carriers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (callback, path) in &ir.tir.m1.carries {
            carriers
                .entry(path.clone())
                .or_default()
                .push(callback.clone());
        }
        Self {
            ir,
            fp,
            overheads: overheads_of(ir),
            carriers,
            records: ir
                .tir
                .callback_records
                .iter()
                .map(|r| (r.callback.as_str(), r))
                .collect(),
            merges: ir
                .tir
                .merges
                .iter()
                .map(|m| (key(&m.callback), m))
                .collect(),
            verdicts: fp
                .verdicts
                .iter()
                .flat_map(|c: &CoreVerdicts| &c.verdicts)
                .map(|v| (v.callback.as_str(), v))
                .collect(),
            write: ir.rir.as_ref().and_then(|r| r.rmw_write.as_ref()),
        }
    }

    /// The callbacks that run `path`: those that carry it, else the record
    /// of that id (a timer path is its own callback).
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

    /// The path's release as the fixed point settled it: its merge's, else
    /// its record's (a timer, or a sporadic release with no longest gap).
    /// `Err` holds the refusal of a source that runs once.
    fn release(&self, path: &CallbackRef) -> Result<Released, Refusal> {
        if let Some(r) = self.fp.release_of(path) {
            return Ok(r.clone());
        }
        let k = key(path);
        let record = self
            .runners(path)
            .iter()
            .find_map(|c| self.records.get(c.as_str()).copied());
        let absent = || Absent::on(k.as_str(), "min_rate", "its longest gap");
        let Some(r) = record else {
            return Ok(Released::Missing {
                facts: vec![absent()],
            });
        };
        if r.release == ReleaseKind::OneShot {
            let row = SourceKind::Once.facts();
            return Err(Refusal {
                construct: format!("`{k}` runs once"),
                rule: row.why.to_string(),
            });
        }
        let model = timer_model(k.as_str(), r, &self.overheads).unwrap_or_else(|| {
            EventModel::sporadic(
                k.as_str(),
                Fact::Absent(Absent::on(k.as_str(), "max_rate", "its load on others")),
                Fact::Absent(absent()),
            )
        });
        Ok(Released::Model {
            release: model.clone(),
            load: vec![model],
        })
    }

    /// The response time of `path`: the longest of the callbacks that run
    /// it, or why it has none. An unbounded verdict names each fact it is
    /// missing, and each premise its analysis lists as unstated; a refused
    /// one carries its refusal, so the chain is refused too (GitHub #6711). A
    /// verdict that meets its deadline on an unstated premise (a tick, the
    /// backend's own work) is no bound either: its premises are the gaps, and
    /// its number is held back (RFC-0154 D1, ruled on #6710).
    fn response(&self, path: &CallbackRef) -> Result<Premised, Held> {
        let mut worst: Option<Premised> = None;
        let mut premises: Vec<Gap> = Vec::new();
        let mut seen = false;
        for c in self.runners(path) {
            let Some(v) = self.verdicts.get(c.as_str()) else {
                continue;
            };
            seen = true;
            let r = match &v.outcome {
                Outcome::Meets { r_us } | Outcome::MeetsWeaklyHard { r_us, .. } => *r_us,
                Outcome::Unbounded { missing } => {
                    let mut facts = Vec::new();
                    for g in missing.iter().chain(&v.gaps) {
                        let g = gap_fact(path, &c, g);
                        if !facts.contains(&g) {
                            facts.push(g);
                        }
                    }
                    return Err(Held::none(facts));
                }
                Outcome::Refused {
                    construct,
                    rule,
                    also_missing,
                } => {
                    let mut held = Held::refused(
                        Refusal {
                            construct: construct.clone(),
                            rule: (*rule).to_string(),
                        },
                        Gap::Step {
                            step: path.clone(),
                            why: format!("its response time is refused: {construct}"),
                        },
                    );
                    // GitHub #6820 -- the refusal first, then every fact the
                    // analysis also found unstated, so the reader's to-do
                    // list outlives the refusal.
                    for g in also_missing {
                        let g = gap_fact(path, &c, g);
                        if !held.gaps.contains(&g) {
                            held.gaps.push(g);
                        }
                    }
                    return Err(held);
                }
                Outcome::Misses { why, .. } => {
                    return Err(Held::none(vec![Gap::Step {
                        step: path.clone(),
                        why: why.clone(),
                    }]));
                }
            };
            // Every gap of a met verdict rests on an assumed value: each is
            // absent.
            for g in &v.gaps {
                let g = gap_fact(path, &c, g);
                if !premises.contains(&g) {
                    premises.push(g);
                }
            }
            let evidence = worst.map_or(v.evidence, |w| {
                Evidence::weakest([w.evidence, v.evidence]).unwrap_or(Evidence::Declared)
            });
            worst = Some(Premised::new(worst.map_or(r, |w| w.us.max(r)), evidence));
        }
        match worst {
            Some(p) if premises.is_empty() => Ok(p),
            Some(p) => Err(Held {
                gaps: premises,
                held: Some(p),
                refused: None,
            }),
            None if seen => unreachable!("a seen verdict gives a bound or a gap"),
            None if self.runners(path).is_empty() => Err(Held::none(vec![Gap::NotAnalysed {
                step: path.clone(),
                what: "the transport hop into it: it runs outside this image".to_string(),
            }])),
            // In the image, and on no level the analysis ran: the schedule
            // binds no callback group of its node.
            None => Err(Held::none(vec![Gap::Step {
                step: path.clone(),
                why: "no level of this image's schedule places it, so it has no response time"
                    .to_string(),
            }])),
        }
    }
}

/// A fact `callback`'s verdict names as missing or unstated, as a missing
/// fact on that callback: the fact by its kind, and the reason in what it
/// bounds.
fn gap_fact(path: &CallbackRef, callback: &str, g: &RtaGap) -> Gap {
    Gap::Fact(Absent::on(
        callback,
        &format!("the `{}` fact", g.dim),
        &format!("the response time of `{}` ({})", key(path), g.reason),
    ))
}

/// Why a response time is no bound, and the number its analysis gave when
/// it gave one on unstated premises.
struct Held {
    gaps: Vec<Gap>,
    held: Option<Premised>,
    /// The refusal of a response the analysis has no rule for: the route is
    /// refused, not unbounded.
    refused: Option<Refusal>,
}

impl Held {
    fn none(gaps: Vec<Gap>) -> Self {
        Self {
            gaps,
            held: None,
            refused: None,
        }
    }

    fn refused(r: Refusal, gap: Gap) -> Self {
        Self {
            gaps: vec![gap],
            held: None,
            refused: Some(r),
        }
    }

    /// One term per gap, named `name`: the first holds the number back, the
    /// rest hold 0, so the would-be bound counts it once.
    fn terms(self, name: &'static str) -> impl Iterator<Item = Term> {
        let held = self.held;
        self.gaps
            .into_iter()
            .enumerate()
            .map(move |(i, g)| match held {
                Some(p) if i == 0 => Term::held(name, g, p),
                Some(p) => Term::held(name, g, Premised::new(0, p.evidence)),
                None => Term::gap(name, g),
            })
    }
}

/// A fixed point's absent fact as a gap: the round cap's own fact is
/// [`Gap::Unsettled`], never a contract key to state.
fn gap_of(a: &Absent) -> Gap {
    if a.endpoint.is_none() && a.field == format!("arrivals that settle within {MAX_ROUNDS} rounds")
    {
        Gap::Unsettled
    } else {
        Gap::Fact(a.clone())
    }
}

/// `release`'s facts as gap terms named `name`, deduplicated.
fn missing_terms(name: &'static str, facts: &[Absent]) -> Vec<Term> {
    let mut out: Vec<Term> = Vec::new();
    for a in facts {
        let t = Term::gap(name, gap_of(a));
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// A longest gap as a term, or the refusal that keeps it from having one.
fn gap_term(name: &'static str, f: &Fact) -> Result<Term, Refusal> {
    match f {
        Fact::Known(p) => Ok(Term::known(name, *p)),
        Fact::Absent(a) => Ok(Term::gap(name, gap_of(a))),
        Fact::Refused { refusals } => Err(refusal_of(refusals)),
    }
}

/// Refused times as the route's refusal: each one's origin and construct,
/// and the rules that refuse them, in the order the fact keeps them
/// (sorted), so the output is deterministic.
fn refusal_of(refusals: &[Refused]) -> Refusal {
    let mut rules: Vec<&str> = Vec::new();
    for r in refusals {
        if !rules.contains(&r.rule.as_str()) {
            rules.push(&r.rule);
        }
    }
    Refusal {
        construct: refusals
            .iter()
            .map(|r| format!("{} on `{}`", r.construct, r.origin))
            .collect::<Vec<_>>()
            .join("; "),
        rule: rules.join("; "),
    }
}

/// The source's longest gap: the route's first term. A source outside the
/// image states it by `min_rate` on the subscription that receives it; an
/// in-image source by its own release, the longest of its publishers'.
// A fault-triggered or request source falls back to the path's own release,
// a term only when that release states a longest gap (ruling on #6710);
// classifying them by their D4 rows is #6712.
fn source_terms(f: &Facts<'_>, route: &Route) -> Result<Vec<Term>, Refusal> {
    let (Some(first), Some(hop)) = (route.steps.first(), route.hops.first()) else {
        return Ok(Vec::new());
    };
    let input = f
        .merges
        .get(&key(first))
        .and_then(|m| m.inputs.iter().find(|i| i.topic == hop.topic));
    let Some(input) = input else {
        return Ok(vec![Term::gap(
            "source-gap",
            Gap::NotAnalysed {
                step: first.clone(),
                what: format!("the source of `{}`", hop.topic),
            },
        )]);
    };
    if input.publishers.is_empty() {
        return Ok(vec![gap_term("source-gap", &input.source.max_gap_us)?]);
    }
    let mut worst: Option<Premised> = None;
    let mut gaps = Vec::new();
    // The worst gap is a maximum of upper bounds, so one refused publisher
    // refuses the source; every refusal is kept.
    let mut refused: Vec<Refused> = Vec::new();
    for p in &input.publishers {
        match f.release(p)? {
            Released::Model { release, .. } => match release.max_gap_us {
                Fact::Known(g) if worst.is_none_or(|w| g.us > w.us) => {
                    let e = worst.map_or(g.evidence, |w| {
                        Evidence::weakest([w.evidence, g.evidence]).unwrap_or(Evidence::Declared)
                    });
                    worst = Some(Premised::new(g.us, e));
                }
                Fact::Known(_) => {}
                Fact::Absent(a) => gaps.extend(missing_terms("source-gap", &[a])),
                Fact::Refused { refusals } => refused.extend(refusals),
            },
            Released::Missing { facts } => gaps.extend(missing_terms("source-gap", &facts)),
            Released::Refused { refusals } => refused.extend(refusals),
        }
    }
    if !refused.is_empty() {
        let Fact::Refused { refusals } = Fact::refused(refused) else {
            unreachable!("Fact::refused builds a refusal");
        };
        return Err(refusal_of(&refusals));
    }
    if !gaps.is_empty() {
        return Ok(gaps);
    }
    Ok(worst
        .map(|w| Term::known("source-gap", w))
        .into_iter()
        .collect())
}

/// The wait before `step` is released once the hop has delivered: one
/// release gap of a sampling reader, a synchroniser's wait for its set, a
/// `timeout_any` timeout, or nothing for a plain triggering hop. A release
/// the fixed point could not bound gives its facts instead.
fn wait_terms(f: &Facts<'_>, step: &CallbackRef, kind: InputKind) -> Result<Vec<Term>, Refusal> {
    let release = f.release(step)?;
    let release = match release {
        Released::Model { release, .. } => release,
        Released::Missing { facts } => return Ok(missing_terms("release", &facts)),
        Released::Refused { refusals } => return Err(refusal_of(&refusals)),
    };
    if let InputKind::Sampled { .. } = kind {
        return Ok(vec![gap_term("sampling", &release.max_gap_us)?]);
    }
    let Some(m) = f.merges.get(&key(step)) else {
        return Ok(Vec::new());
    };
    let triggering = m.inputs.iter().filter(|i| i.kind == InputKind::Triggering);
    match m.rule {
        MergeRule::SyncMin {
            policy: SyncPolicy::Approximate { window_us, emit_us },
            ..
        } if triggering.clone().count() > 1 => {
            // M4: W past the route's own message, then the other members'
            // arrival spread (L⁻ is 0, which only widens it), then D_emit.
            // The fixed point's release already refused an absent D_emit or
            // latency; these arms keep that refusal if it ever did not.
            let mut terms = vec![Term::known(
                "sync-window",
                Premised::new(window_us, Evidence::Declared),
            )];
            let mut spread: Option<Premised> = None;
            for i in triggering {
                if i.publishers.is_empty() {
                    terms.push(Term::gap(
                        "sync-spread",
                        Gap::Fact(Absent::on(
                            i.topic.clone(),
                            "its latency from stamp to arrival",
                            &format!("the wait for `{}`'s set", key(step)),
                        )),
                    ));
                }
                for p in &i.publishers {
                    match f.response(p) {
                        Ok(r) if spread.is_none_or(|s| r.us > s.us) => spread = Some(r),
                        Ok(_) => {}
                        Err(Held {
                            refused: Some(r), ..
                        }) => return Err(r),
                        Err(h) => terms.extend(h.terms("sync-spread")),
                    }
                }
            }
            if let Some(s) = spread {
                terms.push(Term::known("sync-spread", s));
            }
            terms.push(match emit_us {
                Some(e) => Term::known("sync-emit", e),
                None => Term::gap(
                    "sync-emit",
                    Gap::Fact(Absent::of_merge(
                        "the synchroniser's emission delay",
                        format!("the wait for `{}`'s set", key(step)),
                    )),
                ),
            });
            Ok(terms)
        }
        MergeRule::TimeoutAny { timeout_us } if triggering.count() > 1 => Ok(vec![Term::known(
            "timeout",
            Premised::new(timeout_us, Evidence::Declared),
        )]),
        _ => Ok(Vec::new()),
    }
}

/// Messages of one stream that can arrive within a window of `window_us`:
/// `⌈(Δ + J) / T⌉` for a periodic stream, and `⌈Δ / d_min⌉` for one with a
/// minimum distance, as the response-time analysis counts them. `Err` names the fact
/// that would bound it, or the refusal of a minimum distance no fact can
/// give: the count needs the LOWER bound, and without one no window has a
/// bounded count.
fn eta(stream: &EventModel, window_us: u64) -> Result<u64, Result<Gap, Refusal>> {
    match (stream.period_us, stream.jitter_us) {
        (Some(t), Some(j)) => Ok(window_us.saturating_add(j.us).div_ceil(t.us.max(1)).max(1)),
        _ => match &stream.d_min_us {
            Fact::Known(d) if d.us > 0 => Ok(window_us.div_ceil(d.us).max(1)),
            Fact::Known(_) => Err(Ok(Gap::Fact(Absent::on(
                stream.source.clone(),
                "max_rate",
                "the burst a queue must hold: its messages may coincide",
            )))),
            Fact::Absent(a) => Err(Ok(gap_of(a))),
            Fact::Refused { refusals } => Err(Err(refusal_of(refusals))),
        },
    }
}

/// S3.R7 on a triggering hop: the subscription that takes `topic` into
/// `step` never overwrites a message it has not taken iff the messages that
/// can arrive within its response time fit its KEEP_LAST depth. Only then is
/// the hop bounded by the step's response time. `None` when it holds; else
/// the term that says why the hop is not bounded, or the refusal of an
/// arrival count no fact can give. The arrivals are its
/// publishers' settled releases moved by their response times, or the
/// subscription's own facts for a source outside the image.
fn queue_term(f: &Facts<'_>, step: &CallbackRef, topic: &str) -> Option<Result<Term, Refusal>> {
    let m = f.merges.get(&key(step))?;
    let input = m
        .inputs
        .iter()
        .find(|i| i.topic == topic && i.kind == InputKind::Triggering)?;
    let endpoint = input.callback.clone();
    let gap = |g: Gap| Some(Ok(Term::gap("queue", g)));
    let stop = |e: Result<Gap, Refusal>| match e {
        Ok(g) => Some(Ok(Term::gap("queue", g))),
        Err(r) => Some(Err(r)),
    };
    // The queue analysis's own verdict, when it judged this queue.
    if let Some(v) = f.verdicts.get(endpoint.as_str())
        && let Some(over) = v.findings.iter().find(|x| x.dim == "queue-depth")
    {
        return gap(Gap::Overwrite {
            step: step.clone(),
            endpoint,
            why: over.reason.clone(),
        });
    }
    let Some(depth) = input.queue_depth else {
        return gap(Gap::Fact(Absent::on(
            endpoint,
            "qos.depth",
            "whether a burst overwrites a message on the hop before it is taken",
        )));
    };
    let r = match f.verdicts.get(endpoint.as_str())?.outcome {
        Outcome::Meets { r_us } | Outcome::MeetsWeaklyHard { r_us, .. } => r_us,
        // Its own response gap is reported as the step's.
        _ => return None,
    };
    let mut backlog: u64 = 0;
    if input.publishers.is_empty() {
        match eta(&input.source, r) {
            Ok(n) => backlog = n,
            Err(e) => return stop(e),
        }
    }
    for p in &input.publishers {
        // A publisher with no bounded release or response is reported on its
        // own segment, or as the source.
        let arrivals = publications(f, p, topic)?;
        match eta(&arrivals, r) {
            Ok(n) => backlog = backlog.saturating_add(n),
            Err(e) => return stop(e),
        }
    }
    (backlog > u64::from(depth)).then(|| {
        Ok(Term::gap(
            "queue",
            Gap::Overwrite {
                step: step.clone(),
                endpoint,
                why: format!(
                    "up to {backlog} message(s) arrive within its response time of {r} µs \
                     against a KEEP_LAST depth of {depth}"
                ),
            },
        ))
    })
}

/// The messages `p` publishes on `topic`: its settled release moved by its
/// response time. `None` when either has no bound.
fn publications(f: &Facts<'_>, p: &CallbackRef, topic: &str) -> Option<EventModel> {
    let release = match f.release(p) {
        Ok(Released::Model { release, .. }) => release,
        _ => return None,
    };
    let rp = f.response(p).ok()?;
    Some(match (release.period_us, release.jitter_us) {
        (Some(t), Some(j)) => EventModel::periodic(
            topic,
            t,
            Premised::new(j.us.saturating_add(rp.us), j.evidence),
        ),
        _ => EventModel {
            d_min_us: match &release.d_min_us {
                Fact::Known(d) => {
                    Fact::Known(Premised::new(d.us.saturating_sub(rp.us), d.evidence))
                }
                // No minimum distance stays none: absent or refused.
                other @ (Fact::Absent(_) | Fact::Refused { .. }) => other.clone(),
            },
            ..release.clone()
        },
    })
}

// GitHub #6767 (142's review).
/// The writes `stream` makes within a window of `window_us`, the window's
/// both ends included: `⌊(Δ + J) / T⌋ + 1` for a periodic stream, `⌊Δ / d⌋
/// + 1` for one with a least spacing `d > 0`. `None` when it states neither.
fn writes_within(stream: &EventModel, window_us: u64) -> Option<u64> {
    match (stream.period_us, stream.jitter_us) {
        (Some(t), Some(j)) => Some(
            Arrival {
                period_us: t.us.max(1),
                jitter_us: j.us,
            }
            .released_by(window_us),
        ),
        _ => match &stream.d_min_us {
            Fact::Known(d) if d.us > 0 => Some(window_us / d.us + 1),
            _ => None,
        },
    }
}

// GitHub #6767 (142's review).
/// The writes the backend's own tasks make through the session within a
/// window of `window_us`, both ends included. Not knowing which parts send,
/// every part counts as one write a release: a periodic one (zenoh's lease
/// and keep-alive) at its period; a per-message one (zenoh-pico answers a
/// PUT request with a final response) once per message of each
/// message-driven callback in `records`. `Err` names a part that could write
/// at no stated rate.
fn backend_writes(
    tasks: &[nros_orchestration_ir::rta::BackendTaskFact],
    records: &[CallbackRecord],
    window_us: u64,
) -> Result<u64, String> {
    let mut writes: u64 = 0;
    for t in tasks {
        for part in &t.work {
            let what = || format!("backend task `{}`'s `{}` work", t.name, part.name);
            match &part.release {
                WorkRelease::Periodic { period_us } => {
                    let a = Arrival {
                        period_us: (*period_us).max(1),
                        jitter_us: 0,
                    };
                    writes = writes.saturating_add(a.released_by(window_us));
                }
                WorkRelease::PerMessage => {
                    let streams = message_streams(records).map_err(|why| {
                        format!("{}, which writes once per message: {why}", what())
                    })?;
                    for (_, a) in streams {
                        writes = writes.saturating_add(a.released_by(window_us));
                    }
                }
                WorkRelease::Unstated { why } => {
                    return Err(format!(
                        "{}, which can write at no stated rate: {why}",
                        what()
                    ));
                }
            }
        }
    }
    Ok(writes)
}

// GitHub #6767 -- RFC-0151 D18, RFC-0150 S7.R9.
// The contract states a chain's loss in time (`max_outage` on its last
// subscriber, play_launch's `outage-tightness`) since v0.3.48, never as a
// drop count, so the refusal names that, not a `drop` key.
const DROPPED_RULE: &str = "a lost message is a latency without a bound: the backend may drop \
     this write, and losses are bounded only by a link's stated `loss` held to the chain's last \
     subscriber's `max_outage`, which this analysis does not compose";

/// The hop out of `from` is written under the RMW's socket-writing lock.
/// With a `dropped` write it can lose the message: refused. With a
/// `deferred` one, the message waits in the session's deferral queue until
/// the link drains (`deferral_us`, a stated assumption) and the retry
/// holder sends it: the hop's term is that residence,
/// `deferral_us + R(retry holder)`. The queue must hold every write the
/// session makes within it, else a write finds it full and is dropped:
/// refused too. Every write the image makes counts, one per (path, topic),
/// and so does every part of the backend's tasks ([`backend_writes`]), each
/// over the closed window. `None` when the board states no write.
fn write_term(f: &Facts<'_>, from: &CallbackRef, topic: &str) -> Option<Result<Term, Refusal>> {
    let w = f.write?;
    let dropped = |why: String| {
        Some(Err(Refusal {
            construct: format!("the message on `{topic}` from `{}` {why}", key(from)),
            rule: DROPPED_RULE.to_string(),
        }))
    };
    if w.full_buffer == FullBuffer::Dropped {
        return dropped(
            "is lost when the socket's buffer is full (`full_buffer = \"dropped\"`)".to_string(),
        );
    }
    let (Some(deferral), Some(queue), Some(holder)) = (w.deferral_us, w.queue, &w.retry_holder)
    else {
        return None;
    };
    let residence = match crate::fixed_point::deferral(Some(w), &f.fp.verdicts) {
        Some(Ok(d)) => d.us,
        _ => {
            return dropped(format!(
                "waits in the deferral queue for its retry holder `{holder}`, whose response \
                 has no bound, so the queue's residence has none"
            ));
        }
    };
    let retry = residence - deferral;
    // One deferral queue serves one session. Every publisher in this image
    // writes through the backend's one session today; a second session
    // would need the fact that says which publisher uses which.
    // GitHub #6767 (142's review): every write the image makes counts, one
    // per (path, topic): a path that publishes on k topics writes k times
    // a release. Each is counted over the closed window [0, residence], as
    // rta counts releases (`Arrival::released_by`): a write released at
    // exactly k·T is still in the queue.
    let mut writes: u64 = 0;
    for w in
        f.ir.tir
            .writes
            .iter()
            .filter(|w| crate::fixed_point::writes_in_image(f.ir, &w.path))
    {
        let Some(n) = publications(f, &w.path, &w.topic).and_then(|a| writes_within(&a, residence))
        else {
            return dropped(format!(
                "shares the deferral queue with `{}` on `{}`, whose writes have no least \
                 spacing",
                key(&w.path),
                w.topic
            ));
        };
        writes = writes.saturating_add(n);
    }
    let tasks = f.ir.rir.as_ref().and_then(|r| r.rmw_tasks.as_deref());
    match backend_writes(tasks.unwrap_or_default(), &f.fp.records, residence) {
        Ok(n) => writes = writes.saturating_add(n),
        Err(why) => return dropped(format!("shares the deferral queue with {why}")),
    }
    if writes > u64::from(queue) {
        return dropped(format!(
            "can find the session's deferral queue full: up to {writes} write(s) within its \
             residence of {residence} µs (`deferral_us` {deferral} + the retry holder \
             `{holder}`'s {retry}) against `queue = {queue}`"
        ));
    }
    Some(Ok(Term::known(
        "deferral",
        Premised::new(residence, w.evidence.min(Evidence::Declared)),
    )))
}

/// Every route of `ir`'s timing level, bounded on `fp`, in route order.
#[must_use]
pub fn compose(ir: &Ir, fp: &FixedPoint) -> Vec<RouteVerdict> {
    let f = Facts::new(ir, fp);
    ir.tir
        .routes
        .iter()
        .map(|route| compose_route(&f, route))
        .collect()
}

fn compose_route(f: &Facts<'_>, route: &Route) -> RouteVerdict {
    let mut segments = Vec::with_capacity(route.steps.len());
    let mut refusal = None;
    let mut refuse = |r: Refusal| {
        refusal.get_or_insert(r);
    };
    for (i, (step, hop)) in route.steps.iter().zip(&route.hops).enumerate() {
        let mut terms = Vec::new();
        if f.runners(step).is_empty() && !f.merges.contains_key(&key(step)) {
            // Nothing in this image runs it: the hop into it leaves the image.
            terms.push(Term::gap(
                "response",
                Gap::NotAnalysed {
                    step: step.clone(),
                    what: "the transport hop into it: it runs outside this image".to_string(),
                },
            ));
            segments.push(Segment {
                step: step.clone(),
                hop: hop.clone(),
                terms,
            });
            continue;
        }
        if i == 0 {
            match source_terms(f, route) {
                Ok(t) => terms.extend(t),
                Err(r) => refuse(r),
            }
        }
        // GitHub #6767 -- a hop written in this image passes the RMW's
        // socket write.
        if i > 0 {
            let from = &route.steps[i - 1];
            if crate::fixed_point::writes_in_image(f.ir, from) {
                match write_term(f, from, &hop.topic) {
                    Some(Ok(t)) => terms.push(t),
                    Some(Err(r)) => refuse(r),
                    None => {}
                }
            }
        }
        if hop.kind == InputKind::Triggering {
            match queue_term(f, step, &hop.topic) {
                Some(Ok(q)) => terms.push(q),
                Some(Err(r)) => refuse(r),
                None => {}
            }
        }
        match wait_terms(f, step, hop.kind) {
            Ok(t) => terms.extend(t),
            Err(r) => refuse(r),
        }
        match f.response(step) {
            Ok(r) => terms.push(Term::known("response", r)),
            Err(mut h) => {
                if let Some(r) = h.refused.take() {
                    refuse(r);
                }
                terms.extend(h.terms("response"));
            }
        }
        segments.push(Segment {
            step: step.clone(),
            hop: hop.clone(),
            terms,
        });
    }
    RouteVerdict::new(
        route.chain.clone(),
        route.input_route_index,
        segments,
        refusal,
        route.max_latency_us,
    )
    .with_miss(route.miss)
}

/// The route as the report prints it: its input topic, then each step.
fn spelled(r: &RouteVerdict) -> String {
    let mut out = String::new();
    for (i, s) in r.segments.iter().enumerate() {
        if i == 0 {
            out.push_str(&s.hop.topic);
        } else {
            out.push_str(&format!(" -> {}", s.hop.topic));
        }
        out.push_str(&format!(" -> {}", key(&s.step)));
    }
    out
}

/// A gap that is not a missing fact, in the words of the report.
fn not_bounded(g: &Gap) -> Option<String> {
    Some(match g {
        Gap::Fact(_) => return None,
        Gap::Unsettled => {
            format!("the arrivals and response times did not settle within {MAX_ROUNDS} rounds")
        }
        Gap::Step { step, why } => format!("`{}` has no response bound: {why}", key(step)),
        Gap::Overwrite { endpoint, why, .. } => {
            format!("the queue of `{endpoint}` can overwrite an unread message: {why}")
        }
        Gap::NotAnalysed { step, what } => {
            format!("not analysed yet at `{}`: {what}", key(step))
        }
    })
}

/// Each term of a bounded route, for the report.
fn terms_spelled(r: &RouteVerdict) -> String {
    r.segments
        .iter()
        .map(|s| {
            let terms = s
                .terms
                .iter()
                .filter_map(|t| {
                    t.value
                        .as_ref()
                        .ok()
                        .map(|p| format!("{} {} µs", t.name, p.us))
                })
                .collect::<Vec<_>>()
                .join(" + ");
            format!("`{}`: {terms}", key(&s.step))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The findings for `routes`: an unbounded route names every missing fact
/// and every term not bounded for another reason; an unanalysable one its
/// construct; a bounded one above its chain's `max_latency` its terms.
pub fn report(routes: &[RouteVerdict], findings: &mut Vec<nros_rt_ir::Finding>) {
    use nros_rt_ir::{Diag, Finding};
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    // Each missing fact and the chains it blocks, so a fact on a callback
    // several chains share is named with all of them.
    let mut blocks: BTreeMap<&Absent, Vec<&str>> = BTreeMap::new();
    for r in routes {
        *count.entry(r.chain.as_str()).or_default() += 1;
        for a in r.missing() {
            let chains = blocks.entry(a).or_default();
            if !chains.contains(&r.chain.as_str()) {
                chains.push(r.chain.as_str());
            }
        }
    }
    for r in routes {
        let of = format!(
            "route {} of {}: {}",
            r.input_route_index + 1,
            count[r.chain.as_str()],
            spelled(r)
        );
        match &r.verdict {
            Verdict::Unbounded { gaps, would_be } => {
                let mut parts = vec![of];
                if let Some(b) = would_be {
                    parts.push(format!(
                        "it would be bounded at {} µs once the missing facts are stated",
                        b.us
                    ));
                }
                for a in r.missing() {
                    let others: Vec<String> = blocks[a]
                        .iter()
                        .filter(|c| **c != r.chain)
                        .map(|c| format!("`{c}`"))
                        .collect();
                    let also = if others.is_empty() {
                        String::new()
                    } else {
                        format!(" (it also blocks {})", others.join(", "))
                    };
                    parts.push(format!(
                        "missing: {}{also}",
                        crate::fixed_point::describe(a)
                    ));
                }
                let mut seen = Vec::new();
                for (_, g) in gaps {
                    if let Some(s) = not_bounded(g)
                        && !seen.contains(&s)
                    {
                        parts.push(format!("not bounded: {s}"));
                        seen.push(s);
                    }
                }
                findings.push(Finding {
                    diag: Diag::RtChainUnbounded,
                    subject: r.chain.clone(),
                    message: format!(
                        "event chain `{}` has no bound: {}",
                        r.chain,
                        parts.join("; ")
                    ),
                    help: None,
                });
            }
            Verdict::Unanalysable(Refusal { construct, rule }) => findings.push(Finding {
                diag: Diag::RtChainUnanalysable,
                subject: r.chain.clone(),
                message: format!(
                    "event chain `{}` cannot be bounded: {of}; {construct}: {rule}",
                    r.chain
                ),
                help: None,
            }),
            Verdict::Bounded { bound } => {
                if let Judged::Misses { max_latency_us } = r.judged() {
                    // GitHub #6329: a tolerated miss is not shown either.
                    let tolerance = match &r.miss {
                        Some(m) if m.permits_a_miss() => format!(
                            "; its `miss` requirement permits {}, and how many of a chain's \
                             jobs miss in a window is not analysed, so every job is taken to \
                             miss",
                            m.spelled()
                        ),
                        _ => String::new(),
                    };
                    findings.push(Finding {
                        diag: Diag::RtChainMisses,
                        subject: r.chain.clone(),
                        message: format!(
                            "event chain `{}` is bounded at {} µs, its reaction time and data \
                             age alike, above its max_latency of {max_latency_us} µs: {of}; \
                             {}{tolerance}",
                            r.chain,
                            bound.us,
                            terms_spelled(r)
                        ),
                        help: None,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
