//! Shared setup for this crate's integration tests.
//!
//! One spelling, for the same reason `src/test_support.rs` exists (issue 0455):
//! the differences between hand-written copies were the bug.

// Each integration test binary compiles this module separately and uses only
// the helpers it needs, so anything the others use is dead code from here.
#![allow(dead_code)]

use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// A scratch-directory stamp that is unique within this test process.
///
/// Eighteen helpers in this directory named their scratch dir
/// `<tag>-<pid>-<nanos>`, which is unique across PROCESSES and not across the
/// threads one test binary runs in parallel: two tests asking for the same tag
/// in the same nanosecond get the SAME directory. `publisher_depth_resolve`'s
/// two tests both resolve `"depths"`, and each deletes its directory after
/// reading the model — so on the merge-queue runner one test removed the
/// other's model mid-read (`read the resolved model: NotFound`) and ejected
/// five unrelated pull requests. The counter makes a collision impossible
/// rather than unlikely; the time is kept so names stay sortable.
pub fn unique_stamp() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!("{nanos}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// This test PROCESS's scratch base: every scratch directory an integration
/// test makes goes under it, and the whole base is removed when the process
/// exits. Scratch named straight under `temp_dir()` with a pid and a stamp
/// was never removed by anyone, because a test cannot know it is the last
/// reader; on one host these runs left thousands of directories a day.
pub fn scratch_base() -> PathBuf {
    use std::sync::Once;
    let base = std::env::temp_dir().join(format!("nros-cli-core-it-{}", std::process::id()));
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| nros_launcher::test_support::remove_at_exit(base.clone()));
    base
}

/// The nano-ros checkout this test binary was compiled from.
fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is `packages/cli/nros-cli-core`.
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

/// The in-tree `nros-launch-resolve`, as a test that SPAWNS it must name it —
/// by absolute path, never `$PATH` (issue 0285), and asserting rather than
/// skipping when it is not built.
///
/// Issue 1411 folded six hand-written copies of this into one. They agreed at
/// the time, which is the usual state of a copied idiom just before it stops
/// agreeing; what made it worth collapsing is that a SEVENTH site had drifted
/// in exactly the way CLAUDE.md warns about. `entry_typed_plan` printed
/// `[SKIPPED] ...` and returned an empty path, so on any host without the
/// resolver it reported `ok` having executed no assertion — and `cargo test`
/// swallows the `eprintln!` that would have explained it. The lane those tests
/// share (`check-cli-tests`) builds the resolver as its own CI step, so a
/// missing one is an unmet precondition, not a supported configuration.
///
/// This is deliberately NOT
/// `nros_orchestration_ir::model_location::launch_resolver_bin()`. That ladder
/// ($NROS_LAUNCH_RESOLVE, the owning or compiling checkout, $NROS_HOME/bin) is the right question
/// for a test that exercises code which RESOLVES the binary; these tests run it
/// themselves and mean the pinned in-tree build, as their headers say. The
/// PATH of that build has one owner,
/// `model_location::launch_resolver_in_checkout` (issue 1850's follow-up).
pub fn pinned_launch_resolver() -> PathBuf {
    let resolver = nros_orchestration_ir::model_location::launch_resolver_in_checkout(&repo_root());
    assert!(
        resolver.is_file(),
        "nros-launch-resolve not built at {} -- run `just setup-launch-resolve`",
        resolver.display()
    );
    resolver
}

/// Scope model discovery to the fixture under test, once per test process.
///
/// `model_search_paths` consults ambient `$OUT_DIR`, which is right when the
/// caller IS the build script of the crate whose model is being resolved — the
/// zephyr module and the pio extra_script both shell `codegen system` that way.
/// It is wrong in a test: `nros-cli-core` has a build script, so a test process
/// inherits an `OUT_DIR` belonging to a DIFFERENT crate, and the build-output
/// candidate is keyed on the bringup's directory NAME. Fixtures here call their
/// bringup `demo_bringup`, as does whatever last generated into that directory,
/// so discovery matched across two unrelated workspaces and loaded a stale
/// model.
///
/// Three binaries hit it: `codegen_system_basic` (wrong provenance, and a model
/// whose components the fixture never had), the `cmd::codegen_system` lib tests,
/// and `executor_sizing_bake_gate`, where the bake read someone else's entity
/// counts and the over-capacity check it exists to make simply did not trip.
///
/// Reordering the search does not fix it: `OUT_DIR` precedes the committed
/// fallback by design, since a build artifact should outrank a checked-in copy.
/// Pointing it at an empty per-process directory removes the collision without
/// changing the order these tests exercise.
pub fn isolate_model_discovery() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = scratch_base().join("outdir");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch OUT_DIR");
        // SAFETY: once, before any test body reads the environment; every
        // reader is this process's own model resolution.
        unsafe {
            std::env::set_var("OUT_DIR", &dir);
            std::env::remove_var("NROS_MODEL_DIR");
        }
    });
}

/// issue 1426 — the `examples/workspaces/derived-sched-tasks-cpp` fixture harness,
/// one spelling for every test that drives it.
/// The files git TRACKS under `repo` that match `pathspec`, as absolute paths,
/// sorted.
///
/// "What does the tree ship" is a question about the index, never the disk
/// (issue 1565): a filesystem walk of `examples/` also descends into every
/// leaf's untracked `build/`, `target*/` and `generated/` output, which both
/// answers a different question (a contract `nros configure` synthesised into
/// a build dir is not a shipped one) and, on a saturated disk, took 47
/// minutes inside `just ci gate`. The index answers in milliseconds.
///
/// Spawned through the shared `nros_git_command` (issue 1659), so a run from a
/// linked worktree or a hook lists THIS checkout (issues 0986/1336).
pub fn tracked_files(repo: &std::path::Path, pathspec: &str) -> Vec<PathBuf> {
    let out = nros_build_paths::git_env::nros_git_command("git")
        .arg("-C")
        .arg(repo)
        .args(["ls-files", "-z", "--", pathspec])
        .output()
        .expect("spawn git ls-files");
    assert!(
        out.status.success(),
        "git ls-files {pathspec} failed in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let mut files: Vec<PathBuf> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| repo.join(String::from_utf8_lossy(f).as_ref()))
        .collect();
    files.sort();
    files
}

pub mod derived_sched_tasks;

/// The frozen Rust cargo leaf (`tests/fixtures/rust-leaf/listener`), for the
/// tests whose subject is the leaf road. Its manifests are named `*.in` so the
/// tree's layout gates do not read it as a live leaf; [`leaf_copy_name`] drops
/// the suffix when a test copies it out.
pub const RUST_LEAF: &str = "packages/cli/nros-cli-core/tests/fixtures/rust-leaf/listener";

/// `rel` as a copied-out file is named: a frozen fixture's `Cargo.toml.in` is
/// the copy's `Cargo.toml`. Any other path is unchanged.
pub fn leaf_copy_name(rel: &std::path::Path) -> PathBuf {
    match rel.to_str().and_then(|s| s.strip_suffix(".in")) {
        Some(stem) => PathBuf::from(stem),
        None => rel.to_path_buf(),
    }
}
