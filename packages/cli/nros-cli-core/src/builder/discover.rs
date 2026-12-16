//! Stage 1 — what is in this workspace (phase-383 W2.a/W2.b, RFC-0065 D1).
//!
//! ## Why a union and not just the `package.xml` walk
//!
//! colcon's answer is "every directory carrying a `package.xml`", and that is
//! the right answer for a ROS workspace. It is the WRONG answer for a cargo
//! workspace root we are about to synthesize, because a Cargo workspace member
//! need not be a ROS package.
//!
//! Measured on `nano-ros-rt-eval` (phase-383 F4): `src/island_clock/` is
//! `Cargo.toml` + `src/` and nothing else — a plain helper crate, listed in
//! `[workspace] members` and depended on by the node packages. A members list
//! derived from the `package.xml` walk alone drops it, and the build then fails
//! on an unresolved path dependency, pointing at a file the user never edited.
//!
//! So: **ROS packages come from the walk; Cargo membership comes from Cargo.**
//! Neither is authoritative for the other's question.
//!
//! ## Which walk is authoritative
//!
//! Two walks exist and they differ in more than their ignore markers
//! (issue 0809): `nros-pkg-index` descends INTO a package, `provider_scan` stops
//! at one "as colcon does not"; they prune different directory sets. A union
//! that mixed them would not be idempotent.
//!
//! [`provider_scan`] is authoritative here, for one reason: it is the only one
//! that returns `depends`, and stage 1's output feeds a topological order. The
//! pkg-index walk answers "where is package X" — a different question, asked
//! later by `$(find …)` substitution.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use cargo_nano_ros::{
    package_xml::{BuildRole, Provision, build_role_of},
    provider_overrides::OverridePolicy,
    provider_scan::{self, RootOrigin, SearchPath, WorkspacePackage},
};

/// What stage 1 found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    /// Every package, in dependency order.
    pub packages: Vec<WorkspacePackage>,
    /// Cargo members carrying no `package.xml`, by directory. A subset of
    /// `packages`, kept separately because they are the ones a generated cargo
    /// root must list and a generated CMake root must NOT `add_subdirectory`.
    pub cargo_only: BTreeSet<PathBuf>,
    /// Non-fatal problems — a malformed `package.xml`, an unreadable dir. Worth
    /// printing; never worth failing on, because one bad file in a large tree
    /// must not hide the rest.
    pub warnings: Vec<String>,
    /// The host-tool packages, by directory, with what each announces: a
    /// `runner` or `command` provider (RFC-0119 D3, phase-527 W2). A subset of
    /// `packages`. They are built for the host triple, each on its own, so a
    /// generated image root must never list one — [`Discovered::without_host`]
    /// is what an image's planning reads.
    pub host: BTreeMap<PathBuf, Vec<Provision>>,
}

impl Discovered {
    /// The packages an image's generated root may hold: everything but the
    /// host tools.
    #[must_use]
    pub fn without_host(&self) -> Discovered {
        Discovered {
            packages: self
                .packages
                .iter()
                .filter(|p| !self.host.contains_key(&p.dir))
                .cloned()
                .collect(),
            cargo_only: self.cargo_only.clone(),
            warnings: self.warnings.clone(),
            host: BTreeMap::new(),
        }
    }

    /// The host-tool packages, in build order.
    #[must_use]
    pub fn host_packages(&self) -> Vec<&WorkspacePackage> {
        self.packages
            .iter()
            .filter(|p| self.host.contains_key(&p.dir))
            .collect()
    }
}

/// Discover the workspace at `root`, over its default source roots: the
/// workspace and its `nros.toml` `package_paths` ([`crate::cmd::ws::source_roots`]).
///
/// `cargo_members` is the caller's list of Cargo workspace member directories.
/// Passed IN rather than read here, deliberately: reading it means either
/// spawning `cargo metadata` (measured at 42 % of a `nros sync` run in this
/// tree — `ws.rs`) or hand-parsing `[workspace] members`, and the right choice
/// depends on whether the caller already holds one. Stage 1 should not make
/// that decision for every caller.
pub fn discover(root: &Path, cargo_members: &[PathBuf]) -> Result<Discovered, String> {
    discover_with(root, &[], cargo_members)
}

/// [`discover`] over the caller's `--base-paths` (empty: the default roots),
/// for a lookup that has them in hand (issue 3121).
pub fn discover_with(
    root: &Path,
    base_paths: &[PathBuf],
    cargo_members: &[PathBuf],
) -> Result<Discovered, String> {
    let sources = crate::cmd::ws::source_roots(root, base_paths).map_err(|e| format!("{e:#}"))?;
    discover_in(root, &sources, cargo_members, None)
}

/// [`discover`] over the SOURCE roots `sources` — the one list
/// [`crate::cmd::ws::source_roots`] makes, so `--base-paths` means the same
/// thing to `nros build`, `nros list`, the build inside `nros run` and the
/// provider search path (RFC-0119 D4, phase-527 W2d).
///
/// colcon's model. The roots are peers, walked recursively; a package reached
/// through two overlapping roots is one package; the SAME NAME in two
/// directories is an error that names both, with the root each came from —
/// the old `select` kept whichever its map met last, silently. A duplicate is
/// settled the way RFC-0119 D4 settles a provider duplicate: a declaration in
/// `nros.toml [workspace.overrides]` pinning one of the two directories keeps
/// that one, and `--allow-overriding <name>` keeps the later root's. `policy`
/// is the caller's (with its `--allow-overriding`); `None` reads the
/// workspace's declarations only when a duplicate needs them.
///
/// A source root that is not a directory (a `package_paths` entry; a missing
/// `--base-paths` entry is refused earlier, by `source_roots`) and one that
/// holds no package are warnings.
///
/// A cargo-only member outside every root is left out when the workspace
/// itself is not a root (`--base-paths`): colcon finds nothing outside its
/// base paths, and a member that a kept package needs then fails loudly in
/// cargo rather than being added back on a guess.
pub fn discover_in(
    root: &Path,
    sources: &SearchPath,
    cargo_members: &[PathBuf],
    policy: Option<&OverridePolicy>,
) -> Result<Discovered, String> {
    let mut packages: Vec<WorkspacePackage> = Vec::new();
    // The root each package was found under, by directory.
    let mut found_in: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut root_rank: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut host: BTreeMap<PathBuf, Vec<Provision>> = BTreeMap::new();
    for (rank, base) in sources.roots.iter().enumerate() {
        let label = root_label(root, base);
        if !base.exists {
            warnings.push(format!(
                "source root {label} is not a directory — nothing was found there"
            ));
            continue;
        }
        let (found, scan) = provider_scan::scan_workspace_packages(&base.path)
            .map_err(|e| format!("scanning {}: {e}", base.path.display()))?;
        warnings.extend(
            scan.errors
                .iter()
                .map(|e| format!("{}: {}", e.path.display(), e.message)),
        );
        if found.is_empty() && base.origin != RootOrigin::Workspace {
            warnings.push(format!("source root {label} holds no package"));
        }
        // RFC-0119 D3 — the build role follows from the kinds. A package
        // mixing host and target kinds is a scan error above and is not
        // listed as a provider, so it is never classified as a host tool.
        for p in &scan.providers {
            if build_role_of(&p.provides) == Ok(Some(BuildRole::Host)) {
                host.insert(p.dir.clone(), p.provides.clone());
            }
        }
        // Overlapping roots (`a` and `a/b`) find one package twice.
        for p in found {
            if seen.insert(p.dir.clone()) {
                found_in.insert(p.dir.clone(), label.clone());
                root_rank.insert(p.dir.clone(), rank);
                packages.push(p);
            }
        }
    }
    let restricted = !sources
        .roots
        .iter()
        .any(|r| r.origin == RootOrigin::Workspace);
    let bases: Vec<&Path> = sources.roots.iter().map(|r| r.path.as_path()).collect();

    let known: BTreeSet<PathBuf> = packages.iter().map(|p| p.dir.clone()).collect();
    let mut cargo_only = BTreeSet::new();

    for dir in cargo_members {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if known.contains(&dir) {
            continue;
        }
        if restricted && !bases.iter().any(|b| dir.starts_with(b)) {
            continue;
        }
        if !dir.join("Cargo.toml").is_file() {
            // A member naming a directory with no manifest is a broken cargo
            // workspace, and cargo will say so far better than we can. Not our
            // error to raise.
            warnings.push(format!(
                "cargo member {} has no Cargo.toml — skipped",
                dir.display()
            ));
            continue;
        }
        let name = match dir.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        // `depends` is EMPTY, and that is correct rather than lazy: cargo
        // resolves its own dependency order from `Cargo.toml`, so a cargo-only
        // member has no ordering constraint to express HERE. The topological
        // sort orders ROS packages against each other; cargo orders crates
        // against each other.
        found_in.insert(
            dir.clone(),
            format!("{} (a cargo `[workspace] members` entry)", root.display()),
        );
        packages.push(WorkspacePackage {
            name,
            dir: dir.clone(),
            depends: Default::default(),
            build_depends: Default::default(),
            // No `package.xml`, so nothing DECLARED a build type. RFC-0094 D3
            // falls back to file presence for these, which is what a cargo-only
            // member wants anyway: it is a member because a `[workspace]`
            // listed it, and it has a `Cargo.toml` by construction (the arm
            // above skips one that does not).
            build_type: None,
        });
        cargo_only.insert(dir);
    }

    let packages = settle_duplicates(root, packages, &found_in, &root_rank, policy)?;
    let kept: BTreeSet<&PathBuf> = packages.iter().map(|p| &p.dir).collect();
    host.retain(|d, _| kept.contains(d));
    cargo_only.retain(|d| kept.contains(d));

    let packages = provider_scan::topological_order(&packages).map_err(|cycle| {
        format!(
            "dependency cycle among workspace packages: {}. No build order \
             satisfies it.",
            cycle
        )
    })?;

    Ok(Discovered {
        packages,
        cargo_only,
        warnings,
        host,
    })
}

/// How a source root is named in a message: its path, the origin that put it
/// on the list (what the user would edit), and the entry as typed.
fn root_label(workspace: &Path, r: &provider_scan::SearchRoot) -> String {
    let outside = if r.path.starts_with(workspace) {
        ""
    } else {
        ", outside the workspace"
    };
    match &r.as_written {
        Some(w) => format!(
            "{} ({}: `{w}`{outside})",
            r.path.display(),
            r.origin.label()
        ),
        None => format!("{} ({}{outside})", r.path.display(), r.origin.label()),
    }
}

/// colcon's rule: one package name, one directory. Two directories with one
/// name are refused, naming both and the root each came from, unless the
/// override policy settles it (see [`discover_in`]). Whether the two copies
/// sit in one source root or in two makes no difference, as in colcon: a
/// copy that is quiet only while nothing names it is how a stray or planted
/// `package.xml` gets in, and a rule that depends on how the roots happen to
/// be split is one nobody can predict. A copy that is not a package (a
/// backup, a vendored tree) takes an ignore marker and is never walked.
fn settle_duplicates(
    root: &Path,
    packages: Vec<WorkspacePackage>,
    found_in: &BTreeMap<PathBuf, String>,
    root_rank: &BTreeMap<PathBuf, usize>,
    policy: Option<&OverridePolicy>,
) -> Result<Vec<WorkspacePackage>, String> {
    let mut by_name: BTreeMap<&str, Vec<&WorkspacePackage>> = BTreeMap::new();
    for p in &packages {
        by_name.entry(p.name.as_str()).or_default().push(p);
    }
    let dups: Vec<(&str, Vec<&WorkspacePackage>)> =
        by_name.into_iter().filter(|(_, v)| v.len() > 1).collect();
    if dups.is_empty() {
        return Ok(packages);
    }
    let loaded;
    let policy = match policy {
        Some(p) => p,
        None => {
            loaded = crate::provider_overrides::policy(root, &[]).unwrap_or_default();
            &loaded
        }
    };
    let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut drop: BTreeSet<PathBuf> = BTreeSet::new();
    let mut errors: Vec<String> = Vec::new();
    for (name, hits) in dups {
        // GitHub #6796 -- two paths that are one directory (a link in one
        // source root to a package in another) are one package, kept under
        // its real path. Only different directories are duplicates.
        let mut by_dir: BTreeMap<PathBuf, Vec<&WorkspacePackage>> = BTreeMap::new();
        for p in &hits {
            by_dir.entry(canonical(&p.dir)).or_default().push(p);
        }
        let mut hits: Vec<&WorkspacePackage> = Vec::with_capacity(by_dir.len());
        for (real, same) in by_dir {
            let keep = same.iter().find(|p| p.dir == real).unwrap_or(&same[0]);
            drop.extend(
                same.iter()
                    .filter(|p| p.dir != keep.dir)
                    .map(|p| p.dir.clone()),
            );
            hits.push(keep);
        }
        if hits.len() < 2 {
            continue;
        }
        let pinned = hits.iter().find(|p| {
            let dir = canonical(&p.dir);
            policy.declared.values().any(|d| d.path == dir)
        });
        let rank = |p: &WorkspacePackage| root_rank.get(&p.dir).copied();
        let later = if policy.allowed.contains(name) {
            let best = hits.iter().filter_map(|p| rank(p)).max();
            let at_best: Vec<_> = hits.iter().filter(|p| rank(p) == best).collect();
            (best.is_some() && at_best.len() == 1).then(|| *at_best[0])
        } else {
            None
        };
        match pinned.copied().or(later) {
            Some(keep) => {
                drop.extend(
                    hits.iter()
                        .filter(|p| p.dir != keep.dir)
                        .map(|p| p.dir.clone()),
                );
            }
            None => {
                let lines: Vec<String> = hits
                    .iter()
                    .map(|p| {
                        format!(
                            "  {}  — found under {}",
                            p.dir.display(),
                            found_in.get(&p.dir).map_or("?", String::as_str)
                        )
                    })
                    .collect();
                errors.push(format!(
                    "package `{name}` is in two places:\n{}",
                    lines.join("\n")
                ));
            }
        }
    }
    if !errors.is_empty() {
        // RFC-0119 D4.
        return Err(format!(
            "{}\n\nA package name names one package, as in colcon: the source roots \
             (the workspace, its `nros.toml` `package_paths`, or `--base-paths`) are \
             peers, so neither copy outranks the other, and two copies inside one \
             root are refused the same way. Fix it by renaming one package, by \
             putting an empty `COLCON_IGNORE` (or `AMENT_IGNORE`, `NROS_IGNORE`) \
             in the directory of the copy that is not meant to build, by dropping \
             one root (`--base-paths`, or the `package_paths` entry), or — for a \
             provider package — by pinning the one you mean in \
             `{}` or passing `--allow-overriding <name>` to keep the later \
             root's.",
            errors.join("\n"),
            policy.file.label()
        ));
    }
    Ok(packages
        .into_iter()
        .filter(|p| !drop.contains(&p.dir))
        .collect())
}

/// Cargo workspace member directories declared at `root`.
///
/// Hand-parses `[workspace] members` rather than spawning `cargo metadata`.
/// The trade, stated because it is not free: `cargo metadata` also honours
/// `exclude` and `default-members` and resolves globs exactly, while this reads
/// the list and expands a trailing `/*`. What it buys is no subprocess — the
/// same reason `cmd/ws.rs` already does it this way.
///
/// **`exclude` matters here and is honoured**, because `examples/workspaces/rust`
/// excludes its two west entries, and a generated root that re-listed them as
/// members would try to build a Zephyr staticlib for the host.
pub fn cargo_workspace_members(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(doc) = text.parse::<toml::Value>() else {
        return Vec::new();
    };
    let Some(ws) = doc.get("workspace") else {
        return Vec::new();
    };

    let excluded: BTreeSet<PathBuf> = ws
        .get("exclude")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(|s| root.join(s))
                .collect()
        })
        .unwrap_or_default();

    let mut out = Vec::new();
    let members = ws.get("members").and_then(|v| v.as_array());
    for entry in members.into_iter().flatten().filter_map(|v| v.as_str()) {
        if let Some(prefix) = entry.strip_suffix("/*") {
            let Ok(rd) = std::fs::read_dir(root.join(prefix)) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && !excluded.contains(&p) {
                    out.push(p);
                }
            }
        } else if entry.contains('*') {
            // A mid-path glob. Skipped rather than guessed: cargo's glob
            // semantics are not ours to reimplement, and a wrong guess here
            // silently builds the wrong package set.
            continue;
        } else {
            let p = root.join(entry);
            if p.is_dir() && !excluded.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Cargo package directories found by WALKING, for a workspace with no root
/// manifest.
///
/// The chicken-and-egg this exists for: cargo-only members are normally read
/// from `[workspace] members` — but once RFC-0065 D13's migration deletes the
/// hand-written root, that list is the thing being generated. Without a walk,
/// the first `nros build` after the migration would silently drop every helper
/// crate that carries no `package.xml` (phase-383 F4, one step later).
///
/// Uses the same pruning as the package walk so the two agree about what is in
/// the workspace.
#[must_use]
pub fn cargo_packages_by_walk(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        // The canonical layout is <root>/src/<pkg>/, so three levels is
        // generous. A bound keeps a deep vendored tree from being scanned.
        if depth > 3 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // The one build-output predicate, in its Cargo-walk form: a crate
            // may be named `metadata` (issue 3140).
            if matches!(name, ".git" | ".cargo")
                || crate::build_output::is_cargo_walk_output_dir(name)
            {
                continue;
            }
            if nros_pkg_index::is_ignored_dir(&p) {
                continue;
            }
            if p.join("Cargo.toml").is_file() {
                out.push(p);
                // Do not descend into a package.
                continue;
            }
            walk(&p, out, depth + 1);
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out, 0);
    out.sort();
    out
}

/// Cargo members for `root`: the declared list, or a walk when none exists.
#[must_use]
pub fn cargo_members_or_walk(root: &Path) -> Vec<PathBuf> {
    let declared = cargo_workspace_members(root);
    if declared.is_empty() {
        cargo_packages_by_walk(root)
    } else {
        declared
    }
}

/// Stage 1b — narrow the workspace to the packages the user asked for
/// (RFC-0087 D7, phase-420 W7).
///
/// Empty means "no narrowing", which is the overwhelmingly common case and is
/// why [`select`] short-circuits on it: a build that named no package must be
/// byte-identical to one built before these flags existed.
///
/// ## Why this is a filter over an order, not a second order
///
/// [`discover`] already returns `packages` in topological order. A subset of a
/// topologically ordered list, taken in place, is a topological order of the
/// subset — every edge that survives had its endpoints in the original order,
/// and filtering removes elements without reordering the ones that remain. So
/// there is exactly one dependency sort in this crate and this does not add a
/// second one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// `--packages-select`: exactly these packages, no dependencies and no
    /// dependents. Empty imposes no constraint.
    pub select: Vec<String>,
    /// `--packages-up-to`: these packages plus everything they depend on,
    /// transitively, and nothing else. Empty imposes no constraint.
    pub up_to: Vec<String>,
    /// `--packages-above`: these packages plus everything that depends on
    /// them, transitively. Empty imposes no constraint.
    pub above: Vec<String>,
    /// `--packages-skip`: never these packages. Empty imposes no constraint.
    pub skip: Vec<String>,
}

impl Selection {
    /// Whether the user narrowed anything.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.select.is_empty()
            && self.up_to.is_empty()
            && self.above.is_empty()
            && self.skip.is_empty()
    }

    /// Every flag with the names it was given, in the order the flags are
    /// documented — one list for every check that has to visit all of them.
    #[must_use]
    pub fn flags(&self) -> [(&'static str, &[String]); 4] {
        [
            ("--packages-select", &self.select),
            ("--packages-up-to", &self.up_to),
            ("--packages-above", &self.above),
            ("--packages-skip", &self.skip),
        ]
    }
}

/// Does this node package hold a C++ source?
///
/// ONE spelling of a question two emitters ask about the same packages: the
/// cmake root's `LANG` (`cmd::build`'s `Driver::CMake` arm) and the west
/// application's (`west_app::resolve_cmake`, phase-470 W5.b3). They differ only
/// in SCOPE — the cmake root asks it of the whole workspace, the west
/// application of the node packages ONE image's launch file names — and that
/// difference is deliberate, so what is shared is the file scan and not the
/// scope.
///
/// Sources live in `<pkg>/src/` here, not at the package top: a top-level-only
/// scan called the pure-C++ `cpp` workspace `c`, and `nros codegen entry`
/// refused with the right complaint from the wrong layer ("node pkg
/// `talker_pkg` exec `talker` is lang `cpp`, not `c`"). The model knows each
/// exec's language; until an emitter reads it, look where the sources are.
#[must_use]
pub fn holds_cpp_source(dir: &Path) -> bool {
    // source-root: package-src
    [dir.to_path_buf(), dir.join("src")].iter().any(|d| {
        d.read_dir()
            .map(|rd| {
                rd.flatten().any(|e| {
                    // The ONE extension table (phase-469 S3), not a local copy:
                    // a hand list here omitted `.C` and `.c++`, which cmake's
                    // own `source-language` query calls C++.
                    matches!(
                        nros_lang::Language::of_source(&e.file_name().to_string_lossy()),
                        Ok(nros_lang::SourceVerdict::Decides(nros_lang::Language::Cpp))
                    )
                })
            })
            .unwrap_or(false)
    })
}

/// Does this node package need the C++ entry pack?
///
/// The entry's `LANG` question, asked of one package: a C++ source
/// ([`holds_cpp_source`]), or a Rust node. The generated carrier constructs a
/// Rust component only from the C++ pack; the C pack refuses one by name
/// ("node pkg `rust_monitor_pkg` exec `monitor` is lang `rust` ... not `c`").
/// So an image of C and Rust components and no C++ source was refused at
/// configure, on the cmake root and on the west application alike, although
/// every component in it builds (issue 2644).
///
/// A Rust node is a ROS package whose `Cargo.toml` carries
/// `[package.metadata.nros.node]`, the table `nros::node!` packages declare.
/// A Rust package that is not a node (a library) does not change the language.
#[must_use]
pub fn needs_cpp_entry(dir: &Path) -> bool {
    holds_cpp_source(dir) || is_rust_node_package(dir)
}

/// A ROS package (`package.xml`) whose `Cargo.toml` declares
/// `[package.metadata.nros.node]`.
fn is_rust_node_package(dir: &Path) -> bool {
    if !dir.join("package.xml").is_file() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
        return false;
    };
    let Ok(doc) = text.parse::<toml::Table>() else {
        return false;
    };
    doc.get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("nros"))
        .and_then(|n| n.get("node"))
        .is_some()
}

/// Apply `sel` to what stage 1 discovered.
///
/// ## Where this matches colcon and where it deliberately does not
///
/// Matched: `--packages-select A B` is exactly A and B; `--packages-up-to A` is
/// A and its transitive `<depend>` closure; `--packages-above A` is A and every
/// package that depends on it, transitively; `--packages-skip A` drops A. The
/// flags **compose as an intersection**, because each is an independent
/// deselecting filter — that is colcon's own shape (each of its selection
/// arguments only ever clears `decorator.selected`), and it is the only
/// composition under which adding a flag can never widen a build.
///
/// Diverged, three times, each time toward failing instead of continuing:
///
/// **1. A name matching no package is an ERROR, not a warning.** colcon warns
/// and carries on, which is defensible there because the unmatched name might
/// legitimately name something in an install prefix. nano-ros has no install
/// prefix — the selection is resolved against the source tree and nothing
/// else — so an unmatched name can only be a typo or a stale script. Warning
/// past it narrows the build to something the user did not ask for and then
/// reports success, which is the failure this codebase treats as worse than a
/// red. `plan::resolve` already answers an unknown IMAGE the same way, with the
/// available names in the message.
///
/// **2. A selection that drops a package another selected package needs is an
/// ERROR.** This is colcon's headline use for `--packages-select` (and the
/// reason `--packages-above` may leave out the named package's own
/// dependencies) — rebuild against the install prefix the others already
/// populated — and it does not survive the port. nano-ros builds per-target
/// static objects through one merged root with no install-and-source stage,
/// so a package left out of the selection is not "already built and
/// available"; it is simply absent from the generated `[workspace] members` /
/// `add_subdirectory` set. Honouring colcon's answer would hand the user a
/// half-built workspace whose failure surfaces one layer down as an unresolved
/// path dependency or a missing CMake target — an error about the wrong thing.
/// So the closure is checked here and named here, with `--packages-up-to`
/// offered as the fix.
///
/// **3. `--packages-above` naming a cargo-only member is an ERROR.** Its
/// dependents are the crates that name it as a cargo `path` dependency, and
/// that edge is in `Cargo.toml`, which this graph does not read (see below).
/// Answering with the member alone would be colcon's flag building fewer
/// packages than colcon would, silently.
//
// The install-prefix reasoning is RFC-0087 D8; the flag names are RFC-0117
// D4 (phase-526 W3 added `--packages-above` and `--packages-skip`).
///
/// ## What the check can and cannot see
///
/// It sees the `<depend>` graph, which is what `provider_scan` returns and what
/// the topological order is built from. It does NOT see a cargo `path`
/// dependency between two crates that declare nothing in `package.xml` — a
/// cargo-only member (`cargo_only`) carries no `depends` at all, deliberately,
/// because "cargo resolves its own dependency order from `Cargo.toml`". Dropping
/// one of those is still loud, just later and from cargo rather than from here.
pub fn select(found: &Discovered, sel: &Selection) -> Result<Discovered, String> {
    if sel.is_empty() {
        return Ok(found.clone());
    }

    // One name, one package. `discover_in` refuses every duplicate, so this
    // is the backstop for a `Discovered` built another way: the map must never
    // pick between two copies (it used to keep the later one, silently).
    let mut by_name: BTreeMap<&str, &WorkspacePackage> = BTreeMap::new();
    let mut twins: BTreeMap<&str, Vec<&WorkspacePackage>> = BTreeMap::new();
    for p in &found.packages {
        if let Some(prev) = by_name.insert(p.name.as_str(), p) {
            let e = twins.entry(p.name.as_str()).or_default();
            if e.is_empty() {
                e.push(prev);
            }
            e.push(p);
        }
    }
    let asked: BTreeSet<&str> = sel
        .flags()
        .into_iter()
        .flat_map(|(_, names)| names.iter().map(String::as_str))
        .chain(
            found
                .packages
                .iter()
                .flat_map(|p| p.depends.iter().map(String::as_str)),
        )
        .collect();
    if let Some((name, copies)) = twins.iter().find(|(n, _)| asked.contains(**n)) {
        return Err(format!(
            "package `{name}` is in two places: {}. A package name names one \
             package, so a selection or a dependency naming it is ambiguous; \
             remove one copy, or narrow the source roots with `--base-paths`.",
            copies
                .iter()
                .map(|p| p.dir.display().to_string())
                .collect::<Vec<_>>()
                .join(" and ")
        ));
    }

    // Every flag at once: a script with two typos should learn about both.
    let mut unknown: Vec<String> = Vec::new();
    for (flag, names) in sel.flags() {
        for n in names {
            if !by_name.contains_key(n.as_str()) {
                unknown.push(format!("{flag} {n}"));
            }
        }
    }
    if !unknown.is_empty() {
        return Err(format!(
            "no such package in this workspace: {}.\n\nDiscovered: {}",
            unknown.join(", "),
            name_list(&found.packages)
        ));
    }

    // Divergence 3 — see the doc comment.
    let blind: Vec<&str> = sel
        .above
        .iter()
        .filter(|n| {
            by_name
                .get(n.as_str())
                .is_some_and(|p| found.cargo_only.contains(&p.dir))
        })
        .map(String::as_str)
        .collect();
    if !blind.is_empty() {
        return Err(format!(
            "`--packages-above {}`: a cargo member with no `package.xml` declares \
             its dependents only in their `Cargo.toml`, as `path` dependencies, \
             and this selection reads `package.xml` `<depend>`s. It cannot find \
             what depends on {}, so it refuses rather than build fewer packages \
             than the flag names.\n\nName the packages that use it with \
             `--packages-select`, or declare the dependency in their \
             `package.xml`.",
            blind.join(" "),
            blind.join(", ")
        ));
    }

    let mut keep: BTreeSet<&str> = by_name.keys().copied().collect();
    let mut narrowed_by: Vec<String> = Vec::new();
    if !sel.select.is_empty() {
        let s: BTreeSet<&str> = sel.select.iter().map(String::as_str).collect();
        keep = keep.intersection(&s).copied().collect();
        narrowed_by.push(format!("  --packages-select {}", sel.select.join(" ")));
    }
    if !sel.up_to.is_empty() {
        let closure = up_to_closure(&by_name, &sel.up_to);
        keep = keep.intersection(&closure).copied().collect();
        narrowed_by.push(format!(
            "  --packages-up-to  {} (closure: {})",
            sel.up_to.join(" "),
            closure.iter().copied().collect::<Vec<_>>().join(", ")
        ));
    }
    if !sel.above.is_empty() {
        let closure = above_closure(&found.packages, &sel.above);
        keep = keep.intersection(&closure).copied().collect();
        narrowed_by.push(format!(
            "  --packages-above  {} (dependents: {})",
            sel.above.join(" "),
            closure.iter().copied().collect::<Vec<_>>().join(", ")
        ));
    }
    if !sel.skip.is_empty() {
        for n in &sel.skip {
            keep.remove(n.as_str());
        }
        narrowed_by.push(format!("  --packages-skip   {}", sel.skip.join(" ")));
    }

    if keep.is_empty() {
        return Err(format!(
            "this selection leaves no package, so there is nothing to build. The \
             selection flags compose as an INTERSECTION: each narrows, none \
             widens.\n\n{}",
            narrowed_by.join("\n")
        ));
    }

    // The closure check. Runs over the FINAL set, so it covers a selection
    // broken by the intersection or by a skip as well as one broken by
    // `--packages-select` alone — an `--packages-up-to` closure is complete by
    // construction, but intersecting it with anything can punch a hole in it.
    //
    // A dependency on a HOST tool is exempt (RFC-0119 D3, phase-527 W2): a
    // runner or command package is built on its own for the host, never as a
    // member of the merged root, so leaving it out cannot break the build of
    // what depends on it. That edge exists so `--packages-up-to` reaches the
    // runner an image needs, not because the image links it.
    let mut broken: Vec<String> = Vec::new();
    let is_host = |d: &str| {
        by_name
            .get(d)
            .is_some_and(|p| found.host.contains_key(&p.dir))
    };
    for pkg in found
        .packages
        .iter()
        .filter(|p| keep.contains(p.name.as_str()))
    {
        let mut missing: Vec<&str> = pkg
            .depends
            .iter()
            .map(String::as_str)
            .filter(|d| {
                *d != pkg.name && by_name.contains_key(d) && !keep.contains(d) && !is_host(d)
            })
            .collect();
        if missing.is_empty() {
            continue;
        }
        missing.sort_unstable();
        missing.dedup();
        broken.push(format!("  {} needs {}", pkg.name, missing.join(", ")));
    }
    if !broken.is_empty() {
        let mut up_to: Vec<&str> = keep.iter().copied().collect();
        up_to.sort_unstable();
        return Err(format!(
            "this selection drops packages that selected packages depend on:\n\
             \n{}\n\n\
             colcon allows that, because a dropped dependency is found in the \
             install prefix. nano-ros has none: it builds one merged root with \
             no install-and-source stage, so a package left out is absent from \
             the build, not resolved from a previous one. The failure would \
             surface a layer down as an unresolved path dependency or a missing \
             CMake target.\n\n\
             Build the closure instead:  --packages-up-to {}",
            broken.join("\n"),
            up_to.join(" ")
        ));
    }

    // Filter in place — see `Selection`'s note on why this needs no second sort.
    let packages: Vec<WorkspacePackage> = found
        .packages
        .iter()
        .filter(|p| keep.contains(p.name.as_str()))
        .cloned()
        .collect();
    let kept_dirs: BTreeSet<&PathBuf> = packages.iter().map(|p| &p.dir).collect();
    let cargo_only = found
        .cargo_only
        .iter()
        .filter(|d| kept_dirs.contains(d))
        .cloned()
        .collect();
    let host = found
        .host
        .iter()
        .filter(|(d, _)| kept_dirs.contains(d))
        .map(|(d, p)| (d.clone(), p.clone()))
        .collect();

    Ok(Discovered {
        packages,
        cargo_only,
        warnings: found.warnings.clone(),
        host,
    })
}

/// `roots` plus every workspace package that `<depend>`s on one of them,
/// transitively — the reverse of [`up_to_closure`].
fn above_closure<'a>(packages: &'a [WorkspacePackage], roots: &[String]) -> BTreeSet<&'a str> {
    let mut out: BTreeSet<&str> = packages
        .iter()
        .filter(|p| roots.contains(&p.name))
        .map(|p| p.name.as_str())
        .collect();
    // A fixpoint over the edge list. Workspaces are tens of packages, so the
    // quadratic walk is cheaper to read than a reverse index is to build.
    loop {
        let before = out.len();
        for p in packages {
            if !out.contains(p.name.as_str()) && p.depends.iter().any(|d| out.contains(d.as_str()))
            {
                out.insert(p.name.as_str());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// `roots` plus everything they `<depend>` on, transitively, restricted to
/// packages of this workspace.
///
/// External names (`std_msgs`) are skipped for the same reason
/// `topological_order` skips them: they impose no local build order and are not
/// ours to select.
fn up_to_closure<'a>(
    by_name: &BTreeMap<&'a str, &'a WorkspacePackage>,
    roots: &[String],
) -> BTreeSet<&'a str> {
    let mut out: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = roots
        .iter()
        .filter_map(|r| by_name.get_key_value(r.as_str()).map(|(k, _)| *k))
        .collect();
    while let Some(name) = stack.pop() {
        if !out.insert(name) {
            continue;
        }
        let Some(pkg) = by_name.get(name) else {
            continue;
        };
        for dep in &pkg.depends {
            if let Some((k, _)) = by_name.get_key_value(dep.as_str()) {
                stack.push(k);
            }
        }
    }
    out
}

/// Every discovered package name, sorted, for an error message.
fn name_list(packages: &[WorkspacePackage]) -> String {
    let mut names: Vec<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names.join(", ")
}

#[cfg(test)]
mod tests {

    /// Issue 2644 -- a Rust node needs the C++ entry pack; a Rust library,
    /// a C package and a cargo crate that is no ROS package do not.
    #[test]
    fn a_rust_node_package_needs_the_cpp_entry() {
        let td = tempfile::tempdir().unwrap();
        let mk = |name: &str, cargo: Option<&str>, xml: bool, file: &str| {
            let dir = td.path().join(name);
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(dir.join("src").join(file), "").unwrap();
            if let Some(c) = cargo {
                std::fs::write(dir.join("Cargo.toml"), c).unwrap();
            }
            if xml {
                std::fs::write(dir.join("package.xml"), "<package/>").unwrap();
            }
            dir
        };
        let node = "[package]\nname = \"m\"\n\n[package.metadata.nros.node]\nclass = \"m::M\"\n";
        assert!(needs_cpp_entry(&mk(
            "rust_node",
            Some(node),
            true,
            "lib.rs"
        )));
        assert!(!needs_cpp_entry(&mk(
            "rust_lib",
            Some("[package]\nname = \"l\"\n"),
            true,
            "lib.rs"
        )));
        assert!(!needs_cpp_entry(&mk(
            "not_ros",
            Some(node),
            false,
            "lib.rs"
        )));
        assert!(!needs_cpp_entry(&mk("c_pkg", None, true, "node.c")));
        assert!(needs_cpp_entry(&mk("cpp_pkg", None, true, "Node.cpp")));
    }
    use super::*;

    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn pkg_xml(name: &str, depends: &[&str]) -> String {
        let deps: String = depends
            .iter()
            .map(|d| format!("  <depend>{d}</depend>\n"))
            .collect();
        format!(
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  \
             <name>{name}</name>\n  <version>0.0.0</version>\n  \
             <description>t</description>\n  <maintainer email=\"a@b.c\">m</maintainer>\n  \
             <license>Apache-2.0</license>\n{deps}</package>\n"
        )
    }

    #[test]
    fn a_cargo_member_without_package_xml_is_still_discovered() {
        // phase-383 F4 — nano-ros-rt-eval/src/island_clock is exactly this.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &[]),
        );
        write(
            &root.join("src/island_clock/Cargo.toml"),
            "[package]\nname = \"island_clock\"\n",
        );

        let members = vec![root.join("src/talker_pkg"), root.join("src/island_clock")];
        let d = discover(root, &members).expect("discovers");

        let names: BTreeSet<&str> = d.packages.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains("talker_pkg"), "{names:?}");
        assert!(
            names.contains("island_clock"),
            "a cargo member with no package.xml must survive: {names:?}"
        );
        assert_eq!(d.cargo_only.len(), 1, "{:?}", d.cargo_only);
    }

    #[test]
    fn a_ros_package_is_not_double_counted_when_also_a_cargo_member() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &[]),
        );
        write(
            &root.join("src/talker_pkg/Cargo.toml"),
            "[package]\nname = \"talker_pkg\"\n",
        );

        let d = discover(root, &[root.join("src/talker_pkg")]).expect("discovers");
        assert_eq!(d.packages.len(), 1, "{:?}", d.packages);
        assert!(
            d.cargo_only.is_empty(),
            "it IS a ROS package: {:?}",
            d.cargo_only
        );
    }

    #[test]
    fn packages_come_back_in_dependency_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            &root.join("src/entry/package.xml"),
            &pkg_xml("entry", &["talker_pkg"]),
        );
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &[]),
        );

        let d = discover(root, &[]).expect("discovers");
        let names: Vec<&str> = d.packages.iter().map(|p| p.name.as_str()).collect();
        let talker = names
            .iter()
            .position(|n| *n == "talker_pkg")
            .expect("present");
        let entry = names.iter().position(|n| *n == "entry").expect("present");
        assert!(
            talker < entry,
            "a dependency must precede its dependent: {names:?}"
        );
    }

    #[test]
    fn a_vendored_checkout_with_nros_ignore_is_not_discovered() {
        // phase-383 F9 + issue 0809 — nano-ros-rt-eval vendors nano-ros and
        // touches .nros-ignore precisely so this does not happen.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &[]),
        );
        write(
            &root.join("nano-ros/packages/core/package.xml"),
            &pkg_xml("nros_core", &[]),
        );
        write(&root.join("nano-ros/.nros-ignore"), "vendored\n");

        let d = discover(root, &[]).expect("discovers");
        let names: Vec<&str> = d.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["talker_pkg"],
            "vendored tree must stay out: {names:?}"
        );
    }

    #[test]
    fn a_dependency_cycle_fails_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("src/a/package.xml"), &pkg_xml("a", &["b"]));
        write(&root.join("src/b/package.xml"), &pkg_xml("b", &["a"]));

        let e = discover(root, &[]).expect_err("a cycle has no build order");
        assert!(e.contains("cycle"), "{e}");
    }

    #[test]
    fn members_are_read_with_exclude_honoured() {
        // examples/workspaces/rust excludes its two west entries; a generated
        // root that re-listed them would build a Zephyr staticlib for the host.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/linux_entry")).unwrap();
        std::fs::create_dir_all(root.join("src/zephyr_entry")).unwrap();
        write(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"src/linux_entry\", \"src/zephyr_entry\"]\n\
             exclude = [\"src/zephyr_entry\"]\n",
        );

        let m = cargo_workspace_members(root);
        assert_eq!(m, vec![root.join("src/linux_entry")], "{m:?}");
    }

    #[test]
    fn a_trailing_glob_member_expands() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/a")).unwrap();
        std::fs::create_dir_all(root.join("src/b")).unwrap();
        write(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"src/*\"]\n",
        );

        let mut m = cargo_workspace_members(root);
        m.sort();
        assert_eq!(m, vec![root.join("src/a"), root.join("src/b")], "{m:?}");
    }

    #[test]
    fn with_no_root_manifest_cargo_packages_are_found_by_walking() {
        // Once D13 deletes the hand-written root, `[workspace] members` is the
        // thing being generated — so it cannot also be the source of truth for
        // which cargo packages exist.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            &root.join("src/helper/Cargo.toml"),
            "[package]\nname = \"helper\"\n",
        );
        write(
            &root.join("src/talker_pkg/Cargo.toml"),
            "[package]\nname = \"t\"\n",
        );
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &[]),
        );

        let m = cargo_members_or_walk(root);
        assert!(m.contains(&root.join("src/helper")), "{m:?}");
        assert!(m.contains(&root.join("src/talker_pkg")), "{m:?}");
    }

    #[test]
    fn a_declared_member_list_wins_over_the_walk() {
        // An authored `exclude` must be honoured; the walk cannot see it.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("src/a/Cargo.toml"), "[package]\nname = \"a\"\n");
        write(&root.join("src/b/Cargo.toml"), "[package]\nname = \"b\"\n");
        write(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"src/a\", \"src/b\"]\nexclude = [\"src/b\"]\n",
        );
        let m = cargo_members_or_walk(root);
        assert_eq!(m, vec![root.join("src/a")], "{m:?}");
    }

    #[test]
    fn the_walk_honours_ignore_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("src/a/Cargo.toml"), "[package]\nname = \"a\"\n");
        write(
            &root.join("vendored/nano-ros/Cargo.toml"),
            "[package]\nname = \"v\"\n",
        );
        write(&root.join("vendored/nano-ros/.nros-ignore"), "");
        let m = cargo_packages_by_walk(root);
        assert_eq!(m, vec![root.join("src/a")], "{m:?}");
    }

    #[test]
    fn no_cargo_toml_means_no_members_not_an_error() {
        // A pure C/C++ workspace is normal, not broken.
        let tmp = tempfile::tempdir().unwrap();
        assert!(cargo_workspace_members(tmp.path()).is_empty());
    }

    // ---- phase-420 W7 — the selection verbs (RFC-0087 D7) ---------------

    /// The graph every selection test below reasons about:
    ///
    /// ```text
    ///   entry ──> talker_pkg ──> msgs_pkg
    ///     └─────> listener_pkg ─┘
    ///   other_pkg          (unrelated)
    ///   helper             (cargo member, no package.xml)
    /// ```
    ///
    /// `talker_pkg` also declares `std_msgs`, which is NOT a workspace package
    /// — the closure must ignore it rather than fail on it.
    fn selection_workspace(root: &Path) -> Discovered {
        write(
            &root.join("src/entry/package.xml"),
            &pkg_xml("entry", &["talker_pkg", "listener_pkg"]),
        );
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &["msgs_pkg", "std_msgs"]),
        );
        write(
            &root.join("src/listener_pkg/package.xml"),
            &pkg_xml("listener_pkg", &["msgs_pkg"]),
        );
        write(
            &root.join("src/msgs_pkg/package.xml"),
            &pkg_xml("msgs_pkg", &[]),
        );
        write(
            &root.join("src/other_pkg/package.xml"),
            &pkg_xml("other_pkg", &[]),
        );
        write(
            &root.join("src/helper/Cargo.toml"),
            "[package]\nname = \"helper\"\n",
        );
        discover(root, &[root.join("src/helper")]).expect("discovers")
    }

    fn sel(select: &[&str], up_to: &[&str]) -> Selection {
        Selection {
            select: select.iter().map(|s| (*s).to_string()).collect(),
            up_to: up_to.iter().map(|s| (*s).to_string()).collect(),
            ..Selection::default()
        }
    }

    fn names(d: &Discovered) -> Vec<&str> {
        d.packages.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn no_selection_is_the_whole_workspace() {
        // A build that named no package must be identical to one built before
        // these flags existed — not "the same set by a different route".
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &Selection::default()).expect("no-op");
        assert_eq!(got, d, "an empty selection must not perturb stage 1");
    }

    #[test]
    fn a_select_of_one_package_builds_only_that_one() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel(&["msgs_pkg"], &[])).expect("selects");
        assert_eq!(names(&got), vec!["msgs_pkg"], "no deps, no dependents");
        assert!(
            got.cargo_only.is_empty(),
            "the cargo-only member is not selected: {:?}",
            got.cargo_only
        );
    }

    #[test]
    fn up_to_takes_the_transitive_closure_and_nothing_more() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel(&[], &["talker_pkg"])).expect("selects");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(
            n,
            vec!["msgs_pkg", "talker_pkg"],
            "the closure is the package and what it depends on — `entry` \
             depends on it and must NOT come along, and `std_msgs` is not a \
             workspace package at all"
        );
    }

    #[test]
    fn up_to_reaches_through_two_edges() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel(&[], &["entry"])).expect("selects");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(
            n,
            vec!["entry", "listener_pkg", "msgs_pkg", "talker_pkg"],
            "transitive, and still excludes other_pkg and the cargo-only helper"
        );
    }

    #[test]
    fn a_selection_keeps_the_topological_order_it_was_given() {
        // The wave's rule: filter the order stage 1 computed, never sort again.
        // A subset of a topological order, taken in place, is a topological
        // order of the subset — this asserts the filter does not disturb it.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel(&[], &["entry"])).expect("selects");
        let full = names(&d);
        let kept = names(&got);
        let expected: Vec<&str> = full.into_iter().filter(|n| kept.contains(n)).collect();
        assert_eq!(kept, expected, "order must be stage 1's, filtered");
        let pos = |n: &str| kept.iter().position(|k| *k == n).expect("present");
        assert!(pos("msgs_pkg") < pos("talker_pkg"), "{kept:?}");
        assert!(pos("talker_pkg") < pos("entry"), "{kept:?}");
    }

    #[test]
    fn an_unknown_name_is_an_error_listing_what_exists() {
        // Diverges from colcon, which warns. There is no install prefix the
        // unmatched name could name (RFC-0087 D8), so it is a typo, and warning
        // past it builds a set the user did not ask for and reports success.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel(&["talkr_pkg"], &[])).expect_err("must refuse");
        assert!(e.contains("talkr_pkg"), "names what was asked for: {e}");
        assert!(e.contains("talker_pkg"), "names what exists: {e}");
        assert!(e.contains("msgs_pkg"), "lists ALL of them: {e}");
    }

    #[test]
    fn both_flags_report_their_unknown_names_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel(&["nope_a"], &["nope_b"])).expect_err("must refuse");
        assert!(e.contains("--packages-select nope_a"), "{e}");
        assert!(e.contains("--packages-up-to nope_b"), "{e}");
    }

    #[test]
    fn a_selection_that_drops_a_needed_dependency_is_refused() {
        // The decision this wave had to make, and the one place colcon's answer
        // does not port: colcon lets `--packages-select entry` succeed because
        // `talker_pkg` is in the install prefix. nano-ros has no install prefix
        // and one merged root, so the package would simply be absent.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel(&["entry"], &[])).expect_err("must refuse");
        assert!(
            e.contains("entry needs listener_pkg, talker_pkg"),
            "names the hole: {e}"
        );
        assert!(e.contains("--packages-up-to entry"), "offers the fix: {e}");
    }

    #[test]
    fn an_unrelated_dependency_of_an_unselected_package_is_not_a_hole() {
        // Only edges OUT of kept packages matter. `other_pkg` being dropped
        // while `msgs_pkg` is kept is not a hole in either direction.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel(&["msgs_pkg", "talker_pkg"], &[])).expect("closed");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(n, vec!["msgs_pkg", "talker_pkg"]);
    }

    #[test]
    fn the_two_flags_compose_as_their_intersection() {
        // colcon's composition: each flag deselects independently, so adding
        // one can only narrow. `--packages-up-to entry` is the four-package
        // closure; intersecting it with a two-name select leaves those two.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(
            &d,
            &sel(&["talker_pkg", "msgs_pkg", "other_pkg"], &["entry"]),
        )
        .expect("selects");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(
            n,
            vec!["msgs_pkg", "talker_pkg"],
            "`other_pkg` is in the select and NOT in the up-to closure, so the \
             intersection drops it; `listener_pkg` is in the closure and not \
             the select, so the intersection drops that too"
        );
    }

    #[test]
    fn an_intersection_that_punches_a_hole_is_still_refused() {
        // The closure check runs over the FINAL set for this reason: an up-to
        // closure is complete by construction, and intersecting it is not.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel(&["entry", "talker_pkg", "msgs_pkg"], &["entry"]))
            .expect_err("must refuse");
        assert!(e.contains("entry needs listener_pkg"), "{e}");
    }

    #[test]
    fn disjoint_flags_say_the_intersection_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel(&["other_pkg"], &["msgs_pkg"])).expect_err("nothing to build");
        assert!(e.contains("INTERSECTION"), "says how they compose: {e}");
        assert!(e.contains("other_pkg"), "{e}");
        assert!(e.contains("msgs_pkg"), "{e}");
    }

    #[test]
    fn a_cargo_only_member_is_selectable_by_its_directory_name() {
        // It is discovered under its directory name and carries NO `depends`
        // (cargo resolves its own order), so it is selectable and imposes no
        // constraint. Its cargo `path` edges are the documented blind spot in
        // `select`: dropping it is loud, but the noise comes from cargo.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel(&["helper", "msgs_pkg"], &[])).expect("selects");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(n, vec!["helper", "msgs_pkg"]);
        assert_eq!(
            got.cargo_only,
            [tmp.path().join("src/helper")].into_iter().collect(),
            "a kept cargo-only member stays cargo-only"
        );
    }

    fn sel_of(above: &[&str], skip: &[&str]) -> Selection {
        Selection {
            above: above.iter().map(|s| (*s).to_string()).collect(),
            skip: skip.iter().map(|s| (*s).to_string()).collect(),
            ..Selection::default()
        }
    }

    #[test]
    fn above_takes_the_package_and_its_dependents() {
        // colcon's `--packages-above msgs_pkg`: everything that depends on it,
        // transitively — `entry` through `talker_pkg`/`listener_pkg`.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel_of(&["msgs_pkg"], &[])).expect("selects");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(n, vec!["entry", "listener_pkg", "msgs_pkg", "talker_pkg"]);
    }

    #[test]
    fn above_a_package_with_local_dependencies_is_refused_as_open() {
        // colcon lists `talker_pkg` and `entry` and builds them against an
        // installed `msgs_pkg`; there is no install prefix here.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel_of(&["talker_pkg"], &[])).expect_err("open");
        assert!(e.contains("talker_pkg needs msgs_pkg"), "{e}");
    }

    #[test]
    fn above_a_cargo_only_member_is_refused() {
        // Its dependents name it in Cargo.toml only, which this graph cannot
        // see, so the answer would be smaller than colcon's.
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let e = select(&d, &sel_of(&["helper"], &[])).expect_err("blind");
        assert!(e.contains("--packages-above helper"), "{e}");
        assert!(e.contains("Cargo.toml"), "{e}");
    }

    #[test]
    fn skip_drops_a_leaf_and_refuses_a_needed_package() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let got = select(&d, &sel_of(&[], &["other_pkg", "entry"])).expect("leaves");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(n, vec!["helper", "listener_pkg", "msgs_pkg", "talker_pkg"]);
        let e = select(&d, &sel_of(&[], &["msgs_pkg"])).expect_err("needed");
        assert!(e.contains("talker_pkg needs msgs_pkg"), "{e}");
        let e = select(&d, &sel_of(&[], &["msgs_pkk"])).expect_err("typo");
        assert!(e.contains("--packages-skip msgs_pkk"), "{e}");
    }

    #[test]
    fn above_and_skip_compose_with_the_others_as_an_intersection() {
        let tmp = tempfile::tempdir().unwrap();
        let d = selection_workspace(tmp.path());
        let mut s = sel_of(&["msgs_pkg"], &["entry"]);
        s.up_to = vec!["talker_pkg".to_string()];
        let got = select(&d, &s).expect("selects");
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(n, vec!["msgs_pkg", "talker_pkg"]);
    }

    fn sources(root: &Path, base_paths: &[&str]) -> SearchPath {
        let b: Vec<PathBuf> = base_paths.iter().map(PathBuf::from).collect();
        crate::cmd::ws::source_roots(root, &b).expect("source roots")
    }

    #[test]
    fn base_paths_find_only_what_is_under_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        selection_workspace(root);
        let d = discover_in(
            root,
            &sources(root, &["src/msgs_pkg", "src/other_pkg"]),
            &[root.join("src/helper")],
            None,
        )
        .expect("discovers");
        let mut n = names(&d);
        n.sort_unstable();
        assert_eq!(n, vec!["msgs_pkg", "other_pkg"], "helper is outside them");
        let e =
            crate::cmd::ws::source_roots(root, &[PathBuf::from("src/nope")]).expect_err("missing");
        assert!(
            format!("{e:#}").contains("--base-paths `src/nope`"),
            "{e:#}"
        );
    }

    // ---- phase-527 W2d — source roots are colcon's base paths -------------

    /// Two roots, one package name each: refused, naming both directories
    /// and the root each came from.
    #[test]
    fn a_duplicate_across_two_source_roots_names_both() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("a/dup/package.xml"), &pkg_xml("dup", &[]));
        write(&root.join("b/dup/package.xml"), &pkg_xml("dup", &[]));
        let e = discover_in(root, &sources(root, &["a", "b"]), &[], None)
            .expect_err("a duplicate is refused");
        assert!(e.contains("package `dup` is in two places"), "{e}");
        assert!(
            e.contains(&format!(
                "{}",
                root.join("a/dup").canonicalize().unwrap().display()
            )),
            "{e}"
        );
        assert!(
            e.contains(&format!(
                "{}",
                root.join("b/dup").canonicalize().unwrap().display()
            )),
            "{e}"
        );
        assert!(
            e.contains("--base-paths: `a`"),
            "the origin and entry of each: {e}"
        );
        assert!(e.contains("--base-paths: `b`"), "{e}");
        assert!(e.contains("--allow-overriding"), "the fixes: {e}");
    }

    // GitHub #6796.
    /// A link in one source root to a package in another is one package, not
    /// a duplicate: the two paths are one directory. The package is kept under
    /// its real path. Two real copies are still refused (above).
    #[cfg(unix)]
    #[test]
    fn a_package_linked_from_another_source_root_is_one_package() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        write(
            &ws.join("src/real/my_msgs/package.xml"),
            &pkg_xml("my_msgs", &[]),
        );
        std::fs::create_dir_all(ws.join("extra")).unwrap();
        std::os::unix::fs::symlink("../src/real/my_msgs", ws.join("extra/my_msgs")).unwrap();
        write(
            &ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        );
        let d = discover(&ws, &[]).expect("one directory is one package");
        let hits: Vec<_> = d.packages.iter().filter(|p| p.name == "my_msgs").collect();
        assert_eq!(hits.len(), 1, "{:?}", d.packages);
        assert_eq!(
            hits[0].dir.canonicalize().unwrap(),
            ws.join("src/real/my_msgs").canonicalize().unwrap()
        );
    }

    /// The same, from the default roots: the workspace and a `package_paths`
    /// entry outside it.
    #[test]
    fn a_duplicate_between_the_workspace_and_package_paths_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        write(&ws.join("src/dup/package.xml"), &pkg_xml("dup", &[]));
        write(
            &tmp.path().join("vendor/dup/package.xml"),
            &pkg_xml("dup", &[]),
        );
        write(
            &ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"../vendor\"]\n",
        );
        let e = discover(&ws, &[]).expect_err("a duplicate is refused");
        assert!(e.contains("package `dup` is in two places"), "{e}");
        assert!(e.contains("nros.toml [workspace] package_paths"), "{e}");
        assert!(e.contains("outside the workspace"), "{e}");
    }

    /// `--allow-overriding <name>` keeps the later root's copy; a pin keeps
    /// the pinned one wherever it sits.
    #[test]
    fn a_duplicate_is_settled_by_a_pin_or_allow_overriding() {
        use cargo_nano_ros::provider_overrides::OverridePolicy;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("a/dup/package.xml"), &pkg_xml("dup", &[]));
        write(&root.join("b/dup/package.xml"), &pkg_xml("dup", &[]));
        let src = sources(root, &["a", "b"]);

        let allow = OverridePolicy::new(root, &Default::default(), &["dup".to_string()]);
        let d = discover_in(root, &src, &[], Some(&allow)).expect("allowed");
        assert_eq!(d.packages.len(), 1);
        assert!(d.packages[0].dir.ends_with("b/dup"), "the later root wins");

        let pin: BTreeMap<String, String> = [("dup".to_string(), "a/dup".to_string())].into();
        let pinned = OverridePolicy::new(root, &pin, &[]);
        let d = discover_in(root, &src, &[], Some(&pinned)).expect("pinned");
        assert_eq!(d.packages.len(), 1);
        assert!(d.packages[0].dir.ends_with("a/dup"), "the pinned one wins");
    }

    /// A path repeated, or inside another, counts once: no duplicate.
    #[test]
    fn overlapping_and_repeated_base_paths_find_each_package_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        selection_workspace(root);
        let d = discover_in(
            root,
            &sources(root, &["src", "src/msgs_pkg", "src", "./src"]),
            &[],
            None,
        )
        .expect("one package each");
        let mut n = names(&d);
        n.sort_unstable();
        assert_eq!(
            n,
            vec![
                "entry",
                "listener_pkg",
                "msgs_pkg",
                "other_pkg",
                "talker_pkg"
            ]
        );
    }

    /// An existing base path with no package warns, and the rest still build.
    #[test]
    fn an_empty_base_path_warns() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        selection_workspace(root);
        std::fs::create_dir_all(root.join("empty")).unwrap();
        let d = discover_in(root, &sources(root, &["src", "empty"]), &[], None)
            .expect("an empty root is not an error");
        assert!(
            d.warnings
                .iter()
                .any(|w| w.contains("holds no package") && w.contains("`empty`")),
            "{:?}",
            d.warnings
        );
        assert_eq!(d.packages.len(), 5);
    }

    /// `select` never picks between two same-named packages a hand-built
    /// `Discovered` holds: the old map kept whichever it met last.
    #[test]
    fn select_refuses_a_duplicate_rather_than_keeping_the_last() {
        let tmp = tempfile::tempdir().unwrap();
        let mut d = selection_workspace(tmp.path());
        let mut twin = d
            .packages
            .iter()
            .find(|p| p.name == "other_pkg")
            .unwrap()
            .clone();
        twin.dir = tmp.path().join("elsewhere");
        d.packages.push(twin);
        let e = select(&d, &sel(&["other_pkg"], &[])).expect_err("duplicate");
        assert!(e.contains("is in two places"), "{e}");
        // A selection that never names it is not ambiguous.
        select(&d, &sel(&["msgs_pkg"], &[])).expect("unrelated selection");
    }

    /// Two copies inside ONE root are refused exactly like two copies in two
    /// roots (colcon's rule), and an ignore marker on one copy settles it.
    #[test]
    fn a_duplicate_inside_one_root_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("zephyr/package.xml"), &pkg_xml("port", &[]));
        write(&root.join("freertos/package.xml"), &pkg_xml("port", &[]));
        write(
            &root.join("src/lib_pkg/package.xml"),
            &pkg_xml("lib_pkg", &[]),
        );
        let e = discover(root, &[]).expect_err("one root: still a duplicate");
        assert!(e.contains("package `port` is in two places"), "{e}");
        assert!(
            e.contains("COLCON_IGNORE"),
            "the error names the marker fix: {e}"
        );
        assert!(e.contains("zephyr") && e.contains("freertos"), "{e}");

        write(&root.join("freertos/COLCON_IGNORE"), "");
        let d = discover(root, &[]).expect("the marker settles it");
        let ports: Vec<_> = d.packages.iter().filter(|p| p.name == "port").collect();
        assert_eq!(ports.len(), 1, "{:?}", d.packages);
        assert!(ports[0].dir.ends_with("zephyr"), "{:?}", ports[0].dir);
    }

    // ---- phase-527 W2 — the host build role (RFC-0119 D3) ----------------

    /// `entry` depends on a runner package, as the image edge makes it.
    fn host_workspace(root: &Path) -> Discovered {
        write(
            &root.join("src/entry/package.xml"),
            &pkg_xml("entry", &["talker_pkg", "acme_runner"]),
        );
        write(
            &root.join("src/talker_pkg/package.xml"),
            &pkg_xml("talker_pkg", &[]),
        );
        write(
            &root.join("src/acme_runner/package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>acme_runner</name>\
             <version>0.0.0</version><description>t</description>\
             <maintainer email=\"a@b.c\">m</maintainer><license>Apache-2.0</license>\
             <export><build_type>nros_cargo</build_type>\
             <nano_ros_provides kind=\"runner\" name=\"acme\"/></export></package>\n",
        );
        discover(root, &[]).expect("discovers")
    }

    #[test]
    fn a_runner_package_is_classified_host_and_left_out_of_an_image_root() {
        let tmp = tempfile::tempdir().unwrap();
        let d = host_workspace(tmp.path());
        let hosts: Vec<&str> = d.host_packages().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(hosts, vec!["acme_runner"]);
        let target = d.without_host();
        let mut n = names(&target);
        n.sort_unstable();
        assert_eq!(n, vec!["entry", "talker_pkg"]);
        assert!(target.host.is_empty());
    }

    #[test]
    fn up_to_reaches_a_host_dependency_and_select_may_leave_it_out() {
        let tmp = tempfile::tempdir().unwrap();
        let d = host_workspace(tmp.path());
        let got = select(&d, &sel(&[], &["entry"])).expect("selects");
        assert!(
            got.host.values().count() == 1,
            "the runner is in the closure"
        );
        // Leaving the host tool out cannot break the merged root, so the
        // closure check does not ask for it.
        let got = select(&d, &sel(&["entry", "talker_pkg"], &[])).expect("closed without it");
        assert!(got.host.is_empty());
        let mut n = names(&got);
        n.sort_unstable();
        assert_eq!(n, vec!["entry", "talker_pkg"]);
    }
}
