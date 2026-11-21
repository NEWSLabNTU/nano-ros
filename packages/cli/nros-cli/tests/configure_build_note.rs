//! RFC-0140 D10 (phase-581 W15) -- the build note for an image with no
//! process environment.
//!
//! `nros configure` of an embedded image (FreeRTOS on MPS2-AN385) with
//! `ROS_DOMAIN_ID` set in the shell prints the note once, naming the
//! variable, the image, its board and the value `system.toml` states; with no
//! RESPECT variable set it prints none.
//!
//! Drives the real binary on a copy of a tracked example under the repo's
//! gitignored `tmp/`, because the note goes to stderr. The note is printed
//! where the image is planned, before its toolchain preflight, so a host
//! without the cross toolchain still plans far enough to print it.
//!
//! Run with:
//! `cargo nextest run --manifest-path packages/cli/Cargo.toml -p nros-cli --test configure_build_note`

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

use nros_cli_core::env_build_note::{NO_PROCESS_ENV, respect_variables};

const EXAMPLE: &str = "examples/mps2-an385-freertos/c/talker";
const IMAGE: &str = "mps2-an385-freertos";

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
        .join(format!("build-note-{tag}-{}-{stamp}", std::process::id()))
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
        let dest = dest_root.join(rel.strip_prefix(src).unwrap());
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

/// `nros configure --force` of `ws`, with every RESPECT variable removed from
/// the inherited environment and `set` added.
fn configure(ws: &Path, set: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nros"));
    cmd.args(["configure", "--force"])
        .current_dir(ws)
        .env("NROS_LAUNCH_RESOLVE", launch_resolver())
        .env("NROS_SKIP_STALE_CHECK", "1");
    for v in respect_variables() {
        cmd.env_remove(v);
    }
    for (k, v) in set {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn nros configure")
}

fn text(o: &Output) -> String {
    format!(
        "status: {}\n--- stdout\n{}\n--- stderr\n{}",
        o.status,
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The lines of `o`'s stderr that are a build note.
fn notes(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .filter(|l| l.starts_with("note: ") && l.contains(NO_PROCESS_ENV))
        .map(str::to_string)
        .collect()
}

#[test]
fn an_embedded_image_notes_a_set_ros_domain_id_once_and_nothing_unset() {
    let ws = scratch_copy(EXAMPLE, "embedded");

    let set = configure(&ws, &[("ROS_DOMAIN_ID", "5")]);
    let got = notes(&set);
    assert_eq!(got.len(), 1, "one note: {}", text(&set));
    let want = format!(
        "note: ROS_DOMAIN_ID=5 is set in this shell, but image `{IMAGE}` (board {IMAGE}) \
         {NO_PROCESS_ENV}: it uses system.toml's domain_id=0. Change system.toml to change it."
    );
    assert_eq!(got[0], want, "{}", text(&set));

    let unset = configure(&ws, &[]);
    assert!(
        notes(&unset).is_empty(),
        "no RESPECT variable set, no note: {}",
        text(&unset)
    );
    // The negative control is the same planning: the image was reached.
    assert!(
        String::from_utf8_lossy(&unset.stderr).contains(IMAGE)
            || String::from_utf8_lossy(&unset.stdout).contains(IMAGE),
        "the second configure planned the image: {}",
        text(&unset)
    );

    let _ = fs::remove_dir_all(ws.parent().unwrap());
}
