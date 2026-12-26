// GitHub #6832 -- RFC-0150 P-wake: every wake of a level is a release of one
// of its members or the firing of a named source with a stated rate. A source
// whose wake is a drain is charged by the session drain (`charge_drain`); one
// whose wake is a turn costs one pass's overhead per firing, charged here.
//! The passes a level runs for wakes that release none of its members.
//!
//! The executor states its wake sources ([`PassWake`]): each with the level
//! it wakes (the boot level, or every level), what the wake does there, and
//! how often it can come. A wake that is a **drain** drives the RMW sessions
//! and parks again; the boot level's session drain already charges it at the
//! rate its links deliver frames. A wake that is a **turn** runs a pass with
//! nothing released: the executor's chores, its idle polls of the service
//! servers the level serves and, on the boot level, the contract-monitor
//! check, all under its lock. Each firing is one such pass, charged as one
//! more job of that level.
//!
//! Link traffic is a drain or a turn by the backend's descriptor
//! (`[rmw.realtime] link_callback`): a backend that accepts the executor's
//! link callback tells a frame from a message, so a frame is a drain; one that
//! does not wakes a pass for every frame. Unstated, it is a gap.
//!
//! The charge is additive to the per-release pass charge: a callback's
//! release already pays for the pass it causes, and a wake source causes
//! passes of its own on top of those.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{Arrival, Core, Gap, Refusal, Task, Term, TermEvidence, gap};

/// The levels a wake source wakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeLevel {
    /// The boot level: the least urgent level's worker, which drives the
    /// sessions.
    Boot,
    /// Each level of the executor.
    Every,
}

/// What a wake does on the level it wakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeEffect {
    /// The sessions are driven and the worker parks again: no pass.
    Drain,
    /// A pass runs with nothing released.
    Turn,
    /// Traffic on a session's link: a drain when the backend accepts the
    /// executor's link callback, a turn when it does not.
    Link,
    /// A session's own deadline (a keep-alive, a heartbeat): a drain, at the
    /// rate its backend's descriptor states, on top of the drains its link's
    /// frames cause.
    SessionDeadline,
}

/// The contract rows a source fires for, one wake per row's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerRow {
    /// A rate row's monitor window closing (executor mechanism).
    MonitorWindow,
    /// A supervised route's deadline (executor mechanism).
    RouteDeadline,
}

/// One source of wakes that release no member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeSource {
    /// The source, as the executor names it.
    pub name: String,
    pub on: WakeLevel,
    pub effect: WakeEffect,
    /// The least distance between two of its wakes, µs; `None` when nothing
    /// states it (a link's comes from the session drain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_us: Option<u64>,
    /// Where the executor raises it, for a reader who would state its rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_site: Option<String>,
    /// It fires once per window of each of its node's contract rows of this
    /// kind: one source per row once [`resolve_rows`] has read the model,
    /// none when the node has no such row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_row: Option<PerRow>,
    /// The callback whose release a supervised route's deadline follows (its
    /// first input's): the source fires at most as often as it is released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

/// Every source of wakes that release no member, as the executor states it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassWake {
    /// The executor names every such source. When it does not, a level can
    /// run passes nothing counts, so no verdict on the core is bounded.
    pub complete: bool,
    /// The sessions whose wakes the executor cannot attribute, when it is
    /// not complete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unattributed: Vec<String>,
    pub sources: Vec<WakeSource>,
}

impl PassWake {
    /// One statement for a core's one executor from two nodes' statements:
    /// both sources, each once, complete only when both are.
    #[must_use]
    pub fn worst(mut self, other: PassWake) -> PassWake {
        self.complete &= other.complete;
        for s in other.unattributed {
            if !self.unattributed.contains(&s) {
                self.unattributed.push(s);
            }
        }
        for s in other.sources {
            if !self.sources.contains(&s) {
                self.sources.push(s);
            }
        }
        self
    }
}

/// The session drain's link, as [`super::charge_drain`] records it on a core
/// for the link sources here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrainLink {
    /// `[rmw.realtime] link_callback`; `None` when the descriptor states
    /// nothing.
    pub link_callback: Option<bool>,
    /// One release per frame of any session ([`super::drain_period_us`]).
    pub period_us: Option<u64>,
    /// The least time between two of a session's own deadlines.
    pub session_deadline_us: Option<u64>,
    /// A part of those deadlines the descriptor cannot rate, named.
    pub session_deadline_unrated: Option<String>,
    /// One drain's cost; `None` when the board does not state it (the drain
    /// itself is then unbounded, naming it).
    pub c_us: Option<u64>,
    /// The level the drain runs on.
    pub level: usize,
}

/// `pass_wake` with each per-row source replaced by one source per contract
/// row it fires for (`rows` and `ages`: the publisher and subscriber rows of
/// the node the executor runs), rated by that row's window.
///
/// - A monitor window closes at most once per its length: a rate row's
///   `1 / min_rate`, a sub row's `deadline_ms` and its `max_outage_ms`,
///   the shorter of the two.
/// - A supervised route's deadline fires once per take of its trigger: the
///   source names the trigger's callback (`trigger_of` the row's trigger
///   topic, among this node's subscribers), and the analysis rates it by that
///   callback's release.
/// - A row run by a timer of its own wakes no executor.
///
/// A source with no row is dropped.
#[must_use]
pub fn resolve_rows(
    mut pass_wake: PassWake,
    rows: &[&crate::contract_monitors::MonitorRow],
    ages: &[&crate::contract_monitors::AgeRow],
    trigger_of: &dyn Fn(&str) -> Option<String>,
) -> PassWake {
    use crate::contract_monitors::MECHANISM_EXECUTOR;
    let mut out = Vec::new();
    for s in pass_wake.sources {
        let Some(kind) = s.per_row else {
            out.push(s);
            continue;
        };
        for r in rows.iter().filter(|r| r.mechanism == MECHANISM_EXECUTOR) {
            let (period_us, trigger) = match kind {
                PerRow::MonitorWindow if r.min_rate_hz_milli > 0 => {
                    (Some(1_000_000_000 / u64::from(r.min_rate_hz_milli)), None)
                }
                PerRow::RouteDeadline if r.route_deadline_ms > 0 => {
                    (None, trigger_of(&r.route_trigger))
                }
                _ => continue,
            };
            out.push(WakeSource {
                name: format!("{} of `{}`", s.name, r.fqn),
                period_us: period_us.map(|p| p.max(1)),
                per_row: None,
                trigger,
                ..s.clone()
            });
        }
        if kind == PerRow::MonitorWindow {
            for a in ages {
                let windows = [
                    (a.max_outage_ms > 0).then_some(a.max_outage_ms),
                    (a.deadline_ms > 0).then_some(a.deadline_ms),
                ];
                let Some(ms) = windows.into_iter().flatten().min() else {
                    continue;
                };
                out.push(WakeSource {
                    name: format!("{} of `{}`", s.name, a.fqn),
                    period_us: Some(u64::from(ms) * 1_000),
                    per_row: None,
                    ..s.clone()
                });
            }
        }
    }
    pass_wake.sources = out;
    pass_wake
}

/// One turn source's pass on one level, as a load on `me`.
pub(super) struct TurnLoad {
    pub c: u64,
    pub arrival: Arrival,
    // GitHub #7830 follow-up (format 5): 241's ruling of 2026-12-26.
    /// What its releases rest on: a session deadline, or a turn at a rate
    /// the executor states for its own timer, is the image's configuration;
    /// a route deadline follows its trigger callbacks; link traffic is the
    /// outside world's.
    pub proved: super::ReleaseBasis,
    /// The level is more urgent than `me`'s: it preempts `me` once started.
    pub preempts: bool,
}

/// What the stated wake sources charge `me`.
#[derive(Default)]
pub(super) struct WakeCharge {
    pub loads: Vec<TurnLoad>,
    /// The facts it needs that are not stated: each a premise a reader keys
    /// on by dim, so each is also the verdict's gap.
    pub missing: Vec<Gap>,
    pub runs: Vec<String>,
}

/// The rule a core whose executor does not name every wake source is refused
/// under.
const RULE: &str = "every wake of a level is a release of one of its members or a named source \
                    with a stated rate (P-wake)";

/// The loads of `core`'s turn sources on `me`: one pass of each level at or
/// above `me`'s per firing. `os` is one job's release, decision and switch;
/// `preemption` what a more urgent job adds. Nothing when the executor states
/// no sources, as before they were stated.
pub(super) fn pass_wake_loads(
    core: &Core,
    me: &Task,
    os: u64,
    preemption: u64,
) -> Result<WakeCharge, Refusal> {
    let mut out = WakeCharge::default();
    let Some(pw) = &core.pass_wake else {
        return Ok(out);
    };
    if !pw.complete {
        let sessions = if pw.unattributed.is_empty() {
            "a session it does not name".to_string()
        } else {
            pw.unattributed
                .iter()
                .map(|s| format!("`{s}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        return Err(Refusal {
            construct: format!(
                "a wake with no named source and no stated rate: the executor cannot attribute \
                 the wakes of {sessions} to a level"
            ),
            rule: RULE,
        });
    }
    let levels: BTreeSet<usize> = core
        .tasks
        .iter()
        .map(|t| t.level)
        .chain(core.boot_level)
        .filter(|l| *l <= me.level)
        .collect();
    let boot = core
        .boot_level
        .or_else(|| core.tasks.iter().map(|t| t.level).max());
    let is_boot = |l: usize| boot == Some(l);
    let ov = &core.overheads;
    let mut charged: Vec<&Option<Term>> = Vec::new();
    let mut pass_of = |l: usize, out: &mut WakeCharge| -> u64 {
        // The servers this level polls when idle, as the pass tail counts
        // them ([`super::tail`]).
        let servers: u64 = core
            .tail_pieces
            .iter()
            .filter(|p| match p.level {
                Some(at) => at == l,
                None => is_boot(l),
            })
            .map(|p| p.piece.kind.servers())
            .sum();
        let mut c = 0;
        // GitHub #7802 -- the chores of this core's executor, at its shape.
        match super::pass_chores_us(core) {
            Ok(Some(us)) => {
                charged.push(&ov.pass_chores);
                c += us;
            }
            Err(g) => {
                charged.push(&ov.pass_chores);
                out.missing.push(g);
            }
            Ok(None) => out.missing.push(gap(
                "kernel-overhead",
                "the board's timing profile states no `pass_chores_us`, the executor's chores \
                 in a pass a wake source runs",
            )),
        }
        match (&ov.idle_poll, servers) {
            (_, 0) => {}
            (Some(t), n) => {
                charged.push(&ov.idle_poll);
                c += t.us * n;
            }
            (None, _) => out.missing.push(gap(
                "kernel-overhead",
                "the board's timing profile states no `idle_poll_us`, the cost of one idle \
                 poll of a service server in a pass a wake source runs",
            )),
        }
        if is_boot(l) {
            match &ov.monitor_check {
                Some(t) => {
                    charged.push(&ov.monitor_check);
                    c += t.us;
                }
                None => out.missing.push(gap(
                    "monitor-check-cost",
                    "the timing profile states no `monitor_check_us`, the contract-monitor \
                     check at the head of the boot level's pass, which a wake source runs",
                )),
            }
        }
        c
    };
    for s in &pw.sources {
        if s.per_row.is_some() {
            out.missing.push(gap(
                "wake-rate",
                &format!(
                    "wake source `{}` fires once per contract row, and the rows of the node \
                     its executor runs were not read, so its rate is not known",
                    s.name
                ),
            ));
            continue;
        }
        if s.effect == WakeEffect::SessionDeadline {
            // A drain at the session's own rate, as one more drain job of
            // the drain's level ([`super::charge_drain`]).
            let Some(link) = core.drain_link.as_ref() else {
                continue;
            };
            if let Some(why) = &link.session_deadline_unrated {
                out.missing.push(gap(
                    "wake-rate",
                    &format!(
                        "wake source `{}` drives the sessions at a deadline the backend's \
                         descriptor cannot rate: {why}",
                        s.name
                    ),
                ));
            }
            match (link.session_deadline_us, link.c_us) {
                (_, None) => {}
                (None, Some(_)) => out.missing.push(gap(
                    "wake-rate",
                    &format!(
                        "the backend's descriptor does not state `[rmw.realtime] \
                         session_deadline`, so how often wake source `{}` drives the sessions \
                         is not known",
                        s.name
                    ),
                )),
                (Some(p), Some(c)) if link.level <= me.level => {
                    let preempts = link.level < me.level;
                    out.loads.push(TurnLoad {
                        c: c + os + if preempts { preemption } else { 0 },
                        arrival: Arrival {
                            period_us: p.max(1),
                            jitter_us: 0,
                        },
                        // The backend's own session timers.
                        proved: super::ReleaseBasis::Proved,
                        preempts,
                    });
                }
                (Some(_), Some(_)) => {}
            }
            continue;
        }
        let period = match s.effect {
            WakeEffect::SessionDeadline => continue,
            // Charged by the session drain at its links' frame rate.
            WakeEffect::Drain => continue,
            WakeEffect::Turn => s.period_us,
            WakeEffect::Link => match core.drain_link.as_ref() {
                // No drain on this core: a task of the backend's own reads
                // the sessions, and their traffic wakes no level here.
                None => continue,
                Some(l) => match l.link_callback {
                    Some(true) => continue,
                    Some(false) => l.period_us,
                    None => {
                        let g = gap(
                            "wake-rate",
                            &format!(
                                "the backend's descriptor does not state `[rmw.realtime] \
                                 link_callback`, so whether link traffic runs a pass (wake \
                                 source `{}`) is not known",
                                s.name
                            ),
                        );
                        out.missing.push(g);
                        continue;
                    }
                },
            },
        };
        let stated = period.map(|p| Arrival {
            period_us: p.max(1),
            jitter_us: 0,
        });
        // A turn's stated rate is the executor's own timer; a link's is its
        // traffic's; a route deadline follows its trigger callbacks.
        let proved = match (s.effect, stated.is_some()) {
            (WakeEffect::Turn, true) => super::ReleaseBasis::Proved,
            (WakeEffect::Link, _) => super::ReleaseBasis::Unproved,
            _ => s
                .trigger
                .as_deref()
                .and_then(|t| {
                    let stream = format!("{t}{}", super::STREAM);
                    super::ReleaseBasis::weakest(
                        core.tasks
                            .iter()
                            .filter(|k| k.name == t || k.name.starts_with(&stream))
                            .map(super::ReleaseBasis::of),
                    )
                })
                .unwrap_or(super::ReleaseBasis::Unproved),
        };
        // A supervised route's deadline fires a deadline after each take of
        // the callback it follows, so it is released as that callback is,
        // jitter included: two firings can come `period - jitter` apart. Over
        // the callback's streams, the shortest period and the largest jitter.
        let trigger = || {
            let t = s.trigger.as_deref()?;
            let stream = format!("{t}{}", super::STREAM);
            core.tasks
                .iter()
                .filter(|k| k.name == t || k.name.starts_with(&stream))
                .filter_map(|k| k.arrival)
                .reduce(|a, b| Arrival {
                    period_us: a.period_us.min(b.period_us),
                    jitter_us: a.jitter_us.max(b.jitter_us),
                })
        };
        let Some(arrival) = stated.or_else(trigger) else {
            let at = s
                .call_site
                .as_deref()
                .map(|c| format!(" (raised at {c})"))
                .unwrap_or_default();
            let g = gap(
                "wake-rate",
                &format!(
                    "wake source `{}`{at} runs a pass and states no rate, so the passes it \
                     runs have no bound",
                    s.name
                ),
            );
            out.missing.push(g);
            continue;
        };
        let arrival = Arrival {
            period_us: arrival.period_us.max(1),
            ..arrival
        };
        for &l in levels.iter().filter(|&&l| match s.on {
            WakeLevel::Boot => is_boot(l),
            WakeLevel::Every => true,
        }) {
            let preempts = l < me.level;
            let c = pass_of(l, &mut out) + os + if preempts { preemption } else { 0 };
            out.loads.push(TurnLoad {
                c,
                arrival,
                proved,
                preempts,
            });
        }
    }
    let mut runs: Vec<String> = charged
        .into_iter()
        .filter_map(|t| match t {
            Some(Term {
                evidence: TermEvidence::Measured { run },
                ..
            }) => Some(run.clone()),
            _ => None,
        })
        .collect();
    runs.sort();
    runs.dedup();
    out.runs = runs;
    out.missing.sort();
    out.missing.dedup();
    Ok(out)
}
