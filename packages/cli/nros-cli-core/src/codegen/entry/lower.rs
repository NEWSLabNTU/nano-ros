//! Stage 2 for every entry pack: the CLI's [`Plan`] becomes the
//! [`LoweredEntry`] a pack renders from.
//!
//! phase-494 W2 / RFC-0091 §6b. Until this module the C and C++ emitters each
//! projected the plan into their OWN view structs (~~`CEntryView`~~ and four
//! siblings, ~~`CppEntryView`~~ and six), and a seventh family of shared views
//! lived in `mod.rs`. Read side by side they were one projection written
//! twice — same sched task setups, same per-executor index, same rows, binds, boot
//! config and services — differing only where a language spells something.
//! This is that projection, once. Its output is the TEMPLATE CONTEXT: a pack
//! reads `LoweredEntry` directly, and spells what it reads through its own
//! filters (see `filters.rs`).
//!
//! Two entry points, one per producer family:
//!
//! * [`lower_entry`] — the per-node runtime bake the two RUST producers share
//!   (the proc-macro and the parity renderer). Infallible, and deliberately
//!   blind to the image: a Rust-only board key (`esp32-qemu`) is legal here.
//! * [`lower_image`] — that, plus the IMAGE a C-ABI entry pack needs. Fails on
//!   what the plan cannot express (an unknown board, a C++ component with no
//!   class, a sched task field the sched task ABI has no slot for, a boot-config string
//!   longer than its C buffer).
//!
//! The types live in `nros-entry-lower` (the crate the proc-macro can afford,
//! issue 0083); this builder lives here because `Plan` does.

use std::collections::HashMap;

use nros_entry_lower::{
    AgeRow, ComponentKind, ComponentSeam, FactoryClass, GroupBind, HazardMember, HazardMonitor,
    HazardRow, HazardRung, LoweredBoot, LoweredBootConfig, LoweredEntry, LoweredNode, LoweredProbe,
    LoweredRunners, LoweredSched, LoweredSchedTasks, LoweredServices, LoweredTaskMemory,
    MissWindowRow, ModeAgeRow, ModeDeadlineRow, ModeName, ModeRow, ModeVariantRows, MonitorRow,
    MonitorTable, NodeBind, NodeIdentity, QosOverride, SchedContext, SchedTaskRow, SchedTaskSetup,
    SetupNode,
};
use nros_orchestration_ir::ResolvedSchedTaskTable;

use super::{ExecutorShape, Lang, Plan, PlanNode};
use crate::orchestration::model_ingest;

/// phase-308 W1 — the identity a metadata probe stamps into the sidecar it
/// writes. Its presence is what makes a lowering a PROBE: the same setup body
/// as the entry, with a recording tail instead of the board wrapper.
pub struct ProbeExport {
    pub package: String,
    pub component: String,
    pub executable: String,
    /// The sidecar's `language` field. phase-469 — the enum; the STRING is
    /// produced once, here, by [`Lang::as_str`], which is `Language`'s serde
    /// repr, so the two cannot drift.
    pub language: Lang,
    /// Absolute path the probe writes the sidecar to.
    pub out_path: String,
}

/// What a caller adds to a plan's own facts.
#[derive(Default)]
pub struct LowerOptions<'a> {
    /// phase-462 W1 — the model's contract monitor rows, sliced here per
    /// executor. Read from the model by the CLI rather than carried on the
    /// `Plan`, which is built in ~40 struct literals across the tree.
    pub monitors: &'a [model_ingest::MonitorRow],
    pub ages: &'a [model_ingest::AgeRow],
    /// phase-462 W3b -- the model, when it declares hazards: each executor's
    /// table gets the hazards its sliced rows observe
    /// (`contract_monitors::hazard_rows`, the rule the Rust roads use).
    pub hazard_model: Option<&'a ros_launch_manifest_model::SystemModel>,
    /// phase-462 W4b -- `(mode, rows, ages)` per contract mode, in mode-id
    /// order (`mode_variants::all_variants`), unsliced: each executor's table
    /// slices them exactly as it slices `monitors` / `ages`.
    pub modes: &'a [(
        String,
        Vec<model_ingest::MonitorRow>,
        Vec<model_ingest::AgeRow>,
    )],
    /// phase-462 W4c -- each mode's derived sched task deadlines
    /// (`mode_variants::mode_sched_task_deadlines`), lowered per executor onto the
    /// sched context each moved sched task runs under there.
    pub mode_deadlines: Option<&'a nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines>,
    /// phase-462 W4c -- each mode's `(switch_budget_ms, reaction)`, in mode-id
    /// order (`mode_variants::mode_switch_rows`).
    pub mode_switch: &'a [(u32, String)],
    /// `Some` for a metadata probe.
    pub probe: Option<&'a ProbeExport>,
    /// phase-509 P2 (RFC-0108 D2) -- each ranked node's normalised contract
    /// rank, `(node FQN, rank)`, 0 the most urgent
    /// ([`super::EntryDerivation::node_ranks`]). Empty when nothing was
    /// derived, which seeds no rank.
    pub node_ranks: &'a [(String, u8)],
    /// RFC-0109 D8 (phase-514 W3) -- the image's baked RMW session properties
    /// (`nros_orchestration_ir::rmw_config`), handed to the packs as
    /// [`LoweredEntry::session_properties`].
    pub session_properties: &'a [(String, String)],
    /// GitHub #7556 -- the image's companion topics, `(topic, Data ID, plain
    /// level)`, handed
    /// to the packs as [`LoweredEntry::companions`].
    pub companions: &'a [(String, u16, u8)],
    /// GitHub #7582 -- the image's executor-kept requested deadlines, handed
    /// to the packs as [`LoweredEntry::qos_deadlines`].
    pub qos_deadlines: &'a [(String, String, String, u64, u16)],
    /// GitHub #7749 -- the model's weakly-hard callbacks' miss windows
    /// (`nros_orchestration_ir::miss_window::miss_window_rows`), sliced here
    /// per executor by their node, as `monitors` is.
    pub miss_windows: &'a [nros_orchestration_ir::miss_window::MissWindowRow],
}

/// phase-462 W4c -- how one executor names the sched context a sched task runs
/// under: `Context(id)` maps one sched task to a context id (a sched task executor's
/// default, 0), `SchedTaskIndex` maps every sched task of the table to its index into
/// the setup's `__nros_sc_ids`, `None` bakes no deadline rows.
#[derive(Clone, Copy)]
enum DeadlineSc<'t> {
    None,
    Context(&'t str, u8),
    SchedTaskIndex(&'t ResolvedSchedTaskTable),
    /// phase-509 P9b -- every sched task of the table is a level on ONE executor,
    /// whose one scheduling context is 0.
    Shared(&'t ResolvedSchedTaskTable),
}

/// The name a plan node is CREATED with: its launch name, or its executable.
fn node_name(n: &PlanNode) -> &str {
    n.name.as_deref().unwrap_or(&n.exec)
}

/// The namespace a plan node's entities register under — the ONE derivation.
///
/// Issue 1443 — this had three authored copies (`sched_task_group_keys`'s ~~`ns_of`~~,
/// ~~`sched_view`~~'s `node_ns`, and `node_binds` inline) and a FOURTH answer
/// spelled as the literal `"/"` in both entry packs' `node_create` call. So a
/// launch node under `/island` was BOUND to its scheduling context by
/// `(name, "/island")` and CREATED at `(name, "/")` three lines away — which
/// meant the bind matched nothing and, on the wire, the node appeared at
/// `/talker` in a C or C++ image and `/island/talker` in the Rust image built
/// from the same launch file.
///
/// `None` and `Some("")` are the SAME answer here: "the model gives this node
/// no namespace", which is the ROOT and never `""`. That is RFC-0045's "unset"
/// versus "configured to nothing", a distinction a `const char*` edge cannot
/// carry, so it is normalised at this end — the same choice
/// `nros_board_native_run_components_named_ns` makes for the session rung.
pub(crate) fn node_namespace(n: &PlanNode) -> &str {
    match n.namespace.as_deref() {
        None | Some("") => "/",
        Some(ns) => ns,
    }
}

/// How a plan node's component is constructed — the one reading of the cmake
/// metadata's `lang` and `shape` (RFC-0043 / RFC-0044 / phase-257).
///
/// A `C` node is reached through its `RCLC_C_COMPONENT` seam, a `Rust` node
/// through its install seam; anything else is a C++ class, constructed with a
/// handle when its shape is `rclcpp` and default-constructed then
/// `configure`d otherwise (`None` included — the 240.x back-compat default).
pub(crate) fn component_kind(n: &PlanNode) -> ComponentKind {
    match n.lang {
        Some(Lang::C) => ComponentKind::C,
        Some(Lang::Rust) => ComponentKind::Rust,
        Some(Lang::Cpp) | None => {
            if n.shape.as_deref() == Some("rclcpp") {
                ComponentKind::Rclcpp
            } else {
                ComponentKind::Configure
            }
        }
    }
}

/// One node, both halves: the per-node runtime bake (issue 0302) and what a
/// C-ABI pack reads of it.
///
/// Four bake features arrived over four phases — params (264 W4a), identity
/// (268 W1), remaps (305 W3 / issue 0255), QoS overrides (issue 0052) — and
/// each wired the proc-macro while leaving the CLI emitter behind, so a
/// CLI-baked entry ran every node with default parameters, no remaps, its own
/// hardcoded name and no QoS overrides. From the same plan. That is the drift
/// the shared [`LoweredNode`] and the parity corpus exist to make impossible.
fn lower_node(n: &PlanNode) -> LoweredNode {
    let kind = component_kind(n);
    LoweredNode {
        pkg: n.pkg.clone(),
        params: n.params.clone(),
        remaps: n.remaps.clone(),
        // The plan carries LOWERED codes: `nros_orchestration_ir::qos_override`
        // already rejected anything unusable (issue 0303), so nothing is
        // decoded or silently dropped here.
        qos_overrides: n
            .qos_overrides
            .iter()
            .map(|o| QosOverride {
                topic: o.topic.clone(),
                role: o.role,
                policy: o.policy,
                value: o.value,
            })
            .collect(),
        // A namespace without a name is not an identity: the proc-macro keys
        // the override on the name, so `None` here means "keep the node's own".
        identity: n
            .name
            .as_ref()
            .map(|name| NodeIdentity::new(name, n.namespace.as_deref().unwrap_or(""))),
        name: node_name(n).to_string(),
        namespace: node_namespace(n).to_string(),
        // Issue 1456 — the RAW plan values, with an empty string treated as
        // "not declared" the same way `node_namespace` does. `filter` rather
        // than `map`, so `name=""` in a launch file cannot reach the handle
        // and blank a component's name.
        launch_name: n
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        launch_namespace: n
            .namespace
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        kind: Some(kind),
        class: if kind.is_cpp_class() {
            n.class_name.clone()
        } else {
            None
        },
        factory: kind.is_cpp_class() && n.class_factory,
        // phase-459 W6 — the registration's CALLBACK_GROUPS (`enrich_plan`
        // reads them off the cmake metadata), held against the code at
        // construction. A C++ class only: nothing else calls
        // `create_callback_group`.
        declared_callback_groups: if kind.is_cpp_class() && !n.callback_groups.is_empty() {
            Some(format!("|{}|", n.callback_groups.join("|")))
        } else {
            None
        },
        // Set by `lower_image` from `LowerOptions::node_ranks`; the plan
        // carries no rank.
        rank: None,
        group_ranks: Vec::new(),
        // Set by `lower_image` from `Plan::managed_nodes` (RFC-0128 D2).
        lifecycle_code: None,
    }
}

/// Stage 2 for the RUST producers: the per-node bake both of them render.
///
/// The proc-macro has no `Plan` (RFC-0091 §4 — `Plan` is the CLI's own
/// projection of its input), so what is shared with it is the OUTPUT type; the
/// parity corpus proves the two converge there. The image half stays empty:
/// a Rust entry reads none of it, and a Rust-only board key has no family.
pub fn lower_entry(plan: &Plan) -> LoweredEntry {
    LoweredEntry {
        bringup: plan.bringup.clone(),
        launch: plan.launch_file.display().to_string(),
        board: plan.board.clone(),
        // include_bytes! tracking — same rebuild-correctness workaround the
        // proc-macro uses. A path that does not exist is skipped, exactly as
        // the proc-macro does: `include_bytes!` on a missing path is a hard
        // compile error, and the pkg-index walk can name a synthesised dir.
        depfiles: plan
            .depfile_paths
            .iter()
            .filter(|d| d.exists())
            .map(|d| d.display().to_string())
            .collect(),
        nodes: plan.nodes.iter().map(lower_node).collect(),
        ..Default::default()
    }
}

/// Stage 2 for the C-ABI entry packs: [`lower_entry`] plus the image.
///
/// # Errors
///
/// A message naming what the plan cannot express — the board key, the node,
/// the sched task or the boot-config field — in the order a reader would fix them.
pub fn lower_image(plan: &Plan, opts: &LowerOptions<'_>) -> Result<LoweredEntry, String> {
    // Issue 1285 — an unknown board key is refused HERE, naming the known
    // ones, before anything reads the family.
    let family = crate::orchestration::board_key::board_family(&plan.board)
        .map_err(|e| format!("typed entry emit: {e}"))?;

    for n in &plan.nodes {
        let kind = component_kind(n);
        // A C or Rust node has no C++ class, so the C++ class's two facts
        // are required of the class kinds alone (phase-432 W2.6 — requiring
        // them of a C node made cmake fill in a field nothing reads).
        if kind.is_cpp_class() && n.class_name.is_none() {
            return Err(format!(
                "typed entry emit: node pkg `{}` exec `{}` is missing class_name (cmake metadata)",
                n.pkg, n.exec
            ));
        }
        if n.class_factory && kind != ComponentKind::Rclcpp {
            return Err(format!(
                "typed entry emit: node pkg `{}` exec `{}` is constructed through its \
                 class's factory, which builds an `rclcpp` component only; register it \
                 with its HEADER",
                n.pkg, n.exec
            ));
        }
        if kind.is_cpp_class() && !n.class_factory && n.class_header.is_none() {
            return Err(format!(
                "typed entry emit: C++ node pkg `{}` exec `{}` is missing class_header \
                 — the typed Entry needs the component's class header (cmake metadata)",
                n.pkg, n.exec
            ));
        }
    }

    // GitHub #6930 -- a class constructed through its own factory has one
    // buffer, in its own translation unit, so an image builds one node of it.
    let mut by_class: Vec<(&str, &PlanNode)> = Vec::new();
    for n in plan.nodes.iter().filter(|n| n.class_factory) {
        let class = n.class_name.as_deref().unwrap_or_default();
        if let Some((_, first)) = by_class.iter().find(|(c, _)| *c == class) {
            return Err(format!(
                "typed entry emit: the image builds two nodes of class `{class}`, `{}` \
                 and `{}`, and its registration names no header, so the class is \
                 constructed through the factory its own translation unit defines, \
                 which holds one node. Name the class's header in its registration \
                 (`nros_components_register_node(... HEADER <pkg>/<header>.hpp)`) \
                 so the entry gives each node its own storage.",
                plan_node_fqn(first),
                plan_node_fqn(n)
            ));
        }
        by_class.push((class, n));
    }

    let mut e = lower_entry(plan);
    // RFC-0128 D2 (phase-554 W2) -- each managed node carries its own boot
    // autostart, matched by the name and namespace the node is created under.
    // Both sides come from one FQN split, so a managed node no plan node
    // answers to is a drift between them, refused rather than dropped.
    for m in &plan.managed_nodes {
        let at = plan.nodes.iter().position(|n| {
            node_name(n) == m.name
                && node_namespace(n).trim_matches('/') == m.namespace.trim_matches('/')
        });
        match at {
            Some(i) => e.nodes[i].lifecycle_code = Some(m.autostart_code),
            None => {
                return Err(format!(
                    "typed entry emit: the model marks node `{}` in namespace `{}` managed, \
                     but the plan builds no node by that name",
                    m.name, m.namespace
                ));
            }
        }
    }
    // phase-509 P2 -- each node's rank, by the FQN the derivation ranked it
    // under (`plan_node_fqn`, the same key the monitor rows use).
    for (lowered, n) in e.nodes.iter_mut().zip(&plan.nodes) {
        let fqn = plan_node_fqn(n);
        lowered.rank = opts
            .node_ranks
            .iter()
            .find(|(f, _)| *f == fqn)
            .map(|(_, r)| *r);
        // Each declared callback group's rank. Every callback of a group runs
        // on one level (RFC-0150 S2.R12), so this is where a per-callback
        // urgency is seeded: the most urgent u(k) among the group's callbacks
        // (#6126). Until that derivation lands it is the node's rank, so the
        // dispatch order is unchanged.
        lowered.group_ranks = match lowered.rank {
            Some(r) => n.callback_groups.iter().map(|g| (g.clone(), r)).collect(),
            None => Vec::new(),
        };
    }
    e.family = Some(family);
    e.boot_shape = Some(family.boot_shape());

    // Forward declarations are per PACKAGE, storage is per NODE: one seam per
    // (identifier, kind), first-seen order. Keyed on the IDENTIFIER, because
    // two spellings that sanitise alike declare one symbol.
    for n in &plan.nodes {
        let kind = component_kind(n);
        let ident = super::sanitize_pkg(&n.pkg);
        if !e
            .components
            .iter()
            .any(|c| c.kind == kind && super::sanitize_pkg(&c.pkg) == ident)
        {
            e.components.push(ComponentSeam {
                pkg: n.pkg.clone(),
                kind,
            });
        }
        // One `#include` per unique C++ component header (first-seen order),
        // or, for a class constructed through its own factory, one forward
        // declaration (GitHub #6930).
        if kind.is_cpp_class() && n.class_factory {
            let class = n.class_name.as_deref().expect("validated above");
            let f = FactoryClass::new(class)
                .map_err(|e| format!("typed entry emit: node pkg `{}`: {e}", n.pkg))?;
            if !e.factory_classes.iter().any(|x| x.class == f.class) {
                e.factory_classes.push(f);
            }
        } else if kind.is_cpp_class() {
            let h = n.class_header.clone().expect("validated above");
            if !e.headers.contains(&h) {
                e.headers.push(h);
            }
        }
    }

    // issue 1283 — the branch is the PLAN's (`Plan::executor_shape`): a
    // multi-sched-task plan takes `run_sched_tasks` unless a node's groups span sched tasks or
    // the board has none, which keep the single-executor sched-context path.
    //
    // phase-308 W1 — the one refinement is the PROBE's: it always takes the
    // single-setup shape. Sched tasks would be worse than irrelevant —
    // `create_entity` early-returns for entities whose callback group is
    // inactive on the running sched task, so a per-sched-task probe would UNDER-count
    // exactly what the sidecar exists to count.
    let shape = match (plan.executor_shape(), opts.probe) {
        (ExecutorShape::SchedTasks, Some(_)) => ExecutorShape::SchedContexts,
        (shape, _) => shape,
    };

    if shape == ExecutorShape::SchedTasks {
        let sched_tasks = plan
            .resolved_sched_tasks
            .as_ref()
            .expect("Sched tasks implies a table");
        // phase-509 P9b (RFC-0108 "As built in P9b") -- a family whose runner
        // spawns LEVELS opens ONE executor per core, and every sched task's setup
        // registers on it: what an executor holds once (its monitor tables)
        // is lowered once, for the whole image.
        //
        // Issue 2021 -- after phase-509 P10 every family with a C-ABI sched task
        // runner has a level runner, so this is the only sched-task shape left.
        // A family that gained a sched task runner without one would need the
        // per-sched-task tables back; it is refused by name instead.
        if !family
            .c_abi_runners()
            .is_some_and(|r| r.run_levels.is_some() && r.sched_tasks_take_static_storage())
        {
            return Err(format!(
                "typed entry emit: board `{}` has a sched task runner but no level runner; \
                 the entry packs emit only the level shape (one executor per core)",
                plan.board
            ));
        }
        e.sched_tasks = Some(lower_sched_tasks(plan, sched_tasks, opts)?);
        e.monitor_table = e
            .sched_tasks
            .as_ref()
            .and_then(|t| t.setups.first())
            .and_then(|s| s.monitors.clone());
    } else {
        if shape == ExecutorShape::SchedContexts {
            let sched_tasks = plan
                .resolved_sched_tasks
                .as_ref()
                .expect("SchedContexts implies a table");
            e.sched = Some(lower_sched(sched_tasks, plan));
        }
        let nodes: Vec<String> = plan.nodes.iter().map(plan_node_fqn).collect();
        let sc = match (shape, plan.resolved_sched_tasks.as_ref()) {
            (ExecutorShape::SchedContexts, Some(t)) => DeadlineSc::SchedTaskIndex(t),
            (_, Some(t)) if t.is_single_sched_task() => t
                .sched_tasks
                .first()
                .map_or(DeadlineSc::None, |only| DeadlineSc::Context(&only.name, 0)),
            _ => DeadlineSc::None,
        };
        e.monitors = monitor_table(opts, sc, |node| nodes.iter().any(|n| n == node));
        e.monitor_table = e.monitors.clone();
    }

    if e.monitor_table.is_some() {
        e.modes = opts
            .modes
            .iter()
            .enumerate()
            .map(|(i, (n, _, _))| ModeName {
                name: n.clone(),
                ident: nros_orchestration_ir::mode_variants::mode_const_name(n),
                id: (i + 1) as u16,
            })
            .collect();
    }

    e.services = LoweredServices {
        param_services: plan.param_services,
    };

    match opts.probe {
        // A probe returns before the boot config and the board wrapper: it
        // opens a session against the recording backend, runs setup once,
        // and dumps.
        Some(p) => {
            e.probe = Some(LoweredProbe {
                package: p.package.clone(),
                component: p.component.clone(),
                executable: p.executable.clone(),
                // The one producer of the rendered spelling (phase-469).
                language: p.language.as_str().to_string(),
                out_path: p.out_path.clone(),
            });
        }
        None => {
            let mut bc = boot_config(plan)?;
            // RFC-0109 D9 -- with an RMW file the file is the session's
            // wiring: a baked locator would be a second endpoint beside it
            // (the zenoh shim dials a locator AND every `connect`), so the
            // blob states none and the file's endpoints are the image's.
            if !opts.session_properties.is_empty() {
                bc.locator = None;
            }
            e.boot_config = Some(bc);
            e.session_properties = opts.session_properties.to_vec();
            e.companions = opts.companions.to_vec();
            e.qos_deadlines = opts.qos_deadlines.to_vec();
            let runners: LoweredRunners =
                family.c_abi_runners().map(Into::into).unwrap_or_default();
            let raw = family.c_abi_runners();
            let in_sched_task = e.sched_tasks.is_some();
            // Issues 1598 + 1232 — the spawned sched tasks' task memory, sized from
            // each sched task row's `stack_bytes` by the family's one lowering.
            let task_memory = e.sched_tasks.as_ref().and_then(|t| {
                let mem = raw.and_then(|r| r.sched_task_memory)?;
                let bytes: Vec<u64> = t.rows.iter().map(|r| r.stack_bytes).collect();
                // Issue 2019 -- each level's largest stated member stack.
                let members: Vec<u64> = plan
                    .resolved_sched_tasks
                    .as_ref()
                    .map(|rt| {
                        rt.sched_tasks
                            .iter()
                            .map(|sched_task| member_stack_bytes(plan, sched_task))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(LoweredTaskMemory::for_sched_tasks(&mem, &bytes, &members))
            });
            e.boot = Some(LoweredBoot {
                task_memory,
                sched_task_storage: in_sched_task
                    && raw.is_some_and(|r| r.sched_tasks_take_static_storage()),
                component_storage: !in_sched_task
                    && raw.is_some_and(|r| r.components_take_static_storage()),
                n_sched_tasks: e.sched_tasks.as_ref().map_or(0, |t| t.n),
                sched_tasks: in_sched_task,
                runners,
            });
        }
    }
    Ok(e)
}

/// Issue 2019 -- the largest stack a member of `sched_task` states
/// (`system.toml [[component]] stack_bytes`), `0` when none does: the
/// `member` of `NROS_LEVEL_STACK_BYTES(member)`.
pub(crate) fn member_stack_bytes(
    plan: &Plan,
    sched_task: &nros_orchestration_ir::ResolvedSchedTask,
) -> u64 {
    plan.nodes
        .iter()
        .filter(|n| sched_task.members.iter().any(|(m, _)| m == node_name(n)))
        .filter_map(|n| n.stack_bytes)
        .map(u64::from)
        .max()
        .unwrap_or(0)
}

/// The level layout: one setup per sched task (level), all on the core's one
/// executor, and the sched task table.
fn lower_sched_tasks(
    plan: &Plan,
    sched_tasks: &ResolvedSchedTaskTable,
    opts: &LowerOptions<'_>,
) -> Result<LoweredSchedTasks, String> {
    // #0266 — the ThreadX round-robin time slice has a per-thread consumer only
    // on the Rust `nros::main!` ThreadX arm today. The C sched task ABI
    // (`nros_native_sched_task_spec_t`) carries no time-slice field, so a lowered
    // row has no slot for it, and rather than silently drop a declared value
    // the lowering fails loud.
    if let Some(t) = sched_tasks
        .sched_tasks
        .iter()
        .find(|t| t.time_slice_us.is_some())
    {
        // #0266 tracks the C/C++ consumer.
        return Err(format!(
            "sched task '{}': time_slice_us is not yet supported on the C/C++ codegen \
             path — declare it only on a Rust `nros::main!` ThreadX entry, or file an \
             issue asking for time slices on the C/C++ path",
            t.name
        ));
    }

    // node name → sched task index, for per-sched-task node filtering.
    //
    // GitHub #6664 -- every deployed node gets a task: the one that names a
    // group of it, or, when none does, the default (boot) task, reported
    // (RFC-0150 S2.R5, one rule with `nros::main!`: `placement_of`). Built
    // from the members alone, a node no task named was in no setup and was
    // never registered, with nothing said.
    let node_to_sched_task: HashMap<&str, usize> = plan
        .nodes
        .iter()
        .map(|n| {
            let name = node_name(n);
            let placed = sched_tasks.placement_of(name);
            if !placed.bound {
                eprintln!(
                    "codegen entry: node `{name}` binds no callback group to a sched task, so \
                     it runs on the default task `{}` (no task binding)",
                    sched_tasks.sched_tasks[placed.task].name
                );
            }
            (name, placed.task)
        })
        .collect();

    // phase-509 P9b -- every node some sched task places, for the image's one
    // table.
    let all_members: Vec<String> = plan
        .nodes
        .iter()
        .filter(|n| node_to_sched_task.contains_key(node_name(n)))
        .map(plan_node_fqn)
        .collect();
    let setups: Vec<SchedTaskSetup> = sched_tasks
        .sched_tasks
        .iter()
        .enumerate()
        .map(|(ti, sched_task)| SchedTaskSetup {
            index: ti,
            name: sched_task.name.clone(),
            nodes: plan
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| node_to_sched_task.get(node_name(n)).copied() == Some(ti))
                // issue 1272 — the node's position among this sched task's
                // nodes. phase-509 P9b: no longer what a parameter seed
                // is keyed by (the seed names its node and the shim
                // resolves the index), since on one executor per core
                // every level's setup builds on the same executor.
                .enumerate()
                .map(|(k, (i, _))| SetupNode {
                    node: i,
                    on_executor: k,
                })
                .collect(),
            emits_services: ti == 0,
            monitors: if ti == 0 {
                // phase-509 P9b -- ONE table for the one executor, every
                // level's rows, installed by the boot level's setup
                // (sched_tasks[0], which runs first and alone). A table per
                // level would be installed on the same executor once per
                // level, each REPLACING the last: only the last level's
                // rows would be judged, and the earlier levels'
                // publishers would keep cells nothing reads.
                monitor_table(opts, DeadlineSc::Shared(sched_tasks), |node| {
                    all_members.iter().any(|n| n == node)
                })
            } else {
                None
            },
        })
        .collect();

    let groups = sched_task_group_keys(sched_tasks, plan);
    let rows = sched_tasks
        .sched_tasks
        .iter()
        .enumerate()
        .map(|(ti, sched_task)| SchedTaskRow {
            index: ti,
            name: sched_task.name.clone(),
            groups: groups[ti].clone(),
            priority: sched_task.priority,
            stack_bytes: sched_task.stack_bytes.unwrap_or(0) as u64,
            spin_period_us: sched_task.spin_period_us.unwrap_or(0),
            core_plus1: sched_task.core.map(|c| c + 1).unwrap_or(0),
            preempt_threshold: sched_task.preempt_threshold.unwrap_or(-1),
            class: sched_task.class.clone(),
            period_us: sched_task.period_us.unwrap_or(0),
            budget_us: sched_task.budget_us.unwrap_or(0),
            deadline_us: sched_task.deadline_us.unwrap_or(0),
            deadline_policy: sched_task.deadline_policy.clone(),
        })
        .collect();

    // phase-509 P9b -- the levels share the executor's one scheduling
    // context, so two levels' mode deadlines for one mode would set the same
    // context twice. Refused by name rather than letting the later row win.
    if let Some(m) = setups.first().and_then(|s| s.monitors.as_ref()) {
        let tables =
            core::iter::once(&m.base_deadlines).chain(m.modes.iter().map(|v| &v.deadlines));
        for (k, rows) in tables.enumerate() {
            if rows.iter().filter(|r| r.sc == 0).count() > 1 {
                return Err(format!(
                    "mode table {k}: more than one level states a mode deadline, and the \
                     levels of a one-executor image share the executor's one scheduling \
                     context; state the deadline on one level"
                ));
            }
        }
    }

    Ok(LoweredSchedTasks {
        n: sched_tasks.sched_tasks.len(),
        setups,
        rows,
    })
}

/// The namespace of the plan node a sched task member names (`"/"` if none does).
fn member_namespace(plan: &Plan, member: &str) -> String {
    plan.nodes
        .iter()
        .find(|n| node_name(n) == member)
        .map(node_namespace)
        .unwrap_or("/")
        .to_string()
}

/// The `(node name, namespace, group)` key for every group admitted on each
/// sched task — ONE derivation.
///
/// issue 1172 — this used to be written twice and differently. `emit_c` deduped
/// ACROSS sched tasks, so a group named by two sched tasks left the SECOND sched task's array
/// empty; an empty array is the WILDCARD (`main.h`: "NULL / 0 means wildcard"),
/// so that sched task stopped filtering and ran every callback in the image at its
/// own priority. `emit_cpp` deduped WITHIN each sched task and kept empty ids.
/// With the node in the key there is nothing to dedup across sched tasks: two nodes'
/// `ctrl` are two different keys.
///
/// The namespace MUST be the one the entry creates the node with — a filter
/// naming a namespace the node does not have matches nothing.
pub(crate) fn sched_task_group_keys(
    sched_tasks: &ResolvedSchedTaskTable,
    plan: &Plan,
) -> Vec<Vec<(String, String, String)>> {
    sched_tasks
        .sched_tasks
        .iter()
        .map(|sched_task| {
            let mut keys: Vec<(String, String, String)> = sched_task
                .members
                .iter()
                // An empty group id names no group and never did; emitting it
                // would make the sched task match an entity whose group is "".
                .filter(|(_, group)| !group.is_empty())
                .map(|(node, group)| (node.clone(), member_namespace(plan, node), group.clone()))
                .collect();
            // Only an exact repeat of the same triple is a duplicate.
            keys.sort();
            keys.dedup();
            keys
        })
        .collect()
}

/// The sched-context wiring for [`ExecutorShape::SchedContexts`] — ONE
/// derivation (issue 1283). It used to live in `emit_cpp` alone, so the C pack
/// had nothing to render and emitted nothing.
fn lower_sched(sched_tasks: &ResolvedSchedTaskTable, plan: &Plan) -> LoweredSched {
    LoweredSched {
        n: sched_tasks.sched_tasks.len(),
        contexts: sched_tasks
            .sched_tasks
            .iter()
            .enumerate()
            .map(|(ti, sched_task)| SchedContext {
                index: ti,
                class: sched_task.class.clone(),
                period_us: sched_task.period_us.unwrap_or(0),
                budget_us: sched_task.budget_us.unwrap_or(0),
                deadline_us: sched_task.deadline_us.unwrap_or(0),
                deadline_policy: sched_task.deadline_policy.clone(),
                os_pri: sched_task.priority.clamp(0, 255) as u8,
            })
            .collect(),
        node_binds: plan
            .nodes
            .iter()
            .filter_map(|n| {
                n.sched_context.map(|sc| NodeBind {
                    name: node_name(n).to_string(),
                    namespace: node_namespace(n).to_string(),
                    sched_context: sc,
                })
            })
            .collect(),
        group_binds: sched_tasks
            .sched_tasks
            .iter()
            .enumerate()
            .flat_map(|(ti, sched_task)| {
                sched_task
                    .members
                    .iter()
                    .map(move |(node, group)| GroupBind {
                        namespace: member_namespace(plan, node),
                        name: node.clone(),
                        group: group.clone(),
                        sched_task_index: ti,
                    })
            })
            .collect(),
    }
}

/// The node FQN a plan node registers under (`<namespace>/<name>`), the key a
/// contract row's `fqn` starts with. The namespace half is [`node_namespace`],
/// so a row's key and the node the entry creates cannot disagree about what
/// "no namespace" means (issue 1443).
fn plan_node_fqn(n: &PlanNode) -> String {
    let name = node_name(n);
    match node_namespace(n) {
        "/" => format!("/{name}"),
        ns => format!("{}/{name}", ns.trim_end_matches('/')),
    }
}

// The node half of an endpoint ref — issue 1676 made it ONE spelling, shared
// with the `nros::main!` sched task slice.
use nros_orchestration_ir::contract_monitors::row_node_fqn;

/// The monitor rows whose node `keep` admits, in row order; `None` when there
/// are none. phase-462 W1 — the model's rows cover every node of the SYSTEM,
/// so a row is kept only when its node is one this executor constructs.
fn monitor_table(
    opts: &LowerOptions<'_>,
    sc: DeadlineSc<'_>,
    keep: impl Fn(&str) -> bool,
) -> Option<MonitorTable> {
    let ir_rows: Vec<model_ingest::MonitorRow> = opts
        .monitors
        .iter()
        .filter(|r| keep(row_node_fqn(&r.fqn)))
        .cloned()
        .collect();
    let ir_ages: Vec<model_ingest::AgeRow> = opts
        .ages
        .iter()
        .filter(|r| keep(row_node_fqn(&r.fqn)))
        .cloned()
        .collect();
    // phase-462 W3b -- over THIS executor's slice, so a hazard lands on the
    // one executor that holds all of its monitors' monitors.
    let member = |m: model_ingest::MonitorMemberRow| match m {
        model_ingest::MonitorMemberRow::Age(r) => HazardMember {
            kind: 0,
            row: r as u16,
        },
        model_ingest::MonitorMemberRow::Rate(r) => HazardMember {
            kind: 1,
            row: r as u16,
        },
    };
    let hazards = opts
        .hazard_model
        .map(|m| model_ingest::hazard_rows(m, &ir_rows, &ir_ages))
        .unwrap_or_default()
        .into_iter()
        .map(|h| HazardRow {
            key: h.key,
            ftti_ms: h.ftti_ms,
            settle_ms: h.settle_ms,
            monitors: h
                .monitors
                .into_iter()
                .map(|g| HazardMonitor {
                    all_of: g.all_of,
                    members: g.members.into_iter().map(member).collect(),
                })
                .collect(),
            sink: h.sink.map_or(u16::MAX, |r| r as u16),
            reaction_id: h.reaction_id,
            rungs: h
                .rungs
                .into_iter()
                .map(|r| HazardRung {
                    mode: r.mode.unwrap_or(u16::MAX),
                    output_row: r.row.map_or(u16::MAX, |i| i as u16),
                    route_ms: r.route_ms,
                    role: r.role,
                    starts_at: r.starts_at.into_iter().map(member).collect(),
                    level: r.name,
                })
                .collect(),
            requirement: h.requirement,
        })
        .collect::<Vec<HazardRow>>();
    // phase-462 W4b -- each mode's numbers for the rows kept above, by the
    // same predicate, so a variant is row for row this table.
    // phase-462 W4c -- the deadline rows of the sched tasks THIS executor runs.
    let deadline_rows = opts
        .mode_deadlines
        .map(|d| {
            nros_orchestration_ir::mode_variants::deadline_rows(d, |t| match sc {
                DeadlineSc::None => None,
                DeadlineSc::Context(name, id) => (t == name).then_some(id),
                DeadlineSc::SchedTaskIndex(table) => table
                    .sched_tasks
                    .iter()
                    .position(|x| x.name == t)
                    .and_then(|i| u8::try_from(i).ok()),
                DeadlineSc::Shared(table) => {
                    table.sched_tasks.iter().any(|x| x.name == t).then_some(0)
                }
            })
        })
        .unwrap_or_default();
    let dl = |k: usize| -> Vec<ModeDeadlineRow> {
        deadline_rows
            .get(k)
            .map(|r| {
                r.iter()
                    .map(|(sc, us)| ModeDeadlineRow {
                        sc: *sc,
                        deadline_us: *us,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut modes = opts
        .modes
        .iter()
        .enumerate()
        .map(|(k, (_, rows, ages))| ModeVariantRows {
            deadlines: dl(k + 1),
            switch_budget_ms: opts.mode_switch.get(k).map_or(0, |(b, _)| *b),
            reaction: opts
                .mode_switch
                .get(k)
                .map(|(_, r)| r.clone())
                .unwrap_or_default(),
            rows: rows
                .iter()
                .filter(|r| keep(row_node_fqn(&r.fqn)))
                .map(|r| ModeRow {
                    min_rate_hz_milli: r.min_rate_hz_milli,
                    max_latency_ms: r.max_latency_ms,
                    route_max_latency_ms: r.route_max_latency_ms,
                    route_deadline_ms: r.route_deadline_ms,
                })
                .collect(),
            ages: ages
                .iter()
                .filter(|r| keep(row_node_fqn(&r.fqn)))
                .map(|r| ModeAgeRow {
                    max_latency_ms: r.max_latency_ms,
                    max_outage_ms: r.max_outage_ms,
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    // A mode whose numbers equal the base's, row for row, bakes no rows of its
    // own: an empty `rows` (or `ages`) renders as NULL / 0, which
    // `nros_cpp_install_modes` reads as "the base's table", so the mode costs
    // its table header and nothing per row. Its switch budget, reaction and
    // deadlines are kept, so entering it behaves exactly as before.
    let base_mode_rows: Vec<ModeRow> = ir_rows
        .iter()
        .map(|r| ModeRow {
            min_rate_hz_milli: r.min_rate_hz_milli,
            max_latency_ms: r.max_latency_ms,
            route_max_latency_ms: r.route_max_latency_ms,
            route_deadline_ms: r.route_deadline_ms,
        })
        .collect();
    let base_mode_ages: Vec<ModeAgeRow> = ir_ages
        .iter()
        .map(|r| ModeAgeRow {
            max_latency_ms: r.max_latency_ms,
            max_outage_ms: r.max_outage_ms,
        })
        .collect();
    for m in &mut modes {
        if m.rows == base_mode_rows {
            m.rows.clear();
        }
        if m.ages == base_mode_ages {
            m.ages.clear();
        }
    }
    let hazard_monitors = hazards.iter().map(|h| h.monitors.len()).sum();
    let hazard_members = hazards
        .iter()
        .flat_map(|h| &h.monitors)
        .map(|g| g.members.len())
        .sum::<usize>()
        + hazards
            .iter()
            .flat_map(|h| &h.rungs)
            .map(|r| r.starts_at.len())
            .sum::<usize>();
    let hazard_rungs = hazards.iter().map(|h| h.rungs.len()).sum();
    // GitHub #7749 -- the miss windows of the callbacks THIS executor's nodes
    // register, so a row binds on the executor that runs its callback.
    let miss_windows = opts
        .miss_windows
        .iter()
        .filter(|r| keep(&r.node_fqn))
        .map(|r| {
            use nros_orchestration_ir::miss_window::MissTriggerRow;
            let (topic, timer_period_us) = match &r.trigger {
                MissTriggerRow::Topic(t) => (Some(t.clone()), 0),
                MissTriggerRow::TimerPeriodUs(us) => (None, *us),
            };
            MissWindowRow {
                callback: r.callback.clone(),
                topic,
                timer_period_us,
                deadline_us: r.deadline_us,
                in_window: r.in_window,
                consecutive: r.consecutive,
            }
        })
        .collect::<Vec<_>>();
    let t = MonitorTable {
        miss_windows,
        base_deadlines: if modes.is_empty() { Vec::new() } else { dl(0) },
        deadline_sc_is_sched_task: matches!(sc, DeadlineSc::SchedTaskIndex(_)),
        modes,
        hazards,
        hazard_monitors,
        hazard_members,
        hazard_rungs,
        rows: ir_rows
            .iter()
            .map(|r| MonitorRow {
                topic: r.topic.clone(),
                fqn: r.fqn.clone(),
                min_rate_hz_milli: r.min_rate_hz_milli,
                max_latency_ms: r.max_latency_ms,
                route_trigger: r.route_trigger.clone(),
                route_max_latency_ms: r.route_max_latency_ms,
                route_deadline_ms: r.route_deadline_ms,
                reaction: r.reaction.clone(),
                reaction_id: r.reaction_id,
                mechanism: r.mechanism,
                min_rate_tolerance_us: r.min_rate_tolerance_us,
            })
            .collect(),
        ages: ir_ages
            .iter()
            .map(|r| AgeRow {
                topic: r.topic.clone(),
                fqn: r.fqn.clone(),
                max_latency_ms: r.max_latency_ms,
                max_outage_ms: r.max_outage_ms,
                discovery_allowance_ms: r.discovery_allowance_ms,
                deadline_ms: r.deadline_ms,
            })
            .collect(),
    };
    (!t.is_empty()).then_some(t)
}

/// The blob's five facts, refusing a value the C field cannot hold.
///
/// Phase 266 (W5b/W6) / issue 0794. The facts split into two kinds, and the
/// kind decides what a multi-node image gets:
///
/// * **Identity** — `node_name`, `namespace`. Per NODE, so a multi-node plan
///   (or a single node with no resolvable name) leaves both `None`: the flags
///   come out clear, `nros_boot_config_node_name` returns NULL, and the runner
///   falls back to the unified `"node"` default.
/// * **Session** — `domain`, `locator`, `rmw`. Per IMAGE, so they survive a
///   multi-node plan whenever every deployed node agrees on them
///   ([`super::BakedSession`]).
///
/// # Errors
///
/// When a resolved string exceeds its fixed C buffer minus the NUL:
/// `node_name` and `namespace_` are `char [64]` (63 bytes), `locator` is
/// `char [96]` (95) and `rmw` is `char [32]` (31). The caller gets a clear
/// diagnostic instead of a confusing C-compiler array-initialiser error. This
/// is a correctness check, so it stays in compiled Rust rather than moving into
/// the template with the layout.
///
/// The domain is NOT range-checked here. `DOMAIN_ID_MAX` lives in `nros-node`,
/// which this crate does not depend on, and mirroring the constant would be a
/// second authored copy of a cap the resolver already enforces at boot
/// (`BootConfigError::DomainIdRange`).
pub(crate) fn boot_config(plan: &Plan) -> Result<LoweredBootConfig, String> {
    fn fits(what: &str, raw: &str, field: &str, cap: usize) -> Result<(), String> {
        if raw.len() > cap {
            return Err(format!(
                "node {what} '{raw}' is {} bytes; the .nros_boot_config {field} field \
                 holds at most {cap} bytes + NUL",
                raw.len(),
            ));
        }
        Ok(())
    }

    let s = &plan.session;
    if let Some(loc) = s.locator.as_deref() {
        fits("locator", loc, "locator", 95)?;
    }
    if let Some(rmw) = s.rmw.as_deref() {
        fits("rmw", rmw, "rmw", 31)?;
    }
    let mut view = LoweredBootConfig {
        node_name: None,
        namespace: None,
        domain: s.domain.map(u32::from),
        locator: s.locator.clone(),
        rmw: s.rmw.clone(),
        conflicts: s.conflicts.clone(),
    };

    if plan.nodes.len() != 1 {
        return Ok(view);
    }
    let n = &plan.nodes[0];
    let raw = node_name(n);
    fits("name", raw, "node_name", 63)?;
    if let Some(ns) = n.namespace.as_deref() {
        fits("namespace", ns, "namespace_", 63)?;
        view.namespace = Some(ns.to_string());
    }
    view.node_name = Some(raw.to_string());
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kind's spelling IS its serde repr — what a manifest's
    /// `components` list names and what a template compares against.
    #[test]
    fn a_component_kind_is_spelled_as_it_serialises() {
        for k in ComponentKind::ALL {
            assert_eq!(
                serde_json::to_value(k).unwrap(),
                serde_json::Value::String(k.as_str().into())
            );
        }
    }
}
