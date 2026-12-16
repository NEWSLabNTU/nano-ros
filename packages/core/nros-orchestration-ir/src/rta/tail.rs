// GitHub #6820 -- the work a pass runs after its callbacks, under the
// executor's lock: its blocking on more urgent levels (R1, with the handoff
// addendum), each piece's cost under its own-name boundary (R2), and which
// pieces exist (R4).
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

use super::{Core, Evidence, Gap, Refusal, Task, TermEvidence, effective_c, gap, unstated_c, us};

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

/// The kind of a tail piece, which names its cost boundary
/// (`<node_fqn>/<kind>`) and the levels it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PieceKind {
    /// A component's `tick`: once per pass of the level that runs it.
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

    /// The last segment of its cost boundary.
    #[must_use]
    pub fn segment(self) -> &'static str {
        match self {
            PieceKind::Tick => "tick",
            PieceKind::Parameters => "parameters",
            PieceKind::Lifecycle => "lifecycle",
        }
    }

    /// Its cost boundary on `node`.
    #[must_use]
    pub fn boundary(self, node: &str) -> String {
        format!("{node}/{}", self.segment())
    }

    /// The service servers the executor polls for it at the end of each
    /// pass of the level that serves it.
    fn servers(self) -> u64 {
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
    /// Its wait mid-run as its boundary states it; `None` when unstated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspension: Option<super::Suspension>,
    /// Why its boundary cannot be read as its cost, when it cannot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<String>,
}

impl TailPiece {
    /// The piece of `node` of `kind`, its cost unstated.
    #[must_use]
    pub fn unstated(node: &str, kind: PieceKind) -> Self {
        Self {
            node: node.to_string(),
            kind,
            c_us: None,
            evidence: None,
            suspension: None,
            unreadable: None,
        }
    }
}

/// Every node's tail pieces with the cost `wcet` states for each under its
/// own-name boundary. No source yet observes a piece absent (a component
/// without a `tick`, a node without parameter or lifecycle services), so
/// every node has all three.
///
/// A boundary that is also a path of its node names two things, so it is
/// not read as the piece's cost: the piece stays unstated and says why.
#[must_use]
pub fn tail_pieces(
    model: &ros_launch_manifest_model::SystemModel,
    wcet: Option<&crate::wcet::WcetProfile>,
) -> Vec<TailPiece> {
    let paths = &model.contracts.node_paths;
    let mut out = Vec::new();
    for node in model.structure.nodes.keys() {
        for kind in PieceKind::ALL {
            let key = kind.boundary(node);
            let mut p = TailPiece::unstated(node, kind);
            if paths.contains_key(&key) {
                p.unreadable = Some(format!(
                    "the boundary `{key}` is also a path of `{node}`, so it does not state {}",
                    kind.shown(node)
                ));
            } else if let Some(w) = wcet {
                p.c_us = w.exec_ms(&key).map(crate::callback_record::us_up);
                p.evidence = w.exec_evidence(&key);
                p.suspension = w.suspension(&key);
            }
            out.push(p);
        }
    }
    out
}

/// A tail piece on a core: the level that runs it, `None` for the boot level.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelPiece {
    pub level: Option<usize>,
    #[serde(flatten)]
    pub piece: TailPiece,
}

/// The tail pieces of the nodes `plan` places, each counted as present: a
/// tick on its node's level, the parameter and lifecycle requests on the
/// boot level. Their costs are unstated until [`apply_tail_costs`].
pub(crate) fn plan_pieces(plan: &crate::levels::LevelPlan) -> Vec<LevelPiece> {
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
}

/// The blocking the pass tails of less urgent levels on `me`'s core cause
/// `me`, at most once: the longest over those levels of one hold of their
/// lock. A level whose tail has no piece blocks nothing here.
///
/// One hold is its chores, its idle polls of its served servers, on the boot
/// level the contract-monitor check, and either one piece (released per piece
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
    let ov = &core.overheads;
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
    if ov.pass_chores.is_none() {
        missing.push(gap(
            "kernel-overhead",
            "the board's timing profile states no `pass_chores_us`, the executor's chores \
             under the lock at the end of a pass",
        ));
    }
    let mut evidence = Vec::new();
    let mut charged: Vec<&Option<super::Term>> = vec![&ov.pass_chores];
    let mut worst = 0u64;
    for (&l, pieces) in &on {
        let mut sum = 0u64;
        let mut max = 0u64;
        for p in pieces {
            let shown = p.kind.shown(&p.node);
            if let Some(why) = &p.unreadable {
                missing.push(gap(
                    "execution-time",
                    &format!("no execution time (C) is stated for {shown}: {why}"),
                ));
                continue;
            }
            let c = match (p.c_us, p.suspension) {
                (_, Some(super::Suspension::Unbounded)) => {
                    return Err(TailStop::Refused(Refusal {
                        construct: format!("a wait mid-run with no bound in {shown}"),
                        rule: "a wait mid-run is charged as execution time, so it needs a bound",
                    }));
                }
                (None, _) => {
                    missing.push(gap(
                        "execution-time",
                        &format!(
                            "no execution time (C) is stated for {shown}: no WCET boundary `{}`",
                            p.kind.boundary(&p.node)
                        ),
                    ));
                    continue;
                }
                (Some(c), Some(super::Suspension::Bounded { s_us })) => c + s_us,
                (Some(c), s) => {
                    if s.is_none() {
                        gaps.push(gap(
                            "self-suspension",
                            &format!(
                                "whether {shown} waits mid-run is not stated (`suspension` \
                                 beside its bound), so a wait is not in the bound"
                            ),
                        ));
                    }
                    c
                }
            };
            evidence.push(p.evidence.unwrap_or(Evidence::Declared));
            sum += c;
            max = max.max(c);
        }
        // The servers this level polls when idle, each once per hold.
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
                    "the board's timing profile states no `idle_poll_us`, the cost of one idle \
                     poll of a service server under the lock at the end of a pass",
                ));
                0
            }
        };
        // GitHub #6820 -- the check is charged here beside the chores, which
        // exclude it, so one measured number feeds this term and the realized
        // FTTI check.
        let check = if is_boot(l) {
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
        worst = worst.max(pieces_us + us(&ov.pass_chores) + polls + check);
    }
    if !missing.is_empty() {
        return Err(TailStop::Missing(missing));
    }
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
