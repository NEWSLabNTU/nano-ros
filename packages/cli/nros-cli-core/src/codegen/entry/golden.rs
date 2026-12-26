//! Issue 1102 — a committed record of what every entry emitter actually emits.
//!
//! The entry emitters build target-language source by appending strings, so
//! the generated text exists nowhere you can read it: answering "what C++ does
//! a two-component zenoh image get?" means executing ~130 append sites in your
//! head. Issue 1003 is what that cost — a missing session name lived for three
//! months beside a CORRECT sibling producer, because neither spelling was a
//! document anyone could put side by side.
//!
//! These goldens are that document. They are also the equivalence harness for
//! moving the emitters onto templates: the conversion is only safe if the
//! bytes do not move, and this is what proves it. It must therefore be
//! committed and passing BEFORE the first emitter changes — a harness written
//! afterwards can only confirm whatever the new code happens to do.
//!
//! Regenerate deliberately:
//!
//! ```text
//! NROS_UPDATE_GOLDEN=1 cargo test -p nros-cli-core --lib codegen::entry::golden
//! ```
//!
//! A diff here is never noise. Every byte reaches a compiler on a target.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{Lang, Plan, PlanNode};

/// Which emitter a case runs through.
///
/// phase-469 renamed this from `Lang`. It never WAS a language — `CppProbe` is
/// a second entry point into the C++ emitter, not a fourth language — and with
/// [`Lang`] now a real type in scope the old name read as one, which is the
/// confusion this wave exists to remove.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Emitter {
    Cpp,
    /// `emit_typed_probe` — the same TU with the recording tail. Its own
    /// variant because the probe is a SECOND entry point into the C++ pack
    /// whose tail nothing else reaches: it returns before the boot config and
    /// the board wrapper, so a corpus without it leaves the early-return
    /// unguarded.
    CppProbe,
    C,
    /// `emit_typed_monitored` through the C pack, with [`golden_monitor_rows`].
    /// Its own variant for the reason `CppProbe` has one: the monitored emit
    /// is a second entry point, and the plain `C` rows pass no rows, so the
    /// monitor region (issue 1604) would otherwise reach no golden at all.
    CMonitored,
    /// The same rows through the C++ pack — the reference the C rows are read
    /// against, side by side, since both install through one C ABI.
    CppMonitored,
    /// phase-509 P2 -- `emit_typed_ranked_lowered` with [`golden_node_ranks`]:
    /// the only entry point that seeds a node's rank.
    CRanked,
    CppRanked,
    /// phase-521 W8 (b) -- `px4::emit_px4`, the PX4 module entry.
    Px4,
    Rust,
}

impl Emitter {
    fn ext(self) -> &'static str {
        match self {
            Emitter::Cpp
            | Emitter::CppProbe
            | Emitter::CppMonitored
            | Emitter::CppRanked
            | Emitter::Px4 => "cpp",
            Emitter::C | Emitter::CMonitored | Emitter::CRanked => "c",
            Emitter::Rust => "rs",
        }
    }
}

/// RFC-0128 D2 -- a managed node of a golden plan, at the root namespace.
fn managed(name: &str, autostart_code: u8) -> super::ManagedPlanNode {
    super::ManagedPlanNode {
        namespace: "/".into(),
        name: name.into(),
        autostart_code,
    }
}

fn node(pkg: &str, exec: &str, class: Option<(&str, &str)>) -> PlanNode {
    PlanNode {
        pkg: pkg.into(),
        exec: exec.into(),
        name: None,
        namespace: None,
        class_name: class.map(|(c, _)| c.into()),
        class_header: class.map(|(_, h)| h.into()),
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
    }
}

/// A plan with no filesystem dependence.
///
/// `depfile_paths` is deliberately EMPTY: `emit_rust` skips a tracked path that
/// does not exist, so a non-empty list would make the golden depend on what is
/// on the machine running the test.
fn plan(board: &str, nodes: Vec<PlanNode>) -> Plan {
    Plan {
        board: board.into(),
        nodes,
        depfile_paths: vec![],
        bringup: "demo_bringup".into(),
        launch_file: PathBuf::from("/tmp/system.launch.xml"),
        managed_nodes: Vec::new(),
        param_services: false,
        safety: None,
        sched_tasks: Default::default(),
        node_overrides: Vec::new(),
        resolved_sched_tasks: None,
        session: Default::default(),
    }
}

/// A C component: the C pack refuses any node whose `lang` is not `c`, so the
/// C rows must say so or their goldens record only that refusal.
fn c_node(pkg: &str, exec: &str) -> PlanNode {
    let mut n = node(pkg, exec, None);
    n.lang = Some(Lang::C);
    n
}

fn typed_node(pkg: &str, exec: &str) -> PlanNode {
    let class = format!("{pkg}::{}", exec.to_uppercase());
    let header = format!("{pkg}/{exec}.hpp");
    node(pkg, exec, Some((&class, &header)))
}

/// A two-sched-task C plan — the `run_sched_tasks` path, which no other row reaches.
///
/// A sched task's members are `(node_name, callback_group)`, and the lowering filters
/// nodes into sched tasks BY NODE NAME, so the names here must match the execs.
fn c_sched_task_plan(board: &str) -> Plan {
    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};
    let sched_task =
        |name: &str, priority: i64, period: u64, member: &str, grp: &str| ResolvedSchedTask {
            name: name.into(),
            priority,
            stack_bytes: None,
            spin_period_us: Some(period),
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: None,
            period_us: None,
            budget_us: None,
            deadline_us: None,
            deadline_policy: None,
            core: None,
            members: vec![(member.into(), grp.into())],
        };
    let mut ctrl = c_node("ctrl_pkg", "ctrl");
    ctrl.callback_groups = vec!["ctrl_grp".into()];
    ctrl.sched_context = Some(0);
    let mut telem = c_node("telem_pkg", "telem");
    telem.callback_groups = vec!["telem_grp".into()];
    telem.sched_context = Some(1);
    let mut p = plan(board, vec![ctrl, telem]);
    p.resolved_sched_tasks = Some(ResolvedSchedTaskTable {
        sched_tasks: vec![
            sched_task("high", 80, 10_000, "ctrl", "ctrl_grp"),
            sched_task("low", 10, 100_000, "telem", "telem_grp"),
        ],
    });
    p
}

/// GitHub #6664 -- `p` plus a node with no callback group, which no sched
/// task names.
fn with_unbound_node(mut p: Plan) -> Plan {
    p.nodes.push(c_node("aux_pkg", "aux"));
    p
}

/// RFC-0047 sub-node split of a two-sched-task plan: `ctrl` gains a second callback
/// group on the LOW sched task, so one node's groups span two sched tasks. `run_sched_tasks`
/// cannot express it (its per-sched-task setups construct whole nodes), so the plan
/// takes the sched-context path — on native too.
fn group_split(mut p: Plan) -> Plan {
    p.nodes[0].group_tasks = BTreeMap::from([
        ("ctrl_grp".to_string(), "high".to_string()),
        ("telem_grp".to_string(), "low".to_string()),
    ]);
    if let Some(t) = p.resolved_sched_tasks.as_mut() {
        t.sched_tasks[1]
            .members
            .push(("ctrl".into(), "telem_grp".into()));
    }
    p
}

/// Callback groups declared, NO `[tiers]` table — resolved through the real
/// `resolve_plan_sched`, which synthesises ONE `default` sched task holding every
/// group. That is a single-executor plan (issue 1283): the C pack used to see
/// a non-empty sched task list and call `run_sched_tasks` with it.
fn c_default_sched_task_plan(board: &str) -> Plan {
    let mut ctrl = c_node("ctrl_pkg", "ctrl");
    ctrl.callback_groups = vec!["ctrl_grp".into()];
    let mut telem = c_node("telem_pkg", "telem");
    telem.callback_groups = vec!["telem_grp".into()];
    let mut p = plan(board, vec![ctrl, telem]);
    let rtos = super::board_to_rtos(board)
        .expect("the golden matrix names only board keys in the family table")
        .to_string();
    super::resolve_plan_sched(&mut p, &rtos).expect("default-sched-task resolution");
    assert!(
        p.resolved_sched_tasks
            .as_ref()
            .is_some_and(|t| t.is_single_sched_task()),
        "precondition: callback groups with no [tiers] resolve to ONE default tier"
    );
    p
}

/// A `lang == "c"` node inside a C++ entry.
///
/// It still carries a class name and header from `typed_node`, which a C
/// component does not have; the lowering ignores both for a C kind
/// (phase-432 W2.6 dropped the requirement, phase-494 drops the field), so
/// the row also pins that nothing renders them.
fn cpp_c_node(pkg: &str, exec: &str) -> PlanNode {
    let mut n = typed_node(pkg, exec);
    n.lang = Some(Lang::C);
    n
}

/// A `lang == "rust"` node: installed through `__nros_component_<pkg>_install`
/// on the shared executor, with no entry-created `::rclcpp::Node`.
fn cpp_rust_node(pkg: &str, exec: &str) -> PlanNode {
    let mut n = typed_node(pkg, exec);
    n.lang = Some(Lang::Rust);
    n
}

/// An rclcpp-shape node (RFC-0044): the component OWNS its node, so the entry
/// gives it an aligned arena slot and placement-news it.
fn cpp_rclcpp_node(pkg: &str, exec: &str) -> PlanNode {
    let mut n = typed_node(pkg, exec);
    n.shape = Some("rclcpp".into());
    n
}

/// A two-sched-task C++ plan — the `run_sched_tasks` path.
///
/// Sched task members are matched BY NODE NAME against each node's name-or-exec, so
/// the member strings must equal the execs.
pub(super) fn cpp_sched_task_plan(board: &str) -> Plan {
    let mut ctrl = typed_node("ctrl_pkg", "ctrl");
    ctrl.callback_groups = vec!["ctrl_grp".into()];
    ctrl.sched_context = Some(0);
    let mut telem = typed_node("telem_pkg", "telem");
    telem.callback_groups = vec!["telem_grp".into()];
    telem.sched_context = Some(1);
    let mut p = plan(board, vec![ctrl, telem]);
    p.resolved_sched_tasks = Some(nros_orchestration_ir::ResolvedSchedTaskTable {
        sched_tasks: vec![
            sched_task_spec("high", 80, 10_000, vec![("ctrl", "ctrl_grp")]),
            sched_task_spec("low", 10, 100_000, vec![("telem", "telem_grp")]),
        ],
    });
    p
}

/// One resolved sched task. Shared by the C++ sched-task plans below; the C ones keep
/// their own closure because they set a different subset.
fn sched_task_spec(
    name: &str,
    priority: i64,
    period: u64,
    members: Vec<(&str, &str)>,
) -> nros_orchestration_ir::ResolvedSchedTask {
    nros_orchestration_ir::ResolvedSchedTask {
        name: name.into(),
        priority,
        stack_bytes: None,
        spin_period_us: Some(period),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: members
            .into_iter()
            .map(|(n, g)| (n.to_string(), g.to_string()))
            .collect(),
    }
}

/// The matrix. One row per (board family x entry shape) that reaches a
/// compiler, because the emitter is what every C/C++ image boots through.
pub(super) fn cases() -> Vec<(&'static str, Plan, Emitter)> {
    let boards = ["linux", "zephyr", "nuttx", "freertos", "threadx"];
    let mut out: Vec<(&'static str, Plan, Emitter)> = Vec::new();

    // Keep the names 'static without a macro: one arm per board.
    for board in boards {
        let one = plan(board, vec![typed_node("talker_pkg", "talker")]);
        let two = plan(
            board,
            vec![
                typed_node("talker_pkg", "talker"),
                typed_node("listener_pkg", "listener"),
            ],
        );
        let (n1, n2, nc) = match board {
            "linux" => ("cpp_native_one", "cpp_native_two", "c_native_one"),
            "zephyr" => ("cpp_zephyr_one", "cpp_zephyr_two", "c_zephyr_one"),
            "nuttx" => ("cpp_nuttx_one", "cpp_nuttx_two", "c_nuttx_one"),
            "freertos" => ("cpp_freertos_one", "cpp_freertos_two", "c_freertos_one"),
            _ => ("cpp_threadx_one", "cpp_threadx_two", "c_threadx_one"),
        };
        out.push((n1, one, Emitter::Cpp));
        out.push((n2, two, Emitter::Cpp));
        out.push((
            nc,
            plan(board, vec![c_node("c_talker_pkg", "talker")]),
            Emitter::C,
        ));
    }

    // The C rows above are one node with nothing set, which reaches neither
    // the per-package dedup, the multi-node storage, nor the `run_sched_tasks` path
    // — most of `emit_c`. These three do.
    let mut c_rich = c_node("c_talker_pkg", "talker");
    c_rich.name = Some("renamed_talker".into());
    c_rich.namespace = Some("/demo".into());
    c_rich.params = vec![("rate_hz".into(), "10".into())];
    c_rich.remaps = vec![("chatter".into(), "/demo/chatter".into())];
    out.push((
        "c_native_rich",
        plan(
            "linux",
            // The same package TWICE plus a second one: the forward-declaration
            // loop dedups by package, so a repeat must not emit a second
            // `extern` while it still gets its own node storage.
            vec![
                c_rich,
                c_node("c_talker_pkg", "talker2"),
                c_node("c_listener_pkg", "listener"),
            ],
        ),
        Emitter::C,
    ));

    // param-services closes a setup function with a fixed block that no other
    // row emits. Both paths carry it — the single setup fn, and TIER 0 only,
    // because it is a process fact rather than a per-tier one. A managed node
    // (RFC-0128 D2) registers its own lifecycle machine right after it is
    // built, on whichever tier builds it: the sched-task row manages `telem`,
    // which is NOT on tier 0.
    // `emit_c`'s QoS block reached NO golden: `c_native_rich` carries params
    // and remaps but no override, so the one C statement that differs from the
    // C++ spelling of the same data — a free function on the node's ADDRESS
    // where C++ calls a method on the node — was recorded nowhere. Two
    // overrides, so the array's row separator is covered too.
    let mut c_qos = c_node("c_talker_pkg", "talker");
    c_qos.qos_overrides = vec![
        super::QoSOverrideSpec {
            topic: "/demo/chatter".into(),
            role: 1,
            policy: 2,
            value: 5,
        },
        super::QoSOverrideSpec {
            topic: "/demo/status".into(),
            role: 0,
            policy: 1,
            value: 2,
        },
    ];
    out.push(("c_native_qos", plan("linux", vec![c_qos]), Emitter::C));

    let mut c_svc = plan("linux", vec![c_node("c_talker_pkg", "talker")]);
    c_svc.param_services = true;
    c_svc.managed_nodes = vec![managed("talker", 2)];
    out.push(("c_native_services", c_svc, Emitter::C));

    let mut c_sched_task_svc = c_sched_task_plan("linux");
    c_sched_task_svc.param_services = true;
    c_sched_task_svc.managed_nodes = vec![managed("telem", 1)];
    out.push((
        "c_native_sched_tasks_services",
        c_sched_task_svc,
        Emitter::C,
    ));

    out.push((
        "c_native_sched_tasks",
        c_sched_task_plan("linux"),
        Emitter::C,
    ));
    // GitHub #6664 -- a node no sched task names a group of runs on the
    // default (boot) task `high`, not on no task at all.
    out.push((
        "c_native_sched_tasks_unbound_node",
        with_unbound_node(c_sched_task_plan("linux")),
        Emitter::C,
    ));
    out.push((
        "c_nuttx_sched_tasks",
        c_sched_task_plan("nuttx"),
        Emitter::C,
    ));
    // issue 1551 — Zephyr's runner takes the sched tasks' executor storage, so this
    // is the row that pins the emitted `.bss` static and the `_in` call.
    out.push((
        "c_zephyr_sched_tasks",
        c_sched_task_plan("zephyr"),
        Emitter::C,
    ));
    // phase-509 P9b -- a level image (Zephyr, one executor per core) whose
    // nodes on every level carry launch parameters: each seed names its node
    // (`nros_cpp_declare_node_param`), never a per-sched-task index, which named
    // node 0 on every level and failed the second level's setup.
    let mut c_levels_params = c_sched_task_plan("zephyr");
    for (i, n) in c_levels_params.nodes.iter_mut().enumerate() {
        n.params = vec![("level_tag".into(), i.to_string())];
    }
    out.push(("c_zephyr_levels_params", c_levels_params, Emitter::C));
    // issue 1568 — FreeRTOS joined it (and NuttX, pinned by `c_nuttx_sched_tasks`);
    // no C FreeRTOS sched-task golden existed, so its `.bss` static and `_in`
    // call had nothing pinning them.
    out.push((
        "c_freertos_sched_tasks",
        c_sched_task_plan("freertos"),
        Emitter::C,
    ));

    // issue 1286 — ThreadX has a C `run_components` and NO `run_sched_tasks`, so a
    // two-sched-task C plan takes the single-executor sched-context path: the three
    // sched calls plus `nros_board_rtos_run_components`. The C twin of
    // `cpp_threadx_sched_tasks`.
    out.push((
        "c_threadx_sched_tasks",
        c_sched_task_plan("threadx"),
        Emitter::C,
    ));

    // issue 1283 — the two C shapes that had no golden, and were wrong. A
    // group-split plan emits the three sched calls (it used to emit none, and
    // every group ran at the default scheduling); callback groups with no
    // `[tiers]` call `run_components` (they used to call `run_sched_tasks` with one
    // synthesised sched task). The C twins of `cpp_native_group_split` and of the
    // C++ pack's single-executor rows.
    out.push((
        "c_native_group_split",
        group_split(c_sched_task_plan("linux")),
        Emitter::C,
    ));
    out.push((
        "c_native_groups_default_sched_task",
        c_default_sched_task_plan("linux"),
        Emitter::C,
    ));

    // issue 1604 — the C pack dropped the model's contract monitor rows; these
    // pin the C spelling of the region (file-scope rows + storage, an install
    // before the first node) on both executor shapes, and the C++ rows beside
    // them are the reference it mirrors.
    let monitored_pair = || {
        plan(
            "linux",
            vec![
                c_node("c_talker_pkg", "talker"),
                c_node("c_listener_pkg", "listener"),
            ],
        )
    };
    out.push(("c_native_monitors", monitored_pair(), Emitter::CMonitored));
    out.push((
        "c_native_sched_tasks_monitors",
        c_sched_task_plan("linux"),
        Emitter::CMonitored,
    ));
    out.push((
        "cpp_native_monitors",
        plan(
            "linux",
            vec![
                typed_node("talker_pkg", "talker"),
                typed_node("listener_pkg", "listener"),
            ],
        ),
        Emitter::CppMonitored,
    ));

    // phase-509 P2 (RFC-0108 D2) -- three nodes registered in REVERSE rank
    // order, each seeded with its rank before it is created, so the executor
    // dispatches them most urgent first. The C and C++ packs share the seed
    // (`declare_calls.jinja`).
    out.push((
        "c_native_ranked",
        plan(
            "linux",
            vec![
                c_node("c_slow_pkg", "slow"),
                c_node("c_mid_pkg", "mid"),
                c_node("c_fast_pkg", "fast"),
            ],
        ),
        Emitter::CRanked,
    ));
    // `fast` declares a callback group, so the row also shows a group's rank
    // seeded beside its node's (`nros_cpp_bind_group_rank`): today the node's.
    let mut fast = typed_node("fast_pkg", "fast");
    fast.callback_groups = vec!["ctrl".into()];
    out.push((
        "cpp_native_ranked",
        plan(
            "linux",
            vec![
                typed_node("slow_pkg", "slow"),
                typed_node("mid_pkg", "mid"),
                fast,
            ],
        ),
        Emitter::CppRanked,
    ));

    out.push((
        "rust_native_one",
        plan("linux", vec![node("talker_pkg", "talker", None)]),
        Emitter::Rust,
    ));

    // A bare node leaves every per-node list empty and takes the `None` arm of
    // the identity branch, so it exercises almost none of the per-node
    // rendering. This row carries params, remaps, a QoS override, a name and a
    // namespace across TWO nodes — including one that keeps its own identity,
    // so both arms appear in one golden. Quoting is the part that must stay in
    // Rust, so a value with a quote and a backslash is in here on purpose.
    let mut rich = node("talker_pkg", "talker", None);
    rich.name = Some("renamed_talker".into());
    rich.namespace = Some("/demo".into());
    rich.params = vec![
        ("rate_hz".into(), "10".into()),
        ("greeting".into(), "he said \"hi\" \\ bye".into()),
    ];
    rich.remaps = vec![("chatter".into(), "/demo/chatter".into())];
    rich.qos_overrides = vec![super::QoSOverrideSpec {
        topic: "/demo/chatter".into(),
        role: 1,
        policy: 2,
        value: 5,
    }];
    out.push((
        "rust_native_rich",
        plan("linux", vec![rich, node("listener_pkg", "listener", None)]),
        Emitter::Rust,
    ));

    // ------------------------------------------------------------------
    // The C++ rows above are one or two bare `configure`-shape nodes on the
    // single-executor path. That is a small fraction of `emit_cpp`: it reaches
    // neither `run_sched_tasks`, nor the sched-context wiring, nor three of the four
    // node shapes, nor the service trailer, nor the probe tail. The rows below
    // are the rest of the emitter, added BEFORE it moves onto a template —
    // a harness written afterwards can only confirm whatever the new code
    // happens to do.
    // ------------------------------------------------------------------

    // Per-node rendering: name + namespace override, params (one carrying a
    // quote AND a backslash, because quoting is the half that must stay in
    // Rust), a remap, and a QoS override — beside a node that keeps its own
    // identity, so both arms of every per-node branch appear in one golden.
    let mut cpp_rich = typed_node("talker_pkg", "talker");
    cpp_rich.name = Some("renamed_talker".into());
    cpp_rich.namespace = Some("/demo".into());
    cpp_rich.params = vec![
        ("rate_hz".into(), "10".into()),
        ("greeting".into(), "he said \"hi\" \\ bye".into()),
    ];
    cpp_rich.remaps = vec![("chatter".into(), "/demo/chatter".into())];
    cpp_rich.qos_overrides = vec![super::QoSOverrideSpec {
        topic: "/demo/chatter".into(),
        role: 1,
        policy: 2,
        value: 5,
    }];
    out.push((
        "cpp_native_rich",
        plan(
            "linux",
            vec![cpp_rich, typed_node("listener_pkg", "listener")],
        ),
        Emitter::Cpp,
    ));

    // All four node shapes in one TU, with each dedup loop given a repeat:
    // the same C package twice, the same Rust package twice, and two nodes
    // sharing one C++ header. The forward-declaration and include loops dedup
    // by PACKAGE and by HEADER while storage is per NODE, so a repeat must
    // emit one `extern` / one `#include` and still get its own slot.
    let mut dup_header = typed_node("talker_pkg", "talker2");
    dup_header.class_header = Some("talker_pkg/talker.hpp".into());
    // Issue 1456 — BOTH directions of the launch identity, in one golden, on
    // the shape that constructs its own node. `rcl_one` declares neither, so
    // its handle must read `nullptr, nullptr` and the component class's own
    // literal stands; `rcl_two` declares both, so the handle carries them and
    // outranks that literal. A golden with only the first is what let the
    // whole capability read as correct.
    let mut rcl_named = cpp_rclcpp_node("rclcpp_pkg", "rcl_two");
    rcl_named.name = Some("alpha".into());
    rcl_named.namespace = Some("/island".into());
    // Issue 1854 -- and both directions of the QoS override table on the same
    // shape: `rcl_one` bakes none (the 3-argument handle), `rcl_two` bakes one
    // (the table, then the 5-argument handle that hands it to the node).
    rcl_named.qos_overrides = vec![super::QoSOverrideSpec {
        topic: "/island/availability".into(),
        role: 1,
        policy: 6,
        value: 3,
    }];
    // Issue 2568 -- and both directions of a Rust node's launch params:
    // `rust_one` has none (`nullptr, 0`), `rust_two` has two, baked as the
    // flat array its install hands to `ctx.param`.
    let mut rust_params = cpp_rust_node("rust_pkg", "rust_two");
    rust_params.params = vec![
        ("speed".into(), "2.5".into()),
        ("frame_id".into(), "base_link".into()),
    ];
    // GitHub #7789 -- and both directions of a Rust node's QoS override
    // table: `rust_one` has none (`nullptr, 0`), `rust_two` one, baked as the
    // `static const` table its install hands to the node.
    rust_params.qos_overrides = vec![super::QoSOverrideSpec {
        topic: "/si/verified/heartbeat".into(),
        role: 1,
        policy: 4,
        value: 250,
    }];
    out.push((
        "cpp_native_shapes",
        plan(
            "linux",
            vec![
                typed_node("talker_pkg", "talker"),
                dup_header,
                cpp_c_node("c_pkg", "c_one"),
                cpp_c_node("c_pkg", "c_two"),
                cpp_rust_node("rust_pkg", "rust_one"),
                rust_params,
                cpp_rclcpp_node("rclcpp_pkg", "rcl_one"),
                rcl_named,
            ],
        ),
        Emitter::Cpp,
    ));

    // param-services closes a setup function with a block no other C++ row
    // emits, on BOTH paths — and on the sched-task path only sched task 0 gets
    // it, because it is a process fact. A managed node registers its own
    // lifecycle machine right after it is built, on its own sched task.
    let mut cpp_svc = plan("linux", vec![typed_node("talker_pkg", "talker")]);
    cpp_svc.param_services = true;
    cpp_svc.managed_nodes = vec![managed("talker", 2)];
    out.push(("cpp_native_services", cpp_svc, Emitter::Cpp));

    let mut cpp_sched_task_svc = cpp_sched_task_plan("linux");
    cpp_sched_task_svc.param_services = true;
    cpp_sched_task_svc.managed_nodes = vec![managed("telem", 1)];
    out.push((
        "cpp_native_sched_tasks_services",
        cpp_sched_task_svc,
        Emitter::Cpp,
    ));

    // `run_sched_tasks` is reached on native and on the three embedded boards that
    // declare it. ThreadX is deliberately absent here and present below: it
    // has no `run_sched_tasks`, so a sched-task ThreadX plan takes the single-executor
    // sched-context path instead, and that divergence is the thing worth
    // pinning.
    out.push((
        "cpp_native_sched_tasks",
        cpp_sched_task_plan("linux"),
        Emitter::Cpp,
    ));
    out.push((
        "cpp_zephyr_sched_tasks",
        cpp_sched_task_plan("zephyr"),
        Emitter::Cpp,
    ));
    // phase-509 P9b -- the C++ twin of `c_zephyr_levels_params`.
    let mut cpp_levels_params = cpp_sched_task_plan("zephyr");
    for (i, n) in cpp_levels_params.nodes.iter_mut().enumerate() {
        n.params = vec![("level_tag".into(), i.to_string())];
    }
    out.push(("cpp_zephyr_levels_params", cpp_levels_params, Emitter::Cpp));
    out.push((
        "cpp_nuttx_sched_tasks",
        cpp_sched_task_plan("nuttx"),
        Emitter::Cpp,
    ));
    out.push((
        "cpp_freertos_sched_tasks",
        cpp_sched_task_plan("freertos"),
        Emitter::Cpp,
    ));

    // ThreadX: sched tasks declared, `run_sched_tasks` unavailable — the sched-context
    // wiring (`nros_cpp_create_sched_context_from_policy`, `bind_node_name_sched`,
    // `bind_group_sched`) that no other row emits.
    out.push((
        "cpp_threadx_sched_tasks",
        cpp_sched_task_plan("threadx"),
        Emitter::Cpp,
    ));

    // RFC-0047 sub-node split: one node with callback groups on two sched tasks.
    // `run_sched_tasks` cannot express it (its per-sched-task setups construct whole
    // nodes), so the plan falls back to the sched-context path ON NATIVE —
    // the one row where a native sched-task plan does NOT take `run_sched_tasks`.
    out.push((
        "cpp_native_group_split",
        group_split(cpp_sched_task_plan("linux")),
        Emitter::Cpp,
    ));

    // The metadata probe: the same setup body with the recording tail, which
    // returns BEFORE the boot config and the board wrapper.
    out.push((
        "cpp_native_probe",
        plan("linux", vec![typed_node("talker_pkg", "talker")]),
        Emitter::CppProbe,
    ));

    // #0266 — `time_slice_us` has no C++ sched-task-ABI field, so the emitter
    // REFUSES rather than dropping a declared value. The harness records a
    // refusal as its golden, so this row pins the refusal itself.
    let mut ts = cpp_sched_task_plan("linux");
    if let Some(t) = ts.resolved_sched_tasks.as_mut() {
        t.sched_tasks[0].time_slice_us = Some(2_000);
    }
    out.push(("cpp_native_time_slice_refused", ts, Emitter::Cpp));

    // ---------------------------------------------------------------------
    // phase-432 W2.6 — the `nano_ros_node_register` path.
    //
    // These ten rows are the artifact that had NO golden at all, which is half
    // of why issue 1003 lived for three months: the six
    // `cmake/templates/*_entry_main*.cpp.in` were rendered by `configure_file`,
    // so what an image actually compiled existed only inside a build dir.
    //
    // The plan comes from `RegisteredNode::plan()` — the same synthesis the
    // `entry-node` verb runs — and renders through `Emitter::Cpp` because
    // `RegisteredNode::emit()` IS the C++ pack. That routing is
    // asserted in `registered_node`'s own tests rather than here, so a change
    // to it fails there loudly instead of silently re-recording bytes.
    //
    // Five boards x two languages: every boot shape (host / kernel / app) and
    // both component seams (the C++ class, the C factory/configure pair).
    for board in ["linux", "zephyr", "nuttx", "threadx", "freertos"] {
        let cpp_node = super::registered_node::RegisteredNode {
            board: board.into(),
            node_name: "talker".into(),
            pkg_sym: "talker_pkg".into(),
            language: Lang::Cpp,
            class: Some("talker_pkg::Talker".into()),
            header: Some("talker_pkg/Talker.hpp".into()),
            factory: false,
            shape: Some("configure".into()),
        };
        out.push((
            Box::leak(format!("node_register_{board}_cpp").into_boxed_str()),
            cpp_node.plan(),
            Emitter::Cpp,
        ));

        let c_node = super::registered_node::RegisteredNode {
            board: board.into(),
            node_name: "listener".into(),
            pkg_sym: "listener_pkg".into(),
            language: Lang::C,
            class: None,
            header: None,
            factory: false,
            shape: None,
        };
        out.push((
            Box::leak(format!("node_register_{board}_c").into_boxed_str()),
            c_node.plan(),
            Emitter::Cpp,
        ));
    }

    // The rclcpp shape — `@NROS_ENTRY_SHAPE_RCLCPP@` in the retired templates,
    // where BOTH arms sat in the TU behind a preprocessor branch. One board is
    // enough: the shape selects the component body, and the board selects the
    // boot wrapper, which the ten rows above already cover.
    let rclcpp = super::registered_node::RegisteredNode {
        board: "linux".into(),
        node_name: "talker".into(),
        pkg_sym: "talker_pkg".into(),
        language: Lang::Cpp,
        class: Some("talker_pkg::Talker".into()),
        header: Some("talker_pkg/Talker.hpp".into()),
        factory: false,
        shape: Some("rclcpp".into()),
    };
    out.push(("node_register_linux_rclcpp", rclcpp.plan(), Emitter::Cpp));

    // phase-521 W8 (b) -- the PX4 module entry: a two-sched-task bringup (one work
    // item per sched task, each on the queue its rank picks) and a plan with no
    // sched task table (one `default` work item holding every node).
    out.push(("px4_sched_tasks", cpp_sched_task_plan("px4"), Emitter::Px4));
    out.push((
        "px4_one",
        plan(
            "px4",
            vec![
                typed_node("talker_pkg", "talker"),
                typed_node("listener_pkg", "listener"),
            ],
        ),
        Emitter::Px4,
    ));

    out
}

fn render(p: &Plan, emitter: Emitter) -> Result<String, String> {
    match emitter {
        Emitter::Cpp => super::emit::emit_typed(Lang::Cpp, p),
        // A fixed, absolute-looking `out_path`: the probe bakes it into the TU
        // as a literal, so a real temp path would make the golden depend on
        // the machine that ran the test.
        Emitter::CppProbe => super::emit::emit_typed_probe(
            p,
            &super::emit::ProbeExport {
                package: "demo_bringup".into(),
                component: "talker".into(),
                executable: "talker".into(),
                language: Lang::Cpp,
                out_path: "/build/nros/metadata/talker.json".into(),
            },
        ),
        Emitter::C => super::emit::emit_typed(Lang::C, p),
        Emitter::CMonitored | Emitter::CppMonitored => {
            let (rows, ages) = golden_monitor_rows();
            let lang = if emitter == Emitter::CMonitored {
                Lang::C
            } else {
                Lang::Cpp
            };
            super::emit::emit_typed_monitored(lang, p, &rows, &ages)
        }
        Emitter::CRanked | Emitter::CppRanked => {
            let lang = if emitter == Emitter::CRanked {
                Lang::C
            } else {
                Lang::Cpp
            };
            super::emit::emit_typed_ranked_lowered(
                lang,
                p,
                &[],
                &[],
                None,
                &[],
                &super::emit::ModeSchedTask::default(),
                &golden_node_ranks(),
            )
            .map(|(src, _)| src)
        }
        Emitter::Px4 => super::px4::emit_px4(p, "nros_demo", &Default::default()),
        Emitter::Rust => super::emit_rust::emit(p),
    }
}

/// phase-509 P2 -- the ranks the *Ranked cases seed: `fast` most urgent.
fn golden_node_ranks() -> Vec<(String, u8)> {
    vec![
        ("/fast".to_string(), 0),
        ("/mid".to_string(), 1),
        ("/slow".to_string(), 2),
    ]
}

/// The contract monitor rows every *Monitored case renders with — one rate
/// row and one age row per node the monitored plans construct (`talker` /
/// `listener` single-executor, `ctrl` / `telem` sched-task), plus one row for a
/// node NO plan constructs, which the lowering must drop. The lowering slices
/// by node, so each plan keeps exactly its own.
fn golden_monitor_rows() -> (
    Vec<crate::orchestration::model_ingest::MonitorRow>,
    Vec<crate::orchestration::model_ingest::AgeRow>,
) {
    use crate::orchestration::model_ingest::{AgeRow, MonitorRow};
    let rate = |topic: &str, fqn: &str, hz_milli: u32, lat: u32| MonitorRow {
        topic: topic.into(),
        fqn: fqn.into(),
        min_rate_hz_milli: hz_milli,
        min_rate_tolerance_us: Some(2_000),
        min_rate_note: None,
        max_latency_ms: lat,
        route_trigger: String::new(),
        route_max_latency_ms: 0,
        route_deadline_ms: 0,
        reaction: String::new(),
        reaction_id: 0,
        mechanism: 0,
    };
    let age = |topic: &str, fqn: &str, ms: u32| AgeRow {
        topic: topic.into(),
        fqn: fqn.into(),
        max_latency_ms: 0,
        max_outage_ms: ms,
        discovery_allowance_ms: 0,
        deadline_ms: 0,
        detector: true,
    };
    (
        vec![
            rate("/chatter", "/talker/chatter", 10_000, 30),
            // phase10-B3 -- a route row: `/cmd` answers a take of `/setpoint`
            // within 8 ms.
            MonitorRow {
                route_trigger: "/setpoint".into(),
                route_max_latency_ms: 8,
                route_deadline_ms: 0,
                reaction: String::new(),
                reaction_id: 0,
                mechanism: 0,
                ..rate("/cmd", "/ctrl/cmd", 100_000, 5)
            },
            rate("/telemetry", "/telem/telemetry", 1_000, 0),
            rate("/elsewhere", "/not_in_this_image/elsewhere", 1_000, 0),
        ],
        vec![
            age("/chatter", "/listener/chatter", 150),
            age("/cmd", "/telem/cmd", 50),
        ],
    )
}

/// phase-462 W4c -- a mode's sched task deadline lowers onto the context each
/// shape names: the single sched-context executor by SCHED TASK INDEX through
/// `__nros_sc_ids`, a sched task executor at its default context 0 (only on the
/// moved sched task's table), with the switch budget on every mode.
#[test]
fn a_mode_sched_task_deadline_lowers_onto_each_executor_shape() {
    use super::emit::{ModeSchedTask, emit_typed_monitored_lowered};
    let (rows, ages) = golden_monitor_rows();
    let modes = vec![("tight".to_string(), rows.clone(), ages.clone())];
    let sched_task = ModeSchedTask {
        deadlines: nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines {
            sched_tasks: vec!["high".to_string()],
            deadlines: vec![vec![5_000], vec![2_000]],
            not_lowered: Vec::new(),
        },
        switch: vec![(50, "//enter_tight".to_string())],
    };
    let emit = |lang: Lang, p: &Plan| {
        emit_typed_monitored_lowered(lang, p, &rows, &ages, None, &modes, &sched_task)
            .expect("emit")
            .0
    };

    // The sched-context shape: one executor, the sched task's index translated.
    let sched = emit(Lang::C, &group_split(c_sched_task_plan("linux")));
    for want in [
        "static const nros_cpp_mode_deadline_t __nros_mode_deadlines_0[1] = {\n    { .sc = 0u, .deadline_us = 5000u },",
        "static const nros_cpp_mode_deadline_t __nros_mode_deadlines_1[1] = {\n    { .sc = 0u, .deadline_us = 2000u },",
        ".deadlines = __nros_mode_deadlines_1, .n_deadlines = 1u, .switch_budget_ms = 50u, .reaction = \"//enter_tight\" }",
        ".sc_ids = __nros_sc_ids,",
        "(NROS_CPP_MODE_TABLE_STORAGE + 1u * NROS_CPP_MODE_DEADLINE_STORAGE)",
    ] {
        assert!(sched.contains(want), "missing `{want}`:\n{sched}");
    }

    // The level shape: the image's one table carries the moved sched task's row,
    // at the shared context 0, and no second table exists (issue 2021).
    for (lang, p) in [
        (Lang::C, c_sched_task_plan("linux")),
        (Lang::Cpp, cpp_sched_task_plan("linux")),
    ] {
        let src = emit(lang, &p);
        // issue 2513: C writes designated rows, C++ positional ones (held by
        // static_asserts).
        let (row, tail) = if lang == Lang::C {
            (
                "{ .sc = 0u, .deadline_us = 5000u },",
                ".switch_budget_ms = 50u, .reaction = \"//enter_tight\" }",
            )
        } else {
            ("{ 0u, 5000u },", "50u, \"//enter_tight\" }")
        };
        assert!(
            src.contains(&format!(
                "nros_cpp_mode_deadline_t __nros_mode_deadlines_0[1] = {{\n    {row}"
            )),
            "{src}"
        );
        assert_eq!(src.matches("__nros_mode_deadlines_0[").count(), 1, "{src}");
        assert!(!src.contains(".sc_ids = __nros_sc_ids"), "{src}");
        assert!(src.contains(tail), "{src}");
    }

    // The negative control: no mode moves a deadline, so no row and no sc_ids.
    let none = emit_typed_monitored_lowered(
        Lang::C,
        &group_split(c_sched_task_plan("linux")),
        &rows,
        &ages,
        None,
        &modes,
        &ModeSchedTask::default(),
    )
    .expect("emit")
    .0;
    assert!(!none.contains("nros_cpp_mode_deadline_t"), "{none}");
    assert!(none.contains(".n_base_deadlines = 0u,"), "{none}");
}

/// Where the goldens live.
///
/// OUTSIDE `src/`, and every file carries a `.golden` suffix, because a golden
/// is data and must never be treated as source. `cargo fmt` walks the crate
/// and REFORMATTED `rust_native_one.rs` when these sat under `src/` with a
/// bare `.rs` extension — silently rewriting the very bytes this harness
/// exists to hold still. `check-cli-fmt` caught it; the suffix means no
/// formatter, linter or module scan can reach them again.
fn testdata_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/entry")
}

#[test]
fn every_emitter_matches_its_golden() {
    let dir = testdata_dir();
    let update = std::env::var_os("NROS_UPDATE_GOLDEN").is_some();
    if update {
        std::fs::create_dir_all(&dir).expect("create testdata dir");
    }

    let mut drift: Vec<String> = Vec::new();
    let mut checked = 0usize;

    for (name, p, lang) in cases() {
        // An emitter that REFUSES is a fact about the plan worth recording, so
        // an error is captured as the golden rather than failing the harness:
        // silently skipping it would let a refusal appear or vanish unnoticed.
        let got = match render(&p, lang) {
            Ok(s) => s,
            Err(e) => format!("EMITTER REFUSED: {e}\n"),
        };
        let path = dir.join(format!("{name}.{}.golden", lang.ext()));

        if update {
            std::fs::write(&path, &got).expect("write golden");
            continue;
        }

        let want = match std::fs::read_to_string(&path) {
            Ok(w) => w,
            Err(_) => {
                drift.push(format!(
                    "  {name}: no golden at {} — a case was added without \
recording what it emits",
                    path.display()
                ));
                continue;
            }
        };
        checked += 1;
        if got != want {
            let first = got
                .lines()
                .zip(want.lines())
                .enumerate()
                .find(|(_, (g, w))| g != w)
                .map(|(i, (g, w))| format!("line {}:\n    was:  {w}\n    now:  {g}", i + 1))
                .unwrap_or_else(|| {
                    format!(
                        "length {} -> {} (one is a prefix of the other)",
                        want.len(),
                        got.len()
                    )
                });
            drift.push(format!("  {name}: {first}"));
        }
    }

    assert!(
        drift.is_empty(),
        "generated entry source changed for {} case(s):\n{}\n\n\
         Every byte here reaches a compiler on a target. If the change is \
         intended, regenerate and READ the diff:\n\
         \x20   NROS_UPDATE_GOLDEN=1 cargo test -p nros-cli-core --lib \
codegen::entry::golden\n",
        drift.len(),
        drift.join("\n")
    );

    assert!(
        checked > 0 || update,
        "the golden harness compared NOTHING — it would pass whatever the \
emitters did"
    );
}

/// Does `src` CALL a runner whose name starts with `bare` — in any of the
/// suffixed spellings the C ABI and the C++ headers use?
///
/// A suffix is identifier-shaped (`_named`, `_ns`, `_named_ns`) or empty, and
/// what must follow it is the open paren, so a bare mention in a comment or a
/// banner line is not a call.
///
/// Issue 1442 — ONE predicate for both branches below. Enumerating the
/// spellings is what broke this test on issue 1434 and would have broken it
/// again here, so the second branch gets the first's fix rather than a second
/// copy of the same idea (CLAUDE.md's "one shared helper" rule).
fn calls_runner(src: &str, bare: &str) -> bool {
    src.split(bare).skip(1).any(|rest| {
        let suffix: &str = rest.split('(').next().unwrap_or("");
        rest.len() > suffix.len()
            && suffix
                .chars()
                .all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

/// Which executor branch a rendered entry took, read from what it CALLS —
/// not from the predicate, so a pack that re-derives the branch (or renders
/// half of one) is caught by its output.
fn branch_of(src: &str) -> super::ExecutorShape {
    use super::ExecutorShape;
    let sched = src.contains("nros_cpp_create_sched_context_from_policy(")
        && src.contains("nros_cpp_bind_node_name_sched(")
        && src.contains("nros_cpp_bind_group_sched(");
    let any_sched = src.contains("nros_cpp_create_sched_context_from_policy(");
    // Each runner is spelled several ways across the packs and boards, and
    // every one is the bare name plus an identifier-shaped suffix: native C's
    // `run_components` carries `_named` from its two-overload history, issue
    // 1434 added `_ns` to both C-ABI `run_components`, and issue 1442 added it
    // to all four `run_sched_tasks`. Neither branch may enumerate — the
    // `run_components` half already learned that (the list was two long and
    // reported "no recognisable branch" for all four of 1434's spellings, a
    // failure about this test's vocabulary rather than about the branch it
    // exists to check) and the `run_sched_tasks` half was still an exact
    // `contains("run_sched_tasks(")` that 1442 would have broken the same way.
    // phase-509 P9 -- the Zephyr runner spawns LEVELS (`run_levels`): the
    // same multi-thread branch under the levels name.
    let sched_tasks = calls_runner(src, "run_sched_tasks") || calls_runner(src, "run_levels");
    let components = calls_runner(src, "run_components");
    match (sched_tasks, sched, any_sched, components) {
        (true, false, false, false) => ExecutorShape::SchedTasks,
        (false, true, true, true) => ExecutorShape::SchedContexts,
        (false, false, false, true) => ExecutorShape::Single,
        _ => panic!(
            "entry took no recognisable branch (run_sched_tasks={sched_tasks}, full sched \
             block={sched}, any sched call={any_sched}, run_components={components}):\n{src}"
        ),
    }
}

/// issue 1283 — the SAME plan through BOTH packs takes the SAME branch, and
/// that branch is the plan's own `executor_shape()`.
///
/// Before the fix the packs disagreed on two of these four plans: C asked
/// `!sched_tasks.is_empty()` where C++ asked `!is_single_sched_task()` (so callback groups
/// with no `[tiers]` were `run_sched_tasks` in C, `run_components` in C++), and C
/// had no sched-context arm (so a group split was plain single-executor in C,
/// sched contexts in C++).
///
/// Boards: every family the C pack renders for. That includes ThreadX since
/// issue 1286. ThreadX has no `run_sched_tasks`, so its multi-sched-task row takes
/// sched contexts in both packs rather than `run_sched_tasks`.
#[test]
fn both_entry_packs_take_the_plans_executor_branch() {
    use super::ExecutorShape::{SchedContexts, SchedTasks, Single};
    let mut checked = 0usize;
    for board in ["linux", "zephyr", "nuttx", "freertos", "threadx"] {
        // Written out, not derived from `board_has_run_sched_tasks`: this test
        // checks that predicate too.
        let multi_sched_task = if board == "threadx" {
            SchedContexts
        } else {
            SchedTasks
        };
        let rows = [
            (
                "multi-sched_task",
                c_sched_task_plan(board),
                multi_sched_task,
            ),
            (
                "group split",
                group_split(c_sched_task_plan(board)),
                SchedContexts,
            ),
            (
                "groups, no [tiers]",
                c_default_sched_task_plan(board),
                Single,
            ),
            (
                "no sched tasks",
                plan(board, vec![c_node("c_talker_pkg", "talker")]),
                Single,
            ),
        ];
        for (what, p, want) in rows {
            assert_eq!(
                p.executor_shape(),
                want,
                "{board} / {what}: the plan's own predicate"
            );
            let c = super::emit::emit_typed(Lang::C, &p)
                .unwrap_or_else(|e| panic!("{board} / {what}: C pack refused: {e}"));
            let cpp = super::emit::emit_typed(Lang::Cpp, &p)
                .unwrap_or_else(|e| panic!("{board} / {what}: C++ pack refused: {e}"));
            assert_eq!(branch_of(&c), want, "{board} / {what}: C pack branch");
            assert_eq!(branch_of(&cpp), want, "{board} / {what}: C++ pack branch");
            checked += 1;
        }
    }
    assert_eq!(checked, 20, "every (board x plan) row must be compared");
}

/// The three sched-context calls, each of which can REFUSE (issue 1172: a full
/// table or an over-long name is an error, never a dropped binding).
const SCHED_CALLS: [&str; 3] = [
    "nros_cpp_create_sched_context_from_policy(",
    "nros_cpp_bind_node_name_sched(",
    "nros_cpp_bind_group_sched(",
];

/// Per call in [`SCHED_CALLS`]: how many times `src` makes it, and every site
/// whose result is NOT checked.
///
/// "Checked" is read structurally, not as a substring: the call's result is
/// captured (`nros_cpp_ret_t <v> = <call>(…`), and the very next line is
/// `if (<v> != NROS_CPP_RET_OK) return …<v>…;`. A bare call statement, a
/// captured-but-unread result, or a check on some other variable all fail.
fn sched_call_checks(src: &str) -> ([usize; 3], Vec<String>) {
    let mut seen = [0usize; 3];
    let mut unchecked = Vec::new();
    let lines: Vec<&str> = src.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let Some(k) = SCHED_CALLS.iter().position(|c| line.contains(c)) else {
            continue;
        };
        seen[k] += 1;
        let var = line
            .trim()
            .strip_prefix("nros_cpp_ret_t ")
            .and_then(|rest| rest.split_once(" = "))
            .filter(|(_, rhs)| rhs.starts_with(SCHED_CALLS[k]))
            .map(|(v, _)| v.to_string());
        // The returned expression must name `v` as a whole token: C spells it
        // `(int32_t)v`, C++ `static_cast<int32_t>(v)`.
        let ok = var.as_ref().is_some_and(|v| {
            lines.get(i + 1).is_some_and(|next| {
                next.trim()
                    .strip_prefix(&format!("if ({v} != NROS_CPP_RET_OK) return "))
                    .and_then(|ret| ret.strip_suffix(';'))
                    .is_some_and(|ret| {
                        ret.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .any(|tok| tok == v)
                    })
            })
        });
        if !ok {
            unchecked.push(format!("line {}: {}", i + 1, line.trim()));
        }
    }
    (seen, unchecked)
}

/// A sched-context entry fails CLOSED when a binding is refused — in BOTH
/// packs, on every board the C pack renders for.
///
/// issue 1283 left this open: both packs checked
/// `nros_cpp_create_sched_context_from_policy` but discarded the result of the two
/// `bind_*_sched` calls, so a full binding table still ran the group on the
/// default sched context, silently — issue 1172's class, one level up from
/// where 1172 fixed it. Plans: the group split (every board) and, on ThreadX,
/// the multi-sched-task plan, which takes the same branch because ThreadX has no
/// `run_sched_tasks`.
#[test]
fn both_entry_packs_check_every_sched_binding() {
    let mut rendered = 0usize;
    for board in ["linux", "zephyr", "nuttx", "freertos", "threadx"] {
        let mut plans = vec![("group split", group_split(c_sched_task_plan(board)))];
        if board == "threadx" {
            plans.push(("multi-sched_task", c_sched_task_plan(board)));
        }
        for (what, p) in plans {
            assert_eq!(
                p.executor_shape(),
                super::ExecutorShape::SchedContexts,
                "{board} / {what}: precondition — the sched-context branch"
            );
            for (pack, src) in [
                ("C", super::emit::emit_typed(Lang::C, &p)),
                ("C++", super::emit::emit_typed(Lang::Cpp, &p)),
            ] {
                let src =
                    src.unwrap_or_else(|e| panic!("{board} / {what}: {pack} pack refused: {e}"));
                let (seen, unchecked) = sched_call_checks(&src);
                for (k, call) in SCHED_CALLS.iter().enumerate() {
                    assert!(
                        seen[k] > 0,
                        "{board} / {what}: {pack} pack never calls `{call}…)`, so this \
                         test would pass vacuously:\n{src}"
                    );
                }
                assert!(
                    unchecked.is_empty(),
                    "{board} / {what}: {pack} pack ignores the result of a sched call — a \
                     refused binding would run on the default sched context silently \
                     (issues 1172/1283):\n  {}\n\n{src}",
                    unchecked.join("\n  ")
                );
                rendered += 1;
            }
        }
    }
    assert_eq!(
        rendered, 12,
        "every (board x plan x pack) render must be checked"
    );
}

// GitHub #7749.
/// A weakly-hard callback of a node the image builds bakes its miss window,
/// in both C and C++ entries, and the entry installs it on the executor
/// before that node exists, so the callback's registration binds the row. A
/// row of a node the image does not build is left out, and an image with no
/// weakly-hard callback emits nothing.
#[test]
fn a_miss_window_table_is_baked_and_installed_before_the_nodes() {
    use nros_orchestration_ir::miss_window::{MissTriggerRow, MissWindowRow};
    let rows = vec![
        MissWindowRow {
            callback: "/talker/tick".to_string(),
            node_fqn: "/talker".to_string(),
            trigger: MissTriggerRow::TimerPeriodUs(50_000),
            deadline_us: 10_000,
            in_window: Some((1, 4)),
            consecutive: Some(2),
        },
        MissWindowRow {
            callback: "/talker/scan_in".to_string(),
            node_fqn: "/talker".to_string(),
            trigger: MissTriggerRow::Topic("/scan".to_string()),
            deadline_us: 5_000,
            in_window: None,
            consecutive: Some(3),
        },
        MissWindowRow {
            callback: "/elsewhere/tick".to_string(),
            node_fqn: "/elsewhere".to_string(),
            trigger: MissTriggerRow::TimerPeriodUs(1_000),
            deadline_us: 1_000,
            in_window: Some((0, 8)),
            consecutive: None,
        },
    ];
    for lang in [Lang::C, Lang::Cpp] {
        let p = if lang == Lang::Cpp {
            plan("linux", vec![typed_node("talker_pkg", "talker")])
        } else {
            plan("linux", vec![c_node("c_talker_pkg", "talker")])
        };
        let emit = |rows: &[MissWindowRow]| {
            super::emit::emit_typed_image_companions_lowered(
                lang,
                &p,
                &[],
                &[],
                None,
                &[],
                &super::emit::ModeSchedTask::default(),
                &[],
                &[],
                &[],
                &[],
                rows,
            )
            .unwrap_or_else(|e| panic!("{lang:?}: {e}"))
            .0
        };
        let src = emit(&rows);
        let (timer, sub) = if lang == Lang::C {
            (
                r#"{ .callback = "/talker/tick", .topic = NULL, .timer_period_us = 50000u, .deadline_us = 10000u, .window_misses = 1u, .window_jobs = 4u, .consecutive = 2u, .has_consecutive = 1u },"#,
                r#"{ .callback = "/talker/scan_in", .topic = "/scan", .timer_period_us = 0u, .deadline_us = 5000u, .window_misses = 0u, .window_jobs = 0u, .consecutive = 3u, .has_consecutive = 1u },"#,
            )
        } else {
            (
                r#"{ "/talker/tick", nullptr, 50000u, 10000u, 1u, 4u, 2u, 1u },"#,
                r#"{ "/talker/scan_in", "/scan", 0u, 5000u, 0u, 0u, 3u, 1u },"#,
            )
        };
        assert!(
            src.contains("__nros_mw_rows[2] = {")
                && src.contains(timer)
                && src.contains(sub)
                && src.contains("NROS_CPP_MISS_WINDOW_ROW_STORAGE"),
            "{lang:?}: the two rows of the node this image builds are baked:\n{src}"
        );
        assert!(
            !src.contains("/elsewhere/tick"),
            "{lang:?}: a row of a node this image does not build is left out"
        );
        let table = src.find("__nros_mw_rows[2]").unwrap();
        let install = src
            .find("nros_cpp_install_miss_windows(")
            .unwrap_or_else(|| panic!("{lang:?}: installed:\n{src}"));
        let create = if lang == Lang::C {
            "nros_cpp_node_create"
        } else {
            "::rclcpp::create_node("
        };
        let node = src[install..]
            .find(create)
            .map(|i| install + i)
            .unwrap_or_else(|| panic!("{lang:?}: a node is created after it:\n{src}"));
        assert!(
            table < install && install < node,
            "{lang:?}: table, install, then the node"
        );

        let plain = emit(&[]);
        assert!(
            !plain.contains("miss_window") && !plain.contains("__nros_mw_"),
            "{lang:?}: no row, nothing emitted"
        );
    }
}

// GitHub #7582.
/// An image whose contract releases a reaction on a subscription's requested
/// deadline bakes the rows as one table, in both C and C++ entries, and
/// installs it with the reaction hook before the runner is called, so before
/// any subscription exists. An image with no such row emits nothing.
#[test]
fn a_qos_deadline_table_is_baked_and_installed_before_the_runner() {
    for lang in [Lang::C, Lang::Cpp] {
        let p = if lang == Lang::Cpp {
            plan("linux", vec![typed_node("talker_pkg", "talker")])
        } else {
            plan("linux", vec![c_node("c_talker_pkg", "talker")])
        };
        let rows = vec![(
            "/watch".to_string(),
            "/heartbeat".to_string(),
            "on_heartbeat_lost".to_string(),
            30_000u64,
            2u16,
        )];
        let (src, lowered) = super::emit::emit_typed_image_companions_lowered(
            lang,
            &p,
            &[],
            &[],
            None,
            &[],
            &super::emit::ModeSchedTask::default(),
            &[],
            &[],
            &[],
            &rows,
            &[],
        )
        .unwrap_or_else(|e| panic!("{lang:?}: {e}"));
        assert_eq!(lowered.qos_deadlines, rows, "{lang:?}");
        assert!(
            src.contains("__nros_qos_deadlines[1] = {")
                && src.contains(r#"{"/watch", "/heartbeat", "on_heartbeat_lost", 30000u, 2u},"#)
                && src.contains("NROS_CPP_QOS_DEADLINE_ROW_STORAGE"),
            "{lang:?}: the table is baked:\n{src}"
        );
        let table = src.find("__nros_qos_deadlines[1]").unwrap();
        let install = src
            .find("nros_cpp_install_qos_deadlines(")
            .unwrap_or_else(|| panic!("{lang:?}: installed:\n{src}"));
        let runner = src
            .rfind("run_components")
            .unwrap_or_else(|| panic!("{lang:?}: a runner call:\n{src}"));
        assert!(table < install, "{lang:?}: table before its install");
        assert!(
            install < runner,
            "{lang:?}: installed before the runner creates anything:\n{src}"
        );
        assert!(
            src[install..].contains("nros_app_reaction_hook, 0)"),
            "{lang:?}: the reaction hook is the fallback:\n{src}"
        );

        let (plain, _) = super::emit::emit_typed_image_companions_lowered(
            lang,
            &p,
            &[],
            &[],
            None,
            &[],
            &super::emit::ModeSchedTask::default(),
            &[],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
        assert!(
            !plain.contains("qos_deadline"),
            "{lang:?}: no row, nothing emitted"
        );
    }
}

// GitHub #7556.
/// An image whose contract carries topics as E2E companion frames bakes them
/// as one table, in both C and C++ entries, and installs it before the runner
/// is called, so before any subscription or publisher exists; a C++ entry
/// also refuses to compile without the safety capability. An image with no
/// such topic emits nothing.
#[test]
fn a_companion_table_is_baked_and_installed_before_the_runner() {
    for lang in [Lang::C, Lang::Cpp] {
        let p = if lang == Lang::Cpp {
            plan("linux", vec![typed_node("talker_pkg", "talker")])
        } else {
            plan("linux", vec![c_node("c_talker_pkg", "talker")])
        };
        let rows = vec![
            // GitHub #7556 follow-up -- each row states its plain level.
            ("/chatter".to_string(), 0x0101u16, 0u8),
            ("/planning/trajectory".to_string(), 0x0731u16, 1u8),
        ];
        let (src, lowered) = super::emit::emit_typed_image_companions_lowered(
            lang,
            &p,
            &[],
            &[],
            None,
            &[],
            &super::emit::ModeSchedTask::default(),
            &[],
            &[],
            &rows,
            &[],
            &[],
        )
        .unwrap_or_else(|e| panic!("{lang:?}: {e}"));
        assert_eq!(lowered.companions, rows, "{lang:?}");
        assert!(
            src.contains("#include <rclc/e2e_companion.h>")
                && src.contains("__nros_companion_topics[2] = {")
                && src.contains(r#"{"/chatter", 257u, 0u},"#)
                && src.contains(r#"{"/planning/trajectory", 1841u, 1u},"#),
            "{lang:?}: the table is baked:\n{src}"
        );
        assert!(
            src.contains("#if defined(__cplusplus) && !defined(NROS_SAFETY_E2E)"),
            "{lang:?}: a build without the capability is refused:\n{src}"
        );
        let table = src.find("__nros_companion_topics[2]").unwrap();
        let install = src
            .find("rclc_e2e_companion_set_table(")
            .unwrap_or_else(|| panic!("{lang:?}: installed:\n{src}"));
        let runner = src
            .rfind("run_components")
            .unwrap_or_else(|| panic!("{lang:?}: a runner call:\n{src}"));
        assert!(table < install, "{lang:?}: table before its install");
        assert!(
            install < runner,
            "{lang:?}: installed before the runner creates anything:\n{src}"
        );

        let (plain, none) = super::emit::emit_typed_image_companions_lowered(
            lang,
            &p,
            &[],
            &[],
            None,
            &[],
            &super::emit::ModeSchedTask::default(),
            &[],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
        assert!(none.companions.is_empty());
        assert!(
            !plain.contains("companion"),
            "{lang:?}: no companion topic, nothing emitted"
        );
    }
}

/// RFC-0109 D8/D9 (phase-514 W3) -- an image whose bringup ships
/// `rmw/zenoh.json5` bakes the lowered properties as one table, installs it
/// before the runner opens a session, and states no locator beside it.
#[test]
fn a_zenoh_rmw_file_bakes_its_session_properties_and_no_locator() {
    for lang in [Lang::C, Lang::Cpp] {
        let mut p = plan("linux", vec![c_node("c_talker_pkg", "talker")]);
        if lang == Lang::Cpp {
            p = plan("linux", vec![typed_node("talker_pkg", "talker")]);
        }
        p.session.locator = Some("tcp/127.0.0.1:7447".into());
        let props = vec![
            ("mode".to_string(), "client".to_string()),
            ("connect".to_string(), "tcp/10.0.0.1:7447".to_string()),
        ];
        let (src, lowered) = super::emit::emit_typed_image_lowered(
            lang,
            &p,
            &[],
            &[],
            None,
            &[],
            &super::emit::ModeSchedTask::default(),
            &[],
            &props,
        )
        .unwrap_or_else(|e| panic!("{lang:?}: {e}"));
        assert_eq!(lowered.session_properties, props, "{lang:?}");
        assert!(
            src.contains("__nros_session_properties[2] = {")
                && src.contains(r#"{"connect", "tcp/10.0.0.1:7447"},"#),
            "{lang:?}: the table is baked:\n{src}"
        );
        let install = src
            .find("nros_cpp_set_session_properties(")
            .unwrap_or_else(|| panic!("{lang:?}: installed:\n{src}"));
        let table = src.find("__nros_session_properties[2]").unwrap();
        assert!(table < install, "{lang:?}: table before its install");
        assert!(
            !src.contains("tcp/127.0.0.1:7447"),
            "{lang:?}: the file is the wiring, so no locator is baked:\n{src}"
        );

        let (plain, _) = super::emit::emit_typed_image_lowered(
            lang,
            &p,
            &[],
            &[],
            None,
            &[],
            &super::emit::ModeSchedTask::default(),
            &[],
            &[],
        )
        .unwrap();
        assert!(
            !plain.contains("session_propert"),
            "{lang:?}: no file, nothing emitted"
        );
        assert!(
            plain.contains("tcp/127.0.0.1:7447"),
            "{lang:?}: locator kept"
        );
    }
}

/// GitHub #6664 -- a node no sched task names is set up on the boot task, and
/// only there. Before, `lower_sched_tasks` placed nodes from the members
/// alone, so the node was in no setup and never registered.
#[test]
fn an_unbound_node_is_set_up_on_the_boot_sched_task() {
    let src = render(&with_unbound_node(c_sched_task_plan("linux")), Emitter::C).expect("emit");
    let setup = |i: usize| {
        let start = src
            .find(&format!(
                "__nros_entry_setup_sched_task_{i}_nodes(void* executor"
            ))
            .unwrap_or_else(|| panic!("no setup {i}:\n{src}"));
        let end = src[start..].find("\n}\n").map_or(src.len(), |e| start + e);
        &src[start..end]
    };
    assert!(
        setup(0).contains("nros_cpp_node_create(executor, \"aux\""),
        "the unbound node is created on the boot task `high`:\n{}",
        setup(0)
    );
    assert!(
        !setup(1).contains("\"aux\""),
        "and on no other task:\n{}",
        setup(1)
    );
    // The negative control: the plan without it sets up only its members.
    let plain = render(&c_sched_task_plan("linux"), Emitter::C).expect("emit");
    assert!(!plain.contains("\"aux\""));
}

/// GitHub #7056 -- the single-executor shape of a multi-sched-task plan names
/// its cause: the split node with each group's task, or the board without a
/// task runner. A plan that spawns its tasks has no cause and no warning.
#[test]
fn a_sched_contexts_plan_names_why_it_runs_on_one_executor() {
    use super::{ExecutorShape, SchedContextsCause};

    let split = group_split(cpp_sched_task_plan("linux")).executor_report();
    assert_eq!(split.shape, ExecutorShape::SchedContexts);
    let Some(SchedContextsCause::SplitNodes(nodes)) = &split.cause else {
        panic!("a split node is the cause: {split:?}");
    };
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node, "ctrl");
    assert_eq!(
        nodes[0].describe_bindings(),
        "`ctrl_grp` -> `high`, `telem_grp` -> `low`"
    );
    let w = split.warning().expect("a sched-contexts plan warns");
    assert!(w.contains("no task preempts another"), "{w}");
    assert!(w.contains("node `ctrl`"), "{w}");

    let no_runner = cpp_sched_task_plan("threadx").executor_report();
    assert_eq!(no_runner.shape, ExecutorShape::SchedContexts);
    assert_eq!(
        no_runner.cause,
        Some(SchedContextsCause::NoSchedTaskRunner {
            board: "threadx".to_string()
        })
    );
    assert!(no_runner.warning().unwrap().contains("board `threadx`"));

    let spawned = cpp_sched_task_plan("freertos").executor_report();
    assert_eq!(spawned.shape, ExecutorShape::SchedTasks);
    assert_eq!(spawned.cause, None);
    assert_eq!(spawned.warning(), None);
}

/// GitHub #7056: a multi-sched-task plan whose every node sits on one task
/// never runs on one executor in silence, on any board key. On a board with a
/// task runner the rendered C and C++ entries start one thread per task (they
/// call `run_sched_tasks` or `run_levels`) and the report carries no warning;
/// on a board without one, the report names that board and warns. The case
/// that went unseen was a FreeRTOS host image (`freertos-posix`) whose tasks
/// all ran on one executor, so P3 was never preempted; that key is pinned to
/// the spawning road by name as well as by the sweep.
#[test]
fn a_multi_task_plan_without_a_split_node_spawns_or_says_why_not_on_every_board() {
    use super::{ExecutorShape, SchedContextsCause};

    let mut spawning = Vec::new();
    for (board, _) in nros_entry_lower::BOARD_KEYS {
        for (lang, p) in [
            (Lang::C, c_sched_task_plan(board)),
            (Lang::Cpp, cpp_sched_task_plan(board)),
        ] {
            let what = format!("{board} / {lang:?}");
            let sched_tasks = p.resolved_sched_tasks.as_ref().expect("a sched-task plan");
            assert!(sched_tasks.sched_tasks.len() > 1, "{what}: two tasks");
            assert!(
                !sched_tasks.has_group_split_node(),
                "{what}: no node spans tasks"
            );
            let report = p.executor_report();
            match report.shape {
                ExecutorShape::SchedTasks => {
                    assert_eq!(report.cause, None, "{what}");
                    assert_eq!(report.warning(), None, "{what}");
                    let src = super::emit::emit_typed(lang, &p)
                        .unwrap_or_else(|e| panic!("{what}: the pack refused: {e}"));
                    assert_eq!(
                        branch_of(&src),
                        ExecutorShape::SchedTasks,
                        "{what}: the rendered entry starts one thread per task"
                    );
                    if lang == Lang::C {
                        spawning.push(*board);
                    }
                }
                ExecutorShape::SchedContexts => {
                    assert_eq!(
                        report.cause,
                        Some(SchedContextsCause::NoSchedTaskRunner {
                            board: board.to_string()
                        }),
                        "{what}: without a split node, only a missing runner explains one executor"
                    );
                    let w = report.warning().expect("one executor always warns");
                    assert!(w.contains(&format!("board `{board}`")), "{what}: {w}");
                }
                ExecutorShape::Single => panic!("{what}: a two-task plan took the single road"),
            }
        }
    }
    for board in ["linux", "zephyr", "nuttx", "freertos", "freertos-posix"] {
        assert!(
            spawning.contains(&board),
            "{board} has a task runner, so its plan must spawn: {spawning:?}"
        );
    }
}

/// GitHub #7061, the user's ruling of 2026-12-18: the single-executor shape
/// warns on an ordinary image and stops the build on a safety image, which no
/// `[lints]` table lowers, naming the node and each group's task. Under the
/// analysable profile (`[lints] "nros::analysable" = "deny"`) a split node
/// stops too, as `rt-profile-split-node`, and so does an image whose
/// `[lints]` table denies `rt-realization`. A plan that spawns its tasks is
/// never refused.
#[test]
fn a_sched_contexts_plan_stops_a_safety_image_and_warns_elsewhere() {
    use nros_diagnostic_codes::Level;

    let split = group_split(cpp_sched_task_plan("linux")).executor_report();
    assert_eq!(split.level(&[], false), Some(Level::Warn));
    assert_eq!(split.refusal(&[], false), None, "an ordinary image builds");

    let refusal = split
        .refusal(&[], true)
        .expect("a safety image stops on the split node");
    assert!(
        refusal.contains("error[NROS-0069] rt-profile-split-node"),
        "{refusal}"
    );
    assert!(
        refusal.contains("node `ctrl` (`ctrl_grp` -> `high`, `telem_grp` -> `low`)"),
        "{refusal}"
    );
    assert!(refusal.contains("no task preempts another"), "{refusal}");
    assert!(refusal.contains("supervises a deadline"), "{refusal}");
    assert!(
        refusal.contains("no `[lints]` table lowers it"),
        "{refusal}"
    );
    assert!(
        !refusal.contains("set it to"),
        "no lowering hint on a safety image: {refusal}"
    );
    assert_eq!(split.level(&[], true), Some(Level::Forbid));

    // The analysable profile, as `system.toml` writes it: the group's row
    // reaches the member through the same table the build reads.
    let analysable = nros_rt_driver::lint_table(
        &[("nros::analysable".to_string(), "deny".to_string())]
            .into_iter()
            .collect(),
        "system.toml",
    )
    .expect("a known group");
    assert_eq!(split.level(&analysable, false), Some(Level::Deny));
    let refusal = split
        .refusal(&analysable, false)
        .expect("the analysable profile stops a split node");
    assert!(
        refusal.contains("error[NROS-0069] rt-profile-split-node"),
        "{refusal}"
    );
    assert!(
        refusal.contains("denies the analysable profile"),
        "{refusal}"
    );
    assert!(
        refusal.contains("set `rt-profile-split-node = \"warn\"`"),
        "{refusal}"
    );
    let member_accepted = vec![
        ("rt-profile-split-node".to_string(), Level::Warn),
        ("rt-profile-interrupts".to_string(), Level::Deny),
    ];
    assert_eq!(
        split.refusal(&member_accepted, false),
        None,
        "the member's own row outranks the group"
    );

    let denied = vec![("rt-realization".to_string(), Level::Deny)];
    let refusal = split
        .refusal(&denied, false)
        .expect("a [lints] deny stops it too");
    assert!(
        refusal.contains("error[NROS-0026] rt-realization"),
        "{refusal}"
    );
    assert!(refusal.contains("`[lints]` table denies"), "{refusal}");
    assert!(refusal.contains("set it to \"warn\""), "{refusal}");

    let accepted = vec![("rt-realization".to_string(), Level::Warn)];
    assert!(
        split.refusal(&accepted, true).is_some(),
        "a safety image stops even when [lints] lowers rt-realization"
    );
    assert_eq!(
        split.refusal(&accepted, false),
        None,
        "elsewhere an explicit [lints] warn accepts it"
    );

    let spawned = cpp_sched_task_plan("freertos").executor_report();
    assert_eq!(spawned.level(&[], true), None);
    assert_eq!(spawned.refusal(&denied, true), None);
    assert_eq!(spawned.refusal(&analysable, true), None);
}

/// The model's sha256 the real-time levels record is the file's own, so a
/// consumer hashing the model it was given compares like with like
/// (GitHub #7587).
#[test]
fn the_levels_model_hash_is_the_files_sha256() {
    let dir = std::env::temp_dir().join(format!("nros-model-sha-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let model = dir.join("model.yaml");
    std::fs::write(&model, "abc").unwrap();
    assert_eq!(
        super::model_sha256(&model).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let e = super::model_sha256(&dir.join("absent.yaml")).unwrap_err();
    assert!(e.contains("reading the model"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}
