//! `nros-toolchain.toml` — the per-project pin (phase-440 W7, RFC-0095 D7/D9).
//!
//! The user-audience twin of `rust-toolchain.toml`: a file beside a project
//! that names which nano-ros builds it. Its shape mirrors Rust's deliberately,
//! because the question it answers is the same one and a reader who knows the
//! other should not have to learn a second idiom:
//!
//! ```toml
//! [toolchain]
//! version = "0.5.0-nros1"
//! ```
//!
//! ## Which version string this is, and why it matters
//!
//! The STORE prefix (`0.5.0-nros1`), not the crate version `nros --version`
//! prints (`0.5.0`). They differ by the `-nrosN` repackaging counter, and
//! `scripts/install.sh` already had to state the same distinction for the same
//! reason: the pin's whole job is to name a directory — `toolchains/<version>`
//! (RFC-0095 D2) or today's `sdk/nros/<version>` — so a pin in the other
//! spelling names nothing.
//!
//! [`running_version`] therefore reads the version off the running binary's own
//! store PREFIX, or out of the `share/nros/VERSION` the release asset carries,
//! and never off the crate version. A binary that is in neither shape — a
//! contributor's `packages/cli/target/**` build — has no store version, and
//! this module says so rather than inventing one. Pinning a version that is not
//! in any store is worse than not pinning: the next build dispatches to a
//! directory nobody can create.
//!
//! ## Pin on first build (D9)
//!
//! > A project with no `nros-toolchain.toml` floats, which for embedded output
//! > is a reproducibility bug waiting to be discovered on someone else's
//! > machine.
//!
//! So the first `nros build` WRITES the pin it used and says so — the
//! `Cargo.lock` rule of issues 0359/0378, one layer up. [`write`] refuses to
//! overwrite, which is the other half of that rule: a pin moves only when a dev
//! means it. Nothing in this crate calls [`write`] on an existing file, so
//! `nros self update` — which moves the fronted binary and nothing else
//! (RFC-0095 D7) — cannot move a pin even by accident.
//!
//! ## …except from CI (RFC-0097 D11)
//!
//! D9's write is right interactively and wrong in an automated session:
//! pinning to whatever that runner happens to have installed produces a green
//! build against a toolchain nobody chose, recorded in a file nobody reviewed.
//! So [`pin_on_first_build`] takes a [`Session`] and REFUSES to write when it
//! declares itself automated, naming the file to write and the escape hatch.
//! The refusal is placed after the three arms that write nothing anyway, so a
//! CI job on an already-pinned project — the reproducible case, and the common
//! one — is not touched by it.
//!
//! ## What W6 already assumed about this file
//!
//! `store::PIN_FILE_NAMES` names `nros-toolchain.toml` and reads any file it
//! does not have a schema for as generic TOML, taking every string value at any
//! depth as a version rule (see `store::load_pin_file`). That was written
//! before this schema existed, deliberately, so that W7 could not disarm the
//! delete guard by picking a key name W6 did not guess. The schema above stays
//! inside that envelope: `version` is a string value, so
//! `nros toolchain uninstall` sees it without being taught anything.

use std::path::{Path, PathBuf};

use eyre::{Result, WrapErr, bail};
use serde::Deserialize;

use crate::session::Session;

/// The pin file's name. `store::PIN_FILE_NAMES` names the same constant, so
/// there is one spelling of it in the crate.
pub const FILE_NAME: &str = "nros-toolchain.toml";

/// The `[toolchain]` table.
#[derive(Debug, Deserialize)]
struct PinFile {
    toolchain: ToolchainTable,
}

/// One key per pin form, and exactly one form is set (issue 2645). `git` and
/// `rev` are cargo's spelling of a git dependency, so a reader who knows
/// `{ git = "<url>", rev = "<sha>" }` reads this without a manual.
///
/// Unknown keys stay ignored, as they were when `version` was the only key, so
/// a pin that carried an extra key keeps reading the same.
#[derive(Debug, Deserialize)]
struct ToolchainTable {
    version: Option<String>,
    git: Option<String>,
    rev: Option<String>,
    path: Option<String>,
}

/// Which nano-ros a pin names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinSource {
    /// `version = "<store version>"` -- a release, fetched by `install.sh`.
    Release,
    /// `git = "<url>"` + `rev = "<40-hex sha>"` -- one commit, fetched and
    /// built from source into the store at `toolchains/git-<rev>/`.
    Git { url: String, rev: String },
    /// `path = "<dir>"` -- a nano-ros checkout, absolute after loading; its
    /// own `scripts/bootstrap.sh`-built CLI runs.
    Path(PathBuf),
}

/// A pin that was found and read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    /// The file it came from -- printed in every message, because "which pin"
    /// is the first question when two projects disagree.
    pub path: PathBuf,
    /// The store version it names: the release for [`PinSource::Release`],
    /// `git-<rev>` (its store directory) for [`PinSource::Git`], and
    /// `path:<dir>` for [`PinSource::Path`], which has no store entry.
    pub version: String,
    /// Which form the pin was written in.
    pub source: PinSource,
}

impl Pin {
    /// A release pin, the form every pin had before issue 2645.
    #[must_use]
    pub fn release(path: PathBuf, version: impl Into<String>) -> Self {
        Self {
            path,
            version: version.into(),
            source: PinSource::Release,
        }
    }

    /// Where this pin's binary would live, CONSTRUCTED and never searched
    /// for. A release or git pin names a store directory; a path pin names
    /// its checkout's own build.
    #[must_use]
    pub fn candidate_bins(&self, store: &Path) -> Vec<PathBuf> {
        match &self.source {
            PinSource::Path(dir) => vec![checkout_cli_bin(dir)],
            PinSource::Release | PinSource::Git { .. } => candidate_bins(store, &self.version),
        }
    }

    /// The first of [`Pin::candidate_bins`] that is there.
    #[must_use]
    pub fn installed_bin(&self, store: &Path) -> Option<PathBuf> {
        self.candidate_bins(store).into_iter().find(|p| p.is_file())
    }

    /// How the pin reads on one line: `nano-ros 0.6.0-nros11`,
    /// `nano-ros git 09219edc75 (<url>)`, `nano-ros checkout <dir>`.
    #[must_use]
    pub fn describe(&self) -> String {
        match &self.source {
            PinSource::Release => format!("nano-ros {}", self.version),
            PinSource::Git { url, rev } => format!("nano-ros git {} ({url})", &rev[..10]),
            PinSource::Path(dir) => format!("nano-ros checkout {}", dir.display()),
        }
    }
}

/// The store directory name of a git pin: `git-<rev>`. One spelling, shared
/// by the resolver, the installer and the reclaim guard.
#[must_use]
pub fn git_store_name(rev: &str) -> String {
    format!("git-{rev}")
}

/// The CLI a checkout's `scripts/bootstrap.sh` (and `just setup-cli`) builds.
#[must_use]
pub fn checkout_cli_bin(checkout: &Path) -> PathBuf {
    nros_build_paths::nros_cli_in_checkout(checkout)
}

/// A `rev` must be a full 40-hex commit. A branch, a tag or a short sha is
/// not a pin: each can name a different commit tomorrow (a branch moves, a
/// tag can be re-pointed, a short sha can become ambiguous).
///
/// The one rule for both the loader and `nros pin --rev` (issue 2770): `Ok`
/// is the sha lowercased, `Err` says what `rev` looks like instead.
pub fn full_rev(rev: &str) -> std::result::Result<String, String> {
    if rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(rev.to_ascii_lowercase());
    }
    Err(
        if !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
            format!("a {}-character sha", rev.len())
        } else {
            "a branch or tag name".to_string()
        },
    )
}

/// Why a branch, a tag or a short sha is refused, with the fix.
pub const REV_RULE: &str = "A `rev` must be the full 40-hex commit: a branch moves, a tag \
     can be re-pointed and a short sha can become ambiguous, so none of them names one \
     commit. Resolve it with `git rev-parse <name>^{commit}` and pin that.";

fn check_rev(rev: &str, path: &Path) -> Result<String> {
    full_rev(rev).map_err(|what| {
        eyre::eyre!(
            "{} pins `rev = \"{rev}\"`, which looks like {what}. {REV_RULE}",
            path.display()
        )
    })
}

/// The repository a git pin names when nothing says otherwise.
pub const DEFAULT_GIT_URL: &str = "https://github.com/nano-ros-project/nano-ros";

/// One form of `[toolchain]`, as a pin file is written. A file holds exactly
/// one: writing a form replaces the other two (issue 2770).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinSpec {
    /// `version = "<store version>"`.
    Release(String),
    /// `git = "<url>"` + `rev = "<40-hex commit>"`.
    Git { url: String, rev: String },
    /// `path = "<dir>"`, as written: relative to the pin file's directory, or
    /// absolute.
    Path(String),
}

/// The `path` a pin in `pin_dir` writes for the checkout at `checkout`:
/// relative to `pin_dir`, as the loader reads it. Refuses a directory that is
/// not the root of a nano-ros clone, the loader's own rule.
pub fn path_spec(pin_dir: &Path, checkout: &Path) -> Result<String> {
    let abs = std::fs::canonicalize(checkout)
        .wrap_err_with(|| format!("{} does not exist", checkout.display()))?;
    if !crate::checkout::is_monorepo_root(&abs) {
        bail!(
            "{} is not a nano-ros checkout (no {}). A path pin names the root of a \
             nano-ros clone.",
            abs.display(),
            crate::checkout::MONOREPO_MARKER
        );
    }
    let base = std::fs::canonicalize(pin_dir).unwrap_or_else(|_| pin_dir.to_path_buf());
    let rel = relative(&abs, &base);
    rel.to_str().map(str::to_string).ok_or_else(|| {
        eyre::eyre!(
            "{} is not valid UTF-8, so a pin cannot name it",
            abs.display()
        )
    })
}

/// `target` spelled from `base`: `.` for the same directory, `..` steps for
/// the part of `base` not shared. Both absolute.
fn relative(target: &Path, base: &Path) -> PathBuf {
    let t: Vec<_> = target.components().collect();
    let b: Vec<_> = base.components().collect();
    let common = t.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// The nearest `nros-toolchain.toml` at or above `start`.
///
/// Ancestors, not just `start`: RFC-0095's own open question — *"one
/// `nros-toolchain.toml` at the workspace root is the obvious shape, but it
/// must survive `nros build` invoked from a subdirectory"* — and this is the
/// answer. Same walk `cargo` does for a workspace root, and the same one
/// `store::discover_pin_files` already does for the reclaim verbs.
#[must_use]
pub fn find(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        let candidate = dir.join(FILE_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Read one pin file.
///
/// A file that exists and cannot be read as this schema is an ERROR, never an
/// absent pin — the same asymmetry `store::load_pin_file` states: "no pin" and
/// "I could not tell" must not reach a caller as one value.
pub fn load(path: &Path) -> Result<Pin> {
    let raw = std::fs::read_to_string(path)
        .wrap_err_with(|| format!("read the toolchain pin {}", path.display()))?;
    let parsed: PinFile = toml::from_str(&raw).wrap_err_with(|| {
        format!(
            "parse the toolchain pin {} -- it must carry a `[toolchain]` table with \
             exactly one of\n\n    version = \"<store version>\"\n    \
             git = \"<url>\" and rev = \"<40-hex commit>\"\n    path = \"<nano-ros checkout>\"\n",
            path.display()
        )
    })?;
    let t = parsed.toolchain;
    let nonempty = |v: Option<String>| v.map(|s| s.trim().to_string());
    let (version, git, rev, dir) = (
        nonempty(t.version),
        nonempty(t.git),
        nonempty(t.rev),
        nonempty(t.path),
    );
    let forms = [version.is_some(), git.is_some(), dir.is_some()]
        .iter()
        .filter(|b| **b)
        .count();
    if forms > 1 {
        bail!(
            "{} sets more than one of `version`, `git` and `path` in `[toolchain]`. \
             A pin names one nano-ros: keep exactly one.",
            path.display()
        );
    }
    if rev.is_some() && git.is_none() {
        bail!(
            "{} sets `rev` without `git`. `rev` names a commit OF a repository, as in \
             a cargo git dependency: write the repository URL as `git = \"<url>\"` \
             beside it.",
            path.display()
        );
    }
    let (version, source) = if let Some(url) = git {
        let Some(rev) = rev else {
            bail!(
                "{} sets `git` without `rev`. A git pin names one commit: add \
                 `rev = \"<40-hex commit>\"`.",
                path.display()
            );
        };
        if url.is_empty() {
            bail!("{} names an empty `git` URL.", path.display());
        }
        let rev = check_rev(&rev, path)?;
        (git_store_name(&rev), PinSource::Git { url, rev })
    } else if let Some(dir) = dir {
        // Relative to the directory that holds the pin file, as a cargo `path`
        // dependency is relative to its `Cargo.toml`; absolute as written.
        let base = path.parent().unwrap_or(Path::new("."));
        let joined = base.join(&dir);
        let abs = std::fs::canonicalize(&joined).unwrap_or(joined);
        if !crate::checkout::is_monorepo_root(&abs) {
            bail!(
                "{} pins `path = \"{dir}\"`, and {} is not a nano-ros checkout (no {}). \
                 A path pin names the root of a nano-ros clone.",
                path.display(),
                abs.display(),
                crate::checkout::MONOREPO_MARKER
            );
        }
        (format!("path:{}", abs.display()), PinSource::Path(abs))
    } else {
        match version {
            Some(v) if !v.is_empty() => (v, PinSource::Release),
            _ => bail!(
                "{} names no toolchain in `[toolchain]` (an empty `version`, or no key \
                 at all). A pin with no version is not a floating project, it is an \
                 unreadable one -- delete the file to float, or name a version.",
                path.display()
            ),
        }
    };
    Ok(Pin {
        path: path.to_path_buf(),
        version,
        source,
    })
}

/// [`find`] then [`load`]. `Ok(None)` means "no pin here"; `Err` means "there
/// is one and it is broken".
pub fn find_and_load(start: &Path) -> Result<Option<Pin>> {
    match find(start) {
        Some(p) => load(&p).map(Some),
        None => Ok(None),
    }
}

/// The file this writes, byte for byte. Split out so a test can assert the
/// schema without a filesystem, and so the header lives in one place.
#[must_use]
pub fn render(version: &str) -> String {
    render_spec(&PinSpec::Release(version.to_string()))
}

/// [`render`] for any form: the same header, then the one form's keys.
#[must_use]
pub fn render_spec(spec: &PinSpec) -> String {
    let quoted = |v: &str| toml::Value::String(v.to_string()).to_string();
    let table = match spec {
        PinSpec::Release(v) => format!("version = {}\n", quoted(v)),
        PinSpec::Git { url, rev } => format!("git = {}\nrev = {}\n", quoted(url), quoted(rev)),
        PinSpec::Path(p) => format!("path = {}\n", quoted(p)),
    };
    // RFC-0095 D9; `self update` moves no pin: D7.
    format!(
        "# nano-ros toolchain pin -- written by `nros build` on the first build\n\
         # of this project. It names the nano-ros that builds it,\n\
         # the way `rust-toolchain.toml` names a Rust.\n\
         #\n\
         # It is SOURCE: commit it. Without it the build floats, and firmware\n\
         # built from a floating toolchain is only reproducible by accident.\n\
         #\n\
         # To move it, run `nros pin`, or edit the table. `nros self update`\n\
         # moves the launcher and no pin, so an update never\n\
         # silently rebuilds your image with a different codegen.\n\
         [toolchain]\n\
         {table}"
    )
}

/// Write a pin into `dir`. REFUSES if one is already there.
///
/// The refusal is the D9 half that is easy to leave out: writing "the version
/// it used" every build would move a pin on every `nros self update`, which is
/// exactly the silent rebuild D7 forbids.
pub fn write(dir: &Path, version: &str) -> Result<PathBuf> {
    let path = dir.join(FILE_NAME);
    if path.exists() {
        bail!(
            // issues 0359/0378 (one layer up)
            "{} already exists — refusing to overwrite a pin. A pin moves only \
             when a dev means it; edit the \
             file to change it.",
            path.display()
        );
    }
    std::fs::write(&path, render(version))
        .wrap_err_with(|| format!("write the toolchain pin {}", path.display()))?;
    Ok(path)
}

/// Write a pin into `dir`, REPLACING one that is already there.
///
/// The overwriting spelling of [`write`], and the ONLY caller is `nros pin
/// <version>` — a user typing that command IS the "a dev means it" [`write`]'s
/// refusal exists to require, so re-refusing it there would leave editing the
/// file by hand as the only way to take an upgrade. Nothing automatic reaches
/// this: `nros build`'s D9 path still goes through [`write`], so
/// `nros self update` cannot move a pin.
pub fn set(dir: &Path, version: &str) -> Result<PathBuf> {
    set_spec(dir, &PinSpec::Release(version.to_string()))
}

/// [`set`] for any form. A new pin gets [`render_spec`]'s file. An existing
/// one is edited in place: the `[toolchain]` table loses every form's keys and
/// gains the given form's, so it names exactly that one form, and the rest of
/// the file (the project's own comments included) is kept as it was.
pub fn set_spec(dir: &Path, spec: &PinSpec) -> Result<PathBuf> {
    let path = dir.join(FILE_NAME);
    let text = match std::fs::read_to_string(&path) {
        Ok(old) => edit_spec(&old, spec)
            .wrap_err_with(|| format!("edit the toolchain pin {}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => render_spec(spec),
        Err(e) => {
            return Err(e).wrap_err_with(|| format!("read the toolchain pin {}", path.display()));
        }
    };
    std::fs::write(&path, text)
        .wrap_err_with(|| format!("write the toolchain pin {}", path.display()))?;
    Ok(path)
}

/// `old`, a pin file, with its `[toolchain]` table naming `spec` and nothing
/// else of it changed.
fn edit_spec(old: &str, spec: &PinSpec) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = old.parse()?;
    let table = doc
        .entry("toolchain")
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .ok_or_else(|| eyre::eyre!("`toolchain` is not a table"))?;
    let wanted: Vec<(&str, &str)> = match spec {
        PinSpec::Release(v) => vec![("version", v.as_str())],
        PinSpec::Git { url, rev } => vec![("git", url.as_str()), ("rev", rev.as_str())],
        PinSpec::Path(p) => vec![("path", p.as_str())],
    };
    // A comment above the pin lives in its KEY's decor, so removing the key
    // drops it. Keep the decor of the first pin key the file has, and give it
    // to the first key this form writes.
    let carried = ["version", "git", "rev", "path"]
        .into_iter()
        .find_map(|k| table.key(k).map(|key| key.leaf_decor().clone()));
    for key in ["version", "git", "rev", "path"] {
        if !wanted.iter().any(|(k, _)| *k == key) {
            table.remove(key);
        }
    }
    for (key, val) in &wanted {
        match table.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
            // Same key: replace the value in place, keeping its own decor.
            Some(existing) => {
                let decor = existing.decor().clone();
                *existing = toml_edit::Value::from(*val);
                *existing.decor_mut() = decor;
            }
            None => {
                table.insert(key, toml_edit::value(*val));
            }
        }
    }
    if let (Some(decor), Some((first, _))) = (carried, wanted.first()) {
        if let Some(mut key) = table.key_mut(first) {
            *key.leaf_decor_mut() = decor;
        }
    }
    Ok(doc.to_string())
}

/// How [`running_version`] learned the version — printed beside it, because a
/// version with no provenance is a number a reader has to trust.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionOrigin {
    /// The binary sits at `<store>/{toolchains,sdk/nros}/<version>/bin/nros`,
    /// so the store itself named the version.
    StorePrefix,
    /// `<prefix>/share/nros/VERSION`, written into the release asset by
    /// `.github/workflows/release-nros.yml` from `nros-sdk-index.toml`.
    VersionFile,
}

impl VersionOrigin {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            VersionOrigin::StorePrefix => "store prefix",
            VersionOrigin::VersionFile => "share/nros/VERSION",
        }
    }
}

/// The STORE version of the running binary, if it has one.
///
/// `None` for a checkout build (`packages/cli/target/**`) and for any other
/// layout we do not model — which is the honest answer, not a gap: such a
/// binary corresponds to no store entry, so there is nothing a pin naming it
/// could dispatch to.
///
/// The store prefix wins over the VERSION file when both are available. They
/// agree in every asset `install.sh` writes (it reads the file to CHOOSE the
/// prefix), and where they could disagree the directory is the one that
/// resolves.
#[must_use]
pub fn running_version(exe: &Path) -> Option<(String, VersionOrigin)> {
    if let Some(v) = version_from_store_prefix(exe) {
        return Some((v, VersionOrigin::StorePrefix));
    }
    let prefix = exe.parent()?.parent()?;
    let file = prefix.join("share").join("nros").join("VERSION");
    let raw = std::fs::read_to_string(file).ok()?;
    let v = raw.trim().to_string();
    if v.is_empty() {
        return None;
    }
    Some((v, VersionOrigin::VersionFile))
}

/// `<version>` when `exe` is `<...>/toolchains/<version>/bin/nros` or
/// `<...>/sdk/nros/<version>/bin/nros`.
///
/// Both spellings, because RFC-0095 D2's `toolchains/<version>` is a RENAME of
/// the `sdk/nros/<version>` `scripts/install.sh` writes today and W7 is not the
/// wave that performs it. A reader who only taught this the new name would have
/// written a dispatcher that cannot recognise a single installed host.
fn version_from_store_prefix(exe: &Path) -> Option<String> {
    // .../<version>/bin/<exe>
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let version_dir = bin.parent()?;
    let version = version_dir.file_name()?.to_str()?.to_string();
    let category = version_dir.parent()?;
    match category.file_name()?.to_str()? {
        "toolchains" => Some(version),
        "nros" if category.parent().and_then(Path::file_name)? == "sdk" => Some(version),
        _ => None,
    }
}

/// Where a pinned toolchain's binary would live under `root`, newest layout
/// first. CONSTRUCTED from the version, never searched for — the
/// `sdk_store::tool_dir` rule (issue 0625).
#[must_use]
pub fn candidate_bins(root: &Path, version: &str) -> Vec<PathBuf> {
    vec![
        root.join("toolchains")
            .join(version)
            .join("bin")
            .join("nros"),
        root.join("sdk")
            .join("nros")
            .join(version)
            .join("bin")
            .join("nros"),
    ]
}

/// The first candidate that is actually there.
#[must_use]
pub fn installed_bin(root: &Path, version: &str) -> Option<PathBuf> {
    candidate_bins(root, version)
        .into_iter()
        .find(|p| p.is_file())
}

/// What [`pin_on_first_build`] did, so the caller prints it and a test asserts
/// it without reading stdout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinOutcome {
    /// A pin was already there. Never touched.
    Already(Pin),
    /// D9's case: none existed, so one was written.
    Wrote { path: PathBuf, version: String },
    /// The workspace is inside a nano-ros checkout — the contributor audience
    /// (RFC-0095 D0/D5), whose nano-ros is that clone at whatever HEAD is.
    /// There is no version to name and nothing a pin would change.
    InCheckout(PathBuf),
    /// The running binary has no store version, so there is no honest version
    /// to write. Reported, not silent: an unpinned project is D9's bug, and the
    /// user needs to know they still have it.
    NoRunningVersion,
    /// RFC-0097 D11 — everything was in place to write a pin, and the session
    /// declared itself automated. A pin is a source edit; CI does not make
    /// those.
    RefusedInCi {
        /// The version that WOULD have been written. Carried so the diagnostic
        /// can print the exact file the user should commit — a refusal that
        /// makes the reader go and find the version is a worse refusal.
        version: String,
        /// Where the pin would have gone.
        dir: PathBuf,
        /// The environment variable that declared this automated.
        var: &'static str,
    },
}

impl PinOutcome {
    /// Whether this outcome must STOP the build rather than print a line.
    ///
    /// The other four are advisory — the build proceeds and the message is
    /// context. [`PinOutcome::RefusedInCi`] is not: proceeding would build
    /// against a toolchain nobody recorded, which is the reproducibility bug
    /// the pin exists to prevent, so the caller turns it into an error.
    #[must_use]
    pub const fn is_refusal(&self) -> bool {
        matches!(self, PinOutcome::RefusedInCi { .. })
    }
}

/// RFC-0095 D9, performed.
///
/// `exe` is passed in rather than read from `current_exe()` so the decision is
/// a pure function of two paths and its tests need no installed store on the
/// host running them — the same argument `stale_guard::refuse_if_stale` makes
/// for `workspace`, and `store_reclaim.rs` for the pin search directory.
pub fn pin_on_first_build(workspace: &Path, exe: &Path, session: &Session) -> Result<PinOutcome> {
    if let Some(root) = crate::checkout::find_monorepo_root(workspace) {
        return Ok(PinOutcome::InCheckout(root));
    }
    if let Some(existing) = find_and_load(workspace)? {
        return Ok(PinOutcome::Already(existing));
    }
    let Some((version, _origin)) = running_version(exe) else {
        return Ok(PinOutcome::NoRunningVersion);
    };
    // RFC-0097 D11, asked HERE and not earlier, which is what keeps the blast
    // radius honest. The three arms above are the ones that write nothing
    // anyway: a contributor's checkout, a project that is already pinned, a
    // binary with no version to name. Refusing before them would turn a
    // perfectly reproducible CI build — one that reads an existing pin — into
    // an error, which is the opposite of what D11 asks for.
    if let Some(var) = session.ci_var() {
        return Ok(PinOutcome::RefusedInCi {
            version,
            dir: workspace.to_path_buf(),
            var,
        });
    }
    let path = write(workspace, &version)?;
    Ok(PinOutcome::Wrote { path, version })
}

/// The line `nros build` prints for an outcome — one place, so the message and
/// the decision cannot drift.
#[must_use]
pub fn describe(outcome: &PinOutcome) -> Option<String> {
    match outcome {
        PinOutcome::Already(p) => Some(format!(
            "nros build: toolchain {} (pinned by {})",
            p.version,
            p.path.display()
        )),
        PinOutcome::Wrote { path, version } => Some(format!(
            "nros build: pinned this project to nano-ros {version}\n\
             \x20   wrote {}\n\
             \x20   Commit it. It is what makes this build reproducible on \
             another machine.",
            path.display()
        )),
        // A contributor is told nothing: their nano-ros is the clone they are
        // standing in, they know it, and a line on every build would be noise.
        PinOutcome::InCheckout(_) => None,
        // RFC-0097 D11. The text names a fix that EXISTS, and the FILE is the
        // one thing that always does — `render` is exactly what `nros build`
        // would have written, printed in full so the fix is a copy-paste rather
        // than an expedition.
        //
        // phase-443's own acceptance asked this to name `nros pin <version>`.
        // At the time of writing there is no such verb in this tree, and aiming
        // a blocked CI job at a command that does not run is a worse refusal
        // than none. W2 (PR #859) adds one; when it lands, this text may name
        // it BESIDE the file, never instead of it — a user reading a refusal on
        // a runner cannot run a verb there either, and the file is what they
        // have to commit.
        // RFC-0097 D11; the Cargo.lock rule of issues 0359/0378, one layer up.
        PinOutcome::RefusedInCi { version, dir, var } => Some(format!(
            "nros build: this project is UNPINNED and ${var} is set, so nothing \
             was pinned.\n\
             \x20   A pin is a SOURCE EDIT, and CI does not make those: pinning \
             here would\n\
             \x20   record whatever this runner happens to have installed, and a \
             build green\n\
             \x20   against an unrecorded toolchain is the bug the pin exists to \
             prevent\n\
             \x20   (the rule a committed Cargo.lock keeps for crates, one \
             layer up).\n\
             \x20   Fix it on a developer machine — run `nros build` there once, \
             or write\n\
             \x20   {}/{FILE_NAME} by hand:\n\n\
             {}\n\
             \x20   then commit it.\n\
             \x20   To pin from an automated session anyway: {}=1",
            dir.display(),
            render(version)
                .lines()
                .map(|l| format!("\x20       {l}\n"))
                .collect::<String>(),
            crate::session::ALLOW_ENV,
        )),
        PinOutcome::NoRunningVersion => Some(
            "nros build: warning: this project is UNPINNED and this `nros` has no \
             store version to pin it to.\n\
             \x20   A floating toolchain builds different firmware on a different \
             machine.\n\
             \x20   Install a released nros (scripts/install.sh) and build again, \
             or write nros-toolchain.toml yourself."
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #6103 -- the pin is a file the user commits, so it is keyboard
    /// ASCII in every form: a project with an ASCII-only rule takes it as is.
    #[test]
    fn every_pin_form_renders_ascii_only() {
        for spec in [
            PinSpec::Release("0.5.0-nros1".into()),
            PinSpec::Git {
                url: DEFAULT_GIT_URL.into(),
                rev: "0123456789abcdef0123456789abcdef01234567".into(),
            },
            PinSpec::Path("../nano-ros".into()),
        ] {
            let text = render_spec(&spec);
            if let Some((i, c)) = text.char_indices().find(|(_, c)| !c.is_ascii()) {
                panic!("{spec:?}: non-ASCII {c:?} at byte {i}:\n{text}");
            }
        }
    }

    #[test]
    fn render_round_trips_through_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "0.5.0-nros1").unwrap();
        let pin = load(&path).unwrap();
        assert_eq!(pin.version, "0.5.0-nros1");
    }

    /// `nros pin` moves the pin and keeps the project's own comments: a team's
    /// notes at the top of the file, and beside the table, survive every form.
    #[test]
    fn set_keeps_the_project_s_own_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "# Team note: bump with the firmware release, see RELEASING.md.\n\
             [toolchain]\n\
             # pinned for the field trial\n\
             version = \"0.5.0-nros11\"\n",
        )
        .unwrap();
        set(dir.path(), "0.6.0-nros12").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# Team note: bump with the firmware release"),
            "{text}"
        );
        assert!(text.contains("# pinned for the field trial"), "{text}");
        assert!(!text.contains("written by `nros build`"), "{text}");
        assert_eq!(load(&path).unwrap().version, "0.6.0-nros12");

        let rev = "0123456789abcdef0123456789abcdef01234567";
        set_spec(
            dir.path(),
            &PinSpec::Git {
                url: "https://example.com/nano-ros.git".into(),
                rev: rev.into(),
            },
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Team note"), "{text}");
        assert!(!text.contains("version ="), "{text}");
        assert!(text.contains(rev), "{text}");
        assert!(text.contains("# pinned for the field trial"), "{text}");
    }

    /// A project with no pin yet gets the documented header.
    #[test]
    fn set_writes_the_header_into_a_new_pin() {
        let dir = tempfile::tempdir().unwrap();
        set(dir.path(), "0.6.0-nros12").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
            render("0.6.0-nros12")
        );
    }

    #[test]
    fn a_pin_with_no_version_is_an_error_not_an_absent_pin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "[toolchain]\nversion = \"\"\n").unwrap();
        assert!(load(&path).is_err());
        // And a file that is not this schema at all.
        std::fs::write(&path, "channel = \"stable\"\n").unwrap();
        assert!(load(&path).is_err());
    }

    #[test]
    fn store_prefix_beats_a_version_file_and_a_checkout_has_neither() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        for rel in ["toolchains/1.2.3-nros4", "sdk/nros/9.9.9-nros7"] {
            let bin = store.join(rel).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("nros"), b"x").unwrap();
        }
        assert_eq!(
            running_version(&store.join("toolchains/1.2.3-nros4/bin/nros")),
            Some(("1.2.3-nros4".to_string(), VersionOrigin::StorePrefix))
        );
        assert_eq!(
            running_version(&store.join("sdk/nros/9.9.9-nros7/bin/nros")),
            Some(("9.9.9-nros7".to_string(), VersionOrigin::StorePrefix))
        );
        // A checkout build corresponds to no store entry.
        let checkout = store.join("packages/cli/target/debug");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::write(checkout.join("nros"), b"x").unwrap();
        assert_eq!(running_version(&checkout.join("nros")), None);
    }
}
