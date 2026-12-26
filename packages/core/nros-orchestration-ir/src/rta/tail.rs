// GitHub #6820 -- the work a pass runs after its callbacks, under the
// executor's lock: its blocking on more urgent levels (R1, with the handoff
// addendum), each piece's cost from the WCET profile's pieces table, kept out
// of the path key space (R2, ruling option d), which pieces exist (R4), and
// their own load on their level and below (R3, as re-ruled by 142 under the
// user's direction that every wake has a named source: a tick is released by
// its component's own callbacks, a parameter or lifecycle piece is Sporadic
// in its service's `min_interarrival`, and a pass's own work is charged per
// release; a wake that releases nothing is #6832's, in `wake`).
//! The pass tail: the work a level's pass runs after its callbacks while it
//! holds the executor's lock.
//!
//! The tail's pieces are user code: a component's `tick`, one set-parameter
//! request (its on-set callbacks), one lifecycle request (its transition
//! callback). Ticks run on every level, each level its own components';
//! parameter and lifecycle services run on the boot level only. Around them
//! the executor does its own work under the same hold: its chores (timer
//! overrun, jitter, stack and liveness checks, queued reports), the idle polls
//! of the service servers it serves, and, on the boot level, the
//! contract-monitor check at the head of the pass.
//!
//! Each piece is also a job of its level: it interferes with its own level's
//! callbacks and preempts less urgent levels' ([`piece_loads`]). A component
//! ticks once at the end of a pass in which one of its own callbacks ran, and
//! at no other time, so a tick is charged once per release of each of its
//! component's callbacks, each at that callback's own release. A parameter or
//! lifecycle piece runs once per request to one of the node's built-in
//! services, so its release is that service's `min_interarrival` in the
//! contract (`srv_endpoints."<node>/<service>"`); unstated, a missing fact
//! naming the service. A piece has no deadline of its own in the model, so it
//! gets no verdict of its own: what the analysis owes it is its load.
//!
//! A pass's own work (its chores, idle polls and monitor check) runs once
//! per wake of its level. A wake that releases a member is charged here, once
//! per release of one of the level's callbacks and once per request to a
//! built-in service it serves ([`pass_overhead_loads`]); a wake that
//! releases no member is a named source the executor states, charged as a
//! pass of its own by [`super::wake`].
//!
//! A more urgent level that waits for the lock waits for that hold. How long
//! depends on two stated facts of the executor that runs the core
//! ([`PassTail`]):
//!
//! - the tail releases the lock after each piece, or holds it for the whole
//!   tail;
//! - a release hands the lock to the most urgent waiter, or the releaser can
//!   take it back first.
//!
//! The lock is a plain mutex: a waiter that does not get it at a release can
//! wait through the whole tail, so a tail released per piece with no handoff
//! is charged as the whole tail. A piece whose existence nobody observed is
//! counted as present, and an unstated cost, overhead or lock behaviour is a
//! missing fact, never zero.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    Arrival, Core, Evidence, Gap, Load, Refusal, Task, TermEvidence, effective_c, gap, unstated_c,
};

/// How the executor holds its lock across a pass's tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TailLock {
    /// The lock is released and retaken between pieces: one hold is one
    /// piece.
    PerPiece,
    /// The lock is held from the first piece to the last.
    WholeTail,
}

/// Whether a release of the executor's lock hands it to the most urgent
/// waiter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handoff {
    /// The most urgent waiter takes the lock at the release, before the
    /// releaser can take it again: a single-core kernel that wakes the
    /// highest-priority waiter and preempts at the unlock, or a
    /// priority-ordered mutex that never lets the releaser barge.
    PriorityHandoff,
    /// No such guarantee (a host mutex, or a waiter on another core).
    #[default]
    None,
}

/// What the executor states about its pass tail. Unstated, the tail's
/// blocking has no bound; a `handoff` left out is [`Handoff::None`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassTail {
    pub tail: TailLock,
    #[serde(default)]
    pub handoff: Handoff,
}

impl PassTail {
    /// Whether one wait can last the whole tail: a tail held whole, or one
    /// released per piece where the releaser can take the lock back.
    fn whole(self) -> bool {
        !matches!(
            self,
            PassTail {
                tail: TailLock::PerPiece,
                handoff: Handoff::PriorityHandoff,
            }
        )
    }

    /// The more pessimistic of two statements for one executor.
    #[must_use]
    pub fn worst(self, other: PassTail) -> PassTail {
        if self.whole() { self } else { other }
    }
}

/// The kind of a tail piece, which names its entry in the WCET profile's
/// pieces table (`[pieces."<node_fqn>".<kind>]`) and the levels it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PieceKind {
    /// A component's `tick`: once at the end of a pass of the level that
    /// runs it in which one of the component's own callbacks ran.
    Tick,
    /// One set-parameter request: the sum of its on-set callbacks, served on
    /// the boot level.
    Parameters,
    /// One lifecycle request with its transition callback, served on the
    /// boot level.
    Lifecycle,
}

impl PieceKind {
    pub const ALL: [PieceKind; 3] = [PieceKind::Tick, PieceKind::Parameters, PieceKind::Lifecycle];

    /// Its key under a node in the WCET profile's pieces table.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            PieceKind::Tick => "tick",
            PieceKind::Parameters => "parameters",
            PieceKind::Lifecycle => "lifecycle",
        }
    }

    /// The node's built-in services whose requests run it, each named under
    /// the node (`<node_fqn>/<service>`); none for a tick. Each is one
    /// service server the executor polls for it at the end of each pass of
    /// the level that serves it.
    #[must_use]
    pub fn services(self) -> &'static [&'static str] {
        match self {
            PieceKind::Tick => &[],
            PieceKind::Parameters => &[
                "describe_parameters",
                "get_parameter_types",
                "get_parameters",
                "list_parameters",
                "set_parameters",
                "set_parameters_atomically",
            ],
            PieceKind::Lifecycle => &[
                "change_state",
                "get_available_states",
                "get_available_transitions",
                "get_state",
                "get_transition_graph",
            ],
        }
    }

    /// The service servers the executor polls for it at the end of each
    /// pass of the level that serves it.
    pub(super) fn servers(self) -> u64 {
        use crate::executor_sizing::{LIFECYCLE_SERVICE_SLOTS, PARAM_SERVICE_SLOTS};
        match self {
            PieceKind::Tick => 0,
            PieceKind::Parameters => PARAM_SERVICE_SLOTS as u64,
            PieceKind::Lifecycle => LIFECYCLE_SERVICE_SLOTS as u64,
        }
    }

    /// Served by the boot level's pass, whatever level runs its node.
    fn boot_only(self) -> bool {
        !matches!(self, PieceKind::Tick)
    }

    /// The piece as a reader names it.
    fn shown(self, node: &str) -> String {
        match self {
            PieceKind::Tick => format!("the component tick on `{node}`"),
            PieceKind::Parameters => format!("the set-parameter callbacks of `{node}`"),
            PieceKind::Lifecycle => format!("the lifecycle transition callbacks of `{node}`"),
        }
    }
}

/// One node's tail piece with its cost, as the WCET profile states it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TailPiece {
    pub node: String,
    pub kind: PieceKind,
    /// Its C with a bounded wait counted, µs; `None` when the profile states
    /// none.
    pub c_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    /// Its wait mid-run as its entry states it; `None` when unstated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspension: Option<super::Suspension>,
    /// The request streams that release it, one per built-in service of its
    /// node ([`PieceKind::services`]); empty for a tick, which its
    /// component's own callbacks release.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<PieceRequests>,
}

/// One built-in service whose requests run a parameter or lifecycle piece.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PieceRequests {
    /// The service's endpoint ref, `<node_fqn>/<service>`.
    pub service: String,
    /// The least time between two of its requests, µs, as the contract
    /// states it (`min_interarrival`); `None` when unstated.
    pub min_interarrival_us: Option<u64>,
}

impl TailPiece {
    /// The piece of `node` of `kind`, its cost and its requests' spacing
    /// unstated.
    #[must_use]
    pub fn unstated(node: &str, kind: PieceKind) -> Self {
        Self {
            node: node.to_string(),
            kind,
            c_us: None,
            evidence: None,
            suspension: None,
            requests: kind
                .services()
                .iter()
                .map(|s| PieceRequests {
                    service: format!("{node}/{s}"),
                    min_interarrival_us: None,
                })
                .collect(),
        }
    }

    /// Whether its stated cost is above zero: a C, or a bounded wait
    /// mid-run. An unstated cost is a missing fact wherever it is charged,
    /// so it takes no time here.
    #[must_use]
    pub fn takes_time(&self) -> bool {
        let wait = match self.suspension {
            Some(super::Suspension::Bounded { s_us }) => s_us,
            _ => 0,
        };
        self.c_us.is_some_and(|c| c + wait > 0)
    }
}

/// Every node's tail pieces with the cost `wcet` states for each in its
/// pieces table, and each request stream with the `min_interarrival` the
/// model's contract states for its service. No source yet observes a piece
/// absent (a component without a `tick`, a node without parameter or
/// lifecycle services), so every node has all three.
#[must_use]
pub fn tail_pieces(
    model: &ros_launch_manifest_model::SystemModel,
    wcet: Option<&crate::wcet::WcetProfile>,
) -> Vec<TailPiece> {
    let mut out = Vec::new();
    for node in model.structure.nodes.keys() {
        for kind in PieceKind::ALL {
            let mut p = TailPiece::unstated(node, kind);
            if let Some(cost) = wcet.and_then(|w| w.piece(node, kind)) {
                p.c_us = cost.exec_ms.map(crate::callback_record::us_up);
                p.evidence = cost.evidence;
                p.suspension = cost.suspension;
            }
            for r in &mut p.requests {
                r.min_interarrival_us = model
                    .contracts
                    .srv_endpoints
                    .get(&r.service)
                    .and_then(|c| c.min_interarrival_ms)
                    .filter(|t| *t > 0.0)
                    .map(crate::callback_record::us_up);
            }
            out.push(p);
        }
    }
    out
}

/// A piece's C with a bounded wait counted, as a callback's is read
/// (suspension-oblivious). `Ok(None)` when its cost is unstated, with the
/// gap naming its entry in `missing`; a wait it does not state is a gap in
/// `gaps`; a wait with no bound is refused.
fn piece_c(
    p: &TailPiece,
    missing: &mut Vec<Gap>,
    gaps: &mut Vec<Gap>,
) -> Result<Option<u64>, Refusal> {
    let shown = p.kind.shown(&p.node);
    Ok(match (p.c_us, p.suspension) {
        (_, Some(super::Suspension::Unbounded)) => {
            return Err(Refusal {
                construct: format!("a wait mid-run with no bound in {shown}"),
                rule: "a wait mid-run is charged as execution time, so it needs a bound",
            });
        }
        (None, _) => {
            missing.push(gap(
                "execution-time",
                &format!(
                    "no execution time (C) is stated for {shown}: the WCET profile states no \
                     bound under `[pieces.\"{}\".{}]`",
                    p.node,
                    p.kind.key()
                ),
            ));
            None
        }
        (Some(c), Some(super::Suspension::Bounded { s_us })) => Some(c + s_us),
        (Some(c), s) => {
            if s.is_none() {
                gaps.push(gap(
                    "self-suspension",
                    &format!(
                        "whether {shown} waits mid-run is not stated (`suspension` beside its \
                         bound), so a wait is not in the bound"
                    ),
                ));
            }
            Some(c)
        }
    })
}

/// Load on `me` from the work a pass runs besides its callbacks: the tail
/// pieces ([`piece_loads`]) or a pass's own work ([`pass_overhead_loads`]).
#[derive(Default)]
pub(super) struct PieceLoad {
    /// Work that runs before `me` starts: every stream of `me`'s level or a
    /// more urgent one.
    pub before: Vec<Load>,
    /// Of those, the ones that preempt `me` once it runs: a more urgent
    /// level's.
    pub preempt: Vec<Load>,
    /// For each of `preempt`, the index in `before` of the same load: which
    /// loads both delay `me`'s start and preempt it, by identity.
    pub preempt_of: Vec<usize>,
    // GitHub #7428.
    /// Work that runs before `me` starts and that a callback of `me`'s own
    /// level releases: its component's tick, its pass's own work. Apart from
    /// `before`, because a callback that waits for the rest of a pass is
    /// charged it once per pass instead ([`one_tail`]).
    pub rides: Vec<Load>,
    // GitHub #7830 follow-up (format 5).
    /// For each of `before` and of `rides`, whether its releases are a fact
    /// of this image's configuration: a timer-released callback's piece is;
    /// a service request's is not (a client outside the image sends it).
    pub before_proved: Vec<super::ReleaseBasis>,
    pub rides_proved: Vec<super::ReleaseBasis>,
    pub evidence: Option<Evidence>,
    /// The measuring runs of the overheads it charged.
    pub runs: Vec<String>,
    /// Facts the bound left out (a piece's unstated wait).
    pub gaps: Vec<Gap>,
    /// Why the load has no bound.
    pub missing: Vec<Gap>,
    /// The work each of `me`'s own jobs releases at its completion (its
    /// pass's own work, its component's tick), µs. It runs in the same hold
    /// straight after the job, so it delays `me`'s later jobs as part of
    /// their own demand and never the job that released it.
    pub own: u64,
    // GitHub #7796.
    /// The work each of `me`'s own jobs waits for in the pass its release
    /// wakes, before it starts: the head of that pass (the contract-monitor
    /// check), µs. Part of the job's own cost.
    pub head: u64,
}

impl PieceLoad {
    fn push(&mut self, load: Load, more_urgent: bool, proved: super::ReleaseBasis) {
        if more_urgent {
            self.preempt_of.push(self.before.len());
            self.preempt.push(load.clone());
        }
        self.before.push(load);
        self.before_proved.push(proved);
    }

    /// Work a callback's release causes, in the callback's own pass.
    fn push_ride(&mut self, load: Load, more_urgent: bool, proved: super::ReleaseBasis) {
        if more_urgent {
            self.push(load, true, proved);
        } else {
            self.rides.push(load);
            self.rides_proved.push(proved);
        }
    }
}

/// The level that runs `lp`: its own, or the boot level for a boot-only
/// piece; while the boot level is not known, the most urgent, which reaches
/// every callback on the core.
fn piece_level(core: &Core, lp: &LevelPiece) -> usize {
    lp.level.unwrap_or(core.boot_level.unwrap_or(0))
}

/// The load the tail pieces of `me`'s level and of more urgent levels put
/// on `me`: each piece is a job of its level, so it runs ahead of `me` on
/// `me`'s own level and preempts `me` from a more urgent one. `os` is what
/// every job costs, `preemption` what a more urgent one adds.
///
/// A tick runs at the end of a pass in which one of its component's own
/// callbacks ran, in the same hold straight after the callback, so it is
/// part of that callback's job: charged once per release of each of them,
/// at the callback's own release (several in one pass still give one tick,
/// so this is an upper bound). The tick `me`'s own job releases cannot delay
/// that job, so it is `me`'s own per-job demand ([`PieceLoad::own`]), never a
/// load on it. It rides its callback's job, which already pays the job's
/// overheads. A callback with no release of its own (unstated, or
/// served by a budget) leaves the tick's release a missing `release`; a
/// component whose callbacks all run once ticks in no steady state. A
/// parameter or lifecycle piece is Sporadic in each of its node's built-in
/// services' stated `min_interarrival`, one stream per service; an unstated
/// one is a missing `release` naming the service and the contract key. A
/// piece's cost unstated is the `execution-time` gap naming its entry.
pub(super) fn piece_loads(
    core: &Core,
    me: &Task,
    os: u64,
    preemption: u64,
) -> Result<PieceLoad, Refusal> {
    let mut out = PieceLoad::default();
    let mut evidence = Vec::new();
    for lp in &core.tail_pieces {
        let level = piece_level(core, lp);
        if level > me.level {
            continue;
        }
        let more_urgent = level < me.level;
        let p = &lp.piece;
        let c = piece_c(p, &mut out.missing, &mut out.gaps)?;
        if let Some(e) = p.evidence {
            evidence.push(e);
        } else if c.is_some() {
            evidence.push(Evidence::Declared);
        }
        if p.kind == PieceKind::Tick {
            for cb in &lp.callbacks {
                // A callback that runs once is out of the steady state
                // (S1.R9), and so is the tick it causes.
                let Some(t) = core.tasks.iter().find(|t| t.name == *cb) else {
                    continue;
                };
                let shown = format!(
                    "{} runs after {}",
                    p.kind.shown(&p.node),
                    super::shown_callback(cb)
                );
                match (t.service, t.arrival) {
                    (super::Service::Direct, Some(a)) if a.period_us > 0 => {
                        let Some(c) = c else { continue };
                        if t.name == me.name {
                            out.own = out.own.saturating_add(c);
                        } else {
                            let load = Load {
                                c,
                                arrival: a,
                                carry_in: 0,
                            };
                            out.push_ride(load, more_urgent, super::ReleaseBasis::of(t));
                        }
                    }
                    (super::Service::Direct, Some(_)) => {
                        return Err(super::invalid(
                            format!("the period of {}", super::shown_callback(cb)),
                            super::PERIOD_BACKSTOP_RULE,
                        ));
                    }
                    (super::Service::Direct, None) => out.missing.push(gap(
                        "release",
                        &format!("{shown}, which states no release, so the tick's has none"),
                    )),
                    _ => out.missing.push(gap(
                        "release",
                        &format!(
                            "{shown}, which is served by a budget and states no release of its \
                             own, so how often the tick runs has no bound"
                        ),
                    )),
                }
            }
            continue;
        }
        let charge = if more_urgent { os + preemption } else { os };
        let mut unstated = Vec::new();
        for r in &p.requests {
            match r.min_interarrival_us {
                Some(t) if t > 0 => {
                    if let Some(c) = c {
                        let load = Load {
                            c: c + charge,
                            arrival: Arrival {
                                period_us: t,
                                jitter_us: 0,
                            },
                            carry_in: 0,
                        };
                        out.push(load, more_urgent, super::ReleaseBasis::Unproved);
                    }
                }
                _ => unstated.push(r.service.as_str()),
            }
        }
        if !unstated.is_empty() {
            out.missing.push(unspaced_requests(p, &unstated));
        }
    }
    out.evidence = Evidence::weakest(evidence);
    Ok(out)
}

/// The missing `release` of `p`'s requests to the `unstated` services.
fn unspaced_requests(p: &TailPiece, unstated: &[&str]) -> Gap {
    let name = p.node.rsplit('/').next().unwrap_or(&p.node);
    gap(
        "release",
        &format!(
            "{} run once per request, and the contract states no least spacing between \
             requests to {}: state `nodes.{name}.srv.<service>.arrival_curve.min_interarrival` \
             for each",
            p.kind.shown(&p.node),
            unstated
                .iter()
                .map(|s| format!("`{s}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    )
}

/// The load a pass's own work puts on `me`: on `me`'s level and every more
/// urgent one, the hold's own work ([`hold_work`]: chores, idle polls, and on
/// the boot level the monitor check and its reaction-hook calls), once per
/// release of the level: a release of one of its callbacks or a request to a
/// built-in service it serves, each at its own rate. The work a callback's
/// release costs is part of that callback's job: charged at the callback's
/// own release. Its end (chores, idle polls) runs in the same hold straight
/// after the callback, so `me`'s own end cannot delay the job that released
/// it: `me`'s own per-job demand on its later jobs ([`PieceLoad::own`]),
/// never a load on it. Its head (the monitor check and its hook calls) runs
/// before the pass's callbacks, so every job of `me` waits for the head of
/// the pass its release wakes: part of the job's own cost
/// ([`PieceLoad::head`], GitHub #7796). A request keeps its own release. Each rides a job already charged its overheads. A
/// wake that releases none of the level's members is a named source the
/// executor states, charged as a job of its own by [`super::wake`]. A core
/// with no tail piece runs no executor pass and gets none.
///
/// Two cases charge more than happens, and both are upper bounds, so leave
/// them: a pass that releases several callbacks at once pays its own work
/// once per release, and on a backend whose link traffic is a turn
/// (`link_callback` false) a request frame is charged once as a turn by
/// [`super::wake`] and again here per request.
pub(super) fn pass_overhead_loads(core: &Core, me: &Task) -> Result<PieceLoad, Refusal> {
    let mut out = PieceLoad::default();
    if core.tail_pieces.is_empty() {
        return Ok(out);
    }
    let levels: BTreeSet<usize> = core
        .tasks
        .iter()
        .map(|t| t.level)
        .chain(core.tail_pieces.iter().map(|lp| piece_level(core, lp)))
        .filter(|l| *l <= me.level)
        .collect();
    let mut evidence = Vec::new();
    let mut charged = Vec::new();
    for l in levels {
        let more_urgent = l < me.level;
        let pieces: Vec<&TailPiece> = core
            .tail_pieces
            .iter()
            .filter(|lp| piece_level(core, lp) == l)
            .map(|lp| &lp.piece)
            .collect();
        let hold = hold_work(
            core,
            l,
            &pieces,
            &mut out.missing,
            &mut out.gaps,
            &mut evidence,
            &mut charged,
        )?;
        let (head, pass) = (hold.head, hold.total());
        for t in core.tasks.iter().filter(|t| t.level == l) {
            match (t.service, t.arrival) {
                (super::Service::Direct, Some(a)) if a.period_us > 0 => {
                    if t.name == me.name && super::is_monitor_check(me) {
                        // The check is the head of its own pass, and the hook
                        // calls it makes run after it: none of it delays the
                        // check's own job, only its later ones.
                        out.own = out.own.saturating_add(pass);
                    } else if t.name == me.name {
                        // GitHub #7796 -- the head of the pass its own
                        // release wakes runs before the job, every job; the
                        // end runs after it, so delays only its later jobs.
                        out.head = out.head.saturating_add(head);
                        out.own = out.own.saturating_add(hold.end);
                    } else {
                        out.push_ride(
                            Load {
                                c: pass,
                                arrival: a,
                                carry_in: 0,
                            },
                            more_urgent,
                            super::ReleaseBasis::of(t),
                        );
                    }
                }
                // A zero period is refused by the callback's own load.
                (super::Service::Direct, Some(_)) => {}
                (super::Service::Direct, None) => out.missing.push(gap(
                    "release",
                    &format!(
                        "{} wakes level {l} and states no release, so how often its pass runs \
                         has no bound",
                        super::shown_callback(&t.name)
                    ),
                )),
                _ => out.missing.push(gap(
                    "release",
                    &format!(
                        "{} wakes level {l} and is served by a budget with no release of its \
                         own, so how often its pass runs has no bound",
                        super::shown_callback(&t.name)
                    ),
                )),
            }
        }
        for p in &pieces {
            let mut unstated = Vec::new();
            for r in &p.requests {
                match r.min_interarrival_us {
                    Some(t) if t > 0 => out.push(
                        Load {
                            c: pass,
                            arrival: Arrival {
                                period_us: t,
                                jitter_us: 0,
                            },
                            carry_in: 0,
                        },
                        more_urgent,
                        super::ReleaseBasis::Unproved,
                    ),
                    _ => unstated.push(r.service.as_str()),
                }
            }
            if !unstated.is_empty() {
                out.missing.push(unspaced_requests(p, &unstated));
            }
        }
    }
    out.evidence = Evidence::weakest(evidence);
    out.runs = measured_runs(charged);
    Ok(out)
}

// GitHub #7428.
/// What the end of one pass of level `l` costs: each component's tick once
/// and the hold's own work once. A parameter or lifecycle piece is not in it:
/// it is a job of its own, charged at its requests' rate ([`piece_loads`]).
/// An unstated or unbounded term counts as 0 here, because `piece_loads` and
/// [`pass_overhead_loads`] name it for every callback of the level.
pub(super) fn one_tail(core: &Core, l: usize) -> u64 {
    if core.tail_pieces.is_empty() {
        return 0;
    }
    let pieces: Vec<&TailPiece> = core
        .tail_pieces
        .iter()
        .filter(|lp| piece_level(core, lp) == l)
        .map(|lp| &lp.piece)
        .collect();
    let (mut missing, mut gaps) = (Vec::new(), Vec::new());
    let ticks: u64 = pieces
        .iter()
        .filter(|p| p.kind == PieceKind::Tick)
        .filter_map(|p| piece_c(p, &mut missing, &mut gaps).ok().flatten())
        .sum();
    let hold = hold_work(
        core,
        l,
        &pieces,
        &mut missing,
        &mut gaps,
        &mut Vec::new(),
        &mut Vec::new(),
    )
    .map_or(0, Hold::total);
    ticks.saturating_add(hold)
}

/// The work one hold of level `l`'s lock does besides its pieces: its
/// chores, its idle polls of the servers its `pieces` serve, and, on the
/// boot level, the contract-monitor check and every call to the reaction
/// hook that check can make. Each unstated term is named in `missing` and
/// counted as 0 here; the terms it charged are added to `charged`.
fn hold_work<'a>(
    core: &'a Core,
    l: usize,
    pieces: &[&TailPiece],
    missing: &mut Vec<Gap>,
    gaps: &mut Vec<Gap>,
    evidence: &mut Vec<Evidence>,
    charged: &mut Vec<&'a Option<super::Term>>,
) -> Result<Hold, Refusal> {
    let ov = &core.overheads;
    let is_boot = core.boot_level.is_none_or(|b| b == l);
    // GitHub #7802 -- the chores of this core's executor, at its shape.
    let chores = match super::pass_chores_us(core) {
        Ok(Some(us)) => {
            charged.push(&ov.pass_chores);
            us
        }
        Err(g) => {
            charged.push(&ov.pass_chores);
            missing.push(g);
            0
        }
        Ok(None) => {
            missing.push(gap(
                "kernel-overhead",
                "the board's timing profile states no `pass_chores_us`, the executor's chores \
                 under the lock at the end of a pass",
            ));
            0
        }
    };
    // The servers this level polls when idle, each once per hold: the
    // parameter and lifecycle services of each node it serves them for,
    // counted as the executor's pools are sized.
    let servers: u64 = pieces.iter().map(|p| p.kind.servers()).sum();
    let polls = match (&ov.idle_poll, servers) {
        (_, 0) => 0,
        (Some(t), n) => {
            charged.push(&ov.idle_poll);
            t.us * n
        }
        (None, _) => {
            missing.push(gap(
                "kernel-overhead",
                "the board's timing profile states no `idle_poll_us`, the cost of one idle poll \
                 of a service server under the lock at the end of a pass",
            ));
            0
        }
    };
    // GitHub #6820 -- the check is charged here beside the chores, which
    // exclude it, so one measured number feeds this term and the realized
    // FTTI check.
    let check = if is_boot {
        match &ov.monitor_check {
            Some(t) => {
                charged.push(&ov.monitor_check);
                t.us
            }
            None => {
                missing.push(gap(
                    "monitor-check-cost",
                    "the timing profile states no `monitor_check_us`, the contract-monitor \
                     check at the head of the boot level's pass, under the same lock",
                ));
                0
            }
        }
    } else {
        0
    };
    // GitHub #6820 R6 -- the reaction hook the same check can call, once
    // per supervised route and hazard that can fire in it, in the same hold.
    let reactions = if is_boot {
        super::reaction::at_check(core, missing, gaps, evidence)?
    } else {
        0
    };
    // GitHub #7796 -- the check and the hook calls it makes run at the head
    // of the pass, after the wait returns and before the scan for ready work
    // (the spin's `owned_prelude` calls `run_contract_monitors` there); the
    // chores and idle polls run after the pass's callbacks.
    Ok(Hold {
        head: check + reactions,
        end: chores + polls,
    })
}

// GitHub #7796.
/// The work one hold of a level's lock does besides its pieces, split by
/// where in the pass it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Hold {
    /// Before the pass's callbacks: the contract-monitor check and the
    /// reaction-hook calls it can make (boot level only). The job whose
    /// release woke the pass waits for it.
    pub head: u64,
    /// After the pass's callbacks: the chores and the idle polls.
    pub end: u64,
}

impl Hold {
    /// The whole hold.
    pub fn total(self) -> u64 {
        self.head.saturating_add(self.end)
    }
}

/// The measuring runs of the `charged` terms, each once.
fn measured_runs(charged: Vec<&Option<super::Term>>) -> Vec<String> {
    let mut runs: Vec<String> = charged
        .into_iter()
        .filter_map(|t| match t {
            Some(super::Term {
                evidence: TermEvidence::Measured { run },
                ..
            }) => Some(run.clone()),
            _ => None,
        })
        .collect();
    runs.sort();
    runs.dedup();
    runs
}

/// A tail piece on a core: the level that runs it, `None` for the boot level.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelPiece {
    pub level: Option<usize>,
    #[serde(flatten)]
    pub piece: TailPiece,
    /// For a tick, the callbacks of its component, which release it, by
    /// task name; empty otherwise. A component runs as one node, so they are
    /// its node's callbacks.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub callbacks: Vec<String>,
}

/// The tail pieces of the nodes `plan` places, each counted as present: a
/// tick on its node's level with the node's callbacks in `records`, the
/// parameter and lifecycle requests on the boot level. Their costs are
/// unstated until [`apply_tail_costs`].
pub(crate) fn plan_pieces(
    plan: &crate::levels::LevelPlan,
    records: &[crate::callback_record::CallbackRecord],
) -> Vec<LevelPiece> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for level in &plan.levels {
        for m in &level.members {
            if !seen.insert(m.node.as_str()) {
                continue;
            }
            for kind in PieceKind::ALL {
                out.push(LevelPiece {
                    level: (!kind.boot_only()).then_some(level.index),
                    piece: TailPiece::unstated(&m.node, kind),
                    callbacks: if kind == PieceKind::Tick {
                        records
                            .iter()
                            .filter(|r| r.node == m.node)
                            .map(|r| r.callback.clone())
                            .collect()
                    } else {
                        Vec::new()
                    },
                });
            }
        }
    }
    out
}

/// Fill the costs of `core`'s tail pieces from `pieces` ([`tail_pieces`]). A
/// piece `pieces` does not list keeps its cost unstated.
pub fn apply_tail_costs(core: &mut Core, pieces: &[TailPiece]) {
    for lp in &mut core.tail_pieces {
        if let Some(p) = pieces
            .iter()
            .find(|p| p.node == lp.piece.node && p.kind == lp.piece.kind)
        {
            lp.piece = p.clone();
        }
    }
}

/// What the tail charges a callback, when one less urgent level can hold
/// the lock through a tail.
pub(super) struct TailCharge {
    pub us: u64,
    /// Added to the run-to-completion blocking (a hold that can last the
    /// whole tail); otherwise one piece, maxed with it.
    pub added: bool,
    pub evidence: Option<Evidence>,
    /// The measuring runs of the overheads it charged.
    pub runs: Vec<String>,
    /// Facts the bound left out (a piece's unstated wait).
    pub gaps: Vec<Gap>,
}

/// Why the tail's blocking has no bound.
pub(super) enum TailStop {
    Missing(Vec<Gap>),
    Refused(Refusal),
    // GitHub #6820.
    /// The image is built for measurement, so its tail is not the stated one.
    Measured(Refusal),
}

// GitHub #6820.
const MEASURED_RULE: &str =
    "the pass-tail behaviour the analysis charges is the one the image runs";

/// The blocking the pass tails of less urgent levels on `me`'s core cause
/// `me`, at most once: the longest over those levels of one hold of their
/// lock. A level whose tail has no piece blocks nothing here.
///
/// One hold is its chores, its idle polls of its served servers, on the boot
/// level the contract-monitor check and every call to the reaction hook that
/// check can make, and either one piece (released per piece
/// with priority handoff) or every piece plus the callback in progress (held
/// whole, or released with no handoff). Every unstated fact it needs is named
/// at once.
pub(super) fn pass_tail_blocking(core: &Core, me: &Task) -> Result<Option<TailCharge>, TailStop> {
    let levels: BTreeSet<usize> = core
        .tasks
        .iter()
        .map(|t| t.level)
        .chain(core.tail_pieces.iter().filter_map(|p| p.level))
        .chain(core.boot_level)
        .filter(|l| *l > me.level)
        .collect();
    let is_boot = |l: usize| core.boot_level.is_none_or(|b| b == l);
    let on: BTreeMap<usize, Vec<&TailPiece>> = levels
        .iter()
        .map(|&l| {
            let pieces = core
                .tail_pieces
                .iter()
                .filter(|p| match p.level {
                    Some(at) => at == l,
                    None => is_boot(l),
                })
                .map(|p| &p.piece)
                .collect::<Vec<_>>();
            (l, pieces)
        })
        .filter(|(_, p)| !p.is_empty())
        .collect();
    if on.is_empty() {
        return Ok(None);
    }
    // GitHub #6820 -- the probe is built without the image's knobs, so a
    // measurement build's tail is not the one stated.
    if core.pass_tail_measured {
        return Err(TailStop::Measured(Refusal {
            construct: "built for measurement (`executor.measure_whole_tail`): the pass-tail \
                        behaviour the probe reports is not the one this image runs, so no bound \
                        is given"
                .to_string(),
            rule: MEASURED_RULE,
        }));
    }
    let mut missing = Vec::new();
    let mut gaps = Vec::new();
    let whole = match core.pass_tail {
        Some(p) => Some(p.whole()),
        None => {
            missing.push(Gap {
                dim: "pass-tail-lock",
                reason: "the executor states no pass-tail behaviour (whether it releases its \
                         lock between the pieces at the end of a pass, and whether a release \
                         hands the lock to the most urgent waiter), so the blocking a less \
                         urgent level's pass tail causes has no bound"
                    .to_string(),
            });
            None
        }
    };
    let mut evidence = Vec::new();
    let mut charged = Vec::new();
    let mut worst = 0u64;
    for (&l, pieces) in &on {
        let mut sum = 0u64;
        let mut max = 0u64;
        for p in pieces {
            let Some(c) = piece_c(p, &mut missing, &mut gaps).map_err(TailStop::Refused)? else {
                continue;
            };
            evidence.push(p.evidence.unwrap_or(Evidence::Declared));
            sum += c;
            max = max.max(c);
        }
        let hold = hold_work(
            core,
            l,
            pieces,
            &mut missing,
            &mut gaps,
            &mut evidence,
            &mut charged,
        )
        .map_err(TailStop::Refused)?
        .total();
        let pieces_us = match whole {
            Some(true) => {
                // The callback of this level in progress when the tail began.
                let mut in_progress = 0u64;
                for t in core.tasks.iter().filter(|t| t.level == l) {
                    match effective_c(t) {
                        Ok(Some(c)) => in_progress = in_progress.max(c),
                        Ok(None) => missing.push(unstated_c(t)),
                        Err(r) => return Err(TailStop::Refused(r)),
                    }
                }
                sum + in_progress
            }
            _ => max,
        };
        worst = worst.max(pieces_us + hold);
    }
    if !missing.is_empty() {
        // Each level's hold names the same unstated overhead: once.
        let mut seen = Vec::new();
        missing.retain(|g| {
            let fresh = !seen.contains(g);
            if fresh {
                seen.push(g.clone());
            }
            fresh
        });
        return Err(TailStop::Missing(missing));
    }
    let runs = measured_runs(charged);
    gaps.sort();
    gaps.dedup();
    Ok(Some(TailCharge {
        us: worst,
        added: whole == Some(true),
        evidence: Evidence::weakest(evidence),
        runs,
        gaps,
    }))
}

/// The facts a pass's own work needs, stated at no cost, for tests about
/// something else: every piece at 0 µs with its requests a second apart, an
/// executor that states P-wake with no source of its own, and the hold's own
/// work at 0 µs.
#[cfg(test)]
pub(crate) mod stated {
    use super::{PieceKind, TailPiece};
    use crate::rta::{
        ExecutorFacts, ExecutorPass, Overheads, PassWake, Suspension, Term, TermEvidence,
    };

    /// Every node's pieces at 0 µs, each request a second apart.
    pub(crate) fn pieces(nodes: &[&str]) -> Vec<TailPiece> {
        let mut out = Vec::new();
        for node in nodes {
            for kind in PieceKind::ALL {
                let mut p = TailPiece {
                    c_us: Some(0),
                    suspension: Some(Suspension::None),
                    evidence: Some(crate::evidence::Evidence::Measured),
                    ..TailPiece::unstated(node, kind)
                };
                for r in &mut p.requests {
                    r.min_interarrival_us = Some(1_000_000);
                }
                out.push(p);
            }
        }
        out
    }

    /// An executor that states P-wake with no source of its own.
    pub(crate) fn waking() -> ExecutorPass {
        ExecutorPass {
            pass_wake: Some(PassWake {
                complete: true,
                unattributed: Vec::new(),
                sources: Vec::new(),
            }),
            ..ExecutorPass::default()
        }
    }

    /// Each of `nodes` run by a [`waking`] executor.
    pub(crate) fn executors(nodes: &[&str]) -> ExecutorFacts {
        nodes.iter().map(|n| (n.to_string(), waking())).collect()
    }

    /// `o` with the hold's own work stated at 0 µs.
    pub(crate) fn overheads(mut o: Overheads) -> Overheads {
        let zero = || {
            Some(Term {
                us: 0,
                evidence: TermEvidence::Stated,
            })
        };
        o.pass_chores = zero();
        o.idle_poll = zero();
        o.monitor_check = zero();
        o
    }

    /// The same for a model: each node of `m` launched from its own
    /// component, every built-in service's requests a second apart in the
    /// contract, its pieces at 0 cycles in `profile`, and the image facts
    /// that state P-wake and the hold's own work at 0 µs.
    pub(crate) fn image(
        m: &mut ros_launch_manifest_model::SystemModel,
        profile: &mut crate::wcet::WcetProfile,
    ) -> crate::image_facts::ImageFacts {
        let zero = || crate::wcet::BoundaryWcet {
            suspension: Some(Suspension::None),
            min_observed_cycles: 0,
            max_observed_cycles: 0,
            iterations: 1,
            bound_cycles: None,
            bound_method: None,
        };
        let mut executors = std::collections::BTreeMap::new();
        for (fqn, n) in &mut m.structure.nodes {
            let exe = fqn.trim_start_matches('/').replace('/', "_");
            n.pkg = Some("test".into());
            n.exec = Some(exe.clone());
            executors.insert(crate::rta::component_key("test", &exe), waking());
            profile.pieces.insert(
                fqn.clone(),
                crate::wcet::NodePieces {
                    tick: Some(zero()),
                    parameters: Some(zero()),
                    lifecycle: Some(zero()),
                },
            );
            for kind in PieceKind::ALL {
                for s in kind.services() {
                    m.contracts.srv_endpoints.insert(
                        format!("{fqn}/{s}"),
                        ros_launch_manifest_model::SrvContract {
                            min_interarrival_ms: Some(1000.0),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        crate::image_facts::ImageFacts {
            executors: Some(executors),
            timing: Some(
                toml::from_str(
                    "board = \"test\"\nsource = \"stated\"\nidle_poll_us = 0\n\
                     monitor_check_us = 0\n[pass_chores]\nbase_ns = 0\nper_entry_ns = 0\n\
                     per_slot_ns = 0\nmeasured_entries = 1000\nmeasured_capacity = 1000\n",
                )
                .expect("a timing profile"),
            ),
            ..Default::default()
        }
    }
}
