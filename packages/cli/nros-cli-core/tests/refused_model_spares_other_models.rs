//! #7592 -- a refused launch file refuses its own consumers, and only those.
//!
//! A package with several contracted launch files had every model of it
//! blocked by one refusal: sync stopped at the first refused resolve, so the
//! launch files after it were never resolved and no image of the package
//! could build, even one that never launches the refused file. A refused
//! resolve already leaves a marker that every model door refuses on; sync
//! now records the refusal and resolves the rest, and `nros configure` (and
//! its old alias `nros sync`) reports every refused model once it is done.
//!
//! The fixture is `refused_resolve` with three more launch files: two whose
//! contracts the resolver refuses (`a_floor`, `b_floor`, sorted ahead of the
//! clean one so a sync that stops at its first refusal never reaches it) and
//! one that resolves (`c_clean`).
//!
//! Run with:
//! `cargo test --manifest-path packages/cli/Cargo.toml --test refused_model_spares_other_models`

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

/// A model door: `ws entity-inventory` reads a model through
/// `model_gate::verify`, as every image's planning does.
fn inventory(ws: &Path, model: &Path, tag: &str) -> Result<(), String> {
    nros(&[
        "ws",
        "entity-inventory",
        "--metadata",
        ws.join("nros-metadata.json").to_str().unwrap(),
        "--model",
        model.to_str().unwrap(),
        "--output-dir",
        ws.join("out").join(tag).to_str().unwrap(),
    ])
}

#[test]
fn a_refused_launch_file_refuses_only_its_own_model() {
    common::isolate_model_discovery();
    let resolver = common::pinned_launch_resolver();
    // SAFETY: once, before any verb runs; see refused_resolve_leaves_no_model.
    unsafe {
        std::env::set_var("NROS_LAUNCH_RESOLVE", &resolver);
        std::env::set_var("NROS_SKIP_STALE_CHECK", "1");
    }

    let ws = repo_root().join("tmp").join(format!(
        "refused-spares-{}-{}",
        std::process::id(),
        common::unique_stamp()
    ));
    let _ = fs::remove_dir_all(&ws);
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/refused_resolve"),
        &ws,
    );
    let launch = ws.join("src/demo_bringup/launch");
    let xml = fs::read_to_string(launch.join("system.launch.xml")).unwrap();
    let good = fs::read_to_string(launch.join("system.contract.yaml")).unwrap();
    let bad = good.replace("depth: 4", "depht: 4");
    assert_ne!(good, bad, "the fixture states the line the test breaks");
    for (stem, contract) in [("a_floor", &bad), ("b_floor", &bad), ("c_clean", &good)] {
        fs::write(launch.join(format!("{stem}.launch.xml")), &xml).unwrap();
        fs::write(launch.join(format!("{stem}.contract.yaml")), contract).unwrap();
    }

    let models = ws.join("build/nros/models");
    let model = |stem: &str| models.join("demo_bringup").join(format!("{stem}.yaml"));
    let marker = |stem: &str| nros_cli_core::model_gate::marker_path(&model(stem));
    let name = |p: PathBuf| p.file_name().unwrap().to_str().unwrap().to_string();

    let err = nros(&[
        "configure",
        ws.to_str().unwrap(),
        "--model-dir",
        models.to_str().unwrap(),
    ])
    .expect_err("a refused model fails `nros configure`");

    // Every refusal is reported, not only the first.
    for stem in ["a_floor_model", "b_floor_model"] {
        assert!(marker(stem).is_file(), "{stem} is marked refused");
        assert!(
            err.contains(&name(marker(stem))),
            "sync's error names {stem}'s marker:\n{err}"
        );
    }
    assert!(
        err.contains("2 SystemModel(s) refused"),
        "sync counts both refusals:\n{err}"
    );

    // The clean launch files resolved, past the refusals.
    for stem in ["system_model", "c_clean_model"] {
        assert!(
            model(stem).is_file(),
            "{stem} resolved although other launch files were refused"
        );
        assert!(!marker(stem).exists(), "{stem} carries no refusal");
        inventory(&ws, &model(stem), stem)
            .unwrap_or_else(|e| panic!("a consumer of the clean {stem} must accept it:\n{e}"));
    }

    // A consumer of a refused model is refused, naming the marker.
    let e = inventory(&ws, &model("a_floor_model"), "a_floor")
        .expect_err("a consumer of a refused model refuses it");
    assert!(
        e.contains("refused by its producer") && e.contains(&name(marker("a_floor_model"))),
        "the consumer names the marker:\n{e}"
    );

    let _ = fs::remove_dir_all(&ws);
}
