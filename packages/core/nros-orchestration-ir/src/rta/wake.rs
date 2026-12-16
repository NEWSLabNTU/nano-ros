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
}

/// One turn source's pass on one level, as a load on `me`.
pub(super) struct TurnLoad {
    pub c: u64,
    pub arrival: Arrival,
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
        match &ov.pass_chores {
            Some(t) => {
                charged.push(&ov.pass_chores);
                c += t.us;
            }
            None => out.missing.push(gap(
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
        let period = match s.effect {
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
        let Some(period) = period else {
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
            period_us: period.max(1),
            jitter_us: 0,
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
