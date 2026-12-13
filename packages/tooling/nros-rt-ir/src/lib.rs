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
use serde::Serialize;

pub use nros_diagnostic_codes::Diag;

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
        }
    }

    /// This level with the image's contract modes and managed nodes.
    #[must_use]
    pub fn with_modes(mut self, modes: Vec<String>, managed: Vec<String>) -> Self {
        self.modes = modes;
        self.managed = managed;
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

    /// Check the level's invariants. Empty until the validator is written.
    pub fn validate(&self) -> Vec<Finding> {
        Vec::new()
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

    /// Check the level's invariants. Empty until the validator is written.
    pub fn validate(&self) -> Vec<Finding> {
        Vec::new()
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
    /// The board's kernel facts from its timing profile; each unstated term
    /// is `None`.
    pub overheads: Overheads,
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
            overheads: Overheads::default(),
            clock_offsets: Vec::new(),
            startup: Default::default(),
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
    ) -> Self {
        self.kernel_budget = kernel_budget;
        self.arrival_waits_a_pass = arrival_waits_a_pass;
        self.overheads = overheads;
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

    /// Check the level's invariants. Empty until the validator is written.
    pub fn validate(&self) -> Vec<Finding> {
        Vec::new()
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

    /// Every built level's validator findings, in level order.
    pub fn validate(&self) -> Vec<Finding> {
        let mut out = self.tir.validate();
        if let Some(d) = &self.dir {
            out.extend(d.validate());
        }
        if let Some(r) = &self.rir {
            out.extend(r.validate());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
