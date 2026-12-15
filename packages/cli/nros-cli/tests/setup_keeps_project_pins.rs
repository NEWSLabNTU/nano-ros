//! `nros setup` never moves a project's pin: the real binary, run in a
//! project whose committed `nros-sdk.lock` pins a tool at a version this SDK
//! does not carry, refuses before anything is fetched and leaves the lock's
//! bytes as they were.
//!
//! The refusal comes before the download, and a dry run is refused the same
//! way, so `--dry-run` reaches it with no network and nothing installed. The
//! store is an empty directory of the test's own (`NROS_HOME`), so the step is
//! an install whatever the host already has.

use std::{path::PathBuf, process::Command};

fn nros_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nros"))
}

/// The version the checkout's SDK index carries for `tool`: the first
/// `version = "..."` line of its `[tool.<tool>]` table.
fn index_version(tool: &str) -> String {
    let index = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
    let text = std::fs::read_to_string(&index).unwrap();
    let header = format!("[tool.{tool}]");
    text.lines()
        .skip_while(|l| l.trim() != header)
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('['))
        .find_map(|l| {
            l.trim()
                .strip_prefix("version = \"")
                .and_then(|v| v.split('"').next())
        })
        .unwrap_or_else(|| panic!("no {header} version in {}", index.display()))
        .to_string()
}

#[test]
fn setup_refuses_to_move_a_committed_pin_and_leaves_the_lock_alone() {
    let tool = "ninja";
    let carried = index_version(tool);
    let pinned = "0.0.1";
    assert_ne!(carried, pinned);

    let t = tempfile::tempdir().unwrap();
    let project = t.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("system.toml"),
        "[system]\nname = \"pinned\"\nrmw = \"zenoh\"\ndomain_id = 0\n",
    )
    .unwrap();
    let lock = project.join("nros-sdk.lock");
    let before = format!(
        "[tool.{tool}]\nversion = \"{pinned}\"\nprovenance = \"prebuilt\"\nsha256 = \"{}\"\n",
        "00".repeat(32)
    );
    std::fs::write(&lock, &before).unwrap();
    let store = t.path().join("store");
    std::fs::create_dir_all(&store).unwrap();

    let out = Command::new(nros_bin())
        .args(["setup", "--tool", tool, "--dry-run"])
        .current_dir(&project)
        .env("NROS_HOME", &store)
        .env("NROS_OFFLINE", "1")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "setup moved on:\n{text}");
    for want in [
        "refused before anything was fetched".to_string(),
        format!("pins {tool} {pinned}; this SDK carries {carried}"),
        format!("`nros update --tool {tool}`"),
    ] {
        assert!(text.contains(&want), "no `{want}` in:\n{text}");
    }
    assert_eq!(std::fs::read_to_string(&lock).unwrap(), before);
    assert!(
        std::fs::read_dir(&store).unwrap().next().is_none(),
        "a refused setup wrote into the store"
    );
}
