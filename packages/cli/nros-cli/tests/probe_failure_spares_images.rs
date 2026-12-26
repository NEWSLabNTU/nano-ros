//! GitHub #7864 -- one component's metadata probe fails, end to end.
//!
//! The fixture `probe_failure` has two C++ components. `broken_pkg`'s find
//! module refuses (as an SDK's FindEigen3 did for a user project), and
//! `healthy_pkg` probes. `[image.linux]` launches only the healthy one, and
//! `[image.linux_both]` launches both. After `nros configure`:
//!
//! - the healthy component is in the probe's aggregate and has its sidecar;
//! - the failed one is named in the failed-probe record beside the
//!   aggregate;
//! - the healthy image keeps its probed registration as its resolve's inputs;
//! - the image with both is composed from the model and records no inputs,
//!   so its configure recomposes.
//!
//! Before, the failed component was silently left out of `linux_both`'s
//! registration, and that image's configure then refused at the inventory
//! promise check (`NanoRosPromise.cmake`). Every file read here is one an
//! image's configure reads, so a record written half-way fails this test,
//! not a user's build.
//!
//! Drives the real binary, because the probe's CMake calls back into the
//! `nros` that runs it (`nros dev rmw dispatch`), which a test binary is not.
//!
//! Run with:
//! `cargo nextest run --manifest-path packages/cli/Cargo.toml -p nros-cli --test probe_failure_spares_images`

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

// Issue 1659 -- every git the CLI tree spawns clears the inherited git env.
include!("../../../tooling/nros-build-paths/src/git_env.rs");

/// The TRACKED files of `src` (repo-relative), copied under `tmp/`.
fn scratch_copy(src: &str, tag: &str) -> PathBuf {
    let root = repo_root();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let src = Path::new(src);
    let dest_root = root
        .join("tmp")
        .join(format!(
            "probe-failure-{tag}-{}-{stamp}",
            std::process::id()
        ))
        .join(src.file_name().unwrap());
    let out = nros_git_command("git")
        .arg("-C")
        .arg(&root)
        .args(["ls-files", "-z", "--"])
        .arg(src)
        .output()
        .expect("git ls-files");
    assert!(out.status.success(), "git ls-files failed");
    let files: Vec<&[u8]> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .collect();
    assert!(!files.is_empty(), "{} is tracked", src.display());
    for f in files {
        let rel = Path::new(std::str::from_utf8(f).unwrap());
        // A frozen fixture's `Cargo.toml.in` is the copy's `Cargo.toml`.
        let copied = rel.strip_prefix(src).unwrap();
        let copied = copied
            .to_str()
            .and_then(|s| s.strip_suffix(".in"))
            .map_or_else(|| copied.to_path_buf(), PathBuf::from);
        let dest = dest_root.join(copied);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(root.join(rel), &dest).unwrap();
    }
    dest_root
}

/// The in-tree resolver, by absolute path (issue 0285); asserted, not skipped.
fn launch_resolver() -> PathBuf {
    let r = nros_cli_core::orchestration::model_location::launch_resolver_in_checkout(&repo_root());
    assert!(
        r.is_file(),
        "nros-launch-resolve not built at {} -- run `just setup-launch-resolve`",
        r.display()
    );
    r
}

#[test]
fn a_failed_probe_spares_the_healthy_image_and_recomposes_the_other() {
    let ws = scratch_copy(
        "packages/cli/nros-cli-core/tests/fixtures/probe_failure",
        "spares",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_nros"))
        .arg("configure")
        .arg(&ws)
        .current_dir(&ws)
        .env("NROS_LAUNCH_RESOLVE", launch_resolver())
        .env("NROS_SKIP_STALE_CHECK", "1")
        // The subject: a failed probe under the interactive policy, whose
        // warning promises default sizes. (`refuse` stops the configure.)
        .env("NROS_PROBE_FAILURE", "warn")
        .output()
        .expect("spawn nros");
    let all = format!(
        "status: {}\n--- stdout\n{}\n--- stderr\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "a failed probe fails no image: {all}");

    let probe = ws.join("build/nros-metadata/metadata-probe-cmake/build");
    let aggregate = fs::read_to_string(probe.join("nros-metadata.json"))
        .unwrap_or_else(|e| panic!("the aggregate: {e}\n{all}"));
    assert!(aggregate.contains("healthy_pkg"), "{aggregate}");
    assert!(!aggregate.contains("broken_pkg"), "{aggregate}");
    assert!(
        ws.join("src/healthy_pkg/metadata/healthy.json").is_file(),
        "the healthy component's sidecar: {all}"
    );
    let failed = fs::read_to_string(probe.join("nros-metadata-failed.tsv"))
        .unwrap_or_else(|e| panic!("the failed probe is recorded: {e}\n{all}"));
    let nodes: Vec<&str> = failed
        .lines()
        .filter_map(|l| l.split('\t').next())
        .collect();
    assert_eq!(nodes, ["broken_pkg::broken"], "{failed}");

    let inputs = |image: &str| {
        ws.join("build")
            .join(format!("probe_bringup__{image}"))
            .join("resolved-entity-inputs.cmake")
    };
    let healthy = fs::read_to_string(inputs("linux"))
        .unwrap_or_else(|e| panic!("the healthy image keeps its inputs: {e}\n{all}"));
    assert!(
        healthy.contains("healthy_pkg::healthy::healthy_pkg::Node"),
        "{healthy}"
    );
    assert!(
        !healthy.contains("broken_pkg"),
        "the healthy image registers only what it launches: {healthy}"
    );
    assert!(
        !inputs("linux_both").exists(),
        "the image with the failed component is composed from the model and \
         leaves its configure to recompose: {all}"
    );
    let _ = fs::remove_dir_all(ws.parent().unwrap());
}
