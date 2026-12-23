//! Merges and routes on the timing level: how a callback with several inputs
//! is released, and the input routes a chain is analysed along.
//!
//! A callback's inputs each carry an [`EventModel`], the arrival model of what
//! reaches it, and the callback carries a [`MergeRule`] read from its
//! contract. [`release_model`] turns the triggering inputs' models into the
//! callback's own release model. A sampled input does not release its reader:
//! it feeds the reader's routes and the age along them, not the release.
//!
//! Times are integer microseconds, as in `rta`. A periodic model follows the
//! response-time analysis convention: event `k` happens in
//! `[k·T, k·T + J]`, so two events are at least `T − J` apart (zero when
//! `J ≥ T`) and at most `T + J`.
//!
//! [`release_model`] is pure and total, and monotone in jitter: raising any
//! input's jitter never yields a tighter model (see [`Released::leq`]). The
//! response-time fixed point relies on that to converge.

// RFC-0154 D3 (M1-M6) and D4; the seam with the realized-level fixed point
// (#6649) is agreed in #6648 comment 7693790227. The analysis passes that
// fill these types are C1 (#6648); the fixed point that calls
// `release_model` every round is C2 (#6649).

use nros_orchestration_ir::evidence::Evidence;
use serde::Serialize;

/// A known time and how it was obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Premised {
    /// The time, µs.
    pub us: u64,
    /// The weakest evidence it rests on.
    pub evidence: Evidence,
}

impl Premised {
    /// `us`, with `evidence`.
    #[must_use]
    pub fn new(us: u64, evidence: Evidence) -> Self {
        Self { us, evidence }
    }
}

/// A fact the analysis needs and nobody states: what the missing-fact report
/// lists, in the user's vocabulary.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Absent {
    /// The endpoint or topic that would state it; `None` when it is a fact
    /// about the merge itself (its synchroniser's settings, its inputs'
    /// clocks).
    pub endpoint: Option<String>,
    /// The contract key to state, or the fact to establish.
    pub field: String,
    /// What it would bound.
    pub bounds: String,
    /// The callback whose own verdict leaves the fact unknown, when it is
    /// one: a publisher with no bounded response, or the first such callback
    /// upstream of it. `None` when the fact is simply unstated.
    #[serde(skip_serializing_if = "Option::is_none")]
    // Boxed: an `Absent` sits inside every `Fact`, and most carry none.
    pub cause: Option<Box<Cause>>,
}

// GitHub #6705.
/// The root cause of an [`Absent`] fact: a callback the analysis gave no
/// bound, its gaps' dimensions and its own reason.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Cause {
    /// The callback, as its verdict names it.
    pub callback: String,
    /// The dimensions of the gaps that refused its verdict (`rmw-lock-io`,
    /// ...), sorted; empty when none did (it is not shown to meet its deadline, say).
    pub gaps: Vec<String>,
    /// Why its verdict has no bound.
    pub reason: String,
}

impl Absent {
    /// `field` on `endpoint` would bound `bounds`.
    #[must_use]
    pub fn on(endpoint: impl Into<String>, field: &str, bounds: &str) -> Self {
        Self {
            endpoint: Some(endpoint.into()),
            field: field.to_string(),
            bounds: bounds.to_string(),
            cause: None,
        }
    }

    /// A fact about the merge itself.
    #[must_use]
    pub fn of_merge(field: impl Into<String>, bounds: impl Into<String>) -> Self {
        Self {
            endpoint: None,
            field: field.into(),
            bounds: bounds.into(),
            cause: None,
        }
    }

    /// The same fact, with the callback whose verdict leaves it unknown.
    #[must_use]
    pub fn because(mut self, cause: Option<Cause>) -> Self {
        self.cause = cause.map(Box::new);
        self
    }
}

/// Why a time has no bound that any stated fact could give: the analysis
/// has no rule for what is stated, or no key exists to state what it
/// needs. It stays a refusal downstream: a merge never turns it into a
/// missing fact.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Refused {
    /// The entity it comes from (an input's endpoint ref), so a route
    /// downstream names where the refusal started.
    pub origin: String,
    /// What is refused, in the user's words.
    pub construct: String,
    /// The rule that refuses it.
    pub rule: String,
}

impl Refused {
    /// `construct` at `origin`, refused by `rule`.
    #[must_use]
    pub fn new(
        origin: impl Into<String>,
        construct: impl Into<String>,
        rule: impl Into<String>,
    ) -> Self {
        Self {
            origin: origin.into(),
            construct: construct.into(),
            rule: rule.into(),
        }
    }
}

/// One time of an event model: known with its evidence, absent with the
/// fact that would state it, or refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fact {
    /// Known.
    Known(Premised),
    /// Nobody states it.
    Absent(Absent),
    /// No statement could give it: every refusal that reaches it, sorted
    /// and without repeats.
    Refused {
        /// The refusals.
        refusals: Vec<Refused>,
    },
}

impl Fact {
    /// The time, when known.
    #[must_use]
    pub fn known(&self) -> Option<Premised> {
        match self {
            Fact::Known(p) => Some(*p),
            Fact::Absent(_) | Fact::Refused { .. } => None,
        }
    }

    /// A time refused by `refusals`, sorted and without repeats.
    #[must_use]
    pub fn refused(refusals: impl IntoIterator<Item = Refused>) -> Self {
        let mut refusals: Vec<Refused> = refusals.into_iter().collect();
        refusals.sort();
        refusals.dedup();
        Fact::Refused { refusals }
    }

    /// The looseness order: a known time, then an absent one, then a
    /// refused one. Where upper bounds meet in a maximum (a route source's
    /// worst publisher gap), a refusal dominates an absence, which dominates
    /// a known time; a combinator over a minimum or a lower bound states its
    /// own rule (see [`shortest_gap`]).
    fn rank(&self) -> u8 {
        match self {
            Fact::Known(_) => 0,
            Fact::Absent(_) => 1,
            Fact::Refused { .. } => 2,
        }
    }
}

/// The arrival model of an input, or the release model of a callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EventModel {
    /// What it describes: an input's topic, or the merge's inputs.
    pub source: String,
    /// The period; `None` when the events are not periodic (an external or
    /// event-triggered source, or a sum of sources).
    pub period_us: Option<Premised>,
    /// The release jitter, for a periodic model; `None` otherwise. An
    /// unstated jitter is 0 with `Declared` evidence, as rlm reads it.
    pub jitter_us: Option<Premised>,
    /// The minimum distance between two events: what bounds the load on
    /// others.
    pub d_min_us: Fact,
    /// The longest gap between two events: what bounds the age of a value a
    /// sampled reader takes.
    pub max_gap_us: Fact,
}

impl EventModel {
    /// A periodic source: period `period_us` and release jitter `jitter_us`,
    /// so `d_min = max(0, T − J)` and the longest gap `T + J`.
    #[must_use]
    pub fn periodic(source: impl Into<String>, period: Premised, jitter: Premised) -> Self {
        let evidence = weakest(&[period, jitter]);
        Self {
            source: source.into(),
            period_us: Some(period),
            jitter_us: Some(jitter),
            d_min_us: Fact::Known(Premised::new(period.us.saturating_sub(jitter.us), evidence)),
            max_gap_us: Fact::Known(Premised::new(period.us.saturating_add(jitter.us), evidence)),
        }
    }

    /// A source with no period: its minimum distance (from
    /// `arrival_curve.min_interarrival`, else `1 / max_rate`) and its
    /// longest gap (from `min_rate`), each read on the receiving subscription
    /// and absent when it states neither.
    #[must_use]
    pub fn sporadic(source: impl Into<String>, d_min: Fact, max_gap: Fact) -> Self {
        Self {
            source: source.into(),
            period_us: None,
            jitter_us: None,
            d_min_us: d_min,
            max_gap_us: max_gap,
        }
    }

    /// Whether `other` is at least as loose as `self`: the same period, no
    /// less jitter, no greater minimum distance and no smaller longest gap.
    /// An absent time is looser than any known one, and a refused time
    /// looser than an absent one. Evidence is not compared.
    #[must_use]
    pub fn leq(&self, other: &Self) -> bool {
        let us = |p: &Option<Premised>| p.map(|p| p.us);
        us(&self.period_us) == us(&other.period_us)
            && us(&self.jitter_us) <= us(&other.jitter_us)
            && looser_or_equal(&self.d_min_us, &other.d_min_us, |a, b| a.us >= b.us)
            && looser_or_equal(&self.max_gap_us, &other.max_gap_us, |a, b| a.us <= b.us)
    }
}

/// Whether `b` is at least as loose as `a`: a known time, then an absent
/// one, then a refused one; two known times by `known_leq`.
fn looser_or_equal(a: &Fact, b: &Fact, known_leq: impl Fn(&Premised, &Premised) -> bool) -> bool {
    match (a, b) {
        (Fact::Known(x), Fact::Known(y)) => known_leq(x, y),
        _ => a.rank() <= b.rank(),
    }
}

/// How a subscription keeps what it has not taken yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Buffer {
    /// The latest value only.
    Latest,
    /// A FIFO of this depth.
    Queue {
        /// How many it holds.
        depth: u32,
    },
}

/// How an input reaches its callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputKind {
    /// Each message releases the callback.
    Triggering,
    /// The callback reads it when something else releases it.
    Sampled {
        /// What the reader keeps between reads.
        buffer: Buffer,
    },
}

/// A `sync:` policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncPolicy {
    /// Identical stamps only.
    Exact,
    /// Stamps within `window_us` of each other (`max_interval`).
    Approximate {
        /// The window, µs.
        window_us: u64,
        /// The synchroniser's emission delay: from a set's last member
        /// arriving to the set's release, which a policy that waits for a
        /// later message to rule out a better set makes nonzero. `None` when
        /// nobody states it: the release-time analysis then has an absent
        /// premise, "the synchroniser's emission delay". [`release_model`]
        /// does not read it; the realized-level fixed point does.
        emit_us: Option<Premised>,
    },
}

/// Whether the synchronised inputs are stamped on one clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Clock {
    /// One clock.
    Same,
    /// Different clocks, with no stated relation between them.
    Different,
}

/// How a callback combines its triggering inputs, read from its contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MergeRule {
    /// No `sync:`: one release per message on each input (M3).
    Sum,
    /// `sync:` with `exact` or `approximate`: one release per matched set (M4).
    SyncMin {
        /// The policy.
        policy: SyncPolicy,
        /// The inputs' clocks.
        clock: Clock,
    },
    /// `sync: { policy: timeout_any }`: a release per set, or when the
    /// timeout expires after the set's first input (M5).
    TimeoutAny {
        /// The timeout, µs.
        timeout_us: u64,
    },
}

/// What a callback's release model is, from its inputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
// A model is a few hundred bytes and a release is built once per merge per
// round, never stored in bulk; boxing it would add an indirection at all 27
// sites that match it for nothing measurable.
#[allow(clippy::large_enum_variant)]
pub enum Released {
    /// The callback's release, and its load on others: every input's arrival
    /// model, whatever the merge (M6), so a sum is charged at the sum of its
    /// inputs rather than at a single period.
    Model {
        /// When the callback is released: its execution time is charged at
        /// this model.
        release: EventModel,
        /// The inputs whose arrivals load the callback's core: each arrival
        /// is charged the receive cost of taking the message (the
        /// synchroniser's, under a `sync:`), not the callback's execution
        /// time, which is charged once per release. Under a sum every
        /// arrival is a release, so the two charges are the same events.
        load: Vec<EventModel>,
    },
    /// The merge gives no release model: each fact would give one.
    Missing {
        /// The absent facts.
        facts: Vec<Absent>,
    },
    /// The merge gives no release model, and no statement would: an input's
    /// time is refused. Every refusal, sorted and without repeats.
    Refused {
        /// The refusals.
        refusals: Vec<Refused>,
    },
}

impl Released {
    /// The analysis order: whether `other` is at least as loose as `self`.
    /// `Missing` is above every model and `Refused` above `Missing`; two
    /// models compare by [`EventModel::leq`] on the release and on each
    /// load, pairwise.
    #[must_use]
    pub fn leq(&self, other: &Self) -> bool {
        match (self, other) {
            (_, Released::Refused { .. }) => true,
            (Released::Refused { .. }, _) => false,
            (_, Released::Missing { .. }) => true,
            (Released::Missing { .. }, Released::Model { .. }) => false,
            (
                Released::Model {
                    release: a,
                    load: la,
                },
                Released::Model {
                    release: b,
                    load: lb,
                },
            ) => a.leq(b) && la.len() == lb.len() && la.iter().zip(lb).all(|(x, y)| x.leq(y)),
        }
    }
}

/// The weakest evidence of `facts`; `Declared` when there are none.
fn weakest(facts: &[Premised]) -> Evidence {
    Evidence::weakest(facts.iter().map(|p| p.evidence)).unwrap_or(Evidence::Declared)
}

/// The sources of `inputs`, as one name.
fn merged_source(inputs: &[EventModel]) -> String {
    let names: Vec<&str> = inputs.iter().map(|i| i.source.as_str()).collect();
    format!("merge of {}", names.join(", "))
}

/// The shortest known longest gap among `inputs`, plus `extra`: a merge
/// releases at least as often as its most frequent input, so ONE input's
/// gap bounds it. That makes this a minimum, where refusal does not
/// dominate:
/// - any known gap gives the bound, whatever the other inputs are;
/// - else, an absent gap is reported (the first input's), since stating
///   that input's `min_rate` would bound the merge: a missing fact;
/// - else every input is refused, and the merge is refused with all of
///   their refusals.
fn shortest_gap(inputs: &[EventModel], extra: Option<Premised>) -> Fact {
    let best = inputs
        .iter()
        .filter_map(|i| i.max_gap_us.known())
        .min_by_key(|p| p.us);
    if let Some(p) = best {
        let (us, evidence) = match extra {
            Some(e) => (p.us.saturating_add(e.us), weakest(&[p, e])),
            None => (p.us, p.evidence),
        };
        return Fact::Known(Premised::new(us, evidence));
    }
    if let Some(a) = inputs.iter().find_map(|i| match &i.max_gap_us {
        Fact::Absent(a) => Some(a.clone()),
        _ => None,
    }) {
        return Fact::Absent(a);
    }
    Fact::refused(inputs.iter().flat_map(|i| match &i.max_gap_us {
        Fact::Refused { refusals } => refusals.clone(),
        _ => Vec::new(),
    }))
}

/// A non-periodic release whose events may coincide (distance 0): the load
/// is carried by the inputs' own models.
fn aperiodic(inputs: &[EventModel], max_gap: Fact) -> EventModel {
    EventModel::sporadic(
        merged_source(inputs),
        Fact::Known(Premised::new(0, Evidence::Derived)),
        max_gap,
    )
}

/// The callback's release model under `rule`, from the arrival models of its
/// TRIGGERING inputs. A sampled input does not release its reader; leave it
/// out.
///
/// - [`MergeRule::Sum`] (M3): one input is its own release; several give a
///   release with no period and distance 0, whose load is their arrival
///   models, and whose longest gap is the shortest of theirs.
/// - [`MergeRule::SyncMin`] (M4): `exact` has no lower bound on its matched
///   rate without a common stamp source, which no contract key states, so it
///   is `Missing`. `approximate` with window W over periodic inputs,
///   referenced to the slowest input s (period Tₛ, jitter Jₛ), finds input
///   i's nearest message within hᵢ = Tᵢ/2 + Jᵢ + Jₛ of each of s's. A set
///   exists for every message of s when W is at least every hᵢ and every
///   hᵢ + hⱼ over two other inputs (for two inputs: W ≥ T_fast/2 + J_a +
///   J_b). The release is periodic in Tₛ, and its jitter here is the
///   STAMP-LEVEL part, Jₛ + W: W and M4 are over message stamps, and a set's
///   stamps lie within W of s's. The callback is released on arrivals, so
///   the arrival spread and the emission delay
///   ([`SyncPolicy::Approximate::emit_us`]) are added by the realized-level
///   fixed point, not here; the inputs' jitters passed in are stamp jitters.
///   Below the bound it is `Missing`: the window, and on two
///   clocks the clock relation. That the synchroniser emits every set that
///   exists is a premise of `approximate`, not proved here.
/// - [`MergeRule::TimeoutAny`] (M5): a release per set or per timeout, so no
///   period, distance 0, and a longest gap of the shortest input gap plus
///   the timeout.
///
/// With no triggering input the release is `Missing`.
#[must_use]
pub fn release_model(rule: &MergeRule, inputs: &[EventModel]) -> Released {
    if inputs.is_empty() {
        return Released::Missing {
            facts: vec![Absent::of_merge(
                "trigger.input",
                "the callback's release: it has no triggering input",
            )],
        };
    }
    let load = inputs.to_vec();
    let release = match rule {
        _ if inputs.len() == 1 => inputs[0].clone(),
        MergeRule::Sum => aperiodic(inputs, shortest_gap(inputs, None)),
        MergeRule::TimeoutAny { timeout_us } => aperiodic(
            inputs,
            shortest_gap(inputs, Some(Premised::new(*timeout_us, Evidence::Declared))),
        ),
        MergeRule::SyncMin {
            policy: SyncPolicy::Exact,
            ..
        } => {
            return Released::Missing {
                facts: vec![Absent::of_merge(
                    "a common stamp source for the synchronised inputs",
                    "the matched rate: `exact` matches only identical stamps",
                )],
            };
        }
        MergeRule::SyncMin {
            policy: SyncPolicy::Approximate { window_us, .. },
            clock,
        } => match approximate(inputs, *window_us, *clock) {
            Ok(release) => release,
            Err(NoModel::Missing(facts)) => return Released::Missing { facts },
            Err(NoModel::Refused(refusals)) => return Released::Refused { refusals },
        },
    };
    Released::Model { release, load }
}

/// M4's window bound over periodic inputs, each `(period, jitter)` in µs:
/// the reference input s (the slowest, the first of equals) and the smallest
/// window W that finds a set for every message of s. Input i's nearest
/// message lies within hᵢ = ⌈Tᵢ/2⌉ + Jᵢ + Jₛ of each of s's, and a set
/// exists when W is at least every hᵢ and every hᵢ + hⱼ over two inputs
/// other than s; for two inputs that is ⌈T_fast/2⌉ + J_a + J_b. `None` with
/// no input. Saturates rather than overflows, so it is total.
///
/// The bound is monotone in every jitter. It is NOT monotone in a period
/// when raising one changes which input is slowest: the reference, and with
/// it the Jₛ every hᵢ carries, moves. The fixed point moves only jitters.
#[must_use]
pub fn window_bound(inputs: &[(u64, u64)]) -> Option<(usize, u64)> {
    let s = (0..inputs.len()).max_by_key(|&k| (inputs[k].0, std::cmp::Reverse(k)))?;
    let j_s = inputs[s].1;
    // Each other input's reach from a message of `s`, rounded up.
    let reach: Vec<u64> = inputs
        .iter()
        .enumerate()
        .filter(|&(k, _)| k != s)
        .map(|(_, &(t, j))| t.div_ceil(2).saturating_add(j).saturating_add(j_s))
        .collect();
    let mut need = reach.iter().copied().max().unwrap_or(0);
    for (a, ra) in reach.iter().enumerate() {
        for rb in &reach[a + 1..] {
            need = need.max(ra.saturating_add(*rb));
        }
    }
    Some((s, need))
}

/// Why a merge gives no model: what [`Released`] says instead of one.
enum NoModel {
    Missing(Vec<Absent>),
    Refused(Vec<Refused>),
}

/// M4 for `approximate` over two or more inputs. `Err` says why there is no
/// model: refused when a non-periodic input's longest gap is refused (its
/// rate cannot be stated either, so asking for one would name what no
/// statement gives), ahead of any missing fact; else missing.
fn approximate(inputs: &[EventModel], window_us: u64, clock: Clock) -> Result<EventModel, NoModel> {
    let mut periodic = Vec::with_capacity(inputs.len());
    let mut missing = Vec::new();
    let mut refused = Vec::new();
    for i in inputs {
        match (i.period_us, i.jitter_us, &i.max_gap_us) {
            (Some(t), Some(j), _) => periodic.push((t, j)),
            (_, _, Fact::Refused { refusals }) => refused.extend(refusals.iter().cloned()),
            _ => {
                // What the input's own model is missing, first: a timer on
                // an unstated tick or jitter is a periodic input once that
                // fact is stated (241's review of #6793).
                for f in [&i.d_min_us, &i.max_gap_us] {
                    if let Fact::Absent(a) = f
                        && !missing.contains(a)
                    {
                        missing.push(a.clone());
                    }
                }
                missing.push(Absent::on(
                    &i.source,
                    "rate",
                    "the synchroniser's matched rate: a set is guaranteed only over periodic inputs",
                ));
            }
        }
    }
    if !refused.is_empty() {
        let Fact::Refused { refusals } = Fact::refused(refused) else {
            unreachable!("Fact::refused builds a refusal");
        };
        return Err(NoModel::Refused(refusals));
    }
    if !missing.is_empty() {
        return Err(NoModel::Missing(missing));
    }
    let times: Vec<(u64, u64)> = periodic.iter().map(|(t, j)| (t.us, j.us)).collect();
    let (s, need) = window_bound(&times).expect("two or more inputs");
    let (t_s, j_s) = periodic[s];
    if window_us < need {
        let mut missing = vec![Absent::of_merge(
            format!("sync.max_interval of at least {need} µs (it is {window_us} µs)"),
            "a matched set for every message of the slowest input",
        )];
        if clock == Clock::Different {
            missing.push(Absent::of_merge(
                "the relation between the inputs' clocks",
                "the phase between the inputs, which drifts on two clocks",
            ));
        }
        return Err(NoModel::Missing(missing));
    }
    // The stamp-level part of the matched release's jitter (142's ruling on
    // #6672, comment 7702674879); C2 adds the arrival spread and D_emit.
    // The window is declared, the weakest level, so the release is too.
    let evidence = Evidence::Declared;
    Ok(EventModel::periodic(
        merged_source(inputs),
        Premised::new(t_s.us, evidence),
        Premised::new(j_s.us.saturating_add(window_us), evidence),
    ))
}

/// A callback, by node and name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct CallbackRef {
    /// Its node.
    pub node: String,
    /// The callback.
    pub callback: String,
}

/// One input of a callback: the topic, how it reaches the callback, and its
/// arrival model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MergeInput {
    /// The subscription's callback in the timing records: its endpoint ref
    /// (`"<node FQN>/<endpoint>"`), which carries the path when the input
    /// triggers it.
    pub callback: String,
    /// The topic.
    pub topic: String,
    /// Whether it releases the callback or is sampled by it.
    pub kind: InputKind,
    /// The in-image paths whose output it receives, in path key order:
    /// empty when its source is outside the image. `source` is already
    /// their combined arrival; these let an analysis bound each publisher
    /// on its own.
    pub publishers: Vec<CallbackRef>,
    /// What arrives.
    pub source: EventModel,
    /// The subscription's stated KEEP_LAST depth (`qos.depth`); `None` when
    /// it states none. What decides whether a burst overwrites a message the
    /// callback has not taken yet (S3.R7).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_depth: Option<u32>,
    /// The topic's stated `rate`, as a period in µs rounded down; `None` when
    /// it states none. With publishers in the image it is a claim about
    /// their releases, checked against them, never a source of arrivals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic_period_us: Option<u64>,
}

/// A callback with its inputs and the rule that combines them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CallbackMerge {
    /// The callback.
    pub callback: CallbackRef,
    /// How its triggering inputs combine.
    pub rule: MergeRule,
    /// Every input, triggering and sampled, in contract order.
    pub inputs: Vec<MergeInput>,
    /// The path's own timer, when a timer releases it: its inputs are then
    /// all sampled and release nothing.
    pub timer: Option<EventModel>,
    /// The longest of the shortest periods its output's readers accept (a
    /// subscription's `max_rate`, or the topic's `rate`): the strictest
    /// stated rate. `None` when no reader states one.
    pub downstream_min_period_us: Option<u64>,
}

impl CallbackMerge {
    /// The path's release: its timer's, when a timer releases it, otherwise
    /// [`release_model`] over its triggering inputs. A timer path's load is
    /// its timer: its sampled inputs' arrivals run their own subscription
    /// callbacks, not the path.
    #[must_use]
    pub fn release(&self) -> Released {
        match &self.timer {
            Some(t) => Released::Model {
                release: t.clone(),
                load: vec![t.clone()],
            },
            None => release_model(&self.rule, &self.triggering()),
        }
    }

    /// The arrival models of the inputs that release the callback: what
    /// [`release_model`] takes.
    pub fn triggering(&self) -> Vec<EventModel> {
        self.inputs
            .iter()
            .filter(|i| i.kind == InputKind::Triggering)
            .map(|i| i.source.clone())
            .collect()
    }
}

// GitHub #6767 (142's review).
/// A path's output on a topic: one write per release of the path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Write {
    pub path: CallbackRef,
    pub topic: String,
}

/// One hop of a route: the topic into a step, and how the step reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Hop {
    /// The topic.
    pub topic: String,
    /// How the receiving step reads it: a sampled hop adds the reader's
    /// period, jitter and response time (M2).
    pub kind: InputKind,
}

/// One input route of an event chain (M1): a chain whose route passes a
/// merge is analysed once per input route that reaches it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Route {
    /// The `event_chains` entry.
    pub chain: String,
    /// Which of the chain's input routes this is, from 0.
    pub input_route_index: usize,
    /// The callbacks along it, source first.
    pub steps: Vec<CallbackRef>,
    /// The hop into each step, one per step: the first is the chain's input
    /// topic into the first step, so a route that enters by a sampled read
    /// keeps that read.
    pub hops: Vec<Hop>,
    /// The chain's `max_latency`, µs, when it states one: what the route's
    /// bound is judged against. One bound answers both reaction time and
    /// data age (RFC-0154 D5 step 4), so this is the chain's one
    /// requirement on the route.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_latency_us: Option<u64>,
    /// The chain's `miss` requirement, when it states one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<ChainMiss>,
}

// GitHub #6329 (RFC-0151 M5, RFC-0150 S7.R8 on a chain).
/// An event chain's `miss` requirement: at most `max` of the chain's jobs
/// miss its `max_latency` in any `window` consecutive jobs (weakly-hard,
/// Bernat, Burns and Llamosí 2001), and at most `consecutive` in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ChainMiss {
    /// m: misses permitted in a window. `None` when only `consecutive` is
    /// stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
    /// K: the window, in consecutive jobs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<u32>,
    /// Misses permitted in a row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consecutive: Option<u32>,
}

impl ChainMiss {
    /// The requirement as the contract spells it.
    #[must_use]
    pub fn spelled(&self) -> String {
        let mut parts = Vec::new();
        if let (Some(m), Some(k)) = (self.max, self.window) {
            parts.push(format!("at most {m} miss(es) in any {k} jobs"));
        }
        if let Some(c) = self.consecutive {
            parts.push(format!("at most {c} in a row"));
        }
        parts.join(", ")
    }

    /// Whether it permits any miss at all.
    #[must_use]
    pub fn permits_a_miss(&self) -> bool {
        self.max.is_some_and(|m| m > 0) && self.consecutive != Some(0)
    }
}

#[cfg(kani)]
mod proofs;

#[cfg(test)]
mod tests {
    use super::*;

    const D: Evidence = Evidence::Declared;

    fn timer(name: &str, t: u64, j: u64) -> EventModel {
        EventModel::periodic(name, Premised::new(t, D), Premised::new(j, D))
    }

    fn refused(origin: &str) -> Fact {
        Fact::refused([Refused::new(
            origin,
            "a request with no longest-gap key",
            "rule",
        )])
    }

    fn known(us: u64) -> Fact {
        Fact::Known(Premised::new(us, D))
    }

    fn absent(name: &str) -> Fact {
        Fact::Absent(Absent::on(name, "min_rate", "a bound"))
    }

    fn gapped(name: &str, max_gap: Fact) -> EventModel {
        EventModel::sporadic(name, known(1_000), max_gap)
    }

    #[test]
    fn refusals_that_meet_are_kept_sorted_without_repeats() {
        let Fact::Refused { refusals } = Fact::refused([
            Refused::new("/z", "c", "r"),
            Refused::new("/a", "c", "r"),
            Refused::new("/z", "c", "r"),
        ]) else {
            panic!("Fact::refused builds a refusal");
        };
        let origins: Vec<&str> = refusals.iter().map(|r| r.origin.as_str()).collect();
        assert_eq!(origins, ["/a", "/z"]);
    }

    #[test]
    fn an_approximate_sync_over_a_refused_input_is_refused_ahead_of_a_missing_rate() {
        // The refused input states no rate and none could be stated, so the
        // merge must not ask for one; another input's missing rate does not
        // turn the refusal into a missing fact.
        let rule = MergeRule::SyncMin {
            policy: SyncPolicy::Approximate {
                window_us: 50_000,
                emit_us: None,
            },
            clock: Clock::Same,
        };
        let inputs = [
            timer("/t", 10_000, 0),
            gapped("/s", refused("/s")),
            gapped("/u", absent("/u")),
        ];
        let Released::Refused { refusals } = release_model(&rule, &inputs) else {
            panic!(
                "a refused input refuses the sync: {:?}",
                release_model(&rule, &inputs)
            );
        };
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].origin, "/s");
        // Without the refused input it is the missing rate, as before.
        let missing = release_model(&rule, &[timer("/t", 10_000, 0), gapped("/u", absent("/u"))]);
        assert!(matches!(missing, Released::Missing { .. }), "{missing:?}");
    }

    #[test]
    fn a_refused_release_is_looser_than_a_missing_one() {
        let refused = Released::Refused {
            refusals: vec![Refused::new("/s", "c", "r")],
        };
        let missing = Released::Missing {
            facts: vec![Absent::of_merge("f", "b")],
        };
        assert!(missing.leq(&refused) && !refused.leq(&missing) && refused.leq(&refused));
    }

    #[test]
    fn a_merges_shortest_gap_takes_any_known_gap_over_a_refusal() {
        // One input's gap bounds a merge's, so a refused input does not
        // refuse the merge while another states a gap.
        let gap = shortest_gap(
            &[gapped("/s", refused("/s")), gapped("/t", known(7_000))],
            None,
        );
        assert_eq!(gap, known(7_000));
    }

    #[test]
    fn a_merges_shortest_gap_names_a_missing_fact_before_a_refusal() {
        // Stating the absent input's `min_rate` would bound the merge, so it
        // is a missing fact, not a refusal.
        let gap = shortest_gap(
            &[gapped("/s", refused("/s")), gapped("/t", absent("/t"))],
            None,
        );
        assert_eq!(gap, absent("/t"));
    }

    #[test]
    fn a_merge_of_refused_gaps_is_refused_with_every_refusal() {
        let gap = shortest_gap(
            &[gapped("/z", refused("/z")), gapped("/a", refused("/a"))],
            None,
        );
        let Fact::Refused { refusals } = gap else {
            panic!("every input refused refuses the merge: {gap:?}");
        };
        let origins: Vec<&str> = refusals.iter().map(|r| r.origin.as_str()).collect();
        assert_eq!(origins, ["/a", "/z"]);
        // Through the release model too.
        let Released::Model { release, .. } = release_model(
            &MergeRule::Sum,
            &[gapped("/z", refused("/z")), gapped("/a", refused("/a"))],
        ) else {
            panic!("a sum of two inputs has a model");
        };
        assert!(matches!(release.max_gap_us, Fact::Refused { .. }));
    }

    #[test]
    fn a_refused_time_is_looser_than_an_absent_one() {
        let k = gapped("/s", known(5));
        let a = gapped("/s", absent("/s"));
        let r = gapped("/s", refused("/s"));
        assert!(k.leq(&a) && a.leq(&r) && k.leq(&r));
        assert!(!r.leq(&a) && !a.leq(&k) && !r.leq(&k));
        assert!(r.leq(&r));
    }

    fn external(name: &str, d_min: Option<u64>, max_gap: Option<u64>) -> EventModel {
        let fact = |v: Option<u64>, field: &str| match v {
            Some(us) => Fact::Known(Premised::new(us, D)),
            None => Fact::Absent(Absent::on(name, field, "a bound")),
        };
        EventModel::sporadic(name, fact(d_min, "max_rate"), fact(max_gap, "min_rate"))
    }

    fn approx(window_us: u64, clock: Clock) -> MergeRule {
        MergeRule::SyncMin {
            policy: SyncPolicy::Approximate {
                window_us,
                emit_us: None,
            },
            clock,
        }
    }

    #[test]
    fn a_timer_is_at_least_t_minus_j_apart_and_at_most_t_plus_j() {
        let m = timer("/a", 10_000, 3_000);
        assert_eq!(m.d_min_us.known().unwrap().us, 7_000);
        assert_eq!(m.max_gap_us.known().unwrap().us, 13_000);
        let late = timer("/a", 10_000, 12_000);
        assert_eq!(late.d_min_us.known().unwrap().us, 0, "never negative");
    }

    #[test]
    fn no_triggering_input_has_no_release() {
        let Released::Missing { facts: m } = release_model(&MergeRule::Sum, &[]) else {
            panic!("expected Missing");
        };
        assert_eq!(m[0].field, "trigger.input");
    }

    #[test]
    fn one_input_is_its_own_release_under_every_rule() {
        let a = timer("/a", 10_000, 0);
        for rule in [
            MergeRule::Sum,
            approx(1, Clock::Same),
            MergeRule::TimeoutAny { timeout_us: 5 },
        ] {
            let Released::Model { release, load } = release_model(&rule, std::slice::from_ref(&a))
            else {
                panic!("{rule:?}: expected a model");
            };
            assert_eq!(release, a, "{rule:?}");
            assert_eq!(load, vec![a.clone()], "{rule:?}");
        }
    }

    #[test]
    fn a_sum_has_no_period_its_load_is_every_input_and_its_gap_the_shortest() {
        let (a, b) = (timer("/a", 100_000, 0), timer("/b", 100_000, 0));
        let Released::Model { release, load } =
            release_model(&MergeRule::Sum, &[a.clone(), b.clone()])
        else {
            panic!("expected a model");
        };
        assert_eq!(release.period_us, None, "M3: 2f, not f");
        assert_eq!(release.d_min_us.known().unwrap().us, 0);
        assert_eq!(release.max_gap_us.known().unwrap().us, 100_000);
        assert_eq!(load, vec![a, b], "M6: charged at the sum of its inputs");
    }

    #[test]
    fn a_sum_of_silent_sources_names_the_missing_min_rate() {
        let r = release_model(
            &MergeRule::Sum,
            &[
                external("/x", Some(1_000), None),
                external("/y", Some(1_000), None),
            ],
        );
        let Released::Model { release, .. } = r else {
            panic!("expected a model");
        };
        let Fact::Absent(a) = release.max_gap_us else {
            panic!("expected an absent gap");
        };
        assert_eq!(
            (a.endpoint.as_deref(), a.field.as_str()),
            (Some("/x"), "min_rate")
        );
    }

    #[test]
    fn exact_without_a_common_stamp_source_is_missing() {
        let r = release_model(
            &MergeRule::SyncMin {
                policy: SyncPolicy::Exact,
                clock: Clock::Same,
            },
            &[timer("/a", 10_000, 0), timer("/b", 10_000, 0)],
        );
        let Released::Missing { facts: m } = r else {
            panic!("expected Missing");
        };
        assert!(m[0].field.contains("common stamp source"), "{m:?}");
    }

    #[test]
    fn approximate_at_the_m4_bound_matches_and_below_it_is_missing() {
        // Two 10 Hz inputs with 5 ms jitter each: W >= 50 + 5 + 5 ms.
        let inputs = [timer("/a", 100_000, 5_000), timer("/b", 100_000, 5_000)];
        let Released::Model { release, .. } = release_model(&approx(60_000, Clock::Same), &inputs)
        else {
            panic!("expected a model at the bound");
        };
        assert_eq!(release.period_us.unwrap().us, 100_000);
        assert_eq!(release.jitter_us.unwrap().us, 65_000, "J_s + W");
        let Released::Missing { facts: m } = release_model(&approx(59_999, Clock::Same), &inputs)
        else {
            panic!("expected Missing below the bound");
        };
        assert_eq!(m.len(), 1);
        assert!(m[0].field.contains("60000 µs"), "{m:?}");
    }

    #[test]
    fn approximate_over_different_rates_is_bounded_by_the_faster_half_period() {
        // T_a = 10 ms < T_b = 50 ms: W >= 5 + J_a + J_b, one set per T_b.
        let inputs = [timer("/fast", 10_000, 1_000), timer("/slow", 50_000, 2_000)];
        assert!(matches!(
            release_model(&approx(8_000, Clock::Same), &inputs),
            Released::Model { ref release, .. } if release.period_us.unwrap().us == 50_000
        ));
        assert!(matches!(
            release_model(&approx(7_999, Clock::Same), &inputs),
            Released::Missing { .. }
        ));
    }

    #[test]
    fn on_two_clocks_below_the_bound_the_clock_relation_is_missing_too() {
        let inputs = [timer("/a", 10_000, 0), timer("/b", 10_000, 0)];
        let Released::Missing { facts: m } =
            release_model(&approx(1_000, Clock::Different), &inputs)
        else {
            panic!("expected Missing");
        };
        assert_eq!(m.len(), 2);
        assert!(m[1].field.contains("clocks"), "{m:?}");
        // At the bound, two clocks still match: the bound holds for any phase.
        assert!(matches!(
            release_model(&approx(5_000, Clock::Different), &inputs),
            Released::Model { .. }
        ));
    }

    #[test]
    fn approximate_over_an_input_with_no_period_names_its_rate() {
        let r = release_model(
            &approx(1_000_000, Clock::Same),
            &[
                timer("/a", 10_000, 0),
                external("/ext", Some(1_000), Some(50_000)),
            ],
        );
        let Released::Missing { facts: m } = r else {
            panic!("expected Missing");
        };
        assert_eq!(
            (m[0].endpoint.as_deref(), m[0].field.as_str()),
            (Some("/ext"), "rate")
        );
    }

    #[test]
    fn timeout_any_adds_the_timeout_to_the_shortest_gap() {
        let r = release_model(
            &MergeRule::TimeoutAny { timeout_us: 7_000 },
            &[timer("/a", 20_000, 0), timer("/b", 50_000, 0)],
        );
        let Released::Model { release, .. } = r else {
            panic!("expected a model");
        };
        assert_eq!(release.max_gap_us.known().unwrap().us, 27_000);
        assert_eq!(release.period_us, None);
    }

    #[test]
    fn missing_is_above_every_model() {
        let m = release_model(&MergeRule::Sum, &[timer("/a", 10, 0)]);
        let top = Released::Missing { facts: vec![] };
        assert!(m.leq(&top));
        assert!(!top.leq(&m));
    }

    /// Every rule, over a grid of inputs and jitters: raising one input's
    /// jitter never gives a tighter release, an approximate sync crosses from
    /// a model to `Missing` as the jitter grows, and once `Missing` it stays.
    #[test]
    fn a_period_that_moves_the_reference_can_lower_the_window_bound() {
        // Deliberate, not a defect: every reach carries the reference's
        // jitter, and the reference must be the slowest input, so moving it
        // re-bases them all. Both bounds are sound for their own inputs; the
        // first is the looser one because the pair term counts Jₛ twice.
        assert_eq!(window_bound(&[(100, 50), (99, 0), (10, 0)]), Some((0, 155)));
        assert_eq!(
            window_bound(&[(100, 50), (101, 0), (10, 0)]),
            Some((1, 105))
        );
    }

    #[test]
    fn the_release_is_monotone_in_jitter_and_missing_never_goes_back() {
        let periods = [10_000_u64, 20_000, 50_000];
        let jitters = [0_u64, 1_000, 2_500, 5_000, 10_000, 30_000, 60_000];
        let rules = [
            MergeRule::Sum,
            MergeRule::TimeoutAny { timeout_us: 4_000 },
            MergeRule::SyncMin {
                policy: SyncPolicy::Exact,
                clock: Clock::Same,
            },
            approx(8_000, Clock::Same),
            approx(30_000, Clock::Same),
            approx(30_000, Clock::Different),
        ];
        let mut crossings = 0;
        let mut checked = 0;
        for rule in &rules {
            for n in 2..=3 {
                // Every assignment of periods to n inputs.
                let mut shape = vec![0_usize; n];
                loop {
                    for raised in 0..n {
                        let mut prev: Option<Released> = None;
                        for &j in &jitters {
                            let inputs: Vec<EventModel> = (0..n)
                                .map(|k| {
                                    let jk = if k == raised { j } else { 1_000 };
                                    timer(&format!("/i{k}"), periods[shape[k]], jk)
                                })
                                .collect();
                            let now = release_model(rule, &inputs);
                            if let Some(p) = &prev {
                                assert!(
                                    p.leq(&now),
                                    "{rule:?}, periods {shape:?}, raising input {raised} to {j}: \
                                     {p:?} then {now:?}"
                                );
                                if matches!(p, Released::Model { .. })
                                    && matches!(now, Released::Missing { .. })
                                {
                                    crossings += 1;
                                }
                                checked += 1;
                            }
                            prev = Some(now);
                        }
                    }
                    // Next assignment.
                    let mut k = 0;
                    while k < n {
                        shape[k] += 1;
                        if shape[k] < periods.len() {
                            break;
                        }
                        shape[k] = 0;
                        k += 1;
                    }
                    if k == n {
                        break;
                    }
                }
            }
        }
        assert!(checked > 1_000, "the grid ran {checked} steps");
        assert!(
            crossings > 0,
            "no step crossed from a model to Missing, so the transition went untested"
        );
    }
}
