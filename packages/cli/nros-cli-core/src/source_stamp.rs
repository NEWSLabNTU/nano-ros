// Content stamp over the CLI's own sources — the freshness predicate.
//
// NOTE: plain `//` comments, not `//!`. This file is `include!`d by `build.rs`,
// where the expansion lands after other items and an inner doc comment is a
// hard error (E0753). Module-level rustdoc lives on the `pub mod source_stamp;`
// declaration in `lib.rs` instead.
//
// `include!`d by `build.rs` (compute at build time, embed the result) and
// compiled into the crate (recompute at run time, compare). ONE implementation,
// two callers, which is the point: before this there were three spellings of
// "is the CLI stale", two of them real implementations.
//
// WHY CONTENT AND NOT MTIME
//
// The previous predicate compared mtimes: any CLI source newer than the binary
// meant stale. That is wrong in a way that shows up constantly — `git rebase`,
// `git stash pop`, and `git checkout` all rewrite tracked files with IDENTICAL
// content, refreshing mtimes and making a perfectly good binary read stale.
// Observed live: a rebase that pulled three unrelated commits touched
// `cmd/codegen.rs` without changing a byte of it, and the mtime guard fired.
//
// CLAUDE.md already names this the "fixture mtime treadmill" for prebuilt
// fixtures. Here the fix is available, because the inputs are all tracked
// files: hash what the sources ARE instead of when they were written. A rebase
// becomes silent; an actual codegen edit is still caught.
//
// WHY THIS IS NOT A SECURITY BOUNDARY
//
// FNV-1a rather than SHA-2, hand-rolled rather than a `sha2` build-dependency.
// This detects accidental drift between a binary and the tree it came from. It
// defends against nobody, so collision resistance buys nothing, and a
// build-dependency would have to resolve in every `--locked` build of this
// sub-workspace for no gain.

use std::{collections::BTreeSet, path::Path};

// Issue 1659 — every `git` this file spawns clears the inherited repository-
// local environment first. Included HERE rather than in `build.rs` so the
// crate and the build script, which both compile this file, get it from one
// place; the path resolves against this file in both.
include!("../../../tooling/nros-build-paths/src/git_env.rs");

/// The stamp's INPUTS, by label — issue 1018.
///
/// The stamp is one number, and one number cannot say WHAT moved. That is not a
/// cosmetic gap: the stamp's inputs are not all the same KIND of thing, and the
/// refusal built on it told a contributor who had moved a submodule pin that
/// their "checkout moved, e.g. a branch switch". The checkout had not moved.
/// Issue 1018 reported exactly that as one of its three stops, and phase-429
/// then measured the stop to be CORRECT — the pin IS a CLI build input
/// (`build.rs` bakes it as `NROS_PLAY_LAUNCH_SHA`; issue 0561 is what happens
/// when the stamp is blind to it). A correct refusal explaining itself wrongly
/// is worse than one that says nothing, because it aims the reader at a tree
/// that is fine.
///
/// So the stamp is computed PER INPUT and folded, and this list is the thing
/// three places agree on:
///
/// * [`source_stamp_components`] emits one entry per label, in this order;
/// * `build.rs` bakes those entries beside the fold, so the run-time side can
///   diff component-wise instead of guessing by elimination;
/// * `stale_guard` carries one attribution arm per label, and
///   `check-stale-cli-attribution` fails when the two sets disagree in EITHER
///   direction (the authored-map lesson: a map that drifts toward OK is how two
///   green tools came to disagree by 25 symbols).
///
/// The compiler holds the fourth corner: the test below matches on the label
/// with no catch-all, so a new input that reaches this list without a
/// perturbation case does not compile.
/// Two, not three: tracked and untracked CLI sources are ONE input. A `git add`
/// moves a file between them without changing a byte, so separating them would
/// make every `git add` re-stale a binary built seconds earlier — the
/// 2026-08-01 regression this file's encoding rule exists for. The attribution
/// still distinguishes them; that is a reporting question, not a stamp one.
pub const STAMP_INPUTS: [&str; 2] = ["cli_sources", "play_launch_pin"];

/// FNV-1a, 64-bit. Stable by construction: the constants are in this file, so
/// `build.rs` and the runtime cannot disagree the way two std-hasher versions
/// could.
fn fnv1a(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// Is this repo-relative path a CLI build input?
///
/// `third-party/` and `testing_workspaces/` are tracked but are not inputs —
/// they are vendored submodules and CLI-test fixtures. A parallel session
/// touching them must not read as CLI staleness.
///
/// `.jinja` belongs here for a non-obvious reason (phase-318 W1): askama
/// compiles the templates INTO the binary, so a template-only edit changes the
/// bytes the CLI emits while touching no `.rs`. The `setup-cli` filter learned
/// this the hard way — the codegen fingerprint refused to move after a template
/// edit because the freshness scan could not see it. Any input list here that
/// watches less than what the build consumes is the issue-0196 shape.
fn is_cli_input(rel: &str) -> bool {
    (rel.ends_with(".rs")
        || rel.ends_with(".jinja")
        || rel.ends_with("Cargo.toml")
        || rel.ends_with("Cargo.lock")
        // Issue 0604 — the generated closure list DECIDES which dirs the two
        // clauses above are read from, so a stamp blind to it would not move
        // when the watched set changed. Same reasoning as `.jinja`: an input
        // that changes what the build consumes without being a `.rs`.
        || rel == CLI_SOURCE_DIRS_FILE
        // Issue 2441 — the planning set decides what `NROS_CLI_PLANNING_STAMP`
        // (baked by `build.rs`) is computed over, so a change to it must
        // rebuild the binary that bakes it. The `cli-source-dirs.txt`
        // argument, one file over.
        || rel == CLI_PLANNING_SET_FILE
        // Issue 3149 -- the generated embedded-file list decides which other
        // files are watched (`is_watched`), the `cli-source-dirs.txt` argument
        // one file over.
        || rel == CLI_EMBEDDED_FILES_FILE
        // Issue 2441 — a pack's `pack.toml` is read by a BUILD SCRIPT
        // (`nros-cli-core/build_entry_packs.rs` for the entry packs,
        // `rosidl-codegen/build.rs` for the emitter packs) and compiled in
        // through `concat!(env!("CARGO_MANIFEST_DIR"), ...)`, which
        // `every_embedded_file_is_watched` cannot see. It shapes what the CLI
        // emits, and a pack edit left the stamp unmoved.
        || rel.ends_with("/pack.toml")
        // phase-363 — `askama.toml` is the `.jinja` argument one file over.
        // It carries `dirs = [...]`, i.e. WHICH templates askama compiles into
        // the binary, so editing it changes what the build consumes while
        // touching no `.rs` and no `.jinja`. Measured on a freshly built CLI:
        // adding a directory to that list left the stamp unmoved.
        //
        // Matched by basename, not by extension: a blanket `.toml` clause would
        // pull in the `tests/fixtures/**` board and orchestration manifests,
        // and a fixture edit would then stale the CLI and force a rebuild for
        // nothing — the cost this predicate exists to avoid.
        || rel.ends_with("askama.toml")
        // Issue 3149 -- an EMBEDDED file of any other type (a `.tsv`, `.json`,
        // `.toml`, `.c`, the codegen version range...) is not named here any
        // more: `cli-embedded-files.txt` lists every one the release build
        // reads, from cargo's own dep-info, and `is_watched` admits them.
        // phase-517 W12 — a TEMPLATE TREE is consumed whole by `include_str!`,
        // whatever the file's extension: `nros new`'s role templates
        // (`cargo-nano-ros/templates/roles/*.{rs,c,cpp,hpp}`) and the workspace
        // scaffold's copy-out templates (`examples/templates/*`, whose
        // `README.md` / `.gitignore` / `.colcon_workspace` it embeds). Watching
        // only `.rs` here left a `.c` template edit reading `fresh`, so
        // `setup-cli` kept the binary that still emitted the old file.
        || rel.starts_with("examples/templates/")
        || rel.contains("/templates/"))
        && !rel.contains("/third-party/")
        && !rel.contains("/testing_workspaces/")
}

/// Repo-relative location of the layer-2 resolver submodule (RFC-0060).
const PLAY_LAUNCH_DIR: &str = "packages/cli/third-party/play_launch";

/// The play_launch commit this tree would build against — the one actually
/// CHECKED OUT in the submodule working tree.
///
/// Issue 0561: this is a CLI build input even though it is not a file under any
/// watched directory. `build.rs` bakes it as `NROS_PLAY_LAUNCH_SHA` and the
/// issue-0409 guard compares that value, so a stamp blind to it disagreed with
/// the build in the one case that mattered — moving the pin left the stamp
/// unchanged, `setup-cli` skipped the rebuild while reporting success, and no
/// sanctioned command could clear the resulting mismatch.
///
/// Both callers go through here so they cannot drift: `build.rs` `include!`s
/// this file, so the value baked at build time and the value recomputed at run
/// time come from ONE expression rather than two that happen to agree.
///
/// The SHA, not the submodule's file list — that keeps the "would drag in
/// thousands of files" objection to watching `third-party/` intact while still
/// watching what the build actually consumes.
///
/// `None` when the submodule is not initialised. Gating on the `.git` FILE is
/// issue 0419: an uninitialised submodule is an empty directory that EXISTS,
/// and `git -C <empty dir> rev-parse HEAD` walks UP to the enclosing repo and
/// returns the SUPERPROJECT's HEAD — which would make this component move with
/// every nano-ros commit and re-stale the CLI constantly.
pub fn play_launch_pin(root: &Path) -> Option<String> {
    let dir = root.join(PLAY_LAUNCH_DIR);
    if !dir.join(".git").exists() {
        return None;
    }
    let sha = git(&dir, &["rev-parse", "HEAD"])?.trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// `git`, resolved once — phase-367 W2.
///
/// `Command::new("git")` makes the kernel walk PATH on EVERY spawn, and this
/// host's PATH has 41 entries, so each invocation costs ~40 failed `execve`
/// plus their `statx`/`openat`. Measured on a warm `nros sync`: 165 of the ~244
/// failed lookups were `git`, and running the same sync with `PATH=/usr/bin:/bin`
/// — byte-identical output, same exit — took **0.060 s against 0.156 s**.
///
/// That 61 % is why this is worth doing and why `strace -c` alone would have
/// talked us out of it: it books the cost to `execve` (~1.5 % of syscall time)
/// while the real weight is the failed path resolutions spread across `statx`
/// and `openat`. The phase doc's W2 said "measure before cutting"; this is the
/// measurement, and it inverted the prediction.
///
/// Falls back to the bare name when the lookup fails, so a `git` that appears
/// later (a PATH change mid-process, a shim) still works — the resolution is an
/// optimisation, not a new requirement.
fn git_program() -> &'static std::ffi::OsString {
    static GIT: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();
    GIT.get_or_init(|| {
        if let Some(paths) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&paths) {
                let cand = dir.join("git");
                if std::fs::metadata(&cand)
                    .map(|m| m.is_file())
                    .unwrap_or(false)
                {
                    return cand.into_os_string();
                }
            }
        }
        std::ffi::OsString::from("git")
    })
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    // `nros_git_command`, never `Command::new`: under an inherited `GIT_DIR`
    // (`git bisect run`, a hook) `-C root` is overridden, and every answer below
    // — the play_launch pin above all — would be about the CALLER's repository
    // (issue 1659).
    let out = nros_git_command(git_program())
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Where git actually keeps the index whose blob SHAs [`source_stamp`] reads —
/// the file `build.rs` must watch, resolved by ASKING git (issues 1336 + 1306).
///
/// `build.rs` used to spell it `root.join(".git/index")`. That is correct for a
/// MAIN checkout and wrong everywhere else, and the everywhere-else is the
/// common case here: in a LINKED WORKTREE `<root>/.git` is a FILE holding
/// `gitdir: <common>/.git/worktrees/<name>`, and the worktree's own index lives
/// under that directory. The literal named a path that does not exist, the
/// `if index.exists()` guard was therefore false, and the watch was silently
/// skipped — so a commit moved an input nothing watched, `build.rs` never
/// re-ran, and `just setup-cli` reported success while re-baking nothing.
/// Every agent session here works in a linked worktree, so that was the
/// DEFAULT condition rather than an edge case (issue 1280 is the sibling: a
/// worktree's `.git` being a file is why "which checkout am I in" is answered
/// by a marker walk there and never by `.git`).
///
/// `--git-path index` is the one spelling that answers in all three shapes we
/// can be in — a main checkout, a linked worktree, and under `GIT_INDEX_FILE`
/// (which overrides both) — because it asks the process that owns the layout
/// instead of modelling it. `--path-format=absolute` matters: without it git
/// answers relative to its cwd (`.git/index`), and cargo resolves a relative
/// `rerun-if-changed` against the PACKAGE root, not `root`. The same flag pair
/// is already how `scripts/ci/submodule-pins-check.sh` and
/// `scripts/probe/run-bootstrap-probe.sh` locate a gitdir.
///
/// A path that does not exist yet is still returned, deliberately — the same
/// choice `submodule_watch_paths` documents: cargo re-runs when a watched
/// absent path appears.
///
/// `None` means git could not answer (no repository here, or no usable `git`).
/// [`in_git_checkout`] is what tells those two apart for the caller, because
/// only one of them deserves a warning.
#[allow(dead_code)] // `build.rs` consumes this via `include!`; the crate reads the stamp, not its inputs
fn git_index_path(root: &Path) -> Option<std::path::PathBuf> {
    let out = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    let line = out.lines().next().map(str::trim).unwrap_or("");
    (!line.is_empty()).then(|| std::path::PathBuf::from(line))
}

/// Whether `root` is inside a git checkout at all.
///
/// Consulted only when [`git_index_path`] returns `None`, to tell the two
/// causes apart. Issue 1336 named this as separately wrong about the old code:
/// `if index.exists()` could not distinguish "no repository here" — a tarball
/// or vendored source tree, legitimate, and [`source_stamp`] returns `None`
/// there too so the freshness check is SKIPPED rather than guessed — from "a
/// repository whose layout I did not model", which must be loud. The realistic
/// second case is a `git` older than 2.31, which has no `--path-format`.
#[allow(dead_code)] // as above: the build script's failure path, not the crate's
fn in_git_checkout(root: &Path) -> bool {
    git(root, &["rev-parse", "--git-dir"]).is_some()
}

/// Repo-relative location of the generated closure list (issue 0604).
const CLI_SOURCE_DIRS_FILE: &str = "packages/cli/cli-source-dirs.txt";

/// Repo-relative location of the generated embedded-file list (issue 3149).
const CLI_EMBEDDED_FILES_FILE: &str = "packages/cli/cli-embedded-files.txt";

/// Every in-repo non-`.rs` file the release `nros` binary is built from --
/// `include_str!` / `include_bytes!` targets and files build scripts read --
/// as recorded by cargo's dep-info and written to [`CLI_EMBEDDED_FILES_FILE`]
/// by `scripts/gen-cli-embedded-files.py` (issue 3149).
///
/// # Why a generated list and not a live read of the dep-info
///
/// The stamp is BAKED by `build.rs` and RECOMPUTED at run time, and the two
/// must hash the same set. The dep-info of the build being made does not exist
/// when `build.rs` runs, so reading it live would bake build N over build N-1's
/// record and compare it at run time against build N's: STALE after every
/// cold build and after every build that adds an embed. A committed list is
/// one set at bake and at run time by construction, and it is checked against
/// the compiler's record by `check-cli-embedded-files` instead.
///
/// # Fallback
///
/// With no list file the set is EMPTY and the stamp watches the extension rule
/// alone ([`is_cli_input`], the rule before this list existed). That
/// under-watches embedded files, and it is said, not silent: `build.rs` prints
/// a `cargo:warning` naming the missing list and the command that writes it.
/// (A checkout always has the list: it is tracked, and `check-cli-embedded-files`
/// holds it to the dep-info.)
pub(crate) fn cli_embedded_files(root: &Path) -> BTreeSet<String> {
    let Ok(body) = std::fs::read_to_string(root.join(CLI_EMBEDDED_FILES_FILE)) else {
        return BTreeSet::new();
    };
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Is `rel` a stamp input: admitted by the rule, or on the embedded list?
fn is_watched(rel: &str, embedded: &BTreeSet<String>) -> bool {
    is_cli_input(rel) || embedded.contains(rel)
}

/// The git pathspecs the stamp reads: the closure's directories, plus every
/// embedded file that lies outside them (a build script of a closure crate
/// reads descriptors under `packages/rmw/*`, which no closure dir contains).
fn cli_watch_specs(root: &Path, embedded: &BTreeSet<String>) -> Vec<String> {
    let mut specs = cli_source_dirs(root);
    let extra: Vec<String> = embedded
        .iter()
        .filter(|f| !specs.iter().any(|d| is_under(f, d)))
        .cloned()
        .collect();
    specs.extend(extra);
    specs
}

/// Directories the CLI is built from: `packages/cli` plus the in-repo crates
/// the `nros` binary is actually compiled from.
///
/// phase-330 W1.a found the need for the second half the hard way. The stamp
/// used to watch `packages/cli` alone, but `nros-cli-core` path-depends on
/// `../../core/nros-orchestration-ir`, which path-depends further. Editing one
/// of those left the CLI genuinely stale while `nros source-stamp` reported
/// FRESH and `setup-cli` skipped the rebuild — so a schema change appeared not
/// to take effect, and the error message kept listing the old fields.
///
/// # Why a generated file and not a walk (issue 0604)
///
/// The fix for that was a textual `path = "…"` walk over manifests, chosen
/// because this file is `include!`d by `build.rs`: it may not pull in a TOML
/// parser, and it cannot shell `cargo metadata` (which takes the package-cache
/// lock cargo already holds during a build). Measured 2026-08-16, that walk was
/// wrong in BOTH directions at once — 23 dirs where cargo resolves 8:
///
/// * **blind to `nros-core` and `nros-rmw`**, which the CLI does compile.
///   `nros-orchestration-ir` spells its dep `nros-rmw = { workspace = true }`,
///   which carries no `path =` at all — the path lives in the ROOT manifest's
///   `[workspace.dependencies]`, a file the leaf-manifest scan never reads. So
///   an edit to either left the stamp FRESH and `setup-cli` skipped the
///   rebuild: exactly the failure this function exists to prevent, reintroduced
///   by its own fix.
/// * **17 dirs over-watched**, all hanging off one edge: `nros-board-common`
///   declares `nros-platform = { optional = true }`, enabled by
///   `deploy-overlay`, which the CLI does not enable. A textual scan cannot see
///   `optional`, so it took every platform port, `nros-node`, `nros-log`,
///   `nros-smoltcp`, `mps2-an385-pac`, `zpico-alloc`, `nros-ghost-types` and
///   three generated msg crates. Editing any of them re-staled the CLI, and a
///   stale CLI re-stales every fixture keyed on its stamp — the cold-leaf
///   cascade issue 0604 was opened to attribute.
///
/// Repairing the walk means hand-rolling workspace-dep inheritance AND
/// optional-dep feature resolution in a file that cannot parse TOML. Cargo
/// computes both exactly, so its answer is recorded instead:
/// `scripts/gen-cli-source-dirs.py` writes the list, this reads it, and
/// `check-cli-source-dirs` fails when the two disagree. The gate is what makes
/// the file safe to trust — without it a stale list is a silent wrong stamp.
///
/// A missing or unreadable file yields `packages/cli` alone, which is the
/// pre-phase-330 behaviour: under-watching, and therefore wrong. It cannot be
/// silent, so [`source_stamp`] refuses to produce a stamp at all in that case.
pub(crate) fn cli_source_dirs(root: &Path) -> Vec<String> {
    let mut dirs = vec!["packages/cli".to_string()];
    let Ok(body) = std::fs::read_to_string(root.join(CLI_SOURCE_DIRS_FILE)) else {
        return dirs;
    };
    let mut seen: BTreeSet<String> = dirs.iter().cloned().collect();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if seen.insert(line.to_string()) {
            dirs.push(line.to_string());
        }
    }
    dirs
}

/// Is the generated closure list present? [`source_stamp`] returns `None`
/// without it rather than stamping over `packages/cli` alone — a smaller
/// closure is a stamp that reports FRESH for a CLI that is not, and "assume
/// fresh" is the one answer a freshness probe must never give.
fn cli_source_dirs_file_present(root: &Path) -> bool {
    root.join(CLI_SOURCE_DIRS_FILE).is_file()
}

/// Run one git command over the WHOLE closure, passing every directory as a
/// pathspec in a single invocation — phase-367 W1.
///
/// Each of the three consumers below used to loop the closure and spawn one git
/// per directory. With nine directories that is nine processes each, and
/// `source_stamp` runs all three: **20 of the ~29 subprocesses a warm
/// `nros sync` spawns were this file**, against a measured ~2.8 ms per spawn
/// and `wait4` at 54 % of the run.
///
/// git takes multiple pathspecs after `--` and unions the results, which is
/// exactly what the loops were doing by concatenation — so this is the same
/// output from 1 process instead of 9, not a change of question.
fn git_over_closure(root: &Path, args: &[&str]) -> Option<String> {
    let dirs = cli_watch_specs(root, &cli_embedded_files(root));
    if dirs.is_empty() {
        return Some(String::new());
    }
    let mut argv: Vec<&str> = args.to_vec();
    argv.push("--");
    argv.extend(dirs.iter().map(String::as_str));
    git(root, &argv)
}

/// Every tracked CLI input, repo-relative. Used by `build.rs` for
/// `cargo:rerun-if-changed`.
pub fn cli_input_files(root: &Path) -> Vec<String> {
    let embedded = cli_embedded_files(root);
    let mut out = Vec::new();
    if let Some(listing) = git_over_closure(root, &["ls-files"]) {
        out.extend(
            listing
                .lines()
                .filter(|l| is_watched(l, &embedded))
                .map(str::to_string),
        );
    }
    out.sort();
    out.dedup();
    out
}

/// CLI inputs that are present but not tracked — new sources someone has
/// written and not yet added.
///
/// Factored out for issue 1018: it is both a stamp component and an attribution
/// arm, and this file's own rule is one expression per stamp input, shared with
/// every reader through the `include!`. Spelling it twice is how the stamp came
/// to watch something different from what the build baked (issue 0561).
///
/// Scoped to `packages/cli` rather than the whole closure, matching the stamp:
/// an untracked file in a path-dep crate outside `packages/cli` is somebody
/// else's work in progress, and staling the CLI on it is the over-watch issue
/// 0604 measured.
///
/// Issue 3149: plus any EMBEDDED file (on [`CLI_EMBEDDED_FILES_FILE`]) that is
/// not tracked yet, wherever it lies. That is not the 0604 over-watch: the
/// file is named one by one because the build reads it, not swept up by a
/// directory.
pub fn untracked_cli_files(root: &Path) -> Vec<String> {
    let embedded = cli_embedded_files(root);
    let mut argv: Vec<&str> = vec![
        "ls-files",
        "--others",
        "--exclude-standard",
        "--",
        "packages/cli",
    ];
    argv.extend(embedded.iter().map(String::as_str));
    let Some(others) = git(root, &argv) else {
        return Vec::new();
    };
    let mut out: Vec<String> = others
        .lines()
        .filter(|l| is_watched(l, &embedded))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The stamp, one hash per [`STAMP_INPUTS`] label, in that order — or `None` in
/// exactly the cases [`source_stamp`] returns `None`.
///
/// Each component is seeded with its own label, so the label is LOAD-BEARING
/// rather than decorative: it is part of the hashed domain, which is what lets
/// `check-stale-cli-attribution` harvest the input set from the code that folds
/// it instead of from a list somebody remembered to update.
pub fn source_stamp_components(root: &Path) -> Option<Vec<(&'static str, String)>> {
    // Issue 0604 — without the generated closure list the watched set silently
    // shrinks to `packages/cli`, and a smaller closure reports FRESH for a CLI
    // that is not. `None` sends the caller down the same path as "outside a git
    // checkout": skip the check, never guess.
    if !cli_source_dirs_file_present(root) {
        return None;
    }
    let mut out: Vec<(&'static str, String)> = Vec::new();

    // STAMP INPUT: cli_sources
    //
    // Every CLI source's content, tracked or not, in ONE path-sorted stream.
    //
    // Tracked and untracked are not two inputs, and splitting them into two
    // components is a bug this file already knows the shape of: a `git add` of
    // a new source moves it from one set to the other without changing a byte,
    // so two components would both move and the fold would differ — the
    // 2026-08-01 regression (build, commit, and the next verb refuses) arriving
    // through the other door. The old code folded them into one running hash
    // and survived only because the untracked file happened to sort last;
    // sorting the merged map makes the invariant STRUCTURAL instead of lucky.
    //
    // The closure is `packages/cli` plus its local path-dep closure, the same
    // one the rest of this file uses. Hardcoding `packages/cli` here is what
    // let an edit to `packages/core/nros-orchestration-ir` leave the stamp
    // unchanged.
    let embedded = cli_embedded_files(root);
    let dirs = cli_watch_specs(root, &embedded);
    let entries = content_entries(
        root,
        &dirs,
        &modified_cli_files(root),
        &untracked_cli_files(root),
        |p: &str| is_watched(p, &embedded),
    )?;
    let h = fold_entries(fnv1a(b"cli_sources", FNV_OFFSET), &entries);
    out.push(("cli_sources", format!("{h:016x}")));

    // STAMP INPUT: play_launch_pin
    //
    // Issue 0561. Not a file under any watched directory — and `is_cli_input`
    // excludes `/third-party/` besides — but `build.rs` bakes it into the
    // binary, so by this file's own rule ("any input list here that watches
    // less than what the build consumes is the issue-0196 shape") it belongs in
    // the stamp. Folded in unconditionally, including the uninitialised case,
    // so that `git submodule update --init` moves the stamp: that init changes
    // what the next build bakes.
    let mut h = fnv1a(b"play_launch_pin", FNV_OFFSET);
    h = fnv1a(
        play_launch_pin(root)
            .unwrap_or_else(|| "unknown".to_string())
            .as_bytes(),
        h,
    );
    out.push(("play_launch_pin", format!("{h:016x}")));

    debug_assert_eq!(
        out.iter().map(|(l, _)| *l).collect::<Vec<_>>(),
        STAMP_INPUTS.to_vec(),
        "the component order must match STAMP_INPUTS — every reader joins on it"
    );
    Some(out)
}

/// Every source under `specs` that `keep` admits, path -> `"<mode> <sha> 0"`:
/// the index entry, with a worktree edit (`modified`) or an untracked file
/// (`untracked`) hashed as git would record it, so a value is byte-identical
/// before and after a commit.
///
/// Issue 2441 — ONE spelling of "the content of a set of CLI sources", shared by
/// the source stamp's `cli_sources` input and [`planning_stamp`]. A second copy
/// of this loop is how the two would come to disagree about what an edit is.
///
/// Tracked and untracked are one stream (see `cli_sources` below): a `git add`
/// moves a file between them without changing a byte, and the merged, sorted
/// map makes that invariant structural.
fn content_entries(
    root: &Path,
    specs: &[String],
    modified: &[String],
    untracked: &[String],
    keep: impl Fn(&str) -> bool,
) -> Option<std::collections::BTreeMap<String, String>> {
    let modified: std::collections::HashMap<&str, String> = hash_objects(root, modified)
        .into_iter()
        .zip(modified)
        .map(|(sha, path)| (path.as_str(), sha))
        .collect();
    let mut entries: std::collections::BTreeMap<String, String> = Default::default();
    let idx = if specs.is_empty() {
        String::new()
    } else {
        let mut argv: Vec<&str> = vec!["ls-files", "-s", "--"];
        argv.extend(specs.iter().map(String::as_str));
        git(root, &argv)?
    };
    for line in idx.lines() {
        // "<mode> <sha> <stage>\t<path>" — skip anything that does not parse
        // rather than aborting the whole stamp on one odd entry.
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        if !keep(path) {
            continue;
        }
        let mut fields = meta.split_whitespace();
        let mode = fields.next().unwrap_or("100644");
        let index_sha = fields.next().unwrap_or("");
        let sha = modified.get(path).map(String::as_str).unwrap_or(index_sha);
        entries.insert(path.to_string(), format!("{mode} {sha} 0"));
    }
    // Untracked sources, same encoding, mode from the filesystem — which is the
    // mode git would record for them, so an entry's value is byte-identical
    // before and after it is committed.
    let untracked: Vec<String> = untracked.iter().filter(|p| keep(p)).cloned().collect();
    let shas = hash_objects(root, &untracked);
    for (rel, sha) in untracked.iter().zip(shas) {
        let mode = file_index_mode(&root.join(rel));
        entries.insert(rel.clone(), format!("{mode} {sha} 0"));
    }
    Some(entries)
}

/// Continue `h` (a component's label seed) over every `(path, entry)` of
/// [`content_entries`]. The seed stays at the call site, spelled
/// `fnv1a(b"<label>", FNV_OFFSET)`: that is what `check-stale-cli-attribution`
/// harvests a stamp input from.
fn fold_entries(mut h: u64, entries: &std::collections::BTreeMap<String, String>) -> u64 {
    for (path, meta) in entries {
        h = fnv1a(path.as_bytes(), h);
        h = fnv1a(meta.as_bytes(), h);
    }
    h
}

/// A stamp of the CLI sources as they exist right now, or `None` outside a git
/// checkout (a tarball build, a vendored copy) — in which case the caller must
/// skip the check rather than guess.
///
/// Three components, because "what the sources are" is not one question:
///
/// 1. **Index blob SHAs** (`ls-files -s`). Cheap: git already computed these,
///    so nothing is re-hashed. Covers committed and staged content.
/// 2. **Worktree blob SHAs of files git reports as modified.** The index SHA
///    is stale for an unstaged edit — which is the *common* case, someone
///    editing codegen and rebuilding — so those files are re-hashed via
///    `git hash-object`, and their SHA REPLACES the index one **in the same
///    encoding**. Same encoding is load-bearing: hashing dirty content as
///    raw bytes made the stamp of a dirty file differ from the stamp of the
///    SAME bytes once committed, so every `git commit` of CLI sources
///    re-staled a binary built seconds earlier from identical content
///    (observed live 2026-08-01: build → commit → "checkout moved" stale
///    error on the very next verb). Usually zero files, at most a handful.
/// 3. **Untracked-but-present sources**, hashed the same way (`hash-object`
///    + a synthesized index-style meta) for the same reason: committing a
///      new file must not change the stamp of unchanged content.
///
/// Component 2 is what makes a rebase silent: git compares content, so a
/// touched-but-identical file simply is not reported as modified. And blob
/// SHAs are what make a COMMIT silent: identical bytes hash identically
/// whether they sit in the worktree, the index, or HEAD.
///
/// Issue 1018 made this the FOLD of [`source_stamp_components`] rather than a
/// second walk over the same inputs. The alternative — a component function
/// beside an unchanged whole-stamp function — is the shape this file's own
/// header warns about ("before this there were three spellings of *is the CLI
/// stale*, two of them real implementations"): two walks agree by inspection
/// until one of them gains an input.
pub fn source_stamp(root: &Path) -> Option<String> {
    let mut h = FNV_OFFSET;
    for (label, part) in source_stamp_components(root)? {
        h = fnv1a(label.as_bytes(), h);
        h = fnv1a(part.as_bytes(), h);
    }
    Some(format!("{h:016x}"))
}

/// Repo-relative location of the generated planning set (issue 2441).
const CLI_PLANNING_SET_FILE: &str = "packages/cli/cli-planning-set.txt";

/// `path` is `prefix` or lies under it (a component boundary, not a string
/// prefix: `nros-cli` must not cover `nros-cli-core`).
fn is_under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The planning set's `+` (included) and `-` (excluded) paths, or `None` when
/// the file is missing or names nothing.
fn planning_set(root: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let body = std::fs::read_to_string(root.join(CLI_PLANNING_SET_FILE)).ok()?;
    let (mut plus, mut minus) = (Vec::new(), Vec::new());
    for line in body.lines() {
        if let Some(p) = line.strip_prefix("+ ") {
            plus.push(p.trim().to_string());
        } else if let Some(m) = line.strip_prefix("- ") {
            minus.push(m.trim().to_string());
        }
    }
    (!plus.is_empty()).then_some((plus, minus))
}

/// Issue 2441 — the CLI's PLANNING fingerprint: the content of every source
/// the workspace fixture road runs, over the sources AS THEY ARE ON DISK.
///
/// The set is `packages/cli/cli-planning-set.txt`, generated by
/// `scripts/gen-cli-planning-set.py` and gated by `check-cli-planning-set`
/// (the `cli-source-dirs.txt` arrangement, for the reason that file records:
/// this is `include!`d by `build.rs`, so it can neither parse TOML nor run
/// `cargo metadata`, and the reach walk is no work for every `nros build`).
/// It is the source stamp's closure minus what no fixture build runs — leaf
/// verbs (`nros doctor`), test-only code, scaffolding outside the binary — so
/// it moves for a change to what `nros configure` / `nros build` hand a build,
/// and does NOT move for a `doctor.rs` edit, which the source stamp does.
///
/// Two readers: `build.rs` bakes it as `NROS_CLI_PLANNING_STAMP` (the
/// configure stamp records that, so a planning change re-runs configure), and
/// `nros planning-stamp` prints it for the sources now (the workspace fixture
/// signature hashes that, through `codegen-fingerprint.sh`).
///
/// Issue 3149 -- the same blind spot as the source stamp, one stamp over: the
/// planning set's sources were filtered by the extension rule, so a JSON / TOML
/// / C file a planning crate embeds (`runtime-interface-types.json` in
/// `nros-orchestration-ir`, the knob catalog's `config-names.toml`) did not
/// move it. A file on the generated embedded-file list
/// ([`cli_embedded_files`]) is a planning input when:
///
/// * it lies in the planning set (under a `+` path and no `-` path) -- the same
///   location test every planning source passes, since an embed sits beside
///   the crate that reads it; so an embed under an excluded path (a scaffold
///   template under `examples/templates/`, a fixture in an excluded `tests/`)
///   stays out, and the stamp does not move for it, as today; or
/// * it lies outside EVERY closure directory -- the RMW and serdes descriptors
///   (`packages/rmw/*/nros-rmw.toml`, `package.xml`) that `nros-cli-core`'s and
///   `cargo-nano-ros`'s build scripts read. Location cannot place those, and
///   the readers are planning crates, so they are in.
///
/// `None` without the set file — never a stamp over a guessed set.
pub fn planning_stamp(root: &Path) -> Option<String> {
    let (plus, minus) = planning_set(root)?;
    let embedded = cli_embedded_files(root);
    let dirs = cli_source_dirs(root);
    let far: Vec<String> = embedded
        .iter()
        .filter(|f| !dirs.iter().any(|d| is_under(f, d)))
        .cloned()
        .collect();
    let keep = |p: &str| {
        (is_watched(p, &embedded)
            && plus.iter().any(|d| is_under(p, d))
            && !minus.iter().any(|d| is_under(p, d)))
            || far.iter().any(|f| f == p)
    };
    let mut specs = plus.clone();
    specs.extend(far.iter().cloned());
    let over = |args: &[&str]| -> Vec<String> {
        let mut argv: Vec<&str> = args.to_vec();
        argv.push("--");
        argv.extend(specs.iter().map(String::as_str));
        git(root, &argv)
            .map(|o| o.lines().filter(|l| keep(l)).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let modified = over(&["diff", "--name-only"]);
    // Untracked files only under `packages/cli`, as the source stamp scopes
    // them (issue 0604): that keeps this a function of what `build.rs`
    // watches, so the baked and the on-disk value cannot disagree on a file
    // nothing re-runs the build script for.
    let untracked: Vec<String> = untracked_cli_files(root)
        .into_iter()
        .filter(|p| keep(p))
        .collect();
    let entries = content_entries(root, &specs, &modified, &untracked, keep)?;
    Some(format!(
        "{:016x}",
        fold_entries(fnv1a(b"cli_planning", FNV_OFFSET), &entries)
    ))
}

/// Blob SHAs for `files` (repo-relative), in order — one `git hash-object`
/// batch call. Missing/unreadable files hash to an empty string, which can
/// never equal an index SHA, so a vanished file still perturbs the stamp.
fn hash_objects(root: &Path, files: &[String]) -> Vec<String> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut args: Vec<&str> = vec!["hash-object", "--"];
    args.extend(files.iter().map(String::as_str));
    let out = git(root, &args).unwrap_or_default();
    let mut shas: Vec<String> = out.lines().map(str::to_string).collect();
    shas.resize(files.len(), String::new());
    shas
}

/// The index mode git would record for a filesystem entry (100755 for
/// executables, 100644 otherwise — symlinks/dirs don't reach here through
/// the `is_cli_input` filter).
fn file_index_mode(path: &Path) -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(m) if m.permissions().mode() & 0o111 != 0 => "100755",
        _ => "100644",
    }
}

/// CLI inputs whose worktree content differs from the index.
///
/// Also used for the error message: naming the files someone is editing is far
/// more useful than naming whichever file happened to sort first, which is all
/// the mtime predicate could report.
pub fn modified_cli_files(root: &Path) -> Vec<String> {
    // Over the SAME closure as the index side. An earlier draft fixed the index
    // half and left this hardcoded to `packages/cli`, so an edit to an
    // out-of-tree path dep changed no component of the stamp and the binary
    // still reported FRESH — the very bug the closure was added to fix,
    // surviving in the other half of the same function.
    let embedded = cli_embedded_files(root);
    let mut out = Vec::new();
    if let Some(listing) = git_over_closure(root, &["diff", "--name-only"]) {
        out.extend(
            listing
                .lines()
                .filter(|l| is_watched(l, &embedded))
                .map(str::to_string),
        );
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test that runs `git init` or `git worktree add` in a temp dir must not
    /// be steerable by an inherited git environment — issues 0986/0988: under
    /// an inherited `GIT_DIR` (which a push from a linked worktree sets, i.e.
    /// how parallel sessions here work) `git init <tmp>` builds nothing and
    /// writes into the CALLER's repository instead. The shared helper the
    /// production `git()` uses (issue 1659), so the tests and the code they
    /// test clear the same list.
    fn sh(dir: &Path, cmd: &str) {
        let mut command = std::process::Command::new("sh");
        nros_clear_inherited_git_env(&mut command);
        let ok = command
            .args(["-c", cmd])
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(ok, "command failed: {cmd}");
    }

    /// A synthetic checkout needs the generated closure list, or
    /// [`source_stamp`] refuses to stamp at all (issue 0604). Empty is right
    /// here: these fixtures have no crates outside `packages/cli`, so cargo's
    /// resolve for them would name none either.
    fn write_closure_list(root: &Path) {
        std::fs::write(root.join(CLI_SOURCE_DIRS_FILE), "# test fixture\n").unwrap();
    }

    /// Issue 0604 — the closure list decides what is watched, so the two
    /// directions it can be wrong in are the two things worth asserting: a dir
    /// it names is watched, and one it does not name is not.
    ///
    /// The old textual walk got BOTH wrong at once on the real tree (blind to
    /// `workspace = true`, so `nros-rmw` went unwatched; blind to
    /// `optional = true`, so 17 crates the CLI never compiles did). Neither
    /// half had a test, because a walk's closure is only checkable against
    /// cargo — which is now `check-cli-source-dirs`' job, and this is the other
    /// half: that the list is actually obeyed.
    /// phase-363 — the membership rule is ASSERTED, not trusted.
    ///
    /// `source-manifest.sh`'s self-test opens by saying its properties "are
    /// asserted rather than trusted", and lists NO TYPE FILTER first. This
    /// predicate is the opposite case — it watches whole crate dirs, so it MUST
    /// filter or a `tests/fixtures/**` edit would stale the CLI — which makes
    /// the filter itself the thing that needs asserting. It had never been
    /// tested, and `askama.toml` was missing from it.
    #[test]
    fn the_input_filter_covers_what_the_build_consumes() {
        for watched in [
            "packages/cli/nros-cli-core/src/cmd/ws.rs",
            "packages/cli/rosidl-bindgen/templates/msg.rs.jinja",
            "packages/cli/rosidl-bindgen/Cargo.toml",
            "packages/cli/Cargo.lock",
            CLI_SOURCE_DIRS_FILE,
            // decides WHICH templates askama compiles in — the `.jinja`
            // argument one file over.
            "packages/cli/rosidl-bindgen/askama.toml",
            // embedded by `include_str!` (phase-517 W12)
            "packages/cli/cargo-nano-ros/templates/roles/c/client.component.c",
            "examples/templates/multi-node-workspace/README.md",
            // issue 2441 — read by build scripts, compiled in.
            CLI_PLANNING_SET_FILE,
            "packages/cli/nros-cli-core/src/codegen/entry/packs/entry/c/pack.toml",
            "packages/cli/rosidl-codegen/packs/c/pack.toml",
            // issue 3149 -- the list that names every other embedded file.
            CLI_EMBEDDED_FILES_FILE,
        ] {
            assert!(is_cli_input(watched), "should be a CLI input: {watched}");
        }

        for ignored in [
            // fixture DATA: a blanket `.toml`/`.json` clause would pull these
            // in, and a fixture edit would then force a CLI rebuild for nothing.
            "packages/cli/nros-cli-core/tests/fixtures/orchestration/plan_pub_sub.json",
            "packages/cli/nros-cli-core/tests/fixtures/board-workspace/packages/boards/linux/nros-board.toml",
            // vendored + CLI-test trees: a parallel session touching them must
            // not read as CLI staleness.
            "packages/cli/third-party/play_launch/src/lib.rs",
            "packages/cli/testing_workspaces/ros2_rust_examples/Cargo.toml",
        ] {
            assert!(
                !is_cli_input(ignored),
                "should NOT be a CLI input: {ignored}"
            );
        }
    }

    /// `include_str!` / `include_bytes!` targets of `sources` (repo-relative
    /// `.rs` files under `root`) that the stamp would not watch, and how many
    /// embeds were seen. Code after a `#[cfg(test)]` line, and a `src/tests.rs`
    /// (a test module in its own file), is not part of the binary, so its
    /// embeds are not inputs; nor is an embedded `.rs`, which the rule already
    /// watches. Textual, so approximate: the authority is the compiler's
    /// record, checked by `check-cli-embedded-files`.
    fn unwatched_embeds(
        root: &Path,
        sources: &[String],
        embedded: &BTreeSet<String>,
    ) -> (Vec<String>, usize) {
        let mut bad = Vec::new();
        let mut seen = 0usize;
        for rel in sources {
            let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
                continue;
            };
            // A `src/tests.rs` is a `#[cfg(test)] mod tests;` in its own file.
            if rel.ends_with("/tests.rs") {
                continue;
            }
            let live = text.split("\n#[cfg(test)]").next().unwrap_or("");
            for macro_name in ["include_str!(\"", "include_bytes!(\""] {
                for chunk in live.split(macro_name).skip(1) {
                    let Some(target) = chunk.split('"').next() else {
                        continue;
                    };
                    if target.ends_with(".rs") {
                        continue;
                    }
                    let joined = root
                        .join(rel)
                        .parent()
                        .expect("file has a dir")
                        .join(target);
                    let Ok(abs) = joined.canonicalize() else {
                        continue;
                    };
                    let Ok(inside) = abs.strip_prefix(root) else {
                        continue;
                    };
                    let file = inside.to_string_lossy().into_owned();
                    if !is_watched(&file, embedded) {
                        bad.push(format!("{rel} embeds {file}"));
                    }
                    seen += 1;
                }
            }
        }
        (bad, seen)
    }

    /// Every file a closure crate embeds with `include_str!` /
    /// `include_bytes!` is a stamp input -- read from the TREE over EVERY crate
    /// the CLI compiles (`packages/cli` and each `cli-source-dirs.txt` entry),
    /// issue 3149. It used to read `packages/cli` alone, so the JSON, TOML and
    /// C files closure crates outside it embed were never checked, and it
    /// skipped any target under `/tests/`, which wrongly skipped the codegen
    /// fingerprint corpus the binary is compiled with. The compiler's own
    /// record is checked by `check-cli-embedded-files`; this is the buildless
    /// half, so a new embed fails here before anyone regenerates the list.
    #[test]
    fn every_embedded_file_is_watched() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .expect("repo root");
        let mut argv: Vec<String> = vec!["ls-files".into(), "--".into()];
        argv.extend(cli_source_dirs(&root));
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let Some(listing) = git(&root, &argv) else {
            panic!(
                "`git ls-files` failed under {} — this test reads the tracked tree",
                root.display()
            )
        };
        let sources: Vec<String> = listing
            .lines()
            .filter(|l| {
                l.ends_with(".rs")
                    && l.contains("/src/")
                    && !l.contains("/third-party/")
                    && !l.contains("/testing_workspaces/")
            })
            .map(str::to_string)
            .collect();
        let (bad, seen) = unwatched_embeds(&root, &sources, &cli_embedded_files(&root));
        assert!(
            bad.is_empty(),
            "embedded files the source stamp does not watch (rebuild the release CLI, then \
             regenerate the list with python3 scripts/gen-cli-embedded-files.py):\n  {}",
            bad.join("\n  ")
        );
        assert!(seen > 0, "no embedded file found — did the scan move?");
        assert!(
            sources.iter().any(|s| !s.starts_with("packages/cli/")),
            "the scan read no crate outside packages/cli -- its reach shrank back"
        );
    }

    /// The guard above, on a planted tree: a crate OUTSIDE `packages/cli`
    /// embeds a `.json` no extension rule admits. Unlisted, it is reported;
    /// listed, it is watched; an embed inside a `#[cfg(test)]` module is not
    /// an input either way.
    #[test]
    fn the_embed_guard_catches_a_planted_file_outside_packages_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("packages/core/x/src")).unwrap();
        std::fs::create_dir_all(root.join("packages/core/x/data")).unwrap();
        std::fs::write(root.join("packages/core/x/data/table.json"), "{}\n").unwrap();
        std::fs::write(root.join("packages/core/x/data/fixture.json"), "{}\n").unwrap();
        std::fs::write(
            root.join("packages/core/x/src/lib.rs"),
            "const T: &str = include_str!(\"../data/table.json\");\n\
             #[cfg(test)]\nmod tests { const F: &str = include_str!(\"../data/fixture.json\"); }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("packages/core/x/src/tests.rs"),
            "const G: &str = include_str!(\"../data/fixture.json\");\n",
        )
        .unwrap();
        let sources = vec![
            "packages/core/x/src/lib.rs".to_string(),
            "packages/core/x/src/tests.rs".to_string(),
        ];

        let (bad, seen) = unwatched_embeds(&root, &sources, &BTreeSet::new());
        assert_eq!(seen, 1, "the test-module embeds are not inputs");
        assert_eq!(
            bad,
            vec!["packages/core/x/src/lib.rs embeds packages/core/x/data/table.json".to_string()]
        );

        let listed: BTreeSet<String> = ["packages/core/x/data/table.json".to_string()].into();
        let (bad, _) = unwatched_embeds(&root, &sources, &listed);
        assert!(bad.is_empty(), "a listed embed is watched: {bad:?}");
    }

    /// Issue 3149's acceptance, on the live tree: each file the issue names is
    /// on the list, so the stamp hashes it.
    #[test]
    fn the_files_issue_3149_names_are_watched() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .expect("repo root");
        let embedded = cli_embedded_files(&root);
        for f in [
            "packages/core/nros-orchestration-ir/data/runtime-interface-types.json",
            "packages/tooling/nros-knob-catalog/config-names.toml",
            "packages/tooling/nros-knob-catalog/config-exemptions.toml",
            "packages/boards/nros-board-common/c/threadx_hooks.c",
            "packages/core/nros-core/src/codegen_version.range",
            "packages/cli/nros-cli-core/src/builder/knob_road_coverage.tsv",
        ] {
            assert!(is_watched(f, &embedded), "not a stamp input: {f}");
            assert!(
                cli_input_files(&root).iter().any(|w| w == f),
                "listed but not read by the stamp's git walk: {f}"
            );
        }
    }

    /// An embedded file moves the stamp when it is on the list -- including
    /// one OUTSIDE every closure directory (a descriptor a build script reads),
    /// which only `cli_watch_specs` brings into the walk -- and does not when
    /// it is not.
    #[test]
    fn a_listed_embedded_file_moves_the_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        std::fs::create_dir_all(root.join("packages/cli/x/src")).unwrap();
        std::fs::write(root.join("packages/cli/x/src/lib.rs"), "fn a() {}\n").unwrap();
        for f in [
            "packages/core/listed/data/table.json",
            "packages/core/listed/data/other.json",
            "packages/rmw/far/nros-rmw.toml",
        ] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "1\n").unwrap();
        }
        std::fs::write(
            root.join(CLI_SOURCE_DIRS_FILE),
            "# generated\npackages/core/listed\n",
        )
        .unwrap();
        std::fs::write(
            root.join(CLI_EMBEDDED_FILES_FILE),
            "# generated\npackages/core/listed/data/table.json\npackages/rmw/far/nros-rmw.toml\n\
             packages/rmw/far/new.toml\n",
        )
        .unwrap();
        sh(root, "git add -A && git commit -qm init");
        let base = source_stamp(root).expect("stamp");

        std::fs::write(root.join("packages/core/listed/data/other.json"), "2\n").unwrap();
        assert_eq!(
            source_stamp(root).as_deref(),
            Some(base.as_str()),
            "an unlisted .json in a closure dir is not an input"
        );
        for f in [
            "packages/core/listed/data/table.json",
            "packages/rmw/far/nros-rmw.toml",
        ] {
            std::fs::write(root.join(f), "2\n").unwrap();
            assert_ne!(
                source_stamp(root).as_deref(),
                Some(base.as_str()),
                "a listed embedded file must move the stamp: {f}"
            );
            std::fs::write(root.join(f), "1\n").unwrap();
            assert_eq!(
                source_stamp(root).as_deref(),
                Some(base.as_str()),
                "restored: {f}"
            );
        }
        // A listed file that is not tracked yet (a new embed, before `git add`)
        // is an input too, wherever it lies.
        std::fs::write(root.join("packages/rmw/far/new.toml"), "1\n").unwrap();
        assert_ne!(
            source_stamp(root).as_deref(),
            Some(base.as_str()),
            "an untracked listed file must move the stamp"
        );
    }

    /// The literal above would agree with itself forever if the rule changed
    /// shape. This one reads the TREE: every tracked `askama.toml` under a
    /// watched dir must be an input, so a second one added elsewhere — or a
    /// rule rewritten to match by path rather than basename — fails here.
    #[test]
    fn every_tracked_askama_config_is_watched() {
        // <root>/packages/cli/nros-cli-core -> <root>
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .expect("repo root");
        // Issue 1552 — the CLI is built and tested from a checkout; a `git
        // ls-files` that answers nothing is a broken environment, and a `return`
        // here PASSED having asserted nothing.
        let Some(listing) = git(&root, &["ls-files", "--", "packages/cli"]) else {
            panic!(
                "`git ls-files` failed under {} — this test reads the tracked tree",
                root.display()
            )
        };
        let mut seen = 0usize;
        for rel in listing.lines().filter(|l| l.ends_with("askama.toml")) {
            if rel.contains("/third-party/") || rel.contains("/testing_workspaces/") {
                continue;
            }
            assert!(
                is_cli_input(rel),
                "tracked askama config not watched: {rel}"
            );
            seen += 1;
        }
        assert!(
            seen > 0,
            "no tracked askama.toml found — did the rule move?"
        );
    }

    #[test]
    fn the_closure_list_decides_what_is_watched() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        std::fs::create_dir_all(root.join("packages/cli/x/src")).unwrap();
        std::fs::write(root.join("packages/cli/x/src/lib.rs"), "fn a() {}\n").unwrap();
        for dir in ["packages/core/listed", "packages/core/unlisted"] {
            std::fs::create_dir_all(root.join(dir).join("src")).unwrap();
            std::fs::write(root.join(dir).join("src/lib.rs"), "fn c() {}\n").unwrap();
        }
        std::fs::write(
            root.join(CLI_SOURCE_DIRS_FILE),
            "# generated\npackages/core/listed\n",
        )
        .unwrap();
        sh(root, "git add -A && git commit -qm init");

        let base = source_stamp(root).expect("stamp in a git checkout");

        std::fs::write(
            root.join("packages/core/unlisted/src/lib.rs"),
            "fn c() {}\nfn d() {}\n",
        )
        .unwrap();
        assert_eq!(
            source_stamp(root).as_deref(),
            Some(base.as_str()),
            "an unlisted dir must not move the stamp — that over-watch is what \
             re-staled the CLI (and through it every fixture) on edits to \
             nros-node and the platform ports"
        );

        std::fs::write(
            root.join("packages/core/listed/src/lib.rs"),
            "fn c() {}\nfn d() {}\n",
        )
        .unwrap();
        assert_ne!(
            source_stamp(root).as_deref(),
            Some(base.as_str()),
            "a listed dir MUST move the stamp — missing this is how an edit to \
             nros-rmw left `setup-cli` reporting success without rebuilding"
        );
    }

    /// Issue 3148 -- the codegen version the emitter is compiled from lives in
    /// `codegen_version.range`, which no `.rs` edit accompanies on a bump. An
    /// edit to it must move the stamp, or `setup-cli` keeps a binary that
    /// emits the old number.
    #[test]
    fn a_codegen_range_edit_moves_the_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        std::fs::create_dir_all(root.join("packages/cli/x/src")).unwrap();
        std::fs::write(root.join("packages/cli/x/src/lib.rs"), "fn a() {}\n").unwrap();
        std::fs::create_dir_all(root.join("packages/core/nros-core/src")).unwrap();
        const RANGE: &str = "packages/core/nros-core/src/codegen_version.range";
        std::fs::write(root.join(RANGE), "18 21\n").unwrap();
        // issue 3149 -- watched because the embedded list names it.
        std::fs::write(
            root.join(CLI_EMBEDDED_FILES_FILE),
            format!("# generated\n{RANGE}\n"),
        )
        .unwrap();
        std::fs::write(
            root.join(CLI_SOURCE_DIRS_FILE),
            "# generated\npackages/core/nros-core\n",
        )
        .unwrap();
        sh(root, "git add -A && git commit -qm init");

        let base = source_stamp(root).expect("stamp in a git checkout");
        std::fs::write(root.join(RANGE), "18 22\n").unwrap();
        assert_ne!(
            source_stamp(root).as_deref(),
            Some(base.as_str()),
            "a codegen range bump must re-stale the CLI"
        );
    }

    /// Issue 3149 on the planning stamp: an embedded file the planning set
    /// covers moves it, as does a listed file outside every closure dir (a
    /// descriptor a planning crate's build script reads); a listed file under
    /// an EXCLUDED path, and an unlisted data file, do not.
    #[test]
    fn a_listed_embedded_file_moves_the_planning_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        for f in [
            "packages/cli/x/src/lib.rs",
            "packages/core/plan/src/lib.rs",
            "packages/core/plan/data/table.json",
            "packages/core/plan/data/unlisted.json",
            "packages/core/plan/tests/fixture.json",
            "packages/rmw/far/nros-rmw.toml",
        ] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "1\n").unwrap();
        }
        std::fs::write(root.join(CLI_SOURCE_DIRS_FILE), "# g\npackages/core/plan\n").unwrap();
        std::fs::write(
            root.join(CLI_EMBEDDED_FILES_FILE),
            "# g\npackages/core/plan/data/table.json\npackages/core/plan/tests/fixture.json\n\
             packages/rmw/far/nros-rmw.toml\n",
        )
        .unwrap();
        std::fs::write(
            root.join(CLI_PLANNING_SET_FILE),
            "+ packages/core/plan\n- packages/core/plan/tests\n",
        )
        .unwrap();
        sh(root, "git add -A && git commit -qm init");
        let base = planning_stamp(root).expect("planning stamp");

        for f in [
            "packages/core/plan/tests/fixture.json",
            "packages/core/plan/data/unlisted.json",
        ] {
            std::fs::write(root.join(f), "2\n").unwrap();
            assert_eq!(
                planning_stamp(root).as_deref(),
                Some(base.as_str()),
                "outside the planning inputs, must not move it: {f}"
            );
            std::fs::write(root.join(f), "1\n").unwrap();
        }
        for f in [
            "packages/core/plan/data/table.json",
            "packages/rmw/far/nros-rmw.toml",
        ] {
            std::fs::write(root.join(f), "2\n").unwrap();
            assert_ne!(
                planning_stamp(root).as_deref(),
                Some(base.as_str()),
                "a planning input must move the planning stamp: {f}"
            );
            std::fs::write(root.join(f), "1\n").unwrap();
        }
        assert_eq!(
            planning_stamp(root).as_deref(),
            Some(base.as_str()),
            "restored"
        );
    }

    /// Issue 0604 — no list, no stamp. Falling back to `packages/cli` alone
    /// would report FRESH for a CLI whose out-of-cli deps had changed, and
    /// "assume fresh" is the one answer a freshness probe must never give.
    #[test]
    fn a_missing_closure_list_refuses_to_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        std::fs::create_dir_all(root.join("packages/cli/x/src")).unwrap();
        std::fs::write(root.join("packages/cli/x/src/lib.rs"), "fn a() {}\n").unwrap();
        sh(root, "git add -A && git commit -qm init");

        assert!(
            source_stamp(root).is_none(),
            "a checkout with no {CLI_SOURCE_DIRS_FILE} must yield None, not a \
             stamp over a silently smaller closure"
        );
        write_closure_list(root);
        assert!(
            source_stamp(root).is_some(),
            "and it must stamp once the list is there"
        );
    }

    /// Issues 1336 + 1306 — the index `build.rs` watches is where GIT says it
    /// is, in BOTH checkout shapes.
    ///
    /// Measured in each shape rather than reasoned about, the
    /// `check-hook-repo-side-effects` precedent: a claim about a checkout shape
    /// is only worth what it was measured in. That is exactly how the defect
    /// survived — `<root>/.git/index` is CORRECT in a main checkout, so the
    /// literal looked fine everywhere anyone looked, while every agent worktree
    /// (the default here) silently watched nothing.
    ///
    /// The negative control is in the middle: the pre-fix literal must NOT
    /// resolve in the worktree, or this test would pass over the old code too.
    #[test]
    fn the_index_resolves_in_a_main_checkout_and_in_a_linked_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        sh(&main, "git init -q -b main .");
        std::fs::write(main.join("f.rs"), "fn a() {}\n").unwrap();
        sh(&main, "git add f.rs && git commit -qm init");

        // Shape 1: a main checkout, where `.git` is a directory.
        let main_index = git_index_path(&main).expect("index in a main checkout");
        assert!(
            main_index.is_file(),
            "resolved index must exist: {}",
            main_index.display()
        );
        assert_eq!(main_index, main.join(".git").join("index"));
        assert!(in_git_checkout(&main));

        // Shape 2: a linked worktree, where `.git` is a FILE and the index
        // lives under `<common>/.git/worktrees/<name>/`.
        let wt = tmp.path().join("wt");
        sh(
            &main,
            &format!("git worktree add -q -b wt {} HEAD", wt.display()),
        );
        assert!(
            wt.join(".git").is_file(),
            "a linked worktree's `.git` is a file, not a directory"
        );
        assert!(
            !wt.join(".git").join("index").exists(),
            "the pre-fix literal `<root>/.git/index` must not resolve here — \
             if it did, this test would pass against the defect"
        );
        let wt_index = git_index_path(&wt).expect("index in a linked worktree");
        assert!(
            wt_index.is_file(),
            "resolved index must exist: {}",
            wt_index.display()
        );
        assert_ne!(
            wt_index, main_index,
            "a linked worktree has its OWN index; watching the main \
             checkout's would be a different wrong answer"
        );

        // And the watch has to be load-bearing: a commit in the worktree must
        // move the file we just named, because that is the input the stamp
        // reads and the event that has to re-bake it.
        let before = std::fs::read(&wt_index).unwrap();
        std::fs::write(wt.join("g.rs"), "fn b() {}\n").unwrap();
        sh(&wt, "git add g.rs && git commit -qm second");
        assert_ne!(
            before,
            std::fs::read(&wt_index).unwrap(),
            "a commit must change the file the stamp's `rerun-if-changed` names"
        );
    }

    /// The other half of the 1336 decision: silence is only for "no repository
    /// here". Outside a checkout there is no index AND no stamp, so `build.rs`
    /// has nothing to watch and nothing to warn about; a tarball build must not
    /// print a `cargo:warning` on every compile.
    #[test]
    fn outside_a_repository_there_is_no_index_and_no_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(
            !in_git_checkout(root),
            "a bare temp dir must not read as a checkout — if TMPDIR is inside \
             a repository this test is measuring the wrong thing"
        );
        assert!(git_index_path(root).is_none());
        assert!(
            source_stamp(root).is_none(),
            "and the stamp refuses too, which is why the silence is correct"
        );
    }

    /// `git -C <root> rev-parse HEAD`, run CLEAN — the expected answer, taken
    /// independently of whatever process environment the assertion runs in.
    fn head_of(root: &Path) -> String {
        let out = nros_git_command("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("spawn git");
        assert!(out.status.success(), "rev-parse HEAD in {}", root.display());
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Issue 1659 — under an INHERITED `GIT_DIR` naming another repository,
    /// the play_launch pin is still the submodule's own HEAD.
    ///
    /// `git bisect run` exports `GIT_DIR`, and `GIT_DIR` overrides `-C`; before
    /// the fix every `nros` built under it stamped the SUPERPROJECT's HEAD as
    /// its play_launch pin and `nros sync` refused the resolver. The variable
    /// has to be INHERITED to test that — setting it on a `Command` this test
    /// builds would test the helper's arguments, not the process environment
    /// the real spawn reads — and a test must not write to its own process's
    /// environment, which every concurrently running test reads. So the
    /// assertion runs in a CHILD: this same test binary, re-run on this one
    /// test with `GIT_DIR` set in the child's environment.
    #[test]
    fn play_launch_pin_ignores_an_inherited_git_dir() {
        const ROOT: &str = "NROS_TEST_1659_ROOT";
        const WANT: &str = "NROS_TEST_1659_WANT";
        if let Some(root) = std::env::var_os(ROOT) {
            // The child: `GIT_DIR` arrived from the parent's spawn.
            assert!(
                std::env::var_os("GIT_DIR").is_some(),
                "the child must run with an inherited GIT_DIR, or it tests nothing"
            );
            let want = std::env::var(WANT).expect("parent passes the expected pin");
            assert_eq!(
                play_launch_pin(Path::new(&root)).as_deref(),
                Some(want.as_str()),
                "play_launch_pin answered about the repository GIT_DIR names, \
                 not the submodule `-C` names (issue 1659)"
            );
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        let sub = root.join(PLAY_LAUNCH_DIR);
        let other = tmp.path().join("other");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        sh(
            &root,
            "git init -q -b main . && git commit -q --allow-empty -m super",
        );
        sh(
            &sub,
            "git init -q -b main . && git commit -q --allow-empty -m pin",
        );
        sh(
            &other,
            "git init -q -b main . && git commit -q --allow-empty -m other",
        );
        let want = head_of(&sub);
        let decoy = head_of(&other);
        assert_ne!(want, decoy, "the two repositories must disagree");

        let name = format!(
            "{}::play_launch_pin_ignores_an_inherited_git_dir",
            module_path!().split_once("::").map_or("", |(_, rest)| rest)
        );
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name.as_str(), "--exact", "--nocapture", "--test-threads=1"])
            .env(ROOT, &root)
            .env(WANT, &want)
            .env("GIT_DIR", other.join(".git"))
            .output()
            .expect("re-run this test binary");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "child run under GIT_DIR={} failed:\n{stdout}\n{stderr}",
            other.join(".git").display()
        );
    }

    /// The 2026-08-01 regression this file's encoding rule exists for: a
    /// binary built against DIRTY sources must stay fresh when those exact
    /// bytes are committed — dirty and committed content hash identically
    /// (both as git blob SHAs). A real edit must still change the stamp,
    /// and committing THAT edit must again be a no-op.
    #[test]
    fn commit_of_identical_content_does_not_change_the_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        std::fs::create_dir_all(root.join("packages/cli/x/src")).unwrap();
        write_closure_list(root);
        std::fs::write(root.join("packages/cli/x/src/lib.rs"), "fn a() {}\n").unwrap();
        std::fs::write(
            root.join("packages/cli/x/Cargo.toml"),
            "[package]\nname=\"x\"\n",
        )
        .unwrap();
        sh(root, "git add -A && git commit -qm init");
        let clean = source_stamp(root).expect("stamp in a git checkout");

        // Unstaged edit → stamp changes.
        std::fs::write(
            root.join("packages/cli/x/src/lib.rs"),
            "fn a() {}\nfn b() {}\n",
        )
        .unwrap();
        let dirty = source_stamp(root).expect("stamp with dirty file");
        assert_ne!(clean, dirty, "a real edit must change the stamp");

        // Committing the SAME bytes → stamp unchanged (the regression).
        sh(root, "git add -A && git commit -qm edit");
        let committed = source_stamp(root).expect("stamp after commit");
        assert_eq!(
            dirty, committed,
            "identical bytes must stamp identically whether dirty or committed \
             — otherwise every commit re-stales a binary built seconds earlier"
        );

        // An untracked new source also stamps stably across its commit.
        std::fs::write(root.join("packages/cli/x/src/new.rs"), "fn c() {}\n").unwrap();
        let with_untracked = source_stamp(root).unwrap();
        assert_ne!(
            committed, with_untracked,
            "a new source must change the stamp"
        );
        sh(root, "git add -A && git commit -qm new");
        assert_eq!(
            with_untracked,
            source_stamp(root).unwrap(),
            "committing an untracked source must not change the stamp"
        );
    }

    /// Issue 0561 — moving the play_launch pin must move the stamp.
    ///
    /// The pin is a build input (`build.rs` bakes it as `NROS_PLAY_LAUNCH_SHA`)
    /// but it is not a file under any watched directory, so before this it was
    /// invisible to the stamp: `setup-cli` skipped the rebuild while reporting
    /// success, and the 0409 guard then compared a stale baked pin against a
    /// freshly built resolver — a lane no sanctioned command could unstick.
    ///
    /// Built as a real nested repo rather than a fake `.git` file, because the
    /// 0419 behaviour under test (`git -C` walking UP out of an uninitialised
    /// submodule) only reproduces against real git.
    #[test]
    fn moving_the_play_launch_pin_changes_the_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        sh(root, "git init -q -b main .");
        std::fs::create_dir_all(root.join("packages/cli/x/src")).unwrap();
        write_closure_list(root);
        std::fs::write(root.join("packages/cli/x/src/lib.rs"), "fn a() {}\n").unwrap();
        std::fs::write(
            root.join("packages/cli/x/Cargo.toml"),
            "[package]\nname = \"x\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();
        sh(root, "git add -A && git commit -qm init");

        // Uninitialised: an empty directory that EXISTS. This must NOT pick up
        // the superproject's HEAD (issue 0419).
        let sub = root.join(PLAY_LAUNCH_DIR);
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(
            play_launch_pin(root),
            None,
            "an uninitialised submodule must read as unknown, not as the \
             superproject's HEAD"
        );
        let without = source_stamp(root).expect("stamp without a pin");

        // A real checkout at one commit.
        sh(
            &sub,
            "git init -q -b main . && git commit -q --allow-empty -m one",
        );
        let pin_one = play_launch_pin(root).expect("pin after init");
        let at_one = source_stamp(root).expect("stamp at pin one");
        assert_ne!(
            without, at_one,
            "initialising the submodule changes what the next build bakes, so \
             it must change the stamp"
        );

        // Move the pin. Nothing else in the tree changes.
        sh(&sub, "git commit -q --allow-empty -m two");
        let pin_two = play_launch_pin(root).expect("pin after move");
        assert_ne!(pin_one, pin_two, "the fixture must actually move the pin");
        let at_two = source_stamp(root).expect("stamp at pin two");
        assert_ne!(
            at_one, at_two,
            "moving the play_launch pin must re-stale the CLI (issue 0561)"
        );

        // And it is stable when nothing moves.
        assert_eq!(at_two, source_stamp(root).unwrap(), "stamp must be stable");
    }
}
