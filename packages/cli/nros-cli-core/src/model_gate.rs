//! phase-460 W1 (issue 1420) -- the ONE door a consumer opens a resolved
//! SystemModel through.
//!
//! `nros sync` stages, stamps and renames a resolved model, which is right for
//! the success path. On a REFUSED resolve the resolver writes nothing, so the
//! previous model stayed in place -- and it was intact by every check it would
//! ever meet, because the provenance check hashed the inputs the model RECORDS
//! (those of the resolve that succeeded) and only `run_sync` called it. `nros
//! model-path` handed the path to cmake unchecked; `ws entity-inventory`,
//! `codegen-system` and `codegen entry` loaded whatever the path held. On the
//! island (brief D, E7b) that was an inventory sized from a contract the tree
//! no longer stated.
//!
//! Two rules, one module:
//!
//! 1. QUARANTINE. On refusal the producer moves the previous model to
//!    `<stem>.refused-<utc-stamp>.yaml` beside it (kept for diffing, never
//!    deleted) and writes a `<stem>.refused` marker naming the refusing check
//!    and the input that changed. The path a consumer opens no longer exists,
//!    and the marker refuses every consumer until the next SUCCESSFUL sync
//!    removes it -- even when the inputs are edited back to the last-good
//!    state, because a model whose producer last said no is not current.
//! 2. VERIFY AT EVERY DOOR. [`verify`] is what every consumer that opens a
//!    model calls: `model-path` (so cmake fails at configure, not at boot),
//!    `ws entity-inventory`, `codegen-system`, `codegen entry`, and `run_sync`
//!    itself. It refuses on the marker, then on a resolver pin that
//!    DISAGREES with ours, then on a recorded input whose hash changed, then
//!    on a launch-tree input the model never recorded. One function, so a
//!    further consumer cannot be written without the omission showing in
//!    review. A model recording NO pin is refused by `run_sync`, which can
//!    fix it by re-resolving, and not by a consumer door, which cannot --
//!    see [`PinPolicy`].
//!
//! What this module deliberately does NOT do: re-resolve. A consumer that
//! finds a stale or refused model refuses; resolving at the consumer would put
//! the launch parser back on the cmake path phase-296 deleted, and would let a
//! consumer disagree with the build layer that owns the artifact.
//!
//! The `nros::main!` proc-macro is a door this module cannot reach: it opens
//! the model through `nros_orchestration_ir::model_location::ensure_model`
//! (`packages/core/nros-macros/src/main_macro.rs`), and a proc-macro cannot
//! depend on this crate. So the marker is spelled THERE
//! (`model_location::refusal_marker`) and `ensure_model` refuses on it; it
//! used to re-resolve from the inputs when quarantine left no file, and so
//! built from a model its producer had refused. `nros build` opens models
//! through [`verify_search`] (phase-460 W1 follow-up).

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Extension of the marker beside a model: `system_model.yaml` is refused by
/// `system_model.refused` in the same directory.
pub const MARKER_EXT: &str = nros_orchestration_ir::model_location::REFUSED_MARKER_EXT;

/// `<stem>.refused` beside `<stem>.yaml`.
pub fn marker_path(model: &Path) -> PathBuf {
    nros_orchestration_ir::model_location::refusal_marker(model)
}

/// `<stem>.refused-<utc-stamp>.yaml` beside `<stem>.yaml` -- where the
/// previous model goes on a refused resolve.
pub fn quarantine_path(model: &Path, stamp: &str) -> PathBuf {
    model.with_extension(format!("{MARKER_EXT}-{stamp}.yaml"))
}

/// The two lines a marker records: the check that refused, and the input the
/// producer found changed against the previous model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub check: String,
    pub input: String,
}

impl Marker {
    /// The marker at `path`, or `None` when there is none.
    ///
    /// A marker that exists but cannot be read is still a marker: the file
    /// says "refused" by existing, and the lines only say why.
    pub fn read(path: &Path) -> Option<Marker> {
        if !path.is_file() {
            return None;
        }
        let raw = std::fs::read_to_string(path).unwrap_or_default();
        let mut check = None;
        let mut input = None;
        for line in raw.lines() {
            if let Some(v) = line.strip_prefix("check: ") {
                check = Some(v.trim().to_string());
            } else if let Some(v) = line.strip_prefix("input: ") {
                input = Some(v.trim().to_string());
            }
        }
        Some(Marker {
            check: check.unwrap_or_else(|| "(not recorded)".to_string()),
            input: input.unwrap_or_else(|| "(not recorded)".to_string()),
        })
    }

    fn render(&self) -> String {
        format!(
            "check: {}\ninput: {}\n",
            one_line(&self.check),
            one_line(&self.input)
        )
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// PRODUCER side -- what `run_sync` does when the resolver refuses.
///
/// Moves the previous model (if any) to [`quarantine_path`] and writes the
/// marker. Returns where the previous model went, `None` when there was none
/// (a first resolve that was refused leaves only the marker, so a consumer
/// that would otherwise fall back to resolving on its own still refuses).
pub fn quarantine(model: &Path, check: &str, input: &str) -> std::io::Result<Option<PathBuf>> {
    let kept = if model.is_file() {
        let dest = quarantine_path(model, &utc_stamp());
        std::fs::rename(model, &dest)?;
        Some(dest)
    } else {
        None
    };
    if let Some(dir) = model.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let marker = Marker {
        check: check.to_string(),
        input: input.to_string(),
    };
    std::fs::write(marker_path(model), marker.render())?;
    Ok(kept)
}

/// PRODUCER side -- the next successful resolve removes the marker. The
/// quarantined copies stay; they are in the build tree and named by stamp.
pub fn clear(model: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(marker_path(model)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Why a consumer may not read the model it named.
#[derive(Debug)]
pub enum Refusal {
    /// The producer last said no; the marker names why.
    Refused {
        model: PathBuf,
        marker: PathBuf,
        check: String,
        input: String,
    },
    /// The model exists but its provenance no longer holds.
    Stale { model: PathBuf, reason: String },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Refused {
                model,
                marker,
                check,
                input,
            } => write!(
                f,
                "SystemModel `{}` was refused by its producer and cannot be trusted \
                 (marker `{}`):\n  check: {check}\n  input: {input}\n  \
                 Fix the input and run `nros configure`; the next successful resolve \
                 removes the marker.",
                model.display(),
                marker.display(),
            ),
            Refusal::Stale { model, reason } => write!(
                f,
                "SystemModel `{}` is stale: {reason}\n  Run `nros configure` to re-resolve it.",
                model.display(),
            ),
        }
    }
}

impl std::error::Error for Refusal {}

/// Issue 2350 — what a consumer door does with a [`Refusal::Stale`] model.
///
/// A dry run never configures (Ruling R43), so a model whose inputs moved is
/// still stale when the dry run plans, though the real run would re-resolve it
/// first. Only the front door that RAN that implicit configure knows whether
/// it would have, so it hands the answer down; nothing else may relax the
/// gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StaleModel {
    /// Refuse a stale model: every real build and run, and a dry run whose
    /// implicit configure would not run (nothing would refresh the model).
    #[default]
    Refuse,
    /// A dry run whose implicit configure reported it WOULD configure: read
    /// the model as it stands and say it would be re-resolved. `verb` is the
    /// front door's word (`run`, `build`) for that note.
    WouldReResolve {
        /// The front door's word.
        verb: &'static str,
    },
}

impl StaleModel {
    /// The policy for a front door: [`StaleModel::WouldReResolve`] only for a
    /// dry run whose implicit configure reported it would configure.
    #[must_use]
    pub fn for_dry_run(dry_run: bool, would_configure: bool, verb: &'static str) -> Self {
        if dry_run && would_configure {
            StaleModel::WouldReResolve { verb }
        } else {
            StaleModel::Refuse
        }
    }

    /// THE decision: a stale model passes only under
    /// [`StaleModel::WouldReResolve`], and is announced; a model its producer
    /// refused (the marker) is refused under every policy, because a configure
    /// would refuse it again.
    ///
    /// # Errors
    ///
    /// The refusal, when this policy does not admit it.
    pub fn admit(self, refusal: Refusal) -> Result<PathBuf, Refusal> {
        match (self, refusal) {
            (StaleModel::WouldReResolve { verb }, Refusal::Stale { model, reason }) => {
                eprintln!(
                    "nros {verb}: --dry-run: would re-resolve {}: {reason}",
                    model.display()
                );
                Ok(model)
            }
            (_, r) => Err(r),
        }
    }
}

/// CONSUMER side -- the one gate.
///
/// `model` is the path the consumer is about to open. `bringup_dir` is the
/// package the model was resolved from when the caller knows it; when it does
/// not (`--model <path>` on its own), [`infer_bringup_dir`] recovers it from
/// the two layouts `nros sync` writes, and the input hashes are checked only
/// when that succeeds. The marker and the resolver pin are checked either way,
/// the pin under [`PinPolicy::UnpinnedIsUnverifiable`].
///
/// A model that does not exist and has no marker passes: there is nothing to
/// trust or distrust, and the consumer's own missing-file handling (an error,
/// or `ensure_model`'s resolve from the inputs) stands.
pub fn verify(model: &Path, bringup_dir: Option<&Path>) -> Result<(), Refusal> {
    let marker = marker_path(model);
    if let Some(m) = Marker::read(&marker) {
        return Err(Refusal::Refused {
            model: model.to_path_buf(),
            marker,
            check: m.check,
            input: m.input,
        });
    }
    if !model.is_file() {
        return Ok(());
    }
    let bringup = bringup_dir
        .map(Path::to_path_buf)
        .or_else(|| infer_bringup_dir(model));
    let self_resolved = bringup
        .as_deref()
        .is_some_and(|b| nros_orchestration_ir::model_location::is_self_resolved(b, model));
    verify_provenance(model, bringup.as_deref(), self_resolved)
}

/// [`verify`]'s provenance half, once the marker has passed.
///
/// A model `ensure_model` resolved for itself (`self_resolved`) carries the
/// resolver's own version, not the pin `nros sync` stamps, and is current by
/// construction, so the pin check would refuse every one. [`open`] exempted
/// it; `verify`'s other callers, the census check among them, refused it, and
/// a component-less Zephyr leaf could then never configure.
fn verify_provenance(
    model: &Path,
    bringup: Option<&Path>,
    self_resolved: bool,
) -> Result<(), Refusal> {
    if self_resolved {
        return Ok(());
    }
    if let Some(reason) = provenance_stale_with(model, bringup, PinPolicy::UnpinnedIsUnverifiable) {
        return Err(Refusal::Stale {
            model: model.to_path_buf(),
            reason,
        });
    }
    Ok(())
}

/// CONSUMER side, for a caller that LOCATES the model rather than naming it:
/// the same search ladder as `model_location::resolve_model_path`, with the
/// marker checked on every rung. A refused model is refused even when no rung
/// holds a file any more -- which is exactly what quarantine leaves behind.
///
/// Returns the first existing candidate, verified, or `None` when no rung
/// holds a model and none is marked refused.
pub fn verify_search(bringup_dir: &Path, model_rel: &str) -> Result<Option<PathBuf>, Refusal> {
    let candidates =
        nros_orchestration_ir::model_location::model_search_paths(bringup_dir, model_rel);
    for c in &candidates {
        let marker = marker_path(c);
        if let Some(m) = Marker::read(&marker) {
            return Err(Refusal::Refused {
                model: c.clone(),
                marker,
                check: m.check,
                input: m.input,
            });
        }
    }
    for c in &candidates {
        if c.is_file() {
            verify(c, Some(bringup_dir))?;
            return Ok(Some(c.clone()));
        }
    }
    Ok(None)
}

/// phase-460 W1 follow-up -- [`verify_search`] for a consumer that may also
/// RESOLVE (`nros build`, a leaf's entity facts). The refusal marker is
/// checked on every rung. The first model found is fully verified unless
/// `ensure_model` resolved it for itself
/// (`model_location::is_self_resolved`): that one carries no sync pin and is
/// current by construction, so the pin check would refuse every such model.
/// Measured -- `build_verb_pipeline` went red on exactly that, `0.9.0` against
/// our pin.
pub fn open(bringup_dir: &Path, model_rel: &str) -> Result<Option<PathBuf>, Refusal> {
    use nros_orchestration_ir::model_location;
    let candidates = model_location::model_search_paths(bringup_dir, model_rel);
    for c in &candidates {
        let marker = marker_path(c);
        if let Some(m) = Marker::read(&marker) {
            return Err(Refusal::Refused {
                model: c.clone(),
                marker,
                check: m.check,
                input: m.input,
            });
        }
    }
    let Some(found) = candidates.into_iter().find(|c| c.is_file()) else {
        return Ok(None);
    };
    // Issue 2736 -- `verify` holds the self-resolved exemption, so this door
    // and every other caller of `verify` apply one rule.
    verify(&found, Some(bringup_dir))?;
    Ok(Some(found))
}

/// [`open`] under a [`StaleModel`] policy (issue 2350): a stale model a dry
/// run's configure would refresh is opened as it stands.
///
/// # Errors
///
/// As [`open`], less what `stale` admits.
pub fn open_with(
    bringup_dir: &Path,
    model_rel: &str,
    stale: StaleModel,
) -> Result<Option<PathBuf>, Refusal> {
    open(bringup_dir, model_rel).or_else(|r| stale.admit(r).map(Some))
}

/// Issue 0320 -- content-addressed staleness, moved here from `cmd/ws.rs`
/// where only `run_sync` could reach it.
///
/// Returns `Some(reason)` when the recorded provenance no longer holds:
///
/// * a recorded input with a non-portable absolute path under the bringup (the
///   machine-specific legacy models; an absolute path OUTSIDE it, a sibling
///   package's file, is hash-checked instead), one that no longer exists, or
///   one whose sha256 changed (an input the mtime gate does not watch -- a
///   sibling include, the `--sched` platform file);
/// * issue 0427 -- a resolver pin that is not ours: a resolver fix changes the
///   OUTPUT for byte-identical inputs. nano-ros stamps `meta.resolver.version`
///   with `NROS_PLAY_LAUNCH_SHA` at resolve time (`stamp_resolver_pin`)
///   because the resolver's self-version is unreliable. Skipped when our own
///   pin is unverifiable, matching `verify_resolver_pin`;
/// * phase-460 W1 -- the SECOND hash input: a file the bringup's launch tree
///   names today (the launch file, its includes, their contract sidecars,
///   `system.toml`) that the model never recorded. The recorded set is the
///   input set of the resolve that succeeded; a sidecar added since is an
///   input the resolver has not seen (issue 1121 made visible, not fixed).
///
/// `None` means the provenance is intact. A model that cannot be read or
/// parsed is STALE (issue 2699): another checkout's resolver may have written
/// a schema this reader does not know, and only a re-resolve with our own
/// pinned resolver can make it ours, so `run_sync` re-resolves it and a
/// consumer door refuses it, naming the parse error.
///
/// Input checks need `bringup_dir` (recorded paths resolve against the
/// package root, matching how the resolver strips the launch file's
/// grandparent and how `main_macro` re-joins them); the pin check does not.
///
/// This spelling asks `run_sync`'s question; a consumer door asks
/// [`PinPolicy::UnpinnedIsUnverifiable`] instead, via [`provenance_stale_with`].
pub fn provenance_stale(model_path: &Path, bringup_dir: Option<&Path>) -> Option<String> {
    provenance_stale_with(model_path, bringup_dir, PinPolicy::Required)
}

/// Whether an absolute recorded input lies under the bringup package or its
/// launch root (the generated mirror, when the launch tree is generated) --
/// the two bases the resolver relativises against.
fn is_under_bringup(recorded: &Path, bringup_dir: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let path = canon(recorded);
    [
        canon(bringup_dir),
        canon(&nros_orchestration_ir::model_location::launch_root(
            bringup_dir,
        )),
    ]
    .iter()
    .any(|base| path.starts_with(base))
}

/// What an ABSENT `meta.resolver` means. A pin that DISAGREES with ours is
/// stale under both policies; this decides only the missing case.
///
/// The two callers ask different questions of the same model.
///
/// * `run_sync` asks "should I re-resolve?". A pinless model is worth one
///   cheap resolve — that is issue 0427's rule, and it is how a model written
///   before the pin existed acquires one.
/// * A CONSUMER door (phase-460 W1) asks "may I trust what is here?". There,
///   absence of a pin is absence of evidence rather than evidence of
///   staleness, and the check is already asymmetric if it says otherwise: it
///   skips itself ENTIRELY when OUR OWN pin is `unknown` (an uninitialised
///   `play_launch`, which is every worktree that has not run
///   `git submodule update --init`). Refusing the model for the mirror-image
///   gap would make `nros model-path` reject a hand-authored or committed
///   model on the machines where the same binary cannot check the pin at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PinPolicy {
    /// No `meta.resolver` is staleness — `nros sync` re-resolves and stamps one.
    Required,
    /// No `meta.resolver` is unverifiable, exactly like our own `unknown` pin.
    UnpinnedIsUnverifiable,
}

/// [`provenance_stale`] with the pin policy named. See [`PinPolicy`].
pub fn provenance_stale_with(
    model_path: &Path,
    bringup_dir: Option<&Path>,
    pin_policy: PinPolicy,
) -> Option<String> {
    // Issue 2699 -- fail CLOSED. Both callers ask only about a model that
    // EXISTS, so a model this binary cannot read or parse is not "nothing to
    // say": it is a model this checkout did not write. A newer branch's model
    // (`unsupported SystemModel schema version 6 (this reader supports <= 5)`)
    // left in a persistent tree read as fresh, `nros sync` skipped the
    // re-resolve, and the build died on the very parse this check had
    // swallowed. Stale, so sync regenerates it from this checkout's pinned
    // resolver and a consumer door refuses it naming why.
    let raw = match std::fs::read_to_string(model_path) {
        Ok(raw) => raw,
        Err(e) => return Some(format!("model unreadable ({e})")),
    };
    let model = match ros_launch_manifest_model::SystemModel::from_yaml_str(&raw) {
        Ok(model) => model,
        Err(e) => return Some(format!("model not readable by this checkout ({e})")),
    };
    if let Some(bringup_dir) = bringup_dir {
        for input in &model.meta.inputs {
            let recorded = Path::new(&input.path);
            // Issue 2615 -- the resolver records an input relative to the
            // bringup root when it lies under it, and absolute when it does
            // not: a `<param from>` file or an include in a SIBLING package
            // has no other spelling. Only an absolute path UNDER the bringup
            // is the legacy non-portable model (a current resolver would
            // have relativised it), so only that one is stale on sight; a
            // sibling input is hash-checked like any other. Refusing it
            // refused every model with a sibling param file once those
            // became inputs, and re-resolving could never help.
            if recorded.is_absolute() && is_under_bringup(recorded, bringup_dir) {
                return Some(format!("non-portable absolute input path `{}`", input.path));
            }
            // phase-531 W3 — a generated launch tree's inputs are under its
            // mirror root; `system.toml` is always the bringup's own.
            let resolved =
                nros_orchestration_ir::model_location::recorded_input_path(bringup_dir, recorded);
            let Ok(bytes) = std::fs::read(&resolved) else {
                return Some(format!("recorded input missing `{}`", input.path));
            };
            let digest = format!("{:x}", Sha256::digest(&bytes));
            if digest != input.sha256 {
                return Some(format!("input hash changed `{}`", input.path));
            }
        }
    }
    let ours = env!("NROS_PLAY_LAUNCH_SHA");
    if ours != "unknown" {
        match model.meta.resolver.as_ref().map(|r| r.version.as_str()) {
            Some(v) if v == ours => {}
            Some(v) => {
                return Some(format!(
                    "resolver pin changed (model `{}` != ours `{}`)",
                    &v[..v.len().min(12)],
                    &ours[..ours.len().min(12)]
                ));
            }
            None => match pin_policy {
                PinPolicy::Required => return Some("no resolver pin recorded".into()),
                PinPolicy::UnpinnedIsUnverifiable => {}
            },
        }
    }
    if let Some(bringup_dir) = bringup_dir
        && let Some(reason) = launch_tree_unrecorded(&model, model_path, bringup_dir)
    {
        return Some(reason);
    }
    None
}

/// The second hash input: a file the launch tree names that `meta.inputs`
/// does not record. See [`provenance_stale`].
fn launch_tree_unrecorded(
    model: &ros_launch_manifest_model::SystemModel,
    model_path: &Path,
    bringup_dir: &Path,
) -> Option<String> {
    let name = model_path.file_name()?.to_str()?;
    // A `system.toml` that does not parse cannot say which launch tree this
    // model came from, so the model cannot be shown current: that is a stale
    // reason, never "nothing to compare" (issue 1895).
    let (launch_file, _args) = match nros_orchestration_ir::model_location::model_rel_to_inputs(
        bringup_dir,
        &format!("config/{name}"),
    ) {
        Ok(Some(found)) => found,
        Ok(None) => return None,
        Err(e) => return Some(e),
    };
    // phase-531 W3 — a bringup's generated launch file is checked like an
    // authored one; a leaf's keeps the rule below (its inputs are recorded).
    let launch_dir = if nros_orchestration_ir::leaf_system::is_package_dir(bringup_dir) {
        bringup_dir.join("launch")
    } else {
        nros_orchestration_ir::model_location::launch_dir(bringup_dir)
    };
    let launch = launch_dir.join(&launch_file);
    if !launch.is_file() {
        // A cargo leaf's launch file is SYNTHESISED under `build/`; its
        // inputs are the recorded ones and nothing else names them.
        return None;
    }
    if model.meta.inputs.is_empty() {
        // An EMPTY recorded set is not an incomplete one. This rule compares
        // what the launch tree names today against what the resolve recorded,
        // and a model that recorded nothing -- a hand-authored or committed
        // one, which R-code.1 asks a toml-declaring bringup to carry -- offers
        // nothing to compare: every file the tree names is "not recorded", so
        // the reason would be the first name in an arbitrary order rather than
        // a fact about the tree. Issue 1121's case (a sidecar added since a
        // real resolve) always has a non-empty recorded set. Same reading as
        // `PinPolicy::UnpinnedIsUnverifiable`: absence of evidence is not
        // evidence of staleness.
        return None;
    }
    let recorded: Vec<PathBuf> = model
        .meta
        .inputs
        .iter()
        .filter_map(|i| {
            std::fs::canonicalize(nros_orchestration_ir::model_location::recorded_input_path(
                bringup_dir,
                Path::new(&i.path),
            ))
            .ok()
        })
        .collect();
    let mut named: Vec<PathBuf> = Vec::new();
    let mut xmls = vec![launch.clone()];
    for inc in launch_include_names(&launch) {
        let p = launch_dir.join(inc);
        if p.is_file() {
            xmls.push(p);
        }
    }
    for xml in xmls {
        if let Some(stem) = xml
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".launch.xml"))
        {
            let sidecar = launch_dir.join(format!("{stem}.contract.yaml"));
            if sidecar.is_file() {
                named.push(sidecar);
            }
        }
        named.push(xml);
    }
    let system_toml = bringup_dir.join("system.toml");
    if system_toml.is_file() {
        named.push(system_toml);
    }
    for file in named {
        let Ok(canon) = std::fs::canonicalize(&file) else {
            continue;
        };
        if !recorded.contains(&canon) {
            let rel = file
                .strip_prefix(bringup_dir)
                .unwrap_or(&file)
                .display()
                .to_string();
            return Some(format!(
                "launch-tree input not recorded `{rel}` (the model predates it)"
            ));
        }
    }
    None
}

/// phase-330 W4.0 -- file names referenced by `<include file="...">` in a
/// launch file.
///
/// A targeted scan, not a full parse: `parse_launch_file` resolves
/// substitutions and needs a `PkgIndex`, and all this decision needs is "is
/// this launch file pulled in by another one". Only the file NAME is compared,
/// so a `$(find-pkg-share ...)` prefix does not defeat it. Lives here because
/// the gate's launch-tree walk and `run_sync`'s include bookkeeping are the
/// same question.
pub fn launch_include_names(path: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read(path) else {
        return Vec::new();
    };
    let mut reader = quick_xml::Reader::from_reader(raw.as_slice());
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e))
                if e.name().as_ref() == b"include" =>
            {
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == b"file"
                        && let Ok(v) = nros_pkg_index::xml::attr_value(&attr)
                        && let Some(n) = Path::new(&v).file_name().and_then(|s| s.to_str())
                    {
                        out.push(n.to_string());
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }
    out
}

/// The bringup package a model was resolved from, recovered from where
/// `nros sync` put the model -- for a consumer handed only `--model <path>`.
///
/// Two layouts are known: the retired committed location
/// `<bringup>/config/<model>`, and the build location
/// `<root>/build/nros/models/<bringup-dir-name>/<model>` where `<root>` is
/// the workspace (bringup under a package root -- `src/<name>` -- or
/// `<name>`) or the bringup
/// itself (a standalone self-bringup, where `nros sync` runs inside it).
/// `$OUT_DIR/nros/<hash>-<name>/` carries no path back and yields `None`;
/// the caller then checks the marker and the pin but not the hashes.
pub fn infer_bringup_dir(model: &Path) -> Option<PathBuf> {
    let is_bringup = |p: &Path| p.join("system.toml").is_file() || p.join("launch").is_dir();
    let dir = model.parent()?;
    if dir.file_name().and_then(|n| n.to_str()) == Some("config") {
        let b = dir.parent()?;
        return is_bringup(b).then(|| b.to_path_buf());
    }
    let name = dir.file_name()?;
    let models = dir.parent()?;
    let nros = models.parent()?;
    let build = nros.parent()?;
    if models.file_name().and_then(|n| n.to_str()) != Some("models")
        || nros.file_name().and_then(|n| n.to_str()) != Some("nros")
        || build.file_name().and_then(|n| n.to_str()) != Some("build")
    {
        return None;
    }
    let root = build.parent()?;
    // The bringup sits under one of the workspace's package roots (`src/`
    // and `package_paths`, issue 3121), or at the workspace's top.
    let mut candidates: Vec<PathBuf> =
        crate::cmd::ws::package_root_dirs(root, &[], &root.join("src")) // source-root: resolver-home
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.join(name))
            .collect();
    candidates.push(root.join(name));
    if root.file_name() == Some(name) {
        candidates.push(root.to_path_buf());
    }
    candidates.into_iter().find(|c| is_bringup(c))
}

/// YYYYMMDDTHHMMSSZ from the system clock; no date crate for one stamp.
fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}{mo:02}{d:02}T{h:02}{m:02}{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn write_model(dir: &Path, inputs: Vec<(String, String)>) -> PathBuf {
        write_model_with_pin(dir, inputs, env!("NROS_PLAY_LAUNCH_SHA"))
    }

    fn write_model_with_pin(dir: &Path, inputs: Vec<(String, String)>, pin: &str) -> PathBuf {
        let mut m = ros_launch_manifest_model::SystemModel::default();
        m.meta.version = ros_launch_manifest_model::SCHEMA_VERSION;
        m.meta.inputs = inputs
            .into_iter()
            .map(|(path, sha256)| ros_launch_manifest_model::InputHash { path, sha256 })
            .collect();
        // Issue 0427 -- stamp the resolver pin the same way `stamp_resolver_pin` does.
        m.meta.resolver = Some(ros_launch_manifest_model::ResolverInfo {
            tool: "nros-launch-resolve".into(),
            version: pin.into(),
        });
        let p = dir.join("system_model.yaml");
        std::fs::write(&p, serde_yaml_ng::to_string(&m).unwrap()).unwrap();
        p
    }

    // Issue 0320 -- content-addressed staleness. These moved with the function
    // from `cmd/ws.rs`; the bringup has no `launch/`, so only the recorded set
    // is checked.

    /// Issue 2699 -- a model this binary cannot parse (another checkout's
    /// newer schema, or a damaged file) is stale, never "nothing to say".
    #[test]
    fn a_model_this_checkout_cannot_parse_is_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        std::fs::write(bringup.join("system.toml"), b"[system]\n").unwrap();
        let model = write_model(bringup, vec![]);
        let raw = std::fs::read_to_string(&model).unwrap();
        let newer = ros_launch_manifest_model::SCHEMA_VERSION + 1;
        let foreign = raw.replacen(
            &format!("version: {}", ros_launch_manifest_model::SCHEMA_VERSION),
            &format!("version: {newer}"),
            1,
        );
        assert_ne!(
            foreign, raw,
            "the schema version line moved; re-point the test"
        );
        std::fs::write(&model, foreign).unwrap();
        let why = provenance_stale(&model, Some(bringup)).expect("a foreign schema is stale");
        assert!(
            why.contains("not readable by this checkout") && why.contains("schema"),
            "the reason names the schema: {why}"
        );
        assert!(verify(&model, Some(bringup)).is_err());

        std::fs::write(&model, b"meta: [unterminated\n").unwrap();
        assert!(
            provenance_stale(&model, Some(bringup)).is_some(),
            "a damaged model is stale"
        );
    }

    #[test]
    fn intact_provenance_is_not_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let model = write_model(bringup, vec![("system.toml".into(), sha(content))]);
        assert_eq!(provenance_stale(&model, Some(bringup)), None);
        assert!(verify(&model, Some(bringup)).is_ok());
    }

    #[test]
    fn changed_hash_is_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        std::fs::write(bringup.join("system.toml"), b"new\n").unwrap();
        let model = write_model(bringup, vec![("system.toml".into(), sha(b"old\n"))]);
        assert!(
            provenance_stale(&model, Some(bringup))
                .unwrap()
                .contains("hash changed")
        );
        let err = verify(&model, Some(bringup)).unwrap_err().to_string();
        assert!(
            err.contains("is stale") && err.contains("system.toml"),
            "{err}"
        );
    }

    /// The 43 legacy models: an absolute path is non-portable and must
    /// regenerate even when the file it points at still exists and matches.
    #[test]
    fn absolute_path_is_stale_even_when_file_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let abs = bringup.join("system.toml");
        std::fs::write(&abs, b"x\n").unwrap();
        let model = write_model(bringup, vec![(abs.display().to_string(), sha(b"x\n"))]);
        assert!(
            provenance_stale(&model, Some(bringup))
                .unwrap()
                .contains("absolute")
        );
    }

    /// Issue 2615 -- a `<param from>` file in a SIBLING package lies outside
    /// the bringup, so the resolver can only record it absolute. That is not
    /// the legacy shape: it is checked by hash, current while it matches and
    /// stale once it changes.
    #[test]
    fn absolute_sibling_input_is_checked_by_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path().join("src/bringup");
        let sibling = tmp.path().join("src/operator/config");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let param = sibling.join("operator.param.yaml");
        std::fs::write(&param, b"a: 1\n").unwrap();
        let model = write_model(
            &bringup,
            vec![(param.display().to_string(), sha(b"a: 1\n"))],
        );
        assert_eq!(provenance_stale(&model, Some(&bringup)), None);
        assert!(verify(&model, Some(&bringup)).is_ok());

        std::fs::write(&param, b"a: 2\n").unwrap();
        let reason = provenance_stale(&model, Some(&bringup)).unwrap();
        assert!(reason.contains("hash changed"), "{reason}");
    }

    #[test]
    fn missing_input_is_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let model = write_model(bringup, vec![("gone.toml".into(), sha(b"x"))]);
        assert!(
            provenance_stale(&model, Some(bringup))
                .unwrap()
                .contains("missing")
        );
    }

    /// Issue 0427 -- a model whose inputs are byte-identical but was produced by a
    /// DIFFERENT resolver pin is stale, so a resolver fix reaches existing models.
    /// The pin is checked with NO bringup dir too: it is the one input every
    /// consumer can verify from the model alone.
    #[test]
    fn resolver_pin_change_is_stale() {
        // Skip when our own pin is unverifiable -- the check itself is disabled then.
        if env!("NROS_PLAY_LAUNCH_SHA") == "unknown" {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let model = write_model_with_pin(
            bringup,
            vec![("system.toml".into(), sha(content))],
            "deadbeefdeadbeef",
        );
        for dir in [Some(bringup), None] {
            assert!(
                provenance_stale(&model, dir)
                    .unwrap()
                    .contains("resolver pin changed"),
                "a model with a foreign resolver pin must be stale (bringup {dir:?})"
            );
        }
    }

    /// Issue 0427 -- a model with NO recorded resolver pin (pre-fix / legacy) is
    /// stale, so it re-resolves and gains the pin.
    #[test]
    fn missing_resolver_pin_is_stale() {
        if env!("NROS_PLAY_LAUNCH_SHA") == "unknown" {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let mut m = ros_launch_manifest_model::SystemModel::default();
        m.meta.version = ros_launch_manifest_model::SCHEMA_VERSION;
        m.meta.inputs = vec![ros_launch_manifest_model::InputHash {
            path: "system.toml".into(),
            sha256: sha(content),
        }];
        let model = bringup.join("system_model.yaml");
        std::fs::write(&model, serde_yaml_ng::to_string(&m).unwrap()).unwrap();
        assert!(
            provenance_stale(&model, Some(bringup))
                .unwrap()
                .contains("no resolver pin"),
            "a model with no resolver pin must be stale"
        );
    }

    /// phase-460 W1 -- the launch-tree rule says nothing about a model that
    /// recorded NO inputs: every file the tree names is then "not recorded",
    /// so the reason would name whichever came first rather than a fact about
    /// the tree. The sidecar case above is the rule doing its job, and it
    /// keeps a non-empty recorded set.
    #[test]
    fn an_empty_recorded_input_set_is_not_an_incomplete_one() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), b"[system]\n").unwrap();
        std::fs::write(bringup.join("launch/system.launch.xml"), b"<launch/>\n").unwrap();
        std::fs::write(bringup.join("launch/system.contract.yaml"), b"version: 1\n").unwrap();
        let model = write_model_with_pin(bringup, vec![], env!("NROS_PLAY_LAUNCH_SHA"));
        assert_eq!(provenance_stale(&model, Some(bringup)), None);
    }

    /// phase-460 W1 -- the same pinless model a CONSUMER door meets passes,
    /// because that door cannot fix what it refuses. `nros sync` re-resolves
    /// and stamps the pin (the test above); `nros model-path` would only leave
    /// cmake with no model at all. The asymmetry this removes is the check's
    /// own: it skips entirely when OUR pin is `unknown`, so the model-side gap
    /// cannot be the fatal one.
    #[test]
    fn a_consumer_door_accepts_a_model_with_no_resolver_pin() {
        if env!("NROS_PLAY_LAUNCH_SHA") == "unknown" {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let mut m = ros_launch_manifest_model::SystemModel::default();
        m.meta.version = ros_launch_manifest_model::SCHEMA_VERSION;
        m.meta.inputs = vec![ros_launch_manifest_model::InputHash {
            path: "system.toml".into(),
            sha256: sha(content),
        }];
        let model = bringup.join("system_model.yaml");
        std::fs::write(&model, serde_yaml_ng::to_string(&m).unwrap()).unwrap();
        assert!(
            provenance_stale(&model, Some(bringup)).is_some(),
            "run_sync must still re-resolve a pinless model"
        );
        assert!(
            verify(&model, Some(bringup)).is_ok(),
            "a consumer door must accept a pinless model: {:?}",
            verify(&model, Some(bringup))
        );
    }

    /// ...and a pin that DISAGREES is still refused at the consumer door --
    /// the policy decides the missing case only.
    #[test]
    fn a_consumer_door_still_refuses_a_foreign_resolver_pin() {
        if env!("NROS_PLAY_LAUNCH_SHA") == "unknown" {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let model = write_model_with_pin(
            bringup,
            vec![("system.toml".into(), sha(content))],
            "deadbeefdeadbeef",
        );
        assert!(matches!(
            verify(&model, Some(bringup)),
            Err(Refusal::Stale { .. })
        ));
    }

    /// A model `ensure_model` resolved for itself carries the resolver's own
    /// version, so a pin check written for sync's models refuses it. `verify`
    /// takes it as current, exactly as `open` does; the same file under any
    /// other path is still refused.
    #[test]
    fn a_self_resolved_model_is_not_refused_for_its_resolver_version() {
        if env!("NROS_PLAY_LAUNCH_SHA") == "unknown" {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let model =
            write_model_with_pin(bringup, vec![("system.toml".into(), sha(content))], "0.9.0");
        assert!(
            verify_provenance(&model, Some(bringup), true).is_ok(),
            "a self-resolved model must pass: {:?}",
            verify_provenance(&model, Some(bringup), true)
        );
        assert!(matches!(
            verify_provenance(&model, Some(bringup), false),
            Err(Refusal::Stale { .. })
        ));
    }

    // phase-460 W1 -- the marker and the quarantine.

    #[test]
    fn marker_refuses_even_when_the_model_is_absent_and_inputs_are_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        let content = b"[system]\n";
        std::fs::write(bringup.join("system.toml"), content).unwrap();
        let model = write_model(bringup, vec![("system.toml".into(), sha(content))]);
        let kept = quarantine(
            &model,
            "rate-hierarchy: 2 contract error(s)",
            "launch/x.contract.yaml",
        )
        .unwrap()
        .expect("the previous model is kept");
        assert!(
            !model.exists(),
            "the path a consumer opens no longer exists"
        );
        assert!(kept.is_file() && kept.to_string_lossy().contains(".refused-"));
        let err = verify(&model, Some(bringup)).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("refused by its producer"), "{text}");
        assert!(text.contains("system_model.refused"), "{text}");
        assert!(text.contains("rate-hierarchy"), "{text}");
        assert!(text.contains("launch/x.contract.yaml"), "{text}");
        // A caller that never names the file finds the marker on the ladder.
        let err = verify_search(bringup, "system_model.yaml").unwrap_err();
        assert!(matches!(err, Refusal::Refused { .. }));
        // The next successful sync clears it; the copy stays for diffing.
        clear(&model).unwrap();
        assert!(verify(&model, Some(bringup)).is_ok());
        assert!(kept.is_file());
    }

    #[test]
    fn a_first_refusal_with_no_previous_model_still_marks() {
        let tmp = tempfile::tempdir().unwrap();
        let model = tmp
            .path()
            .join("models")
            .join("b")
            .join("system_model.yaml");
        assert_eq!(quarantine(&model, "c", "i").unwrap(), None);
        assert!(marker_path(&model).is_file());
        assert!(verify(&model, None).is_err());
    }

    #[test]
    fn an_absent_model_with_no_marker_is_not_the_gates_business() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(verify(&tmp.path().join("system_model.yaml"), None).is_ok());
        assert_eq!(
            verify_search(tmp.path(), "config/system_model.yaml").unwrap(),
            None
        );
    }

    #[test]
    fn a_sidecar_the_model_never_recorded_is_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        let toml = b"[system]\n";
        let xml = b"<launch/>\n";
        std::fs::write(bringup.join("system.toml"), toml).unwrap();
        std::fs::write(bringup.join("launch/system.launch.xml"), xml).unwrap();
        let model = write_model(
            bringup,
            vec![
                ("system.toml".into(), sha(toml)),
                ("launch/system.launch.xml".into(), sha(xml)),
            ],
        );
        assert_eq!(provenance_stale(&model, Some(bringup)), None);
        std::fs::write(bringup.join("launch/system.contract.yaml"), b"version: 1\n").unwrap();
        let why = provenance_stale(&model, Some(bringup)).unwrap();
        assert!(
            why.contains("not recorded") && why.contains("system.contract.yaml"),
            "{why}"
        );
    }

    #[test]
    fn bringup_dir_is_recovered_from_both_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let bringup = ws.join("src").join("demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        let built = ws.join("build/nros/models/demo_bringup/system_model.yaml");
        assert_eq!(infer_bringup_dir(&built), Some(bringup.clone()));
        assert_eq!(
            infer_bringup_dir(&bringup.join("config/system_model.yaml")),
            Some(bringup.clone())
        );
        // A standalone self-bringup: the root IS the bringup.
        let solo = ws.join("solo");
        std::fs::create_dir_all(solo.join("launch")).unwrap();
        assert_eq!(
            infer_bringup_dir(&solo.join("build/nros/models/solo/system_model.yaml")),
            Some(solo)
        );
        assert_eq!(
            infer_bringup_dir(&ws.join("elsewhere/system_model.yaml")),
            None
        );
    }

    #[test]
    fn utc_stamp_is_a_sortable_civil_date() {
        let s = utc_stamp();
        assert_eq!(s.len(), 16, "{s}");
        assert!(
            s.starts_with("20") && s.ends_with('Z') && s.as_bytes()[8] == b'T',
            "{s}"
        );
    }

    // Issue 2350 -- the dry-run policy at the model door.

    /// A stale model and a refused one, as `verify` reports them.
    fn stale_and_refused(dir: &Path) -> (Refusal, Refusal) {
        std::fs::write(dir.join("system.toml"), b"[system]\n").unwrap();
        let model = write_model(dir, vec![("system.toml".into(), sha(b"edited since"))]);
        let stale = verify(&model, Some(dir)).expect_err("the input moved");
        assert!(matches!(stale, Refusal::Stale { .. }), "{stale:?}");
        std::fs::write(
            marker_path(&model),
            "check: contract-check\ninput: system.toml\n",
        )
        .unwrap();
        let refused = verify(&model, Some(dir)).expect_err("the marker refuses");
        assert!(matches!(refused, Refusal::Refused { .. }), "{refused:?}");
        (stale, refused)
    }

    #[test]
    fn only_a_dry_run_that_would_configure_admits_a_stale_model() {
        let tmp = tempfile::tempdir().unwrap();
        let would = StaleModel::WouldReResolve { verb: "run" };
        let (stale, _) = stale_and_refused(tmp.path());
        let tmp = tempfile::tempdir().unwrap();
        let model = match &stale {
            Refusal::Stale { model, .. } => model.clone(),
            Refusal::Refused { .. } => unreachable!(),
        };
        assert_eq!(would.admit(stale).expect("a dry run reads it"), model);
        let (stale, _) = stale_and_refused(tmp.path());
        assert!(
            matches!(StaleModel::Refuse.admit(stale), Err(Refusal::Stale { .. })),
            "a real run must still refuse a stale model"
        );
        assert_eq!(StaleModel::for_dry_run(true, true, "run"), would);
        for (dry, pending) in [(false, false), (false, true), (true, false)] {
            assert_eq!(
                StaleModel::for_dry_run(dry, pending, "run"),
                StaleModel::Refuse,
                "dry_run={dry} would_configure={pending}"
            );
        }
    }

    #[test]
    fn a_refused_model_is_refused_under_every_policy() {
        for policy in [
            StaleModel::Refuse,
            StaleModel::WouldReResolve { verb: "build" },
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let (_, refused) = stale_and_refused(tmp.path());
            assert!(
                matches!(policy.admit(refused), Err(Refusal::Refused { .. })),
                "{policy:?} admitted a refused model"
            );
        }
    }

    /// `open_with` is `open` plus the policy, on the search ladder itself.
    #[test]
    fn open_with_reads_a_stale_model_only_under_the_dry_run_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path().join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(bringup.join("system.toml"), b"[system]\n").unwrap();
        let rel = nros_orchestration_ir::model_location::launch_to_model_rel(&bringup, None, &[])
            .unwrap();
        // The sync rung, where `nros configure` writes the model.
        let rung = tmp
            .path()
            .join("build/nros/models/demo_bringup")
            .join("system_model.yaml");
        assert!(
            nros_orchestration_ir::model_location::model_search_paths(&bringup, &rel)
                .contains(&rung),
            "{} is a rung",
            rung.display()
        );
        std::fs::create_dir_all(rung.parent().unwrap()).unwrap();
        let written = write_model(
            rung.parent().unwrap(),
            vec![("system.toml".into(), sha(b"edited since"))],
        );
        std::fs::rename(&written, &rung).unwrap();
        assert!(matches!(
            open_with(&bringup, &rel, StaleModel::Refuse),
            Err(Refusal::Stale { .. })
        ));
        assert_eq!(
            open_with(&bringup, &rel, StaleModel::WouldReResolve { verb: "run" }).unwrap(),
            Some(rung)
        );
    }
}
