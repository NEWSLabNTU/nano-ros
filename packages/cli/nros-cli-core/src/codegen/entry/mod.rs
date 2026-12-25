//! Phase 219.A — Entry-pkg codegen shared module.
//!
//! Lifts the pkg-index walk + launch.xml parse + register-call
//! resolution out of the Rust `nros::main!()` proc-macro (which lives
//! in `packages/core/nros-macros/src/main_macro.rs`) into one place
//! every front-end can call. Every pack renders from one lowering of a single
//! in-memory [`Plan`] IR ([`lower`]), so the per-language differences are
//! templates and spelling filters, never Rust emitters.
//!
//! Surface (per phase doc §3.2):
//!
//! ```ignore
//! use nros_cli_core::codegen::entry::{Lang, Plan, plan_from_launch};
//!
//! let plan = plan_from_launch(PlanInput {
//!     workspace: ws.as_path(),
//!     launch_spec: "demo_bringup:system.launch.xml",
//!     board: Some("linux".into()),
//!     arg_overrides: vec![],
//! })?;
//! // phase-494 — one renderer for every C-ABI pack; the language picks the
//! // pack (`pack::entry_pack_for`), and the pack is data.
//! let src = emit::emit_typed(lang, &plan)?;
//! ```
//!
//! Errors carry enough context that the CLI verb's `eyre::Result`
//! wrapper passes them through verbatim.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr, bail};
use nros_orchestration_ir::{
    CallbackGroupDecl, ResolvedSchedTaskTable, SchedTaskResolveError, resolve_sched_tasks,
};

use crate::orchestration::cargo_metadata_schema::{NodeOverride, SchedTaskDef};

/// phase-494 — the ONE renderer for every `LoweredEntry` pack. `emit_c.rs`
/// and `emit_cpp.rs` were the two per-language emitters it replaced.
pub mod emit;
pub mod emit_rust;
/// phase-494 — the packs' spelling filters, the only per-language Rust left.
mod filters;
#[cfg(test)]
mod golden;
/// phase-494 — `Plan` → `LoweredEntry`, once, for every pack.
pub mod lower;
pub mod metadata;
/// phase-432 W2.4 — the shared Rust-entry parity corpus, this side.
#[cfg(test)]
mod parity;

pub mod registered_node;

/// phase-432 W3.2 — the entry pack manifests and the one routing decision.
pub mod pack;
pub mod priority_record;
pub mod px4;
mod render;

/// The entry emitters' target language.
///
/// phase-432 W2.1 — an ALIAS now, not a second declaration. This enum and
/// `orchestration::ComponentLanguage` were the same three variants with no
/// relationship between them, so a language added to one was invisible to the
/// other; issue 1062 is that already shipped. `Lang::parse` moved to
/// `nros_lang::Language::parse` with it, aliases (`c++`, `cxx`) intact.
pub type Lang = nros_lang::Language;

/// Resolved plan handed to one of the three emitters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Board key from `plan_from_model`'s `board` argument; `"linux"` (the host board) by default.
    pub board: String,
    /// Per-node entries in launch-file order (top-scope first, then
    /// each `<group>`'s children). Duplicates per `(pkg, exec)` are
    /// preserved — multiple instances of the same Node pkg may occur
    /// in a single launch.
    pub nodes: Vec<PlanNode>,
    /// Absolute paths of every file the plan read. Caller emits these
    /// as `cargo:rerun-if-changed=` / `--depfile` entries for build-
    /// system rebuild correctness.
    pub depfile_paths: Vec<PathBuf>,
    /// Bringup-pkg name from the launch spec (`"demo_bringup"` for
    /// `"demo_bringup:system.launch.xml"`). Surfaced so emitters can
    /// thread it into the generated banner.
    pub bringup: String,
    /// Resolved launch-file path; surfaces in the generated header
    /// banner.
    pub launch_file: PathBuf,
    /// RFC-0128 D2 (phase-554 W2) — the nodes this image runs that the model
    /// marks MANAGED, in launch declaration order, each with its own boot
    /// autostart (RFC-0128 D6). Each gets its own lifecycle machine under its
    /// own name; none is registered on the executor's identity. Empty ⇒ the
    /// image registers no lifecycle machine.
    pub managed_nodes: Vec<ManagedPlanNode>,
    /// `[param_services]` (or `features=["param_services"]`) enabled — register the
    /// ROS 2 parameter services. (#116)
    pub param_services: bool,
    /// `[safety]` (or `features=["safety"]`) enabled. (#118)
    pub safety: Option<bool>,
    /// Raw `[tasks.*]` for the W4 sched task resolver. Empty ⇒ single-sched-task. (#119)
    pub sched_tasks: BTreeMap<String, SchedTaskDef>,
    /// Raw `[[node_overrides]]` for the W4 sched task resolver. (#119)
    pub node_overrides: Vec<NodeOverride>,
    /// Phase 269 (W4) — resolved sched task table (populated by [`resolve_plan_sched`]).
    /// `None` until the caller invokes the resolver. Emitters check this to gate
    /// sched-context wiring: `None` or `is_single_sched_task()` → byte-identical output.
    pub resolved_sched_tasks: Option<ResolvedSchedTaskTable>,
    /// Issue 0794 — the image's RFC-0045 baked SESSION rung, folded from the
    /// model's per-node `execution.deploy` entries by [`baked_session`].
    /// `Default` (everything `None`) for a plan whose model declares none,
    /// which is what every hand-built test plan wants.
    pub session: BakedSession,
}

/// RFC-0128 D2 — one managed node of a [`Plan`], named as the plan names its
/// node (`PlanNode::name` / `namespace`, from the same FQN split).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedPlanNode {
    pub namespace: String,
    pub name: String,
    /// Its boot autostart as the runtime encodes it: 0 none, 1 configure,
    /// 2 active.
    pub autostart_code: u8,
}

// phase-326 (issue 0364): ~~`Plan::for_host`~~ / `Plan::hosts` / `PlanNode.host`
// are gone. They partitioned a multi-host launch at BAKE time from the
// `<node machine="…">` attribute — ROS 1 roslaunch syntax ROS 2 rejects.
// Multi-host is now a resolve-time launch argument (`host:=<id>` + `if=`
// conditions), so a per-host SystemModel already contains only that host's
// nodes and the bake needs no partition step.

/// Issue 0052 / 0303 — one lowered QoS override on a plan node.
///
/// The lowering (parameter key/value strings → `(topic, role, policy, value)`
/// codes) lives in `nros_orchestration_ir::qos_override`, shared with the
/// `nros::main!` proc-macro, and REJECTS what it cannot lower. A plan therefore
/// never carries an override the emitters would silently drop.
pub type QoSOverrideSpec = nros_orchestration_ir::qos_override::LoweredOverride;

/// One Node-pkg invocation in launch order.
///
/// `pkg` is the cargo-style pkg name (sanitised via [`sanitize_pkg`]
/// for symbol-name use). `exec` and `name` come straight from the
/// launch XML; today only `pkg` drives codegen (the per-pkg mangled
/// register symbol is keyed on it), but the `exec` / `name` fields
/// stay on the IR for `<param>` / `<remap>` routing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanNode {
    pub pkg: String,
    pub exec: String,
    pub name: Option<String>,
    pub namespace: Option<String>,
    /// Phase 240.2 (RFC-0043) — fully-qualified C++ component class
    /// (`"talker_pkg::Talker"`), from `nano_ros_node_register(CLASS …)` via the
    /// cmake metadata. Required by the **typed** C++ entry pack
    /// which constructs the class; `None` for the legacy register-symbol path.
    pub class_name: Option<String>,
    /// Phase 240.2 — the component class header to `#include`
    /// (`"talker_pkg/Talker.hpp"`). Paired with `class_name`.
    pub class_header: Option<String>,
    /// GitHub #6930 -- the class is constructed through the factory its own
    /// translation unit defines (`RCLCPP_COMPONENTS_REGISTER_NODE`), because
    /// the registration named no header: cmake metadata `"construct":
    /// "factory"`. `class_header` is `None` then.
    pub class_factory: bool,
    /// Phase 240.4 (RFC-0043) — component implementation language from the
    /// cmake metadata. `None` for the launch-only legacy path. The **typed**
    /// entry emitter branches on it: a [`Lang::C`] node is constructed via its
    /// C-ABI factory + `configure(node_handle, self)` seam (`RCLC_C_COMPONENT`),
    /// a [`Lang::Cpp`] node via its C++ class + `configure(node)`.
    ///
    /// phase-469 — the ENUM, not the string it is written as. Every consumer
    /// asked `lang.as_deref() == Some("c")`, which is a decision the compiler
    /// cannot see: a fourth language would have routed to the C++ arm by
    /// falling off the comparison, silently, in generated code. The field
    /// carries a `Language` now, so each of those is an `==` the compiler
    /// checks and a new variant is a build error at every site that branches.
    pub lang: Option<Lang>,
    /// Phase 242.4 (RFC-0044) — component *shape* from the cmake metadata:
    /// `"rclcpp"` (IS-A-node, ctor-wired — construct-with-handle) or `"configure"`
    /// (RFC-0043 default-construct + `configure(Node&)`). `None` ⇒ `"configure"`
    /// (back-compat). The **typed** entry emitter branches construct on it: an
    /// `"rclcpp"` C++ node is placement-new'd with the executor handle *after*
    /// `nros::init` (the ctor owns the node); a `"configure"` node keeps the
    /// 240.x static-construct-then-`configure(node)` path.
    pub shape: Option<String>,
    /// Phase 211.H (issue 0052) — per-topic QoS overrides decomposed from this
    /// node's `qos_overrides.<topic>.<role>.<policy>` launch params. Empty when
    /// none. The typed C++ entry emitter bakes them into a
    /// `node.set_qos_overrides(...)` call before `configure(node)`.
    pub qos_overrides: Vec<QoSOverrideSpec>,
    /// Launch `<param name= value=>` initials (NON-qos params; qos ones go to
    /// `qos_overrides`). Preserved in launch-file order. (#116)
    pub params: Vec<(String, String)>,
    /// Phase 305 W3 (issue 0255) — launch `<remap from= to=/>` rules `(from, to)`,
    /// in launch declaration order (node-level rules first, then group-level —
    /// first match wins at runtime). The typed emitters bake one
    /// `nros_cpp_declare_remap` call per pair so entity registration resolves
    /// `~`/relative names + substitutes matches (executor-side table).
    pub remaps: Vec<(String, String)>,
    /// Per-component callback-group names (from cmake metadata). Empty until the
    /// W4 cmake surface lands. (#119)
    pub callback_groups: Vec<String>,
    /// Resolved sched-context/sched task index. `None` until W4 resolves sched tasks. (#119)
    pub sched_context: Option<u8>,
    /// Phase 273 (RFC-0047 W2) — group → sched task bindings from `system.toml
    /// [[component]].group_tasks`. Populated by `plan_from_model` when the
    /// matching `[[component]]` carries `group_tasks`. Used by `resolve_plan_sched`
    /// to assign each callback group's sched task directly, without needing
    /// `[[node_overrides]]`.
    pub group_tasks: BTreeMap<String, String>,
    /// Issue 2019 -- the stack this node's callbacks need, in bytes, from
    /// `system.toml [[component]] stack_bytes` (carried in the nano-ros
    /// overlay beside the model). A level's derived stack is its largest
    /// member's plus the worker frame (`NROS_LEVEL_STACK_BYTES(member)`);
    /// `None` leaves the member at the port's per-callback default.
    pub stack_bytes: Option<u32>,
}

impl PlanNode {
    // Phase 258 (Track 2, follow-up) — ~~`register_symbol()`~~ (the dead
    // `__nros_component_<pkg>_register` mangled-symbol string) is gone. The
    // post-257 entries link `__nros_component_<pkg>_install`, not `_register`;
    // nothing consumed this string.

    /// Cmake target name for the static lib the Node pkg's
    /// `nano_ros_node_register()` produces:
    /// `<pkg>_<exec>_component`. The Entry pkg's auto-link
    /// (`nano_ros_entry(... LAUNCH …)`) consumes this string.
    pub fn cmake_link_target(&self) -> String {
        format!("{}_{}_component", sanitize_pkg(&self.pkg), self.exec)
    }
}

/// How a generated entry drives its executor(s) — the branch BOTH entry packs
/// take, decided once.
///
/// issue 1283 — the C and C++ packs each derived this, and differently. C
/// asked `!sched_tasks.is_empty()`, C++ asked `!is_single_sched_task()`; `resolve_sched_tasks`
/// synthesises one `default` sched task whenever a node declares callback groups
/// without a `[tiers]` table, so for that plan C called `run_sched_tasks` with one
/// sched task while C++ called `run_components`. And C had no [`Self::SchedContexts`]
/// arm at all, so a group-split plan fell through to [`Self::Single`] and every
/// group ran at the executor's default scheduling, with nothing reporting it.
/// Issue 1172 was the same shape one layer down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutorShape {
    /// One executor, default scheduling: no sched tasks, or only the synthesised
    /// `default` one.
    Single,
    /// One executor, with one sched context per sched task bound by node name and by
    /// callback group (RFC-0047). The multi-sched-task plans `run_sched_tasks` cannot
    /// express: a node whose groups span sched tasks (its per-sched-task setups construct
    /// whole NODES), or a board with no `run_sched_tasks`.
    SchedContexts,
    /// One executor per sched task, through the board's `run_sched_tasks`.
    SchedTasks,
}

impl Plan {
    /// Whether the resolved table has real sched tasks, i.e. is anything but the
    /// single synthesised `default` sched task (see [`ExecutorShape`], issue 1283).
    pub fn is_multi_sched_task(&self) -> bool {
        self.resolved_sched_tasks
            .as_ref()
            .is_some_and(|t| !t.is_single_sched_task())
    }

    /// [`Self::executor_shape`] with its cause (GitHub #7056).
    pub fn executor_report(&self) -> ExecutorReport {
        let shape = self.executor_shape();
        let cause = (shape == ExecutorShape::SchedContexts).then(|| {
            let split = self
                .resolved_sched_tasks
                .as_ref()
                .map(|t| t.group_split_nodes())
                .unwrap_or_default();
            if split.is_empty() {
                SchedContextsCause::NoSchedTaskRunner {
                    board: self.board.clone(),
                }
            } else {
                SchedContextsCause::SplitNodes(split)
            }
        });
        ExecutorReport { shape, cause }
    }

    /// The executor branch every entry pack takes for this plan. The packs
    /// consume it; none re-derives it (issue 1283).
    ///
    /// A metadata probe is the one caller-side refinement, and it is C++-only:
    /// a probe never takes `run_sched_tasks` (see `lower::lower_image`), so it maps
    /// [`ExecutorShape::SchedTasks`] to [`ExecutorShape::SchedContexts`].
    pub fn executor_shape(&self) -> ExecutorShape {
        let Some(sched_tasks) = self
            .resolved_sched_tasks
            .as_ref()
            .filter(|_| self.is_multi_sched_task())
        else {
            return ExecutorShape::Single;
        };
        if sched_tasks.has_group_split_node() || !board_has_run_sched_tasks(&self.board) {
            ExecutorShape::SchedContexts
        } else {
            ExecutorShape::SchedTasks
        }
    }
}

/// Why a multi-sched-task plan runs on ONE executor ([`ExecutorShape::SchedContexts`]).
///
/// GitHub #7056 -- the entry took that shape silently, so an image whose plan
/// listed six tasks booted with no task thread at all, and nothing said so: a
/// P3 hog held P0's 10 ms period to 18-139 ms. The shape stays (RFC-0047 keeps
/// the single-executor fallback, and `realtime-cpp-subnode-portable` is its
/// proof), but the cause is now printed and recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchedContextsCause {
    /// Nodes whose callback groups run on more than one sched task: a per-task
    /// executor builds whole nodes, so their groups cannot be split between
    /// task threads.
    SplitNodes(Vec<nros_orchestration_ir::GroupSplitNode>),
    /// The board family exports no `run_sched_tasks` runner.
    NoSchedTaskRunner {
        /// The board key.
        board: String,
    },
}

/// The executor shape an entry runs, and why when it is the single-executor
/// fallback for a multi-sched-task plan (GitHub #7056).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutorReport {
    /// The shape the entry packs emit.
    pub shape: ExecutorShape,
    /// `Some` exactly when `shape` is [`ExecutorShape::SchedContexts`].
    pub cause: Option<SchedContextsCause>,
}

impl ExecutorShape {
    /// The name the priority record states it by.
    pub fn as_str(self) -> &'static str {
        match self {
            ExecutorShape::Single => "single",
            ExecutorShape::SchedContexts => "sched_contexts",
            ExecutorShape::SchedTasks => "sched_tasks",
        }
    }
}

impl ExecutorReport {
    /// One executor and no sched tasks.
    pub fn single() -> Self {
        ExecutorReport {
            shape: ExecutorShape::Single,
            cause: None,
        }
    }

    /// What a single-executor multi-sched-task entry does and why, in plain
    /// words: which nodes or which board, and that no task preempts another.
    /// `None` for every other shape.
    fn finding(&self) -> Option<String> {
        let cause = self.cause.as_ref()?;
        let why = match cause {
            SchedContextsCause::SplitNodes(nodes) => {
                let list = nodes
                    .iter()
                    .map(|n| format!("node `{}` ({})", n.node, n.describe_bindings()))
                    .collect::<Vec<_>>()
                    .join("; ");
                format!(
                    "{list} binds its callback groups to more than one sched task, and a \
                     per-task executor builds whole nodes. Give each group its own node, or \
                     bind all of a node's groups to one task, to get one thread per task"
                )
            }
            SchedContextsCause::NoSchedTaskRunner { board } => format!(
                "board `{board}` has no `run_sched_tasks` runner, so it cannot start one \
                 thread per task"
            ),
        };
        Some(format!(
            "the sched tasks run on ONE executor, as priority contexts: no task thread is \
             started and no task preempts another. {why}"
        ))
    }

    /// The lint that reports the fallback: for a split node,
    /// `rt-profile-split-node`, a member of the analysable profile
    /// (`nros::analysable`, RFC-0151 D15); for a board with no task runner,
    /// `rt-realization` (the board does not realize what the plan states).
    fn diag(&self) -> Option<nros_diagnostic_codes::Diag> {
        Some(match self.cause.as_ref()? {
            SchedContextsCause::SplitNodes(_) => nros_diagnostic_codes::Diag::RtProfileSplitNode,
            SchedContextsCause::NoSchedTaskRunner { .. } => {
                nros_diagnostic_codes::Diag::RtNotRealized
            }
        })
    }

    /// The level this image gives the finding. On a safety image (one whose
    /// contract supervises a deadline) it is `forbid`: a gap that stops the
    /// build, which no `[lints]` table lowers. Elsewhere the image's `[lints]`
    /// table sets it: a split node stops under the analysable profile
    /// (`[lints] "nros::analysable" = "deny"`, or the member's own row), and
    /// either cause stops when `rt-realization` is denied, as it did before
    /// the split node had a lint of its own. `None` for every shape but the
    /// fallback.
    // GitHub #7061 -- the user's ruling of 2026-12-18: on a safety image it is
    // "stop the build", not "stop unless lowered" (the 2026-12-14 precedent
    // for an unstated horizon), and the analysable profile stops it too.
    pub fn level(
        &self,
        lints: &[(String, nros_diagnostic_codes::Level)],
        safety_image: bool,
    ) -> Option<nros_diagnostic_codes::Level> {
        let diag = self.diag()?;
        if safety_image {
            return Some(nros_diagnostic_codes::Level::Forbid);
        }
        let table: Vec<(&str, nros_diagnostic_codes::Level)> =
            lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
        let at =
            |d: nros_diagnostic_codes::Diag| nros_diagnostic_codes::level(d.entry(), &table, &[]);
        Some(at(diag).max(at(nros_diagnostic_codes::Diag::RtNotRealized)))
    }

    /// The warning printed when the finding is at `warn`, or `None`.
    pub fn warning(&self) -> Option<String> {
        self.finding().map(|f| format!("WARNING: {f}."))
    }

    /// The refusal when this image stops on the finding: always on a safety
    /// image, and elsewhere when the image's `[lints]` table denies the
    /// finding's lint (for a split node, the analysable profile) or
    /// `rt-realization`. `None` when the build goes on.
    // GitHub #7061 -- the user's ruling of 2026-12-18 (option 3).
    pub fn refusal(
        &self,
        lints: &[(String, nros_diagnostic_codes::Level)],
        safety_image: bool,
    ) -> Option<String> {
        let level = self.level(lints, safety_image)?;
        if level < nros_diagnostic_codes::Level::Deny {
            return None;
        }
        let finding = self.finding()?;
        let mut diag = self.diag()?;
        let why = if safety_image {
            "This image supervises a deadline (a safety image), so a scheduling plan it does \
             not run stops the build; no `[lints]` table lowers it here"
                .to_string()
        } else {
            let table: Vec<(&str, nros_diagnostic_codes::Level)> =
                lints.iter().map(|(n, l)| (n.as_str(), *l)).collect();
            let own = nros_diagnostic_codes::level(diag.entry(), &table, &[]);
            if own < nros_diagnostic_codes::Level::Deny {
                // Stopped by `rt-realization` alone: name the lint that did.
                diag = nros_diagnostic_codes::Diag::RtNotRealized;
            }
            let name = diag.entry().lint.map_or("", |l| l.name);
            if diag == nros_diagnostic_codes::Diag::RtProfileSplitNode {
                format!(
                    "The image's `[lints]` table denies the analysable profile \
                     (`nros::analysable`, or `{name}` itself); set `{name} = \"warn\"` to \
                     accept this for the image"
                )
            } else {
                format!(
                    "The image's `[lints]` table denies `{name}`; set it to \"warn\" to accept \
                     this for the image"
                )
            }
        };
        let name = diag.entry().lint.map_or("", |l| l.name);
        Some(format!(
            "error[{}] {name}: {finding}.\n  {why}.",
            diag.code()
        ))
    }
}

/// The sha256 of the SystemModel file at `path`, lowercase hex: what the
/// real-time levels record as `model_sha256`, so a consumer that pairs them
/// with a model can refuse a different one (GitHub #7587).
pub fn model_sha256(path: &std::path::Path) -> Result<String, String> {
    use sha2::Digest as _;
    let bytes =
        std::fs::read(path).map_err(|e| format!("reading the model `{}`: {e}", path.display()))?;
    Ok(sha2::Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Whether the board family has a `run_sched_tasks` runner. ThreadX does not, so a
/// sched-task ThreadX plan takes the sched-context path in BOTH packs.
///
/// Issue 1285: this reads the `run_sched_tasks` half of
/// `BoardFamily::c_abi_runners`, the one record of which runners each family
/// exports, and it names no board. Issue 1286 gave ThreadX a
/// `run_components` and no `run_sched_tasks`, and this stayed `false` for it
/// without an edit. Both packs' `run_sched_tasks` sit on those C-ABI symbols.
///
/// An unknown key answers `false` here rather than guessing a family. Every
/// emitter refuses such a key, naming the known ones, before it renders
/// anything, so this answer is never used.
fn board_has_run_sched_tasks(board: &str) -> bool {
    crate::orchestration::board_key::board_family(board)
        .ok()
        .and_then(nros_entry_lower::BoardFamily::c_abi_runners)
        .is_some_and(|r| r.run_sched_tasks.is_some())
}

// phase-494 W2 — the view structs that lived here (~~`ServicesView`~~,
// ~~`DeclsView`~~, ~~`QosRowView`~~, ~~`SchedTaskView`~~, ~~`SchedView`~~, ~~`BootConfigView`~~) and
// their builders are `nros_entry_lower`'s `LoweredEntry` image types now, built
// by `lower.rs`. They were the shared half of a projection each emitter also
// made privately; the projection is one function, and the packs render its
// output directly.

/// Issue 0794 — the image-level half of the RFC-0045 baked rung: the SESSION
/// facts the `.nros_boot_config` blob carries beside the node's identity.
///
/// The model states these PER NODE (`execution.deploy.<fqn>.{domain, locator,
/// rmw}`, documented there as "RFC-0045 baked rung on embedded"), because a
/// deploy entry is per node. The blob has ONE of each, because an image opens
/// one session. [`baked_session`] is the fold between the two, and it is the
/// only place that decision is taken.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BakedSession {
    /// `execution.deploy.<fqn>.domain`, when every deployed node agrees.
    ///
    /// `Some(0)` is a real answer and NOT the same as `None`: domain 0 is a
    /// legal ROS domain, which is the whole reason the blob carries presence
    /// BITS rather than reading a zero field as unset.
    pub domain: Option<u8>,
    /// `execution.deploy.<fqn>.locator`, when every deployed node agrees.
    /// An empty string is normalised to `None` — issue 0330's "absent, let the
    /// backend discover" is the established meaning of an empty locator, so
    /// baking `""` WITH the bit set would assert a configured-empty endpoint.
    pub locator: Option<String>,
    /// `execution.deploy.<fqn>.rmw`, when every deployed node agrees. Empty is
    /// normalised to `None` for the same reason `rclc_support_init` does it
    /// (issue 1050 defect (3)): an empty selector is "unset", never a backend
    /// named `""`.
    pub rmw: Option<String>,
    /// Field names at least one node DECLARED but the image could not agree
    /// on, in `domain`/`locator`/`rmw` order.
    ///
    /// The bit is left CLEAR for these — the blob cannot represent "node A on
    /// domain 5, node B on the default", and baking either one would put a
    /// fact in the image that no node asked for. That is not a silent drop:
    /// the generated blob carries a comment naming each field here, which is
    /// where a reader of the emitted TU is already looking.
    pub conflicts: Vec<String>,
}

/// Fold per-node deploy facts into one image-level answer.
///
/// Unanimity, and nothing weaker: every node must declare the SAME value.
/// Any node silent, or any two disagreeing, yields `None` — a partial
/// declaration is a placement the blob cannot express, not a majority vote.
///
/// Returns `(value, declared_by_someone)`; the caller reports the second as a
/// conflict when the first is `None`.
fn unanimous<T: Clone + PartialEq>(vals: &[Option<T>]) -> (Option<T>, bool) {
    let declared = vals.iter().any(Option::is_some);
    let mut it = vals.iter();
    let first = match it.next() {
        Some(v) => v.clone(),
        None => return (None, false),
    };
    if first.is_some() && it.all(|v| *v == first) {
        (first, declared)
    } else {
        (None, declared)
    }
}

/// Build a [`BakedSession`] from the deployed nodes' `(domain, locator, rmw)`.
///
/// The empty-string normalisation happens HERE, before the fold, so that a
/// `Plan` never carries `Some("")` for a field whose bit would then be set on
/// a value that means "unset" to every reader.
fn baked_session(per_node: &[(Option<u8>, Option<String>, Option<String>)]) -> BakedSession {
    fn nonempty(s: &Option<String>) -> Option<String> {
        s.as_deref().filter(|v| !v.is_empty()).map(str::to_string)
    }
    let domains: Vec<Option<u8>> = per_node.iter().map(|(d, _, _)| *d).collect();
    let locators: Vec<Option<String>> = per_node.iter().map(|(_, l, _)| nonempty(l)).collect();
    let rmws: Vec<Option<String>> = per_node.iter().map(|(_, _, r)| nonempty(r)).collect();

    let (domain, domain_declared) = unanimous(&domains);
    let (locator, locator_declared) = unanimous(&locators);
    let (rmw, rmw_declared) = unanimous(&rmws);

    let mut conflicts = Vec::new();
    if domain.is_none() && domain_declared {
        conflicts.push("domain".to_string());
    }
    if locator.is_none() && locator_declared {
        conflicts.push("locator".to_string());
    }
    if rmw.is_none() && rmw_declared {
        conflicts.push("rmw".to_string());
    }
    BakedSession {
        domain,
        locator,
        rmw,
        conflicts,
    }
}

/// Sanitise a pkg name into a valid identifier (`-` → `_`).
///
/// phase-432 W2.4 — DELEGATES to [`nros_entry_lower::sanitize_pkg`]. This body
/// and `main_macro.rs::pkg_to_crate_ident` were character-for-character
/// identical, which made "which identifier does this package become" a
/// question with two authored answers and no test that they agreed. The
/// cmake fn `nano_ros_node_register()` applies the same rule from its own
/// side; it is not Rust and cannot call this one.
pub fn sanitize_pkg(pkg: &str) -> String {
    nros_entry_lower::sanitize_pkg(pkg)
}

/// Issue 0052 — decompose `qos_overrides.<topic>.<role>.<policy>` parameters
/// into the baked override table, sorted for deterministic emission.
///
/// Issue 0303 — this REJECTS an unusable override (unknown role or policy,
/// unparseable value) instead of filtering it away. Silence is the wrong
/// failure mode for QoS: the image would run different delivery semantics than
/// the model declares, invisibly.
fn qos_overrides_from_params(params: &[(String, String)]) -> Result<Vec<QoSOverrideSpec>> {
    nros_orchestration_ir::qos_override::lower_all(
        params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    )
    .map_err(|e| eyre::eyre!("{e}"))
}

/// The complement of [`qos_overrides_from_params`]: everything that is NOT a
/// QoS override, which is what gets baked as declared parameters.
fn non_qos_params(params: &[(String, String)]) -> Vec<(String, String)> {
    params
        .iter()
        .filter(|(name, _)| !nros_orchestration_ir::qos_override::is_qos_override(name))
        .cloned()
        .collect()
}

/// R1-N2 (RFC-0052 / phase-296 W4.1) — build a [`Plan`] from a resolved
/// SystemModel instead of parsing a launch file. The model is the
/// canonical artifact: structure supplies the node list (params included
/// — the embedded image has no record.json), execution supplies sched tasks,
/// group bindings, capability features, and per-node deploy facts.
///
/// `board` picks the sched task sub-table (`nros_entry_lower::sched_task_rtos_key_for`);
/// which nodes this image runs is PLACEMENT (phase-486 W3), never the board.
///
/// `image` is the `[image.<id>]` the plan is for: its own `features` and
/// `node_interfaces` decide what the entry registers (`param_services`,
/// `safety`), the same list the image's sizing reads.
///
/// A safety image with a release derived later stops here: nothing on this
/// road is known to run the real-time driver afterwards. A road that does
/// calls [`plan_from_model_for`].
pub fn plan_from_model(
    model_path: &Path,
    board: Option<String>,
    image: Option<&str>,
) -> Result<Plan> {
    plan_from_model_for(
        model_path,
        board,
        image,
        nros_orchestration_ir::callback_record::FixedPointFollows::No,
    )
}

// GitHub #6326 -- RFC-0151 D6: the driver makes the checks; this road prints.
/// The real-time driver's contract-level checks on `model` (read from
/// `model_path`): every finding printed, and the error when one refuses.
fn contract_stop(
    model: &ros_launch_manifest_model::SystemModel,
    follows: nros_orchestration_ir::callback_record::FixedPointFollows,
    model_path: &Path,
) -> Result<()> {
    let checked = nros_rt_driver::check_contract(
        model,
        follows,
        &format!("model `{}`", model_path.display()),
    );
    let report = checked.report("codegen entry");
    for line in &report.lines {
        eprintln!("{line}");
    }
    match report.error {
        Some(error) => bail!("{error}"),
        None => Ok(()),
    }
}

/// [`plan_from_model`], where `follows` says whether the caller's road runs
/// the real-time driver on the image afterwards, or makes the safety stop
/// itself when it does not ([`resolve_plan_sched_recorded`] does when it
/// derives nothing). Only with [`FixedPointFollows::Yes`] is a release
/// derived later left out of the stop here.
///
/// [`FixedPointFollows::Yes`]: nros_orchestration_ir::callback_record::FixedPointFollows::Yes
pub fn plan_from_model_for(
    model_path: &Path,
    board: Option<String>,
    image: Option<&str>,
    follows: nros_orchestration_ir::callback_record::FixedPointFollows,
) -> Result<Plan> {
    use crate::orchestration::model_ingest;

    let model = model_ingest::load_model(model_path, image)?;
    // RFC-0151 D6 (GitHub #6326) -- before anything is baked, the
    // contract-level checks, made by the real-time driver and only rendered
    // here: the contract's QoS against the `qos_overrides.*` parameters
    // (phase-454 W7, issue 1190), every hazard's FTTI against the declared
    // latencies (phase-462 W3a), the S1 stop on a safety image (phase-509
    // P4; GitHub #6812 leaves a release derived later to the fixed point
    // only where `follows` says one runs), and the contract's fault reaction
    // against the sched task table (phase-462 W2). Each is a property of the
    // model, so it runs before the board slice: a board filter cannot make a
    // divergence true.
    contract_stop(&model, follows, model_path)?;
    // ... and the rows the lowering produces, whose own refusals are about a
    // reaction the image could not run (an unknown reaction path, an
    // fault reaction with no `max_outage_ms` to detect it by).
    model_ingest::violation_rows(&model)
        .map_err(|e| eyre::eyre!("model `{}`: {e}", model_path.display()))?;
    let board = board.unwrap_or_else(|| "linux".to_string());
    // Issue 1285 — only a key the entry table knows HAS a sched task sub-table.
    //
    // This function is shared: `nros codegen entry` (C/C++, where the key must
    // name a family) and `nros build`'s Rust entry generation, where the key is
    // any Rust board — `esp32-c3-baremetal`, an out-of-tree board — and only
    // the node list is read. So an unknown key is NOT refused here; its sched tasks
    // are resolved from their platform-neutral head (`SchedTaskDef::platform("")`
    // selects no sub-table) rather than from `posix`'s, which the old substring
    // fallback silently picked. Every consumer that needs the family asks
    // `board_family`/`board_to_rtos` itself and refuses the key there.
    //
    // The lenient rule is one function, `sched_task_rtos_key_for`, shared with the
    // `nros::main!` proc-macro, which answers the same Rust keys (issue 1285
    // follow-up). It used to be spelled `unwrap_or("")` here and `"posix"`
    // there.
    //
    // GitHub #6996 -- and an RTIC image keys its levels on `rtic`, by the rule
    // `nros::main!` applies to the same image ([`image_sched_task_key`]).
    let target_rtos = image_sched_task_key(
        &model.overlay,
        model.image.as_deref(),
        &board,
        nros_entry_lower::sched_task_rtos_key_for(&board),
    );

    // phase-486 W3 — PLACEMENT only, no board slice. A node absent from a
    // non-empty `execution.deploy` was placed on another machine (`[host.*]`
    // with `nodes = [..]`), so this image does not run it. The board half —
    // `Deploy.target` / ~~`Mcu`~~ / `extra.kind`, read here and in `nros::main!`
    // (issue 0358's duplicate) — is gone: only `[deploy.<n>] board` wrote it,
    // no tracked bringup has one, no other realizer read it, and rlm stopped
    // writing it (model-boundary W6). ONE rule, shared with the macro.
    let keep = |fqn: &str| nros_orchestration_ir::overlay::placed_here(&model, fqn);
    let mut nodes: Vec<PlanNode> = Vec::new();
    // Issue 0794 — the RFC-0045 baked SESSION rung, collected per deployed node
    // and folded once below. `execution.deploy.<fqn>.{domain, locator, rmw}` is
    // the model's own name for this ("RFC-0045 baked rung on embedded"), and it
    // was read here for the board SLICE and for nothing else, so a launch that
    // declared a domain or a locator produced an image whose blob said neither.
    let mut deploy_facts: Vec<(Option<u8>, Option<String>, Option<String>)> = Vec::new();
    for (fqn, inst) in &model.structure.nodes {
        if !keep(fqn) {
            continue;
        }
        deploy_facts.push(match model.execution.deploy.get(fqn) {
            Some(d) => (d.domain, d.locator.clone(), d.rmw.clone()),
            None => (None, None, None),
        });
        let (namespace, bare) = nros_orchestration_ir::overlay::split_fqn(fqn);
        // Library-component node: the plugin (class) names it; the typed
        // emitters resolve the real class/header from cmake metadata by
        // (pkg, exec/name) as usual. Issue 2640 -- one rule, shared with the
        // metadata probe's instance lookup.
        let exec = nros_orchestration_ir::launch_param_text::instance_executable(inst)
            .ok_or_else(|| eyre::eyre!("model node '{fqn}' has neither exec nor plugin"))?;
        // #276 (model path) — project `params_files` YAML under the inline
        // `<param>` values. The retired launch path had its own projection
        // (~~`resolve_node_params`~~); every live bake goes through the MODEL,
        // so the projection lives here.
        // Issue 2638 -- the device reader's convention: a list as `[a, b]`.
        // Issue 2640 -- one projection, shared with the metadata probe's seeds.
        let resolved = nros_orchestration_ir::launch_param_text::baked_params(inst, fqn);
        let qos_overrides =
            qos_overrides_from_params(&resolved).wrap_err_with(|| format!("node `{fqn}`"))?;
        let params = non_qos_params(&resolved);
        // Group→sched task from the model's resolved bindings (`<fqn>/<group>`).
        let mut group_tasks: BTreeMap<String, String> = BTreeMap::new();
        let prefix = format!("{fqn}/");
        for (key, sched_task) in &model.execution.bindings {
            if let Some(group) = key.strip_prefix(&prefix) {
                group_tasks.insert(group.to_string(), sched_task.clone());
            }
        }
        // Issue 2019 -- keyed by the component's `name`, the node's bare name
        // (as `group_tasks` is).
        let stack_bytes = model.overlay.component_stacks.get(bare.as_str()).copied();
        nodes.push(PlanNode {
            pkg: inst.pkg.clone().unwrap_or_default(),
            exec,
            name: Some(bare),
            namespace: Some(namespace),
            class_name: None,
            class_header: None,
            class_factory: false,
            lang: None,
            shape: None,
            qos_overrides,
            params,
            remaps: inst
                .remaps
                .iter()
                .map(|r| (r.from.clone(), r.to.clone()))
                .collect(),
            callback_groups: Vec::new(),
            sched_context: None,
            group_tasks,
            stack_bytes,
        });
    }
    // GitHub #6976 -- the groups each Rust node's code states, from the same
    // sidecars and through the same reader as `codegen-system` and the entry
    // macro. A C/C++ node's come later, from the cmake metadata (`enrich_plan`).
    if let Some(ws) = crate::cmd::image_facts::workspace_root_from(model_path) {
        let stated = crate::orchestration::sched_task_resolver::sidecar_callback_groups(&ws);
        for n in &mut nodes {
            crate::orchestration::sched_task_resolver::union_groups(
                &mut n.callback_groups,
                stated.get(&(n.pkg.clone(), n.exec.clone())),
            );
        }
    }
    if nodes.is_empty() {
        bail!(
            "SystemModel `{}` declares no nodes for board `{board}` — check the \
             launch file the image resolves",
            model_path.display()
        );
    }

    // phase-459 W2 (issue 1426) - an EMPTY table here is not the end of the
    // question any more. A cmake image authors no `[tasks.*]` and states its
    // callback groups in the registration instead; the entry derives its own
    // rate-monotonic table from the model's contract layer in
    // [`derive_entry_sched_tasks`], which runs after [`metadata::enrich_plan`] has
    // put those groups on the plan. It cannot run here: the groups are not on
    // the plan yet, and the SystemModel carries none.
    let mut sched_tasks: BTreeMap<String, SchedTaskDef> = model
        .execution
        .tasks
        .iter()
        .map(|(name, t)| {
            (
                name.clone(),
                crate::orchestration::model_ingest::sched_task_from_model(t, target_rtos),
            )
        })
        .collect();
    // phase-462 W2 -- the contract is the SOURCE of `deadline_policy`, and
    // this is where it becomes one. From here the word rides the ordinary
    // sched task road: `resolve_sched_tasks` -> `ResolvedSchedTask::deadline_policy` ->
    // `lower_sched_tasks`/`lower_sched` (`lower.rs`) -> the baked entry ->
    // `SchedContext::from_sched_task_policy` -> `DeadlineAction`. Agreement with an
    // authored string was already checked above, so an insert here either
    // supplies what the sched task table omitted or restates what it agreed to.
    //
    // A sched task the contract says nothing about keeps whatever it authored: the
    // contract abstaining is not the contract saying `ignore`.
    //
    // Declared sched tasks only. A node with no callback group has no sched task to land
    // on (`derive.rs:93-100` notes it and moves on), so on a groupless image
    // this map is empty by construction -- phase-459 W2 is what gives such a
    // node a SchedContext, and until it lands W2's deadline half reaches
    // exactly the images that declare sched tasks.
    nros_orchestration_ir::violation_agreement::apply_contract_deadline_policies(
        &model,
        &mut sched_tasks,
    )
    .map_err(|e| eyre::eyre!("model `{}`: {e}", model_path.display()))?;

    // RFC-0128 D2/D6 (phase-554 W2) — the managed nodes this image runs, each
    // with its own autostart (the overlay's `[lifecycle] autostart` fills only
    // the nodes that state none). Two nodes stating different values is no
    // longer a conflict: each machine boots on its own.
    let managed_nodes = model
        .managed_nodes()
        .into_iter()
        .map(|m| ManagedPlanNode {
            autostart_code: m.autostart_code(),
            namespace: m.namespace,
            name: m.name,
        })
        .collect();
    let features = model.features();
    let param_services = features.iter().any(|f| f == "param_services");
    let safety = features.iter().any(|f| f == "safety").then_some(true);

    Ok(Plan {
        board,
        nodes,
        depfile_paths: vec![model_path.to_path_buf()],
        bringup: "system-model".to_string(),
        launch_file: model_path.to_path_buf(),
        managed_nodes,
        param_services,
        safety,
        sched_tasks,
        node_overrides: Vec::new(),
        resolved_sched_tasks: None,
        session: baked_session(&deploy_facts),
    })
}

/// The framework image `image` states (its own `[image.<id>]` over
/// `[image_defaults]`), as the overlay beside its model carries it, else the
/// one a transitional board word implies (`rtic-mps2-an385`). `None` when
/// neither says: the board's default framework, which keys no level apart.
pub fn stated_framework<'a>(
    overlay: &'a nros_orchestration_ir::overlay::Overlay,
    image: Option<&str>,
    board: &str,
) -> Option<&'a str> {
    image
        .and_then(|id| overlay.image_frameworks.get(id))
        .map(String::as_str)
        .or_else(|| {
            nros_orchestration_ir::TRANSITIONAL_FRAMEWORK_KEYS
                .iter()
                .find(|(key, _)| *key == board)
                .and_then(|(_, frameworks)| frameworks.first().copied())
        })
}

/// The `[tasks.<name>.<rtos>]` key image `image`'s levels live under, given its
/// board's own key: `rtic` for an RTIC image, whatever its board's family, else
/// `board_key`. The rule is [`nros_entry_lower::image_sched_task_key`], which
/// `nros::main!` applies to the same image, so the CLI and the macro derive one
/// schedule.
// GitHub #6996: the CLI keyed an RTIC image on its bare-metal board, whose key
// is empty, and derived no levels where the macro derived two.
pub fn image_sched_task_key<'a>(
    overlay: &nros_orchestration_ir::overlay::Overlay,
    image: Option<&str>,
    board: &str,
    board_key: &'a str,
) -> &'a str {
    nros_entry_lower::image_sched_task_key(stated_framework(overlay, image, board), board_key)
}

/// The plan an image keyed on `rtic` ([`image_sched_task_key`]) derives its
/// levels out of: its RTIC board type's software-task priorities, the plan
/// `nros::main!` derives the same image's levels out of. `board` is the image's
/// board word and `entry_types` its descriptor's per-framework board types.
/// `None` for any other key, or a board type with no RTIC facts.
// GitHub #6996: without it the CLI banded every RTIC level into one priority.
pub fn rtic_priority_plan(
    board: &str,
    sched_task_key: &str,
    entry_types: &BTreeMap<String, String>,
) -> Option<nros_orchestration_ir::priority_plan::PriorityPlan> {
    if sched_task_key != nros_entry_lower::RTIC_SCHED_TASK_KEY {
        return None;
    }
    let board_type = nros_orchestration_ir::board_type_for(
        board,
        nros_entry_lower::RTIC_SCHED_TASK_KEY,
        entry_types,
    )?;
    nros_orchestration_ir::priority_plan::rtic_board(&board_type)
        .map(nros_orchestration_ir::priority_plan::RticBoard::priority_plan)
}

/// Phase 269 (W4): the RTOS key [`resolve_sched_tasks`] recognises, derived from a
/// board deploy key. It is the key `rtos_spec` in `nros-orchestration-ir`
/// reads (`"posix"`, `"freertos"`, …).
///
/// Issue 1285: read from `nros_entry_lower::BOARD_KEYS`, the one key →
/// family table. This used to be a SUBSTRING match with a `posix` fallback,
/// so `s32z270`, `an536` (FreeRTOS) and `armfvp`, `fvp-aemv8r-smp` (Zephyr)
/// all silently got the POSIX sched task sub-table. An unknown key is now an error
/// naming the known ones.
pub fn board_to_rtos(board: &str) -> Result<&'static str, nros_entry_lower::UnknownBoard> {
    crate::orchestration::board_key::board_family(board)
        .map(nros_entry_lower::BoardFamily::sched_task_rtos_key)
}

/// phase-459 W2 (issue 1426) - THE ENTRY DERIVES ITS OWN SCHEDULE.
///
/// A cmake image states its callback groups once, in the registration, and
/// authors no `[tasks.*]`. `codegen-system` derives a rate-monotonic table
/// from that (phase-459 W1), but the entry is generated by
/// `nano_ros_add_executable` BEFORE and independently of the Zephyr module's
/// bake, so it cannot read what the bake derived: it would be a file
/// dependency between two generators, i.e. a second, ordered reading of one
/// fact. The entry therefore runs the SAME
/// [`nros_orchestration_ir::derive::derive_sched_tasks_from_contracts`] over the
/// SAME model with the same target RTOS key, so `codegen entry --board zephyr`
/// and `codegen-system --for-entry zephyr_entry` cannot disagree.
///
/// Engages only when every one of these holds:
///
/// * some node carries callback groups (from cmake metadata via
///   [`metadata::enrich_plan`], or from the model's bindings) - a node with
///   none has nothing for the gating executor to bind, and inventing a group
///   would place code on a sched task nobody asked for;
/// * the plan came from a resolved SystemModel, which is the only input that
///   carries a contract layer to derive FROM;
/// * [`nros_orchestration_ir::derive::placement_is_unauthored`] holds - i.e.
///   some group's sched task has no authored placement for THIS target. That
///   predicate replaced "the model authored NO sched tasks and no
///   `[[node_overrides]]`" (issue 1426): declared sched tasks still always win, but
///   per FACT, so one node's authored priority no longer decides for the rest
///   of the image.
///
/// Returns the number of sched tasks this call gave a priority to - derived
/// `derived-<node>` sched tasks plus authored sched tasks whose placement it allocated
/// (0 = nothing derived; the caller then resolves exactly as before).
///
/// # Why here and not in [`plan_from_model`]
///
/// The phase doc places this in `plan_from_model`. It cannot go there: the
/// groups arrive on the plan from `nros-metadata.json` through
/// [`metadata::enrich_plan`], which runs AFTER the plan is built, and the
/// SystemModel schema carries no callback groups at all (rlm v0.1.37 has no
/// such field - that is issue 1426's "groups are a property of the code").
/// Deriving in `plan_from_model` would mean reading the cmake metadata a
/// second time, from a workspace root that function is not given, which is
/// the duplicate-reader failure W1 removed one layer down. The model is
/// re-read from `plan.launch_file` here instead: one extra parse of a file
/// this bake has already validated, against two readers of one fact.
/// issue 1426 — `callback_groups` is the map [`resolve_plan_sched`] built for
/// the resolver, so this reads the SAME bindings `resolve_sched_tasks` will: a group
/// bound by `group_tasks` names its sched task, and one that only the cmake keyword
/// declares names [`DEFAULT_SCHED_TASK`]. Building a private map here (which is what
/// this did) made every `group_tasks`-bound group look unbound to the
/// derivation while the resolver saw the binding — two readings of one fact.
///
/// Issue 1537 follow-up — that shared map is also what gives a RUST node, which
/// states its groups only through `[[component]] group_tasks` (the one group
/// input `nros::main!` reads), a derivation here: cmake groups first, else the
/// group ids `group_tasks` names, in the resolver's own order. A group bound to
/// a sched task the model does not declare reaches the derivation as rule 4 (see
/// `placement_is_unauthored`), exactly as it did when this map bound every
/// such group to [`DEFAULT_SCHED_TASK`].
// The last four arguments are the image's facts (timing, WCET, clocks,
// start-up), each from its own road.
#[allow(clippy::too_many_arguments)]
fn derive_entry_sched_tasks(
    plan: &mut Plan,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: Option<&nros_orchestration_ir::priority_plan::PriorityPlan>,
    rt: &RtRequest,
    timing: Option<&crate::orchestration::cargo_metadata_schema::TimingProfile>,
    wcet: Option<crate::orchestration::image_facts::SelectedWcet<'_>>,
    clocks: &nros_orchestration_ir::clock_offset::ClockFacts,
    lifecycle_activation_us: Option<u64>,
) -> Result<Option<EntryDerivation>> {
    if callback_groups.is_empty() {
        if plan.bringup == "system-model" {
            say_no_groups(plan, target_rtos, rt)?;
        }
        return Ok(None);
    }
    // `plan_from_model` records the model path as the plan's `launch_file` and
    // marks the bringup `system-model`; every other producer (the cmake
    // registered-node road, the hand-built test plans) has no contract layer
    // and nothing to derive from.
    //
    // Issue 1575 -- this also returned `Ok(0)` when the model FILE was absent,
    // and that is the one case where the plan HAD a model: `plan_from_model`
    // loads through `load_model`, which resolves a missing path on the fly
    // (`ensure_model`), so the nodes were baked from a model and the sched tasks
    // then silently derived from none. The same `load_model` answers here, so
    // the sched tasks come from the model the nodes came from, or the error is loud.
    if plan.bringup != "system-model" {
        return Ok(None);
    }
    // Topology and scheduling only; the plan already carries the image's
    // switches (`plan_from_model`).
    let model = crate::orchestration::model_ingest::load_model(&plan.launch_file, None)?;
    // issue 1426 — the guard was `!model.execution.tasks.is_empty()`, i.e. a
    // question about the TABLE. The rule is about a FACT, and it is stated once:
    // `placement_is_unauthored` (rules 1-4). Authored placements still win and
    // are never overwritten below.
    // issue 2432 -- and a road that declines says why, in the shared spelling.
    let declined =
        nros_orchestration_ir::entry_groups::declined(&model, target_rtos, callback_groups);

    // Issue 1508 - the image's own plan when the caller read its `.config`
    // (`codegen entry --dotconfig`), the sched task key's projection otherwise.
    // #6319 -- this road knows the image's RMW only from the model (the baked
    // session's `execution.deploy.<fqn>.rmw`), and its backend's dispatch
    // fact from the descriptor index.
    let rmws = crate::orchestration::rmw_index::for_dir(
        plan.launch_file
            .parent()
            .unwrap_or_else(|| std::path::Path::new(".")),
    )?;
    // #6305 -- the tick, from the timing profile the caller resolved.
    // GitHub #6763 -- and each callback's C, from its WCET profile.
    let mut facts = crate::orchestration::image_facts::image_facts(
        &rmws,
        plan.session.rmw.as_deref(),
        timing,
        wcet,
        clocks.clone(),
        lifecycle_activation_us,
    )?;
    // GitHub #7582 -- the entry this road generates installs the contract's
    // requested-deadline table (`qos_deadline_table.jinja`), so its executor
    // keeps each such deadline, and `image_facts` states how it detects one
    // from the backend's anchor fact, as `nros::main!` does. (The PX4 module
    // entry installs no table and refuses a contract that states one.)
    // GitHub #6820 -- an image built for measurement is refused.
    facts.measure_whole_tail = rt.measure_whole_tail;
    // GitHub #7802 -- the executor capacity the image states.
    facts.executor_capacity = rt.executor_capacity;
    // GitHub #6307 -- the board's core count.
    facts.board_cores = rt.board_cores;
    // GitHub #6713 -- this road generates the entry, so what each node's
    // executor runs is what its component's code set, which the fresh probe
    // sidecars of the workspace the model was synced in state.
    facts.executors = plan
        .launch_file
        .parent()
        .and_then(crate::cmd::image_facts::enclosing_workspace)
        .and_then(|ws| {
            // GitHub #7683 -- this image's own launch variants.
            crate::orchestration::image_facts::executor_facts_for(
                &ws,
                crate::orchestration::metadata_refresh::probe_nano_ros_root(&ws, None).as_deref(),
                Some(&model.model),
            )
        });
    let inputs = nros_rt_driver::Inputs {
        model: &model,
        callback_groups,
        facts: &facts,
    };
    let target = nros_rt_driver::Target {
        rtos: target_rtos,
        priority_plan,
    };
    // GitHub #7058 -- a declined derivation is analysed as authored, or says
    // what it left unanalysed; either way it applies nothing.
    if let Some(why) = declined {
        eprintln!("codegen entry: {why}");
        let d = nros_rt_driver::declined("codegen entry", &inputs, &target, &why, &rt.options);
        if let Some(c) = &d.analysed {
            rt.write(c).map_err(|e| eyre::eyre!("codegen entry: {e}"))?;
        }
        return d.report.print().map(|()| None).map_err(|e| eyre::eyre!(e));
    }
    // RFC-0151 D6 -- the one driver; this road only renders its result.
    let compiled = nros_rt_driver::compile(&inputs, &target, &rt.options);
    // RFC-0151 D7 -- the levels are written before any stop below, so a
    // build that stops on a finding still leaves the levels to read.
    rt.write(&compiled)
        .map_err(|e| eyre::eyre!("codegen entry: {e}"))?;
    let report = compiled.report("codegen entry");
    let derived = compiled.schedule;
    for line in nros_orchestration_ir::entry_groups::derived_lines(&derived, target_rtos) {
        eprintln!("codegen entry: {line}");
    }
    // Fail-loud, exactly as the bake does (`derive_execution_from_contracts`):
    // a weakened guarantee and a node left on the default sched task are both things
    // the person running this build has to be able to see.
    // RFC-0151 D4: the driver codes and levels every finding; this road prints.
    // A refusal is one of them, at `forbid`: a safety image whose schedule
    // cannot back its guarantee stops here, before anything is emitted.
    for line in &report.lines {
        eprintln!("{line}");
    }
    if let Some(error) = report.error {
        bail!("{error}");
    }
    for name in &derived.groupless_notes {
        eprintln!(
            "codegen entry: derived-schedule note - node '{name}' declares no \
             callback groups; it stays on the default sched task"
        );
    }
    // issue 1426 — an authored number may not shadow a derived one silently.
    for s in &derived.shadowed {
        // RFC-0079.
        eprintln!(
            "codegen entry: authored priority wins - {} [priority]: \
             `[tasks.{}]` authors priority {} for this board, so it wins; the \
             contract's rank would have allocated {}. Remove every platform \
             sub-table from that sched task to have the priority allocated instead.",
            s.node, s.sched_task, s.authored, s.allocated
        );
    }
    let record = EntryDerivation {
        derived_sched_tasks: derived.sched_tasks.keys().cloned().collect(),
        allocated_sched_tasks: derived.placements.keys().cloned().collect(),
        realized: derived.realized.clone(),
        above_transport: derived.above_transport.clone(),
        supervisor_priority: derived.supervisor_priority,
        degradations: derived
            .degradations
            .iter()
            .map(|d| format!("{} [{}]: {}", d.node, d.dim, d.reason))
            .collect(),
        shadowed: derived
            .shadowed
            .iter()
            .map(|s| {
                format!(
                    "{} [tasks.{}]: authored {} wins over allocated {}",
                    s.node, s.sched_task, s.authored, s.allocated
                )
            })
            .collect(),
        // phase-462 W4c -- each mode's deadlines for the sched tasks derived above,
        // refused here when a mode would change which sched tasks exist.
        mode_deadlines: nros_orchestration_ir::mode_variants::mode_sched_task_deadlines(
            &model,
            target_rtos,
            callback_groups,
        )
        .map_err(|e| eyre::eyre!("codegen entry: {e}"))?,
        levels: derived.levels.clone(),
    };
    // MERGE, never assign: a `derived-<node>` name is one no author writes, and
    // a placement lands on the authored sched task that asked for one, so neither can
    // clobber an authored row.
    plan.sched_tasks.extend(derived.sched_tasks);
    for (sched_task, spec) in derived.placements {
        if let Some(def) = plan.sched_tasks.get_mut(&sched_task) {
            nros_orchestration_ir::install_placement(def, target_rtos, spec);
        }
    }
    plan.node_overrides.extend(derived.overrides);
    Ok(Some(record))
}

/// What the entry's derivation did, for the record `codegen entry` writes
/// beside the generated TU ([`priority_record`]). `None` from
/// [`resolve_plan_sched_recorded`] means nothing was derived: no groups, no
/// model, or every placement authored.
#[derive(Clone, Debug, Default)]
pub struct EntryDerivation {
    /// `derived-<node>` sched tasks (rule 4).
    pub derived_sched_tasks: Vec<String>,
    /// Authored, unplaced sched tasks whose priority was allocated (rule 2).
    pub allocated_sched_tasks: Vec<String>,
    /// Every ranked node as the realizer placed it.
    pub realized: Vec<nros_orchestration_ir::rtos_realizer::RealizedNode>,
    /// RFC-0079 section 6 - the nodes allocated above the transport band
    /// because their sched task names it, `above = "transport"` (FQNs).
    pub above_transport: Vec<String>,
    /// Where the supervisor of the supervised deadlines runs: above the
    /// transport, one beyond the most urgent lifted node if any.
    pub supervisor_priority: Option<i64>,
    /// The degradations, one line each, as printed.
    pub degradations: Vec<String>,
    /// Authored priorities that won over an allocated one, one line each.
    pub shadowed: Vec<String>,
    /// phase-462 W4c -- each contract mode's deadline for the derived sched tasks a
    /// mode moves (empty without modes).
    pub mode_deadlines: nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines,
    /// phase-509 P5 (RFC-0108 D4) -- the preemption levels the derivation
    /// banded, one plan per core (issue 0259), for the record's `levels`.
    pub levels: Vec<nros_orchestration_ir::levels::LevelPlan>,
}

impl EntryDerivation {
    /// phase-509 P2 (RFC-0108 D2) -- each ranked node's contract rank,
    /// normalised: the distinct priorities of [`Self::realized`] in urgency
    /// order (the plan's `direction`), 0 the most urgent. Equal priorities
    /// share a rank. `(node FQN, rank)`, in `realized` order.
    ///
    /// The executor orders by it inside a sched task, whatever the kernel's
    /// direction: on Zephyr (smaller is urgent) priorities 5, 7 and 8 are
    /// ranks 0, 1 and 2; on a bigger-is-urgent kernel the largest is 0.
    pub fn node_ranks(
        &self,
        direction: nros_orchestration_ir::priority_plan::Direction,
    ) -> Vec<(String, u8)> {
        nros_orchestration_ir::levels::node_ranks(
            &self.realized,
            direction == nros_orchestration_ir::priority_plan::Direction::SmallerIsUrgent,
        )
    }
}

/// Phase 269 (W4) — resolve `[tasks.*]` + `[[node_overrides]]` + per-node
/// `callback_groups` (from cmake metadata) into a [`ResolvedSchedTaskTable`] and
/// stamp each [`PlanNode::sched_context`] with its 0-based sched task index
/// (highest-priority-first order from the resolver).
///
/// Must be called AFTER [`metadata::enrich_plan`] so that
/// [`PlanNode::callback_groups`] is populated. The caller supplies the RTOS
/// key (use [`board_to_rtos`] to derive it from `plan.board`).
///
/// No-op (returns `Ok(())`) when both `plan.sched_tasks` and `plan.node_overrides`
/// are empty and no node declares callback groups — the guard keeps
/// single-sched-task entries byte-identical.
///
/// phase-459 W2 (issue 1426) - when the model authored NO sched tasks and the
/// nodes DO carry groups, this is also where the entry derives its own
/// schedule ([`derive_entry_sched_tasks`]), so a cmake image runs `run_sched_tasks` over
/// the derived table instead of `run_components`.
pub fn resolve_plan_sched(plan: &mut Plan, target_rtos: &str) -> Result<()> {
    resolve_plan_sched_in(plan, target_rtos, None)
}

/// [`resolve_plan_sched`], deriving (when it derives) out of the priority plan
/// the caller resolved from the image - issue 1508. `None` is the sched task key's
/// projection, exactly [`resolve_plan_sched`].
pub fn resolve_plan_sched_in(
    plan: &mut Plan,
    target_rtos: &str,
    priority_plan: Option<&nros_orchestration_ir::priority_plan::PriorityPlan>,
) -> Result<()> {
    resolve_plan_sched_recorded(
        plan,
        target_rtos,
        priority_plan,
        &RtRequest::default(),
        None,
        None,
        &Default::default(),
        None,
    )
    .map(|_| ())
}

/// Issue 2732 -- the resolved sched-task table with every level's stack as the
/// entry ALLOCATES it: a level that authors no stack takes its largest
/// member's (`[[component]] stack_bytes`, each [`PlanNode::stack_bytes`]) plus
/// `runner`'s worker frame, by
/// [`nros_orchestration_ir::derive_level_stacks_for`] -- the function
/// `nros::main!` runs, never a second spelling of it. `None` when the plan
/// resolved no table.
///
/// The emitted entry is not built from this: a C/C++ entry's headers derive
/// the same stacks at C compile time, and `nros::main!` derives its own. This
/// is what the build STATES about them: the ThreadX byte pool counts the
/// spawned stacks (issue 2732) and the stack-floor check walks each (issue
/// 2784).
pub fn derived_stack_table(
    plan: &Plan,
    target_rtos: &str,
    runner: nros_orchestration_ir::LevelRunner,
    pointer_bytes: Option<u32>,
) -> Result<Option<ResolvedSchedTaskTable>> {
    let Some(mut table) = plan.resolved_sched_tasks.clone() else {
        return Ok(None);
    };
    let member_stacks: BTreeMap<String, u32> = plan
        .nodes
        .iter()
        .filter_map(|n| {
            let name = n.name.as_deref().unwrap_or(n.exec.as_str());
            n.stack_bytes.map(|b| (name.to_string(), b))
        })
        .collect();
    nros_orchestration_ir::derive_level_stacks_for(
        &mut table,
        &member_stacks,
        target_rtos,
        runner,
        pointer_bytes,
    )
    .map_err(|e| eyre::eyre!("{e}"))?;
    Ok(Some(table))
}

/// What the build asks of the real-time compiler on this road: its options
/// (the `[lints]` table, whether to validate each level in a release build)
/// and where its levels go.
#[derive(Clone, Debug, Default)]
pub struct RtRequest {
    /// How to compile.
    pub options: nros_rt_driver::Options,
    /// Where every compilation writes its levels. `None` writes none: a
    /// caller with no build directory to put them in (a test).
    pub levels: Option<nros_rt_driver::LevelsTo>,
    /// Set once the levels were written.
    pub written: std::cell::Cell<bool>,
    // GitHub #6820.
    /// The image is built for measurement (`executor.measure_whole_tail`),
    /// which the analysis refuses to bound.
    pub measure_whole_tail: bool,
    // GitHub #7802.
    /// The image's executor capacity (`executor.max_cbs`) when it states one.
    pub executor_capacity: Option<u64>,
    // GitHub #6307.
    /// How many cores the image's board says its kernel schedules
    /// (`[board.sched] cores`); `None` when nothing states it.
    pub board_cores: Option<nros_orchestration_ir::cores::BoardCores>,
}

impl RtRequest {
    /// Mark this road's levels as not yet written by this run
    /// ([`nros_rt_driver::LevelsTo::begin`]). Called as soon as the road
    /// knows where they go, so a run that stops before the compiler leaves
    /// the mark, and a reader flags the levels as older than that run.
    pub fn begin(&self) -> std::io::Result<()> {
        match &self.levels {
            Some(to) => to.begin().map_err(|e| {
                std::io::Error::new(e.kind(), format!("marking {}: {e}", to.dir.display()))
            }),
            None => Ok(()),
        }
    }

    /// Write a compilation's levels, when this road has somewhere to put
    /// them. Called before any stop, so a build a finding stops still leaves
    /// its levels to read.
    // RFC-0151 D7.
    pub fn write(&self, compiled: &nros_rt_driver::Compilation) -> std::io::Result<()> {
        if let Some(to) = &self.levels {
            compiled.write_levels(to).map_err(|e| {
                std::io::Error::new(e.kind(), format!("writing {}: {e}", to.dir.display()))
            })?;
            self.written.set(true);
        }
        Ok(())
    }

    /// After a road ran: remove the levels an earlier run wrote when this
    /// one compiled no schedule, so they never describe a schedule the image
    /// no longer has.
    pub fn clear_unwritten(&self) -> std::io::Result<()> {
        match &self.levels {
            Some(to) if !self.written.get() => to.clear().map_err(|e| {
                std::io::Error::new(
                    e.kind(),
                    format!(
                        "removing stale real-time levels in {}: {e}",
                        to.dir.display()
                    ),
                )
            }),
            _ => Ok(()),
        }
    }
}

// GitHub #7058.
/// Print that this entry derived no schedule because no node declares a
/// callback group, and the driver's `rt-not-analysed` warning when its
/// contract states timing; stop when the image's `[lints]` table denies it.
fn say_no_groups(plan: &Plan, target_rtos: &str, rt: &RtRequest) -> Result<()> {
    let why = nros_orchestration_ir::entry_groups::Declined::NoCallbackGroups;
    eprintln!("codegen entry: {why}");
    let model = crate::orchestration::model_ingest::load_model(&plan.launch_file, None)?;
    let facts = nros_orchestration_ir::image_facts::ImageFacts::default();
    let d = nros_rt_driver::declined(
        "codegen entry",
        &nros_rt_driver::Inputs {
            model: &model,
            callback_groups: &BTreeMap::new(),
            facts: &facts,
        },
        &nros_rt_driver::Target {
            rtos: target_rtos,
            priority_plan: None,
        },
        &why,
        &rt.options,
    );
    d.report.print().map_err(|e| eyre::eyre!(e))
}

/// [`resolve_plan_sched_in`], returning what the derivation did (if anything)
/// for the priority record.
///
/// When it derives nothing, the real-time driver did not run on the image,
/// so the safety stop [`plan_from_model`] left to it is made here: a safety
/// image with a release derived later stops.
#[allow(clippy::too_many_arguments)]
pub fn resolve_plan_sched_recorded(
    plan: &mut Plan,
    target_rtos: &str,
    priority_plan: Option<&nros_orchestration_ir::priority_plan::PriorityPlan>,
    rt: &RtRequest,
    timing: Option<&crate::orchestration::cargo_metadata_schema::TimingProfile>,
    wcet: Option<crate::orchestration::image_facts::SelectedWcet<'_>>,
    clocks: &nros_orchestration_ir::clock_offset::ClockFacts,
    lifecycle_activation_us: Option<u64>,
) -> Result<Option<EntryDerivation>> {
    let derived = resolve_plan_sched_deriving(
        plan,
        target_rtos,
        priority_plan,
        rt,
        timing,
        wcet,
        clocks,
        lifecycle_activation_us,
    )?;
    // GitHub #6812 -- no fixed point ran, so nothing derives a release
    // derived later: the stop is this road's.
    if derived.is_none() && plan.bringup == "system-model" {
        let model = crate::orchestration::model_ingest::load_model(&plan.launch_file, None)?;
        contract_stop(
            &model,
            nros_orchestration_ir::callback_record::FixedPointFollows::No,
            &plan.launch_file,
        )?;
    }
    Ok(derived)
}

/// [`resolve_plan_sched_recorded`] before its safety stop: `Some` exactly when
/// the real-time driver ran on the image.
#[allow(clippy::too_many_arguments)]
fn resolve_plan_sched_deriving(
    plan: &mut Plan,
    target_rtos: &str,
    priority_plan: Option<&nros_orchestration_ir::priority_plan::PriorityPlan>,
    rt: &RtRequest,
    timing: Option<&crate::orchestration::cargo_metadata_schema::TimingProfile>,
    wcet: Option<crate::orchestration::image_facts::SelectedWcet<'_>>,
    clocks: &nros_orchestration_ir::clock_offset::ClockFacts,
    lifecycle_activation_us: Option<u64>,
) -> Result<Option<EntryDerivation>> {
    let has_groups = plan
        .nodes
        .iter()
        .any(|n| !n.callback_groups.is_empty() || !n.group_tasks.is_empty());
    if plan.sched_tasks.is_empty() && plan.node_overrides.is_empty() && !has_groups {
        // issue 2432 -- a model-backed entry that reaches no derivation says so,
        // in the line every road prints.
        if plan.bringup == "system-model" {
            say_no_groups(plan, target_rtos, rt)?;
        }
        // phase-509 P8 -- a single-executor image is one level.
        check_blocking_calls(plan, None, target_rtos, &rt.options)?;
        return Ok(None);
    }

    // Per-node callback group declarations. Phase 273 (W2): when the node carries
    // `group_tasks` from system.toml [[component]], use those sched tasks directly instead
    // of defaulting to "default" (which required [[node_overrides]] to reassign).
    // Fallback: group ID with DEFAULT_SCHED_TASK (old path, [[node_overrides]] still work).
    // If callback_groups is empty but group_tasks is set, synthesize from group_tasks.
    //
    // issue 1426 — built BEFORE the derivation, and handed to it, so the
    // derivation and `resolve_sched_tasks` read one map. `groups_at_default_sched_task` is
    // the shared spelling of the unbound case.
    let mut callback_groups_map: BTreeMap<String, Vec<CallbackGroupDecl>> = BTreeMap::new();
    for n in &plan.nodes {
        let node_name = n.name.as_deref().unwrap_or(n.exec.as_str()).to_string();
        // issue 2432 -- the ONE row builder every road asks: declared groups
        // (the cmake keyword) on their bound sched task or the default, else
        // the bound groups.
        let decls: Vec<CallbackGroupDecl> =
            nros_orchestration_ir::entry_groups::node_callback_groups(
                &n.callback_groups,
                &n.group_tasks,
            );
        if !decls.is_empty() {
            callback_groups_map.insert(node_name, decls);
        }
    }

    let record = derive_entry_sched_tasks(
        plan,
        target_rtos,
        &callback_groups_map,
        priority_plan,
        rt,
        timing,
        wcet,
        clocks,
        lifecycle_activation_us,
    )?;

    // Component instance names from the launch (match [[node_overrides]].name).
    // AFTER the derivation, which takes `plan` mutably.
    let component_names: BTreeSet<&str> = plan
        .nodes
        .iter()
        .map(|n| n.name.as_deref().unwrap_or(n.exec.as_str()))
        .collect();

    let mut table = resolve_sched_tasks(
        &plan.sched_tasks,
        &plan.node_overrides,
        &component_names,
        &callback_groups_map,
        target_rtos,
    )
    .map_err(|e: SchedTaskResolveError| eyre::eyre!("sched task resolution failed: {e}"))?;

    // RFC-0079's table - each sched task's spin period from its members' releases.
    derive_sched_task_spin_periods(plan, &mut table)?;
    // phase-509 P8 (RFC-0108 D8.3) -- until P9 a level is a sched task.
    check_blocking_calls(plan, Some(&table), target_rtos, &rt.options)?;

    // Stamp PlanNode.sched_context with the 0-based index into the ordered sched task list
    // (highest-priority-first). Nodes not assigned to any sched task keep `sched_context = None`.
    let mut sched_task_map: HashMap<String, u8> = HashMap::new();
    for (i, sched_task) in table.sched_tasks.iter().enumerate() {
        for (node_name, _group) in &sched_task.members {
            sched_task_map.insert(node_name.clone(), i as u8);
        }
    }
    for n in &mut plan.nodes {
        let node_name = n.name.as_deref().unwrap_or(n.exec.as_str());
        if let Some(&idx) = sched_task_map.get(node_name) {
            n.sched_context = Some(idx);
        }
    }

    plan.resolved_sched_tasks = Some(table);
    Ok(record)
}

/// RFC-0079's table, the `spin_period_us` row: fill each sched task's unset spin
/// period from its members' release periods, and refuse an authored one slower
/// than them ([`nros_orchestration_ir::spin_period`] states the rule).
///
/// The periods are the realizer's (`node_periods_us`, the fold that stamps the
/// priority record's `period_us`), read from the model the plan was built
/// from. A plan with no model (`bringup` other than `system-model`: the cmake
/// registered-node road, hand-built test plans) has no releases to derive
/// from and keeps its table as resolved.
fn derive_sched_task_spin_periods(plan: &Plan, table: &mut ResolvedSchedTaskTable) -> Result<()> {
    if plan.bringup != "system-model" {
        return Ok(());
    }
    // Topology and scheduling only; the plan already carries the image's
    // switches (`plan_from_model`).
    let model = crate::orchestration::model_ingest::load_model(&plan.launch_file, None)?;
    let notes = nros_orchestration_ir::spin_period::apply_model_spin_periods(&model, table)
        .map_err(|e| eyre::eyre!("codegen entry: {e}"))?;
    for n in &notes {
        eprintln!("codegen entry: {n}");
    }
    Ok(())
}

/// phase-509 P8 (RFC-0108 D8.3): the driver's call checks over this image's
/// levels ([`nros_rt_driver::check_calls`]): a `call: blocking` whose server
/// cannot run before the client stops the build, an async client with no
/// `timeout` warns (and stops a safety image), and a call the rule cannot judge
/// warns. Until P9 a level is a sched task of `table`; `None` is a
/// single-executor image, one level.
///
/// Like [`derive_sched_task_spin_periods`], a plan with no model (`bringup` other
/// than `system-model`) names no clients and is not checked.
fn check_blocking_calls(
    plan: &Plan,
    table: Option<&ResolvedSchedTaskTable>,
    target_rtos: &str,
    opts: &nros_rt_driver::Options,
) -> Result<()> {
    use nros_orchestration_ir::blocking_calls::ImageLevels;
    if plan.bringup != "system-model" {
        return Ok(());
    }
    // Topology and scheduling only; the plan already carries the image's
    // switches (`plan_from_model`).
    let model = crate::orchestration::model_ingest::load_model(&plan.launch_file, None)?;
    let members = plan
        .nodes
        .iter()
        .map(|n| n.name.as_deref().unwrap_or(n.exec.as_str()));
    let levels = match table {
        Some(t) => ImageLevels::from_sched_tasks(
            t,
            nros_orchestration_ir::rtos_realizer::sched_caps_for(target_rtos).low_number_is_high,
            members,
        ),
        None => ImageLevels::one_level(members),
    };
    nros_rt_driver::check_calls(&model, &levels, opts)
        .report("codegen entry")
        .print()
        .map_err(|e| eyre::eyre!(e))?;
    // Issue 2174 -- a server's `stale_after` on a backend that states it
    // carries no request source timestamp. This road knows the backend only
    // from the model's `execution.deploy.<fqn>.rmw` (the baked session's).
    let members: Vec<&str> = plan
        .nodes
        .iter()
        .map(|n| n.name.as_deref().unwrap_or(n.exec.as_str()))
        .collect();
    // phase-545 W1: threaded from build/configure after phase-530 W2
    let rmws = crate::orchestration::rmw_index::for_dir(
        plan.launch_file
            .parent()
            .unwrap_or_else(|| std::path::Path::new(".")),
    )?;
    for w in crate::orchestration::service_facts::stale_after_warnings(
        &rmws,
        &model,
        Some(&members),
        plan.session.rmw.as_deref(),
    ) {
        eprintln!("codegen entry: warning: {w}");
    }
    Ok(())
}

/// Write the depfile in GNU-make `target: dep1 dep2 …` form so cmake's
/// `CMAKE_CONFIGURE_DEPENDS` / make-style consumers ingest it directly.
///
/// The "target" line is the generated TU path (or whatever the caller
/// supplies); each dep is one absolute path on its own continuation
/// line so newline-quoting + path escaping stays trivial.
pub fn write_depfile(target: &Path, deps: &[PathBuf], depfile: &Path) -> Result<()> {
    let mut out = String::new();
    out.push_str(&escape_make(&target.display().to_string()));
    out.push(':');
    for dep in deps {
        out.push_str(" \\\n    ");
        out.push_str(&escape_make(&dep.display().to_string()));
    }
    out.push('\n');
    if let Some(parent) = depfile.parent() {
        std::fs::create_dir_all(parent)
            .wrap_err_with(|| format!("create depfile parent `{}`", parent.display()))?;
    }
    std::fs::write(depfile, out)
        .wrap_err_with(|| format!("write depfile `{}`", depfile.display()))?;
    Ok(())
}

/// Make-format target/dep escape: spaces → `\ `, `#` → `\#`.
fn escape_make(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ' ' => out.push_str("\\ "),
            '#' => out.push_str("\\#"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An image where `/r` samples `/x` (`sampled: true`, no key of its
    /// own), which `/a/fast`, a 100 Hz timer, publishes: its release is
    /// derived later, from `/a/fast`'s release and response time. No
    /// execution time is stated, so the fixed point cannot bound it. With
    /// `safety`, `/r/read` supervises a deadline.
    fn image_with_a_sampled_subscription(dir: &Path, safety: bool) -> PathBuf {
        let timer = |hz: u32| {
            format!(
                "      trigger:\n        kind: timer\n        value:\n          rate_hz: {hz}\n"
            )
        };
        let supervise = if safety {
            "      supervise:\n        route_deadline_ms: 30.0\n        reaction: /r/read\n\
             \x20       mechanism: timer\n"
        } else {
            ""
        };
        let yaml = format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {{}}\n  nodes:\n\
             \x20   /a:\n      scope: /\n      pkg: a_pkg\n      exec: a\n\
             \x20   /r:\n      scope: /\n      pkg: r_pkg\n      exec: r\n\
             \x20 topics:\n    /x:\n      type: std_msgs/msg/Empty\n      pub: [/a/out]\n\
             \x20     sub: [/r/x]\n\
             execution: {{}}\ncontracts:\n  node_paths:\n\
             \x20   /a/fast:\n      output: [/a/out]\n{}\
             \x20   /r/read:\n      output: []\n{}{supervise}\
             \x20 sub_endpoints:\n    /r/x:\n      state: true\n",
            timer(100),
            timer(10)
        );
        let path = dir.join("system_model.yaml");
        std::fs::write(&path, yaml).unwrap();
        path
    }

    /// [`resolve_plan_sched_recorded`] with each node in group `main`, under
    /// the `[lints]` table `lints`.
    fn derive_grouped(plan: &mut Plan, lints: &[(&str, &str)]) -> Result<()> {
        for n in &mut plan.nodes {
            n.callback_groups = vec!["main".into()];
        }
        resolve_with_lints(plan, lints)
    }

    /// [`resolve_plan_sched`] under the `[lints]` table `lints`.
    fn resolve_with_lints(plan: &mut Plan, lints: &[(&str, &str)]) -> Result<()> {
        let raw: std::collections::BTreeMap<String, String> = lints
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let rt = RtRequest {
            options: nros_rt_driver::Options {
                lints: nros_rt_driver::lint_table(&raw, "system.toml").unwrap(),
                ..Default::default()
            },
            ..Default::default()
        };
        resolve_plan_sched_recorded(
            plan,
            "zephyr",
            None,
            &rt,
            None,
            None,
            &Default::default(),
            None,
        )
        .map(drop)
    }

    // GitHub #6812.
    /// The entry road's S1 stop for a release derived later. An untyped
    /// entry runs no real-time driver, so it stops at once. A typed one
    /// leaves it to the driver: when the schedule is derived, the driver
    /// re-makes the S1 refusal for the release its fixed point cannot bound,
    /// which no `[lints]` table lowers; when the road declines to derive (no
    /// callback group), the safety image stops on its unanalysed timing
    /// (NROS-0052, user ruling 2026-12-22, GitHub #7058) before the S1 stop
    /// is reached, and with that accepted the S1 stop is made after all. The
    /// build fails either way, never by the stop moving away.
    #[test]
    fn a_safety_image_whose_derived_release_is_unbounded_stops_on_the_entry_road() {
        use nros_orchestration_ir::callback_record::{DERIVED_LATER, FixedPointFollows};
        let tmp = tempfile::TempDir::new().unwrap();
        let model = image_with_a_sampled_subscription(tmp.path(), true);

        let untyped =
            plan_from_model(&model, Some("zephyr".into()), None).expect_err("no driver follows");
        let msg = format!("{untyped:#}");
        assert!(
            msg.contains("error[NROS-0047]: /r/x: ") && msg.contains("nodes.r.sub.x"),
            "{msg}"
        );
        assert!(!msg.contains(DERIVED_LATER), "{msg}");

        let typed = || {
            plan_from_model_for(&model, Some("zephyr".into()), None, FixedPointFollows::Yes)
                .expect("left to the driver")
        };
        // Declined: no node states a callback group.
        let mut plan = typed();
        let declined = resolve_plan_sched(&mut plan, "zephyr").expect_err("unanalysed");
        let msg = format!("{declined:#}");
        assert!(msg.contains("error[NROS-0052]"), "{msg}");
        let mut plan = typed();
        let accepted = resolve_with_lints(&mut plan, &[("rt-not-analysed", "warn")])
            .expect_err("stopped after all");
        let msg = format!("{accepted:#}");
        assert!(msg.contains("error[NROS-0047]: /r/x: "), "{msg}");
        assert!(!msg.contains(DERIVED_LATER), "{msg}");

        // Derived: the driver's fixed point cannot bound it, and the driver
        // refuses it as S1 does, whatever the lint table says.
        for lints in [
            &[][..],
            &[("rt-unbounded-release", "warn")][..],
            &[("rt-unbounded-release", "allow")][..],
        ] {
            let mut plan = typed();
            let refused = derive_grouped(&mut plan, lints).expect_err("refused by the driver");
            let msg = format!("{refused:#}");
            assert!(
                msg.contains("this image supervises a deadline")
                    && msg.contains("error[NROS-0047]: /r/x")
                    && msg.contains("no release bound on /r/x")
                    && msg.contains("nodes.r.sub.x.arrival_curve.min_interarrival"),
                "{lints:?}: {msg}"
            );
            assert!(!msg.contains(DERIVED_LATER), "{lints:?}: {msg}");
        }
    }

    // GitHub #6812.
    /// On an image that supervises nothing, a release derived later that the
    /// fixed point cannot bound is the `rt-unbounded-release` lint alone:
    /// at `warn` the entry road builds.
    #[test]
    fn a_plain_image_whose_derived_release_is_unbounded_builds_on_the_entry_road() {
        use nros_orchestration_ir::callback_record::FixedPointFollows;
        let tmp = tempfile::TempDir::new().unwrap();
        let model = image_with_a_sampled_subscription(tmp.path(), false);
        let mut plan =
            plan_from_model_for(&model, Some("zephyr".into()), None, FixedPointFollows::Yes)
                .expect("nothing supervised");
        derive_grouped(&mut plan, &[("rt-unbounded-release", "warn")]).expect("a warning only");
    }

    // GitHub #7091.
    /// `/c` calls `/add` with `call: async` and no `timeout`. The entry road
    /// builds it with a warning, and refuses it by name when the contract
    /// supervises a deadline; stating the timeout passes this check there too.
    ///
    /// The plan is made before the contract supervises anything: today
    /// `plan_from_model` refuses every service client on a supervised image
    /// (GitHub #6813), which would answer first.
    #[test]
    fn an_async_client_without_a_timeout_stops_a_supervised_image_on_the_entry_road() {
        let tmp = tempfile::TempDir::new().unwrap();
        let write = |supervised: bool, timeout: &str| {
            let supervise = if supervised {
                "      supervise:\n        route_deadline_ms: 30.0\n        reaction: /c/beat\n\
                 \x20       mechanism: timer\n"
            } else {
                ""
            };
            let model = tmp.path().join("system_model.yaml");
            std::fs::write(
                &model,
                format!(
                    "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {{}}\n  nodes:\n\
                     \x20   /c:\n      scope: /\n      pkg: c_pkg\n      exec: c\n\
                     \x20 services:\n    /add:\n      type: x/srv/Add\n      client: [/c/add]\n\
                     execution: {{}}\ncontracts:\n  node_paths:\n\
                     \x20   /c/beat:\n      output: [/c/add]\n      trigger:\n        kind: timer\n\
                     \x20       value:\n          rate_hz: 10\n{supervise}\
                     \x20 cli_endpoints:\n    /c/add:\n      call: async\n{timeout}"
                ),
            )
            .unwrap();
            model
        };
        let plan = plan_from_model(&write(false, ""), Some("linux".into()), None).expect("a plan");
        let bake = |supervised: bool, timeout: &str| {
            write(supervised, timeout);
            check_blocking_calls(&plan, None, "posix", &nros_rt_driver::Options::default())
        };
        bake(false, "").expect("a warning only");
        let msg = format!("{:#}", bake(true, "").expect_err("refused"));
        assert!(
            msg.contains("NROS-0059") && msg.contains("State `cli.add.timeout`"),
            "{msg}"
        );
        bake(true, "      timeout_ms: 500.0\n").expect("the timeout is stated");
    }

    #[test]
    fn sanitize_pkg_dash_to_underscore() {
        assert_eq!(sanitize_pkg("talker-pkg"), "talker_pkg");
        assert_eq!(sanitize_pkg("a.b/c"), "a_b_c");
        assert_eq!(sanitize_pkg("plain_pkg"), "plain_pkg");
    }

    #[test]
    fn cmake_link_target_uses_mangled_pkg() {
        let n = PlanNode {
            pkg: "talker-pkg".into(),
            exec: "talker".into(),
            name: None,
            namespace: None,
            class_name: None,
            class_header: None,
            class_factory: false,
            lang: None,
            shape: None,
            qos_overrides: Vec::new(),
            params: Vec::new(),
            remaps: Vec::new(),
            callback_groups: Vec::new(),
            sched_context: None,
            group_tasks: BTreeMap::new(),
            stack_bytes: None,
        };
        assert_eq!(n.cmake_link_target(), "talker_pkg_talker_component");
    }

    /// Issue 2019 -- a component's `stack_bytes`, carried in the overlay
    /// beside the model (`nros.toml [component.<name>]`), reaches its plan
    /// node; a node the overlay does not name keeps `None`.
    #[test]
    fn a_component_stack_from_the_overlay_reaches_the_plan_node() {
        use tempfile::TempDir;
        let tmp = TempDir::new().unwrap();
        let model = tmp.path().join("system_model.yaml");
        std::fs::write(
            &model,
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {}\n  nodes:\n\
             \x20   /urgent:\n      scope: /\n      pkg: urgent_pkg\n      exec: urgent\n\
             \x20   /lazy:\n      scope: /\n      pkg: lazy_pkg\n      exec: lazy\n\
             execution: {}\ncontracts: {}\n",
        )
        .unwrap();
        std::fs::write(
            tmp.path()
                .join(nros_orchestration_ir::overlay::OVERLAY_FILE),
            "[meta]\nversion = 1\n\n[component.\"urgent\"]\nstack_bytes = 6144\n",
        )
        .unwrap();
        let plan = plan_from_model(&model, Some("zephyr".into()), None).expect("plan from model");
        let stack = |name: &str| {
            plan.nodes
                .iter()
                .find(|n| n.name.as_deref() == Some(name))
                .unwrap()
                .stack_bytes
        };
        assert_eq!(stack("urgent"), Some(6144));
        assert_eq!(stack("lazy"), None);
    }

    /// Issue 0276 + phase-54 — a model's `params_files` project into
    /// `PlanNode.params` at codegen time, and `qos_overrides.*` split out into
    /// typed [`QoSOverrideSpec`]s instead of being baked as parameters.
    ///
    /// The resolution algorithm itself lives in the shared `model` crate; this
    /// asserts the WIRING, not a second copy. The param file writes the node
    /// block ABOVE the wildcard on purpose: section precedence is by
    /// specificity, not file order, so this fails if that ordering is lost.
    #[test]
    fn model_params_project_with_specificity_and_qos_split() {
        use tempfile::TempDir;
        let tmp = TempDir::new().unwrap();
        let model = tmp.path().join("system_model.yaml");
        std::fs::write(
            &model,
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /talker:
      scope: /
      pkg: talker_pkg
      exec: talker
      node_name: talker
      params:
        rate: "50"
        qos_overrides./chatter.publisher.reliability: best_effort
      params_files:
        - "talker:\n  ros__parameters:\n    use_sim_time: true\n    limits:\n      max_accel: 1.5\n/**:\n  ros__parameters:\n    use_sim_time: false\n    rate: 10\nother_node:\n  ros__parameters:\n    rate: 999\n"
execution: {}
contracts: {}
"#,
        )
        .unwrap();

        let plan = plan_from_model(&model, Some("linux".into()), None).expect("plan from model");
        let node = &plan.nodes[0];
        let params: BTreeMap<_, _> = node.params.iter().cloned().collect();

        // The node block sets it true and the wildcard false, with the node
        // block written FIRST — specificity decides, not file order.
        assert_eq!(params.get("use_sim_time").map(String::as_str), Some("true"));
        // Nested map flattened to a dotted key; a float keeps its ".0".
        assert_eq!(
            params.get("limits.max_accel").map(String::as_str),
            Some("1.5")
        );
        // Inline model params outrank the file.
        assert_eq!(params.get("rate").map(String::as_str), Some("50"));
        // A section naming a different node contributes nothing.
        assert!(!params.values().any(|v| v == "999"));
        // QoS travels typed, never as a declared parameter.
        assert!(
            !params.keys().any(|k| k.starts_with("qos_overrides.")),
            "qos override leaked into params: {params:?}"
        );
        // Lowered to codes at plan time (issue 0303): publisher(0),
        // reliability(0), best_effort(0).
        assert_eq!(node.qos_overrides.len(), 1);
        assert_eq!(node.qos_overrides[0].topic, "/chatter");
        assert_eq!(
            node.qos_overrides[0].role,
            nros_orchestration_ir::qos_override::role::PUBLISHER
        );
        assert_eq!(
            node.qos_overrides[0].policy,
            nros_orchestration_ir::qos_override::policy::RELIABILITY
        );
        assert_eq!(node.qos_overrides[0].value, 0);
    }

    /// Phase 211.H (issue 0052) — `qos_overrides.<topic>.<role>.<policy>` params
    /// decompose into sorted `QoSOverrideSpec`s; non-matching params are ignored.
    #[test]
    fn qos_overrides_decompose_from_params() {
        let params = vec![
            (
                "qos_overrides./chatter.publisher.reliability".to_string(),
                "best_effort".to_string(),
            ),
            ("use_sim_time".to_string(), "true".to_string()),
            (
                "qos_overrides./chatter.subscription.durability".to_string(),
                "transient_local".to_string(),
            ),
        ];
        use nros_orchestration_ir::qos_override::{policy, role};
        let got = qos_overrides_from_params(&params).expect("lower");
        assert_eq!(got.len(), 2);
        // sorted (topic, role, policy): publisher before subscription.
        assert_eq!(got[0].role, role::PUBLISHER);
        assert_eq!(got[0].policy, policy::RELIABILITY);
        assert_eq!(got[0].topic, "/chatter");
        assert_eq!(got[0].value, 0); // best_effort
        assert_eq!(got[1].role, role::SUBSCRIPTION);
        assert_eq!(got[1].policy, policy::DURABILITY);
        assert_eq!(got[1].value, 1); // transient_local
    }

    /// Issue 0303 — an override the bake cannot lower FAILS the codegen; it is
    /// not filtered away. Silence would ship different delivery semantics than
    /// the model declares, with nothing to read.
    #[test]
    fn an_unusable_qos_override_fails_codegen() {
        let params = vec![(
            // `pub` instead of `publisher` — the typo that used to vanish.
            "qos_overrides./chatter.pub.reliability".to_string(),
            "reliable".to_string(),
        )];
        let err = qos_overrides_from_params(&params).expect_err("must reject");
        let msg = err.to_string();
        assert!(
            msg.contains("qos_overrides./chatter.pub.reliability"),
            "{msg}"
        );
        assert!(msg.contains("publisher"), "{msg}");
    }

    #[test]
    fn lang_parse() {
        assert_eq!(Lang::parse("rust").unwrap(), Lang::Rust);
        assert_eq!(Lang::parse("cpp").unwrap(), Lang::Cpp);
        assert_eq!(Lang::parse("c++").unwrap(), Lang::Cpp);
        assert_eq!(Lang::parse("c").unwrap(), Lang::C);
        assert!(Lang::parse("python").is_err());
    }

    #[test]
    fn write_depfile_emits_make_format() {
        use tempfile::TempDir;
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("gen.cpp");
        let dep_a = tmp.path().join("a.xml");
        let dep_b = tmp.path().join("dir with space/b.xml");
        let depfile = tmp.path().join("gen.d");
        write_depfile(&target, &[dep_a.clone(), dep_b.clone()], &depfile).unwrap();
        let body = std::fs::read_to_string(&depfile).unwrap();
        assert!(body.starts_with(&format!("{}:", target.display())));
        assert!(body.contains(&format!("{}", dep_a.display())));
        // Space in dep_b should be escaped.
        assert!(body.contains("dir\\ with\\ space"));
    }

    /// GitHub #6996 -- the framework that keys an image's levels: its own
    /// stated one, else the one a transitional board word implies; a board
    /// default keys nothing apart.
    #[test]
    fn an_images_levels_are_keyed_by_its_stated_framework() {
        let overlay = nros_orchestration_ir::overlay::Overlay::from_system_toml_str(
            "[system]\nname = \"t\"\n\
             [image.r]\nboard = \"mps2-an385-baremetal\"\nframework = \"rtic\"\n\
             [image.o]\nboard = \"mps2-an385-baremetal\"\n",
            std::path::Path::new("system.toml"),
        )
        .unwrap();
        let bare = "mps2-an385-baremetal";
        assert_eq!(image_sched_task_key(&overlay, Some("r"), bare, ""), "rtic");
        assert_eq!(image_sched_task_key(&overlay, Some("o"), bare, ""), "");
        assert_eq!(image_sched_task_key(&overlay, None, bare, ""), "");
        assert_eq!(
            image_sched_task_key(&overlay, None, "rtic-mps2-an385", ""),
            "rtic"
        );
        assert_eq!(
            image_sched_task_key(&overlay, None, "mps2-an385-freertos", "freertos"),
            "freertos"
        );
    }

    /// Issue 2732 -- the stacks the build states are the ones `nros::main!`
    /// allocates: a level with no authored stack takes its largest member's
    /// plus the Rust runner's frame, through the macro's own function, and an
    /// authored one is kept.
    #[test]
    fn the_derived_stack_table_is_the_macros_derivation() {
        let mut plan = single_node_plan("ctrl");
        plan.nodes[0].stack_bytes = Some(6144);
        let task = |name: &str, stack: Option<u32>| nros_orchestration_ir::ResolvedSchedTask {
            name: name.into(),
            priority: 1,
            stack_bytes: stack,
            spin_period_us: None,
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: None,
            period_us: None,
            budget_us: None,
            deadline_us: None,
            deadline_policy: None,
            core: None,
            members: vec![("ctrl".into(), "g".into())],
        };
        let rust = nros_orchestration_ir::LevelRunner::Rust;
        assert!(
            derived_stack_table(&plan, "zephyr", rust, Some(4))
                .unwrap()
                .is_none()
        );
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![task("high", None), task("low", Some(9000))],
        };
        plan.resolved_sched_tasks = Some(table.clone());
        let got = derived_stack_table(&plan, "zephyr", rust, Some(4))
            .unwrap()
            .unwrap();
        let mut by_macro = table.clone();
        let member_stacks: BTreeMap<String, u32> = [("ctrl".to_string(), 6144)].into();
        nros_orchestration_ir::derive_level_stacks(
            &mut by_macro,
            &member_stacks,
            "zephyr",
            Some(4),
        )
        .unwrap();
        assert_eq!(got, by_macro);
        assert_eq!(got.sched_tasks[0].stack_bytes, Some(6144 + 56_072));
        assert_eq!(got.sched_tasks[1].stack_bytes, Some(9000));
        // GitHub #6753 -- ThreadX has no measured Rust frame: a member-stated
        // level is refused, never sized on a guess.
        plan.resolved_sched_tasks = Some(table);
        let err = derived_stack_table(&plan, "threadx", rust, Some(8)).unwrap_err();
        assert!(err.to_string().contains("nothing measured"), "{err}");
    }

    /// Helper that builds a single-node [`Plan`] with the given node name.
    fn single_node_plan(name: &str) -> Plan {
        Plan {
            board: "linux".into(),
            nodes: vec![PlanNode {
                pkg: "test_pkg".into(),
                exec: name.into(),
                name: None,
                namespace: None,
                class_name: None,
                class_header: None,
                class_factory: false,
                lang: None,
                shape: None,
                qos_overrides: Vec::new(),
                params: Vec::new(),
                remaps: Vec::new(),
                callback_groups: Vec::new(),
                sched_context: None,
                group_tasks: BTreeMap::new(),
                stack_bytes: None,
            }],
            depfile_paths: vec![],
            bringup: "demo".into(),
            launch_file: std::path::PathBuf::from("/tmp/x.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks: Default::default(),
            node_overrides: Vec::new(),
            resolved_sched_tasks: None,
            session: Default::default(),
        }
    }

    /// The boot-config blob as a compiler would see it.
    ///
    /// phase-432 W2.3 — these tests assert on emitted TEXT, and the text now
    /// comes from the shared partial rather than from a Rust string writer. So
    /// the helper renders the partial: the assertions keep their meaning AND
    /// gain coverage of the template, where before they covered only the
    /// writer.
    fn boot_config_text(plan: &Plan) -> Result<String, String> {
        #[derive(serde::Serialize)]
        struct Ctx {
            boot_config: nros_entry_lower::LoweredBootConfig,
        }
        super::render::render(
            "boot_config.jinja",
            &Ctx {
                boot_config: super::lower::boot_config(plan)?,
            },
        )
    }

    /// Phase 266 (W6) — a node name of exactly 63 bytes must succeed (fits in
    /// `char node_name[64]` with one byte left for the NUL terminator).
    #[test]
    fn boot_config_node_name_63_bytes_ok() {
        let name = "a".repeat(63);
        assert_eq!(name.len(), 63);
        let plan = single_node_plan(&name);
        let out = boot_config_text(&plan).expect("63-byte name should be accepted");
        assert!(
            out.contains(&name),
            "emitted output must contain the node name"
        );
    }

    /// Phase 266 (W6) — a node name of 64 bytes must be rejected with a clear
    /// error message (the C field only holds 63 usable bytes + NUL).
    #[test]
    fn boot_config_node_name_64_bytes_err() {
        let name = "b".repeat(64);
        assert_eq!(name.len(), 64);
        let plan = single_node_plan(&name);
        let err = boot_config_text(&plan).expect_err("64-byte name must be rejected");
        assert!(
            err.contains("64 bytes"),
            "error should mention the byte count; got: {err}"
        );
        assert!(
            err.contains("node_name"),
            "error should mention the field name; got: {err}"
        );
        assert!(
            err.contains("63 bytes"),
            "error should mention the 63-byte limit; got: {err}"
        );
    }

    /// Phase 269 (W0) — non-QoS params are baked into PlanNode.params; qos_overrides.* params
    /// go to qos_overrides, not to params.
    #[test]
    fn non_qos_params_split_from_qos_params() {
        let params = vec![
            ("p".to_string(), "v".to_string()),
            (
                "qos_overrides./chatter.publisher.reliability".to_string(),
                "best_effort".to_string(),
            ),
            ("count".to_string(), "42".to_string()),
        ];
        let non_qos = non_qos_params(&params);
        assert_eq!(non_qos.len(), 2);
        assert_eq!(non_qos[0], ("p".into(), "v".into()));
        assert_eq!(non_qos[1], ("count".into(), "42".into()));
    }

    /// Phase 269 (W4) — resolve_plan_sched assigns PlanNode.sched_context from sched tasks +
    /// node_overrides + callback_groups. A 2-sched-task plan with node overrides yields
    /// correct sched_context indices (highest-priority-first: high=0, low=1).
    #[test]
    fn resolve_plan_sched_stamps_sched_context_indices() {
        use crate::orchestration::cargo_metadata_schema::{
            CallbackGroupOverride, NodeOverride, SchedTaskDef, SchedTaskRtosSpec,
        };
        use std::path::PathBuf;

        let high_sched_task = SchedTaskDef {
            spin_period_us: Some(10_000),
            posix: Some(SchedTaskRtosSpec {
                priority: nros_orchestration_ir::Priority::Level(80),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: None,
                preempt_threshold: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            }),
            ..Default::default()
        };
        let low_sched_task = SchedTaskDef {
            spin_period_us: Some(100_000),
            posix: Some(SchedTaskRtosSpec {
                priority: nros_orchestration_ir::Priority::Level(10),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: None,
                preempt_threshold: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            }),
            ..Default::default()
        };
        let mut sched_tasks = std::collections::BTreeMap::new();
        sched_tasks.insert("high".to_string(), high_sched_task);
        sched_tasks.insert("low".to_string(), low_sched_task);

        let node_overrides = vec![
            NodeOverride {
                name: "ctrl".to_string(),
                callback_groups: vec![CallbackGroupOverride {
                    id: "ctrl_grp".to_string(),
                    sched_task: "high".to_string(),
                }],
            },
            NodeOverride {
                name: "telem".to_string(),
                callback_groups: vec![CallbackGroupOverride {
                    id: "telem_grp".to_string(),
                    sched_task: "low".to_string(),
                }],
            },
        ];

        let mut plan = Plan {
            board: "linux".into(),
            nodes: vec![
                PlanNode {
                    pkg: "ctrl_pkg".into(),
                    exec: "ctrl".into(),
                    name: Some("ctrl".into()),
                    namespace: None,
                    class_name: None,
                    class_header: None,
                    class_factory: false,
                    lang: Some(Lang::C),
                    shape: None,
                    qos_overrides: Vec::new(),
                    params: Vec::new(),
                    remaps: Vec::new(),
                    callback_groups: vec!["ctrl_grp".into()],
                    sched_context: None,
                    group_tasks: BTreeMap::new(),
                    stack_bytes: None,
                },
                PlanNode {
                    pkg: "telem_pkg".into(),
                    exec: "telem".into(),
                    name: Some("telem".into()),
                    namespace: None,
                    class_name: None,
                    class_header: None,
                    class_factory: false,
                    lang: Some(Lang::C),
                    shape: None,
                    qos_overrides: Vec::new(),
                    params: Vec::new(),
                    remaps: Vec::new(),
                    callback_groups: vec!["telem_grp".into()],
                    sched_context: None,
                    group_tasks: BTreeMap::new(),
                    stack_bytes: None,
                },
            ],
            depfile_paths: vec![],
            bringup: "demo".into(),
            launch_file: PathBuf::from("/tmp/x.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks,
            node_overrides,
            resolved_sched_tasks: None,
            session: Default::default(),
        };

        resolve_plan_sched(&mut plan, "posix").expect("resolve_plan_sched should succeed");

        // resolved_sched_tasks populated.
        assert!(
            plan.resolved_sched_tasks.is_some(),
            "resolved_sched_tasks must be set"
        );
        let table = plan.resolved_sched_tasks.as_ref().unwrap();
        assert!(
            !table.is_single_sched_task(),
            "two-sched-task plan must not be single-sched-task"
        );
        // highest-priority-first: high (80) = idx 0, low (10) = idx 1.
        assert_eq!(table.sched_tasks[0].name, "high");
        assert_eq!(table.sched_tasks[1].name, "low");
        // PlanNode.sched_context stamped correctly.
        assert_eq!(
            plan.nodes[0].sched_context,
            Some(0),
            "ctrl (high sched task) must get sched_context=0"
        );
        assert_eq!(
            plan.nodes[1].sched_context,
            Some(1),
            "telem (low sched task) must get sched_context=1"
        );
    }

    /// Phase 273 (W2) — resolve_plan_sched uses PlanNode.group_tasks to assign
    /// callback-group sched tasks directly from system.toml, without needing
    /// [[node_overrides]]. A 2-sched-task plan with group_tasks set on each node
    /// yields the same sched_context stamping as the node_overrides path.
    #[test]
    fn resolve_plan_sched_uses_group_sched_tasks_directly() {
        use crate::orchestration::cargo_metadata_schema::{SchedTaskDef, SchedTaskRtosSpec};
        use std::path::PathBuf;

        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert(
            "high".to_string(),
            SchedTaskDef {
                spin_period_us: Some(10_000),
                posix: Some(SchedTaskRtosSpec {
                    priority: nros_orchestration_ir::Priority::Level(80),
                    cpus: None,
                    nice: None,
                    uclamp: None,
                    stack_bytes: None,
                    preempt_threshold: None,
                    time_slice_us: None,
                    sched_class: None,
                    core: None,
                    deadline_us: None,
                    budget_us: None,
                    period_us: None,
                }),
                ..Default::default()
            },
        );
        sched_tasks.insert(
            "low".to_string(),
            SchedTaskDef {
                spin_period_us: Some(100_000),
                posix: Some(SchedTaskRtosSpec {
                    priority: nros_orchestration_ir::Priority::Level(10),
                    cpus: None,
                    nice: None,
                    uclamp: None,
                    stack_bytes: None,
                    preempt_threshold: None,
                    time_slice_us: None,
                    sched_class: None,
                    core: None,
                    deadline_us: None,
                    budget_us: None,
                    period_us: None,
                }),
                ..Default::default()
            },
        );

        let mut ctrl_gt = BTreeMap::new();
        ctrl_gt.insert("ctrl_grp".to_string(), "high".to_string());
        let mut telem_gt = BTreeMap::new();
        telem_gt.insert("telem_grp".to_string(), "low".to_string());

        let mut plan = Plan {
            board: "linux".into(),
            nodes: vec![
                PlanNode {
                    pkg: "ctrl_pkg".into(),
                    exec: "ctrl".into(),
                    name: Some("ctrl".into()),
                    namespace: None,
                    class_name: None,
                    class_header: None,
                    class_factory: false,
                    lang: Some(Lang::C),
                    shape: None,
                    qos_overrides: Vec::new(),
                    params: Vec::new(),
                    remaps: Vec::new(),
                    callback_groups: vec!["ctrl_grp".into()],
                    sched_context: None,
                    group_tasks: ctrl_gt,
                    stack_bytes: None,
                },
                PlanNode {
                    pkg: "telem_pkg".into(),
                    exec: "telem".into(),
                    name: Some("telem".into()),
                    namespace: None,
                    class_name: None,
                    class_header: None,
                    class_factory: false,
                    lang: Some(Lang::C),
                    shape: None,
                    qos_overrides: Vec::new(),
                    params: Vec::new(),
                    remaps: Vec::new(),
                    callback_groups: vec!["telem_grp".into()],
                    sched_context: None,
                    group_tasks: telem_gt,
                    stack_bytes: None,
                },
            ],
            depfile_paths: vec![],
            bringup: "demo".into(),
            launch_file: PathBuf::from("/tmp/x.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks,
            node_overrides: Vec::new(), // no [[node_overrides]] needed
            resolved_sched_tasks: None,
            session: Default::default(),
        };

        resolve_plan_sched(&mut plan, "posix").expect("resolve_plan_sched should succeed");

        let table = plan
            .resolved_sched_tasks
            .as_ref()
            .expect("resolved_sched_tasks must be set");
        assert!(!table.is_single_sched_task());
        assert_eq!(table.sched_tasks[0].name, "high");
        assert_eq!(table.sched_tasks[1].name, "low");
        // group_tasks drives the sched task assignment directly.
        assert_eq!(
            plan.nodes[0].sched_context,
            Some(0),
            "ctrl (high) must get sched_context=0"
        );
        assert_eq!(
            plan.nodes[1].sched_context,
            Some(1),
            "telem (low) must get sched_context=1"
        );
        // Group members must appear in the sched task table.
        assert!(
            table.sched_tasks[0]
                .members
                .contains(&("ctrl".to_string(), "ctrl_grp".to_string())),
            "ctrl/ctrl_grp must be a high-sched-task member"
        );
        assert!(
            table.sched_tasks[1]
                .members
                .contains(&("telem".to_string(), "telem_grp".to_string())),
            "telem/telem_grp must be a low-sched-task member"
        );
    }

    /// GitHub #7692 -- a node the stock ament macros register declares no
    /// callback groups, so `group_tasks = { default = "<task>" }` is the
    /// binding it can carry: it places the whole node on that sched task. A
    /// node that declares groups and also binds its default group keeps both
    /// rows, on the task each names.
    #[test]
    fn a_default_group_binding_places_a_node_that_declares_no_groups() {
        use crate::orchestration::cargo_metadata_schema::{SchedTaskDef, SchedTaskRtosSpec};
        use nros_orchestration_ir::DEFAULT_CALLBACK_GROUP as DEFAULT;
        use std::path::PathBuf;

        let task = |period_us: u64, priority: i64| SchedTaskDef {
            spin_period_us: Some(period_us),
            posix: Some(SchedTaskRtosSpec {
                priority: nros_orchestration_ir::Priority::Level(priority),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: None,
                preempt_threshold: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            }),
            ..Default::default()
        };
        let node = |name: &str, declared: &[&str], bound: &[(&str, &str)]| PlanNode {
            pkg: format!("{name}_pkg"),
            exec: format!("{name}_node"),
            name: Some(name.into()),
            namespace: None,
            class_name: None,
            class_header: None,
            class_factory: true,
            lang: Some(Lang::Cpp),
            shape: None,
            qos_overrides: Vec::new(),
            params: Vec::new(),
            remaps: Vec::new(),
            callback_groups: declared.iter().map(|g| (*g).to_string()).collect(),
            sched_context: None,
            group_tasks: bound
                .iter()
                .map(|(g, t)| ((*g).to_string(), (*t).to_string()))
                .collect(),
            stack_bytes: None,
        };
        let mut plan = Plan {
            board: "linux".into(),
            nodes: vec![
                node("stock", &[], &[(DEFAULT, "low")]),
                node("mixed", &["ctrl"], &[("ctrl", "high"), (DEFAULT, "high")]),
            ],
            depfile_paths: vec![],
            bringup: "demo".into(),
            launch_file: PathBuf::from("/tmp/x.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks: BTreeMap::from([
                ("high".to_string(), task(10_000, 80)),
                ("low".to_string(), task(100_000, 10)),
            ]),
            node_overrides: Vec::new(),
            resolved_sched_tasks: None,
            session: Default::default(),
        };

        resolve_plan_sched(&mut plan, "posix").expect("resolve_plan_sched should succeed");

        let table = plan.resolved_sched_tasks.as_ref().expect("resolved");
        assert_eq!(table.sched_tasks[0].name, "high");
        assert_eq!(table.sched_tasks[1].name, "low");
        let member = |node: &str, group: &str| (node.to_string(), group.to_string());
        assert_eq!(table.sched_tasks[1].members, vec![member("stock", DEFAULT)]);
        assert_eq!(plan.nodes[0].sched_context, Some(1), "stock runs on low");
        assert!(
            table.sched_tasks[0]
                .members
                .contains(&member("mixed", "ctrl"))
                && table.sched_tasks[0]
                    .members
                    .contains(&member("mixed", DEFAULT)),
            "both of mixed's rows are high members: {:?}",
            table.sched_tasks[0].members
        );
        assert_eq!(plan.nodes[1].sched_context, Some(0), "mixed runs on high");
    }

    /// Phase 269 (W4) — resolve_plan_sched on a plan with no sched tasks, no overrides,
    /// and no callback groups is a no-op (resolved_sched_tasks stays None).
    /// issue 0794 — the emitter set `NROS_BOOT_SET_NODE_NAME` and nothing else,
    /// so a launch-declared namespace never reached the image while the field,
    /// the bit, the packer and the READER all existed and worked. This asserts
    /// the producer half, in both directions.
    #[test]
    fn a_launch_declared_namespace_reaches_the_baked_boot_config() {
        use std::path::PathBuf;
        fn plan_with(namespace: Option<&str>) -> Plan {
            Plan {
                board: "linux".into(),
                nodes: vec![PlanNode {
                    pkg: "talker_pkg".into(),
                    exec: "talker".into(),
                    name: Some("talker".into()),
                    namespace: namespace.map(str::to_string),
                    class_name: None,
                    class_header: None,
                    class_factory: false,
                    lang: Some(Lang::C),
                    shape: None,
                    qos_overrides: Vec::new(),
                    params: Vec::new(),
                    remaps: Vec::new(),
                    callback_groups: Vec::new(),
                    sched_context: None,
                    group_tasks: Default::default(),
                    stack_bytes: None,
                }],
                depfile_paths: vec![],
                bringup: "demo".into(),
                launch_file: PathBuf::from("/tmp/x.launch.xml"),
                managed_nodes: Vec::new(),
                param_services: false,
                safety: None,
                sched_tasks: Default::default(),
                node_overrides: Vec::new(),
                resolved_sched_tasks: None,
                session: Default::default(),
            }
        }

        let with_ns = boot_config_text(&plan_with(Some("/robot1"))).unwrap();
        assert!(
            with_ns.contains(".namespace_ = \"/robot1\""),
            "the namespace must be baked, not dropped:\n{with_ns}"
        );
        assert!(
            with_ns.contains("NROS_BOOT_SET_NAMESPACE"),
            "the reader branches on the BIT, so baking the field without it \
             changes nothing:\n{with_ns}"
        );

        // The other direction: no namespace declared means the bit stays clear,
        // so the reader falls through to the next rung of RFC-0045's ladder
        // rather than reading an empty string as "configured to root".
        let without = boot_config_text(&plan_with(None)).unwrap();
        assert!(
            !without.contains("NROS_BOOT_SET_NAMESPACE"),
            "an undeclared namespace must not set the bit:\n{without}"
        );
        assert!(without.contains("NROS_BOOT_SET_NODE_NAME"));
    }

    /// issue 0794, the session half — a launch-declared domain, locator and RMW
    /// must reach the blob with their bits set.
    ///
    /// Measured against the writer this replaces, on a bringup whose
    /// `system.toml` declares `domain_id = 7` and `locator =
    /// "tcp/10.0.2.2:7447"` and whose launch pushes `/robot1`:
    ///
    /// ```text
    /// .set_flags  = NROS_BOOT_SET_NODE_NAME | NROS_BOOT_SET_NAMESPACE,
    /// .domain_id  = 0,
    /// .locator    = "",
    /// .rmw        = "",
    /// ```
    ///
    /// The resolver put all three in `execution.deploy./robot1/talker`; the
    /// emitter read that map for the board slice only.
    #[test]
    fn a_launch_declared_session_reaches_the_baked_boot_config() {
        let mut plan = single_node_plan("talker");
        plan.session = BakedSession {
            domain: Some(7),
            locator: Some("tcp/10.0.2.2:7447".into()),
            rmw: Some("zenoh".into()),
            conflicts: Vec::new(),
        };
        let out = boot_config_text(&plan).expect("emit ok");
        for expect in [
            "NROS_BOOT_SET_DOMAIN",
            "NROS_BOOT_SET_LOCATOR",
            "NROS_BOOT_SET_RMW",
            ".domain_id  = 7u",
            ".locator    = \"tcp/10.0.2.2:7447\"",
            ".rmw        = \"zenoh\"",
        ] {
            assert!(out.contains(expect), "missing `{expect}`:\n{out}");
        }

        // The other direction, and the reason the bits exist: nothing declared
        // must leave every session bit CLEAR, so the reader falls through to
        // the next RFC-0045 rung instead of reading domain 0 / `""` as a
        // configured answer.
        let bare = boot_config_text(&single_node_plan("talker")).expect("emit ok");
        for absent in [
            "NROS_BOOT_SET_DOMAIN",
            "NROS_BOOT_SET_LOCATOR",
            "NROS_BOOT_SET_RMW",
        ] {
            assert!(
                !bare.contains(absent),
                "`{absent}` must stay clear:\n{bare}"
            );
        }
        assert!(bare.contains(".domain_id  = 0,"), "{bare}");
        assert!(bare.contains(".locator    = \"\","), "{bare}");
        assert!(bare.contains(".rmw        = \"\","), "{bare}");
    }

    /// issue 0794 — the multi-node decision, stated as a test because it is the
    /// question the fix had to answer.
    ///
    /// A node NAME and a NAMESPACE are per-node identity, so an image running
    /// two nodes has neither and both bits stay clear (unchanged behaviour). A
    /// domain, a locator and an RMW selector are per-SESSION and an image opens
    /// one, so they survive the multi-node case whenever every node agrees.
    #[test]
    fn a_multi_node_image_keeps_its_session_rung_and_drops_its_identity() {
        let mut plan = single_node_plan("talker");
        plan.nodes.push(plan.nodes[0].clone());
        plan.nodes[1].exec = "listener".into();
        plan.session = BakedSession {
            domain: Some(7),
            locator: Some("tcp/10.0.2.2:7447".into()),
            rmw: None,
            conflicts: vec!["rmw".into()],
        };
        let out = boot_config_text(&plan).expect("emit ok");
        assert!(!out.contains("NROS_BOOT_SET_NODE_NAME"), "{out}");
        assert!(!out.contains("NROS_BOOT_SET_NAMESPACE"), "{out}");
        assert!(out.contains("NROS_BOOT_SET_DOMAIN"), "{out}");
        assert!(out.contains("NROS_BOOT_SET_LOCATOR"), "{out}");
        assert!(!out.contains("NROS_BOOT_SET_RMW"), "{out}");
        // A dropped fact is reported in the generated TU, never dropped in
        // silence — the emitted comment is where a reader of the entry looks.
        assert!(
            // The words, not the issue id the comment carries: a generated
            // file's ids are issue 2551's to strip.
            out.contains("NOT baked: rmw"),
            "a conflict must be named in the emitted blob:\n{out}"
        );
    }

    /// issue 0794 — the fold from the model's PER-NODE deploy entries to the
    /// blob's ONE session, with every case the emitter has to answer.
    #[test]
    fn baked_session_folds_only_what_every_deployed_node_agrees_on() {
        let s =
            |d, l: Option<&str>, r: Option<&str>| (d, l.map(str::to_string), r.map(str::to_string));

        // Unanimous: the image's answer.
        let got = baked_session(&[
            s(Some(7), Some("tcp/a:7447"), Some("zenoh")),
            s(Some(7), Some("tcp/a:7447"), Some("zenoh")),
        ]);
        assert_eq!(got.domain, Some(7));
        assert_eq!(got.locator.as_deref(), Some("tcp/a:7447"));
        assert_eq!(got.rmw.as_deref(), Some("zenoh"));
        assert!(got.conflicts.is_empty());

        // Disagreement: no answer, and it is REPORTED. A blob holds one domain,
        // so baking either node's would put a fact in the image that the other
        // node contradicts.
        let got = baked_session(&[s(Some(7), None, None), s(Some(9), None, None)]);
        assert_eq!(got.domain, None);
        assert_eq!(got.conflicts, vec!["domain".to_string()]);

        // Partial declaration is a disagreement too: the silent node's answer
        // is "the compiled default", which is not 7.
        let got = baked_session(&[s(Some(7), None, None), s(None, None, None)]);
        assert_eq!(got.domain, None);
        assert_eq!(got.conflicts, vec!["domain".to_string()]);

        // Domain 0 is a real domain, not "unset" — the whole reason the blob
        // carries presence bits rather than reading a zero field as absent.
        let got = baked_session(&[s(Some(0), None, None)]);
        assert_eq!(got.domain, Some(0));
        assert!(got.conflicts.is_empty());

        // An empty string is UNSET, never a configured-empty value: issue 0330
        // for the locator ("absent, let the backend discover"), issue 1050 for
        // the selector ("unset, not a backend named `\"\"`").
        let got = baked_session(&[s(None, Some(""), Some(""))]);
        assert_eq!(got.locator, None);
        assert_eq!(got.rmw, None);
        assert!(
            got.conflicts.is_empty(),
            "an empty value is not a declaration, so it is not a conflict"
        );

        // Nothing declared, nothing reported.
        assert_eq!(
            baked_session(&[s(None, None, None)]),
            BakedSession::default()
        );
        assert_eq!(baked_session(&[]), BakedSession::default());
    }

    /// issue 0794 — a value longer than its fixed C buffer is refused with a
    /// diagnostic naming the field, not passed to the C compiler as an
    /// over-long array initialiser. The budgets differ per field
    /// (`locator[96]`, `rmw[32]`), which the single 63-byte check could not say.
    #[test]
    fn a_session_value_too_long_for_its_c_field_is_refused() {
        let mut plan = single_node_plan("talker");
        plan.session.locator = Some("t".repeat(96));
        let err = boot_config_text(&plan).expect_err("96 bytes does not fit locator[96] + NUL");
        assert!(err.contains("locator"), "{err}");
        assert!(err.contains("95 bytes"), "{err}");

        let mut plan = single_node_plan("talker");
        plan.session.locator = Some("t".repeat(95));
        boot_config_text(&plan).expect("95 bytes fits locator[96] with its NUL");

        let mut plan = single_node_plan("talker");
        plan.session.rmw = Some("r".repeat(32));
        let err = boot_config_text(&plan).expect_err("32 bytes does not fit rmw[32] + NUL");
        assert!(err.contains("rmw"), "{err}");
    }

    #[test]
    fn resolve_plan_sched_no_sched_tasks_is_noop() {
        use std::path::PathBuf;
        let mut plan = Plan {
            board: "linux".into(),
            nodes: vec![PlanNode {
                pkg: "talker_pkg".into(),
                exec: "talker".into(),
                name: None,
                namespace: None,
                class_name: None,
                class_header: None,
                class_factory: false,
                lang: Some(Lang::C),
                shape: None,
                qos_overrides: Vec::new(),
                params: Vec::new(),
                remaps: Vec::new(),
                callback_groups: Vec::new(),
                sched_context: None,
                group_tasks: BTreeMap::new(),
                stack_bytes: None,
            }],
            depfile_paths: vec![],
            bringup: "demo".into(),
            launch_file: PathBuf::from("/tmp/x.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks: Default::default(),
            node_overrides: Vec::new(),
            resolved_sched_tasks: None,
            session: Default::default(),
        };
        resolve_plan_sched(&mut plan, "posix").expect("no-op should succeed");
        assert!(
            plan.resolved_sched_tasks.is_none(),
            "no-sched-task plan must leave resolved_sched_tasks as None"
        );
        assert!(
            plan.nodes[0].sched_context.is_none(),
            "no-sched-task plan must leave sched_context as None"
        );
    }
    /// issue 1172 — the shape the two derivations disagreed about: ONE group
    /// id (`ctrl`) named by TWO sched tasks, because two different nodes each have a
    /// callback group of that name.
    ///
    /// This is the case the corpus never had, which is why the goldens went on
    /// agreeing while the emitters did not. Under the old rules `emit_c`
    /// deduped ACROSS tiers, so tier 1's array came out EMPTY — and an empty
    /// array is the WILDCARD, so that sched task stopped filtering and ran every
    /// callback in the image at its own priority. `emit_cpp` kept both.
    ///
    /// The assertions are about the OUTCOME, not the rule: every sched task that
    /// names a group gets a non-empty array, and the two sched tasks' keys differ.
    #[test]
    fn one_group_id_on_two_nodes_is_two_keys_and_neither_sched_task_is_wildcarded() {
        use crate::orchestration::cargo_metadata_schema::{
            CallbackGroupOverride, NodeOverride, SchedTaskDef, SchedTaskRtosSpec,
        };
        use std::path::PathBuf;

        let sched_task_def = |priority: i64| SchedTaskDef {
            spin_period_us: Some(10_000),
            posix: Some(SchedTaskRtosSpec {
                priority: nros_orchestration_ir::Priority::Level(priority),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: None,
                preempt_threshold: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            }),
            ..Default::default()
        };
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert("high".to_string(), sched_task_def(80));
        sched_tasks.insert("low".to_string(), sched_task_def(10));

        // Both nodes call their group `ctrl`; they sit on different sched tasks, and
        // one is namespaced, so name alone is not a key either.
        let node = |exec: &str, namespace: Option<&str>| PlanNode {
            pkg: format!("{exec}_pkg"),
            exec: exec.to_string(),
            name: Some(exec.to_string()),
            namespace: namespace.map(str::to_string),
            class_name: None,
            class_header: None,
            class_factory: false,
            lang: Some(Lang::C),
            shape: None,
            qos_overrides: Vec::new(),
            params: Vec::new(),
            remaps: Vec::new(),
            callback_groups: vec!["ctrl".into()],
            sched_context: None,
            group_tasks: BTreeMap::new(),
            stack_bytes: None,
        };

        let mut plan = Plan {
            board: "linux".into(),
            nodes: vec![node("fast", None), node("slow", Some("/bay"))],
            depfile_paths: vec![],
            bringup: "demo".into(),
            launch_file: PathBuf::from("/tmp/x.launch.xml"),
            managed_nodes: Vec::new(),
            param_services: false,
            safety: None,
            sched_tasks,
            node_overrides: vec![
                NodeOverride {
                    name: "fast".to_string(),
                    callback_groups: vec![CallbackGroupOverride {
                        id: "ctrl".to_string(),
                        sched_task: "high".to_string(),
                    }],
                },
                NodeOverride {
                    name: "slow".to_string(),
                    callback_groups: vec![CallbackGroupOverride {
                        id: "ctrl".to_string(),
                        sched_task: "low".to_string(),
                    }],
                },
            ],
            resolved_sched_tasks: None,
            session: Default::default(),
        };
        resolve_plan_sched(&mut plan, "posix").expect("resolve_plan_sched");
        let table = plan
            .resolved_sched_tasks
            .clone()
            .expect("resolved_sched_tasks");
        assert_eq!(table.sched_tasks.len(), 2, "two sched tasks");

        let keys = super::lower::sched_task_group_keys(&table, &plan);
        for (ti, sched_task_keys) in keys.iter().enumerate() {
            assert!(
                !sched_task_keys.is_empty(),
                "sched task {ti} names a group, so its array must not be empty — an \
                 empty array is the WILDCARD and would run every callback in \
                 the image at this sched task's priority"
            );
        }
        assert_ne!(
            keys[0], keys[1],
            "the two sched tasks admit DIFFERENT nodes' `ctrl`, so their keys must \
             differ — matching on the group id alone is issue 1172"
        );
        // And the namespace is the node's own, not a default: a filter naming
        // a namespace the node does not have matches nothing.
        let all: Vec<&(String, String, String)> = keys.iter().flatten().collect();
        assert!(
            all.contains(&&("fast".into(), "/".into(), "ctrl".into())),
            "unnamespaced node normalises to `/`; got {all:?}"
        );
        assert!(
            all.contains(&&("slow".into(), "/bay".into(), "ctrl".into())),
            "namespaced node keeps its own namespace; got {all:?}"
        );
    }
}
