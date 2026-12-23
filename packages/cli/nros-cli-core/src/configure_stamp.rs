//! phase-530 W1 (RFC-0120 D2) -- the configure stamp.
//!
//! An unchanged `nros configure` is a no-op because it can PROVE nothing it
//! reads has moved. The stamp records two things: a digest of every input a
//! configure reads, and the environment it was configured with. [`is_current`]
//! answers "may I skip", and every `Stale` carries the one line saying why.
//!
//! Content-addressed throughout (never mtimes: a rebase touches every file).
use std::path::{Path, PathBuf};

use eyre::{Result, WrapErr};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::{
    atomic_file::atomic_write,
    cmd::entity_census::{CENSUS_DIR, Freshness, census_entities_digest, census_freshness},
    orchestration::metadata_refresh::stale_sidecar_components,
};

/// Path components a walk never enters: build output, generated trees,
/// cargo's target dir and git's own.
const SKIPPED_DIRS: &[&str] = &["build", "generated", "target", ".git"];
/// File names whose bytes are an input wherever they sit.
const INPUT_NAMES: &[&str] = &[
    "package.xml",
    "system.toml",
    "system.contract.yaml",
    "CMakeLists.txt",
    "Cargo.toml",
    // Issue 2498 — a board or platform descriptor in the project's own
    // packages decides what configure resolves, as one outside it does.
    "nros-board.toml",
    "nros-platform.toml",
    // #6346 — the workspace's `nros.toml` decides what configure discovers and
    // resolves (`[workspace] package_paths`, `[workspace.overrides]`), and a
    // package's own `nros.toml` states its component. Neither was an input, so
    // an edit read "up to date". (`package_paths` alone moved the digest only
    // incidentally, through the derived interface search path.)
    "nros.toml",
    // #6346 — the discovery markers: a package under one is not discovered,
    // so adding or removing one changes the package set as surely as a
    // `package.xml` does. They are empty files; their PRESENCE is the input.
    "COLCON_IGNORE",
    "AMENT_IGNORE",
    "NROS_IGNORE",
    ".nros-ignore",
];
/// Interface definition extensions.
const INTERFACE_EXTS: &[&str] = &["msg", "srv", "action"];
/// Launch-file extensions, counted only under a `launch/` directory.
const LAUNCH_EXTS: &[&str] = &["xml", "py", "yaml", "yml"];
/// Environment variables whose VALUES are digest inputs. `NROS_MODEL_DIR`
/// moves where C1 writes the models (and where a build reads them).
const ENV_INPUTS: &[&str] = &[
    "AMENT_PREFIX_PATH",
    "NROS_INTERFACE_SEARCH_PATH",
    "NROS_MODEL_DIR",
];

/// The configure flags that change what configure WRITES, as digest inputs
/// (phase-530 W1). A configure with other output flags than the stamp's is
/// not the configure the stamp recorded. `--force`, `--check`, `--dry-run`,
/// `--verbose`, `--offline` and `--image` are not outputs: `--image` is the
/// stamp KEY, and the rest change whether or how loudly configure runs, not
/// what it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutputFlags {
    /// `(flag, value)`, every flag present, its default spelled as the parser
    /// would build it, so a default flag and an absent one digest alike.
    pairs: Vec<(&'static str, String)>,
    /// `--model-dir`: where C1 writes the models.
    pub(crate) model_dir: Option<PathBuf>,
    /// Ruling R45: the interface search path the run uses, as configure
    /// derived it (`configure::interface_search_path_for`) — an argument,
    /// never read from the process environment. `None`: the caller has
    /// none, so the stamp derives the same default.
    pub(crate) interface_search_path: Option<std::ffi::OsString>,
    /// `--nano-ros-path`: the explicit rung of the nano-ros root the probe
    /// sidecars are keyed against (`metadata_refresh::probe_inputs_key`),
    /// resolved per project the way sync's metadata refresh resolves it.
    pub(crate) nano_ros_path: Option<PathBuf>,
    /// Issue 2467 — the caller's `--zephyr-workspace`, for the preflight a
    /// currency check re-runs ([`real_preflight`]). Not in `pairs`: where a
    /// toolchain is does not change what configure writes.
    pub(crate) zephyr_workspace: Option<PathBuf>,
    /// Issue 3121 — `--base-paths`, as given. Also in `pairs` (a digest
    /// input), and recorded in the stamp so a reader that runs no configure
    /// ([`locate_currency`], the ament check) walks the same roots.
    pub(crate) base_paths: Vec<PathBuf>,
    /// #6400 — `--generated-base`, as given: where configure writes the
    /// `generated/<pkg>` trees it records as outputs. Also in `pairs`.
    pub(crate) generated_base: PathBuf,
}

impl OutputFlags {
    pub(crate) fn of(sync: &crate::cmd::ws::SyncArgs) -> Self {
        let path = |p: &Option<PathBuf>| {
            p.as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };
        let base_paths: Vec<String> = sync
            .sources
            .base_paths
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        OutputFlags {
            pairs: vec![
                (
                    "--ros-edition",
                    sync.ros_edition.clone().unwrap_or_default(),
                ),
                ("--generated-base", sync.build_dir.display().to_string()),
                ("--model-dir", path(&sync.model_dir)),
                ("--no-metadata", sync.no_metadata.to_string()),
                ("--base-paths", base_paths.join("\0")),
                ("--nano-ros-path", path(&sync.nano_ros_path)),
                ("--nano-ros-root", path(&sync.nano_ros_root)),
            ],
            model_dir: sync.model_dir.clone(),
            nano_ros_path: sync.nano_ros_path.clone(),
            interface_search_path: sync.interface_search_path.clone(),
            zephyr_workspace: sync.zephyr_workspace.clone(),
            base_paths: sync.sources.base_paths.clone(),
            generated_base: sync.build_dir.clone(),
        }
    }

    /// Every output flag at its default: a configure with no flags.
    #[cfg(test)]
    pub(crate) fn defaults() -> Self {
        Self::of(&crate::cmd::configure::default_sync_args())
    }

    /// [`Self::defaults`] with a recorded `--base-paths` (issue 3121): the
    /// flags a configure that recorded them was run with, for a reader that
    /// names no flag of its own.
    pub(crate) fn defaults_with_base_paths(base_paths: &[PathBuf]) -> Self {
        let mut sync = crate::cmd::configure::default_sync_args();
        sync.sources.base_paths = base_paths.to_vec();
        Self::of(&sync)
    }
}

/// The stamp format this CLI writes. Bump it when a field is added whose
/// ABSENCE a reader cannot tell from a legitimate empty value: a stamp from
/// an older configure then reads as stale once ([`currency`]), instead of
/// current with the field's default standing in for a fact it never
/// recorded. One rule for the class, so no field needs its own sentinel.
///
/// * 1 -- phase-530 W4: `resolved_dir`. `None` means "resolved nothing" in a
///   new stamp, and also what every stamp from before W4 reads, which left
///   the first hooked configure unseeded.
/// * 2 -- phase-530 W5: `inputs`. Empty means "the digest read no file", and
///   also what a format-1 stamp reads, which left the hooked host with no
///   configure dependencies until the next configure.
/// * 3 -- phase-530 W6: `censuses`. Empty means "this configure read no
///   census", and also what a format-2 stamp reads, which let a re-taken
///   census leave the stamp current over knobs derived from the old one.
/// * 4 -- issue 2478: `external`. Empty means "this configure read no file
///   outside the project", and also what a format-3 stamp reads, which kept a
///   stamp current after a board crate's `[features]` moved.
/// * 5 -- issue 2485: `external` also holds the SDK index and the platform
///   `nros-platform.toml` files. A format-4 stamp recorded neither, so it
///   could not vouch for them.
/// * 6 -- issue 2498: `external` also holds what each platform and board
///   descriptor SEARCH found, and the digest walk covers `nros-board.toml`
///   and `nros-platform.toml`. A format-5 stamp recorded neither, so it
///   could not vouch that no descriptor had been added since.
/// * 7 -- #6400: `generated`. Empty means "configure wrote no generated
///   tree", and also what a format-6 stamp reads, which let a deleted
///   `generated/<pkg>` of a C/C++ package read "up to date".
pub(crate) const STAMP_FORMAT: u32 = 7;

/// What a configure recorded about itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    /// [`STAMP_FORMAT`] when this stamp was written; `0` for one written
    /// before the field existed.
    #[serde(default)]
    pub(crate) format: u32,
    pub(crate) digest: String,
    pub(crate) codegen_version: String,
    pub(crate) ament_prefix: Option<String>,
    pub(crate) launch_resolve: Option<PathBuf>,
    /// Issue 2296 — the `play_launch` pin this CLI was built against, which is
    /// the pin every model it resolves records (`meta.resolver`) and the one
    /// `model_gate` refuses a model for not matching. A pin bump keeps the
    /// resolver's PATH, so `launch_resolve` alone called a configure current
    /// whose models `codegen-system` then refused. A stamp from before this
    /// field reads `None`, which is stale once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolver_pin: Option<String>,
    /// Issue 2441 — the CLI PLANNING fingerprint of the binary that
    /// configured (`NROS_CLI_PLANNING_STAMP`, `source_stamp::planning_stamp`).
    /// None of the inputs above moves when the CLI changes what it plans —
    /// the seeds, the image statement, the configure options — so a kept
    /// build tree reused a configure the current CLI would write differently.
    /// The codegen version catches emitter changes only. A stamp from before
    /// this field reads `None`, which is stale once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cli_planning: Option<String>,
    /// Ruling R15: a SKIP stamp — the image's preflight refused it (this
    /// reason) when nobody named it. Current for a configure that does not
    /// name it either, so a host lacking one image's toolchain does not
    /// reconfigure on every build; stale for one that names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skipped: Option<String>,
    /// phase-530 W3 (RFC-0120 D2) — an IMAGE's stamp: the shared host-configure
    /// coordinate it is configured under (a cmake image's `build/<coord>/`). The
    /// image is current only while that coordinate's stamp ([`coordinate_key`])
    /// is, over the same inputs and covering it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) coordinate: Option<String>,
    /// phase-530 W3 — a COORDINATE's stamp: the images its union resolve
    /// covers, qualified `<bringup>:<id>`, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) covers: Vec<String>,
    /// phase-530 W4 (RFC-0120 D2) — where this configure resolved the image's
    /// answer (`resolved.toml`, the seeds and their input records). A host
    /// configure finds it by the image's identity (`nros locate configured`),
    /// never by a path passed on its command line (the retired
    /// `NROS_RESOLVED_DIR`). `None` when the image resolved nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolved_dir: Option<PathBuf>,
    /// phase-530 W5 (Ruling R38) -- the project-relative input FILES the
    /// digest covered. `nros locate configured` hands them to the hooked host,
    /// which makes each a configure dependency, so an edit to one re-runs the
    /// host configure and with it `nros configure`. The env inputs cannot be
    /// file dependencies; the next configure catches them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) inputs: Vec<PathBuf>,
    /// phase-530 W6 (RFC-0120 D7) — what each recorded census SAID when this
    /// configure ran: its path under the project, and its entities digest
    /// (`entity_census::census_entities_digest`). The census build step
    /// re-takes a census during a build, so freshness alone would call the
    /// stamp current over knobs derived from the old entities.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) censuses: std::collections::BTreeMap<String, String>,
    /// Issue 2478 — every file OUTSIDE the project this configure read
    /// through [`read_external`] (a board crate's `Cargo.toml` and
    /// `nros-board.toml`, the `nros` crate's feature table, ...), by absolute
    /// path, with the digest of the bytes it read. The project walk
    /// ([`input_files`]) cannot see them, so a board crate's `[features]`
    /// edit left the stamp current over a selection derived from the old
    /// table, and only `--force` regenerated it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) external: std::collections::BTreeMap<PathBuf, String>,
    /// Issue 2957 -- the keys of [`Self::external`] this configure read only
    /// because a SEARCH visits every file it finds ([`read_scanned`]: every
    /// `nros-board.toml` a board catalog loads), and never resolved against.
    /// They stay in `external`, so the stamp still reads stale when one moves
    /// (a descriptor's `names` can change what a board key resolves to); what
    /// changes is what the configure hands its host as file dependencies
    /// ([`locate_inputs`]): the RESOLVED descriptor, not every descriptor in
    /// the tree, whose additions and removals the search's `listing:` entry
    /// covers ([`locate_listings`]). Empty in a stamp from before this field,
    /// which reads as "every external file is an input": over-inclusive, never
    /// short, so the format is not bumped.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub(crate) scanned: std::collections::BTreeSet<PathBuf>,
    /// Issue 3121 — the `--base-paths` this configure ran with, as given
    /// (relative to the project). Read by every currency check that names no
    /// flags of its own, and by the ament check. Empty — what a stamp from
    /// before this field reads — is "no `--base-paths`", which is what such a
    /// stamp's digest was taken with, so the format is not bumped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) base_paths: Vec<PathBuf>,
    /// #6400 — every `generated/<pkg>` tree present under the generated base
    /// when this configure finished, relative to the project (absolute when
    /// the base is outside it). Each is an OUTPUT: if one is gone, configure
    /// again. The input digest cannot see a deleted output, and the older
    /// check (`missing_output`) reaches only the generated crates a cargo
    /// member path-depends on, so a C/C++ package's tree was never checked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) generated: Vec<PathBuf>,
}

/// Whether a recorded stamp still describes the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Currency {
    Current,
    /// One line: why the configure must run.
    Stale(String),
}

/// `project/build/nros/configured/<image>`; a `:` in a qualified id is `__`.
pub(crate) fn stamp_dir(project: &Path, image: &str) -> PathBuf {
    project
        .join("build")
        .join("nros")
        .join("configured")
        .join(image.replace(':', "__"))
}

/// phase-530 W3 (RFC-0120 D2) — the stamp key of a shared host configure,
/// `@<bringup>:<coord>` (`build::SharedConfigure::id`). `@` is in no image id,
/// so it cannot collide with one.
pub(crate) fn coordinate_key(coord: &str) -> String {
    format!("@{coord}")
}

/// The one lock every configure of this project takes.
/// Ruling R15: the stamp key of a project that declares no image (a
/// bringup-less workspace builds package by package). Not a legal image id,
/// so it cannot collide with one.
pub(crate) const PROJECT_KEY: &str = ".project";

pub(crate) fn lock_path(project: &Path) -> PathBuf {
    project
        .join("build")
        .join("nros")
        .join("configured")
        .join(".lock")
}

/// Ruling R9 (phase-530 W1): which image last wrote a leaf's SHARED output.
/// A leaf's images share one selection package and one `generated/` tree
/// (issue 1305), so an image's own stamp cannot say whether that output is
/// still its own.
fn leaf_selection_file(project: &Path) -> PathBuf {
    project
        .join("build")
        .join("nros")
        .join("configured")
        .join(".leaf-selection")
}

/// Record that `image` is about to (re)write the leaf's shared output.
/// Written BEFORE the writing starts, so a configure that fails half way
/// leaves every other image stale rather than one wrongly current.
pub(crate) fn record_leaf_selection(project: &Path, image: &str) -> Result<()> {
    let path = leaf_selection_file(project);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .wrap_err_with(|| format!("cannot create `{}`", dir.display()))?;
    }
    atomic_write(&path, &format!("{image}\n"))
}

/// The image holding a LEAF's shared output, or `None` when `project` is not
/// a leaf.
///
/// Issue 2480 — only a leaf's configure writes the marker
/// (`configure::is_leaf`), so only a leaf's is read. A leaf migrated to a
/// workspace keeps the gitignored marker its last leaf configure wrote, and
/// nothing on the workspace road rewrites or removes it, so reading it there
/// called every image of the project stale for good (the image key is now
/// `<bringup>:<id>`, which never equals the bare id it holds).
fn leaf_selection(project: &Path) -> Option<String> {
    if !crate::cmd::configure::is_leaf(project) {
        return None;
    }
    let raw = std::fs::read_to_string(leaf_selection_file(project)).ok()?;
    Some(raw.trim().to_string()).filter(|s| !s.is_empty())
}

fn stamp_file(project: &Path, image: &str) -> PathBuf {
    stamp_dir(project, image).join("stamp.toml")
}

/// Issue 2478 — one configure's record of its external reads: path, and the
/// digest of the bytes read.
type ExternalRecord = std::sync::Arc<std::sync::Mutex<Reads>>;

/// One configure's external reads: each file (or search listing) with its
/// digest, and which of those files only a search read (issue 2957).
#[derive(Debug, Default)]
struct Reads {
    files: std::collections::BTreeMap<PathBuf, String>,
    scanned: std::collections::BTreeSet<PathBuf>,
}

thread_local! {
    /// The record the current thread's reads go to, if a configure installed
    /// one ([`begin_external_reads`], or [`ExternalRecorder::install`] on a
    /// worker it spawned).
    ///
    /// Per thread, not per process: two configures in one process (the unit
    /// tests run hundreds) must not record each other's reads; a stamp naming
    /// another project's temporary board file reads "gone" forever. The cost
    /// of that choice is that a configure's WORKER thread records nothing
    /// unless the configure hands it the recorder, so every thread spawn on
    /// the configure path carries it ([`ExternalRecorder::current`] then
    /// [`ExternalRecorder::install`]), and
    /// `tests::every_thread_on_the_configure_path_carries_the_recorder`
    /// refuses a spawn that does not.
    static RECORDER: std::cell::RefCell<Option<ExternalRecord>> = const { std::cell::RefCell::new(None) };
}

/// A handle on the current configure's record of external reads, to carry
/// to a thread the configure spawns.
#[derive(Clone)]
pub(crate) struct ExternalRecorder(ExternalRecord);

impl ExternalRecorder {
    /// The record the current thread writes to, if any.
    pub(crate) fn current() -> Option<Self> {
        RECORDER.with_borrow(|r| r.clone().map(Self))
    }

    /// Make the current thread's reads go to this record.
    pub(crate) fn install(&self) {
        RECORDER.with_borrow_mut(|r| *r = Some(self.0.clone()));
    }
}

fn bytes_digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Read a file a configure's ANSWER depends on, recording it as a stamp
/// input. The ONE spelling for a configure-path read of a file that may sit
/// outside the project (a board crate's manifest or descriptor, a crate whose
/// `[features]` decide a derived feature): [`stamp_now`] keeps the reads
/// outside the project in [`Stamp::external`], and [`currency`] compares
/// them again. A read inside the project is already covered by the digest.
/// Outside a configure (no recorder on this thread) it is a plain read.
pub(crate) fn read_external(path: &Path) -> std::io::Result<String> {
    let raw = std::fs::read_to_string(path)?;
    if let Some(rec) = RECORDER.with_borrow(Clone::clone) {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Ok(mut seen) = rec.lock() {
            // A file the answer depends on is an input, even if a search
            // also visited it.
            seen.scanned.remove(&key);
            seen.files.insert(key, bytes_digest(raw.as_bytes()));
        }
    }
    Ok(raw)
}

/// Issue 2957 -- [`read_external`] for a file a SEARCH reads because it
/// visits every file it finds (a board catalog loads every `nros-board.toml`
/// under its roots). Recorded like any external read, so the stamp reads
/// stale when it moves, and marked SCANNED: it is not handed to the host as a
/// file dependency unless the configure resolves against it
/// ([`mark_resolved`]) or reads it directly. The search's `listing:` entry
/// ([`record_search`]) is what covers a file added or removed.
pub(crate) fn read_scanned(path: &Path) -> std::io::Result<String> {
    let raw = std::fs::read_to_string(path)?;
    if let Some(rec) = RECORDER.with_borrow(Clone::clone) {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Ok(mut seen) = rec.lock()
            && seen
                .files
                .insert(key.clone(), bytes_digest(raw.as_bytes()))
                .is_none()
        {
            seen.scanned.insert(key);
        }
    }
    Ok(raw)
}

/// Issue 2957 -- the configure RESOLVED against the scanned file `source`
/// (the descriptor a board key resolved to): it is an input like any file
/// read for its content. `source` is the descriptor's recorded path, absolute
/// or relative to the root it was found under, so it is matched as a suffix
/// of a scanned key. Outside a configure, a no-op.
pub(crate) fn mark_resolved(source: &str) {
    let Some(rec) = RECORDER.with_borrow(Clone::clone) else {
        return;
    };
    let want = Path::new(source);
    if let Ok(mut seen) = rec.lock() {
        let hit: Vec<PathBuf> = seen
            .scanned
            .iter()
            .filter(|k| k.as_path() == want || k.ends_with(want))
            .cloned()
            .collect();
        for k in hit {
            seen.scanned.remove(&k);
        }
    }
}

/// Load the platform descriptor tree over `roots`, recording every
/// `nros-platform.toml` it read as a stamp input (issue 2485).
///
/// The loader lives in `nros-platform-config`, which cannot reach this
/// crate, so it reports the files it read
/// (`PlatformsTree::source_files`) and this records them. Each file is read
/// a second time for the digest; outside a configure (no recorder) nothing
/// is re-read.
pub(crate) fn load_platforms_tree(
    roots: &[PathBuf],
) -> std::result::Result<
    nros_board_build::platform_config::PlatformsTree,
    nros_board_build::platform_config::ConfigError,
> {
    let tree = nros_board_build::platform_config::PlatformsTree::load_search_path(roots)?;
    if RECORDER.with_borrow(Option::is_some) {
        for file in tree.source_files() {
            let _ = read_external(file);
        }
        // Issue 2498 — and what each root's search FOUND, missing roots
        // included: a descriptor added there later shadows or adds a platform
        // without changing a single file read above.
        for root in roots {
            record_search(root, Search::Platforms);
        }
    }
    Ok(tree)
}

/// Issue 2498 — a directory search whose RESULT a configure's answer
/// depends on.
///
/// [`read_external`] records the files a configure read, so it sees an edit
/// and a deletion. It cannot see a file ADDED where a search would now find
/// it: a new `<root>/<name>/nros-platform.toml` in an earlier root shadows
/// the platform configure resolved against, and a new `nros-board.toml`
/// can claim a board name an image uses. So the search's listing is a stamp
/// input too, kept in [`Stamp::external`] under a key naming the root and
/// the search ([`Search::key`]), and compared by [`external_moved`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Search {
    /// `<root>/*/nros-platform.toml` — `PlatformsTree::load`'s search.
    Platforms,
    /// `<root>/**/nros-board.toml` — `BoardCatalog`'s recursive search.
    Boards,
    /// #6346 — a source root OUTSIDE the project (`nros.toml [workspace]
    /// package_paths` or `--base-paths` naming `../vendor`): the project walk
    /// never reaches it, so the packages discovered there were not an input,
    /// and one added later read "up to date". Its digest covers every file
    /// the project walk would count there (`input_files`), by content, so an
    /// added package, an edited `package.xml` and a new ignore marker all
    /// move it.
    Packages,
}

/// The digest prefix that marks an [`Stamp::external`] entry as a search
/// listing rather than a file's bytes.
const LISTING_PREFIX: &str = "listing:";

impl Search {
    const ALL: [Search; 3] = [Search::Platforms, Search::Boards, Search::Packages];

    /// The two path components the key appends to the root.
    fn pattern(self) -> (&'static str, &'static str) {
        match self {
            Search::Platforms => ("*", "nros-platform.toml"),
            Search::Boards => ("**", "nros-board.toml"),
            Search::Packages => ("**", "package.xml"),
        }
    }

    fn key(self, root: &Path) -> PathBuf {
        let (glob, file) = self.pattern();
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        root.join(glob).join(file)
    }

    /// The search a stamp key names, and its root; `None` for a file key.
    fn parse(key: &Path) -> Option<(Search, PathBuf)> {
        let file = key.file_name()?.to_str()?;
        let glob_dir = key.parent()?;
        let glob = glob_dir.file_name()?.to_str()?;
        Search::ALL
            .into_iter()
            .find(|s| s.pattern() == (glob, file))
            .map(|s| (s, glob_dir.parent().unwrap_or(Path::new("/")).to_path_buf()))
    }

    /// What the search finds under `root` now: the matching directories,
    /// relative to the root, sorted. `None` when the root cannot be listed.
    fn listing(self, root: &Path) -> Option<Vec<PathBuf>> {
        let dirs = match self {
            Search::Platforms => {
                nros_board_build::platform_config::platform_descriptor_dirs(root).ok()?
            }
            Search::Boards => {
                let mut dirs = Vec::new();
                crate::orchestration::board_descriptor::BoardCatalog::collect_board_dirs(
                    root, 0, &mut dirs,
                )
                .ok()?;
                dirs
            }
            Search::Packages => {
                if !root.is_dir() {
                    return None;
                }
                return Some(input_files(root));
            }
        };
        let mut rel: Vec<PathBuf> = dirs
            .iter()
            .map(|d| d.strip_prefix(root).unwrap_or(d).to_path_buf())
            .collect();
        rel.sort();
        Some(rel)
    }

    fn digest(self, root: &Path) -> String {
        match self.listing(root) {
            None => format!("{LISTING_PREFIX}absent"),
            // A package root's files count by content, not by name alone.
            Some(files) if self == Search::Packages => {
                let mut h = Sha256::new();
                for rel in &files {
                    let bytes = std::fs::read(root.join(rel)).unwrap_or_default();
                    h.update(rel.to_string_lossy().as_bytes());
                    h.update([0]);
                    h.update((bytes.len() as u64).to_le_bytes());
                    h.update(&bytes);
                }
                format!("{LISTING_PREFIX}sha256:{:x}", h.finalize())
            }
            Some(dirs) => {
                let joined = dirs
                    .iter()
                    .map(|d| d.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("{LISTING_PREFIX}{}", bytes_digest(joined.as_bytes()))
            }
        }
    }
}

/// Record what a search of `root` found as a stamp input, if a configure is
/// recording on this thread. The ONE spelling for a configure-path directory
/// search, as [`read_external`] is for a file read.
pub(crate) fn record_search(root: &Path, search: Search) {
    let Some(rec) = RECORDER.with_borrow(Clone::clone) else {
        return;
    };
    let entry = (search.key(root), search.digest(root));
    if let Ok(mut seen) = rec.lock() {
        seen.files.insert(entry.0, entry.1);
    }
}

/// Start recording a configure's external reads afresh, on this thread.
pub(crate) fn begin_external_reads() {
    RECORDER.with_borrow_mut(|r| *r = Some(ExternalRecord::default()));
}

/// The recorded reads that lie outside `project`.
fn external_reads(project: &Path) -> std::collections::BTreeMap<PathBuf, String> {
    let root = std::fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    let Some(rec) = RECORDER.with_borrow(Clone::clone) else {
        return Default::default();
    };
    rec.lock()
        .map(|seen| {
            seen.files
                .iter()
                .filter(|(p, _)| !p.starts_with(&root))
                .map(|(p, d)| (p.clone(), d.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Issue 2957 -- the recorded reads outside `project` that only a search
/// made ([`read_scanned`], never [`mark_resolved`]).
fn external_scanned(project: &Path) -> std::collections::BTreeSet<PathBuf> {
    let root = std::fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    let Some(rec) = RECORDER.with_borrow(Clone::clone) else {
        return Default::default();
    };
    rec.lock()
        .map(|seen| {
            seen.scanned
                .iter()
                .filter(|p| !p.starts_with(&root))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The first recorded external input whose bytes are not what the configure
/// read: changed, or gone.
fn external_moved(recorded: &std::collections::BTreeMap<PathBuf, String>) -> Option<String> {
    let is_listing = |d: &String| d.starts_with(LISTING_PREFIX);
    // Files first: an edited or deleted file names itself, which says more
    // than the listing it also changes.
    recorded
        .iter()
        .filter(|(_, d)| !is_listing(d))
        .find_map(|(path, digest)| external_file_moved(path, digest))
        .or_else(|| {
            recorded
                .iter()
                .filter(|(_, d)| is_listing(d))
                .find_map(|(key, digest)| {
                    let (search, root) = Search::parse(key)?;
                    let (_, file) = search.pattern();
                    (search.digest(&root) != *digest).then(|| {
                        format!(
                            "the `{file}` files found under `{}` changed (one added or removed)",
                            root.display()
                        )
                    })
                })
        })
}

fn external_file_moved(path: &Path, digest: &str) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) if bytes_digest(&bytes) == digest => None,
        Ok(_) => Some(format!("`{}` changed", path.display())),
        Err(_) => Some(format!("`{}` is gone", path.display())),
    }
}

fn is_input(rel: &Path) -> bool {
    let Some(name) = rel.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if INPUT_NAMES.contains(&name) {
        return true;
    }
    let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
    if INTERFACE_EXTS.contains(&ext) {
        return true;
    }
    LAUNCH_EXTS.contains(&ext)
        && rel
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .any(|c| c.as_os_str() == "launch")
}

/// Sorted repo-relative paths of every input file under `project`.
fn input_files(project: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let walk = WalkDir::new(project).follow_links(false).into_iter();
    let walk = walk.filter_entry(|e| {
        if e.depth() == 0 || !e.file_type().is_dir() {
            return true;
        }
        // A configure's OUTPUTS are not its inputs; everything else is
        // pruned exactly as package discovery prunes it (one helper, so the
        // two cannot drift: #6399 was this walk stopping at a nested repo,
        // which discovery enters).
        let output = e
            .file_name()
            .to_str()
            .is_some_and(|n| SKIPPED_DIRS.contains(&n));
        !output && !cargo_nano_ros::provider_scan::walk_prunes(e.path())
    });
    for entry in walk.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(project)
            && is_input(rel)
        {
            out.push(rel.to_path_buf());
        }
    }
    // Issue 2587 (phase-580 W3) — a `system.toml` is read EXPANDED, so the
    // fragments it includes are inputs too, wherever they sit: a fragment is
    // not named `system.toml`, and the walk above would never find it. Inside
    // the project it is recorded relative, outside absolute (`project.join`
    // of an absolute path is that path, so every reader takes either).
    let fragments: Vec<PathBuf> = out
        .iter()
        .filter(|rel| rel.file_name().is_some_and(|n| n == "system.toml"))
        .map(|rel| project.join(rel))
        .filter(|abs| nros_system_include::has_include(abs))
        .filter_map(|abs| nros_system_include::read(&abs).ok())
        .flat_map(|e| e.files.into_iter().skip(1))
        .map(|f| match f.strip_prefix(project) {
            Ok(rel) => rel.to_path_buf(),
            Err(_) => f,
        })
        .collect();
    out.extend(fragments);
    out.sort();
    out.dedup();
    out
}

fn codegen_version() -> String {
    crate::abi_guard::EMITTED_VERSION.to_string()
}

/// The resolver pin a configure by this binary stamps into every model it
/// resolves (issue 2296; `ws::stamp_resolver_pin` writes the same value).
pub(crate) fn resolver_pin() -> String {
    env!("NROS_PLAY_LAUNCH_SHA").to_string()
}

/// Issue 2441 — the planning fingerprint this binary was built from.
pub(crate) fn cli_planning() -> String {
    env!("NROS_CLI_PLANNING_STAMP").to_string()
}

/// `sha256:<hex>` over the project's inputs, the digest-input env, the output
/// flags at their defaults, and the codegen version.
#[cfg(test)]
pub(crate) fn input_digest(project: &Path) -> Result<String> {
    input_digest_with_env(project, &real_env())
}

/// The digest-input variables for a test that injects them: the user's
/// search path (unset digests as configure's default, as [`project_env`]
/// gives it), so a test's stamp and its check agree with production.
#[cfg(test)]
fn real_env() -> Vec<(String, Option<String>)> {
    ENV_INPUTS
        .iter()
        .map(|v| {
            let val = if *v == "NROS_INTERFACE_SEARCH_PATH" {
                crate::cmd::configure::user_interface_search_path()
                    .map(|p| p.to_string_lossy().into_owned())
            } else {
                std::env::var(v).ok()
            };
            ((*v).to_string(), val)
        })
        .collect()
}

/// The digest-input variables a configure's stamp is written and checked
/// with. `NROS_INTERFACE_SEARCH_PATH` is the ARGUMENT configure derived
/// (Ruling R45), else the same derivation for `project` — never the
/// process's value, which another project's run may have written.
fn project_env(project: &Path, flags: &OutputFlags) -> Vec<(String, Option<String>)> {
    let search = flags
        .interface_search_path
        .clone()
        .or_else(|| crate::cmd::configure::interface_search_path_for(project, &flags.base_paths));
    ENV_INPUTS
        .iter()
        .map(|v| {
            let val = if *v == "NROS_INTERFACE_SEARCH_PATH" {
                search.as_ref().map(|p| p.to_string_lossy().into_owned())
            } else {
                std::env::var(v).ok()
            };
            ((*v).to_string(), val)
        })
        .collect()
}

/// [`input_digest`] with the environment values injected, so a test needs no
/// process-env mutation.
#[cfg(test)]
pub(crate) fn input_digest_with_env(
    project: &Path,
    env: &[(String, Option<String>)],
) -> Result<String> {
    input_digest_with(project, env, &OutputFlags::defaults())
}

/// [`input_digest_with_env`] with the output flags injected too.
pub(crate) fn input_digest_with(
    project: &Path,
    env: &[(String, Option<String>)],
    flags: &OutputFlags,
) -> Result<String> {
    let mut h = Sha256::new();
    let mut feed = |tag: &str, bytes: &[u8]| {
        h.update(tag.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    for rel in input_files(project) {
        let abs = project.join(&rel);
        let bytes =
            std::fs::read(&abs).wrap_err_with(|| format!("cannot read `{}`", abs.display()))?;
        feed("file", rel.to_string_lossy().as_bytes());
        feed("body", &bytes);
    }
    for var in ENV_INPUTS {
        let mut val = env
            .iter()
            .find(|(n, _)| n == var)
            .and_then(|(_, v)| v.clone());
        // phase-530 W5 -- unset, `NROS_INTERFACE_SEARCH_PATH` digests as the
        // value configure derives for this project (the project's interface
        // root, `configure::default_interface_search_path`). Spelled here, in
        // the digest, so a READER that runs no configure (`nros locate
        // configured`, asked by every hooked host) digests the same project
        // alike.
        if *var == "NROS_INTERFACE_SEARCH_PATH" && val.is_none() {
            val = crate::cmd::configure::default_interface_search_path(project, &flags.base_paths)
                .map(|r| r.to_string_lossy().into_owned());
        }
        feed(var, val.unwrap_or_default().as_bytes());
    }
    for (flag, val) in &flags.pairs {
        feed(flag, val.as_bytes());
    }
    feed("codegen", codegen_version().as_bytes());
    Ok(format!("sha256:{:x}", h.finalize()))
}

/// The recorded stamp, or `None` if there is none or it cannot be read.
pub(crate) fn read(project: &Path, image: &str) -> Option<Stamp> {
    let raw = std::fs::read_to_string(stamp_file(project, image)).ok()?;
    toml::from_str(&raw).ok()
}

/// phase-530 W4 (RFC-0120 D2) — where `nros configure` put `image`'s answer,
/// located by the image's identity: the directory its stamp records. `Err`
/// names what to run when the image was not configured (no stamp, or a skip
/// stamp); `Ok(None)` when it was, and resolved nothing.
///
/// `image` is the stamp key: an image id for a leaf, `<bringup>:<id>` for a
/// workspace, where a bare id that names exactly one stamp is accepted too.
pub(crate) fn locate_resolved(project: &Path, image: &str) -> Result<(PathBuf, Option<PathBuf>)> {
    let key = stamp_key_for(project, image)?;
    let dir = stamp_dir(project, &key);
    let Some(stamp) = read(project, &key) else {
        eyre::bail!(
            "`{image}` in {} has not been configured (no {}): run `nros configure --image {image}` \
             there",
            project.display(),
            stamp_file(project, &key).display()
        );
    };
    if let Some(why) = &stamp.skipped {
        eyre::bail!(
            "`{image}` in {} was skipped by its last configure ({why}): run `nros configure \
             --image {image}` there",
            project.display()
        );
    }
    Ok((dir, stamp.resolved_dir.filter(|d| d.is_dir())))
}

/// Ruling R38 -- the input files `image`'s stamp says its digest covered,
/// absolute, for a hooked host to depend on. Empty when it recorded none.
///
/// Issue 2957 -- and the files OUTSIDE the project it read for their content
/// ([`Stamp::external`]): the resolved board descriptor, every package knob
/// file the catalog merged, the SDK index. Before this the host depended on
/// the project's own files only, so an edit to the board descriptor an image
/// resolves (a `[knobs]` row the Zephyr road renders into Kconfig) left the
/// host configure, and the island snapshot's input list, unaware. A file only
/// a search visited ([`Stamp::scanned`]) is left out: its edits do not move
/// this image's answer unless it is resolved against, and the search's
/// listing ([`locate_listings`]) covers one added or removed.
pub(crate) fn locate_inputs(project: &Path, image: &str) -> Result<Vec<PathBuf>> {
    let key = stamp_key_for(project, image)?;
    Ok(read(project, &key)
        .map(|s| stamp_input_files(project, &s))
        .unwrap_or_default())
}

/// [`locate_inputs`] over a stamp already read.
fn stamp_input_files(project: &Path, s: &Stamp) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = s.inputs.iter().map(|r| project.join(r)).collect();
    out.extend(
        s.external
            .iter()
            .filter(|(p, d)| !d.starts_with(LISTING_PREFIX) && !s.scanned.contains(*p))
            .map(|(p, _)| p.clone()),
    );
    out.sort();
    out.dedup();
    out
}

/// Issue 2957 -- the directory searches `image`'s configure depended on, as
/// the glob each one names (`<root>/**/nros-board.toml`): a file ADDED or
/// REMOVED where one looks can change the answer, which no file dependency
/// expresses. Empty when the stamp recorded none.
pub(crate) fn locate_listings(project: &Path, image: &str) -> Result<Vec<PathBuf>> {
    let key = stamp_key_for(project, image)?;
    Ok(read(project, &key)
        .map(|s| {
            s.external
                .iter()
                .filter(|(_, d)| d.starts_with(LISTING_PREFIX))
                .map(|(p, _)| p.clone())
                .collect()
        })
        .unwrap_or_default())
}

/// Ruling R33 -- whether `image`'s stamp is still CURRENT, by the same
/// question `nros configure` asks before it skips (an unnamed image, every
/// output flag at its default: the configure the Zephyr hook and `nros build`
/// both run). A host configure seeds only from a current stamp.
///
/// The flags are the defaults except `--base-paths`, which is the stamp's own
/// (issue 3121): the hook names none, and a project configured with the flag
/// must not read stale on every locate.
pub(crate) fn locate_currency(project: &Path, image: &str) -> Result<Currency> {
    let key = stamp_key_for(project, image)?;
    let recorded = read(project, &key)
        .map(|s| s.base_paths)
        .unwrap_or_default();
    is_current(
        project,
        &key,
        false,
        &OutputFlags::defaults_with_base_paths(&recorded),
    )
}

/// The stamp key `image` names: itself when a stamp is recorded under it,
/// else the one `<bringup>:<image>` stamp whose id is `image`.
fn stamp_key_for(project: &Path, image: &str) -> Result<String> {
    if image.contains(':') {
        return Ok(image.to_string());
    }
    let bare = stamp_file(project, image).is_file();
    let leaf_era = bare && is_leaf_era_key(project, image);
    if bare && !leaf_era {
        return Ok(image.to_string());
    }
    let root = project.join("build").join("nros").join("configured");
    let suffix = format!("__{}", image.replace(':', "__"));
    let hits: Vec<String> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(&suffix) && root.join(n).join("stamp.toml").is_file())
        .collect();
    match hits.as_slice() {
        [one] => {
            if leaf_era {
                // Issue 2503 -- a leaf's stamp left behind by a migration.
                eprintln!(
                    "note: ignoring {}: a stamp under a bare image id is a leaf's, and {} is \
                     not a leaf any more",
                    stamp_file(project, image).display(),
                    project.display()
                );
            }
            Ok(one.replacen("__", ":", 1))
        }
        // No workspace stamp yet: a leaf-era stamp still answers, and it reads
        // stale (its inputs are the leaf's), so nothing seeds from it.
        _ => Ok(image.to_string()),
    }
}

/// Issue 2503 — whether `key` can only be a LEAF's stamp key read in a
/// project that is a workspace now.
///
/// A leaf keys its stamps by the bare image id; a workspace by
/// `<bringup>:<id>` (a coordinate's `@<bringup>:<coord>`, and
/// [`PROJECT_KEY`] for a project with no image). A leaf migrated to a
/// workspace keeps the gitignored stamps its last leaf configure wrote, and
/// nothing on the workspace road rewrites them, so a reader that took a bare
/// key at its word read a stamp naming the leaf's inputs and resolved dir:
/// stale for good, and a hooked configure ran unseeded every time. The same
/// shape as issue 2480's `.leaf-selection` marker, so the same test decides
/// it: `configure::is_leaf`.
fn is_leaf_era_key(project: &Path, key: &str) -> bool {
    !key.contains(':') && key != PROJECT_KEY && !crate::cmd::configure::is_leaf(project)
}

/// Issue 2503 — whether `path`, under `build/nros/census`, is a leaf's census
/// in a project that is a workspace now (the census-dir sibling of
/// [`is_leaf_era_key`]). Only a leaf writes `leaf.census.json`
/// (`entity_census::leaf_census_path`).
fn is_leaf_era_census(project: &Path, path: &Path) -> bool {
    path == crate::cmd::entity_census::leaf_census_path(project)
        && !crate::cmd::configure::is_leaf(project)
}

/// Write the stamp atomically.
pub(crate) fn record(project: &Path, image: &str, stamp: &Stamp) -> Result<()> {
    let path = stamp_file(project, image);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .wrap_err_with(|| format!("cannot create `{}`", dir.display()))?;
    }
    let body = toml::to_string_pretty(stamp).wrap_err("cannot serialise the configure stamp")?;
    atomic_write(&path, &body)
}

/// Census files recorded under the project: beside a model, or under
/// `build/nros/census`.
fn recorded_censuses(project: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in [
        project.join("build").join("nros").join("models"),
        project.join("build").join(CENSUS_DIR),
    ] {
        for e in WalkDir::new(&root).into_iter().flatten() {
            let name = e.file_name().to_string_lossy();
            // phase-530 W4 -- `<census>.recorded.json` is the RAW recorder
            // document a take leaves beside the census it becomes
            // (`entity_census.rs`), not a census: it records no input, so
            // reading it as one made every census leaf's stamp stale forever
            // (the talker reconfigured on every host configure).
            let census = e.file_type().is_file()
                && name.ends_with(".json")
                && !name.ends_with(".recorded.json")
                && (name.ends_with(".census.json") || root.ends_with(CENSUS_DIR));
            if census && !is_leaf_era_census(project, e.path()) {
                out.push(e.into_path());
            }
        }
    }
    out.sort();
    out
}

/// The bringup a stamp key belongs to: `<bringup>` of `<bringup>:<id>` and
/// of a shared configure's `@<bringup>:<coord>`. `None` for a leaf's bare
/// image id and for [`PROJECT_KEY`], which cover the whole project.
fn key_bringup(key: &str) -> Option<&str> {
    let key = key.strip_prefix('@').unwrap_or(key);
    key.split_once(':').map(|(bringup, _)| bringup)
}

/// The bringup a recorded census belongs to, read from where it lives:
/// `build/nros/models/<bringup>/...` (a model's census) or
/// `build/nros/census/owned/<bringup>/...` (an owned entry's). `None` for a
/// census whose path names no bringup.
fn census_bringup(project: &Path, census: &Path) -> Option<String> {
    let rel = census.strip_prefix(project.join("build")).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let owned: Vec<&str> = CENSUS_DIR.split('/').chain(["owned"]).collect();
    // `<dir>/<bringup>/<file...>`: a file directly under `<dir>` names none.
    for dir in [&["nros", "models"][..], &owned[..]] {
        if let Some(rest) = parts.strip_prefix(dir)
            && rest.len() >= 2
        {
            return Some(rest[0].to_string());
        }
    }
    None
}

/// Issue 2980 -- whether `census` is one `image`'s configure read. A census
/// of ANOTHER bringup is never an input of this image, so its staleness must
/// not make this image's stamp stale: when it did, a stale census of one
/// bringup left every other bringup's image unseeded until that census was
/// re-taken. A key that covers the whole project, and a census whose path
/// names no bringup, stay in scope.
fn census_in_scope(project: &Path, image: &str, census: &Path) -> bool {
    match (key_bringup(image), census_bringup(project, census)) {
        (Some(mine), Some(theirs)) => mine == theirs,
        _ => true,
    }
}

/// The tail of the stale reason for a census whose entities differ from the
/// ones the recorded configure read.
const CENSUS_MOVED: &str = "counts other entities than this configure read";

/// Is `why` the stale reason [`is_current`] gives for a census that moved?
/// A configure that took that census itself (`--census`) re-reads it without
/// calling it stale.
pub(crate) fn is_census_moved(why: &str) -> bool {
    why.starts_with("entity census `") && why.ends_with(CENSUS_MOVED)
}

/// phase-530 W6 — every recorded census's entities digest, keyed by its
/// path under the project. A census that cannot be read digests as
/// `unreadable`, which no real digest equals.
pub(crate) fn census_digests(project: &Path) -> std::collections::BTreeMap<String, String> {
    recorded_censuses(project)
        .into_iter()
        .map(|path| {
            let digest = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .map_or_else(
                    || "unreadable".to_string(),
                    |doc| census_entities_digest(&doc),
                );
            let key = path
                .strip_prefix(project)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            (key, digest)
        })
        .collect()
}

/// `model_gate`'s refused-resolve markers under `build/nros/models` and,
/// when one is set, the models dir configure wrote into instead
/// (`--model-dir`, else `NROS_MODEL_DIR`). A models dir holds a model per
/// bringup at most one level down, so only that depth is read.
fn refused_model_markers(project: &Path, model_dir: Option<&Path>) -> Vec<PathBuf> {
    let ext = crate::model_gate::MARKER_EXT.trim_start_matches('.');
    let own = project.join("build").join("nros").join("models");
    let mut out: Vec<PathBuf> = Vec::new();
    for (root, depth) in std::iter::once((own.as_path(), usize::MAX))
        .chain(model_dir.filter(|d| *d != own).map(|d| (d, 2)))
    {
        out.extend(
            WalkDir::new(root)
                .max_depth(depth)
                .into_iter()
                .flatten()
                .filter(|e| e.file_type().is_file())
                .map(|e| e.into_path())
                .filter(|p| p.extension().and_then(|x| x.to_str()) == Some(ext)),
        );
    }
    out.sort();
    out
}

/// Issue 2980 -- whether a refused-resolve `marker` is one of `image`'s.
/// A models dir holds `<bringup>/<stem>.refused`, so the bringup is the
/// marker's first directory under whichever models dir holds it. Another
/// bringup's refused resolve is no input of this image, and the marker stays
/// until THAT bringup resolves, so reading it left every other bringup's image
/// stale (and its host configure unseeded) for as long as one bringup was
/// refused. Scoped as [`census_in_scope`] is: a project-wide key, and a
/// marker that names no bringup, stay in scope.
fn marker_in_scope(project: &Path, model_dir: Option<&Path>, image: &str, marker: &Path) -> bool {
    let Some(mine) = key_bringup(image) else {
        return true;
    };
    let own = project.join("build").join("nros").join("models");
    let theirs = std::iter::once(own.as_path())
        .chain(model_dir)
        .find_map(|root| {
            let rel = marker.strip_prefix(root).ok()?;
            let mut parts = rel.components();
            let bringup = parts.next()?.as_os_str().to_string_lossy().into_owned();
            parts.next().map(|_| bringup)
        });
    if theirs.as_deref().is_some_and(|theirs| theirs != mine) {
        return false;
    }
    // #7592 -- within the bringup, the image's own model only. A bringup
    // resolves every contracted launch file, and one launched by no image
    // (or by another image) being refused is no input of this one: reading
    // it kept every image of the bringup stale, so none could record a
    // stamp and `nros build --all` stopped at the second image. An image
    // whose model cannot be named here keeps the bringup's scope.
    // A shared host configure (`@<bringup>:<coordinate>`) reads the models
    // of the images it covers.
    let images: Vec<String> = match image.strip_prefix('@') {
        Some(coord) => {
            let Some(shared) = crate::cmd::build::SharedConfigure::parse(coord) else {
                return true;
            };
            let dir = crate::cmd::build::coordinate_resolve_dir(project, &shared);
            match crate::cmd::build::read_coordinate_members(&dir) {
                Some(m) => m.images,
                None => return true,
            }
        }
        None => vec![image.to_string()],
    };
    let mut own_markers = Vec::new();
    for i in &images {
        match crate::cmd::build::workspace_image_model(project, i) {
            Ok(Some((_, rel))) => own_markers.push(crate::model_gate::marker_path(Path::new(&rel))),
            _ => return true,
        }
    }
    own_markers
        .iter()
        .any(|m| m.file_name() == marker.file_name())
}

/// The models dir a configure with `flags` wrote into, when it is not the
/// project's own: `--model-dir`, else `NROS_MODEL_DIR` (sync's own order).
fn configured_model_dir(flags: &OutputFlags, env: &[(String, Option<String>)]) -> Option<PathBuf> {
    flags.model_dir.clone().or_else(|| {
        env.iter()
            .find(|(n, _)| n == "NROS_MODEL_DIR")
            .and_then(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
}

/// The first configure OUTPUT a build of `image` reads that is gone
/// (phase-530 W1): a leaf's model, its `generated/<pkg>` path-deps
/// (`build::leaf_outputs_missing`, the check `nros build` itself refuses on)
/// and its selection package; a workspace image's model and its members'
/// `generated/<pkg>` path-deps (issue 2297). Inputs alone cannot see an
/// `rm -rf generated`.
fn missing_output(project: &Path, image: &str, model_dir: Option<&Path>) -> Result<Option<String>> {
    use nros_orchestration_ir::leaf_system;
    // A package-only leaf (a `package.xml` and no `system.toml`) is configured
    // under the project key, and configure still writes its `generated/<pkg>`
    // path-deps. Deleting them must make that stamp stale too, otherwise the
    // next configure says "up to date (0 image(s))" and the build fails on a
    // missing `generated/<pkg>/Cargo.toml` (the fixture build's codegen-stamp
    // wipe does exactly that delete). It has no image, so it has no model to
    // check.
    if image == PROJECT_KEY {
        return Ok(crate::cmd::build::leaf_outputs_missing(project, false)
            .into_iter()
            .next());
    }
    // phase-530 W3 — a shared configure's output is its union resolve.
    if let Some(coord) = image.strip_prefix('@') {
        let Some(shared) = crate::cmd::build::SharedConfigure::parse(coord) else {
            return Ok(Some(format!(
                "`{coord}` names no shared configure (want `<bringup>:<coordinate>`)"
            )));
        };
        let dir = crate::cmd::build::coordinate_resolve_dir(project, &shared);
        return Ok((!dir
            .join(crate::cmd::build::COORDINATE_MEMBERS_NAME)
            .is_file())
        .then(|| format!("the union resolve of `{coord}` ({})", dir.display())));
    }
    if image.contains(':') {
        if let Some(what) = crate::cmd::build::workspace_generated_missing(project)
            .into_iter()
            .next()
        {
            return Ok(Some(what));
        }
        return crate::cmd::build::workspace_model_missing(project, image, model_dir);
    }
    if !project.join(leaf_system::SYSTEM_TOML).is_file() {
        return Ok(None);
    }
    let has_components = leaf_system::read_image(project, image)
        .ok()
        .flatten()
        .is_some_and(|d| !d.components.is_empty());
    if let Some(what) = crate::cmd::build::leaf_outputs_missing(project, has_components)
        .into_iter()
        .next()
    {
        return Ok(Some(what));
    }
    Ok(None)
}

/// May a configure of `image` be skipped? Order of reasons: no stamp; digest
/// differs; a metadata sidecar's component sources moved; a recorded census is
/// stale. An image with no recorded census is not stale on that account.
///
/// `named`: whether the caller asked for this image by name. A SKIP stamp
/// (Ruling R15) is current only for a caller that did not.
pub(crate) fn is_current(
    project: &Path,
    image: &str,
    named: bool,
    flags: &OutputFlags,
) -> Result<Currency> {
    currency(
        project,
        image,
        named,
        &project_env(project, flags),
        flags,
        current_launch_resolver().as_deref(),
        &real_ament_moved,
        &|p: &Path, i: &str| real_preflight(p, i, flags.zephyr_workspace.as_deref()),
    )
}

/// Ruling R19 — would `image`'s toolchain preflight refuse it NOW? Stages 1–3
/// as a query (`build::preflight_query`): no census, nothing generated,
/// nothing written. `Ok(Some(reason))` still refuses; `Ok(None)` passes.
fn real_preflight(
    project: &Path,
    image: &str,
    zephyr_workspace: Option<&Path>,
) -> Result<Option<String>> {
    let mut args = crate::cmd::configure::build_args(project, image, &None, false, false);
    args.zephyr_workspace = zephyr_workspace.map(Path::to_path_buf);
    match crate::cmd::build::preflight_query(&args) {
        Ok(()) => Ok(None),
        Err(e) => match crate::builder::preflight::host_refusal(&e) {
            Some(why) => Ok(Some(why)),
            None => Err(e),
        },
    }
}

/// The generated message crates whose recorded ament inputs moved (RFC-0120
/// D7, issue 1780): `ws`'s own comparison, never a second one.
///
/// `base_paths` is the stamp's recorded `--base-paths` (issue 3121), so the
/// scan is the one the configure that wrote it ran.
fn real_ament_moved(project: &Path, base_paths: &[PathBuf]) -> Result<Vec<String>> {
    let search = crate::cmd::configure::interface_search_path_for(project, base_paths);
    Ok(
        crate::cmd::ws::ament_moved_packages(project, base_paths, search.as_deref())?
            .into_iter()
            .map(|m| m.package)
            .collect(),
    )
}

/// The `nros-launch-resolve` this process resolves: the lookup
/// `ws::launch_resolver_path` (sync) makes. ONE spelling for the stamp's
/// writer ([`stamp_now`]) and its reader ([`is_current`]), so a recorded path
/// can never differ from the one compared against it (Ruling R6: a mismatch
/// reads "launch resolver changed" forever).
pub(crate) fn current_launch_resolver() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    crate::orchestration::model_location::launch_resolver_bin_for_exe(&exe, None)
}

/// #7190 — the recorded digest of a configure whose inputs moved WHILE it
/// ran. It never equals a real digest, so the stamp reads stale.
const MOVED_DURING_RUN: &str = "moved-during-configure";

/// #7190 — the project's input digest as a configure STARTS, before it reads
/// a file. [`stamp_now`] digests the inputs at the END (after the configure's
/// own writes), so an edit made while a configure runs — an agent that gave
/// up waiting on one and kept editing — was recorded as if the configure had
/// read it, and the next configure answered "up to date" over output planned
/// from the old file. [`Stamp::unless_inputs_moved`] compares the two.
/// (Reads outside the project need no such check: [`read_external`] records
/// the bytes it read.)
pub(crate) fn inputs_at_start(project: &Path, flags: &OutputFlags) -> Result<String> {
    input_digest_with(project, &project_env(project, flags), flags)
}

impl Stamp {
    /// #7190 — this stamp, unless the inputs moved since `at_start`
    /// ([`inputs_at_start`]): then a stamp that reads stale, so the next
    /// configure runs again. Returns whether they moved. A configure that
    /// writes one of its own inputs moves them too; the next run, which
    /// writes nothing new, records a stamp that holds.
    pub(crate) fn unless_inputs_moved(mut self, at_start: &str) -> (Self, bool) {
        if self.digest == at_start {
            return (self, false);
        }
        self.digest = format!("{MOVED_DURING_RUN}:{}", self.digest);
        (self, true)
    }
}

/// The stamp a configure that just finished records: the digest of the
/// inputs as they are NOW (after it wrote), and the environment it ran in.
pub(crate) fn stamp_now(project: &Path, flags: &OutputFlags) -> Result<Stamp> {
    Ok(Stamp {
        format: STAMP_FORMAT,
        digest: input_digest_with(project, &project_env(project, flags), flags)?,
        codegen_version: codegen_version(),
        ament_prefix: std::env::var(AMENT_VAR).ok(),
        launch_resolve: current_launch_resolver(),
        resolver_pin: Some(resolver_pin()),
        cli_planning: Some(cli_planning()),
        skipped: None,
        coordinate: None,
        covers: Vec::new(),
        resolved_dir: None,
        inputs: input_files(project),
        censuses: census_digests(project),
        external: external_reads(project),
        scanned: external_scanned(project),
        base_paths: flags.base_paths.clone(),
        generated: generated_outputs(project, &flags.generated_base),
    })
}

/// #6400 — the `generated/<pkg>` trees under `base` (relative to `project`
/// unless absolute), sorted: what [`Stamp::generated`] records.
fn generated_outputs(project: &Path, base: &Path) -> Vec<PathBuf> {
    let dir = project.join(base);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let abs = e.path();
            abs.strip_prefix(project)
                .map(Path::to_path_buf)
                .unwrap_or(abs)
        })
        .collect();
    out.sort();
    out
}

/// [`is_current`] with the environment and the currently resolved
/// `nros-launch-resolve` injected.
/// An unnamed image, with the real ament check.
#[cfg(test)]
pub(crate) fn is_current_with(
    project: &Path,
    image: &str,
    env: &[(String, Option<String>)],
    resolver: Option<&Path>,
) -> Result<Currency> {
    currency(
        project,
        image,
        false,
        env,
        &OutputFlags::defaults(),
        resolver,
        &real_ament_moved,
        &|p: &Path, i: &str| real_preflight(p, i, None),
    )
}

/// The environment variables a stamp records, besides the digest: each is
/// restored from the stamp when the run's environment does not set it
/// (RFC-0120 D2). `NROS_LAUNCH_RESOLVE` is the ladder's explicit rung for the
/// recorded resolver path.
pub(crate) const AMENT_VAR: &str = "AMENT_PREFIX_PATH";
pub(crate) const LAUNCH_RESOLVE_VAR: &str = "NROS_LAUNCH_RESOLVE";

/// `env` with every recorded variable it leaves unset filled from `stamp`.
fn with_recorded_env(
    env: &[(String, Option<String>)],
    stamp: &Stamp,
) -> Vec<(String, Option<String>)> {
    env.iter()
        .map(|(n, v)| {
            let v = match (n.as_str(), v) {
                (AMENT_VAR, None) => stamp.ament_prefix.clone(),
                _ => v.clone(),
            };
            (n.clone(), v)
        })
        .collect()
}

/// What a skipped image's preflight answers now: `Some(reason)` still
/// refuses, `None` passes.
pub(crate) type PreflightProbe<'a> = &'a dyn Fn(&Path, &str) -> Result<Option<String>>;

/// The ament check [`currency`] runs: the generated crates whose recorded
/// ament inputs moved, scanned over the stamp's recorded `--base-paths`.
pub(crate) type AmentProbe<'a> = &'a dyn Fn(&Path, &[PathBuf]) -> Result<Vec<String>>;

/// [`is_current`] with everything it observes injected: whether the image was
/// named, the environment, the resolved `nros-launch-resolve`, which generated
/// crates' ament inputs moved, and (for a SKIP stamp only) the image's
/// toolchain preflight.
// Each argument is one thing the answer observes, injected so a test can hold
// the rest still; bundling them would only rename the list.
#[allow(clippy::too_many_arguments)]
pub(crate) fn currency(
    project: &Path,
    image: &str,
    named: bool,
    env: &[(String, Option<String>)],
    flags: &OutputFlags,
    resolver: Option<&Path>,
    ament_moved: AmentProbe<'_>,
    preflight: PreflightProbe<'_>,
) -> Result<Currency> {
    let Some(stamp) = read(project, image) else {
        return Ok(Currency::Stale("no configure stamp recorded".into()));
    };
    // RFC-0120 D2 (Ruling R32) — the environment travels with the stamp. A
    // run with no sourced ROS env (an IDE-launched host configure) has neither
    // `AMENT_PREFIX_PATH` nor, maybe, a resolvable `nros-launch-resolve`; it
    // means the recorded ones, so an UNSET input compares as the recorded
    // value. A value that is SET and differs still stales the stamp.
    let env = with_recorded_env(env, &stamp);
    let env = env.as_slice();
    let resolver = resolver.or(stamp.launch_resolve.as_deref());
    if named && let Some(why) = &stamp.skipped {
        return Ok(Currency::Stale(format!("image was skipped: {why}")));
    }
    if let Some(holder) = leaf_selection(project)
        && holder != image
    {
        return Ok(Currency::Stale(format!(
            "leaf output holds image `{holder}`"
        )));
    }
    if stamp.digest.starts_with(MOVED_DURING_RUN) {
        return Ok(Currency::Stale(
            "an input changed while the configure that recorded this stamp ran".into(),
        ));
    }
    let now = input_digest_with(project, env, flags)?;
    if stamp.digest != now {
        return Ok(Currency::Stale(format!(
            "inputs changed (recorded {}, now {now})",
            stamp.digest
        )));
    }
    if let Some(what) = external_moved(&stamp.external) {
        return Ok(Currency::Stale(format!(
            "input outside the project: {what}"
        )));
    }
    if stamp.launch_resolve.as_deref() != resolver {
        let show = |p: Option<&Path>| p.map_or("none".to_string(), |p| p.display().to_string());
        return Ok(Currency::Stale(format!(
            "launch resolver changed: {} -> {}",
            show(stamp.launch_resolve.as_deref()),
            show(resolver)
        )));
    }
    // A stamp an older configure wrote lacks a field this one relies on
    // ([`STAMP_FORMAT`]); its defaults are not facts, so configure once more.
    if stamp.format < STAMP_FORMAT {
        return Ok(Currency::Stale(format!(
            "stamp format {} predates this CLI's {STAMP_FORMAT}",
            stamp.format
        )));
    }
    // Issue 2296 — same resolver path, different `play_launch` pin: every
    // model this configure resolved now fails `model_gate`'s pin check, so
    // the configure is not current even though no input moved.
    let pin = resolver_pin();
    if stamp.resolver_pin.as_deref() != Some(pin.as_str()) {
        let short = |v: &str| v[..v.len().min(12)].to_string();
        return Ok(Currency::Stale(format!(
            "launch resolver pin changed: {} -> {}",
            stamp
                .resolver_pin
                .as_deref()
                .map_or("none".to_string(), short),
            short(&pin)
        )));
    }
    // Issue 2441 — same inputs, same resolver, a CLI that PLANS differently:
    // what configure wrote is the older CLI's answer, so configure again. The
    // planning set leaves out leaf verbs and tests, so a `doctor.rs` edit
    // rebuilds the CLI without re-running any configure.
    let planning = cli_planning();
    if stamp.cli_planning.as_deref() != Some(planning.as_str()) {
        return Ok(Currency::Stale(format!(
            "CLI planning changed: {} -> {planning}",
            stamp.cli_planning.as_deref().unwrap_or("none"),
        )));
    }
    // phase-530 W3 (RFC-0120 D2) — an image configured under a shared host
    // configure reads that configure's union resolve, which has its own stamp.
    if let Some(coord) = &stamp.coordinate {
        let key = coordinate_key(coord);
        let Some(shared) = read(project, &key) else {
            return Ok(Currency::Stale(format!(
                "no stamp for its shared configure `{coord}`"
            )));
        };
        if shared.digest != stamp.digest {
            return Ok(Currency::Stale(format!(
                "its shared configure `{coord}` was configured over other inputs"
            )));
        }
        if !shared.covers.iter().any(|i| i == image) {
            return Ok(Currency::Stale(format!(
                "its shared configure `{coord}` does not cover it (covers {})",
                shared.covers.join(", ")
            )));
        }
        if let Some(what) = missing_output(project, &key, None)? {
            return Ok(Currency::Stale(format!("configure output missing: {what}")));
        }
    }
    // A model whose resolve was REFUSED (`model_gate`) is quarantined with a
    // marker beside it. Its inputs can be edited back to exactly what this
    // stamp recorded, so only the marker says the model is gone.
    let model_dir = configured_model_dir(flags, env);
    if let Some(marker) = refused_model_markers(project, model_dir.as_deref())
        .into_iter()
        .find(|m| marker_in_scope(project, model_dir.as_deref(), image, m))
    {
        return Ok(Currency::Stale(format!(
            "model resolve was refused (`{}`)",
            marker.display()
        )));
    }
    // An output configure wrote and a build reads is gone (`rm -rf
    // generated`): its inputs are unchanged, so only this sees it.
    if let Some(what) = missing_output(project, image, model_dir.as_deref())? {
        return Ok(Currency::Stale(format!("configure output missing: {what}")));
    }
    // #6400 — a generated tree this configure recorded is gone, whatever
    // language reads it. After the check above, so a cargo crate keeps its
    // more specific reason.
    if let Some(gone) = stamp.generated.iter().find(|g| !project.join(g).is_dir()) {
        return Ok(Currency::Stale(format!(
            "configure output missing: {}",
            gone.display()
        )));
    }
    // RFC-0120 D7 — the AMENT install's content: `AMENT_PREFIX_PATH`'s value
    // is a digest input, but an `apt` upgrade moves the files under it.
    if let Some(pkg) = ament_moved(project, &stamp.base_paths)?.into_iter().next() {
        return Ok(Currency::Stale(format!("ament inputs moved: {pkg}")));
    }
    // The WHOLE probe key the resolve compares (component
    // sources, this CLI's source stamp, the crates the probe compiles), keyed
    // against the nano-ros root sync's metadata refresh keys against.
    let nano_ros = crate::orchestration::metadata_refresh::probe_nano_ros_root(
        project,
        flags.nano_ros_path.clone(),
    );
    if let Some(line) = stale_sidecar_components(project, nano_ros.as_deref())
        .into_iter()
        .next()
    {
        return Ok(Currency::Stale(line));
    }
    for census in recorded_censuses(project)
        .into_iter()
        .filter(|c| census_in_scope(project, image, c))
    {
        match census_freshness(&census, project) {
            Freshness::Fresh => {}
            Freshness::Stale(why) | Freshness::Missing(why) => {
                return Ok(Currency::Stale(format!(
                    "entity census `{}` is stale: {}",
                    census.display(),
                    why.lines().next().unwrap_or("")
                )));
            }
        }
    }
    // phase-530 W6 — a FRESH census that counts other entities than the
    // ones this configure derived from (the census build step re-took it).
    // Issue 2980 -- compared over this image's own censuses only, on both
    // sides: the stamp records every census the project had.
    let scoped = |m: &std::collections::BTreeMap<String, String>| {
        m.iter()
            .filter(|(k, _)| census_in_scope(project, image, &project.join(k)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let now = scoped(&census_digests(project));
    let recorded = scoped(&stamp.censuses);
    if recorded != now {
        let moved = now
            .iter()
            .find(|(k, v)| recorded.get(*k) != Some(*v))
            .map(|(k, _)| k.clone())
            .or_else(|| recorded.keys().find(|k| !now.contains_key(*k)).cloned())
            .unwrap_or_default();
        return Ok(Currency::Stale(format!(
            "entity census `{moved}` {CENSUS_MOVED}"
        )));
    }
    // Ruling R19 — LAST, as the only check that consults the toolchain: a
    // skip stamp is current only while the image's preflight still refuses.
    // Toolchain presence is no digest input, so without this a skipped image
    // stayed skipped after its toolchain was installed.
    if stamp.skipped.is_some() {
        match preflight(project, image) {
            Ok(Some(_still_refused)) => {}
            Ok(None) => {
                return Ok(Currency::Stale(format!(
                    "toolchain now present for {image}"
                )));
            }
            Err(e) => {
                return Ok(Currency::Stale(format!(
                    "preflight of {image} could not be checked: {}",
                    format!("{e:#}").lines().next().unwrap_or("")
                )));
            }
        }
    }
    Ok(Currency::Current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = crate::test_support::scratch_dir(&format!("configure-stamp-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn stamp_for(project: &Path) -> Stamp {
        Stamp {
            format: STAMP_FORMAT,
            digest: input_digest(project).unwrap(),
            codegen_version: codegen_version(),
            ament_prefix: None,
            launch_resolve: None,
            resolver_pin: Some(resolver_pin()),
            cli_planning: Some(cli_planning()),
            skipped: None,
            coordinate: None,
            covers: Vec::new(),
            resolved_dir: None,
            inputs: Vec::new(),
            censuses: census_digests(project),
            external: Default::default(),
            scanned: Default::default(),
            base_paths: Vec::new(),
            generated: generated_outputs(project, Path::new("generated")),
        }
    }

    #[test]
    fn stamp_dir_for_leaf_and_workspace() {
        let p = Path::new("p");
        assert_eq!(
            stamp_dir(p, "zephyr_zenoh"),
            p.join("build/nros/configured/zephyr_zenoh")
        );
        assert_eq!(
            stamp_dir(p, "demo_bringup:zephyr"),
            p.join("build/nros/configured/demo_bringup__zephyr")
        );
    }

    /// phase-530 W5 -- `nros configure` sets `NROS_INTERFACE_SEARCH_PATH` to
    /// the project's interface root before it digests (when the user set
    /// none), and a READER -- `nros locate configured`, which a cmake hook
    /// asks right after that configure -- does not run it. Measured: on
    /// `examples/workspaces/cpp` every locate said "inputs changed" over a
    /// stamp configure had just called up to date, so no hooked configure
    /// was ever seeded. Unset and configure's default must digest alike.
    #[test]
    fn an_unset_interface_search_path_digests_as_configure_sets_it() {
        let p = tmp("search-path-default");
        let pkg = p.join("src").join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.xml"), "<package/>\n").unwrap();
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let root = crate::cmd::ws::interface_search_root(&p).unwrap();
        let set = vec![(
            "NROS_INTERFACE_SEARCH_PATH".to_string(),
            Some(root.display().to_string()),
        )];
        let unset = vec![("NROS_INTERFACE_SEARCH_PATH".to_string(), None)];
        assert_eq!(
            input_digest_with_env(&p, &set).unwrap(),
            input_digest_with_env(&p, &unset).unwrap()
        );
        // A user's own value is still an input.
        let other = vec![(
            "NROS_INTERFACE_SEARCH_PATH".to_string(),
            Some("/elsewhere".to_string()),
        )];
        assert_ne!(
            input_digest_with_env(&p, &other).unwrap(),
            input_digest_with_env(&p, &unset).unwrap()
        );
    }

    /// phase-530 W4 (RFC-0120 D2) — a host configure locates an image's
    /// answer by the image's identity: the dir its stamp records. An image
    /// with no stamp, or a skip stamp, is an error naming `nros configure`.
    #[test]
    fn an_image_is_located_by_its_stamp() {
        let p = tmp("locate");
        let err = locate_resolved(&p, "zephyr_zenoh").unwrap_err().to_string();
        assert!(err.contains("has not been configured"), "{err}");
        assert!(err.contains("nros configure --image zephyr_zenoh"), "{err}");

        let resolved = p.join("build/talker__zephyr_zenoh");
        std::fs::create_dir_all(&resolved).unwrap();
        let mut s = stamp_for(&p);
        s.resolved_dir = Some(resolved.clone());
        record(&p, "zephyr_zenoh", &s).unwrap();
        let (dir, got) = locate_resolved(&p, "zephyr_zenoh").unwrap();
        assert_eq!(dir, stamp_dir(&p, "zephyr_zenoh"));
        assert_eq!(got.as_deref(), Some(resolved.as_path()));

        // A recorded dir that is gone is no answer, never a dangling path.
        std::fs::remove_dir_all(&resolved).unwrap();
        assert_eq!(locate_resolved(&p, "zephyr_zenoh").unwrap().1, None);

        // A skipped image was not configured.
        let skip = Stamp {
            skipped: Some("missing toolchain".into()),
            ..stamp_for(&p)
        };
        record(&p, "other", &skip).unwrap();
        let err = locate_resolved(&p, "other").unwrap_err().to_string();
        assert!(
            err.contains("skipped") && err.contains("missing toolchain"),
            "{err}"
        );
    }

    /// A workspace image's stamp key is `<bringup>:<id>`; the hook may name it
    /// by its bare id when exactly one bringup declares it.
    #[test]
    fn a_bare_id_names_its_one_qualified_stamp() {
        let p = tmp("locate-bare");
        let resolved = p.join("build/demo_bringup__zephyr");
        std::fs::create_dir_all(&resolved).unwrap();
        let mut s = stamp_for(&p);
        s.resolved_dir = Some(resolved.clone());
        record(&p, "demo_bringup:zephyr", &s).unwrap();
        let (dir, got) = locate_resolved(&p, "zephyr").unwrap();
        assert_eq!(dir, stamp_dir(&p, "demo_bringup:zephyr"));
        assert_eq!(got.as_deref(), Some(resolved.as_path()));
        // Two bringups declaring it: the bare id names neither.
        record(&p, "other_bringup:zephyr", &s).unwrap();
        assert!(locate_resolved(&p, "zephyr").is_err());
    }

    /// Phase-530 review I3 (Ruling R33) -- `nros locate configured` also says
    /// whether the stamp is CURRENT, so a cmake road whose identity outlived
    /// the `nros build` that passed it (an edit to `CMakeLists.txt`, then
    /// `cmake --build`) never seeds from a configure the edit made stale.
    #[test]
    fn locate_reports_whether_the_stamp_is_current() {
        let p = tmp("locate-currency");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(p.join("CMakeLists.txt"), "project(x)\n").unwrap();
        let s = Stamp {
            launch_resolve: current_launch_resolver(),
            ..stamp_for(&p)
        };
        record(&p, "zephyr_zenoh", &s).unwrap();
        assert_eq!(
            locate_currency(&p, "zephyr_zenoh").unwrap(),
            Currency::Current
        );
        std::fs::write(
            p.join("CMakeLists.txt"),
            "project(x)\nfind_package(std_msgs)\n",
        )
        .unwrap();
        assert!(matches!(
            locate_currency(&p, "zephyr_zenoh").unwrap(),
            Currency::Stale(why) if why.contains("inputs changed")
        ));
    }

    /// phase-530 W5 (Ruling R38) -- the stamp records the input FILES its
    /// digest covered, and `nros locate configured` hands them (absolute) to
    /// the hooked host, which makes each a configure dependency: an edit to a
    /// launch file the digest read re-runs the host configure, whose hook
    /// re-runs `nros configure`. A file the digest does not read is not one.
    #[test]
    fn the_stamp_records_the_files_it_digested() {
        let p = tmp("stamp-inputs");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::create_dir_all(p.join("launch")).unwrap();
        std::fs::write(p.join("launch").join("talk.launch.xml"), "<launch/>\n").unwrap();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("src").join("main.c"), "int main(void){}\n").unwrap();
        let stamp = stamp_now(&p, &OutputFlags::defaults()).unwrap();
        assert_eq!(
            stamp.inputs,
            vec![
                PathBuf::from("launch/talk.launch.xml"),
                PathBuf::from("system.toml")
            ]
        );
        record(&p, "img", &stamp).unwrap();
        assert_eq!(
            locate_inputs(&p, "img").unwrap(),
            vec![
                p.join("launch").join("talk.launch.xml"),
                p.join("system.toml")
            ]
        );
    }

    /// phase-530 W4 -- the raw recorder document a census take leaves beside
    /// the census is not a census, so it never makes a stamp stale.
    #[test]
    fn the_raw_recorder_document_is_not_a_census() {
        let p = tmp("recorded-census");
        // A leaf: `leaf.census.json` is a leaf's census (issue 2503).
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(p.join("Cargo.toml"), "[package]\nname = \"leaf\"\n").unwrap();
        let dir = p.join("build").join(CENSUS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("leaf.census.json"), "{}").unwrap();
        std::fs::write(dir.join("leaf.census.recorded.json"), "{}").unwrap();
        assert_eq!(recorded_censuses(&p), vec![dir.join("leaf.census.json")]);
    }

    #[test]
    fn digest_moves_on_an_included_fragment_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::create_dir_all(p.join("src/b")).unwrap();
        std::fs::create_dir_all(p.join("shared")).unwrap();
        std::fs::write(
            p.join("shared/defaults.toml"),
            "[system]\nrmw = \"zenoh\"\n",
        )
        .unwrap();
        std::fs::write(
            p.join("src/b/system.toml"),
            "include = [\"../../shared/defaults.toml\"]\n[system]\nname = \"b\"\n",
        )
        .unwrap();
        assert!(input_files(p).contains(&PathBuf::from("shared/defaults.toml")));
        let a = input_digest(p).unwrap();
        std::fs::write(p.join("shared/defaults.toml"), "[system]\nrmw = \"xrce\"\n").unwrap();
        assert_ne!(
            a,
            input_digest(p).unwrap(),
            "a fragment edit must move the digest"
        );
    }

    #[test]
    fn digest_moves_on_system_toml_edit() {
        let p = tmp("digest-moves");
        std::fs::write(p.join("system.toml"), "[system]\nname = \"a\"\n").unwrap();
        let before = input_digest(&p).unwrap();
        assert!(before.starts_with("sha256:"));
        std::fs::write(p.join("system.toml"), "[system]\nname = \"b\"\n").unwrap();
        assert_ne!(before, input_digest(&p).unwrap());
    }

    #[test]
    fn digest_sees_launch_files_and_ignores_other_xml() {
        let p = tmp("digest-launch");
        std::fs::create_dir_all(p.join("launch")).unwrap();
        std::fs::write(p.join("launch/a.launch.xml"), "<launch/>").unwrap();
        std::fs::write(p.join("notes.xml"), "<x/>").unwrap();
        let before = input_digest(&p).unwrap();
        std::fs::write(p.join("notes.xml"), "<y/>").unwrap();
        assert_eq!(before, input_digest(&p).unwrap());
        std::fs::write(p.join("launch/a.launch.xml"), "<launch a='1'/>").unwrap();
        assert_ne!(before, input_digest(&p).unwrap());
    }

    #[test]
    fn digest_ignores_build_and_generated() {
        let p = tmp("digest-ignores");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let before = input_digest(&p).unwrap();
        for dir in ["build", "generated", "target", "nested/generated"] {
            std::fs::create_dir_all(p.join(dir)).unwrap();
            std::fs::write(p.join(dir).join("package.xml"), "<package/>").unwrap();
            std::fs::write(p.join(dir).join("a.msg"), "int32 x\n").unwrap();
        }
        // What package discovery prunes: colcon's install and log trees, a
        // vendored tree, and another workspace.
        for dir in ["install", "log", "third-party", "other_ws"] {
            std::fs::create_dir_all(p.join(dir)).unwrap();
            std::fs::write(p.join(dir).join("package.xml"), "<package/>").unwrap();
        }
        std::fs::write(
            p.join("other_ws")
                .join(nros_pkg_index::COLCON_WORKSPACE_MARKER),
            "",
        )
        .unwrap();
        assert_eq!(before, input_digest(&p).unwrap());
    }

    #[test]
    fn digest_sees_into_a_cloned_package() {
        // `vcs import` clones each package into the workspace: a `.git`
        // beside its package.xml. Discovery reads it, so its inputs count.
        let p = tmp("digest-clone");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::create_dir_all(p.join("src/a_msgs/.git")).unwrap();
        std::fs::create_dir_all(p.join("src/a_msgs/msg")).unwrap();
        std::fs::write(p.join("src/a_msgs/package.xml"), "<package>a</package>\n").unwrap();
        std::fs::write(p.join("src/a_msgs/msg/A.msg"), "int32 x\n").unwrap();
        let before = input_digest(&p).unwrap();
        std::fs::write(p.join("src/a_msgs/COLCON_IGNORE"), "").unwrap();
        let ignored = input_digest(&p).unwrap();
        assert_ne!(
            before, ignored,
            "a marker added to a cloned package is an input"
        );
        // While ignored, the package is pruned as discovery prunes it, so an
        // edit inside it is not an input.
        std::fs::write(p.join("src/a_msgs/msg/A.msg"), "int32 y\n").unwrap();
        assert_eq!(
            ignored,
            input_digest(&p).unwrap(),
            "an ignored package is not read"
        );
        std::fs::remove_file(p.join("src/a_msgs/COLCON_IGNORE")).unwrap();
        let back = input_digest(&p).unwrap();
        assert_ne!(ignored, back, "removing the marker is an input");
        std::fs::write(p.join("src/a_msgs/msg/A.msg"), "int32 z\n").unwrap();
        assert_ne!(
            back,
            input_digest(&p).unwrap(),
            "an interface in a cloned package is an input"
        );
    }

    /// Ruling R6: what a configure records is what [`is_current`] compares
    /// against, so a stamp written now reads `Current` through the REAL
    /// lookup (not an injected resolver).
    #[test]
    fn stamp_now_reads_current_through_the_real_lookup() {
        let p = tmp("stamp-now");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let stamp = stamp_now(&p, &OutputFlags::defaults()).unwrap();
        assert_eq!(stamp.launch_resolve, current_launch_resolver());
        record(&p, "img", &stamp).unwrap();
        assert_eq!(
            is_current(&p, "img", false, &OutputFlags::defaults()).unwrap(),
            Currency::Current
        );
    }

    /// #7190 — a stamp whose inputs moved while its configure ran reads
    /// stale with the reason, though its digest is the inputs' current one;
    /// one whose inputs held is current.
    #[test]
    fn a_stamp_whose_inputs_moved_during_its_run_reads_stale() {
        let p = tmp("moved-during-run");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let flags = OutputFlags::defaults();
        let at_start = inputs_at_start(&p, &flags).unwrap();
        let (held, moved) = stamp_now(&p, &flags)
            .unwrap()
            .unless_inputs_moved(&at_start);
        assert!(!moved);
        record(&p, "img", &held).unwrap();
        assert_eq!(
            is_current(&p, "img", false, &flags).unwrap(),
            Currency::Current
        );

        let at_start = inputs_at_start(&p, &flags).unwrap();
        std::fs::write(p.join("CMakeLists.txt"), "# edited mid-run\n").unwrap();
        let (stamp, moved) = stamp_now(&p, &flags)
            .unwrap()
            .unless_inputs_moved(&at_start);
        assert!(moved);
        record(&p, "img", &stamp).unwrap();
        let Currency::Stale(why) = is_current(&p, "img", false, &flags).unwrap() else {
            panic!("an edit the configure never read reads current");
        };
        assert!(why.contains("changed while the configure"), "{why}");
    }

    /// The gate's `cargo test` runs configures of DIFFERENT projects on
    /// threads of ONE process, and configure exports the per-project
    /// `NROS_INTERFACE_SEARCH_PATH` (Ruling R12) into that shared
    /// environment. A stamp that read the variable back took whichever
    /// project was configured last, so the next configure of this one found
    /// "inputs changed" with nothing edited. The stamp's writer and reader
    /// derive it from the project, so the process value is no input at all.
    #[test]
    fn second_configure_is_a_no_op_without_exported_search_path() {
        const VAR: &str = "NROS_INTERFACE_SEARCH_PATH";
        let p = tmp("stamp-search-path");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let previous = std::env::var_os(VAR);
        // Capture the user's value (the process's, before any write) FIRST,
        // the way a configure process captures it before it exports.
        let _ = crate::cmd::configure::user_interface_search_path();
        // The process value is no stamp input at all (Ruling R45): writing it
        // between the record and the check must change nothing.
        let set = |v: Option<&std::ffi::OsStr>| crate::cmd::configure::set_env(VAR, v);
        // Another project's configure exported its path while this one's
        // stamp was written...
        set(Some(std::ffi::OsStr::new("/another/project/src")));
        let stamp = stamp_now(&p, &OutputFlags::defaults()).unwrap();
        record(&p, "img", &stamp).unwrap();
        // ...and a third project's by the time the next configure checked.
        set(Some(std::ffi::OsStr::new("/a/third/project/src")));
        let now = is_current(&p, "img", false, &OutputFlags::defaults()).unwrap();
        set(previous.as_deref());
        assert_eq!(now, Currency::Current);
    }

    /// RFC-0120 D2 (Ruling R32): an IDE-launched host configure has no
    /// sourced ROS shell. `AMENT_PREFIX_PATH` is a digest input, so before
    /// this its absence made every such run Stale; it now compares as the
    /// value the stamp recorded. A DIFFERENT set value still stales.
    #[test]
    fn stamp_is_current_with_ament_unset_in_the_env() {
        let p = tmp("stamp-ament-unset");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = |ament: Option<&str>| -> Vec<(String, Option<String>)> {
            ENV_INPUTS
                .iter()
                .map(|v| {
                    let val = (*v == AMENT_VAR)
                        .then(|| ament.map(str::to_string))
                        .flatten();
                    ((*v).to_string(), val)
                })
                .collect()
        };
        let flags = OutputFlags::defaults();
        let resolver = Path::new("/recorded/nros-launch-resolve");
        let stamp = Stamp {
            format: STAMP_FORMAT,
            digest: input_digest_with(&p, &env(Some("/opt/ros/humble")), &flags).unwrap(),
            codegen_version: codegen_version(),
            ament_prefix: Some("/opt/ros/humble".into()),
            launch_resolve: Some(resolver.to_path_buf()),
            resolver_pin: Some(resolver_pin()),
            cli_planning: Some(cli_planning()),
            skipped: None,
            coordinate: None,
            covers: Vec::new(),
            resolved_dir: None,
            inputs: Vec::new(),
            censuses: Default::default(),
            external: Default::default(),
            scanned: Default::default(),
            base_paths: Vec::new(),
            generated: Vec::new(),
        };
        record(&p, "img", &stamp).unwrap();
        let at = |ament: Option<&str>, resolver: Option<&Path>| {
            currency(
                &p,
                "img",
                false,
                &env(ament),
                &flags,
                resolver,
                &nothing_moved,
                &still_refuses,
            )
            .unwrap()
        };
        // No sourced shell: neither the prefix nor a resolver is found.
        assert_eq!(at(None, None), Currency::Current);
        assert_eq!(
            at(Some("/opt/ros/humble"), Some(resolver)),
            Currency::Current
        );
        assert!(matches!(
            at(Some("/opt/ros/jazzy"), Some(resolver)),
            Currency::Stale(why) if why.contains("inputs changed")
        ));
    }

    /// Ruling R9: an image's own stamp is not enough on a leaf whose shared
    /// output another image wrote last.
    #[test]
    fn leaf_output_held_by_another_image_is_stale() {
        let p = tmp("leaf-selection");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        // A leaf: the `system.toml` sits beside a package manifest.
        std::fs::write(p.join("Cargo.toml"), "[package]\nname = \"leaf\"\n").unwrap();
        record(&p, "linux", &stamp_for(&p)).unwrap();
        record(&p, "linux_xrce", &stamp_for(&p)).unwrap();
        record_leaf_selection(&p, "linux_xrce").unwrap();
        match is_current_with(&p, "linux", &real_env(), None).unwrap() {
            Currency::Stale(why) => assert!(why.contains("`linux_xrce`"), "{why}"),
            Currency::Current => panic!("`linux` read current over `linux_xrce`'s output"),
        }
        assert_eq!(
            is_current_with(&p, "linux_xrce", &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    /// Issue 2480: a project that is no longer a leaf (migrated to a
    /// workspace: no `system.toml` beside a package manifest) keeps the
    /// marker its last leaf configure wrote. Nothing on the workspace road
    /// writes it, so it must not be read there.
    #[test]
    fn a_migrated_leafs_old_selection_marker_is_not_read() {
        let p = tmp("migrated-leaf-selection");
        std::fs::create_dir_all(p.join("src/demo_bringup")).unwrap();
        std::fs::write(p.join("src/demo_bringup/system.toml"), "[system]\n").unwrap();
        record(&p, "demo_bringup:zephyr_xrce", &stamp_for(&p)).unwrap();
        record_leaf_selection(&p, "zephyr_zenoh").unwrap();
        assert_eq!(
            is_current_with(&p, "demo_bringup:zephyr_xrce", &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    /// Issue 2503 — a leaf that became a workspace keeps the stamp its last
    /// leaf configure wrote under the BARE image id. `nros locate
    /// configured --image <id>` (what the hooked host asks) must answer from
    /// the workspace's `<bringup>:<id>` stamp, not from that one. The layout
    /// is the one measured: the bare stamp describes the old inputs, so
    /// reading it called a just-configured image stale.
    #[test]
    fn a_migrated_leafs_bare_stamp_is_not_the_images_stamp() {
        let p = tmp("migrated-leaf-stamp");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(p.join("Cargo.toml"), "[package]\nname = \"leaf\"\n").unwrap();
        record(&p, "zephyr_cyclonedds", &stamp_for(&p)).unwrap();
        // The migration: no package manifest beside `system.toml` any more.
        std::fs::remove_file(p.join("Cargo.toml")).unwrap();
        std::fs::remove_file(p.join("system.toml")).unwrap();
        std::fs::create_dir_all(p.join("src/demo_bringup")).unwrap();
        std::fs::write(p.join("src/demo_bringup/system.toml"), "[system]\n").unwrap();
        // Before the workspace configure the leaf's stamp is all there is,
        // and it reads stale: its inputs are the leaf's.
        assert!(matches!(
            locate_currency(&p, "zephyr_cyclonedds").unwrap(),
            Currency::Stale(_)
        ));
        record(&p, "demo_bringup:zephyr_cyclonedds", &stamp_for(&p)).unwrap();
        assert_eq!(
            stamp_key_for(&p, "zephyr_cyclonedds").unwrap(),
            "demo_bringup:zephyr_cyclonedds"
        );
        // The same currency question every test here asks, of the key the
        // locate road now resolves (`locate_currency` asks it against the
        // live host's resolver, which a synthetic stamp does not record).
        let key = stamp_key_for(&p, "zephyr_cyclonedds").unwrap();
        assert_eq!(
            is_current_with(&p, &key, &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    /// Issue 2503 — the leaf's `leaf.census.json` left in a project that is
    /// a workspace now is not one of the workspace's censuses, so it is no
    /// digest input and its digest is not recorded.
    #[test]
    fn a_migrated_leafs_census_is_not_read() {
        let p = tmp("migrated-leaf-census");
        std::fs::create_dir_all(p.join("src/demo_bringup")).unwrap();
        std::fs::write(p.join("src/demo_bringup/system.toml"), "[system]\n").unwrap();
        let dir = p.join("build").join(CENSUS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("leaf.census.json"), "{}").unwrap();
        assert_eq!(recorded_censuses(&p), Vec::<PathBuf>::new());
        record(&p, "demo_bringup:img", &stamp_for(&p)).unwrap();
        std::fs::write(dir.join("leaf.census.json"), "{\"entities\": [1]}").unwrap();
        assert_eq!(
            is_current_with(&p, "demo_bringup:img", &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    /// Issue 2980 -- a census is an input of its own bringup's images
    /// only. A stale census of another bringup (the island's FVP CAN test,
    /// beside its S32Z image) left the S32Z image's stamp stale, so its host
    /// configure read no seed and stopped at the promise check.
    #[test]
    fn another_bringups_stale_census_leaves_this_image_current() {
        let p = tmp("census-other-bringup");
        for b in ["s32z_bringup", "can_output_test_bringup"] {
            std::fs::create_dir_all(p.join("src").join(b)).unwrap();
            std::fs::write(p.join("src").join(b).join("system.toml"), "[system]\n").unwrap();
        }
        record(&p, "s32z_bringup:s32z270-rtu0", &stamp_for(&p)).unwrap();
        // `{}` records no recorder schema, so `census_freshness` calls it stale.
        let theirs = [
            p.join("build/nros/models/can_output_test_bringup/fvp.census.json"),
            p.join("build")
                .join(CENSUS_DIR)
                .join("owned/can_output_test_bringup/fvp-aemv8r-smp.census.json"),
        ];
        for c in &theirs {
            std::fs::create_dir_all(c.parent().unwrap()).unwrap();
            std::fs::write(c, "{}").unwrap();
            assert!(matches!(
                crate::cmd::entity_census::census_freshness(c, &p),
                Freshness::Stale(_)
            ));
        }
        assert_eq!(
            is_current_with(&p, "s32z_bringup:s32z270-rtu0", &real_env(), None).unwrap(),
            Currency::Current
        );
        // The FVP image itself still sees its own stale census.
        record(&p, "can_output_test_bringup:fvp-aemv8r-smp", &stamp_for(&p)).unwrap();
        match is_current_with(
            &p,
            "can_output_test_bringup:fvp-aemv8r-smp",
            &real_env(),
            None,
        )
        .unwrap()
        {
            Currency::Stale(why) => assert!(why.contains("can_output_test_bringup"), "{why}"),
            other => panic!("the FVP image's own census is stale: {other:?}"),
        }
    }

    /// Issue 2980 -- the image's OWN stale census, a model's or an owned
    /// entry's, still makes its stamp stale.
    #[test]
    fn this_bringups_stale_census_makes_the_image_stale() {
        for own in [
            "build/nros/models/s32z_bringup/s32z.census.json",
            "build/nros/census/owned/s32z_bringup/s32z270-rtu0.census.json",
        ] {
            let p = tmp("census-own-bringup");
            std::fs::create_dir_all(p.join("src/s32z_bringup")).unwrap();
            std::fs::write(p.join("src/s32z_bringup/system.toml"), "[system]\n").unwrap();
            record(&p, "s32z_bringup:s32z270-rtu0", &stamp_for(&p)).unwrap();
            let c = p.join(own);
            std::fs::create_dir_all(c.parent().unwrap()).unwrap();
            std::fs::write(&c, "{}").unwrap();
            assert!(
                matches!(
                    is_current_with(&p, "s32z_bringup:s32z270-rtu0", &real_env(), None).unwrap(),
                    Currency::Stale(_)
                ),
                "{own}"
            );
        }
    }

    /// Issue 2980 -- the recorded-digest comparison is scoped the same way:
    /// another bringup's census that the stamp recorded and that is gone now
    /// moves nothing this image read.
    #[test]
    fn another_bringups_census_digest_is_not_compared() {
        let p = tmp("census-digest-other-bringup");
        for b in ["s32z_bringup", "can_output_test_bringup"] {
            std::fs::create_dir_all(p.join("src").join(b)).unwrap();
            std::fs::write(p.join("src").join(b).join("system.toml"), "[system]\n").unwrap();
        }
        let theirs = p.join("build/nros/models/can_output_test_bringup/fvp.census.json");
        std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        std::fs::write(&theirs, "{}").unwrap();
        let stamp = stamp_for(&p);
        assert_eq!(stamp.censuses.len(), 1, "{:?}", stamp.censuses);
        record(&p, "s32z_bringup:s32z270-rtu0", &stamp).unwrap();
        std::fs::remove_file(&theirs).unwrap();
        assert_eq!(
            is_current_with(&p, "s32z_bringup:s32z270-rtu0", &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    /// Issue 2980 -- the same class, one field over: a refused resolve
    /// of another bringup leaves this image current, and its own does not.
    #[test]
    fn another_bringups_refused_model_leaves_this_image_current() {
        let p = tmp("refused-other-bringup");
        for b in ["s32z_bringup", "can_output_test_bringup"] {
            std::fs::create_dir_all(p.join("src").join(b)).unwrap();
            std::fs::write(p.join("src").join(b).join("system.toml"), "[system]\n").unwrap();
        }
        let ext = crate::model_gate::MARKER_EXT.trim_start_matches('.');
        let models = p.join("build/nros/models");
        record(&p, "s32z_bringup:s32z270-rtu0", &stamp_for(&p)).unwrap();
        let theirs = models.join(format!("can_output_test_bringup/system_model.{ext}"));
        std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        std::fs::write(&theirs, "refused\n").unwrap();
        assert_eq!(
            is_current_with(&p, "s32z_bringup:s32z270-rtu0", &real_env(), None).unwrap(),
            Currency::Current
        );
        let own = models.join(format!("s32z_bringup/system_model.{ext}"));
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "refused\n").unwrap();
        match is_current_with(&p, "s32z_bringup:s32z270-rtu0", &real_env(), None).unwrap() {
            Currency::Stale(why) => assert!(why.contains("s32z_bringup"), "{why}"),
            other => panic!("its own refused resolve makes the image stale: {other:?}"),
        }
        // Under a `--model-dir` too, and a project-wide key reads them all.
        let elsewhere = tmp("refused-other-bringup-model-dir");
        let m = elsewhere.join(format!("can_output_test_bringup/system_model.{ext}"));
        assert!(!marker_in_scope(
            &p,
            Some(&elsewhere),
            "s32z_bringup:img",
            &m
        ));
        assert!(marker_in_scope(
            &p,
            Some(&elsewhere),
            "can_output_test_bringup:img",
            &m
        ));
        assert!(marker_in_scope(&p, Some(&elsewhere), PROJECT_KEY, &m));
    }

    #[test]
    fn a_census_is_attributed_to_the_bringup_its_path_names() {
        let p = Path::new("/w");
        let at = |rel: &str| census_bringup(p, &p.join(rel));
        assert_eq!(
            at("build/nros/models/b/m.census.json").as_deref(),
            Some("b")
        );
        assert_eq!(
            at("build/nros/census/owned/b/img.census.json").as_deref(),
            Some("b")
        );
        assert_eq!(
            at("build/nros/census/owned/b/img/exe.census.json").as_deref(),
            Some("b")
        );
        assert_eq!(at("build/nros/census/talker.json"), None);
        assert_eq!(at("build/nros/models/m.census.json"), None);
        assert_eq!(key_bringup("b:img"), Some("b"));
        assert_eq!(key_bringup("@b:posix-zenoh-linux"), Some("b"));
        assert_eq!(key_bringup("img"), None);
        assert_eq!(key_bringup(PROJECT_KEY), None);
        // A census naming no bringup stays in every image's scope.
        assert!(census_in_scope(
            p,
            "b:img",
            &p.join("build/nros/census/talker.json")
        ));
        assert!(!census_in_scope(
            p,
            "b:img",
            &p.join("build/nros/models/c/m.census.json")
        ));
        assert!(census_in_scope(
            p,
            "img",
            &p.join("build/nros/models/c/m.census.json")
        ));
    }

    /// #6346 — `nros.toml` is an input: a `[workspace.overrides]` edit, which
    /// moves no other input, stales the digest.
    #[test]
    fn digest_moves_on_a_workspace_nros_toml_edit() {
        let p = tmp("digest-nros-toml");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(
            p.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        )
        .unwrap();
        let before = input_digest(&p).unwrap();
        std::fs::write(
            p.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n[workspace.overrides]\nfoo = \"extra/foo\"\n",
        )
        .unwrap();
        assert_ne!(before, input_digest(&p).unwrap());
    }

    /// #6346 — a discovery marker decides whether a package is discovered, so
    /// adding or removing one stales the digest, each of the four spellings.
    #[test]
    fn digest_moves_when_a_discovery_marker_appears() {
        for marker in [
            "COLCON_IGNORE",
            "AMENT_IGNORE",
            "NROS_IGNORE",
            ".nros-ignore",
        ] {
            let p = tmp(&format!("digest-marker-{}", marker.trim_start_matches('.')));
            std::fs::create_dir_all(p.join("src/pkg")).unwrap();
            std::fs::write(p.join("src/pkg/package.xml"), "<package/>\n").unwrap();
            let before = input_digest(&p).unwrap();
            std::fs::write(p.join("src/pkg").join(marker), "").unwrap();
            let marked = input_digest(&p).unwrap();
            assert_ne!(before, marked, "{marker}");
            std::fs::remove_file(p.join("src/pkg").join(marker)).unwrap();
            assert_eq!(before, input_digest(&p).unwrap(), "{marker}");
        }
    }

    /// #6346 — a `package_paths` root OUTSIDE the project is beyond the
    /// project walk, so the source-root composition records it as a search:
    /// a package added there later, or an edit to one, stales the stamp.
    #[test]
    fn a_package_root_outside_the_project_is_a_stamp_input() {
        let p = tmp("outside-root");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let vendor = tmp("outside-root-vendor");
        std::fs::create_dir_all(vendor.join("a_pkg")).unwrap();
        std::fs::write(vendor.join("a_pkg/package.xml"), "<package>a</package>\n").unwrap();
        std::fs::write(
            p.join("nros.toml"),
            format!("[workspace]\npackage_paths = [\"{}\"]\n", vendor.display()),
        )
        .unwrap();
        begin_external_reads();
        crate::cmd::ws::source_roots(&p, &[]).unwrap();
        let mut stamp = stamp_for(&p);
        stamp.external = external_reads(&p);
        assert_eq!(
            locate_listings_of(&stamp),
            [Search::Packages.key(&vendor)],
            "the outside root is recorded as a search: {:?}",
            stamp.external
        );
        record(&p, "img", &stamp).unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current
        ));
        // A package added under the outside root.
        std::fs::create_dir_all(vendor.join("b_pkg")).unwrap();
        std::fs::write(vendor.join("b_pkg/package.xml"), "<package>b</package>\n").unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Stale(_)
        ));
        std::fs::remove_dir_all(vendor.join("b_pkg")).unwrap();
        // An edit to a package there.
        std::fs::write(vendor.join("a_pkg/package.xml"), "<package>a2</package>\n").unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Stale(_)
        ));
    }

    #[test]
    fn a_marker_inside_a_cloned_package_under_an_outside_root_is_seen() {
        // `vcs import` clones each package: its directory holds a `.git`.
        let p = tmp("outside-clone");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let vendor = tmp("outside-clone-vendor");
        std::fs::create_dir_all(vendor.join("a_msgs/.git")).unwrap();
        std::fs::write(vendor.join("a_msgs/package.xml"), "<package>a</package>\n").unwrap();
        std::fs::create_dir_all(vendor.join("a_msgs/msg")).unwrap();
        std::fs::write(vendor.join("a_msgs/msg/A.msg"), "int32 x\n").unwrap();
        std::fs::write(
            p.join("nros.toml"),
            format!("[workspace]\npackage_paths = [\"{}\"]\n", vendor.display()),
        )
        .unwrap();
        begin_external_reads();
        crate::cmd::ws::source_roots(&p, &[]).unwrap();
        let mut stamp = stamp_for(&p);
        stamp.external = external_reads(&p);
        record(&p, "img", &stamp).unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current
        ));
        std::fs::write(vendor.join("a_msgs/COLCON_IGNORE"), "").unwrap();
        assert!(
            matches!(
                is_current_with(&p, "img", &real_env(), None).unwrap(),
                Currency::Stale(_)
            ),
            "a COLCON_IGNORE inside a cloned package must reconfigure"
        );
        std::fs::remove_file(vendor.join("a_msgs/COLCON_IGNORE")).unwrap();
        std::fs::write(vendor.join("a_msgs/msg/A.msg"), "int32 y\n").unwrap();
        assert!(
            matches!(
                is_current_with(&p, "img", &real_env(), None).unwrap(),
                Currency::Stale(_)
            ),
            "an interface edit inside a cloned package must reconfigure"
        );
    }

    #[test]
    fn a_deleted_generated_tree_of_a_cpp_package_is_stale() {
        // L4's shape (#6400): a C/C++ package's `generated/<pkg>`, which no
        // cargo member path-depends on, so only the recorded outputs see it.
        let p = tmp("generated-gone");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::create_dir_all(p.join("generated/tier4_v2x_msgs/include")).unwrap();
        std::fs::create_dir_all(p.join("generated/tier4_hmi_msgs/include")).unwrap();
        let stamp = stamp_for(&p);
        assert_eq!(
            stamp.generated,
            [
                PathBuf::from("generated/tier4_hmi_msgs"),
                PathBuf::from("generated/tier4_v2x_msgs")
            ],
            "each generated tree is recorded"
        );
        record(&p, "img", &stamp).unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current
        ));
        std::fs::remove_dir_all(p.join("generated/tier4_v2x_msgs")).unwrap();
        match is_current_with(&p, "img", &real_env(), None).unwrap() {
            Currency::Stale(why) => assert!(
                why.contains("generated/tier4_v2x_msgs"),
                "the reason names the missing tree: {why}"
            ),
            other => panic!("a deleted generated tree must be stale, got {other:?}"),
        }
    }

    fn locate_listings_of(stamp: &Stamp) -> Vec<PathBuf> {
        stamp
            .external
            .iter()
            .filter(|(_, d)| d.starts_with(LISTING_PREFIX))
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// Issue 2957: a file only a search read (every descriptor a board
    /// catalog loads) is a stamp input, so it still stales the stamp, but it
    /// is handed to the host as a file dependency only once the configure
    /// resolves against it; a direct read is always handed over, and the
    /// search's listing is handed over as a listing, never as a file.
    #[test]
    fn a_scanned_file_is_a_host_input_only_once_resolved() {
        let p = tmp("scanned-read");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let boards = tmp("scanned-read-boards");
        for b in ["own", "other"] {
            std::fs::create_dir_all(boards.join(b)).unwrap();
            std::fs::write(boards.join(b).join("nros-board.toml"), b).unwrap();
        }
        let knobs = boards.join("pkg-nros-knobs.toml");
        std::fs::write(&knobs, "owner = \"x\"\n").unwrap();
        begin_external_reads();
        record_search(&boards, Search::Boards);
        read_scanned(&boards.join("own/nros-board.toml")).unwrap();
        read_scanned(&boards.join("other/nros-board.toml")).unwrap();
        read_external(&knobs).unwrap();
        // The catalog resolved `own`, by the path relative to its root.
        mark_resolved("own/nros-board.toml");
        let mut stamp = stamp_for(&p);
        stamp.external = external_reads(&p);
        stamp.scanned = external_scanned(&p);
        let own = std::fs::canonicalize(boards.join("own/nros-board.toml")).unwrap();
        let other = std::fs::canonicalize(boards.join("other/nros-board.toml")).unwrap();
        assert!(stamp.external.contains_key(&other), "still a stamp input");
        assert_eq!(stamp.scanned, [other.clone()].into_iter().collect());
        record(&p, "img", &stamp).unwrap();
        let inputs = locate_inputs(&p, "img").unwrap();
        assert!(inputs.contains(&own), "{inputs:?}");
        assert!(
            inputs.contains(&std::fs::canonicalize(&knobs).unwrap()),
            "{inputs:?}"
        );
        assert!(!inputs.contains(&other), "{inputs:?}");
        assert!(
            !inputs.iter().any(|i| i.to_string_lossy().contains("**")),
            "a listing is not a file: {inputs:?}"
        );
        let listings = locate_listings(&p, "img").unwrap();
        assert_eq!(listings, [Search::Boards.key(&boards)]);
        // An edit to the scanned descriptor still makes the stamp stale.
        std::fs::write(boards.join("other/nros-board.toml"), "other2").unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Stale(_)
        ));
        // A read for content after a scan promotes the file.
        begin_external_reads();
        read_scanned(&boards.join("other/nros-board.toml")).unwrap();
        read_external(&boards.join("other/nros-board.toml")).unwrap();
        assert!(external_scanned(&p).is_empty());
    }

    /// Issue 2478: a file outside the project that configure read (a board
    /// crate's `Cargo.toml`) is a stamp input. Editing its `[features]`, or
    /// deleting it, makes the stamp stale; a read inside the project is left
    /// to the project digest.
    #[test]
    fn an_external_read_is_a_stamp_input() {
        let p = tmp("external-read");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let board = tmp("external-read-board");
        let manifest = board.join("Cargo.toml");
        std::fs::write(&manifest, "[features]\ndefault = []\n").unwrap();
        begin_external_reads();
        // The read the configure path makes, through the one spelling.
        assert!(!crate::orchestration::facade::crate_declares_feature(
            &board, "c-libc"
        ));
        let inner = p.join("system.toml");
        read_external(&inner).unwrap();
        let mut stamp = stamp_for(&p);
        stamp.external = external_reads(&p);
        let key = std::fs::canonicalize(&manifest).unwrap();
        assert!(stamp.external.contains_key(&key), "{:?}", stamp.external);
        let inner_key = std::fs::canonicalize(&inner).unwrap();
        assert!(
            !stamp.external.contains_key(&inner_key),
            "{:?}",
            stamp.external
        );
        record(&p, "img", &stamp).unwrap();
        assert_eq!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current
        );
        std::fs::write(&manifest, "[features]\ndefault = []\nc-libc = []\n").unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Stale(why) if why.contains("outside the project") && why.contains("changed")
        ));
        std::fs::remove_file(&manifest).unwrap();
        assert!(matches!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Stale(why) if why.contains("is gone")
        ));
    }

    /// The shared tail of the issue 2485 tests: a stamp recorded after the
    /// reads is current, goes stale when `input` changes, and again when it
    /// is gone.
    fn assert_external_input(p: &Path, input: &Path, edit: &str) {
        let mut stamp = stamp_for(p);
        stamp.external = external_reads(p);
        let key = std::fs::canonicalize(input).unwrap();
        assert!(stamp.external.contains_key(&key), "{:?}", stamp.external);
        record(p, "img", &stamp).unwrap();
        assert_eq!(
            is_current_with(p, "img", &real_env(), None).unwrap(),
            Currency::Current
        );
        let mut text = std::fs::read_to_string(input).unwrap();
        text.push_str(edit);
        std::fs::write(input, text).unwrap();
        // Issue 2603 -- say what came back: this failed once in a full gate.
        let got = is_current_with(p, "img", &real_env(), None).unwrap();
        assert!(
            matches!(
                &got,
                Currency::Stale(why) if why.contains("outside the project") && why.contains("changed")
            ),
            "{got:?}"
        );
        std::fs::remove_file(input).unwrap();
        assert!(matches!(
            is_current_with(p, "img", &real_env(), None).unwrap(),
            Currency::Stale(why) if why.contains("is gone")
        ));
    }

    /// Issue 2485 — the SDK index a configure loads (toolchain pins,
    /// preflight skips) is a stamp input: editing it after the configure
    /// makes the stamp stale.
    #[test]
    fn the_sdk_index_is_a_stamp_input() {
        let p = tmp("external-index");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let sdk = tmp("external-index-root");
        let index = sdk.join("nros-sdk-index.toml");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        std::fs::copy(repo.join("nros-sdk-index.toml"), &index).unwrap();
        begin_external_reads();
        crate::orchestration::sdk_index::SdkIndex::load(&index).expect("the checkout's index");
        assert_external_input(&p, &index, "\n# edited\n");
    }

    /// Issue 2485 — a platform's `nros-platform.toml`, read when a board
    /// names a platform outside the built-in set, is a stamp input.
    #[test]
    fn a_platform_descriptor_is_a_stamp_input() {
        let p = tmp("external-platform");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let root = tmp("external-platform-root");
        let pkg = root.join("acme");
        std::fs::create_dir_all(&pkg).unwrap();
        let descriptor = pkg.join(nros_board_build::platform_config::PLATFORM_CONFIG_FILENAME);
        std::fs::write(&descriptor, "names = [\"acme\"]\n").unwrap();
        begin_external_reads();
        // The read the board catalog makes; the answer does not matter here.
        let _ = crate::orchestration::board_descriptor::PlatformFamilies::new(vec![root])
            .resolve("acme");
        assert_external_input(&p, &descriptor, "\n# edited\n");
    }

    /// Issue 2498 — the shared tail: a stamp recorded after the searches is
    /// current, and goes stale once `add` puts a descriptor where a search
    /// now finds it.
    fn assert_search_input(p: &Path, add: impl FnOnce()) {
        let mut stamp = stamp_for(p);
        stamp.external = external_reads(p);
        assert!(
            stamp
                .external
                .values()
                .any(|d| d.starts_with(LISTING_PREFIX)),
            "no search recorded: {:?}",
            stamp.external
        );
        record(p, "img", &stamp).unwrap();
        assert_eq!(
            is_current_with(p, "img", &real_env(), None).unwrap(),
            Currency::Current
        );
        add();
        let got = is_current_with(p, "img", &real_env(), None).unwrap();
        assert!(
            matches!(&got, Currency::Stale(why) if why.contains("added or removed")),
            "{got:?}"
        );
    }

    /// Issue 2498 — a platform descriptor ADDED to an earlier search root
    /// shadows the one configure resolved against, so it stales the stamp
    /// although no file configure read has changed. The earlier root does not
    /// exist at configure time, which is the common case for a porter's
    /// `$NROS_PLATFORMS_DIR`.
    #[test]
    fn a_platform_descriptor_added_to_a_searched_root_stales_the_stamp() {
        let p = tmp("search-platform");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let early = tmp("search-platform-early").join("not-yet");
        let late = tmp("search-platform-late");
        std::fs::create_dir_all(late.join("acme")).unwrap();
        std::fs::write(late.join("acme/nros-platform.toml"), "names = [\"acme\"]\n").unwrap();
        begin_external_reads();
        load_platforms_tree(&[early.clone(), late]).expect("the late root loads");
        assert_search_input(&p, || {
            std::fs::create_dir_all(early.join("acme")).unwrap();
            std::fs::write(
                early.join("acme/nros-platform.toml"),
                "names = [\"acme\"]\n",
            )
            .unwrap();
        });
    }

    /// Issue 2498 — a board descriptor ADDED under a searched board root,
    /// at any depth the catalog walks, stales the stamp.
    #[test]
    fn a_board_descriptor_added_to_a_searched_root_stales_the_stamp() {
        let p = tmp("search-board");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let ws = tmp("search-board-ws");
        std::fs::create_dir_all(ws.join("packages/boards")).unwrap();
        let extra = tmp("search-board-extra");
        begin_external_reads();
        crate::orchestration::board_descriptor::BoardCatalog::load_with_extra(
            &ws,
            std::slice::from_ref(&extra),
        )
        .expect("an empty catalog loads");
        assert_search_input(&p, || {
            let board = extra.join("vendor/acme-board");
            std::fs::create_dir_all(&board).unwrap();
            std::fs::write(board.join("nros-board.toml"), "").unwrap();
        });
    }

    /// Issue 2498 — inside the project the digest walk is what sees a file,
    /// and it walked only `INPUT_NAMES`: a board or platform descriptor in
    /// the user's own workspace package was neither a digest input nor (being
    /// inside the project) an external one. Adding one stales the stamp now.
    #[test]
    fn a_descriptor_inside_the_project_is_a_digest_input() {
        for file in ["nros-board.toml", "nros-platform.toml"] {
            let p = tmp(&format!("in-project-{file}"));
            std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
            std::fs::create_dir_all(p.join("src/my_board")).unwrap();
            let stamp = stamp_for(&p);
            record(&p, "img", &stamp).unwrap();
            assert_eq!(
                is_current_with(&p, "img", &real_env(), None).unwrap(),
                Currency::Current
            );
            std::fs::write(p.join("src/my_board").join(file), "").unwrap();
            let got = is_current_with(&p, "img", &real_env(), None).unwrap();
            assert!(matches!(got, Currency::Stale(_)), "{file}: {got:?}");
        }
    }

    /// Issue 2498 — a search key round-trips through [`Search::parse`], and a
    /// file key is not mistaken for one.
    #[test]
    fn a_search_key_names_its_search_and_root() {
        let root = tmp("search-key");
        for s in Search::ALL {
            let key = s.key(&root);
            let canon = std::fs::canonicalize(&root).unwrap();
            assert_eq!(Search::parse(&key), Some((s, canon)));
        }
        assert_eq!(Search::parse(&root.join("acme/nros-platform.toml")), None);
    }

    /// Issue 2478 — a configure's worker thread records into the configure's
    /// record once it installs the handle, and a thread nobody handed it to
    /// records nothing (which is why every spawn on the configure path must
    /// carry it: see the next test).
    #[test]
    fn a_worker_read_is_recorded_only_through_the_handed_recorder() {
        let p = tmp("external-worker");
        let board = tmp("external-worker-board");
        let manifest = board.join("Cargo.toml");
        std::fs::write(&manifest, "[features]\n").unwrap();
        let key = std::fs::canonicalize(&manifest).unwrap();
        begin_external_reads();
        let rec = ExternalRecorder::current().expect("installed by begin_external_reads");
        std::thread::scope(|s| {
            s.spawn(|| read_external(&manifest).unwrap());
        });
        assert!(
            !external_reads(&p).contains_key(&key),
            "a bare worker recorded"
        );
        std::thread::scope(|s| {
            s.spawn(|| {
                rec.install();
                read_external(&manifest).unwrap()
            });
        });
        assert!(
            external_reads(&p).contains_key(&key),
            "the handed worker did not record"
        );
    }

    /// Issue 2478 — every thread spawned in a file on the configure path
    /// carries the configure's recorder, so a future parallel plan cannot
    /// silently drop an input from the stamp. A spawn that never touches a
    /// configure-path read still has to say so here.
    #[test]
    fn every_thread_on_the_configure_path_carries_the_recorder() {
        const FILES: &[&str] = &[
            "cmd/configure.rs",
            "cmd/build.rs",
            "configure_stamp.rs",
            "orchestration/facade.rs",
            "orchestration/backend_link.rs",
            "orchestration/board_descriptor.rs",
            "builder/entry.rs",
        ];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        for f in FILES {
            let text = std::fs::read_to_string(src.join(f)).unwrap();
            // Only the non-test half: a test may spawn what it likes.
            let body = text
                .split("#[cfg(test)]\nmod tests")
                .next()
                .unwrap_or(&text);
            let lines: Vec<&str> = body.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                let spawns = ["thread::spawn", ".spawn(", "par_iter", "rayon::"]
                    .iter()
                    .any(|w| code.contains(w));
                if !spawns {
                    continue;
                }
                let window = &lines[i.saturating_sub(20)..(i + 20).min(lines.len())];
                if !window.iter().any(|l| l.contains("ExternalRecorder")) {
                    bad.push(format!("{f}:{}: {}", i + 1, line.trim()));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "a thread on the configure path that does not carry the configure's \
             ExternalRecorder (take `ExternalRecorder::current()` before spawning, \
             `.install()` it in the thread), so its external reads would leave the \
             stamp:\n  {}",
            bad.join("\n  ")
        );
    }

    #[test]
    fn no_stamp_is_stale() {
        let p = tmp("no-stamp");
        assert!(matches!(
            is_current(&p, "img", false, &OutputFlags::defaults()).unwrap(),
            Currency::Stale(why) if why.contains("no configure stamp")
        ));
    }

    #[test]
    fn recorded_stamp_is_current() {
        let p = tmp("recorded");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let stamp = stamp_for(&p);
        record(&p, "ws:zephyr", &stamp).unwrap();
        assert_eq!(read(&p, "ws:zephyr"), Some(stamp));
        assert_eq!(
            is_current_with(&p, "ws:zephyr", &real_env(), None).unwrap(),
            Currency::Current
        );
        std::fs::write(p.join("system.toml"), "[system]\nname = \"x\"\n").unwrap();
        assert!(matches!(
            is_current_with(&p, "ws:zephyr", &real_env(), None).unwrap(),
            Currency::Stale(why) if why.contains("inputs changed")
        ));
    }

    /// A project with one Rust component and a sidecar stamped by the real
    /// key function, against a nano-ros root of its own. Returns (project,
    /// sidecar, root).
    fn sidecar_fixture(name: &str, stamp_with: Option<&str>) -> (PathBuf, PathBuf, PathBuf) {
        use crate::orchestration::metadata_refresh as mr;
        let p = tmp(name);
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join("metadata")).unwrap();
        std::fs::write(
            p.join("package.xml"),
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        )
        .unwrap();
        std::fs::write(
            p.join("nros.toml"),
            "[component]\nversion = 1\npackage = \"talker_pkg\"\ncomponent = \"talker\"\n\
             language = \"rust\"\n[component.metadata]\nsource_metadata = \"metadata/talker.json\"\n",
        )
        .unwrap();
        std::fs::write(p.join("src/lib.rs"), "// the component\n").unwrap();
        let sidecar = p.join("metadata/talker.json");
        std::fs::write(
            &sidecar,
            r#"{"version": @V@, "package": "talker_pkg", "component": "talker",
                "language": "rust", "executable": "talker", "exported_symbol": null,
                "nodes": [], "callbacks": [], "parameters": [],
                "trace": {"generator": "t", "package_manifest": "package.xml",
                          "source_artifacts": []}}"#
                .replace(
                    "@V@",
                    &crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION.to_string(),
                ),
        )
        .unwrap();
        // A nano-ros root the probe key can be computed against.
        let root = tmp(&format!("{name}-nros"));
        let list = root.join(mr::PROBE_SOURCE_DIRS);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, "# generated\npackages/core/probed\n").unwrap();
        let src = root.join("packages/core/probed/src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "pub const X: bool = false;\n").unwrap();
        let key = mr::probe_inputs_key(&p, Some(&root)).expect("keyed");
        mr::stamp_provenance(&sidecar, stamp_with.unwrap_or(&key)).unwrap();
        (p, sidecar, root)
    }

    /// [`currency`] of `img` with the probe sidecars keyed against `root`,
    /// the way a configure run with `--nano-ros-path <root>` keys them.
    fn sidecar_currency(p: &Path, root: &Path) -> Currency {
        let flags = OutputFlags {
            nano_ros_path: Some(root.to_path_buf()),
            ..OutputFlags::defaults()
        };
        currency(
            p,
            "img",
            false,
            &real_env(),
            &flags,
            None,
            &nothing_moved,
            &still_refuses,
        )
        .unwrap()
    }

    #[test]
    fn stale_when_metadata_sidecar_inputs_moved() {
        let (p, _, root) = sidecar_fixture("sidecar", None);
        record(&p, "img", &stamp_for(&p)).unwrap();
        assert_eq!(sidecar_currency(&p, &root), Currency::Current);

        // `lib.rs` is no digest input, so only the sidecar check can answer.
        std::fs::write(p.join("src/lib.rs"), "// the component, edited\n").unwrap();
        match sidecar_currency(&p, &root) {
            Currency::Stale(why) => assert!(why.contains("metadata sidecar"), "{why}"),
            Currency::Current => panic!("a moved component source must stale the stamp"),
        }
    }

    /// Issue 2972 -- a DELETED sidecar stales the stamp. The check skipped a
    /// sidecar it could not read, so the configure stayed current, nothing
    /// re-ran the probe, and the build sized the image from nothing.
    #[test]
    fn stale_when_a_metadata_sidecar_is_deleted() {
        let (p, sidecar, root) = sidecar_fixture("sidecar-deleted", None);
        record(&p, "img", &stamp_for(&p)).unwrap();
        assert_eq!(sidecar_currency(&p, &root), Currency::Current);
        std::fs::remove_file(&sidecar).unwrap();
        match sidecar_currency(&p, &root) {
            Currency::Stale(why) => assert!(why.contains("is missing"), "{why}"),
            Currency::Current => panic!("a deleted sidecar left the configure current"),
        }
    }

    /// Issue 2972 -- a failure marker left from an OLDER source does not hide a
    /// deleted sidecar: the refresh would re-probe it, so the stamp must not
    /// read current. (`metadata_refresh`'s plan tests hold the arms where a
    /// current marker does hold the probe off.)
    #[test]
    fn a_stale_failure_marker_does_not_hide_a_deleted_sidecar() {
        let (p, sidecar, root) = sidecar_fixture("sidecar-old-marker", None);
        record(&p, "img", &stamp_for(&p)).unwrap();
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::write(
            format!("{}.unprobeable", sidecar.display()),
            format!("fnv1a64:an-older-source\nroot: {}\n", root.display()),
        )
        .unwrap();
        match sidecar_currency(&p, &root) {
            Currency::Stale(why) => assert!(why.contains("is missing"), "{why}"),
            Currency::Current => panic!("an old marker hid a deleted sidecar"),
        }
    }

    /// A rebuilt CLI moves the `NROS_CLI_PLANNING_STAMP` part of
    /// the probe key, so the resolve refuses the sidecar. The stamp compared
    /// only the source part and said "up to date". The CLI part cannot move
    /// inside one test binary, so the sidecar is stamped with the key a
    /// DIFFERENT CLI would have written: same sources, same closure.
    #[test]
    fn stale_after_a_cli_rebuild_moves_the_sidecar_key() {
        use crate::orchestration::metadata_refresh as mr;
        let (p, sidecar, root) = sidecar_fixture("sidecar-cli", None);
        let key = mr::probe_inputs_key(&p, Some(&root)).expect("keyed");
        let cli = env!("NROS_CLI_PLANNING_STAMP");
        assert!(key.contains(&format!(":{cli}:")), "{key} names this CLI");
        let other_cli = key.replace(&format!(":{cli}:"), ":an-older-cli:");
        assert_ne!(other_cli, key);
        mr::stamp_provenance(&sidecar, &other_cli).unwrap();
        record(&p, "img", &stamp_for(&p)).unwrap();
        match sidecar_currency(&p, &root) {
            Currency::Stale(why) => assert!(why.contains("metadata sidecar"), "{why}"),
            Currency::Current => panic!("a sidecar keyed by another CLI read as current"),
        }
    }

    /// The probe key's other half: an edit to a crate the probe COMPILES moves
    /// the closure part of the key, and nothing in the project.
    #[test]
    fn stale_when_a_probed_crate_moved() {
        let (p, _, root) = sidecar_fixture("sidecar-closure", None);
        record(&p, "img", &stamp_for(&p)).unwrap();
        assert_eq!(sidecar_currency(&p, &root), Currency::Current);
        std::fs::write(
            root.join("packages/core/probed/src/lib.rs"),
            "pub const X: bool = true;\n",
        )
        .unwrap();
        match sidecar_currency(&p, &root) {
            Currency::Stale(why) => assert!(why.contains("metadata sidecar"), "{why}"),
            Currency::Current => panic!("a moved probe closure left the stamp current"),
        }
    }

    /// Ruling R45 — `--nano-ros-path` keys the stamp's sidecar check AND the
    /// resolve's read (`nros build`'s C5, `fresh_probe_rows`) through ONE
    /// root, `probe_nano_ros_root`. The resolve used the ladder alone, so a
    /// sidecar sync stamped against an explicit root read "up to date" to
    /// the stamp and stale to the resolve, which then dropped its counts.
    #[test]
    fn explicit_nano_ros_path_keys_the_stamp_and_the_resolve_alike() {
        use crate::orchestration::metadata_refresh as mr;
        let (p, _, root) = sidecar_fixture("sidecar-explicit-root", None);
        record(&p, "img", &stamp_for(&p)).unwrap();
        // The stamp, under `--nano-ros-path <root>`.
        assert_eq!(sidecar_currency(&p, &root), Currency::Current);
        // The resolve, through the same derivation: the sidecar is read.
        let explicit = mr::probe_nano_ros_root(&p, Some(root.clone()));
        let (rows, read, notes) = mr::fresh_probe_rows(&p, explicit.as_deref()).unwrap();
        assert_eq!((rows.len(), read.len()), (1, 1), "{notes:?}");
        // The ladder alone (what the resolve asked before) keys it against
        // another root, and refuses it.
        let ladder = mr::probe_nano_ros_root(&p, None);
        assert_ne!(ladder, explicit);
        let (rows, inputs, notes) = mr::fresh_probe_rows(&p, ladder.as_deref()).unwrap();
        assert!(
            rows.is_empty(),
            "the ladder's key read a sidecar keyed elsewhere"
        );
        assert!(notes.iter().any(|n| n.contains("stale")), "{notes:?}");
        // Issue 2361 -- a STALE sidecar is still a configure input, so the
        // `nros configure` that makes it current re-runs the configure that
        // refused it. Before, a stale configure registered none.
        assert_eq!(inputs, read, "the stale sidecar stays a configure input");
    }

    /// R5: a sidecar stamped `UNKEYED` has nothing to compare, so it is not
    /// stale (it was flagged on every call before).
    #[test]
    fn unkeyed_sidecar_is_not_stale() {
        let (p, _, root) = sidecar_fixture(
            "unkeyed",
            Some(crate::orchestration::metadata_refresh::UNKEYED),
        );
        record(&p, "img", &stamp_for(&p)).unwrap();
        std::fs::write(p.join("src/lib.rs"), "// edited\n").unwrap();
        assert_eq!(sidecar_currency(&p, &root), Currency::Current);
    }

    #[test]
    fn digest_moves_on_env_input() {
        let p = tmp("digest-env");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = |a: Option<&str>, n: Option<&str>| {
            vec![
                ("AMENT_PREFIX_PATH".to_string(), a.map(str::to_string)),
                (
                    "NROS_INTERFACE_SEARCH_PATH".to_string(),
                    n.map(str::to_string),
                ),
            ]
        };
        let base = input_digest_with_env(&p, &env(None, None)).unwrap();
        let a = input_digest_with_env(&p, &env(Some("/opt/ros"), None)).unwrap();
        let n = input_digest_with_env(&p, &env(None, Some("/opt/ros"))).unwrap();
        assert_ne!(base, a);
        assert_ne!(base, n);
        assert_ne!(a, n, "the variable's name is part of the input");
        assert_eq!(base, input_digest_with_env(&p, &env(None, None)).unwrap());
    }

    /// A census beside a model, recording one source tree.
    fn census_fixture(p: &Path) -> PathBuf {
        use crate::orchestration::metadata_refresh as mr;
        std::fs::create_dir_all(p.join("src/comp")).unwrap();
        std::fs::write(p.join("src/comp/node.cpp"), "// SUB: /a\n").unwrap();
        let digest = mr::source_digest(&p.join("src/comp")).unwrap();
        let dir = p.join("build/nros/models/bringup");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.census.json");
        let doc = serde_json::json!({
            "schema": "x",
            "provenance": { "inputs": [
                { "role": "source_tree", "path": "src/comp", "digest": digest }
            ]},
            "census": { "version": mr::RECORDER_SCHEMA_VERSION, "nodes": [] },
        });
        std::fs::write(&path, doc.to_string()).unwrap();
        path
    }

    #[test]
    fn stale_when_recorded_census_moved() {
        let p = tmp("census-moved");
        census_fixture(&p);
        record(&p, "img", &stamp_for(&p)).unwrap();
        assert_eq!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current
        );
        std::fs::write(p.join("src/comp/node.cpp"), "// SUB: /a\n// SUB: /b\n").unwrap();
        match is_current_with(&p, "img", &real_env(), None).unwrap() {
            // A census whose own inputs moved is stale, which a configure
            // reports even when it took a census of its own.
            Currency::Stale(why) => {
                assert!(why.contains("entity census"), "{why}");
                assert!(!is_census_moved(&why), "{why}");
            }
            Currency::Current => panic!("a moved census input must stale the stamp"),
        }
    }

    /// phase-530 W6 (RFC-0120 D7) -- the census build step re-takes a census
    /// during a BUILD, so the census is fresh again by the time the hook's
    /// configure asks. Freshness alone would then call the stamp current over
    /// knobs derived from the OLD entities; the stamp records what the census
    /// SAID, and a census that now says something else is stale. A re-take
    /// that says the same thing (a body edit) is not.
    #[test]
    fn stale_when_a_fresh_census_counts_other_entities() {
        let p = tmp("census-entities");
        let path = census_fixture(&p);
        record(&p, "img", &stamp_for(&p)).unwrap();
        let mut doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        // A body edit: the re-take records another binary, the same entities.
        doc["provenance"]["tool"] = serde_json::json!("nros-cli later");
        std::fs::write(&path, doc.to_string()).unwrap();
        assert_eq!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current,
            "a re-take with the same entities staled the stamp"
        );
        doc["census"]["nodes"] = serde_json::json!([{ "id": "n", "publishers": [{ "id": "/a" }] }]);
        std::fs::write(&path, doc.to_string()).unwrap();
        match is_current_with(&p, "img", &real_env(), None).unwrap() {
            Currency::Stale(why) => assert!(is_census_moved(&why), "{why}"),
            Currency::Current => panic!("a census counting a new publisher left the stamp current"),
        }
    }

    /// R2: no census recorded anywhere is not stale on that account.
    #[test]
    fn no_census_record_is_not_stale() {
        let p = tmp("no-census");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        record(&p, "img", &stamp_for(&p)).unwrap();
        assert!(recorded_censuses(&p).is_empty());
        assert_eq!(
            is_current_with(&p, "img", &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    #[test]
    fn stale_when_launch_resolver_changes() {
        let p = tmp("resolver");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let mut stamp = stamp_for(&p);
        stamp.launch_resolve = Some(PathBuf::from("/old/nros-launch-resolve"));
        record(&p, "img", &stamp).unwrap();
        let old = Path::new("/old/nros-launch-resolve");
        assert_eq!(
            is_current_with(&p, "img", &real_env(), Some(old)).unwrap(),
            Currency::Current
        );
        let new = Path::new("/new/nros-launch-resolve");
        match is_current_with(&p, "img", &real_env(), Some(new)).unwrap() {
            Currency::Stale(why) => assert_eq!(
                why,
                "launch resolver changed: /old/nros-launch-resolve -> /new/nros-launch-resolve"
            ),
            Currency::Current => panic!("a moved resolver must stale the stamp"),
        }
    }

    fn nothing_moved(_: &Path, _: &[PathBuf]) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn still_refuses(_: &Path, _: &str) -> Result<Option<String>> {
        Ok(Some("missing Rust target `x`".into()))
    }

    /// RFC-0120 D7 / Ruling R17 — an `apt` upgrade moves the ament files under
    /// an unchanged `AMENT_PREFIX_PATH`, so only the generated crates' content
    /// stamps can see it, and the configure stamp must ask them.
    #[test]
    fn stale_when_ament_content_moved() {
        let p = tmp("ament-moved");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        record(&p, "img", &stamp_for(&p)).unwrap();
        assert_eq!(
            currency(
                &p,
                "img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses
            )
            .unwrap(),
            Currency::Current
        );
        let moved =
            |_: &Path, _: &[PathBuf]| -> Result<Vec<String>> { Ok(vec!["std_msgs".to_string()]) };
        assert_eq!(
            currency(
                &p,
                "img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &moved,
                &still_refuses
            )
            .unwrap(),
            Currency::Stale("ament inputs moved: std_msgs".into())
        );
    }

    /// Issue 3121 -- the stamp records `--base-paths`. A reader that names no
    /// flags (`nros locate configured`, the hooked host's question) checks
    /// with the recorded value, so a project configured with the flag is not
    /// stale on every locate; and the ament check scans the recorded roots.
    /// Issue 3141 -- the stamp digests the search path a configure with its
    /// `--base-paths` runs with: unset, `NROS_INTERFACE_SEARCH_PATH` digests
    /// as the default for THOSE roots, which names the `--base-paths` root.
    #[test]
    fn an_unset_search_path_digests_the_base_paths_roots() {
        let p = tmp("search-path-base-paths");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let pkg = crate::cmd::ws::interface_search_roots_test_pkg;
        pkg(&p.join("src/a_msgs"), "a_msgs", true);
        pkg(&p.join("peers/peer_msgs"), "peer_msgs", true);
        let base = vec![PathBuf::from("peers")];
        let flags = OutputFlags::defaults_with_base_paths(&base);
        let value = crate::cmd::configure::default_interface_search_path(&p, &base)
            .map(|v| v.to_string_lossy().into_owned());
        let peers = std::fs::canonicalize(p.join("peers")).unwrap();
        assert!(
            value
                .as_deref()
                .is_some_and(|v| v.split(';').any(|e| Path::new(e) == peers)),
            "{value:?}"
        );
        let var = |v: Option<String>| vec![("NROS_INTERFACE_SEARCH_PATH".to_string(), v)];
        assert_eq!(
            input_digest_with(&p, &var(None), &flags).unwrap(),
            input_digest_with(&p, &var(value), &flags).unwrap(),
            "an unset variable digests as the base-paths default"
        );
    }

    /// Issue 3146 -- the search path configure records (the stamp digests
    /// it) is the one the build hands codegen: the owned `-D` a west line or
    /// census configure passes, and the argument the cargo road passes, are
    /// the same entries in the same order, an exported value included.
    #[test]
    fn the_recorded_search_path_is_the_one_codegen_is_handed() {
        let p = tmp("search-path-one-answer");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        crate::cmd::ws::interface_search_roots_test_pkg(&p.join("src/a_msgs"), "a_msgs", true);
        let user = std::ffi::OsString::from("/elsewhere");
        let configured = crate::cmd::configure::interface_search_path_with(&p, &[], Some(&user));
        let mut sync = crate::cmd::configure::default_sync_args();
        sync.interface_search_path = configured.clone();
        let flags = OutputFlags::of(&sync);
        let recorded = project_env(&p, &flags)
            .into_iter()
            .find(|(k, _)| k == "NROS_INTERFACE_SEARCH_PATH")
            .and_then(|(_, v)| v);
        let src = std::fs::canonicalize(p.join("src")).unwrap();
        assert_eq!(
            recorded.as_deref(),
            Some(format!("{};/elsewhere", src.display()).as_str()),
            "the workspace's root, then the exported value"
        );
        let arg = crate::cmd::configure::owned_interface_search_arg_with(&p, &[], Some(&user));
        assert_eq!(
            arg.as_deref()
                .and_then(|a| a.strip_prefix("-DNROS_INTERFACE_SEARCH_PATH=")),
            recorded.as_deref()
        );
    }

    #[test]
    fn the_recorded_base_paths_are_what_a_flagless_reader_checks() {
        let p = tmp("base-paths-recorded");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::create_dir_all(p.join("peers")).unwrap();
        let base = vec![PathBuf::from("peers")];
        let flags = OutputFlags::defaults_with_base_paths(&base);
        let s = Stamp {
            launch_resolve: current_launch_resolver(),
            digest: input_digest_with(&p, &project_env(&p, &flags), &flags).unwrap(),
            base_paths: base.clone(),
            ..stamp_for(&p)
        };
        record(&p, "img", &s).unwrap();
        assert_eq!(read(&p, "img").unwrap().base_paths, base);
        assert_eq!(locate_currency(&p, "img").unwrap(), Currency::Current);
        // A configure with a different set re-runs: the flag is a digest input.
        assert!(matches!(
            is_current(&p, "img", false, &OutputFlags::defaults()).unwrap(),
            Currency::Stale(_)
        ));
        // The ament check is handed the recorded roots.
        let moved = |_: &Path, b: &[PathBuf]| -> Result<Vec<String>> {
            Ok(if b == [PathBuf::from("peers")] {
                vec!["peer_msgs".to_string()]
            } else {
                Vec::new()
            })
        };
        assert_eq!(
            currency(
                &p,
                "img",
                false,
                &real_env(),
                &flags,
                None,
                &moved,
                &still_refuses
            )
            .unwrap(),
            Currency::Stale("ament inputs moved: peer_msgs".into())
        );
    }

    /// Issue 3121 -- a stamp from before the field reads as "no
    /// `--base-paths`" (what its digest was taken with), and one written
    /// without the flag does not carry the field, so no existing build dir
    /// re-stales.
    #[test]
    fn a_stamp_without_base_paths_reads_as_none_and_writes_none() {
        let p = tmp("base-paths-absent");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        record(&p, "img", &stamp_for(&p)).unwrap();
        let body = std::fs::read_to_string(stamp_file(&p, "img")).unwrap();
        assert!(!body.contains("base_paths"), "{body}");
        assert!(read(&p, "img").unwrap().base_paths.is_empty());
    }

    /// Ruling R15 — a SKIP stamp is current for a configure that does not
    /// name the image, and stale (naming the reason) for one that does.
    #[test]
    fn named_skipped_image_is_stale() {
        let p = tmp("named-skip");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let mut stamp = stamp_for(&p);
        stamp.skipped = Some("missing Rust target `x` (run: rustup target add x)".into());
        record(&p, "ws:img", &stamp).unwrap();
        assert_eq!(
            currency(
                &p,
                "ws:img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses
            )
            .unwrap(),
            Currency::Current,
            "an unnamed skipped image with an unchanged digest is current"
        );
        assert_eq!(
            currency(
                &p,
                "ws:img",
                true,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses
            )
            .unwrap(),
            Currency::Stale(
                "image was skipped: missing Rust target `x` (run: rustup target add x)".into()
            )
        );
    }

    /// A refused resolve quarantines the model; editing the input back to the
    /// recorded bytes must not make the stamp current again.
    #[test]
    fn stale_when_a_model_resolve_was_refused() {
        let p = tmp("refused-model");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        record(&p, "img", &stamp_for(&p)).unwrap();
        let models = p.join("build/nros/models/demo_bringup");
        std::fs::create_dir_all(&models).unwrap();
        let marker = crate::model_gate::marker_path(&models.join("system_model.yaml"));
        std::fs::write(&marker, "check: x\ninput: y\n").unwrap();
        match currency(
            &p,
            "img",
            false,
            &real_env(),
            &OutputFlags::defaults(),
            None,
            &nothing_moved,
            &still_refuses,
        )
        .unwrap()
        {
            Currency::Stale(why) => assert!(why.contains("refused"), "{why}"),
            Currency::Current => panic!("a refused model must stale the stamp"),
        }
    }

    /// Ruling R19 — a SKIP stamp stays current only while the image's
    /// preflight still refuses; once the toolchain appears, the image
    /// reconfigures (once: the next configure records a full stamp).
    #[test]
    fn skipped_image_reconfigures_once_its_toolchain_appears() {
        let p = tmp("skip-toolchain");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let mut stamp = stamp_for(&p);
        stamp.skipped = Some("missing Rust target `x`".into());
        record(&p, "ws:img", &stamp).unwrap();
        assert_eq!(
            currency(
                &p,
                "ws:img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses
            )
            .unwrap(),
            Currency::Current,
            "still refused: the skip stands"
        );
        let asked = std::cell::RefCell::new(Vec::new());
        let present = |_: &Path, image: &str| -> Result<Option<String>> {
            asked.borrow_mut().push(image.to_string());
            Ok(None)
        };
        assert_eq!(
            currency(
                &p,
                "ws:img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &present
            )
            .unwrap(),
            Currency::Stale("toolchain now present for ws:img".into())
        );
        assert_eq!(*asked.borrow(), ["ws:img"], "the image's own preflight");

        // A FULL stamp never asks the toolchain.
        record(&p, "ws:img", &stamp_for(&p)).unwrap();
        let never = |_: &Path, _: &str| -> Result<Option<String>> {
            panic!("a full stamp must not run a preflight")
        };
        assert_eq!(
            currency(
                &p,
                "ws:img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &never
            )
            .unwrap(),
            Currency::Current
        );
    }

    /// A single-image leaf with one `[[component]]`, so a build reads its
    /// model: what `deleted_model_is_stale` deletes.
    fn leaf_with_a_component(name: &str) -> PathBuf {
        let p = tmp(name);
        std::fs::write(
            p.join("system.toml"),
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[[component]]\npkg = \"t\"\n\
             class = \"t::T\"\nname = \"t\"\n\n[image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        std::fs::write(
            p.join("Cargo.toml"),
            "[package]\nname = \"t\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        p
    }

    /// Where a leaf's resolved model lives under its own build dir.
    fn leaf_model_file(p: &Path) -> PathBuf {
        let rel = nros_orchestration_ir::model_location::launch_to_model_rel(p, None, &[]).unwrap();
        nros_orchestration_ir::model_location::model_search_paths(p, &rel)
            .into_iter()
            .find(|c| c.starts_with(p.join("build")))
            .expect("a build-dir rung for the leaf's model")
    }

    /// phase-530 W1 (I1) — inputs alone cannot see a deleted OUTPUT: the
    /// digest is unchanged, and the next `nros build` fails on the missing
    /// model with an internal error. The stamp must call that stale.
    #[test]
    fn deleted_model_is_stale() {
        let p = leaf_with_a_component("deleted-model");
        let model = leaf_model_file(&p);
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::write(&model, "nodes: []\n").unwrap();
        record(&p, "linux", &stamp_for(&p)).unwrap();
        let ask = || {
            currency(
                &p,
                "linux",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses,
            )
            .unwrap()
        };
        assert_eq!(ask(), Currency::Current, "the model is there");
        std::fs::remove_file(&model).unwrap();
        match ask() {
            Currency::Stale(why) => assert!(
                why.starts_with("configure output missing: the resolved model"),
                "{why}"
            ),
            Currency::Current => panic!("a deleted model left the stamp current"),
        }
    }

    /// phase-530 W1 (I1) — the same for a `generated/<pkg>` path-dep the
    /// leaf manifest names.
    #[test]
    fn deleted_generated_crate_is_stale() {
        let p = tmp("deleted-generated");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(
            p.join("Cargo.toml"),
            "[package]\nname = \"t\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             std_msgs = { path = \"generated/std_msgs\" }\n",
        )
        .unwrap();
        let crate_dir = p.join("generated/std_msgs");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("Cargo.toml"), "[package]\n").unwrap();
        record(&p, "img", &stamp_for(&p)).unwrap();
        let ask = || {
            currency(
                &p,
                "img",
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses,
            )
            .unwrap()
        };
        assert_eq!(ask(), Currency::Current);
        std::fs::remove_dir_all(p.join("generated")).unwrap();
        assert_eq!(
            ask(),
            Currency::Stale(
                "configure output missing: the generated message crate `std_msgs` \
                 (generated/std_msgs)"
                    .into()
            )
        );
    }

    /// The same for a package-only leaf, which has no `system.toml` and is
    /// stamped under the project key: deleting its `generated/<pkg>` must
    /// not leave configure "up to date (0 image(s))".
    /// Issue 2297 -- the workspace half. A workspace member path-deps the
    /// crates configure writes under `<ws>/generated/`, so deleting that tree
    /// makes a workspace image's stamp stale. It used to answer "up to date",
    /// and the build then failed on the missing manifest.
    #[test]
    fn deleted_generated_crate_is_stale_for_a_workspace_image() {
        let p = tmp("deleted-generated-workspace");
        let node = p.join("src/talker");
        std::fs::create_dir_all(&node).unwrap();
        std::fs::write(
            node.join("Cargo.toml"),
            "[package]\nname = \"talker\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             std_msgs = { path = \"../../generated/std_msgs\" }\n\
             other = { path = \"../other\" }\n",
        )
        .unwrap();
        let crate_dir = p.join("generated/std_msgs");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("Cargo.toml"), "[package]\n").unwrap();
        let key = "talker_bringup:linux";
        record(&p, key, &stamp_for(&p)).unwrap();
        let ask = || {
            currency(
                &p,
                key,
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses,
            )
            .unwrap()
        };
        assert_eq!(ask(), Currency::Current);
        std::fs::remove_dir_all(p.join("generated")).unwrap();
        assert_eq!(
            ask(),
            Currency::Stale(
                "configure output missing: the generated message crate `std_msgs` \
                 (src/talker: ../../generated/std_msgs)"
                    .into()
            )
        );
    }

    #[test]
    fn deleted_generated_crate_is_stale_for_a_package_only_leaf() {
        let p = tmp("deleted-generated-project");
        std::fs::write(
            p.join("Cargo.toml"),
            "[package]\nname = \"t\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             std_msgs = { path = \"generated/std_msgs\" }\n",
        )
        .unwrap();
        let crate_dir = p.join("generated/std_msgs");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("Cargo.toml"), "[package]\n").unwrap();
        record(&p, PROJECT_KEY, &stamp_for(&p)).unwrap();
        let ask = || {
            currency(
                &p,
                PROJECT_KEY,
                false,
                &real_env(),
                &OutputFlags::defaults(),
                None,
                &nothing_moved,
                &still_refuses,
            )
            .unwrap()
        };
        assert_eq!(ask(), Currency::Current);
        std::fs::remove_dir_all(p.join("generated")).unwrap();
        assert_eq!(
            ask(),
            Currency::Stale(
                "configure output missing: the generated message crate `std_msgs` \
                 (generated/std_msgs)"
                    .into()
            )
        );
    }

    /// phase-530 W1 (I2) — a flag that changes what configure writes is a
    /// digest input; one that changes only whether it runs is not.
    #[test]
    fn output_flags_are_digest_inputs() {
        use clap::Parser;
        #[derive(Parser)]
        struct A {
            #[command(flatten)]
            sync: crate::cmd::ws::SyncArgs,
        }
        let flags = |argv: &[&str]| {
            let mut full = vec!["configure"];
            full.extend_from_slice(argv);
            OutputFlags::of(&A::try_parse_from(full).unwrap().sync)
        };
        let p = tmp("flag-inputs");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = real_env();
        let d = |f: &OutputFlags| input_digest_with(&p, &env, f).unwrap();
        let base = d(&flags(&[]));
        assert_eq!(base, d(&OutputFlags::defaults()), "defaults == no flags");
        for moves in [
            &["--ros-edition", "jazzy"][..],
            &["--generated-base", "gen"],
            &["--model-dir", "/m"],
            &["--no-metadata"],
            &["--base-paths", "/u"],
            &["--nano-ros-path", "/n"],
            &["--nano-ros-root", "/r"],
        ] {
            assert_ne!(base, d(&flags(moves)), "{moves:?} is an output flag");
        }
        for stays in [
            &["--check"][..],
            &["--dry-run"],
            &["--verbose"],
            &["--offline"],
            &["--image", "x"],
        ] {
            assert_eq!(base, d(&flags(stays)), "{stays:?} writes nothing");
        }
        // Issue 2467 — the caller's Zephyr workspace rides on the flags so
        // the preflight a currency check re-runs sees it, but it says where a
        // toolchain is, not what configure writes: never a digest input.
        let mut sync = A::try_parse_from(["configure"]).unwrap().sync;
        sync.zephyr_workspace = Some(PathBuf::from("/zws"));
        let with_zws = OutputFlags::of(&sync);
        assert_eq!(
            with_zws.zephyr_workspace.as_deref(),
            Some(Path::new("/zws"))
        );
        assert_eq!(base, d(&with_zws), "--zephyr-workspace writes nothing");
    }

    /// phase-530 W1 (I2) — a refused model under `NROS_MODEL_DIR` (where C1
    /// wrote it) stales the stamp too, not only one under `build/`.
    #[test]
    fn refused_model_under_the_model_dir_is_stale() {
        let p = tmp("refused-model-dir");
        let md = tmp("refused-model-dir-models");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env: Vec<(String, Option<String>)> = ENV_INPUTS
            .iter()
            .map(|v| {
                let val = (*v == "NROS_MODEL_DIR").then(|| md.display().to_string());
                ((*v).to_string(), val)
            })
            .collect();
        let flags = OutputFlags::defaults();
        let stamp = Stamp {
            digest: input_digest_with(&p, &env, &flags).unwrap(),
            ..stamp_for(&p)
        };
        record(&p, "img", &stamp).unwrap();
        let ask = || {
            currency(
                &p,
                "img",
                false,
                &env,
                &flags,
                None,
                &nothing_moved,
                &still_refuses,
            )
            .unwrap()
        };
        assert_eq!(ask(), Currency::Current);
        std::fs::create_dir_all(md.join("t_bringup")).unwrap();
        let marker =
            crate::model_gate::marker_path(&md.join("t_bringup").join("system_model.yaml"));
        std::fs::write(&marker, "check: x\ninput: y\n").unwrap();
        match ask() {
            Currency::Stale(why) => assert!(why.contains("refused"), "{why}"),
            Currency::Current => panic!("a refused model under NROS_MODEL_DIR was missed"),
        }
    }

    /// phase-530 W3 (RFC-0120 D2) — an image configured under a SHARED host
    /// configure is current only while the coordinate's own stamp is: one
    /// stamp per coordinate, covering the union, recorded over the same
    /// inputs, and naming the image.
    #[test]
    fn an_image_under_a_shared_configure_needs_its_coordinate_stamp() {
        let p = tmp("coordinate");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let coord = "demo:posix-zenoh-linux";
        record(
            &p,
            "demo:linux",
            &Stamp {
                coordinate: Some(coord.into()),
                ..stamp_for(&p)
            },
        )
        .unwrap();
        let stale = |want: &str| match is_current_with(&p, "demo:linux", &real_env(), None).unwrap()
        {
            Currency::Stale(why) => assert!(why.contains(want), "{why}"),
            Currency::Current => panic!("current without its coordinate's stamp ({want})"),
        };
        stale("shared configure `demo:posix-zenoh-linux`");
        let key = coordinate_key(coord);
        assert_eq!(
            stamp_dir(&p, &key),
            p.join("build/nros/configured/@demo__posix-zenoh-linux")
        );
        // A union that does not cover this image.
        record(
            &p,
            &key,
            &Stamp {
                covers: vec!["demo:linux_robot1".into()],
                ..stamp_for(&p)
            },
        )
        .unwrap();
        stale("does not cover");
        // Covering it, over other inputs.
        record(
            &p,
            &key,
            &Stamp {
                digest: "sha256:other".into(),
                covers: vec!["demo:linux".into(), "demo:linux_robot1".into()],
                ..stamp_for(&p)
            },
        )
        .unwrap();
        stale("other inputs");
        record(
            &p,
            &key,
            &Stamp {
                covers: vec!["demo:linux".into(), "demo:linux_robot1".into()],
                ..stamp_for(&p)
            },
        )
        .unwrap();
        // ...and the union it covers is gone.
        stale("union resolve of `demo:posix-zenoh-linux`");
        let union = crate::cmd::build::coordinate_resolve_dir(
            &p,
            &crate::cmd::build::SharedConfigure::parse(coord).unwrap(),
        );
        std::fs::create_dir_all(&union).unwrap();
        std::fs::write(
            union.join(crate::cmd::build::COORDINATE_MEMBERS_NAME),
            "coordinate = \"demo:posix-zenoh-linux\"\nimages = [\"demo:linux\"]\n",
        )
        .unwrap();
        assert_eq!(
            is_current_with(&p, "demo:linux", &real_env(), None).unwrap(),
            Currency::Current
        );
    }

    /// Ruling R28 — two bringups that share a host-configure coordinate each
    /// compose their own union, so neither the union directory nor the
    /// coordinate stamp may be keyed by the coordinate alone.
    #[test]
    fn two_bringups_on_one_coordinate_keep_their_own_unions() {
        let p = tmp("coordinate-two-bringups");
        let coord = "posix-zenoh-linux";
        let a = crate::cmd::build::SharedConfigure::new("a_bringup", coord);
        let b = crate::cmd::build::SharedConfigure::new("b_bringup", coord);
        assert_ne!(
            crate::cmd::build::coordinate_resolve_dir(&p, &a),
            crate::cmd::build::coordinate_resolve_dir(&p, &b)
        );
        assert_ne!(
            stamp_dir(&p, &coordinate_key(&a.id())),
            stamp_dir(&p, &coordinate_key(&b.id()))
        );
        // The id round-trips, and a key with no bringup names no directory.
        assert_eq!(
            crate::cmd::build::SharedConfigure::parse(&a.id()),
            Some(a.clone())
        );
        assert_eq!(crate::cmd::build::SharedConfigure::parse(coord), None);
        assert_eq!(crate::cmd::build::SharedConfigure::parse(":x"), None);
    }

    /// phase-530 W1 (I2) — `NROS_MODEL_DIR` moves where C1 writes the
    /// Issue 2296 — a `play_launch` pin bump keeps the resolver's path and
    /// every input, and still makes each model the last configure resolved
    /// fail `model_gate`. The stamp must say so, naming the pin; a stamp from
    /// before the field existed (no pin) is stale too.
    #[test]
    fn a_stamp_from_an_older_format_is_stale_once() {
        // A field an older configure never wrote reads as its default, which
        // is not a fact: a pre-W4 stamp has no `resolved_dir`, and `None` also
        // means "resolved nothing". So the stamp is stale until this CLI
        // rewrites it, and a stamp in this CLI's format is current.
        let p = tmp("stamp-format");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = real_env();
        let digest = input_digest_with_env(&p, &env).unwrap();
        let at = |format: u32| {
            record(
                &p,
                "img",
                &Stamp {
                    format,
                    digest: digest.clone(),
                    ..stamp_for(&p)
                },
            )
            .unwrap();
            is_current_with(&p, "img", &env, None).unwrap()
        };
        assert_eq!(at(STAMP_FORMAT), Currency::Current);
        match at(0) {
            Currency::Stale(why) => assert!(why.starts_with("stamp format 0 predates"), "{why}"),
            Currency::Current => panic!("an older stamp format left the stamp current"),
        }
        // And a stamp file with no `format` key at all is format 0.
        let text = std::fs::read_to_string(stamp_dir(&p, "img").join("stamp.toml"))
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with("format"))
            .collect::<Vec<_>>()
            .join("\n");
        let old: Stamp = toml::from_str(&text).unwrap();
        assert_eq!(old.format, 0);
    }

    #[test]
    fn a_resolver_pin_bump_stales_the_stamp() {
        let p = tmp("resolver-pin");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = real_env();
        let digest = input_digest_with_env(&p, &env).unwrap();
        let at = |pin: Option<&str>| {
            record(
                &p,
                "img",
                &Stamp {
                    digest: digest.clone(),
                    resolver_pin: pin.map(str::to_string),
                    ..stamp_for(&p)
                },
            )
            .unwrap();
            is_current_with(&p, "img", &env, None).unwrap()
        };
        assert_eq!(at(Some(&resolver_pin())), Currency::Current);
        for old in [Some("b5243446b761deadbeef"), None] {
            match at(old) {
                Currency::Stale(why) => {
                    assert!(why.starts_with("launch resolver pin changed"), "{why}")
                }
                Currency::Current => panic!("pin {old:?} left the stamp current"),
            }
        }
    }

    /// Issue 2441 — a CLI whose planning moved re-runs configure, and one
    /// whose planning did not (the same fingerprint) stays current.
    #[test]
    fn a_cli_planning_change_stales_the_stamp() {
        let p = tmp("cli-planning");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = real_env();
        let digest = input_digest_with_env(&p, &env).unwrap();
        let at = |planning: Option<&str>| {
            record(
                &p,
                "img",
                &Stamp {
                    digest: digest.clone(),
                    cli_planning: planning.map(str::to_string),
                    ..stamp_for(&p)
                },
            )
            .unwrap();
            is_current_with(&p, "img", &env, None).unwrap()
        };
        assert_eq!(at(Some(&cli_planning())), Currency::Current);
        for old in [Some("0123456789abcdef"), None] {
            match at(old) {
                Currency::Stale(why) => {
                    assert!(why.starts_with("CLI planning changed"), "{why}")
                }
                Currency::Current => panic!("planning {old:?} left the stamp current"),
            }
        }
    }

    /// models, so its value is a digest input like `AMENT_PREFIX_PATH`'s.
    #[test]
    fn model_dir_env_is_a_stamp_input() {
        let p = tmp("model-dir-env");
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let env = |md: Option<&str>| -> Vec<(String, Option<String>)> {
            ENV_INPUTS
                .iter()
                .map(|v| {
                    let val = (*v == "NROS_MODEL_DIR")
                        .then(|| md.map(str::to_string))
                        .flatten();
                    ((*v).to_string(), val)
                })
                .collect()
        };
        let base = input_digest_with_env(&p, &env(None)).unwrap();
        record(
            &p,
            "img",
            &Stamp {
                digest: base.clone(),
                ..stamp_for(&p)
            },
        )
        .unwrap();
        assert_eq!(
            is_current_with(&p, "img", &env(None), None).unwrap(),
            Currency::Current
        );
        assert_ne!(base, input_digest_with_env(&p, &env(Some("/m"))).unwrap());
        match is_current_with(&p, "img", &env(Some("/m")), None).unwrap() {
            Currency::Stale(why) => assert!(why.starts_with("inputs changed"), "{why}"),
            Currency::Current => panic!("a moved NROS_MODEL_DIR left the stamp current"),
        }
    }
}
