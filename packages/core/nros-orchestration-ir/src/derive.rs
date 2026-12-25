//! The DERIVED-schedule core.
//!
//! When a resolved `SystemModel` declares NO `execution.tasks`, the schedule is
//! DERIVED from the contract layer: `mapper_input_from_model` → `chain_aware_rank`
//! → `realize_rtos` produce a per-node RTOS realization, which this module
//! synthesizes into ordinary `[tasks.*]` (`derived-<node>`) + `[[node_overrides]]`
//! rows. Both consumers call this ONE core so the derivation never drifts:
//! - the CLI's `codegen-system` (wraps it with `SystemToml` mutation), and
//! - the `nros::main!` proc-macro (feeds the sched tasks straight into `resolve_sched_tasks`).
//!
//! The core is side-effect free: it RETURNS the degradations + groupless notes
//! rather than printing them, so each caller surfaces them in its own channel
//! (the CLI to stderr, the macro as compile diagnostics).

use std::collections::BTreeMap;

use ros_launch_manifest_model::SystemModel;
use ros_launch_manifest_sched::chain_aware_rank;

use crate::{
    CallbackGroupDecl, CallbackGroupOverride, NodeOverride, SchedTaskDef, SchedTaskRtosSpec,
    mapper_input::mapper_input_from_model,
    priority_plan::PriorityPlan,
    rtos_realizer::{Degradation, SchedCaps, realize_rtos_ranked, sched_caps_for},
};

/// The outcome of deriving a schedule from the contract layer.
#[derive(Debug, Default)]
pub struct DerivedSchedule {
    /// Derived sched task definitions, keyed by sched task name: one per derived level
    /// (`derived-<node>`, or `derived-level-<k>` for a level of several
    /// nodes). These are NEW
    /// sched tasks, for nodes whose groups name no sched task at all; the caller MERGES
    /// them into whatever the model authored (see [`DerivedSchedule`]).
    pub sched_tasks: BTreeMap<String, SchedTaskDef>,
    /// One override per derived node, binding its callback groups to its
    /// level's sched task.
    pub overrides: Vec<NodeOverride>,
    /// Placements ALLOCATED for sched tasks the author NAMED and left
    /// unplaced, keyed by the authored sched task name.
    ///
    /// The caller installs each on the `[tasks.<name>]` it already built from
    /// the model, so the head facts (`class`, `period_us`, `deadline_us`, …)
    /// stay AUTHORED and only the address is allocated. It is a separate field
    /// from [`Self::sched_tasks`] for exactly that reason: a whole `SchedTaskDef` here
    /// would be this function re-deciding facts it was not asked about.
    pub placements: BTreeMap<String, SchedTaskRtosSpec>,
    /// Every guarantee weakening the realizer recorded (fail-loud — the caller
    /// MUST surface these).
    pub degradations: Vec<Degradation>,
    /// Nodes that ranked but declare no callback groups — they stay on the
    /// default sched task (advisory-derived, not authored). One human-readable note
    /// per node; the caller surfaces them.
    pub groupless_notes: Vec<String>,
    /// Every authored placement that WON over one the contract
    /// implied. Authored wins, and it may not win silently.
    pub shadowed: Vec<ShadowedPlacement>,
    /// Every node the contract ranked, as the realizer placed it in the plan
    /// (priority, period, deadline). What a record of the derivation shows
    /// for "why this number": the sched tasks above are built from these.
    pub realized: Vec<crate::rtos_realizer::RealizedNode>,
    /// The nodes allocated above the transport band
    /// because their sched task names it (`above = "transport"`;
    /// [`lift_above_transport`]). Their `realized` priority is the lifted
    /// one.
    pub above_transport: Vec<String>,
    /// Where the supervisor that reacts to a missed supervised deadline
    /// runs: above the transport, one beyond the most urgent lifted node,
    /// or adjacent to the transport when nothing was lifted. `None` when
    /// the contract supervises nothing, or the kernel had no priority left
    /// for it (then a degradation says so).
    pub supervisor_priority: Option<i64>,
    /// The callback record of every callback the
    /// model names: release kind, T or T_min, D, C, and a server's Q/P
    /// ([`crate::callback_record`]). On an image whose contract supervises
    /// nothing, each unanalysable one is also a `unanalysable` degradation;
    /// on one that supervises a deadline it is refused before this runs
    /// ([`crate::callback_record::check_model`]).
    pub callback_records: Vec<crate::callback_record::CallbackRecord>,
    /// The timing records the schedule was derived from, every callback
    /// included, with the execution times this derivation read. The timing
    /// level of the real-time compiler is built from these, so an analysis
    /// sees the same C the ranks and budgets were computed with.
    // #6328: one source for TIR's M1; a second `s1` call could read another
    // WCET profile than the derivation did.
    pub m1: crate::callback_record::M1,
    /// Each node's pass-tail pieces with the cost the same WCET profile
    /// states for each ([`crate::rta::tail_pieces`]).
    pub tail: Vec<crate::rta::TailPiece>,
    /// The contract monitors' reaction hook, its cost from the same WCET
    /// profile and its calls from the model's monitor rows
    /// ([`crate::rta::reaction_hook`]).
    pub reaction_hook: crate::rta::ReactionHook,
    /// u(κ) of every callback of S1's M1, in callback id order
    /// (S4): `callback_records` and the `once` / `aperiodic` callbacks it
    /// leaves out, which are background unless a ranked path runs on them.
    /// The realizer binds each node at its least u
    /// ([`crate::callback_rank::runtime_bound_ranks`]).
    pub callback_ranks: Vec<crate::callback_rank::CallbackRank>,
    /// β(κ) of every callback of M1, in callback id order
    /// (S5.R13 to S5.R15): the only per-callback budget.
    pub budget_requests: Vec<crate::budget_request::CallbackBudget>,
    /// The core count the image's kernel schedules, resolved from the
    /// board descriptor and the build (`crate::cores`). Core placement reads
    /// it.
    pub cores: crate::cores::ResolvedCores,
    /// The preemption levels, one plan per
    /// core: the derived nodes banded under the image's cap, the authored
    /// sched tasks as pins. The realizer's core placement partitions the nodes
    /// first, so no level spans two cores; with nothing placed
    /// there is one plan, `core: None`. Empty when nothing ranked. Each
    /// derived level is one sched task in [`Self::sched_tasks`] (`derived-<node>` when it
    /// holds one node, `derived-level-<k>` or `derived-core<c>-level-<k>` when
    /// it holds several) until the level runners run levels.
    pub levels: Vec<crate::levels::LevelPlan>,
    /// How each level is realized on the port: one outcome per scheduling
    /// dimension, and the safety refusals (S6). Report only: the caller
    /// surfaces `realization.refusals` and `realization.reports`.
    pub realization: crate::realization::Realization,
    /// Why this build must not proceed. The real-time driver codes each one
    /// as a hard error, and every road stops on it.
    pub refusals: Vec<BuildRefusal>,
}

/// One reason the derivation refuses a build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildRefusal {
    /// What is refused: a callback id, or a level.
    pub subject: String,
    pub kind: RefusalKind,
    /// Why, in one line.
    pub reason: String,
}

impl BuildRefusal {
    /// The refusal S1 makes on a safety image of an unanalysable callback:
    /// its reason, and the contract keys that would bound it.
    #[must_use]
    pub fn unanalysable(r: &crate::dispatch::Refusal) -> Self {
        BuildRefusal {
            subject: r.callback.clone(),
            kind: RefusalKind::Unanalysable,
            reason: format!(
                "{}{}",
                r.reason,
                if r.missing_keys.is_empty() {
                    String::new()
                } else {
                    format!("; state {} to bound it", r.missing_keys.join(" or "))
                }
            ),
        }
    }
}

/// The refusal S1 makes of each release derived later in `m1` that
/// `unbounded` says the realized-level fixed point left with no bound, made
/// by the caller that ran that fixed point on a safety image. It is the
/// refusal the S1 stop skipped for it, with the same kind and text, so the
/// build stops on it whatever the image's `[lints]` table says.
#[must_use]
pub fn derived_release_refusals(
    m1: &crate::callback_record::M1,
    unbounded: impl Fn(&str) -> bool,
) -> Vec<BuildRefusal> {
    use crate::callback_record::FixedPointFollows;
    crate::dispatch::safety_refusals(m1, FixedPointFollows::No)
        .iter()
        .filter(|r| {
            m1.callbacks
                .iter()
                .any(|c| c.callback == r.callback && c.release_derived_later())
                && unbounded(&r.callback)
        })
        .map(BuildRefusal::unanalysable)
        .collect()
}

/// The kinds of [`BuildRefusal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalKind {
    /// On an image that supervises a deadline: a callback whose arrivals
    /// nothing bounds, so no response time can be stated for it.
    Unanalysable,
    /// On an image that supervises a deadline: a level whose urgency,
    /// deadline or budget the port does not realize as asked, on a core that
    /// runs a protected callback.
    UnrealizedBound,
}

/// The node FQNs whose contract supervises a deadline: a node path
/// (`contracts.node_paths."<node>/<path>"`) carrying `supervise:`.
pub fn supervised_nodes(model: &SystemModel) -> std::collections::BTreeSet<String> {
    model
        .contracts
        .node_paths
        .iter()
        .filter(|(_, p)| p.supervise.is_some())
        .filter_map(|(k, _)| k.rsplit_once('/').map(|(node, _)| node.to_string()))
        .collect()
}

/// RFC-0079 section 6: does this authored sched task NAME the transport band
/// (`[tasks.<name>] above = "transport"`)?
///
/// Issue 1967. The key is rlm's `SchedTaskDef::above` (`ReservedBand`, a closed
/// set whose one member is `transport`; rlm v0.1.67). rlm refuses a misspelt
/// band at parse, so a sched task that reaches this either named the transport or
/// named nothing.
fn names_the_transport(t: &ros_launch_manifest_sched::TaskDef) -> bool {
    t.above == Some(ros_launch_manifest_sched::ReservedBand::Transport)
}

/// The authored sched tasks that name the transport band AND ask for an allocated
/// priority on this target (rule 2: no platform sub-table at
/// all). A sched task with an authored priority keeps it (rule 1, `above` does
/// not move a number the author wrote); one placed for other boards only is
/// rule 3's error, not a request.
pub fn sched_tasks_named_above_transport(
    model: &SystemModel,
    target_rtos: &str,
) -> std::collections::BTreeSet<String> {
    model
        .execution
        .tasks
        .iter()
        .filter(|(_, t)| {
            names_the_transport(t) && t.platform(target_rtos).is_none() && !authors_any_placement(t)
        })
        .map(|(n, _)| n.clone())
        .collect()
}

/// Crossing into the transport band requires naming it,
/// and the name is `above = "transport"` on the sched task. Nothing else crosses:
/// a node whose contract supervises a deadline (`supervise:`) stays where
/// its rank puts it, which may be below the transport (before, such a node
/// was lifted implicitly).
///
/// `lift` is the set of nodes to allocate ABOVE the reserved transport band
/// (the most urgent members of the sched tasks that name it, see
/// [`derive_sched_tasks_with_named`]). They keep their relative rank: the least
/// urgent takes the priority adjacent to the transport, each more urgent
/// rank the next one out ([`PriorityPlan::slots_above_transport`]); equal
/// ranks share. No room for the ranks: nothing is lifted, and a degradation
/// says so.
///
/// `supervised` is the set of nodes whose contract supervises a deadline.
/// When it is not empty, one priority above the transport is reserved for
/// the supervisor that reacts to a miss: beyond the most urgent lifted rank
/// when something was lifted, else the one adjacent to the transport. The
/// supervisor is the reaction path and publishes on its own, so it runs
/// above the transport whether or not the executor it supervises does. A
/// supervised node left below the transport is recorded (a note: its
/// supervised budget now includes whatever the transport runs meanwhile),
/// and is not moved.
///
/// Returns the lifted node names and the supervisor's priority.
pub fn lift_above_transport(
    nodes: &mut [crate::rtos_realizer::RealizedNode],
    lift: &std::collections::BTreeSet<String>,
    supervised: &std::collections::BTreeSet<String>,
    plan: &PriorityPlan,
    low_number_is_high: bool,
    degradations: &mut Vec<Degradation>,
) -> (Vec<String>, Option<i64>) {
    let Some(transport) = plan.reserved.get("transport").copied() else {
        return (Vec::new(), None);
    };
    let slots = plan.slots_above_transport();
    let candidates: Vec<usize> = (0..nodes.len())
        .filter(|&i| lift.contains(&nodes[i].name))
        .collect();
    // Distinct ranks, MOST urgent first.
    let mut ranks: Vec<i64> = candidates.iter().map(|&i| nodes[i].priority).collect();
    ranks.sort_unstable();
    ranks.dedup();
    if !low_number_is_high {
        ranks.reverse();
    }
    let lifted: Vec<usize> = if slots.len() < ranks.len() {
        for &i in &candidates {
            degradations.push(Degradation {
                node: nodes[i].name.clone(),
                dim: "priority",
                reason: format!(
                    "its sched task names `above = \"transport\"` - but the kernel has {} \
                     priorit{} above the transport for {} rank(s); it stays in pool.app \
                     [{}, {}], below the transport",
                    slots.len(),
                    if slots.len() == 1 { "y" } else { "ies" },
                    ranks.len(),
                    plan.app.lo,
                    plan.app.hi
                ),
            });
        }
        Vec::new()
    } else {
        // ranks[k] (k-th most urgent) -> slots[n - 1 - k] (the least urgent
        // rank adjacent to the transport).
        let n = ranks.len();
        for &i in &candidates {
            let k = ranks
                .iter()
                .position(|&r| r == nodes[i].priority)
                .unwrap_or(0);
            nodes[i].priority = slots[n - 1 - k];
        }
        candidates
    };
    let used = if lifted.is_empty() { 0 } else { ranks.len() };
    let watched: Vec<usize> = (0..nodes.len())
        .filter(|&i| supervised.contains(&nodes[i].name))
        .collect();
    let supervisor = if watched.is_empty() {
        None
    } else {
        slots.get(used).copied()
    };
    for &i in &watched {
        if supervisor.is_none() {
            degradations.push(Degradation {
                node: nodes[i].name.clone(),
                dim: "priority",
                reason: "its contract supervises a deadline, and no priority remains above \
                         the transport for the supervisor that reacts to a miss"
                    .to_string(),
            });
        }
        if !lifted.contains(&i) {
            degradations.push(Degradation {
                node: nodes[i].name.clone(),
                dim: "priority",
                reason: format!(
                    "note: its contract supervises a deadline, and its sched task does not name \
                     `above = \"transport\"`, so its executor runs at {} below the \
                     transport [{}, {}]: the supervised budget includes whatever the \
                     transport runs meanwhile{}",
                    nodes[i].priority,
                    transport.lo,
                    transport.hi,
                    match supervisor {
                        Some(p) => format!("; the supervisor runs at {p}, above the transport"),
                        None => String::new(),
                    }
                ),
            });
        }
    }
    (
        lifted.iter().map(|&i| nodes[i].name.clone()).collect(),
        supervisor,
    )
}

/// An authored priority that took precedence over an allocated one.
///
/// Not a [`Degradation`]: nothing was weakened, a decision was made. But
/// "authored wins" is only a defensible rule while the person who authored the
/// number can see what it beat, so every caller prints one line per row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowedPlacement {
    /// The node whose rank was not used.
    pub node: String,
    /// The authored sched task it is bound to.
    pub sched_task: String,
    /// What `[tasks.<sched_task>.<rtos>] priority` says.
    pub authored: i64,
    /// What the contract's rank would have allocated for it.
    pub allocated: i64,
}

/// Does any node carrying callback groups lack an authored
/// placement for this target? THE predicate that decides whether a derivation
/// runs, in one spelling.
///
/// Before this, three sites asked `model.execution.tasks.is_empty()` instead —
/// `cmd::codegen_system`, `codegen::entry::derive_entry_sched_tasks` and the
/// `nros::main!` macro — and that question is about the TABLE where the rule is
/// about a FACT. Precedence, stated once and per fact:
///
/// 1. `[tasks.<name>.<rtos>]` authored for this target ⇒ **AUTHORED**. Never
///    overwritten; a rank it beat is recorded in
///    [`DerivedSchedule::shadowed`].
/// 2. `[tasks.<name>]` authored with **no** platform sub-table at all ⇒
///    **ALLOCATED** for that sched task ([`DerivedSchedule::placements`]). Naming a
///    sched task is how a binding gets written (`group_tasks = { main = "ctrl" }`);
///    it says nothing about a priority, and the rule is that a priority is
///    allocated rather than authored. So an unplaced sched task is a REQUEST, which
///    is also why this needs no new key in the `[tasks.*]` schema.
/// 3. `[tasks.<name>]` authored with sub-tables for OTHER targets and not this
///    one ⇒ neither. The author did place it, for a different board, and
///    `resolve_sched_tasks` raises `MissingRtosSpec` exactly as before. Reading that
///    as a request would silence a real mistake.
/// 4. the group names no sched task (`DEFAULT_SCHED_TASK`) ⇒ **ALLOCATED** on a derived
///    level ([`DerivedSchedule::sched_tasks`]): these nodes are banded into
///    preemption levels ([`crate::levels`]), one derived sched task per
///    level, `derived-<node>` for a level of one node.
///
/// Rule 4 is what the old table-shaped guard got wrong. A group at
/// `DEFAULT_SCHED_TASK` is a node the author wrote nothing about, and whether it gets
/// a derived placement cannot depend on whether some OTHER node's sched task was
/// authored — which is what `sched_tasks.is_empty()` made it depend on. Measured on
/// a test fixture: one component binding to one authored
/// `[tasks.ctrl.zephyr]` left the other three on the synthesised default sched task
/// at Zephyr priority 0, i.e. ABOVE the transport that feeds them, with their
/// rate contracts unread and nothing printed.
pub fn placement_is_unauthored(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
) -> bool {
    callback_groups
        .values()
        .flatten()
        .any(|g| match model.execution.tasks.get(&g.sched_task) {
            // Rule 4 (and an undeclared name, which `apply_model_execution`
            // refuses before this ever matters).
            None => true,
            // Rules 1-3.
            Some(t) => t.platform(target_rtos).is_none() && !authors_any_placement(t),
        })
}

/// issue 1426 rule 2 — one member's bid for the single priority an authored,
/// unplaced sched task gets: `(node FQN, allocated priority)`.
///
/// A sched task is one thread, so several of these compete and the most urgent wins
/// (see the loop at the end of [`derive_sched_tasks_from_contracts`]). Named because
/// the tuple is the whole reason clippy calls the map's type complex, and a
/// name is the answer it asks for.
type AllocationCandidate<'a> = (&'a str, i64);

/// Has this sched task a platform sub-table for ANY target? The discriminator between
/// rules 2 and 3 above — see [`placement_is_unauthored`].
fn authors_any_placement(t: &ros_launch_manifest_sched::TaskDef) -> bool {
    t.posix.is_some()
        || t.freertos.is_some()
        || t.zephyr.is_some()
        || t.threadx.is_some()
        || t.nuttx.is_some()
}

/// Bare node name from a model FQN (`/ns/node` → `node`).
fn bare(fqn: &str) -> &str {
    fqn.rsplit('/').next().unwrap_or(fqn)
}

/// Derive a per-node RTOS schedule from the model's contract layer. Returns an
/// empty [`DerivedSchedule`] (no sched tasks) when nothing is schedulable — the caller
/// then bakes single-executor exactly as before. `callback_groups` maps a bare node
/// name to its declared groups (from cargo/cmake metadata); a node with none
/// stays on the default sched task.
///
/// This runs WHENEVER [`placement_is_unauthored`] holds, not only
/// on an empty sched task table, and it never overwrites an authored fact. Read that
/// function's doc for the precedence; the three outputs it decides between are
/// [`DerivedSchedule::sched_tasks`] (rule 4), [`DerivedSchedule::placements`]
/// (rule 2) and [`DerivedSchedule::shadowed`] (rule 1).
pub fn derive_sched_tasks_from_contracts(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
) -> DerivedSchedule {
    derive_sched_tasks_in_plan(
        model,
        target_rtos,
        callback_groups,
        &PriorityPlan::for_target(target_rtos),
    )
}

/// [`derive_sched_tasks_from_contracts`], allocating out of a plan the CALLER
/// resolved rather than the one [`PriorityPlan::for_target`] projects from a
/// sched task key.
///
/// For Zephyr, `for_target` is the Kconfig DEFAULTS projection
/// (15 preemptive priorities, one transport task at band 200 -> pool
/// `[5, 14]`), and an image is free to differ: measured, an image with
/// `CONFIG_NUM_PREEMPT_PRIORITIES=32` reserves `[7, 7]` and owns `[8, 31]`,
/// and one with `CONFIG_NROS_ZENOH_READ_PRIORITY=100` reserves `[4, 9]` and
/// owns `[10, 14]`. Against either, the projection's rank 0 (5) is MORE urgent
/// than the transport - a priority inversion. A road that has the image's
/// `.config` in hand (the C/C++ entry and the Zephyr module bake both run at
/// cmake configure time, after Kconfig) resolves the image's own plan with
/// [`PriorityPlan::from_zephyr_dotconfig`] and passes it here.
pub fn derive_sched_tasks_in_plan(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: &PriorityPlan,
) -> DerivedSchedule {
    derive_sched_tasks_with_named(
        model,
        target_rtos,
        callback_groups,
        priority_plan,
        &sched_tasks_named_above_transport(model, target_rtos),
    )
}

/// [`derive_sched_tasks_in_plan`] with the sched tasks that name the transport band
/// given ([`sched_tasks_named_above_transport`] reads them off the
/// model). A sched task is one thread at one priority, its most urgent member's
/// (rule 2), so it is that member's rank that is lifted: every
/// member at the sched task's most urgent rank joins [`lift_above_transport`]'s
/// set, and the others keep their pool ranks, which no thread runs at.
pub fn derive_sched_tasks_with_named(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: &PriorityPlan,
    named_above_transport: &std::collections::BTreeSet<String>,
) -> DerivedSchedule {
    derive_sched_tasks_with_wcet(
        model,
        target_rtos,
        callback_groups,
        priority_plan,
        named_above_transport,
        None,
    )
}

/// [`derive_sched_tasks_with_named`] with a WCET measurement profile: the task
/// records carry C where it declares a bound, and the level derivation's
/// analysed merge (rule 2 of the level rules) engages when every derived callback
/// has one. The bake roads carry the image's profile in its facts instead
/// ([`derive_sched_tasks_in_plan_with_facts`]); this entry point states no
/// other fact about the image.
pub fn derive_sched_tasks_with_wcet(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: &PriorityPlan,
    named_above_transport: &std::collections::BTreeSet<String>,
    wcet: Option<&crate::wcet::WcetProfile>,
) -> DerivedSchedule {
    derive_sched_tasks_with_caps(
        model,
        target_rtos,
        callback_groups,
        priority_plan,
        named_above_transport,
        wcet,
        &mapper_input_from_model(model),
        &sched_caps_for(target_rtos),
        &ImageFacts::default(),
    )
}

// #6319 -- RFC-0071: a core crate names no backend, so the road resolves these.
pub use crate::image_facts::ImageFacts;

/// [`derive_sched_tasks_in_plan`] with the facts the calling road resolved
/// about the image ([`ImageFacts`]), including the WCET profile it selects
/// ([`ImageFacts::wcet`]): the callback records carry C and the suspension
/// where it declares them. The entry and system roads call this; the other
/// entry points state no facts.
pub fn derive_sched_tasks_in_plan_with_facts(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: &PriorityPlan,
    facts: &ImageFacts,
) -> DerivedSchedule {
    derive_sched_tasks_with_caps(
        model,
        target_rtos,
        callback_groups,
        priority_plan,
        &sched_tasks_named_above_transport(model, target_rtos),
        facts.wcet.as_ref(),
        &mapper_input_from_model(model),
        &sched_caps_for(target_rtos),
        facts,
    )
}

/// [`derive_sched_tasks_with_wcet`] over a stated mapper input and board
/// capabilities. Every entry point passes `mapper_input_from_model(model)`
/// and `sched_caps_for(target_rtos)`, whose `n_cores` is `None`: the core
/// count comes from the priority plan instead (the board descriptor and the
/// build, `crate::cores`). Core placement needs that count and a C for every
/// callback (the WCET profile); a test states them here to reach it.
#[allow(clippy::too_many_arguments)]
fn derive_sched_tasks_with_caps(
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: &PriorityPlan,
    named_above_transport: &std::collections::BTreeSet<String>,
    wcet: Option<&crate::wcet::WcetProfile>,
    input: &ros_launch_manifest_sched::MapperInput,
    caps: &SchedCaps,
    facts: &ImageFacts,
) -> DerivedSchedule {
    // phase-509 P4 (RFC-0108 D1) - the callback record, and its report on an
    // image that supervises nothing. Before the rank, so an image with
    // nothing to rank still reports an unbounded input.
    let callback_records = crate::callback_record::callback_records(model, wcet);
    let m1 = crate::callback_record::s1(model, wcet);
    let tail = crate::rta::tail_pieces(model, wcet);
    let reaction_hook = crate::rta::reaction_hook(model, wcet, &m1);
    // On a safety image an unanalysable callback refuses the build (S1/S2);
    // elsewhere it is reported.
    let mut refusals: Vec<BuildRefusal> = Vec::new();
    let unanalysable = if supervised_nodes(model).is_empty() {
        crate::callback_record::unanalysable_degradations(&callback_records)
    } else {
        // GitHub #6812 -- the derivation is lowered by the real-time
        // driver, whose fixed point follows on this image, so a release
        // derived later is its: the driver refuses one it leaves unbounded
        // (`derived_release_refusals`).
        let follows = crate::callback_record::FixedPointFollows::Yes;
        refusals.extend(
            crate::dispatch::safety_refusals(&m1, follows)
                .iter()
                .map(BuildRefusal::unanalysable),
        );
        Vec::new()
    };
    let ranked = chain_aware_rank(input);
    // RFC-0150 S4: the callbacks' urgency, projected from the path ranking,
    // and the one rank per node the runtime binds today.
    let callback_ranks = crate::callback_rank::callback_ranks(&ranked, input, &m1);
    let budget_requests = crate::budget_request::budget_requests(&m1, model);
    let node_ranks = crate::callback_rank::runtime_bound_ranks(&callback_ranks);
    // GitHub #6307 -- the image's core count: the board's reaches every road
    // through the facts; a plan that states one (none does yet) keeps it.
    // Resolved before the early return, so an image with nothing to rank
    // still records how many cores it has.
    let cores = crate::cores::Cores {
        board: priority_plan
            .cores
            .board
            .or(facts.board_cores.and_then(crate::cores::BoardCores::count)),
        build: priority_plan.cores.build,
    };
    if node_ranks.is_empty() {
        return DerivedSchedule {
            cores: cores.resolve(),
            degradations: unanalysable,
            refusals,
            callback_records,
            m1,
            tail,
            reaction_hook,
            callback_ranks,
            budget_requests,
            ..Default::default()
        };
    }

    // Issue 0951 — the per-deploy `edf` / `cores` knobs are GONE, because they
    // were never reachable.
    //
    // They read `Deploy.extra`, and no AUTHORING path writes those keys. The
    // resolver's placement branches write `host_name` on the host path and
    // kind/target/framework/profile/optimize/features/deploy_name on the
    // deprecated deploy one — never `edf` or `cores` — and upstream's
    // `DeployBlock` is `deny_unknown_fields`, so a `system.toml` cannot carry
    // them either.
    //
    // Precisely: the only way to reach the knob was to hand-edit a resolved
    // model, and a model is a BUILD ARTIFACT that `check-no-tracked-models`
    // forbids committing (issue 0380 was exactly four such hand-edits). So the
    // knob was reachable, but only from a file nobody is allowed to keep — and
    // the "unanimous-or-error" check guarding it therefore guarded an override
    // that no supported input could request.
    //
    // Issue 0259 wants exactly this override to exist. Whoever builds it needs
    // an AUTHORING path first (a real table with a real reader), not this
    // plumbing — which is why deleting it is the honest move: keeping it made
    // a knob that does nothing look supported. So `caps.n_cores` is `None`
    // on every entry point; the count that authoring path now gives is the
    // board descriptor's (`crate::cores`), read below.
    // phase-459 W4 (issue 1427) - the priority is ALLOCATED out of the board's
    // address plan, not read off the rank. Issue 1508 - the plan is the
    // caller's: `derive_sched_tasks_from_contracts` passes the sched task key's projection,
    // a road holding the image's `.config` passes the image's own.
    let mut plan = realize_rtos_ranked(&node_ranks, input, caps, priority_plan);
    // RFC-0079 section 6 - a sched task that names the transport band is
    // allocated above it; nothing else crosses (issue 1967).
    let mut lift = std::collections::BTreeSet::new();
    for sched_task in named_above_transport {
        if !priority_plan.reserved.contains_key("transport") {
            plan.degradations.push(Degradation {
                node: format!("[tasks.{sched_task}]"),
                dim: "priority",
                reason: format!(
                    "the sched task names `above = \"transport\"`, but the plan for this \
                     target ({target_rtos:?}) reserves no transport band: it is \
                     allocated in pool.app [{}, {}]",
                    priority_plan.app.lo, priority_plan.app.hi
                ),
            });
            continue;
        }
        let members: Vec<&crate::rtos_realizer::RealizedNode> = plan
            .nodes
            .iter()
            .filter(|n| {
                callback_groups
                    .get(bare(&n.name))
                    .is_some_and(|gs| gs.iter().any(|g| &g.sched_task == sched_task))
            })
            .collect();
        let lead = if caps.low_number_is_high {
            members.iter().map(|n| n.priority).min()
        } else {
            members.iter().map(|n| n.priority).max()
        };
        if let Some(lead) = lead {
            lift.extend(
                members
                    .iter()
                    .filter(|n| n.priority == lead)
                    .map(|n| n.name.clone()),
            );
        }
    }
    let (above_transport, supervisor_priority) = lift_above_transport(
        &mut plan.nodes,
        &lift,
        &supervised_nodes(model),
        priority_plan,
        caps.low_number_is_high,
        &mut plan.degradations,
    );
    plan.degradations.extend(unanalysable);
    let mut out = DerivedSchedule {
        degradations: plan.degradations.clone(),
        refusals,
        realized: plan.nodes.clone(),
        above_transport,
        supervisor_priority,
        callback_records,
        m1: m1.clone(),
        tail: tail.clone(),
        reaction_hook: reaction_hook.clone(),
        callback_ranks,
        budget_requests,
        ..Default::default()
    };

    // issue 1426 rule 2 — authored sched task name -> the members whose ranks are
    // candidates for the one priority that sched task's single thread gets.
    let mut unplaced: BTreeMap<String, Vec<AllocationCandidate<'_>>> = BTreeMap::new();

    // phase-509 P5 (RFC-0108 D4) - rule 4 no longer makes a sched task per node:
    // the nodes no sched task binds are collected here, banded into levels below,
    // and each derived level is one sched task. Authored sched tasks (rules 1 and 2) are
    // the levels' pins: `pins` keeps each one's authored priority, authored
    // core and members.
    let mut free: Vec<(&crate::rtos_realizer::RealizedNode, Vec<&CallbackGroupDecl>)> = Vec::new();
    // Each pinned node with the ids of its groups the pin runs (#6668).
    type Pin<'n> = (
        Option<i64>,
        Option<u32>,
        Vec<(&'n crate::rtos_realizer::RealizedNode, Vec<String>)>,
    );
    let mut pins: BTreeMap<String, Pin<'_>> = BTreeMap::new();

    for n in &plan.nodes {
        let node = bare(&n.name).to_string();
        // A ranked node with no declared callback groups has nothing for the
        // gating executor to bind — it stays on the default sched task (loud note).
        let Some(groups) = callback_groups.get(&node).filter(|g| !g.is_empty()) else {
            out.groupless_notes.push(n.name.clone());
            continue;
        };

        // issue 1426 — split this node's groups by what the author said about
        // the sched task each one NAMES. The four rules are stated once, on
        // `placement_is_unauthored`; this is where they are applied.
        let mut unbound: Vec<&CallbackGroupDecl> = Vec::new();
        for g in groups.iter() {
            match model.execution.tasks.get(&g.sched_task) {
                // Rule 4 — the group names no sched task (`DEFAULT_SCHED_TASK`), or names
                // one `apply_model_execution` will refuse as undeclared.
                None => unbound.push(g),
                Some(t) => {
                    if let Some(authored) = t.platform(target_rtos) {
                        // Rule 1 — AUTHORED wins, and says what it beat.
                        out.shadowed.push(ShadowedPlacement {
                            node: node.clone(),
                            sched_task: g.sched_task.clone(),
                            authored: crate::priority_level(authored.priority),
                            allocated: n.priority,
                        });
                        let pin = pins.entry(g.sched_task.clone()).or_insert((
                            Some(crate::priority_level(authored.priority)),
                            authored.core,
                            Vec::new(),
                        ));
                        match pin.2.iter_mut().find(|(m, _)| m.name == n.name) {
                            Some((_, ids)) => ids.push(g.id.clone()),
                            None => pin.2.push((n, vec![g.id.clone()])),
                        }
                    } else if authors_any_placement(t) {
                        // Rule 3 — placed, for another board. `resolve_sched_tasks`
                        // raises `MissingRtosSpec`; silencing it here would
                        // turn a real mistake into a derived number.
                    } else {
                        // Rule 2 — NAMED and unplaced: an allocation request.
                        unplaced
                            .entry(g.sched_task.clone())
                            .or_default()
                            .push((n.name.as_str(), n.priority));
                        let pin =
                            pins.entry(g.sched_task.clone())
                                .or_insert((None, None, Vec::new()));
                        match pin.2.iter_mut().find(|(m, _)| m.name == n.name) {
                            Some((_, ids)) => ids.push(g.id.clone()),
                            None => pin.2.push((n, vec![g.id.clone()])),
                        }
                    }
                }
            }
        }
        if !unbound.is_empty() {
            free.push((n, unbound));
        }
    }

    // Issue 1285 follow-up. `target_rtos` is a sched task KEY (the output of
    // `sched_task_rtos_key`, or `""` for a board with no RTOS), so it is matched
    // EXACTLY. For a no-RTOS board a derived level has no
    // `[tasks.<name>.<rtos>]` sub-table to live in: such a node stays on the
    // default sched task, and the degradation record says so.
    if !free.is_empty() && !rtos_slot_exists(target_rtos) {
        for (n, _) in &free {
            out.degradations.push(Degradation {
                node: n.name.clone(),
                dim: "sched_task",
                reason: format!(
                    "the target (sched task key {target_rtos:?}) has no RTOS family, so a derived \
                     sched task has no `[tasks.<name>.<rtos>]` sub-table and no task to run \
                     on; the node stays on the default sched task"
                ),
            });
        }
        free.clear();
    }

    // phase-509 P5 (RFC-0108 D4) - the levels: the free nodes banded, the
    // authored sched tasks pinned, the cap the image's or the platform's.
    //
    // Issue 0259 - partition first, then band each core. The placement
    // derived below (RFC-0150 S2.R13) is the partition, and one
    // `derive_levels` call never spans two cores' scheduling domains
    // (RFC-0108 D3). One call over every free node let a merged level carry
    // members placed on different cores onto its lead's core,
    // and counted other cores' nodes as same-core preemption.
    //
    // Unpinned nodes (`core: None`) can run on any core, so they form their
    // own group, and that group sees every pin. A placed core sees the pins
    // authored for it and the unpinned ones. When unpinned work sits beside
    // placed work, no single call sees all the interference on a core, so the
    // analysed merge is off in every group (`floating_interference`). With
    // nothing placed - every bake road today - there is one group, `None`,
    // with every pin: the single call this replaced.
    let supervised = supervised_nodes(model);
    let most_urgent = |ps: &mut dyn Iterator<Item = i64>| {
        if caps.low_number_is_high {
            ps.min()
        } else {
            ps.max()
        }
    };
    // The image's core count: the build's, never more than the board's,
    // and a pin it cannot check is a finding (`crate::cores`).
    let pinned_cores: Vec<u32> = pins.values().filter_map(|(_, core, _)| *core).collect();
    out.cores = cores.resolve();
    out.degradations
        .extend(crate::cores::core_findings(cores, &pinned_cores));
    out.degradations.extend(crate::cores::unstated_count(
        &out.cores,
        facts.board_cores == Some(crate::cores::BoardCores::Host),
    ));
    let (max_levels, cap_source) = match priority_plan.max_levels {
        Some(n) => (n, "image"),
        None => (
            crate::levels::default_max_levels(target_rtos, priority_plan),
            "platform",
        ),
    };
    let ranked_priorities: Vec<i64> = plan.nodes.iter().map(|n| n.priority).collect();
    let level_node =
        |(n, groups): &(&crate::rtos_realizer::RealizedNode, Vec<&CallbackGroupDecl>)| {
            crate::levels::LevelNode {
                node: n.name.clone(),
                groups: groups.iter().map(|g| g.id.clone()).collect(),
                priority: n.priority,
                protected: if supervised.contains(&n.name) {
                    Some("supervised")
                } else if n.deadline_us.is_some() {
                    Some("deadline")
                } else {
                    None
                },
            }
        };
    let pin_band =
        |sched_task: &String,
         authored: &Option<i64>,
         members: &[(&crate::rtos_realizer::RealizedNode, Vec<String>)]| {
            let priority =
                authored.or_else(|| most_urgent(&mut members.iter().map(|(m, _)| m.priority)))?;
            Some(crate::levels::PinnedBand {
                sched_task: sched_task.clone(),
                priority,
                members: members
                    .iter()
                    .map(|(m, groups)| crate::levels::LevelNode {
                        node: m.name.clone(),
                        groups: groups.clone(),
                        priority: m.priority,
                        protected: None,
                    })
                    .collect(),
            })
        };

    // RFC-0150 S2.R13 - on a multicore target with affinity, the free nodes
    // are placed core by core, a core accepted only where the response-time
    // analysis of its levels finds no miss. The core count is the board's and
    // the build's (`crate::cores`), so an image that states one core, or none,
    // places nothing.
    let n_cores = caps.n_cores.or(out.cores.n_cores).unwrap_or(1);
    let mut placed: BTreeMap<String, u32> = BTreeMap::new();
    if caps.affinity && n_cores >= 2 && !free.is_empty() {
        let free_nodes: Vec<crate::levels::LevelNode> = free.iter().map(level_node).collect();
        let pinned: Vec<(Option<u32>, crate::levels::PinnedBand)> = pins
            .iter()
            .filter_map(|(t, (authored, core, members))| {
                Some((*core, pin_band(t, authored, members)?))
            })
            .collect();
        // GitHub #6713 -- the components' executor settings, on the nodes
        // that launch them.
        let executors = facts
            .executors
            .as_ref()
            .map(|c| crate::rta::executors_by_node(model, c));
        let p = crate::placement::place_by_analysis(
            &free_nodes,
            &pinned,
            u32::from(n_cores),
            &crate::placement::Analysis {
                m1: &out.callback_records,
                max_levels,
                cap_source,
                low_number_is_high: caps.low_number_is_high,
                time_slicing: crate::levels::time_slices_equal_priorities(target_rtos),
                ranked_priorities: &ranked_priorities,
                budget_native: caps.reservation,
                // #6319 -- the road's answer, never a lookup here (RFC-0071).
                slot_rmw: facts.arrival_waits_a_pass,
                // #6305, #6328 -- the board's timing profile, as the road
                // resolved it.
                overheads: facts
                    .timing
                    .as_ref()
                    .map(crate::timing_profile::TimingProfile::overheads)
                    .unwrap_or_default(),
                // GitHub #6456, #6689 -- the backend's stated locks and
                // tasks, as the road resolved them.
                rmw: crate::rta::RmwFacts {
                    locks: facts.rmw_locks.as_deref(),
                    tasks: facts.rmw_tasks.as_deref(),
                },
                // GitHub #6713 -- what each node's code set on its executor.
                executors: executors.as_ref(),
                // GitHub #6820 -- the pass-tail pieces' costs.
                tail: &tail,
                // GitHub #6820 R6 -- the reaction hook's cost and calls.
                reaction_hook: &reaction_hook,
            },
        );
        out.degradations.extend(p.degradations);
        for r in &mut out.realized {
            if let Some(c) = p.cores.get(&r.name) {
                r.core = Some(*c);
                r.placement_real = crate::rtos_realizer::DimRealization::Native;
            }
        }
        placed = p.cores;
    }
    let core_of = |n: &crate::rtos_realizer::RealizedNode| placed.get(&n.name).copied().or(n.core);
    let mut cores: std::collections::BTreeSet<Option<u32>> =
        free.iter().map(|(n, _)| core_of(n)).collect();
    if !cores.contains(&None) {
        // A pin authored for a core no free node is placed on still needs a
        // plan to be recorded in.
        cores.extend(pins.values().filter_map(|(_, core, _)| core.map(Some)));
    }
    if cores.is_empty() {
        cores.insert(None);
    }
    let floating_interference = cores.len() > 1 && cores.contains(&None);
    for core in cores {
        let level_nodes: Vec<crate::levels::LevelNode> = free
            .iter()
            .filter(|(n, _)| core_of(n) == core)
            .map(level_node)
            .collect();
        let pinned: Vec<crate::levels::PinnedBand> = pins
            .iter()
            .filter(|(_, (_, pin_core, _))| {
                core.is_none() || pin_core.is_none() || *pin_core == core
            })
            .filter_map(|(sched_task, (authored, _, members))| {
                pin_band(sched_task, authored, members)
            })
            .collect();
        let levels = crate::levels::derive_levels(&crate::levels::LevelInput {
            core,
            floating_interference,
            free: &level_nodes,
            pinned: &pinned,
            callback_records: &out.callback_records,
            max_levels,
            cap_source,
            low_number_is_high: caps.low_number_is_high,
            time_slicing: crate::levels::time_slices_equal_priorities(target_rtos),
            ranked_priorities: &ranked_priorities,
            budget_native: caps.reservation,
        });
        out.degradations.extend(levels.degradations.iter().cloned());

        for level in &levels.levels {
            let members: Vec<&(&crate::rtos_realizer::RealizedNode, Vec<&CallbackGroupDecl>)> =
                level
                    .derived_members()
                    .filter_map(|m| free.iter().find(|(n, _)| n.name == m.node))
                    .collect();
            if members.is_empty() {
                continue;
            }
            // D4 rule 8 put these nodes on an authored sched task's level: bind
            // their groups to that sched task.
            let sched_task_name = match level.sched_tasks.first() {
                Some(t) => t.clone(),
                None => {
                    let name = match (members.as_slice(), core) {
                        // One node: the sched task keeps the node's name, as before.
                        ([(n, _)], _) => format!("derived{}", n.name.replace('/', "-")),
                        (_, None) => format!("derived-level-{}", level.index),
                        // Level indices restart on every core.
                        (_, Some(c)) => format!("derived-core{c}-level-{}", level.index),
                    };
                    out.sched_tasks.insert(
                        name.clone(),
                        level_sched_task(&members, core, target_rtos, &mut out.degradations),
                    );
                    name
                }
            };
            for (n, groups) in &members {
                out.overrides.push(NodeOverride {
                    name: bare(&n.name).to_string(),
                    callback_groups: groups
                        .iter()
                        .map(|g| CallbackGroupOverride {
                            id: g.id.clone(),
                            sched_task: sched_task_name.clone(),
                        })
                        .collect(),
                });
            }
        }
        out.levels.push(levels);
    }

    // RFC-0150 S6 - every level's outcome per dimension, and the levels whose
    // degraded bound refuses a safety image (S6.R8).
    let protected = crate::budget_request::protected_callbacks(&m1, model);
    let facts = crate::realization::level_facts(&out.levels, &m1, &out.budget_requests, &protected);
    out.realization = crate::realization::realize(&facts, caps, !supervised.is_empty());
    for r in &out.realization.refusals {
        out.refusals.push(BuildRefusal {
            subject: match r.core {
                Some(c) => format!("level {} on core {c}", r.level),
                None => format!("level {}", r.level),
            },
            kind: RefusalKind::UnrealizedBound,
            reason: format!(
                "its {} is not realized as asked ({}), and this core runs protected \
                 callbacks whose bound depends on it: {}",
                r.dim.as_str(),
                r.reason,
                r.protected.join(", ")
            ),
        });
    }

    // issue 1426 rule 2 — one priority per NAMED, unplaced sched task.
    //
    // A sched task is one thread, so it has one address however many nodes bind to
    // it: it takes the MOST URGENT rank among its members, because the
    // alternative is running an urgent node at a relaxed node's priority. When
    // the members do not agree, the author collapsed two ranks into one sched task
    // and lost the rate-monotonic split between them — that is a weakened
    // guarantee, so it is a recorded `Degradation` and not a comment here.
    for (sched_task, mut members) in unplaced {
        // Most urgent first, in the BOARD's direction. `RealizedNode::priority`
        // is already flipped for `low_number_is_high`, so the comparison has to
        // ask the caps rather than assume a direction.
        members.sort_by(|a, b| {
            if caps.low_number_is_high {
                a.1.cmp(&b.1)
            } else {
                b.1.cmp(&a.1)
            }
        });
        let (leader, priority) = members[0];
        // phase-509 P1 (RFC-0108 D4 rule 5): one degradation per member whose
        // rank the sched task does not keep, not only the first. A node with two
        // groups on this sched task is one member, so it is reported once; the
        // stable sort keeps the order the members were met in among equals.
        let mut reported: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for &(other, relaxed) in members.iter().skip(1) {
            if relaxed == priority || !reported.insert(other) {
                continue;
            }
            out.degradations.push(Degradation {
                node: other.to_string(),
                dim: "sched_task",
                reason: format!(
                    "`[tasks.{sched_task}]` states no priority for this board, so one is \
                     allocated from the contract - but its members do not share a \
                     rank: `{leader}` would take {priority} and this node {relaxed}. \
                     One sched task is one thread at one priority, so the sched task takes the \
                     more urgent of the two and the rate-monotonic split between \
                     them is lost. Name a second sched task to keep it."
                ),
            });
        }
        if !rtos_slot_exists(target_rtos) {
            out.degradations.push(Degradation {
                node: leader.to_string(),
                dim: "sched_task",
                reason: format!(
                    "the target (sched task key {target_rtos:?}) has no RTOS family, so the \
                     unplaced `[tasks.{sched_task}]` has no `[tasks.{sched_task}.<rtos>]` sub-table \
                     to allocate a priority into; `resolve_sched_tasks` will refuse it"
                ),
            });
            continue;
        }
        out.placements.insert(
            sched_task,
            SchedTaskRtosSpec {
                priority: crate::Priority::Level(priority),
                cpus: None,
                nice: None,
                uclamp: None,
                // A kernel threshold is authored, never allocated: RFC-0108
                // derives thresholds per level (`levels.rs`), not per sched task.
                preempt_threshold: None,
                // Everything else stays AUTHORED on the `[tasks.<name>]`
                // head — see `DerivedSchedule::placements`. Spelled out rather
                // than `..Default::default()`, because a defaulted `priority`
                // would be a silent 0 and 0 is a legal Zephyr priority.
                stack_bytes: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            },
        );
    }
    out
}

/// The tier one derived level runs as until the level runners land
/// (phase-509 P9): one thread at the band's most urgent priority. A level of
/// one node is exactly the sched task rule 4 always made for it. A level of several
/// takes the tightest period and deadline among them; a per-node sporadic
/// budget cannot be enforced on a shared thread, so it is dropped with a
/// `budget` degradation naming the node.
fn level_sched_task(
    members: &[&(&crate::rtos_realizer::RealizedNode, Vec<&CallbackGroupDecl>)],
    core: Option<u32>,
    target_rtos: &str,
    degradations: &mut Vec<Degradation>,
) -> SchedTaskDef {
    let lead = members[0].0;
    let one = members.len() == 1;
    let min_of = |f: &dyn Fn(&crate::rtos_realizer::RealizedNode) -> Option<u64>| {
        members.iter().filter_map(|(n, _)| f(n)).min()
    };
    let deadline_us = min_of(&|n| n.deadline_us);
    let period_us = min_of(&|n| n.period_us);
    let budget_us = if one {
        lead.budget_us
    } else {
        for (n, _) in members {
            if let Some(b) = n.budget_us {
                degradations.push(Degradation {
                    node: n.name.clone(),
                    dim: "budget",
                    // RFC-0108 D4.
                    reason: format!(
                        "its sporadic budget of {b}us is not enforced: it shares a \
                         derived level with other nodes, and one budget \
                         on the level's thread would throttle them too"
                    ),
                });
            }
        }
        None
    };
    let spec = SchedTaskRtosSpec {
        priority: crate::Priority::Level(lead.priority),
        cpus: None,
        nice: None,
        uclamp: None,
        stack_bytes: None,
        // RFC-0108's threshold is the level's (`Level::threshold`); a kernel
        // threshold reaches a sched task only when authored.
        preempt_threshold: None,
        // Time-slicing is not a derived dim (no contract fact implies
        // round-robin); an authored `time_slice_us` is the only source.
        time_slice_us: None,
        // phase-330 W1.a — placement/policy dims are AUTHORED, never
        // derived: nothing in a contract fact implies a core pin or a
        // sporadic budget. Left unset so a derived sched task stays a plain
        // priority sched task.
        core: None,
        deadline_us: None,
        budget_us: None,
        period_us: None,
        // sched_class deliberately unset: the runtime consumes the GENERIC
        // policy (class/period/budget/deadline → SchedContext; on Zephyr
        // class+deadline → kernel EDF). The realizer's internal vocab
        // ("edf"/"sporadic") is not the sub-table's POSIX-class vocab.
        sched_class: None,
    };
    let mut def = SchedTaskDef {
        class: Some(
            if deadline_us.is_some() || budget_us.is_some() {
                "real_time"
            } else {
                "best_effort"
            }
            .to_string(),
        ),
        period_us,
        budget_us,
        deadline_us,
        // The level's core: every member was placed there (issue 0259).
        core,
        ..Default::default()
    };
    let slot = match target_rtos {
        "zephyr" => &mut def.zephyr,
        "freertos" => &mut def.freertos,
        "threadx" => &mut def.threadx,
        "nuttx" => &mut def.nuttx,
        "rtic" => &mut def.rtic,
        _ => &mut def.posix,
    };
    *slot = Some(spec);
    def
}

/// Does `target_rtos` name an RTOS family with a `[tasks.<name>.<rtos>]`
/// sub-table to install a placement into? The same question the `slot` match
/// above answers for rule 4; a board with no family (sched task key `""`) gets
/// neither, and the realizer's degradation record says so.
fn rtos_slot_exists(target_rtos: &str) -> bool {
    matches!(
        target_rtos,
        "zephyr" | "freertos" | "threadx" | "nuttx" | "posix" | "native" | "rtic"
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ros_launch_manifest_model::{
        Contracts, NodeInstance, PathContract, PubContract, Structure, SystemModel, TopicWiring,
    };
    use ros_launch_manifest_sched::EffectiveTrigger;

    use super::*;
    use crate::{CallbackGroupDecl, resolve_sched_tasks};

    /// A contract-only model: control is a tight 5 ms / 100 Hz loop, telem a
    /// slack 100 ms / 10 Hz loop, NO `execution.tasks`.
    ///
    /// phase-495 W1 - each timer path carries its `trigger` (rlm v0.1.37,
    /// design issue 0052): the timer's rate lives on the path, and an empty
    /// `input` says nothing about what fires it. phase-495 W2 - the
    /// publishers' rate PROMISES that W1 kept beside the timers are gone,
    /// because nothing derives a period from them any more: the schedule
    /// below is read off the triggers alone.
    fn contract_model() -> SystemModel {
        let node = |scope: &str| NodeInstance {
            scope: scope.into(),
            ..Default::default()
        };
        let mut nodes = indexmap::IndexMap::new();
        nodes.insert("/control_node".to_string(), node("/"));
        nodes.insert("/telem_node".to_string(), node("/"));
        let mut topics = std::collections::BTreeMap::new();
        topics.insert(
            "/cmd".to_string(),
            TopicWiring {
                msg_type: "std_msgs/Int32".into(),
                publishers: vec!["/control_node/cmd".into()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        topics.insert(
            "/status".to_string(),
            TopicWiring {
                msg_type: "std_msgs/Int32".into(),
                publishers: vec!["/telem_node/status".into()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        let mut node_paths = std::collections::BTreeMap::new();
        node_paths.insert(
            "/control_node/loop".to_string(),
            PathContract {
                input: vec![],
                output: vec!["/control_node/cmd".into()],
                trigger: Some(EffectiveTrigger::Timer { rate_hz: 100.0 }),
                max_latency_ms: Some(5.0),
                ..Default::default()
            },
        );
        node_paths.insert(
            "/telem_node/loop".to_string(),
            PathContract {
                input: vec![],
                output: vec!["/telem_node/status".into()],
                trigger: Some(EffectiveTrigger::Timer { rate_hz: 10.0 }),
                max_latency_ms: Some(100.0),
                ..Default::default()
            },
        );
        let mut pub_endpoints = std::collections::BTreeMap::new();
        pub_endpoints.insert("/control_node/cmd".to_string(), PubContract::default());
        pub_endpoints.insert("/telem_node/status".to_string(), PubContract::default());
        SystemModel {
            structure: Structure {
                nodes,
                topics,
                ..Default::default()
            },
            contracts: Contracts {
                node_paths,
                pub_endpoints,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn cbg(id: &str, sched_task: &str) -> CallbackGroupDecl {
        CallbackGroupDecl {
            id: id.to_string(),
            r#type: "MutuallyExclusive".to_string(),
            sched_task: sched_task.to_string(),
        }
    }

    /// The EXACT sequence `nros::main!` runs for a single-executor model: derive →
    /// resolve_sched_tasks(derived.sched tasks, derived.overrides, …). The authored group
    /// sched tasks ("high"/"low") do NOT exist in the derived table, so this also
    /// proves the overrides fully REBIND groups onto the `derived-<node>` sched tasks.
    #[test]
    fn derive_then_resolve_matches_the_macro_path() {
        let model = contract_model();
        let mut groups: BTreeMap<String, Vec<CallbackGroupDecl>> = BTreeMap::new();
        groups.insert("control_node".into(), vec![cbg("ctrl", "high")]);
        groups.insert("telem_node".into(), vec![cbg("telem", "low")]);

        let derived = derive_sched_tasks_from_contracts(&model, "posix", &groups);
        assert!(derived.sched_tasks.contains_key("derived-control_node"));
        assert!(derived.sched_tasks.contains_key("derived-telem_node"));

        let component_names: BTreeSet<&str> = ["control_node", "telem_node"].into_iter().collect();
        let table = resolve_sched_tasks(
            &derived.sched_tasks,
            &derived.overrides,
            &component_names,
            &groups,
            "posix",
        )
        .expect("derived table resolves (overrides rebind the authored group sched tasks)");
        // Highest-priority-first: control's 5 ms deadline outranks telem's 100 ms.
        let ctrl = table
            .sched_tasks
            .iter()
            .position(|t| t.name == "derived-control_node")
            .expect("control sched task present");
        let telem = table
            .sched_tasks
            .iter()
            .position(|t| t.name == "derived-telem_node")
            .expect("telem sched task present");
        assert!(
            ctrl < telem,
            "control sched task must precede telem: {:?}",
            table.sched_tasks
        );
    }

    /// Issue 1285 follow-up. The target is a sched task KEY, matched exactly. A board
    /// with no RTOS (`""`) and anything that is not a sched task key derive no sched task,
    /// and each placed node is recorded as a `sched_task` degradation. The old
    /// substring match wrote the POSIX sub-table for `""` and read
    /// `mps2-an385-freertos` as FreeRTOS.
    #[test]
    fn a_target_with_no_rtos_derives_no_sched_task_and_says_why() {
        let model = contract_model();
        let mut groups: BTreeMap<String, Vec<CallbackGroupDecl>> = BTreeMap::new();
        groups.insert("control_node".into(), vec![cbg("ctrl", "high")]);
        groups.insert("telem_node".into(), vec![cbg("telem", "low")]);

        for target in ["", "mps2-an385-freertos", "zephyr-zenoh"] {
            let derived = derive_sched_tasks_from_contracts(&model, target, &groups);
            assert!(
                derived.sched_tasks.is_empty(),
                "{target:?}: {:?}",
                derived.sched_tasks
            );
            assert!(derived.overrides.is_empty(), "{target:?}");
            let notes = derived
                .degradations
                .iter()
                .filter(|d| d.dim == "sched_task")
                .count();
            assert_eq!(notes, 2, "{target:?}: {:?}", derived.degradations);
        }

        // A real key still lands in its own sub-table, and only there.
        let z = derive_sched_tasks_from_contracts(&model, "zephyr", &groups);
        let ctrl = &z.sched_tasks["derived-control_node"];
        assert!(ctrl.zephyr.is_some() && ctrl.posix.is_none() && ctrl.freertos.is_none());

        // Resolving that table for a board with NO RTOS is refused BY NAME.
        // Not `MissingRtosSpec`, whose message would print `[tasks.x.]` and
        // advise adding a sub-table that does not exist. A real key with no
        // sub-table keeps the old error.
        let component_names: BTreeSet<&str> = ["control_node", "telem_node"].into_iter().collect();
        let no_rtos =
            resolve_sched_tasks(&z.sched_tasks, &z.overrides, &component_names, &groups, "")
                .expect_err("an authored sched task on a no-RTOS board");
        assert!(
            matches!(no_rtos, crate::SchedTaskResolveError::NoRtosFamily { .. }),
            "{no_rtos:?}"
        );
        let missing = resolve_sched_tasks(
            &z.sched_tasks,
            &z.overrides,
            &component_names,
            &groups,
            "posix",
        )
        .expect_err("a zephyr-only sched task resolved for posix");
        assert!(
            matches!(
                missing,
                crate::SchedTaskResolveError::MissingRtosSpec { .. }
            ),
            "{missing:?}"
        );
    }

    fn zephyr_priorities(d: &DerivedSchedule) -> BTreeMap<String, i64> {
        d.sched_tasks
            .iter()
            .map(|(n, t)| {
                let p = t.zephyr.as_ref().and_then(|z| z.priority.level());
                (
                    n.clone(),
                    p.expect("a derived zephyr sched task carries a priority"),
                )
            })
            .collect()
    }

    /// Issue 1508. The two image shapes the Kconfig DEFAULTS projection gets
    /// wrong: against the projection, rank 0 is 5, which is ABOVE a transport
    /// at k_thread 7 and INSIDE one at `[4, 9]`. Allocated out of the image's
    /// own plan, every derived sched task lands in that image's `pool.app`, strictly
    /// below (numerically above) its transport.
    #[test]
    fn a_derived_table_is_allocated_out_of_the_images_own_plan() {
        let model = contract_model();
        let mut groups: BTreeMap<String, Vec<CallbackGroupDecl>> = BTreeMap::new();
        groups.insert("control_node".into(), vec![cbg("ctrl", "high")]);
        groups.insert("telem_node".into(), vec![cbg("telem", "low")]);

        // The measured defect: the projection's numbers, whatever the image.
        let projected = zephyr_priorities(&derive_sched_tasks_from_contracts(
            &model, "zephyr", &groups,
        ));
        assert_eq!(projected["derived-control_node"], 5, "{projected:?}");
        assert_eq!(projected["derived-telem_node"], 6, "{projected:?}");

        let gates = "CONFIG_NUM_COOP_PRIORITIES=16\nCONFIG_POSIX_PRIORITY_SCHEDULING=y\n\
                     CONFIG_PREEMPT_ENABLED=y\n";
        for (label, preempt, bands, want) in [
            ("NUM_PREEMPT_PRIORITIES=32", 32, [200i64, 200], [8i64, 9]),
            ("ZENOH_READ_PRIORITY=100", 15, [100, 200], [10, 11]),
        ] {
            let cfg = format!("CONFIG_NUM_PREEMPT_PRIORITIES={preempt}\n{gates}");
            let plan = PriorityPlan::from_zephyr_dotconfig(&cfg, &bands).expect("resolves");
            let transport = plan.reserved["transport"];
            // The projection's 5 is as urgent as or more urgent than this
            // image's least urgent transport thread: the inversion.
            assert!(
                projected["derived-control_node"] <= transport.hi,
                "{label}: the shape no longer reproduces issue 1508"
            );
            let got = zephyr_priorities(&derive_sched_tasks_in_plan(
                &model, "zephyr", &groups, &plan,
            ));
            assert_eq!(
                [got["derived-control_node"], got["derived-telem_node"]],
                want,
                "{label}: transport {transport:?} pool {:?}",
                plan.app
            );
            for (n, p) in &got {
                assert!(
                    plan.app.contains(*p) && *p > transport.hi,
                    "{label}: {n} at {p}"
                );
            }
        }
    }

    /// Issue 1508, negative direction: on an image with Zephyr's default 15
    /// preemptive priorities and the default transport band, the image's own
    /// plan derives EXACTLY what the projection does (issue 1427's 5 / 6).
    #[test]
    fn the_default_image_derives_what_the_projection_does() {
        let model = contract_model();
        let mut groups: BTreeMap<String, Vec<CallbackGroupDecl>> = BTreeMap::new();
        groups.insert("control_node".into(), vec![cbg("ctrl", "high")]);
        groups.insert("telem_node".into(), vec![cbg("telem", "low")]);
        let cfg = "CONFIG_NUM_PREEMPT_PRIORITIES=15\nCONFIG_NUM_COOP_PRIORITIES=16\n\
                   CONFIG_POSIX_PRIORITY_SCHEDULING=y\nCONFIG_PREEMPT_ENABLED=y\n";
        let plan = PriorityPlan::from_zephyr_dotconfig(cfg, &[200, 200]).expect("resolves");
        let image = derive_sched_tasks_in_plan(&model, "zephyr", &groups, &plan);
        let projected = derive_sched_tasks_from_contracts(&model, "zephyr", &groups);
        assert_eq!(zephyr_priorities(&image), zephyr_priorities(&projected));
        assert_eq!(
            format!("{:?}", image.sched_tasks),
            format!("{:?}", projected.sched_tasks)
        );
    }

    /// A single-executor, contract-less model derives nothing (byte-identical to the
    /// pre-derive single-executor bake).
    #[test]
    fn no_contracts_derives_nothing() {
        let derived =
            derive_sched_tasks_from_contracts(&SystemModel::default(), "posix", &BTreeMap::new());
        assert!(derived.sched_tasks.is_empty());
        assert!(derived.overrides.is_empty());
    }

    // ---- RFC-0079 section 6: a supervised deadline is allocated above the
    // transport band ----

    fn supervise(model: &mut SystemModel, path: &str) {
        model
            .contracts
            .node_paths
            .get_mut(path)
            .expect("path")
            .supervise = Some(ros_launch_manifest_model::SuperviseContract {
            route_deadline_ms: 5.0,
            reaction: "x".into(),
            mechanism: ros_launch_manifest_model::SuperviseMechanism::Timer,
        });
    }

    /// The island's image: transport [4, 4], pool.app [5, 14].
    fn island_plan() -> PriorityPlan {
        crate::priority_plan::zephyr_plan(15, 16, &[200, 200], "test")
    }

    fn prio(d: &DerivedSchedule, node: &str) -> i64 {
        d.realized
            .iter()
            .find(|n| n.name == node)
            .expect(node)
            .priority
    }

    fn groups() -> BTreeMap<String, Vec<CallbackGroupDecl>> {
        let mut g = BTreeMap::new();
        g.insert(
            "control_node".into(),
            vec![cbg("main", crate::DEFAULT_SCHED_TASK)],
        );
        g.insert(
            "telem_node".into(),
            vec![cbg("main", crate::DEFAULT_SCHED_TASK)],
        );
        g
    }

    /// No `supervise:`: both nodes stay in pool.app, below the transport.
    #[test]
    fn without_supervision_every_rank_stays_below_the_transport() {
        let d = derive_sched_tasks_in_plan(&contract_model(), "zephyr", &groups(), &island_plan());
        assert_eq!(prio(&d, "/control_node"), 5);
        assert_eq!(prio(&d, "/telem_node"), 6);
        assert!(d.above_transport.is_empty());
        assert_eq!(d.supervisor_priority, None);
    }

    fn set(names: &[&str]) -> std::collections::BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// Issue 1967: a supervised node whose sched task does not name the transport
    /// stays where its rank puts it, below the transport, and that is said
    /// in a note; the supervisor still gets the priority adjacent to the
    /// transport, above it.
    #[test]
    fn a_supervised_node_stays_below_the_transport_unless_its_sched_task_names_it() {
        let mut m = contract_model();
        supervise(&mut m, "/telem_node/loop");
        let d = derive_sched_tasks_in_plan(&m, "zephyr", &groups(), &island_plan());
        assert_eq!(prio(&d, "/telem_node"), 6, "pool.app, not moved");
        assert_eq!(prio(&d, "/control_node"), 5);
        assert!(d.above_transport.is_empty());
        assert_eq!(
            d.supervisor_priority,
            Some(3),
            "adjacent to the transport [4, 4]"
        );
        assert!(
            d.degradations
                .iter()
                .any(|x| x.node == "/telem_node" && x.reason.starts_with("note:")),
            "{:?}",
            d.degradations
        );
    }

    /// RFC-0150 S6.R8 - an authored sched task pinned at the priority the
    /// derivation gives the most urgent level puts two levels of one core on
    /// one kernel priority, so urgency is degraded there. On an image that
    /// supervises nothing that is a report; on a safety image, whose core
    /// runs the protected callbacks, each such level refuses the build.
    #[test]
    fn a_shared_priority_on_a_safety_core_refuses_the_build() {
        let mut m = contract_model();
        m.execution.tasks.insert(
            "pin".into(),
            serde_json::from_value(serde_json::json!({"zephyr": {"priority": 5}})).unwrap(),
        );
        let mut g = groups();
        g.insert("telem_node".into(), vec![cbg("main", "pin")]);

        let plain = derive_sched_tasks_in_plan(&m, "zephyr", &g, &island_plan());
        assert!(plain.refusals.is_empty(), "{:?}", plain.refusals);
        assert!(
            plain
                .realization
                .reports
                .iter()
                .any(|r| r.dim == crate::realization::Dim::Urgency),
            "the shared priority is still reported: {:?}",
            plain.realization.reports
        );

        supervise(&mut m, "/control_node/loop");
        let safety = derive_sched_tasks_in_plan(&m, "zephyr", &g, &island_plan());
        let levels: Vec<(usize, i64)> = safety.levels[0]
            .levels
            .iter()
            .map(|l| (l.index, l.priority))
            .collect();
        assert_eq!(levels, [(0, 5), (1, 5)], "the shape this test is about");
        let subjects: Vec<&str> = safety.refusals.iter().map(|r| r.subject.as_str()).collect();
        assert_eq!(subjects, ["level 0", "level 1"], "{:?}", safety.refusals);
        for r in &safety.refusals {
            assert_eq!(r.kind, RefusalKind::UnrealizedBound);
            assert!(
                r.reason.contains("levels share a kernel priority")
                    && r.reason.contains("/control_node/loop"),
                "{}",
                r.reason
            );
        }
        assert!(
            safety.refusals[0]
                .reason
                .starts_with("its urgency is not realized"),
            "{:?}",
            safety.refusals
        );
    }

    /// RFC-0150 S1/S2 - on a safety image an unanalysable callback refuses
    /// the build; on an image that supervises nothing it does not.
    #[test]
    fn an_unanalysable_callback_on_a_safety_image_refuses_the_build() {
        let mut m = contract_model();
        m.contracts.node_paths.insert(
            "/telem_node/event".to_string(),
            PathContract {
                input: vec![],
                output: vec!["/telem_node/status".into()],
                trigger: None,
                ..Default::default()
            },
        );
        let plain = derive_sched_tasks_in_plan(&m, "zephyr", &groups(), &island_plan());
        assert!(plain.refusals.is_empty(), "{:?}", plain.refusals);

        supervise(&mut m, "/control_node/loop");
        let safety = derive_sched_tasks_in_plan(&m, "zephyr", &groups(), &island_plan());
        assert_eq!(safety.refusals.len(), 1, "{:?}", safety.refusals);
        let r = &safety.refusals[0];
        assert_eq!(r.subject, "/telem_node/event");
        assert_eq!(r.kind, RefusalKind::Unanalysable);
    }

    /// The island's shape: one allocated sched task, three members, the most
    /// urgent supervised. Without the key the sched task runs at its leader's
    /// pool rank (5) and the supervisor above the transport (3); with
    /// `above = "transport"` the leader's rank alone is lifted (3) and the
    /// supervisor goes one beyond it (2), the numbers #2312's implicit lift
    /// gave.
    #[test]
    fn a_sched_task_that_names_the_transport_is_lifted_with_its_leader_only() {
        let mut m = contract_model();
        supervise(&mut m, "/control_node/loop");
        m.execution.tasks.insert("mrm".into(), Default::default());
        let mut g = BTreeMap::new();
        g.insert("control_node".into(), vec![cbg("main", "mrm")]);
        g.insert("telem_node".into(), vec![cbg("main", "mrm")]);

        let below = derive_sched_tasks_in_plan(&m, "zephyr", &g, &island_plan());
        assert_eq!(below.placements["mrm"].priority, 5);
        assert_eq!(below.supervisor_priority, Some(3));
        assert!(below.above_transport.is_empty());

        let above = derive_sched_tasks_with_named(&m, "zephyr", &g, &island_plan(), &set(&["mrm"]));
        assert_eq!(above.placements["mrm"].priority, 3);
        assert_eq!(above.above_transport, vec!["/control_node".to_string()]);
        assert_eq!(prio(&above, "/telem_node"), 6, "not the leader: not lifted");
        assert_eq!(above.supervisor_priority, Some(2));
        assert!(
            !above
                .degradations
                .iter()
                .any(|x| x.reason.starts_with("note:")),
            "{:?}",
            above.degradations
        );
    }

    /// The island's shape: three nodes at three distinct ranks (control
    /// 100 Hz, telem 10 Hz, slow 1 Hz), each with a stated deadline.
    fn three_rank_model() -> SystemModel {
        let mut m = contract_model();
        m.structure.nodes.insert(
            "/slow_node".to_string(),
            NodeInstance {
                scope: "/".into(),
                ..Default::default()
            },
        );
        m.structure.topics.insert(
            "/slow".to_string(),
            TopicWiring {
                msg_type: "std_msgs/Int32".into(),
                publishers: vec!["/slow_node/out".into()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        m.contracts.node_paths.insert(
            "/slow_node/loop".to_string(),
            PathContract {
                input: vec![],
                output: vec!["/slow_node/out".into()],
                trigger: Some(EffectiveTrigger::Timer { rate_hz: 1.0 }),
                max_latency_ms: Some(1000.0),
                ..Default::default()
            },
        );
        m.contracts
            .pub_endpoints
            .insert("/slow_node/out".to_string(), PubContract::default());
        m
    }

    /// A WCET profile stating each boundary's C in µs (a 1 MHz clock makes
    /// a cycle one µs).
    fn wcet_us<const N: usize>(bounds: &[(String, u64); N]) -> crate::wcet::WcetProfile {
        crate::wcet::WcetProfile {
            cpu: "test".into(),
            clock_hz: Some(1_000_000),
            profile: "release".into(),
            measured_at_commit: "0".into(),
            counter_valid: true,
            source: "nros.wcet.measurements/1".into(),
            margin_percent: Some(0.0),
            coverage: None,
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: bounds
                .iter()
                .map(|(b, us)| {
                    (
                        b.clone(),
                        crate::wcet::BoundaryWcet {
                            suspension: None,
                            min_observed_cycles: *us,
                            max_observed_cycles: *us,
                            iterations: 1,
                            bound_cycles: None,
                            bound_method: None,
                        },
                    )
                })
                .collect(),
        }
    }

    /// Four measured periodic nodes on two cores, a cap of one level per
    /// core; `edit` changes the WCET profile before the derivation.
    fn four_nodes_on_two_cores(
        edit: impl FnOnce(&mut crate::wcet::WcetProfile),
    ) -> DerivedSchedule {
        let rates = [("a", 100.0), ("b", 50.0), ("c", 20.0), ("d", 10.0)];
        let utilisation = [("a", 0.35), ("b", 0.26), ("c", 0.1), ("d", 0.07)];
        let mut m = contract_model();
        m.structure.nodes.clear();
        m.structure.topics.clear();
        m.contracts.node_paths.clear();
        m.contracts.pub_endpoints.clear();
        let mut g = BTreeMap::new();
        for (name, rate_hz) in rates {
            let node = format!("/{name}");
            let out = format!("{node}/out");
            m.structure.nodes.insert(
                node.clone(),
                NodeInstance {
                    scope: "/".into(),
                    ..Default::default()
                },
            );
            m.structure.topics.insert(
                format!("/{name}_out"),
                TopicWiring {
                    msg_type: "std_msgs/Int32".into(),
                    publishers: vec![out.clone()],
                    subscribers: vec![],
                    ..Default::default()
                },
            );
            m.contracts.node_paths.insert(
                format!("{node}/loop"),
                PathContract {
                    input: vec![],
                    output: vec![out.clone()],
                    trigger: Some(EffectiveTrigger::Timer { rate_hz }),
                    max_latency_ms: Some(1000.0 / rate_hz),
                    ..Default::default()
                },
            );
            m.contracts
                .pub_endpoints
                .insert(out, PubContract::default());
            g.insert(
                name.to_string(),
                vec![cbg("main", crate::DEFAULT_SCHED_TASK)],
            );
        }
        // The stated execution times: no entry point carries one today.
        let mut input = mapper_input_from_model(&m);
        for n in &mut input.nodes {
            let (rate, u) = rates
                .iter()
                .zip(utilisation)
                .find(|((r, _), _)| format!("/{r}") == n.name)
                .map(|((_, hz), (_, u))| (*hz, u))
                .expect("a stated node");
            for p in &mut n.paths {
                p.exec_ms = Some(u * 1000.0 / rate);
            }
        }
        let caps = SchedCaps {
            n_cores: Some(2),
            ..sched_caps_for("zephyr")
        };
        let mut plan = island_plan();
        plan.max_levels = Some(1);
        let mut profile = wcet_us(&rates.map(|(r, hz)| {
            let u = utilisation.iter().find(|(n, _)| *n == r).unwrap().1;
            (format!("/{r}/loop"), (u * 1_000_000.0 / hz) as u64)
        }));
        edit(&mut profile);
        let facts = crate::rta::stated::image(&mut m, &mut profile);
        derive_sched_tasks_with_caps(
            &m,
            "zephyr",
            &g,
            &plan,
            &BTreeSet::new(),
            Some(&profile),
            &input,
            &caps,
            &facts,
        )
    }

    /// #6457: a bound resting on an execution time stated by hand is
    /// reported as such; a measured or tool-bounded one is not.
    #[test]
    fn a_bound_on_a_c_stated_by_hand_is_reported_by_its_evidence() {
        // The placement's report names the gap; its own record, keyed by
        // its dim, is the `premises` pass's (#6328).
        let weak = |d: &DerivedSchedule| {
            d.degradations
                .iter()
                .filter(|g| g.dim == "placement" && g.reason.contains("evidence, stated by hand"))
                .count()
        };
        assert_eq!(weak(&four_nodes_on_two_cores(|_| {})), 0, "measured");
        let by_hand = four_nodes_on_two_cores(|p| {
            for b in p.boundaries.values_mut() {
                b.bound_cycles = Some(b.max_observed_cycles);
            }
        });
        assert_eq!(weak(&by_hand), 1, "{:#?}", by_hand.degradations);
        let reason = &by_hand
            .degradations
            .iter()
            .find(|g| g.dim == "placement")
            .unwrap()
            .reason;
        assert!(reason.contains("`declared` evidence"), "{reason}");
        let tool = four_nodes_on_two_cores(|p| {
            for b in p.boundaries.values_mut() {
                b.bound_cycles = Some(b.max_observed_cycles);
                b.bound_method = Some(crate::wcet::BoundMethod::Static {
                    tool: "otawa".into(),
                });
            }
        });
        assert_eq!(weak(&tool), 0, "{:#?}", tool.degradations);
        let records = &by_hand.callback_records;
        assert!(
            records
                .iter()
                .filter(|r| r.exec_us.is_some())
                .all(|r| r.exec_evidence == Some(crate::evidence::Evidence::Declared))
        );
    }

    /// #6310: a Meets close to its limit is reported with the headroom of
    /// the execution time behind it, and the callback first not shown to meet
    /// its deadline.
    #[test]
    fn a_tight_meets_is_reported_with_its_headroom() {
        let tight = |d: &DerivedSchedule| {
            d.degradations
                .iter()
                .find(|g| g.dim == "execution-time-headroom")
                .map(|g| g.reason.clone())
        };
        assert_eq!(tight(&four_nodes_on_two_cores(|_| {})), None);
        // `/b` (C 5.2 ms, D 20 ms) shares a level with `/c` (C 5 ms) and
        // `/d`. It is a timer, so it can wait for both (GitHub #7428):
        // R(/b) = 5 + 9 + 5.2 = 19.2 ms. Any of the three can grow by 0.8 ms
        // before `/b` is not shown to meet its deadline, under a fifth of each.
        let d = four_nodes_on_two_cores(|p| {
            let d = p.boundaries.get_mut("/d/loop").unwrap();
            d.max_observed_cycles = 9_000;
            d.min_observed_cycles = 9_000;
        });
        let reason = tight(&d).expect("a tight Meets");
        for (node, c) in [("d", 9_000), ("b", 5_200), ("c", 5_000)] {
            let want = format!(
                "`/{node}/loop`'s C of {c} µs can grow by 800 µs before `/b/loop` is not shown to meet its deadline"
            );
            assert!(reason.contains(&want), "{reason}");
        }
        assert!(!reason.contains("`/a/loop`"), "{reason}");
    }

    /// Issue 0259 - partition first, then band each core. Four measured
    /// periodic nodes on two cores, ranked a > b > c > d, and a cap of one
    /// level per core, which forces a merge. The analysis-gated placement
    /// (S2.R13) puts `/a` on core 0 and `/b`, `/c`, `/d` on core 1. One
    /// `derive_levels` call over all four made one level and moved every
    /// member onto its lead's core; per core, each level holds one core's
    /// members and its sched task is pinned there.
    ///
    /// Utilisation alone puts `/d` (U 0.07) beside `/a` (U 0.35), the least
    /// loaded core when `/d` comes. With one level there, `/a` waits for a
    /// started `/d`: 7 ms + C 3.5 ms > D 10 ms. The analysis refuses that
    /// core and finds core 1, where everything meets.
    #[test]
    fn a_level_never_spans_two_cores() {
        let d = four_nodes_on_two_cores(|_| {});

        let core_of = |node: &str| {
            d.realized
                .iter()
                .find(|n| n.name == node)
                .and_then(|n| n.core)
                .expect("placed")
        };
        assert_eq!(
            ["/a", "/b", "/c", "/d"].map(core_of),
            [0, 1, 1, 1],
            "the partition this test is about"
        );
        assert_eq!(
            d.levels.iter().map(|p| p.core).collect::<Vec<_>>(),
            [Some(0), Some(1)],
            "one plan per core"
        );
        for p in &d.levels {
            for level in &p.levels {
                for m in &level.members {
                    assert_eq!(
                        Some(core_of(&m.node)),
                        p.core,
                        "level {} of core {:?} holds `{}`",
                        level.index,
                        p.core,
                        m.node
                    );
                }
            }
        }
        assert_eq!(
            d.sched_tasks.keys().collect::<Vec<_>>(),
            ["derived-a", "derived-core1-level-0"],
            "a level of one node keeps the node's name"
        );
        assert_eq!(d.sched_tasks["derived-a"].core, Some(0));
        assert_eq!(d.sched_tasks["derived-core1-level-0"].core, Some(1));
        let bound = |sched_task: &str| -> Vec<&str> {
            d.overrides
                .iter()
                .filter(|o| o.callback_groups.iter().any(|c| c.sched_task == sched_task))
                .map(|o| o.name.as_str())
                .collect()
        };
        assert_eq!(bound("derived-a"), ["a"]);
        assert_eq!(bound("derived-core1-level-0"), ["b", "c", "d"]);

        // RFC-0150 S6 - one realization per derived level, each answering
        // every dimension; each level is placed on its own core.
        use crate::realization::{Dim, Outcome};
        let r = &d.realization;
        assert_eq!(
            r.levels
                .iter()
                .map(|l| (l.core, l.level))
                .collect::<Vec<_>>(),
            [(Some(0), 0), (Some(1), 0)]
        );
        for l in &r.levels {
            assert_eq!(l.outcomes.len(), Dim::ALL.len());
            let k = l.core.expect("placed");
            assert_eq!(
                l.outcomes[&Dim::Placement],
                Outcome::Native {
                    construct: format!("affinity mask, core {k}")
                }
            );
            // Core 0's level holds one callback: nothing to keep apart.
            assert_eq!(
                matches!(l.outcomes[&Dim::NonPreemptScope], Outcome::Native { .. }),
                k == 1,
                "{:?}",
                l.outcomes[&Dim::NonPreemptScope]
            );
            assert!(matches!(
                l.outcomes[&Dim::Activation],
                Outcome::Native { .. }
            ));
        }
        assert!(r.refusals.is_empty(), "{:?}", r.refusals);
    }

    /// Periodic nodes `(name, rate Hz, utilisation)`, each one timer path
    /// `/<name>/loop` with an implicit deadline and C = U·T in the WCET
    /// profile, each bound to the default sched task.
    fn rate_nodes(
        nodes: &[(&str, f64, f64)],
    ) -> (
        SystemModel,
        BTreeMap<String, Vec<CallbackGroupDecl>>,
        crate::wcet::WcetProfile,
    ) {
        let mut m = contract_model();
        m.structure.nodes.clear();
        m.structure.topics.clear();
        m.contracts.node_paths.clear();
        m.contracts.pub_endpoints.clear();
        let mut g = BTreeMap::new();
        let mut bounds = Vec::new();
        for (name, rate_hz, u) in nodes {
            let node = format!("/{name}");
            let out = format!("{node}/out");
            m.structure.nodes.insert(
                node.clone(),
                NodeInstance {
                    scope: "/".into(),
                    ..Default::default()
                },
            );
            m.structure.topics.insert(
                format!("/{name}_out"),
                TopicWiring {
                    msg_type: "std_msgs/Int32".into(),
                    publishers: vec![out.clone()],
                    subscribers: vec![],
                    ..Default::default()
                },
            );
            m.contracts.node_paths.insert(
                format!("{node}/loop"),
                PathContract {
                    input: vec![],
                    output: vec![out.clone()],
                    trigger: Some(EffectiveTrigger::Timer { rate_hz: *rate_hz }),
                    max_latency_ms: Some(1000.0 / rate_hz),
                    ..Default::default()
                },
            );
            m.contracts
                .pub_endpoints
                .insert(out, PubContract::default());
            g.insert(
                name.to_string(),
                vec![cbg("main", crate::DEFAULT_SCHED_TASK)],
            );
            bounds.push((format!("{node}/loop"), (u * 1_000_000.0 / rate_hz) as u64));
        }
        let profile = crate::wcet::WcetProfile {
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: bounds
                .into_iter()
                .map(|(b, us)| {
                    (
                        b,
                        crate::wcet::BoundaryWcet {
                            suspension: None,
                            min_observed_cycles: us,
                            max_observed_cycles: us,
                            iterations: 1,
                            bound_cycles: None,
                            bound_method: None,
                        },
                    )
                })
                .collect(),
            ..wcet_us(&[])
        };
        (m, g, profile)
    }

    // GitHub #6307.
    /// The board's core count reaches the derivation through the facts, on
    /// every road: it is the count when nothing else states one, the build's
    /// smaller count still wins, and a build that states more than the board
    /// is a finding and gets the board's.
    #[test]
    fn the_boards_core_count_reaches_the_derivation_through_the_facts() {
        let (m, g, _) = rate_nodes(&[("a", 100.0, 0.3)]);
        let run = |board: Option<u16>, build: Option<u16>| {
            let mut plan = island_plan();
            plan.cores.build = build;
            derive_sched_tasks_in_plan_with_facts(
                &m,
                "zephyr",
                &g,
                &plan,
                &ImageFacts {
                    board_cores: board.map(crate::cores::BoardCores::Count),
                    ..ImageFacts::default()
                },
            )
        };
        assert_eq!(run(None, None).cores.n_cores, None, "nothing states it");
        assert_eq!(
            run(Some(2), None).cores.n_cores,
            Some(2),
            "the board's count"
        );
        assert_eq!(
            run(Some(2), Some(1)).cores.n_cores,
            Some(1),
            "the build's subset"
        );
        let over = run(Some(2), Some(4));
        assert_eq!(over.cores.n_cores, Some(2));
        assert!(
            over.degradations
                .iter()
                .any(|d| d.dim == "cores" && d.reason.contains("runs 4 cores")),
            "{:#?}",
            over.degradations
        );
    }

    /// The image's selected WCET profile, carried in its facts, is what
    /// gives each callback its C and suspension on the roads that derive
    /// through the facts; with no profile both stay unstated.
    #[test]
    fn the_facts_wcet_profile_states_each_callbacks_cost_and_suspension() {
        let (m, g, mut profile) = rate_nodes(&[("a", 100.0, 0.3)]);
        for b in profile.boundaries.values_mut() {
            b.suspension = Some(crate::rta::Suspension::Bounded { s_us: 7 });
        }
        let run = |wcet: Option<crate::wcet::WcetProfile>| {
            derive_sched_tasks_in_plan_with_facts(
                &m,
                "zephyr",
                &g,
                &island_plan(),
                &ImageFacts {
                    wcet,
                    ..ImageFacts::default()
                },
            )
        };
        let record = |d: &DerivedSchedule| {
            d.callback_records
                .iter()
                .find(|r| r.callback == "/a/loop")
                .cloned()
                .unwrap_or_else(|| panic!("no record for /a/loop: {:#?}", d.callback_records))
        };
        let stated = record(&run(Some(profile)));
        assert_eq!(stated.exec_us, Some(3_000));
        assert_eq!(
            stated.suspension,
            Some(crate::rta::Suspension::Bounded { s_us: 7 })
        );
        let unstated = record(&run(None));
        assert_eq!(unstated.exec_us, None);
        assert_eq!(unstated.suspension, None);
    }

    fn derive_on(
        nodes: &[(&str, f64, f64)],
        n_cores: Option<u16>,
        max_levels: Option<u16>,
        with_wcet: bool,
    ) -> DerivedSchedule {
        let (mut m, g, mut profile) = rate_nodes(nodes);
        let caps = SchedCaps {
            n_cores,
            ..sched_caps_for("zephyr")
        };
        let mut plan = island_plan();
        plan.max_levels = max_levels;
        let input = mapper_input_from_model(&m);
        // With the profile, the pass's own work is stated too, so the
        // callbacks alone decide the placement.
        let facts = if with_wcet {
            crate::rta::stated::image(&mut m, &mut profile)
        } else {
            ImageFacts::default()
        };
        derive_sched_tasks_with_caps(
            &m,
            "zephyr",
            &g,
            &plan,
            &BTreeSet::new(),
            with_wcet.then_some(&profile),
            &input,
            &caps,
            &facts,
        )
    }

    fn cores_of(d: &DerivedSchedule) -> Vec<(String, Option<u32>)> {
        d.realized
            .iter()
            .map(|n| (n.name.clone(), n.core))
            .collect()
    }

    /// RFC-0150 S2.R13 acceptance: the core utilisation alone would choose is
    /// unschedulable, and the analysis finds one that is. `/d` comes last,
    /// when core 0 (`/a`, U 0.35) is less loaded than core 1 (`/b` + `/c`,
    /// U 0.36). With one level per core, `/a` would wait for a started `/d`:
    /// 7 ms + C 3.5 ms > D 10 ms. Core 0 refuses `/d`; core 1 accepts it.
    #[test]
    fn the_analysis_refuses_the_core_utilisation_alone_would_choose() {
        let four = [
            ("a", 100.0, 0.35),
            ("b", 50.0, 0.26),
            ("c", 20.0, 0.1),
            ("d", 10.0, 0.07),
        ];
        let d = derive_on(&four, Some(2), Some(1), true);
        let core = |n: &str| d.realized.iter().find(|r| r.name == n).and_then(|r| r.core);
        assert_eq!(core("/a"), Some(0));
        assert_eq!(core("/d"), Some(1), "{:?}", cores_of(&d));
        // The pairing the utilisation rule picks does miss: `/a` and `/d`
        // alone on one core, under the same cap.
        let one = derive_on(&[four[0], four[3]], Some(1), Some(1), true);
        assert!(
            one.realized.iter().all(|r| r.core.is_none()),
            "one core: nothing placed"
        );
        assert!(
            one.degradations
                .iter()
                .any(|x| x.dim == "feasibility" && x.node == "/a/loop"),
            "/a and /d in one level do miss: {:#?}",
            one.degradations
        );
    }

    /// #6319: the road's `arrival_waits_a_pass` reaches the placement
    /// trials. Stated (either way), no verdict carries the "RMW is not known"
    /// gap; unstated, every placement report names it.
    #[test]
    fn the_roads_rmw_fact_closes_the_rmw_slot_gap() {
        let nodes = [("a", 100.0, 0.3), ("b", 50.0, 0.3)];
        let run = |waits: Option<bool>| {
            let (m, g, profile) = rate_nodes(&nodes);
            let caps = SchedCaps {
                n_cores: Some(2),
                ..sched_caps_for("zephyr")
            };
            let mut plan = island_plan();
            plan.max_levels = Some(1);
            derive_sched_tasks_with_caps(
                &m,
                "zephyr",
                &g,
                &plan,
                &BTreeSet::new(),
                Some(&profile),
                &mapper_input_from_model(&m),
                &caps,
                &ImageFacts {
                    deadline_detection: None,
                    transport: None,
                    executors: None,
                    arrival_waits_a_pass: waits,
                    timing: None,
                    wcet: None,
                    wcet_profile: None,
                    clocks: Default::default(),
                    startup: Default::default(),
                    rmw_locks: None,
                    rmw_tasks: None,
                    session_drive: None,
                    rmw_write: None,
                    measure_whole_tail: false,
                    executor_capacity: None,
                    board_cores: None,
                },
            )
        };
        let names_gap = |d: &DerivedSchedule| {
            d.degradations
                .iter()
                .any(|x| x.dim == "placement" && x.reason.contains("RMW is not known"))
        };
        let unknown = run(None);
        assert!(names_gap(&unknown), "{:#?}", unknown.degradations);
        // Each kind of gap's own record is the `premises` pass's (#6328).
        for stated in [false, true] {
            let d = run(Some(stated));
            assert!(
                d.degradations.iter().any(|x| x.dim == "placement"),
                "the other gaps are still reported: {:#?}",
                d.degradations
            );
            assert!(!names_gap(&d), "{stated}: {:#?}", d.degradations);
        }
    }

    /// RFC-0150 S2.R13 acceptance: no placement exists for three nodes of
    /// U 0.6 on two cores, and the finding names the unit and each core's
    /// reason. The two placed first keep their cores.
    #[test]
    fn a_unit_no_core_accepts_is_reported_with_each_cores_reason() {
        let three = [("a", 100.0, 0.6), ("b", 100.0, 0.6), ("c", 100.0, 0.6)];
        let d = derive_on(&three, Some(2), None, true);
        let f = d
            .degradations
            .iter()
            .find(|x| x.dim == "placement" && x.node == "/c")
            .unwrap_or_else(|| panic!("{:#?}", d.degradations));
        assert!(
            f.reason.contains("no placement found on 2 cores"),
            "{}",
            f.reason
        );
        assert!(
            f.reason.contains("Core 0:") && f.reason.contains("Core 1:"),
            "{}",
            f.reason
        );
        // Each core's reason names the callback that would miss there.
        assert!(
            f.reason.contains("Core 0: `/a/loop`") && f.reason.contains("Core 1: `/b/loop`"),
            "{}",
            f.reason
        );
        assert!(
            f.reason.contains("with gaps"),
            "a safety image must not read it as proven: {}",
            f.reason
        );
        let core = |n: &str| d.realized.iter().find(|r| r.name == n).and_then(|r| r.core);
        assert_eq!(
            (core("/a"), core("/b"), core("/c")),
            (Some(0), Some(1), None)
        );
    }

    /// A trial whose judged callback cannot be bounded refuses the core: a
    /// most-urgent authored band with no core (it floats onto every core) and
    /// no C makes the candidate's verdict unanalysable, and "no miss found"
    /// over an unbounded interferer is no answer.
    #[test]
    fn an_unbounded_floating_band_refuses_every_core() {
        let (mut m, mut g, mut profile) = rate_nodes(&[("x", 100.0, 0.1), ("a", 100.0, 0.1)]);
        profile.boundaries.remove("/x/loop");
        m.execution.tasks.insert(
            "pin".into(),
            serde_json::from_value(serde_json::json!({"zephyr": {"priority": 1}})).unwrap(),
        );
        g.insert("x".into(), vec![cbg("main", "pin")]);
        let caps = SchedCaps {
            n_cores: Some(2),
            ..sched_caps_for("zephyr")
        };
        let input = mapper_input_from_model(&m);
        let facts = crate::rta::stated::image(&mut m, &mut profile);
        let d = derive_sched_tasks_with_caps(
            &m,
            "zephyr",
            &g,
            &island_plan(),
            &BTreeSet::new(),
            Some(&profile),
            &input,
            &caps,
            &facts,
        );
        let core = |n: &str| d.realized.iter().find(|r| r.name == n).and_then(|r| r.core);
        assert_eq!(core("/a"), None, "{:?}", cores_of(&d));
        let f = d
            .degradations
            .iter()
            .find(|x| x.dim == "placement" && x.node == "/a")
            .unwrap_or_else(|| panic!("{:#?}", d.degradations));
        assert!(
            f.reason.contains("Core 0: `/a/loop`: not bounded")
                && f.reason.contains("Core 1: `/a/loop`: not bounded"),
            "{}",
            f.reason
        );
        assert!(f.reason.contains("migration cost"), "{}", f.reason);
    }

    /// A board or build stating one core, or none, places nothing.
    #[test]
    fn one_core_or_an_unstated_count_places_nothing() {
        let two = [("a", 100.0, 0.1), ("b", 100.0, 0.1)];
        for n in [None, Some(1)] {
            let d = derive_on(&two, n, None, true);
            assert!(
                d.realized.iter().all(|r| r.core.is_none()),
                "{n:?}: {:?}",
                cores_of(&d)
            );
            assert!(
                !d.degradations.iter().any(|x| x.dim == "placement"),
                "{n:?}"
            );
        }
        let d = derive_on(&two, Some(2), None, true);
        assert_eq!(
            cores_of(&d),
            [("/a".to_string(), Some(0)), ("/b".to_string(), Some(1))],
            "two cores spread the two"
        );
    }

    /// No placement is derived over a callback the analysis cannot bound.
    #[test]
    fn an_unbounded_callback_places_nothing_and_says_which() {
        let d = derive_on(
            &[("a", 100.0, 0.1), ("b", 100.0, 0.1)],
            Some(2),
            None,
            false,
        );
        assert!(d.realized.iter().all(|r| r.core.is_none()));
        let f = d
            .degradations
            .iter()
            .find(|x| x.dim == "placement")
            .unwrap_or_else(|| panic!("{:#?}", d.degradations));
        assert!(
            f.reason.contains("/a/loop") && f.reason.contains("/b/loop"),
            "{}",
            f.reason
        );
    }

    /// Identical inputs, identical placement.
    #[test]
    fn placement_is_the_same_across_identical_builds() {
        let four = [
            ("a", 100.0, 0.4),
            ("b", 50.0, 0.3),
            ("c", 20.0, 0.2),
            ("d", 10.0, 0.1),
        ];
        assert_eq!(
            cores_of(&derive_on(&four, Some(3), None, true)),
            cores_of(&derive_on(&four, Some(3), None, true))
        );
    }

    /// phase-509 P5 (RFC-0108 D4) - with no sched task authored, the three ranks
    /// are three levels, each a sched task of its own; under a cap of 2 where every
    /// band holds a deadline, the least urgent pair is merged anyway, named,
    /// and run as one `derived-level-<k>` sched task.
    #[test]
    fn unbound_nodes_are_banded_into_levels_under_the_images_cap() {
        let m = three_rank_model();
        let mut g = BTreeMap::new();
        for node in ["control_node", "telem_node", "slow_node"] {
            g.insert(node.to_string(), vec![cbg("main", "default")]);
        }
        let d = derive_sched_tasks_in_plan(&m, "zephyr", &g, &island_plan());
        let [levels] = d.levels.as_slice() else {
            panic!("one plan, nothing placed: {:?}", d.levels)
        };
        assert_eq!(levels.levels.len(), 3);
        assert_eq!((levels.max_levels, levels.cap_source), (8, "platform"));
        assert_eq!(
            d.sched_tasks.keys().collect::<Vec<_>>(),
            [
                "derived-control_node",
                "derived-slow_node",
                "derived-telem_node"
            ]
        );

        let mut capped = island_plan();
        capped.max_levels = Some(2);
        let d = derive_sched_tasks_in_plan(&m, "zephyr", &g, &capped);
        let [levels] = d.levels.as_slice() else {
            panic!("one plan, nothing placed: {:?}", d.levels)
        };
        assert_eq!(levels.method, crate::levels::LevelMethod::Capped);
        assert_eq!((levels.max_levels, levels.cap_source), (2, "image"));
        assert_eq!(
            d.sched_tasks.keys().collect::<Vec<_>>(),
            ["derived-control_node", "derived-level-1"]
        );
        let shared = &d.sched_tasks["derived-level-1"];
        assert_eq!(
            shared.zephyr.as_ref().and_then(|z| z.priority.level()),
            Some(prio(&d, "/telem_node")),
            "the level runs at its most urgent member's priority"
        );
        assert_eq!(shared.deadline_us, Some(100_000), "the tighter deadline");
        let bound: Vec<(&str, &str)> = d
            .overrides
            .iter()
            .map(|o| (o.name.as_str(), o.callback_groups[0].sched_task.as_str()))
            .collect();
        assert!(
            bound.contains(&("slow_node", "derived-level-1")),
            "{bound:?}"
        );
        assert!(
            bound.contains(&("telem_node", "derived-level-1")),
            "{bound:?}"
        );
        let budget: Vec<&str> = d
            .degradations
            .iter()
            .filter(|x| x.dim == "level-cap")
            .map(|x| x.node.as_str())
            .collect();
        // The forced merge names the deadline it adds blocking to, and the
        // member that lost its rank is named too.
        assert_eq!(
            budget,
            vec!["/telem_node", "/slow_node"],
            "{:?}",
            d.degradations
        );
    }

    /// phase-509 P1 (RFC-0108 D4 rule 5). The island's shape: one authored,
    /// unplaced sched task whose three members hold three distinct ranks (on the
    /// island 5, 7 and 8). The sched task keeps the leader's rank, so BOTH other
    /// members lose theirs, and each is named in its own degradation. Before
    /// P1 only the first was named (`members.iter().find(...)`).
    #[test]
    fn every_member_that_loses_its_rank_is_reported() {
        let mut m = three_rank_model();
        m.execution.tasks.insert("mrm".into(), Default::default());
        let mut g = BTreeMap::new();
        for node in ["control_node", "telem_node", "slow_node"] {
            // Two groups on one node bound to the sched task are still one member.
            g.insert(
                node.to_string(),
                vec![cbg("main", "mrm"), cbg("second", "mrm")],
            );
        }

        let d = derive_sched_tasks_in_plan(&m, "zephyr", &g, &island_plan());
        let ranks: Vec<i64> = ["/control_node", "/telem_node", "/slow_node"]
            .iter()
            .map(|n| prio(&d, n))
            .collect();
        assert!(
            ranks[0] < ranks[1] && ranks[1] < ranks[2],
            "three distinct ranks, most urgent first: {ranks:?}"
        );
        assert_eq!(d.placements["mrm"].priority, ranks[0]);
        // phase-509 P5 - the authored sched task is a pin: one level, all three
        // members, and nothing derived beside it.
        let [levels] = d.levels.as_slice() else {
            panic!("one plan, nothing placed: {:?}", d.levels)
        };
        assert_eq!(levels.levels.len(), 1);
        assert_eq!(levels.levels[0].sched_tasks, vec!["mrm".to_string()]);
        assert_eq!(levels.levels[0].members.len(), 3);
        assert!(d.sched_tasks.is_empty());
        let lost: Vec<&str> = d
            .degradations
            .iter()
            .filter(|x| x.dim == "sched_task" && x.reason.contains("do not share a rank"))
            .map(|x| x.node.as_str())
            .collect();
        assert_eq!(
            lost,
            vec!["/telem_node", "/slow_node"],
            "{:?}",
            d.degradations
        );
        for (node, rank) in [("/telem_node", ranks[1]), ("/slow_node", ranks[2])] {
            let x = d
                .degradations
                .iter()
                .find(|x| x.node == node)
                .expect("reported");
            assert!(
                x.reason.contains(&format!("this node {rank}")),
                "{node}: {}",
                x.reason
            );
        }
    }

    /// A sched task may name the transport with nothing supervised: it is lifted,
    /// and no supervisor priority is reserved.
    #[test]
    fn a_named_sched_task_without_supervision_is_lifted_and_reserves_no_supervisor() {
        let m = {
            let mut m = contract_model();
            m.execution.tasks.insert("fast".into(), Default::default());
            m
        };
        let mut g = groups();
        g.insert("telem_node".into(), vec![cbg("main", "fast")]);
        let d = derive_sched_tasks_with_named(&m, "zephyr", &g, &island_plan(), &set(&["fast"]));
        assert_eq!(d.placements["fast"].priority, 3);
        assert_eq!(prio(&d, "/control_node"), 5);
        assert_eq!(d.supervisor_priority, None);
    }

    /// A plan without a transport band: the named sched task stays in pool.app,
    /// and a degradation names the sched task and the target.
    #[test]
    fn naming_the_transport_on_a_plan_without_one_degrades() {
        let mut m = contract_model();
        m.execution.tasks.insert("fast".into(), Default::default());
        let mut g = groups();
        g.insert("telem_node".into(), vec![cbg("main", "fast")]);
        let mut plan = island_plan();
        plan.reserved.remove("transport");
        let d = derive_sched_tasks_with_named(&m, "zephyr", &g, &plan, &set(&["fast"]));
        assert!(d.above_transport.is_empty());
        assert!(
            d.degradations
                .iter()
                .any(|x| x.node == "[tasks.fast]" && x.reason.contains("no transport band")),
            "{:?}",
            d.degradations
        );
    }

    /// Two lifted ranks keep their order above the transport.
    #[test]
    fn lifted_nodes_keep_their_order_above_the_transport() {
        let mut nodes = vec![realized("/a", 5), realized("/b", 6), realized("/c", 7)];
        let mut deg = Vec::new();
        let (lifted, s) = lift_above_transport(
            &mut nodes,
            &set(&["/a", "/b"]),
            &set(&["/a"]),
            &island_plan(),
            true,
            &mut deg,
        );
        assert_eq!(
            (nodes[0].priority, nodes[1].priority, nodes[2].priority),
            (2, 3, 7)
        );
        assert_eq!(lifted.len(), 2);
        assert_eq!(s, Some(1));
        assert!(deg.is_empty(), "{deg:?}");
    }

    /// No room above the transport: nothing crosses, and it is said; the
    /// supervisor has no priority either.
    #[test]
    fn with_no_priority_above_the_transport_nothing_crosses() {
        // Band 255 resolves the transport to k_thread 0: nothing above it but
        // the cooperative priorities, which a derived placement never takes.
        let plan = crate::priority_plan::zephyr_plan(15, 16, &[255, 200], "test");
        let mut nodes = vec![realized("/a", 6)];
        let mut deg = Vec::new();
        let (lifted, s) = lift_above_transport(
            &mut nodes,
            &set(&["/a"]),
            &set(&["/a"]),
            &plan,
            true,
            &mut deg,
        );
        assert!(lifted.is_empty());
        assert_eq!(nodes[0].priority, 6, "stays in pool.app");
        assert_eq!(s, None);
        assert!(
            deg.iter().any(|x| x.reason.contains("kernel has 0")),
            "{deg:?}"
        );
        assert!(
            deg.iter().any(|x| x.reason.contains("no priority remains")),
            "{deg:?}"
        );
    }

    /// One priority above the transport: the node crosses, the supervisor
    /// has none left, and that is said.
    #[test]
    fn a_band_one_wide_lifts_the_node_and_reports_no_room_for_the_supervisor() {
        let mut nodes = vec![realized("/a", 6)];
        let mut plan = island_plan();
        plan.range = crate::priority_plan::Band::new(3, 14);
        let mut deg = Vec::new();
        let (lifted, s) = lift_above_transport(
            &mut nodes,
            &set(&["/a"]),
            &set(&["/a"]),
            &plan,
            true,
            &mut deg,
        );
        assert_eq!(nodes[0].priority, 3);
        assert_eq!(lifted, vec!["/a".to_string()]);
        assert_eq!(s, None);
        assert_eq!(deg.len(), 1);
    }

    /// A bigger-is-urgent kernel (FreeRTOS's shape): above is numerically up.
    #[test]
    fn on_a_bigger_is_urgent_kernel_above_is_numerically_higher() {
        let mut reserved = BTreeMap::new();
        reserved.insert(
            "transport".to_string(),
            crate::priority_plan::Band::new(4, 4),
        );
        let plan = PriorityPlan {
            direction: crate::priority_plan::Direction::BiggerIsUrgent,
            range: crate::priority_plan::Band::new(0, 7),
            reserved,
            app: crate::priority_plan::Band::new(1, 3),
            source: "test".into(),
            max_levels: None,
            cores: Default::default(),
        };
        let mut nodes = vec![realized("/a", 3), realized("/b", 2), realized("/c", 1)];
        let mut deg = Vec::new();
        let (_, s) = lift_above_transport(
            &mut nodes,
            &set(&["/a", "/b"]),
            &set(&["/a"]),
            &plan,
            false,
            &mut deg,
        );
        assert_eq!(
            (nodes[0].priority, nodes[1].priority, nodes[2].priority),
            (6, 5, 1)
        );
        assert_eq!(s, Some(7));
        assert!(deg.is_empty());
        // Nothing lifted, one supervised: the supervisor is adjacent (5).
        let mut nodes = vec![realized("/a", 3)];
        let (_, s) =
            lift_above_transport(&mut nodes, &set(&[]), &set(&["/a"]), &plan, false, &mut deg);
        assert_eq!((nodes[0].priority, s), (3, Some(5)));
    }

    fn realized(name: &str, priority: i64) -> crate::rtos_realizer::RealizedNode {
        use crate::rtos_realizer::DimRealization::NotRequested;
        crate::rtos_realizer::RealizedNode {
            name: name.into(),
            priority,
            sched_class: "fifo",
            period_us: None,
            deadline_us: None,
            budget_us: None,
            core: None,
            deadline_real: NotRequested,
            budget_real: NotRequested,
            placement_real: NotRequested,
        }
    }
}
