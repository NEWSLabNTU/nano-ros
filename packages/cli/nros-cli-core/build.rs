//! Embeds a content stamp of the CLI's sources into the binary.
//!
//! This is the "let the build system do it" half of issue 0363's simplification.
//! The freshness question — "was this binary built from these sources?" — is
//! answered by comparing a stamp taken HERE against one recomputed at run time,
//! rather than by a shell script comparing mtimes from outside.
//!
//! Cargo cannot answer the question itself, and it is worth being precise about
//! why, because for most consumers it CAN: Rust Entry packages call codegen as a
//! linked library (`nros-build` depends on `nros-cli-core` for exactly this
//! reason), so cargo fingerprints it normally and no guard is involved. Two
//! consumers are outside that graph:
//!
//!   * CMake / C / C++ — `find_program(nros)`, no cargo in the picture at all.
//!   * `nros sync` — it WRITES `.cargo/config.toml` and `nros-patch.toml`, i.e.
//!     it generates cargo's own input. A tool that produces the configuration
//!     cargo reads cannot be fingerprinted by cargo. That is bootstrap
//!     ordering, not a missing cargo feature.
//!
//! So the stamp exists for those two, and nothing else.

// `source_stamp.rs` is shared with the crate proper; build.rs uses only part of
// its surface, and an unused-function warning here would be noise, not signal.
#![allow(dead_code)]

include!("src/source_stamp.rs"); // source-root: package-src
include!("../build-support/submodule_watch.rs");
include!("build_entry_packs.rs");

fn main() {
    // phase-494 W1 — FIRST, before the out-of-tree early return below: an
    // out-of-tree build still renders entries, so it still needs its packs.
    generate_entry_packs();
    // phase-478 I7 — and before it too: the rlm tag is read from this crate's
    // OWN manifest, which exists in every build, in-tree or not.
    emit_rlm_tag();
    // phase-569 W5 — the Book URL, from the CLI workspace manifest.
    emit_book_url();
    // GitHub #7793 — before the out-of-tree early return: every build names
    // its commit, or says it has none.
    emit_build_commit();

    // issue 1558 — the marker walk, not a hop count (RFC-0101 D3).
    // `try_repo_root` and not `repo_root`: this build script must keep working
    // for an out-of-tree consumer with no nano-ros checkout to find, and the
    // `else` arm below is that contract — it stamps `unknown`, which makes the
    // CLI read as stale rather than as fresh over a closure it never measured.
    let root = nros_build_paths::try_repo_root();

    let Some(root) = root else {
        println!("cargo:rustc-env=NROS_CLI_SOURCE_STAMP=unknown");
        println!("cargo:rustc-env=NROS_CLI_PLANNING_STAMP=unknown");
        return;
    };

    // Rerun when any CLI source changes. Emitting an explicit list REPLACES
    // cargo's default (rerun on any change in this package), so the list must
    // cover the whole sub-workspace — a change in `rosidl-codegen` must restamp
    // this crate even though it lives elsewhere.
    let tracked = cli_input_files(&root);
    for rel in &tracked {
        println!("cargo:rerun-if-changed={}", root.join(rel).display());
    }
    // Issue 1748 — and the inputs the stamp reads that the list above cannot
    // name. `source_stamp` folds UNTRACKED CLI sources in too
    // (`untracked_cli_files`, so a new file stales the CLI before it is added),
    // but this script watched only tracked ones: editing an untracked source, or
    // creating a new one, re-ran nothing, so `just setup-cli` rebuilt and
    // reported `built:` with the OLD stamp baked in while `check cli-fresh`
    // stayed STALE — clearable only by `touch build.rs`. Issue 1336's shape for
    // the index, one input over.
    //
    // An existing untracked file is watched by name. A file that does not exist
    // YET cannot be, so each crate's top-level input directory is watched too:
    // cargo re-runs a build script when anything under a watched directory is
    // newer than the last run, which is what a new file is. Never `target/` —
    // it is rewritten by every build, so watching it would re-run this script
    // on all of them.
    let untracked = untracked_cli_files(&root);
    for rel in &untracked {
        println!("cargo:rerun-if-changed={}", root.join(rel).display());
    }
    let mut dirs = std::collections::BTreeSet::new();
    for rel in tracked.iter().chain(untracked.iter()) {
        let mut parts = rel.split('/');
        if let (Some("packages"), Some("cli"), Some(krate), Some(top), Some(_)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) && top != "target"
        {
            dirs.insert(format!("packages/cli/{krate}/{top}"));
        }
    }
    for d in dirs {
        println!("cargo:rerun-if-changed={}", root.join(d).display());
    }
    // …and when the index moves (commit, rebase, branch switch), since the
    // stamp reads index blob SHAs.
    //
    // ASK git where that file is; never join `.git/<x>` onto the checkout
    // (issues 1336 + 1306). This line read `root.join(".git/index")`, which is
    // right only for a main checkout: in a linked worktree `.git` is a FILE and
    // the index is under `<common>/.git/worktrees/<name>/`, so the path did not
    // exist, the `exists()` guard failed OPEN, and nothing watched the index at
    // all. Measured cost in a worktree: commit a new CLI source, and
    // `just setup-cli` loops forever reporting `built:` while `check cli-fresh`
    // stays `STALE — built from <a>, sources are now <b>`, clearable only by
    // `touch build.rs`. The same hazard is handled forty lines below for the
    // submodule gitlink (issue 0419), so this file already knew `.git` may be a
    // file — the worktree case was never swept in (the issue-0196 shape).
    //
    // The resolution lives in `source_stamp.rs` beside the code that READS the
    // index, and reuses its `git()`/`git_program()` helper rather than adding a
    // second way to run git — issue 0561's rule: one expression per stamp
    // input, shared with the runtime through the `include!` above.
    match git_index_path(&root) {
        Some(index) => println!("cargo:rerun-if-changed={}", index.display()),
        // LOUD, because this is the degraded mode issue 1336 asked to be made
        // visible: the stamp is baked but nothing will re-bake it. Silent only
        // when there is no repository at all (a tarball or vendored tree),
        // where `source_stamp()` also returns `None` and the freshness check
        // skips itself — so there is nothing to warn about.
        None if in_git_checkout(&root) => println!(
            "cargo:warning=nros-cli-core: git could not resolve `--git-path index` \
             (needs git >= 2.31); NROS_CLI_SOURCE_STAMP is UNWATCHED, so a commit \
             will not re-bake it and `just check cli-fresh` may report a stale CLI \
             that `just setup-cli` cannot clear."
        ),
        None => {}
    }

    // Issue 3149 -- without the embedded-file list the stamp falls back to the
    // extension rule, which does not watch the JSON/TOML/C files closure crates
    // embed. Said, never silent.
    if !root.join(CLI_EMBEDDED_FILES_FILE).is_file() {
        println!(
            "cargo:warning=nros-cli-core: {CLI_EMBEDDED_FILES_FILE} is missing, so the \
             source stamp watches the extension rule only and an edit to an embedded \
             non-.rs file will not re-stale the CLI; regenerate it with \
             `just setup-cli && python3 scripts/gen-cli-embedded-files.py`"
        );
    }
    let stamp = source_stamp(&root).unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=NROS_CLI_SOURCE_STAMP={stamp}");

    // Issue 1018 — bake the stamp PER INPUT beside the fold, so the run-time
    // refusal can say WHICH input moved instead of inferring it.
    //
    // Without this the guard has one number and has to guess by elimination:
    // "no uncommitted CLI edits here, so your checkout must have moved" — which
    // is what a contributor who had done nothing but move a submodule pin was
    // told, and it is false. Elimination cannot be made correct, either: two
    // inputs can move at once, and the residual arm would then name only the
    // one it happened to check last.
    //
    // A flat `label=hash,label=hash` string rather than anything structured:
    // `rustc-env` carries text, the labels are `[A-Za-z_]`, and a parser in
    // `stale_guard` that can fail is one more thing between a contributor and
    // the sentence they need. A binary built before this exists simply has no
    // components, which `stale_guard` treats as "cannot attribute" and falls
    // back to the pre-1018 wording — never as "nothing moved".
    let components = source_stamp_components(&root)
        .map(|parts| {
            parts
                .into_iter()
                .map(|(label, hash)| format!("{label}={hash}"))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    println!("cargo:rustc-env=NROS_CLI_SOURCE_STAMP_COMPONENTS={components}");

    // Issue 2441 — the planning fingerprint this binary was built from. The
    // configure stamp records it, so a planning change re-runs `nros
    // configure`. Its files are a subset of the source stamp's, which the
    // watches above already cover (the set file itself is an `is_cli_input`).
    let planning = planning_stamp(&root).unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=NROS_CLI_PLANNING_STAMP={planning}");

    // issue 0409 — the play_launch pin this CLI was built against. `nros sync`
    // shells out to `nros-launch-resolve`, which stamps the SAME value from its
    // own build; a mismatch means the resolver was compiled from a different
    // layer-2 checkout, and such a resolver produces models that are missing
    // DATA rather than failing (one predating rlm v0.1.1 silently drops every
    // `params` projection). Crate versions cannot catch it — the two are
    // versioned in lockstep and read the same number.
    //
    // Read from the SUBMODULE working tree, not the superproject gitlink: what
    // the resolver compiled in is the commit actually checked out.
    let play_launch = root.join("packages/cli/third-party/play_launch");
    // issue 0419 — require a REPOSITORY, not a directory. An uninitialised
    // submodule is an empty directory that EXISTS, and `git -C <empty dir>
    // rev-parse HEAD` walks UP to the enclosing repo and returns the
    // SUPERPROJECT's HEAD. The pin then names a nano-ros commit, the 0409 guard
    // compares it against the resolver's real play_launch sha, and reports a
    // mismatch that cannot be true. A submodule checkout has a `.git` FILE, so
    // gate on that: an uninitialised one yields "unknown", which is what this
    // code always intended and which the guard treats as unverifiable.
    //
    // Re-stamp when it appears: without this rerun-if-changed,
    // `git submodule update --init` changes no input cargo watches, so build.rs
    // never re-runs and `setup-cli` reports success while rebuilding nothing —
    // the wrong pin is STICKY, and even `touch build.rs` does not clear it.
    // WHICH files must be watched is not obvious and got it wrong twice, so it
    // lives in one shared helper (`build-support/submodule_watch.rs`,
    // issue 0921) that this and the resolver's build.rs both `include!`. The
    // short version: the gitlink is a FILE whose content never changes, and
    // `<gitdir>/HEAD` only moves for a DETACHED submodule — on a branch the
    // commit moves the ref file instead. Getting it wrong makes the 0409 guard
    // compare a stale value against a fresh one.
    watch_submodule_commit(&play_launch);
    // Issue 0561 — ONE expression computes this, shared with `source_stamp()`
    // via the `include!` above. It used to be spelled out again here, which is
    // how the stamp came to watch something different from what the build baked:
    // the two agreed only by inspection, and then stopped. The 0419 gate (a
    // submodule needs a `.git` FILE, or `git -C` walks up to the superproject)
    // lives inside `play_launch_pin` now, so it cannot be forgotten at one site.
    let pin = play_launch_pin(&root).unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=NROS_PLAY_LAUNCH_SHA={pin}");
}

/// phase-569 W5 — the Book's URL, as `NROS_BOOK_URL`, for the discovery
/// verbs' Book lines (`cmd::frame::BOOK_BASE`). It is defined once, as the CLI
/// workspace's `[workspace.package] documentation`; cargo does not hand that
/// field to the compiler, so it is read here. A build with no workspace
/// manifest above this crate gets no Book lines rather than a wrong URL.
fn emit_book_url() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let url = std::fs::read_to_string(&manifest)
        .ok()
        .and_then(|text| {
            // The table's own header line, not a mention of it in a comment.
            let section = text.split("\n[workspace.package]\n").nth(1)?;
            let section = section.split("\n[").next()?;
            section
                .lines()
                .find(|l| l.trim_start().starts_with("documentation"))
                .and_then(|l| l.split('"').nth(1))
                .map(str::to_string)
        })
        .unwrap_or_default();
    println!("cargo:rustc-env=NROS_BOOK_URL={url}");
}

/// phase-478 I7 — the ros-launch-manifest tag this CLI parses contracts with,
/// as `NROS_RLM_TAG`, so `nros --version` can name the grammar that judged a
/// contract. Read from the `ros-launch-manifest-types` dependency row, the one
/// the model types come from; CLAUDE.md requires ONE tag across every crate,
/// so any row would answer the same. `unknown` when the row is not a tagged
/// git dependency (a `path =` override while developing rlm).
fn emit_rlm_tag() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let tag = std::fs::read_to_string(&manifest)
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.trim_start().starts_with("ros-launch-manifest-types"))
                .and_then(|l| l.split("tag = \"").nth(1))
                .and_then(|rest| rest.split('"').next())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=NROS_RLM_TAG={tag}");
}

/// GitHub #7793 — the nano-ros commit a RELEASE binary was built from, as
/// `NROS_CLI_COMMIT`, for `nros version` and the release probe that compares
/// it with the tag. Taken from `NROS_BUILD_COMMIT`, which only the release
/// workflow sets; any other build says `dev`. Deliberately NOT `git rev-parse
/// HEAD`: that value moves on every commit, checkout and rebase, so the CLI
/// would rebuild on each one and re-stale every workspace fixture keyed on it,
/// for a fact only a shipped binary needs.
fn emit_build_commit() {
    println!("cargo:rerun-if-env-changed=NROS_BUILD_COMMIT");
    let commit = std::env::var("NROS_BUILD_COMMIT")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "dev".to_string());
    println!("cargo:rustc-env=NROS_CLI_COMMIT={commit}");
}
