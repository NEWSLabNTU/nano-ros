//! The IMAGE half of [`LoweredEntry`](crate::LoweredEntry) — what a C-ABI
//! entry pack renders beyond the per-node bake.
//!
//! phase-494 W2 / RFC-0091 §6b. The C and C++ emitters each projected the
//! same `Plan` into their own view structs — seven in one, four in the other,
//! six more shared through string-free helpers — and reading them side by side
//! showed the projection was the SAME one written twice: the same per-sched-task
//! setups, the same node index on each sched task's executor (issue 1272), the same
//! sched task rows (issue 1172), sched binds (issue 1283), boot config (issue 0794)
//! and services. These types are that projection, declared once, so a pack
//! renders from `LoweredEntry` itself and needs no Rust emitter of its own.
//!
//! Same rules as the rest of this crate (RFC-0091 §8b): every field is a
//! VALUE, every string is RAW, and nothing here is spelled in any language. A
//! pack quotes through its escaping filter, spells `NULL`/`nullptr` for a
//! `None`, writes its own integer suffixes, and decides its own symbol names.
//! The ENCODINGS a C ABI fixes (`core_plus1`, a `-1` preempt threshold, the
//! lifecycle code) are facts and are computed here, because a pack must not
//! have to know them.
//!
//! Every field is `#[serde(default)]` on `LoweredEntry`: the Rust parity
//! corpus (`testdata/parity/`, read by both the CLI and the proc-macro) states
//! none of them, and must keep deserialising.

use alloc::{format, string::String, vec::Vec};

use crate::{BoardFamily, CAbiRunners};

/// How a component is constructed — the fact that picks a node's body.
///
/// From the cmake metadata (RFC-0043 / RFC-0044 / phase-257): a C component is
/// reached through its `RCLC_C_COMPONENT` factory/configure seam, a Rust one
/// self-creates through its install seam, and a C++ one is either a class the
/// entry default-constructs and `configure`s or an `rclcpp`-shape class that
/// OWNS its node and is constructed with a handle.
///
/// This is a property of the COMPONENT, not of the entry language: a C++ entry
/// constructs all four kinds, a C entry only `C`. Which kinds a pack accepts is
/// that pack's manifest data (`components = [...]`), not a Rust `match`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    C,
    Rust,
    Rclcpp,
    Configure,
}

impl ComponentKind {
    /// Every kind, so a consumer that must handle all of them iterates.
    pub const ALL: [ComponentKind; 4] = [
        ComponentKind::C,
        ComponentKind::Rust,
        ComponentKind::Rclcpp,
        ComponentKind::Configure,
    ];

    /// The serde spelling — what a manifest's `components` list names.
    pub fn as_str(self) -> &'static str {
        match self {
            ComponentKind::C => "c",
            ComponentKind::Rust => "rust",
            ComponentKind::Rclcpp => "rclcpp",
            ComponentKind::Configure => "configure",
        }
    }

    /// Whether this kind is a C++ CLASS, i.e. has a class name and header.
    pub fn is_cpp_class(self) -> bool {
        matches!(self, ComponentKind::Rclcpp | ComponentKind::Configure)
    }
}

/// One component seam an entry declares: a package, reached as `kind`.
///
/// Deduped by (identifier, kind) in first-seen order — forward declarations
/// are per PACKAGE while node storage is per NODE, so this list and
/// `LoweredEntry::nodes` differ in length whenever a launch runs one package
/// twice. `pkg` is RAW; a pack spells the identifier with `pkg_ident`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ComponentSeam {
    pub pkg: String,
    pub kind: ComponentKind,
}

/// GitHub #6930 -- a C++ component class the entry constructs through the
/// factory its own translation unit defines, known to the entry by name
/// alone. `class` is fully qualified (`ns::Class`); `forward` is the
/// declaration that names it (`namespace ns { class Class; }`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FactoryClass {
    pub class: String,
    pub forward: String,
}

impl FactoryClass {
    /// The class `qualified` names, or why it cannot be forward-declared:
    /// every qualifier is taken to be a namespace, so each part must be an
    /// identifier. A class with no qualifier is at global scope.
    pub fn new(qualified: &str) -> Result<Self, String> {
        let parts: Vec<&str> = qualified.trim_start_matches("::").split("::").collect();
        let ident = |p: &&str| {
            let mut c = p.chars();
            c.next()
                .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
                && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
        };
        if !parts.iter().all(ident) {
            return Err(format!(
                "`{qualified}` is not a C++ class name in namespaces, so the entry \
                 cannot declare it"
            ));
        }
        let (class, ns) = parts.split_last().expect("split yields one part or more");
        let open: String = ns.iter().map(|n| format!("namespace {n} {{ ")).collect();
        let close = "} ".repeat(ns.len());
        Ok(Self {
            class: parts.join("::"),
            forward: format!(
                "{open}class {class};{}",
                if ns.is_empty() {
                    String::new()
                } else {
                    format!(" {}", close.trim_end())
                }
            ),
        })
    }
}

/// One node on one executor: which node, and the index that executor's
/// `node_builder` hands it (issue 1272 — the index restarts per sched task).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SetupNode {
    /// Index into `LoweredEntry::nodes`.
    pub node: usize,
    /// The node's position among the nodes ONE setup builds on ONE executor.
    pub on_executor: usize,
}

/// The board's C-ABI runners, as symbol NAMES.
///
/// A C symbol name is part of the C ABI, not of any one template (RFC-0091
/// §8b): the C pack calls these, and so would any language that speaks the C
/// ABI. Carried rather than assembled from a prefix — `BoardFamily::c_abi_runners`
/// says why. A pack whose board call is NOT the C ABI (C++'s `Board::` class)
/// ignores them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredRunners {
    pub run_components: Option<String>,
    pub run_sched_tasks: Option<String>,
    /// See [`CAbiRunners::run_sched_tasks_backed`] (issue 1970).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_sched_tasks_backed: Option<String>,
    /// See [`CAbiRunners::run_levels`] (phase-509 P9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_levels: Option<String>,
    /// See [`CAbiRunners::takes_executor_storage`].
    pub takes_executor_storage: bool,
}

impl From<CAbiRunners> for LoweredRunners {
    fn from(r: CAbiRunners) -> Self {
        LoweredRunners {
            run_components: r.run_components.map(String::from),
            run_sched_tasks: r.run_sched_tasks.map(String::from),
            run_sched_tasks_backed: r.run_sched_tasks_backed.map(String::from),
            run_levels: r.run_levels.map(String::from),
            takes_executor_storage: r.takes_executor_storage,
        }
    }
}

/// How the entry hands control to the board. `None` on a metadata probe,
/// which returns before the board wrapper.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredBoot {
    pub runners: LoweredRunners,
    /// The plan runs one executor per sched task (`ExecutorShape::SchedTasks`).
    pub sched_tasks: bool,
    /// Issue 1551 — the sched task runner takes every sched task's executor storage from
    /// the entry. Only ever true with `sched_tasks`.
    pub sched_task_storage: bool,
    /// Issue 1568 — the C-ABI `run_components` takes the single executor's
    /// storage from the entry. Only ever true WITHOUT `sched_tasks`. A pack that
    /// does not call the C-ABI runner (C++'s `Board::run_components` reaches
    /// the same `.bss` shape through `GlobalStorageHolder`) ignores it.
    pub component_storage: bool,
    /// The sched task count, when `sched_tasks`; 0 otherwise.
    pub n_sched_tasks: usize,
    /// Issues 1598 + 1232 — each spawned sched task's TASK memory (stack + control
    /// block), declared by the entry for a family whose sched task runner takes it
    /// ([`crate::CAbiRunners::sched_task_memory`]). `None` without `sched_tasks` or
    /// for a family whose kernel allocates the stack itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_memory: Option<LoweredTaskMemory>,
}

/// The sched tasks' memory an entry declares (issues 1598 + 1232). One row per
/// sched task, by sched task index.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredTaskMemory {
    /// The header that spells the per-RTOS declaration macros
    /// (`NROS_SCHED_TASK_MEMORY_DEFINE` / `_MEMORY` / `_MEMORY_NONE`).
    pub header: String,
    pub rows: Vec<TaskStackRow>,
}

/// One sched task's row of [`LoweredTaskMemory`].
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TaskStackRow {
    pub index: usize,
    /// `false` for the boot sched task, which runs on the caller and has no memory.
    pub spawned: bool,
    /// The declared size, or the family's stated default; `0` lets the
    /// family header pick its board knob.
    pub bytes: u64,
    /// phase-509 P9 -- the stack is DERIVED from the level's members by the
    /// family header (`NROS_LEVEL_STACK_BYTES`), because the level declares
    /// none and the family derives ([`crate::SchedTaskMemory::derives_level_stacks`]).
    /// `bytes` is then 0.
    #[serde(default)]
    pub derived: bool,
    /// Issue 2019 -- the largest stack a member of this level states
    /// (`system.toml [[component]] stack_bytes`), the `member` of
    /// `NROS_LEVEL_STACK_BYTES(member)`; `0` when none states one (the
    /// port's per-callback default). Read only when `derived`.
    #[serde(default)]
    pub member_bytes: u64,
}

impl LoweredTaskMemory {
    /// The rows for a sched task table, from the family's lowering
    /// ([`crate::SchedTaskMemory::stacks`]). `stack_bytes` 0 is "undeclared".
    /// `member_bytes[i]` is the largest stack a member of sched task `i` states (0:
    /// none, or shorter than the table), what a derived row passes to
    /// `NROS_LEVEL_STACK_BYTES`.
    pub fn for_sched_tasks(
        mem: &crate::SchedTaskMemory,
        stack_bytes: &[u64],
        member_bytes: &[u64],
    ) -> Self {
        let declared: alloc::vec::Vec<Option<u64>> =
            stack_bytes.iter().map(|b| (*b > 0).then_some(*b)).collect();
        LoweredTaskMemory {
            header: mem.header.into(),
            rows: mem
                .stacks(&declared)
                .into_iter()
                .enumerate()
                .map(|(index, bytes)| TaskStackRow {
                    index,
                    spawned: bytes.is_some(),
                    bytes: bytes.unwrap_or(0),
                    // A derived level is `NROS_LEVEL_STACK_BYTES(member)`:
                    // its largest member's stated stack (issue 2019), or the
                    // per-callback default when none states one, plus the
                    // worker frame.
                    derived: mem.derives_level_stacks
                        && bytes.is_some()
                        && declared.get(index).copied().flatten().is_none(),
                    member_bytes: member_bytes.get(index).copied().unwrap_or(0),
                })
                .collect(),
        }
    }

    /// The bytes the spawned sched tasks' stacks reserve, summed — what left the
    /// RTOS heap for `.bss` (issue 1598). A row of `0` defers to the family
    /// header's board knob, so it is counted as nothing: this is a floor on
    /// what moved, never more than the entry declares.
    pub fn spawned_bytes(&self) -> u64 {
        self.rows
            .iter()
            .filter(|r| r.spawned)
            .map(|r| r.bytes)
            .sum()
    }
}

/// The `run_sched_tasks` executor layout: one setup per sched task, and the rows of the
/// sched task table the runner walks.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredSchedTasks {
    pub n: usize,
    pub setups: Vec<SchedTaskSetup>,
    pub rows: Vec<SchedTaskRow>,
}

/// One sched task's setup function: the nodes it builds on the sched task's executor.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SchedTaskSetup {
    pub index: usize,
    pub name: String,
    pub nodes: Vec<SetupNode>,
    /// Only tier 0 registers param services — a process fact.
    pub emits_services: bool,
    /// phase-462 W1 -- the image's contract monitor rows, installed on the
    /// core's one executor before the first node. Only tier 0 (the boot
    /// level, which runs first) carries them, for every level (phase-509
    /// P9b); `None` on every other sched task and when there are none.
    pub monitors: Option<MonitorTable>,
}

/// One sched task row, in neutral terms — what `nros_native_sched_task_spec_t` holds.
///
/// The ENCODINGS are ABI facts: `core_plus1` is the core index plus one with 0
/// meaning unpinned, `preempt_threshold` is -1 when unset. `None` strings are
/// unset; the pack spells that.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SchedTaskRow {
    pub index: usize,
    pub name: String,
    /// `(node name, node namespace, group)` per admitted group (issue 1172).
    pub groups: Vec<(String, String, String)>,
    pub priority: i64,
    pub stack_bytes: u64,
    pub spin_period_us: u64,
    pub core_plus1: u32,
    pub preempt_threshold: i64,
    pub class: Option<String>,
    pub period_us: u64,
    pub budget_us: u64,
    pub deadline_us: u64,
    pub deadline_policy: Option<String>,
}

/// The sched-context wiring on ONE executor (`ExecutorShape::SchedContexts`,
/// issue 1283): one context per sched task, then the node-name and callback-group
/// bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredSched {
    pub n: usize,
    pub contexts: Vec<SchedContext>,
    pub node_binds: Vec<NodeBind>,
    pub group_binds: Vec<GroupBind>,
}

/// One sched task's RTOS-agnostic policy, RAW, as
/// `nros_cpp_create_sched_context_from_policy` takes it (RFC-0052).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SchedContext {
    pub index: usize,
    pub class: Option<String>,
    pub period_us: u64,
    pub budget_us: u64,
    pub deadline_us: u64,
    pub deadline_policy: Option<String>,
    pub os_pri: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeBind {
    pub name: String,
    pub namespace: String,
    pub sched_context: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupBind {
    pub name: String,
    pub namespace: String,
    pub group: String,
    pub sched_task_index: usize,
}

/// The param-services registration — a PROCESS fact, which is why a
/// sched-task entry emits it in sched task 0 alone.
///
/// Lifecycle is not here any more: it is per managed NODE (RFC-0128 D2), so
/// it rides [`crate::LoweredNode::lifecycle_code`] and is registered right
/// after that node is built, on whichever sched task builds it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredServices {
    pub param_services: bool,
}

/// The `.nros_boot_config` blob's facts (RFC-0045, issue 0794). Identity is
/// per NODE, so only a one-node plan carries it; session facts are per IMAGE.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredBootConfig {
    pub node_name: Option<String>,
    pub namespace: Option<String>,
    /// The blob's field is `uint32_t`; the model's is `u8`.
    pub domain: Option<u32>,
    pub locator: Option<String>,
    pub rmw: Option<String>,
    /// Session fields at least one node declared and the image could not
    /// agree on — rendered as a comment above the blob.
    pub conflicts: Vec<String>,
}

/// The contract monitor rows ONE executor installs (phase-462 W1, RFC-0052).
///
/// An image holds at most one: the single executor's, or on a level image
/// (phase-509 P9b) the one the boot level's setup installs for every level.
/// Issue 2021 removed the per-sched-task tables, and with them the sched task index and
/// name the packs used to tell those tables' symbols apart.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MonitorTable {
    pub rows: Vec<MonitorRow>,
    pub ages: Vec<AgeRow>,
    /// phase-462 W3b -- the hazards this executor observes over `rows` /
    /// `ages` (each guard member indexes one of them).
    #[serde(default)]
    pub hazards: Vec<HazardRow>,
    /// Guards and guard members across `hazards`: the counts the packs size
    /// the install's storage buffer by.
    #[serde(default)]
    pub hazard_monitors: usize,
    #[serde(default)]
    pub hazard_members: usize,
    /// play_launch phase 96 W4.2 -- rungs across `hazards` (their `starts_at`
    /// members are counted in `hazard_members`).
    #[serde(default)]
    pub hazard_rungs: usize,
    /// phase-462 W4b -- each contract mode's numbers for `rows` / `ages`,
    /// row for row, in mode-id order (mode `i + 1` is `modes[i]`).
    #[serde(default)]
    pub modes: Vec<ModeVariantRows>,
    /// phase-462 W4c -- the base's deadline for each sched context a mode
    /// moves on this executor (each mode's `deadlines` names the same ones).
    #[serde(default)]
    pub base_deadlines: Vec<ModeDeadlineRow>,
    /// phase-462 W4c -- each row's `sc` is a SCHED TASK INDEX into the setup's
    /// `__nros_sc_ids` (the single-executor sched shape), not a context id.
    #[serde(default)]
    pub deadline_sc_is_sched_task: bool,
    /// GitHub #7749 -- the miss windows of this executor's weakly-hard
    /// callbacks (`nros_cpp_install_miss_windows`).
    #[serde(default)]
    pub miss_windows: Vec<MissWindowRow>,
}

/// GitHub #7749 -- one weakly-hard callback's miss window, in the shape the
/// C/C++ packs render (`nros_cpp_miss_window_row_t`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissWindowRow {
    /// The callback's ref, which the reports name.
    pub callback: String,
    /// The subscription's topic, or `None` for a timer.
    pub topic: Option<String>,
    /// The timer's period, µs; 0 for a subscription.
    pub timer_period_us: u64,
    pub deadline_us: u32,
    /// `(m, K)`, or `None`.
    pub in_window: Option<(u32, u32)>,
    /// `c`, or `None`.
    pub consecutive: Option<u32>,
}

/// phase-462 W4c -- one sched-context deadline in one mode
/// (`nros_cpp_mode_deadline_t`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeDeadlineRow {
    pub sc: u8,
    pub deadline_us: u32,
}

/// phase-462 W4b -- one contract mode's numbers for a [`MonitorTable`], in the
/// shape the C/C++ packs render (`nros_cpp_mode_row_t` /
/// `nros_cpp_mode_age_row_t`). Every other field of a row is the base row's.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeVariantRows {
    /// The mode's numbers for each rate/latency row; EMPTY when they are the
    /// base's, row for row (the install then aliases the base table).
    pub rows: Vec<ModeRow>,
    /// Each sub row's mode numbers; EMPTY when they are the base's.
    pub ages: Vec<ModeAgeRow>,
    /// phase-462 W4c -- this mode's deadline for each context of
    /// [`MonitorTable::base_deadlines`], in its order.
    #[serde(default)]
    pub deadlines: Vec<ModeDeadlineRow>,
    /// phase-462 W4c -- how long entering this mode may take, ms; 0 = none.
    #[serde(default)]
    pub switch_budget_ms: u32,
    /// phase-462 W4c -- the reaction path that budget belongs to ("" = none).
    #[serde(default)]
    pub reaction: String,
}

/// phase-462 W4b -- one contract mode's name and the suffix of its id
/// constant (`NROS_MODE_<ident>`), computed once by
/// `nros_orchestration_ir::mode_variants::mode_const_name`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeName {
    pub name: String,
    pub ident: String,
    pub id: u16,
}

/// phase-462 W4b -- the numbers one mode gives one rate/latency row.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeRow {
    pub min_rate_hz_milli: u32,
    pub max_latency_ms: u32,
    pub route_max_latency_ms: u32,
    pub route_deadline_ms: u32,
}

/// The numbers one mode gives one sub row (`nros_cpp_mode_age_row_t`). A mode
/// with no path publishing the topic states `max_outage_ms` 0, so no outage
/// accrues in it (rlm contract-semantics 4.3, `sub.max_outage`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeAgeRow {
    pub max_latency_ms: u32,
    pub max_outage_ms: u32,
}

/// phase-462 W3b -- one hazard of a [`MonitorTable`], in the shape the C/C++
/// packs render: `nros_cpp_hazard_row_t` and its arrays.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HazardRow {
    pub key: String,
    pub ftti_ms: u32,
    pub settle_ms: u32,
    pub monitors: Vec<HazardMonitor>,
    /// Rate-row index of the `safe_state` publisher; `0xFFFF` = none
    /// (`NROS_CPP_HAZARD_NO_SINK`).
    pub sink: u16,
    /// phase-462 W3c -- the reaction id the hook receives on detection; 0 =
    /// none.
    #[serde(default)]
    pub reaction_id: u16,
    /// play_launch phase 96 W4.2 -- the hazard's ladder, top rung first
    /// (`nros_cpp_hazard_rung_t`). Empty: no rung route is monitored.
    #[serde(default)]
    pub rungs: Vec<HazardRung>,
    /// rlm v0.3.13 -- the safety requirement the hazard traces to, as `id` or
    /// `id (source)`; empty = none. Rendered as a comment beside the row.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub requirement: String,
}

/// play_launch phase 96 W4.2 -- one rung of a [`HazardRow`]'s ladder.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HazardRung {
    /// The baked mode id the rung is; `0xFFFF` = not a mode
    /// (`NROS_CPP_HAZARD_NO_MODE`).
    pub mode: u16,
    /// Rate-row index of a publisher on the rung's output; `0xFFFF` = none
    /// observed here (`NROS_CPP_HAZARD_NO_SINK`).
    pub output_row: u16,
    /// The rung's route, ms; 0 = not judged.
    pub route_ms: u32,
    /// 0 rung, 1 window, 2 floor.
    pub role: u8,
    /// The guard members of the rung's `starts_at` node.
    pub starts_at: Vec<HazardMember>,
    /// phase-560 W8 -- the level's name as the model spells it
    /// (`degradation_levels[].level`), which `hazard-level-runtime` reports.
    #[serde(default)]
    pub level: String,
}

/// phase-462 W3b -- one guard of a [`HazardRow`].
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HazardMonitor {
    pub all_of: bool,
    pub members: Vec<HazardMember>,
}

/// phase-462 W3b -- one guard member: `kind` 0 = an age row, 1 = a rate row
/// (`NROS_CPP_HAZARD_MEMBER_AGE` / `_RATE`), and its index in that table.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HazardMember {
    pub kind: u8,
    pub row: u16,
}

impl MonitorTable {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.ages.is_empty() && self.miss_windows.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MonitorRow {
    pub topic: String,
    pub fqn: String,
    pub min_rate_hz_milli: u32,
    pub max_latency_ms: u32,
    /// phase10-B3 -- the route's trigger topic (empty: no route) and budget.
    #[serde(default)]
    pub route_trigger: String,
    #[serde(default)]
    pub route_max_latency_ms: u32,
    /// phase-503 -- the route's supervised deadline (ms, 0 = none), the
    /// reaction it starts (the contract's path ref and the id the hook
    /// receives, 0 = none) and the supervising mechanism (0 executor, 1 timer).
    #[serde(default)]
    pub route_deadline_ms: u32,
    #[serde(default)]
    pub reaction: String,
    #[serde(default)]
    pub reaction_id: u16,
    #[serde(default)]
    pub mechanism: u8,
    /// The `min_rate` tolerance, µs (the producing timer's release jitter);
    /// `None` when no fact states it, which leaves the rate unverified (rlm
    /// register K14).
    #[serde(default)]
    pub min_rate_tolerance_us: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgeRow {
    pub topic: String,
    pub fqn: String,
    /// One-hop latency bound, publish to take, ms; 0 = not judged at run
    /// time.
    #[serde(default)]
    pub max_latency_ms: u32,
    /// Outage bound, ms; 0 = none.
    #[serde(default)]
    pub max_outage_ms: u32,
    /// The target's discovery allowance, ms, on the first outage interval.
    #[serde(default)]
    pub discovery_allowance_ms: u32,
    /// phase-462 W5b -- the contract's `deadline`, ms; 0 = none.
    #[serde(default)]
    pub deadline_ms: u32,
}

/// phase-308 — a metadata probe's tail: the identity it stamps into the
/// sidecar it writes. A probe runs setup once and dumps; it has no board
/// wrapper and no boot-config blob.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoweredProbe {
    pub package: String,
    pub component: String,
    pub executable: String,
    /// The sidecar's `language` field, in `nros_lang::Language`'s serde repr.
    pub language: String,
    pub out_path: String,
}

/// The family's serde spelling, for a consumer holding only the string.
///
/// Used by a pack's spelling filter (`cpp_board_class`), which receives the
/// serialised family from the template; an unknown string is `None`, never a
/// guess.
pub fn family_from_str(s: &str) -> Option<BoardFamily> {
    BoardFamily::ALL.into_iter().find(|f| f.as_str() == s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_round_trips_through_its_spelling() {
        for f in BoardFamily::ALL {
            assert_eq!(family_from_str(f.as_str()), Some(f));
        }
        assert_eq!(family_from_str("zigos"), None);
    }

    /// What moved to `.bss` is every SPAWNED sched task's stack — the boot sched task
    /// runs on the caller and reserves none — with an undeclared sched task at the
    /// family default. Issue 1598's follow-up subtracts exactly this from the
    /// FreeRTOS heap default, so counting the boot sched task would shrink the heap
    /// by a stack that never left it.
    #[test]
    fn spawned_bytes_counts_spawned_sched_tasks_only() {
        let mem = crate::SchedTaskMemory {
            header: "h",
            boot_sched_task: crate::BootSchedTask::Last,
            default_stack_bytes: 262_144,
            derives_level_stacks: false,
        };
        // tier 0 declares 4 KiB, tier 1 nothing, tier 2 is the boot tier.
        let lowered = LoweredTaskMemory::for_sched_tasks(&mem, &[4096, 0, 999], &[]);
        assert_eq!(lowered.spawned_bytes(), 4096 + 262_144);
        // A Zephyr-shaped default of 0 defers to a board knob, so it states
        // nothing rather than a number it does not know.
        let deferred = crate::SchedTaskMemory {
            default_stack_bytes: 0,
            ..mem
        };
        assert_eq!(
            LoweredTaskMemory::for_sched_tasks(&deferred, &[0, 0], &[]).spawned_bytes(),
            0
        );
    }

    /// phase-509 P9 (RFC-0108 D3) -- on a family that derives level stacks,
    /// a spawned level that declares none is DERIVED (the header's
    /// `NROS_LEVEL_STACK_BYTES`), an authored `stack_bytes` stays the expert
    /// override, and the boot level, which runs on the caller, is neither.
    #[test]
    fn an_undeclared_spawned_level_derives_its_stack() {
        let zephyr = crate::BoardFamily::Zephyr
            .c_abi_runners()
            .and_then(|r| r.sched_task_memory)
            .expect("Zephyr takes sched task memory");
        let rows = LoweredTaskMemory::for_sched_tasks(&zephyr, &[0, 0, 8192], &[]).rows;
        let derived: Vec<(bool, bool, u64)> = rows
            .iter()
            .map(|r| (r.spawned, r.derived, r.bytes))
            .collect();
        assert_eq!(
            derived,
            [(false, false, 0), (true, true, 0), (true, false, 8192)]
        );
        // phase-509 P10 -- FreeRTOS and NuttX boot the LAST row and derive
        // the spawned ones too.
        for family in [crate::BoardFamily::Freertos, crate::BoardFamily::Nuttx] {
            let mem = family
                .c_abi_runners()
                .and_then(|r| r.sched_task_memory)
                .expect("the family takes sched task memory");
            let rows: Vec<(bool, bool)> =
                LoweredTaskMemory::for_sched_tasks(&mem, &[0, 4096, 0], &[])
                    .rows
                    .iter()
                    .map(|r| (r.spawned, r.derived))
                    .collect();
            assert_eq!(rows, [(true, true), (true, false), (false, false)]);
        }
    }

    // GitHub #6930.
    #[test]
    fn a_factory_class_is_declared_in_its_namespaces() {
        let f = |q| FactoryClass::new(q).map(|f| (f.class, f.forward));
        assert_eq!(
            f("a::b::C").unwrap(),
            (
                "a::b::C".into(),
                "namespace a { namespace b { class C; } }".into()
            )
        );
        assert_eq!(f("::C").unwrap(), ("C".into(), "class C;".into()));
        assert!(f("a-b::C").is_err());
        assert!(f("a::").is_err());
    }
}
