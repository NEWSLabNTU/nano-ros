//! A component registers under its executable's name; a contract describes the
//! node by the name the launch tree gives it. When the two differ (upstream's
//! `<x>_node` executable running `Node("<x>")`), the contract reaches the
//! component through the launch node that runs it.
//!
//! The unit tests in `entity_inventory.rs` feed a hand-written model. This one
//! produces it the way a build does: the pinned `nros-launch-resolve` over a
//! launch file and its contract sidecar.
//!
//! Run with: `cargo test --manifest-path packages/cli/Cargo.toml --test launch_node_exec_rename`

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
};

use nros_cli_core::entity_inventory::{
    ComponentEntities, Declaration, Derivation, EntityInventory,
};
use ros_launch_manifest_model::SystemModel;

/// The registered component, as `nros-metadata.json` gives it: named, and
/// stating nothing it creates.
fn registered(pkg: &str, component: &str) -> EntityInventory {
    let mut inv = EntityInventory::new("nros-metadata.json");
    inv.insert(ComponentEntities {
        pkg: pkg.into(),
        component: component.into(),
        class: component.into(),
        declaration: Declaration::Absent,
    });
    inv
}

fn contract(stem: &str) -> EntityInventory {
    let m = resolve(stem);
    let dump = format!("{:#?}\n{:#?}", m.structure.nodes, m.contracts);
    EntityInventory::from_model(
        "contract",
        &nros_orchestration_ir::overlay::LoadedModel::bare(m),
    )
    .unwrap_or_else(|| panic!("the fixture authors a contract, and the model has none:\n{dump}"))
}

#[test]
fn an_executable_named_component_takes_its_launch_nodes_contract() {
    let merged =
        registered("op_pkg", "stop_mode_operator_node").merged_per_kind_max(&contract("renamed"));
    let d = merged.derive();
    assert!(
        d.knobs().is_some(),
        "the contract describes the node this component runs as, so the pools \
         derive: {d:?}"
    );
}

#[test]
fn an_executable_two_launch_nodes_run_refuses_naming_both() {
    let merged = registered("op_pkg", "op_node").merged_per_kind_max(&contract("twice"));
    match merged.derive() {
        Derivation::Refused { reason } => assert!(
            reason.contains("op_pkg::op_node is run by 2 launch nodes (left, right)"),
            "{reason}"
        ),
        other => panic!("an ambiguous pairing must refuse: {other:?}"),
    }
}

fn resolve(stem: &str) -> SystemModel {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root");
    let resolver = common::pinned_launch_resolver();
    let bringup = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exec_rename");
    let out = temp_output(repo, stem);
    fs::create_dir_all(&out).expect("create model out dir");
    let model = out.join("system_model.yaml");
    let output = std::process::Command::new(&resolver)
        .arg(bringup.join(format!("launch/{stem}.launch.xml")))
        .arg("--bringup-root")
        .arg(&bringup)
        .arg("-o")
        .arg(&model)
        .output()
        .expect("spawn nros-launch-resolve");
    assert!(
        output.status.success(),
        "nros-launch-resolve failed for {stem}:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&model).expect("read the resolved model");
    let _ = fs::remove_dir_all(&out);
    SystemModel::from_yaml_str(&text).expect("the resolved model parses")
}

/// Unique scratch dir under the repo's gitignored `tmp/`.
fn temp_output(repo: &Path, name: &str) -> PathBuf {
    let stamp = common::unique_stamp();
    let dir = repo
        .join("tmp")
        .join(format!("exec-rename-{name}-{}-{stamp}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}
