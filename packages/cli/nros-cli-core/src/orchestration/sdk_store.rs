//! Phase 187.3 — the install store, provenance, lockfile, and fetch/source-build
//! engine behind `nros setup`.
//!
//! A tool always lands at the same versioned prefix
//! `$NROS_HOME/sdk/<tool>/<version>/`, whether fetched (prebuilt `dist`) or
//! source-built — downstream resolves the prefix, provenance-agnostic
//! (`.nros-provenance` records which). The store is shared across workspaces;
//! `nros-sdk.lock` pins what's installed. See
//! `docs/design/0014-nros-setup-toolchain-management.md`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use eyre::{Result, WrapErr, bail, eyre};
use serde::{Deserialize, Serialize};

use crate::file_lock::lock_exclusive;

use super::sdk_index::{
    SourceLocation, SourcePackage, SourceProvision, ToolPackage, ToolSourceExtra,
};

/// The lockfile name (written in cwd by `nros setup` / auto-setup — pins the
/// installed toolset for the workspace it's run in). Single source for the name.
pub const LOCK_FILE: &str = "nros-sdk.lock";

/// The shared SDK store root: `<store>/sdk` — `$NROS_HOME/sdk`, else
/// `~/.nros/sdk`, else `./.nros/sdk`.
///
/// phase-440 W6: the resolution itself moved to [`super::store::root`], the ONE
/// spelling of "where is the store" (RFC-0095 D2), which also honours
/// `$NROS_HOME`. This stays the name every existing consumer calls; it is now
/// `sdk/` under that root rather than a second copy of the same three arms.
pub fn store_root() -> PathBuf {
    super::store::root().join("sdk")
}

/// The versioned install prefix for a tool — identical for prebuilt + source.
pub fn tool_prefix(root: &Path, tool: &str, version: &str) -> PathBuf {
    root.join(tool).join(version)
}

/// The pinned install prefix for a tool — phase-365 W1, the ONE constructor.
///
/// nano-ros decides where a provisioned tool goes: `nros setup` writes
/// `<store>/<tool>/<version>` because the index named that version. The layout
/// is our own OUTPUT, not a fact about the environment, so a consumer must
/// CONSTRUCT the path from the same two inputs that produced it rather than
/// search the store for it.
///
/// A search can return something we did not install (the legacy unversioned
/// `corrosion/{lib,share}` prefix), something a DIFFERENT project installed (a
/// newer version, since the store is shared and the pin is per-project), or
/// nothing — three wrong answers to a question with a known right one. Measured
/// on 2026-08-16 in a tree pinning `corrosion 0.6.1-nros1`: 155 resolutions of
/// 0.5.1 against 28 of 0.6.1, with the search's own ordering verified correct
/// (issue 0625).
///
/// This is the same rule CLAUDE.md already states one layer up for SystemModels
/// — locate through `nros_orchestration_ir::model_location`, never a
/// hand-derived path.
///
/// Returns `None` when the index has no such tool; the caller reports it with
/// the provisioning command, and must NEVER substitute another version.
/// Where a `[source.*]` with `location = "store"` is provisioned —
/// `$NROS_HOME/sources/<name>/<version>[+<sha8>]` (phase-440, RFC-0095 D1/D2;
/// the sha for a submodule row, RFC-0103 D5).
///
/// DERIVED, never authored: the same reason [`tool_dir`] derives rather than
/// reading a path out of the index. An authored store path is a second spelling
/// of a location the store already knows, and two spellings of one location is
/// how the tool prefix ended up with a legacy flat shape nobody meant (issue
/// 0628).
///
/// Returns `None` for a source the index does not have, or one whose
/// `location` is `workspace` — the caller then wants the workspace-relative
/// `dest`, and asking here would silently invent a store path for a source that
/// does not live in the store.
pub fn source_dir(index: &super::sdk_index::SdkIndex, source: &str) -> Option<PathBuf> {
    let src = index.source.get(source)?;
    if src.location != SourceLocation::Store {
        return None;
    }
    source_dir_of(source, src, Path::new(""))
}

/// Issue #6532 — where a `[source.*]`'s [`SourcePackage::archives`] live:
/// `$NROS_HOME/source-archives/<name>/<ref>/`. CONSTRUCTED from the pin, never
/// enumerated (the store is shared between checkouts, issue 1546), so two
/// checkouts at different kernel pins read their own set. `None` when the row
/// declares no archive, or names no ref to key it by.
pub fn source_archives_dir(name: &str, src: &SourcePackage) -> Option<PathBuf> {
    if src.archives.is_empty() {
        return None;
    }
    let key = src.git_ref.as_deref()?;
    Some(
        super::store::root()
            .join("source-archives")
            .join(name)
            .join(key),
    )
}

/// The first archive of `src` that is missing from `dir` or whose bytes do not
/// match its pin, with why. `None` when every archive is present and verified.
pub fn source_archives_problem(dir: &Path, src: &SourcePackage) -> Option<String> {
    for a in &src.archives {
        let p = dir.join(&a.name);
        if !p.is_file() {
            return Some(format!("{} is missing", p.display()));
        }
        if let Err(e) = verify_sha256(&p, &a.sha256) {
            return Some(format!("{}: {e:#}", p.display()));
        }
    }
    None
}

/// Fetch every archive `src` declares into [`source_archives_dir`], each
/// verified against its sha256 before it is moved into place, so a failed or
/// altered download never lands under its final name. An archive already
/// present and verified is kept. Returns the directory, or `None` when the row
/// declares none.
pub fn provision_source_archives(
    name: &str,
    src: &SourcePackage,
    dry_run: bool,
) -> Result<Option<PathBuf>> {
    let Some(dir) = source_archives_dir(name, src) else {
        return Ok(None);
    };
    if dry_run {
        return Ok(Some(dir));
    }
    provision_archives_into(&dir, name, src)?;
    Ok(Some(dir))
}

/// [`provision_source_archives`]'s work, into `dir` (a test passes its own).
fn provision_archives_into(dir: &Path, name: &str, src: &SourcePackage) -> Result<()> {
    std::fs::create_dir_all(dir).wrap_err_with(|| format!("create {}", dir.display()))?;
    for a in &src.archives {
        let dest = dir.join(&a.name);
        if dest.is_file() && verify_sha256(&dest, &a.sha256).is_ok() {
            continue;
        }
        let part = dir.join(format!("{}.download", a.name));
        download(&a.url, &part).wrap_err_with(|| format!("{name}: download {}", a.url))?;
        if let Err(e) = verify_sha256(&part, &a.sha256) {
            let _ = std::fs::remove_file(&part);
            return Err(e.wrap_err(format!("{name}: {} does not match its pin", a.url)));
        }
        std::fs::rename(&part, &dest).wrap_err_with(|| format!("place {}", dest.display()))?;
    }
    Ok(())
}

/// `[source.<name>]` as the location ladder reads it — the ONE conversion, so
/// the store path `nros setup` writes and the one every build reads
/// (`nros_build_paths::locate::store_path`) cannot be derived twice.
pub fn locate_row(name: &str, s: &SourcePackage) -> nros_build_paths::locate::Row {
    nros_build_paths::locate::Row {
        name: name.to_string(),
        version: s.version.clone(),
        env: s.env.clone(),
        dest: s.dest.clone(),
        in_store: s.location == SourceLocation::Store,
        git_ref: s.git_ref.clone(),
        submodule: s.submodule.is_some(),
        builds_in_place: s.builds_in_place,
        provided: false,
        interop: s.interop.clone(),
    }
}

/// The directory a `[source.*]` is provisioned into — phase-440, RFC-0095
/// D1/D2. ONE derivation, so "where is it?" has one answer for the installer,
/// the presence probe and `nros sdk-path --source`.
///
/// It lives HERE, beside the store root it derives from, because the INSTALLER
/// is in this file and was the one consumer that never called it — the sentence
/// above was true of two of its three consumers (issue 1276). Moved rather than
/// called across the layer: `orchestration` reaching up into `cmd` for a path
/// derivation is how the third consumer gets missed again.
///
/// `location = "store"` derives `$NROS_HOME/sources/<name>/<version>` from the
/// index rather than reading a path out of it; `workspace` (the default) keeps
/// the historical workspace-relative `dest`, so every existing entry means what
/// it meant.
pub fn source_dir_of(
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
) -> Option<std::path::PathBuf> {
    match src.location {
        // The STORE root, not the SDK root: `sources/` is a sibling of `sdk/`,
        // `workspaces/` and `bin/` (RFC-0095 D2). The key is the ladder's
        // (`<version>`, or `<version>+<sha8>` for a submodule row, RFC-0103 D5).
        SourceLocation::Store => Some(nros_build_paths::locate::store_path(
            &locate_row(name, src),
            &super::store::root(),
        )),
        SourceLocation::Workspace => src.dest.as_deref().map(|d| workspace.join(d)),
    }
}

pub fn tool_dir(index: &super::sdk_index::SdkIndex, tool: &str) -> Option<PathBuf> {
    let entry = index.tool.get(tool)?;
    // issue 1259 — the ROOT, not the bare prefix. For every dist repackaged into
    // the mirror shape these are the same directory. Where they differ, a
    // consumer that got the prefix had to know the tarball's own top-level
    // directory to use the answer, and `scripts/lib/zephyr-sdk.sh` hand-appended
    // `zephyr-sdk-<version>` for exactly that reason — a second spelling of the
    // pin, in a shell script, one bump away from being wrong.
    Some(entry.root_of(&tool_prefix(&store_root(), tool, &entry.version)))
}

/// Where the installer WRITES — the bare prefix, before any `subdir`.
///
/// [`tool_dir`] answers the consumer's question ("where is the tool") and this
/// one the store's ("what does `nros setup` create, and what does `store gc`
/// reclaim"). They coincide for every tool that declares no `subdir`; keeping
/// them separate is what lets the gc entry stay the whole versioned directory
/// while `sdk-path` narrows to the usable root.
pub fn tool_install_prefix(index: &super::sdk_index::SdkIndex, tool: &str) -> Option<PathBuf> {
    let version = &index.tool.get(tool)?.version;
    Some(tool_prefix(&store_root(), tool, version))
}

/// The pinned prefix if it exists, else the LEGACY FLAT prefix if that does —
/// issue 0628.
///
/// [`tool_dir`] answers "where does this tool go", which is the right question
/// for an installer and the wrong one for a consumer, because two provisioning
/// paths have historically written two shapes:
///
/// ```text
/// nros setup --tool corrosion       ->  <store>/<tool>/<version>/   (versioned)
/// just workspace install-corrosion  ->  <store>/<tool>/             (flat, legacy)
/// ```
///
/// `install-corrosion` now resolves through `nros sdk-path` and writes the
/// versioned shape, so flat is only ever residue on a host provisioned before
/// that. But residue is what people HAVE: phase-365 replaced a newest-first
/// prefix SEARCH with a single constructed path, and on a flat-only host the
/// constructed path does not exist, `find_package` is never called, and the
/// configure silently fetches Corrosion from the network while advising you to
/// install the copy you already have.
///
/// This stays construction, not search — the phase-365 thesis is intact. It
/// builds TWO candidates from the same two inputs and takes the first that
/// resolves; it never enumerates the store, so it cannot return a version
/// nobody pinned (issue 0500) nor a sibling project's install.
///
/// Returns `None` when neither resolves, so a caller can say which paths it
/// looked at rather than reporting "not installed".
pub fn tool_dir_usable(index: &super::sdk_index::SdkIndex, tool: &str) -> Option<PathBuf> {
    tool_dir_candidates(index, tool)
        .into_iter()
        .find(|cand| cand.is_dir())
}

/// The candidates [`tool_dir_usable`] tries, in order — exposed so an error
/// message can NAME them. "Installed where I did not look" and "not installed"
/// are different problems and used to print the same line.
pub fn tool_dir_candidates(index: &super::sdk_index::SdkIndex, tool: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(versioned) = tool_dir(index, tool) {
        out.push(versioned);
    }
    // The flat prefix is only meaningful when something was installed INTO it.
    // `<store>/<tool>` always exists once any version was installed under it, so
    // requiring an install marker is what keeps a versioned-only store from
    // resolving to its own parent — which would hand `find_package` a directory
    // holding `0.6.1-nros1/` and nothing it can use.
    let flat = store_root().join(tool);
    if flat.join(".installed-version").is_file() || flat.join(".nros-provenance").is_file() {
        out.push(flat);
    }
    out
}

/// The user-facing bin dir: `$NROS_HOME/bin`, else `~/.nros/bin`, else
/// `./.nros/bin` — the sibling of [`store_root`], resolved the same way.
///
/// This is the ONE directory a user puts on PATH. The store itself never is:
/// `activate.sh` only adds a store `bin/` for the tools named in
/// `scripts/sdk-path-tools.txt`, which exists for binaries something we do not
/// control invokes by bare name.
pub fn front_dir() -> PathBuf {
    super::store::root().join("bin")
}

/// Order two store version strings — digit runs numerically, the rest as text.
///
/// `sort -Vr` is what the store's other consumers use and it is not usable
/// here. Issue 0625: a flat `corrosion/` prefix put `lib/` and `share/` where
/// versions go, and a pure-alpha name sorts AHEAD of numeric ones under `-V`,
/// so `lib` won 155 of 183 resolutions in a single configure. The filter in
/// [`installed_versions`] is the real defence; this is the second one, and it
/// also gets `nros1` vs `nros10` right, which a plain string compare does not.
fn version_key(v: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut rest = v;
    while !rest.is_empty() {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        rest = &rest[digits.len()..];
        let text: String = rest.chars().take_while(|c| !c.is_ascii_digit()).collect();
        rest = &rest[text.len()..];
        out.push((digits.parse::<u64>().unwrap_or(0), text));
    }
    out
}

/// Every version of `tool` actually installed under `root`, newest LAST.
///
/// "Installed" means the directory carries a provenance marker — the file
/// [`execute`] writes on success. That is what keeps a partial unpack, a
/// legacy flat prefix's `lib/`, and a directory somebody created by hand out
/// of the answer. A name that does not begin with a digit is skipped for the
/// same reason: a version starts with a number, and the alternative is issue
/// 0625 again.
///
/// This ENUMERATES the store, which the pinned-resolution path is forbidden to
/// do (`tool_dir`, phase-365). The two are asking different questions: that one
/// means "where does the version I pinned live" and has one right answer to
/// construct; this one means "what is the newest thing here", which nothing but
/// the store knows.
pub fn installed_versions(root: &Path, tool: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let Ok(entries) = std::fs::read_dir(root.join(tool)) else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // A nightly toolchain (`nightly-YYYY-MM-DD[.N]`, RFC-0148 D1) is a real
        // install with a non-numeric name; which channel's version is the
        // default is decided by `default_version`, never by this sort.
        if !name.starts_with(|c: char| c.is_ascii_digit())
            && !name.starts_with(nros_launcher::channel::NIGHTLY_PREFIX)
        {
            continue;
        }
        if Provenance::read(&entry.path()).is_none() {
            continue;
        }
        found.push(name);
    }
    // `sort_by_key`, not `sort_by`: rust-1.97's `clippy::unnecessary_sort_by`
    // is `-D warnings` here, and the key is owned so the borrow the lint
    // usually trips on does not arise. Unrelated to what this function
    // decides — the ORDER is identical.
    found.sort_by_key(|v| version_key(v));
    found
}

/// The newest installed STABLE version of `tool`, if any. A nightly never
/// counts here (RFC-0148 D5); [`front_newest_into`] asks the recorded channel.
pub fn newest_installed(root: &Path, tool: &str) -> Option<String> {
    nros_launcher::channel::default_version(
        &installed_versions(root, tool),
        nros_launcher::channel::Channel::Stable,
    )
}

/// Is `name` present at the version its `[tool.*]` row pins, in the store at
/// `root`?
///
/// The ONE answer `nros setup --check` and `nros doctor` both give (issue
/// 2716). The pinned prefix existing is the answer; a legacy flat prefix whose
/// `.installed-version` stamp names the row's `upstream` also counts, because
/// that is what `just workspace install-corrosion` used to write (issue 0628).
pub fn pin_present(root: &Path, name: &str, tool: &ToolPackage) -> bool {
    if tool_prefix(root, name, &tool.version).is_dir() {
        return true;
    }
    let stamped = std::fs::read_to_string(root.join(name).join(".installed-version"))
        .ok()
        .map(|v| v.trim().to_string());
    matches!(
        (stamped.as_deref(), tool.upstream.as_deref()),
        (Some(found), Some(want)) if found == want
    )
}

/// How one `[tool.*]` row stands against the store -- issue 2716.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolDrift {
    /// The pinned version is installed.
    Ok,
    /// The pin is not installed and OTHER versions are: whatever runs this
    /// tool runs one of those, silently, whether or not the row is required.
    Stale { have: Vec<String> },
    /// Nothing is installed and the tool is required.
    MissingRequired,
    /// Nothing is installed and the tool is opt-in: a choice, not a gap.
    AbsentOptIn,
}

/// One `[tool.*]` row against the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDriftRow {
    pub name: String,
    /// The pinned version.
    pub want: String,
    pub state: ToolDrift,
    /// Versions installed BESIDE a present pin. Information only: nothing
    /// resolves them while the pin is there, and nothing deletes them (the
    /// store accumulates on purpose, issue 0500).
    pub superseded: Vec<String>,
}

/// The whole store against the whole index -- issue 2716.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SdkDrift {
    /// One per `[tool.*]` row, in index order.
    pub rows: Vec<ToolDriftRow>,
    /// Directories under the store root that no `[tool.*]` row names but a
    /// `[retired.*]` row does: `(name, since, reason)`, by name.
    pub retired: Vec<(String, String, String)>,
    /// Directories under the store root that neither table names: provisioned
    /// by something other than the index, or retired without a row.
    pub unknown: Vec<String>,
}

/// Compare every `[tool.*]` pin with what the store at `root` holds.
///
/// `also_required` names tools that count as required for this question even
/// where their row says `opt-in` -- the packages of a `[board.*]` the caller
/// was asked about. Read-only: it lists the store and reads provenance
/// markers, and never writes, provisions or deletes.
pub fn sdk_drift(
    index: &super::sdk_index::SdkIndex,
    root: &Path,
    also_required: &[&str],
) -> SdkDrift {
    use super::sdk_index::ToolNeed;

    let mut rows = Vec::new();
    for (name, tool) in &index.tool {
        let present = pin_present(root, name, tool);
        let others: Vec<String> = installed_versions(root, name)
            .into_iter()
            .filter(|v| *v != tool.version)
            .collect();
        let required =
            tool.need == Some(ToolNeed::Required) || also_required.contains(&name.as_str());
        let (state, superseded) = if present {
            (ToolDrift::Ok, others)
        } else if !others.is_empty() {
            (ToolDrift::Stale { have: others }, Vec::new())
        } else if required {
            (ToolDrift::MissingRequired, Vec::new())
        } else {
            (ToolDrift::AbsentOptIn, Vec::new())
        };
        rows.push(ToolDriftRow {
            name: name.clone(),
            want: tool.version.clone(),
            state,
            superseded,
        });
    }
    let mut unindexed: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !index.tool.contains_key(n))
        .collect();
    unindexed.sort();
    let (mut retired, mut unknown) = (Vec::new(), Vec::new());
    for name in unindexed {
        match index.retired.get(&name) {
            Some(r) => retired.push((name, r.since.clone(), r.reason.clone())),
            None => unknown.push(name),
        }
    }
    SdkDrift {
        rows,
        retired,
        unknown,
    }
}

/// Point `<front_dir>/<name>` at the NEWEST installed version of `tool`, for
/// each `bin/<name>` the index's `front` list names. Returns what was linked.
///
/// Versions accumulate — nothing prunes the store (issue 0500) — and the user
/// is promised exactly one command: `nros` is whichever version is newest, not
/// whichever was installed last. So this recomputes from the store rather than
/// linking the prefix it was just handed; installing an older version on
/// purpose must not silently downgrade the command.
///
/// A symlink, not a copy: the store is the single artifact and `readlink -f`
/// then answers "which version am I running" without a provenance lookup.
pub fn front_newest(
    root: &Path,
    tool: &str,
    front: &[String],
    subdir: Option<&str>,
) -> Result<Vec<PathBuf>> {
    front_newest_into(root, &front_dir(), tool, front, subdir)
}

/// [`front_newest`] with the destination passed in.
///
/// The public wrapper reads `$NROS_HOME`; this takes both directories as
/// parameters so the decision is a pure function of them and its tests need no
/// `set_var` — a process-global that leaks between parallel tests (issue 1101),
/// and the same refactor phase-431 W1 made for the workspace guard.
pub fn front_newest_into(
    root: &Path,
    dir: &Path,
    tool: &str,
    front: &[String],
    subdir: Option<&str>,
) -> Result<Vec<PathBuf>> {
    if front.is_empty() {
        return Ok(Vec::new());
    }
    // `nros` itself follows the recorded channel (RFC-0148 D1): on `nightly`
    // the newest nightly is fronted, otherwise the newest release. `root` is
    // `<store>/sdk`, so the channel file is beside it. Every other tool has
    // only releases.
    let channel = if tool == "nros" {
        nros_launcher::channel::read_install_channel(root.parent().unwrap_or(root))?
    } else {
        nros_launcher::channel::Channel::Stable
    };
    let Some(version) =
        nros_launcher::channel::default_version(&installed_versions(root, tool), channel)
    else {
        return Ok(Vec::new());
    };
    // issue 1259 — a `front` entry is prefix-relative in the same sense a
    // `smoke` argv is, so it resolves against the tool ROOT. The version here is
    // the NEWEST INSTALLED one, not the pinned one, which is why this cannot go
    // through `ToolPackage::root_of`: substituting the pin into a path under a
    // different version's prefix would name a directory that is never there.
    let prefix = super::sdk_index::tool_root(&tool_prefix(root, tool, &version), subdir, &version);
    std::fs::create_dir_all(dir).wrap_err_with(|| format!("create {}", dir.display()))?;
    let mut linked = Vec::new();
    for rel in front {
        let target = prefix.join(rel);
        if !target.is_file() {
            bail!(
                "{tool} {version} declares `front = [\"{rel}\"]` in the index, but \
                 {} does not exist. The install is incomplete, or the index names \
                 the wrong path.",
                target.display()
            );
        }
        let Some(name) = Path::new(rel).file_name() else {
            bail!("{tool}: `front` entry {rel:?} has no file name");
        };
        let link = dir.join(name);
        // Replace rather than fail: this runs on every install, and the whole
        // point is that the link MOVES to the newest version.
        match std::fs::symlink_metadata(&link) {
            Ok(_) => {
                std::fs::remove_file(&link)
                    .wrap_err_with(|| format!("replace {}", link.display()))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).wrap_err_with(|| format!("stat {}", link.display()));
            }
        }
        std::os::unix::fs::symlink(&target, &link)
            .wrap_err_with(|| format!("link {} -> {}", link.display(), target.display()))?;
        linked.push(link);
    }
    Ok(linked)
}

/// How a tool was installed; persisted to `<prefix>/.nros-provenance`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProvenanceKind {
    Prebuilt,
    Source,
    /// A `[source.*]` tree materialised by `git archive` (RFC-0103 D5).
    Archive,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub kind: ProvenanceKind,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// issue 1259 — the `[tool.*.post_install]` command that COMPLETED here.
    ///
    /// The marker's job is "this prefix is done"; for a bundle that needs its
    /// own installer, unpacking is not done. Recording the command rather than
    /// a bool is what makes a re-run a no-op AND makes an index that changes
    /// the command re-run it: `plan_install` compares this against what the
    /// index says today.
    ///
    /// `None` on a tool that declares no `post_install`, and on a prefix
    /// unpacked before this existed — which is why the comparison is against
    /// the DECLARED command and not against presence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_install: Option<String>,
    /// `Archive` only: the commit the tree is a copy of, and where it came
    /// from. `ref` on disk, like the index key it copies.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<String>,
}

impl Provenance {
    fn marker(prefix: &Path) -> PathBuf {
        prefix.join(".nros-provenance")
    }

    /// Read the provenance marker, if the prefix is populated.
    pub fn read(prefix: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(Self::marker(prefix)).ok()?;
        toml::from_str(&raw).ok()
    }

    pub fn write(&self, prefix: &Path) -> Result<()> {
        std::fs::create_dir_all(prefix)
            .wrap_err_with(|| format!("create prefix {}", prefix.display()))?;
        std::fs::write(Self::marker(prefix), toml::to_string(self)?)
            .wrap_err("write .nros-provenance")?;
        Ok(())
    }
}

/// `nros-sdk.lock` — what a project's builds used, for reproducibility.
///
/// `[tool.*]` is written by `nros setup`; the rest (RFC-0104 D4, phase-485 W3)
/// by `nros build`, from what each build RECORDED reading — see
/// [`crate::orchestration::project_lock`]. Every table but `tool` is skipped
/// when empty, so a tools-only lock is byte-identical to what it was.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkLock {
    #[serde(default)]
    pub tool: BTreeMap<String, LockEntry>,
    /// Each vendored source tree a build read, at the commit it read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source: BTreeMap<String, crate::orchestration::project_lock::SourceRecord>,
    /// Each Zephyr module a build used (RFC-0104 D4a).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub west: BTreeMap<String, crate::orchestration::project_lock::WestRecord>,
    /// Each cargo root's registry set, keyed by the root's path relative to the
    /// project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cargo: BTreeMap<String, crate::orchestration::project_lock::CargoRecord>,
    /// What a build OBSERVED of the host's system packages (RFC-0104 D6) —
    /// recorded and warned about, never enforced.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub system: BTreeMap<String, crate::orchestration::system_obs::SystemRecord>,
    /// RFC-0104 open question 4 (phase-485 W10) — a USER project's own pins
    /// over an INSTALLED SDK's read-only pin set: `nros update --crate` writes
    /// one, and seeding and the drift check read the SDK pins with these laid
    /// over them. Keyed by crate name; the override replaces the pin in its
    /// semver range.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cargo_override: BTreeMap<String, CargoOverride>,
    /// The Rust toolchain `nros setup` left as the default (issue 2321): the
    /// compiler is a build input like any `[tool.*]`, and it is not one, because
    /// rustup installs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust: Option<RustRecord>,
}

/// `[rust]` — the compiler a project's images are built with, as `rustc -Vv`
/// reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustRecord {
    /// `release:` — e.g. `1.99.0`.
    pub release: String,
    /// `commit-hash:` — the rust-lang/rust commit that release was built from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// `host:` — the triple of the compiler itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl RustRecord {
    /// Parse `rustc -Vv`; `None` when it names no `release:`.
    #[must_use]
    pub fn from_verbose_version(text: &str) -> Option<Self> {
        let field = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty() && v != "unknown")
        };
        Some(Self {
            release: field("release:")?,
            commit: field("commit-hash:"),
            host: field("host:"),
        })
    }
}

/// `[cargo_override.<name>]` — one crate a project pins differently from its SDK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoOverride {
    pub version: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub version: String,
    pub provenance: ProvenanceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// A source build's origin (issue 2321): the git remote or tarball URL it
    /// was fetched from. Prebuilt tools are identified by `sha256` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The commit a git source build checked out.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
}

impl SdkLock {
    /// Load the lockfile; a missing file is an empty lock (not an error).
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => toml::from_str(&raw).wrap_err("invalid nros-sdk.lock"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).wrap_err_with(|| format!("read {}", path.display())),
        }
    }

    /// The version this lock pins `tool` at, when that is not `version`.
    ///
    /// `nros setup` installs a pin and never moves one: moving it is
    /// `nros update --tool`'s job, so a lock that pins a version other than the
    /// one about to be installed is a refusal, not a record.
    #[must_use]
    pub fn pins_other(&self, tool: &str, version: &str) -> Option<&str> {
        self.tool
            .get(tool)
            .map(|e| e.version.as_str())
            .filter(|v| *v != version)
    }

    /// [`record`](Self::record), unless the lock already pins `tool` at another
    /// version, which is kept as it is. Returns that pinned version when it was
    /// kept. A tool the lock does not mention yet is recorded: that is how a
    /// project's first pin is written.
    pub fn record_unless_pinned(&mut self, tool: &str, p: &Provenance) -> Option<String> {
        if let Some(pinned) = self.pins_other(tool, &p.version) {
            return Some(pinned.to_string());
        }
        self.record(tool, p);
        None
    }

    pub fn record(&mut self, tool: &str, p: &Provenance) {
        self.tool.insert(
            tool.to_string(),
            LockEntry {
                version: p.version.clone(),
                provenance: p.kind,
                sha256: p.sha256.clone(),
                source: p.git.clone(),
                git_ref: p.git_ref.clone(),
            },
        );
    }

    /// Write the lock — but only when its CONTENT changed.
    ///
    /// Issue 1262 made this reachable on every run rather than only on an
    /// install (a present tool is recorded now), and the lazy `ensure_tools`
    /// path reaches it on every `nros build`. An unconditional write would then
    /// bump the file's mtime for saying nothing, which is the same "emitter
    /// that cascades a rebuild" shape codegen's write-if-changed already avoids
    /// one layer up.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        if std::fs::read_to_string(path).is_ok_and(|cur| cur == text) {
            return Ok(());
        }
        // Atomic (temp + rename): a reader never sees a half-written lock.
        // Several `nros build`s of one workspace record into the same file.
        crate::atomic_file::atomic_write(path, &text)
            .wrap_err_with(|| format!("write {}", path.display()))
    }
}

/// Where a source recipe's tree comes from.
///
/// Two modes because git is not always a way to GET a buildable tree: GNU
/// make's git tree ships no `configure`, only a `bootstrap` that wants
/// autotools and gnulib. Everything after the fetch — `configure`, `install`,
/// the toolchain choice — is identical between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceFetch {
    Git { git: String, git_ref: String },
    Tarball { url: String, sha256: String },
}

/// The decided install action for a tool on a host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallAction {
    /// Already at the prefix (idempotent skip).
    Present,
    /// Fetch + verify + unpack the prebuilt artifact.
    Prebuilt {
        url: String,
        sha256: String,
        /// Optional unpack override — see `DistArtifact::install`. `None` keeps
        /// the mirror-shaped default (`tar -xf` into the prefix).
        install: Option<String>,
    },
    /// Build from source into the same prefix.
    Source {
        /// Where the tree comes from. Exactly one variant, enforced by
        /// `SdkIndex::validate`.
        fetch: SourceFetch,
        configure: Option<String>,
        install: Option<String>,
        /// Issue 0374 d4 — build with the checkout's own `rust-toolchain.toml`
        /// rather than the workspace channel.
        respect_toolchain: bool,
        /// phase-447 D1 — set when a prebuilt EXISTS for this host and was
        /// refused by its floor before any download; the text is why. `None` is
        /// the ordinary "no dist row for this host" source build.
        refused: Option<String>,
    },
    /// Nothing may be installed, and nothing was downloaded: a prebuilt exists,
    /// this host is below its floor, and there is no source recipe to fall
    /// back to (phase-447 D1); or the prefix, or the asset, disagrees with the
    /// version label it would sit under (the store's name and its asset must
    /// agree). `reason` says which.
    Refused { reason: String },
    /// Unpacked here, but the `[tool.*.post_install]` step has not completed —
    /// issue 1259. Only the missing half runs; nothing is re-downloaded.
    ///
    /// A separate variant rather than "just run it again from the top" because
    /// the two halves cost different orders of magnitude: the Zephyr SDK's own
    /// installer fetching toolchains is resumable and its `if [ -d ]` skip is
    /// cheap, while re-downloading the bundle to reach it is not. A prefix
    /// unpacked before this key existed lands here too, which is how an already
    /// provisioned host gets COMPLETED rather than left in the broken state.
    Complete { run: String, why: String },
    /// No prebuilt for this host and no source recipe.
    Unavailable,
}

/// Decide how to install `tool` on `host`, given the prefix's current state.
///
/// Reads the provenance marker and, when `host` is THIS machine, the cached
/// host facts the dist floor is compared against (phase-447 D1) — so a dist
/// this host cannot run is refused HERE, before `execute` would download it.
/// For a foreign `host` the facts are unknown and the floor abstains.
pub fn plan_install(tool: &ToolPackage, host: &str, prefix: &Path) -> InstallAction {
    plan_install_on(tool, host, prefix, &super::host_floor::facts_for(host))
}

/// [`plan_install`] against explicit host facts — the pure core, and the seam
/// the floor's tests drive.
pub fn plan_install_on(
    tool: &ToolPackage,
    host: &str,
    prefix: &Path,
    facts: &super::host_floor::HostFacts,
) -> InstallAction {
    // issue 0930 — a marker proves the prefix holds the version it NAMES, not
    // the one the index pins today. In the store the two cannot differ (the
    // path is `<tool>/<version>`), but an explicit `--prefix` (`build/qemu`)
    // is ONE directory across pin bumps, so a marker for another version is a
    // stale install to replace, never `Present`.
    if let Some(prov) = Provenance::read(prefix).filter(|p| p.version == tool.version) {
        // issue 1259 — "unpacked" and "installed" are not the same state for a
        // bundle whose own installer completes it, so `Present` is not what a
        // provenance marker alone proves. Compare against the command the index
        // states TODAY: that covers the prefix whose post-install failed, and
        // the prefix unpacked before the key existed (whose marker has `None`).
        // A store directory's name and its asset must agree. A prebuilt
        // marker records the sha256 it was verified against; when the index
        // pins the same version to a DIFFERENT asset, the directory holds
        // something else under this name (an index whose version moved while
        // its dist rows did not installed it), and `Present` would keep
        // serving it. Refused, naming both, rather than replaced: other
        // checkouts sharing the store may be running a binary from it. A
        // marker without a sha256 predates the field and cannot be judged.
        if let Some(reason) = mislabeled_prefix(&prov, tool, host, prefix) {
            return InstallAction::Refused { reason };
        }
        if let Some(post) = &tool.post_install
            && prov.post_install.as_deref() != Some(post.run.as_str())
        {
            return InstallAction::Complete {
                run: post.run.clone(),
                why: post.why.clone(),
            };
        }
        return InstallAction::Present;
    }
    let mut refused = None;
    if let Some(d) = tool.dist_for(host) {
        // The floor is decided in the PLAN, which runs before any fetch: a
        // refusal here means `execute` is never handed the URL at all.
        // The same rule before anything is written: an asset that a sibling
        // version directory of this tool already holds is the previous
        // version's, so installing it here would create the mislabeled
        // directory the check above refuses.
        if let Some(reason) = asset_installed_as_other_version(prefix, &tool.version, &d.sha256) {
            return InstallAction::Refused { reason };
        }
        match super::host_floor::refusal(d, &tool.system_deps, facts) {
            None => {
                return InstallAction::Prebuilt {
                    url: d.url.clone(),
                    sha256: d.sha256.clone(),
                    install: d.install.clone(),
                };
            }
            Some(reason) => refused = Some(format!("the {host} prebuilt was refused: {reason}")),
        }
    }
    if let Some(why) = &refused
        && tool.source.is_none()
    {
        return InstallAction::Refused {
            reason: format!("{why}; the index has no source recipe to fall back to"),
        };
    }
    if let Some(s) = &tool.source {
        // `validate` has already rejected neither-and-both, so this only has to
        // pick. Preferring `git` when present keeps the pre-tarball behaviour
        // byte-identical for every existing recipe.
        let fetch = match (&s.git, &s.url) {
            (Some(git), _) => SourceFetch::Git {
                git: git.clone(),
                git_ref: s.git_ref.clone().unwrap_or_default(),
            },
            (None, Some(url)) => SourceFetch::Tarball {
                url: url.clone(),
                sha256: s.sha256.clone().unwrap_or_default(),
            },
            (None, None) => return InstallAction::Unavailable,
        };
        return InstallAction::Source {
            fetch,
            configure: s.configure.clone(),
            install: s.install.clone(),
            respect_toolchain: s.respect_toolchain,
            refused,
        };
    }
    InstallAction::Unavailable
}

/// Why `prefix`'s prebuilt marker does not hold the asset the index pins for
/// `host`, or `None` when it does or cannot be told (no recorded sha256, no
/// dist row for this host, not a prebuilt).
fn mislabeled_prefix(
    prov: &Provenance,
    tool: &ToolPackage,
    host: &str,
    prefix: &Path,
) -> Option<String> {
    if prov.kind != ProvenanceKind::Prebuilt {
        return None;
    }
    let have = prov.sha256.as_deref()?;
    let want = &tool.dist_for(host)?.sha256;
    if have.eq_ignore_ascii_case(want) {
        return None;
    }
    Some(format!(
        "{} is marked version {} but holds a different asset than the index pins for it: \
         sha256 {have} installed, {want} pinned for {host}. A version label whose dist rows \
         did not move installs the old asset under the new name; remove {} and run \
         `nros setup` again once the index's rows are right",
        prefix.display(),
        prov.version,
        prefix.display()
    ))
}

/// Why installing the asset `sha256` at `prefix` (as `version`) would put an
/// asset already installed as ANOTHER version of the same tool under a new
/// name, or `None`. The store lays a tool out as `<tool>/<version>`, so the
/// candidates are `prefix`'s siblings that carry a prebuilt marker.
fn asset_installed_as_other_version(prefix: &Path, version: &str, sha256: &str) -> Option<String> {
    let parent = prefix.parent()?;
    let mut siblings: Vec<PathBuf> = std::fs::read_dir(parent)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.as_path() != prefix && p.is_dir())
        .collect();
    siblings.sort();
    siblings.into_iter().find_map(|dir| {
        let prov = Provenance::read(&dir)?;
        (prov.kind == ProvenanceKind::Prebuilt
            && prov.version != version
            && prov
                .sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(sha256)))
        .then(|| {
            format!(
                "the asset pinned for version {version} (sha256 {sha256}) is already installed \
                 at {} as version {}: the index moved the version without moving its dist rows, \
                 so this would install the old asset under the new name. Give the new version \
                 its own asset (url and sha256) in nros-sdk-index.toml",
                dir.display(),
                prov.version
            )
        })
    })
}

/// Execute an install action into `prefix`, returning the recorded provenance.
/// Side-effecting (shells out to curl / sha256sum / tar / git); real-run only.
/// Install `tool` at `prefix`, then front whatever the index's `front` list
/// names (phase-431 W3).
///
/// `front` is a parameter of the INSTALL rather than a separate call, because
/// three call sites reach this function and a fourth spelling of "and then link
/// it" is how one of them ends up not doing it. Fronting is a no-op for the
/// tools that declare nothing, which is all of them but `nros`.
pub fn execute(
    action: &InstallAction,
    name: &str,
    tool: &ToolPackage,
    prefix: &Path,
) -> Result<Provenance> {
    let extra = source_extra(tool, &super::sdk_index::host_key());
    let mut provenance = execute_install(action, name, &tool.version, prefix, extra)?;
    // issue 1259 — unpacking is not installing. This is the ONE place the two
    // are paired, for the same reason `execute_and_probe` is the one place the
    // install and its smoke probe are: three call sites reach this function,
    // and a fourth spelling of "and then finish it" is how one of them ends up
    // reporting success over a prefix nothing can build with.
    run_post_install(action, name, tool, prefix, &mut provenance)?;
    if name == "nros" {
        finish_installed_sdk_root(&prefix.join(nros_launcher::checkout::SHIPPED_SUBDIR));
    }
    for link in front_newest(&store_root(), name, &tool.front, tool.subdir.as_deref())? {
        super::step_log::say(format!("    → {} (newest installed)", link.display()));
    }
    Ok(provenance)
}

/// Issue 2445 — write what an installed SDK root needs before anyone builds
/// against it, so no build has to write into it.
///
/// The central `nros-patch.toml` holds ABSOLUTE paths into the root, so a
/// release cannot ship it: it is written where the root lands. Before this the
/// first `nros configure` wrote it, which fails on a read-only install. Both install
/// funnels reach here: `execute` (`nros setup --tool nros`) and `sdk-front nros`
/// (`install.sh`, which runs the freshly unpacked binary). A failure is a
/// warning, not a failed install: a writable root still gets the file from its
/// first sync, exactly as before.
pub fn finish_installed_sdk_root(sdk_root: &Path) {
    if !nros_launcher::checkout::is_monorepo_root(sdk_root) {
        return;
    }
    if let Err(e) = crate::cmd::ws::write_central_patch_file(sdk_root) {
        eprintln!(
            "nros: could not write the central patch file into {} ({e:#}); \
             a read-only install of it will refuse `nros configure`",
            sdk_root.display()
        );
    }
}

/// The `[tool.*.post_install]` half of an install — issue 1259.
///
/// Runs in the tool ROOT (`prefix` + `subdir`), and records the command in
/// `.nros-provenance` ONLY after it exits 0. So a failure leaves a marker that
/// still says "incomplete", and the next `nros setup` resumes at exactly this
/// step instead of re-downloading or — the bug — reporting success.
///
/// `InstallAction::Present` is the one action that skips it: the plan already
/// compared the recorded command against the index's, so reaching here as
/// `Present` means it is done.
fn run_post_install(
    action: &InstallAction,
    name: &str,
    tool: &ToolPackage,
    prefix: &Path,
    provenance: &mut Provenance,
) -> Result<()> {
    if matches!(action, InstallAction::Present) {
        return Ok(());
    }
    let Some(post) = &tool.post_install else {
        return Ok(());
    };
    let root = tool.root_of(prefix);
    if !root.is_dir() {
        eyre::bail!(
            "{name}: [tool.{name}.post_install] must run in {}, which does not exist.\n\
             The archive unpacked to {} — check `subdir` in the index against what it \
             actually contains.",
            root.display(),
            prefix.display()
        );
    }
    super::step_log::say(format!("    … {name}: {}", post.why));
    let cmd = post
        .run
        .replace("{root}", &root.to_string_lossy())
        .replace("{prefix}", &prefix.to_string_lossy());
    sh(&["sh", "-c", &cmd], Some(&root)).wrap_err_with(|| {
        format!(
            "{name}: the post-install step failed, so the prefix at {} is UNPACKED but not \
             usable.\n  It is left in place: re-run `nros setup --tool {name}` to resume at \
             this step (nothing is re-downloaded).",
            prefix.display()
        )
    })?;
    provenance.post_install = Some(post.run.clone());
    provenance.write(prefix)?;
    Ok(())
}

/// The recipe's second build (`[tool.<t>.source.extra]`), when it names
/// `host`; a source install runs it after the first.
fn source_extra<'t>(tool: &'t ToolPackage, host: &str) -> Option<&'t ToolSourceExtra> {
    tool.source
        .as_ref()?
        .extra
        .as_ref()
        .filter(|e| e.hosts.iter().any(|h| h == host))
}

fn execute_install(
    action: &InstallAction,
    tool: &str,
    version: &str,
    prefix: &Path,
    extra: Option<&ToolSourceExtra>,
) -> Result<Provenance> {
    match action {
        // The unpack already happened; only the post-install is outstanding, and
        // `execute` runs that. Read the marker back rather than synthesising
        // one, so the recorded kind/sha256 survive completing an older prefix.
        InstallAction::Complete { .. } => Provenance::read(prefix)
            .ok_or_else(|| eyre!("{tool}: present but no provenance marker")),
        InstallAction::Present => Provenance::read(prefix)
            .ok_or_else(|| eyre!("{tool}: present but no provenance marker")),
        InstallAction::Prebuilt {
            url,
            sha256,
            install,
        } => {
            // Every host program the unpack needs, asked BEFORE downloading,
            // so a host without one is told which, with its package, instead
            // of failing deep inside `tar` after the download (issue 0385:
            // `zstd`). A zip needs none: it is unpacked in-process.
            let kind = require_unpack_tools(url)?;
            std::fs::create_dir_all(prefix)
                .wrap_err_with(|| format!("create {}", prefix.display()))?;
            let archive = prefix.with_extension("download");
            download(url, &archive).wrap_err_with(|| format!("download {url}"))?;
            verify_sha256(&archive, sha256)?;
            // Default: the mirror shape (a prefix-rooted tar). An UPSTREAM
            // asset often is not that — ninja publishes a zip holding a bare
            // binary — so a dist may carry its own unpack step. Same free-form
            // shell as a source recipe's `install`, for the same reason.
            //
            // A zip is unpacked here, into `{unpacked}` (or straight into the
            // prefix when the dist has no install step), so its `install` only
            // places files and no host `unzip` is needed (issue 3044).
            let unpacked = prefix.with_extension("unpack");
            let _ = std::fs::remove_dir_all(&unpacked);
            match (kind, install) {
                (ArchiveKind::Zip, None) => {
                    unzip(&archive, prefix).wrap_err("unpack prebuilt archive")?;
                }
                (ArchiveKind::Deb, None) => {
                    undeb(&archive, prefix).wrap_err("unpack prebuilt package")?;
                }
                (ArchiveKind::Deb, Some(cmd)) => {
                    undeb(&archive, &unpacked).wrap_err("unpack prebuilt package")?;
                    let cmd = cmd
                        .replace("{unpacked}", &unpacked.to_string_lossy())
                        .replace("{prefix}", &prefix.to_string_lossy());
                    sh(&["sh", "-c", &cmd], None)
                        .wrap_err("unpack prebuilt package (dist install step)")?;
                }
                (ArchiveKind::Zip, Some(cmd)) => {
                    unzip(&archive, &unpacked).wrap_err("unpack prebuilt archive")?;
                    let cmd = cmd
                        .replace("{unpacked}", &unpacked.to_string_lossy())
                        .replace("{prefix}", &prefix.to_string_lossy());
                    sh(&["sh", "-c", &cmd], None)
                        .wrap_err("unpack prebuilt archive (dist install step)")?;
                }
                (_, None) => {
                    sh(
                        &[
                            "tar",
                            "-xf",
                            &archive.to_string_lossy(),
                            "-C",
                            &prefix.to_string_lossy(),
                        ],
                        None,
                    )
                    .wrap_err("unpack prebuilt archive")?;
                }
                (_, Some(cmd)) => {
                    let cmd = cmd
                        .replace("{archive}", &archive.to_string_lossy())
                        .replace("{prefix}", &prefix.to_string_lossy());
                    sh(&["sh", "-c", &cmd], None)
                        .wrap_err("unpack prebuilt archive (dist install step)")?;
                }
            }
            let _ = std::fs::remove_dir_all(&unpacked);
            let _ = std::fs::remove_file(&archive);
            let p = Provenance {
                kind: ProvenanceKind::Prebuilt,
                version: version.to_string(),
                sha256: Some(sha256.clone()),
                post_install: None,
                git_ref: None,
                git: None,
            };
            p.write(prefix)?;
            Ok(p)
        }
        InstallAction::Source {
            fetch,
            configure,
            install,
            respect_toolchain,
            refused,
        } => {
            if let Some(why) = refused {
                eprintln!(
                    "nros setup: {tool} {version}: {why}\n    \
                     Nothing was downloaded; falling back to the source recipe."
                );
            }
            // Issue 0374 d4 — build with the workspace's pinned channel unless
            // the recipe opts out. `None` (unreadable pin, or opted out) keeps
            // the old behaviour: rustup resolves from the checkout, which may
            // download a second toolchain.
            //
            // issue 1641 — WHICH checkout's pin is the 1510 ladder anchored at the
            // current directory, not `$NROS_REPO_DIR` alone: a linked worktree
            // inherits that from the PARENT, so a worktree testing a toolchain
            // bump built its tools with the parent's pin — the one case where
            // the two pins differ, and so the one case this read exists for.
            let toolchain: Option<String> = if *respect_toolchain {
                None
            } else {
                std::env::current_dir()
                    .ok()
                    .and_then(|cwd| crate::orchestration::nano_ros_root::resolve(None, &cwd))
                    .as_deref()
                    .and_then(workspace_rust_channel)
            };
            let toolchain = toolchain.as_deref();
            let src = prefix.with_extension("src");
            let _ = std::fs::remove_dir_all(&src);
            let src_str = src.to_string_lossy();
            match fetch {
                SourceFetch::Git { git, git_ref } => {
                    // `git_ref` may be a raw SHA (index tools with no upstream tag pin
                    // the commit), and `git clone --depth 1 --branch <sha>` is rejected
                    // ("Remote branch <sha> not found"). Mirror the `[source.*]` shallow
                    // path: init + fetch-by-ref at depth 1 (works for sha/tag/branch via
                    // the server's reachable-SHA support) + detached checkout.
                    sh(&["git", "init", "-q", &src_str], None)
                        .wrap_err_with(|| format!("git init {src_str} ({tool})"))?;
                    sh(
                        &["git", "-C", &src_str, "remote", "add", "origin", git],
                        None,
                    )
                    .wrap_err_with(|| format!("git remote add ({tool})"))?;
                    sh(
                        &[
                            "git", "-C", &src_str, "fetch", "-q", "--depth", "1", "origin", git_ref,
                        ],
                        None,
                    )
                    .wrap_err_with(|| format!("git fetch --depth 1 {git_ref} ({tool})"))?;
                    sh(
                        &["git", "-C", &src_str, "checkout", "-q", "FETCH_HEAD"],
                        None,
                    )
                    .wrap_err_with(|| format!("git checkout FETCH_HEAD ({tool})"))?;
                }
                SourceFetch::Tarball { url, sha256 } => {
                    require_unpack_tools(url)?;
                    // `--strip-components=1` so `configure`/`install` see the
                    // project root exactly as the git path leaves it: every step
                    // after the fetch is then mode-independent, which is the
                    // point of putting both behind one enum.
                    std::fs::create_dir_all(&src)
                        .wrap_err_with(|| format!("create {src_str} ({tool})"))?;
                    let archive = prefix.with_extension("src.download");
                    download(url, &archive).wrap_err_with(|| format!("download {url} ({tool})"))?;
                    verify_sha256(&archive, sha256)?;
                    sh(
                        &[
                            "tar",
                            "-xf",
                            &archive.to_string_lossy(),
                            "-C",
                            &src_str,
                            "--strip-components=1",
                        ],
                        None,
                    )
                    .wrap_err_with(|| format!("unpack source tarball ({tool})"))?;
                    let _ = std::fs::remove_file(&archive);
                }
            }
            let prefix_abs = prefix.to_string_lossy().to_string();
            if let Some(cfg) = configure {
                sh_with_toolchain(
                    &["sh", "-c", &cfg.replace("{prefix}", &prefix_abs)],
                    Some(&src),
                    toolchain,
                )
                .wrap_err("configure step")?;
            }
            if let Some(inst) = install {
                if let Some(tc) = toolchain {
                    super::step_log::say(format!(
                        "nros setup: building {tool} with the workspace Rust channel \
                         ({tc}) rather than the checkout's own pin — set \
                         `respect_toolchain = true` on this recipe if it needs its own."
                    ));
                }
                sh_with_toolchain(
                    &["sh", "-c", &inst.replace("{prefix}", &prefix_abs)],
                    Some(&src),
                    toolchain,
                )
                .wrap_err("install step")?;
            }
            if let Some(e) = extra {
                for (step, what) in [
                    (&e.configure, "extra configure step"),
                    (&e.install, "extra install step"),
                ] {
                    sh_with_toolchain(
                        &["sh", "-c", &step.replace("{prefix}", &prefix_abs)],
                        Some(&src),
                        toolchain,
                    )
                    .wrap_err(what)?;
                }
            }
            // Issue 2321 — a source build records WHAT it was built from, or the
            // lock says `provenance = "source"` and nothing a reviewer can
            // re-fetch: the git remote and commit, or the tarball's digest.
            let (git, git_ref, sha256) = match fetch {
                // The COMMIT checked out, not the ref asked for: an index ref
                // may be a tag (corrosion's is `v0.6.1`), and a tag can move.
                SourceFetch::Git { git, git_ref } => {
                    let commit = crate::source_stamp::nros_git_command("git")
                        .args(["-C", &src.to_string_lossy(), "rev-parse", "HEAD"])
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .filter(|c| !c.is_empty());
                    (
                        Some(git.clone()),
                        Some(commit.unwrap_or_else(|| git_ref.clone())),
                        None,
                    )
                }
                SourceFetch::Tarball { url, sha256 } => {
                    (Some(url.clone()), None, Some(sha256.clone()))
                }
            };
            let p = Provenance {
                kind: ProvenanceKind::Source,
                version: version.to_string(),
                sha256,
                post_install: None,
                git_ref,
                git,
            };
            p.write(prefix)?;
            Ok(p)
        }
        InstallAction::Refused { reason } => {
            bail!("{tool} {version}: {reason}\n  Nothing was downloaded.")
        }
        InstallAction::Unavailable => {
            bail!("{tool} {version}: no prebuilt for this host and no source recipe in the index")
        }
    }
}

/// `path`'s sha256, lowercase hex — the same tools [`verify_sha256`] uses, so
/// the value written into the index is the value it is later checked with.
pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .or_else(|_| {
            Command::new("shasum")
                .args(["-a", "256"])
                .arg(path)
                .output()
        })
        .wrap_err("run sha256sum / shasum")?;
    if !out.status.success() {
        bail!("sha256sum failed for {}", path.display());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase())
}

/// Verify `path`'s sha256 equals `expected` (shells out to `sha256sum`, falling
/// back to `shasum -a 256` on macOS).
pub(crate) fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .or_else(|_| {
            Command::new("shasum")
                .args(["-a", "256"])
                .arg(path)
                .output()
        })
        .wrap_err("run sha256sum / shasum")?;
    if !out.status.success() {
        bail!("sha256sum failed for {}", path.display());
    }
    let got = String::from_utf8_lossy(&out.stdout);
    let got = got.split_whitespace().next().unwrap_or("");
    if !got.eq_ignore_ascii_case(expected) {
        bail!(
            "sha256 mismatch for {}: expected {expected}, got {got}",
            path.display()
        );
    }
    Ok(())
}

/// Does a `remote.origin.fetch` refspec set make `<branch>` resolvable?
///
/// A refspec's SOURCE side (before the `:`) is what matters: `refs/heads/*`
/// covers everything, `refs/heads/<branch>` covers exactly one. A leading `+`
/// (force) is not part of the ref pattern.
fn refspecs_cover_branch(specs: &str, branch: &str) -> bool {
    specs.lines().any(|spec| {
        let src = spec
            .trim()
            .trim_start_matches('+')
            .split(':')
            .next()
            .unwrap_or("")
            .trim();
        src == "refs/heads/*" || src == format!("refs/heads/{branch}")
    })
}

/// Issue 0833 follow-on — a submodule that DECLARES a branch must be able to
/// resolve it.
///
/// `git submodule update --depth 1` (the shallow path above, and the default
/// for most `[source.*]` rows) clones single-branch: it writes
/// `remote.origin.fetch = +refs/heads/main:refs/remotes/origin/main` and
/// nothing else. When `.gitmodules` declares a DIFFERENT branch — the normal
/// case for our forks, which keep patches on a named line and `main` clean —
/// that branch never materialises as a remote-tracking ref. The effects are
/// quiet and compounding: `git submodule update --remote` cannot follow the
/// declared line, `origin/<branch>` does not exist so no one can diff the pin
/// against its tip, and CLAUDE.md's "resolve the branch by containment" check
/// (`git merge-base --is-ancestor <pin> <branch>`) fails with *unknown
/// revision* rather than an answer.
///
/// Measured 2026-08-27: zenoh-pico declared `branch = nano-ros` while fetching
/// only `main`, and it was the ONLY one of 20 submodules whose declared branch
/// and refspec disagreed — so the breakage read as "that fork is odd" instead
/// of as a provisioning bug. Nothing in the repo sets that refspec; `--depth 1`
/// does.
///
/// Additive on purpose: the existing spec is kept and the declared branch is
/// added beside it, so the shallow intent survives (this does NOT widen to
/// `refs/heads/*` and start pulling every branch tip). Idempotent — a
/// submodule with no declared branch, or one already covered, is untouched, so
/// re-running `nros setup` repairs a tree provisioned before this landed.
/// The submodule NAME `.gitmodules` records for `path` — the key of its
/// config section and of its git dir, which need not equal its path.
fn submodule_name(workspace: &Path, path: &str) -> Option<String> {
    let ws = workspace.to_string_lossy();
    let entries = sh_capture(
        &[
            "git",
            "-C",
            &ws,
            "config",
            "-f",
            ".gitmodules",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ],
        None,
    )
    .ok()?;
    entries.lines().find_map(|line| {
        let (key, value) = line.split_once(char::is_whitespace)?;
        (value.trim() == path).then(|| {
            key.trim_start_matches("submodule.")
                .trim_end_matches(".path")
                .to_string()
        })
    })
}

fn ensure_submodule_branch_refspec(workspace: &Path, path: &str, shallow: bool) -> Result<()> {
    let ws = workspace.to_string_lossy();
    let Some(name) = submodule_name(workspace, path) else {
        return Ok(());
    };

    // No declared branch => nothing to guarantee (an untouched upstream pin).
    let key = format!("submodule.{name}.branch");
    let Ok(branch) = sh_capture(
        &[
            "git",
            "-C",
            &ws,
            "config",
            "-f",
            ".gitmodules",
            "--get",
            &key,
        ],
        None,
    ) else {
        return Ok(());
    };
    // `.` means "the superproject's branch" — not a name we can add a spec for.
    if branch.is_empty() || branch == "." {
        return Ok(());
    }

    let subdir = workspace.join(path);
    let subdir_s = subdir.to_string_lossy();
    let specs = sh_capture(
        &[
            "git",
            "-C",
            &subdir_s,
            "config",
            "--get-all",
            "remote.origin.fetch",
        ],
        None,
    )
    .unwrap_or_default();
    if refspecs_cover_branch(&specs, &branch) {
        return Ok(());
    }

    let spec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    sh(
        &[
            "git",
            "-C",
            &subdir_s,
            "config",
            "--add",
            "remote.origin.fetch",
            &spec,
        ],
        None,
    )
    .wrap_err_with(|| format!("add fetch refspec for {path} (branch {branch})"))?;

    // A refspec alone creates no ref. Fetch once, at the same depth the
    // submodule was provisioned with, so `origin/<branch>` actually exists —
    // otherwise this "fix" leaves the same unknown-revision error behind a
    // config that looks correct.
    let mut fetch: Vec<&str> = vec!["git", "-C", &subdir_s, "fetch", "origin"];
    if shallow {
        fetch.push("--depth");
        fetch.push("1");
    }
    fetch.push(&branch);
    if let Err(e) = sh(&fetch, None) {
        // Non-fatal: an offline host still gets the durable config, and the
        // next fetch materialises the ref. Failing provisioning over this
        // would be worse than the state we are repairing.
        super::step_log::say(format!(
            "nros setup: {path}: added fetch refspec for `{branch}`, but fetching it failed ({e}). It will resolve on the next `git fetch`."
        ));
    }
    Ok(())
}

/// The `git submodule update` of the workspace submodule arm, with its by-SHA
/// fallback. Split out of [`provision_source_unlocked`] so a failure anywhere
/// in it reaches one cleanup (issue 1621).
fn update_workspace_submodule(
    name: &str,
    path: &str,
    workspace: &Path,
    recursive: bool,
    shallow: bool,
) -> Result<()> {
    // Fast path: `git submodule update --init [--recursive] [--depth 1]`.
    // CAVEAT: `--depth 1` shallow-fetches the submodule's BRANCH TIP, not
    // the pinned gitlink SHA — so a pin that lags its tip and isn't an
    // advertised ref (e.g. PX4-Autopilot's 1.15.x sha vs `main`) fails the
    // checkout here. We catch that and fall back to an explicit
    // depth-1 fetch-by-SHA (GitHub serves reachable SHAs), which `git
    // clone --branch` / `submodule update` can't express directly.
    let workspace_s = workspace.to_string_lossy();
    let mut args: Vec<&str> = vec!["git", "-C", &workspace_s, "submodule", "update", "--init"];
    if recursive {
        args.push("--recursive");
    }
    if shallow {
        args.push("--depth");
        args.push("1");
    }
    args.push("--");
    args.push(path);
    let fast = sh(&args, None);
    if let Err(e) = fast {
        if !shallow {
            return Err(e).wrap_err_with(|| format!("git submodule update {path} (source {name})"));
        }
        // By-SHA fallback. `submodule update` already initialised the
        // gitdir + worktree (only its checkout of the lagging pin failed),
        // so fetch the exact gitlink SHA at depth 1 and check it out, then
        // descend if recursive.
        let sha = sh_capture(&["git", "-C", &workspace_s, "ls-tree", "HEAD", path], None)
            .wrap_err_with(|| format!("read gitlink sha for {path} (source {name})"))?
            .split_whitespace()
            .nth(2)
            .map(str::to_owned)
            .ok_or_else(|| eyre!("no gitlink sha for {path} (source {name})"))?;
        let subdir = workspace.join(path);
        let subdir_s = subdir.to_string_lossy();
        // The fallback runs `fetch` and `checkout` with `-C <path>`. If the
        // update left no repository THERE, git walks up and finds the
        // SUPERPROJECT, so both would act on the checkout being provisioned
        // (issue 1621 measured `'origin' does not appear to be a git
        // repository` at this step). Refuse unless <path> is its own top level.
        if !is_own_repository(&subdir) {
            bail!(
                "git submodule update {path} left no repository at {} (source {name})",
                subdir.display()
            );
        }
        sh(
            &[
                "git", "-C", &subdir_s, "fetch", "--depth", "1", "origin", &sha,
            ],
            None,
        )
        .wrap_err_with(|| format!("git fetch --depth 1 {sha} ({path}, source {name})"))?;
        sh(&["git", "-C", &subdir_s, "checkout", "-q", &sha], None)
            .wrap_err_with(|| format!("git checkout {sha} ({path}, source {name})"))?;
        if recursive {
            sh(
                &[
                    "git",
                    "-C",
                    &subdir_s,
                    "submodule",
                    "update",
                    "--init",
                    "--recursive",
                    "--depth",
                    "1",
                    "--recommend-shallow",
                ],
                None,
            )
            .wrap_err_with(|| {
                format!("git submodule update --recursive ({path}, source {name})")
            })?;
        }
    }
    Ok(())
}

/// Is `dir` the TOP LEVEL of a repository of its own — not a directory git
/// would resolve to an enclosing superproject?
fn is_own_repository(dir: &Path) -> bool {
    let d = dir.to_string_lossy();
    let Ok(top) = sh_capture(&["git", "-C", &d, "rev-parse", "--show-toplevel"], None) else {
        return false;
    };
    match (std::fs::canonicalize(top), std::fs::canonicalize(dir)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Issue 1621 — remove a `<path>/.git` FILE that names no repository.
///
/// git treats a gitfile it cannot follow as fatal, for `git -C <path>` and for
/// the superproject's `git status` alike, so such a file blocks every git
/// command in the worktree and is useless to keep. A `.git` that resolves, or
/// a `.git` DIRECTORY, is never touched.
fn heal_dangling_gitlink(subdir: &Path) {
    let gitlink = subdir.join(".git");
    if !gitlink.is_file() {
        return;
    }
    let d = subdir.to_string_lossy();
    if sh_capture(&["git", "-C", &d, "rev-parse", "--absolute-git-dir"], None).is_ok() {
        return;
    }
    if std::fs::remove_file(&gitlink).is_ok() {
        super::step_log::say(format!(
            // issue 1621.
            "nros setup: removed {}, a gitlink naming no repository",
            gitlink.display()
        ));
    }
}

/// What a workspace submodule looked like before a provision step touched it,
/// so a FAILED step can remove exactly what it created and nothing else
/// (issue 1621).
///
/// The module's git dir is ASKED for — `git rev-parse --git-path
/// modules/<name>` — never assembled: in a linked worktree it lives under the
/// worktree's own git dir, and there `.git` is a file (issue 1336).
struct SubmoduleBefore {
    subdir: PathBuf,
    had_gitlink: bool,
    had_content: bool,
    module_dir: Option<PathBuf>,
    had_module_dir: bool,
}

impl SubmoduleBefore {
    fn take(workspace: &Path, path: &str) -> Self {
        let subdir = workspace.join(path);
        let module_dir = submodule_name(workspace, path).and_then(|n| {
            let ws = workspace.to_string_lossy();
            let rel = format!("modules/{n}");
            sh_capture(
                &[
                    "git",
                    "-C",
                    &ws,
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    &rel,
                ],
                None,
            )
            .ok()
            .map(PathBuf::from)
        });
        Self {
            had_gitlink: std::fs::symlink_metadata(subdir.join(".git")).is_ok(),
            had_content: subdir
                .read_dir()
                .map(|mut d| d.next().is_some())
                .unwrap_or(false),
            had_module_dir: module_dir.as_deref().is_some_and(Path::exists),
            module_dir,
            subdir,
        }
    }

    /// Best effort; returns what it removed, for the error it is attached to.
    fn undo(&self) -> Vec<String> {
        let mut removed = Vec::new();
        if let Some(m) = self.module_dir.as_deref() {
            if !self.had_module_dir && m.exists() && std::fs::remove_dir_all(m).is_ok() {
                removed.push(m.display().to_string());
            }
        }
        if self.had_gitlink {
            return removed;
        }
        let gitlink = self.subdir.join(".git");
        if std::fs::symlink_metadata(&gitlink).is_ok() {
            let gone = if gitlink.is_dir() {
                std::fs::remove_dir_all(&gitlink)
            } else {
                std::fs::remove_file(&gitlink)
            };
            if gone.is_ok() {
                removed.push(gitlink.display().to_string());
            }
        }
        // A directory that was EMPTY before (the checkout's placeholder for an
        // uninitialised submodule) goes back to empty; one that held files
        // before is somebody's, and is never touched.
        if !self.had_content {
            if let Ok(rd) = self.subdir.read_dir() {
                let mut n = 0;
                for e in rd.flatten() {
                    let p = e.path();
                    let ok = if p.is_dir() && !p.is_symlink() {
                        std::fs::remove_dir_all(&p)
                    } else {
                        std::fs::remove_file(&p)
                    };
                    if ok.is_ok() {
                        n += 1;
                    }
                }
                if n > 0 {
                    removed.push(format!(
                        "{n} checked-out entries in {}",
                        self.subdir.display()
                    ));
                }
            }
        }
        removed
    }
}

/// RFC-0099 D6 — is this submodule already initialised AT its recorded pin?
///
/// The `[source.*]` submodule arm was the one provisioning path with no
/// presence check, so a repeat `nros setup <board>` re-ran `git submodule
/// update --init --recursive` over sources that were already correct: measured
/// **153.82 s** for `mps2-an385-baremetal` on a fully-provisioned host, against
/// 0.06 s for `native` (which has no submodule sources) and 0.01 s for the same
/// board under `--dry-run`. The cost was never the installing; it was the git.
///
/// `git submodule status` answers it in 0.43 s for that board's two sources,
/// and it answers it in the vocabulary the tree already reads for pin moves:
/// column 0 is a space when the checked-out commit IS the recorded one, and
/// `-` (uninitialised), `+` (checked out commit differs from the pin) or `U`
/// (merge conflict) otherwise. All three of those mean work is needed, so the
/// skip is `every line starts with a space`.
///
/// `--recursive` only when the source asked for it: descending unasked would
/// let a nested submodule the index never wanted force a full provision run.
///
/// Anything unexpected — git failing, a path that names no submodule, empty
/// output — is NOT present, so the caller provisions. The fast path may only
/// ever skip work it has positive evidence is done.
fn submodule_is_present(workspace: &Path, path: &str, recursive: bool) -> bool {
    let ws = workspace.to_string_lossy();
    let mut args: Vec<&str> = vec!["git", "-C", &ws, "submodule", "status"];
    if recursive {
        args.push("--recursive");
    }
    args.push("--");
    args.push(path);
    let Ok(out) = sh_capture_raw(&args, None) else {
        return false;
    };
    let mut saw_a_line = false;
    for line in out.lines().filter(|l| !l.trim().is_empty()) {
        saw_a_line = true;
        if !line.starts_with(' ') {
            return false;
        }
    }
    saw_a_line
}

/// The index file an SDK root carries at its top — a checkout's committed one,
/// or the copy `scripts/stage-sdk-root.sh` writes into a release.
const ROOT_INDEX_FILE: &str = "nros-sdk-index.toml";

/// One recorded pin: where the submodule's repository is, and the commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedPin {
    pub url: String,
    pub commit: String,
}

/// Issue 1304 / RFC-0103 D5 — the pin of a submodule source in an INSTALLED SDK
/// root, read from that root's own index.
///
/// A release's SDK root is a `git archive`, which drops gitlinks by design, so
/// the checkout arm (`git submodule update` against the superproject) has
/// nothing to read there. Every `[source.*]` row that names a `submodule` also
/// states `git` + `ref`, written from `.gitmodules` + the gitlink and held
/// equal to them by `check-source-refs` (phase-484 W3) — so the index is the
/// one owner of the pin in both shapes. (It used to be a second file,
/// `nros-submodule-pins.toml`, written at staging time: two owners of one fact.)
///
/// The ROOT's own index copy is read, never the one this run loaded: `nros
/// setup` may run against a FETCHED index newer than the release, and the pin
/// must stay version-locked to the code beside it (RFC-0097 D6).
///
/// `Ok(None)` means "a checkout" — the root has a `.git` (a directory, or a
/// worktree's file), so its gitlinks answer — or a directory that is no SDK
/// root at all. A row that states no `git`/`ref` in an installed root is an
/// ERROR, not a fall-through: the checkout arm cannot work in a directory that
/// has no repository.
pub fn recorded_pin(workspace: &Path, name: &str) -> Result<Option<RecordedPin>> {
    if workspace.join(".git").exists() {
        return Ok(None);
    }
    let file = workspace.join(ROOT_INDEX_FILE);
    if !file.is_file() {
        return Ok(None);
    }
    let raw =
        std::fs::read_to_string(&file).wrap_err_with(|| format!("read {}", file.display()))?;
    let index: toml::Table =
        toml::from_str(&raw).wrap_err_with(|| format!("parse {}", file.display()))?;
    let row = index
        .get("source")
        .and_then(|s| s.get(name))
        .and_then(|r| r.as_table());
    let field = |k: &str| {
        row.and_then(|r| r.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    match (field("git"), field("ref")) {
        (Some(url), Some(commit)) => Ok(Some(RecordedPin { url, commit })),
        _ => Err(eyre!(
            "{} states no `git`/`ref` for [source.{name}]: this SDK root has no \
             repository to read the pin from, so it has nothing to fetch it at. \
             Install a newer toolchain, or provision it by hand into {}",
            file.display(),
            row.and_then(|r| r.get("dest"))
                .and_then(|v| v.as_str())
                .map(|d| workspace.join(d).display().to_string())
                .unwrap_or_else(|| workspace.display().to_string())
        )),
    }
}

/// Is every NESTED submodule of the clone at `dest` at its own recorded pin?
///
/// Unlike [`submodule_is_present`], empty output is a yes: that probe asks
/// about one named submodule, which must print a line; this one asks about
/// whatever the clone happens to nest, and most nest nothing.
fn nested_submodules_clean(dest: &Path) -> bool {
    let d = dest.to_string_lossy();
    match sh_capture_raw(
        &["git", "-C", &d, "submodule", "status", "--recursive"],
        None,
    ) {
        Ok(out) => out
            .lines()
            .filter(|l| !l.trim().is_empty())
            .all(|l| l.starts_with(' ')),
        Err(_) => false,
    }
}

/// Issue 1304 — provision a submodule source into an installed SDK root, from
/// the pin the release recorded.
///
/// Lands at `<workspace>/<path>` — the same checkout-relative location a
/// checkout holds it at — so cmake's defaults (`nros-rmw-provision.cmake`) and
/// every `build.rs` presence gate (zpico-sys) find it with no change.
///
/// Same fetch shape as the checkout arm's by-SHA fallback, and the same
/// idempotence the RFC-0099 D6 fast path gives a checkout: a clone already AT
/// the recorded commit, with its nested submodules at theirs, runs one
/// `rev-parse` and nothing that touches the network.
/// The disposition a dry run reports: present is a skip, absent is a plan.
fn planned_unless(present: bool) -> SourceDisposition {
    if present {
        SourceDisposition::AlreadyPresent
    } else {
        SourceDisposition::Planned
    }
}

/// Is a store source already materialised at `pin`? Its provenance file
/// names the commit. The one predicate both [`materialise_into`] and a dry
/// run ask (issue 2447).
fn store_source_present(store: &Path, name: &str, src: &SourcePackage, pin: &RecordedPin) -> bool {
    let dest = nros_build_paths::locate::store_path(&locate_row(name, src), store);
    read_provenance_ref(&dest).as_deref() == Some(pin.commit.as_str())
}

/// Is an installed root's source a clone at its recorded commit (and, when
/// recursive, with clean nested submodules)? The one predicate both
/// [`provision_at_recorded_pin`] and a dry run ask (issue 2447).
fn recorded_pin_present(dest: &Path, pin: &RecordedPin, recursive: bool) -> bool {
    if !dest.join(".git").exists() {
        return false;
    }
    let dest_s = dest.to_string_lossy().into_owned();
    let at_pin = sh_capture(&["git", "-C", &dest_s, "rev-parse", "HEAD"], None)
        .map(|head| head == pin.commit)
        .unwrap_or(false);
    at_pin && (!recursive || nested_submodules_clean(dest))
}

fn provision_at_recorded_pin(
    name: &str,
    path: &str,
    pin: &RecordedPin,
    workspace: &Path,
    shallow: bool,
    recursive: bool,
) -> Result<SourceDisposition> {
    let dest = workspace.join(path);
    let dest_s = dest.to_string_lossy().into_owned();
    if dest.join(".git").exists() {
        if recorded_pin_present(&dest, pin, recursive) {
            return Ok(SourceDisposition::AlreadyPresent);
        }
    } else {
        // A populated directory that is not a clone is somebody's tree, and
        // writing a repository into it would mix the two.
        let populated = dest
            .read_dir()
            .map(|mut d| d.next().is_some())
            .unwrap_or(false);
        if populated {
            bail!(
                "{} exists and is not a git clone, so source {name} cannot be \
                 checked out at its recorded commit {} there. Remove it and re-run.",
                dest.display(),
                pin.commit
            );
        }
        std::fs::create_dir_all(&dest)
            .wrap_err_with(|| format!("create source dest {}", dest.display()))?;
        sh(&["git", "init", "-q", &dest_s], None)
            .wrap_err_with(|| format!("git init {dest_s} (source {name})"))?;
        sh(
            &["git", "-C", &dest_s, "remote", "add", "origin", &pin.url],
            None,
        )
        .wrap_err_with(|| format!("git remote add origin {} (source {name})", pin.url))?;
    }
    // By commit, not by branch: the pin is routinely BEHIND its branch tip, and
    // GitHub serves any reachable commit — the checkout arm's fallback relies
    // on the same property.
    let mut fetch: Vec<&str> = vec!["git", "-C", &dest_s, "fetch", "-q"];
    if shallow {
        fetch.extend(["--depth", "1"]);
    }
    fetch.extend(["origin", &pin.commit]);
    sh(&fetch, None).wrap_err_with(|| {
        format!(
            "git fetch {} {} (source {name}, recorded pin for {path})",
            pin.url, pin.commit
        )
    })?;
    sh(&["git", "-C", &dest_s, "checkout", "-q", &pin.commit], None)
        .wrap_err_with(|| format!("git checkout {} (source {name})", pin.commit))?;
    if recursive {
        let mut sub: Vec<&str> = vec![
            "git",
            "-C",
            &dest_s,
            "submodule",
            "update",
            "--init",
            "--recursive",
        ];
        if shallow {
            sub.extend(["--depth", "1"]);
        }
        sh(&sub, None)
            .wrap_err_with(|| format!("git submodule update --recursive (source {name})"))?;
    }
    Ok(SourceDisposition::Provisioned)
}

/// The tree listing (`git ls-tree -r <ref>`) a materialised store tree
/// carries, so the NEXT pin of the same source can hardlink what is unchanged.
const SOURCE_TREE_FILE: &str = ".nros-tree";

/// RFC-0103 D5 — materialise a submodule source into the store:
/// `$NROS_HOME/sources/<name>/<version>+<sha8>/`.
///
/// `git archive <ref>`, so the tree has no `.git` (issue 1336's layout trap
/// cannot occur) and every mtime is the commit's and never moves (the fixture
/// treadmill stops for these trees). Files unchanged from another pin of the
/// same source already in the store are HARDLINKED to it rather than written
/// again — measured 9× less disk over 38 zenoh-pico pins — and every file is
/// then made read-only, because a shared inode must never be written.
///
/// The objects come from the checkout's own submodule when it has the commit
/// (no network), else from a store-wide bare mirror under `fetch/git/` fetched
/// by commit. Nested submodules are NOT materialised: `git archive` omits them,
/// and no build reads the ones the store-eligible rows nest (FreeRTOS's
/// third-party ports, NetX Duo's test trees — measured uninitialised in a tree
/// that builds both).
///
/// Built in a sibling temp dir and renamed into place, so a reader sees either
/// no tree or a complete one, and an interrupted run leaves nothing at `dest`.
fn materialise_store_source(
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
    pin: &RecordedPin,
    shallow: bool,
) -> Result<SourceDisposition> {
    materialise_into(&super::store::root(), name, src, workspace, pin, shallow)
}

/// [`materialise_store_source`] against an explicit store root (tests).
fn materialise_into(
    store: &Path,
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
    pin: &RecordedPin,
    shallow: bool,
) -> Result<SourceDisposition> {
    let dest = nros_build_paths::locate::store_path(&locate_row(name, src), store);
    if store_source_present(store, name, src, pin) {
        return Ok(SourceDisposition::AlreadyPresent);
    }
    if dest.exists() {
        bail!(
            "{} exists but is not a materialised copy of {name}@{} (no matching \
             .nros-provenance). Remove it and re-run `nros setup --source {name}`.",
            dest.display(),
            pin.commit
        );
    }
    let parent = dest
        .parent()
        .ok_or_else(|| eyre!("store path {} has no parent", dest.display()))?;
    std::fs::create_dir_all(parent).wrap_err_with(|| format!("create {}", parent.display()))?;

    let repo = object_repo_for(store, name, src, workspace, pin, shallow)?;
    let repo_s = repo.to_string_lossy().into_owned();

    let key = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_owned());
    let staging = parent.join(format!(".{key}.staging-{}", std::process::id()));
    if staging.exists() {
        make_writable(&staging);
        std::fs::remove_dir_all(&staging)
            .wrap_err_with(|| format!("remove {}", staging.display()))?;
    }
    std::fs::create_dir_all(&staging).wrap_err_with(|| format!("create {}", staging.display()))?;
    let tmp_s = staging.to_string_lossy().into_owned();
    // One pipe, `pipefail` so a failed archive is not read as an empty tree.
    sh(
        &[
            "bash",
            "-c",
            "set -o pipefail; git -C \"$1\" archive --format=tar \"$2\" | tar -x -C \"$3\"",
            "nros-materialise",
            &repo_s,
            &pin.commit,
            &tmp_s,
        ],
        None,
    )
    .wrap_err_with(|| format!("git archive {} (source {name})", pin.commit))?;

    let tree = sh_capture_raw(&["git", "-C", &repo_s, "ls-tree", "-r", &pin.commit], None)
        .wrap_err_with(|| format!("git ls-tree {} (source {name})", pin.commit))?;
    hardlink_unchanged(parent, &staging, &tree);
    std::fs::write(staging.join(SOURCE_TREE_FILE), &tree)
        .wrap_err_with(|| format!("write {}", staging.join(SOURCE_TREE_FILE).display()))?;
    Provenance {
        kind: ProvenanceKind::Archive,
        version: src.version.clone(),
        sha256: None,
        post_install: None,
        git_ref: Some(pin.commit.clone()),
        git: Some(pin.url.clone()),
    }
    .write(&staging)?;
    make_read_only(&staging);
    // A DIRECTORY published by rename(2): `atomic_file::atomic_write` is the
    // one spelling for a FILE (check-atomic-sync-writes), and a tree has no
    // per-file equivalent — a reader sees no tree or the whole tree.
    std::fs::rename(&staging, &dest).wrap_err_with(|| {
        format!(
            "move {} into place at {}",
            staging.display(),
            dest.display()
        )
    })?;
    Ok(SourceDisposition::Provisioned)
}

/// The `ref` a materialised store tree records, if `dir` is one.
pub fn read_provenance_ref(dir: &Path) -> Option<String> {
    Provenance::read(dir)
        .filter(|p| p.kind == ProvenanceKind::Archive)
        .and_then(|p| p.git_ref)
}

/// A repository holding `pin.commit`: the checkout's submodule when it already
/// has the object (no network), else the store's bare mirror for `name`,
/// fetched BY COMMIT (pins routinely lag their branch tip; GitHub serves any
/// reachable commit).
fn object_repo_for(
    store: &Path,
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
    pin: &RecordedPin,
    shallow: bool,
) -> Result<PathBuf> {
    let has = |repo: &Path| {
        let r = repo.to_string_lossy();
        sh_capture_raw(
            &[
                "git",
                "-C",
                &r,
                "cat-file",
                "-e",
                &format!("{}^{{commit}}", pin.commit),
            ],
            None,
        )
        .is_ok()
    };
    if let Some(d) = src.dest.as_deref() {
        let co = workspace.join(d);
        if co.join(".git").exists() && has(&co) {
            return Ok(co);
        }
    }
    let mirror = store.join("fetch").join("git").join(format!("{name}.git"));
    let m = mirror.to_string_lossy().into_owned();
    // Issue 1745 — the mirror is shared by EVERY pin of `name`, while the
    // provision lock is per pin (it sits beside the pin's `dest`). Two
    // checkouts at different pins would otherwise fetch into one shallow
    // repository at once — `shallow file has changed since we read it`, the
    // race 1745 measured in a checkout submodule, one directory over. Taken
    // after the per-pin lock and never before it, so the order is fixed.
    std::fs::create_dir_all(store.join("fetch").join("git"))
        .wrap_err_with(|| format!("create the mirror dir for {m}"))?;
    let lock_path = mirror.with_file_name(format!(".{name}.git.nros-fetch.lock"));
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .wrap_err_with(|| format!("open mirror lock {}", lock_path.display()))?;
    lock_exclusive(&lock).wrap_err_with(|| format!("lock {}", lock_path.display()))?;
    // A mirror dir without `HEAD` is a failed `init` (or one interrupted
    // before it wrote anything): re-initialise rather than fetching into a
    // directory that is not a repository forever.
    if !mirror.join("HEAD").is_file() {
        std::fs::create_dir_all(&mirror).wrap_err_with(|| format!("create {m}"))?;
        if let Err(e) = sh(&["git", "init", "-q", "--bare", &m], None) {
            let _ = std::fs::remove_dir_all(&mirror);
            return Err(e).wrap_err_with(|| format!("git init --bare {m} (source {name})"));
        }
    }
    if !has(&mirror) {
        let mut fetch: Vec<&str> = vec!["git", "-C", &m, "fetch", "-q"];
        if shallow {
            fetch.extend(["--depth", "1"]);
        }
        fetch.extend([pin.url.as_str(), pin.commit.as_str()]);
        sh(&fetch, None)
            .wrap_err_with(|| format!("git fetch {} {} (source {name})", pin.url, pin.commit))?;
    }
    Ok(mirror)
}

/// Replace each file in `tmp` whose `(mode, blob, path)` also appears in a
/// sibling pin's tree listing with a hardlink to that sibling's copy. Picks
/// the sibling sharing the most entries. Returns how many were linked; a link
/// that fails (another filesystem) keeps the extracted copy.
fn hardlink_unchanged(parent: &Path, tmp: &Path, tree: &str) -> usize {
    let entries = |listing: &str| -> std::collections::HashSet<String> {
        listing
            .lines()
            .filter(|l| l.starts_with("100644 blob ") || l.starts_with("100755 blob "))
            .map(str::to_owned)
            .collect()
    };
    let mine = entries(tree);
    let Ok(dirs) = std::fs::read_dir(parent) else {
        return 0;
    };
    let best = dirs
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p != tmp
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .filter_map(|p| {
            let listing = std::fs::read_to_string(p.join(SOURCE_TREE_FILE)).ok()?;
            let shared: Vec<String> = entries(&listing).intersection(&mine).cloned().collect();
            Some((shared.len(), p, shared))
        })
        .max_by_key(|(n, _, _)| *n);
    let Some((_, sibling, shared)) = best else {
        return 0;
    };
    let mut linked = 0;
    for line in shared {
        let Some((_, path)) = line.split_once('\t') else {
            continue;
        };
        let (from, to) = (sibling.join(path), tmp.join(path));
        if std::fs::remove_file(&to).is_ok() {
            if std::fs::hard_link(&from, &to).is_ok() {
                linked += 1;
            } else if let Err(e) = std::fs::copy(&from, &to) {
                // The extracted copy is gone and neither link nor copy worked;
                // the caller's archive is incomplete, so say which file.
                eprintln!("nros: could not restore {} ({e})", to.display());
            }
        }
    }
    linked
}

fn walk_files(dir: &Path, f: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if md.is_dir() {
            walk_files(&p, f);
        } else if md.is_file() {
            f(&p, &md);
        }
    }
}

/// Files read-only (a hardlinked inode is shared between pins); directories
/// stay writable, so gc can still remove a tree.
fn make_read_only(dir: &Path) {
    walk_files(dir, &mut |p, md| {
        let mut perm = md.permissions();
        perm.set_readonly(true);
        let _ = std::fs::set_permissions(p, perm);
    });
}

#[allow(clippy::permissions_set_readonly_false)] // undoing our own make_read_only
fn make_writable(dir: &Path) {
    walk_files(dir, &mut |p, md| {
        let mut perm = md.permissions();
        perm.set_readonly(false);
        let _ = std::fs::set_permissions(p, perm);
    });
}

/// Outcome of [`provision_source`] — for the `nros setup` disposition line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceDisposition {
    /// Fetched into `dest` (clone or submodule update).
    Provisioned,
    /// `dest` already present — left untouched (idempotent skip).
    AlreadyPresent,
    /// No fetch step declared (version-only `[source.*]`).
    NoFetch,
    /// `--dry-run`: what would have happened.
    Planned,
}

/// Phase 195.B — provision a `[source.*]` package into its workspace-relative
/// `dest` from index data (never a path baked into the binary). Idempotent: an
/// already-present `dest` is left untouched. Two modes (see
/// [`SourcePackage::provision`]):
///
/// Both modes honor the source's `shallow` (default true → `--depth 1`,
/// fetch-by-SHA so a lagging pin is still a real depth-1 checkout) and
/// `recursive` (default true → descend the source's own nested submodules).
///
/// - **Clone:** shallow → `git init` + `git fetch --depth 1 origin <ref>` +
///   `git checkout FETCH_HEAD` (`ref` may be a sha, so `--branch` can't be
///   used); full → `git clone <git> <dest>` + `git checkout <ref>`. Then, if
///   recursive, `git submodule update --init --recursive [--depth 1]`.
/// - **Submodule:** `git -C <workspace> submodule update --init [--recursive]
///   [--depth 1] -- <submodule>` (inherently idempotent; checks out the
///   superproject's recorded commit, kept in lockstep with the index ref via
///   the SSOT rule).
pub fn provision_source(
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
    dry_run: bool,
    shallow_override: Option<bool>,
) -> Result<SourceDisposition> {
    // Held for the whole provision, and taken BEFORE the presence checks, so
    // a second caller waits and then finds the source present (issue 1775).
    let _lock = if dry_run {
        None
    } else {
        provision_lock(name, src, workspace)?
    };
    let disposition = provision_source_unlocked(name, src, workspace, dry_run, shallow_override)?;
    // Issue #6532 — the archives the tree's own build would download, under
    // the same lock, so a build that finds the tree also finds them.
    if let Some(dir) = provision_source_archives(name, src, dry_run)? {
        super::step_log::say(format!(
            "    {} archive(s) for {name} → {}",
            src.archives.len(),
            dir.display()
        ));
    }
    Ok(disposition)
}

/// Issue 1775 — one provisioner per source at a time, across PROCESSES.
///
/// `check fast` runs its gates in parallel, and in a fresh worktree several of
/// them reach `provision_source` for the same submodule at once. git guards its
/// own state with `shallow.lock` / `index.lock` and FAILS the loser rather than
/// waiting (`Unable to create …/modules/<path>/shallow.lock: File exists`), so
/// whichever gate lost went red for a reason that had nothing to do with what
/// it checks. An advisory `flock` (std `File::lock`) makes the loser WAIT, and
/// because the presence checks run under it, it then finds the work done.
///
/// Where the lock lives is asked, never modelled: a workspace source's under
/// `git rev-parse --git-path` (per worktree, which is exactly the scope of the
/// race — the submodule gitdirs live there too, and a lock file in the work
/// tree would show up in `git status`); a STORE source's, and any source of
/// an installed SDK root (issue 1304 — no repository), beside its `dest`.
fn provision_lock(
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
) -> Result<Option<std::fs::File>> {
    if matches!(src.provision(), SourceProvision::None) {
        return Ok(None);
    }
    // An INSTALLED SDK root (issue 1304) records its pins as data and is no
    // repository; asking git there would find whatever repository happens to
    // ENCLOSE it. It locks beside the dest, like the store.
    let installed_root = match src.submodule.as_deref() {
        Some(_) => recorded_pin(workspace, name)?.is_some(),
        None => false,
    };
    let path = if src.location == SourceLocation::Store || installed_root {
        // The store is SHARED between checkouts, so a per-worktree lock would
        // not serialise two of them; the lock sits beside the store `dest`.
        let dest = source_dir_of(name, src, workspace)
            .or_else(|| src.submodule.as_deref().map(|sub| workspace.join(sub)));
        let Some(dest) = dest else {
            return Ok(None);
        };
        let base = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_owned());
        dest.with_file_name(format!(".{base}.nros-provision.lock"))
    } else {
        let ws = workspace.to_string_lossy();
        let rel = format!("nros-provision/{name}.lock");
        match sh_capture(
            &[
                "git",
                "-C",
                &ws,
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                &rel,
            ],
            None,
        ) {
            Ok(out) => PathBuf::from(out.trim()),
            Err(_) => return Ok(None),
        }
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .wrap_err_with(|| format!("create provision lock dir {}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .wrap_err_with(|| format!("open provision lock {}", path.display()))?;
    lock_exclusive(&file).wrap_err_with(|| format!("lock {} (source {name})", path.display()))?;
    Ok(Some(file))
}

fn provision_source_unlocked(
    name: &str,
    src: &SourcePackage,
    workspace: &Path,
    dry_run: bool,
    shallow_override: Option<bool>,
) -> Result<SourceDisposition> {
    // `--full` / `--shallow` (per-invocation) wins over the index `shallow`.
    let shallow = shallow_override.unwrap_or(src.shallow);
    match src.provision() {
        SourceProvision::None => Ok(SourceDisposition::NoFetch),
        SourceProvision::Submodule => {
            let path = src.submodule.as_deref().expect("submodule mode has a path");
            // Issue 2447 — a dry run answers "would provision" only for what a
            // real run WOULD provision. It used to return before any presence
            // check, so a fully provisioned store read as four sources to
            // fetch. Each arm below asks the same predicate its real run asks,
            // and stops before the first side effect.
            //
            // RFC-0103 D5 — a store-first source is materialised into the
            // store, in a checkout and an installed root alike; only WHERE the
            // pin is read differs (the root's own index when it has no `.git`).
            if src.location == SourceLocation::Store {
                let pin = match recorded_pin(workspace, name)? {
                    Some(p) => p,
                    None => RecordedPin {
                        url: src.git.clone().ok_or_else(|| {
                            eyre!("source '{name}' is a store submodule with no `git`")
                        })?,
                        commit: src.git_ref.clone().ok_or_else(|| {
                            eyre!("source '{name}' is a store submodule with no `ref`")
                        })?,
                    },
                };
                if dry_run {
                    return Ok(planned_unless(store_source_present(
                        &super::store::root(),
                        name,
                        src,
                        &pin,
                    )));
                }
                return materialise_store_source(name, src, workspace, &pin, shallow);
            }
            // Issue 1304 — an INSTALLED SDK root has no gitlinks to read: the
            // release staged it with `git archive`, which drops them, and
            // recorded each one as data instead. Everything below this branch
            // is a checkout's arm, and a checkout never carries the file.
            if let Some(pin) = recorded_pin(workspace, name)? {
                if dry_run {
                    return Ok(planned_unless(recorded_pin_present(
                        &workspace.join(path),
                        &pin,
                        src.recursive,
                    )));
                }
                return provision_at_recorded_pin(
                    name,
                    path,
                    &pin,
                    workspace,
                    shallow,
                    src.recursive,
                );
            }
            // RFC-0099 D6 — already at the recorded pin? Then there is nothing
            // to fetch and nothing to check out, so do neither. This is the
            // same answer the clone arm has always given for a populated
            // `dest`, arriving late to the arm that needed it most.
            if dry_run {
                return Ok(planned_unless(submodule_is_present(
                    workspace,
                    path,
                    src.recursive,
                )));
            }
            if submodule_is_present(workspace, path, src.recursive) {
                // The 0833 refspec repair still runs. It is not part of
                // provisioning the CHECKOUT — it widens a `--depth 1` clone's
                // single-branch refspec so the submodule's declared branch can
                // ever be fetched — and a clean `submodule status` says nothing
                // about that config. Its comment below records that it is
                // reached "including the already-initialised no-op, which is
                // what makes an older tree self-heal": that population is
                // EXACTLY the one this skip creates, so dropping it here would
                // silently retire the heal for every tree it was written for.
                // Cost is four `git config` reads on an already-healed tree,
                // against the 153 s of fetching this returns early from.
                ensure_submodule_branch_refspec(workspace, path, shallow)?;
                return Ok(SourceDisposition::AlreadyPresent);
            }
            // Issue 1621 — a provision that FAILS removes what it created.
            // In a linked worktree a half-made submodule left `<path>/.git`
            // naming a module dir that did not exist, after which `git status`
            // failed for the whole worktree and it could not commit. What
            // existed before the step is left alone — except a gitlink that
            // already names no repository, which an older CLI left behind and
            // which nothing can use.
            heal_dangling_gitlink(&workspace.join(path));
            let before = SubmoduleBefore::take(workspace, path);
            if let Err(e) =
                update_workspace_submodule(name, path, workspace, src.recursive, shallow)
            {
                let undone = before.undo();
                if undone.is_empty() {
                    return Err(e);
                }
                return Err(e).wrap_err_with(|| {
                    format!(
                        "provision of {path} failed; removed what it created: {}",
                        undone.join(", ")
                    )
                });
            }
            // Issue 0833 follow-on — `--depth 1` clones single-branch, so a
            // submodule declaring a non-`main` branch could not resolve it.
            // Runs on every provision, including the already-initialised
            // no-op, which is what makes an older tree self-heal.
            ensure_submodule_branch_refspec(workspace, path, shallow)?;
            Ok(SourceDisposition::Provisioned)
        }
        SourceProvision::Clone => {
            // The index is USER-EDITABLE, so a malformed entry is an input
            // error reported to somebody who typed a provisioning command — not
            // an unreachable state. `SdkIndex::validate` rejects both of these
            // before we get here; if one ever arrives, say which source and
            // which key, the way every other failure in this file does.
            let git = src
                .git
                .as_deref()
                .ok_or_else(|| eyre!("source '{name}' is in clone mode but has no `git` url"))?;
            let git_ref = src
                .git_ref
                .as_deref()
                .ok_or_else(|| eyre!("source '{name}' is in clone mode but has no `ref`"))?;
            // ASK THE ONE DERIVATION. This read `dest` directly and panicked
            // with `expect("clone mode has a dest")` — which is exactly what a
            // `location = "store"` source has no `dest` to give, because
            // phase-440 removed it so the store path could not be spelled
            // twice, and `validate` REFUSES an authored one.
            //
            // `rosidl` is that source and rides `[rmw.cyclonedds]`, so
            // `nros setup <board> --rmw cyclonedds` provisioned six packages
            // and then aborted on the seventh, on any host that did not already
            // have the tree (issue 1276).
            let dest_abs = source_dir_of(name, src, workspace).ok_or_else(|| {
                eyre!(
                    "source '{name}' is in clone mode but nothing says where it                      lives: location = \"workspace\" needs a `dest`, and                      location = \"store\" derives one from name + version"
                )
            })?;
            // Idempotent: a present, non-empty dest is left as-is (don't clobber
            // a contributor checkout / in-progress work). `nros setup` on a
            // fresh tree provisions; a populated tree is a skip.
            let present = dest_abs
                .read_dir()
                .map(|mut d| d.next().is_some())
                .unwrap_or(false);
            if present {
                return Ok(SourceDisposition::AlreadyPresent);
            }
            if dry_run {
                return Ok(SourceDisposition::Planned);
            }
            if let Some(parent) = dest_abs.parent() {
                std::fs::create_dir_all(parent)
                    .wrap_err_with(|| format!("create source dest parent {}", parent.display()))?;
            }
            let dest_str = dest_abs.to_string_lossy();
            if shallow {
                // Shallow clone of a possibly-SHA `ref`: `git clone --branch`
                // can't take a sha, so init + fetch-by-ref at depth 1 (works for
                // sha/tag/branch via the server's reachable-SHA support) + check
                // out the fetched commit (detached, same as a sha checkout).
                sh(&["git", "init", "-q", &dest_str], None)
                    .wrap_err_with(|| format!("git init {dest_str} (source {name})"))?;
                sh(
                    &["git", "-C", &dest_str, "remote", "add", "origin", git],
                    None,
                )
                .wrap_err_with(|| format!("git remote add (source {name})"))?;
                sh(
                    &[
                        "git", "-C", &dest_str, "fetch", "-q", "--depth", "1", "origin", git_ref,
                    ],
                    None,
                )
                .wrap_err_with(|| format!("git fetch --depth 1 {git_ref} (source {name})"))?;
                sh(
                    &["git", "-C", &dest_str, "checkout", "-q", "FETCH_HEAD"],
                    None,
                )
                .wrap_err_with(|| format!("git checkout FETCH_HEAD (source {name})"))?;
            } else {
                sh(&["git", "clone", git, &dest_str], None)
                    .wrap_err_with(|| format!("git clone {git} (source {name})"))?;
                sh(&["git", "-C", &dest_str, "checkout", git_ref], None)
                    .wrap_err_with(|| format!("git checkout {git_ref} (source {name})"))?;
            }
            if src.recursive {
                // A cloned source may carry its own nested submodules.
                let mut sub: Vec<&str> = vec![
                    "git",
                    "-C",
                    &dest_str,
                    "submodule",
                    "update",
                    "--init",
                    "--recursive",
                ];
                if shallow {
                    sub.push("--depth");
                    sub.push("1");
                }
                sh(&sub, None).wrap_err_with(|| {
                    format!("git submodule update --recursive (source {name})")
                })?;
            }
            Ok(SourceDisposition::Provisioned)
        }
    }
}

/// How a store archive is unpacked, read off its URL.
///
/// Every dist and source tarball the index ships is one of these
/// (`every_shipped_archive_has_an_unpack_path`), and each kind either unpacks
/// in-process or names the host programs `nros setup` asks for before it
/// downloads anything. A URL of no known kind is refused before the download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveKind {
    /// `.zip`, or a Python wheel (`.whl`, which is a zip): unpacked in-process.
    Zip,
    TarZst,
    TarXz,
    TarGz,
    /// A Debian package (`.deb`, an `ar` archive): its `data.tar.*` member is
    /// taken out in-process and unpacked by `tar`. For an upstream that ships
    /// only distribution packages (picolibc's prebuilt target libraries).
    Deb,
}

impl ArchiveKind {
    pub(crate) fn of(url: &str) -> Option<Self> {
        let url = url.split(['?', '#']).next().unwrap_or(url);
        [
            (".zip", ArchiveKind::Zip),
            (".whl", ArchiveKind::Zip),
            (".tar.zst", ArchiveKind::TarZst),
            (".tzst", ArchiveKind::TarZst),
            (".tar.xz", ArchiveKind::TarXz),
            (".txz", ArchiveKind::TarXz),
            (".tar.gz", ArchiveKind::TarGz),
            (".tgz", ArchiveKind::TarGz),
            (".deb", ArchiveKind::Deb),
        ]
        .into_iter()
        .find_map(|(suffix, kind)| url.ends_with(suffix).then_some(kind))
    }

    /// The host programs the unpack runs. Empty: in-process.
    pub(crate) fn host_programs(self) -> &'static [&'static str] {
        match self {
            ArchiveKind::Zip => &[],
            ArchiveKind::TarZst => &["tar", "zstd"],
            ArchiveKind::TarXz => &["tar", "xz"],
            ArchiveKind::TarGz => &["tar", "gzip"],
            // Today's packages compress their data member with zstd (a
            // `data.tar.xz` member would need `xz`; the unpack names it then).
            ArchiveKind::Deb => &["tar", "zstd"],
        }
    }
}

/// The package that provides `program` under `manager`.
fn unpack_program_package(manager: &str, program: &str) -> String {
    match (manager, program) {
        ("apt", "xz") => "xz-utils".to_string(),
        (_, p) => p.to_string(),
    }
}

/// Refuse, before any download, an archive whose unpack needs a host program
/// that is not on PATH, naming its package for this host's manager.
fn require_unpack_tools(url: &str) -> Result<ArchiveKind> {
    let Some(kind) = ArchiveKind::of(url) else {
        bail!(
            "nros setup cannot unpack {url}: not a .zip, .whl, .tar.zst, .tar.xz, .tar.gz or .deb"
        );
    };
    let missing: Vec<&str> = kind
        .host_programs()
        .iter()
        .copied()
        .filter(|p| !command_on_path(p))
        .collect();
    if !missing.is_empty() {
        let remedy = crate::cmd::setup::detect_package_manager()
            .map(|m| {
                let pkgs: Vec<String> = missing
                    .iter()
                    .map(|p| unpack_program_package(m, p))
                    .collect();
                crate::cmd::setup::native_install_command(m, &pkgs)
            })
            .unwrap_or_else(|| format!("install {} with your package manager", missing.join(", ")));
        bail!(
            "unpacking {url} needs {}, which is not on PATH. Install it:\n  {remedy}\n\
             (or run `nros setup --system`)",
            missing.join(" and ")
        );
    }
    Ok(kind)
}

/// Unpack a Debian package's `data.tar.*` member into `dest`: the member is
/// read out of the `ar` archive in-process and handed to `tar`, which reads
/// its compression from the member's own bytes.
fn undeb(archive: &Path, dest: &Path) -> Result<()> {
    use object::read::archive::ArchiveFile;
    let bytes = std::fs::read(archive).wrap_err_with(|| format!("read {}", archive.display()))?;
    let ar = ArchiveFile::parse(bytes.as_slice())
        .map_err(|e| eyre!("{}: not an ar archive ({e})", archive.display()))?;
    let mut data = None;
    for member in ar.members() {
        let member = member.map_err(|e| eyre!("{}: {e}", archive.display()))?;
        let name = String::from_utf8_lossy(member.name())
            .trim_end_matches('/')
            .to_string();
        if name.starts_with("data.tar") {
            let body = member
                .data(bytes.as_slice())
                .map_err(|e| eyre!("{}: {e}", archive.display()))?;
            data = Some((name, body.to_vec()));
            break;
        }
    }
    let Some((name, body)) = data else {
        bail!(
            "{}: no data.tar member (not a Debian package?)",
            archive.display()
        );
    };
    let tarball = archive.with_extension(&name);
    std::fs::write(&tarball, &body).wrap_err_with(|| format!("write {}", tarball.display()))?;
    std::fs::create_dir_all(dest).wrap_err_with(|| format!("create {}", dest.display()))?;
    let r = sh(
        &[
            "tar",
            "-xf",
            &tarball.to_string_lossy(),
            "-C",
            &dest.to_string_lossy(),
        ],
        None,
    );
    let _ = std::fs::remove_file(&tarball);
    r
}

/// Unpack a zip into `dest`, in-process, keeping each entry's unix mode.
fn unzip(archive: &Path, dest: &Path) -> Result<()> {
    let file =
        std::fs::File::open(archive).wrap_err_with(|| format!("open {}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file)
        .wrap_err_with(|| format!("read {} as a zip", archive.display()))?;
    std::fs::create_dir_all(dest).wrap_err_with(|| format!("create {}", dest.display()))?;
    zip.extract(dest)
        .wrap_err_with(|| format!("unpack {} into {}", archive.display(), dest.display()))
}

/// True when `cmd` is executable on PATH (issue 0385 — probe `zstd` before an
/// unpack that would otherwise fail deep inside `tar`).
fn command_on_path(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub(crate) fn sh(args: &[&str], cwd: Option<&Path>) -> Result<()> {
    sh_with_toolchain(args, cwd, None)
}

#[cfg(test)]
thread_local! {
    /// Every command this thread spawned, so a test can assert which ones a
    /// fast path issued — and, more to the point, which ones it did NOT
    /// (RFC-0099 D6).
    ///
    /// THREAD-LOCAL rather than a global with a lock: provisioning runs
    /// synchronously on the caller's thread and cargo gives each test its own,
    /// so two tests can never see each other's entries and none has to
    /// serialise against the others.
    static COMMAND_LOG: std::cell::RefCell<Vec<Vec<String>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn record_command(args: &[&str]) {
    COMMAND_LOG.with(|log| {
        log.borrow_mut()
            .push(args.iter().map(|a| (*a).to_string()).collect())
    });
}

/// Compiled out of the shipped binary: provisioning spawns no differently for
/// having been observed.
#[cfg(not(test))]
#[inline]
fn record_command(_args: &[&str]) {}

/// Drain this thread's command log, each entry joined back into a command line.
#[cfg(test)]
fn take_command_log() -> Vec<String> {
    COMMAND_LOG
        .with(|log| std::mem::take(&mut *log.borrow_mut()))
        .into_iter()
        .map(|a| a.join(" "))
        .collect()
}

/// Issue 0374 direction 4 — run a source recipe under a CHOSEN Rust toolchain.
///
/// A source recipe runs with its cwd inside the upstream checkout, and rustup
/// resolves the toolchain from the directory it is invoked in. zenoh 1.7.2
/// carries `rust-toolchain.toml` `channel = "1.85.0"`, so `nros setup linux`
/// silently downloads a SECOND toolchain — measured in 0374 as
/// `info: syncing channel updates for '1.85.0-…'` on a host that already had
/// the nano-ros pin, and this host still carries that 1.85.0 as a result.
///
/// Setting `RUSTUP_TOOLCHAIN` overrides the directory's pin for that command
/// only. It is a per-recipe opt-out (`respect_toolchain = true`) because a
/// recipe MAY legitimately need its own pin — a nightly-only crate cannot be
/// built by a stable pin, and forcing one would turn a working recipe into a
/// compile error.
fn sh_with_toolchain(args: &[&str], cwd: Option<&Path>, toolchain: Option<&str>) -> Result<()> {
    let (cmd, rest) = args.split_first().ok_or_else(|| eyre!("empty command"))?;
    record_command(args);
    let mut c = store_command(cmd);
    c.args(rest);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    if let Some(tc) = toolchain {
        c.env("RUSTUP_TOOLCHAIN", tc);
    }
    if is_network_fetch(args) {
        if *cmd == "git" {
            for (var, value) in [
                ("GIT_HTTP_LOW_SPEED_LIMIT", GIT_LOW_SPEED_BYTES),
                ("GIT_HTTP_LOW_SPEED_TIME", GIT_LOW_SPEED_SECS),
            ] {
                if std::env::var_os(var).is_none() {
                    c.env(var, value);
                }
            }
        }
        return run_fetch(args, c);
    }
    // Routed through the step's sink when a session is executing this step
    // (phase-447 E3), so a concurrent install's `tar`/`git`/`make` output
    // lands in plan order instead of interleaving; inherited stdio otherwise.
    let status = super::step_log::status(&mut c).wrap_err_with(|| format!("spawn {cmd}"))?;
    if !status.success() {
        bail!("`{}` failed ({status})", args.join(" "));
    }
    Ok(())
}

/// How many times a fetch that fails on the NETWORK runs before its failure
/// stands (issue 2129).
const FETCH_ATTEMPTS: u32 = 4;

/// The wait before the first retry; it doubles after each, so a network
/// failure is retried over 10 + 20 + 40 = 70 s. GitHub #7131 measured the
/// window this has to cover: on 2026-12-18 GitHub refused or stalled fetches
/// for ~7 min at a stretch, and the old 5 s start (15 s in all) gave up
/// inside one refusal.
const FETCH_BACKOFF: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(10)
} else {
    std::time::Duration::from_secs(10)
};

/// A git transfer slower than this many bytes a second for
/// [`GIT_LOW_SPEED_SECS`] is abandoned, so a stalled fetch ends as a network
/// failure the retry repairs. GitHub #7131: on 2026-12-18 each stalled clone
/// held its job for 5 min before git gave up. Applied only when the caller's
/// environment does not set `GIT_HTTP_LOW_SPEED_*` itself.
const GIT_LOW_SPEED_BYTES: &str = "1000";
const GIT_LOW_SPEED_SECS: &str = "60";

/// How long, in total, a fetch keeps waiting out a SERVER-side failure (HTTP
/// 429 or 5xx) before its failure stands (issue 2369). A GitHub release 504
/// lasts minutes, not seconds: on 2026-11-09 the same URLs failed all three
/// attempts of the 15 s network budget twice and answered 200 minutes later,
/// and each time a merge-queue batch was ejected. Five minutes covers that
/// window and is still a bound, so a real outage fails.
const SERVER_OUTAGE_BUDGET: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(100)
} else {
    std::time::Duration::from_secs(300)
};

/// The longest single wait while a server-side failure lasts: the doubling
/// stops here, so a long outage is polled once a minute, not at 160 s gaps.
const SERVER_OUTAGE_MAX_WAIT: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(20)
} else {
    std::time::Duration::from_secs(60)
};

/// Whether `args` reaches the network: a `git fetch`/`clone`/`ls-remote`, a
/// `git submodule update` (which fetches), or `curl`. Decided here, inside the
/// one command runner, so every fetch the store issues gets the retry without a
/// second spelling at its call site (issue 2129 found eight).
fn is_network_fetch(args: &[&str]) -> bool {
    match args.split_first() {
        Some((&"curl", _)) => true,
        Some((&"git", rest)) => {
            // Skip `-C <dir>` and `-c <k=v>` to reach the subcommand.
            let mut words = rest.iter();
            while let Some(w) = words.next() {
                match *w {
                    "-C" | "-c" => {
                        words.next();
                    }
                    "fetch" | "clone" | "ls-remote" => return true,
                    "submodule" => return words.any(|w| *w == "update"),
                    _ => return false,
                }
            }
            false
        }
        _ => false,
    }
}

/// Why a failed fetch is worth retrying, which decides how long to keep
/// trying. `None` (a missing tag or commit: `couldn't find remote ref`, `not
/// our ref`, an HTTP 404) fails at once: retrying it only delays the real
/// error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transient {
    /// The network between us and the server failed (DNS, a reset, a
    /// timeout): a blip, so [`FETCH_ATTEMPTS`] tries over seconds.
    Network,
    /// The server answered and said it cannot serve now (HTTP 429 or 5xx):
    /// an outage window of minutes, so [`SERVER_OUTAGE_BUDGET`] (issue 2369).
    ServerOutage,
}

fn transient_failure(output: &str) -> Option<Transient> {
    const SERVER: &[&str] = &[
        "returned error: 429",
        "returned error: 500",
        "returned error: 502",
        "returned error: 503",
        "returned error: 504",
    ];
    const NETWORK: &[&str] = &[
        "Could not resolve host",
        "Could not resolve proxy",
        "Temporary failure in name resolution",
        "Failed to connect to",
        "Connection timed out",
        "Operation timed out",
        "Connection reset by peer",
        "Connection refused",
        "The remote end hung up unexpectedly",
        "early EOF",
        "RPC failed",
        "gnutls_handshake() failed",
        "SSL_ERROR_SYSCALL",
        "returned error: 408",
        // GitHub #7131 -- the 2026-12-18 outage's wording, none of which
        // matched above, so each failed on its first attempt.
        "SSL connection timeout",
        "bad pack header",
        "GnuTLS recv error",
        "TLS connection was non-properly terminated",
        "unexpected disconnect while reading sideband packet",
        // GitHub #7284 -- curl's own wording, as cargo prints it when a
        // crate download fails (`[6] Couldn't resolve host name`).
        "Couldn't resolve host",
        "Couldn't connect to server",
        "Timeout was reached",
    ];
    if SERVER.iter().any(|m| output.contains(m)) {
        Some(Transient::ServerOutage)
    } else if NETWORK.iter().any(|m| output.contains(m)) || curl_network_exit(output) {
        Some(Transient::Network)
    } else {
        None
    }
}

/// curl's exit codes for a transfer the NETWORK broke, which a retry can fix
/// (issue 2966). Matching curl's message text alone missed two of them: a
/// release nightly lost three jobs to `curl: (56) Connection died, tried 5
/// times before giving up` (HTTP/2's wording, not the HTTP/1 `Recv failure`
/// the list knew), and `curl: (18) transfer closed with N bytes remaining`
/// was never in it. The code is curl's stable contract; the text is not.
///
/// 5/6 resolve, 7 connect, 16 HTTP/2 framing, 18 partial file, 28 timeout,
/// 35 TLS handshake, 52 empty reply, 55 send, 56 receive, 92 HTTP/2 stream.
/// Not 22 (an HTTP status, classified by its number above) and not 33 (the
/// server cannot resume; [`download`] restarts that one itself).
const CURL_NETWORK_EXITS: &[u32] = &[5, 6, 7, 16, 18, 28, 35, 52, 55, 56, 92];

/// Whether `output` carries a `curl: (N)` line whose `N` is a network exit.
fn curl_network_exit(output: &str) -> bool {
    output.match_indices("curl: (").any(|(i, m)| {
        let rest = &output[i + m.len()..];
        rest.split_once(')')
            .and_then(|(n, _)| n.parse::<u32>().ok())
            .is_some_and(|n| CURL_NETWORK_EXITS.contains(&n))
    })
}

/// Run a network fetch, retrying it while it fails transiently. A network
/// failure gets [`FETCH_ATTEMPTS`] tries (issue 2129: one DNS failure while
/// fetching Corrosion's source stopped a hosted-runner job that had passed on
/// the seven nights before). A server-side failure is retried until
/// [`SERVER_OUTAGE_BUDGET`] of waiting is spent (issue 2369: a GitHub release
/// 504 outlasted the network budget and ejected merge-queue batches).
pub(crate) fn run_fetch(args: &[&str], mut c: std::process::Command) -> Result<()> {
    let line = args.join(" ");
    let mut wait = FETCH_BACKOFF;
    let mut waited = std::time::Duration::ZERO;
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        if attempt > 1 {
            record_command(args);
        }
        let (status, output) = super::step_log::status_keeping_output(&mut c)
            .wrap_err_with(|| format!("spawn {}", args[0]))?;
        if status.success() {
            return Ok(());
        }
        let kind = transient_failure(&output);
        let retry = match kind {
            None => false,
            Some(Transient::Network) => attempt < FETCH_ATTEMPTS,
            Some(Transient::ServerOutage) => {
                wait = wait.min(SERVER_OUTAGE_MAX_WAIT);
                waited + wait <= SERVER_OUTAGE_BUDGET
            }
        };
        if !retry {
            // Issue 2369 -- an outage that outlasted its budget is the
            // SERVER's failure, not a missing file and not this change: say
            // so, so a red merge-queue entry reads as a re-run, not a bug.
            if kind == Some(Transient::ServerOutage) && attempt > 1 {
                bail!(
                    "`{line}` failed ({status}): the server kept answering HTTP 429/5xx \
                     for {attempt} attempts over {}s, the whole wait budget ({}s). That \
                     is an outage at the host, not a missing file; re-run when it \
                     recovers.",
                    waited.as_secs(),
                    SERVER_OUTAGE_BUDGET.as_secs()
                );
            }
            if attempt > 1 {
                bail!(
                    "`{line}` failed ({status}) after {attempt} attempts over {}s",
                    waited.as_secs()
                );
            }
            bail!("`{line}` failed ({status})");
        }
        let why = match kind {
            Some(Transient::ServerOutage) => format!(
                "the server is not serving (HTTP 429/5xx; waiting up to {}s in all)",
                SERVER_OUTAGE_BUDGET.as_secs()
            ),
            _ => format!("a network error (attempt {attempt}/{FETCH_ATTEMPTS})"),
        };
        super::step_log::say(format!(
            "nros setup: `{line}` failed: {why}; retrying in {}s",
            wait.as_secs_f32()
        ));
        std::thread::sleep(wait);
        waited += wait;
        wait *= 2;
    }
}

/// Download `url` to `dest` — the ONE spelling of a store fetch (a prebuilt
/// dist and a source tarball used to carry a copy each).
///
/// `curl --silent --show-error` is right for a short fetch and wrong for a long
/// one: a 1.4 GB Zephyr SDK was fifteen minutes of a log that looked hung
/// (issue 1266). So curl stays silent — its own progress bar is a
/// carriage-return repaint, one very long line in a CI log — and
/// [`super::step_log::watch_download`] prints a byte-count line once the fetch
/// has run long enough to need one. `cmd/setup.rs::fetch_index` is not this: it
/// fetches a small TOML with fail-fast timeouts, and stays silent on purpose.
///
/// A transient failure is retried by [`run_fetch`], and each retry RESUMES the
/// partial file (`-C -`) rather than starting over (issue 2966): a 1.4 GB
/// asset cut off at 90% costs the last 10% again, not the whole thing. A
/// partial left by an EARLIER run is removed first, because nothing says it
/// came from this URL. A server that cannot resume (curl exit 33, or an HTTP
/// 416) gets one fresh download. Callers verify the sha256 after, as before:
/// a resume that spliced two different files is a checksum failure, never an
/// install.
pub(crate) fn download(url: &str, dest: &Path) -> Result<()> {
    download_with(url, dest, &[])
}

/// [`download`] with extra curl arguments (`--proto =https` for a URL this
/// build chose, as `rustup-init`'s is).
pub(crate) fn download_with(url: &str, dest: &Path, extra: &[&str]) -> Result<()> {
    let what = url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(url);
    let _ = std::fs::remove_file(dest);
    let fetch = |resume: bool| {
        let dest_s = dest.to_string_lossy();
        let mut args = vec!["curl", "-L", "--fail", "--silent", "--show-error"];
        if resume {
            args.extend(["-C", "-"]);
        }
        args.extend_from_slice(extra);
        args.extend(["-o", &dest_s, url]);
        super::step_log::watch_download(
            dest,
            what,
            super::step_log::ProgressPolicy::DEFAULT,
            std::time::Duration::from_secs(1),
            || sh(&args, None),
        )
    };
    match fetch(true) {
        Err(e) if resume_refused(&e) => {
            let _ = std::fs::remove_file(dest);
            fetch(false)
        }
        r => r,
    }
}

/// Whether a resumed download failed because the server cannot resume:
/// curl's exit 33 (it ignored the Range) or HTTP 416 (nothing past the
/// partial's end).
fn resume_refused(e: &eyre::Report) -> bool {
    let msg = format!("{e:#}");
    msg.contains("exit status: 33") || msg.contains("returned error: 416")
}

/// The workspace's pinned Rust channel, read from `rust-toolchain.toml`.
///
/// `None` when it cannot be read or carries no `channel` — in which case source
/// recipes keep their previous behaviour (the checkout's own pin wins), because
/// guessing a toolchain is worse than the extra download this avoids.
pub fn workspace_rust_channel(workspace: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(workspace.join("rust-toolchain.toml")).ok()?;
    let value: toml::Value = toml::from_str(&raw).ok()?;
    value
        .get("toolchain")?
        .get("channel")?
        .as_str()
        .map(str::to_string)
}

/// Run a command and capture trimmed stdout (for reading a gitlink SHA, etc.).
pub(crate) fn sh_capture(args: &[&str], cwd: Option<&Path>) -> Result<String> {
    Ok(sh_capture_raw(args, cwd)?.trim().to_string())
}

/// Run a command and capture stdout VERBATIM.
///
/// Separate from [`sh_capture`] because `git submodule status` encodes its
/// answer in COLUMN 0 — a leading space means "at the recorded pin" — and a
/// trim eats exactly that character on the first line. Reading the trimmed
/// form there is not a near miss: every clean submodule reads as `+`, the
/// fast skip never fires, and the bug is invisible because the fallback is
/// the old (correct, slow) behaviour.
/// The process every provisioning command runs in — issue 1659.
///
/// Both runners above spawn `git init <store dir>`, `git -C <dir> fetch` and
/// `git -C <workspace> submodule update`, and run tools (`make`, `cmake`,
/// `cargo`) that spawn git themselves. An inherited `GIT_DIR` — a git hook,
/// `git bisect run` — overrides `-C` and the path argument alike, so that
/// `git init` would rewrite the CALLER's repository instead of building a
/// store checkout (issue 0986's hazard, one language over). Provisioning never
/// means the repository the environment names, so every command it spawns,
/// git or not, gets the inherited repository-local git environment removed.
fn store_command(cmd: &str) -> Command {
    let mut c = Command::new(cmd);
    crate::source_stamp::nros_clear_inherited_git_env(&mut c);
    c
}

fn sh_capture_raw(args: &[&str], cwd: Option<&Path>) -> Result<String> {
    let (cmd, rest) = args.split_first().ok_or_else(|| eyre!("empty command"))?;
    record_command(args);
    let mut c = store_command(cmd);
    c.args(rest);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    let out = c.output().wrap_err_with(|| format!("spawn {cmd}"))?;
    if !out.status.success() {
        bail!("`{}` failed ({})", args.join(" "), out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod phase365_tool_dir_tests {
    use super::*;
    use crate::orchestration::sdk_index::SdkIndex;

    fn repo_index() -> SdkIndex {
        // The real index, so this test tracks the shipped pins rather than a
        // fixture that can agree with a stale copy of them.
        let idx =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        SdkIndex::load(&idx).expect("load nros-sdk-index.toml")
    }

    /// phase-365 W1 — the constructor and the INSTALLER must be one function.
    ///
    /// `nros setup` computes its destination as
    /// `tool_prefix(&store_root(), name, &tool.version)`. If `tool_dir` ever
    /// derives anything else, consumers look where nothing was installed — the
    /// two-spellings failure this phase exists to remove, reintroduced at its
    /// own root.
    ///
    /// issue 1259 splits the two questions rather than weakening this one:
    /// `tool_install_prefix` is what setup writes, `tool_dir` is what a consumer
    /// reads, and where a `subdir` is declared they differ by exactly it. Both
    /// halves are asserted, so a `subdir` that names a directory the installer
    /// does not create still fails here — and the version substitution is
    /// checked, since a literal `{version}` reaching a path is the drift the key
    /// exists to prevent.
    #[test]
    fn tool_dir_matches_where_setup_installs_for_every_pinned_tool() {
        let index = repo_index();
        let root = store_root();
        assert!(!index.tool.is_empty(), "index declares no tools");
        for (name, tool) in &index.tool {
            let installed = tool_prefix(&root, name, &tool.version);
            assert_eq!(
                installed,
                tool_install_prefix(&index, name).unwrap(),
                "`{name}`: the installer's destination must be one derivation"
            );
            let resolved = tool_dir(&index, name)
                .unwrap_or_else(|| panic!("tool_dir returned None for pinned tool `{name}`"));
            assert_eq!(
                tool.root_of(&installed),
                resolved,
                "`{name}`: setup installs to {} but tool_dir resolves {}",
                installed.display(),
                resolved.display()
            );
            assert!(
                resolved.starts_with(&installed),
                "`{name}`: subdir {:?} escaped the install prefix",
                tool.subdir
            );
            assert!(
                !resolved.to_string_lossy().contains('{'),
                "`{name}`: {} still holds an unsubstituted placeholder",
                resolved.display()
            );
        }
    }

    /// `NROS_CODEGEN_VERSION` at a commit cut before `codegen_version.range`
    /// existed, through `scripts/lib/codegen_range.py --legacy-rs`: the one
    /// reader of an old `codegen_version.rs`. `None` when the commit or the
    /// file is not in this clone.
    fn legacy_codegen_at(repo: &std::path::Path, git_ref: &str) -> Option<u32> {
        use std::io::Write as _;
        const LEGACY_RS: &str = "packages/core/nros-core/src/codegen_version.rs";
        let shown = nros_build_paths::git_env::nros_git_command("git")
            .arg("-C")
            .arg(repo)
            .args(["show", &format!("{git_ref}:{LEGACY_RS}")])
            .output()
            .ok()?;
        if !shown.status.success() {
            return None;
        }
        let mut child = std::process::Command::new("python3")
            .arg(repo.join("scripts/lib/codegen_range.py"))
            .args(["--legacy-rs", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn python3 for the legacy codegen reader");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(&shown.stdout)
            .expect("feed the legacy reader");
        let out = child.wait_with_output().expect("legacy reader");
        assert!(
            out.status.success(),
            "the legacy reader could not read {LEGACY_RS} at `{git_ref}`"
        );
        let text = String::from_utf8_lossy(&out.stdout);
        let max = text.split_whitespace().nth(1).expect("`<min> <max>`");
        Some(max.parse().expect("a number"))
    }

    /// phase-431 W3 — the index's `nros` smoke check asserts the CODEGEN
    /// VERSION, because what a CLI emits is what makes it safe to install, so
    /// `smoke` runs `bin/nros --codegen-version` rather than `--version`.
    ///
    /// The number describes the PINNED release, not this tree. RFC-0097 D7
    /// decoupled them: a release records its own `codegen`, and the runtime
    /// accepts a range (`NROS_CODEGEN_VERSION_MIN..=NROS_CODEGEN_VERSION`). This
    /// test used to bind the row to the codegen the TREE emits, so the tree's
    /// 14 -> 15 bump (phase-498 W3) was answered by editing the row to 15 while
    /// it still pinned `0.5.0-nros2`, which emits 14: `nros setup --tool nros`
    /// then built that release and failed its own smoke check.
    ///
    /// Two bindings, both against the row:
    /// 1. the pinned release's codegen is one this tree's runtime ACCEPTS — a
    ///    release outside the range could not build against it at all;
    /// 2. it equals the codegen declared at `[tool.nros.source] ref`, the commit
    ///    the release was cut from, read with `git show`. A clone without that
    ///    commit (a shallow CI checkout) cannot answer, and says so; (1) still
    ///    holds there.
    #[test]
    fn the_nros_smoke_check_expects_what_the_pinned_release_emits() {
        const RANGE: &str = crate::abi_guard::CODEGEN_RANGE_FILE;
        let index = repo_index();
        let tool = index
            .tool
            .get("nros")
            .expect("`[tool.nros]` — phase-431 W3 added it; if it went away, so should this test");
        let probe = tool
            .smoke
            .iter()
            .find(|p| p.run.contains("--codegen-version"))
            .expect("`[tool.nros].smoke` must probe `--codegen-version`");
        let pinned: u32 = probe.expect.trim().parse().unwrap_or_else(|_| {
            panic!(
                "`{}` must expect a codegen NUMBER, got `{}`",
                probe.run, probe.expect
            )
        });

        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let crate::abi_guard::AcceptedRange { min, max } =
            crate::abi_guard::accepted_range_in_tree(&repo)
                .expect("this tree's codegen_version.range reads")
                .expect("this tree declares its accepted range");
        assert_eq!(
            max,
            crate::abi_guard::EMITTED_VERSION,
            "{RANGE} vs this binary"
        );
        assert!(
            (min..=max).contains(&pinned),
            "the index pins `nros {}`, which emits codegen {pinned}; this tree's runtime \
             accepts {min}..={max}",
            tool.version
        );

        // The other half of the promise: one command, newest version.
        assert_eq!(tool.front, vec!["bin/nros".to_string()]);

        let git_ref = tool
            .source
            .as_ref()
            .and_then(|s| s.git_ref.clone())
            .expect("`[tool.nros.source] ref` — the commit the pinned release was cut from");
        let shown = nros_build_paths::git_env::nros_git_command("git")
            .arg("-C")
            .arg(&repo)
            .args(["show", &format!("{git_ref}:{RANGE}")])
            .output()
            .expect("spawn git");
        let at_ref = if shown.status.success() {
            crate::abi_guard::parse_range_text(&String::from_utf8_lossy(&shown.stdout))
                .expect("the pinned ref's codegen_version.range is well-formed")
                .max
        } else if let Some(max) = legacy_codegen_at(&repo, &git_ref) {
            // A release cut before `codegen_version.range` (issue 3148): read
            // through the one reader's labelled legacy path, never a second
            // parse of the `.rs` here.
            max
        } else {
            eprintln!(
                "NOT VERIFIED: `{git_ref}` is not in this clone (shallow?), so the pinned \
                 release's codegen is checked against the accepted range only"
            );
            return;
        };
        assert_eq!(
            pinned, at_ref,
            "`[tool.nros].smoke` expects {pinned}, but `{git_ref}` (the pinned release's \
             source) emits {at_ref}"
        );
    }

    /// Issue 0628 — the candidate list is CONSTRUCTED, versioned first.
    ///
    /// Order is the whole contract: a host carrying both shapes must get the
    /// pinned one. Flat is legacy residue, and residue must never outrank a pin.
    #[test]
    fn candidates_are_versioned_then_flat_and_never_enumerate() {
        let index = repo_index();
        let root = store_root();
        let tool = index
            .tool
            .keys()
            .next()
            .expect("index declares no tools")
            .clone();
        let cands = tool_dir_candidates(&index, &tool);
        assert!(!cands.is_empty(), "no candidate for pinned `{tool}`");
        assert_eq!(
            cands[0],
            tool_dir(&index, &tool).unwrap(),
            "the pinned path must be tried FIRST"
        );
        for c in &cands {
            assert!(
                c == &root.join(&tool) || c.starts_with(root.join(&tool)),
                "candidate {} escaped <store>/<tool> — this must not be a search",
                c.display()
            );
        }
        assert!(
            cands.len() <= 2,
            "exactly two shapes exist; {} candidates means something is enumerating",
            cands.len()
        );
    }

    /// A flat prefix with no install marker is NOT a candidate.
    ///
    /// `<store>/<tool>` exists as soon as any version is installed beneath it,
    /// so an unguarded flat candidate would hand `find_package` a directory
    /// containing `0.6.1-nros1/` and nothing it can resolve from — the
    /// pre-0493 failure this must not reintroduce from the other side.
    #[test]
    fn a_bare_parent_directory_is_not_mistaken_for_a_flat_install() {
        let index = repo_index();
        let tool = index.tool.keys().next().unwrap().clone();
        let flat = store_root().join(&tool);
        let marked =
            flat.join(".installed-version").is_file() || flat.join(".nros-provenance").is_file();
        let listed = tool_dir_candidates(&index, &tool).contains(&flat);
        assert_eq!(
            marked,
            listed,
            "`{tool}`: flat prefix {} is {} an install but {} listed",
            flat.display(),
            if marked { "marked as" } else { "NOT" },
            if listed { "IS" } else { "is NOT" }
        );
    }

    /// A miss is `None`, never a fallback. Substituting a different version is
    /// exactly how a store shared between two projects hands the wrong one to
    /// the older checkout (issue 0625).
    #[test]
    fn an_unpinned_tool_resolves_to_nothing() {
        assert!(tool_dir(&repo_index(), "no-such-tool-in-the-index").is_none());
    }
}

#[cfg(test)]
mod fetch_retry_tests {
    //! Issue 2129 — a network fetch retries a network failure, and only that.
    use super::*;

    /// Run `script` under `run_fetch` and return (result, attempts).
    fn fetch(script: &str) -> (Result<()>, usize) {
        let args = ["sh", "-c", script];
        let mut c = store_command("sh");
        c.args(&args[1..]);
        let _ = take_command_log();
        let r = run_fetch(&args, c);
        // The first attempt is recorded by `sh_with_toolchain`, not here.
        (r, take_command_log().len() + 1)
    }

    #[test]
    fn a_dns_failure_is_retried_until_the_attempts_run_out() {
        let (r, attempts) = fetch(
            "echo \"fatal: unable to access 'https://github.com/x/': Could not resolve host: github.com\" >&2; exit 128",
        );
        let err = format!("{:#}", r.unwrap_err());
        assert_eq!(attempts, FETCH_ATTEMPTS as usize);
        assert!(
            err.contains(&format!("after {FETCH_ATTEMPTS} attempts")),
            "{err}"
        );
    }

    #[test]
    fn a_missing_ref_fails_at_once() {
        let (r, attempts) =
            fetch("echo 'fatal: couldn'\\''t find remote ref v9.9.9' >&2; exit 128");
        assert!(r.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn a_fetch_that_recovers_succeeds() {
        let dir = crate::test_support::scratch_path("fetch_retry_recovers");
        std::fs::create_dir_all(&dir).unwrap();
        let mark = dir.join("tried");
        let _ = std::fs::remove_file(&mark);
        let script = format!(
            "if [ -e '{m}' ]; then exit 0; fi; touch '{m}'; echo 'curl: (6) Could not resolve host: x' >&2; exit 6",
            m = mark.display()
        );
        let (r, attempts) = fetch(&script);
        r.unwrap();
        assert_eq!(attempts, 2);
    }

    /// Issue 2369 -- a GitHub release 504 is a server outage, not a network
    /// blip: it is retried past the network's three attempts, and still gives
    /// up once its waiting budget is spent, so a real outage fails.
    #[test]
    fn a_server_504_outlasts_the_network_budget_and_then_gives_up() {
        let (r, attempts) =
            fetch("echo 'curl: (22) The requested URL returned error: 504' >&2; exit 22");
        let err = format!("{:#}", r.unwrap_err());
        assert!(
            attempts > FETCH_ATTEMPTS as usize,
            "a 504 got only {attempts} attempts, the network budget"
        );
        // 10 + 20 + 20 + 20 + 20 ms of waits fit the 100 ms test budget;
        // the next 20 would not.
        assert_eq!(attempts, 6, "{err}");
        assert!(err.contains("for 6 attempts"), "{err}");
    }

    /// Issue 2369's runs: a release URL that 504s for longer than the
    /// network budget and then answers is fetched, not failed.
    #[test]
    fn a_504_window_longer_than_the_network_budget_is_waited_out() {
        let dir = crate::test_support::scratch_path("fetch_retry_504_window");
        std::fs::create_dir_all(&dir).unwrap();
        let count = dir.join("count");
        let _ = std::fs::remove_file(&count);
        let script = format!(
            "n=$(cat '{c}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{c}'; \
             if [ $n -ge 5 ]; then exit 0; fi; \
             echo 'curl: (22) The requested URL returned error: 504' >&2; exit 22",
            c = count.display()
        );
        let (r, attempts) = fetch(&script);
        r.unwrap();
        assert_eq!(attempts, 5);
    }

    /// A local HTTP server answering `statuses` in turn, one per connection,
    /// with `body` on a 200. Returns its URL and the number of requests it
    /// answered.
    fn serve(
        statuses: &'static [u16],
        body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/dist.tar.xz", listener.local_addr().unwrap());
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let n = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let code = statuses[n.min(statuses.len() - 1)];
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let (reason, payload) = match code {
                    200 => ("OK", body),
                    404 => ("Not Found", "not found"),
                    _ => ("Gateway Timeout", "upstream timed out"),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
            }
        });
        (url, hits)
    }

    /// Issue 2369, end to end: the real `curl` [`download`] runs, against a
    /// server that 504s past the network's three attempts and then answers.
    /// The asset is fetched, and the 504 body never lands in the file.
    #[test]
    fn a_release_that_504s_then_answers_is_downloaded() {
        let (url, hits) = serve(&[504, 504, 504, 504, 200], "the dist bytes");
        let dir = crate::test_support::scratch_path("download_504_then_200");
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("dist.tar.xz");
        download(&url, &dest).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "the dist bytes");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 5);
    }

    /// A real 404 is a missing asset: one request, no retry, and the error
    /// does not call it an outage.
    #[test]
    fn a_release_404_is_fetched_once_and_not_called_an_outage() {
        let (url, hits) = serve(&[404], "");
        let dir = crate::test_support::scratch_path("download_404");
        std::fs::create_dir_all(&dir).unwrap();
        let err = format!(
            "{:#}",
            download(&url, &dir.join("dist.tar.xz")).unwrap_err()
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "{err}");
        assert!(!err.contains("outage"), "{err}");
    }

    /// An outage longer than the budget fails, bounded, and says it was the
    /// server's.
    #[test]
    fn a_release_outage_past_the_budget_fails_naming_the_server() {
        let (url, hits) = serve(&[504], "");
        let dir = crate::test_support::scratch_path("download_504_forever");
        std::fs::create_dir_all(&dir).unwrap();
        let err = format!(
            "{:#}",
            download(&url, &dir.join("dist.tar.xz")).unwrap_err()
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 6, "{err}");
        assert!(err.contains("an outage at the host"), "{err}");
    }

    /// Issue 2966 — a server that sends the headers and PART of the body, then
    /// drops the connection: with a reset (`reset_after`, curl exit 56) or a
    /// clean close (curl exit 18). From the second connection on it serves a
    /// Range as 206, unless `ranges` is false, when it always sends the whole
    /// body as 200. Returns its URL, the body, and the requests and Range
    /// headers it saw.
    ///
    /// Issue 2974 — a reset discards what the client has not yet read, so
    /// sent at once it could discard every byte, and the retry would be a
    /// fresh download, not a resume. `reset_after` names the client's partial
    /// file, and the reset waits until that file holds data: what curl has
    /// written it has read, so a reset can no longer take it back.
    #[allow(clippy::type_complexity)]
    fn serve_dropping(
        reset_after: Option<std::path::PathBuf>,
        ranges: bool,
    ) -> (
        String,
        Vec<u8>,
        std::sync::Arc<std::sync::Mutex<Vec<Option<usize>>>>,
    ) {
        use std::io::{Read, Write};
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/dist.tar.zst", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        let served = body.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                // PEEK, so the request stays unread: on Linux, closing a
                // socket with unread input sends a RST (curl's exit 56).
                let mut buf = [0u8; 4096];
                let n = stream.peek(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let range = req
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes="))
                    .and_then(|r| r.split('-').next()?.trim().parse::<usize>().ok());
                let first = {
                    let mut l = log.lock().unwrap();
                    l.push(range);
                    l.len() == 1
                };
                let len = served.len();
                if first {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(&served[..70_000]);
                    let _ = stream.flush();
                    if let Some(partial) = &reset_after {
                        // Observed, not slept: the reset waits for curl's
                        // own write. The deadline only bounds a hang; past
                        // it the test fails on its `> 0` below, naming this.
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(30);
                        while std::fs::metadata(partial).map_or(0, |m| m.len()) == 0
                            && std::time::Instant::now() < deadline
                        {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                    } else {
                        // Consume the request, so close() is a clean FIN
                        // short of Content-Length: curl's exit 18.
                        let _ = stream.read(&mut buf);
                    }
                    continue;
                }
                let _ = stream.read(&mut buf);
                match range {
                    Some(from) if ranges => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            len - 1,
                            len - from
                        );
                        let _ = stream.write_all(&served[from..]);
                    }
                    _ => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(&served);
                    }
                }
            }
        });
        (url, body, seen)
    }

    /// A connection reset mid-body (curl 56) is retried, and the retry RESUMES
    /// from the bytes already on disk instead of starting over.
    ///
    /// Issue 2974: WHERE it resumes is not the reset point. A RST discards
    /// whatever the client had not yet read off the socket, so the partial on
    /// disk holds anywhere up to the 70,000 bytes the server sent (hosted CI
    /// saw 65,536 and 65,513: any count). The server resets only once that
    /// partial holds data, so there is always something to resume. What is
    /// true whatever the timing: the retry asks for a Range past zero and no
    /// further than was sent, and the finished file is the body byte for
    /// byte. The server answers a Range of `from` with `body[from..]`, so an
    /// identical file proves `from` was exactly the partial's length.
    #[test]
    fn a_download_reset_mid_stream_resumes_where_it_stopped() {
        let dir = crate::test_support::scratch_path("download_reset_resumes");
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("dist.tar.zst");
        let (url, body, seen) = serve_dropping(Some(dest.clone()), true);
        download(&url, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "one reset, one retry: {seen:?}");
        assert_eq!(
            seen[0], None,
            "the first request asks for the whole body: {seen:?}"
        );
        let from = seen[1].unwrap_or_else(|| {
            panic!(
                "the retry resumes (sends a Range) rather than restarting; the server \
                 resets only once the partial holds data: {seen:?}"
            )
        });
        assert!(
            (1..=70_000).contains(&from),
            "the retry resumes within what was sent before the reset (70,000 B): {seen:?}"
        );
    }

    /// A clean close short of Content-Length (curl 18) is the same case.
    ///
    /// Issue 2974: here the offset is EXACT whatever the timing. The server
    /// closes with a FIN, which TCP delivers after every byte before it, so
    /// curl has all 70,000 on disk when it sees the short body. Only a RST
    /// (above) can drop unread bytes.
    #[test]
    fn a_download_closed_short_resumes_where_it_stopped() {
        let (url, body, seen) = serve_dropping(None, true);
        let dir = crate::test_support::scratch_path("download_short_resumes");
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("dist.tar.zst");
        download(&url, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(*seen.lock().unwrap(), vec![None, Some(70_000)]);
    }

    /// A server that ignores the Range (curl 33) gets one fresh download, not
    /// a failure and not a spliced file. A clean close, so the Range it
    /// ignored is exactly the 70,000 bytes sent (issue 2974).
    #[test]
    fn a_server_that_cannot_resume_gets_a_fresh_download() {
        let (url, body, seen) = serve_dropping(None, false);
        let dir = crate::test_support::scratch_path("download_no_ranges");
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("dist.tar.zst");
        download(&url, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(*seen.lock().unwrap(), vec![None, Some(70_000), None]);
    }

    /// A partial left by an earlier run is not resumed: nothing says it came
    /// from this URL.
    #[test]
    fn a_partial_from_an_earlier_run_is_not_resumed() {
        let (url, body, seen) = serve_dropping(None, true);
        let dir = crate::test_support::scratch_path("download_stale_partial");
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("dist.tar.zst");
        std::fs::write(&dest, b"bytes from some other file").unwrap();
        download(&url, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(seen.lock().unwrap()[0], None);
    }

    /// The release nightly's failure (issue 2966): HTTP/2's wording of a
    /// receive failure matched no message in the list, so it was not retried.
    #[test]
    fn a_curl_network_exit_is_transient_whatever_its_wording() {
        for line in [
            "curl: (56) Connection died, tried 5 times before giving up",
            "curl: (18) transfer closed with 130000 bytes remaining to read",
            "curl: (92) HTTP/2 stream 1 was not closed cleanly: INTERNAL_ERROR (err 2)",
            "curl: (16) Error in the HTTP2 framing layer",
            "curl: (28) Failed to connect after 10000 ms",
        ] {
            assert_eq!(transient_failure(line), Some(Transient::Network), "{line}");
        }
        for line in [
            "curl: (22) The requested URL returned error: 404",
            "curl: (33) HTTP server doesn't seem to support byte ranges. Cannot resume.",
            "curl: (3) URL using bad/illegal format or missing URL",
        ] {
            assert_eq!(transient_failure(line), None, "{line}");
        }
    }

    /// GitHub #7131 -- what GitHub's 2026-12-18 outage printed, each line
    /// copied from a failed run's log.
    #[test]
    fn the_2026_12_18_outage_is_transient() {
        for line in [
            "fatal: unable to access 'https://github.com/NEWSLabNTU/netxduo.git/': SSL connection timeout",
            "fatal: protocol error: bad pack header",
            "error: RPC failed; curl 56 GnuTLS recv error (-110): The TLS connection was non-properly terminated.",
            "fatal: unable to access 'https://github.com/nano-ros-project/nano-ros/': Failed to connect to github.com port 443 after 23 ms: Couldn't connect to server",
            "error: RPC failed; curl 92 HTTP/2 stream 3 was not closed cleanly: CANCEL (err 8)",
        ] {
            assert_eq!(transient_failure(line), Some(Transient::Network), "{line}");
        }
        assert_eq!(
            transient_failure(
                "fatal: unable to access 'https://github.com/nano-ros-project/nano-ros/': The requested URL returned error: 503"
            ),
            Some(Transient::ServerOutage)
        );
    }

    #[test]
    fn a_404_fails_at_once() {
        let (r, attempts) =
            fetch("echo 'curl: (22) The requested URL returned error: 404' >&2; exit 22");
        assert!(r.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn a_failure_is_classified_by_who_failed() {
        assert_eq!(
            transient_failure("curl: (22) The requested URL returned error: 503"),
            Some(Transient::ServerOutage)
        );
        assert_eq!(
            transient_failure("curl: (6) Could not resolve host: github.com"),
            Some(Transient::Network)
        );
        assert_eq!(
            transient_failure("curl: (22) The requested URL returned error: 408"),
            Some(Transient::Network)
        );
        assert_eq!(
            transient_failure("fatal: couldn't find remote ref v9"),
            None
        );
    }

    #[test]
    fn only_commands_that_reach_the_network_are_fetches() {
        for yes in [
            &["curl", "-L", "-o", "f", "u"][..],
            &["git", "-C", "d", "fetch", "-q", "origin", "v1"],
            &["git", "clone", "u", "d"],
            &["git", "-C", "d", "submodule", "update", "--init"],
        ] {
            assert!(is_network_fetch(yes), "{yes:?}");
        }
        for no in [
            &["git", "-C", "d", "checkout", "-q", "FETCH_HEAD"][..],
            &["git", "-C", "d", "submodule", "status"],
            &["git", "init", "-q", "d"],
            &["tar", "-xf", "a"],
        ] {
            assert!(!is_network_fetch(no), "{no:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::sdk_index::SdkIndex;

    /// A prefix whose PARENT belongs to this test alone.
    ///
    /// `plan_install` reads a prefix's siblings (a store is
    /// `<tool>/<version>`, and an asset installed under another version is
    /// refused), so a prefix directly in the shared scratch root saw every
    /// other test's prefix as a sibling version. `post-install-fails` writes
    /// version 9 with the same fake sha256 that
    /// `a_prefix_missing_its_post_install_is_not_present` pins for 1.0.1, and
    /// when the two ran at once the latter's plan came back `Refused` (seen
    /// once in a batch on 2026-12-19, never alone). The extra level gives each
    /// test its own "tool" directory.
    fn tmp(tag: &str) -> PathBuf {
        crate::test_support::scratch_path(&format!("store_{tag}")).join("prefix")
    }

    /// A version prefix the store would accept: populated, with the marker
    /// `execute` writes on success.
    fn install_fake(root: &Path, tool: &str, version: &str, rel: &str) -> PathBuf {
        let prefix = tool_prefix(root, tool, version);
        let file = prefix.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("#!/bin/sh\necho {version}\n")).unwrap();
        Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: version.to_string(),
            sha256: None,
            post_install: None,
            git_ref: None,
            git: None,
        }
        .write(&prefix)
        .unwrap();
        prefix
    }

    /// Issue 0625's shape, in the one place that is ALLOWED to enumerate: a
    /// directory where a version belongs must not be able to win by sorting.
    /// Issue 2445: installing an `nros` writes its SDK root's central patch, so
    /// a read-only install never needs `nros configure` to write it; a directory
    /// that is not an SDK root is left alone.
    #[test]
    fn finishing_an_installed_sdk_root_writes_its_central_patch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("share/nano-ros");
        let marker = root.join(nros_launcher::checkout::MONOREPO_MARKER);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "[package]\nname = \"nros-core\"\n").unwrap();
        finish_installed_sdk_root(&root);
        let patch = std::fs::read_to_string(root.join("nros-patch.toml")).unwrap();
        assert!(patch.contains("[patch.crates-io]"), "{patch}");
        assert!(patch.contains("nros-core = { path = "), "{patch}");

        let not_a_root = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&not_a_root).unwrap();
        finish_installed_sdk_root(&not_a_root);
        assert!(!not_a_root.join("nros-patch.toml").exists());
    }

    #[test]
    fn installed_versions_ignores_what_is_not_an_install() {
        let root = tmp("versions");
        std::fs::remove_dir_all(&root).ok();
        install_fake(&root, "nros", "0.5.0-nros1", "bin/nros");
        install_fake(&root, "nros", "0.6.0-nros1", "bin/nros");
        // A pure-alpha sibling — `lib`/`share` under a legacy flat prefix. Under
        // `sort -Vr` this sorts AHEAD of every numeric version, which is how it
        // won 155 of 183 resolutions once.
        std::fs::create_dir_all(root.join("nros").join("lib")).unwrap();
        // A version-shaped directory with no provenance: a partial unpack, or a
        // prefix somebody created by hand. Not an install.
        std::fs::create_dir_all(root.join("nros").join("9.9.9-nros1").join("bin")).unwrap();

        assert_eq!(
            installed_versions(&root, "nros"),
            vec!["0.5.0-nros1".to_string(), "0.6.0-nros1".to_string()]
        );
        assert_eq!(
            newest_installed(&root, "nros").as_deref(),
            Some("0.6.0-nros1")
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// `nros1` < `nros2` < `nros10` — a string compare gets the last pair
    /// backwards, and the store's own vocabulary reaches double digits
    /// (`qemu 11.0.0-nros6` today).
    #[test]
    fn version_order_is_numeric_not_lexical() {
        let root = tmp("order");
        std::fs::remove_dir_all(&root).ok();
        for v in ["0.5.0-nros2", "0.5.0-nros10", "0.5.0-nros1"] {
            install_fake(&root, "nros", v, "bin/nros");
        }
        assert_eq!(
            newest_installed(&root, "nros").as_deref(),
            Some("0.5.0-nros10")
        );
        assert!("0.5.0-nros10" < "0.5.0-nros2", "a string compare disagrees");
        std::fs::remove_dir_all(&root).ok();
    }

    /// The promise: ONE `nros`, and it is the newest — not the last installed.
    #[test]
    fn front_points_at_the_newest_even_when_an_older_one_is_installed_after() {
        let root = tmp("front_newest");
        let bin = tmp("front_newest_bin");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bin).ok();
        let front = vec!["bin/nros".to_string()];

        install_fake(&root, "nros", "0.6.0-nros1", "bin/nros");
        let linked = front_newest_into(&root, &bin, "nros", &front, None).unwrap();
        assert_eq!(linked, vec![bin.join("nros")]);
        assert_eq!(
            std::fs::read_link(bin.join("nros")).unwrap(),
            tool_prefix(&root, "nros", "0.6.0-nros1").join("bin/nros")
        );

        // Installing an OLDER version afterwards must not downgrade the command.
        install_fake(&root, "nros", "0.5.0-nros1", "bin/nros");
        front_newest_into(&root, &bin, "nros", &front, None).unwrap();
        assert_eq!(
            std::fs::read_link(bin.join("nros")).unwrap(),
            tool_prefix(&root, "nros", "0.6.0-nros1").join("bin/nros")
        );

        // A NEWER one does move it, and replaces the existing link rather than
        // failing on it — this runs on every install.
        install_fake(&root, "nros", "0.7.0-nros1", "bin/nros");
        front_newest_into(&root, &bin, "nros", &front, None).unwrap();
        assert_eq!(
            std::fs::read_link(bin.join("nros")).unwrap(),
            tool_prefix(&root, "nros", "0.7.0-nros1").join("bin/nros")
        );
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bin).ok();
    }

    /// RFC-0148 D1/D5: `nros` is fronted from the RECORDED channel. A nightly
    /// in the store (which sorts above every release as text) is never fronted
    /// on the stable channel, and is on `nightly`. The store is `<dir>/sdk`, so
    /// the channel file is this test's own.
    #[test]
    fn nros_is_fronted_from_the_recorded_channel() {
        let store = tmp("front_channel");
        std::fs::remove_dir_all(&store).ok();
        let root = store.join("sdk");
        let bin = store.join("bin");
        let front = vec!["bin/nros".to_string()];
        install_fake(&root, "nros", "0.6.0-nros12", "bin/nros");
        install_fake(&root, "nros", "nightly-2026-12-03", "bin/nros");
        assert_eq!(
            installed_versions(&root, "nros"),
            vec!["0.6.0-nros12".to_string(), "nightly-2026-12-03".to_string()]
        );
        assert_eq!(
            newest_installed(&root, "nros").as_deref(),
            Some("0.6.0-nros12")
        );

        front_newest_into(&root, &bin, "nros", &front, None).unwrap();
        assert_eq!(
            std::fs::read_link(bin.join("nros")).unwrap(),
            tool_prefix(&root, "nros", "0.6.0-nros12").join("bin/nros")
        );
        std::fs::write(store.join("channel"), "nightly\n").unwrap();
        front_newest_into(&root, &bin, "nros", &front, None).unwrap();
        assert_eq!(
            std::fs::read_link(bin.join("nros")).unwrap(),
            tool_prefix(&root, "nros", "nightly-2026-12-03").join("bin/nros")
        );
        std::fs::write(store.join("channel"), "beta\n").unwrap();
        let err = front_newest_into(&root, &bin, "nros", &front, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("'stable' or 'nightly'"), "{err}");
        std::fs::remove_dir_all(&store).ok();
    }

    /// GitHub #7258: more than one nightly per UTC date, `nightly-<date>.N`
    /// from the second. The store's sort must order them by date, then by the
    /// counter NUMERICALLY (`.10` after `.9`), with the bare date first, so
    /// the newest nightly is the one the nightly channel fronts.
    #[test]
    fn nightly_counters_sort_by_date_then_number() {
        let store = tmp("nightly_counters");
        std::fs::remove_dir_all(&store).ok();
        let root = store.join("sdk");
        let bin = store.join("bin");
        let front = vec!["bin/nros".to_string()];
        for v in [
            "nightly-2026-12-04",
            "nightly-2026-12-03.10",
            "nightly-2026-12-03",
            "nightly-2026-12-03.9",
            "nightly-2026-12-03.2",
        ] {
            install_fake(&root, "nros", v, "bin/nros");
        }
        assert_eq!(
            installed_versions(&root, "nros"),
            [
                "nightly-2026-12-03",
                "nightly-2026-12-03.2",
                "nightly-2026-12-03.9",
                "nightly-2026-12-03.10",
                "nightly-2026-12-04",
            ]
            .map(String::from)
            .to_vec()
        );
        std::fs::remove_dir_all(root.join("nros").join("nightly-2026-12-04")).unwrap();
        std::fs::write(store.join("channel"), "nightly\n").unwrap();
        front_newest_into(&root, &bin, "nros", &front, None).unwrap();
        assert_eq!(
            std::fs::read_link(bin.join("nros")).unwrap(),
            tool_prefix(&root, "nros", "nightly-2026-12-03.10").join("bin/nros")
        );
        std::fs::remove_dir_all(&store).ok();
    }

    /// Declaring nothing fronts nothing — every tool but `nros` is this case,
    /// and it must not create `$NROS_HOME/bin` as a side effect.
    #[test]
    fn front_is_a_no_op_for_a_tool_that_declares_none() {
        let root = tmp("front_none");
        let bin = tmp("front_none_bin");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bin).ok();
        install_fake(&root, "qemu", "11.0.0-nros6", "bin/qemu-system-arm");
        assert!(
            front_newest_into(&root, &bin, "qemu", &[], None)
                .unwrap()
                .is_empty()
        );
        assert!(!bin.exists(), "no `front` must not create the bin dir");

        // An UNINSTALLED tool that declares one is also silent -- there is
        // nothing to point at yet, and that is not an error.
        assert!(
            front_newest_into(&root, &bin, "nros", &["bin/nros".to_string()], None)
                .unwrap()
                .is_empty()
        );
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bin).ok();
    }

    /// An index that names a path the install does not contain is an INDEX bug,
    /// and it must say so rather than leave a dangling link behind.
    #[test]
    fn front_refuses_a_path_the_install_does_not_have() {
        let root = tmp("front_missing");
        let bin = tmp("front_missing_bin");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bin).ok();
        install_fake(&root, "nros", "0.5.0-nros1", "bin/nros");
        let err = front_newest_into(&root, &bin, "nros", &["bin/nrs".to_string()], None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("bin/nrs"), "{err}");
        assert!(!bin.join("nrs").exists(), "left a link behind");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&bin).ok();
    }

    /// Issue 0374 d4 — the workspace channel is what source recipes build with,
    /// so reading it must not depend on formatting or on extra keys being absent.
    #[test]
    fn workspace_rust_channel_reads_the_pin() {
        let dir = tmp("channel");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"stable\"\ncomponents = [\"clippy\"]\n",
        )
        .unwrap();
        assert_eq!(workspace_rust_channel(&dir).as_deref(), Some("stable"));

        // A pin that names an exact version reads the same way.
        std::fs::write(
            dir.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.85.0\"\n",
        )
        .unwrap();
        assert_eq!(workspace_rust_channel(&dir).as_deref(), Some("1.85.0"));

        // No file, and a file with no channel, both mean "do not override" —
        // guessing a toolchain is worse than the download this avoids.
        std::fs::remove_file(dir.join("rust-toolchain.toml")).unwrap();
        assert_eq!(workspace_rust_channel(&dir), None);
        std::fs::write(dir.join("rust-toolchain.toml"), "[toolchain]\n").unwrap();
        assert_eq!(workspace_rust_channel(&dir), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A recipe's second build (`[tool.<t>.source.extra]`: QEMU's static
    /// user mode) reaches the source install on the hosts it names, and only
    /// there; the shipped index's QEMU names x86_64 Linux.
    #[test]
    fn a_second_source_build_runs_on_its_hosts_only() {
        let idx: SdkIndex = toml::from_str(
            r#"
            [tool.q]
            version = "1"
            [tool.q.source]
            git = "https://example.invalid/q"
            ref = "v1"
            configure = "./configure --prefix={prefix}"
            install = "make install"
            [tool.q.source.extra]
            hosts = ["linux-x86_64"]
            configure = "mkdir -p b && cd b && ../configure --prefix={prefix} --static"
            install = "cd b && make install"
            "#,
        )
        .unwrap();
        let fresh = tmp("extra");
        let _ = std::fs::remove_dir_all(&fresh);
        assert!(matches!(
            plan_install(&idx.tool["q"], "linux-x86_64", &fresh),
            InstallAction::Source { .. }
        ));
        let e = source_extra(&idx.tool["q"], "linux-x86_64").expect("named host");
        assert!(e.configure.contains("--static") && e.install.contains("cd b"));
        assert!(source_extra(&idx.tool["q"], "linux-arm64").is_none());
        assert!(source_extra(&idx.tool["q"], "macos-arm64").is_none());

        let shipped = SdkIndex::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml"),
        )
        .unwrap();
        let extra = shipped.tool["qemu"]
            .source
            .as_ref()
            .unwrap()
            .extra
            .as_ref()
            .unwrap();
        assert_eq!(extra.hosts, ["linux-x86_64"]);
        assert!(extra.configure.contains("--target-list=aarch64-linux-user"));
        assert!(extra.configure.contains("--static"));
    }

    /// The opt-out must survive the index → action hop, or a recipe that needs
    /// its own nightly would be built with the workspace channel anyway.
    #[test]
    fn respect_toolchain_reaches_the_install_action() {
        let idx: SdkIndex = toml::from_str(
            r#"
            [tool.plain]
            version = "1"
            [tool.plain.source]
            git = "https://example.invalid/a"
            ref = "v1"
            install = "cargo install --path ."

            [tool.pinned]
            version = "1"
            [tool.pinned.source]
            git = "https://example.invalid/b"
            ref = "v1"
            install = "cargo install --path ."
            respect_toolchain = true
            "#,
        )
        .unwrap();
        let fresh = tmp("respect");
        let _ = std::fs::remove_dir_all(&fresh);
        match plan_install(&idx.tool["plain"], "linux-x86_64", &fresh) {
            InstallAction::Source {
                respect_toolchain, ..
            } => assert!(!respect_toolchain, "default must be false"),
            other => panic!("expected Source, got {other:?}"),
        }
        match plan_install(&idx.tool["pinned"], "linux-x86_64", &fresh) {
            InstallAction::Source {
                respect_toolchain, ..
            } => assert!(respect_toolchain, "the opt-out must reach the action"),
            other => panic!("expected Source, got {other:?}"),
        }
    }

    #[test]
    fn prefix_layout_is_tool_then_version() {
        let p = tool_prefix(Path::new("/store"), "qemu", "11.0-nros1");
        assert_eq!(p, Path::new("/store/qemu/11.0-nros1"));
    }

    /// issue 1259 — an UNPACKED prefix is not an INSTALLED one.
    ///
    /// The defect: `nros setup --tool zephyr-sdk-1-0-1` wrote a provenance
    /// marker after `tar -xf` and exited 0, over a bundle whose toolchains its
    /// own installer had not yet fetched. `plan_install` must read a marker that
    /// does not record the declared `post_install` as INCOMPLETE — for the
    /// prefix whose completion failed, and for one unpacked before the key
    /// existed (those markers carry no field at all, which is why the comparison
    /// is against the DECLARED command rather than against presence).
    #[test]
    fn a_prefix_missing_its_post_install_is_not_present() {
        let idx: SdkIndex = SdkIndex::parse(
            r#"
            [tool.bundle]
            version = "1.0.1"
            subdir = "thing-{version}"
            post_install.run = "./setup.sh -t arm"
            post_install.why = "fetches the toolchains the minimal bundle omits"
            smoke = [{ run = "gnu/arm/bin/gcc --version", expect = "gcc" }]
            dist.linux-x86_64 = { url = "https://example.invalid/b.tar.xz", sha256 = "aa" }

            [tool.plain]
            version = "2"
            dist.linux-x86_64 = { url = "https://example.invalid/p.tar.xz", sha256 = "bb" }
            "#,
        )
        .unwrap();
        let bundle = &idx.tool["bundle"];
        let prefix = tmp("post-install");
        let _ = std::fs::remove_dir_all(&prefix);

        // Nothing there at all: the ordinary download.
        assert!(matches!(
            plan_install(bundle, "linux-x86_64", &prefix),
            InstallAction::Prebuilt { .. }
        ));

        // Unpacked, no post-install recorded — the exact state the bug shipped.
        let mut prov = Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "1.0.1".into(),
            sha256: Some("aa".into()),
            post_install: None,
            git_ref: None,
            git: None,
        };
        prov.write(&prefix).unwrap();
        match plan_install(bundle, "linux-x86_64", &prefix) {
            InstallAction::Complete { run, .. } => assert_eq!(run, "./setup.sh -t arm"),
            other => panic!("an unpacked-only prefix must be completed, got {other:?}"),
        }

        // Completed: a second `nros setup` does nothing.
        prov.post_install = Some("./setup.sh -t arm".into());
        prov.write(&prefix).unwrap();
        assert_eq!(
            plan_install(bundle, "linux-x86_64", &prefix),
            InstallAction::Present,
            "a recorded completion must make the re-run a no-op"
        );

        // A tool declaring no `post_install` is untouched by any of this — the
        // mutation to guard against is "every present prefix now re-runs".
        let plain_prefix = tmp("post-install-plain");
        let _ = std::fs::remove_dir_all(&plain_prefix);
        Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "2".into(),
            sha256: None,
            post_install: None,
            git_ref: None,
            git: None,
        }
        .write(&plain_prefix)
        .unwrap();
        assert_eq!(
            plan_install(&idx.tool["plain"], "linux-x86_64", &plain_prefix),
            InstallAction::Present
        );

        // And the completion runs in the tool ROOT, not the prefix.
        assert_eq!(
            bundle.root_of(&prefix),
            prefix.join("thing-1.0.1"),
            "`{{version}}` must be substituted from the pin"
        );
        let _ = std::fs::remove_dir_all(&prefix);
        let _ = std::fs::remove_dir_all(&plain_prefix);
    }

    /// The post-install must not be RECORDED unless it worked — issue 1259.
    ///
    /// Recording it eagerly would turn "the installer failed" into "already
    /// done" on the very next run, which is the reported defect wearing a
    /// different hat: a command that reports success over an unusable prefix.
    #[test]
    fn a_failed_post_install_leaves_the_prefix_incomplete() {
        let idx: SdkIndex = SdkIndex::parse(
            r#"
            [tool.bundle]
            version = "9"
            post_install.run = "exit 3"
            post_install.why = "a completion step that fails"
            smoke = [{ run = "bin/x --version", expect = "x" }]
            dist.linux-x86_64 = { url = "https://example.invalid/b.tar.xz", sha256 = "aa" }
            "#,
        )
        .unwrap();
        let bundle = &idx.tool["bundle"];
        let prefix = tmp("post-install-fails");
        let _ = std::fs::remove_dir_all(&prefix);
        let mut prov = Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "9".into(),
            sha256: Some("aa".into()),
            post_install: None,
            git_ref: None,
            git: None,
        };
        prov.write(&prefix).unwrap();

        let action = plan_install(bundle, "linux-x86_64", &prefix);
        let err = run_post_install(&action, "bundle", bundle, &prefix, &mut prov)
            .expect_err("a post-install that exits 3 must fail the install");
        let text = format!("{err:#}");
        assert!(
            text.contains("UNPACKED but not usable") && text.contains("nros setup --tool bundle"),
            "the failure must name the state and how to resume: {text}"
        );
        assert_eq!(
            Provenance::read(&prefix).unwrap().post_install,
            None,
            "a failed completion must not be recorded"
        );
        assert!(matches!(
            plan_install(bundle, "linux-x86_64", &prefix),
            InstallAction::Complete { .. }
        ));
        let _ = std::fs::remove_dir_all(&prefix);
    }

    #[test]
    fn provenance_roundtrips_and_marks_present() {
        let prefix = tmp("prov");
        assert!(Provenance::read(&prefix).is_none());
        let p = Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "11.0".into(),
            sha256: Some("abc".into()),
            post_install: None,
            git_ref: None,
            git: None,
        };
        p.write(&prefix).unwrap();
        assert_eq!(Provenance::read(&prefix).as_ref(), Some(&p));
        std::fs::remove_dir_all(&prefix).ok();
    }

    #[test]
    fn a_source_build_locks_where_it_came_from() {
        let mut lock = SdkLock::default();
        lock.record(
            "corrosion",
            &Provenance {
                kind: ProvenanceKind::Source,
                version: "0.6.1-nros1".into(),
                sha256: None,
                post_install: None,
                git_ref: Some("0123abcd".into()),
                git: Some("https://github.com/x/corrosion".into()),
            },
        );
        lock.rust = RustRecord::from_verbose_version(
            "rustc 1.99.0 (abc 2026-08-27)\nbinary: rustc\ncommit-hash: abc\nhost: x86_64-unknown-linux-gnu\nrelease: 1.99.0\n",
        );
        let text = toml::to_string_pretty(&lock).unwrap();
        assert!(
            text.contains("source = \"https://github.com/x/corrosion\""),
            "{text}"
        );
        assert!(text.contains("ref = \"0123abcd\""), "{text}");
        assert!(
            text.contains("[rust]") && text.contains("release = \"1.99.0\""),
            "{text}"
        );
        let back: SdkLock = toml::from_str(&text).unwrap();
        assert_eq!(back, lock);
        assert_eq!(RustRecord::from_verbose_version("nothing here"), None);
    }

    #[test]
    fn lockfile_records_and_roundtrips() {
        let path = tmp("lock").join("nros-sdk.lock");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(SdkLock::load(&path).unwrap().tool.is_empty()); // missing ⇒ empty
        let mut lock = SdkLock::default();
        lock.record(
            "qemu",
            &Provenance {
                kind: ProvenanceKind::Source,
                version: "11.0".into(),
                sha256: None,
                post_install: None,
                git_ref: None,
                git: None,
            },
        );
        lock.save(&path).unwrap();
        let back = SdkLock::load(&path).unwrap();
        assert_eq!(back.tool["qemu"].version, "11.0");
        assert_eq!(back.tool["qemu"].provenance, ProvenanceKind::Source);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// Verifies SDK planning prefers present tools, then prebuilt, then source, then unavailable.
    #[test]
    fn plan_picks_present_prebuilt_source() {
        let idx = SdkIndex::parse(
            "[tool.qemu]\nversion=\"11.0\"\ndist.linux-x86_64={url=\"u\",sha256=\"h\"}\n\
             [tool.qemu.source]\ngit=\"g\"\nref=\"r\"\n\
             [tool.bare]\nversion=\"1\"\n",
        )
        .unwrap();
        let qemu = &idx.tool["qemu"];
        let bare = &idx.tool["bare"];
        let fresh = tmp("plan-fresh");

        // prebuilt host → Prebuilt; non-prebuilt host with source → Source.
        assert!(matches!(
            plan_install(qemu, "linux-x86_64", &fresh),
            InstallAction::Prebuilt { .. }
        ));
        assert!(matches!(
            plan_install(qemu, "macos-arm64", &fresh),
            InstallAction::Source { .. }
        ));
        // no dist + no source → Unavailable.
        assert_eq!(
            plan_install(bare, "macos-arm64", &fresh),
            InstallAction::Unavailable
        );

        // a populated prefix → Present (idempotent skip).
        let present = tmp("plan-present");
        Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "11.0".into(),
            sha256: None,
            post_install: None,
            git_ref: None,
            git: None,
        }
        .write(&present)
        .unwrap();
        assert_eq!(
            plan_install(qemu, "linux-x86_64", &present),
            InstallAction::Present
        );
        std::fs::remove_dir_all(&present).ok();
    }

    /// Issue 0930 — an explicit `--prefix` (`build/qemu`) is one directory
    /// across pin bumps, so its marker naming ANOTHER version is a stale
    /// install to replace, not `Present`.
    #[test]
    fn a_prefix_marked_for_another_version_is_not_present() {
        let idx = SdkIndex::parse(
            "[tool.qemu]\nversion=\"11.0.0-nros6\"\ndist.linux-x86_64={url=\"u\",sha256=\"h\"}\n",
        )
        .unwrap();
        let qemu = &idx.tool["qemu"];
        let stale = tmp("plan-stale-version");
        Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "11.0.0-nros2".into(),
            sha256: None,
            post_install: None,
            git_ref: None,
            git: None,
        }
        .write(&stale)
        .unwrap();
        assert!(matches!(
            plan_install(qemu, "linux-x86_64", &stale),
            InstallAction::Prebuilt { .. }
        ));
        std::fs::remove_dir_all(&stale).ok();
    }

    fn prebuilt_marker(version: &str, sha256: &str, prefix: &Path) {
        Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: version.into(),
            sha256: Some(sha256.into()),
            post_install: None,
            git_ref: None,
            git: None,
        }
        .write(prefix)
        .unwrap();
    }

    /// The store's directory name and its asset must agree. The incident: an
    /// index whose sccache `version` moved from nros3 to nros4 while its dist
    /// rows still named nros3's asset. Installing would put nros3's asset in
    /// `sccache/0.17.0-nros4`, and once that directory exists, the real nros4
    /// (a new sha256) would be skipped as `Present` and the old binary kept.
    #[test]
    fn a_store_directory_and_its_asset_must_agree() {
        const OLD: &str = "551a7511d765ae01e9b580a38117a2482a78de6fc16b4dd183e15c31ca0d70e0";
        const NEW: &str = "1bf6e56281cf7cb7fe84aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let store = tmp("mislabel-store");
        let _ = std::fs::remove_dir_all(&store);
        let nros3 = store.join("sccache/0.17.0-nros3");
        let nros4 = store.join("sccache/0.17.0-nros4");
        prebuilt_marker("0.17.0-nros3", OLD, &nros3);

        // The authoring mistake: the label moved, the asset did not.
        let moved_label = SdkIndex::parse(&format!(
            "[tool.sccache]\nversion=\"0.17.0-nros4\"\n\
             dist.linux-x86_64={{url=\"u/sccache-0.17.0-nros3.tar.zst\",sha256=\"{OLD}\"}}\n"
        ))
        .unwrap();
        let action = plan_install(&moved_label.tool["sccache"], "linux-x86_64", &nros4);
        let InstallAction::Refused { reason } = &action else {
            panic!("the old asset under the new label must be refused, got {action:?}");
        };
        assert!(
            reason.contains(OLD)
                && reason.contains("0.17.0-nros3")
                && reason.contains(&nros3.display().to_string()),
            "{reason}"
        );
        let err = execute_install(&action, "sccache", "0.17.0-nros4", &nros4, None).unwrap_err();
        assert!(
            format!("{err:#}").contains("Nothing was downloaded"),
            "{err:#}"
        );
        assert!(
            !nros4.exists(),
            "a refused install must not create its prefix"
        );

        // The directory it would have left: nros4's name, nros3's asset. With
        // the real nros4 pinned (a new sha256), it is not Present.
        prebuilt_marker("0.17.0-nros4", OLD, &nros4);
        let real = SdkIndex::parse(&format!(
            "[tool.sccache]\nversion=\"0.17.0-nros4\"\n\
             dist.linux-x86_64={{url=\"u/sccache-0.17.0-nros4.tar.zst\",sha256=\"{NEW}\"}}\n"
        ))
        .unwrap();
        let action = plan_install(&real.tool["sccache"], "linux-x86_64", &nros4);
        let InstallAction::Refused { reason } = &action else {
            panic!("a directory holding another asset must not be Present, got {action:?}");
        };
        assert!(reason.contains(OLD) && reason.contains(NEW), "{reason}");

        // Agreement is Present, as before; a marker with no sha256 (written
        // before the field existed) cannot be judged and stays Present; and
        // the agreeing directory is not refused because a sibling differs.
        prebuilt_marker("0.17.0-nros4", NEW, &nros4);
        assert_eq!(
            plan_install(&real.tool["sccache"], "linux-x86_64", &nros4),
            InstallAction::Present
        );
        Provenance {
            kind: ProvenanceKind::Prebuilt,
            version: "0.17.0-nros4".into(),
            sha256: None,
            post_install: None,
            git_ref: None,
            git: None,
        }
        .write(&nros4)
        .unwrap();
        assert_eq!(
            plan_install(&real.tool["sccache"], "linux-x86_64", &nros4),
            InstallAction::Present
        );
        // A fresh nros4 next to nros3 with its OWN asset installs normally.
        std::fs::remove_dir_all(&nros4).unwrap();
        assert!(matches!(
            plan_install(&real.tool["sccache"], "linux-x86_64", &nros4),
            InstallAction::Prebuilt { .. }
        ));
        std::fs::remove_dir_all(&store).ok();
    }

    /// phase-447 D1 — a host below a dist's floor is refused IN THE PLAN, so
    /// the URL never reaches `execute`. The primary mutation this pins is "the
    /// floor probe runs after the download": that plan would still hand back
    /// `Prebuilt`, and every assertion below goes red.
    #[test]
    fn floor_refusal_happens_before_download_and_falls_back_to_source() {
        use super::super::host_floor::{HostFacts, Libc};
        let idx = SdkIndex::parse(
            "[tool.q]\nversion=\"1\"\n\
             dist.linux-x86_64={url=\"file:///nonexistent/q.tar.zst\",sha256=\"h\",floor={glibc=\"2.35\"}}\n\
             [tool.q.source]\ngit=\"g\"\nref=\"r\"\n\
             [tool.nosrc]\nversion=\"1\"\n\
             dist.linux-x86_64={url=\"file:///nonexistent/n.tar.zst\",sha256=\"h\",floor={glibc=\"2.35\"}}\n",
        )
        .unwrap();
        let old = HostFacts {
            libc: Libc::Glibc("2.31".into()),
            ..HostFacts::default()
        };
        let new = HostFacts {
            libc: Libc::Glibc("2.39".into()),
            ..HostFacts::default()
        };
        let fresh = tmp("floor-fresh");
        let _ = std::fs::remove_dir_all(&fresh);

        // At/above the floor: the prebuilt, unchanged.
        assert!(matches!(
            plan_install_on(&idx.tool["q"], "linux-x86_64", &fresh, &new),
            InstallAction::Prebuilt { .. }
        ));
        // Below it, with a source recipe: a source build carrying the reason.
        match plan_install_on(&idx.tool["q"], "linux-x86_64", &fresh, &old) {
            InstallAction::Source {
                refused: Some(why), ..
            } => assert!(
                why.contains("glibc >= 2.35") && why.contains("Remedy"),
                "{why}"
            ),
            other => panic!("below the floor must fall back to source, got {other:?}"),
        }
        // Below it, with no source: refused, and executing that downloads
        // nothing — the archive path `execute` would write never appears.
        let action = plan_install_on(&idx.tool["nosrc"], "linux-x86_64", &fresh, &old);
        let InstallAction::Refused { reason } = &action else {
            panic!("no source to fall back to must be Refused, got {action:?}");
        };
        assert!(reason.contains("2.31"), "{reason}");
        let err = execute_install(&action, "nosrc", "1", &fresh, None).unwrap_err();
        assert!(
            format!("{err:#}").contains("Nothing was downloaded"),
            "{err:#}"
        );
        assert!(!fresh.with_extension("download").exists());
        assert!(
            !fresh.exists(),
            "a refused install must not create its prefix"
        );

        // A host that cannot be read abstains: the prebuilt is still offered.
        assert!(matches!(
            plan_install_on(
                &idx.tool["nosrc"],
                "linux-x86_64",
                &fresh,
                &HostFacts::unknown()
            ),
            InstallAction::Prebuilt { .. }
        ));
    }

    /// phase-447 D1 — the ordinary "no dist row for this host" source build is
    /// NOT a refusal, so it must not print one.
    #[test]
    fn a_missing_dist_row_is_not_a_refusal() {
        let idx =
            SdkIndex::parse("[tool.q]\nversion=\"1\"\n[tool.q.source]\ngit=\"g\"\nref=\"r\"\n")
                .unwrap();
        let fresh = tmp("floor-norow");
        match plan_install_on(
            &idx.tool["q"],
            "linux-x86_64",
            &fresh,
            &super::super::host_floor::HostFacts::unknown(),
        ) {
            InstallAction::Source { refused: None, .. } => {}
            other => panic!("expected an unrefused Source, got {other:?}"),
        }
    }

    /// Issue 0833 follow-on — the refspec predicate behind
    /// `ensure_submodule_branch_refspec`. The bug it exists to prevent was a
    /// single-branch clone (`+refs/heads/main:…`) under a `.gitmodules`
    /// declaring `branch = nano-ros`, so the "narrow spec, different branch"
    /// row is the regression case.
    #[test]
    fn refspec_coverage_is_decided_by_the_source_side() {
        let wide = "+refs/heads/*:refs/remotes/origin/*";
        let only_main = "+refs/heads/main:refs/remotes/origin/main";

        assert!(refspecs_cover_branch(wide, "nano-ros"));
        assert!(refspecs_cover_branch(only_main, "main"));
        // The measured zenoh-pico state.
        assert!(!refspecs_cover_branch(only_main, "nano-ros"));
        assert!(!refspecs_cover_branch("", "nano-ros"));

        // Multiple specs: covered if ANY covers it (what --add produces).
        let repaired = format!("{only_main}\n+refs/heads/nano-ros:refs/remotes/origin/nano-ros");
        assert!(refspecs_cover_branch(&repaired, "nano-ros"));
        assert!(refspecs_cover_branch(&repaired, "main"));
        assert!(!refspecs_cover_branch(&repaired, "some-other-branch"));

        // The DESTINATION side must not decide it: a spec whose source is
        // `main` does not provide `nano-ros` merely by naming it on the right.
        assert!(!refspecs_cover_branch(
            "+refs/heads/main:refs/remotes/origin/nano-ros",
            "nano-ros"
        ));

        // A missing `+` is still a valid refspec.
        assert!(refspecs_cover_branch(
            "refs/heads/nano-ros:refs/remotes/origin/nano-ros",
            "nano-ros"
        ));
        // Prefix collisions are not matches.
        assert!(!refspecs_cover_branch(
            "+refs/heads/nano:refs/remotes/origin/nano",
            "nano-ros"
        ));
    }

    #[test]
    fn provision_source_no_fetch_present_and_dry_run() {
        // Version-only source → no fetch step.
        let none = SourcePackage {
            version: "1".into(),
            ..Default::default()
        };
        assert_eq!(
            provision_source("x", &none, Path::new("/ws"), false, None).unwrap(),
            SourceDisposition::NoFetch
        );

        // Clone mode, dest already populated → AlreadyPresent (no git run).
        let ws = tmp("prov-src");
        let dest_rel = "third-party/lwip";
        let dest_abs = ws.join(dest_rel);
        std::fs::create_dir_all(&dest_abs).unwrap();
        std::fs::write(dest_abs.join("CMakeLists.txt"), "x").unwrap();
        let clone = SourcePackage {
            version: "2.2.0".into(),
            env: None,
            git: Some("https://example/lwip.git".into()),
            git_ref: Some("STABLE-2_2_0".into()),
            dest: Some(dest_rel.into()),
            // Named rather than `..Default::default()`: this literal is
            // exhaustive on purpose, so a new field makes the test state its
            // answer instead of inheriting one (phase-440 added this one).
            location: SourceLocation::Workspace,
            submodule: None,
            shallow: true,
            recursive: true,
            build_stage: false,
            builds_in_place: false,
            check: None,
            python: Default::default(),
            // Provisioning does not read it (issue 2068: only the plan does).
            system: Vec::new(),
            interop: None,
            archives: Vec::new(),
        };
        assert_eq!(
            provision_source("lwip", &clone, &ws, false, None).unwrap(),
            SourceDisposition::AlreadyPresent
        );

        // Clone mode, empty dest, dry-run → Planned (no git run).
        let empty = SourcePackage {
            dest: Some("third-party/empty".into()),
            ..clone.clone()
        };
        assert_eq!(
            provision_source("lwip", &empty, &ws, true, None).unwrap(),
            SourceDisposition::Planned
        );

        // Clone mode, location = "store", NO dest — issue 1276.
        //
        // This is not a hypothetical shape: `SdkIndex::validate` REFUSES a
        // store source that carries a `dest` (phase-440 removed it so the
        // store path could not be spelled twice), so "store + no dest" is the
        // only legal spelling and `[source.rosidl]` is it. This arm used to
        // `expect("clone mode has a dest")` and panicked — after provisioning
        // every earlier package in the plan.
        //
        // Dry-run, so the assertion is about REACHING the decision rather than
        // about cloning: a panic cannot be dry-run past.
        let store_src = SourcePackage {
            dest: None,
            location: SourceLocation::Store,
            ..clone.clone()
        };
        assert_eq!(
            provision_source("rosidl-ish", &store_src, &ws, true, None).unwrap(),
            SourceDisposition::Planned
        );

        // And it resolves to the STORE, not to something under the workspace —
        // a fix that stopped the panic by inventing a workspace path would pass
        // the assertion above and put the tree in the wrong place.
        let resolved = source_dir_of("rosidl-ish", &store_src, &ws)
            .expect("a store source resolves without a dest");
        assert!(
            resolved.starts_with(crate::orchestration::store::root()),
            "store source resolved outside the store: {}",
            resolved.display()
        );
        assert!(
            resolved.ends_with(Path::new("sources/rosidl-ish/2.2.0")),
            "store source path is derived from name + version: {}",
            resolved.display()
        );

        std::fs::remove_dir_all(&ws).ok();
    }

    /// Run `cmd` in `dir` with the inherited git environment CLEARED.
    ///
    /// Issues 0986/0988: `GIT_DIR` & co. override both a path argument and
    /// `git -C`, and a session running from a linked worktree — which is how
    /// the agent sessions here work — has `GIT_DIR` set. Inheriting it would
    /// point every `git init` in this test at the CALLER's repository. Every
    /// `GIT_*` name goes, not a hand-picked four of git's sixteen.
    fn git_sh(dir: &Path, cmd: &str) {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", cmd]).current_dir(dir);
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GIT_") {
                c.env_remove(&k);
            }
        }
        let ok = c
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            // `submodule add` clones the upstream in a CHILD process, and git
            // has refused the `file` transport for submodules since CVE-2022-
            // 39253. A `git config` in the superproject does not reach that
            // child; `GIT_CONFIG_*` does. Setup only — the code under test
            // never needs it, because a deinit keeps `.git/modules/<name>` and
            // `submodule update --init` re-checks-out from there with no clone.
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "protocol.file.allow")
            .env("GIT_CONFIG_VALUE_0", "always")
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(ok, "command failed in {}: {cmd}", dir.display());
    }

    /// A superproject with one submodule, checked out at its recorded pin.
    /// Returns (workspace, submodule path relative to it).
    fn superproject_with_submodule(tag: &str) -> (PathBuf, &'static str) {
        let root = crate::test_support::scratch_dir(tag);
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        git_sh(
            &upstream,
            "git init -q . && echo hi > f.txt && git add f.txt && git commit -qm one",
        );

        let ws = root.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        git_sh(&ws, "git init -q . && git commit -q --allow-empty -m base");
        git_sh(
            &ws,
            "git submodule --quiet add ../upstream third-party/sub \
             && git commit -qm add-sub",
        );
        (ws, "third-party/sub")
    }

    fn submodule_source(path: &str, recursive: bool) -> SourcePackage {
        SourcePackage {
            version: "1".into(),
            env: None,
            submodule: Some(path.into()),
            // Exhaustive on purpose, like the clone literal above: a new field
            // must state its answer rather than inherit one.
            git: None,
            git_ref: None,
            dest: None,
            location: SourceLocation::Workspace,
            // The scratch upstream is a local path; `--depth 1` over the file
            // transport is a different (and irrelevant) question from the one
            // under test.
            shallow: false,
            recursive,
            build_stage: false,
            builds_in_place: false,
            check: None,
            python: Default::default(),
            // Provisioning does not read it (issue 2068: only the plan does).
            system: Vec::new(),
            interop: None,
            archives: Vec::new(),
        }
    }

    /// Issue 1775 — two provisioners of one source EXCLUDE each other, across
    /// open file descriptions (what two processes have), and the lock lives in
    /// the git dir, never the work tree.
    ///
    /// The race itself is git's: `check fast` ran gates in parallel in a fresh
    /// worktree, two reached `git fetch` in one submodule, and the loser died on
    /// `shallow.lock: File exists`. Measured against a pre-fix build of this
    /// tree, 3 parallel `nros setup --source mbedtls` failed 2/3, 1/3, 2/3
    /// over three rounds; with the lock, 0/3 in each. What is asserted here is
    /// the mechanism, because a network race does not reproduce on demand.
    #[test]
    fn two_provisioners_of_one_source_wait_for_each_other() {
        let (ws, path) = superproject_with_submodule("provision-lock");
        let src = submodule_source(path, false);
        let first = provision_lock("sub", &src, &ws)
            .unwrap()
            .expect("a workspace checkout has a git dir to lock in");
        let (tx, rx) = std::sync::mpsc::channel();
        let (ws2, src2) = (ws.clone(), src.clone());
        let second = std::thread::spawn(move || {
            let held = provision_lock("sub", &src2, &ws2).unwrap();
            tx.send(()).unwrap();
            held
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(400))
                .is_err(),
            "the second provisioner did not wait for the first"
        );
        drop(first);
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("the second provisioner never got the lock after the first released it");
        assert!(second.join().unwrap().is_some());
        let ws_s = ws.to_string_lossy();
        let status = sh_capture(
            &[
                "git",
                "-C",
                &ws_s,
                "status",
                "--porcelain",
                "--untracked-files=all",
            ],
            None,
        )
        .unwrap();
        assert_eq!(
            status.trim(),
            "",
            "the provision lock must not appear in the work tree"
        );
    }

    /// RFC-0099 D6 — a submodule already at its recorded pin is a SKIP, and
    /// the skip is asserted as "which commands ran", never as elapsed time.
    ///
    /// The measurement that motivated it (153.82 s of repeat `nros setup
    /// mps2-an385-baremetal`) is a property of this host's clone sizes and its
    /// network; the DEFECT is that `git submodule update --init --recursive`
    /// ran at all. So the log is the assertion: a read-only `submodule status`
    /// probe, and nothing that fetches, clones, checks out or updates.
    #[test]
    fn a_submodule_at_its_pin_is_skipped_without_fetching_anything() {
        let (ws, path) = superproject_with_submodule("submodule-present");
        let src = submodule_source(path, false);

        let _ = take_command_log();
        assert_eq!(
            provision_source("sub", &src, &ws, false, None).unwrap(),
            SourceDisposition::AlreadyPresent
        );

        let ran = take_command_log();
        assert!(
            ran.iter().any(|c| c.contains("submodule status")),
            "the skip must be DECIDED by a probe, not assumed: {ran:?}"
        );
        for verb in ["submodule update", "fetch", "clone", "checkout"] {
            assert!(
                !ran.iter().any(|c| c.contains(verb)),
                "`{verb}` ran for a submodule already at its pin: {ran:?}"
            );
        }
    }

    /// The negative control, and the reason the test above cannot be satisfied
    /// by a predicate that always answers "present". An UNINITIALISED submodule
    /// reads `-` in column 0, which is work, so `submodule update` must run.
    #[test]
    fn an_uninitialised_submodule_is_still_provisioned() {
        let (ws, path) = superproject_with_submodule("submodule-absent");
        git_sh(&ws, "git submodule deinit -f third-party/sub");

        let src = submodule_source(path, false);
        let _ = take_command_log();
        assert_eq!(
            provision_source("sub", &src, &ws, false, None).unwrap(),
            SourceDisposition::Provisioned
        );
        let ran = take_command_log();
        assert!(
            ran.iter().any(|c| c.contains("submodule update")),
            "an uninitialised submodule must be updated: {ran:?}"
        );
        assert!(
            ws.join(path).join("f.txt").is_file(),
            "the submodule was reported provisioned but its content is absent"
        );
    }

    /// `git status` in `dir`, through the same env-clearing runner the code
    /// under test uses. `Err` is the issue-1621 symptom.
    fn status_of(dir: &Path) -> Result<String> {
        let d = dir.to_string_lossy();
        sh_capture(&["git", "-C", &d, "status", "--porcelain"], None)
    }

    /// Issue 1621 — a provision that FAILS removes what it created.
    ///
    /// The gitlink records a commit the submodule's repository does not have,
    /// so `submodule update` reconnects the (kept, deinit'd) module dir, writes
    /// `<path>/.git`, and then fails its checkout. The module dir existed
    /// before the step and must survive it; the gitlink did not, and must go.
    #[test]
    fn a_failed_submodule_provision_removes_the_gitlink_it_wrote() {
        let (ws, path) = superproject_with_submodule("submodule-failed");
        git_sh(&ws, "git submodule deinit -f third-party/sub");
        git_sh(
            &ws,
            "git update-index --cacheinfo \
             160000,1234567890123456789012345678901234567890,third-party/sub \
             && git commit -qm unreachable-pin",
        );
        let ws_s = ws.to_string_lossy();
        let module_dir = PathBuf::from(
            sh_capture(
                &[
                    "git",
                    "-C",
                    &ws_s,
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "modules/third-party/sub",
                ],
                None,
            )
            .unwrap(),
        );
        assert!(module_dir.is_dir(), "deinit keeps the module dir");

        let src = submodule_source(path, false);
        let err = provision_source("sub", &src, &ws, false, None)
            .expect_err("a pin the submodule does not have cannot be provisioned");
        assert!(
            !ws.join(path).join(".git").exists(),
            "the failed provision left the gitlink it wrote: {err:?}"
        );
        assert!(
            module_dir.is_dir(),
            "a module dir that existed before was removed"
        );
        status_of(&ws).expect("git status must still work after a failed provision");
    }

    /// Issue 1621, measured shape — a LINKED worktree whose `<path>/.git`
    /// names a module dir that does not exist. Reproduced here first (the
    /// assertion that `git status` fails), then provisioned: whatever the
    /// provision's own outcome, the worktree's git must work afterwards.
    ///
    /// The provision itself fails here — re-cloning needs the `file`
    /// transport, which git refuses for submodules (CVE-2022-39253) and the
    /// code under test rightly does not override — and that is the point:
    /// the healed gitlink must not come back with the failure.
    #[test]
    fn a_gitlink_naming_no_repository_is_removed_in_a_linked_worktree() {
        let (ws, path) = superproject_with_submodule("submodule-dangling");
        let wt = ws.parent().unwrap().join("wt");
        git_sh(&ws, "git worktree add -q --detach ../wt");
        git_sh(&wt, "git submodule update --init third-party/sub");
        let wt_s = wt.to_string_lossy();
        let module_dir = PathBuf::from(
            sh_capture(
                &[
                    "git",
                    "-C",
                    &wt_s,
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "modules/third-party/sub",
                ],
                None,
            )
            .unwrap(),
        );
        let ws_s = ws.to_string_lossy();
        let main_module_dir = PathBuf::from(
            sh_capture(
                &[
                    "git",
                    "-C",
                    &ws_s,
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "modules/third-party/sub",
                ],
                None,
            )
            .unwrap(),
        );
        assert!(
            module_dir.is_dir() && module_dir != main_module_dir,
            "a linked worktree keeps its own module dir: {}",
            module_dir.display()
        );
        // The measured state: the module dir is gone and `<path>/.git` is the
        // only thing left, a file naming it.
        std::fs::remove_dir_all(&module_dir).unwrap();
        std::fs::remove_file(wt.join(path).join("f.txt")).unwrap();
        assert!(
            status_of(&wt).is_err(),
            "the reproduction: a gitlink naming no repository breaks `git status`"
        );

        let src = submodule_source(path, false);
        let _ = provision_source("sub", &src, &wt, false, None);
        status_of(&wt).expect("git status must work again after a provision");
        assert!(
            !wt.join(path).join(".git").is_file()
                || sh_capture(
                    &[
                        "git",
                        "-C",
                        &wt.join(path).to_string_lossy(),
                        "rev-parse",
                        "--git-dir"
                    ],
                    None
                )
                .is_ok(),
            "a gitlink naming no repository survived the provision"
        );
        status_of(&ws).expect("the main checkout is untouched");
    }

    /// The other half of the discrimination, and the one that would be a
    /// CORRECTNESS bug rather than a slow one: a checkout that has drifted off
    /// the recorded pin reads `+`, and must be moved back rather than skipped.
    /// A probe keyed on "the directory is populated" — the clone arm's test —
    /// would call this present and leave the wrong commit in place.
    #[test]
    fn a_submodule_off_its_recorded_pin_is_not_mistaken_for_present() {
        let (ws, path) = superproject_with_submodule("submodule-drifted");
        let sub = ws.join(path);
        git_sh(
            &sub,
            "echo drift > f.txt && git add f.txt && git commit -qm two",
        );

        let src = submodule_source(path, false);
        let _ = take_command_log();
        assert_eq!(
            provision_source("sub", &src, &ws, false, None).unwrap(),
            SourceDisposition::Provisioned
        );
        assert!(
            take_command_log()
                .iter()
                .any(|c| c.contains("submodule update")),
            "a drifted pin must be checked back out"
        );
        assert_eq!(
            std::fs::read_to_string(sub.join("f.txt")).unwrap().trim(),
            "hi",
            "the recorded pin was not restored"
        );
    }

    /// `--recursive` is passed to the PROBE only when the source asked for it.
    /// Descending unasked would let a nested submodule the index never wanted
    /// report `-` and force a full provision of a source that is already done.
    #[test]
    fn the_probe_descends_only_when_the_source_is_recursive() {
        let (ws, path) = superproject_with_submodule("submodule-recursive");

        for recursive in [true, false] {
            let _ = take_command_log();
            provision_source("sub", &submodule_source(path, recursive), &ws, false, None).unwrap();
            let probe = take_command_log()
                .into_iter()
                .find(|c| c.contains("submodule status"))
                .expect("the probe ran");
            assert_eq!(
                probe.contains("--recursive"),
                recursive,
                "probe `{probe}` disagrees with recursive={recursive}"
            );
        }
    }

    /// Issue 1304 — an INSTALLED SDK root: a plain directory, NOT a repository,
    /// whose index copy states the release's pins. The pin deliberately LAGS the
    /// upstream tip, which is the normal state of a submodule pin and the case
    /// a fetch-by-branch would get wrong.
    ///
    /// Returns (sdk root, submodule path, pinned commit).
    fn installed_root_with_pin(tag: &str) -> (PathBuf, &'static str, String) {
        let root = crate::test_support::scratch_dir(tag);
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        // allowAnySHA1InWant: a property of the SERVER, which GitHub has and a
        // bare local repository does not — the pin below is not a ref tip.
        git_sh(
            &upstream,
            "git init -q . && git config uploadpack.allowAnySHA1InWant true \
             && echo pinned > f.txt && git add f.txt && git commit -qm one \
             && git rev-parse HEAD > ../pinned \
             && echo tip > f.txt && git commit -qam two",
        );
        let pinned = std::fs::read_to_string(root.join("pinned"))
            .unwrap()
            .trim()
            .to_string();

        let sdk = root.join("sdk-root");
        std::fs::create_dir_all(&sdk).unwrap();
        let path = "third-party/sub";
        // The root's own index copy states the pin (RFC-0103 D5): a release
        // carries no gitlinks, and no `.git` here makes this an installed root.
        std::fs::write(
            sdk.join(ROOT_INDEX_FILE),
            format!(
                "[source.sub]\nversion = \"1\"\ndest = \"{path}\"\nsubmodule = \"{path}\"\n\
                 git = \"file://{}\"\nref = \"{pinned}\"\n",
                upstream.display()
            ),
        )
        .unwrap();
        (sdk, path, pinned)
    }

    /// The defect itself: with no repository in the workspace, the source is
    /// cloned AT the recorded commit — not the tip — into the same
    /// checkout-relative path a checkout would hold it at. And nothing in the
    /// checkout arm ran: `submodule status`, `submodule update` and `ls-tree`
    /// all need a superproject that does not exist here.
    #[test]
    fn an_installed_root_clones_a_submodule_source_at_its_recorded_pin() {
        let (sdk, path, pinned) = installed_root_with_pin("pins-provision");
        let src = SourcePackage {
            shallow: true,
            ..submodule_source(path, true)
        };

        let _ = take_command_log();
        assert_eq!(
            provision_source("sub", &src, &sdk, false, None).unwrap(),
            SourceDisposition::Provisioned
        );
        let ran = take_command_log();
        assert!(
            ran.iter()
                .any(|c| c.contains("fetch") && c.contains("--depth 1") && c.ends_with(&pinned)),
            "the source must be fetched BY the recorded commit: {ran:?}"
        );
        // The checkout arm is `git -C <workspace> …` in every command it runs
        // (`submodule status`, `submodule update … -- <path>`, `ls-tree`); here
        // the workspace is not a repository, so nothing may address it.
        let at_root = format!("-C {} ", sdk.display());
        assert!(
            !ran.iter()
                .any(|c| c.contains(&at_root) || c.contains("ls-tree")),
            "a checkout-arm command ran against an installed root that has no repository: {ran:?}"
        );
        assert_eq!(
            std::fs::read_to_string(sdk.join(path).join("f.txt"))
                .unwrap()
                .trim(),
            "pinned",
            "checked out something other than the recorded commit"
        );
    }

    /// Issue 2447 — a dry run reports what a real run WOULD do, on each
    /// submodule arm: absent is "would provision", present is a skip. It
    /// used to answer "would provision" for every submodule source, so a
    /// fully provisioned store (a starter image) read as four to fetch.
    #[test]
    fn a_dry_run_reports_a_present_submodule_source_as_present() {
        // Installed root, recorded pin: absent, then present after a real run.
        let (sdk, path, _) = installed_root_with_pin("dry-run-installed");
        let src = submodule_source(path, true);
        assert_eq!(
            provision_source("sub", &src, &sdk, true, None).unwrap(),
            SourceDisposition::Planned
        );
        provision_source("sub", &src, &sdk, false, None).unwrap();
        let _ = take_command_log();
        assert_eq!(
            provision_source("sub", &src, &sdk, true, None).unwrap(),
            SourceDisposition::AlreadyPresent
        );
        for verb in ["fetch", "clone", "checkout", "init", "update"] {
            assert!(
                !take_command_log().iter().any(|c| c.contains(verb)),
                "a dry run ran `{verb}`"
            );
        }

        // Checkout: present at its pin, then drifted off it.
        let (ws, path) = superproject_with_submodule("dry-run-checkout");
        let src = submodule_source(path, false);
        assert_eq!(
            provision_source("sub", &src, &ws, true, None).unwrap(),
            SourceDisposition::AlreadyPresent
        );
        git_sh(
            &ws.join(path),
            "echo drift > f.txt && git add f.txt && git commit -qm two",
        );
        assert_eq!(
            provision_source("sub", &src, &ws, true, None).unwrap(),
            SourceDisposition::Planned,
            "a drifted checkout is something a real run would move"
        );
    }

    /// RFC-0099 D6's promise, kept on the installed arm: a second `nros setup`
    /// over a source already at its pin touches nothing on the network.
    #[test]
    fn an_installed_source_at_its_pin_is_skipped_without_fetching() {
        let (sdk, path, _) = installed_root_with_pin("pins-repeat");
        let src = submodule_source(path, true);
        provision_source("sub", &src, &sdk, false, None).unwrap();

        let _ = take_command_log();
        assert_eq!(
            provision_source("sub", &src, &sdk, false, None).unwrap(),
            SourceDisposition::AlreadyPresent
        );
        let ran = take_command_log();
        for verb in ["fetch", "clone", "checkout", "init"] {
            assert!(
                !ran.iter().any(|c| c.contains(verb)),
                "`{verb}` ran for an installed source already at its pin: {ran:?}"
            );
        }
    }

    /// An installed root whose index states no pin for the source is a named
    /// failure — not a fall-through into the checkout arm, which is issue
    /// 1304's `git ls-tree` in a non-repository all over again.
    #[test]
    fn an_installed_root_without_a_pin_for_the_source_says_so() {
        let (sdk, _, _) = installed_root_with_pin("pins-missing");
        let err = provision_source(
            "other",
            &submodule_source("third-party/other", false),
            &sdk,
            false,
            None,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("states no `git`/`ref` for [source.other]"),
            "the error must name the missing pin: {msg}"
        );
    }

    /// RFC-0103 D5 — a store-first submodule source is materialised as a
    /// read-only `git archive` keyed `<version>+<sha8>`; a second pin hardlinks
    /// every file it shares with the first, and re-provisioning a present pin
    /// touches nothing.
    #[test]
    fn a_store_source_is_archived_read_only_and_a_second_pin_hardlinks_the_first() {
        use std::os::unix::fs::MetadataExt;
        let root = crate::test_support::scratch_dir("store-materialise");
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        git_sh(
            &upstream,
            "git init -q . && git config uploadpack.allowAnySHA1InWant true \
             && echo same > same.txt && echo one > moved.txt && git add . \
             && git commit -qm one && git rev-parse HEAD > ../one \
             && echo two > moved.txt && git commit -qam two && git rev-parse HEAD > ../two",
        );
        let read = |f: &str| {
            std::fs::read_to_string(root.join(f))
                .unwrap()
                .trim()
                .to_string()
        };
        let (one, two) = (read("one"), read("two"));
        let store = root.join("store");
        let ws = root.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let src_at = |r: &str| SourcePackage {
            location: SourceLocation::Store,
            git: Some(format!("file://{}", upstream.display())),
            git_ref: Some(r.to_string()),
            ..submodule_source("third-party/sub", false)
        };
        let pin_at = |r: &str| RecordedPin {
            url: format!("file://{}", upstream.display()),
            commit: r.to_string(),
        };

        let d1 = nros_build_paths::locate::store_path(&locate_row("sub", &src_at(&one)), &store);
        assert!(d1.ends_with(format!(
            "sources/sub/{}+{}",
            src_at(&one).version,
            &one[..8]
        )));
        assert_eq!(
            materialise_into(&store, "sub", &src_at(&one), &ws, &pin_at(&one), false).unwrap(),
            SourceDisposition::Provisioned
        );
        assert_eq!(
            std::fs::read_to_string(d1.join("moved.txt")).unwrap(),
            "one\n"
        );
        assert!(
            !d1.join(".git").exists(),
            "an archive carries no repository"
        );
        assert!(
            std::fs::metadata(d1.join("same.txt"))
                .unwrap()
                .permissions()
                .readonly()
        );
        assert_eq!(read_provenance_ref(&d1).as_deref(), Some(one.as_str()));

        // Present at its pin: the predicate a dry run asks says so
        // (issue 2447), and a second pin is not present yet.
        assert!(store_source_present(
            &store,
            "sub",
            &src_at(&one),
            &pin_at(&one)
        ));
        assert!(!store_source_present(
            &store,
            "sub",
            &src_at(&two),
            &pin_at(&two)
        ));
        // Present at its pin: nothing runs.
        let _ = take_command_log();
        assert_eq!(
            materialise_into(&store, "sub", &src_at(&one), &ws, &pin_at(&one), false).unwrap(),
            SourceDisposition::AlreadyPresent
        );
        assert!(take_command_log().is_empty());

        let d2 = nros_build_paths::locate::store_path(&locate_row("sub", &src_at(&two)), &store);
        materialise_into(&store, "sub", &src_at(&two), &ws, &pin_at(&two), false).unwrap();
        assert_eq!(
            std::fs::read_to_string(d2.join("moved.txt")).unwrap(),
            "two\n"
        );
        let ino = |d: &Path, f: &str| std::fs::metadata(d.join(f)).unwrap().ino();
        assert_eq!(
            ino(&d1, "same.txt"),
            ino(&d2, "same.txt"),
            "unchanged file not hardlinked"
        );
        assert_ne!(
            ino(&d1, "moved.txt"),
            ino(&d2, "moved.txt"),
            "a changed file was shared"
        );
    }

    /// The contributor's arm is untouched: a CHECKOUT has a `.git`, so its
    /// sources still come from its own gitlinks — the property the
    /// ownership guard (phase-431 W1) exists for, one layer down.
    #[test]
    fn a_checkout_never_reads_recorded_pins() {
        let (ws, path) = superproject_with_submodule("pins-checkout");
        assert!(recorded_pin(&ws, "sub").unwrap().is_none());
        let _ = take_command_log();
        provision_source("sub", &submodule_source(path, false), &ws, false, None).unwrap();
        assert!(
            take_command_log()
                .iter()
                .any(|c| c.contains("submodule status")),
            "a checkout's source must still be decided by its gitlink"
        );
    }
}

#[cfg(test)]
mod sdk_drift_tests {
    //! issue 2716 -- `nros doctor` compares the store with every pin. A
    //! synthetic store and index, so each verdict is pinned to a fixture this
    //! test owns and never to whatever a developer's `~/.nros` holds.
    use super::*;
    use crate::orchestration::sdk_index::{SdkIndex, ToolNeed};

    const INDEX: &str = r#"
[tool.okay]
version = "2.0-nros1"
need = "required"

[tool.drifted]
version = "0.17.0-nros1"
need = "opt-in"

[tool.gone]
version = "1.0-nros1"
need = "required"

[tool.optional]
version = "3.0-nros1"
need = "opt-in"

[tool.boarded]
version = "4.0-nros1"
need = "opt-in"

[retired.retired]
since = "0123456789"
reason = "replaced by something else"

[retired.never-installed]
since = "0123456789"
reason = "a retired row with no store dir is not reported"
"#;

    fn install(root: &Path, tool: &str, version: &str) {
        let prefix = tool_prefix(root, tool, version);
        std::fs::create_dir_all(&prefix).unwrap();
        std::fs::write(
            prefix.join(".nros-provenance"),
            format!("kind = \"prebuilt\"\nversion = \"{version}\"\n"),
        )
        .unwrap();
    }

    fn store(tag: &str) -> PathBuf {
        let root = crate::test_support::scratch_dir(tag).join("sdk");
        install(&root, "okay", "2.0-nros1");
        install(&root, "okay", "1.0-nros1");
        install(&root, "okay", "2.0-nros0");
        install(&root, "drifted", "0.8.2-nros1");
        // A source tree beside an install is not a version.
        std::fs::create_dir_all(root.join("drifted").join("0.8.src")).unwrap();
        install(&root, "retired", "1.7.2-nros1");
        install(&root, "foreign", "1.0");
        root
    }

    fn state<'a>(d: &'a SdkDrift, name: &str) -> &'a ToolDriftRow {
        d.rows.iter().find(|r| r.name == name).unwrap()
    }

    #[test]
    fn the_store_is_compared_with_every_pin() {
        let index = SdkIndex::parse(INDEX).unwrap();
        let root = store("i2716_drift");
        let d = sdk_drift(&index, &root, &[]);

        let okay = state(&d, "okay");
        assert_eq!(okay.state, ToolDrift::Ok);
        // Superseded, oldest first, and the pin itself is not one of them.
        assert_eq!(okay.superseded, ["1.0-nros1", "2.0-nros0"]);

        // Stale warns whatever the row's need: the old version is what runs.
        assert_eq!(
            state(&d, "drifted").state,
            ToolDrift::Stale {
                have: vec!["0.8.2-nros1".to_string()]
            }
        );
        assert_eq!(state(&d, "gone").state, ToolDrift::MissingRequired);
        assert_eq!(state(&d, "optional").state, ToolDrift::AbsentOptIn);
        assert_eq!(state(&d, "boarded").state, ToolDrift::AbsentOptIn);

        // An unindexed dir is retired (with its reason) or unknown; a retired
        // row with no dir on disk is not reported at all.
        assert_eq!(
            d.retired,
            [(
                "retired".to_string(),
                "0123456789".to_string(),
                "replaced by something else".to_string()
            )]
        );
        assert_eq!(d.unknown, ["foreign"]);
    }

    /// A tool a `[board.*]` row lists is required for that board, whatever its
    /// own row says.
    #[test]
    fn a_board_package_is_required_for_that_board() {
        let index = SdkIndex::parse(INDEX).unwrap();
        let root = store("i2716_board");
        let d = sdk_drift(&index, &root, &["boarded"]);
        assert_eq!(state(&d, "boarded").state, ToolDrift::MissingRequired);
        assert_eq!(state(&d, "optional").state, ToolDrift::AbsentOptIn);
    }

    /// No store at all is every tool absent, never an error.
    #[test]
    fn an_absent_store_is_every_tool_absent() {
        let index = SdkIndex::parse(INDEX).unwrap();
        let root = crate::test_support::scratch_dir("i2716_empty").join("sdk");
        let d = sdk_drift(&index, &root, &[]);
        assert_eq!(state(&d, "gone").state, ToolDrift::MissingRequired);
        assert_eq!(state(&d, "okay").state, ToolDrift::MissingRequired);
        assert_eq!(state(&d, "drifted").state, ToolDrift::AbsentOptIn);
        assert!(d.retired.is_empty() && d.unknown.is_empty());
    }

    /// Read-only: the comparison leaves the store byte-for-byte as it was.
    #[test]
    fn the_comparison_changes_nothing_on_disk() {
        fn listing(root: &Path) -> Vec<PathBuf> {
            let mut out = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    if e.path().is_dir() {
                        stack.push(e.path());
                    }
                    out.push(e.path());
                }
            }
            out.sort();
            out
        }
        let index = SdkIndex::parse(INDEX).unwrap();
        let root = store("i2716_readonly");
        let before = listing(&root);
        let _ = sdk_drift(&index, &root, &["boarded"]);
        assert_eq!(listing(&root), before);
    }

    /// Every row in the shipped index says whether it is required, so the
    /// doctor never has to guess, and never keeps a list of its own.
    #[test]
    fn every_indexed_tool_states_whether_it_is_required() {
        let idx =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        let index = SdkIndex::load(&idx).expect("load nros-sdk-index.toml");
        let unstated: Vec<&str> = index
            .tool
            .iter()
            .filter(|(_, t)| t.need.is_none())
            .map(|(n, _)| n.as_str())
            .collect();
        assert!(
            unstated.is_empty(),
            "[tool.*] rows with no `need = \"required\" | \"opt-in\"`: {unstated:?}"
        );
        assert!(
            index
                .tool
                .values()
                .any(|t| t.need == Some(ToolNeed::Required)),
            "no tool is required: the field is not being read"
        );
    }

    /// The shipped index names the four rows issue 2716 found residue of, each
    /// with the commit that retired it and a reason, and none is also live.
    #[test]
    fn the_shipped_index_names_the_retired_tools() {
        let idx =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        let index = SdkIndex::load(&idx).expect("load nros-sdk-index.toml");
        for name in ["zenohd", "play_launch_parser", "esp32-qemu", "espflash"] {
            let r = index
                .retired
                .get(name)
                .unwrap_or_else(|| panic!("[retired.{name}] missing"));
            assert!(
                r.since.len() >= 10 && r.since.chars().all(|c| c.is_ascii_hexdigit()),
                "[retired.{name}] since = {:?} is not a commit",
                r.since
            );
            assert!(
                !r.reason.trim().is_empty(),
                "[retired.{name}] has no reason"
            );
        }
    }

    /// A name cannot be both pinned and retired: the doctor would call a live
    /// tool retired.
    #[test]
    fn a_retired_name_with_a_live_row_is_refused() {
        let index = SdkIndex::parse(
            "[tool.x]\nversion = \"1\"\n[retired.x]\nsince = \"abc\"\nreason = \"r\"\n",
        )
        .unwrap();
        let err = index.validate().unwrap_err().to_string();
        assert!(err.contains("[retired.x]"), "{err}");
        // An unknown key in a retired row is a schema error, not ignored.
        assert!(
            SdkIndex::parse("[retired.y]\nsince = \"a\"\nreason = \"r\"\nwhy = \"w\"\n").is_err()
        );
    }
}

// Issue 3044 — a store archive unpacks with no host program the setup did not
// ask for. A `.zip` dist ran a system `unzip` from its install step, which a
// fresh host does not have, and failed after the download.
#[cfg(test)]
mod archive_kind_tests {
    use super::*;
    use crate::orchestration::sdk_index::SdkIndex;

    fn shipped() -> SdkIndex {
        let idx =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        SdkIndex::load(&idx).expect("load nros-sdk-index.toml")
    }

    /// Every archive a `[tool.*]` dist or source recipe downloads is a kind the
    /// store can unpack: in-process (a zip), or with host programs
    /// `require_unpack_tools` asks for before the download. A zip's install
    /// step reads `{unpacked}` and never runs `unzip`, and no tool declares
    /// `unzip` as a system need. (`[rust.rustup]` downloads a bare
    /// `rustup-init`, which the rust road runs and nothing unpacks.)
    #[test]
    fn every_shipped_archive_has_an_unpack_path() {
        let index = shipped();
        let mut bad = Vec::new();
        let mut kinds = std::collections::BTreeSet::new();
        for (name, tool) in &index.tool {
            let mut urls: Vec<(&str, Option<&str>)> = tool
                .dist
                .values()
                .map(|d| (d.url.as_str(), d.install.as_deref()))
                .collect();
            if let Some(url) = tool.source.as_ref().and_then(|s| s.url.as_deref()) {
                urls.push((url, None));
            }
            for (url, install) in urls {
                match ArchiveKind::of(url) {
                    None => bad.push(format!(
                        "[tool.{name}] {url}: no unpack path for this archive kind"
                    )),
                    Some(kind) => {
                        kinds.insert(format!("{kind:?}"));
                        if kind == ArchiveKind::Zip {
                            if let Some(cmd) = install {
                                if cmd.contains("unzip") || cmd.contains("{archive}") {
                                    bad.push(format!(
                                        "[tool.{name}] {url}: a zip's install step unzips by itself; \
                                         it reads `{{unpacked}}` instead"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            if tool.system.iter().any(|s| s == "unzip") {
                bad.push(format!(
                    "[tool.{name}] declares `unzip`, which no store unpack needs"
                ));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        // The table is not vacuous: the index ships a zip and a tarball.
        assert!(kinds.contains("Zip") && kinds.len() > 1, "{kinds:?}");
    }

    // GitHub #7728 -- a Debian package unpacks its `data.tar.*` member, and
    // only that: the control member stays out of the prefix.
    #[test]
    fn a_debian_package_unpacks_its_data_member() {
        fn member(name: &str, body: &[u8]) -> Vec<u8> {
            let mut m = format!(
                "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                name,
                0,
                0,
                0,
                "100644",
                body.len()
            )
            .into_bytes();
            m.extend_from_slice(body);
            if body.len() % 2 == 1 {
                m.push(b'\n');
            }
            m
        }
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("usr/lib/picolibc")).unwrap();
        std::fs::write(tree.join("usr/lib/picolibc/libc.a"), b"lib").unwrap();
        let tar = |name: &str, src: &str| {
            let out = dir.path().join(name);
            let ok = std::process::Command::new("tar")
                .args(["-czf"])
                .arg(&out)
                .arg("-C")
                .arg(dir.path().join(src))
                .arg(".")
                .status()
                .unwrap()
                .success();
            assert!(ok, "tar {name}");
            std::fs::read(out).unwrap()
        };
        let data = tar("data.tar.gz", "tree");
        std::fs::create_dir_all(dir.path().join("ctl")).unwrap();
        std::fs::write(dir.path().join("ctl/control"), b"Package: x\n").unwrap();
        let control = tar("control.tar.gz", "ctl");
        let mut deb = b"!<arch>\n".to_vec();
        deb.extend(member("debian-binary", b"2.0\n"));
        deb.extend(member("control.tar.gz", &control));
        deb.extend(member("data.tar.gz", &data));
        let archive = dir.path().join("x_1.0_all.deb");
        std::fs::write(&archive, &deb).unwrap();
        let dest = dir.path().join("prefix");
        undeb(&archive, &dest).expect("unpack the package");
        assert_eq!(
            std::fs::read(dest.join("usr/lib/picolibc/libc.a")).unwrap(),
            b"lib"
        );
        assert!(
            !dest.join("control").exists(),
            "the control member stays out"
        );
        // Not a package: refused by name, never unpacked as something else.
        std::fs::write(&archive, b"not an ar archive").unwrap();
        let err = undeb(&archive, &dir.path().join("p2")).unwrap_err();
        assert!(format!("{err:#}").contains("not an ar archive"), "{err:#}");
    }

    #[test]
    fn archive_kind_reads_the_suffix_and_refuses_the_rest() {
        assert_eq!(
            ArchiveKind::of("https://x/a/ninja-linux.zip"),
            Some(ArchiveKind::Zip)
        );
        assert_eq!(
            ArchiveKind::of("https://x/c-17-py3-none-any.whl"),
            Some(ArchiveKind::Zip)
        );
        assert_eq!(
            ArchiveKind::of("https://x/d.tar.zst"),
            Some(ArchiveKind::TarZst)
        );
        assert_eq!(
            ArchiveKind::of("http://x/pool/p_1.7.4-1_all.deb"),
            Some(ArchiveKind::Deb)
        );
        assert_eq!(
            ArchiveKind::of("https://x/d.tar.xz?raw=1"),
            Some(ArchiveKind::TarXz)
        );
        assert_eq!(ArchiveKind::of("https://x/d.tgz"), Some(ArchiveKind::TarGz));
        assert_eq!(ArchiveKind::of("https://x/rustup-init"), None);
        assert!(ArchiveKind::Zip.host_programs().is_empty());
        assert!(ArchiveKind::TarZst.host_programs().contains(&"zstd"));
        let err = require_unpack_tools("https://x/d.7z")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot unpack"), "{err}");
    }

    /// The in-process unpack keeps a file's bytes and its executable bit, which
    /// is what a bare `ninja` in a zip needs.
    #[test]
    fn unzip_keeps_contents_and_the_executable_bit() {
        use std::{io::Write as _, os::unix::fs::PermissionsExt as _};
        let dir = crate::test_support::scratch_path("store_unzip");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("a.zip");
        {
            let f = std::fs::File::create(&archive).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let exe = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .unix_permissions(0o755);
            w.start_file("ninja", exe).unwrap();
            w.write_all(b"#!/bin/sh\necho 1.13.2\n").unwrap();
            let plain = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .unix_permissions(0o644);
            w.start_file("sub/readme", plain).unwrap();
            w.write_all(b"hi").unwrap();
            w.finish().unwrap();
        }
        let out = dir.join("out");
        unzip(&archive, &out).unwrap();
        assert_eq!(
            std::fs::read(out.join("ninja")).unwrap(),
            b"#!/bin/sh\necho 1.13.2\n"
        );
        assert_eq!(std::fs::read(out.join("sub/readme")).unwrap(), b"hi");
        let mode = std::fs::metadata(out.join("ninja"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "mode {mode:o}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod source_archive_tests {
    use super::*;
    use crate::orchestration::sdk_index::SourceArchive;

    fn src_with(archives: Vec<SourceArchive>) -> SourcePackage {
        SourcePackage {
            git_ref: Some("abc123".into()),
            archives,
            ..Default::default()
        }
    }

    /// Issue #6532 — an archive is placed only when its bytes match the pin,
    /// a mismatch leaves nothing under the final name, and the check reports
    /// missing and altered files by name.
    #[test]
    fn archives_are_placed_only_when_their_sha256_matches() {
        let t = tempfile::tempdir().unwrap();
        let upstream = t.path().join("up");
        std::fs::create_dir_all(&upstream).unwrap();
        let good = upstream.join("dtc.zip");
        std::fs::write(&good, b"the real archive").unwrap();
        let good_sha = sha256_file(&good).unwrap();
        let url = format!("file://{}", good.display());
        let dir = t.path().join("dl");

        let ok = src_with(vec![SourceArchive {
            name: "dtc.zip".into(),
            url: url.clone(),
            sha256: good_sha.clone(),
        }]);
        assert!(
            source_archives_problem(&dir, &ok)
                .unwrap()
                .contains("missing")
        );
        provision_archives_into(&dir, "nuttx-kernel", &ok).unwrap();
        assert_eq!(source_archives_problem(&dir, &ok), None);
        // Idempotent: present and verified is kept.
        provision_archives_into(&dir, "nuttx-kernel", &ok).unwrap();

        let bad = src_with(vec![SourceArchive {
            name: "libmetal.zip".into(),
            url,
            sha256: "0".repeat(64),
        }]);
        let err = provision_archives_into(&dir, "nuttx-kernel", &bad).unwrap_err();
        assert!(
            format!("{err:#}").contains("does not match its pin"),
            "{err:#}"
        );
        assert!(!dir.join("libmetal.zip").exists());
        assert!(!dir.join("libmetal.zip.download").exists());

        // An altered file under the final name is reported, not trusted.
        std::fs::write(dir.join("dtc.zip"), b"tampered").unwrap();
        assert!(source_archives_problem(&dir, &ok).is_some());
    }

    #[test]
    fn a_row_with_no_archives_has_no_archive_dir() {
        assert_eq!(source_archives_dir("x", &src_with(vec![])), None);
        let mut s = src_with(vec![SourceArchive::default()]);
        s.git_ref = None;
        assert_eq!(source_archives_dir("x", &s), None);
    }
}
