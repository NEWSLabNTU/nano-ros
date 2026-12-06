//! phase-368 W8 — `nros new <name> --workspace`: the one-shot minimal
//! workspace scaffold (node pkgs + bringup + entry), C++ or Rust.
//!
//! The file contents are `include_str!` of the canonical copy-out templates
//! (`examples/templates/multi-node-workspace{,-cpp}`) — ONE copy, compiled
//! in, so the scaffold can never drift from the tree the fixture lane builds
//! and the E2E tests run. The cost of that choice is a freshness edge: these
//! files are rustc inputs the cargo crate graph does not name, so
//! `scripts/gen-cli-source-dirs.py` scans for parent-relative `include_str!`
//! literals and folds their directories into the CLI source stamp (the
//! issue-0627 closure) — an embedded template edit re-stales the CLI like any
//! other CLI source.
//!
//! RMW selection is a rewrite of KNOWN ANCHORS in the embedded text, not a
//! templating language. Each anchor is asserted present at scaffold time, so
//! if a template edit moves one the scaffold fails loudly instead of writing
//! a workspace whose halves disagree — the same "three edits that must agree"
//! trap (system.toml `rmw`, the board dep's feature, the `nros` facade's
//! type-descriptor feature) this verb exists to close.

use eyre::{Result, bail};
use nros_lang::Language;

/// The workspace root marker, as the Rust template carries it — also what
/// `nros new --workspace --from <package>` writes (phase-525 W2).
pub const WORKSPACE_MARKER: &str =
    include_str!("../../../../examples/templates/multi-node-workspace/.colcon_workspace");

/// (relative path, contents) — the C++ workspace template, verbatim.
const CPP_FILES: &[(&str, &str)] = &[
    (
        ".gitignore",
        include_str!("../../../../examples/templates/multi-node-workspace-cpp/.gitignore"),
    ),
    // No root `CMakeLists.txt` (RFC-0098 D9, phase-445 W5) — the marker makes
    // the directory a workspace, and `nros build` generates the cmake root and
    // the entry under `build/`.
    (
        ".colcon_workspace",
        include_str!("../../../../examples/templates/multi-node-workspace-cpp/.colcon_workspace"),
    ),
    (
        "README.md",
        include_str!("../../../../examples/templates/multi-node-workspace-cpp/README.md"),
    ),
    (
        "src/demo_bringup/.gitignore", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/demo_bringup/.gitignore"
        ),
    ),
    (
        "src/demo_bringup/launch/system.launch.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/demo_bringup/launch/system.launch.xml"
        ),
    ),
    (
        "src/demo_bringup/package.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/demo_bringup/package.xml"
        ),
    ),
    (
        "src/demo_bringup/system.toml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/demo_bringup/system.toml"
        ),
    ),
    (
        "src/listener_pkg/.gitignore", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/listener_pkg/.gitignore"
        ),
    ),
    (
        "src/listener_pkg/CMakeLists.txt", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/listener_pkg/CMakeLists.txt"
        ),
    ),
    (
        "src/listener_pkg/include/listener_pkg/Listener.hpp", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/listener_pkg/include/listener_pkg/Listener.hpp"
        ),
    ),
    (
        "src/listener_pkg/package.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/listener_pkg/package.xml"
        ),
    ),
    (
        "src/listener_pkg/src/Listener.cpp", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/listener_pkg/src/Listener.cpp"
        ),
    ),
    (
        "src/talker_pkg/.gitignore", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/talker_pkg/.gitignore"
        ),
    ),
    (
        "src/talker_pkg/CMakeLists.txt", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/talker_pkg/CMakeLists.txt"
        ),
    ),
    (
        "src/talker_pkg/include/talker_pkg/Talker.hpp", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/talker_pkg/include/talker_pkg/Talker.hpp"
        ),
    ),
    (
        "src/talker_pkg/package.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/talker_pkg/package.xml"
        ),
    ),
    (
        "src/talker_pkg/src/Talker.cpp", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace-cpp/src/talker_pkg/src/Talker.cpp"
        ),
    ),
];

/// (relative path, contents) — the Rust workspace template, verbatim.
const RUST_FILES: &[(&str, &str)] = &[
    (
        ".gitignore",
        include_str!("../../../../examples/templates/multi-node-workspace/.gitignore"),
    ),
    // No root `Cargo.toml` (RFC-0098 D9) — the marker is what makes the
    // directory a workspace, and `nros build` generates the entry.
    (
        ".colcon_workspace",
        include_str!("../../../../examples/templates/multi-node-workspace/.colcon_workspace"),
    ),
    (
        "README.md",
        include_str!("../../../../examples/templates/multi-node-workspace/README.md"),
    ),
    (
        "src/demo_bringup/.gitignore", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/demo_bringup/.gitignore"
        ),
    ),
    (
        "src/demo_bringup/launch/system.launch.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/demo_bringup/launch/system.launch.xml"
        ),
    ),
    (
        "src/demo_bringup/package.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/demo_bringup/package.xml"
        ),
    ),
    (
        "src/demo_bringup/system.toml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/demo_bringup/system.toml"
        ),
    ),
    (
        "src/listener_pkg/.gitignore", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/listener_pkg/.gitignore"
        ),
    ),
    (
        "src/listener_pkg/Cargo.toml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/listener_pkg/Cargo.toml"
        ),
    ),
    (
        "src/listener_pkg/package.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/listener_pkg/package.xml"
        ),
    ),
    (
        "src/listener_pkg/src/lib.rs", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/listener_pkg/src/lib.rs"
        ),
    ),
    (
        "src/talker_pkg/.gitignore", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/talker_pkg/.gitignore"
        ),
    ),
    (
        "src/talker_pkg/Cargo.toml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/talker_pkg/Cargo.toml"
        ),
    ),
    (
        "src/talker_pkg/package.xml", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/talker_pkg/package.xml"
        ),
    ),
    (
        "src/talker_pkg/src/lib.rs", // source-root: writes
        include_str!(
            "../../../../examples/templates/multi-node-workspace/src/talker_pkg/src/lib.rs"
        ),
    ),
];

pub struct WorkspaceScaffold {
    /// Workspace directory to create.
    pub dir: std::path::PathBuf,
    /// Which workspace template to emit. phase-469 — the enum.
    ///
    /// [`Language::C`] is a REAL refusal here and stays one: the C node-pkg
    /// walkthrough joins an existing workspace rather than having a workspace
    /// template of its own. It is now an arm of an exhaustive match, so it
    /// reads as a scope decision rather than as an unparsed string.
    pub lang: Language,
    /// A backend the SDK root provides (checked against an `RmwIndex`).
    pub rmw: String,
    pub force: bool,
}

/// Replace `needle` with `to` exactly once, failing loudly when the anchor is
/// gone — a silent no-op here writes a workspace whose RMW halves disagree.
fn rewrite_once(file: &str, text: String, needle: &str, to: &str) -> Result<String> {
    match text.match_indices(needle).count() {
        1 => Ok(text.replacen(needle, to, 1)),
        n => bail!(
            "workspace template anchor `{needle}` found {n}x in `{file}` (expected exactly 1) — \
             the embedded template drifted; fix the anchor in workspace_scaffold.rs"
        ),
    }
}

/// Apply the RMW choice to one file's text. The ONE anchor is the bringup's
/// `[system] rmw` — both trees generate their root and entry from it.
fn parameterize(_lang: Language, rmw: &str, rel: &str, text: &str) -> Result<String> {
    let mut out = text.to_string();
    // Both trees: the bringup's declared rmw follows the choice. It is the ONLY
    // anchor:
    // * no C++ root — the root `CMakeLists.txt` whose `set(NROS_RMW cyclonedds)`
    //   was a second place the choice had to agree is gone (RFC-0098 D9,
    //   phase-445 W5); `nros build` writes the cmake root under `build/` with
    //   `BACKEND` taken from the image's rmw;
    // * no Rust entry — it is GENERATED by `nros build` (RFC-0065 D4), and its
    //   board crate and RMW features come from the selection facade `nros sync`
    //   writes from `system.toml`'s `rmw`. The hand-written `robot_entry` this
    //   used to rewrite was the second and third place that choice had to agree.
    // source-root: writes
    if rel == "src/demo_bringup/system.toml" {
        out = rewrite_once(rel, out, "rmw = \"zenoh\"", &format!("rmw = \"{rmw}\""))?;
    }
    Ok(out)
}

/// `rmws` is the index `cfg.rmw` is checked against: with no workspace yet,
/// the SDK root's backends (RFC-0071 D14).
pub fn scaffold_workspace(
    cfg: &WorkspaceScaffold,
    rmws: &crate::rmw_resolver::RmwIndex,
) -> Result<()> {
    let files: &[(&str, &str)] = match cfg.lang {
        Language::Cpp => CPP_FILES,
        Language::Rust => RUST_FILES,
        Language::C => bail!(
            "`nros new <name> --workspace --lang c` is not supported yet — \
             use `cpp` (the default) or `rust`. C node pkgs join an existing \
             workspace via `nros new --component --lang c`."
        ),
    };
    // RFC-0071 D11 (phase-506 W2, issue 1300) — the backends this checkout
    // provides, derived from their descriptors, never a literal list. The
    // literal this replaced rejected `uorb`, a backend the tree ships.
    rmws.resolve(&cfg.rmw)
        .map_err(|e| eyre::eyre!("nros new --workspace: {e}"))?;
    if cfg.dir.exists() && !cfg.force {
        bail!(
            "`{}` already exists — pass --force to scaffold into it anyway",
            cfg.dir.display()
        );
    }
    for (rel, raw) in files {
        let text = parameterize(cfg.lang, &cfg.rmw, rel, raw)?;
        let dest = cfg.dir.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&dest, text)?;
    }
    eprintln!(
        "nros new --workspace: scaffolded {} ({} files, lang={}, rmw={})",
        cfg.dir.display(),
        files.len(),
        cfg.lang,
        cfg.rmw,
    );
    // Not exhaustive on purpose: `Language::C` cannot reach here (the refusal
    // above returned), and the cargo road's hint serves any non-cmake language.
    let next = match cfg.lang {
        Language::Cpp => format!(
            // Issue 1304 — an installed toolchain has no `NROS_REPO_DIR` to
            // export and no checkout to name: `nros` resolves its own
            // `share/nano-ros` (RFC-0099 D3, the ladder in
            // `orchestration::nano_ros_root`). Advertising the export made the
            // first documented command unrunnable for exactly the reader who
            // installed a release. Same commands as run-a-talker.md.
            //
            // phase-532 W9: run with `nros run`, which starts the image
            // `nros build` names, rather than a build-tree path; and point at
            // the user-tier `nros locate nano-ros`, not the dev tier.
            "Next steps:\n  cd {0}\n  nros setup\n  nros configure\n  nros build\n  nros run\n\
             (`nros build` finds nano-ros itself; `nros locate nano-ros --why` prints the root it uses.)",
            cfg.dir.display(),
        ),
        _ => format!(
            // The cargo road's coordinate carries the RMW too (`posix-<rmw>`);
            // only the cmake road appends the board.
            "Next steps:\n  cd {0}\n  nros setup\n  nros configure\n  nros build\n  RUST_LOG=info nros run",
            cfg.dir.display(),
        ),
    };
    eprintln!("{next}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scaffold_in_tree(cfg: &WorkspaceScaffold) -> Result<()> {
        scaffold_workspace(cfg, &crate::rmw_resolver::test_support::in_tree_index())
    }

    /// RFC-0071 D14 — `--rmw` is checked against the index the caller hands
    /// in, so a backend a provider announces is accepted whatever the
    /// checkout's own set is.
    #[test]
    fn a_backend_on_the_index_is_accepted_though_the_checkout_lacks_it() {
        let providers = tempfile::tempdir().unwrap();
        let idx = crate::rmw_resolver::test_support::acme_index(providers.path());
        let tmp = tempfile::tempdir().unwrap();
        scaffold_workspace(
            &WorkspaceScaffold {
                dir: tmp.path().join("ws"),
                lang: Language::Cpp,
                rmw: "acme".into(),
                force: false,
            },
            &idx,
        )
        .expect("acme is on the index");
        let sys =
            std::fs::read_to_string(tmp.path().join("ws/src/demo_bringup/system.toml")).unwrap();
        assert!(sys.contains("rmw = \"acme\""), "{sys}");
    }

    fn scaffold(lang: Language, rmw: &str) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("tempdir");
        scaffold_in_tree(&WorkspaceScaffold {
            dir: tmp.path().join("ws"),
            lang,
            rmw: rmw.into(),
            force: false,
        })
        .expect("scaffold");
        tmp
    }

    /// Issue 1300 — the accepted set is the descriptors', not a literal. The
    /// literal accepted three of the four backends the tree ships (`uorb` was
    /// refused), so this walks the index's `known()` rather than naming any.
    #[test]
    fn every_provided_backend_is_accepted_and_an_unknown_one_is_not() {
        for rmw in crate::rmw_resolver::test_support::in_tree_index().known() {
            let rmw = rmw.as_str();
            let tmp = scaffold(Language::Cpp, rmw);
            let sys = std::fs::read_to_string(tmp.path().join("ws/src/demo_bringup/system.toml"))
                .unwrap();
            assert!(sys.contains(&format!("rmw = \"{rmw}\"")), "{rmw}: {sys}");
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        let err = scaffold_in_tree(&WorkspaceScaffold {
            dir: tmp.path().join("ws"),
            lang: Language::Cpp,
            rmw: "not-a-backend".into(),
            force: false,
        })
        .expect_err("an unknown rmw must be refused");
        assert!(err.to_string().contains("not-a-backend"), "{err}");
        assert!(!tmp.path().join("ws").exists(), "refused before any write");
    }

    #[test]
    fn cpp_rmw_choice_lands_in_the_one_place_that_names_it() {
        // The cmake root and the entry are generated, so `system.toml`'s `rmw`
        // is the only place the choice is written (phase-445 W5).
        for rmw in ["cyclonedds", "zenoh"] {
            let tmp = scaffold(Language::Cpp, rmw);
            let sys = std::fs::read_to_string(tmp.path().join("ws/src/demo_bringup/system.toml"))
                .unwrap();
            assert!(sys.contains(&format!("rmw = \"{rmw}\"")), "{rmw}: {sys}");
        }
        let tmp = scaffold(Language::Cpp, "cyclonedds");
        let sys =
            std::fs::read_to_string(tmp.path().join("ws/src/demo_bringup/system.toml")).unwrap();
        assert!(!sys.contains("rmw = \"zenoh\""));
    }

    #[test]
    fn a_cpp_workspace_has_no_root_build_file_and_no_entry_package() {
        // RFC-0098 D9 / RFC-0065 D4 — the C++ twin of the Rust test below.
        let tmp = scaffold(Language::Cpp, "zenoh");
        let ws = tmp.path().join("ws");
        assert!(!ws.join("CMakeLists.txt").exists(), "no root build file");
        assert!(ws.join(".colcon_workspace").is_file(), "the root marker");
        assert!(
            !ws.join("src/robot_entry").exists(),
            "the entry is generated"
        );
        let sys = std::fs::read_to_string(ws.join("src/demo_bringup/system.toml")).unwrap();
        assert!(sys.contains("[image.linux]"), "an image to build: {sys}");
    }

    #[test]
    fn rust_cyclonedds_lands_in_the_one_place_that_names_it() {
        // The entry is generated, so `system.toml`'s `rmw` is the ONLY place
        // the choice is written — no hand-written entry to keep in step.
        let tmp = scaffold(Language::Rust, "cyclonedds");
        let sys =
            std::fs::read_to_string(tmp.path().join("ws/src/demo_bringup/system.toml")).unwrap();
        assert!(sys.contains("rmw = \"cyclonedds\""));
        assert!(!sys.contains("rmw = \"zenoh\""));
    }

    #[test]
    fn a_rust_workspace_has_no_root_build_file_and_no_entry_package() {
        // RFC-0098 D9 / RFC-0065 D4: a marker, node packages and a bringup.
        let tmp = scaffold(Language::Rust, "zenoh");
        let ws = tmp.path().join("ws");
        assert!(!ws.join("Cargo.toml").exists(), "no root build file");
        assert!(ws.join(".colcon_workspace").is_file(), "the root marker");
        assert!(
            !ws.join("src/robot_entry").exists(),
            "the entry is generated"
        );
    }

    #[test]
    fn existing_dir_refused_without_force() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ws");
        std::fs::create_dir_all(&dir).unwrap();
        let err = scaffold_in_tree(&WorkspaceScaffold {
            dir,
            lang: Language::Cpp,
            rmw: "cyclonedds".into(),
            force: false,
        })
        .unwrap_err();
        assert!(err.to_string().contains("--force"));
    }

    #[test]
    fn every_embedded_file_set_is_nonempty_and_relative() {
        for (name, set) in [("cpp", CPP_FILES), ("rust", RUST_FILES)] {
            assert!(set.len() >= 15, "{name} template shrank to {}", set.len());
            for (rel, text) in set.iter() {
                assert!(!rel.starts_with('/'), "{rel} not relative");
                assert!(!text.is_empty(), "{rel} empty");
            }
        }
    }
}
