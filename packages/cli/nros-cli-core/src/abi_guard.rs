//! The compatibility guard between the `nros` binary that EMITS code and the
//! nano-ros runtime that will COMPILE and LINK it.
//!
//! Phase 218.E built this; phase-429 W2 re-tokened it. The plumbing —
//! [`check_workspace`] / [`check_workspaces`], the [`Verb`] that names which
//! command tripped it, the actionable error, the visible
//! [`SKIP_ENV`] opt-out — is the phase-218 shape and is unchanged. What
//! changed is the VALUE being compared, and the source each side reads it
//! from. The original header predicted this refactor and said the call sites
//! would not move; they did not.
//!
//! ## The token
//!
//! [`EMITTED_VERSION`] (`E`) — the CODEGEN VERSION this binary emits — against
//! the runtime's accepted range `MIN..=N` ([`AcceptedRange`]). Both are
//! `nros_core::codegen_version` numbers; the rule is that crate's `accepts`.
//!
//! It used to be the CLI's `CARGO_PKG_VERSION` compared by strict SemVer
//! equality against the `nros-core` version in the consumer's `Cargo.lock`.
//! Three things were wrong with that, and each is a reason the TOKEN changes
//! rather than the plumbing:
//!
//! 1. **A release version is not a compatibility statement.** Two releases can
//!    emit identical code and two builds of one version need not, so equality
//!    fired on bumps that changed no emitter. A guard that cries wolf teaches
//!    people to set `NROS_SKIP_VERSION_CHECK` and leave it set, which is worse
//!    than no guard.
//! 2. **A `Cargo.lock` is a Rust artifact.** A C or C++ consumer has none, and
//!    a missing lock was warn-and-continue — so the guard was silently absent
//!    for exactly the users a prebuilt binary exists for. The runtime is now
//!    located by the SOURCE TREE (below), which every language has.
//! 3. **A point is not a range.** `MIN..=N` lets emitter and runtime move
//!    independently for as long as the contract holds.
//!
//! ## Where each side reads its number
//!
//! * `E` is compiled in, from the `nros-core` this binary's emitter
//!   (`rosidl-codegen`) was built against. No I/O; always available; printed
//!   by `nros --codegen-version`.
//! * `MIN..=N` is read from the nano-ros RUNTIME TREE the consumer will link,
//!   located by [`runtime_root`] and read by [`accepted_range_in_tree`] out
//!   of `packages/core/nros-core/src/codegen_version.range`. Source, not a build
//!   artifact and not a lockfile, so a C-only or C++-only consumer is checked
//!   on exactly the same terms as a Rust one.
//!
//! ## When the guard cannot answer
//!
//! [`runtime_root`] can fail — a `nros` with no SDK root of its own (neither a
//! staged `share/nano-ros` nor a checkout it was built in) invoked by a
//! consumer with no nano-ros checkout above it. So can the parse, if
//! the located tree has no `codegen_version.range` (it predates issue 3148). Both
//! are note-and-continue, not refusal: a guard that cannot see the runtime has
//! no evidence of a mismatch, and refusing on absence of evidence is the same
//! trained-to-bypass failure as (1). Run it from inside the tree (or with an
//! `nros` built in or shipped with one) to get the check back.
//!
//! ## Opt-out
//!
//! `NROS_SKIP_VERSION_CHECK=<non-empty>` bypasses the check with a `warning:`
//! line on stderr, so the bypass is visible in CI logs.

use std::{
    env,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr, bail};

/// The CODEGEN VERSION this binary EMITS (`E`).
///
/// Baked at compile time from the `nros-core` the emitter was built against
/// (`rosidl_codegen::EMITTED_CODEGEN_VERSION`). This is the number
/// `nros --codegen-version` prints and the one the mismatch message names.
pub const EMITTED_VERSION: u32 = rosidl_codegen::EMITTED_CODEGEN_VERSION;

/// The CLI binary's release version. NOT the compatibility token any more —
/// carried in the error message only, because "which build of `nros` is this"
/// is what a user needs to answer before they can fix a mismatch.
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Env-var name that bypasses the guard (any non-empty value opts out).
pub const SKIP_ENV: &str = "NROS_SKIP_VERSION_CHECK";

// The marker that identifies a nano-ros source tree, relative to its root.
// Owned by `nros_launcher::checkout` since phase-443 W3 — see
// `find_monorepo_root` below.
// Re-exported rather than merely imported: the doc links above name it, and
// a private import of a constant only the tests read is a warning.
pub use nros_launcher::checkout::MONOREPO_MARKER;

/// The runtime's own declaration of what it accepts, relative to the tree root:
/// one line, `<min> <max>`, read with the same `parse_range` the runtime's
/// constants are compiled from (issue 3148 -- no reader parses the `.rs`).
pub const CODEGEN_RANGE_FILE: &str = "packages/core/nros-core/src/codegen_version.range";

/// The codegen version range a runtime accepts: `min..=max`.
///
/// `max` is also the version that runtime's own emitter would emit, which is
/// why one number serves both roles in `nros_core::codegen_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptedRange {
    pub min: u32,
    pub max: u32,
}

impl AcceptedRange {
    /// The comparison rule — the same predicate as
    /// `nros_core::codegen_version::accepts`, applied to a range read out of
    /// a tree rather than the one compiled into this binary.
    pub fn accepts(self, emitted: u32) -> bool {
        emitted >= self.min && emitted <= self.max
    }
}

/// The command that triggered the check — flows into the error message so the
/// user knows which one tripped the guard.
#[derive(Debug, Clone, Copy)]
pub enum Verb {
    Build,
    Sync,
    Codegen,
    GenerateRust,
    GenerateC,
    GenerateCpp,
    CodegenSystem,
}

impl Verb {
    fn as_str(self) -> &'static str {
        match self {
            Verb::Build => "nros build",
            Verb::Sync => "nros configure",
            Verb::Codegen => "nros dev codegen",
            Verb::GenerateRust => "nros dev codegen rust",
            Verb::GenerateC => "nros interface generate c",
            Verb::GenerateCpp => "nros interface generate cpp",
            Verb::CodegenSystem => "nros dev codegen system",
        }
    }
}

/// Walk up from `start` to find the nano-ros source-tree root — the directory
/// containing [`MONOREPO_MARKER`]. Returns `None` when `start` is not inside
/// such a tree.
///
/// MOVED to `nros_launcher::checkout` by phase-443 W3 and re-exported here. The
/// launcher asks this question FIRST (RFC-0097: *"inside a checkout the
/// launcher is not involved"*), so it has to own the answer; a second walk with
/// a second marker is how the launcher and the ownership guard would come to
/// disagree about what a checkout is.
pub fn find_monorepo_root(start: &Path) -> Option<PathBuf> {
    nros_launcher::checkout::find_monorepo_root(start)
}

/// Locate the nano-ros runtime tree whose acceptance range applies to a
/// consumer anchored at `start`.
///
/// Order, most-specific first:
///
/// 0. The project's `[sources] nano-ros` (GitHub #6100): the tree the build
///    links instead of the SDK root, so the one this guard must measure.
/// 1. A nano-ros tree ABOVE the consumer. In-tree examples, fixtures and
///    workspaces link the runtime they sit inside, whatever language they are
///    written in — this is the arm that covers a C or C++ consumer with no
///    `Cargo.lock`. It comes first so a contributor with two checkouts open
///    has every consumer measured against the tree it sits in.
/// 2. THIS BINARY's own SDK root (RFC-0103 D6, amended 2026-10-12) — the
///    `share/nano-ros` a released `nros` ships, else the checkout an in-tree
///    `nros` was built in, which is the tree an out-of-tree consumer is nearly
///    always pointed at by `[patch.crates-io]` or by `find_package(NanoRos)`.
///    It is the optimistic arm — an external consumer resolving `nros-core`
///    from elsewhere would be checked against the wrong tree — but the
///    alternative is no check at all. The `$NROS_REPO_DIR` rung that used to
///    sit between the two is gone: an exported path is what a linked worktree
///    inherits from its parent.
pub fn runtime_root(start: &Path) -> Option<PathBuf> {
    // GitHub #6100 -- a project's `[sources] nano-ros` is the runtime it will
    // link, so it is the tree whose accepted range this binary must satisfy.
    crate::orchestration::nano_ros_root::project_override(start)
        .map(|(tree, _)| tree)
        .or_else(|| find_monorepo_root(start))
        .or_else(nros_launcher::checkout::own_sdk_root)
}

/// Read a runtime tree's accepted codegen-version range out of its own
/// `codegen_version.range`.
///
/// `Ok(None)` when the file is absent -- a tree older than issue 3148 states no
/// range this guard reads, and "I could not find out" is not "they disagree".
/// `Err` when the file is present but unreadable or malformed: it is the tree's
/// own declaration, so a malformed one is a defect to refuse, on every reader.
pub fn accepted_range_in_tree(root: &Path) -> Result<Option<AcceptedRange>> {
    let src = root.join(CODEGEN_RANGE_FILE);
    if !src.exists() {
        return Ok(None);
    }
    let body = std::fs::read_to_string(&src)
        .wrap_err_with(|| format!("read the accepted codegen range from {}", src.display()))?;
    match parse_range_text(&body) {
        Some(range) => Ok(Some(range)),
        None => bail!(
            "{} is malformed: it must hold exactly `<min> <max>`, two integers \
             with min <= max -- the guard cannot read the runtime's accepted range",
            src.display()
        ),
    }
}

/// [`AcceptedRange`] from the text of a `codegen_version.range`, through the
/// `const fn` the runtime's constants are compiled from.
pub fn parse_range_text(text: &str) -> Option<AcceptedRange> {
    rosidl_codegen::codegen_version::parse_range(text).map(|(min, max)| AcceptedRange { min, max })
}

/// What a reader of the range concludes, for one range file and one CLI
/// answer. The contract every reader implements (cmake, the PlatformIO hook,
/// this guard), checked against ONE table of cases,
/// `packages/core/nros-core/tests/codegen_range_cases.tsv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// In range: proceed.
    Accept,
    /// Out of range: refuse, naming both sides.
    Refuse,
    /// The range file is present but malformed: refuse.
    Malformed,
    /// No range file: proceed, saying the check did not run.
    UncheckedRange,
    /// The CLI cannot answer `--codegen-version`: proceed, saying so.
    UncheckedCli,
}

impl Verdict {
    /// The table's spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Accept => "accept",
            Verdict::Refuse => "refuse",
            Verdict::Malformed => "malformed",
            Verdict::UncheckedRange => "unchecked-range",
            Verdict::UncheckedCli => "unchecked-cli",
        }
    }
}

/// The verdict for a range file's text (`None`: absent) and a CLI's emitted
/// version (`None`: the CLI could not answer). The range is judged first, as
/// cmake does: a malformed range refuses whatever the CLI says.
pub fn verdict(range_text: Option<&str>, emitted: Option<u32>) -> Verdict {
    let Some(text) = range_text else {
        return Verdict::UncheckedRange;
    };
    let Some(range) = parse_range_text(text) else {
        return Verdict::Malformed;
    };
    match emitted {
        None => Verdict::UncheckedCli,
        Some(e) if range.accepts(e) => Verdict::Accept,
        Some(_) => Verdict::Refuse,
    }
}

/// Run the guard against a single anchor.
///
/// `start` is either a file (the `package.xml` / `args-file` / `system.toml`
/// the verb received) or a directory (the workspace root); the runtime tree is
/// resolved from it by [`runtime_root`].
///
/// Returns `Ok(())` on accept, on opt-out, and when the runtime cannot be
/// located. Returns `Err(...)` on refusal, with an actionable message.
pub fn check_workspace(start: &Path, verb: Verb) -> Result<()> {
    check_workspaces(std::slice::from_ref(&start), verb)
}

/// Multi-anchor variant — checks each in turn and fails on the first refusal.
/// Used by verbs that resolve inputs from more than one workspace (e.g.
/// `nros codegen-system` reading a bringup pkg from workspace A + member pkgs
/// from workspace B).
pub fn check_workspaces(starts: &[&Path], verb: Verb) -> Result<()> {
    if env::var(SKIP_ENV).map(|v| !v.is_empty()).unwrap_or(false) {
        warn_bypass(verb);
        return Ok(());
    }

    let mut checked: Vec<PathBuf> = Vec::new();
    for start in starts {
        let Some(root) = runtime_root(start) else {
            warn_no_runtime(start, verb);
            continue;
        };
        if checked.iter().any(|prev| prev == &root) {
            continue;
        }
        let Some(range) = accepted_range_in_tree(&root)? else {
            warn_no_range(&root, verb);
            checked.push(root);
            continue;
        };
        if !range.accepts(EMITTED_VERSION) {
            bail!("{}", mismatch_message(verb, &root, range, EMITTED_VERSION));
        }
        checked.push(root);
    }
    Ok(())
}

fn warn_bypass(verb: Verb) {
    let _ = writeln!(
        std::io::stderr(),
        "warning: {} ABI version guard bypassed via {SKIP_ENV}=1 \
         (CLI emits codegen version {EMITTED_VERSION})",
        verb.as_str(),
    );
}

/// Note-only: quiet unless the caller asked for tracing or stderr is a TTY.
/// Pure-codegen verbs legitimately run outside any nano-ros tree, and one line
/// per invocation would be noise in every build log.
fn note(msg: std::fmt::Arguments<'_>) {
    if env::var("NROS_TRACE_ABI_GUARD")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
        || std::io::stderr().is_terminal()
    {
        let _ = writeln!(std::io::stderr(), "{msg}");
    }
}

fn warn_no_runtime(start: &Path, verb: Verb) {
    note(format_args!(
        "note: {} found no nano-ros runtime tree at or above {} (and this binary \
         has no SDK root of its own); skipping the codegen version guard. Run an \
         `nros` built in, or shipped with, the nano-ros you link to enable it.",
        verb.as_str(),
        start.display(),
    ));
}

/// Printed always, never gated on a TTY: a tree was FOUND and still could not
/// be checked, which is exactly the line a build log must carry (issue 3148 --
/// every reader of the range says "not checked" when the file is absent).
fn warn_no_range(root: &Path, verb: Verb) {
    let _ = writeln!(
        std::io::stderr(),
        "note: {}: codegen version not checked -- the nano-ros tree at {} has no \
         {CODEGEN_RANGE_FILE}",
        verb.as_str(),
        root.display(),
    );
}

fn mismatch_message(verb: Verb, root: &Path, range: AcceptedRange, emitted: u32) -> String {
    let direction = if emitted > range.max {
        "This `nros` is NEWER than the runtime: it emits code the runtime does \
         not understand yet. Update the runtime tree, or use the `nros` that \
         matches it."
    } else {
        "This `nros` is OLDER than the runtime: it emits code the runtime has \
         dropped support for. Rebuild the CLI from the runtime tree."
    };
    format!(
        "{verb} aborted: ABI version mismatch between the `nros` CLI binary \
         and the nano-ros runtime your build links.\n  \
         CLI emits codegen version:    {emitted}\n  \
         Runtime tree:                 {root}\n  \
         Runtime accepts:              {min}..={max}\n  \
         (CLI binary release version:  {cli})\n\n\
         {direction}\n\n\
         The CLI emits Rust / C / C++ that targets a specific runtime contract; \
         a mismatch can manifest as link errors, struct-layout mismatches, or \
         silent runtime UB. Rebuild the CLI against this runtime:\n  \
         cargo build --release --manifest-path {root}/packages/cli/Cargo.toml --bin nros\n\
         (or `./scripts/bootstrap.sh` / contributors' `just setup-cli` if the target workspace IS nano-ros itself).\n\n\
         `nros --codegen-version` prints the CLI's number; the runtime's range is \
         in {src}.\n\n\
         To bypass this guard for an intentional cross-version workflow, set \
         {SKIP_ENV}=1.",
        verb = verb.as_str(),
        root = root.display(),
        min = range.min,
        max = range.max,
        cli = CLI_VERSION,
        src = CODEGEN_RANGE_FILE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir_path(tag: &str) -> std::path::PathBuf {
        crate::test_support::scratch_path(&format!("phase-429-w2-{tag}"))
    }

    /// A synthetic runtime tree declaring `min..=max`.
    fn write_runtime_tree(root: &Path, min: u32, max: u32) {
        std::fs::create_dir_all(root.join("packages/core/nros-core/src")).unwrap();
        std::fs::write(root.join(MONOREPO_MARKER), "# stub\n").unwrap();
        std::fs::write(root.join(CODEGEN_RANGE_FILE), format!("{min} {max}\n")).unwrap();
    }

    #[test]
    fn a_range_accepts_its_endpoints_and_refuses_outside() {
        let r = AcceptedRange { min: 2, max: 4 };
        assert!(r.accepts(2));
        assert!(r.accepts(3));
        assert!(r.accepts(4));
        assert!(!r.accepts(1), "older than MIN must refuse");
        assert!(!r.accepts(5), "newer than N must refuse");
    }

    #[test]
    fn the_emitted_version_is_the_runtimes_own_number() {
        // The binary emits what the nros-core it was built against declares.
        // If this ever disagrees, `E` has acquired a second source.
        assert_eq!(EMITTED_VERSION, rosidl_codegen::EMITTED_CODEGEN_VERSION);
    }

    #[test]
    fn this_checkout_accepts_this_binary() {
        // The in-tree pairing must hold, or every in-tree build refuses.
        let repo = find_monorepo_root(Path::new(env!("CARGO_MANIFEST_DIR")))
            .expect("the CLI crate is inside the nano-ros tree");
        let range = accepted_range_in_tree(&repo)
            .expect("read this tree's codegen_version.range")
            .expect("this tree declares a codegen version");
        assert!(
            range.accepts(EMITTED_VERSION),
            "in-tree pairing must hold: emits {EMITTED_VERSION}, tree accepts {}..={}",
            range.min,
            range.max,
        );
    }

    #[test]
    fn range_is_parsed_from_a_trees_source_not_a_lockfile() {
        let tmp = tempdir_path("parse_range");
        write_runtime_tree(&tmp, 3, 7);
        // Deliberately NO Cargo.lock anywhere: this is the C/C++ consumer case.
        assert!(!tmp.join("Cargo.lock").exists());
        let range = accepted_range_in_tree(&tmp).unwrap().unwrap();
        assert_eq!(range, AcceptedRange { min: 3, max: 7 });
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The ONE table every reader of the range is checked against (cmake's
    /// `cmake -P` driver and the Python gate load the same file).
    #[test]
    fn the_shared_range_table_holds_for_the_guard() {
        let table = include_str!("../../../core/nros-core/tests/codegen_range_cases.tsv");
        let mut rows = 0;
        for (n, line) in table.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            assert_eq!(
                cols.len(),
                4,
                "row {}: want 4 tab-separated columns: {line:?}",
                n + 1
            );
            let content = match cols[1] {
                "<absent>" => None,
                "<empty>" => Some(String::new()),
                c => Some(
                    c.replace("\\n", "\n")
                        .replace("\\r", "\r")
                        .replace("\\t", "\t")
                        .replace("\\s", " ")
                        .replace("\\x3b", ";"),
                ),
            };
            let emitted = match cols[2] {
                "<none>" => None,
                e => Some(
                    e.parse::<u32>()
                        .expect("emitted column is a number or <none>"),
                ),
            };
            let got = verdict(content.as_deref(), emitted);
            assert_eq!(got.as_str(), cols[3], "row {} `{}`", n + 1, cols[0]);
            rows += 1;
        }
        assert!(rows >= 14, "the table lost rows: {rows}");
    }

    #[test]
    fn a_malformed_range_file_is_refused_not_skipped() {
        let tmp = tempdir_path("malformed");
        std::fs::create_dir_all(tmp.join("packages/core/nros-core/src")).unwrap();
        std::fs::write(tmp.join(MONOREPO_MARKER), "# stub\n").unwrap();
        std::fs::write(tmp.join(CODEGEN_RANGE_FILE), "21 18\n").unwrap();
        let err = accepted_range_in_tree(&tmp).expect_err("min > max must refuse");
        assert!(format!("{err}").contains("malformed"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_tree_without_the_file_declares_nothing_rather_than_erroring() {
        let tmp = tempdir_path("no_decl");
        std::fs::create_dir_all(tmp.join("packages/core/nros-core")).unwrap();
        std::fs::write(tmp.join(MONOREPO_MARKER), "# stub\n").unwrap();
        assert_eq!(accepted_range_in_tree(&tmp).unwrap(), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn runtime_root_walks_up_from_a_consumer_with_no_lockfile() {
        let tmp = tempdir_path("root_walk");
        write_runtime_tree(&tmp, 1, 1);
        // A C consumer: package.xml + CMakeLists, no Cargo.lock in sight.
        let consumer = tmp.join("examples/linux/c/talker");
        std::fs::create_dir_all(&consumer).unwrap();
        std::fs::write(consumer.join("package.xml"), "<package/>\n").unwrap();
        assert_eq!(runtime_root(&consumer).as_deref(), Some(tmp.as_path()));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// GitHub #6100 -- a project that builds against its own nano-ros tree is
    /// measured against THAT tree's range, so a patched tree this binary
    /// cannot emit for refuses, naming it.
    #[test]
    fn a_projects_source_override_is_the_tree_the_guard_measures() {
        let tmp = tempdir_path("project_override");
        let tree = tmp.join("vendor/nano-ros");
        write_runtime_tree(&tree, EMITTED_VERSION + 5, EMITTED_VERSION + 9);
        let project = tmp.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("system.toml"),
            "[sources]\nnano-ros = \"../vendor/nano-ros\"\n",
        )
        .unwrap();
        assert_eq!(
            runtime_root(&project),
            Some(std::fs::canonicalize(&tree).unwrap())
        );
        let err = check_workspace(&project, Verb::Build)
            .expect_err("the overridden tree rejects this binary's emissions");
        assert!(format!("{err}").contains("ABI version mismatch"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn check_refuses_a_tree_that_rejects_this_binary_and_accepts_one_that_does_not() {
        // Both directions, on the same plumbing the verbs call.
        let reject = tempdir_path("check_reject");
        write_runtime_tree(&reject, EMITTED_VERSION + 5, EMITTED_VERSION + 9);
        let err = check_workspace(&reject, Verb::Build)
            .expect_err("a runtime that accepts only newer emissions must refuse");
        let msg = format!("{err}");
        assert!(msg.contains("ABI version mismatch"), "{msg}");
        assert!(msg.contains("nros build"), "{msg}");
        assert!(msg.contains("OLDER than the runtime"), "{msg}");

        let accept = tempdir_path("check_accept");
        write_runtime_tree(&accept, EMITTED_VERSION, EMITTED_VERSION);
        check_workspace(&accept, Verb::Build).expect("an exact-match runtime must proceed");

        let _ = std::fs::remove_dir_all(&reject);
        let _ = std::fs::remove_dir_all(&accept);
    }

    #[test]
    fn a_binary_newer_than_the_runtime_says_so() {
        let tmp = tempdir_path("check_newer");
        // Runtime stuck at 0..=0 while this binary emits >= 1.
        write_runtime_tree(&tmp, 0, 0);
        let err = check_workspace(&tmp, Verb::Sync).expect_err("must refuse");
        let msg = format!("{err}");
        assert!(msg.contains("NEWER than the runtime"), "{msg}");
        assert!(msg.contains("nros configure"), "{msg}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
