//! The C++ pack's behavioural tests — `emit_cpp.rs`'s, moved here when
//! phase-494 W4 deleted that emitter. Every body is unchanged: each renders a
//! plan through the C++ pack, now via the generic renderer, and asserts on
//! the TU. The shims below are the old entry points' names.

use super::*;
use crate::codegen::entry::{Lang, Plan, PlanNode};
use nros_entry_lower::BootShape;
use std::path::PathBuf;

/// `emit_cpp::emit_typed`, which is now the generic renderer asked for C++.
fn emit_typed(plan: &Plan) -> Result<String, String> {
    super::emit_typed(Lang::Cpp, plan)
}

/// `emit_cpp::emit_typed_monitored`.
fn emit_typed_monitored(
    plan: &Plan,
    monitors: &[crate::orchestration::model_ingest::MonitorRow],
    ages: &[crate::orchestration::model_ingest::AgeRow],
) -> Result<String, String> {
    super::emit_typed_monitored(Lang::Cpp, plan, monitors, ages)
}

/// `emit_cpp::boot_shape` — the family's one derivation, read directly.
fn boot_shape(board: &str) -> BootShape {
    nros_entry_lower::board_family(board)
        .expect("a known board key")
        .boot_shape()
}

fn fixture_plan(nodes: &[(&str, &str)]) -> Plan {
    Plan {
        board: "linux".into(),
        nodes: nodes
            .iter()
            .map(|(pkg, exec)| PlanNode {
                pkg: (*pkg).into(),
                exec: (*exec).into(),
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
                group_tasks: std::collections::BTreeMap::new(),
                stack_bytes: None,
            })
            .collect(),
        depfile_paths: Vec::new(),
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

/// Typed-emit fixture: each tuple is `(pkg, exec, name, class, header)`.
/// Defaults to the `configure(Node&)` shape (240.x); use
/// [`fixture_plan_rclcpp`] for the construct-with-handle shape.
fn fixture_plan_typed(nodes: &[(&str, &str, &str, &str, &str)]) -> Plan {
    Plan {
        board: "linux".into(),
        nodes: nodes
            .iter()
            .map(|(pkg, exec, name, class, header)| PlanNode {
                pkg: (*pkg).into(),
                exec: (*exec).into(),
                name: Some((*name).into()),
                namespace: None,
                class_name: Some((*class).into()),
                class_header: Some((*header).into()),
                class_factory: false,
                lang: Some(Lang::Cpp),
                shape: Some("configure".into()),
                qos_overrides: Vec::new(),
                params: Vec::new(),
                remaps: Vec::new(),
                callback_groups: Vec::new(),
                sched_context: None,
                group_tasks: std::collections::BTreeMap::new(),
                stack_bytes: None,
            })
            .collect(),
        depfile_paths: Vec::new(),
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

/// Phase 242.4 — rclcpp-shape typed fixture: same tuple as
/// [`fixture_plan_typed`] but `shape == "rclcpp"` (construct-with-handle).
fn fixture_plan_rclcpp(nodes: &[(&str, &str, &str, &str, &str)]) -> Plan {
    let mut plan = fixture_plan_typed(nodes);
    for n in &mut plan.nodes {
        n.shape = Some("rclcpp".into());
    }
    plan
}

/// phase-308 W1 — the probe is the SAME TU an entry would be, minus the
/// board and plus a dump. That is the point: the per-node construction and
/// `configure` calls come from one emitter, so the entity count a probe
/// records cannot drift from what the real entry registers.
#[test]
fn metadata_probe_reuses_the_setup_body_and_swaps_the_tail() {
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let export = ProbeExport {
        package: "talker_pkg".into(),
        component: "talker".into(),
        executable: "talker".into(),
        language: Lang::Cpp,
        out_path: "/ws/src/talker_pkg/metadata/talker.json".into(),
    };
    let src = emit_typed_probe(&plan, &export).expect("probe emit ok");

    // Same setup body as the entry: header, construction, configure.
    assert!(src.contains("#include \"talker_pkg/Talker.hpp\""), "{src}");
    assert!(src.contains("__nros_entry_setup"), "{src}");
    assert!(src.contains(".configure("), "{src}");

    // Probe tail: dump, with the identity the sidecar is stamped with.
    assert!(
        src.contains("nros_cpp_metadata_dump(\"talker_pkg\", \"talker\", \"talker\", \"cpp\""),
        "{src}"
    );
    assert!(
        src.contains("/ws/src/talker_pkg/metadata/talker.json"),
        "{src}"
    );
    // Explicit registration is what pulls the backend object out of the
    // static archive; with no reference the linker omits it entirely.
    assert!(src.contains("nros_rmw_metadata_register()"), "{src}");

    // NOT an entry: no board CALL, no spin, no boot-config blob. Match the
    // call form — the generated file's header comment mentions
    // `Board::run_components` prose, which a bare substring test flags.
    assert!(
        !src.contains("::run_components("),
        "probe must not spin:\n{src}"
    );
    assert!(!src.contains("NROS_BOOT_CONFIG"), "{src}");
    assert!(
        !src.contains("run_sched_tasks"),
        "probe records every sched task:\n{src}"
    );
}

#[test]
fn typed_emit_includes_headers_constructs_and_runs_components() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let src = emit_typed(&plan).expect("typed emit ok");
    // headers included (including boot_config.h for the node-name blob)
    assert!(src.contains("#include <rclc/detail/boot_config.h>"));
    assert!(src.contains("#include \"talker_pkg/Talker.hpp\""));
    assert!(src.contains("#include \"listener_pkg/Listener.hpp\""));
    assert!(src.contains("#include <rclcpp/detail/component.hpp>"));
    // static component + node storage
    assert!(src.contains("static ::rclcpp::Node __nros_node_0;"));
    assert!(src.contains("static ::talker_pkg::Talker __nros_comp_0;"));
    assert!(src.contains("static ::listener_pkg::Listener __nros_comp_1;"));
    // setup constructs the node + configures the component
    assert!(src.contains("::rclcpp::create_node(__nros_node_0, \"talker\", \"/\")"));
    assert!(src.contains("__nros_comp_0.configure(__nros_node_0)"));
    assert!(src.contains("__nros_comp_1.configure(__nros_node_1)"));
    // routes to the real executor via the named overload (phase 266)
    assert!(src.contains(
        "::rclcpp::board::LinuxBoard::run_components(nros_boot_config_node_name(&NROS_BOOT_CONFIG), nros_boot_config_namespace(&NROS_BOOT_CONFIG), &__nros_entry_setup)"
    ));
    assert!(!src.contains("__nros_component_"));
    assert!(!src.contains("NodeContext"));
    // configure shape: no construct-with-handle artifacts.
    assert!(!src.contains("global_handle()"));
    assert!(!src.contains("__nros_comp_buf_"));
    // multi-node: boot config must be all-unset (no single node name baked)
    assert!(src.contains(".set_flags  = 0,"));
    assert!(!src.contains("NROS_BOOT_SET_NODE_NAME"));
}

// Issue 1971 (RFC-0107 step 1) — launch `<remap>` rules bake as ONE flash
// table, installed in the entry point before the runner (rclcpp ctors register
// entities immediately, so the table must be in place before any setup).
#[test]
fn typed_emit_remaps_are_one_flash_table() {
    let mut plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    plan.nodes[0].remaps = vec![("chatter".into(), "chatter_remapped".into())];
    let src = emit_typed(&plan).expect("typed emit ok");
    assert!(
        src.contains("{\"talker\", \"/\", \"chatter\", \"chatter_remapped\"},"),
        "expected the table row; src:\n{src}"
    );
    assert!(!src.contains("nros_cpp_declare_remap"));
    assert_launch_table_installed_before_the_runner(&src, "run_components");
}

#[test]
fn typed_emit_sched_task_remaps_are_installed_before_every_sched_task_setup() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.nodes[0].remaps = vec![("a".into(), "/x".into())];
    plan.nodes[1].remaps = vec![("b".into(), "/y".into())];
    let src = emit_typed(&plan).expect("typed cpp sched task emit ok");
    assert!(
        src.contains("__nros_launch_remaps[2]"),
        "one table for both sched tasks; src:\n{src}"
    );
    assert!(!src.contains("nros_cpp_declare_remap"));
    // phase-509 P10 -- the native sched task runner is its levels runner.
    assert_launch_table_installed_before_the_runner(&src, "run_levels");
}

#[test]
fn typed_emit_no_remaps_no_declare_calls() {
    // Guard: remap-free plans produce byte-identical output.
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let src = emit_typed(&plan).expect("typed emit ok");
    assert!(!src.contains("nros_cpp_declare_remap"));
    assert!(!src.contains("__nros_launch_remaps"));
}

/// Issue 1971 -- the launch remap table is installed in the entry point,
/// before the runner, so before the runner calls any (sched task) setup.
fn assert_launch_table_installed_before_the_runner(src: &str, runner: &str) {
    let install_at = src
        .find("nros_cpp_set_launch_remaps(__nros_launch_remaps")
        .unwrap_or_else(|| panic!("expected the launch table install; src:\n{src}"));
    let table_at = src
        .find("static const nros_cpp_launch_remap_t __nros_launch_remaps[")
        .expect("the launch table is emitted");
    assert!(table_at < install_at, "the table precedes its install");
    let runner_at = src[install_at..]
        .find(runner)
        .unwrap_or_else(|| panic!("expected `{runner}` after the install; src:\n{src}"));
    assert!(runner_at > 0);
    // Every setup is a function DEFINED above and CALLED by the runner; none
    // is called directly from the entry point ahead of the install.
    let entry_at = src[..install_at].rfind("main(").expect("an entry point");
    assert!(
        !src[entry_at..install_at].contains("__nros_entry_setup"),
        "nothing runs a setup before the install; src:\n{src}"
    );
    assert!(src.contains("if (lrc != NROS_CPP_RET_OK) return (int)lrc;"));
}

/// Phase 211.H (issue 0052) — a configure-shape node carrying qos_overrides
/// emits the static `nros_cpp_qos_override_t[]` table + a `set_qos_overrides`
/// call BEFORE `configure`, with the role/policy/value mapped to C-ABI codes.
#[test]
fn typed_emit_bakes_qos_overrides_before_configure() {
    let mut plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    // Built through the shared lowering, so the test cannot assert codes
    // the real bake would never produce.
    plan.nodes[0].qos_overrides = nros_orchestration_ir::qos_override::lower_all([
        (
            "qos_overrides./chatter.publisher.reliability",
            "best_effort",
        ),
        (
            "qos_overrides./chatter.subscription.durability",
            "transient_local",
        ),
    ])
    .expect("fixture overrides lower");
    let src = emit_typed(&plan).expect("typed emit ok");

    // Static table with the two overrides, C-ABI codes:
    //   publisher(0)/reliability(0)/best_effort(0); subscription(1)/durability(1)/transient_local(1)
    assert!(src.contains("static const ::nros_cpp_qos_override_t __nros_qos_0[] = {"));
    assert!(src.contains("{ \"/chatter\", 0, 0, 0 }"));
    assert!(src.contains("{ \"/chatter\", 1, 1, 1 }"));
    // Installed on the node, and BEFORE configure.
    assert!(src.contains("__nros_node_0.set_qos_overrides(__nros_qos_0, 2)"));
    let set_at = src.find("set_qos_overrides").unwrap();
    let cfg_at = src.find("__nros_comp_0.configure(__nros_node_0)").unwrap();
    assert!(set_at < cfg_at, "set_qos_overrides must precede configure");
}

/// A node with no qos_overrides emits no table / set call.
#[test]
fn typed_emit_no_qos_overrides_no_table() {
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let src = emit_typed(&plan).expect("typed emit ok");
    assert!(!src.contains("nros_cpp_qos_override_t __nros_qos_"));
    assert!(!src.contains("set_qos_overrides"));
}

/// Issue 1854 -- an `rclcpp`-shape node's override table reaches its handle.
///
/// The arm constructs no node of its own (the component does, in its
/// constructor), so before this the table was lowered, carried on the plan and
/// rendered nowhere: an rclcpp-shape image ran the code's QoS whatever the
/// launch or the contract stated. The overrides here are the two the island's
/// contract once produced for `mrm_handler` (a liveliness kind and a lease),
/// lowered by the shared lowering so the codes are the real bake's.
#[test]
fn typed_emit_rclcpp_shape_hands_its_qos_overrides_to_the_handle() {
    let mut plan = fixture_plan_typed(&[(
        "handler_pkg",
        "handler",
        "handler",
        "handler_pkg::Handler",
        "handler_pkg/Handler.hpp",
    )]);
    plan.nodes[0].shape = Some("rclcpp".into());
    plan.nodes[0].qos_overrides = nros_orchestration_ir::qos_override::lower_all([
        (
            "qos_overrides./system/availability.subscription.liveliness",
            "manual_by_topic",
        ),
        (
            "qos_overrides./system/availability.subscription.liveliness_lease_duration",
            // Nanoseconds, rclcpp's unit (issue 1855); baked as 500 ms.
            "500000000",
        ),
    ])
    .expect("fixture overrides lower");
    // The liveliness KIND's code is the shared lowering's to choose (it names
    // `nros_rmw`'s variant), so it is read back rather than restated.
    let manual = plan.nodes[0]
        .qos_overrides
        .iter()
        .find(|o| o.policy == 6)
        .expect("the liveliness row lowered")
        .value;
    let src = emit_typed(&plan).expect("typed emit ok");

    // subscription(1) / liveliness(6) / manual_by_topic; lease(7) = 500 ms.
    assert!(
        src.contains("static const ::nros_cpp_qos_override_t __nros_qos_0[] = {"),
        "{src}"
    );
    assert!(
        src.contains(&format!("{{ \"/system/availability\", 1, 6, {manual} }}")),
        "{src}"
    );
    assert!(
        src.contains("{ \"/system/availability\", 1, 7, 500 }"),
        "{src}"
    );
    // The 5-argument handle, carrying the table and its length ...
    assert!(src.contains(", __nros_qos_0, 2);"), "{src}");
    // ... declared before the handle that names it, which is before the
    // component's construction (where its entities are created).
    let table_at = src.find("__nros_qos_0[] = {").unwrap();
    let handle_at = src.find("::rclcpp::NodeHandle __h(").unwrap();
    let ctor_at = src
        .find("__nros_comp_0 = ::rclcpp::detail::construct_component<")
        .unwrap();
    assert!(table_at < handle_at && handle_at < ctor_at, "{src}");
    // No `configure`-shape call leaks into this arm.
    assert!(!src.contains("set_qos_overrides"), "{src}");
}

/// Issue 1854 -- without overrides the `rclcpp` arm keeps the 3-argument
/// handle, so an entry that bakes none is byte-identical to before.
#[test]
fn typed_emit_rclcpp_shape_without_overrides_keeps_the_three_argument_handle() {
    let mut plan = fixture_plan_typed(&[(
        "handler_pkg",
        "handler",
        "handler",
        "handler_pkg::Handler",
        "handler_pkg/Handler.hpp",
    )]);
    plan.nodes[0].shape = Some("rclcpp".into());
    let src = emit_typed(&plan).expect("typed emit ok");
    assert!(src.contains("::rclcpp::NodeHandle __h("), "{src}");
    // issue 2513: the layout check names the struct in every entry; no TABLE.
    assert!(
        !src.contains("nros_cpp_qos_override_t __nros_qos_"),
        "{src}"
    );
    assert!(!src.contains("__nros_qos_"), "{src}");
}

// GitHub #7789.
/// A `rust` component's install seam carries the node's QoS override table:
/// the C++ entry bakes the same `static const nros_cpp_qos_override_t[]` the
/// other kinds get and passes it, so the node runs with the plan's QoS rather
/// than the code's. Asserted on the table AND on the call: either half alone
/// is the defect (once a refusal, before that a silent drop).
#[test]
fn typed_emit_hands_a_rust_component_its_qos_overrides() {
    let mut plan = fixture_plan_typed(&[(
        "rust_pkg",
        "talker",
        "talker",
        "rust_pkg::Talker",
        "rust_pkg/Talker.hpp",
    )]);
    plan.nodes[0].lang = Some(Lang::Rust);
    plan.nodes[0].qos_overrides = nros_orchestration_ir::qos_override::lower_all([
        ("qos_overrides./hb.subscription.deadline", "250000000"),
        ("qos_overrides./hb.subscription.depth", "1"),
    ])
    .expect("fixture overrides lower");
    let src = emit_typed(&plan).expect("a rust node with overrides renders");
    assert!(
        src.contains("static const ::nros_cpp_qos_override_t __nros_qos_0[] = {"),
        "the override table must be baked;\n{src}"
    );
    let codes: Vec<_> = plan.nodes[0]
        .qos_overrides
        .iter()
        .map(|q| {
            format!(
                "{{ \"{}\", {}, {}, {} }},",
                q.topic, q.role, q.policy, q.value
            )
        })
        .collect();
    for row in &codes {
        assert!(src.contains(row.as_str()), "row `{row}` missing;\n{src}");
    }
    assert!(
        src.contains(
            "__nros_component_rust_pkg_install(nullptr, __rexec, nullptr, nullptr, 0, \"talker\", nullptr, nullptr, 0, __nros_qos_0, 2);"
        ),
        "the install must receive the table;\n{src}"
    );
    let table_at = src.find("__nros_qos_0[] = {").unwrap();
    let call_at = src
        .find("__nros_component_rust_pkg_install(nullptr")
        .unwrap();
    assert!(table_at < call_at, "the table must precede the install");

    // The same node without overrides passes none, and bakes no table.
    plan.nodes[0].qos_overrides.clear();
    let src = emit_typed(&plan).expect("a rust node without overrides renders");
    assert!(!src.contains("__nros_qos_"), "{src}");
    assert!(
        src.contains(
            "__nros_component_rust_pkg_install(nullptr, __rexec, nullptr, nullptr, 0, \"talker\", nullptr, nullptr, 0, nullptr, 0);"
        ),
        "{src}"
    );
}

#[test]
fn typed_emit_rclcpp_shape_constructs_with_handle() {
    // Phase 242.4 (RFC-0044) — an rclcpp-shape component OWNS its node: the
    // entry placement-news it with the executor handle *after* init, then
    // checks ok(); there is no separate `create_node` / `configure`.
    let plan = fixture_plan_rclcpp(&[(
        "ctrl_pkg",
        "controller",
        "controller",
        "ctrl_pkg::Controller",
        "ctrl_pkg/Controller.hpp",
    )]);
    let src = emit_typed(&plan).expect("rclcpp emit ok");
    // construct-with-handle headers + arena slot.
    //
    // phase-427 W4 — this asserted `#include <nros/component_node.hpp>`
    // until the merge deleted that header. The assertion had to MOVE
    // rather than go: it exists to prove the rclcpp-shape branch emits the
    // placement-new header the arena slot needs, and a test that keeps
    // asserting a string the template still emits over a file that no
    // longer exists stays GREEN while every generated entry fails to
    // compile. Both directions are pinned here.
    assert!(src.contains("#include <new> // placement-new into the component arena slot"));
    assert!(src.contains("#include <rclcpp/rclcpp.hpp>"));
    assert!(!src.contains("#include <nros/"));
    assert!(
        !src.contains("component_node.hpp"),
        "the rclcpp entry must not include the DELETED component_node.hpp"
    );
    assert!(src.contains("#include \"ctrl_pkg/Controller.hpp\""));
    assert!(src.contains(
        "alignas(::ctrl_pkg::Controller) static unsigned char __nros_comp_buf_0[sizeof(::ctrl_pkg::Controller)];"
    ));
    assert!(src.contains("static ::ctrl_pkg::Controller* __nros_comp_0 = nullptr;"));
    // setup: handle → placement-new → ok() check naming the node.
    //
    // Issue 1456 — the handle carries the LAUNCH-DECLARED identity. This
    // fixture's node declares a name (`"controller"`) and no namespace, so
    // the second slot is that name and the third is `nullptr`. The
    // negative direction — a node declaring neither, whose class literal
    // must stand — is `typed_emit_rclcpp_undeclared_identity_is_nullptr`
    // below, and both are in the `cpp_native_shapes` golden.
    assert!(
        src.contains(
            "::rclcpp::NodeHandle __h(::rclcpp::global_handle(), \"controller\", nullptr);"
        )
    );
    assert!(src.contains("__nros_comp_0 = ::rclcpp::detail::construct_component< ::ctrl_pkg::Controller>(__nros_comp_buf_0, __h);"));
    assert!(src.contains("if (!__nros_comp_0->ok()) {"));
    assert!(src.contains("report_component_failure(\"controller\""));
    // The rclcpp shape does NOT default-construct a Node or call configure.
    assert!(!src.contains("static ::rclcpp::Node __nros_node_0;"));
    assert!(!src.contains("__nros_comp_0.configure"));
    assert!(!src.contains("create_node(__nros_node_0"));
    // still routes to the real executor via the named overload (phase 266)
    assert!(src.contains(
        "::rclcpp::board::LinuxBoard::run_components(nros_boot_config_node_name(&NROS_BOOT_CONFIG), nros_boot_config_namespace(&NROS_BOOT_CONFIG), &__nros_entry_setup)"
    ));
}

/// Issue 1456 — the launch identity reaches an `rclcpp`-shape component
/// through its `NodeHandle`, and BOTH directions are load-bearing.
///
/// Measured before the fix, on a real bus (zenoh router, `ros2 node list
/// --no-daemon`), for a plan declaring `name="alpha" namespace="/island"`:
/// the component answered `/rclcpp_class_name` — the literal its class
/// writes — and its relative topics resolved at the ROOT, beside a
/// `configure`-shape node in the SAME image answering `/island/beta`.
///
/// The negative direction matters just as much and is the one a resolved
/// view would get wrong: a node the launch file gives no `name=` must keep
/// its class's literal, so the handle must read `nullptr` there — NOT the
/// `exec` that `n.name`'s resolution falls back to, and never `""`.
#[test]
fn typed_emit_rclcpp_launch_identity_rides_the_handle() {
    let mut plan = fixture_plan_rclcpp(&[(
        "ctrl_pkg",
        "controller",
        "controller",
        "ctrl_pkg::Controller",
        "ctrl_pkg/Controller.hpp",
    )]);
    plan.nodes[0].name = Some("alpha".into());
    plan.nodes[0].namespace = Some("/island".into());
    let src = emit_typed(&plan).expect("rclcpp emit ok");
    assert!(
        src.contains(
            "::rclcpp::NodeHandle __h(::rclcpp::global_handle(), \"alpha\", \"/island\");"
        ),
        "a launch-declared name and namespace must reach the component's handle;\n{src}"
    );
}

#[test]
fn typed_emit_rclcpp_undeclared_identity_is_nullptr() {
    let mut plan = fixture_plan_rclcpp(&[(
        "ctrl_pkg",
        "controller",
        "controller",
        "ctrl_pkg::Controller",
        "ctrl_pkg/Controller.hpp",
    )]);
    plan.nodes[0].name = None;
    plan.nodes[0].namespace = None;
    let src = emit_typed(&plan).expect("rclcpp emit ok");
    assert!(
        src.contains("::rclcpp::NodeHandle __h(::rclcpp::global_handle(), nullptr, nullptr);"),
        "a node the launch file did not name must hand its component NO identity, so \
         the class's own literal stands;\n{src}"
    );
    assert!(
        !src.contains("__h(::rclcpp::global_handle(), \"controller\""),
        "`controller` is the EXEC, not a declared name — passing it would silently \
         outrank the component class's literal for every node in every launch file \
         that omits `name=`"
    );
    // Narrowed to the handle LINE: the boot-config blob legitimately holds
    // `""` for an unset locator/rmw, so a whole-TU search for it proves
    // nothing.
    let handle_line = src
        .lines()
        .find(|l| l.contains("::rclcpp::NodeHandle __h("))
        .expect("the rclcpp arm emits a handle");
    assert!(
        !handle_line.contains("\"\""),
        "an empty string must never reach the handle: it is `unset` at this edge, \
         and a node named `\"\"` is not a node; got: {handle_line}"
    );
}

/// Issue 1456, the other half of the negative direction — a launch file
/// that writes `name=""` / `namespace=""` says "unset", not "a node with
/// the empty name". The resolution is in the EMITTER (`filter`), so it
/// needs its own row: the `None` case above would pass with a `map`.
#[test]
fn typed_emit_rclcpp_empty_launch_identity_is_unset() {
    let mut plan = fixture_plan_rclcpp(&[(
        "ctrl_pkg",
        "controller",
        "controller",
        "ctrl_pkg::Controller",
        "ctrl_pkg/Controller.hpp",
    )]);
    plan.nodes[0].name = Some(String::new());
    plan.nodes[0].namespace = Some(String::new());
    let src = emit_typed(&plan).expect("rclcpp emit ok");
    assert!(
        src.contains("::rclcpp::NodeHandle __h(::rclcpp::global_handle(), nullptr, nullptr);"),
        "an empty declared name or namespace is `unset`, so the handle carries \
         nothing and the component class's literal stands;\n{src}"
    );
}

/// Issue 1456 — the SCHED-TASK arm builds its handle from the sched task's executor,
/// and it needs the identity for the same reason the single-executor arm
/// does. One `if` in the template selects the executor expression, so a
/// fix applied to one arm and not the other is exactly the shape this
/// pins shut.
#[test]
fn typed_emit_rclcpp_launch_identity_reaches_the_sched_task_arm() {
    // The node keeps its declared NAME (`ctrl`) because a sched task's members
    // are matched by name; the namespace is what moves.
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "freertos".into();
    for n in &mut plan.nodes {
        n.shape = Some("rclcpp".into());
    }
    plan.nodes[0].namespace = Some("/island".into());
    let src = emit_typed(&plan).expect("sched-task rclcpp emit ok");
    assert!(
        src.contains("::rclcpp::NodeHandle __h(executor, \"ctrl\", \"/island\");"),
        "the sched-task arm must carry the launch identity too;\n{src}"
    );
    assert!(
        src.contains("::rclcpp::NodeHandle __h(executor, \"telem\", nullptr);"),
        "and the sibling that declared no namespace must still get nullptr there;\n{src}"
    );
}

#[test]
fn typed_emit_mixed_rclcpp_and_configure_shapes() {
    // One rclcpp node + one configure node in the same entry: each constructs
    // its own way; the includes carry both seams.
    let mut plan = fixture_plan_typed(&[
        (
            "ctrl_pkg",
            "controller",
            "controller",
            "ctrl_pkg::Controller",
            "ctrl_pkg/Controller.hpp",
        ),
        (
            "legacy_pkg",
            "legacy",
            "legacy",
            "legacy_pkg::Legacy",
            "legacy_pkg/Legacy.hpp",
        ),
    ]);
    plan.nodes[0].shape = Some("rclcpp".into());
    // plan.nodes[1] stays "configure".
    let src = emit_typed(&plan).expect("mixed emit ok");
    // node 0 = rclcpp: arena slot + handle construct, no Node/configure.
    assert!(src.contains("static ::ctrl_pkg::Controller* __nros_comp_0 = nullptr;"));
    assert!(src.contains("__nros_comp_0 = ::rclcpp::detail::construct_component< ::ctrl_pkg::Controller>(__nros_comp_buf_0, __h);"));
    assert!(!src.contains("static ::rclcpp::Node __nros_node_0;"));
    // node 1 = configure: Node + configure, no arena slot.
    assert!(src.contains("static ::rclcpp::Node __nros_node_1;"));
    assert!(src.contains("static ::legacy_pkg::Legacy __nros_comp_1;"));
    assert!(src.contains("__nros_comp_1.configure(__nros_node_1)"));
    assert!(!src.contains("__nros_comp_buf_1"));
    // rclcpp placement-new include present because at least one rclcpp
    // node exists (phase-427 W4 — was `component_node.hpp`, deleted).
    assert!(src.contains("#include <new> // placement-new into the component arena slot"));
    assert!(
        !src.contains("component_node.hpp"),
        "the rclcpp entry must not include the DELETED component_node.hpp"
    );
}

#[test]
fn typed_emit_duplicate_pkg_makes_two_instances_one_include() {
    // Two `<node>` rows of the same pkg → two component objects, one include.
    let plan = fixture_plan_typed(&[
        ("twin_pkg", "a", "a", "twin_pkg::Twin", "twin_pkg/Twin.hpp"),
        ("twin_pkg", "b", "b", "twin_pkg::Twin", "twin_pkg/Twin.hpp"),
    ]);
    let src = emit_typed(&plan).expect("typed emit ok");
    assert_eq!(src.matches("#include \"twin_pkg/Twin.hpp\"").count(), 1);
    assert!(src.contains("static ::twin_pkg::Twin __nros_comp_0;"));
    assert!(src.contains("static ::twin_pkg::Twin __nros_comp_1;"));
    assert!(src.contains("::rclcpp::create_node(__nros_node_0, \"a\", \"/\")"));
    assert!(src.contains("::rclcpp::create_node(__nros_node_1, \"b\", \"/\")"));
}

#[test]
fn typed_emit_c_node_uses_factory_configure_seam() {
    // A `lang == "c"` node routes through the C-ABI factory + configure seam
    // (no C++ class, no header include); the entry hands it `ffi_handle()`.
    let mut plan = fixture_plan_typed(&[(
        "sensor_pkg",
        "sensor",
        "sensor",
        "sensor_pkg::Sensor",
        "sensor_pkg/Sensor.hpp",
    )]);
    plan.nodes[0].lang = Some(Lang::C);
    let src = emit_typed(&plan).expect("typed emit ok");
    // extern "C" factory + configure decls, mangled on pkg.
    assert!(src.contains("void* __nros_c_component_sensor_pkg_create(void);"));
    assert!(src.contains(
        "int32_t __nros_c_component_sensor_pkg_configure(const ::nros_cpp_node_t* node, void* executor, void* self);"
    ));
    // setup uses create() + configure(ffi_handle, executor_handle, self) — not a C++ class.
    assert!(src.contains("void* self = __nros_c_component_sensor_pkg_create();"));
    // Issue 3023 -- the C++ entry's C arm refuses a full instance table too.
    assert!(src.contains("if (self == NULL) return static_cast<int32_t>(NROS_CPP_RET_FULL);"));
    assert!(src.contains(
        "__nros_c_component_sensor_pkg_configure(__nros_node_0.ffi_handle(), __nros_node_0.executor_handle(), self)"
    ));
    // No C++ class storage / header / .configure for the C node.
    assert!(!src.contains("static ::sensor_pkg::Sensor"));
    assert!(!src.contains("#include \"sensor_pkg/Sensor.hpp\""));
    assert!(!src.contains("__nros_comp_0.configure"));
    // Still routes to the real executor via the named overload (phase 266).
    assert!(src.contains(
        "::rclcpp::board::LinuxBoard::run_components(nros_boot_config_node_name(&NROS_BOOT_CONFIG), nros_boot_config_namespace(&NROS_BOOT_CONFIG), &__nros_entry_setup)"
    ));
}

#[test]
fn typed_emit_mixed_c_and_cpp_nodes() {
    let mut plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "sensor_pkg",
            "sensor",
            "sensor",
            "sensor_pkg::Sensor",
            "sensor_pkg/Sensor.hpp",
        ),
    ]);
    plan.nodes[1].lang = Some(Lang::C); // sensor is C
    let src = emit_typed(&plan).expect("typed emit ok");
    // C++ node: header + class + .configure.
    assert!(src.contains("#include \"talker_pkg/Talker.hpp\""));
    assert!(src.contains("static ::talker_pkg::Talker __nros_comp_0;"));
    assert!(src.contains("__nros_comp_0.configure(__nros_node_0)"));
    // C node: factory seam, no header/class.
    assert!(src.contains("void* self = __nros_c_component_sensor_pkg_create();"));
    assert!(!src.contains("static ::sensor_pkg::Sensor"));
}

#[test]
fn typed_emit_nuttx_board_uses_nuttxboard_run_components() {
    // Phase 266: embedded boards use the 3-arg (locator, session_name, setup) overload.
    let mut plan = fixture_plan_typed(&[("t_pkg", "t", "t", "t_pkg::T", "t_pkg/T.hpp")]);
    plan.board = "nuttx".into();
    let src = emit_typed(&plan).expect("typed emit ok");
    assert!(src.contains(
        "::rclcpp::board::NuttxBoard::run_components(NROS_ENTRY_LOCATOR, nros_boot_config_node_name(&NROS_BOOT_CONFIG), nros_boot_config_namespace(&NROS_BOOT_CONFIG), &__nros_entry_setup)"
    ));
}

#[test]
fn typed_emit_threadx_board_uses_threadxboard_run_components() {
    // Phase 246 — the ThreadX family keys (host sim + bare-metal riscv64) all
    // route the typed entry to the `ThreadxBoard` adapter's `run_components`.
    // Phase 266: uses the 3-arg (locator, session_name, setup) named overload.
    for key in ["threadx", "threadx-linux", "rv-virt-threadx"] {
        let mut plan = fixture_plan_typed(&[("t_pkg", "t", "t", "t_pkg::T", "t_pkg/T.hpp")]);
        plan.board = key.into();
        let src = emit_typed(&plan).expect("typed emit ok");
        assert!(
            src.contains(
                "::rclcpp::board::ThreadxBoard::run_components(NROS_ENTRY_LOCATOR, nros_boot_config_node_name(&NROS_BOOT_CONFIG), nros_boot_config_namespace(&NROS_BOOT_CONFIG), &__nros_entry_setup)"
            ),
            "board key {key} must map to ThreadxBoard::run_components with named overload"
        );
    }
}

#[test]
fn typed_emit_native_single_node_bakes_name_in_boot_config() {
    // Phase 266 — single-node native entry: boot config carries the node name.
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let src = emit_typed(&plan).expect("typed emit ok");
    assert!(src.contains("#include <rclc/detail/boot_config.h>"));
    assert!(src.contains("NROS_BOOT_SET_NODE_NAME"));
    assert!(src.contains(".node_name  = \"talker\""));
    assert!(src.contains(
        "::rclcpp::board::LinuxBoard::run_components(nros_boot_config_node_name(&NROS_BOOT_CONFIG), nros_boot_config_namespace(&NROS_BOOT_CONFIG), &__nros_entry_setup)"
    ));
}

#[test]
fn typed_emit_errors_when_class_missing() {
    let plan = fixture_plan(&[("talker_pkg", "talker")]); // class_name None
    let err = emit_typed(&plan).unwrap_err();
    assert!(err.contains("missing class_name"), "{err}");
    assert!(err.contains("talker_pkg"), "{err}");
}

#[test]
fn typed_emit_param_services_block_present_when_enabled() {
    // Phase 269 W1 (amended by issue 0745) — param SEEDING now emits per
    // node BEFORE construction (emit_declare_params, the 0255 remap rule:
    // an rclcpp ctor reads declare_parameter initials immediately);
    // param_services gates only the runtime get/set surface.
    let mut plan = fixture_plan_typed(&[(
        "param_talker_pkg",
        "param_talker",
        "param_talker",
        "param_talker_pkg::ParamTalker",
        "param_talker_pkg/ParamTalker.hpp",
    )]);
    plan.param_services = true;
    plan.nodes[0].params = vec![("publish_period_ms".into(), "250".into())];
    let src = emit_typed(&plan).expect("typed cpp emit ok");
    assert!(src.contains("nros_cpp_register_parameter_services(__exec)"));
    assert!(src.contains(
        "nros_cpp_declare_node_param(::rclcpp::global_handle(), \"param_talker\", \"publish_period_ms\", \"250\")"
    ));
    // issue 0745 — seeding precedes construction.
    let seed_at = src.find("nros_cpp_declare_node_param").unwrap();
    let construct_at = src
        .find(".configure(")
        .or_else(|| src.find("new ("))
        .unwrap();
    assert!(
        seed_at < construct_at,
        "param seeding must precede construction"
    );
    // must appear after configure, before return 0
    let reg_at = src.find("nros_cpp_register_parameter_services").unwrap();
    let ret_at = src.rfind("return 0;").unwrap();
    assert!(reg_at < ret_at, "param block must precede return 0");
    // confirms executor handle fetched from global
    assert!(src.contains("::rclcpp::global_handle()"));
}

#[test]
fn typed_emit_param_services_absent_when_disabled() {
    // Guard: non-param plans produce byte-identical output (no param block).
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let src = emit_typed(&plan).expect("typed cpp emit ok");
    assert!(!src.contains("nros_cpp_register_parameter_services"));
    assert!(!src.contains("nros_cpp_declare_node_param"));
}

/// RFC-0128 D2 -- a managed node of the plan.
fn managed(name: &str, autostart_code: u8) -> crate::codegen::entry::ManagedPlanNode {
    crate::codegen::entry::ManagedPlanNode {
        namespace: "/".into(),
        name: name.into(),
        autostart_code,
    }
}

#[test]
fn typed_emit_managed_node_registers_its_own_machine() {
    // RFC-0128 D2 -- a managed node registers its own lifecycle machine by
    // name, right after it is configured; nothing on the executor identity.
    let mut plan = fixture_plan_typed(&[(
        "lifecycle_talker_pkg",
        "lifecycle_talker",
        "lifecycle_talker",
        "lifecycle_talker_pkg::LifecycleTalker",
        "lifecycle_talker_pkg/LifecycleTalker.hpp",
    )]);
    plan.managed_nodes = vec![managed("lifecycle_talker", 2)];
    let src = emit_typed(&plan).expect("typed cpp lifecycle emit ok");
    assert!(
        src.contains(
            "nros_cpp_lifecycle_register_node(::rclcpp::global_handle(), \"/\", \"lifecycle_talker\", 2u)"
        ),
        "expected the per-node registration with code 2 in:\n{src}"
    );
    assert!(!src.contains("nros_cpp_lifecycle_autostart"), "{src}");
    let cfg_at = src.find("__nros_comp_0.configure(__nros_node_0)").unwrap();
    let lc_at = src.find("nros_cpp_lifecycle_register_node").unwrap();
    let ret_at = src.rfind("return 0;").unwrap();
    assert!(cfg_at < lc_at && lc_at < ret_at, "{src}");
}

#[test]
fn typed_emit_managed_nodes_carry_their_own_autostart_codes() {
    let mut plan = fixture_plan_typed(&[
        ("a_pkg", "a", "a", "a_pkg::A", "a_pkg/A.hpp"),
        ("b_pkg", "b", "b", "b_pkg::B", "b_pkg/B.hpp"),
    ]);
    plan.managed_nodes = vec![managed("a", 1), managed("b", 0)];
    let src = emit_typed(&plan).expect("typed cpp lifecycle emit ok");
    assert!(src.contains("\"/\", \"a\", 1u)"), "{src}");
    assert!(src.contains("\"/\", \"b\", 0u)"), "{src}");
}

#[test]
fn typed_emit_only_the_managed_node_registers_a_machine() {
    let mut plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    plan.managed_nodes = vec![managed("talker", 0)];
    let src = emit_typed(&plan).expect("typed cpp emit ok");
    assert_eq!(
        src.matches("nros_cpp_lifecycle_register_node(").count(),
        1,
        "{src}"
    );
}

#[test]
fn typed_emit_lifecycle_absent_when_no_node_is_managed() {
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let src = emit_typed(&plan).expect("typed cpp emit ok");
    assert!(!src.contains("nros_cpp_lifecycle_register_node"), "{src}");
    assert!(!src.contains("nros_cpp_lifecycle_autostart"), "{src}");
}

// -------------------------------------------------------------------------
// Phase 269 (W4) — sched-context wiring tests
// -------------------------------------------------------------------------

fn fixture_plan_with_sched_tasks() -> Plan {
    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};
    let high_sched_task = ResolvedSchedTask {
        name: "high".into(),
        priority: 80,
        stack_bytes: None,
        spin_period_us: Some(10_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("ctrl".into(), "ctrl_grp".into())],
    };
    let low_sched_task = ResolvedSchedTask {
        name: "low".into(),
        priority: 10,
        stack_bytes: None,
        spin_period_us: Some(100_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("telem".into(), "telem_grp".into())],
    };
    let mut plan = fixture_plan_typed(&[
        (
            "ctrl_pkg",
            "ctrl",
            "ctrl",
            "ctrl_pkg::Ctrl",
            "ctrl_pkg/Ctrl.hpp",
        ),
        (
            "telem_pkg",
            "telem",
            "telem",
            "telem_pkg::Telem",
            "telem_pkg/Telem.hpp",
        ),
    ]);
    plan.nodes[0].callback_groups = vec!["ctrl_grp".into()];
    plan.nodes[0].sched_context = Some(0);
    plan.nodes[1].callback_groups = vec!["telem_grp".into()];
    plan.nodes[1].sched_context = Some(1);
    plan.resolved_sched_tasks = Some(ResolvedSchedTaskTable {
        sched_tasks: vec![high_sched_task, low_sched_task],
    });
    plan
}

/// issue 1272 -- two nodes that set the SAME parameter name each seed it on
/// their own node index, and each node's seeds come right before that
/// node's construction, so the next node the executor builds is the one the
/// seed names (phase-509 P9b: by name; the shim resolves the index).
#[test]
fn typed_emit_seeds_each_node_on_its_own_index() {
    let mut plan = fixture_plan_typed(&[
        ("a_pkg", "alpha", "alpha", "a_pkg::Alpha", "a_pkg/Alpha.hpp"),
        ("b_pkg", "beta", "beta", "b_pkg::Beta", "b_pkg/Beta.hpp"),
    ]);
    plan.nodes[0].params = vec![("rate".into(), "10".into())];
    plan.nodes[1].params = vec![("rate".into(), "20".into())];
    let src = emit_typed(&plan).expect("typed cpp emit ok");

    let seed_a =
        "nros_cpp_declare_node_param(::rclcpp::global_handle(), \"alpha\", \"rate\", \"10\")";
    let seed_b =
        "nros_cpp_declare_node_param(::rclcpp::global_handle(), \"beta\", \"rate\", \"20\")";
    let create_a = "::rclcpp::create_node(__nros_node_0, \"alpha\", \"/\")";
    let create_b = "::rclcpp::create_node(__nros_node_1, \"beta\", \"/\")";
    let at = |s: &str| {
        src.find(s)
            .unwrap_or_else(|| panic!("missing `{s}`; got:\n{src}"))
    };
    assert!(
        at(seed_a) < at(create_a) && at(create_a) < at(seed_b) && at(seed_b) < at(create_b),
        "each node's seeds must directly precede its own construction; got:\n{src}"
    );
}

/// phase-509 P9b -- a sched task's seeds NAME their node, never an index: a
/// level runner (one executor per core) builds every sched task's nodes on the same
/// executor, a sched task runner on one executor each, and the shim resolves the
/// index from the executor it seeds.
#[test]
fn typed_emit_sched_task_seeds_name_their_node() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.nodes[0].params = vec![("period".into(), "10".into())];
    plan.nodes[1].params = vec![("period".into(), "100".into())];
    let src = emit_typed(&plan).expect("typed cpp sched task emit ok");

    assert!(
        src.contains("nros_cpp_declare_node_param(executor, \"ctrl\", \"period\", \"10\")"),
        "ctrl's seed names ctrl; got:\n{src}"
    );
    assert!(
        src.contains("nros_cpp_declare_node_param(executor, \"telem\", \"period\", \"100\")"),
        "telem's seed names telem; got:\n{src}"
    );
    assert!(
        !src.contains("nros_cpp_declare_param("),
        "no seed counts its node; got:\n{src}"
    );
}

#[test]
fn typed_emit_group_split_node_falls_back_to_sched_context_path() {
    // Phase 282 follow-up (RFC-0047) — ONE node with callback groups on TWO
    // sched tasks (`group_tasks = { ctrl = "high", telem = "low" }`) cannot use
    // run_sched_tasks: per-sched-task setup fns construct whole nodes, so the node
    // landed on the last tier and both timers ran at that cadence
    // (regression caught by realtime_subnode_cpp_e2e: ctrl=6 telem=5).
    // Such plans must keep the single-executor sched-context path.
    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};
    let high_sched_task = ResolvedSchedTask {
        name: "high".into(),
        priority: 80,
        stack_bytes: None,
        spin_period_us: Some(10_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("sub_node".into(), "ctrl".into())],
    };
    let low_sched_task = ResolvedSchedTask {
        name: "low".into(),
        priority: 10,
        stack_bytes: None,
        spin_period_us: Some(100_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("sub_node".into(), "telem".into())],
    };
    let mut plan = fixture_plan_typed(&[(
        "subnode_pkg",
        "sub_node",
        "sub_node",
        "subnode_pkg::SubNode",
        "subnode_pkg/SubNode.hpp",
    )]);
    plan.nodes[0].callback_groups = vec!["ctrl".into(), "telem".into()];
    plan.resolved_sched_tasks = Some(ResolvedSchedTaskTable {
        sched_tasks: vec![high_sched_task, low_sched_task],
    });
    let src = emit_typed(&plan).expect("typed cpp group-split emit ok");

    // Sched-context path: per-group seeding present, run_sched_tasks absent.
    assert!(
        src.contains("nros_cpp_bind_group_sched"),
        "group-split node must seed bind_group_sched; src:\n{src}"
    );
    assert!(
        src.contains("\"ctrl\"") && src.contains("\"telem\""),
        "both groups must be seeded; src:\n{src}"
    );
    assert!(
        !src.contains("__nros_entry_setup_sched_task_0"),
        "group-split plan must NOT use the run_sched_tasks path; src:\n{src}"
    );
    assert!(
        !src.contains("run_sched_tasks("),
        "group-split plan must NOT call run_sched_tasks; src:\n{src}"
    );
}

#[test]
fn typed_emit_sched_tasks_native_uses_run_sched_tasks_path() {
    // Phase 274.W2 — native board + multi-sched-task emits per-sched-task setup functions +
    // run_sched_tasks call instead of the old sched-context wiring.
    let plan = fixture_plan_with_sched_tasks();
    let src = emit_typed(&plan).expect("typed cpp sched task emit ok");

    // Per-sched-task setup functions emitted.
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_0(void* executor)"),
        "expected tier-0 setup fn; got:\n{src}"
    );
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_1(void* executor)"),
        "expected tier-1 setup fn; got:\n{src}"
    );
    // Each setup fn creates only its sched task's nodes via create_node_on.
    assert!(
        src.contains("::rclcpp::create_node_on(__nros_node_0, executor, \"ctrl\", \"/\")"),
        "ctrl node must use create_node_on in tier-0 setup; src:\n{src}"
    );
    assert!(
        src.contains("::rclcpp::create_node_on(__nros_node_1, executor, \"telem\", \"/\")"),
        "telem node must use create_node_on in tier-1 setup; src:\n{src}"
    );
    // NativeSchedTaskSpec array emitted.
    assert!(
        src.contains("static const ::rclcpp::board::NativeSchedTaskSpec __nros_sched_tasks[2]"),
        "expected 2-element NativeSchedTaskSpec array; src:\n{src}"
    );
    assert!(
        src.contains("\"high\""),
        "high sched task name in spec table; src:\n{src}"
    );
    assert!(
        src.contains("\"low\""),
        "low sched task name in spec table; src:\n{src}"
    );
    assert!(src.contains("80LL"), "high priority 80LL; src:\n{src}");
    assert!(src.contains("10LL"), "low priority 10LL; src:\n{src}");
    // main calls the levels runner (phase-509 P10).
    assert!(
        src.contains("::rclcpp::board::LinuxBoard::run_levels("),
        "main must call LinuxBoard::run_levels; src:\n{src}"
    );
    // Old sched-context wiring must NOT appear in the run_sched_tasks path.
    assert!(
        !src.contains("__nros_sc_ids"),
        "run_sched_tasks path must not emit sc_ids; src:\n{src}"
    );
    assert!(
        !src.contains("nros_cpp_create_sched_context"),
        "run_sched_tasks path must not emit create_sched_context; src:\n{src}"
    );
    assert!(
        !src.contains("nros_cpp_bind_node_name_sched"),
        "run_sched_tasks path must not emit bind_node_name_sched; src:\n{src}"
    );
}

#[test]
fn typed_emit_sched_tasks_embedded_uses_sched_context_path() {
    // Phase 272/273 (W2) — a sched-context embedded board (ThreadX) + multi-sched-task
    // still uses sched-context wiring (bind_node_name_sched + bind_group_sched) because
    // run_sched_tasks is limited to native + FreeRTOS + Zephyr + NuttX (phase-281 W3/W3a).
    // ThreadX keeps board_is_embedded=true && !run_sched_tasks → the single-executor
    // sched-context path.
    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};
    let high_sched_task = ResolvedSchedTask {
        name: "high".into(),
        priority: 80,
        stack_bytes: None,
        spin_period_us: Some(10_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("ctrl".into(), "ctrl_grp".into())],
    };
    let low_sched_task = ResolvedSchedTask {
        name: "low".into(),
        priority: 10,
        stack_bytes: None,
        spin_period_us: Some(100_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("telem".into(), "telem_grp".into())],
    };
    let mut plan = fixture_plan_typed(&[
        (
            "ctrl_pkg",
            "ctrl",
            "ctrl",
            "ctrl_pkg::Ctrl",
            "ctrl_pkg/Ctrl.hpp",
        ),
        (
            "telem_pkg",
            "telem",
            "telem",
            "telem_pkg::Telem",
            "telem_pkg/Telem.hpp",
        ),
    ]);
    // Sched-context embedded board (ThreadX) → sched-context path (NOT run_sched_tasks).
    plan.board = "threadx".into();
    plan.nodes[0].callback_groups = vec!["ctrl_grp".into()];
    plan.nodes[0].sched_context = Some(0);
    plan.nodes[1].callback_groups = vec!["telem_grp".into()];
    plan.nodes[1].sched_context = Some(1);
    plan.resolved_sched_tasks = Some(ResolvedSchedTaskTable {
        sched_tasks: vec![high_sched_task, low_sched_task],
    });
    let src = emit_typed(&plan).expect("typed cpp embedded sched task emit ok");
    // Sched-context IDs array declared.
    assert!(
        src.contains("uint8_t __nros_sc_ids[2] = {0};"),
        "embedded sched task must emit sc_ids array; got:\n{src}"
    );
    // High sched task: no RT class → Fifo SC via the common-backend call, carrying
    // only os_pri=80 (nullptr/0 = absent policy). RFC-0052: the codegen
    // forwards RAW sched task fields; the lowering lives in the FFI backend.
    assert!(
        src.contains(
            "nros_cpp_create_sched_context_from_policy(__exec, nullptr, 0ull, 0ull, 0ull, nullptr, 80u, &__nros_sc_ids[0])"
        ),
        "expected tier 0 from_policy call (Fifo, os_pri=80); got:\n{src}"
    );
    // Bind seeds for each sched-task node.
    assert!(
        src.contains("nros_cpp_bind_node_name_sched(__exec, \"ctrl\", \"/\", __nros_sc_ids[0])"),
        "ctrl must be seeded; src:\n{src}"
    );
    assert!(
        src.contains("nros_cpp_bind_node_name_sched(__exec, \"telem\", \"/\", __nros_sc_ids[1])"),
        "telem must be seeded; src:\n{src}"
    );
    // run_sched_tasks must NOT be called (embedded boards use single executor).
    assert!(
        !src.contains("LinuxBoard::run_sched_tasks"),
        "embedded board must not emit run_sched_tasks; src:\n{src}"
    );
}

#[test]
fn typed_emit_single_executor_forwards_real_time_sched_task_to_backend() {
    // Phase 297 W1 / RFC-0052 (common backend) — the single-executor
    // sched-context path (ThreadX + group-split) forwards a `real_time`
    // sched task's RAW class/budget/period/deadline to
    // `nros_cpp_create_sched_context_from_policy`, whose backend
    // (`SchedContext::from_sched_task_policy`) does the class→Sporadic lowering —
    // the SAME one the Rust runtime uses. The codegen re-derives nothing.
    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};
    let rt_sched_task = ResolvedSchedTask {
        name: "control".into(),
        priority: 90,
        stack_bytes: None,
        spin_period_us: Some(5_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: Some("real_time".into()),
        period_us: Some(20_000),
        budget_us: Some(3_000),
        deadline_us: Some(15_000),
        deadline_policy: Some("fault".into()),
        core: None,
        members: vec![("ctrl".into(), "ctrl_grp".into())],
    };
    let mut plan = fixture_plan_typed(&[(
        "ctrl_pkg",
        "ctrl",
        "ctrl",
        "ctrl_pkg::Ctrl",
        "ctrl_pkg/Ctrl.hpp",
    )]);
    plan.board = "threadx".into();
    plan.nodes[0].callback_groups = vec!["ctrl_grp".into()];
    plan.nodes[0].sched_context = Some(0);
    plan.resolved_sched_tasks = Some(ResolvedSchedTaskTable {
        sched_tasks: vec![rt_sched_task],
    });
    let src = emit_typed(&plan).expect("typed cpp real_time sched task emit ok");
    // RFC-0052 common backend: the codegen forwards the RAW sched task fields to
    // `nros_cpp_create_sched_context_from_policy`; the class→Sporadic +
    // budget/period lowering happens in the FFI backend
    // (`SchedContext::from_sched_task_policy`), unit-tested in nros-node. The
    // codegen must NOT re-derive the mapping (no `__sc.class_ = ...`).
    assert!(
        src.contains(
            "nros_cpp_create_sched_context_from_policy(__exec, \"real_time\", 20000ull, 3000ull, 15000ull, \"fault\", 90u, &__nros_sc_ids[0])"
        ),
        "real_time sched task must forward raw fields to the backend; got:\n{src}"
    );
    assert!(
        !src.contains("__sc.class_"),
        "codegen must not re-derive the class mapping (common backend); got:\n{src}"
    );
}

#[test]
fn typed_emit_sched_tasks_freertos_embedded_uses_run_sched_tasks_path() {
    // Phase 274.W3 — FreeRTOS embedded board + multi-sched-task emits per-sched-task setup
    // functions + FreertosBoard::run_sched_tasks via nros_app_main +
    // NROS_APP_MAIN_REGISTER_VOID (NOT the sched-context path, NOT int main).
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "freertos".into(); // FreertosBoard

    let src = emit_typed(&plan).expect("typed cpp freertos sched task emit ok");

    // Per-sched-task setup functions emitted.
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_0(void* executor)"),
        "expected tier-0 setup fn; got:\n{src}"
    );
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_1(void* executor)"),
        "expected tier-1 setup fn; got:\n{src}"
    );
    // NativeSchedTaskSpec array emitted.
    assert!(
        src.contains("static const ::rclcpp::board::NativeSchedTaskSpec __nros_sched_tasks[2]"),
        "expected 2-element NativeSchedTaskSpec array; src:\n{src}"
    );
    // phase-509 P10 -- FreertosBoard::run_levels called (not LinuxBoard).
    assert!(
        src.contains("::rclcpp::board::FreertosBoard::run_levels("),
        "nros_app_main must call FreertosBoard::run_levels; src:\n{src}"
    );
    // FreeRTOS embedded entry point: nros_app_main + NROS_APP_MAIN_REGISTER_VOID.
    assert!(
        src.contains("extern \"C\" int nros_app_main("),
        "FreeRTOS run_sched_tasks must emit nros_app_main; src:\n{src}"
    );
    assert!(
        src.contains("NROS_APP_MAIN_REGISTER_VOID()"),
        "FreeRTOS run_sched_tasks must emit NROS_APP_MAIN_REGISTER_VOID; src:\n{src}"
    );
    // NOT int main (that's native).
    assert!(
        !src.contains("int main("),
        "FreeRTOS run_sched_tasks must NOT emit int main; src:\n{src}"
    );
    // Old sched-context wiring must NOT appear.
    assert!(
        !src.contains("__nros_sc_ids"),
        "FreeRTOS run_sched_tasks path must not emit sc_ids; src:\n{src}"
    );
    assert!(
        !src.contains("nros_cpp_create_sched_context"),
        "FreeRTOS run_sched_tasks path must not emit create_sched_context; src:\n{src}"
    );
}

/// Issue 2019 -- a member's stated stack (`[[component]] stack_bytes`, on the
/// plan node) reaches its level's `NROS_LEVEL_STACK_BYTES(member)`: the
/// spawned level is derived from its own member's stack, not `0u`.
#[test]
fn typed_emit_a_member_stack_reaches_its_level() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "zephyr".into();
    for n in &mut plan.nodes {
        let name = n.name.clone().unwrap_or_else(|| n.exec.clone());
        n.stack_bytes = Some(if name == "ctrl" { 6000 } else { 7000 });
    }
    let spawned = &plan.resolved_sched_tasks.as_ref().unwrap().sched_tasks[1];
    let member = if spawned.members[0].0 == "ctrl" {
        6000
    } else {
        7000
    };
    let src = emit_typed(&plan).expect("typed cpp zephyr sched task emit ok");
    assert!(
        src.contains(&format!(
            "NROS_SCHED_TASK_MEMORY_DEFINE(1, NROS_LEVEL_STACK_BYTES({member}u));"
        )),
        "the spawned level derives from its member's stack; src:\n{src}"
    );
}

#[test]
fn typed_emit_sched_tasks_zephyr_embedded_uses_run_sched_tasks_path() {
    // phase-281 W3a — Zephyr embedded board + multi-sched-task emits per-sched-task setup
    // functions + ZephyrBoard::run_sched_tasks via a plain `int main(void)` (the Zephyr
    // kernel calls main directly — NO nros_app_main, NO sched-context path).
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "zephyr".into(); // ZephyrBoard

    let src = emit_typed(&plan).expect("typed cpp zephyr sched task emit ok");

    // Per-sched-task setup functions emitted.
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_0(void* executor)"),
        "expected tier-0 setup fn; got:\n{src}"
    );
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_1(void* executor)"),
        "expected tier-1 setup fn; got:\n{src}"
    );
    // NativeSchedTaskSpec array emitted.
    assert!(
        src.contains("static const ::rclcpp::board::NativeSchedTaskSpec __nros_sched_tasks[2]"),
        "expected 2-element NativeSchedTaskSpec array; src:\n{src}"
    );
    // ZephyrBoard::run_levels called (not LinuxBoard / FreertosBoard):
    // phase-509 P9, each sched task row is one level over the core's scheduler.
    assert!(
        src.contains("::rclcpp::board::ZephyrBoard::run_levels("),
        "main must call ZephyrBoard::run_levels; src:\n{src}"
    );
    assert!(
        src.contains("NROS_SCHED_TASK_MEMORY_DEFINE(1, NROS_LEVEL_STACK_BYTES(0u));"),
        "an undeclared spawned level's stack is derived; src:\n{src}"
    );
    assert!(
        src.contains("static uint64_t __nros_scheduler_0[NROS_CPP_SCHEDULER_BACKING_SIZE_0 / 8u];"),
        "the entry owns the scheduler's backing; src:\n{src}"
    );
    // Zephyr entry point: plain int main(void), kernel calls it directly.
    assert!(
        src.contains("int main(void) {"),
        "Zephyr run_sched_tasks must emit int main(void); src:\n{src}"
    );
    // NOT the FreeRTOS/startup.c app_main shape.
    assert!(
        !src.contains("nros_app_main"),
        "Zephyr run_sched_tasks must NOT emit nros_app_main; src:\n{src}"
    );
    assert!(
        !src.contains("NROS_APP_MAIN_REGISTER_VOID"),
        "Zephyr run_sched_tasks must NOT emit NROS_APP_MAIN_REGISTER_VOID; src:\n{src}"
    );
    // Old sched-context wiring must NOT appear (this is the run_sched_tasks path).
    assert!(
        !src.contains("__nros_sc_ids"),
        "Zephyr run_sched_tasks path must not emit sc_ids; src:\n{src}"
    );
    assert!(
        !src.contains("nros_cpp_create_sched_context"),
        "Zephyr run_sched_tasks path must not emit create_sched_context; src:\n{src}"
    );
    // run_sched_tasks path must not CALL run_components (the string appears once in the
    // file-header doc comment, so assert on the call form specifically).
    assert!(
        !src.contains("ZephyrBoard::run_components"),
        "Zephyr run_sched_tasks path must not call ZephyrBoard::run_components; src:\n{src}"
    );
}

#[test]
fn typed_emit_sched_tasks_nuttx_embedded_uses_run_sched_tasks_path() {
    // phase-281 W3 (nuttx) — NuttX embedded board + multi-sched-task emits per-sched-task
    // setup functions + NuttxBoard::run_sched_tasks via nros_app_main +
    // NROS_APP_MAIN_REGISTER_VOID (the NuttX startup path calls app_main, like
    // FreeRTOS — NOT Zephyr's int main(void), NOT the sched-context path).
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "nuttx".into(); // NuttxBoard

    let src = emit_typed(&plan).expect("typed cpp nuttx sched task emit ok");

    // Per-sched-task setup functions emitted.
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_0(void* executor)"),
        "expected tier-0 setup fn; got:\n{src}"
    );
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_1(void* executor)"),
        "expected tier-1 setup fn; got:\n{src}"
    );
    // NativeSchedTaskSpec array emitted.
    assert!(
        src.contains("static const ::rclcpp::board::NativeSchedTaskSpec __nros_sched_tasks[2]"),
        "expected 2-element NativeSchedTaskSpec array; src:\n{src}"
    );
    // phase-509 P10 -- NuttxBoard::run_levels called (not LinuxBoard /
    // FreertosBoard / ZephyrBoard).
    assert!(
        src.contains("::rclcpp::board::NuttxBoard::run_levels("),
        "nros_app_main must call NuttxBoard::run_levels; src:\n{src}"
    );
    // NuttX embedded entry point: nros_app_main + NROS_APP_MAIN_REGISTER_VOID
    // (the app_main startup shape, shared with FreeRTOS).
    assert!(
        src.contains("extern \"C\" int nros_app_main("),
        "NuttX run_sched_tasks must emit nros_app_main; src:\n{src}"
    );
    assert!(
        src.contains("NROS_APP_MAIN_REGISTER_VOID()"),
        "NuttX run_sched_tasks must emit NROS_APP_MAIN_REGISTER_VOID; src:\n{src}"
    );
    // NOT int main (that's native) and NOT the Zephyr int main(void).
    assert!(
        !src.contains("int main("),
        "NuttX run_sched_tasks must NOT emit int main; src:\n{src}"
    );
    // Old sched-context wiring must NOT appear (this is the run_sched_tasks path).
    assert!(
        !src.contains("__nros_sc_ids"),
        "NuttX run_sched_tasks path must not emit sc_ids; src:\n{src}"
    );
    assert!(
        !src.contains("nros_cpp_create_sched_context"),
        "NuttX run_sched_tasks path must not emit create_sched_context; src:\n{src}"
    );
}

#[test]
fn typed_emit_sched_tasks_rclcpp_embedded_node_is_seeded() {
    // Phase 272 (W2) — rclcpp-shape sched-task node on an embedded board IS seeded
    // via bind_node_name_sched (the #124 dissolve). Native boards use run_sched_tasks
    // instead; this test covers the embedded (sched-context) path.
    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};
    let high_sched_task = ResolvedSchedTask {
        name: "high".into(),
        priority: 80,
        stack_bytes: None,
        spin_period_us: Some(10_000),
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members: vec![("ctrl".into(), "ctrl_grp".into())],
    };
    let mut plan = fixture_plan_rclcpp(&[(
        "ctrl_pkg",
        "ctrl",
        "ctrl",
        "ctrl_pkg::Ctrl",
        "ctrl_pkg/Ctrl.hpp",
    )]);
    // ThreadX — a sched-context embedded board (phase-281 W3a moved Zephyr and
    // W3(nuttx) moved NuttX onto the run_sched_tasks path, so this seeding proof now
    // uses a board that still schedules via the single-executor sched-context wiring).
    plan.board = "threadx".into();
    plan.nodes[0].callback_groups = vec!["ctrl_grp".into()];
    plan.nodes[0].sched_context = Some(0);
    plan.resolved_sched_tasks = Some(ResolvedSchedTaskTable {
        sched_tasks: vec![high_sched_task],
    });
    let src = emit_typed(&plan).expect("rclcpp embedded sched task emit ok");
    // rclcpp-shape node MUST be seeded (the #124 proof, embedded path).
    assert!(
        src.contains("nros_cpp_bind_node_name_sched(__exec, \"ctrl\", \"/\", __nros_sc_ids[0])"),
        "rclcpp-shape sched-task node must be seeded via bind_node_name_sched; src:\n{src}"
    );
    // rclcpp construction path unchanged (placement-new with handle).
    assert!(
        src.contains("__nros_comp_0 = ::rclcpp::detail::construct_component< ::ctrl_pkg::Ctrl>(__nros_comp_buf_0, __h);"),
        "rclcpp node still constructs into its arena slot"
    );
    // Seed precedes construction.
    let seed_at = src
        .find("nros_cpp_bind_node_name_sched(__exec, \"ctrl\"")
        .unwrap();
    let ctor_at = src
        .find("construct_component< ::ctrl_pkg::Ctrl>(__nros_comp_buf_0")
        .unwrap();
    assert!(seed_at < ctor_at, "seed must precede rclcpp construction");
}

/// phase-459 W6 — the entry builds a workspace's components itself (not
/// through the `NROS_COMPONENT` factory), so it is the entry that holds the
/// constructor to the registration's CALLBACK_GROUPS: the scope is installed
/// BEFORE the constructor, cleared and checked AFTER it, and both precede the
/// `ok()` check that halts boot. A node that declared nothing gets none of it.
#[test]
fn an_rclcpp_node_is_constructed_under_its_declared_callback_groups() {
    let mut plan = fixture_plan_rclcpp(&[
        ("sub_pkg", "sub", "sub", "sub_pkg::Sub", "sub_pkg/Sub.hpp"),
        ("aux_pkg", "aux", "aux", "aux_pkg::Aux", "aux_pkg/Aux.hpp"),
    ]);
    plan.nodes[0].callback_groups = vec!["ctrl".into(), "telem".into()];
    let src = emit_typed(&plan).expect("rclcpp emit ok");
    let decl = "::rclcpp::detail::DeclaredCallbackGroups __nros_groups_0{\"|ctrl|telem|\", 0u};";
    let install = src.find(decl).expect("the declared list is installed");
    let ctor = src
        .find("__nros_comp_0 = ::rclcpp::detail::construct_component< ::sub_pkg::Sub>(__nros_comp_buf_0, __h);")
        .unwrap();
    let finish = src
        .find("::rclcpp::detail::finish_declared_callback_groups(*__nros_comp_0, __nros_groups_0);")
        .expect("the post-constructor check");
    let ok = src.find("if (!__nros_comp_0->ok())").unwrap();
    assert!(
        install < ctor && ctor < finish && finish < ok,
        "order; src:\n{src}"
    );
    assert!(
        !src.contains("__nros_groups_1"),
        "a node with no CALLBACK_GROUPS installs no scope"
    );
}

#[test]
fn typed_emit_no_sched_tasks_uses_plain_create_node() {
    // Guard: empty resolved_sched_tasks keeps byte-identical plain create (no seed, no sched).
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let src = emit_typed(&plan).expect("typed cpp no-sched-task emit ok");
    assert!(
        !src.contains("__nros_sc_ids"),
        "no-sched-task plan must not emit sc_ids"
    );
    assert!(
        !src.contains("nros_cpp_create_sched_context"),
        "no-sched-task plan must not emit sched_context_create"
    );
    assert!(
        !src.contains("nros_cpp_bind_node_name_sched"),
        "no-sched-task plan must not emit bind_node_name_sched"
    );
    assert!(
        src.contains("::rclcpp::create_node(__nros_node_0, \"talker\", \"/\")"),
        "no-sched-task plan must use plain create_node"
    );
    assert!(
        !src.contains(".sched("),
        "no-sched-task plan must not use NodeBuilder sched"
    );
}

/// Issue 1443 — the C++ pack passes the PLAN's namespace to `create_node`
/// (single executor) and `create_node_on` (a sched task's own), instead of
/// relying on either function's `nullptr` default.
///
/// Same three inputs and one answer as the C pack's twin: a real namespace
/// renders itself, `None` and `Some("")` render `"/"`, never `""`. Both
/// packs read `lower::node_namespace`, so they cannot answer differently —
/// which is the cross-language divergence the issue reported.
#[test]
fn typed_emit_creates_each_node_at_its_plan_namespace() {
    for (declared, rendered) in [
        (Some("/island"), "/island"),
        (Some("/a/b"), "/a/b"),
        (None, "/"),
        (Some(""), "/"),
    ] {
        let mut plan = fixture_plan_typed(&[(
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        )]);
        plan.nodes[0].namespace = declared.map(str::to_string);
        let src = emit_typed(&plan).expect("typed cpp emit ok");
        assert!(
            src.contains(&format!(
                "::rclcpp::create_node(__nros_node_0, \"talker\", \"{rendered}\")"
            )),
            "namespace {declared:?} must render as {rendered:?}; src:\n{src}"
        );
        assert!(
            !src.contains("::rclcpp::create_node(__nros_node_0, \"talker\", \"\")"),
            "an empty namespace must never reach the C++ edge; src:\n{src}"
        );
    }
}

/// The sched-task arm of the same rule — `create_node_on`, one sched task each.
#[test]
fn typed_emit_sched_task_creates_each_node_at_its_plan_namespace() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.nodes[0].namespace = Some("/island".into());
    // nodes[1] keeps `None`, so both arms appear in one render.
    let src = emit_typed(&plan).expect("typed cpp sched-task emit ok");
    assert!(
        src.contains("::rclcpp::create_node_on(__nros_node_0, executor, \"ctrl\", \"/island\")"),
        "tier-0 node must be created under its plan namespace; src:\n{src}"
    );
    assert!(
        src.contains("::rclcpp::create_node_on(__nros_node_1, executor, \"telem\", \"/\")"),
        "a node the plan gives no namespace stays at the root; src:\n{src}"
    );
}

// ---------------------------------------------------------------
// Issue 1003 — the boot wrapper has ONE derivation
// ---------------------------------------------------------------

/// The wrapper each board family gets. Written as a table because the bug
/// this replaces was a board missing from one of two hand-written branch
/// chains: a table makes an omission visible as a missing row.
#[test]
fn every_board_family_derives_its_boot_shape_once() {
    for (board, want) in [
        ("linux", BootShape::Host),
        ("linux", BootShape::Host),
        ("zephyr", BootShape::Kernel),
        ("nuttx", BootShape::App),
        ("freertos", BootShape::App),
        ("threadx", BootShape::App),
        ("threadx-linux", BootShape::App),
    ] {
        assert_eq!(
            boot_shape(board),
            want,
            "board '{board}' derived the wrong boot shape"
        );
    }
}

/// ThreadX's `startup.c` owns `main`, so its entry must be `nros_app_main`
/// — a host `int main` would be a second `main` in an image whose board
/// already defines one.
///
/// ThreadX is the one board the two former branch chains disagreed about,
/// and it is kept out of the per-sched-task chain by `Plan::executor_shape`: the
/// board has no `run_sched_tasks` (issue 1286). Pinning it
/// here means the shared derivation is right about it on its own terms,
/// rather than by an argument about a condition elsewhere.
#[test]
fn threadx_is_not_treated_as_a_host_board() {
    assert_ne!(
        boot_shape("threadx"),
        BootShape::Host,
        "ThreadX boots through the board's startup.c, so a host `int main` \
would collide with the one the board defines"
    );
    assert_eq!(boot_shape("threadx"), boot_shape("nuttx"));
}

/// The boards that DO have `run_sched_tasks` still emit it, each in its own
/// wrapper — the consolidation must not have narrowed what works.
#[test]
fn boards_with_run_sched_tasks_still_emit_their_own_wrapper() {
    for (board, wrapper) in [
        ("linux", "int main(int /*argc*/, char** /*argv*/) {"),
        ("zephyr", "int main(void) {"),
        (
            "nuttx",
            "extern \"C\" int nros_app_main(int /*argc*/, char** /*argv*/) {",
        ),
        (
            "freertos",
            "extern \"C\" int nros_app_main(int /*argc*/, char** /*argv*/) {",
        ),
    ] {
        let mut plan = fixture_plan_with_sched_tasks();
        plan.board = board.into();
        let src = emit_typed(&plan)
            .unwrap_or_else(|e| panic!("{board} multi-sched-task emit failed: {e}"));
        // phase-509 P9/P10 -- every board's sched task runner is its levels
        // runner.
        let runner = "::run_levels(";
        assert!(src.contains(runner), "{board} must still call {runner}");
        assert!(
            src.contains(wrapper),
            "{board} must be wrapped in `{wrapper}`"
        );
    }
}

/// Only the host board resolves its locator at runtime, so it is the one
/// that passes none. Both halves of that rule now come from one place.
#[test]
fn only_the_host_entry_omits_the_locator_argument() {
    let mut plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);

    plan.board = "linux".into();
    let host = emit_typed(&plan).expect("native emit ok");
    assert!(
        host.contains("run_components(nros_boot_config_node_name("),
        "the host entry passes no locator: {host}"
    );

    plan.board = "nuttx".into();
    let embedded = emit_typed(&plan).expect("nuttx emit ok");
    assert!(
        embedded.contains("run_components(NROS_ENTRY_LOCATOR, nros_boot_config_node_name("),
        "an embedded entry passes NROS_ENTRY_LOCATOR: {embedded}"
    );
}

// -----------------------------------------------------------------------
// phase-462 W1 (RFC-0052) -- the contract monitor table region.
// -----------------------------------------------------------------------

use crate::orchestration::model_ingest::{AgeRow, MonitorRow, render_monitor_rs};

fn monitor_fixture_rows() -> (Vec<MonitorRow>, Vec<AgeRow>) {
    (
        vec![MonitorRow {
            topic: "/chatter".into(),
            fqn: "/talker/chatter".into(),
            min_rate_hz_milli: 10_000,
            min_rate_tolerance_us: None,
            min_rate_note: None,
            max_latency_ms: 30,
            // phase10-B3 -- a route row: the trigger topic and its budget.
            route_trigger: "/trigger".into(),
            route_max_latency_ms: 25,
            route_deadline_ms: 0,
            reaction: String::new(),
            reaction_id: 0,
            mechanism: 0,
        }],
        vec![AgeRow {
            topic: "/chatter".into(),
            fqn: "/listener/chatter".into(),
            max_latency_ms: 0,
            max_outage_ms: 150,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            detector: true,
        }],
    )
}

/// The C++ entry bakes the SAME rows the Rust road renders into
/// `system_monitors.rs`, field for field, and installs them before the
/// first node exists.
#[test]
fn typed_emit_bakes_monitor_table_before_nodes() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let (rows, ages) = monitor_fixture_rows();
    let src = emit_typed_monitored(&plan, &rows, &ages).expect("monitored emit ok");
    let rust = render_monitor_rs(&rows, &ages);

    // Row parity, one row at a time: what the Rust table says, the C++
    // table says, in its own spelling.
    for r in &rows {
        let trigger = if r.route_trigger.is_empty() {
            "nullptr".to_string()
        } else {
            format!("\"{}\"", r.route_trigger)
        };
        let cpp_row = format!(
            "{{ \"{}\", \"{}\", {}u, {}u, {}, {}u }},",
            r.topic, r.fqn, r.min_rate_hz_milli, r.max_latency_ms, trigger, r.route_max_latency_ms
        );
        let rust_row = format!(
            "topic: {:?}, fqn: {:?}, min_rate_hz_milli: {}u32, min_rate_tolerance_us: None, \
             max_latency_ms: {}u32, route_trigger: {:?}, route_max_latency_ms: {}u32",
            r.topic,
            r.fqn,
            r.min_rate_hz_milli,
            r.max_latency_ms,
            r.route_trigger,
            r.route_max_latency_ms
        );
        assert!(
            src.contains(&cpp_row),
            "C++ row `{cpp_row}` missing; src:\n{src}"
        );
        assert!(
            rust.contains(&rust_row),
            "Rust row `{rust_row}` missing; rs:\n{rust}"
        );
    }
    for a in &ages {
        let cpp_row = format!(
            "{{ \"{}\", \"{}\", {}u, {}u, {}u, {}u }},",
            a.topic,
            a.fqn,
            a.max_latency_ms,
            a.max_outage_ms,
            a.discovery_allowance_ms,
            a.deadline_ms
        );
        let rust_row = format!(
            "topic: {:?}, fqn: {:?}, max_latency_ms: {}u32, max_outage_ms: {}u32",
            a.topic, a.fqn, a.max_latency_ms, a.max_outage_ms
        );
        assert!(
            src.contains(&cpp_row),
            "C++ age row `{cpp_row}` missing; src:\n{src}"
        );
        assert!(
            rust.contains(&rust_row),
            "Rust age row `{rust_row}` missing; rs:\n{rust}"
        );
    }
    assert_eq!(src.matches("__nros_mon_rows[1]").count(), 1, "{src}");
    assert_eq!(src.matches("__nros_age_rows[1]").count(), 1, "{src}");
    assert!(
        src.contains("__nros_mon_storage[1 * NROS_CPP_MONITOR_ROW_STORAGE]"),
        "{src}"
    );
    assert!(
        src.contains(".n_rows = 1u,") && src.contains(".n_ages = 1u,"),
        "{src}"
    );

    // Installed BEFORE entity creation, on the process-global executor.
    let install_at = src
        .find("nros_cpp_install_monitors(")
        .expect("install call");
    let create_at = src.find("::rclcpp::create_node(").expect("create_node");
    assert!(
        install_at < create_at,
        "install must precede create_node; src:\n{src}"
    );
    assert!(
        src.contains("void* __mexec = ::rclcpp::global_handle();"),
        "{src}"
    );
}

/// RFC-0052's zero-cost claim, at the source: no rows, no table, no
/// call -- and the TU is the byte-identical one the unmonitored emitter
/// produces (the goldens are that emitter's).
#[test]
fn typed_emit_no_monitor_rows_is_byte_identical() {
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let plain = emit_typed(&plan).expect("emit ok");
    let monitored = emit_typed_monitored(&plan, &[], &[]).expect("emit ok");
    assert_eq!(plain, monitored);
    assert!(!plain.contains("nros_cpp_install_monitors"), "{plain}");
    assert!(!plain.contains("nros_cpp_monitor_row_t"), "{plain}");
    assert!(!plain.contains("NROS_CPP_MONITOR_ROW_STORAGE"), "{plain}");
}

/// phase-503 -- a supervised route row bakes its deadline, reaction id and
/// mechanism after the route budget, names them in a comment, declares the
/// application's reaction hook weak and installs it after the table when the
/// application defines it. An unsupervised row renders as before (the
/// fixture's own row, checked by the test above).
#[test]
fn typed_emit_bakes_supervised_route_and_reaction_hook() {
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let (mut rows, ages) = monitor_fixture_rows();
    let plain = emit_typed_monitored(&plan, &rows, &ages).expect("emit ok");
    assert!(!plain.contains("nros_app_reaction_hook"), "{plain}");
    assert!(!plain.contains("route-deadline-runtime"), "{plain}");
    rows[0].route_deadline_ms = 25;
    rows[0].reaction = "/talker/brake_now".into();
    rows[0].reaction_id = 1;
    rows[0].mechanism = 1;
    let src = emit_typed_monitored(&plan, &rows, &ages).expect("emit ok");
    assert!(src.contains("\"/trigger\", 25u, 25u, 1u, 1u },"), "{src}");
    assert!(
        src.contains(
            "row 0 /talker/chatter: deadline 25 ms, reaction 1 (/talker/brake_now), mechanism timer"
        ),
        "{src}"
    );
    assert_eq!(src.matches("__attribute__((weak));").count(), 1, "{src}");
    let install_at = src.find("nros_cpp_install_monitors(").expect("install");
    let hook_at = src
        .find("nros_cpp_executor_set_reaction_hook(__mexec, &nros_app_reaction_hook, nullptr)")
        .expect("hook install");
    assert!(install_at < hook_at, "{src}");
    // The Rust road renders the same three fields.
    let rust = render_monitor_rs(&rows, &ages);
    assert!(
        rust.contains("route_deadline_ms: 25u32, reaction_id: 1u16, mechanism: 1u8"),
        "{rust}"
    );
}

/// The model's rows cover every node in the system; a row whose node this
/// entry does not construct is not this entry's to watch.
#[test]
fn typed_emit_keeps_only_rows_of_nodes_it_constructs() {
    let plan = fixture_plan_typed(&[(
        "talker_pkg",
        "talker",
        "talker",
        "talker_pkg::Talker",
        "talker_pkg/Talker.hpp",
    )]);
    let (rows, ages) = monitor_fixture_rows();
    // `ages` is `/listener/chatter`; no listener here.
    let src = emit_typed_monitored(&plan, &rows, &ages).expect("emit ok");
    assert!(src.contains("\"/talker/chatter\""), "{src}");
    assert!(!src.contains("\"/listener/chatter\""), "{src}");
    assert!(
        src.contains(".ages = nullptr,") && src.contains(".n_ages = 0u,"),
        "{src}"
    );
    assert!(!src.contains("__nros_age_rows"), "{src}");

    // Nothing of ours at all -> no region.
    let other = vec![MonitorRow {
        topic: "/x".into(),
        fqn: "/elsewhere/x".into(),
        min_rate_hz_milli: 1_000,
        min_rate_tolerance_us: None,
        min_rate_note: None,
        max_latency_ms: 0,
        route_trigger: String::new(),
        route_max_latency_ms: 0,
        route_deadline_ms: 0,
        reaction: String::new(),
        reaction_id: 0,
        mechanism: 0,
    }];
    let src = emit_typed_monitored(&plan, &other, &[]).expect("emit ok");
    assert_eq!(src, emit_typed(&plan).unwrap());
}

/// A namespaced node keys its rows by its full name.
#[test]
fn typed_emit_monitor_rows_match_namespaced_nodes() {
    let mut plan = fixture_plan_typed(&[("cm_pkg", "pub", "pub", "cm_pkg::Pub", "cm_pkg/Pub.hpp")]);
    plan.nodes[0].namespace = Some("/cm".into());
    let rows = vec![MonitorRow {
        topic: "/cm_header".into(),
        fqn: "/cm/pub/cm_header".into(),
        min_rate_hz_milli: 10_000,
        min_rate_tolerance_us: None,
        min_rate_note: None,
        max_latency_ms: 0,
        route_trigger: String::new(),
        route_max_latency_ms: 0,
        route_deadline_ms: 0,
        reaction: String::new(),
        reaction_id: 0,
        mechanism: 0,
    }];
    let src = emit_typed_monitored(&plan, &rows, &[]).expect("emit ok");
    assert!(
        src.contains("{ \"/cm_header\", \"/cm/pub/cm_header\", 10000u, 0u, nullptr, 0u },"),
        "{src}"
    );
}

/// phase-509 P9b -- a sched task setup that fails names its sched task and the node it
/// was building (`nros_cpp_report_setup_failure`) before it returns the code
/// the runner fails the boot with.
#[test]
fn typed_emit_sched_task_setup_reports_its_failing_node() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "zephyr".into();
    let src = emit_typed(&plan).expect("levels emit ok");
    let body = src
        .find("static int32_t __nros_entry_setup_sched_task_1_nodes(void* executor, const char** __nros_at)")
        .expect("the sched task's node body");
    let wrapper = src
        .find("static int32_t __nros_entry_setup_sched_task_1(void* executor)")
        .expect("the sched task's setup");
    assert!(
        src[body..wrapper].contains("*__nros_at = \"telem\";"),
        "the body names the node it builds; src:\n{src}"
    );
    assert!(
        src[wrapper..].contains("nros_cpp_report_setup_failure(\"low\", __nros_at, rc);"),
        "the wrapper reports sched task and node on failure; src:\n{src}"
    );
}

/// phase-509 P9b -- on a level runner (Zephyr: one executor per core) every
/// sched task's setup registers on the SAME executor, so a table per sched task would be
/// installed once per level, each replacing the last, and only the last
/// level's rows would be judged. The image's rows are ONE table, installed by
/// the boot level's setup (tier 0, which runs first), and no other level
/// installs one.
#[test]
fn typed_emit_levels_install_one_monitor_table() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.board = "zephyr".into();
    let row = |topic: &str, fqn: &str| MonitorRow {
        topic: topic.into(),
        fqn: fqn.into(),
        min_rate_hz_milli: 1_000,
        min_rate_tolerance_us: None,
        min_rate_note: None,
        max_latency_ms: 0,
        route_trigger: String::new(),
        route_max_latency_ms: 0,
        route_deadline_ms: 0,
        reaction: String::new(),
        reaction_id: 0,
        mechanism: 0,
    };
    let rows = vec![
        row("/cmd", "/ctrl/cmd"),
        row("/telemetry", "/telem/telemetry"),
    ];
    let src = emit_typed_monitored(&plan, &rows, &[]).expect("levels emit ok");
    assert!(
        src.contains("::rclcpp::board::ZephyrBoard::run_levels("),
        "a level image; src:\n{src}"
    );
    assert!(
        src.contains("__nros_mon_rows[2]"),
        "one table of both rows; src:\n{src}"
    );
    assert_eq!(
        src.matches("static const ::nros_cpp_monitor_row_t ")
            .count(),
        1,
        "no second table; src:\n{src}"
    );
    assert_eq!(
        src.matches("nros_cpp_install_monitors(").count(),
        1,
        "installed once; src:\n{src}"
    );
    let t0 = src
        .find("static int32_t __nros_entry_setup_sched_task_0_nodes(void* executor, const char** __nros_at)")
        .unwrap();
    let t1 = src
        .find("static int32_t __nros_entry_setup_sched_task_1_nodes(void* executor, const char** __nros_at)")
        .unwrap();
    assert!(
        src[t0..t1].contains("nros_cpp_install_monitors("),
        "by the boot level's setup; src:\n{src}"
    );
}

/// Issue 1535 — a Rust node's install takes a BARE `Executor`, and the C++
/// entry's handle is an nros-cpp CONTEXT whose executor sits behind a tag
/// word. The entry must unwrap it with `nros_cpp_executor_inner` on BOTH
/// setup paths; handing the context over directly SEGVed the mixed Zephyr
/// image on its first publish.
///
/// Asserted on the call's ARGUMENT, not on the presence of the helper: the
/// defect was the handle the install received.
#[test]
fn rust_node_install_receives_the_unwrapped_executor() {
    let mut plan = fixture_plan_typed(&[(
        "rust_pkg",
        "rust_one",
        "rust_one",
        "rust_pkg::Rust",
        "rust_pkg/Rust.hpp",
    )]);
    plan.nodes[0].lang = Some(Lang::Rust);
    let src = emit_typed(&plan).expect("rust-node cpp emit ok");
    assert!(
        src.contains("void* __rexec = ::nros_cpp_executor_inner(::rclcpp::global_handle());"),
        "the global handle must be unwrapped before a Rust install;\n{src}"
    );
    assert!(
        src.contains("__nros_component_rust_pkg_install(nullptr, __rexec, nullptr, nullptr, 0, \"rust_one\", nullptr, nullptr, 0, nullptr, 0);"),
        "the Rust install must receive the unwrapped executor;\n{src}"
    );
    assert!(
        !src.contains("_install(nullptr, __exec,")
            && !src.contains("_install(nullptr, executor,")
            && !src.contains("_install(nullptr, ::rclcpp::global_handle(),"),
        "a Rust install handed the nros-cpp context itself (issue 1535);\n{src}"
    );
}

/// Issue 2568 — a Rust node's launch `<param>` initials ride on its install,
/// because the component reads them with `ctx.param(name)` inside `register`,
/// which that call runs. The parameter-store seeds (`nros_cpp_declare_node_param`)
/// are not what `ctx.param` reads, so before this the Rust node in a C++ entry
/// saw every default. Asserted on the array AND on the call that passes it:
/// either half alone is the defect.
#[test]
fn rust_node_install_carries_its_launch_params() {
    let mut plan = fixture_plan_typed(&[(
        "rust_pkg",
        "rust_one",
        "rust_one",
        "rust_pkg::Rust",
        "rust_pkg/Rust.hpp",
    )]);
    plan.nodes[0].lang = Some(Lang::Rust);
    plan.nodes[0].params = vec![
        ("speed".into(), "2.5".into()),
        ("frame_id".into(), "base \"link\"".into()),
    ];
    let src = emit_typed(&plan).expect("rust-node cpp emit ok");
    assert!(
        src.contains(
            "static const char* const __nros_params_0[] = {\n            \"speed\", \"2.5\",\n            \"frame_id\", \"base \\\"link\\\"\",\n        };"
        ),
        "the Rust node's launch params must be baked as a flat C-string array;\n{src}"
    );
    assert!(
        src.contains(
            "__nros_component_rust_pkg_install(nullptr, __rexec, nullptr, __nros_params_0, 2, \"rust_one\", nullptr, nullptr, 0, nullptr, 0);"
        ),
        "the Rust install must receive the node's launch params;\n{src}"
    );
    assert!(
        src.contains(
            "int32_t __nros_component_rust_pkg_install(const void* node, void* executor, \
             void* self, const char* const* params, size_t n_params, const char* name, \
             const char* ns, const char* const* remaps, size_t n_remaps, \
             const ::nros_cpp_qos_override_t* qos_overrides, size_t n_qos_overrides);"
        ),
        "the install prototype must declare the params array;\n{src}"
    );
}

/// Issue 2590 -- a Rust node's launch `<node name= namespace=>` and its
/// launch remaps ride on its install too. Before, the seam carried neither, so
/// the node took its `NodeOptions` name and every remap was dropped while the
/// `nros::main!` road applied both.
#[test]
fn rust_node_install_carries_its_launch_identity_and_remaps() {
    let mut plan = fixture_plan_typed(&[(
        "rust_pkg",
        "rust_one",
        "rust_one",
        "rust_pkg::Rust",
        "rust_pkg/Rust.hpp",
    )]);
    plan.nodes[0].lang = Some(Lang::Rust);
    plan.nodes[0].name = Some("driver".into());
    plan.nodes[0].namespace = Some("/robot".into());
    plan.nodes[0].remaps = vec![("chatter".into(), "/robot/out".into())];
    let src = emit_typed(&plan).expect("rust-node cpp emit ok");
    assert!(
        src.contains(
            "static const char* const __nros_remaps_0[] = {\n            \"chatter\", \"/robot/out\",\n        };"
        ),
        "the Rust node's launch remaps must be baked as a flat C-string array;\n{src}"
    );
    assert!(
        src.contains(
            "__nros_component_rust_pkg_install(nullptr, __rexec, nullptr, nullptr, 0, \"driver\", \"/robot\", __nros_remaps_0, 1, nullptr, 0);"
        ),
        "the Rust install must receive the launch name, namespace and remaps;\n{src}"
    );
}

/// Issue 1535 — the sched-task path hands each sched task's own `executor`, which is a
/// context too.
#[test]
fn rust_node_install_on_a_sched_task_receives_the_unwrapped_executor() {
    let mut plan = fixture_plan_with_sched_tasks();
    plan.nodes[1].lang = Some(Lang::Rust);
    let src = emit_typed(&plan).expect("sched-task rust-node cpp emit ok");
    assert!(
        src.contains("static int32_t __nros_entry_setup_sched_task_1(void* executor)"),
        "expected the sched-task path;\n{src}"
    );
    assert!(
        src.contains("void* __rexec = ::nros_cpp_executor_inner(executor);"),
        "a sched task's handle must be unwrapped before a Rust install;\n{src}"
    );
    assert!(
        src.contains("__nros_component_telem_pkg_install(nullptr, __rexec, nullptr, nullptr, 0, \"telem\", nullptr, nullptr, 0, nullptr, 0);")
            && !src.contains("_install(nullptr, executor,"),
        "the Rust install must receive the unwrapped sched task executor;\n{src}"
    );
}

/// rlm v0.3.13 -- a hazard's `requirement` is baked as a comment right above
/// its row in the C++ pack too.
#[test]
fn typed_emit_carries_a_hazards_requirement_beside_its_row() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let (rows, ages) = monitor_fixture_rows();
    let model = super::hazard_fixture_model_with_requirement();
    let (src, _) = super::emit_typed_monitored_lowered(
        Lang::Cpp,
        &plan,
        &rows,
        &ages,
        Some(&model),
        &[],
        &super::ModeSchedTask::default(),
    )
    .expect("hazard emit ok");
    let at = src
        .find("    /* requirement: SR-7 (hara.md) */\n    { \"d.launch.xml/chatter_lost\"")
        .unwrap_or_else(|| panic!("requirement comment above the row; src:\n{src}"));
    assert!(src[..at].contains("__nros_hz_rows["), "{src}");
}

/// phase-462 W3b -- a hazard whose guard topic both rows watch is baked as
/// rows, guards and members over THOSE rows (age 0, rate 0), with storage
/// sized by all three counts, and installed after the monitor tables.
#[test]
fn typed_emit_bakes_the_hazard_table_after_the_monitors() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let (rows, ages) = monitor_fixture_rows();
    let model = super::hazard_fixture_model();
    let (src, _) = super::emit_typed_monitored_lowered(
        Lang::Cpp,
        &plan,
        &rows,
        &ages,
        Some(&model),
        &[],
        &super::ModeSchedTask::default(),
    )
    .expect("hazard emit ok");
    assert!(
        src.contains("{ 0u, 0u },") && !src.contains("{ 1u, 0u },"),
        "members: the reacting age row 0 alone, never a rate row (K16); src:\n{src}"
    );
    assert!(
        src.contains(
            "{ \"d.launch.xml/chatter_lost\", 400u, 0u, __nros_hz_monitors_0, 1u, 65535u, 0u, nullptr, 0u },"
        ),
        "hazard row (no safe_state: no sink; no rungs: no route); src:\n{src}"
    );
    assert!(src.contains("alignas(8) static unsigned char __nros_hz_storage[1 * NROS_CPP_HAZARD_ROW_STORAGE + 1 * NROS_CPP_HAZARD_MONITOR_STORAGE + 1 * NROS_CPP_HAZARD_MEMBER_STORAGE + 0 * NROS_CPP_HAZARD_RUNG_STORAGE];"), "{src}");
    let monitors = src
        .find("nros_cpp_install_monitors(")
        .expect("monitor install");
    let hazards = src
        .find("nros_cpp_install_hazards(")
        .expect("hazard install");
    assert!(hazards > monitors, "{src}");
    // The same rows without the model bake no hazard.
    let plain = emit_typed_monitored(&plan, &rows, &ages).expect("plain emit ok");
    assert!(!plain.contains("nros_cpp_install_hazards"), "{plain}");
}

/// phase-462 W3c -- a hazard reacting through a path that states a
/// `safe_state` carries that path's reaction id, and the entry declares the
/// weak `nros_app_reaction_hook` and installs it so the detection can start
/// the safe state.
#[test]
fn typed_emit_wires_a_hazards_safe_state_reaction_to_the_hook() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let (rows, ages) = monitor_fixture_rows();
    let model = super::hazard_fixture_model_reacting(true);
    let (src, _) = super::emit_typed_monitored_lowered(
        Lang::Cpp,
        &plan,
        &rows,
        &ages,
        Some(&model),
        &[],
        &super::ModeSchedTask::default(),
    )
    .expect("hazard emit ok");
    assert!(
        src.contains("__nros_hz_monitors_0, 1u, 0u, 1u, __nros_hz_rungs_0, 1u },")
            && src.contains("{ 65535u, 0u, 13u, 2u, __nros_hz_starts_0_0, 1u, \"react\" },")
            && src.contains("{ 0u, 0u },"),
        "sink rate row 0, reaction id 1, one floor rung (no mode, level \"react\") on rate row 0 at 13 ms \
         whose clock starts at the listener's age row; src:\n{src}"
    );
    assert!(
        src.contains("extern \"C\" void nros_app_reaction_hook"),
        "{src}"
    );
    assert!(
        src.contains("reaction 1"),
        "the reaction table comment; src:\n{src}"
    );
    assert!(src.contains("nros_cpp_install_hazards("), "{src}");
    assert!(
        src.contains("nros_cpp_executor_set_reaction_hook("),
        "{src}"
    );
}

/// phase-462 W4b -- a contract mode bakes its numbers for the table's rows,
/// row for row, installs them after the monitor tables, and names its id.
#[test]
fn typed_emit_bakes_a_modes_numbers_after_the_monitors() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let (rows, ages) = monitor_fixture_rows();
    let mut relaxed = rows.clone();
    for r in &mut relaxed {
        r.max_latency_ms = 77;
    }
    let mut slow = ages.clone();
    for a in &mut slow {
        a.max_outage_ms = 999;
    }
    let modes = vec![("degraded-safe".to_string(), relaxed, slow)];
    let (src, _) = super::emit_typed_monitored_lowered(
        Lang::Cpp,
        &plan,
        &rows,
        &ages,
        None,
        &modes,
        &super::ModeSchedTask::default(),
    )
    .expect("mode emit ok");
    assert!(src.contains("#define NROS_MODE_DEGRADED_SAFE 1u"), "{src}");
    assert!(
        src.contains("static const ::nros_cpp_mode_row_t __nros_mode_rows_1["),
        "{src}"
    );
    assert!(src.contains(", 77u, "), "the mode's latency; src:\n{src}");
    assert!(
        src.contains("{ 0u, 999u },"),
        "the mode's outage; src:\n{src}"
    );
    assert!(src.contains("alignas(8) static unsigned char __nros_mode_storage[(1 + 1) * (NROS_CPP_MODE_TABLE_STORAGE + 0 * NROS_CPP_MODE_DEADLINE_STORAGE) + 1 * "), "{src}");
    let monitors = src
        .find("nros_cpp_install_monitors(")
        .expect("monitor install");
    let modes_at = src.find("nros_cpp_install_modes(").expect("mode install");
    assert!(modes_at > monitors, "{src}");
    // No modes: nothing of this.
    let (plain, _) = super::emit_typed_monitored_lowered(
        Lang::Cpp,
        &plan,
        &rows,
        &ages,
        None,
        &[],
        &super::ModeSchedTask::default(),
    )
    .expect("plain emit ok");
    assert!(
        !plain.contains("NROS_MODE_") && !plain.contains("nros_cpp_install_modes"),
        "{plain}"
    );
}

/// A mode whose numbers equal the base's bakes no rows of its own: the entry
/// hands `nros_cpp_install_modes` NULL / 0, which aliases the base table, and
/// sizes the storage for the modes with rows of their own only. A mode that
/// differs in its rates but not its ages bakes its rows and aliases the ages.
#[test]
fn typed_emit_aliases_a_mode_equal_to_the_base() {
    let plan = fixture_plan_typed(&[
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
        (
            "listener_pkg",
            "listener",
            "listener",
            "listener_pkg::Listener",
            "listener_pkg/Listener.hpp",
        ),
    ]);
    let (rows, ages) = monitor_fixture_rows();
    let mut relaxed = rows.clone();
    for r in &mut relaxed {
        r.max_latency_ms = 77;
    }
    let modes = vec![
        ("relaxed".to_string(), relaxed, ages.clone()),
        ("same".to_string(), rows.clone(), ages.clone()),
    ];
    let (src, _) = super::emit_typed_monitored_lowered(
        Lang::Cpp,
        &plan,
        &rows,
        &ages,
        None,
        &modes,
        &super::ModeSchedTask::default(),
    )
    .expect("mode emit ok");
    assert!(src.contains("#define NROS_MODE_SAME 2u"), "{src}");
    let same = src.contains("__nros_mode_rows_2[") || src.contains("__nros_mode_ages_2[");
    assert!(
        !same,
        "the mode equal to the base bakes no rows; src:\n{src}"
    );
    assert!(
        src.contains("{ nullptr, 0u, nullptr, 0u, "),
        "it aliases both base tables; src:\n{src}"
    );
    assert!(
        src.contains("static const ::nros_cpp_mode_row_t __nros_mode_rows_1["),
        "the differing mode bakes its rows; src:\n{src}"
    );
    assert!(src.contains(", 77u, "), "{src}");
    assert!(
        !src.contains("__nros_mode_ages_1["),
        "and aliases the ages it shares; src:\n{src}"
    );
    let storage = format!(
        "alignas(8) static unsigned char __nros_mode_storage[(2 + 1) * (NROS_CPP_MODE_TABLE_STORAGE + 0 * NROS_CPP_MODE_DEADLINE_STORAGE) + 1 * {r} * NROS_CPP_MODE_ROW_STORAGE + 0 * {a} * NROS_CPP_MODE_AGE_STORAGE];",
        r = rows.len(),
        a = ages.len()
    );
    assert!(src.contains(&storage), "want `{storage}`; src:\n{src}");
}

/// GitHub #6930 -- an `rclcpp` component whose registration names no header
/// (upstream's `rclcpp_components_register_node`) is constructed through the
/// factory its own translation unit defines. Two such classes in one image:
/// the entry includes no header for either, forward-declares each class and
/// its `construct_static` specialization once, and holds each node as the
/// node it is.
#[test]
fn a_component_registered_by_name_is_constructed_through_its_factory() {
    let mut plan = fixture_plan_rclcpp(&[
        (
            "decider",
            "decider_node",
            "decider",
            "autoware::cmd::Decider",
            "",
        ),
        ("stop", "stop_node", "stop", "autoware::stop::Stop", ""),
        (
            "talker_pkg",
            "talker",
            "talker",
            "talker_pkg::Talker",
            "talker_pkg/Talker.hpp",
        ),
    ]);
    for n in &mut plan.nodes[..2] {
        n.class_header = None;
        n.class_factory = true;
    }
    let src = emit_typed(&plan).unwrap();
    assert!(
        src.contains("#include <rclcpp_components/register_node_macro.hpp>"),
        "{src}"
    );
    assert!(src.contains("#include \"talker_pkg/Talker.hpp\""), "{src}");
    assert!(!src.contains("#include \"\""), "{src}");
    for (fwd, class) in [
        (
            "namespace autoware { namespace cmd { class Decider; } }",
            "autoware::cmd::Decider",
        ),
        (
            "namespace autoware { namespace stop { class Stop; } }",
            "autoware::stop::Stop",
        ),
    ] {
        assert_eq!(src.matches(fwd).count(), 1, "{fwd}\n{src}");
        let decl = format!(
            "::rclcpp::Node* nros_ament_component_detail::construct_static< ::{class}>(const ::rclcpp::NodeHandle& handle, const char* name);"
        );
        assert_eq!(src.matches(&decl).count(), 1, "{decl}\n{src}");
        assert!(
            !src.contains(&format!("sizeof(::{class})")),
            "no entry storage for {class}"
        );
    }
    assert!(
        src.contains("static ::rclcpp::Node* __nros_comp_0 = nullptr;"),
        "{src}"
    );
    assert!(
        src.contains("static ::rclcpp::Node* __nros_comp_1 = nullptr;"),
        "{src}"
    );
    assert!(
        src.contains("__nros_comp_0 = ::nros_ament_component_detail::construct_static< ::autoware::cmd::Decider>(__h, \"decider\");"),
        "{src}"
    );
    // The header-registered one keeps its own storage, as before.
    assert!(src.contains("sizeof(::talker_pkg::Talker)"), "{src}");
}

/// GitHub #6930 -- the factory holds ONE node of its class, so an image that
/// launches two is refused, naming the class, both nodes and the remedy.
#[test]
fn two_nodes_of_one_factory_built_class_are_refused() {
    let mut plan = fixture_plan_rclcpp(&[
        (
            "decider",
            "decider_node",
            "left",
            "autoware::cmd::Decider",
            "",
        ),
        (
            "decider",
            "decider_node",
            "right",
            "autoware::cmd::Decider",
            "",
        ),
    ]);
    for n in &mut plan.nodes {
        n.class_header = None;
        n.class_factory = true;
    }
    let e = emit_typed(&plan).unwrap_err();
    for want in ["`autoware::cmd::Decider`", "`/left`", "`/right`", "HEADER"] {
        assert!(e.contains(want), "{want} not in {e}");
    }
}

/// GitHub #7692 -- a node registered with `rclcpp_components_register_node`
/// (or `autoware_agnocast_wrapper_register_node`, which forwards to it) is an
/// rclcpp-shape class built through its factory, with no declared callback
/// groups. `group_tasks = { default = "<task>" }` places the whole node: from
/// the binding through `resolve_plan_sched` to the rendered entry, it is
/// built in its task's setup and its task's group filter names it, on the
/// host and on FreeRTOS.
#[test]
fn a_stock_registered_node_is_placed_by_its_default_group() {
    use crate::orchestration::cargo_metadata_schema::{SchedTaskDef, SchedTaskRtosSpec};
    use nros_orchestration_ir::DEFAULT_CALLBACK_GROUP as DEFAULT;

    let spec = |priority: i64| SchedTaskRtosSpec {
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
    };
    let task = |period_us: u64, posix: i64, freertos: i64| SchedTaskDef {
        spin_period_us: Some(period_us),
        posix: Some(spec(posix)),
        freertos: Some(spec(freertos)),
        ..Default::default()
    };
    for (board, rtos, runner) in [
        ("linux", "posix", "LinuxBoard::run_levels("),
        ("freertos", "freertos", "FreertosBoard::run_levels("),
    ] {
        let mut plan = fixture_plan_rclcpp(&[
            ("stock_pkg", "stock_node", "stock", "stock_pkg::Stock", ""),
            ("other_pkg", "other_node", "other", "other_pkg::Other", ""),
        ]);
        plan.board = board.into();
        for (n, t) in plan.nodes.iter_mut().zip(["low", "high"]) {
            n.class_header = None;
            n.class_factory = true;
            n.group_tasks =
                std::collections::BTreeMap::from([(DEFAULT.to_string(), t.to_string())]);
        }
        plan.sched_tasks = std::collections::BTreeMap::from([
            ("high".to_string(), task(10_000, 80, 3)),
            ("low".to_string(), task(100_000, 10, 1)),
        ]);
        crate::codegen::entry::resolve_plan_sched(&mut plan, rtos).expect("resolves");
        let src = emit_typed(&plan).expect("rclcpp emit ok");

        // high is task 0, low task 1: each filter names its node's default group.
        for (i, node) in [(0, "other"), (1, "stock")] {
            let groups =
                format!("__nros_sched_task_{i}_groups[] = {{\"{node}\", \"/\", \"{DEFAULT}\", }};");
            assert!(
                src.contains(&groups),
                "{board}: missing `{groups}`; src:\n{src}"
            );
            let setup = src
                .find(&format!("__nros_entry_setup_sched_task_{i}_nodes("))
                .expect("the task's setup");
            let next = src[setup..]
                .find("static int32_t __nros_entry_setup_sched_task_")
                .map_or(src.len(), |o| setup + o);
            let built = format!("*__nros_at = \"{node}\";");
            assert!(
                src[setup..next].contains(&built),
                "{board}: {node} is not built in task {i}'s setup; src:\n{src}"
            );
        }
        assert!(
            src.contains(runner),
            "{board}: runner `{runner}`; src:\n{src}"
        );
    }
}
