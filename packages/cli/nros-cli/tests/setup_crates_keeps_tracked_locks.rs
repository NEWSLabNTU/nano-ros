//! GitHub #7550 -- `nros setup --crates` never writes a tracked `Cargo.lock`.
//!
//! The step runs two cargo commands: `fetch --locked` on the checkout (which
//! cannot write its lock), and `generate-lockfile` on a throwaway manifest
//! naming each git dependency by its tag or branch (which DOES write a lock,
//! beside that manifest). This runs the real binary against this checkout with
//! a stand-in `cargo` first on PATH that records where it ran and what it was
//! asked, and writes a lock beside `--manifest-path` for `generate-lockfile`
//! the way cargo does. Every tracked `Cargo.lock` is hashed before and after;
//! the throwaway manifest must lie outside the checkout and be gone afterwards.
//! No network: nothing real is fetched.

use std::{
    collections::{BTreeMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
};

// The one git-spawning spelling (GitHub #1659): it clears the inherited git
// environment first.
include!("../../../tooling/nros-build-paths/src/git_env.rs");

fn nros_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nros"))
}

fn checkout() -> PathBuf {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

/// Every tracked `Cargo.lock` of `root`, by path, with a hash of its bytes.
fn tracked_locks(root: &Path) -> BTreeMap<String, u64> {
    let out = nros_git_command("git")
        .args(["ls-files", "-z", "--", "Cargo.lock", "*/Cargo.lock"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git ls-files failed");
    String::from_utf8(out.stdout)
        .unwrap()
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut h = DefaultHasher::new();
            std::fs::read(root.join(p)).unwrap_or_default().hash(&mut h);
            (p.to_string(), h.finish())
        })
        .collect()
}

const FAKE_CARGO: &str = r#"#!/bin/sh
printf '%s|%s\n' "$PWD" "$*" >> "$NROS_TEST_CARGO_LOG"
if [ "$1" = generate-lockfile ]; then
    while [ $# -gt 0 ]; do
        if [ "$1" = --manifest-path ]; then
            printf '# written by the stand-in cargo\n' > "$(dirname "$2")/Cargo.lock"
        fi
        shift
    done
fi
exit 0
"#;

#[test]
fn setup_crates_writes_no_tracked_lock_and_resolves_git_refs_outside_the_checkout() {
    let root = checkout();
    let before = tracked_locks(&root);
    assert!(
        before.contains_key("Cargo.lock"),
        "the checkout's root lock is tracked"
    );

    let t = tempfile::tempdir().unwrap();
    let bin = t.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let cargo = bin.join("cargo");
    nros_launcher::test_support::write_executable_stub(&cargo, FAKE_CARGO);
    let log = t.path().join("cargo.log");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let out = Command::new(nros_bin())
        .arg("setup")
        .arg("--crates")
        .arg(&root)
        .current_dir(&root)
        .env("PATH", path)
        .env("NROS_HOME", t.path().join("home"))
        .env("NROS_TEST_CARGO_LOG", &log)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "setup --crates failed:\n{text}");

    assert_eq!(
        tracked_locks(&root),
        before,
        "a tracked Cargo.lock changed under `nros setup --crates`"
    );

    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    let fetch = format!(
        "fetch --locked --manifest-path {}",
        root.join("Cargo.toml").display()
    );
    assert!(
        calls.lines().any(|l| l.ends_with(&fetch)),
        "no locked fetch of the checkout in:\n{calls}"
    );
    let resolve = calls
        .lines()
        .find(|l| l.contains("|generate-lockfile "))
        .unwrap_or_else(|| {
            panic!("the checkout's lock names git sources, but no git reference resolve ran:\n{calls}\n{text}")
        });
    let manifest = PathBuf::from(
        resolve
            .split("--manifest-path ")
            .nth(1)
            .expect("generate-lockfile names its manifest"),
    );
    assert!(
        !manifest.starts_with(&root),
        "the git reference resolve ran inside the checkout: {}",
        manifest.display()
    );
    assert!(
        !manifest.exists(),
        "the throwaway manifest outlived the step: {}",
        manifest.display()
    );
    assert!(
        text.contains("(tag "),
        "no git reference reported in:\n{text}"
    );
}
