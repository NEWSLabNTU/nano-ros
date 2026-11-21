//! Phase 212.N.10 — workspace pkg-index + `$(find <pkg>)` resolver.
//!
//! Language-agnostic build-time mechanism shared by the Rust proc-macro
//! family (`nros::main!`, `nros::launch!`) and the future C++ cmake fn
//! `nros_entry(...)`. Per design-doc §11.4:
//!
//! 1. **Workspace root detection** — walk up from a starting dir
//!    (`CARGO_MANIFEST_DIR` / `CMAKE_SOURCE_DIR`) looking for, in
//!    order:
//!    1. `NROS_WORKSPACE_ROOT` env var (explicit override).
//!    2. `.colcon_workspace` marker.
//!    3. `Cargo.toml` containing `[workspace]`.
//!    4. `.git/` (last-resort fallback).
//! 2. **Pkg-index build** — recurse from workspace root, collect every
//!    `package.xml`. Pkg name = `<name>` element; pkg dir = parent dir.
//! 3. **Cache** — emit `$OUT_DIR/.nros-pkg-index.json` keyed on combined
//!    `package.xml` mtimes (build-script callers only; CLI callers
//!    skip when `$OUT_DIR` is unset).
//!
//! The substitution resolver (`resolve_find_substitution`) feeds the
//! N.11 launch.xml parser's `$(find <pkg>)/path/rest` substitution.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    time::SystemTime,
};

// issue 0521 — `WrapErr`, not `Context`. `Context::with_context` on a
// `Result` is eyre's ANYHOW-COMPAT surface (`ContextCompat`), which is
// feature-gated: this crate compiled only because a sibling in the CLI
// workspace turned that feature on. In the metadata harness's smaller
// graph nothing does, and every call site failed with `no method named
// `with_context``. `wrap_err_with` is eyre's native spelling and needs no
// feature, so it cannot depend on who else is in the build.
use eyre::{Result, WrapErr, bail, eyre};
use quick_xml::{events::Event, reader::Reader};
use serde::{Deserialize, Serialize};

pub mod xml;
use walkdir::WalkDir;

/// Workspace-root markers consulted by [`detect_workspace_root`]. The
/// `NROS_WORKSPACE_ROOT` env var short-circuits the walk entirely.
///
/// `pub` for the provider scan (phase-581 W16): a directory below a scan root
/// that holds it is ANOTHER workspace, so the scan does not descend into it.
pub const COLCON_WORKSPACE_MARKER: &str = ".colcon_workspace";

/// Marker files that exclude a directory's subtree from every nano-ros walk,
/// honoured as colcon and ament spell them plus our own. A user who already
/// knows `COLCON_IGNORE` should not have to learn a second spelling to get the
/// same effect.
///
/// This is the ONE spelling of the list. Every walk that discovers packages,
/// launch trees, boards or crates asks [`is_ignored_dir`]; a walk that spells
/// its own list drifts from this one, which is how `nros configure` came to
/// honour no marker at all while the provider scan honoured four.
// issue 0809 — `.nros-ignore` is the spelling that EXISTS. `NROS_IGNORE` was
// the provider walk's guess at nano-ros's marker; issue 0621 then established
// `.nros-ignore` here and did not sweep the other walks. Both spellings are
// accepted rather than one replaced: `NROS_IGNORE` may exist in a consumer
// tree that predates 0621, and silently dropping support would be the same
// defect pointed the other way.
pub const IGNORE_MARKERS: &[&str] = &[
    "COLCON_IGNORE",
    "AMENT_IGNORE",
    "NROS_IGNORE",
    ".nros-ignore",
];

/// Does `dir` carry a marker opting its subtree out of discovery?
///
/// The caller decides whether a ROOT may opt itself out: a root the user named
/// explicitly is a root they meant, so the walks ask this below the root only.
#[must_use]
pub fn is_ignored_dir(dir: &Path) -> bool {
    IGNORE_MARKERS.iter().any(|m| dir.join(m).exists())
}

/// Directory names skipped during the recursive `package.xml` walk —
/// build / cache artefacts and source-control internals.
const SKIP_DIRS: &[&str] = &[
    "target",
    "build",
    ".git",
    ".cargo",
    "node_modules",
    "__pycache__",
    // Agent worktrees. `.claude/worktrees/<name>/` holds a FULL checkout of
    // this repository, so walking into one finds every package a second time
    // and the index refuses the duplicate:
    //
    //   nros::main!: build_pkg_index: duplicate pkg name `native_talker` in
    //   workspace `/…/nano-ros`: `/…/.claude/worktrees/agent-…/examples/linux/
    //   rust/custom-transport-listener` and `…/custom-transport-talker`
    //
    // That broke a zephyr fixture build in the MAIN checkout because a
    // DIFFERENT session happened to have a worktree open. Parallel agent
    // sessions are normal here — CLAUDE.md's multi-session practices exist for
    // them, and `.claude/worktrees/` is where the tooling puts them — so one
    // session must not break another's build by merely existing. Skipping
    // `.claude` rather than `worktrees`: the whole directory is tooling state,
    // never source.
    ".claude",
];

/// In-memory pkg-name → pkg-source-dir index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkgIndex {
    workspace_root: PathBuf,
    pkgs: BTreeMap<String, PathBuf>,
}

impl PkgIndex {
    /// Workspace root the index was built from.
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// Look up a package directory by name. Errors with a diagnostic
    /// listing the known packages when `name` is unknown — keeps the
    /// "did you mean" surface within reach of higher-level callers.
    pub fn resolve_pkg(&self, name: &str) -> Result<&Path> {
        match self.pkgs.get(name) {
            Some(dir) => Ok(dir.as_path()),
            None => {
                let mut known: Vec<&str> = self.pkgs.keys().map(String::as_str).collect();
                known.sort_unstable();
                bail!(
                    "pkg `{name}` not found in workspace `{}`. Known pkgs: [{}]",
                    self.workspace_root.display(),
                    known.join(", "),
                )
            }
        }
    }

    /// Parse a `$(find <pkg>)/optional/rest/of/path` expression and
    /// return the absolute resolved path as a String. Errors when the
    /// expression does not begin with `$(find <pkg>)` or when `<pkg>`
    /// is unknown.
    ///
    /// Whitespace inside `$(find … )` is tolerated (leading + trailing
    /// trimmed). The trailing `/rest` may be absent.
    pub fn resolve_find_substitution(&self, expr: &str) -> Result<String> {
        let trimmed = expr.trim_start();
        let rest = trimmed
            .strip_prefix("$(find")
            .ok_or_else(|| eyre!("expected `$(find <pkg>)` prefix, got: {expr:?}"))?;
        let after_find = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t'));
        let after_find = match after_find {
            Some(s) => s,
            // Empty `$(find)` w/o a space between `find` and `<pkg>`.
            None => bail!("missing pkg name after `$(find`: {expr:?}"),
        };
        let close = after_find
            .find(')')
            .ok_or_else(|| eyre!("unterminated `$(find …)` substitution: {expr:?}"))?;
        let pkg_name = after_find[..close].trim();
        if pkg_name.is_empty() {
            bail!("empty pkg name inside `$(find )`: {expr:?}");
        }
        let after_close = &after_find[close + 1..];
        let pkg_dir = self.resolve_pkg(pkg_name)?;
        let joined = if after_close.is_empty() {
            pkg_dir.to_path_buf()
        } else {
            // Strip a leading separator so PathBuf::join doesn't treat the
            // rest as absolute.
            let tail = after_close.trim_start_matches('/');
            if tail.is_empty() {
                pkg_dir.to_path_buf()
            } else {
                pkg_dir.join(tail)
            }
        };
        Ok(joined.to_string_lossy().into_owned())
    }

    /// Iterate (pkg-name, pkg-dir) pairs in sorted-by-name order.
    pub fn pkgs(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.pkgs.iter().map(|(k, v)| (k.as_str(), v.as_path()))
    }
}

/// On-disk shape of `$OUT_DIR/.nros-pkg-index.json`. The mtime stamps
/// invalidate the cache as soon as any contributing `package.xml`
/// changes — keyed on the absolute path so multiple workspaces caching
/// into a shared OUT_DIR don't collide.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct CachedIndex {
    workspace_root: PathBuf,
    entries: BTreeMap<String, CachedEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct CachedEntry {
    dir: PathBuf,
    /// Modified time as `(secs, nanos)` since the unix epoch. `0` when
    /// the underlying filesystem doesn't surface a modified time.
    mtime: (u64, u32),
}

/// Build the workspace pkg-index by recursive `package.xml` walk.
///
/// Writes the result to `$OUT_DIR/.nros-pkg-index.json` when `$OUT_DIR`
/// is set (build-script context). CLI callers without `$OUT_DIR`
/// rebuild the index every call — fast enough for hundreds of pkgs.
pub fn build_pkg_index(workspace_root: &Path) -> Result<PkgIndex> {
    let workspace_root = workspace_root
        .canonicalize()
        .wrap_err_with(|| format!("canonicalize workspace root `{}`", workspace_root.display()))?;

    let mut package_xml_paths: Vec<PathBuf> = Vec::new();
    let walker = WalkDir::new(&workspace_root)
        .follow_links(false)
        .into_iter();
    let filter = |entry: &walkdir::DirEntry| -> bool {
        if entry.depth() == 0 {
            return true;
        }
        let file_name = entry.file_name().to_string_lossy();
        if entry.file_type().is_dir() {
            // Skip well-known build / cache / vcs dirs.
            if SKIP_DIRS.iter().any(|name| file_name == *name) {
                return false;
            }
            if file_name.starts_with("build-") {
                return false;
            }
            // A dir carrying any ignore marker is opaque to discovery.
            if is_ignored_dir(entry.path()) {
                return false;
            }
        }
        true
    };

    for entry in walker.filter_entry(filter) {
        let entry = entry
            .wrap_err_with(|| format!("walk workspace root `{}`", workspace_root.display()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        if entry.file_name() == "package.xml" {
            package_xml_paths.push(entry.into_path());
        }
    }
    // Deterministic iteration order so the cache is stable.
    package_xml_paths.sort();

    // Try the OUT_DIR cache first.
    let cache_path = std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .map(|d| d.join(".nros-pkg-index.json"));
    if let Some(cache_path) = cache_path.as_ref()
        && let Some(cached) = load_cache_if_fresh(cache_path, &workspace_root, &package_xml_paths)?
    {
        return Ok(cached);
    }

    // Build fresh.
    let mut pkgs: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut seen_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for pkg_xml in &package_xml_paths {
        let name = read_package_xml_name(pkg_xml)
            .wrap_err_with(|| format!("parse `{}`", pkg_xml.display()))?;
        let dir = pkg_xml
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| workspace_root.clone());
        if !seen_dirs.insert(dir.clone()) {
            // Two `package.xml` in the same dir — shouldn't happen, but
            // be defensive.
            continue;
        }
        if let Some(prev) = pkgs.get(&name) {
            bail!(
                "duplicate pkg name `{name}` in workspace `{}`: `{}` and `{}`",
                workspace_root.display(),
                prev.display(),
                dir.display(),
            );
        }
        pkgs.insert(name, dir);
    }

    let index = PkgIndex {
        workspace_root: workspace_root.clone(),
        pkgs,
    };

    // Persist the cache if we have an OUT_DIR.
    if let Some(cache_path) = cache_path {
        let cached = CachedIndex {
            workspace_root: workspace_root.clone(),
            entries: index
                .pkgs
                .iter()
                .map(|(name, dir)| {
                    let pkg_xml = dir.join("package.xml");
                    let mtime = read_mtime(&pkg_xml).unwrap_or((0, 0));
                    (
                        name.clone(),
                        CachedEntry {
                            dir: dir.clone(),
                            mtime,
                        },
                    )
                })
                .collect(),
        };
        if let Some(parent) = cache_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(&cached).wrap_err("serialise pkg-index cache")?;
        let _ = fs::write(&cache_path, json);
    }

    Ok(index)
}

/// Walk up from `start` looking for a workspace root. Per design-doc §11.4
/// the marker order is:
/// 1. `NROS_WORKSPACE_ROOT` env var.
/// 2. `.colcon_workspace` marker in any ancestor.
/// 3. `Cargo.toml` containing `[workspace]`.
/// 4. a `.git` entry — of either shape: a directory (a main checkout) or a
///    FILE holding `gitdir: …` (a linked worktree or a submodule; issue 1336).
///
/// `COLCON_IGNORE` ancestors do NOT terminate the walk (they merely
/// shadow themselves from discovery — handled inside [`build_pkg_index`]).
pub fn detect_workspace_root(start: &Path) -> Result<PathBuf> {
    if let Some(override_) = std::env::var_os("NROS_WORKSPACE_ROOT") {
        let p = PathBuf::from(override_);
        if !p.exists() {
            bail!(
                "NROS_WORKSPACE_ROOT=`{}` does not exist on disk",
                p.display()
            );
        }
        return p
            .canonicalize()
            .wrap_err_with(|| format!("canonicalize NROS_WORKSPACE_ROOT=`{}`", p.display()));
    }

    let start = if start.is_absolute() {
        start.to_path_buf()
    } else {
        std::env::current_dir()
            .wrap_err_with(|| "read current dir for workspace-root detection")?
            .join(start)
    };
    let start = start.canonicalize().unwrap_or(start);

    // Pass 1: `.colcon_workspace` marker.
    if let Some(root) = walk_ancestors(&start, |dir| dir.join(COLCON_WORKSPACE_MARKER).is_file()) {
        return Ok(root);
    }
    // Pass 2: `Cargo.toml` with `[workspace]`.
    if let Some(root) = walk_ancestors(&start, is_cargo_workspace_root) {
        return Ok(root);
    }
    // Pass 3: a `.git` entry of EITHER shape — issue 1336's sibling.
    //
    // `is_dir()` was wrong for two checkout shapes that are ordinary here: a
    // LINKED WORKTREE's `.git` is a file holding `gitdir: …` (every agent
    // session works in one), and so is a SUBMODULE's (issue 0419 documents
    // that one three crates over). In both, this pass found nothing and the
    // walk continued past the real root — up to whatever ancestor happened to
    // match, or to a `bail!` naming three markers that were all present. Both
    // shapes are a checkout, which is the only question this pass asks, so it
    // asks it with `exists()`.
    if let Some(root) = walk_ancestors(&start, |dir| dir.join(".git").exists()) {
        return Ok(root);
    }
    bail!(
        "no workspace root found above `{}` (looked for $NROS_WORKSPACE_ROOT, \
         {COLCON_WORKSPACE_MARKER}, Cargo.toml [workspace], .git)",
        start.display()
    )
}

fn walk_ancestors(start: &Path, mut pred: impl FnMut(&Path) -> bool) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if pred(dir) {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

fn is_cargo_workspace_root(dir: &Path) -> bool {
    let cargo = dir.join("Cargo.toml");
    if !cargo.is_file() {
        return false;
    }
    let Ok(raw) = fs::read_to_string(&cargo) else {
        return false;
    };
    // Cheap textual sniff: `[workspace]` table header. A full TOML parse
    // would be more robust but adds a dep at the walk-up step; the
    // sniff matches the same heuristic `cargo` itself uses for the
    // "is this a workspace root?" prompt.
    raw.lines().any(|line| {
        let l = line.trim_start();
        l == "[workspace]" || l.starts_with("[workspace.") || l.starts_with("[workspace ]")
    })
}

/// Parse the `<name>` element out of a `package.xml`. The element may
/// nest inside `<package>` (ament convention); we accept any depth so
/// long as a top-level `<name>` text node exists.
pub fn read_package_xml_name(path: &Path) -> Result<String> {
    let file = fs::File::open(path).wrap_err_with(|| format!("open `{}`", path.display()))?;
    let mut reader = Reader::from_reader(BufReader::new(file));

    let mut buf = Vec::new();
    // No `trim_text`: it trims each text PIECE, and since quick-xml 0.38 an
    // entity splits the text into pieces (see `xml::ElementText`).
    let mut text = xml::ElementText::default();
    let mut name: Option<String> = None;
    loop {
        match reader.read_event_into(&mut buf) {
            // `<name>` lives at depth 2: `<package> <name>...</name> </package>`
            // but be lenient — accept the first `<name>` text node at any depth.
            Ok(Event::Start(_)) => text.clear(),
            Ok(Event::Text(e)) => text.text(&e).wrap_err("<name> text")?,
            Ok(Event::GeneralRef(r)) => text.reference(&r).wrap_err("<name> text")?,
            Ok(Event::End(e)) => {
                let t = text.take();
                if name.is_none() && e.local_name().as_ref() == b"name" {
                    name = t;
                }
            }
            Ok(Event::Empty(_)) => {}
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                return Err(eyre!(
                    "XML parse error in `{}` at position {}: {e}",
                    path.display(),
                    reader.error_position()
                ));
            }
        }
        buf.clear();
    }
    name.ok_or_else(|| {
        eyre!(
            "no `<name>` element found in `{}` (expected ament package.xml)",
            path.display()
        )
    })
}

fn read_mtime(path: &Path) -> Option<(u64, u32)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    let dur = mtime.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some((dur.as_secs(), dur.subsec_nanos()))
}

fn load_cache_if_fresh(
    cache_path: &Path,
    workspace_root: &Path,
    package_xml_paths: &[PathBuf],
) -> Result<Option<PkgIndex>> {
    let raw = match fs::read_to_string(cache_path) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let cached: CachedIndex = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if cached.workspace_root != workspace_root {
        return Ok(None);
    }
    if cached.entries.len() != package_xml_paths.len() {
        return Ok(None);
    }
    // Every cached entry's dir must still host a package.xml whose
    // mtime matches.
    for entry in cached.entries.values() {
        let pkg_xml = entry.dir.join("package.xml");
        let Some(mtime) = read_mtime(&pkg_xml) else {
            return Ok(None);
        };
        if mtime != entry.mtime {
            return Ok(None);
        }
    }
    let pkgs = cached
        .entries
        .into_iter()
        .map(|(name, entry)| (name, entry.dir))
        .collect();
    Ok(Some(PkgIndex {
        workspace_root: workspace_root.to_path_buf(),
        pkgs,
    }))
}

#[cfg(test)]
mod worktree_tests {
    use super::*;

    fn pkg_xml(name: &str) -> String {
        format!("<package format=\"3\"><name>{name}</name></package>")
    }

    /// A unique scratch dir. `std::env::temp_dir()` rather than `tempfile`:
    /// this crate has no dev-dependencies, and adding one to assert a
    /// directory-skip rule would move `Cargo.lock` — a promise about what
    /// everyone else's build resolves — for a test helper.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "nros-pkg-index-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An agent worktree nested in the repo must not be walked.
    ///
    /// See the note on `.claude` in [`SKIP_DIRS`]: a worktree holds a full
    /// checkout, so walking one finds every package twice and the index
    /// refuses the duplicate.
    #[test]
    fn an_agent_worktree_is_not_walked() {
        let tmp = Scratch::new("worktree");
        let root = tmp.0.as_path();

        let real = root.join("examples/talker");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("package.xml"), pkg_xml("native_talker")).unwrap();

        // The same package name, inside another session's worktree.
        let shadow = root.join(".claude/worktrees/agent-abc/examples/talker");
        std::fs::create_dir_all(&shadow).unwrap();
        std::fs::write(shadow.join("package.xml"), pkg_xml("native_talker")).unwrap();

        let idx = build_pkg_index(root).expect("the worktree copy must not collide");
        assert_eq!(idx.resolve_pkg("native_talker").unwrap(), real);
    }

    /// Every marker in [`IGNORE_MARKERS`] hides a package from the index. This
    /// walk honoured two of the four until the list got one home, so a
    /// package under `AMENT_IGNORE` was indexed here and skipped by colcon.
    #[test]
    fn every_ignore_marker_hides_a_package() {
        for marker in IGNORE_MARKERS {
            let tmp = Scratch::new("ignore");
            let root = tmp.0.as_path();
            let kept = root.join("src/kept");
            let hidden = root.join("src/hidden");
            for (dir, name) in [(&kept, "kept"), (&hidden, "hidden")] {
                std::fs::create_dir_all(dir).unwrap();
                std::fs::write(dir.join("package.xml"), pkg_xml(name)).unwrap();
            }
            std::fs::write(hidden.join(marker), "").unwrap();
            let idx = build_pkg_index(root).unwrap();
            assert_eq!(idx.resolve_pkg("kept").unwrap(), kept, "{marker}");
            assert!(
                idx.resolve_pkg("hidden").is_err(),
                "{marker} did not hide the package"
            );
        }
    }
}
