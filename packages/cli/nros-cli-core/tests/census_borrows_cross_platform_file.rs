//! The census producer's model takes its supervision terms from a
//! board's platform file.
//!
//! The fixture is a bringup with a host image beside a Zephyr image of the
//! same launch and arguments, and a contract that supervises budgets. Only
//! the board states the supervision terms (`<stem>.system.zephyr.yaml`); the
//! host has nothing to state, because the host image there only takes the
//! census and never runs a monitor. `nros configure` used to refuse the host
//! model for want of a tick, which left the user to drop the host image and
//! with it the census check of every board build.
//!
//! One test function: the steps are ordered and the resolver override is
//! process-global.
//!
//! Run with:
//! `cargo test --manifest-path packages/cli/Cargo.toml --test census_borrows_cross_platform_file`

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
};

use clap::Parser;
use nros_cli_core::cmd::Cmd;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

fn nros(argv: &[&str]) -> Result<(), String> {
    let mut full = vec!["nros"];
    full.extend_from_slice(argv);
    let cli = Cli::try_parse_from(&full).map_err(|e| e.to_string())?;
    nros_cli_core::run(cli.cmd).map_err(|e| format!("{e:?}"))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), &dest).unwrap();
        }
    }
}

/// A scratch copy of the fixture under the repo's gitignored `tmp/`.
fn scratch_workspace(tag: &str) -> PathBuf {
    let ws = repo_root().join("tmp").join(format!(
        "census-borrow-{tag}-{}-{}",
        std::process::id(),
        common::unique_stamp()
    ));
    let _ = fs::remove_dir_all(&ws);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/census_borrow");
    copy_tree(&fixture, &ws);
    ws
}

/// `nros sync` up to and including model resolution.
///
/// Sync goes on to configure each image, and this fixture has no code
/// packages, so those images are reported as not configured. That later stage
/// is not under test: only a resolver refusal counts as a failure here.
fn resolve_models(ws: &Path) -> Result<(), String> {
    match sync(ws) {
        Err(e) if e.contains("nros-launch-resolve failed") => Err(e),
        _ => Ok(()),
    }
}

fn sync(ws: &Path) -> Result<(), String> {
    let models = ws.join("build/nros/models");
    nros(&[
        "sync",
        ws.to_str().unwrap(),
        "--model-dir",
        models.to_str().unwrap(),
    ])
}

/// The `meta.inputs[].path` a model records.
fn recorded_inputs(model: &Path) -> Vec<String> {
    let text = fs::read_to_string(model).unwrap();
    let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
    doc["meta"]["inputs"]
        .as_sequence()
        .map(|s| {
            s.iter()
                .filter_map(|i| i["path"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_census_model_borrows_the_boards_supervision_terms() {
    common::isolate_model_discovery();
    let resolver = common::pinned_launch_resolver();
    // SAFETY: once, before any verb runs; every reader is this process's own
    // `run_sync` (see `refused_resolve_leaves_no_model.rs`).
    unsafe {
        std::env::set_var("NROS_LAUNCH_RESOLVE", &resolver);
        std::env::set_var("NROS_SKIP_STALE_CHECK", "1");
    }

    // CONTROL -- a host image alone has no board to borrow from: the host
    // resolve is refused for want of a tick, with the host-only remedy.
    let alone = scratch_workspace("alone");
    let system = alone.join("src/demo_bringup/system.toml");
    let text = fs::read_to_string(&system).unwrap();
    let host_only = text.replace("[image.zephyr]\nboard = \"zephyr\"\n", "");
    assert_ne!(host_only, text, "the fixture states the board image");
    fs::write(&system, host_only).unwrap();
    let err = resolve_models(&alone).expect_err("a host image alone states no supervision tick");
    assert!(
        err.contains("supervised-fit") && err.contains("the detection delay is unknown"),
        "the refusal is the tick refusal:\n{err}"
    );
    assert!(
        !err.contains("census producer"),
        "a host image alone is not a census producer:\n{err}"
    );
    let _ = fs::remove_dir_all(&alone);

    // THE CASE -- host image beside the board image: configure succeeds and
    // writes both models.
    let ws = scratch_workspace("beside");
    let dir = ws.join("build/nros/models/demo_bringup");
    let host = dir.join("system_model.yaml");
    let cross = dir.join("system_model.zephyr.yaml");
    resolve_models(&ws).expect("the census model resolves against the board's platform file");
    assert!(
        host.is_file(),
        "the host (census) model: {}",
        host.display()
    );
    assert!(cross.is_file(), "the board model: {}", cross.display());
    assert!(
        !nros_cli_core::model_gate::marker_path(&host).exists(),
        "no refusal marker beside the host model"
    );

    // The borrowed file is a recorded input of the host model, so an edit
    // to it re-resolves the census model.
    let platform = "launch/bringup.system.zephyr.yaml";
    let inputs = recorded_inputs(&host);
    assert!(
        inputs.iter().any(|p| p.ends_with(platform)),
        "the host model records the board's platform file: {inputs:?}"
    );
    let bringup = ws.join("src/demo_bringup");
    assert_eq!(
        nros_cli_core::model_gate::provenance_stale(&host, Some(bringup.as_path())),
        None,
        "fresh after the sync that wrote it"
    );
    let file = bringup.join(platform);
    let terms = fs::read_to_string(&file).unwrap();
    fs::write(&file, terms.replace("switch: 0.05ms", "switch: 0.06ms")).unwrap();
    assert!(
        nros_cli_core::model_gate::provenance_stale(&host, Some(bringup.as_path())).is_some(),
        "an edit of the borrowed platform file makes the census model stale"
    );
    resolve_models(&ws).expect("the edited board file still states the terms");
    assert_eq!(
        nros_cli_core::model_gate::provenance_stale(&host, Some(bringup.as_path())),
        None,
        "the re-resolve recorded the edited file"
    );

    let _ = fs::remove_dir_all(&ws);
}
