//! Issue #5456 -- `--all` on a Zephyr line some boards do not build on.
//!
//! `just setup` with `NROS_ZEPHYR_VERSION=4.4` asks `nros dev image facts
//! --all` about `examples/workspaces/cpp`, whose `s32z270_rtu0` image is on a
//! board that lists only Zephyr 3.7. The planner refused the WHOLE workspace
//! over that one image, so every nightly 4.4 job died in setup. `--all` now
//! leaves such an image out, with its reason; an image NAMED on a line its
//! board lacks is still refused, and an `--all` that leaves out every image is
//! a refusal rather than an empty answer.
//!
//! Its own test binary, with ONE test, because the line is read from the
//! process environment: setting it beside other tests in one binary would race
//! them.

use std::path::Path;

use nros_cli_core::cmd::build::{Args, plan_query};

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn pkg_xml(name: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<package format=\"3\">\n<name>{name}</name>\n\
         <version>0.0.0</version>\n<description>t</description>\n\
         <maintainer email=\"a@b.c\">m</maintainer>\n<license>Apache-2.0</license>\n</package>\n"
    )
}

fn repo_root() -> std::path::PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf();
    assert!(
        root.join("packages/boards").is_dir(),
        "board catalog not found under {}",
        root.display()
    );
    root
}

/// A synced workspace whose one bringup declares `images` as
/// `(image id, board)` pairs.
fn workspace(dir: &Path, images: &[(&str, &str)]) {
    write(
        &dir.join("src/demo_bringup/package.xml"),
        &pkg_xml("demo_bringup"),
    );
    let mut sys = String::from(
        "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
         [image_defaults]\nrmw = \"zenoh\"\n",
    );
    for (id, board) in images {
        sys.push_str(&format!("\n[image.{id}]\nboard = \"{board}\"\n"));
    }
    write(&dir.join("src/demo_bringup/system.toml"), &sys);
    std::fs::create_dir_all(dir.join("build/nros")).unwrap();
}

fn args(ws: &Path, images: &[&str], all: bool) -> Args {
    use nros_cli_core::orchestration::metadata_refresh::ProbeFailurePolicy;
    ProbeFailurePolicy::pin(ProbeFailurePolicy::Warn).expect("one policy for the test binary");
    Args {
        images: images.iter().map(|s| (*s).to_string()).collect(),
        workspace: Some(ws.to_path_buf()),
        nano_ros_path: Some(repo_root()),
        zephyr_workspace: None,
        board: None,
        all,
        emit: None,
        dry_run: true,
        verbose: false,
        explain_sizing: false,
        offline: false,
        selection: Default::default(),
        continue_on_error: false,
        cmake_args: Vec::new(),
        cargo_args: Vec::new(),
        profile: None,
        jobs: None,
        parallel_workers: None,
        build_base: None,
        check: None,
        allow_overriding: Vec::new(),
        native_args: Vec::new(),
    }
}

#[test]
fn all_on_a_line_leaves_out_only_the_images_whose_board_lacks_it() {
    // SAFETY: the only test in this binary, so no other thread reads the
    // environment while it is written.
    unsafe { std::env::set_var("NROS_ZEPHYR_VERSION", "4.4") };

    // A mixed-line workspace: `zephyr` (native_sim) lists 3.7 and 4.4, the
    // S32Z270 RTU0 board lists only 3.7, and `linux` is no Zephyr board.
    let mixed = tempfile::tempdir().unwrap();
    workspace(
        mixed.path(),
        &[
            ("sim", "zephyr"),
            ("rtu0", "s32z270-rtu0-zephyr"),
            ("host", "linux"),
        ],
    );
    let plans = plan_query(&args(mixed.path(), &[], true)).expect("--all plans the rest");
    let mut got: Vec<&str> = plans.iter().map(|p| p.qualified.as_str()).collect();
    got.sort_unstable();
    assert_eq!(got, ["demo_bringup:host", "demo_bringup:sim"]);

    // Named, the off-line image is still refused, naming the line and board.
    let err = plan_query(&args(mixed.path(), &["rtu0"], false))
        .expect_err("a named image on a line its board lacks")
        .to_string();
    assert!(
        err.contains("NROS_ZEPHYR_VERSION=4.4") && err.contains("s32z270-rtu0-zephyr"),
        "{err}"
    );

    // `--all` where EVERY image is off the line selects nothing: refused,
    // never an empty success.
    let only = tempfile::tempdir().unwrap();
    workspace(only.path(), &[("rtu0", "s32z270-rtu0-zephyr")]);
    let err = plan_query(&args(only.path(), &[], true))
        .expect_err("no image builds on 4.4")
        .to_string();
    assert!(
        err.contains("selected Zephyr line") && err.contains("demo_bringup:rtu0"),
        "{err}"
    );
}
