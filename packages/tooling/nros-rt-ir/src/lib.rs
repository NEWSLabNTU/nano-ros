//! The real-time compiler's levels of intermediate representation.
//!
//! An image's schedule is derived in levels, each adding one kind of fact:
//!
//! - [`Tir`], the timing level: each callback's release, deadline and
//!   execution time with its evidence, independent of any kernel;
//! - [`Dir`], the dispatch level: the preemption levels, ranks and budgets,
//!   shaped for a target but not yet for a kernel;
//! - [`Rir`], the realized level: the priorities, cores and realization
//!   outcomes on this board.
//!
//! An analysis reads the level whose facts it needs, through [`Ir`], and never
//! changes it; only a lowering produces a level. Each level has a validator
//! that runs after the lowering that built it. A failed validation is a bug
//! in the compiler, not in the user's system.
//!
//! Every level type is serialisable and holds its collections in a stable
//! order, so two builds of one image produce the same bytes.

// RFC-0151 D1, D2 and D12 point 8 (the level types and validators live in
// this crate). M3 (#6328, PR A) creates it with the fields today's
// derivation fills; M2 (#6327) extends the structs in place: validators,
// DIR resources (D13) and clusters (D14), and the text form for `--emit`.

use nros_orchestration_ir::{
    budget_request::CallbackBudget,
    callback_rank::CallbackRank,
    callback_record::{CallbackRecord, M1},
    cores::ResolvedCores,
    levels::LevelPlan,
    realization::Realization,
    rta::Overheads,
    rtos_realizer::RealizedNode,
};
use std::collections::{BTreeMap, BTreeSet};

pub mod chain;
pub mod merge;

use nros_orchestration_ir::budget_request::BudgetRequest;
use serde::Serialize;

pub use nros_diagnostic_codes::Diag;

/// What a validator's finding asks of its reader: the level is the compiler's
/// fault, not the system's.
const REPORT_IT: &str = "this is a bug in nano-ros's real-time compiler, not in the system; \
                         report it with the image's system.toml, launch file and contracts";

/// One validator finding about `level`: `subject` breaks `what`.
fn invalid(level: &str, subject: impl Into<String>, what: String) -> Finding {
    Finding {
        diag: Diag::RtLevelInvalid,
        subject: subject.into(),
        message: format!("the {level} level is inconsistent: {what}"),
        help: Some(REPORT_IT),
    }
}

/// A level of the intermediate representation, in lowering order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// The resolved system: the launch model with its contracts and the
    /// image's configuration.
    System,
    /// The timing semantics, independent of any kernel.
    Timing,
    /// The dispatch structure for one target.
    Dispatch,
    /// The realization on one board.
    Realized,
}

/// One finding of a validator or an analysis, coded but not yet leveled: the
/// driver decides its level for the image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// Its code.
    pub diag: Diag,
    /// What it is about: a node, a callback, or `<system>`.
    pub subject: String,
    /// What was found.
    pub message: String,
    /// What to state or change to clear it, when it is more specific than the
    /// code's remedy.
    pub help: Option<&'static str>,
}

/// The timing level: each callback's release, deadline and execution time,
/// with the evidence for each.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Tir {
    /// The callbacks' timing records and the topics each one carries.
    pub m1: M1,
    /// The per-callback record the build reports, one per callback.
    pub callback_records: Vec<CallbackRecord>,
    // RFC-0150 S8.R5r.
    /// Every hazard's budget on its declared terms, in the order
    /// `ftti_budget::hazard_budgets` returns them (hazard key order). The
    /// realized FTTI check re-totals these on the realized level.
    pub hazards: Vec<nros_orchestration_ir::ftti_budget::HazardBudget>,
    // RFC-0150 S7.R11 and S7.R12.
    /// The contract modes the image may switch into, in model order.
    pub modes: Vec<String>,
    /// The image's managed (lifecycle) nodes, which do nothing until
    /// activated.
    pub managed: Vec<String>,
    // RFC-0154 D3 (#6648).
    /// Every callback with more than one input, or with a sampled one, in
    /// node and callback order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub merges: Vec<merge::CallbackMerge>,
    /// Every event chain's input routes, in chain and route order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<merge::Route>,
    // GitHub #6767 (142's review).
    /// Every path's output on every topic the model wires it to, in path and
    /// topic order: each is a write through the RMW's session.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<merge::Write>,
    // GitHub #6820.
    /// Each node's pass-tail pieces with the cost the WCET profile states for
    /// each, in node and kind order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tail: Vec<nros_orchestration_ir::rta::TailPiece>,
    /// The contract monitors' reaction hook: its cost from the WCET profile,
    /// and how many times each place the executor calls it can call it.
    #[serde(skip_serializing_if = "nros_orchestration_ir::rta::ReactionHook::is_quiet")]
    pub reaction_hook: nros_orchestration_ir::rta::ReactionHook,
}

impl Tir {
    /// A timing level over these records, with no hazards.
    pub fn new(m1: M1, callback_records: Vec<CallbackRecord>) -> Self {
        Self {
            m1,
            callback_records,
            hazards: Vec::new(),
            modes: Vec::new(),
            managed: Vec::new(),
            merges: Vec::new(),
            routes: Vec::new(),
            writes: Vec::new(),
            tail: Vec::new(),
            reaction_hook: Default::default(),
        }
    }

    /// This level with its nodes' pass-tail pieces.
    #[must_use]
    pub fn with_tail(mut self, tail: Vec<nros_orchestration_ir::rta::TailPiece>) -> Self {
        self.tail = tail;
        self
    }

    /// This level with the contract monitors' reaction hook.
    #[must_use]
    pub fn with_reaction_hook(mut self, hook: nros_orchestration_ir::rta::ReactionHook) -> Self {
        self.reaction_hook = hook;
        self
    }

    /// This level with the image's contract modes and managed nodes.
    #[must_use]
    pub fn with_modes(mut self, modes: Vec<String>, managed: Vec<String>) -> Self {
        self.modes = modes;
        self.managed = managed;
        self
    }

    /// This level with its merges and its chains' input routes.
    #[must_use]
    pub fn with_merges(
        mut self,
        merges: Vec<merge::CallbackMerge>,
        routes: Vec<merge::Route>,
    ) -> Self {
        self.merges = merges;
        self.routes = routes;
        self
    }

    /// This level with every path's writes.
    #[must_use]
    pub fn with_writes(mut self, writes: Vec<merge::Write>) -> Self {
        self.writes = writes;
        self
    }

    /// This level with the hazards' declared budgets.
    #[must_use]
    pub fn with_hazards(
        mut self,
        hazards: Vec<nros_orchestration_ir::ftti_budget::HazardBudget>,
    ) -> Self {
        self.hazards = hazards;
        self
    }

    /// Check the level's invariants:
    ///
    /// - each callback has exactly one record, so exactly one release;
    /// - no execution time is zero: an unknown one is `None`;
    /// - an execution time has an evidence level exactly when it is known;
    /// - every topic a callback carries names a callback of the level;
    /// - merges are in path order, once each, and each has an input; a
    ///   timer-released merge has no triggering input, and every triggering
    ///   input's callback carries its path;
    /// - every route has a step, one hop into each step, and each chain's
    ///   routes are numbered from 0 in order.
    pub fn validate(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        for (what, records) in [
            ("records", &self.callback_records),
            ("timing records", &self.m1.callbacks),
        ] {
            let mut seen = BTreeSet::new();
            for r in records {
                if !seen.insert((r.node.as_str(), r.callback.as_str())) {
                    out.push(invalid(
                        "timing",
                        &r.callback,
                        format!("the callback has two {what}, so two releases"),
                    ));
                }
            }
        }
        for r in &self.callback_records {
            if r.exec_us == Some(0) {
                out.push(invalid(
                    "timing",
                    &r.callback,
                    "its execution time is zero; an unknown execution time is absent, \
                     never zero"
                        .to_string(),
                ));
            }
            if r.exec_us.is_some() != r.exec_evidence.is_some() {
                out.push(invalid(
                    "timing",
                    &r.callback,
                    format!(
                        "its execution time is {} but its evidence is {}",
                        if r.exec_us.is_some() {
                            "known"
                        } else {
                            "absent"
                        },
                        if r.exec_evidence.is_some() {
                            "stated"
                        } else {
                            "absent"
                        },
                    ),
                ));
            }
        }
        let callbacks: BTreeSet<&str> = self
            .m1
            .callbacks
            .iter()
            .map(|r| r.callback.as_str())
            .collect();
        for (callback, topic) in &self.m1.carries {
            if !callbacks.contains(callback.as_str()) {
                out.push(invalid(
                    "timing",
                    callback,
                    format!("it carries `{topic}` but has no timing record"),
                ));
            }
        }
        out.extend(self.validate_merges());
        out
    }

    /// The merge and route invariants of [`Self::validate`].
    fn validate_merges(&self) -> Vec<Finding> {
        use merge::InputKind;
        let mut out = Vec::new();
        for pair in self.merges.windows(2) {
            if pair[0].callback >= pair[1].callback {
                out.push(invalid(
                    "timing",
                    &pair[1].callback.callback,
                    "the merges are not in path order, or a path is merged twice".to_string(),
                ));
            }
        }
        for m in &self.merges {
            let path = format!("{}/{}", m.callback.node, m.callback.callback);
            if m.inputs.is_empty() {
                out.push(invalid(
                    "timing",
                    &path,
                    "the merge has no input".to_string(),
                ));
            }
            for i in m.inputs.iter().filter(|i| i.kind == InputKind::Triggering) {
                if m.timer.is_some() {
                    out.push(invalid(
                        "timing",
                        &path,
                        format!("a timer releases it, yet `{}` triggers it too", i.topic),
                    ));
                }
                if !self
                    .m1
                    .carries
                    .contains(&(i.callback.clone(), path.clone()))
                {
                    out.push(invalid(
                        "timing",
                        &path,
                        format!(
                            "its input `{}` triggers it, but `{}` does not carry it",
                            i.topic, i.callback
                        ),
                    ));
                }
            }
        }
        let mut next: BTreeMap<&str, usize> = BTreeMap::new();
        for r in &self.routes {
            let index = next.entry(r.chain.as_str()).or_insert(0);
            if r.input_route_index != *index {
                out.push(invalid(
                    "timing",
                    &r.chain,
                    format!("its route {} is numbered {}", index, r.input_route_index),
                ));
            }
            *index += 1;
            if r.steps.is_empty() || r.steps.len() != r.hops.len() {
                out.push(invalid(
                    "timing",
                    &r.chain,
                    format!(
                        "its route {} has {} steps and {} hops; a route has a step and one hop \
                         into each",
                        r.input_route_index,
                        r.steps.len(),
                        r.hops.len()
                    ),
                ));
            }
        }
        out
    }
}

/// The dispatch level: preemption levels, ranks and budgets.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Dir {
    /// The level plan of each core, in core order.
    pub levels: Vec<LevelPlan>,
    /// Each callback's urgency rank.
    pub callback_ranks: Vec<CallbackRank>,
    /// The budget each served callback asks for.
    pub budget_requests: Vec<CallbackBudget>,
}

impl Dir {
    /// A dispatch level over these plans.
    pub fn new(
        levels: Vec<LevelPlan>,
        callback_ranks: Vec<CallbackRank>,
        budget_requests: Vec<CallbackBudget>,
    ) -> Self {
        Self {
            levels,
            callback_ranks,
            budget_requests,
        }
    }

    /// Check the level's invariants:
    ///
    /// - each level's index is its place in its core's plan;
    /// - a level's members are most urgent first, and its threshold is its
    ///   most urgent member's rank;
    /// - each callback group lies in one level on one core, so a mutually
    ///   exclusive group is never split; a node whose groups differ may be in
    ///   several levels, one per set of groups;
    /// - each callback has one rank;
    /// - a reservation's budget is positive and no longer than its period,
    ///   and an enforced budget is positive.
    pub fn validate(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        // Node -> each (core, level, group) it is placed in; `None` is the whole
        // node.
        type At<'a> = (Option<u32>, usize, Option<&'a str>);
        let mut placed: BTreeMap<&str, Vec<At<'_>>> = BTreeMap::new();
        for plan in &self.levels {
            for (k, l) in plan.levels.iter().enumerate() {
                let at = level_name(plan.core, l.index);
                if l.index != k {
                    out.push(invalid(
                        "dispatch",
                        &at,
                        format!("it is level {} of its core but has index {}", k, l.index),
                    ));
                }
                if !l.members.windows(2).all(|w| w[0].rank <= w[1].rank) {
                    out.push(invalid(
                        "dispatch",
                        &at,
                        "its members are not most urgent first".to_string(),
                    ));
                }
                if let Some(top) = l.members.iter().map(|m| m.rank).min()
                    && l.threshold != top
                {
                    out.push(invalid(
                        "dispatch",
                        &at,
                        format!(
                            "its threshold is {} but its most urgent member's rank is {top}",
                            l.threshold
                        ),
                    ));
                }
                for m in &l.members {
                    // A member with no groups stands for the whole node.
                    let here: Vec<Option<&str>> = if m.groups.is_empty() {
                        vec![None]
                    } else {
                        m.groups.iter().map(|g| Some(g.as_str())).collect()
                    };
                    for &(core, index, group) in placed.get(m.node.as_str()).into_iter().flatten() {
                        let shared = here
                            .iter()
                            .find(|&&g| g.is_none() || group.is_none() || g == group);
                        if (core, index) != (plan.core, l.index)
                            && let Some(&g) = shared
                        {
                            let what = match g.or(group) {
                                Some(g) => format!("its group `{g}`"),
                                None => "the node".to_string(),
                            };
                            out.push(invalid(
                                "dispatch",
                                &m.node,
                                format!(
                                    "{what} is in {} and in {}, so its callbacks, which \
                                     exclude each other, are split",
                                    level_name(core, index),
                                    at
                                ),
                            ));
                        }
                    }
                    let entry = placed.entry(&m.node).or_default();
                    entry.extend(here.into_iter().map(|g| (plan.core, l.index, g)));
                }
            }
        }
        let mut ranked = BTreeSet::new();
        for r in &self.callback_ranks {
            if !ranked.insert((r.node.as_str(), r.callback.as_str())) {
                out.push(invalid(
                    "dispatch",
                    &r.callback,
                    "the callback has two ranks".to_string(),
                ));
            }
        }
        for b in &self.budget_requests {
            let bad = match b.request {
                BudgetRequest::Reserve { q_us, p_us } => (q_us == 0 || q_us > p_us)
                    .then(|| format!("its reservation is {q_us} us every {p_us} us")),
                BudgetRequest::Enforce { c_us: 0 } => {
                    Some("its enforced budget is zero".to_string())
                }
                BudgetRequest::Enforce { .. } | BudgetRequest::None => None,
            };
            if let Some(what) = bad {
                out.push(invalid("dispatch", &b.callback, what));
            }
        }
        out
    }
}

/// The name a finding gives a level: `level 2` or `core 1 level 2`.
fn level_name(core: Option<u32>, index: usize) -> String {
    match core {
        Some(c) => format!("core {c} level {index}"),
        None => format!("level {index}"),
    }
}

/// The realized level: the kernel priorities, the cores and how each level
/// was realized on this board.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Rir {
    /// Each node's realized priority and placement.
    pub realized: Vec<RealizedNode>,
    /// How each level's scheduling was realized, and what was not.
    pub realization: Realization,
    /// The image's cores.
    pub cores: ResolvedCores,
    /// Whether the kernel realizes a budget natively.
    pub kernel_budget: bool,
    /// Whether the image's RMW makes an arrival wait one more pass of its
    /// level; `None` when nobody states it.
    pub arrival_waits_a_pass: Option<bool>,
    // GitHub #7573.
    /// How the image's executor detects a missed QoS deadline; `None` when
    /// nobody states it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline_detection: Option<nros_orchestration_ir::image_facts::DeadlineDetection>,
    /// The board's kernel facts from its timing profile; each unstated term
    /// is `None`.
    pub overheads: Overheads,
    // GitHub #6456 (RFC-0151 D18).
    /// The locks inside the image's RMW library, as its backend states them;
    /// `None` when nobody states them (a gap).
    pub rmw_locks: Option<Vec<nros_orchestration_ir::rta::RmwLockFact>>,
    // GitHub #6689.
    /// The RMW backend's own tasks and their work, as it states them; `None`
    /// when nobody states them (a gap).
    pub rmw_tasks: Option<Vec<nros_orchestration_ir::rta::BackendTaskFact>>,
    // GitHub #6767.
    /// What a write under the RMW's socket-writing lock does on the board,
    /// already applied to `rmw_locks` and `rmw_tasks`; the routes read it.
    /// `None` when the board states none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rmw_write: Option<nros_orchestration_ir::timing_profile::WriteSemantics>,
    // GitHub #6852.
    /// Who reads the image's RMW sessions; `None` when nobody states it,
    /// which the analysis takes as the executor's boot worker (the sound
    /// direction).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_drive: Option<nros_orchestration_ir::rta::SessionDrive>,
    // GitHub #6713.
    /// What each node's code set on the executor that runs it, by node FQN;
    /// `None` when nobody states it (a gap on every level).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executors:
        Option<std::collections::BTreeMap<String, nros_orchestration_ir::rta::ExecutorPass>>,
    // RFC-0150 S8.R5r's clock-offset term and S7.R6's per-crossing fact.
    /// For each stamped topic the image judges (an age monitor's, or a
    /// lateness detector's guard), the offset between the clock that wrote
    /// the stamp and the image's epoch clock, in topic order. A topic with no
    /// row is unstated, never one clock.
    pub clock_offsets: Vec<nros_orchestration_ir::clock_offset::StampCrossing>,

    // RFC-0150 S7.R11.
    /// What the image states about its start-up; each unstated part is
    /// `None`.
    pub startup: nros_orchestration_ir::horizons::StartupFacts,

    // RFC-0150 §6.8, S8.R5r's L; #6597.
    /// Every guard topic's hop, one row per (topic, publishing callback,
    /// subscriber), as pure facts; the `hop-bounds` pass bounds them with the
    /// response times ([`nros_orchestration_ir::guard_hops::resolve_hops`]).
    pub guard_hops: Vec<nros_orchestration_ir::guard_hops::GuardHop>,
}

impl Rir {
    /// A realized level over these facts.
    pub fn new(
        realized: Vec<RealizedNode>,
        realization: Realization,
        cores: ResolvedCores,
    ) -> Self {
        Self {
            realized,
            realization,
            cores,
            kernel_budget: false,
            arrival_waits_a_pass: None,
            deadline_detection: None,
            rmw_locks: None,
            rmw_tasks: None,
            rmw_write: None,
            session_drive: None,
            executors: None,
            overheads: Overheads::default(),
            clock_offsets: Vec::new(),
            startup: Default::default(),
            guard_hops: Vec::new(),
        }
    }

    /// The same level, with what the image states about its start-up.
    #[must_use]
    pub fn with_startup(mut self, startup: nros_orchestration_ir::horizons::StartupFacts) -> Self {
        self.startup = startup;
        self
    }

    /// The same level, with the kernel and RMW facts the realization rests
    /// on.
    pub fn with_kernel(
        mut self,
        kernel_budget: bool,
        arrival_waits_a_pass: Option<bool>,
        overheads: Overheads,
        rmw_locks: Option<Vec<nros_orchestration_ir::rta::RmwLockFact>>,
    ) -> Self {
        self.kernel_budget = kernel_budget;
        self.arrival_waits_a_pass = arrival_waits_a_pass;
        self.overheads = overheads;
        self.rmw_locks = rmw_locks;
        self
    }

    // GitHub #7573.
    /// The same level, with how its executor detects a missed QoS deadline.
    #[must_use]
    pub fn with_deadline_detection(
        mut self,
        deadline_detection: Option<nros_orchestration_ir::image_facts::DeadlineDetection>,
    ) -> Self {
        self.deadline_detection = deadline_detection;
        self
    }

    /// The same level, with the RMW backend's stated tasks.
    #[must_use]
    pub fn with_rmw_tasks(
        mut self,
        rmw_tasks: Option<Vec<nros_orchestration_ir::rta::BackendTaskFact>>,
    ) -> Self {
        self.rmw_tasks = rmw_tasks;
        self
    }

    /// The same level, with what a write under the RMW's socket-writing lock
    /// does on the board.
    #[must_use]
    pub fn with_rmw_write(
        mut self,
        rmw_write: Option<nros_orchestration_ir::timing_profile::WriteSemantics>,
    ) -> Self {
        self.rmw_write = rmw_write;
        self
    }

    /// The same level, with who reads the image's RMW sessions.
    #[must_use]
    pub fn with_session_drive(
        mut self,
        session_drive: Option<nros_orchestration_ir::rta::SessionDrive>,
    ) -> Self {
        self.session_drive = session_drive;
        self
    }

    /// The same level, with what each node's code set on its executor.
    #[must_use]
    pub fn with_executors(
        mut self,
        executors: Option<nros_orchestration_ir::rta::ExecutorFacts>,
    ) -> Self {
        self.executors = executors;
        self
    }

    /// What the image's RMW states about its locks and tasks, for the
    /// response-time analysis.
    pub fn rmw(&self) -> nros_orchestration_ir::rta::RmwFacts<'_> {
        nros_orchestration_ir::rta::RmwFacts {
            locks: self.rmw_locks.as_deref(),
            tasks: self.rmw_tasks.as_deref(),
        }
    }

    /// The same level, with its guard topics' hops.
    #[must_use]
    pub fn with_guard_hops(
        mut self,
        guard_hops: Vec<nros_orchestration_ir::guard_hops::GuardHop>,
    ) -> Self {
        self.guard_hops = guard_hops;
        self
    }

    /// The same level, with the stamped topics' clock offsets.
    #[must_use]
    pub fn with_clock_offsets(
        mut self,
        clock_offsets: Vec<nros_orchestration_ir::clock_offset::StampCrossing>,
    ) -> Self {
        self.clock_offsets = clock_offsets;
        self
    }

    /// Check the level's invariants:
    ///
    /// - each level is realized once;
    /// - a node's budget is positive;
    /// - a node is placed on a core the image has.
    pub fn validate(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for l in &self.realization.levels {
            if !seen.insert((l.core, l.level)) {
                out.push(invalid(
                    "realized",
                    level_name(l.core, l.level),
                    "the level is realized twice".to_string(),
                ));
            }
        }
        for n in &self.realized {
            if n.budget_us == Some(0) {
                out.push(invalid(
                    "realized",
                    &n.name,
                    "its budget is zero".to_string(),
                ));
            }
            if let (Some(core), Some(cores)) = (n.core, self.cores.n_cores)
                && core >= u32::from(cores)
            {
                out.push(invalid(
                    "realized",
                    &n.name,
                    format!("it is placed on core {core}, but the image has {cores}"),
                ));
            }
        }
        out
    }
}

/// Every level built for one image. A level is `None` when the level above it
/// stopped with an error, so it was never built.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Ir {
    /// Whether the image is a safety image: its contract supervises a
    /// deadline.
    pub safety: bool,
    /// The timing level, always built.
    pub tir: Tir,
    /// The dispatch level.
    pub dir: Option<Dir>,
    /// The realized level.
    pub rir: Option<Rir>,
}

impl Ir {
    /// The levels built for one image.
    pub fn new(safety: bool, tir: Tir, dir: Option<Dir>, rir: Option<Rir>) -> Self {
        Self {
            safety,
            tir,
            dir,
            rir,
        }
    }

    /// Whether `level` was built.
    pub fn built(&self, level: Level) -> bool {
        match level {
            Level::System | Level::Timing => true,
            Level::Dispatch => self.dir.is_some(),
            Level::Realized => self.rir.is_some(),
        }
    }

    /// Every built level's validator findings, in level order, then the
    /// invariants between levels:
    ///
    /// - each ranked or budgeted callback has a timing record in M1;
    /// - each dispatch level is realized, at its own priority.
    pub fn validate(&self) -> Vec<Finding> {
        let mut out = self.tir.validate();
        if let Some(d) = &self.dir {
            out.extend(d.validate());
            // The whole of M1: ranks and budgets cover every callback S1
            // names, while `callback_records` is the subset the schedule
            // reads (a `once` or `aperiodic` callback is ranked too).
            let timed: BTreeSet<&str> = self
                .tir
                .m1
                .callbacks
                .iter()
                .map(|r| r.callback.as_str())
                .collect();
            let named = d
                .callback_ranks
                .iter()
                .map(|r| (r.callback.as_str(), "ranked"))
                .chain(
                    d.budget_requests
                        .iter()
                        .map(|b| (b.callback.as_str(), "budgeted")),
                );
            for (callback, how) in named {
                if !timed.contains(callback) {
                    out.push(invalid(
                        "dispatch",
                        callback,
                        format!("the callback is {how} but has no timing record"),
                    ));
                }
            }
        }
        if let Some(r) = &self.rir {
            out.extend(r.validate());
            if let Some(d) = &self.dir {
                let realized: BTreeMap<(Option<u32>, usize), i64> = r
                    .realization
                    .levels
                    .iter()
                    .map(|l| ((l.core, l.level), l.priority))
                    .collect();
                for plan in &d.levels {
                    for l in &plan.levels {
                        let at = level_name(plan.core, l.index);
                        match realized.get(&(plan.core, l.index)) {
                            None => out.push(invalid(
                                "realized",
                                &at,
                                "the dispatch level has no realization".to_string(),
                            )),
                            Some(&p) if p != l.priority => out.push(invalid(
                                "realized",
                                &at,
                                format!(
                                    "the dispatch level asks priority {} but is realized at {p}",
                                    l.priority
                                ),
                            )),
                            Some(_) => {}
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_orchestration_ir::{
        budget_request::CallbackBudget,
        callback_rank::{CallbackRank, RankSource},
        callback_record::{CallbackKind, CallbackRecord, ReleaseKind, ReleaseSource, Rule},
        evidence::Evidence,
        levels::{Level as Band, LevelMember, LevelMethod, LevelPlan},
        realization::LevelRealization,
        rtos_realizer::{DimRealization, RealizedNode},
    };

    fn record(callback: &str, exec_us: Option<u64>) -> CallbackRecord {
        CallbackRecord {
            exec_refused: None,
            suspension: None,
            callback: callback.to_string(),
            node: "/n".to_string(),
            kind: CallbackKind::Timer,
            rule: Rule::S1R1,
            release_rule: None,
            release: ReleaseKind::Periodic,
            source: ReleaseSource::TimerRate,
            reason: None,
            period_us: Some(10_000),
            jitter_us: None,
            deadline_us: Some(10_000),
            deadline_stated: false,
            miss: None,
            exec_us,
            exec_evidence: exec_us.map(|_| Evidence::Declared),
            budget_us: None,
            budget_period_us: None,
            inherited_from: Vec::new(),
            service_peers: Vec::new(),
            queue_depth: None,
            queue_shared_by: None,
        }
    }

    fn tir(records: Vec<CallbackRecord>) -> Tir {
        Tir::new(
            M1 {
                callbacks: records.clone(),
                carries: Default::default(),
            },
            records,
        )
    }

    fn member(node: &str, rank: u8) -> LevelMember {
        LevelMember {
            node: node.to_string(),
            groups: Vec::new(),
            rank,
            priority: 5,
            sched_task: None,
        }
    }

    fn band(index: usize, priority: i64, threshold: u8, members: Vec<LevelMember>) -> Band {
        Band {
            index,
            priority,
            threshold,
            members,
            sched_tasks: Vec::new(),
            best_effort: Vec::new(),
        }
    }

    fn plan(levels: Vec<Band>) -> LevelPlan {
        LevelPlan {
            core: None,
            max_levels: 8,
            cap_source: "test",
            method: LevelMethod::PerRank,
            levels,
            degradations: Vec::new(),
        }
    }

    fn rank(callback: &str) -> CallbackRank {
        CallbackRank {
            callback: callback.to_string(),
            node: "/n".to_string(),
            urgency: 0,
            source: RankSource::Path,
        }
    }

    fn realized_at(level: usize, priority: i64) -> LevelRealization {
        LevelRealization {
            core: None,
            level,
            priority,
            outcomes: Default::default(),
        }
    }

    fn node(core: Option<u32>, budget_us: Option<u64>) -> RealizedNode {
        RealizedNode {
            name: "/n".to_string(),
            priority: 5,
            sched_class: "fifo",
            period_us: Some(10_000),
            deadline_us: Some(10_000),
            budget_us,
            core,
            deadline_real: DimRealization::Native,
            budget_real: DimRealization::Native,
            placement_real: DimRealization::Native,
        }
    }

    /// One consistent image: a callback, its rank, one level holding its
    /// node, realized at the level's priority.
    fn consistent() -> Ir {
        let mut rir = Rir::default();
        rir.realization.levels = vec![realized_at(0, 5)];
        rir.realized = vec![node(None, Some(1_000))];
        Ir::new(
            false,
            tir(vec![record("/n/tick", Some(500))]),
            Some(Dir::new(
                vec![plan(vec![band(0, 5, 0, vec![member("/n", 0)])])],
                vec![rank("/n/tick")],
                vec![CallbackBudget {
                    callback: "/n/tick".to_string(),
                    request: BudgetRequest::Reserve {
                        q_us: 1_000,
                        p_us: 10_000,
                    },
                }],
            )),
            Some(rir),
        )
    }

    /// The messages of `ir`'s findings, each checked to be the validator's.
    fn found(ir: &Ir) -> Vec<String> {
        ir.validate()
            .into_iter()
            .inspect(|f| assert_eq!(f.diag, Diag::RtLevelInvalid))
            .map(|f| format!("{}: {}", f.subject, f.message))
            .collect()
    }

    fn one(ir: &Ir, needle: &str) {
        let f = found(ir);
        assert!(
            f.len() == 1 && f[0].contains(needle),
            "expected one finding naming `{needle}`, got {f:#?}"
        );
    }

    #[test]
    fn a_consistent_image_has_no_finding() {
        assert_eq!(found(&consistent()), Vec::<String>::new());
    }

    #[test]
    fn a_callback_recorded_twice_has_two_releases() {
        let mut ir = consistent();
        ir.tir.callback_records.push(record("/n/tick", Some(500)));
        one(&ir, "two records");
    }

    #[test]
    fn a_zero_execution_time_is_refused_and_an_absent_one_is_not() {
        let mut ir = consistent();
        ir.tir.callback_records[0] = record("/n/tick", Some(0));
        one(&ir, "zero");
        ir.tir.callback_records[0] = record("/n/tick", None);
        assert_eq!(found(&ir), Vec::<String>::new());
    }

    #[test]
    fn an_execution_time_without_its_evidence_is_refused() {
        let mut ir = consistent();
        ir.tir.callback_records[0].exec_evidence = None;
        one(&ir, "evidence is absent");
    }

    #[test]
    fn a_carried_topic_of_no_callback_is_refused() {
        let mut ir = consistent();
        ir.tir
            .m1
            .carries
            .insert(("/n/ghost".to_string(), "/t".to_string()));
        one(&ir, "/n/ghost");
    }

    #[test]
    fn a_level_threshold_is_its_most_urgent_rank() {
        let mut ir = consistent();
        ir.dir.as_mut().unwrap().levels[0].levels[0].threshold = 3;
        one(&ir, "threshold is 3");
    }

    #[test]
    fn a_level_index_is_its_place() {
        let mut ir = consistent();
        ir.dir.as_mut().unwrap().levels[0].levels[0].index = 1;
        // Index 1 also has no realization at that index, which is the
        // cross-level check reporting the same fault from below.
        let f = found(&ir);
        assert!(f.iter().any(|m| m.contains("has index 1")), "{f:#?}");
    }

    #[test]
    fn members_are_most_urgent_first() {
        let mut ir = consistent();
        let l = &mut ir.dir.as_mut().unwrap().levels[0].levels[0];
        l.members = vec![member("/a", 1), member("/b", 0)];
        l.threshold = 0;
        one(&ir, "not most urgent first");
    }

    #[test]
    fn a_node_in_two_levels_splits_its_group() {
        let mut ir = consistent();
        let d = ir.dir.as_mut().unwrap();
        d.levels[0]
            .levels
            .push(band(1, 4, 1, vec![member("/n", 1)]));
        ir.rir
            .as_mut()
            .unwrap()
            .realization
            .levels
            .push(realized_at(1, 4));
        one(&ir, "split");
    }

    #[test]
    fn a_node_whose_groups_differ_may_be_in_two_levels_but_a_group_may_not() {
        let with = |groups: &[&str]| LevelMember {
            groups: groups.iter().map(|g| (*g).to_string()).collect(),
            ..member("/n", 1)
        };
        let split = |first: &[&str], second: &[&str]| {
            let mut ir = consistent();
            let d = ir.dir.as_mut().unwrap();
            for m in &mut d.levels[0].levels[0].members {
                if m.node == "/n" {
                    *m = LevelMember {
                        rank: m.rank,
                        ..with(first)
                    };
                }
            }
            d.levels[0].levels.push(band(1, 4, 1, vec![with(second)]));
            ir.rir
                .as_mut()
                .unwrap()
                .realization
                .levels
                .push(realized_at(1, 4));
            ir
        };
        assert!(split(&["ctrl"], &["telemetry"]).validate().is_empty());
        one(
            &split(&["ctrl", "telemetry"], &["telemetry"]),
            "group `telemetry`",
        );
        one(&split(&[], &["telemetry"]), "split");
    }

    #[test]
    fn a_callback_ranked_twice_is_refused() {
        let mut ir = consistent();
        ir.dir
            .as_mut()
            .unwrap()
            .callback_ranks
            .push(rank("/n/tick"));
        one(&ir, "two ranks");
    }

    #[test]
    fn a_reservation_is_positive_and_within_its_period() {
        for (q_us, p_us) in [(0, 10_000), (20_000, 10_000)] {
            let mut ir = consistent();
            ir.dir.as_mut().unwrap().budget_requests[0].request =
                BudgetRequest::Reserve { q_us, p_us };
            one(&ir, "reservation");
        }
        let mut ir = consistent();
        ir.dir.as_mut().unwrap().budget_requests[0].request = BudgetRequest::Enforce { c_us: 0 };
        one(&ir, "enforced budget is zero");
    }

    #[test]
    fn a_ranked_callback_needs_a_timing_record() {
        let mut ir = consistent();
        ir.dir
            .as_mut()
            .unwrap()
            .callback_ranks
            .push(rank("/n/ghost"));
        one(&ir, "ranked but has no timing record");
    }

    /// A callback the schedule does not read (a `once` path's) is still in
    /// M1, and may be ranked and budgeted: that is no inconsistency.
    #[test]
    fn a_ranked_callback_outside_the_schedules_records_is_still_timed() {
        let mut ir = consistent();
        let mut once = record("/n/once", None);
        once.rule = Rule::S1R9;
        ir.tir.m1.callbacks.push(once);
        ir.dir
            .as_mut()
            .unwrap()
            .callback_ranks
            .push(rank("/n/once"));
        assert_eq!(found(&ir), Vec::<String>::new());
    }

    #[test]
    fn every_dispatch_level_is_realized_at_its_priority() {
        let mut ir = consistent();
        ir.rir.as_mut().unwrap().realization.levels[0].priority = 9;
        one(&ir, "realized at 9");
        ir.rir.as_mut().unwrap().realization.levels.clear();
        one(&ir, "no realization");
    }

    #[test]
    fn a_level_is_realized_once() {
        let mut ir = consistent();
        ir.rir
            .as_mut()
            .unwrap()
            .realization
            .levels
            .push(realized_at(0, 5));
        one(&ir, "realized twice");
    }

    #[test]
    fn a_realized_node_has_a_positive_budget_on_a_core_the_image_has() {
        let mut ir = consistent();
        ir.rir.as_mut().unwrap().realized[0] = node(None, Some(0));
        one(&ir, "budget is zero");
        let r = ir.rir.as_mut().unwrap();
        r.realized[0] = node(Some(2), None);
        r.cores.n_cores = Some(2);
        one(&ir, "core 2");
    }

    #[test]
    fn a_level_not_built_is_not_validated() {
        let mut ir = consistent();
        ir.dir
            .as_mut()
            .unwrap()
            .callback_ranks
            .push(rank("/n/tick"));
        ir.dir = None;
        ir.rir = None;
        assert_eq!(found(&ir), Vec::<String>::new());
    }

    #[test]
    fn a_level_not_built_is_reported_as_such() {
        let ir = Ir::new(false, Tir::default(), None, Some(Rir::default()));
        assert!(ir.built(Level::Timing));
        assert!(!ir.built(Level::Dispatch));
        assert!(ir.built(Level::Realized));
    }

    #[test]
    fn levels_are_ordered_by_lowering() {
        assert!(Level::System < Level::Timing);
        assert!(Level::Timing < Level::Dispatch);
        assert!(Level::Dispatch < Level::Realized);
    }

    fn sum_merge(carried: bool) -> Tir {
        use merge::*;
        let model = EventModel::periodic(
            "/a",
            Premised::new(100, Evidence::Declared),
            Premised::new(0, Evidence::Declared),
        );
        let input = |e: &str, t: &str| MergeInput {
            callback: e.to_string(),
            topic: t.to_string(),
            kind: InputKind::Triggering,
            publishers: Vec::new(),
            source: model.clone(),
            queue_depth: None,
            topic_period_us: None,
        };
        let mut m1 = M1 {
            callbacks: vec![record("/f/a", None), record("/f/b", None)],
            carries: Default::default(),
        };
        if carried {
            m1.carries
                .insert(("/f/a".to_string(), "/f/fuse".to_string()));
            m1.carries
                .insert(("/f/b".to_string(), "/f/fuse".to_string()));
        }
        Tir::new(m1, Vec::new()).with_merges(
            vec![CallbackMerge {
                callback: CallbackRef {
                    node: "/f".to_string(),
                    callback: "fuse".to_string(),
                },
                rule: MergeRule::Sum,
                inputs: vec![input("/f/a", "/a"), input("/f/b", "/b")],
                timer: None,
                downstream_min_period_us: None,
            }],
            vec![Route {
                chain: "c".to_string(),
                input_route_index: 0,
                steps: vec![CallbackRef {
                    node: "/f".to_string(),
                    callback: "fuse".to_string(),
                }],
                hops: vec![Hop {
                    topic: "/a".to_string(),
                    kind: InputKind::Triggering,
                }],
                max_latency_us: None,
                miss: None,
            }],
        )
    }

    #[test]
    fn a_consistent_merge_and_route_have_no_finding() {
        assert_eq!(sum_merge(true).validate(), vec![]);
    }

    #[test]
    fn a_triggering_input_that_does_not_carry_its_path_is_refused() {
        let found = sum_merge(false).validate();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].message.contains("`/f/a` does not carry it"),
            "{found:?}"
        );
    }

    #[test]
    fn a_route_without_a_hop_into_each_step_or_misnumbered_is_refused() {
        let mut t = sum_merge(true);
        t.routes[0].hops.clear();
        t.routes[0].input_route_index = 1;
        let found: Vec<String> = t.validate().into_iter().map(|f| f.message).collect();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("route 0 is numbered 1"), "{found:?}");
        assert!(found[1].contains("1 steps and 0 hops"), "{found:?}");
    }

    #[test]
    fn a_timer_merge_with_a_triggering_input_is_refused() {
        let mut t = sum_merge(true);
        t.merges[0].timer = Some(t.merges[0].inputs[0].source.clone());
        let found = t.validate();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].message.contains("a timer releases it"),
            "{found:?}"
        );
    }
}
