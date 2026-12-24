//! GitHub #7655 -- `CARGO_TARGET_DIR` names where a cargo image builds.
//!
//! The image's settings file reaches cargo through `--config`, which cargo
//! ranks above the environment, so its `[build] target-dir` used to win over
//! the variable while `nros build` looked for the artifacts in the variable's
//! directory. The plan must hand cargo the variable's directory on the command
//! line and locate the artifact there.
//!
//! The image's intermediates go to its build class under the directory, so a
//! user workspace building there with plain cargo (another workspace root)
//! never shares a `deps/` directory with it.
//!
//! Its own test binary, with one test: it sets a process environment variable,
//! which every other test in a shared binary would see.

use std::path::Path;

use nros_cli_core::cmd::build::{Args, plan_builds};

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn pkg_xml(name: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<package format=\"3\">\n<name>{name}</name>\n\
         <version>0.0.0</version>\n<description>t</description>\n\
         <maintainer email=\"a@b.c\">m</maintainer>\n<license>Apache-2.0</license>\n\
         </package>\n"
    )
}

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn a_cargo_image_builds_in_and_is_found_in_cargo_target_dir() {
    use nros_cli_core::orchestration::metadata_refresh::ProbeFailurePolicy;
    ProbeFailurePolicy::pin(ProbeFailurePolicy::Warn).expect("one policy for the test binary");
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    write(
        &ws.join("src/talker_pkg/package.xml"),
        &pkg_xml("talker_pkg"),
    );
    write(
        &ws.join("src/talker_pkg/Cargo.toml"),
        "[package]\nname = \"talker_pkg\"\nversion = \"0.0.0\"\n",
    );
    write(
        &ws.join("src/demo_bringup/package.xml"),
        &pkg_xml("demo_bringup"),
    );
    write(
        &ws.join("src/demo_bringup/system.toml"),
        "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
         [image.linux]\nboard = \"linux\"\n",
    );
    std::fs::create_dir_all(ws.join("build/nros")).unwrap();
    let target = tmp.path().join("elsewhere/target");
    // SAFETY: this binary runs this one test, so no other thread reads the
    // environment while it changes.
    unsafe { std::env::set_var("CARGO_TARGET_DIR", &target) };

    let args = Args {
        images: vec!["linux".to_string()],
        workspace: Some(ws.clone()),
        nano_ros_path: Some(repo_root()),
        zephyr_workspace: None,
        board: None,
        all: false,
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
    };
    let plans = plan_builds(&args).expect("resolves");
    unsafe { std::env::remove_var("CARGO_TARGET_DIR") };

    let hand = plans[0].handoff.as_ref().expect("stage 4 ran");
    let argv = &hand.args;
    let at = argv
        .iter()
        .position(|a| a.to_str() == Some("--target-dir"))
        .unwrap_or_else(|| panic!("no --target-dir on the cargo command: {argv:?}"));
    assert_eq!(Path::new(&argv[at + 1]), target, "{argv:?}");

    // The user's own workspace may build in the same directory with plain
    // cargo: a different workspace root, whose units of a shared crate
    // (nros-platform's global allocator) must never sit in one `deps/` dir
    // beside the image's. The image's intermediates live in its build class,
    // `<dir>/nros-class/<key>/build`, never in `<dir>/<profile>/deps`; only
    // its final executable is uplifted into `<dir>`.
    let build_dir = argv
        .iter()
        .filter_map(|a| a.to_str())
        .find_map(|a| a.strip_prefix("build.build-dir="))
        .unwrap_or_else(|| panic!("no build class for the image: {argv:?}"));
    let build_dir = Path::new(build_dir.trim_matches('"'));
    assert!(
        build_dir.starts_with(target.join("nros-class")) && build_dir.ends_with("build"),
        "the image's intermediates are in its build class: {}",
        build_dir.display()
    );

    // The artifact locator reads the same directory: the output records the
    // target dir the build used, and every reader joins the executable onto it.
    match plans[0]
        .output
        .as_ref()
        .expect("the plan records its output")
    {
        nros_cli_core::cmd::build_next::BuildOutput::Cargo { target_dir, .. } => assert_eq!(
            target_dir, &target,
            "the artifact is looked for under CARGO_TARGET_DIR"
        ),
        other => panic!("a cargo image's output: {other:?}"),
    }
}
