//! A parameter file's integer and boolean mapping keys reach the generated
//! entry as name segments, as rcl's YAML parser reads them:
//! `inputs_names: {11: stop}` is the parameter `inputs_names.11`.
//!
//! Produced the way a build does: the pinned `nros-launch-resolve` over a
//! launch file that loads a parameter file, then `baked_params`, the one
//! projection a firmware entry, `nros::main!` and the metadata probe read.
//!
//! Run with: `cargo test --manifest-path packages/cli/Cargo.toml --test launch_param_int_keys`

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
};

use nros_orchestration_ir::launch_param_text::baked_params;
use ros_launch_manifest_model::SystemModel;

#[test]
fn integer_and_boolean_keys_are_baked_as_name_segments() {
    let m = resolve("gate");
    let fqn = "/control_command_gate";
    let inst = m
        .structure
        .nodes
        .get(fqn)
        .unwrap_or_else(|| panic!("the fixture launches {fqn}: {:#?}", m.structure.nodes));
    let baked = baked_params(inst, fqn);
    let get = |k: &str| baked.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    // The precondition: the file reached the node at all.
    assert_eq!(
        get("rate"),
        Some("10"),
        "the parameter file must reach the node: {baked:?}"
    );
    assert_eq!(get("inputs_names.11"), Some("stop"), "{baked:?}");
    assert_eq!(get("inputs_names.12"), Some("main"), "{baked:?}");
    assert_eq!(get("inputs_names.13"), Some("remote"), "{baked:?}");
    assert_eq!(get("flags.true"), Some("enabled"), "{baked:?}");
}

fn resolve(stem: &str) -> SystemModel {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root");
    let resolver = common::pinned_launch_resolver();
    let bringup = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/param_int_keys");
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
    let dir = repo.join("tmp").join(format!(
        "param-int-keys-{name}-{}-{stamp}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}
