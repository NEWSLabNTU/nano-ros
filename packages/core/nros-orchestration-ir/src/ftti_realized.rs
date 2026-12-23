//! A hazard's FTTI checked with the latencies this image REALIZES.
//!
//! [`crate::ftti_budget`] judges a hazard on its declared terms: the monitor's
//! window for detection, and the reaction path's `max_latency_ms` plus its
//! release wait. This module re-totals each level of the same budget with the
//! terms the realized level and the response-time analysis (`rta`) give:
//!
//! ```text
//! detection = L + R_take + W + R_mon        (g, the wake granularity, is inside R_mon)
//! level     = detection + waited + release + R_κ + settle
//! ```
//!
//! Every term is returned with its source ([`Fact`]), so a view (`nros rt why`)
//! prints the same breakdown the check judged. A term with no bound is never
//! replaced by a guess: an unstated fact is [`Fact::Unstated`] (a premise, with
//! the dimension that names where it is stated), and a verdict with no bound
//! is [`Fact::Unbounded`]. A level with either is not judged.
//!
//! The judging itself is rlm's (`ros_launch_manifest_derive::levels`), the
//! same call [`crate::ftti_budget`] makes, so the realized binding row is
//! chosen by the same rule as the declared one.

// RFC-0150 S8.R5r, RFC-0151 D8; #6311.

use std::collections::BTreeSet;

use ros_launch_manifest_derive::levels::{self, Judgement, Role, Row};
use ros_launch_manifest_model::LevelRole;

use crate::{
    callback_record::CallbackRecord,
    ftti_budget::{Detector, HazardBudget},
    levels::LevelPlan,
    rta::{CoreVerdicts, Outcome, Overheads, Verdict},
};

/// One realized term, with where it comes from.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fact {
    /// A bound, µs, and what states it.
    Known { us: u64, source: String },
    /// The term does not apply to this detector (a rate row has no take).
    NotApplicable { why: String },
    /// A fact nobody stated: a premise of the analysis. `dim` names where it
    /// is stated (`nros_rt_passes::help_for`).
    Unstated { dim: &'static str, reason: String },
    /// A verdict with no bound (a miss, a tolerated miss pattern, an
    /// unanalysable release), or no callback to take one from.
    Unbounded { subject: String, why: String },
}

impl Fact {
    /// The bound, µs: 0 for a term that does not apply, `None` when the term
    /// has none.
    #[must_use]
    pub fn us(&self) -> Option<u64> {
        match self {
            Self::Known { us, .. } => Some(*us),
            Self::NotApplicable { .. } => Some(0),
            Self::Unstated { .. } | Self::Unbounded { .. } => None,
        }
    }

    fn known(us: u64, source: impl Into<String>) -> Self {
        Self::Known {
            us,
            source: source.into(),
        }
    }
}

/// The realized detection of a hazard's slowest detector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detection {
    /// The detector it realizes.
    pub rule: &'static str,
    pub topic: String,
    /// W: the window (two rate windows for `min-rate-runtime`).
    pub window: Fact,
    /// L: the last sample's flight from the publisher.
    pub transport: Fact,
    /// R_take: the end of the pass that takes that sample.
    pub take: Fact,
    /// g: the park's wake granularity. Reported for the breakdown only: the
    /// check is tick-released, so g is already inside [`Self::check`].
    pub granularity: Fact,
    /// R_mon: the check's response time, from the window's close.
    pub check: Fact,
    /// ε: how far the clock that wrote the stamp may be from the monitor's.
    /// An age monitor judges `now - stamp`, so a stamp from a clock behind
    /// the monitor's makes it judge up to ε late. Only `late-take-runtime`
    /// reads a stamp; for the other rules it does not apply. A clock ahead
    /// makes it trip early, which costs availability, not the FTTI, so ε is
    /// charged once.
    pub offset: Fact,
}

impl Detection {
    /// L + R_take + W + ε + R_mon, µs; `None` when any term has no bound.
    #[must_use]
    pub fn total_us(&self) -> Option<u64> {
        Some(
            self.transport.us()?
                + self.take.us()?
                + self.window.us()?
                + self.offset.us()?
                + self.check.us()?,
        )
    }

    /// The terms in breakdown order, each with its name.
    #[must_use]
    pub fn terms(&self) -> [(&'static str, &Fact); 6] {
        [
            ("window", &self.window),
            ("transport", &self.transport),
            ("take", &self.take),
            ("clock offset", &self.offset),
            ("granularity", &self.granularity),
            ("check", &self.check),
        ]
    }
}

/// One level of the hazard, realized.
#[derive(Clone, Debug, PartialEq)]
pub struct RealizedLevel {
    pub level: String,
    pub role: LevelRole,
    /// How long the reaction callback may wait to be released.
    pub release: Fact,
    /// R_κ: the reaction callback's response time.
    pub response: Fact,
    /// Every dwelling level run above this one: its realized route plus its
    /// charged dwell.
    pub waited: Fact,
    /// The safe state's settle, µs (S8.R5's term).
    pub settle_us: u64,
    /// The level's own deadline (`within`), ms.
    pub within_ms: Option<f64>,
    /// Fault to level entered, µs; `None` when any term has no bound.
    pub total_us: Option<u64>,
}

impl RealizedLevel {
    /// This level's realized route: release + R_κ, µs.
    fn route_us(&self) -> Option<u64> {
        Some(self.release.us()? + self.response.us()?)
    }
}

/// One hazard's budget, realized.
#[derive(Clone, Debug, PartialEq)]
pub struct RealizedFtti {
    pub hazard: String,
    pub ftti_ms: Option<f64>,
    /// `None` when the image bakes no detector for the hazard (the declared
    /// budget's own abstention; nothing is realized for it either).
    pub detection: Option<Detection>,
    pub levels: Vec<RealizedLevel>,
}

impl RealizedFtti {
    fn rows(&self) -> (Vec<Row>, Vec<usize>) {
        self.levels
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                Some((
                    Row {
                        level: l.level.clone(),
                        role: match l.role {
                            LevelRole::Level => Role::Level,
                            LevelRole::Dwell => Role::Dwell,
                            LevelRole::Mrc => Role::Mrc,
                        },
                        total_ms: l.total_us? as f64 / 1_000.0,
                        within_ms: l.within_ms,
                    },
                    i,
                ))
            })
            .unzip()
    }

    /// Every judged (level, deadline) pair, by rlm's rule; each `row`
    /// indexes [`Self::levels`]. A level with an unbounded term has no row.
    #[must_use]
    pub fn judgements(&self) -> Vec<Judgement> {
        let (rows, at) = self.rows();
        levels::judgements(&rows, self.ftti_ms)
            .into_iter()
            .map(|mut j| {
                j.row = at[j.row];
                j
            })
            .collect()
    }

    /// The judged pairs the realized image provably misses.
    #[must_use]
    pub fn misses(&self) -> Vec<Judgement> {
        self.judgements()
            .into_iter()
            .filter(|j| j.total_ms > j.deadline_ms + 1e-9)
            .collect()
    }

    /// Every term of the hazard with no bound, with the level it belongs to
    /// (`None` for a detection term), deduplicated in breakdown order.
    #[must_use]
    pub fn missing(&self) -> Vec<(Option<&str>, &'static str, &Fact)> {
        let mut out: Vec<(Option<&str>, &'static str, &Fact)> = Vec::new();
        if let Some(d) = &self.detection {
            for (name, f) in d.terms() {
                if f.us().is_none() {
                    out.push((None, name, f));
                }
            }
        }
        for l in &self.levels {
            for (name, f) in [
                ("release", &l.release),
                ("response", &l.response),
                ("waited", &l.waited),
            ] {
                // `waited` repeats an upper level's missing term; report it
                // once, at its own level.
                if name != "waited" && f.us().is_none() {
                    out.push((Some(l.level.as_str()), name, f));
                }
            }
        }
        out
    }
}

/// What the realization reads besides the declared budget.
pub struct Inputs<'a> {
    /// M1's carries relation: `(callback, "<node>/<path>")`.
    pub carries: &'a BTreeSet<(String, String)>,
    pub records: &'a [CallbackRecord],
    /// The `rta` pass's verdicts, one entry per core.
    pub verdicts: &'a [CoreVerdicts],
    /// The dispatch level's plans, one per core.
    pub plans: &'a [LevelPlan],
    pub kernel_budget: bool,
    pub arrival_waits_a_pass: Option<bool>,
    // GitHub #7573.
    /// How the executor detects a missed QoS deadline; `None` when nobody
    /// states it.
    pub deadline_detection: Option<crate::image_facts::DeadlineDetection>,
    pub overheads: &'a Overheads,
    pub n_cores: u16,
    /// The locks and tasks the image's RMW states; each unstated part is a
    /// gap.
    pub rmw: crate::rta::RmwFacts<'a>,
    /// What each node's code set on its executor; a level nobody states is a
    /// gap ([`crate::rta::apply_executor_facts`]).
    pub executors: Option<&'a crate::rta::ExecutorFacts>,
    /// The cost of each node's pass-tail pieces ([`crate::rta::tail_pieces`]).
    pub tail: &'a [crate::rta::TailPiece],
    /// The contract monitors' reaction hook ([`crate::rta::reaction_hook`]).
    pub reaction_hook: &'a crate::rta::ReactionHook,
    /// The offset each stamped topic the image judges carries
    /// ([`crate::clock_offset::stamp_crossings`]). A topic with no row is
    /// unstated, never one clock.
    pub clock_offsets: &'a [crate::clock_offset::StampCrossing],
    // #6597.
    /// Each guard hop's delay bound (`hop-bounds`): the `L` term.
    pub hops: &'a [crate::guard_hops::ResolvedHop],
}

impl Inputs<'_> {
    fn verdict(&self, callback: &str) -> Option<&Verdict> {
        self.verdicts
            .iter()
            .flat_map(|c| &c.verdicts)
            .find(|v| v.callback == callback)
    }

    // RFC-0150 S8.R5r's abstain list.
    /// A callback's bound, µs, from its verdict: only a met hard deadline
    /// bounds it here.
    fn bounded(&self, callback: &str) -> Fact {
        match self.verdict(callback).map(|v| &v.outcome) {
            Some(Outcome::Meets { r_us }) => {
                Fact::known(*r_us, format!("S7's response time of `{callback}`"))
            }
            Some(Outcome::Misses { why, .. }) => Fact::Unbounded {
                subject: callback.to_string(),
                why: format!("its verdict is a miss: {why}"),
            },
            Some(Outcome::MeetsWeaklyHard { .. }) => Fact::Unbounded {
                subject: callback.to_string(),
                why: "its verdict tolerates misses, which bounds no hazard".to_string(),
            },
            Some(o @ (Outcome::Unbounded { .. } | Outcome::Refused { .. })) => Fact::Unbounded {
                subject: callback.to_string(),
                why: format!(
                    "its verdict gives no bound: {}",
                    o.no_bound().unwrap_or_default()
                ),
            },
            None => Fact::Unbounded {
                subject: callback.to_string(),
                why: "the response-time analysis gave it no verdict".to_string(),
            },
        }
    }
}

fn node_of<'r>(records: &'r [CallbackRecord], endpoint: &'r str) -> &'r str {
    records
        .iter()
        .find(|r| r.callback == endpoint)
        .map(|r| r.node.as_str())
        .unwrap_or_else(|| endpoint.rsplit_once('/').map_or(endpoint, |(n, _)| n))
}

fn ms_to_us(ms: f64) -> u64 {
    crate::callback_record::ceil_up(ms * 1_000.0)
}

fn detection(d: &Detector, inp: &Inputs<'_>) -> Detection {
    let node = node_of(inp.records, &d.endpoint);
    let window_us = ms_to_us(d.bound_ms);
    let window = Fact::known(window_us, format!("`{}` on `{}`", d.rule, d.topic));
    let on_take = d.rule != "min-rate-runtime";
    let transport = if on_take {
        // #6597: the worst hop of the guard topic to this detector.
        use crate::guard_hops::{HopDelay, transport_delay_for};
        match transport_delay_for(inp.hops, &d.topic, &d.endpoint) {
            HopDelay::Known {
                dmax_us, stages, ..
            } => Fact::known(
                dmax_us,
                format!("the hop bound of `{}` ({})", d.topic, stages.join(", ")),
            ),
            HopDelay::Unstated { reason } => Fact::Unstated {
                dim: "transport-delay",
                reason: format!(
                    "the transport delay of `{}` is not stated: {reason}",
                    d.topic
                ),
            },
            HopDelay::Unbounded { why } => Fact::Unbounded {
                subject: d.topic.clone(),
                why,
            },
        }
    } else {
        Fact::NotApplicable {
            why: "a rate row counts the node's own publications".to_string(),
        }
    };
    // GitHub #7573 -- a QoS deadline restarts at each sample: at its arrival,
    // or at the call that takes it, later by up to the end of that pass.
    let qos = d.rule == crate::ftti_budget::QOS_DEADLINE_RULE;
    let qos_take = match (qos, inp.deadline_detection.map(|x| x.anchor)) {
        (false, _) | (true, Some(crate::image_facts::DeadlineAnchor::Take)) => None,
        (true, Some(crate::image_facts::DeadlineAnchor::Arrival)) => Some(Fact::NotApplicable {
            why: "the deadline restarts at the sample's arrival".to_string(),
        }),
        (true, None) => Some(Fact::Unstated {
            dim: "deadline-detection",
            reason: format!(
                "how the executor detects a missed QoS deadline on `{}` is not stated: the \
                 RMW backend states no `deadline_anchored_at_arrival`",
                d.topic
            ),
        }),
    };
    let take = if let Some(f) = qos_take {
        f
    } else if on_take {
        match crate::rta::level_callbacks(inp.plans, inp.records, node) {
            None => Fact::Unbounded {
                subject: node.to_string(),
                why: "no level plan places the node that takes the guard topic".to_string(),
            },
            Some(members) => {
                // The pass ends after its last callback: every member must be
                // bounded, or R_take is not (never the max of the bounded ones).
                let mut worst: Option<(u64, String)> = None;
                let mut unbounded = None;
                for m in &members {
                    match inp.bounded(m) {
                        Fact::Known { us, .. } => {
                            if worst.as_ref().is_none_or(|(w, _)| us > *w) {
                                worst = Some((us, m.clone()));
                            }
                        }
                        f => {
                            unbounded = Some(f);
                            break;
                        }
                    }
                }
                match (unbounded, worst) {
                    (Some(f), _) => f,
                    (None, Some((us, m))) => Fact::known(
                        us,
                        format!("the slowest callback of the level that takes it, `{m}`"),
                    ),
                    (None, None) => Fact::Unbounded {
                        subject: node.to_string(),
                        why: "the level that takes the guard topic runs no callback".to_string(),
                    },
                }
            }
        }
    } else {
        Fact::NotApplicable {
            why: "a rate row counts publications, with no take".to_string(),
        }
    };
    let granularity = match &inp.overheads.tick {
        Some(t) => Fact::known(t.us, "the timing profile's `tick_us`"),
        None => Fact::Unstated {
            dim: "wake-granularity",
            reason: "the park's wake granularity is not stated: the timing profile states no \
                     `tick_us`"
                .to_string(),
        },
    };
    let check = if qos {
        // GitHub #7573 -- the expiry is a timer's release: it waits for the
        // kernel tick, then runs as the reaction's job, whose response the
        // level charges.
        match crate::rta::tick_released_jitter_us(0, inp.overheads.tick.as_ref().map(|t| t.us)) {
            Ok(us) => Fact::known(
                us,
                "the deadline's expiry, released at the kernel tick as a timer is",
            ),
            Err(missing) => Fact::Unstated {
                dim: "wake-granularity",
                reason: format!(
                    "the deadline's expiry is released at the kernel tick, and the timing \
                     profile states no `{}`",
                    missing.field()
                ),
            },
        }
    } else if inp.overheads.monitor_check.is_none() {
        Fact::Unstated {
            dim: "monitor-check-cost",
            reason: "the contract-monitor check's cost is not stated: the timing profile \
                     states no `monitor_check_us`"
                .to_string(),
        }
    } else {
        match crate::rta::check_response(
            inp.plans,
            inp.records,
            inp.kernel_budget,
            inp.arrival_waits_a_pass,
            inp.overheads,
            inp.n_cores,
            inp.rmw,
            inp.executors,
            inp.tail,
            inp.reaction_hook,
            node,
            &d.endpoint,
            window_us,
        ) {
            None => Fact::Unbounded {
                subject: node.to_string(),
                why: "no level plan places the node whose executor runs the check".to_string(),
            },
            // The check's own deadline is only the window it analyses
            // against: a computed response past it is still a bound.
            Some(v) => match v.outcome {
                Outcome::Meets { r_us }
                | Outcome::MeetsWeaklyHard { r_us, .. }
                | Outcome::Misses {
                    r_us: Some(r_us), ..
                } => Fact::known(
                    r_us,
                    format!("S7's response time of the check at `{node}`'s level"),
                ),
                Outcome::Misses { r_us: None, why } => Fact::Unbounded {
                    subject: v.callback,
                    why,
                },
                ref o @ (Outcome::Unbounded { .. } | Outcome::Refused { .. }) => Fact::Unbounded {
                    why: o.no_bound().unwrap_or_default(),
                    subject: v.callback,
                },
            },
        }
    };
    let offset = if d.rule != "late-take-runtime" {
        Fact::NotApplicable {
            why: "the rule judges local take times, not a stamp".to_string(),
        }
    } else {
        use crate::clock_offset::OffsetFact;
        match inp
            .clock_offsets
            .iter()
            .find(|x| x.topic == d.topic)
            .map(|x| &x.bound)
        {
            Some(OffsetFact::OneClock) => Fact::known(
                0,
                format!(
                    "every stamp on `{}` is written by this image's epoch clock",
                    d.topic
                ),
            ),
            Some(OffsetFact::Bounded { us, source }) => Fact::known(*us, source.clone()),
            Some(OffsetFact::Unstated { why }) => Fact::Unstated {
                dim: "clock-offset",
                reason: format!(
                    "the clock offset of stamps on `{}` is not stated: {why}",
                    d.topic
                ),
            },
            None => Fact::Unstated {
                dim: "clock-offset",
                reason: format!(
                    "the clock offset of stamps on `{}` is not stated: the realized level                      carries no crossing for it",
                    d.topic
                ),
            },
        }
    };
    Detection {
        rule: d.rule,
        topic: d.topic.clone(),
        window,
        transport,
        take,
        granularity,
        check,
        offset,
    }
}

// RFC-0150 S8.R5r.
/// Re-total `budget` with the realized terms.
#[must_use]
pub fn realize(budget: &HazardBudget, inp: &Inputs<'_>) -> RealizedFtti {
    // GitHub #7573 -- every detector of the topic fires, so the first to fire
    // detects the fault: when the slowest member's own detector has no bound,
    // the fastest bounded one of its topic stands in.
    let detection = budget.detection.as_ref().map(|d| {
        let first = detection(d, inp);
        if first.total_us().is_some() {
            return first;
        }
        d.also
            .iter()
            .map(|a| detection(a, inp))
            .filter_map(|x| x.total_us().map(|us| (us, x)))
            .min_by_key(|(us, _)| *us)
            .map_or(first, |(_, x)| x)
    });
    let detection_us = detection.as_ref().and_then(Detection::total_us);
    let mut levels: Vec<RealizedLevel> = Vec::new();
    for l in &budget.levels {
        let (release, response) = match &l.reaction {
            None => (
                Fact::NotApplicable {
                    why: "entering the level is the reaction".to_string(),
                },
                Fact::NotApplicable {
                    why: "entering the level is the reaction".to_string(),
                },
            ),
            Some(r) => {
                let carriers: Vec<&str> = inp
                    .carries
                    .iter()
                    .filter(|(_, p)| *p == r.path)
                    .map(|(c, _)| c.as_str())
                    .collect();
                let response = match carriers.as_slice() {
                    [one] => inp.bounded(one),
                    [] => Fact::Unbounded {
                        subject: r.path.clone(),
                        why: "no single callback carries the reaction path (an event chain's \
                              latency is not analysed)"
                            .to_string(),
                    },
                    many => Fact::Unbounded {
                        subject: r.path.clone(),
                        why: format!("{} callbacks carry the reaction path", many.len()),
                    },
                };
                // R_κ counts from κ's NOMINAL release with its jitter inside
                // (rta's own-jitter term), so a timer κ waits its period T
                // only: the declared release's "period + jitter" would charge
                // the jitter twice.
                let timer = match carriers.as_slice() {
                    [one] => inp
                        .records
                        .iter()
                        .find(|rec| rec.callback == *one)
                        .filter(|rec| rec.release == crate::callback_record::ReleaseKind::Periodic)
                        .and_then(|rec| rec.period_us),
                    _ => None,
                };
                let release = match (timer, &r.release) {
                    (Some(t), _) => Fact::known(
                        t,
                        "its timer's period; its release jitter is inside its response time",
                    ),
                    (None, Some((ms, why))) => Fact::known(ms_to_us(*ms), why.clone()),
                    (None, None) => Fact::NotApplicable {
                        why: "released by its input, which R_κ counts from".to_string(),
                    },
                };
                (release, response)
            }
        };
        // Every dwelling level above: its realized route plus its dwell.
        let mut waited_us = Some(0u64);
        let mut waited_from: Option<String> = None;
        for above in levels.iter().filter(|a| a.role == LevelRole::Dwell) {
            let dwell = budget
                .levels
                .iter()
                .find(|b| b.level == above.level)
                .and_then(|b| b.dwell_ms)
                .map_or(0, ms_to_us);
            match above.route_us() {
                Some(r) => waited_us = waited_us.map(|w| w + r + dwell),
                None => {
                    waited_us = None;
                    waited_from = Some(above.level.clone());
                    break;
                }
            }
        }
        let waited = match (waited_us, waited_from) {
            (Some(us), _) => Fact::known(us, "the dwelling levels run above"),
            (None, from) => Fact::Unbounded {
                subject: from.unwrap_or_default(),
                why: "a dwelling level above has no realized route".to_string(),
            },
        };
        let settle_us = ms_to_us(l.settle_ms);
        let total_us =
            (|| Some(detection_us? + waited.us()? + release.us()? + response.us()? + settle_us))();
        levels.push(RealizedLevel {
            level: l.level.clone(),
            role: l.role,
            release,
            response,
            waited,
            settle_us,
            within_ms: l.within_ms,
            total_us,
        });
    }
    RealizedFtti {
        hazard: budget.hazard.clone(),
        ftti_ms: budget.ftti_ms,
        detection,
        levels,
    }
}

#[cfg(test)]
mod tests;
