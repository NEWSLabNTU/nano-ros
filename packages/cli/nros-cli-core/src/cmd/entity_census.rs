//! phase-463 W2 -- `nros ws entity-census`, the verb that runs an entry's own
//! native binary as the census producer.
//!
//! A CENSUS is what the code CREATES, observed: every publisher, subscription,
//! service, timer, guard condition and parameter a run of the entry declared,
//! keyed by node. It is the second of the three documents phase-463's check
//! joins; the other two are the contract as authored and
//! `build/nros/entity_inventory.json` as derived. W3 adds `check`, which is
//! the join; this wave is the producer.
//!
//! # Why the ENTRY and not a per-component probe
//!
//! The generated native entry already does, in the order boot does it, every
//! step a census depends on: it registers the linked backend, opens the
//! executor, seeds every LAUNCHED parameter, placement-news every component in
//! launch order, and registers the parameter services. A per-component probe
//! (phase-313) sees one component with no launch parameters, which is how a
//! timer whose period comes from `rate` gets recorded at the wrong period; and
//! on the safety island the batch probe does not build at all. The entry has
//! the whole image and needs no second build: `NROS_CENSUS_OUT` makes the
//! hosted boot funnel write what the recorder saw and exit where it would
//! otherwise spin, so the census binary IS the boot binary.
//!
//! The probe stays for leaf packages with no entry and no bringup. For an
//! entry with a bringup, this supersedes it.
//!
//! # What this verb adds to what the binary writes
//!
//! The binary writes the RECORDER's document -- schema v2, the one emitter
//! phase-308 left, the same one a probe sidecar carries. This verb wraps it
//! with provenance in the RFC-0063 shape (a derived artifact carries its
//! inputs' digests) and writes the result atomically to
//! `build/nros/census/<entry>.json`, so a later check can tell a census of
//! today's sources from a census of last week's.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, WrapErr, bail};
use sha2::{Digest, Sha256};

use crate::orchestration::probe_deps::{self, ProbeDep};

/// Where a census taken against NO model lands, under the build directory.
///
/// A census taken against a model goes beside the model instead -- see
/// [`census_path_for_model`] -- and that is the only place a cross configure
/// looks, so a census here is for a person reading it, not for a gate.
pub(crate) const CENSUS_DIR: &str = "nros/census";

/// Issue 1419 -- THE place a census of a model lives:
/// `<model-dir>/<model-stem>.census.json`, beside the model it was taken
/// against.
///
/// Keyed by the MODEL, never by the entry or the build directory, because the
/// two documents that have to meet here are written by two different builds:
/// the census by the NATIVE entry (`linux_entry`, in the native image's build
/// directory), and the check by a CROSS configure (`threadx_entry`, in a
/// different build directory). phase-463 W4 keyed both sides on
/// `<their own build dir>/nros/census/<their own entry>.json`, so on the real
/// `nros build` layout they never named the same file: measured on
/// `examples/workspaces/cpp`, the threadx configure looked for
/// `build/threadx-linux-zenoh/cmake/nros/census/threadx_entry.json` and its
/// remedy said `nros ws entity-census run --entry threadx_entry` -- an entry
/// with no native binary. The one thing both builds DO share is the resolved
/// model (`build/nros/models/<bringup>/<stem>.yaml`, measured identical for
/// both), and a census is a statement about what that model's launch creates.
///
/// One spelling: `run` writes here, `check` reads here, and cmake asks this
/// function through `nros ws entity-census path` rather than re-deriving it.
///
/// A per-target model (`<stem>.<target>.yaml`, written when one launch and its
/// args serve images on several targets) shares the census of the model it
/// splits: a census records what the launch creates, which the target does
/// not change, and it is taken by the HOST image, whose model is the unsplit
/// one (RFC-0063 amendment 2026-12-02). A model the bringup declares
/// (`[[model]] out`) is never a split, so it keeps its own census whatever its
/// name looks like and whatever file sits beside it.
pub(crate) fn census_path_for_model(model: &Path) -> PathBuf {
    let model = shared_model_of(model);
    let stem = model
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model".to_string());
    model.with_file_name(format!("{stem}.census.json"))
}

/// The unsplit model a per-target model splits, when it sits beside it;
/// `model` itself otherwise.
// GitHub #6808 -- the bringup's declarations decide. A model whose path does
// not lead back to its bringup has none to read, and is judged by name: there
// is no second model's census beside it to overwrite.
fn shared_model_of(model: &Path) -> PathBuf {
    let Some(name) = model.file_name().and_then(|n| n.to_str()) else {
        return model.to_path_buf();
    };
    let cfg = crate::model_gate::infer_bringup_dir(model)
        .and_then(|b| {
            let toml = b.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML);
            nros_orchestration_ir::system_launch::SystemLaunch::read(&toml).ok()
        })
        .unwrap_or_default();
    match nros_orchestration_ir::model_location::target_split_of(&cfg, name) {
        Some((base, _)) if model.with_file_name(&base).is_file() => model.with_file_name(base),
        _ => model.to_path_buf(),
    }
}

/// phase-463 W6 -- the callback slots the CODE consumes, read from a model's
/// census, when that census is current and complete; `None` otherwise.
///
/// The same per-node rule the sidecar count and the `nros::main!` macro use
/// (`nros_orchestration_ir::sidecar_slots::slots_of_node`), over the census's
/// nodes -- a census and a probe sidecar are one document schema. This is the
/// EXACT count the `max(model, recorded)` rule approximates: the census ran the
/// code, so it sees the timers the model has no entity for and every entity
/// the model's wiring names.
pub(crate) fn census_callback_slots(model: &Path, ws: &Path) -> Option<usize> {
    let path = census_path_for_model(model);
    if !matches!(census_freshness(&path, ws), Freshness::Fresh) {
        return None;
    }
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    if incomplete_reason(&doc).is_some() {
        return None;
    }
    let nodes = doc.get("census")?.get("nodes")?.as_array()?;
    Some(
        nodes
            .iter()
            .map(nros_orchestration_ir::sidecar_slots::slots_of_node)
            .sum(),
    )
}

/// This wrapper's own schema. The recorder's version travels beside it under
/// `census.version`, unchanged; they move independently and a reader that
/// confuses them would read the wrong field.
const CENSUS_SCHEMA: &str = "nros.entity_census/1";

/// The two variables a census run decides for the child, named rather than
/// spelled at the call site.
///
/// `check-config-knob-census` reads this crate's sources as BUILD-TIME ones
/// (its manifest names `nros-build-helpers`, which is what puts it in that
/// scan) and classifies `Command::env` as a READ of the environment, which it
/// is not -- it sets a CHILD's, the thing `with_env` is in that check's
/// not-a-read list for. Neither name is a build knob: one is this verb's own
/// switch and the other is a runtime spin budget. Naming them here keeps the
/// ladder census describing build knobs; when phase-461 W1 releases
/// `scripts/check/config-knob-census.py`, `env`/`env_remove` belong in its
/// NON_READ list and these can go back to being literals.
const CENSUS_OUT_ENV: &str = "NROS_CENSUS_OUT";
const ENTRY_SPIN_ENV: &str = "NROS_ENTRY_SPIN_MS";

#[derive(Debug, ClapArgs)]
pub struct EntityCensusArgs {
    #[command(subcommand)]
    pub command: Sub,
}

#[derive(Debug, Subcommand)]
pub enum Sub {
    /// Run the entry's native binary in census mode and write the census.
    Run(RunArgs),
    /// Compare a census with the contract that declared it.
    // phase-463 W3.
    Check(CheckArgs),
    /// Print where the census of a model lives.
    ///
    /// The one spelling of that path, for a caller -- a cmake configure --
    /// that has to register the file before the check reads it.
    // Issue 1419.
    Path(PathArgs),
    /// Make sure the census a cross image's configure will check is fresh.
    ///
    /// Builds the native image generated from the same launch file, to its
    /// fixed point, and runs it in census mode.
    ///
    /// The one command a cross build runs before its configure. It does
    /// nothing when there is nothing to do -- a host image, a model with no
    /// contract, a census that is already fresh -- so a build script can call
    /// it before every cross image.
    // Issue 1419.
    Take(TakeArgs),
    /// Print where a standalone leaf's entity counts come from: `census`,
    /// `declared`, `defaults` or `unstated`.
    ///
    /// The one rule the cmake and Zephyr hooks ask, instead of reading
    /// `system.toml` themselves. A C/C++ leaf that states no `entities` is
    /// counted by its census by default.
    // RFC-0120 D4, phase-530 W2.
    Source(SourceArgs),
}

#[derive(Debug, ClapArgs)]
pub struct SourceArgs {
    /// The leaf directory (a `system.toml` beside its build file).
    #[arg(long, value_name = "DIR")]
    pub leaf: PathBuf,

    /// The image the build selected (`-DNROS_IMAGE`). Absent, the leaf's own
    /// rule picks (one image, or `[system] default_images`).
    #[arg(long, value_name = "ID")]
    pub image: Option<String>,
}

#[derive(Debug, ClapArgs)]
pub struct TakeArgs {
    /// The image whose configure will CHECK the census: `<bringup>:<image>`,
    /// or a bare id when one bringup declares it. Usually a cross image
    /// (`demo_bringup:threadx`); the census itself is taken by the native
    /// image generated from the same launch file.
    ///
    /// With `--leaf`: the leaf's `[image.<id>]` the build selected
    /// (`-DNROS_IMAGE`), whose board decides whether a census is taken at all.
    // phase-530 W2 (M1).
    // phase-530 W6 (R42): `--model` names a workspace image's census instead.
    #[arg(
        long,
        value_name = "IMAGE",
        required_unless_present_any = ["leaf", "model"]
    )]
    pub image: Option<String>,

    /// Take the census of a standalone C/C++ leaf instead of a workspace image.
    ///
    /// A standalone leaf is a `system.toml` beside a `CMakeLists.txt`, with no
    /// bringup. Configures the leaf's own `src/` for the host board, builds
    /// it, and runs it in census mode. The census is written to
    /// `<leaf>/build/nros/census/leaf.census.json`, which is where
    /// `entity-facts --leaf` and `sizing-descriptor --from-leaf` read it.
    // Issue 1556 item 4.
    #[arg(long, value_name = "DIR")]
    pub leaf: Option<PathBuf>,

    /// In a build (`--build-step`): re-take the census beside this
    /// SystemModel -- a workspace image's -- through the host sibling's
    /// build step the last take recorded, without planning anything.
    // phase-530 W6, Ruling R42.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["leaf", "image"], requires = "build_step")]
    pub model: Option<PathBuf>,

    /// Workspace root. Defaults to the current directory.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// `--base-paths`, as `nros configure` takes it (issue 3121): the configure
    /// this take runs first, and its own package lookups, walk these roots.
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,

    /// Configure and build the host image offline: only crates already
    /// fetched are used.
    #[arg(long)]
    pub offline: bool,

    /// Decide, build nothing: print `producer <bringup>:<image>` for the host
    /// image this take would build, or only the reason there is nothing to
    /// take. A script that runs `take --offline` asks this first, so it can
    /// warm that image's cargo cache, because an `--offline` build can only
    /// use crates already fetched.
    // Issue 1848, the class of issue 0967.
    #[arg(long, conflicts_with = "leaf")]
    pub plan: bool,

    /// Give up on a census run that has not exited in this many seconds.
    #[arg(long, default_value = "60", value_name = "SECS")]
    pub timeout_secs: u64,

    /// This take runs as a build's census step, not before a configure: a
    /// host census build that fails is reported as a failed build, with the
    /// directory to look in.
    // phase-530 W6 (cmake/NanoRosCensusStep.cmake passes it).
    #[arg(long)]
    pub build_step: bool,

    /// Exit non-zero when this take changed the census's digest: the build
    /// running it read its knobs before the take, so it must not link.
    // phase-530 W6, Ruling R40: the step under a non-Ninja generator.
    #[arg(long, requires = "build_step")]
    pub fail_if_changed: bool,
}

#[derive(Debug, ClapArgs)]
pub struct PathArgs {
    /// The resolved SystemModel the census is of.
    #[arg(
        long,
        value_name = "PATH",
        required_unless_present_any = ["leaf", "image"],
        conflicts_with_all = ["leaf", "image"]
    )]
    pub model: Option<PathBuf>,

    /// Or a standalone leaf directory: the census `take --leaf` writes for it,
    /// which its configure reads.
    // Issue 1556.
    #[arg(long, value_name = "DIR", conflicts_with = "image")]
    pub leaf: Option<PathBuf>,

    /// Or a workspace image, `<bringup>:<image>` (a bare id when one bringup
    /// declares it): the census that image's build is sized from -- the one
    /// beside its model, its owned entry's, or its leaf's, whichever its
    /// build reads. An entry with several programs has one census each, one
    /// path per line. An image no census sizes is refused, with the reason.
    // Issue 3150.
    #[arg(long, value_name = "IMAGE")]
    pub image: Option<String>,

    /// With `--image`: the workspace root. Defaults to the current directory.
    #[arg(long, value_name = "DIR", requires = "image")]
    pub workspace: Option<PathBuf>,

    /// With `--image`: the workspace's source roots, as `nros build` takes
    /// them.
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,

    /// Refuse, naming the path, when the census is not on disk yet. Without
    /// it the path is printed either way: it is where the build puts it.
    #[arg(long)]
    pub must_exist: bool,

    /// Print the census's DIGEST file instead: what a host configure that
    /// read the census depends on, and what the census build step
    /// refreshes, write-if-changed.
    // phase-530 W6 (RFC-0120 D7).
    #[arg(long)]
    pub digest: bool,
}

#[derive(Debug, ClapArgs)]
pub struct RunArgs {
    /// The entry to census. Names the executable the workspace built and the
    /// census file this writes (`<build-dir>/nros/census/<entry>.json`).
    #[arg(long, value_name = "NAME")]
    pub entry: String,

    /// Workspace root. Defaults to the current directory.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// The build directory the workspace configured into.
    #[arg(long, default_value = "build", value_name = "DIR")]
    pub build_dir: PathBuf,

    /// The native entry binary, when it is not where the layouts below put it.
    #[arg(long, value_name = "PATH")]
    pub binary: Option<PathBuf>,

    /// The resolved SystemModel this entry was generated from. Its
    /// `meta.inputs` digests and its node packages become part of the
    /// census's provenance. Verified through the one model gate before it is
    /// read.
    // The one model gate is phase-460 W1.
    #[arg(long, value_name = "PATH")]
    pub model: Option<PathBuf>,

    /// Write the census here. Defaults to beside `--model`
    /// (`<model-dir>/<stem>.census.json`), which is where a cross configure of
    /// any entry generated from the same model looks; with no `--model`, to
    /// `<build-dir>/nros/census/<entry>.json`, which nothing reads but a
    /// person.
    // Issue 1419.
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,

    /// Give up on a census run that has not exited in this many seconds.
    ///
    /// A census run constructs components and exits; it never spins. A run
    /// that does not finish is a node whose constructor blocks, and a bounded
    /// wait reports that instead of hanging a build.
    // A blocking constructor is issue 0286's shape.
    #[arg(long, default_value = "60", value_name = "SECS")]
    pub timeout_secs: u64,

    /// Issue 2900 -- the source directories of a hand-written program the
    /// census is stale against, when the caller knows them: an owned entry's
    /// package and its workspace dependencies ([`owned_entry_closure`]). Not a
    /// flag; empty keeps the rules of `collect_inputs`.
    #[arg(skip)]
    pub program_dirs: Vec<PathBuf>,

    /// Issue 3038 -- the host image this census is taken with
    /// (`<bringup>:<image>`), recorded in its provenance, so a census whose
    /// producer is no longer the one the bringup declares is re-taken rather
    /// than read. Not a flag: `take --image` knows it; a bare `run` records
    /// none.
    #[arg(skip)]
    pub producer: Option<String>,
}

/// `nros ws entity-census check`.
///
/// The three documents are named rather than discovered, for the same reason
/// `run` takes `--binary`: this verb is what a recipe and a person both call,
/// and a check whose inputs are inferred cannot be reproduced by hand from the
/// line a build log printed.
// phase-463 W3. phase-463 W4 is the wave that wires it into `nros sync` with
// the freshness rules.
#[derive(Debug, ClapArgs)]
pub struct CheckArgs {
    /// The census a `run` wrote. Both the wrapped form and the recorder's own
    /// document are accepted. Defaults to the census of `--model`
    /// (`<model-dir>/<stem>.census.json`), which is where `run --model`
    /// writes it -- naming it here is for a census kept elsewhere.
    // Issue 1419.
    #[arg(long, value_name = "PATH")]
    pub census: Option<PathBuf>,

    /// The authored contract, `<bringup>/launch/<stem>.contract.yaml`.
    ///
    /// When it is omitted, the contract is the `*.contract.yaml` the model's
    /// own `meta.inputs` names.
    // phase-463 W4 made it OPTIONAL for one caller: a cross configure knows
    // the model and not the launch stem, and re-deriving the sidecar's name in
    // cmake would be a second spelling of a rule the model already records.
    #[arg(long, value_name = "PATH")]
    pub contract: Option<PathBuf>,

    /// `nros_entity_inventory.json`, the DERIVED third view. Optional: its
    /// absence costs the note that says what the pools were sized from, not
    /// the comparison.
    #[arg(long, value_name = "PATH")]
    pub inventory: Option<PathBuf>,

    /// The bringup's `system.toml`, which is where `[census.waive]` lives.
    #[arg(long, value_name = "PATH")]
    pub system_toml: Option<PathBuf>,

    /// The resolved SystemModel.
    ///
    /// Read only through the one model gate, so a refused or stale model
    /// refuses the check rather than quietly making it pass.
    // The one model gate is phase-460 W1.
    #[arg(long, value_name = "PATH")]
    pub model: Option<PathBuf>,

    /// Turn warnings into errors. The merge queue's setting: an `unobserved`
    /// row is honest in a workspace a person is editing and is a hole in a
    /// gate.
    #[arg(long)]
    pub strict: bool,

    /// Refuse to compare against a census that is absent or stale.
    ///
    /// Stale means the census no longer describes the code.
    ///
    /// This is what an RTOS image's configure passes. Without it a check is
    /// still honest about the two documents it was handed; with it, the check
    /// first asks whether the census is still a statement about THIS source,
    /// and `[census] on_missing` / `on_stale` in `system.toml` decide whether
    /// the answer stops the build.
    ///
    /// Freshness is content-addressed, never mtime-based (the rule
    /// `metadata_refresh` states and the reason it states it): touching a
    /// source file leaves a census fresh, and adding an entity does not.
    // phase-463 W4.
    #[arg(long)]
    pub require_fresh: bool,

    /// The workspace root the census's recorded input paths resolve against.
    /// Defaults to the current directory, which is what a person typing this
    /// verb in their workspace means.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// The entry this census is of. Used in the remedy line of a freshness
    /// refusal, so the message names the command that fixes it rather than
    /// the shape of the command.
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,
}

pub fn run(args: EntityCensusArgs) -> Result<()> {
    match args.command {
        Sub::Run(a) => run_census(a),
        Sub::Check(a) => check_census(a),
        Sub::Path(a) => census_path_verb(a),
        Sub::Take(a) => take_census_verb(a),
        Sub::Source(a) => {
            let source = crate::leaf_census::entity_source_of(&a.leaf, a.image.as_deref())?
                .unwrap_or(crate::leaf_census::EntitySource::Unstated);
            println!("{}", source.word());
            // Ruling R29 -- a leaf no rule can size is refused HERE too, so
            // a hook asking this question stops with the fixes named.
            match source.refusal(&a.leaf) {
                Some(why) => Err(eyre::eyre!("{why}")),
                None => Ok(()),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// issue 1419 -- `take`: the census a cross configure will ask for, produced
// before it asks
// ---------------------------------------------------------------------------

/// The one sibling that takes the census for `model_rel`: a HOST image of
/// the same bringup resolved from the same launch and arguments.
///
/// "Host" is read off the board descriptor's platform, never off the image
/// id or the board name -- an image is conventionally called `linux`, and a
/// convention is what issue 1397 found wrong when it was relied on. Several
/// host images can share one model (`linux`, `linux_cyclonedds`,
/// `linux_xrce` all resolve the default launch); their census is the same
/// statement about the same components, so the FIRST by id is taken and the
/// choice is stable -- a second producer for one census file would make the
/// file's recorded binary depend on which ran last.
fn census_producer_for<'a>(
    images: &'a [(
        String,
        PathBuf,
        String,
        crate::orchestration::image::ImageBlock,
    )],
    bringup: &str,
    model_rel: &str,
    is_host: &dyn Fn(&crate::orchestration::image::ImageBlock) -> bool,
) -> Option<&'a (
    String,
    PathBuf,
    String,
    crate::orchestration::image::ImageBlock,
)> {
    images.iter().find(|(b, dir, _, img)| {
        b == bringup && is_host(img) && image_model_rel(dir, img).is_ok_and(|rel| rel == model_rel)
    })
}

/// Whether `bringup` declares any HOST image at all. False is a board-only
/// bringup: no census producer can exist, whatever launch its images resolve
/// (GitHub #5405).
fn bringup_has_host_image(
    images: &[(
        String,
        PathBuf,
        String,
        crate::orchestration::image::ImageBlock,
    )],
    bringup: &str,
    is_host: &dyn Fn(&crate::orchestration::image::ImageBlock) -> bool,
) -> bool {
    images
        .iter()
        .any(|(b, _, _, img)| b == bringup && is_host(img))
}

/// The model an image is resolved into, relative to its bringup -- the same
/// call `nros build` makes for the same image.
/// RFC-0071 D19 — the image boots an OWNED entry from a bringup that declares
/// no `[[component]]` row and authors no launch, so configure generates no
/// launch for it (`ws::synthesise_bringup_launch`) and it has no SystemModel:
/// no contract, and nothing for a census to take or check. Both census sites
/// ask this before resolving the model.
pub(crate) fn owned_entry_without_model(
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
) -> bool {
    image.entry.is_some()
        && image.launch.is_none()
        && !bringup_dir.join("launch").is_dir()
        && nros_system_include::read_to_string(bringup_dir.join("system.toml"))
            .ok()
            .and_then(|t| crate::cmd::ws::component_rows(&t).ok())
            .is_some_and(|rows| rows.is_empty())
}

/// Issue 2482's rule, in one place: a derivation that failed for an image
/// [`owned_entry_without_model`] holds for failed only because it looked for
/// a model the image cannot have. Such an image states its sizes nowhere, so
/// the failure is [`NotDerived::NothingDeclared`]. Every reader that derives
/// from the image's model (the entity inventory, each west message-bound
/// seed) maps its failure through here.
///
/// [`NotDerived::NothingDeclared`]: crate::resolve::NotDerived::NothingDeclared
pub(crate) fn owned_entry_declares_nothing(
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
    nd: crate::resolve::NotDerived,
) -> crate::resolve::NotDerived {
    match nd {
        crate::resolve::NotDerived::Failed(why)
            if owned_entry_without_model(bringup_dir, image) =>
        {
            crate::resolve::NotDerived::NothingDeclared(why)
        }
        other => other,
    }
}

/// A standalone C/C++ leaf (its `system.toml` beside its own code, `root`
/// itself) that writes no `[[component]]` row and authors no launch, so
/// `nros sync` synthesises no launch for it and it has no SystemModel, and
/// whose image its own census sizes (the C/C++ default for a cross board,
/// `leaf_census::entity_source`). Its counts are derived on the leaf road --
/// `take --leaf` and the leaf's configure -- never from a model, so neither
/// the image-qualified census take nor the model resolve has anything to read.
/// `Some(the leaf)` when that holds.
// Issue 2735: both asked the model first, and under issue 2520's refusal that
// stopped every copied-out Zephyr C/C++ template before its census ran.
pub(crate) fn leaf_sized_without_model<'a>(
    root: &Path,
    bringup_dir: &'a Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
) -> Option<&'a Path> {
    let standalone = root == bringup_dir
        && nros_orchestration_ir::leaf_system::is_package_dir(bringup_dir)
        && image.launch.is_none()
        && !bringup_dir.join("launch").is_dir()
        && nros_system_include::read_to_string(bringup_dir.join("system.toml"))
            .ok()
            .and_then(|t| crate::cmd::ws::component_rows(&t).ok())
            .is_some_and(|rows| rows.is_empty());
    (standalone
        && crate::leaf_census::entity_source_of(bringup_dir, Some(image_id))
            .ok()
            .flatten()
            .is_some_and(crate::leaf_census::EntitySource::is_census))
    .then_some(bringup_dir)
}

fn image_model_rel(
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
) -> std::result::Result<String, String> {
    let args: Vec<(String, String)> = image
        .args
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    nros_orchestration_ir::model_location::launch_to_model_rel(
        bringup_dir,
        image.launch.as_deref(),
        &args,
    )
}

/// An image a census verb names, `<bringup>:<image>`, resolved the way
/// `nros build` resolves it, with the board catalog that says which boards
/// are the host. `take --image` and `path --image` both start here.
struct CensusImage {
    /// The workspace root, canonical.
    root: PathBuf,
    /// Every image of the workspace, as `plan::all_images` lists them.
    all: Vec<(
        String,
        PathBuf,
        String,
        crate::orchestration::image::ImageBlock,
    )>,
    bringup: String,
    bringup_dir: PathBuf,
    image_id: String,
    image: crate::orchestration::image::ImageBlock,
    nano_ros_root: PathBuf,
    catalog: crate::orchestration::board_descriptor::BoardCatalog,
}

impl CensusImage {
    fn resolve(workspace: Option<&Path>, base_paths: &[PathBuf], image: &str) -> Result<Self> {
        use crate::{
            builder::{discover, plan},
            orchestration::board_descriptor::BoardCatalog,
        };
        let root = match workspace {
            Some(w) => w.to_path_buf(),
            None => std::env::current_dir().wrap_err("no current directory")?,
        };
        let root = std::fs::canonicalize(&root)
            .wrap_err_with(|| format!("resolving workspace root {}", root.display()))?;

        let members = discover::cargo_members_or_walk(&root);
        let found =
            discover::discover_with(&root, base_paths, &members).map_err(|e| eyre::eyre!("{e}"))?;
        let bringups = crate::cmd::build::collect_images(&found.packages)?;
        let asked =
            plan::resolve(&bringups, &[image.to_string()]).map_err(|e| eyre::eyre!("{e}"))?;
        let (bringup, bringup_dir, image_id, image_block) = asked
            .into_iter()
            .next()
            .ok_or_else(|| eyre::eyre!("`{image}` resolved to no image"))?;

        let nano_ros_root =
            crate::orchestration::nano_ros_root::resolve(None, &root).ok_or_else(|| {
                eyre::eyre!("{}", crate::orchestration::nano_ros_root::not_found_help())
            })?;
        let pkg_dirs: Vec<PathBuf> = found.packages.iter().map(|p| p.dir.clone()).collect();
        let catalog = BoardCatalog::load_with_packages(&nano_ros_root, &pkg_dirs)
            .map_err(|e| eyre::eyre!("loading board descriptors: {e}"))?;
        Ok(Self {
            root,
            all: plan::all_images(&bringups),
            bringup,
            bringup_dir,
            image_id,
            image: image_block,
            nano_ros_root,
            catalog,
        })
    }
}

/// Whether `img` runs on the host: read off the board descriptor's platform,
/// never off the image id or the board name (issue 1397).
fn census_board_is_host(
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    img: &crate::orchestration::image::ImageBlock,
) -> bool {
    use crate::orchestration::board_descriptor::PlatformKind;
    img.board
        .as_deref()
        .and_then(|b| catalog.resolve(b, ""))
        .is_some_and(|d| d.platform == PlatformKind::Posix)
}

/// Issue 3150 -- which census a workspace image is sized from: the one
/// decision `take --image` acts on and `path --image` reports, so the two
/// cannot disagree about an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CensusRoad {
    /// The image boots the owned entry in this package, sized by the census
    /// of its program ([`owned_entry_census_applies_to`]).
    Owned(PathBuf),
    /// The image boots an owned entry, from a bringup with no component and
    /// no launch, that no census sizes: it has no model and no census.
    NoModel,
    /// The model road: the census beside the image's SystemModel.
    Model,
}

/// [`CensusRoad`] for `image` of the bringup at `bringup_dir`; `host` is
/// [`census_board_is_host`] of its board.
pub(crate) fn census_road(
    root: &Path,
    base_paths: &[PathBuf],
    bringup_dir: &Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    host: bool,
) -> Result<CensusRoad> {
    let owned = crate::cmd::build::owned_entry_dir(root, base_paths, image_id, image)?
        .filter(|d| owned_entry_census_applies_to(bringup_dir, d, host));
    Ok(match owned {
        Some(pkg) => CensusRoad::Owned(pkg),
        None if owned_entry_without_model(bringup_dir, image) => CensusRoad::NoModel,
        None => CensusRoad::Model,
    })
}

/// Issue 3150 -- the census files `<bringup>:<image_id>`'s build is sized
/// from, each placed by the function its taker writes it through: the
/// standalone leaf's ([`leaf_census_path`], asked first, as the build's
/// resolve asks [`leaf_sized_without_model`] first), the owned entry's
/// ([`owned_census_path`], or [`owned_program_census_path`] per program when
/// its last take ran several), or the model's ([`census_path_for_model`] of
/// the model `take` resolves). `Ok(Err(reason))` when no census sizes the
/// image. The files need not exist yet.
pub(crate) fn image_census_paths(
    root: &Path,
    base_paths: &[PathBuf],
    bringup: &str,
    bringup_dir: &Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    host: bool,
) -> Result<std::result::Result<Vec<PathBuf>, String>> {
    let q = crate::builder::plan::qualified(bringup, image_id);
    if let Some(leaf) = leaf_sized_without_model(root, bringup_dir, image_id, image) {
        return Ok(Ok(vec![leaf_census_path(leaf)]));
    }
    match census_road(root, base_paths, bringup_dir, image_id, image, host)? {
        CensusRoad::Owned(_) => Ok(Ok(match owned_programs(root, bringup, image_id) {
            Some(programs) => programs
                .iter()
                .map(|exe| owned_program_census_path(root, bringup, image_id, exe))
                .collect(),
            None => vec![owned_census_path(root, bringup, image_id)],
        })),
        CensusRoad::NoModel => {
            let entry = image.entry.as_deref().unwrap_or_default();
            Ok(Err(if host {
                format!(
                    "`{q}` is a host image that boots its owned entry `{entry}`, and a host \
                     image is sized by what its bringup declares, not by a census: it is the \
                     census producer. Its bringup opts in with `[system] entities = \"census\"`."
                )
            } else {
                format!(
                    "`{q}` boots its owned entry `{entry}`, which builds no \
                     `nano_ros_add_executable` program, from a bringup that declares no \
                     `[[component]]` and authors no launch: the image has no system model and \
                     no census sizes it."
                )
            }))
        }
        CensusRoad::Model => {
            let model_rel = image_model_rel(bringup_dir, image)
                .map_err(|e| eyre::eyre!("cannot resolve the launch of `{q}`: {e}"))?;
            let (model, _) =
                nros_orchestration_ir::model_location::ensure_model(bringup_dir, &model_rel)
                    .map_err(|e| eyre::eyre!("cannot resolve the SystemModel of `{q}`: {e}"))?;
            Ok(Ok(vec![census_path_for_model(&model)]))
        }
    }
}

/// `path`: where a census lives, one path per line.
fn census_path_verb(a: PathArgs) -> Result<()> {
    let censuses = match (&a.model, &a.leaf, &a.image) {
        (Some(model), _, _) => vec![census_path_for_model(model)],
        (None, Some(leaf), _) => vec![leaf_census_path(leaf)],
        (None, None, Some(image)) => {
            let ci = CensusImage::resolve(a.workspace.as_deref(), &a.sources.base_paths, image)?;
            let host = census_board_is_host(&ci.catalog, &ci.image);
            image_census_paths(
                &ci.root,
                &a.sources.base_paths,
                &ci.bringup,
                &ci.bringup_dir,
                &ci.image_id,
                &ci.image,
                host,
            )?
            .map_err(|why| eyre::eyre!("entity-census path: {why}"))?
        }
        (None, None, None) => {
            bail!("`path` needs --model <PATH>, --leaf <DIR> or --image <BRINGUP:IMAGE>")
        }
    };
    if a.must_exist
        && let Some(missing) = censuses.iter().find(|c| !c.is_file())
    {
        bail!(
            "entity-census path: no census at `{}` yet: the build that is sized from it takes it",
            missing.display()
        );
    }
    for census in &censuses {
        if a.digest {
            println!("{}", census_digest_path(census).display());
        } else {
            println!("{}", census.display());
        }
    }
    Ok(())
}

/// `take` typed by a person or a script: configure the project first, the
/// way `nros build` does (RFC-0120 D3), so the host image is planned from a
/// current tree. `nros build`'s and `nros configure`'s own take
/// ([`take_for_build`]) runs INSIDE a configure and calls [`take_census`]
/// directly -- a configure that re-entered itself would wait on its own lock.
fn take_census_verb(args: TakeArgs) -> Result<()> {
    if args.leaf.is_none()
        && !args.plan
        && let Some(image) = &args.image
    {
        let root = match &args.workspace {
            Some(w) => w.clone(),
            None => std::env::current_dir().wrap_err("no current directory")?,
        };
        crate::cmd::configure::ensure_current(
            &root,
            std::slice::from_ref(image),
            false,
            args.offline,
            // Issue 2279: a refusal names the command the reader typed.
            "ws entity-census take",
            // The census verb names no Zephyr workspace; the ladder decides.
            None,
            &args.sources.base_paths,
        )?;
    }
    take_census(args)
}

fn take_census(args: TakeArgs) -> Result<()> {
    use crate::builder::plan;

    if let Some(model) = &args.model {
        let ws = match &args.workspace {
            Some(w) => w.clone(),
            None => std::env::current_dir().wrap_err("no current directory")?,
        };
        return take_model_in_build(model, &ws, args.timeout_secs, args.fail_if_changed);
    }
    if let Some(leaf) = &args.leaf {
        if !args.fail_if_changed {
            return take_leaf_census(
                leaf,
                args.image.as_deref(),
                args.timeout_secs,
                args.build_step,
            );
        }
        let digest = census_digest_path(&leaf_census_path(leaf));
        let before = std::fs::read_to_string(&digest).ok();
        take_leaf_census(
            leaf,
            args.image.as_deref(),
            args.timeout_secs,
            args.build_step,
        )?;
        return refuse_if_digest_moved(&before, &std::fs::read_to_string(&digest).ok());
    }
    let image = args
        .image
        .clone()
        .ok_or_else(|| eyre::eyre!("`take` needs --image <bringup>:<image> or --leaf <dir>"))?;
    let base_paths = &args.sources.base_paths;
    let CensusImage {
        root,
        all,
        bringup,
        bringup_dir,
        image_id,
        image,
        nano_ros_root,
        catalog,
    } = CensusImage::resolve(args.workspace.as_deref(), base_paths, &image)?;
    let asked_q = plan::qualified(&bringup, &image_id);
    let is_host =
        |img: &crate::orchestration::image::ImageBlock| census_board_is_host(&catalog, img);

    // Issue 2433 -- an image whose program is an OWNED C/C++ entry (RFC-0071
    // D19) has no launch and no model: the census is of THAT entry, a host
    // build of its package run once, the way a standalone leaf's is
    // (maintainer ruling 2026-11-11). Only when the bringup declares no
    // component: an owned entry that boots the bringup's `[[component]]` rows
    // has a model, and its entities are the components', which the model
    // road below takes (`owned_entry_census_applies`).
    // User ruling 2026-12-02 -- a HOST image's owned entry too, when its
    // bringup opts in with `[system] entities = "census"`
    // (`owned_entry_census_applies_to`).
    let host = is_host(&image);
    // Issue 3150 -- the decision `path --image` reports, made once.
    let road = census_road(&root, base_paths, &bringup_dir, &image_id, &image, host)?;
    let owned = match &road {
        CensusRoad::Owned(pkg) => Some(pkg.clone()),
        CensusRoad::NoModel | CensusRoad::Model => None,
    };
    // Issue 2871 -- `runs_nano_ros = false` is a statement about an owned
    // entry's census on a cross board; on any other image it states something
    // false.
    if image.runs_nano_ros == Some(false) && (owned.is_none() || host) {
        return Err(runs_nano_ros_misplaced(&asked_q, &bringup_dir));
    }

    if host && owned.is_none() {
        crate::build_notes::detail_out(format!(
            "entity-census take {asked_q}: a host image is the census PRODUCER, and its own \
             configure checks nothing -- nothing to take"
        ));
        return Ok(());
    }

    if let Some(pkg) = owned {
        if args.plan {
            // Not a `producer` line: no host IMAGE is built, the package is.
            println!("owned-entry {}", pkg.display());
            return Ok(());
        }
        return take_owned_entry(
            &root,
            &pkg,
            &bringup,
            &bringup_dir,
            &image_id,
            &image,
            args.timeout_secs,
            args.build_step,
            &HostSteps::real(),
        );
    }

    // RFC-0071 D19 — an image that boots an OWNED entry from a bringup with no
    // `[[component]]` row and no launch of its own runs that entry's `main`:
    // configure generates no launch for it (`synthesise_bringup_launch`), so it
    // has no SystemModel, hence no contract and nothing for a census to
    // reconcile. Asking for the model anyway refused the pre-pass for every
    // such cross image.
    if road == CensusRoad::NoModel {
        crate::build_notes::detail_out(format!(
            "entity-census take {asked_q}: the image boots its owned entry `{}` and the \
             bringup declares no component, so there is no system model -- nothing to take",
            image.entry.as_deref().unwrap_or_default()
        ));
        return Ok(());
    }

    let model_rel = image_model_rel(&bringup_dir, &image)
        .map_err(|e| eyre::eyre!("cannot resolve the launch of `{asked_q}`: {e}"))?;
    let (model_path, _) =
        nros_orchestration_ir::model_location::ensure_model(&bringup_dir, &model_rel)
            .map_err(|e| eyre::eyre!("cannot resolve the SystemModel of `{asked_q}`: {e}"))?;

    // Same question the configure asks first, answered the same way.
    if discover_contracts(Some(&model_path)).is_empty() {
        crate::build_notes::detail_out(format!(
            "entity-census take {asked_q}: no contract -- `{}` folds in no `*.contract.yaml`, so \
             its configure has nothing for a census to reconcile",
            model_path.display()
        ));
        return Ok(());
    }

    // Issue 3038 -- the producer is looked up BEFORE the freshness answer is
    // acted on. A fresh census returned early while this lookup ran only on
    // the re-take path, so a bringup whose host twin was removed stayed green
    // on the census the twin left behind, and only a clean build dir said
    // `census missing`.
    let producer = census_producer_for(&all, &bringup, &model_rel, &is_host);
    let producer_q = producer.map(|(_, _, id, _)| plan::qualified(&bringup, id));
    let census_path = census_path_for_model(&model_path);
    let freshness = census_freshness(&census_path, &root);
    let parsed = std::fs::read_to_string(&census_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
    match reuse_decision(producer_q.as_deref(), &freshness, parsed.as_ref()) {
        Reuse::Keep => {
            write_census_digest(&census_path)?;
            crate::build_notes::detail_out(format!(
                "entity-census take {asked_q}: fresh -> {}",
                census_path.display()
            ));
            return Ok(());
        }
        Reuse::NoProducer => {
            // GitHub #5405 -- a board-only bringup (no host image at all) is a
            // supported shape: nothing in it can build the census binary, so the
            // census does not apply, and `nros build` says so as a note rather
            // than as a failed take.
            if !bringup_has_host_image(&all, &bringup, &is_host) {
                return Err(eyre::Report::new(NoHostImage {
                    image: asked_q.clone(),
                    bringup: bringup.clone(),
                }));
            }
            bail!(
                // See phase-463 W2.
                "`{asked_q}` is resolved from `{model_rel}`, whose contract its configure checks \
             against a census -- and bringup `{bringup}` declares no HOST image resolved from the \
             same launch and arguments to take one. Declare one beside it (`[image.linux] board \
             = \"linux\"`, with the same `launch`/`args`); the census binary IS a host build of \
             the same components.{}",
                if matches!(freshness, Freshness::Fresh) {
                    format!(
                        " A census is on disk (`{}`), but nothing this workspace declares could take \
                     it again, so a clean checkout could not build this image.",
                        census_path.display()
                    )
                } else {
                    String::new()
                }
            )
        }
        Reuse::Retake(Some(why)) => {
            crate::build_notes::detail_out(format!("entity-census take {asked_q}: {why}"));
        }
        Reuse::Retake(None) => {}
    }
    let Some((_, _, native_id, _)) = producer else {
        unreachable!("reuse_decision answers NoProducer when there is no producer");
    };
    let native_q = producer_q.unwrap_or_default();

    if args.plan {
        println!("producer {native_q}");
        return Ok(());
    }
    let entry = crate::builder::entry::package_name(native_id);
    println!("entity-census take {asked_q}: taking the census with `{native_q}` ({entry})");

    // RFC-0120 D1 (phase-530 W2) -- layer 0 builds the host sibling through
    // its HOST TOOL, never through `nros build` (layer 2): stages 1-4 plan it
    // in this process (the same `plan_builds` `nros configure` runs) and its
    // own cargo or CMake steps build it. ONE pass (RFC-0120 D4): the census
    // records the digest of the binary it ran, and a later build that moves
    // those bytes makes it stale, which the next configure retakes -- issue
    // 1252's "build to a fixed point first" was a loop around that.
    // `NROS_LEAF_CENSUS_HOST` marks the build as the census producer, which
    // every hook honours (RFC-0120 D1), so no hook it reaches configures this
    // project again while this configure holds its lock. For a workspace
    // entry it changes nothing else: its only other readers are the
    // standalone-leaf ones, which a generated entry never reaches. So this is
    // still the host image a person runs (`nros build <bringup>:linux` builds
    // into the same directory), built the same way.
    // RFC-0120 C3 -- the host toolchain, before the host image is planned:
    // the same check `take --leaf` makes, so a missing compiler is named
    // rather than surfacing as a CMake or cargo error (phase-530 W2, M5).
    let missing = crate::builder::preflight::check_host_toolchain(&root, Some(&nano_ros_root));
    if !missing.is_empty() {
        bail!(
            "`{asked_q}` is checked against a census, a HOST build of `{native_q}`, and this host \
             cannot build one.\n{}",
            crate::builder::preflight::report(&missing)
        );
    }
    let mut native_args =
        crate::cmd::configure::build_args(&root, &native_q, &None, false, args.offline);
    native_args.selection.sources.base_paths = base_paths.clone();
    let mut plans = crate::cmd::build::plan_builds(&native_args).wrap_err_with(|| {
        format!("planning the host image `{native_q}` the census is taken with")
    })?;
    // Issue 2960 -- the stack-floor facts, through the same helper `nros
    // build` arms its plans with, so the census build is configured like the
    // image a person builds.
    crate::cmd::build::arm_for_real_build(&mut plans, Some(&nano_ros_root), &root);
    // Issue 2386 -- the host image's own configure locates its answer through
    // its configure stamp, which a never-built workspace does not have yet:
    // record it from the plan just made, as its configure would. Recorded
    // BEFORE the plans are moved to the census tree below: the stamp is the
    // image's, and `nros build` reads it for `build/<coord>/cmake`.
    crate::cmd::configure::record_planned(&root, &native_q, &plans)
        .wrap_err_with(|| format!("recording the configure stamp of `{native_q}`"))?;
    // Issue 2960 (user ruling 2026-11-25, RFC-0120 D1 amended) -- the census
    // host build gets its OWN build tree. Under `NROS_LEAF_CENSUS_HOST` the
    // configure is a different program (the CAN mock, no resolved seed, no
    // census step), so building it into `build/<coord>/cmake` flipped that
    // tree between two programs: the next `nros build` relinked the binary
    // this census recorded, with different bytes on a runner, and the census
    // read stale.
    let build_dir =
        retarget_to_census_tree(&root, &mut plans)?.unwrap_or_else(|| root.join("build"));
    for p in &plans {
        let env = census_host_env();
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        crate::cmd::build::build_host_image(p, &env).wrap_err_with(|| {
            format!("building the host image `{native_q}`; no census can be taken without it")
        })?;
    }
    // Ruling R42 -- the BUILD step of what was just built, beside the census,
    // so the census step can re-take it during a build without a re-plan.
    let record = HostBuildRecord {
        workspace: root.clone(),
        build_dir: build_dir.clone(),
        entry: entry.clone(),
        steps: plans
            .iter()
            .filter_map(|p| p.handoff.as_ref())
            .map(|h| HostBuildStep {
                program: h.program.to_string_lossy().into_owned(),
                args: h
                    .args
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                cwd: h.cwd.clone(),
                env: h
                    .env
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.to_string_lossy().into_owned(),
                            v.to_string_lossy().into_owned(),
                        )
                    })
                    .chain(
                        census_host_env()
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v)),
                    )
                    .collect(),
            })
            .collect(),
    };
    let binary = locate_entry_binary(&build_dir, &entry).wrap_err_with(|| {
        format!(
            "the host build of `{native_q}` succeeded but left no `{entry}` binary under its \
             cmake or cargo image root"
        )
    })?;

    // Asked AGAIN, after the build. Before it, an unsynced workspace has no
    // `build/nros/models/` and `ensure_model` answers from its cache; the
    // build resolves the model into the workspace, which is the path the
    // cross configure reads -- so a census keyed by the first answer would
    // sit beside a model no configure opens.
    let (model_path, _) =
        nros_orchestration_ir::model_location::ensure_model(&bringup_dir, &model_rel)
            .map_err(|e| eyre::eyre!("cannot resolve the SystemModel of `{asked_q}`: {e}"))?;

    let census = census_path_for_model(&model_path);
    let taken = run_census(RunArgs {
        entry,
        workspace: Some(root.clone()),
        build_dir,
        binary: Some(binary),
        model: Some(model_path),
        out: None,
        timeout_secs: args.timeout_secs,
        program_dirs: Vec::new(),
        producer: Some(native_q.clone()),
    });
    if census.is_file() {
        write_host_build_record(&census, &record)?;
    }
    taken
}

/// A census asked of an image whose bringup declares no HOST image at all:
/// the census binary is a host build of the bringup's components, and a
/// board-only bringup has nothing to build it with. Not a failed take.
#[derive(Debug)]
pub(crate) struct NoHostImage {
    image: String,
    bringup: String,
}

impl std::fmt::Display for NoHostImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}`: no census taken -- bringup `{}` declares no host image, and the census binary \
             is a host build of the same components, so its contracts are not checked against a \
             census. To check them, declare a host image beside its board images \
             (`[image.linux] board = \"linux\"`, with the same `launch`/`args`); otherwise its \
             `[census]` policy decides what a missing census means",
            self.image, self.bringup
        )
    }
}

impl std::error::Error for NoHostImage {}

/// Issue 2137 -- `nros build`'s own `take`, for a CROSS image, before its
/// plan generates anything.
///
/// The same verb a person would type (`take --image <qual>`), so it does
/// nothing when there is nothing to do: a model with no contract, or a census
/// that is already fresh. It never fails the build itself. The CHECK that
/// follows (stage 4, or the cmake configure) is what decides, under the
/// bringup's `[census]` policy -- so a take that could not run (no host
/// sibling, a host build that failed) leaves the census missing and the check
/// refuses or warns exactly as it did before this ran, with this take's reason
/// printed above it.
pub(crate) fn take_for_build(root: &Path, base_paths: &[PathBuf], qualified: &str, offline: bool) {
    let args = TakeArgs {
        image: Some(qualified.to_string()),
        leaf: None,
        workspace: Some(root.to_path_buf()),
        sources: crate::cmd::build::BasePathsArgs {
            base_paths: base_paths.to_vec(),
        },
        offline,
        plan: false,
        model: None,
        timeout_secs: 60,
        build_step: false,
        fail_if_changed: false,
    };
    if let Err(e) = take_census(args) {
        if let Some(n) = e.downcast_ref::<NoHostImage>() {
            eprintln!("nros build:   {n}");
            return;
        }
        eprintln!(
            "nros build:   `{qualified}`: could not take its census ({e:#}); the census \
             check decides under the bringup's `[census]` policy"
        );
    }
}

/// Issue 2394 -- `nros configure --census`: take `qualified`'s census the way
/// `take --image` does, and FAIL when it cannot, because the user asked for it.
/// Plans the host image from a current tree first ([`take_census_verb`]).
pub(crate) fn take_for_configure(
    root: &Path,
    base_paths: &[PathBuf],
    qualified: &str,
    offline: bool,
) -> Result<()> {
    take_census_verb(TakeArgs {
        image: Some(qualified.to_string()),
        leaf: None,
        workspace: Some(root.to_path_buf()),
        sources: crate::cmd::build::BasePathsArgs {
            base_paths: base_paths.to_vec(),
        },
        offline,
        plan: false,
        model: None,
        timeout_secs: 60,
        build_step: false,
        fail_if_changed: false,
    })
}

/// Issue 2394 -- [`take_for_configure`] for a standalone C/C++ leaf.
pub(crate) fn take_leaf_for_configure(leaf: &Path, image: Option<&str>) -> Result<()> {
    take_leaf_census(leaf, image, 60, false)
}

/// Issue 2137 -- [`take_for_build`] for a STANDALONE C/C++ leaf whose
/// components take their entities from its census (`take --leaf`). Same
/// contract: a take that cannot run is reported, and the leaf's configure
/// decides.
pub(crate) fn take_leaf_for_build(leaf: &Path, image: &str) {
    if let Err(e) = take_leaf_census(leaf, Some(image), 60, false) {
        eprintln!(
            "nros build:   {}: could not take its census ({e:#}); its configure decides",
            leaf.display()
        );
    }
}

/// Issue 1419 -- the cargo road's census check, called from `nros build`
/// stage 4 for a CROSS cargo image.
///
/// The cmake road asks the same question at configure
/// (`_nros_entry_require_fresh_census` in `cmake/NanoRosEntry.cmake`); a cargo
/// image never configures, so before this nothing on its road compared its
/// contract with its code. Stage 4 is the one place that holds both the model
/// and the image before any compile, which is why the check is here and not in
/// a build script (a `build.rs` would be a fourth census reader and would fire
/// inside every incremental `cargo build`).
///
/// Same verb, same arguments, same policy as the configure: `--require-fresh`,
/// the model, the workspace root, the bringup's `system.toml` (`[census]`
/// policy + waivers), and the entry so the refusal names `take --image`. A
/// model with no contract passes with a note, exactly as there.
pub(crate) fn check_cargo_image(
    root: &Path,
    bringup_dir: &Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
) -> Result<()> {
    if owned_entry_without_model(bringup_dir, image) {
        crate::build_notes::detail_out(format!(
            "nros build:   {image_id}: boots its owned entry and declares no component -- \
             no system model, so no census to check"
        ));
        return Ok(());
    }
    let model_rel = image_model_rel(bringup_dir, image)
        .map_err(|e| eyre::eyre!("cannot resolve the launch of `{image_id}`: {e}"))?;
    let (model, _) =
        nros_orchestration_ir::model_location::ensure_model(bringup_dir, &model_rel)
            .map_err(|e| eyre::eyre!("cannot resolve the SystemModel of `{image_id}`: {e}"))?;
    let system_toml = bringup_dir.join("system.toml");
    check_census(CheckArgs {
        census: None,
        contract: None,
        inventory: None,
        system_toml: system_toml.is_file().then_some(system_toml),
        model: Some(model),
        strict: false,
        require_fresh: true,
        workspace: Some(root.to_path_buf()),
        entry: Some(crate::builder::entry::package_name(image_id)),
    })
}

/// Issue 1556 item 4 -- where a STANDALONE leaf's census lives: beside the
/// leaf's own build output, the one place every reader of the leaf
/// (`entity-facts --leaf`, `sizing-descriptor --from-leaf`) can name from the
/// leaf directory alone. A standalone leaf has no model to sit beside.
pub(crate) fn leaf_census_path(leaf: &Path) -> PathBuf {
    leaf.join("build")
        .join("nros")
        .join("census")
        .join("leaf.census.json")
}

/// The lock every `take --leaf` holds while it checks and rebuilds a leaf's
/// census (issue 2378). Beside `census-host`, never inside it: the host
/// configure owns that directory.
pub(crate) fn leaf_census_lock_path(leaf: &Path) -> PathBuf {
    leaf.join("build").join("census-host.lock")
}

/// phase-530 W6 (RFC-0120 D7) -- where a census's DIGEST lives: beside the
/// census (`leaf.census.json` -> `leaf.census.digest`). It is what a host
/// configure that read the census depends on (`CMAKE_CONFIGURE_DEPENDS`), and
/// what the census build step (`cmake/NanoRosCensusStep.cmake`) refreshes, so
/// one path serves the configure-time reader and the build edge.
pub(crate) fn census_digest_path(census: &Path) -> PathBuf {
    census.with_extension("digest")
}

/// phase-530 W6 (RFC-0120 D7) -- the digest of what a census SAYS: its
/// recorder document and whether the run completed, never its provenance.
///
/// Provenance (the binary's digest, the source trees) moves on every body
/// edit, and so do recorded source positions (`source` objects naming an
/// artifact and a line, the recorder's `trace`). None of them decides a knob,
/// so none of them may re-run a host configure: this digest moves when an
/// entity is added or removed, and only then.
pub(crate) fn census_entities_digest(census: &serde_json::Value) -> String {
    use sha2::Digest as _;
    fn strip(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(map) => {
                map.remove("trace");
                let positional = map
                    .get("source")
                    .is_some_and(|s| s.get("line").is_some() || s.get("artifact").is_some());
                if positional {
                    map.remove("source");
                }
                map.values_mut().for_each(strip);
            }
            serde_json::Value::Array(rows) => rows.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut said = census.get("census").unwrap_or(census).clone();
    strip(&mut said);
    let mut doc = serde_json::Map::new();
    doc.insert("census".into(), said);
    // THAT it is incomplete, never the prose reason (which names the binary's
    // path and exit status).
    doc.insert(
        INCOMPLETE_KEY.into(),
        serde_json::Value::Bool(census.get(INCOMPLETE_KEY).is_some_and(|v| !v.is_null())),
    );
    let doc = serde_json::Value::Object(doc);
    let mut h = sha2::Sha256::new();
    h.update(doc.to_string().as_bytes());
    format!("sha256:{:x}", h.finalize())
}

/// phase-530 W6 (RFC-0120 D7) -- write `census`'s digest beside it,
/// WRITE-IF-CHANGED: an unchanged digest keeps its mtime, so ninja's restat
/// of the census build step sees nothing new and no host configure re-runs.
/// Returns the digest file's path.
pub(crate) fn write_census_digest(census: &Path) -> Result<PathBuf> {
    let raw = std::fs::read_to_string(census)
        .wrap_err_with(|| format!("cannot read `{}`", census.display()))?;
    let doc: serde_json::Value = serde_json::from_str(&raw)
        .wrap_err_with(|| format!("`{}` is not JSON", census.display()))?;
    let path = census_digest_path(census);
    let text = format!("{}\n", census_entities_digest(&doc));
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        crate::atomic_file::atomic_write(&path, &text)
            .map_err(|e| eyre::eyre!("cannot write `{}`: {e}", path.display()))?;
    }
    Ok(path)
}

/// Ruling R40 (phase-530 W6) -- refuse the build whose census step moved
/// the digest. Under a non-Ninja generator that build checked its configure
/// dependencies BEFORE the step ran, so it holds the knobs of the entities
/// the code no longer has; the next build re-configures. No digest before
/// the take counts as moved.
pub(crate) fn refuse_if_digest_moved(
    before: &Option<String>,
    after: &Option<String>,
) -> Result<()> {
    if before.is_some() && before == after {
        return Ok(());
    }
    bail!(
        "entities changed; build again: this build read its pool sizes before the census \
         step re-took the census, so it must not link them. The next build re-configures \
         with the new counts."
    )
}

/// What a failed host census build says. `build_step`: the take is a build's
/// census step, so the leaf was counted before and the failure is in the
/// build (a compile error, say) -- not the configure-time diagnosis that its
/// sources call an RTOS API. `explicit` qualifies how the leaf came to be
/// counted by its census.
pub(crate) fn host_build_failure(
    leaf: &Path,
    build: &Path,
    step: &str,
    status: &str,
    build_step: bool,
    explicit: &str,
) -> String {
    if build_step {
        return format!(
            "{}: {step} of its host census build exited {status}. The census step re-takes \
             the census when a source moves, by building the leaf's sources for the HOST in \
             `{}`; that host census build failed, and its output is above (build it by hand \
             with `cmake --build {}`). Fix the build and build again.",
            leaf.display(),
            build.display(),
            build.display()
        );
    }
    format!(
        "{}: {step} of its host census build exited {status}.\n\
         This leaf is counted by its census{explicit}: its own sources, built for the HOST and \
         run in counting mode. Sources that call an RTOS API directly (a Zephyr `k_*` call, \
         say) cannot build for the host, so nothing can be counted. {}",
        leaf.display(),
        census_fixes(leaf)
    )
}

/// The two fixes a census-sized leaf that cannot be counted is offered. A
/// component-less leaf has no `[[component]]` to write either fix into: its
/// loose fix is `[system] entities = "defaults"`, and its tight one needs a
/// component first.
fn census_fixes(leaf: &Path) -> &'static str {
    let component_less = nros_orchestration_ir::leaf_system::read(leaf)
        .ok()
        .flatten()
        .is_some_and(|s| s.components.is_empty());
    if component_less {
        "It has no `[[component]]`, so either fix goes in its system.toml:\n  \
         [system] entities = \"defaults\"   (loose, written down: the crate defaults)\n  \
         a `[[component]]` with entities = [\"publisher:std_msgs/msg/String:/chatter\", \
         \"timer\"]   (tight: state what it creates)"
    } else {
        "Either fix is one line in its system.toml `[[component]]`:\n  \
         entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]   (tight: \
         state what it creates)\n  \
         entities = \"defaults\"   (loose, written down: the crate defaults)"
    }
}

/// Ruling R42 (phase-530 W6) -- the host sibling's BUILD step a workspace
/// take ran, recorded beside the census it produced, so the census step can
/// re-take that census during a build: rerun these steps (an incremental
/// `cmake --build` or `cargo build` of a build dir that already exists) and
/// the census run, and never re-plan the image. Planning is the configure's.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HostBuildRecord {
    pub(crate) workspace: PathBuf,
    pub(crate) build_dir: PathBuf,
    pub(crate) entry: String,
    pub(crate) steps: Vec<HostBuildStep>,
}

/// One recorded host-tool command.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HostBuildStep {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) env: Vec<(String, String)>,
}

/// `<stem>.census.json` -> `<stem>.census.host-build.json`.
pub(crate) fn host_build_record_path(census: &Path) -> PathBuf {
    census.with_extension("host-build.json")
}

pub(crate) fn write_host_build_record(census: &Path, rec: &HostBuildRecord) -> Result<()> {
    let path = host_build_record_path(census);
    let text = serde_json::to_string_pretty(rec).wrap_err("serialize the host build record")?;
    crate::atomic_file::atomic_write(&path, &text)
        .map_err(|e| eyre::eyre!("cannot write `{}`: {e}", path.display()))
}

pub(crate) fn read_host_build_record(census: &Path) -> Option<HostBuildRecord> {
    let raw = std::fs::read_to_string(host_build_record_path(census)).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Ruling R42 -- `take --model <m> --build-step`: the census step of a cross
/// WORKSPACE image. A fresh census writes its digest and returns. A stale one
/// is re-taken through the host sibling's recorded build step (incremental,
/// a host tool) and a census run; with no record (a census an older CLI
/// took) it refuses naming the `take` that records one. `fail_if_changed`:
/// Ruling R40, for a non-Ninja generator.
pub(crate) fn take_model_in_build(
    model: &Path,
    ws: &Path,
    timeout_secs: u64,
    fail_if_changed: bool,
) -> Result<()> {
    let has_contract = !discover_contracts(Some(model)).is_empty();
    // The same `[census]` policy the configure's `check` applies, from the
    // same file: the bringup's `system.toml`.
    let system_toml = crate::model_gate::infer_bringup_dir(model).map(|b| b.join("system.toml"));
    let policy = read_system_toml(system_toml.as_deref())?
        .and_then(|s| s.census)
        .unwrap_or_default();
    take_model_in_build_with(
        model,
        ws,
        timeout_secs,
        fail_if_changed,
        has_contract,
        &policy,
    )
}

/// What the census digest says for a model with no contract: a constant, so
/// it moves only when a contract appears or goes.
const NO_CONTRACT_DIGEST: &str = "no contract\n";

/// [`take_model_in_build`] with the contract question answered by the caller.
fn take_model_in_build_with(
    model: &Path,
    ws: &Path,
    timeout_secs: u64,
    fail_if_changed: bool,
    has_contract: bool,
    policy: &crate::orchestration::cargo_metadata_schema::SystemCensus,
) -> Result<()> {
    let census = census_path_for_model(model);
    let digest = census_digest_path(&census);
    let before = std::fs::read_to_string(&digest).ok();
    // Issue 2396 -- the first question `take --image` and the configure's
    // `check` ask, asked first here too: a model that folds in no contract
    // has nothing for a census to reconcile, fresh or stale. The step is
    // added before the configure's check can say so; without this a
    // never-taken census refused every build of a contract-less cross image
    // ("no host build is recorded"). The digest is still written (write if
    // changed): `nros_census_step` names it as a configure input and a
    // byproduct, and an input that never exists is dirty on every build.
    if !has_contract {
        if before.as_deref() != Some(NO_CONTRACT_DIGEST) {
            crate::atomic_file::atomic_write(&digest, NO_CONTRACT_DIGEST)
                .map_err(|e| eyre::eyre!("cannot write `{}`: {e}", digest.display()))?;
        }
        println!(
            "entity-census take --model {}: no contract -- nothing to take",
            model.display()
        );
        // No knob of this image was read from a census, so a digest that
        // appears (first build) or changes says nothing about the pool sizes
        // this build already read: never `--fail-if-changed` here.
        return Ok(());
    }
    let why = match census_freshness(&census, ws) {
        Freshness::Fresh => {
            let complete = std::fs::read_to_string(&census)
                .ok()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .is_some_and(|c| incomplete_reason(&c).is_none());
            if complete {
                write_census_digest(&census)?;
                println!("entity-census take --model {}: fresh", model.display());
                return refuse_if_moved_when(fail_if_changed, &before, &digest);
            }
            ("stale", "incomplete".to_string())
        }
        Freshness::Stale(why) => ("stale", why),
        Freshness::Missing(why) => ("missing", why),
    };
    let (what, why) = why;
    // Issue 2960 -- a record from before the census tree moved names the
    // image's own `build/<coord>/cmake`: re-running it would flip that tree to
    // the census variant again. It is no record at all, so this census is
    // re-taken (`take --image`, which `nros build` and the fixture prepass run
    // first) rather than rebuilt in place.
    let Some(rec) = read_host_build_record(&census).filter(|r| !record_names_shared_tree(r)) else {
        // Issue 2431 -- the configure's `check` lands a missing or stale
        // census as a WARNING when `[census] on_missing` / `on_stale` says
        // `warn`; the build step re-asked the question and refused it. Here
        // it answers the same way: the same warning, and the build goes on
        // with the pools the contract alone derived. The digest is a constant
        // per verdict (write if changed), because `nros_census_step` names it
        // as a configure input, and it says nothing about a census, so it is
        // never `--fail-if-changed`.
        let on = if what == "missing" {
            policy.on_missing
        } else {
            policy.on_stale
        };
        if !on.refuses() {
            let constant = format!("census {what}, [census] on_{what} = \"warn\"\n");
            if before.as_deref() != Some(constant.as_str()) {
                crate::atomic_file::atomic_write(&digest, &constant)
                    .map_err(|e| eyre::eyre!("cannot write `{}`: {e}", digest.display()))?;
            }
            return freshness_verdict(on, what, &why, None, Some(model));
        }
        bail!(
            "the census `{}` is stale ({}), and no host build is recorded beside it to re-take \
             it during a build.\n{}",
            census.display(),
            why.lines().next().unwrap_or(""),
            census_remedy(None, Some(model))
        );
    };
    for step in &rec.steps {
        let mut cmd = crate::builder::handoff::build_tool_command(&step.program);
        cmd.args(&step.args);
        if let Some(cwd) = &step.cwd {
            cmd.current_dir(cwd);
        }
        cmd.envs(step.env.iter().map(|(k, v)| (k, v)));
        let shown = format!("{} {}", step.program, step.args.join(" "));
        let status = cmd
            .status()
            .wrap_err_with(|| format!("running the host census build `{shown}`"))?;
        if !status.success() {
            bail!(
                "the census step re-takes `{}`'s census by rebuilding its host sibling, and \
                 `{shown}` exited {status}; its output is above. Fix the build and build again.",
                model.display()
            );
        }
    }
    let binary = locate_entry_binary(&rec.build_dir, &rec.entry)?;
    run_census(RunArgs {
        entry: rec.entry.clone(),
        workspace: Some(rec.workspace.clone()),
        build_dir: rec.build_dir.clone(),
        binary: Some(binary),
        model: Some(model.to_path_buf()),
        out: None,
        timeout_secs,
        program_dirs: Vec::new(),
        producer: None,
    })?;
    refuse_if_moved_when(fail_if_changed, &before, &digest)
}

fn refuse_if_moved_when(on: bool, before: &Option<String>, digest: &Path) -> Result<()> {
    if !on {
        return Ok(());
    }
    refuse_if_digest_moved(before, &std::fs::read_to_string(digest).ok())
}

/// Issue 1556 item 4 -- set on the HOST census configure of a standalone leaf.
///
/// The census producer must not be sized by what it is meant to replace: with
/// this set, the leaf's `system.toml` `entities` (and any census already on
/// disk) are not read, so the host build sizes its pools at the hosted
/// defaults and a component that creates more than its declaration says is
/// still recorded rather than stopped at a pool one short (issue 1419's
/// "census sized by the contract it checks", one road over).
pub(crate) const LEAF_CENSUS_HOST_ENV: &str = "NROS_LEAF_CENSUS_HOST";

/// GitHub #7296 -- the executor tables a census host's BOOT refuses on, at a
/// constant floor.
///
/// The census binary is the image's own entry, so before it records anything
/// it opens each sched task's executor, installs the contract-monitor tables
/// the entry bakes, and registers every node. Each of those tables is sized
/// from the sizing descriptor on a firmware build, and the census host build
/// names no descriptor (`NROS_LEAF_CENSUS_HOST`), so it took the crate
/// default instead: an image whose contract has 15 age rows refused at
/// `install_monitors` against the default 8, and its sched task failed before
/// its first node, so no census was taken and the board image could not be
/// sized. The construction floors in
/// `metadata_probe_cmake::construction_capacity_env` cover what a component's
/// constructor registers; these cover what the entry's boot does around it.
///
/// Constants, for the same reason those are: the census host runtime is
/// shared between takes, keyed on its cargo inputs, so a per-image number
/// would give every image its own runtime. All take
/// [`CENSUS_HOST_EXECUTOR_CEILING`], callback slots included: an age row
/// watches one subscription, which holds a callback slot, so no table can
/// usefully exceed the callback count; the node table is the exception
/// ([`CENSUS_HOST_NODE_FLOOR`]). An image the inventory derives past a floor
/// still takes its own count ([`CENSUS_HOST_DERIVED_FLOORS`]).
/// None of them changes what the census records: a larger table holds the
/// same entities.
///
/// `census_host_floors_every_descriptor_sized_executor_table` holds this list
/// to `nros-node`'s build script: every executor knob it sizes from the
/// descriptor is floored here or named in
/// `CENSUS_HOST_UNFLOORED_EXECUTOR_KNOBS` with the reason it cannot stop a
/// census.
pub(crate) const CENSUS_HOST_BOOT_TABLE_FLOORS: [(&str, usize); 5] = [
    ("NROS_EXECUTOR_MAX_CBS", CENSUS_HOST_EXECUTOR_CEILING),
    ("NROS_EXECUTOR_MAX_MONITORS", CENSUS_HOST_EXECUTOR_CEILING),
    (
        "NROS_EXECUTOR_MAX_AGE_MONITORS",
        CENSUS_HOST_EXECUTOR_CEILING,
    ),
    ("NROS_EXECUTOR_MAX_SC", CENSUS_HOST_EXECUTOR_CEILING),
    // Not the ceiling: the census executor's node table is sized to at least
    // the recorder's 64 (`nros_rmw::census::MAX_NODES`), and nros-rmw-cffi's
    // node table must hold every executor node (a compile-time assert in
    // nros-metadata), so a larger executor table alone does not build. A
    // derived count past 64 raises both (`census_host_raised_floors`).
    ("NROS_EXECUTOR_MAX_NODES", CENSUS_HOST_NODE_FLOOR),
];

/// The census host's node table: the recorder's own node count
/// (`nros_rmw::census::MAX_NODES`), which nros-rmw-cffi's node table already
/// holds in every census build.
pub(crate) const CENSUS_HOST_NODE_FLOOR: usize = 64;

/// Knobs that must move with a raised table, because another crate sizes a
/// table of its own that must hold it: nros-rmw-cffi's node table holds every
/// executor node (`NROS_RMW_MAX_NODES`).
const CENSUS_HOST_PAIRED_KNOBS: [(&str, &str); 1] =
    [("NROS_EXECUTOR_MAX_NODES", "NROS_RMW_MAX_NODES")];

/// GitHub #7402 -- the census host's executor tables, callback slots
/// included.
///
/// The census host build runs the WHOLE image, every node its launch tree
/// starts, in one executor. The metadata probe's 64 callback slots
/// (`PROBE_EXECUTOR_MAX_CBS`) are sized for ONE component, so an image whose
/// components together hold more than 64 (the L4 safety island's host image
/// holds 92) stopped at the 65th with `ExecutorFull` and no census was
/// taken. The inventory's derived count raises a table past this ceiling
/// ([`census_host_raised_floors`]), but only when the census configure
/// derived one, which a fresh workspace's first census does not: the
/// ceiling is what holds then. The executor's ready set is a multi-word
/// bitmap, so the count is not bounded at 64. 256 slots is ~4.5 MiB of host
/// arena at the action-client entry size, a host build that never reaches a
/// firmware image.
pub(crate) const CENSUS_HOST_EXECUTOR_CEILING: usize = 256;

/// GitHub #7296 -- the `nros-node` knobs sized from the descriptor that the
/// census host leaves at their build default, each with why that cannot stop
/// a census. Read only by that test, which is what holds it.
#[cfg(test)]
pub(crate) const CENSUS_HOST_UNFLOORED_EXECUTOR_KNOBS: [(&str, &str); 3] = [
    (
        "NROS_EXECUTOR_ACTION_CLIENTS",
        "with no descriptor it defaults to `NROS_EXECUTOR_MAX_CBS`, which the construction \
         floor sets, so every callback slot is budgeted at the action-client size",
    ),
    (
        "NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES",
        "a receive buffer, not a table: it refuses no registration, and the census exits \
         before the first spin takes a sample",
    ),
    (
        "NROS_EXECUTOR_PUBLISH_STAGE_BYTES",
        "a streamed publish's stack stage, not a table: it refuses no registration, and the \
         census publishes nothing",
    ),
];

/// GitHub #7402 -- each table the census host floors, with the inventory
/// variable that carries the image's own derived count for it.
///
/// The floors above are constants so that every census host build shares one
/// runtime, and a constant is wrong for an image that derives MORE: the L4
/// safety island's host image derives 92 callback slots (one node holds about
/// 40 subscriptions), its census host build ran at a 64 floor, and the
/// census aborted with `ExecutorFull` before it recorded anything. So the
/// census host build takes the LARGER of the floor and the derived count, per
/// table ([`census_host_raised_floors`], delivered by
/// `nros dev image entity-facts --census-host` from the configure's own
/// inventory). An image at or under every floor gets no raised row and keeps
/// the shared runtime's key; only a larger image pays for its own.
///
/// `census_host_floors_take_the_derived_count_or_say_why_not` holds every
/// floored knob to this list or to [`CENSUS_HOST_UNDERIVED_FLOORS`].
pub(crate) const CENSUS_HOST_DERIVED_FLOORS: [(&str, &str); 8] = [
    ("NROS_EXECUTOR_MAX_CBS", "NROS_DERIVED_EXECUTOR_MAX_CBS"),
    ("NROS_EXECUTOR_MAX_NODES", "NROS_DERIVED_EXECUTOR_MAX_NODES"),
    ("NROS_EXECUTOR_MAX_SC", "NROS_DERIVED_EXECUTOR_MAX_SC"),
    (
        "NROS_EXECUTOR_MAX_MONITORS",
        "NROS_DERIVED_EXECUTOR_MAX_MONITORS",
    ),
    (
        "NROS_EXECUTOR_MAX_AGE_MONITORS",
        "NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS",
    ),
    (
        "NROS_RUNTIME_MAX_CELL_ENTITIES",
        "NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES",
    ),
    ("NROS_PARAMS_MAX_PARAMETERS", "NROS_DERIVED_MAX_PARAMETERS"),
    (
        "NROS_PARAMS_MAX_NAME_BYTES",
        "NROS_DERIVED_MAX_PARAM_NAME_LEN",
    ),
];

/// GitHub #7402 -- floored knobs the inventory carries no derived count for,
/// each with why the floor alone stands. Read only by that test.
#[cfg(test)]
pub(crate) const CENSUS_HOST_UNDERIVED_FLOORS: [(&str, &str); 1] = [(
    "NROS_RUNTIME_MAX_CLASS_INSTANCES",
    "the inventory fragment carries no class-instance count (the descriptor's \
         `[image] class_instances` is the only producer); 16 nodes of one package in one \
         launch tree is the floor until the fragment states it",
)];

/// GitHub #7402 -- the census host build's raised rows: for each
/// [`CENSUS_HOST_DERIVED_FLOORS`] table whose derived count in `vars` (an
/// inventory fragment's `set()` values) is above its census floor,
/// `KNOB=<derived>`. In table order; a count at or under the floor, or absent,
/// gives no row.
pub(crate) fn census_host_raised_floors(
    vars: &std::collections::BTreeMap<String, String>,
) -> Vec<String> {
    let floors = census_host_env();
    CENSUS_HOST_DERIVED_FLOORS
        .iter()
        .filter_map(|(knob, derived)| {
            let floor: usize = floors.iter().find(|(k, _)| k == knob)?.1.parse().ok()?;
            let n: usize = vars.get(*derived)?.trim().parse().ok()?;
            (n > floor).then_some((*knob, n))
        })
        .flat_map(|(knob, n)| {
            std::iter::once(format!("{knob}={n}")).chain(
                CENSUS_HOST_PAIRED_KNOBS
                    .iter()
                    .filter(move |(k, _)| *k == knob)
                    .map(move |(_, paired)| format!("{paired}={n}")),
            )
        })
        .collect()
}

/// The environment every census host build runs under: the producer marker,
/// and the construction-capacity floor the metadata probe uses too
/// (`metadata_probe_cmake::construction_capacity_env`).
///
/// The census runs each component's constructor to count what it creates, so
/// a capacity must not be what stops it. The host build names no sizing
/// descriptor (it shares one runtime across takes), so without the floor its
/// runtime took the crate defaults and a component declaring more than 32
/// parameters failed at its 33rd declaration: "the parameter store is full
/// (32 slots, all nodes)". The floor is a constant, so the shared runtime
/// keeps one key whatever the component declares.
pub(crate) fn census_host_env() -> Vec<(&'static str, String)> {
    let restated = |k: &str| CENSUS_HOST_BOOT_TABLE_FLOORS.iter().any(|(n, _)| *n == k);
    std::iter::once((LEAF_CENSUS_HOST_ENV, "1".to_string()))
        // The probe's construction floors, except a table the census host
        // states at its own ceiling (the callback slots), so each knob is
        // stated once.
        .chain(
            crate::orchestration::metadata_probe_cmake::construction_capacity_env()
                .into_iter()
                .filter(move |(k, _)| !restated(k)),
        )
        .chain(
            CENSUS_HOST_BOOT_TABLE_FLOORS
                .iter()
                .map(|(k, v)| (*k, v.to_string())),
        )
        // A compact image's log format would stop the host build: the host
        // has no `.nros_log` placement (`PROBE_LOG_FORMAT`).
        .chain(std::iter::once({
            let (name, value) = crate::orchestration::metadata_probe_cmake::PROBE_LOG_FORMAT;
            (name, value.to_string())
        }))
        .collect()
}

/// Issue 2862 -- the name a bringup is keyed on (its census path, the
/// `<bringup>:<image>` qualifier): its package's `<name>`, else its
/// directory's. The two differ for a bringup laid out as
/// `src/test_bringup/unit_test` holding `unit_test_bringup`.
pub(crate) fn bringup_key(bringup_dir: &Path) -> String {
    nros_pkg_index::read_package_xml_name(&bringup_dir.join("package.xml")).unwrap_or_else(|_| {
        bringup_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// Issue 2433 -- whether an OWNED C/C++ entry is sized by its census: its
/// package builds a program with `nano_ros_add_executable`, which a host build
/// can run once. A typed carrier (`nros_components_register_node(... TYPED
/// DEPLOY <rtos>)`) and a package with no CMakeLists build no such program, so
/// they keep the road they had (the `owned_entry_without_model` arm below).
pub(crate) fn owned_entry_is_census_sized(pkg: &Path) -> bool {
    pkg.join("CMakeLists.txt").is_file() && leaf_executable_name(pkg).is_ok()
}

/// Issue 2433 -- whether an owned entry is sized by ITS census: it builds a
/// program ([`owned_entry_is_census_sized`]) AND its bringup declares no
/// `[[component]]` row.
///
/// The census of an owned entry exists because such an image has no model:
/// the bringup declares no component and authors no launch, so the entry's own
/// `main` is the whole program. A bringup that DOES declare components gives
/// the image a model, and a hand-written entry that boots it (a launch-only
/// `nano_ros_add_executable(... BRINGUP .. LAUNCH ..)`, which matches the
/// `<image>_entry` spelling `owned_entry_dir` looks for) creates no entity of
/// its own -- the components do, and the model road counts them. Taking the
/// entry's census there configures the package standalone for the host, which
/// a launch-only entry cannot do (it relies on the workspace that adds its
/// components), so every configure printed a failed host build for an image
/// that needed no census.
pub(crate) fn owned_entry_census_applies(bringup_dir: &Path, pkg: &Path) -> bool {
    owned_entry_is_census_sized(pkg)
        && !bringup_declares_components(bringup_dir)
        // GitHub #7847 -- `[system] entities = []` states the answer.
        && !bringup_states_no_entities(bringup_dir)
}

/// User ruling 2026-12-02 -- whether `image`'s owned entry `pkg` is sized by
/// its census. A cross image's is whenever [`owned_entry_census_applies`]
/// holds (issue 2433). A HOST image is the census's producer and is sized only
/// by what its bringup declares (issue 2904), unless the bringup opts in with
/// `[system] entities = "census"` ([`bringup_asks_census`]); then its owned
/// entry is counted the same way, by a host build of the package run once.
/// The one predicate every site that chooses the owned-entry census asks.
pub(crate) fn owned_entry_census_applies_to(bringup_dir: &Path, pkg: &Path, host: bool) -> bool {
    // GitHub #7847 -- `[system] entities = []` is the answer a census would
    // give, stated: nothing is built or run to read it.
    if bringup_states_no_entities(bringup_dir) {
        return false;
    }
    if !host {
        return owned_entry_census_applies(bringup_dir, pkg);
    }
    bringup_asks_census(bringup_dir)
        && (owned_entry_is_census_sized(pkg) || builds_ament_program(pkg))
        && !bringup_declares_components(bringup_dir)
}

/// User ruling 2026-12-02 -- a stock ament package that builds a program
/// (`add_executable(` / `ament_auto_add_executable(` in its own, unedited
/// `CMakeLists.txt`): the ported node the book's "Port a C++ node" keeps as it
/// is. On the HOST that program builds as written, so its census can be taken
/// the way a `nano_ros_add_executable` program's is; the host build's program
/// manifest names the executable (issue 2043). A cross board still needs
/// `nano_ros_add_executable` (the book's board step), so only the host opt-in
/// asks this.
fn builds_ament_program(pkg: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(pkg.join("CMakeLists.txt")) else {
        return false;
    };
    raw.lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .any(|l| {
            let l = l.trim_start();
            l.starts_with("add_executable(") || l.starts_with("ament_auto_add_executable(")
        })
}

/// User ruling 2026-12-02 -- does the bringup state `[system] entities =
/// "census"`? Read through the bringup schema
/// ([`crate::orchestration::cargo_metadata_schema::SystemToml`]); an
/// unreadable or unparseable file answers `false`, which is what it answered
/// before the word existed.
pub(crate) fn bringup_asks_census(bringup_dir: &Path) -> bool {
    use crate::orchestration::cargo_metadata_schema::{SystemEntities, SystemToml};
    nros_system_include::read_to_string(bringup_dir.join("system.toml"))
        .ok()
        .and_then(|t| toml::from_str::<SystemToml>(&t).ok())
        .is_some_and(|s| s.system.entities == Some(SystemEntities::Census))
}

/// Does the bringup state `[system] entities = []`: its owned entry's program
/// registers no ROS entity? Read like [`bringup_asks_census`].
// GitHub #7847.
pub(crate) fn bringup_states_no_entities(bringup_dir: &Path) -> bool {
    use crate::orchestration::cargo_metadata_schema::{SystemEntities, SystemToml};
    nros_system_include::read_to_string(bringup_dir.join("system.toml"))
        .ok()
        .and_then(|t| toml::from_str::<SystemToml>(&t).ok())
        .is_some_and(|s| s.system.entities == Some(SystemEntities::None))
}

/// Does the bringup's `system.toml` declare a `[[component]]` row? An
/// unreadable or unparseable file answers `false`, the old behaviour.
fn bringup_declares_components(bringup_dir: &Path) -> bool {
    nros_system_include::read_to_string(bringup_dir.join("system.toml"))
        .ok()
        .and_then(|t| crate::cmd::ws::component_rows(&t).ok())
        .is_some_and(|rows| !rows.is_empty())
}

/// Issue 2433 -- take the census of the owned entry `pkg` that image
/// `<bringup>:<image_id>` builds, and apply the bringup's `[census]
/// on_missing` to a take that fails.
///
/// Issue 2871 -- an image stating `runs_nano_ros = false` is not run: its
/// census is recorded EMPTY by statement ([`record_stated_empty_census`]).
/// Every other image keeps the refusal of a program that exits 0 in census
/// mode and writes nothing.
#[allow(clippy::too_many_arguments)]
fn take_owned_entry(
    root: &Path,
    pkg: &Path,
    bringup: &str,
    bringup_dir: &Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    timeout_secs: u64,
    build_step: bool,
    host: &HostSteps<'_>,
) -> Result<()> {
    let asked_q = crate::builder::plan::qualified(bringup, image_id);
    let system_toml = bringup_dir.join("system.toml");
    let not_taken = owned_census_not_taken_path(root, bringup, image_id);
    let taken = if image.runs_nano_ros == Some(false) {
        record_stated_empty_census(root, pkg, bringup, image_id, &system_toml)
    } else {
        take_owned_census(root, pkg, bringup, image_id, timeout_secs, build_step, host)
    };
    let Err(err) = taken else {
        // Issue 2806 -- a census now taken retires the record of one that
        // was not.
        if not_taken.is_file() {
            std::fs::remove_file(&not_taken)
                .wrap_err_with(|| format!("remove `{}`", not_taken.display()))?;
        }
        return Ok(());
    };
    // The bringup's `[census] on_missing` decides what a census that
    // could not be taken means, as it does for every other census.
    let policy = read_system_toml(Some(&system_toml))?
        .and_then(|s| s.census)
        .unwrap_or_default();
    let cause = format!("{err:#}").lines().next().unwrap_or("").to_string();
    let warning = owned_census_fallback(policy.on_missing, &asked_q, pkg, &system_toml, err)?;
    // Issue 2806 -- why, for the descriptor that refuses every count the
    // census would have stated (`sizing-descriptor --census-not-taken`).
    if let Some(dir) = not_taken.parent() {
        std::fs::create_dir_all(dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
    }
    crate::atomic_file::atomic_write(&not_taken, &format!("{cause}\n"))
        .map_err(|e| eyre::eyre!("cannot write `{}`: {e}", not_taken.display()))?;
    eprintln!("{warning}");
    Ok(())
}

/// Issue 2871 -- the refusal of `runs_nano_ros = false` on an image that is
/// not sized by the census of an owned entry: a host image, a generated
/// entry, or an owned entry whose bringup declares components all run
/// nano-ros, so the statement would be false.
fn runs_nano_ros_misplaced(asked_q: &str, bringup_dir: &Path) -> eyre::Report {
    eyre::eyre!(
        "`{asked_q}` states `runs_nano_ros = false` in `{}`, but the image is not sized by the \
         census of an owned entry: only a hand-written entry (`entry` or \
         `nano_ros_add_executable`) on a cross board, in a bringup that declares no \
         `[[component]]`, may state that its program never initialises nano-ros. A host \
         image, a generated entry and an entry that boots the bringup's components all run \
         nano-ros. Remove the line from `[image.<id>]`.",
        bringup_dir.join("system.toml").display()
    )
}

/// Issue 2871 -- whether the census at `path` was recorded by statement
/// (`runs_nano_ros = false`) rather than taken.
pub(crate) fn census_is_stated(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .is_some_and(|doc| doc.get("stated").is_some_and(serde_json::Value::is_string))
}

/// Issue 2871 (option (a), ruled 2026-11-23) -- record the EMPTY census of an
/// owned entry whose image states `runs_nano_ros = false`, without building
/// or running its program.
///
/// It is a census like any other to its readers: the wrapper schema, the
/// recorder schema version, no nodes, and provenance naming the package's
/// `CMakeLists.txt` and `src/` (when it has one) by absolute path, so every
/// reader checks it fresh as it does a taken one. `stated` says where the
/// statement is. The file is rewritten only when it changes, and its digest
/// is write-if-changed, so a configure that re-reads it re-runs nothing.
fn record_stated_empty_census(
    root: &Path,
    pkg: &Path,
    bringup: &str,
    image: &str,
    system_toml: &Path,
) -> Result<()> {
    let out = owned_census_path(root, bringup, image);
    let dir = out.parent().expect("the census path has a parent");
    std::fs::create_dir_all(dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
    let _census_lock = crate::file_lock::lock_exclusive_path(&out.with_extension("lock"))?;
    // ABSOLUTE paths, as a taken owned census records its binary: readers
    // resolve them against different roots (the package, the workspace the
    // configure stamp checks), and an absolute path reads the same from each.
    let rel = |p: &Path| -> String { p.to_string_lossy().into_owned() };
    let mut inputs = Vec::new();
    let src = pkg.join("src"); // source-root: package-src
    if src.is_dir() {
        inputs.push(Input {
            role: "source_tree",
            path: rel(&src),
            digest: crate::orchestration::metadata_refresh::source_digest(&src)?,
        });
    }
    let cml = pkg.join("CMakeLists.txt");
    inputs.push(Input {
        role: "build_file",
        path: rel(&cml),
        digest: file_digest(&cml)?,
    });
    let pkg_name = pkg
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let census = Census {
        schema: CENSUS_SCHEMA,
        entry: pkg_name.clone(),
        provenance: Provenance {
            tool: format!("nros-cli {}", env!("CARGO_PKG_VERSION")),
            inputs,
            producer: None,
        },
        stated: Some(format!(
            "`runs_nano_ros = false` under `[image.{image}]` in `{}`: the program never \
             initialises nano-ros, so it was not run",
            system_toml.display()
        )),
        incomplete: None,
        census: serde_json::json!({
            "version": crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION,
            "nodes": [],
        }),
    };
    let json = serde_json::to_string_pretty(&census).wrap_err("serialize census")?;
    if std::fs::read_to_string(&out).ok().as_deref() != Some(json.as_str()) {
        crate::atomic_file::atomic_write(&out, &json)
            .wrap_err_with(|| format!("cannot write `{}`", out.display()))?;
    }
    write_census_digest(&out)?;
    // One program, so any per-program list a past take left goes.
    record_owned_programs(root, bringup, image, &out, None)?;
    println!(
        "entity-census take {bringup}:{image}: `{pkg_name}` states `runs_nano_ros = false`, so \
         its census is empty and its program is not run -> {}",
        out.display()
    );
    Ok(())
}

/// Issue 2433 -- what an owned entry's census that could not be taken means.
/// `[census] on_missing = "refuse"` (the default) keeps the error. `"warn"`
/// turns it into the returned warning: the image builds without census sizing,
/// as an owned entry did before issue 2433, and the line names the image, the
/// package, the reason and the file that chose this.
fn owned_census_fallback(
    on_missing: crate::orchestration::cargo_metadata_schema::CensusPolicy,
    asked_q: &str,
    pkg: &Path,
    system_toml: &Path,
    err: eyre::Report,
) -> Result<String> {
    if on_missing.refuses() {
        return Err(err);
    }
    let pkg_name = pkg
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let reason = format!("{err:#}");
    Ok(format!(
        "warning: entity-census take {asked_q}: the census of the owned entry `{pkg_name}` \
         could not be taken ({}); `[census] on_missing = \"warn\"` in `{}`, so the image \
         builds without census sizing (its pools at their defaults)",
        reason.lines().next().unwrap_or(""),
        system_toml.display()
    ))
}

/// The executable a standalone leaf's `CMakeLists.txt` adds: the first
/// `nano_ros_add_executable(<name> ...)`. A leaf builds ONE image (RFC-0098
/// D3), and that call is how a C/C++ leaf names it.
fn leaf_executable_name(leaf: &Path) -> Result<String> {
    let raw = std::fs::read_to_string(leaf.join("CMakeLists.txt"))
        .wrap_err_with(|| format!("cannot read {}/CMakeLists.txt", leaf.display()))?;
    let code: String = raw
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let key = "nano_ros_add_executable(";
    let start = code.find(key).ok_or_else(|| {
        eyre::eyre!(
            "{}/CMakeLists.txt adds no `nano_ros_add_executable(<name> ...)`: a standalone \
             leaf's census is a run of the program it builds",
            leaf.display()
        )
    })? + key.len();
    let name: String = code[start..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if name.is_empty() {
        bail!(
            "{}/CMakeLists.txt: `nano_ros_add_executable(` names no target",
            leaf.display()
        );
    }
    Ok(name)
}

/// Issue 2043 -- where the host census build of a leaf states its program
/// (`_nros_census_program_write`, NanoRosLeafEntityFacts.cmake).
fn census_program_path(build: &Path) -> PathBuf {
    build.join("nros").join("census-program.txt")
}

/// A census program manifest: its `executable=` rows as `(name, binary)`
/// pairs, and its `source=` directories.
type CensusProgram = (Vec<(String, PathBuf)>, Vec<PathBuf>);

/// Issue 2043 -- read a census program manifest.
fn read_census_program(build: &Path) -> Result<CensusProgram> {
    let path = census_program_path(build);
    let raw = std::fs::read_to_string(&path)
        .wrap_err_with(|| format!("the host census build wrote no `{}`", path.display()))?;
    let mut exes = Vec::new();
    let mut sources = Vec::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("executable=") {
            if let Some((name, bin)) = rest.split_once('=') {
                exes.push((name.to_string(), PathBuf::from(bin)));
            }
        } else if let Some(dir) = line.strip_prefix("source=") {
            sources.push(PathBuf::from(dir));
        }
    }
    Ok((exes, sources))
}

/// Issue 2043 -- the binary a leaf's census runs, from the host build's
/// program manifest: its one executable, or the one a `[[component]] name`
/// names when it builds several.
fn census_program_binary(leaf: &Path, build: &Path) -> Result<PathBuf> {
    let (exes, _) = read_census_program(build)?;
    if let [(_, bin)] = exes.as_slice() {
        return Ok(bin.clone());
    }
    let names: Vec<String> = nros_orchestration_ir::leaf_system::read(leaf)
        .map_err(|e| eyre::eyre!(e))?
        .map(|s| s.components.into_iter().filter_map(|c| c.name).collect())
        .unwrap_or_default();
    let picked: Vec<&(String, PathBuf)> = exes.iter().filter(|(n, _)| names.contains(n)).collect();
    match picked.as_slice() {
        [(_, bin)] => Ok(bin.clone()),
        _ => bail!(
            "the host census build of {} has {} executables ({}); a census records ONE \
             program, so name it as the `[[component]] name` in system.toml",
            leaf.display(),
            exes.len(),
            exes.iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The file `CMAKE_PROJECT_INCLUDE` names in the host census build.
const CENSUS_PROJECT_INCLUDE: &str = "census-project-include.cmake";

// Issue 3109 -- the host a census build targets, stated once. The census run
// swaps in the recording backend, so the transport it links is never used,
// but it is linked and has to be provisioned: `nros setup --workspace` plans
// this pair whenever an image's census is taken on the host
// (`setup::census_host_plan`). The configure does not pass `NROS_RMW`: a leaf
// that sets its own keeps it, and every other one gets the root CMakeLists'
// default, which is `CENSUS_HOST_RMW` (`census_host_rmw_is_the_root_default`
// holds the two together).
/// The board a host census build targets.
pub(crate) const CENSUS_HOST_BOARD: &str = "linux";
/// The RMW a host census build links unless its leaf picks one.
pub(crate) const CENSUS_HOST_RMW: &str = "zenoh";

/// User ruling 2026-12-02 -- what the host census build of a STOCK ament
/// package ([`builds_ament_program`]) runs after its `project()`: the root a
/// ported ament workspace writes by hand (the book's "Port a C++ node", step
/// 2), so its unedited `find_package(rclcpp)` resolves to nano-ros's find
/// module and the program it builds links nano-ros, as it does in the
/// workspace that builds the image (`NanoRosWorkspace.cmake` includes the same
/// surface). Once: `project()` calls under nano-ros's own tree run this file
/// too, and the guard is inherited by every subdirectory.
const CENSUS_AMENT_ROOT: &str = "\
# A stock ament package: the root its ported workspace writes, once.
if(NOT _NROS_CENSUS_AMENT_ROOT)
    set(_NROS_CENSUS_AMENT_ROOT TRUE)
    set(NROS_PLATFORM posix)
    if(NOT NROS_RMW)
        set(NROS_RMW zenoh)
    endif()
    add_subdirectory(\"${NROS_REPO_DIR}\" nano_ros)
    include(\"${NROS_REPO_DIR}/cmake/NanoRosAmentSurface.cmake\")
endif()
";

/// Issue 2086 -- a Zephyr application's `CMakeLists.txt` opens with
/// `find_package(Zephyr ...)`, because Zephyr owns that build. The host census
/// build compiles the same sources for the host, where that call would either
/// fail (no Zephyr) or start a Zephyr build for some default board. So the
/// census build points `Zephyr_DIR` at a package that is found and does
/// nothing: `find_package` takes a `<Pkg>_DIR` that holds a config file before
/// it searches any hint. A leaf that never asks for Zephyr never reads it.
///
/// The stub defines none of what Zephyr does (`zephyr_interface`, `app`), so
/// `find_package(nano_ros)` takes its host arm, not its Zephyr one.
fn write_zephyr_census_stub(build: &Path, deps: &[ProbeDep], ament_root: bool) -> Result<PathBuf> {
    let dir = build.join("zephyr-census-stub");
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
    // See issue 2086.
    let text = "# GENERATED by `nros dev image entity-census take --leaf` -- do not edit.\n\
                # The host census build of a Zephyr application: `find_package(Zephyr)` is\n\
                # found and does nothing, so the application's own sources build for the host.\n\
                set(Zephyr_FOUND TRUE)\n";
    crate::atomic_file::atomic_write(&dir.join("ZephyrConfig.cmake"), text)
        .map_err(|e| eyre::eyre!("write `{}`: {e}", dir.display()))?;
    // RFC-0120 D4 -- Zephyr enables C (and ASM) before the application's
    // `project()`, so an application may name `LANGUAGES CXX` alone and still
    // reach `find_package(nano_ros)`, which needs C. The host census build has
    // no Zephyr, so it enables C after every `project()` instead.
    let mut include = String::from(
        "# GENERATED by `nros dev image entity-census take --leaf` -- do not edit.\n\
         if(NOT CMAKE_C_COMPILER_LOADED)\n    enable_language(C)\nendif()\n",
    );
    if ament_root {
        include.push_str(CENSUS_AMENT_ROOT);
    }
    include.push_str(&census_deps_cmake(deps));
    crate::atomic_file::atomic_write(&dir.join(CENSUS_PROJECT_INCLUDE), &include)
        .map_err(|e| eyre::eyre!("write `{}`: {e}", dir.display()))?;
    Ok(dir)
}

/// Issues 2899 and 2900 -- what an owned entry's census is built from: the
/// entry's package and the workspace packages it `<depend>`s on, transitively.
/// The SAME closure the C/C++ metadata probe adds (issue 2680,
/// [`probe_deps::workspace_deps`]), so the probe and the census cannot come to
/// disagree on what an entry needs. The host build adds these packages
/// (issue 2899) and the census is stale against each of their sources
/// (issue 2900).
pub(crate) fn owned_entry_closure(pkg: &Path) -> Result<Vec<ProbeDep>> {
    probe_deps::workspace_deps(pkg).map_err(|why| {
        eyre::eyre!(
            "the census of the owned entry `{}` cannot add its workspace dependencies: {why}",
            pkg.display()
        )
    })
}

/// Issue 2900 -- the directories an owned entry's census is stale against:
/// the entry's package, then each workspace package its census build adds.
pub(crate) fn owned_entry_dirs(pkg: &Path, deps: &[ProbeDep]) -> Vec<PathBuf> {
    std::iter::once(pkg.to_path_buf())
        .chain(deps.iter().map(|d| d.dir.clone()))
        .collect()
}

/// Issue 2900 -- the freshness inputs of a program whose source directories
/// the caller named: each directory's source tree, and the first one's
/// `CMakeLists.txt` and `package.xml` by name, so a stale verdict says which
/// file of the entry moved. The tree digest already covers both files; the
/// named rows are what a reader of the refusal sees.
fn program_inputs(
    dirs: &[PathBuf],
    rel: &dyn Fn(&Path) -> String,
    inputs: &mut Vec<Input>,
) -> Result<()> {
    for dir in dirs {
        inputs.push(Input {
            role: "source_tree",
            path: rel(dir),
            digest: crate::orchestration::metadata_refresh::source_digest(dir)?,
        });
    }
    if let Some(entry) = dirs.first() {
        for name in [OWNED_ENTRY_BUILD_FILE, "package.xml"] {
            let file = entry.join(name);
            if file.is_file() {
                inputs.push(Input {
                    role: "build_file",
                    path: rel(&file),
                    digest: file_digest(&file)?,
                });
            }
        }
    }
    Ok(())
}

/// The file an owned entry's census must record to be believed (issue 2900).
const OWNED_ENTRY_BUILD_FILE: &str = "CMakeLists.txt";

/// Issue 2900 -- whether the census at `path` records its entry's build file.
/// A census taken before that was an input records only the binary, so it
/// would read fresh after the very edit this issue is about; it is re-taken.
///
/// Issue 2983 -- and the row must be ABSOLUTE. A census that recorded it
/// relative to the entry package reads stale to every reader that resolves it
/// against another root (the configure stamp uses the project's), so it is
/// re-taken once rather than believed.
fn records_entry_build_file(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|c| c.get("provenance")?.get("inputs")?.as_array().cloned())
        .is_some_and(|rows| {
            rows.iter().any(|r| {
                r.get("role").and_then(serde_json::Value::as_str) == Some("build_file")
                    && r.get("path")
                        .and_then(serde_json::Value::as_str)
                        .map(Path::new)
                        .is_some_and(|p| {
                            p.is_absolute()
                                && p.file_name().is_some_and(|n| n == OWNED_ENTRY_BUILD_FILE)
                        })
            })
        })
}

/// Issue 2899 -- the lines of the census project include that add `deps`, as
/// the probe project does (issue 2680): once, after the TOP project's own
/// `project()` (the include runs after every `project()`, a dependency's
/// included), with `nano_ros` found first, dependencies in order. Each
/// dependency's directory is recorded so the census program walk counts its
/// sources but never runs an executable it builds: the program is the entry's.
fn census_deps_cmake(deps: &[ProbeDep]) -> String {
    if deps.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "# The owned entry's workspace <depend> closure, added once.\n\
         if(CMAKE_CURRENT_SOURCE_DIR STREQUAL CMAKE_SOURCE_DIR)\n\
         \x20   get_property(_nros_census_deps_added GLOBAL PROPERTY _NROS_CENSUS_DEPS_ADDED)\n\
         \x20   if(NOT _nros_census_deps_added)\n\
         \x20       set_property(GLOBAL PROPERTY _NROS_CENSUS_DEPS_ADDED TRUE)\n\
         \x20       find_package(nano_ros REQUIRED)\n",
    );
    for d in deps {
        let dir = d.dir.to_string_lossy().replace('\\', "/");
        let _ = writeln!(
            out,
            "        file(REAL_PATH \"{dir}\" _nros_census_dep_dir)\n\
             \x20       set_property(GLOBAL APPEND PROPERTY _NROS_CENSUS_DEP_DIRS \"${{_nros_census_dep_dir}}\")\n\
             \x20       add_subdirectory(\"{dir}\" \"nros-census-deps/{name}\")",
            name = d.name
        );
    }
    out.push_str("    endif()\nendif()\n");
    out
}

/// Issue 2805 -- the workspace's OWN interface packages, for the host census
/// build of a program inside a workspace (an owned entry, issue 2433).
///
/// The cross build configures the workspace's generated root, which puts
/// `<ws>/src` on `NROS_INTERFACE_SEARCH_PATH`
/// (`cmake_root::interface_search_path_cmake`). The census build configures
/// the program's package ALONE, so without this a `<depend>` on a workspace
/// message package (one that is not in the ament install) generated nothing
/// and the program's first `#include` of it failed. The same layering as the
/// generated root: the workspace's interface roots first (issue 3141), then
/// the caller's exported value. A program outside any workspace (a standalone
/// leaf) gets nothing. No `--base-paths`: the census's own workspace closure
/// ([`owned_entry_closure`]) walks the flagless root set, so its search path
/// does too.
fn census_interface_search_arg(src: &Path) -> Option<String> {
    let ws = crate::cmd::image_facts::workspace_root_from(src)?;
    crate::cmd::configure::owned_interface_search_arg(&ws, &[])
}

/// Issue 1556 item 4 -- `take --leaf`: the census of a standalone C/C++ leaf.
///
/// The SAME `src/` the cross image compiles, configured for the HOST board
/// (`-DNROS_LEAF_BOARD=linux`, which `nros ws leaf-system --board`
/// honours), built to its fixed point like a workspace's native image, and run
/// in census mode. Every input that decides what the program creates is the
/// cross image's own; only the board differs, and the board is not a fact the
/// census records.
fn take_leaf_census(
    leaf: &Path,
    image: Option<&str>,
    timeout_secs: u64,
    build_step: bool,
) -> Result<()> {
    take_leaf_census_with(leaf, image, timeout_secs, build_step, &HostSteps::real())
}

/// The two things `take --leaf` asks of the machine before it runs a census:
/// what of the host toolchain is missing, and the exit status of each host
/// cmake step (`configure`, `build`). A seam, so the refusals are testable
/// without a host that lacks a compiler or sources that fail to build.
pub(crate) struct HostSteps<'a> {
    /// `(project, nano_ros_root)`: the leaf the host build runs in, and the
    /// nano-ros tree whose index pins the store tools.
    pub missing: &'a dyn Fn(&Path, &Path) -> Vec<crate::builder::preflight::Missing>,
    pub run: &'a dyn Fn(&mut Command) -> std::io::Result<std::process::ExitStatus>,
}

impl HostSteps<'static> {
    fn real() -> Self {
        HostSteps {
            missing: &|project, root| {
                crate::builder::preflight::check_host_toolchain(project, Some(root))
            },
            run: &|cmd| cmd.status(),
        }
    }
}

/// The compiler variables a CMake configure EXPORTS to every process it
/// spawns. CMake sets `CC`/`CXX` (and `ASM` when that language is enabled) to
/// the compiler it chose, so a census taken from a CROSS leaf's
/// `find_package(nano_ros)` hook inherits the cross compiler, and the host
/// census build's `project()` fails its compiler check (measured:
/// `arm-none-eabi-gcc` linking a host test program, `undefined reference to
/// _exit`). The census build is for the HOST, so it never takes them.
const CROSS_COMPILER_ENV: [&str; 3] = ["CC", "CXX", "ASM"];

/// A `cmake` command for the HOST census build, with the enclosing
/// configure's compiler variables ([`CROSS_COMPILER_ENV`]) removed.
fn host_cmake() -> Command {
    let mut cmd = crate::builder::handoff::build_tool_command("cmake");
    for var in CROSS_COMPILER_ENV {
        cmd.env_remove(var);
    }
    cmd
}

/// This process's `PATH` with `dir` in front, for a child that must find a
/// store program by bare name.
fn prepend_path(dir: &Path) -> Option<std::ffi::OsString> {
    let rest = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&rest)))
        .ok()
}

/// [`take_leaf_census`] over an injected [`HostSteps`].
pub(crate) fn take_leaf_census_with(
    leaf: &Path,
    image: Option<&str>,
    timeout_secs: u64,
    build_step: bool,
    host: &HostSteps<'_>,
) -> Result<()> {
    let leaf = std::fs::canonicalize(leaf)
        .wrap_err_with(|| format!("resolving leaf {}", leaf.display()))?;
    if !leaf.join("CMakeLists.txt").is_file()
        || !leaf
            .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
            .is_file()
    {
        bail!(
            "{} is not a standalone C/C++ leaf (a `system.toml` beside a `CMakeLists.txt`)",
            leaf.display()
        );
    }
    // RFC-0120 D4 -- the ONE rule decides whether this leaf is counted by its
    // census at all (`entities = "census"`, or the C/C++ default). A leaf
    // that declares its entities, writes `"defaults"`, or is a host image has
    // nothing to take, so every caller may ask unconditionally.
    let source = crate::leaf_census::entity_source_of(&leaf, image)?
        .unwrap_or(crate::leaf_census::EntitySource::Unstated);
    if let Some(why) = source.refusal(&leaf) {
        bail!("{why}");
    }
    if !source.is_census() {
        println!(
            "entity-census take --leaf {}: entities are `{}`, not counted by a census -- nothing \
             to take",
            leaf.display(),
            source.word()
        );
        return Ok(());
    }
    // Issue 2043 -- a ported ament workspace names no executable in its own
    // `CMakeLists.txt`; the host build's program manifest does, after it.
    let named = leaf_executable_name(&leaf);
    let out = leaf_census_path(&leaf);
    // Issue 2378 -- `census-host` is per LEAF, and a fixture lane configures
    // several ROWS of one leaf at once (the Zephyr pool runs 24), each taking
    // the census from its own configure. Two takers rebuilding one stale
    // census-host delete each other's try_compile files mid-configure. The
    // lock spans the freshness check AND the rebuild, so a second taker waits
    // and then finds the census fresh. Its own file, not the configure lock:
    // a configure that holds that one may be the caller. The host build
    // cannot re-enter (`NROS_LEAF_CENSUS_HOST` stops every hook).
    let _census_lock = crate::file_lock::lock_exclusive_path(&leaf_census_lock_path(&leaf))?;
    if let Freshness::Fresh = census_freshness(&out, &leaf) {
        let complete = std::fs::read_to_string(&out)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .is_some_and(|c| incomplete_reason(&c).is_none());
        if complete {
            // phase-530 W6 -- a census taken before the digest existed gets
            // one now, so the census build step has a file to restat.
            write_census_digest(&out)?;
            crate::build_notes::detail_out(format!(
                "entity-census take --leaf {}: fresh -> {}",
                leaf.display(),
                out.display()
            ));
            return Ok(());
        }
    }

    let explicit = match source {
        crate::leaf_census::EntitySource::Census { explicit: false } => {
            " (the default for a C/C++ leaf that states no `entities`)"
        }
        _ => "",
    };
    census_host_program(
        &HostProgram {
            src: &leaf,
            workspace_deps: &[],
            freshness_dirs: Vec::new(),
            ament_root: false,
            build: leaf.join("build").join("census-host"),
            out,
            named,
            what: format!(
                "{}: its entities are counted by its census, a HOST build of its sources,",
                leaf.display()
            ),
            explicit,
            run_failure: &|| census_run_failure(&leaf, explicit),
            per_program: None,
        },
        timeout_secs,
        build_step,
        host,
    )
    .map(|_| ())
}

/// The directory every census record of bringup `bringup`'s owned entries
/// lives in: `<root>/build/nros/census/owned/<bringup>`. The one spelling the
/// placers below share.
fn owned_census_dir(root: &Path, bringup: &str) -> PathBuf {
    root.join("build")
        .join(CENSUS_DIR)
        .join("owned")
        .join(bringup)
}

/// Issue 2433 -- where the census of an OWNED entry's image lives: under the
/// workspace's build directory, keyed by bringup and image, since the owned
/// package is a source directory and several images may build it.
pub(crate) fn owned_census_path(root: &Path, bringup: &str, image: &str) -> PathBuf {
    owned_census_dir(root, bringup).join(format!("{image}.census.json"))
}

/// phase-583 (RFC-0071 D20) -- the census of ONE program of an owned entry
/// that builds several: `owned/<bringup>/<image>/<exe>.census.json`, beside
/// the one-program `<image>.census.json`.
pub(crate) fn owned_program_census_path(
    root: &Path,
    bringup: &str,
    image: &str,
    exe: &str,
) -> PathBuf {
    owned_census_dir(root, bringup)
        .join(image)
        .join(format!("{exe}.census.json"))
}

/// phase-583 -- the programs the last take of an owned entry with several
/// programs ran, one per line: `owned/<bringup>/<image>.programs`. Absent for
/// an entry with one program.
pub(crate) fn owned_programs_path(root: &Path, bringup: &str, image: &str) -> PathBuf {
    owned_census_dir(root, bringup).join(format!("{image}.programs"))
}

/// Issue 2806 -- the record of a census the last take could NOT take, under
/// `[census] on_missing = "warn"`: `owned/<bringup>/<image>.not-taken`,
/// holding the take's first error line. A successful take removes it.
pub(crate) fn owned_census_not_taken_path(root: &Path, bringup: &str, image: &str) -> PathBuf {
    owned_census_dir(root, bringup).join(format!("{image}.not-taken"))
}

/// Issue 2806 -- why the last take did not take the census of `image`, or
/// `None` when it did (or never ran).
pub(crate) fn owned_census_not_taken(root: &Path, bringup: &str, image: &str) -> Option<String> {
    let raw = std::fs::read_to_string(owned_census_not_taken_path(root, bringup, image)).ok()?;
    let cause = raw.trim();
    (!cause.is_empty()).then(|| cause.to_string())
}

/// phase-583 -- the program list [`owned_programs_path`] holds, or `None`
/// when the entry's last take ran one program.
pub(crate) fn owned_programs(root: &Path, bringup: &str, image: &str) -> Option<Vec<String>> {
    let raw = std::fs::read_to_string(owned_programs_path(root, bringup, image)).ok()?;
    let programs: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    (programs.len() > 1).then_some(programs)
}

/// Issue 2433 -- take the census of the owned entry `pkg` that image
/// `<bringup>:<image>` builds: [`census_host_program`] over the package, the
/// leaf road's host build, keyed by image. A current, complete census returns
/// at once.
pub(crate) fn take_owned_census(
    root: &Path,
    pkg: &Path,
    bringup: &str,
    image: &str,
    timeout_secs: u64,
    build_step: bool,
    host: &HostSteps<'_>,
) -> Result<()> {
    let out = owned_census_path(root, bringup, image);
    let dir = out.parent().expect("the census path has a parent");
    std::fs::create_dir_all(dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
    // Two configures of one image's coordinate take it at once; the lock spans
    // the freshness check and the rebuild, as `take --leaf`'s does.
    let _census_lock = crate::file_lock::lock_exclusive_path(&out.with_extension("lock"))?;
    let q = format!("{bringup}:{image}");
    // phase-583 -- an entry whose last take ran several programs is fresh
    // when every one of their censuses is current and complete.
    if let Some(programs) = owned_programs(root, bringup, image) {
        let each: Vec<PathBuf> = programs
            .iter()
            .map(|exe| owned_program_census_path(root, bringup, image, exe))
            .collect();
        let all_fresh = each.iter().all(|c| {
            matches!(census_freshness(c, pkg), Freshness::Fresh)
                && records_entry_build_file(c)
                && std::fs::read_to_string(c)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .is_some_and(|v| incomplete_reason(&v).is_none())
        });
        if all_fresh {
            for c in &each {
                write_census_digest(c)?;
            }
            crate::build_notes::detail_out(format!(
                "entity-census take {q}: fresh -> {} programs ({})",
                programs.len(),
                programs.join(", ")
            ));
            return Ok(());
        }
    } else if let Freshness::Fresh = census_freshness(&out, pkg)
        && records_entry_build_file(&out)
    {
        let complete = std::fs::read_to_string(&out)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .is_some_and(|c| incomplete_reason(&c).is_none());
        if complete {
            write_census_digest(&out)?;
            crate::build_notes::detail_out(format!(
                "entity-census take {q}: fresh -> {}",
                out.display()
            ));
            return Ok(());
        }
    }
    println!(
        "entity-census take {q}: taking the census of its owned entry `{}`",
        pkg.display()
    );
    let pkg_name = pkg
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let deps = owned_entry_closure(pkg)?;
    let ran = census_host_program(
        &HostProgram {
            src: pkg,
            workspace_deps: &deps,
            freshness_dirs: owned_entry_dirs(pkg, &deps),
            ament_root: !owned_entry_is_census_sized(pkg) && builds_ament_program(pkg),
            build: root
                .join("build")
                .join("nros")
                .join("census-host")
                .join(bringup)
                .join(image),
            out: out.clone(),
            named: leaf_executable_name(pkg),
            what: format!(
                "`{q}` builds the owned entry `{pkg_name}`, which is sized by its census, a HOST \
                 build of its sources,"
            ),
            // issue 2433: owned entries on a cross board are census-sized.
            explicit: " (an owned entry on a cross board)",
            per_program: Some(&|exe| owned_program_census_path(root, bringup, image, exe)),
            // Issue 2871 -- the remedy for a program that never initialises
            // nano-ros is `runs_nano_ros = false`, named below.
            run_failure: &|| {
                format!(
                    "`{q}`: the census RUN of the owned entry `{pkg_name}`'s host build failed \
                     (the run's own error is below). A census runs the program on the host and \
                     records the ROS entities it registers, so its `main` has to reach its first \
                     blocking call there. A program that never initialises nano-ros has no \
                     census to write: state `runs_nano_ros = false` under `[image.{image}]` and \
                     its census is recorded empty without running it."
                )
            },
        },
        timeout_secs,
        build_step,
        host,
    )?;
    record_owned_programs(root, bringup, image, &out, ran.as_deref())
}

/// phase-583 -- after a take, record which programs it ran: several get the
/// program list and lose any one-program census left from before; one program
/// loses any list left from before. So the readers never see both shapes.
fn record_owned_programs(
    root: &Path,
    bringup: &str,
    image: &str,
    single: &Path,
    ran: Option<&[String]>,
) -> Result<()> {
    let list = owned_programs_path(root, bringup, image);
    match ran {
        Some(programs) => {
            crate::atomic_file::atomic_write(&list, &format!("{}\n", programs.join("\n")))
                .map_err(|e| eyre::eyre!("cannot write `{}`: {e}", list.display()))?;
            for stale in [single.to_path_buf(), census_digest_path(single)] {
                if stale.is_file() {
                    std::fs::remove_file(&stale)
                        .wrap_err_with(|| format!("remove `{}`", stale.display()))?;
                }
            }
        }
        None => {
            if list.is_file() {
                std::fs::remove_file(&list)
                    .wrap_err_with(|| format!("remove `{}`", list.display()))?;
            }
        }
    }
    Ok(())
}

/// What a census of a hand-written program needs to know about it: a
/// standalone leaf's (`take --leaf`) or an OWNED entry's (issue 2433).
pub(crate) struct HostProgram<'a> {
    /// The CMake project the host build configures.
    pub src: &'a Path,
    /// Where the host build goes.
    pub build: PathBuf,
    /// Where the census is written.
    pub out: PathBuf,
    /// The executable the project names, when it names one.
    pub named: Result<String>,
    /// How a refusal names the program (`<dir>: its entities are counted by
    /// its census, a HOST build of its sources,`).
    pub what: String,
    /// Why it is counted by a census, for the build-failure text.
    pub explicit: &'a str,
    /// What a failed census RUN is told, on top of the run's own error.
    pub run_failure: &'a dyn Fn() -> String,
    /// phase-583 (RFC-0071 D20) -- where the census of each program goes when
    /// the host build states SEVERAL: every program is run, into its own file.
    /// `None` keeps the leaf road's rule (`named`, then the manifest's one
    /// executable).
    pub per_program: Option<&'a dyn Fn(&str) -> PathBuf>,
    /// Issue 2899 -- the workspace packages the host build adds before the
    /// program's own sources ([`owned_entry_closure`]). Empty on the leaf
    /// road, whose CMakeLists adds what it needs itself.
    pub workspace_deps: &'a [ProbeDep],
    /// Issue 2900 -- the directories the census is stale against
    /// ([`RunArgs::program_dirs`]). Empty on the leaf road, whose own rules
    /// keep its `system.toml` out of them.
    pub freshness_dirs: Vec<PathBuf>,
    /// User ruling 2026-12-02 -- the program is a stock ament package's
    /// ([`builds_ament_program`]), whose own `CMakeLists.txt` names no
    /// nano-ros: the census build gives it the root its workspace would
    /// ([`CENSUS_AMENT_ROOT`]).
    pub ament_root: bool,
}

/// phase-583 W4 -- the programs the host census build states,
/// when it states more than one. A census runs one program, so an owned entry
/// that builds several would be sized from one of them; the caller refuses.
fn several_census_programs(build: &Path) -> Option<Vec<String>> {
    let (exes, _) = read_census_program(build).ok()?;
    (exes.len() > 1).then(|| exes.into_iter().map(|(n, _)| n).collect())
}

/// The host build and run every census of a hand-written program shares:
/// configure `src` for the host, build it, run the program it names with
/// `$NROS_CENSUS_OUT`. ONE spelling for the leaf road and the owned-entry road
/// (issue 2433), so the two cannot come to build the census differently.
pub(crate) fn census_host_program(
    p: &HostProgram<'_>,
    timeout_secs: u64,
    build_step: bool,
    host: &HostSteps<'_>,
) -> Result<Option<Vec<String>>> {
    let src = p.src;
    let build = &p.build;
    let root = crate::orchestration::nano_ros_root::resolve(None, src)
        .ok_or_else(|| eyre::eyre!("{}", crate::orchestration::nano_ros_root::not_found_help()))?;
    // RFC-0120 C3 -- the host toolchain, before anything is configured, so a
    // missing compiler is named rather than surfacing as a CMake error.
    let missing = (host.missing)(src, &root);
    if !missing.is_empty() {
        bail!(
            "{} and this host cannot build one.\n{}",
            p.what,
            crate::builder::preflight::report(&missing)
        );
    }
    let zephyr_stub = write_zephyr_census_stub(build, p.workspace_deps, p.ament_root)?;
    let refused = |step: &str, status: std::process::ExitStatus| {
        eyre::eyre!(
            "{}",
            host_build_failure(
                src,
                build,
                step,
                &status.to_string(),
                build_step,
                p.explicit
            )
        )
    };
    let mut configure = host_cmake();
    configure
        .arg("-S")
        .arg(src)
        .arg("-B")
        .arg(build)
        .arg("-G")
        .arg("Ninja")
        .arg(format!("-Dnano_ros_DIR={}", root.display()))
        // The add_subdirectory road (a ported ament workspace's root,
        // issue 2043) names the SDK root this way instead.
        .arg(format!("-DNROS_REPO_DIR={}", root.display()))
        .arg(format!("-DNROS_LEAF_BOARD={CENSUS_HOST_BOARD}"))
        .args(census_interface_search_arg(src))
        // phase-478 I24 -- this `nros` is the codegen tool, whatever the
        // census build dir cached.
        .args(crate::builder::codegen_tool_arg())
        .arg(format!("-DZephyr_DIR={}", zephyr_stub.display()))
        // A Zephyr application's `project()` may name CXX alone, because
        // Zephyr enables C itself; the stub does not, so this does.
        .arg(format!(
            "-DCMAKE_PROJECT_INCLUDE={}",
            zephyr_stub.join(CENSUS_PROJECT_INCLUDE).display()
        ))
        .envs(census_host_env());
    // Issue 2235 -- every census host build compiled its own copy of the host
    // runtime (~50 s and ~700 MB per leaf). The census is sizing-insensitive
    // (`NROS_LEAF_CENSUS_HOST`: crate defaults, no seeds, and the probe's
    // constant construction floors, `census_host_env`), so every take of
    // one RMW and edition needs the same runtime. It shares one the way the
    // metadata probe does (phase-489 W4, issue 2676): one generated image root
    // per CONTENT, and the Corrosion cargo dir through issue 0805's KEYED
    // mechanism, so two takes share only when their cargo inputs are equal and
    // a cargo target dir still serves one workspace root (issue 0616). Its own
    // keys, never the probe's: the probe builds the runtime with
    // `metadata-mode`. Always passed, so a cached value cannot decide it.
    let shared_cargo = crate::orchestration::metadata_build::shared_probe_dir(
        &root,
        "corrosion-cargo/census-host",
    );
    if let Some(shared) = &shared_cargo {
        configure.arg(format!("-DNROS_SHARED_CARGO_ROOT={}", shared.display()));
    }
    configure.arg("-DNROS_SHARED_CARGO_BUILD_DIR=OFF");
    let shared_image =
        crate::orchestration::metadata_build::shared_probe_dir(&root, "image-crates/census-host");
    configure.arg(format!(
        "-DNROS_SHARED_IMAGE_CRATE_ROOT={}",
        shared_image
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    ));
    // Issue 3042 -- `nros setup` installs the store's pinned ninja, which no
    // `PATH` outside a contributor's `activate.sh` names; put its directory
    // on this configure's `PATH` when `PATH` has none, so the copy the
    // preflight accepted is the one the generator finds. A `PATH` entry, not
    // a `CMAKE_MAKE_PROGRAM` define: that name stays the user's to pass.
    let ninja_path = crate::builder::preflight::host_build_ninja(Some(&root))
        .and_then(|ninja| prepend_path(ninja.parent()?));
    if let Some(path) = &ninja_path {
        configure.env("PATH", path);
    }
    let status = (host.run)(&mut configure)
        .wrap_err("running cmake (configure) for the host census build")?;
    if !status.success() {
        return Err(refused("the configure", status));
    }
    let mut build_cmd = host_cmake();
    build_cmd.arg("--build").arg(build).envs(census_host_env());
    if let Some(path) = &ninja_path {
        build_cmd.env("PATH", path);
    }
    let status =
        (host.run)(&mut build_cmd).wrap_err("running cmake --build for the host census build")?;
    if !status.success() {
        return Err(refused("the build", status));
    }
    if let Some(path_of) = p.per_program
        && let Some(programs) = several_census_programs(build)
    {
        let (exes, _) = read_census_program(build)?;
        for (exe, bin) in exes {
            let out = path_of(&exe);
            if let Some(dir) = out.parent() {
                std::fs::create_dir_all(dir)
                    .wrap_err_with(|| format!("create `{}`", dir.display()))?;
            }
            run_census(RunArgs {
                entry: exe,
                workspace: Some(src.to_path_buf()),
                build_dir: build.clone(),
                binary: Some(bin),
                model: None,
                out: Some(out),
                timeout_secs,
                program_dirs: p.freshness_dirs.clone(),
                producer: None,
            })
            .wrap_err_with(p.run_failure)?;
        }
        return Ok(Some(programs));
    }
    let bin = match &p.named {
        Ok(exe) => build.join(exe),
        Err(why) => {
            census_program_binary(src, build).map_err(|e| eyre::eyre!("{why}\n  and {e}"))?
        }
    };
    if !bin.is_file() {
        bail!(
            "the host census build of {} left no `{}`",
            src.display(),
            bin.display()
        );
    }
    let exe = match &p.named {
        Ok(exe) => exe.clone(),
        Err(_) => bin
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    run_census(RunArgs {
        entry: exe,
        workspace: Some(src.to_path_buf()),
        build_dir: build.clone(),
        binary: Some(bin),
        model: None,
        out: Some(p.out.clone()),
        timeout_secs,
        program_dirs: p.freshness_dirs.clone(),
        producer: None,
    })
    .wrap_err_with(p.run_failure)
    .map(|()| None)
}

/// Issue 2418 -- what a leaf census whose RUN failed is told, on top of the
/// run's own error. The host build succeeded, so the sources are portable
/// enough to compile; what is left is a program that, run on the host,
/// registered nothing. The class that reached the tier-2 nightly was a
/// self-test (`examples/rv-virt-threadx/c/errno-isolation`): its `main` is
/// the test and creates no ROS entity, so there was never anything to count,
/// and its RTOS-shaped setup failed on the host besides. Such a program says
/// so -- `entities = []` -- and is then sized from that statement, with no
/// host run at all; that is a property the LEAF states, never a path list.
pub(crate) fn census_run_failure(leaf: &Path, explicit: &str) -> String {
    format!(
        "{}: this leaf is counted by its census{explicit}, and the census RUN of its host build \
         failed (the run's own error is below). A census runs the program on the host and \
         records the ROS entities it registers. A program that registers NONE -- a self-test \
         whose `main` is the test, not a node -- has nothing to count and need not run on the \
         host at all: state that in its system.toml {}. Otherwise: {}",
        leaf.display(),
        empty_entities_fix(leaf),
        census_fixes(leaf)
    )
}

/// Where a leaf writes `entities = []`: on its `[[component]]`, or on one it
/// adds first when it has none (`[system] entities` takes only "defaults").
fn empty_entities_fix(leaf: &Path) -> &'static str {
    let component_less = nros_orchestration_ir::leaf_system::read(leaf)
        .ok()
        .flatten()
        .is_some_and(|s| s.components.is_empty());
    if component_less {
        "by adding a `[[component]]` with `entities = []`"
    } else {
        "with `entities = []` on its `[[component]]`"
    }
}

fn check_census(args: CheckArgs) -> Result<()> {
    // The model gate FIRST, before anything is read: a check that opens a
    // refused model and then passes has laundered the refusal (phase-460 W1).
    if let Some(model) = args.model.as_deref() {
        // The bringup is known here (its `system.toml`), and a model resolved
        // in the user cache cannot have it inferred from its path.
        let bringup = args.system_toml.as_deref().and_then(Path::parent);
        crate::model_gate::verify(model, bringup)
            .map_err(|r| eyre::eyre!("{r}"))
            .wrap_err("the model this census was taken against")?;
    }

    // `system.toml` is read ONCE, here: it carries both halves of how this
    // system answers the census -- W3's per-row waivers and W4's two policy
    // keys -- and reading it twice is how the two halves would come to
    // disagree about which file they read.
    let system = read_system_toml(args.system_toml.as_deref())?;
    let policy = system
        .as_ref()
        .and_then(|s| s.census.clone())
        .unwrap_or_default();

    // Issue 1419 -- the census of THIS model, unless one is named.
    let census_path = match (&args.census, &args.model) {
        (Some(path), _) => path.clone(),
        (None, Some(model)) => census_path_for_model(model),
        (None, None) => bail!(
            "no --census and no --model. A census is of a model: pass `--model` and the census \
             `nros dev image entity-census run --model` wrote beside it is read, or name one with \
             `--census`."
        ),
    };

    // Issue 1419 -- WHICH contract, before anything else is asked. A model
    // that folds in no `*.contract.yaml` has no contract-derived pool, so a
    // census of it has nothing to reconcile -- and asking for one would make
    // the configure demand (or warn about) an artifact that could never be
    // compared. Measured on `examples/workspaces/c`, which has no contract:
    // its threadx configure warned "census missing" with no census, and
    // FAILED the moment a census was taken ("no --contract, and the model
    // names no `*.contract.yaml`"), i.e. producing the evidence broke the
    // build. A missing contract the model DOES name never gets here: the
    // phase-460 W1 gate above re-hashes every input the model records.
    let contract_paths: Vec<PathBuf> = match args.contract.clone() {
        Some(p) => vec![p],
        None => match discover_contracts(args.model.as_deref()) {
            found if !found.is_empty() => found,
            _ if args.model.is_some() => {
                crate::build_notes::detail_out(
                    // See issue 1419.
                    "census check: no contract -- the model folds in no `*.contract.yaml`, so no \
                     pool of this image is derived from one and there is nothing for a census \
                     to reconcile",
                );
                return Ok(());
            }
            _ => bail!(
                "no --contract, and no --model to find one in. The contract is \
                 `<bringup>/launch/<stem>.contract.yaml`, beside the launch file this entry was \
                 resolved from."
            ),
        },
    };

    // phase-463 W4 -- the freshness question, BEFORE the comparison. A check
    // that compares against a museum census and then passes has said
    // something true about two documents and nothing at all about the code.
    if args.require_fresh {
        let ws = match args.workspace.clone() {
            Some(w) => w,
            None => std::env::current_dir().wrap_err("no current directory")?,
        };
        match census_freshness(&census_path, &ws) {
            Freshness::Fresh => {}
            Freshness::Missing(why) => {
                return freshness_verdict(
                    policy.on_missing,
                    "missing",
                    &why,
                    args.entry.as_deref(),
                    args.model.as_deref(),
                );
            }
            Freshness::Stale(why) => {
                return freshness_verdict(
                    policy.on_stale,
                    "stale",
                    &why,
                    args.entry.as_deref(),
                    args.model.as_deref(),
                );
            }
        }
    }

    let census_raw = std::fs::read_to_string(&census_path)
        .wrap_err_with(|| format!("cannot read census `{}`", census_path.display()))?;
    let census: serde_json::Value = serde_json::from_str(&census_raw)
        .wrap_err_with(|| format!("`{}` is not JSON", census_path.display()))?;

    // GitHub #5308 -- every contract the model folds in, composed; a
    // genuine conflict between two of them is refused naming both.
    let mut parsed = Vec::with_capacity(contract_paths.len());
    for path in &contract_paths {
        let m = ros_launch_manifest_types::parse_manifest(path)
            .map_err(|e| eyre::eyre!(crate::rlm_migrate::name_nros_remedy(&e.to_string())))
            .wrap_err_with(|| format!("cannot read contract `{}`", path.display()))?;
        parsed.push((path.display().to_string(), m));
    }
    let contract = crate::entity_census::compose_contracts(&parsed).map_err(|e| eyre::eyre!(e))?;
    let contract_path = contract_paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");

    let inventory = match args.inventory.as_deref() {
        Some(path) => {
            let raw = std::fs::read_to_string(path)
                .wrap_err_with(|| format!("cannot read inventory `{}`", path.display()))?;
            Some(
                serde_json::from_str::<serde_json::Value>(&raw)
                    .wrap_err_with(|| format!("`{}` is not JSON", path.display()))?,
            )
        }
        None => None,
    };

    let waivers = policy.waivers();

    // Issue 3094 -- a `$(param …)` timer rate exists only in the resolved
    // model, and only the contract TEXT still says its path is a timer.
    let mut timers = crate::entity_census::DeclaredTimers::default();
    // GitHub #6507 -- the census holds written names; the launch remaps turn
    // them into the names the contract states.
    let mut remaps = crate::entity_census::NodeRemaps::default();
    let mut launched = std::collections::BTreeSet::new();
    for path in &contract_paths {
        let text = std::fs::read_to_string(path)
            .wrap_err_with(|| format!("cannot read contract `{}`", path.display()))?;
        timers
            .add_contract_text(&text)
            .map_err(|e| eyre::eyre!("`{}`: {e}", path.display()))?;
    }
    if let Some(model) = args.model.as_deref() {
        let raw = std::fs::read_to_string(model)
            .wrap_err_with(|| format!("cannot read model `{}`", model.display()))?;
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
            .map_err(|e| eyre::eyre!("model `{}` does not parse: {e}", model.display()))?;
        timers.add_model(&model);
        remaps.add_model(&model);
        launched.extend(
            model
                .structure
                .nodes
                .keys()
                .map(|fqn| fqn.trim_start_matches('/').to_string()),
        );
    }

    let report = crate::entity_census::check(crate::entity_census::Inputs {
        census: &census,
        contract: &contract,
        contract_path,
        inventory: inventory.as_ref(),
        waivers: &waivers,
        strict: args.strict,
        timers: &timers,
        remaps: &remaps,
    });
    // Issue 2332 -- a clean check is detail inside `nros build`; a finding prints.
    if report.errors() == 0 && report.warnings() == 0 {
        crate::build_notes::detail_out(report.render().trim_end());
    } else {
        print!("{}", report.render());
    }

    // Issue 1419 -- a census whose run stopped early refuses WHATEVER its rows
    // say: the rows above are what was compared, and nothing after the failure
    // was observed at all. Printed after the rows, so a `missing-in-contract`
    // the partial run did record is read first.
    if let Some(why) = incomplete_reason(&census) {
        bail!(
            "census INCOMPLETE: {why}.\nThe {} row(s) above are everything the run created \
             before it stopped, and nothing after the failure was observed. Declare what the \
             code creates (or fix the image's sizing, if the contract is complete), rebuild \
             the native image, and take the census again.",
            report.rows.len()
        );
    }

    if report.refuses() {
        bail!(
            "the contract and the code disagree in {} place(s). Every row above names the node, \
             the entity, the file that should change and the line to add or remove; the \
             contract is a statement about the code, so one of the two is wrong.",
            report.errors()
        );
    }

    // GitHub #6805 -- a contract may cover nodes this image does not launch,
    // and those stay a warning. One it does launch is in the image with
    // nothing known about what it creates, so there is no census of it: the
    // `on_missing` policy answers, and refuses unless the system says `warn`.
    let never_ran: Vec<String> = report
        .unobserved_nodes()
        .into_iter()
        .filter(|n| launched.contains(n.trim_start_matches('/')))
        .map(|n| format!("`{n}`"))
        .collect();
    if !never_ran.is_empty() {
        // GitHub #7040 -- untyped: a census that exists and never ran a node
        // this image launches is not cured by taking it again (the host
        // sibling would still not run it), so a configure must not treat it
        // as a census merely not taken yet.
        return freshness_verdict(
            policy.on_missing,
            "missing",
            &format!(
                "this image launches {}, and the census at `{}` never ran {}",
                never_ran.join(", "),
                census_path.display(),
                if never_ran.len() == 1 { "it" } else { "them" }
            ),
            args.entry.as_deref(),
            args.model.as_deref(),
        )
        .map_err(|e| eyre::eyre!("{e}"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// phase-463 W4 -- freshness, and what a configure does about it
// ---------------------------------------------------------------------------

/// Issue 3038 -- what `take --image` does with the census on disk.
#[derive(Debug, PartialEq, Eq)]
enum Reuse {
    /// Fresh, complete and taken by the producer declared now: read it.
    Keep,
    /// Take it (again), saying why when the census on disk was fresh.
    Retake(Option<String>),
    /// The bringup declares no host image that could take it. Refused
    /// whatever is on disk: a census nothing declared can re-take builds only
    /// on the machine that still holds it.
    NoProducer,
}

/// Issue 3038 -- the decision, apart from the files, so the state that hid
/// the defect (a fresh census, no producer) is tested on its own.
/// `producer` is the qualified host image the bringup declares for this
/// census; `census` the document on disk, when it parses.
fn reuse_decision(
    producer: Option<&str>,
    freshness: &Freshness,
    census: Option<&serde_json::Value>,
) -> Reuse {
    let Some(producer) = producer else {
        return Reuse::NoProducer;
    };
    if !matches!(freshness, Freshness::Fresh) {
        return Reuse::Retake(None);
    }
    let Some(census) = census else {
        return Reuse::Retake(None);
    };
    if incomplete_reason(census).is_some() {
        return Reuse::Retake(None);
    }
    // A census with no recorded producer predates the record and is kept; one
    // another host image took (the twin renamed or replaced) is re-taken with
    // the one declared now.
    match census
        .pointer("/provenance/producer")
        .and_then(serde_json::Value::as_str)
    {
        Some(recorded) if recorded != producer => Reuse::Retake(Some(format!(
            "the census was taken with `{recorded}`, and the bringup's host image for it is now \
             `{producer}`: re-taking it"
        ))),
        _ => Reuse::Keep,
    }
}

/// What `--require-fresh` found. Three answers, because two of them have
/// separate policies: a workspace that has never run the producer is not the
/// same statement as a census that would be BELIEVED and should not be.
pub(crate) enum Freshness {
    Fresh,
    Missing(String),
    Stale(String),
}

/// `system.toml`, read once, for both the waivers and the policy keys.
/// The `[census.waive]` rows of a bringup's `system.toml`, for the contract
/// join (#6615): the same table the census check reads, so one waiver answers
/// both. None when the file is absent; a malformed file is an error.
// Only the `[census]` table is read: the rest of the file is not this
// reader's to judge, and a road that reads `system.toml` for its own facts
// must not start refusing it over a field the join never uses.
pub(crate) fn census_waivers(
    system_toml: Option<&Path>,
) -> Result<crate::contract_join::CensusWaivers> {
    let Some(path) = system_toml.filter(|p| p.is_file()) else {
        return Ok(Default::default());
    };
    let raw = std::fs::read_to_string(path)
        .wrap_err_with(|| format!("cannot read `{}`", path.display()))?;
    let table: toml::Table =
        toml::from_str(&raw).wrap_err_with(|| format!("cannot parse `{}`", path.display()))?;
    let Some(census) = table.get("census") else {
        return Ok(Default::default());
    };
    let census: crate::orchestration::cargo_metadata_schema::SystemCensus = census
        .clone()
        .try_into()
        .wrap_err_with(|| format!("`{}`: [census] does not parse", path.display()))?;
    Ok(census.waivers())
}

fn read_system_toml(
    path: Option<&Path>,
) -> Result<Option<crate::orchestration::cargo_metadata_schema::SystemToml>> {
    let Some(path) = path else {
        return Ok(None);
    };
    if !path.is_file() {
        // A bringup with no `system.toml` waives nothing and sets no policy,
        // which is the landing default. Absence is not an error here; a
        // MALFORMED file below still is.
        return Ok(None);
    }
    let raw = nros_system_include::read_to_string(path)
        .wrap_err_with(|| format!("cannot read `{}`", path.display()))?;
    let system =
        toml::from_str(&raw).wrap_err_with(|| format!("cannot parse `{}`", path.display()))?;
    Ok(Some(system))
}

/// Issue 1419 -- the reason a census is incomplete, when it is. Only the
/// WRAPPED form can say so; a bare recorder document carries no run status.
pub(crate) fn incomplete_reason(census: &serde_json::Value) -> Option<String> {
    census
        .get(INCOMPLETE_KEY)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// Is the census at `path` still a statement about the code in `ws`?
///
/// Content-addressed throughout: every recorded input is re-hashed by the
/// algorithm its own digest names (`metadata_refresh::recompute_digest`), so
/// `touch` on a source file changes nothing and ADDING an entity changes the
/// tree digest. That asymmetry is the whole property this wave is for, and it
/// is the reason mtimes are not consulted anywhere on this path.
///
/// A census this tree cannot READ is stale rather than an error: the question
/// asked is "may I believe this document", and "I cannot parse it" is a no.
pub(crate) fn census_freshness(path: &Path, ws: &Path) -> Freshness {
    if !path.is_file() {
        return Freshness::Missing(format!("no census at `{}`", path.display()));
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Freshness::Stale(format!("`{}` cannot be read", path.display()));
    };
    let Ok(census) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Freshness::Stale(format!("`{}` is not JSON", path.display()));
    };

    // The RECORDER's schema, not this wrapper's. A recorder that moved makes
    // every census written under the old one stale by definition -- issue
    // 0427's rule for the resolver pin, applied to the producer.
    let recorded_schema = census
        .get("census")
        .unwrap_or(&census)
        .get("version")
        .and_then(serde_json::Value::as_u64);
    let expected = u64::from(crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION);
    match recorded_schema {
        Some(v) if v == expected => {}
        Some(v) => {
            return Freshness::Stale(format!("recorder schema {v}; this tree reads {expected}"));
        }
        None => {
            return Freshness::Stale(format!(
                "`{}` records no recorder schema version",
                path.display()
            ));
        }
    }

    let inputs: Vec<crate::orchestration::metadata_refresh::RecordedInput> = census
        .get("provenance")
        .and_then(|p| p.get("inputs"))
        .and_then(serde_json::Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let role = row.get("role")?.as_str()?;
                    if !is_freshness_input(role) {
                        return None;
                    }
                    Some(crate::orchestration::metadata_refresh::RecordedInput {
                        role: role.to_string(),
                        path: row.get("path")?.as_str()?.to_string(),
                        digest: row.get("digest")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if inputs.is_empty() {
        return Freshness::Stale(format!(
            "`{}` records no input describing the code (no binary, no source tree), so \
             nothing about it can be verified",
            path.display()
        ));
    }

    // GitHub #6805 -- a census of a model that records no launch nodes is from
    // a CLI that did not ask, so whether the launch has changed since cannot be
    // known. Without this, the trees that hit that issue keep the old census:
    // the check refuses it and the take it names answers "fresh".
    let records = |role: &str| {
        census
            .get("provenance")
            .and_then(|p| p.get("inputs"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|rows| {
                rows.iter()
                    .any(|r| r.get("role").and_then(serde_json::Value::as_str) == Some(role))
            })
    };
    if records("model") && !records("launch_nodes") {
        return Freshness::Stale(
            "it does not record which nodes its launch starts, so a change to the launch cannot \
             be seen"
                .to_string(),
        );
    }

    // Issue 2960 (release blocker B35) -- a census taken before the census
    // host build had its own tree recorded the image's SHARED binary,
    // `build/<coord>/cmake/...`. While nothing rebuilt that tree it hashed
    // equal and read fresh, so `take --image` (the fixture prepass, `nros
    // build`) skipped it; the next build of the image's own row then moved the
    // bytes, and every cross configure behind it refused a census nothing
    // would re-take (the host-build record it carries is ignored on purpose).
    // Such a census is stale by LAYOUT, whatever the bytes say, so the take
    // that runs first re-takes it into `build/nros/census-image/<coord>`.
    if let Some(old) = inputs
        .iter()
        .find(|i| i.role == "binary" && binary_in_shared_tree_layout(&i.path, ws))
    {
        return Freshness::Stale(format!(
            "binary `{}` is the image's own build tree: this census was taken before the census \
             host build had a tree of its own, so it is re-taken there",
            old.path
        ));
    }

    let stale = crate::orchestration::metadata_refresh::stale_recorded_inputs(ws, &inputs);
    if stale.is_empty() {
        return Freshness::Fresh;
    }
    Freshness::Stale(
        stale
            .iter()
            .map(|s| s.line())
            .collect::<Vec<_>>()
            .join("\n  "),
    )
}

/// Which recorded inputs decide FRESHNESS, as opposed to being provenance.
///
/// A census is a statement about THE CODE, so the inputs that can falsify it
/// are the ones that determine what the code creates: the binary that was run
/// and the component source trees it was built from. `nros ws entity-census
/// run` records more than that -- the model and, through it, the model's own
/// `meta.inputs`, which include the contract sidecar -- and recording them is
/// right: RFC-0063 says a derived artifact carries its inputs' digests, and a
/// reader wants to know which model this census was taken against.
///
/// They are NOT freshness inputs. DO NOT "simplify" this to "every recorded
/// digest": that reading is the obvious one, the phase doc's prose invites it,
/// and it destroys the signal this whole wave exists to produce.
///
/// The contract reaches this provenance through the model. So if every
/// recorded digest were a freshness input, the contract would invalidate the
/// very evidence it is being compared against, and FIXING a
/// `missing-in-contract` verdict -- adding the row the code already creates --
/// would demand a fresh census of code nobody touched. That trains people to
/// regenerate the census reflexively, as a step you perform to make the build
/// go, and a census taken that way stops being an observation of the code and
/// becomes a rubber stamp. A stale-census refusal then means nothing, because
/// it means nothing more than "run the command again".
///
/// The phase doc's own acceptance says the same thing in one line: edit a
/// component source and the census goes stale, then "add the contract row and
/// it configures" -- with no second census run.
///
/// The model is not going unchecked. It is verified on its own terms at every
/// door by the phase-460 W1 gate, which `check` calls FIRST, before anything
/// here is read. That is the right place for it, and it is not this one.
///
/// `capabilities` (issue 1680) IS a freshness input, and the argument above
/// does not reach it: the bringup's `[system] features` (and the deprecated
/// typed blocks) are a BUILD input of the census binary, not a statement about
/// the code. `param_services` / `lifecycle` register their service families
/// through the RMW, the recorder records them and `census_callback_slots`
/// counts them, so a census taken under one axis set does not describe an
/// image built under another -- measured on `examples/workspaces/cpp`, where a
/// census taken before `features = ["param_services"]` read FRESH afterwards
/// because nothing had rebuilt the binary its `binary` digest names. The
/// digest is the axis list alone, so the waivers and `[census]` policy that
/// live in the same file stay outside it.
// GitHub #6805.
/// `launch_nodes` is one for the same reason: the nodes the launch starts, and
/// the parameters and remaps it gives them, are what the census binary was
/// generated from. Nothing rebuilds that binary while its census reads fresh,
/// so without this an added node was never run, and asking for a new census
/// answered "fresh". It digests the model's nodes alone, so a contract edit
/// still leaves the census standing.
fn is_freshness_input(role: &str) -> bool {
    matches!(
        role,
        "binary" | "source_tree" | "entry_tu" | "build_file" | "capabilities" | "launch_nodes"
    )
}

/// The command that makes a missing or stale census fresh, as one line a
/// person can paste.
///
/// Issue 1419 -- it names `take` for the IMAGE asking, when the asking entry
/// and the model say which image that is: a generated entry is
/// `<image>_entry` (`leaf_system::entry_package_name`) and the model lives
/// under its bringup. `take` then finds the native sibling, builds it to its
/// fixed point and runs it. Spelling `run --entry <native entry>` here instead
/// left the reader to work out which native image, to build it first, and --
/// measured -- to build it twice, since a census of a clean first build is
/// stale after the next one (issue 1252).
fn census_remedy(entry: Option<&str>, model: Option<&Path>) -> String {
    let image = entry.and_then(|e| e.strip_suffix("_entry"));
    let bringup = model
        .and_then(crate::model_gate::infer_bringup_dir)
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()));
    // Issue 2394: the user-tier home is `nros configure --census`.
    let take = match (bringup, image) {
        (Some(b), Some(i)) => format!("nros configure --census {b}:{i}"),
        _ => "nros configure --census <bringup>:<this image>".to_string(),
    };
    format!(
        "Take a census of the code as it is now: in the workspace, run\n    {take}\nthen build \
         again. It builds the NATIVE image generated from the same launch file and runs it in \
         census mode. This configure does not run it for you: it does not build a native image \
         from inside a cross configure."
    )
}

/// A census that is missing or stale, refused under `[census] on_missing` /
/// `on_stale = "refuse"`, as a typed error.
///
/// It says "the census has not been taken for the code as it is", not "the
/// contract is wrong": `nros build` takes the census itself before it plans
/// the image, so the image can still be built. Typed so `nros configure` can
/// report it for an image the caller did not name without failing, by type
/// rather than by message text. A census that is fresh and disagrees with its
/// contract is a different error and stays fatal everywhere.
// GitHub #7040 -- a bare configure of a workspace with a contracted cross
// image exited non-zero on a clean tree, so a fixture lane that never builds
// that image stopped before its own rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CensusNotTaken {
    /// `missing` or `stale`.
    pub what: String,
    /// What freshness found.
    pub why: String,
    /// How to take it, naming the image.
    pub remedy: String,
}

impl CensusNotTaken {
    /// One line for a configure notice.
    #[must_use]
    pub(crate) fn summary(&self) -> String {
        format!("census {}: {}", self.what, self.why)
    }
}

impl std::fmt::Display for CensusNotTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "census {}: {}\n{}", self.what, self.why, self.remedy)
    }
}

impl std::error::Error for CensusNotTaken {}

/// The [`CensusNotTaken`] anywhere in `e`'s chain, if there is one.
pub(crate) fn census_not_taken(e: &eyre::Report) -> Option<&CensusNotTaken> {
    e.downcast_ref::<CensusNotTaken>()
}

/// Apply `[census] on_missing` / `on_stale` to what freshness found.
///
/// Both arms say the SAME thing about the census and differ only in whether
/// the build continues, because a policy that changed the diagnosis would make
/// `warn` a different check rather than a softer one.
fn freshness_verdict(
    policy: crate::orchestration::cargo_metadata_schema::CensusPolicy,
    what: &str,
    why: &str,
    entry: Option<&str>,
    model: Option<&Path>,
) -> Result<()> {
    // Issue 1419 -- the remedy names the IMAGE asking and `take`, which finds
    // the NATIVE sibling generated from the same launch file: the entry asking
    // is usually a CROSS image (`threadx_entry`), which has no host binary.
    let remedy = census_remedy(entry, model);
    if policy.refuses() {
        return Err(CensusNotTaken {
            what: what.to_string(),
            why: why.to_string(),
            remedy,
        }
        .into());
    }
    // `warn` is an opt-OUT now (issue 1419, 2026-10-03): `refuse` became the
    // default once every unattended build that configures a contracted cross
    // image takes the census first (`scripts/build/census-prepass.sh`). A
    // system that writes `warn` still hears it loudly, because this image's
    // pools are derived from a contract nothing compared with the code -- the
    // state that shipped `ExecutorFull` to a board with no console. The
    // `(WARNING` marker is what the configure keys a CMake WARNING on.
    println!("census {what} (WARNING, [census] on_{what} = \"warn\"): {why}");
    for line in remedy.lines() {
        println!("  {line}");
    }
    println!(
        // See issue 1419.
        "  This image's pools are derived from a contract that NOTHING has compared with the \
         code. The bringup's `system.toml` sets `[census] on_{what} = \"warn\"`; \
         remove it (the default is `refuse`) to make this a refusal."
    );
    Ok(())
}

/// Every contract a model was resolved from, for a caller that knows the model
/// and not the launch stem, in the order the model records them.
///
/// Read out of the model's own `meta.inputs` rather than re-derived from a
/// stem: the resolver recorded every input it folded in, each sidecar is one of
/// them, and a second spelling of `<stem>.contract.yaml` in cmake would be one
/// more place for the rule to drift. A launch that includes a second node
/// launch folds in that launch's contract too, so this is a LIST; the check
/// composes them (`entity_census::compose_contracts`).
// GitHub #5308 -- this returned the first and dropped the rest.
fn discover_contracts(model: Option<&Path>) -> Vec<PathBuf> {
    let Some(model) = model else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(model) else {
        return Vec::new();
    };
    let Ok(system) = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw) else {
        return Vec::new();
    };
    let Some(bringup) = crate::model_gate::infer_bringup_dir(model) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for p in system.meta.inputs.iter().map(|i| bringup.join(&i.path)) {
        let is_contract = p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".contract.yaml"));
        if is_contract && p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// One recorded input, with the digest that makes the census reproducible.
///
/// The algorithm is part of the value (`sha256:` / `fnv1a64:`) because the two
/// kinds of input are hashed by different means for different reasons: a FILE
/// is hashed by content with the hash the model's own `meta.inputs` uses, and
/// a SOURCE TREE takes `metadata_refresh::source_digest`, the walk that
/// already decides when a sidecar is stale. A second spelling of either would
/// be a second answer to "did this input change".
#[derive(serde::Serialize)]
struct Input {
    role: &'static str,
    path: String,
    digest: String,
}

#[derive(serde::Serialize)]
struct Provenance {
    tool: String,
    inputs: Vec<Input>,
    /// Issue 3038 -- the host image that produced this census, when a
    /// `take --image` ran it. Not a freshness input (it describes no code):
    /// `take` compares it with the producer it resolves now.
    #[serde(skip_serializing_if = "Option::is_none")]
    producer: Option<String>,
}

#[derive(serde::Serialize)]
struct Census {
    schema: &'static str,
    entry: String,
    provenance: Provenance,
    /// Issue 1419 -- present when the census run EXITED NON-ZERO after the
    /// recorder wrote what it had: the entities below are what was created
    /// before setup stopped, not the whole entry. Every check refuses such a
    /// census (see [`INCOMPLETE_KEY`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    incomplete: Option<String>,
    /// Issue 2871 -- present when the census was not taken but STATED: the
    /// image says its owned entry runs no nano-ros, so the census is empty
    /// and the program was never run. Names the statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    stated: Option<String>,
    census: serde_json::Value,
}

/// Issue 1419 -- the key that marks a census whose run stopped early.
///
/// Why a census like that is WRITTEN rather than discarded: discarding the
/// document left nothing for the cross configure to compare -- it read
/// "census missing", which `[census] on_missing` lands as a warning. Kept, it
/// is a refusal on the host.
///
/// It used to be how the island's E3a ended: the native image is sized from
/// the contract this census checks, so a contract one entity short stopped
/// the census run at `ExecutorFull`, and the omitted entity was the one row
/// the recorder never saw. Since issue 1419's census sizing the run opens its
/// executor at the executor's ceilings instead (`CENSUS_SIZING` in
/// `nros-cpp`), so E3a is a named `missing-in-contract` row (measured on
/// `examples/workspaces/cpp` built with `NROS_EXECUTOR_MAX_CBS=1`). What is
/// left to land here is code that cannot boot at any sizing.
///
/// Why every check REFUSES it, whatever its rows say: a partial observation
/// cannot confirm that the contract is complete, and the failure that cut it
/// short is the UNDER direction this check exists to refuse.
pub(crate) const INCOMPLETE_KEY: &str = "incomplete";

fn run_census(args: RunArgs) -> Result<()> {
    let ws = match args.workspace {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("no current directory")?,
    };
    let build = if args.build_dir.is_absolute() {
        args.build_dir.clone()
    } else {
        ws.join(&args.build_dir)
    };

    let binary = match args.binary {
        Some(b) => {
            if !b.is_file() {
                bail!("--binary `{}` is not a file", b.display());
            }
            b
        }
        None => locate_entry_binary(&build, &args.entry)?,
    };

    // Issue 1419 -- beside the MODEL when there is one, which is where every
    // configure generated from that model looks.
    let out = match (args.out.clone(), args.model.as_deref()) {
        (Some(out), _) => out,
        (None, Some(model)) => census_path_for_model(model),
        (None, None) => build.join(CENSUS_DIR).join(format!("{}.json", args.entry)),
    };
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)
            .wrap_err_with(|| format!("cannot create `{}`", dir.display()))?;
    }

    // The RAW recorder document, beside the census it becomes. Under the build
    // directory and not `/tmp`: it is build output, it is what a failed run
    // leaves for a human to read, and a temp file would be neither.
    let raw = out.with_extension("recorded.json");
    let _ = std::fs::remove_file(&raw);

    let started = Instant::now();
    let status = run_in_census_mode(&binary, &raw, Duration::from_secs(args.timeout_secs))?;
    let elapsed = started.elapsed();

    if !raw.is_file() {
        if !status.success() {
            bail!(
                "census run of `{}` exited {} and wrote nothing -- the funnel prints the reason",
                binary.display(),
                status
            );
        }
        bail!(
            "`{}` exited 0 in census mode but wrote no census at `{}` -- the image is built \
             without `metadata-mode` (a C/C++ native umbrella) or without `nros-board-linux/census` \
             (a Rust entry) -- both funnels say so and exit non-zero, so a zero exit with no file \
             is a binary with no census funnel at all",
            binary.display(),
            raw.display()
        );
    }
    let recorded = std::fs::read_to_string(&raw)
        .wrap_err_with(|| format!("cannot read `{}`", raw.display()))?;
    // Issue 1419 -- a run that wrote its census and THEN failed is recorded as
    // incomplete rather than thrown away. See `INCOMPLETE_KEY`.
    let incomplete = (!status.success()).then(|| {
        format!(
            "the census run of `{}` exited {status}: setup stopped before every component \
             was constructed (the funnel printed the reason). A census opens its executor at \
             the executor's own ceilings (64 callbacks, 64 nodes), not at the contract's, so \
             a contract one entity short no longer stops it -- that is a named \
             `missing-in-contract` row. What stops a census run is code that could not boot \
             on ANY sizing: more than 64 callbacks in one executor, a constructor that fails, \
             or a pool the census does not resize (the parameter store). The rows recorded \
             are what was created before the failure; an image built by an older nros still \
             stops at its contract's `ExecutorFull`, and rebuilding it is the remedy",
            binary.display()
        )
    });
    let recorded: serde_json::Value = serde_json::from_str(&recorded)
        .wrap_err_with(|| format!("`{}` is not JSON", raw.display()))?;

    let census = Census {
        schema: CENSUS_SCHEMA,
        entry: args.entry.clone(),
        provenance: Provenance {
            tool: format!("nros-cli {}", env!("CARGO_PKG_VERSION")),
            inputs: collect_inputs(&ws, &binary, args.model.as_deref(), &args.program_dirs)?,
            producer: args.producer.clone(),
        },
        incomplete,
        stated: None,
        census: recorded,
    };
    let json = serde_json::to_string_pretty(&census).wrap_err("serialize census")?;
    crate::atomic_file::atomic_write(&out, &json)
        .wrap_err_with(|| format!("cannot write `{}`", out.display()))?;
    // phase-530 W6 -- its digest, before an incomplete run bails below: an
    // incomplete census is still what the configure reads.
    write_census_digest(&out)?;

    let counts = summarise(&census.census);
    if let Some(why) = &census.incomplete {
        bail!(
            "entity-census {}: INCOMPLETE ({counts}) -> {}\n{why}.\nThe census is written and \
             marked incomplete; `nros dev image entity-census check` against it refuses and names the \
             rows it could compare.",
            args.entry,
            out.display()
        );
    }
    println!(
        "entity-census {}: {} in {} ms -> {}",
        args.entry,
        counts,
        elapsed.as_millis(),
        out.display()
    );
    Ok(())
}

/// Run the binary with the census switch set, and nothing else changed.
///
/// `NROS_CENSUS_OUT` is the whole input. `NROS_RMW` is NOT set here on
/// purpose: the funnel selects the recording backend itself when the switch is
/// on (`census_select_backend` in `nros-cpp`), so a census run and a boot
/// differ by one variable rather than by two that have to agree.
/// `NROS_ENTRY_SPIN_MS` is cleared because an inherited one would be read by
/// the spin this mode replaces.
fn run_in_census_mode(
    binary: &Path,
    out: &Path,
    timeout: Duration,
) -> Result<std::process::ExitStatus> {
    let mut child = Command::new(binary)
        .env(CENSUS_OUT_ENV, out)
        .env_remove(ENTRY_SPIN_ENV)
        .spawn()
        .wrap_err_with(|| format!("cannot run `{}`", binary.display()))?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            // The STATUS goes back to the caller, which decides: a non-zero
            // exit that still wrote a census is an incomplete census (issue
            // 1419), and one that wrote nothing is a failed run.
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!(
                        "census run of `{}` did not finish within {} s. A census constructs \
                         components and exits; a run that does not is a constructor that \
                         blocks, and the census of that node is `unobserved`.",
                        binary.display(),
                        timeout.as_secs()
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => bail!("waiting for `{}`: {e}", binary.display()),
        }
    }
}

/// The two layouts a configured workspace puts a native entry in, plus the
/// entry's own directory name.
///
/// A SEARCH and not a guess: the refusal below names every path tried, because
/// "no such binary" with no list is the diagnostic that sends a person reading
/// cmake.
/// Issue 2960 (B35) -- is a census's recorded `binary` inside an image's
/// SHARED tree, `build/<coord>/cmake/...`, where every workspace census put it
/// before [`census_image_build_dir`]? `path` is as the census records it,
/// relative to `ws` (an absolute path under `ws` is read the same way).
///
/// The other two census roads never match: an OWNED entry builds under
/// `build/nros/census-host/<bringup>/<image>` and a LEAF under
/// `build/census-host`, so `nros` and `census-host` are never a coordinate
/// here, and a coordinate is one path segment.
pub(crate) fn binary_in_shared_tree_layout(path: &str, ws: &Path) -> bool {
    let p = Path::new(path);
    let rel = p.strip_prefix(ws).unwrap_or(p);
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
    let (Some(build), Some(coord), Some(cmake), Some(_)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    build == "build"
        && cmake == "cmake"
        && coord != "nros"
        && coord != "census-host"
        && census_image_build_dir(&format!("build/{coord}/cmake")).is_some()
}

/// Issue 2960 -- does this host-build record rebuild an image's SHARED tree
/// (`build/<coord>/cmake`, the shape every record had before the census tree
/// moved to [`census_image_build_dir`])?
fn record_names_shared_tree(rec: &HostBuildRecord) -> bool {
    rec.steps
        .iter()
        .flat_map(|s| s.args.iter())
        .any(|a| census_image_build_dir(a).is_some())
}

/// Issue 2960 -- where a WORKSPACE image's census host build goes:
/// `build/nros/census-image/<coord>`, beside (never inside) the
/// `build/<coord>/cmake` tree that `nros build <bringup>:linux`, `nros run`
/// and the native fixture rows build into and read.
///
/// The census build is a different program from that image (it is configured
/// under `NROS_LEAF_CENSUS_HOST`), so it needs a tree of its own: one
/// configuration per build directory, the rule issue 0616 states for cargo
/// target dirs. The other two census roads already have one, and this name is
/// chosen not to share their namespace:
/// - an OWNED entry: `build/nros/census-host/<bringup>/<image>`
///   (`take_owned_census`), keyed by bringup name, which a coordinate could
///   collide with;
/// - a standalone LEAF: `<leaf>/build/census-host`.
///
/// `cmake_build_dir` is the plan's own `build/<coord>/cmake`; `None` for any
/// other shape (the cargo road plans no cmake dir and keeps its tree).
pub(crate) fn census_image_build_dir(cmake_build_dir: &str) -> Option<String> {
    let coord = cmake_build_dir
        .strip_prefix("build/")?
        .strip_suffix("/cmake")?;
    (!coord.is_empty()).then(|| format!("build/nros/census-image/{coord}"))
}

/// Move every CMake plan's configure (`-B`) and build (`--build`) from the
/// image's tree to its census tree ([`census_image_build_dir`]), and return
/// the census tree of the (one) image, absolute. `None` when no plan has a
/// cmake build dir, so the caller keeps the workspace `build/` root.
///
/// A command whose arguments do not spell the plan's `cmake_build_dir`
/// exactly is an ERROR, never a silent no-op: if the census tree were
/// recorded while the command still built into `build/<coord>/cmake`, the
/// take would flip the image's tree between two programs again, which is the
/// defect issue 2960 removed, and nothing would say so.
fn retarget_to_census_tree(
    root: &Path,
    plans: &mut [crate::cmd::build::ResolvedBuild],
) -> Result<Option<PathBuf>> {
    let mut census = None;
    for p in plans.iter_mut() {
        let Some(from) = p.cmake_build_dir.clone() else {
            continue;
        };
        let Some(to) = census_image_build_dir(&from) else {
            continue;
        };
        for (step, h) in [("configure", &mut p.configure), ("build", &mut p.handoff)] {
            let Some(h) = h.as_mut() else {
                continue;
            };
            let mut moved = false;
            for a in h.args.iter_mut() {
                if a.as_os_str() == std::ffi::OsStr::new(&from) {
                    *a = to.clone().into();
                    moved = true;
                }
            }
            if !moved {
                // Issue 2960 -- a silent no-op here re-creates the shared tree.
                bail!(
                    "the census host build of `{}` cannot be moved to its own tree \
                     `{to}`: its {step} command does not name the image's build dir `{from}` \
                     as an argument (args: {:?}), so it would still build into the image's \
                     tree. The plan and the census retarget disagree on how the dir is spelled.",
                    p.qualified,
                    h.args
                );
            }
        }
        census.get_or_insert_with(|| root.join(&to));
        p.cmake_build_dir = Some(to);
    }
    Ok(census)
}

fn locate_entry_binary(build: &Path, entry: &str) -> Result<PathBuf> {
    let mut candidates = vec![
        build.join("src").join(entry).join(entry), // source-root: build-output
        build.join(entry).join(entry),
        build.join(entry),
    ];
    for c in &candidates {
        if c.is_file() {
            return Ok(c.clone());
        }
    }
    // Issue 1419 -- the layout `nros build` writes: one generated root per
    // image, `<build>/<root>/cmake/<entry>` (`build/posix-zenoh-linux/cmake/
    // linux_entry`). The three spellings above are a hand-configured
    // workspace's; with only those, `run --entry linux_entry` refused on every
    // workspace `nros build` had built. A SEARCH over the roots that exist, and
    // an ambiguity is a refusal naming each match rather than a pick.
    let mut roots: Vec<PathBuf> = std::fs::read_dir(build)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    roots.sort();
    // Issue 1419 -- and the CARGO road's: each image is its own cargo root at
    // `<build>/<coord>/<entry>/`, with its binary under that root's own target
    // dir, `target/[<triple>/]<profile>/<entry>`. A Rust host entry is a
    // census producer now, so `take` must find what `nros build` wrote there.
    let cargo_bins = |root: &Path| -> Vec<PathBuf> {
        let target = root.join(entry).join("target");
        let mut out = Vec::new();
        let dirs = |d: &Path| -> Vec<PathBuf> {
            std::fs::read_dir(d)
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .filter(|p| p.is_dir())
                        .collect()
                })
                .unwrap_or_default()
        };
        for level1 in dirs(&target) {
            let direct = level1.join(entry);
            if direct.is_file() {
                out.push(direct);
            }
            for level2 in dirs(&level1) {
                let nested = level2.join(entry);
                if nested.is_file() {
                    out.push(nested);
                }
            }
        }
        // One cargo root, one image: if several profiles are on disk, the one
        // `nros build` wrote LAST is the image (its digest is what `take`
        // compares across builds).
        out.into_iter()
            .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .into_iter()
            .collect::<Vec<_>>()
    };
    let found: Vec<PathBuf> = roots
        .iter()
        .flat_map(|r| {
            let mut v: Vec<PathBuf> = vec![r.join("cmake").join(entry)];
            v.extend(cargo_bins(r));
            v
        })
        .filter(|c| c.is_file())
        .collect();
    match found.as_slice() {
        [one] => return Ok(one.clone()),
        [] => candidates.push(build.join("<image-root>").join("cmake").join(entry)),
        many => bail!(
            "entry `{entry}` names a binary in {} image roots, so which one to census cannot \
             be decided here:\n{}\nName it with `--binary` or `--build-dir`.",
            many.len(),
            many.iter()
                .map(|c| format!("  {}", c.display()))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
    bail!(
        "no native binary for entry `{entry}`. Tried:\n{}\n\
         Build the workspace for `DEPLOY linux` first (the census binary IS the boot \
         binary -- there is no separate census build), or name it with `--binary`.",
        candidates
            .iter()
            .map(|c| format!("  {}", c.display()))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

fn file_digest(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).wrap_err_with(|| format!("cannot read `{}`", path.display()))?;
    Ok(format!("sha256:{:x}", Sha256::digest(&bytes)))
}

/// Everything the census was derived FROM, each with its digest.
///
/// The binary is first because it is the one input that is sufficient on its
/// own: two runs of the same binary produce the same census. The rest are what
/// a reader needs to decide whether that binary is still the right one to have
/// run -- the sources it was built from, and the model the entry was generated
/// from with the model's own recorded inputs carried through.
fn collect_inputs(
    ws: &Path,
    binary: &Path,
    model: Option<&Path>,
    program_dirs: &[PathBuf],
) -> Result<Vec<Input>> {
    let rel = |p: &Path| -> String {
        p.strip_prefix(ws)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };
    let mut inputs = vec![Input {
        role: "binary",
        path: rel(binary),
        digest: file_digest(binary)?,
    }];

    if model.is_none() && !program_dirs.is_empty() {
        // Issue 2983 -- the owned road records ABSOLUTE paths, as its stated
        // census does (`record_stated_empty_census`). Its `ws` is the entry
        // PACKAGE, while the configure stamp reads the census against the
        // PROJECT root: relative to the package, the entry's own source tree
        // was `""`, which the stamp resolved to the whole workspace, so every
        // taken owned census read stale to configure and the host configure
        // ran unseeded.
        let abs = |p: &Path| -> String { p.to_string_lossy().into_owned() };
        program_inputs(program_dirs, &abs, &mut inputs)?;
        return Ok(inputs);
    }

    let Some(model_path) = model else {
        // Issue 1556 item 4 -- a STANDALONE leaf has no model, so its
        // provenance is its own program: the `src/` tree and the
        // `CMakeLists.txt` that builds it. NOT the whole leaf: its
        // `system.toml` is where the declaration this census replaces lives,
        // and deleting that declaration must not make the census stale.
        if ws.join("CMakeLists.txt").is_file()
            && ws
                .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                .is_file()
        {
            let src = ws.join("src"); // source-root: package-src
            if src.is_dir() {
                inputs.push(Input {
                    role: "source_tree",
                    path: rel(&src),
                    digest: crate::orchestration::metadata_refresh::source_digest(&src)?,
                });
            }
            let cml = ws.join("CMakeLists.txt");
            inputs.push(Input {
                role: "build_file",
                path: rel(&cml),
                digest: file_digest(&cml)?,
            });
            // Issue 2043 -- a ported ament workspace's packages sit OUTSIDE the
            // leaf (`../src/<pkg>`), so the host build's program manifest names
            // them; each is a source tree the census is stale against. A
            // directory inside the leaf is already covered above.
            let build = ws.join("build").join("census-host");
            if census_program_path(&build).is_file() {
                let (_, sources) = read_census_program(&build)?;
                let mut seen = std::collections::BTreeSet::new();
                for dir in sources {
                    if dir.starts_with(ws) || !dir.is_dir() || !seen.insert(dir.clone()) {
                        continue;
                    }
                    inputs.push(Input {
                        role: "source_tree",
                        path: rel(&dir),
                        digest: crate::orchestration::metadata_refresh::source_digest(&dir)?,
                    });
                }
            }
        }
        return Ok(inputs);
    };

    // phase-460 W1 -- the ONE gate, before the read. A refused or stale model
    // must not become provenance: a census stamped with it would claim an
    // ancestry the artifact does not have.
    crate::model_gate::verify(model_path, None)
        .map_err(|r| eyre::eyre!("{r}"))
        .wrap_err("the model this census would be stamped with")?;
    if !model_path.is_file() {
        bail!("--model `{}` does not exist", model_path.display());
    }
    inputs.push(Input {
        role: "model",
        path: rel(model_path),
        digest: file_digest(model_path)?,
    });

    // Issue 1680 -- the bringup's capability axes, which decide what the
    // census binary was BUILT with (and so whether it registers the parameter
    // and lifecycle service families the recorder counts). Only the axes, never
    // the file: see `metadata_refresh::capabilities_digest`.
    if let Some(bringup) = crate::model_gate::infer_bringup_dir(model_path) {
        let system_toml = bringup.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML);
        if system_toml.is_file() {
            inputs.push(Input {
                role: "capabilities",
                path: rel(&system_toml),
                digest: crate::orchestration::metadata_refresh::capabilities_digest(&system_toml)
                    .map_err(|e| eyre::eyre!("{e}"))?,
            });
        }
    }

    let raw = std::fs::read_to_string(model_path)
        .wrap_err_with(|| format!("cannot read `{}`", model_path.display()))?;
    let Ok(system) = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw) else {
        // Not fatal: the census is the binary's, and a model this reader
        // cannot parse costs provenance, not correctness.
        return Ok(inputs);
    };
    inputs.push(Input {
        role: "launch_nodes",
        path: rel(model_path),
        digest: crate::orchestration::metadata_refresh::launch_nodes_digest(model_path)
            .map_err(|e| eyre::eyre!("{e}"))?,
    });

    // The model's own recorded inputs, carried through rather than re-derived
    // (RFC-0063: a derived artifact carries its inputs' digests, and the model
    // is itself derived).
    let bringup = crate::model_gate::infer_bringup_dir(model_path);
    for input in &system.meta.inputs {
        let path = match &bringup {
            Some(dir) => rel(&nros_orchestration_ir::model_location::recorded_input_path(
                dir,
                std::path::Path::new(&input.path),
            )),
            None => input.path.clone(),
        };
        inputs.push(Input {
            role: "model_input",
            path,
            digest: format!("sha256:{}", input.sha256),
        });
    }

    // One digest per COMPONENT SOURCE TREE: the packages this model's nodes
    // come from, and no others. A workspace-wide digest would make every
    // census stale on an unrelated package's edit.
    let packages: BTreeSet<&str> = system
        .structure
        .nodes
        .values()
        .filter_map(|n| n.pkg.as_deref())
        .collect();
    if !packages.is_empty()
        && let Ok(discovered) = crate::orchestration::workspace::Workspace::discover(ws)
    {
        for pkg in packages {
            let Some(found) = discovered.packages.iter().find(|p| p.name == pkg) else {
                continue;
            };
            let Ok(digest) = crate::orchestration::metadata_refresh::source_digest(&found.root)
            else {
                continue;
            };
            inputs.push(Input {
                role: "source_tree",
                path: rel(&found.root),
                digest,
            });
        }
    }

    Ok(inputs)
}

/// The one-line count a run prints.
///
/// The acceptance of this wave is a number per kind, so the verb says the
/// numbers rather than "wrote a file". The field names are the recorder's own
/// (`services` for the server half, `timers` carrying guard conditions under
/// their own kind); parameters are a TOP-LEVEL array keyed by node, not a
/// per-node one, which is where a reader that assumed symmetry would go wrong.
fn summarise(recorded: &serde_json::Value) -> String {
    let nodes = recorded.get("nodes").and_then(|n| n.as_array());
    let per_node = |key: &str| -> usize {
        nodes
            .map(|nodes| {
                nodes
                    .iter()
                    .filter_map(|n| n.get(key).and_then(|v| v.as_array()))
                    .map(|a| a.len())
                    .sum()
            })
            .unwrap_or(0)
    };
    // Issue 2589: a READ row (`"read": true`) is not a declared parameter.
    let parameters = recorded
        .get("parameters")
        .and_then(|p| p.as_array())
        .map(|a| {
            a.iter()
                .filter(|r| r.get("read").and_then(|v| v.as_bool()) != Some(true))
                .count()
        })
        .unwrap_or(0);
    format!(
        "{} node(s), {} sub / {} pub / {} service server / {} service client / {} timer \
         slot(s) / {} parameter(s)",
        nodes.map(|a| a.len()).unwrap_or(0),
        per_node("subscribers"),
        per_node("publishers"),
        per_node("services"),
        per_node("service_clients"),
        per_node("timers"),
        parameters,
    )
}

#[cfg(test)]
mod base_paths_flag_tests {
    use super::TakeArgs;
    use clap::Parser;
    use std::path::PathBuf;

    #[derive(Parser)]
    struct Take {
        #[command(flatten)]
        args: TakeArgs,
    }

    /// Issue 3121 -- `nros dev census take` takes configure's `--base-paths`,
    /// one struct (`BasePathsArgs`) so the flag reads the same on both.
    #[test]
    fn take_accepts_the_base_paths_flag() {
        let t = Take::try_parse_from(["take", "--image", "demo:threadx", "--base-paths", ".."])
            .unwrap();
        assert_eq!(t.args.image.as_deref(), Some("demo:threadx"));
        assert_eq!(t.args.sources.base_paths, [PathBuf::from("..")]);
    }
}

#[cfg(test)]
mod tests {
    /// GitHub #7296 -- every executor knob `nros-node` sizes from the sizing
    /// descriptor reaches the census host, which names none: floored in
    /// `census_host_env`, or named as unable to stop a census.
    ///
    /// The set is READ from the build script (each `env_usize_described`
    /// call), never listed here, so a table that gains a descriptor field
    /// later fails this test until its census-host answer is written.
    #[test]
    fn census_host_floors_every_descriptor_sized_executor_table() {
        let build_rs =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../core/nros-node/build.rs");
        let text = std::fs::read_to_string(&build_rs)
            .unwrap_or_else(|e| panic!("read {}: {e}", build_rs.display()));
        let mut described = std::collections::BTreeSet::new();
        for (at, _) in text.match_indices("env_usize_described(") {
            let rest = &text[at + "env_usize_described(".len()..];
            let rest = rest.trim_start();
            // The `fn` definition's parameter list is not a call.
            let Some(lit) = rest.strip_prefix('"') else {
                continue;
            };
            let name = &lit[..lit.find('"').expect("closing quote")];
            described.insert(name.to_string());
        }
        assert!(
            described.contains("NROS_EXECUTOR_MAX_AGE_MONITORS")
                && described.contains("NROS_EXECUTOR_MAX_CBS"),
            "the build-script reader found the descriptor-sized knobs: {described:?}"
        );
        let env = super::census_host_env();
        let floored = |k: &str| env.iter().any(|(ek, _)| *ek == k);
        let unfloored: Vec<_> = described
            .iter()
            .filter(|k| {
                !floored(k)
                    && !super::CENSUS_HOST_UNFLOORED_EXECUTOR_KNOBS
                        .iter()
                        .any(|(n, _)| n == k)
            })
            .collect();
        assert!(
            unfloored.is_empty(),
            "nros-node sizes {unfloored:?} from the sizing descriptor, which the census host \
             build does not name: floor each in CENSUS_HOST_BOOT_TABLE_FLOORS, or say in \
             CENSUS_HOST_UNFLOORED_EXECUTOR_KNOBS why it cannot stop a census"
        );
        // Each exemption names a knob the build script still reads, and none
        // is also floored.
        for (k, _) in super::CENSUS_HOST_UNFLOORED_EXECUTOR_KNOBS {
            assert!(described.contains(k), "stale exemption {k}");
            assert!(!floored(k), "{k} is both floored and exempted");
        }
    }

    /// GitHub #7402 -- every table the census host floors takes the image's
    /// derived count when that is larger, or says why the inventory has none.
    /// Read from `census_host_env` itself, so a floor added later fails here
    /// until its derived source is named.
    #[test]
    fn census_host_floors_take_the_derived_count_or_say_why_not() {
        let not_a_table = [super::LEAF_CENSUS_HOST_ENV, "NROS_LOG_FORMAT"];
        let derived = |k: &str| {
            super::CENSUS_HOST_DERIVED_FLOORS
                .iter()
                .any(|(n, _)| *n == k)
        };
        let excused = |k: &str| {
            super::CENSUS_HOST_UNDERIVED_FLOORS
                .iter()
                .any(|(n, _)| *n == k)
        };
        let env = super::census_host_env();
        let floored: Vec<&str> = env
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| !not_a_table.contains(k))
            .collect();
        let missing: Vec<_> = floored
            .iter()
            .filter(|k| !derived(k) && !excused(k))
            .collect();
        assert!(
            missing.is_empty(),
            "the census host floors {missing:?} at a constant: name the inventory variable \
             that derives each in CENSUS_HOST_DERIVED_FLOORS, or say in \
             CENSUS_HOST_UNDERIVED_FLOORS why there is none"
        );
        for (k, _) in super::CENSUS_HOST_DERIVED_FLOORS
            .iter()
            .chain(super::CENSUS_HOST_UNDERIVED_FLOORS.iter())
        {
            assert!(floored.contains(k), "{k} is listed but not floored");
            assert!(
                !(derived(k) && excused(k)),
                "{k} is both derived and excused"
            );
        }
        // Every derived source is one the inventory fragment writes.
        let inv = include_str!("../entity_inventory.rs");
        for (_, var) in super::CENSUS_HOST_DERIVED_FLOORS {
            assert!(
                inv.contains(&format!("set({var} ")),
                "{var} is never written"
            );
        }
    }

    /// GitHub #7402 -- the case reported: a host image holding 92 callback
    /// slots boots on the census host, whose callback table is above it with
    /// or without a derived count; and an image the inventory derives past
    /// the ceiling takes its own count, while one within it gets no raised
    /// row and shares the runtime.
    #[test]
    fn a_census_host_past_64_callbacks_takes_the_derived_count() {
        let cbs = super::census_host_env()
            .into_iter()
            .filter(|(k, _)| *k == "NROS_EXECUTOR_MAX_CBS")
            .map(|(_, v)| v.parse::<usize>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(cbs.len(), 1, "the callback table is stated once: {cbs:?}");
        assert!(cbs[0] >= 92, "{cbs:?}");
        let mut vars = std::collections::BTreeMap::new();
        vars.insert(
            "NROS_DERIVED_EXECUTOR_MAX_CBS".to_string(),
            "300".to_string(),
        );
        vars.insert(
            "NROS_DERIVED_EXECUTOR_MAX_NODES".to_string(),
            "4".to_string(),
        );
        assert_eq!(
            super::census_host_raised_floors(&vars),
            ["NROS_EXECUTOR_MAX_CBS=300"]
        );
        vars.insert(
            "NROS_DERIVED_EXECUTOR_MAX_CBS".to_string(),
            "92".to_string(),
        );
        assert!(super::census_host_raised_floors(&vars).is_empty());
        // A node count past the census node table raises nros-rmw-cffi's too.
        vars.insert(
            "NROS_DERIVED_EXECUTOR_MAX_NODES".to_string(),
            "70".to_string(),
        );
        assert_eq!(
            super::census_host_raised_floors(&vars),
            ["NROS_EXECUTOR_MAX_NODES=70", "NROS_RMW_MAX_NODES=70"]
        );
    }

    /// GitHub #7296 -- the case reported: a contract with 15 age rows and 7
    /// rate rows boots on the census host, whose tables are floored above
    /// both, never at the crate default 8.
    #[test]
    fn the_census_host_holds_more_monitor_rows_than_the_crate_default() {
        let env = super::census_host_env();
        let get = |k: &str| {
            env.iter()
                .find(|(ek, _)| *ek == k)
                .map(|(_, v)| v.parse::<usize>().unwrap())
                .unwrap_or_else(|| panic!("{k} not stated on the census host"))
        };
        assert!(get("NROS_EXECUTOR_MAX_AGE_MONITORS") >= 15);
        assert!(get("NROS_EXECUTOR_MAX_MONITORS") >= 7);
    }

    // GitHub #7040
    /// `refuse` yields the typed refusal configure sorts by; `warn` passes.
    #[test]
    fn a_refused_missing_census_is_typed_and_a_warned_one_passes() {
        use crate::orchestration::cargo_metadata_schema::CensusPolicy;
        let e = super::freshness_verdict(
            CensusPolicy::Refuse,
            "missing",
            "no census at `p`",
            None,
            None,
        )
        .expect_err("refuse refuses");
        let c = super::census_not_taken(&e).expect("typed");
        assert_eq!(c.summary(), "census missing: no census at `p`");
        assert!(format!("{e}").contains("nros configure --census"), "{e}");
        super::freshness_verdict(CensusPolicy::Warn, "stale", "moved", None, None)
            .expect("warn passes");
    }

    /// Issue 3109 -- `nros setup --workspace` provisions `CENSUS_HOST_RMW`
    /// for a host census build that inherits the root CMakeLists' default, so
    /// the two have to name the same backend.
    #[test]
    fn census_host_rmw_is_the_root_default() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let cmake = std::fs::read_to_string(root.join("CMakeLists.txt")).expect("CMakeLists.txt");
        let want = format!("set(NROS_RMW \"{}\" CACHE", super::CENSUS_HOST_RMW);
        assert!(
            cmake.contains(&want),
            "the root CMakeLists.txt no longer defaults NROS_RMW to `{}`; move \
             CENSUS_HOST_RMW with it",
            super::CENSUS_HOST_RMW
        );
    }

    /// #6615 -- the contract join reads the same `[census.waive]` table the
    /// census check does, from the bringup's `system.toml`; no file waives
    /// nothing, and a malformed one is an error rather than an empty table.
    #[test]
    fn census_waivers_reads_the_bringups_table() {
        let t = tempfile::tempdir().unwrap();
        let toml = t.path().join("system.toml");
        assert!(census_waivers(Some(&toml)).unwrap().is_empty());
        std::fs::write(
            &toml,
            "[census.waive.\"controller:sub:/vehicle/driving_command\"]\n\
             reason = \"created only when supervision_mode = vp\"\n",
        )
        .unwrap();
        let w = census_waivers(Some(&toml)).unwrap();
        assert_eq!(
            w.get("controller:sub:/vehicle/driving_command")
                .map(String::as_str),
            Some("created only when supervision_mode = vp")
        );
        std::fs::write(&toml, "[census.waive.\"x\"]\n").unwrap();
        assert!(
            census_waivers(Some(&toml)).is_err(),
            "a waiver with no reason"
        );
    }

    /// GitHub #5405 -- a board-only bringup's take is a note naming what to
    /// declare, and `nros build` still recognises it after the error gains
    /// context on its way up.
    #[test]
    fn a_board_only_bringup_reports_its_census_as_not_taken() {
        use eyre::WrapErr;
        let e: eyre::Result<()> = Err(eyre::Report::new(super::NoHostImage {
            image: "island_bringup:zephyr".to_string(),
            bringup: "island_bringup".to_string(),
        }));
        let e = e.wrap_err("taking a census").unwrap_err();
        let n = e
            .downcast_ref::<super::NoHostImage>()
            .expect("still a NoHostImage under context");
        let msg = n.to_string();
        assert!(
            msg.contains("`island_bringup:zephyr`: no census taken"),
            "{msg}"
        );
        assert!(msg.contains("declares no host image"), "{msg}");
        assert!(msg.contains("[image.linux] board = \"linux\""), "{msg}");
        assert!(!msg.contains("could not take"), "{msg}");
    }
    /// Issue 2433 -- an owned entry is census-sized only when its package
    /// builds a program a host build can run: `nano_ros_add_executable`
    /// outside a comment. A typed carrier (`nros_components_register_node`)
    /// and a package with no CMakeLists keep their old road.
    #[test]
    fn only_an_owned_entry_that_builds_a_program_is_census_sized() {
        let t = tempfile::tempdir().unwrap();
        let pkg = |name: &str, cmake: Option<&str>| {
            let d = t.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            if let Some(c) = cmake {
                std::fs::write(d.join("CMakeLists.txt"), c).unwrap();
            }
            d
        };
        let program = pkg(
            "program",
            Some("nano_ros_add_executable(talker src/main.c)\n"),
        );
        assert!(owned_entry_is_census_sized(&program));
        let carrier = pkg(
            "carrier",
            Some(
                "# links through `nano_ros_add_executable()` (the entry road)\n\
                 nros_components_register_node(lib TYPED DEPLOY threadx)\n",
            ),
        );
        assert!(
            !owned_entry_is_census_sized(&carrier),
            "a typed carrier builds no program (the comment is not a call)"
        );
        assert!(!owned_entry_is_census_sized(&pkg("bare", None)));
    }

    /// An owned entry is sized by its census only when its bringup declares no
    /// component. One that boots the bringup's `[[component]]` rows (a
    /// launch-only entry named `<image>_entry`) has a model, and the model road
    /// counts the components' entities.
    #[test]
    fn an_owned_entry_of_a_bringup_with_components_takes_no_census() {
        let t = tempfile::tempdir().unwrap();
        let entry = t.path().join("freertos_posix_entry");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("CMakeLists.txt"),
            "nano_ros_add_executable(app BOARD freertos-posix BRINGUP ../b LAUNCH default \
             TYPED DEPLOY freertos-posix)\n",
        )
        .unwrap();
        let bringup = |name: &str, toml: &str| {
            let d = t.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("system.toml"), toml).unwrap();
            d
        };
        let with_components = bringup(
            "with_components",
            "[system]\nname = \"b\"\n\n[[component]]\npkg = \"p\"\nclass = \"p::C\"\nname = \"c\"\n",
        );
        let without = bringup("without", "[system]\nname = \"b\"\n");
        assert!(owned_entry_is_census_sized(&entry));
        assert!(!owned_entry_census_applies(&with_components, &entry));
        assert!(owned_entry_census_applies(&without, &entry));
    }

    /// User ruling 2026-12-02 -- a HOST image's owned entry is sized by its
    /// census only when the bringup states `[system] entities = "census"`; a
    /// cross image's is either way, and the opt-in does not override the
    /// rule that a bringup with components takes no owned-entry census.
    #[test]
    fn a_host_owned_entry_takes_a_census_only_when_its_bringup_opts_in() {
        let t = tempfile::tempdir().unwrap();
        let entry = t.path().join("census_port_fanout");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("CMakeLists.txt"),
            "nano_ros_add_executable(census_port_fanout src/fanout.cpp)\n",
        )
        .unwrap();
        let bringup = |name: &str, system_extra: &str, rest: &str| {
            let d = t.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("system.toml"),
                format!(
                    "[system]\nname = \"b\"\nrmw = \"zenoh\"\ndomain_id = 0\n{system_extra}\n\
                     [image.linux]\nboard = \"linux\"\nentry = \"census_port_fanout\"\n{rest}"
                ),
            )
            .unwrap();
            d
        };
        let plain = bringup("plain", "", "");
        let opted = bringup("opted", "entities = \"census\"", "");
        let defaults = bringup("defaults", "entities = \"defaults\"", "");
        let opted_with_components = bringup(
            "opted_with_components",
            "entities = \"census\"",
            "\n[[component]]\npkg = \"p\"\nclass = \"p::C\"\nname = \"c\"\n",
        );
        assert!(owned_entry_is_census_sized(&entry));
        assert!(!bringup_asks_census(&plain));
        assert!(bringup_asks_census(&opted));
        assert!(!bringup_asks_census(&defaults));

        // Host: only the opted-in bringup.
        assert!(!owned_entry_census_applies_to(&plain, &entry, true));
        assert!(owned_entry_census_applies_to(&opted, &entry, true));
        assert!(!owned_entry_census_applies_to(&defaults, &entry, true));
        assert!(!owned_entry_census_applies_to(
            &opted_with_components,
            &entry,
            true
        ));
        // Cross: unchanged by the word.
        assert!(owned_entry_census_applies_to(&plain, &entry, false));
        assert!(owned_entry_census_applies_to(&opted, &entry, false));
        assert!(!owned_entry_census_applies_to(
            &opted_with_components,
            &entry,
            false
        ));

        // A stock ament package (the book's ported node, CMakeLists unedited)
        // is a program on the host opt-in only; a cross board still needs
        // `nano_ros_add_executable`.
        let ament = t.path().join("ament_node");
        std::fs::create_dir_all(&ament).unwrap();
        std::fs::write(
            ament.join("CMakeLists.txt"),
            "find_package(ament_cmake REQUIRED)\n\
             # add_executable(commented_out x.cpp)\n\
             add_executable(my_node src/my_node.cpp)\n\
             ament_package()\n",
        )
        .unwrap();
        assert!(!owned_entry_is_census_sized(&ament));
        assert!(builds_ament_program(&ament));
        assert!(owned_entry_census_applies_to(&opted, &ament, true));
        assert!(!owned_entry_census_applies_to(&plain, &ament, true));
        assert!(!owned_entry_census_applies_to(&opted, &ament, false));
        let lib_only = t.path().join("lib_only");
        std::fs::create_dir_all(&lib_only).unwrap();
        std::fs::write(
            lib_only.join("CMakeLists.txt"),
            "# add_executable(x y.cpp)\nadd_library(core src/core.cpp)\n",
        )
        .unwrap();
        assert!(!builds_ament_program(&lib_only));
    }

    /// User ruling 2026-12-02 -- the host census build of a stock ament
    /// program gets the root a ported workspace writes (nano-ros, then the
    /// ament surface), once, behind a guard every nested `project()` inherits;
    /// any other program's census build gets none of it.
    #[test]
    fn the_census_build_of_an_ament_program_gets_the_ported_root() {
        let tmp = tempfile::tempdir().unwrap();
        let ament = write_zephyr_census_stub(&tmp.path().join("a"), &[], true).unwrap();
        let text = std::fs::read_to_string(ament.join(CENSUS_PROJECT_INCLUDE)).unwrap();
        assert!(text.contains("if(NOT _NROS_CENSUS_AMENT_ROOT)"), "{text}");
        assert!(text.contains("set(_NROS_CENSUS_AMENT_ROOT TRUE)"), "{text}");
        assert!(
            text.contains("add_subdirectory(\"${NROS_REPO_DIR}\" nano_ros)"),
            "{text}"
        );
        assert!(text.contains("cmake/NanoRosAmentSurface.cmake"), "{text}");
        let plain = write_zephyr_census_stub(&tmp.path().join("p"), &[], false).unwrap();
        let text = std::fs::read_to_string(plain.join(CENSUS_PROJECT_INCLUDE)).unwrap();
        assert!(!text.contains("NanoRosAmentSurface"), "{text}");
    }

    /// Issue 2433 -- an owned entry's census that cannot be taken refuses by
    /// default; `[census] on_missing = "warn"` turns it into one warning that
    /// names the image, the package, the reason and the file that chose it.
    #[test]
    fn an_owned_census_failure_refuses_unless_the_bringup_says_warn() {
        use crate::orchestration::cargo_metadata_schema::CensusPolicy;
        let pkg = Path::new("/ws/src/errno_probe");
        let toml = Path::new("/ws/src/errno_probe_bringup/system.toml");
        let refused = owned_census_fallback(
            CensusPolicy::Refuse,
            "b:img",
            pkg,
            toml,
            eyre::eyre!("census run exited 1"),
        );
        assert!(refused.is_err());
        let w = owned_census_fallback(
            CensusPolicy::Warn,
            "b:img",
            pkg,
            toml,
            eyre::eyre!("census run exited 1"),
        )
        .unwrap();
        for part in [
            "b:img",
            "`errno_probe`",
            "census run exited 1",
            "on_missing",
            "system.toml",
        ] {
            assert!(w.contains(part), "{part}: {w}");
        }
    }

    /// RFC-0071 D19 -- an owned-entry image whose bringup declares no
    /// component and no launch has no SystemModel, so the census sites skip
    /// it instead of failing to resolve one; any component row, an authored
    /// `launch/`, or a generated entry keeps the question.
    #[test]
    fn an_owned_entry_with_no_component_has_no_model_to_census() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        let owned = crate::orchestration::image::ImageBlock {
            entry: Some("probe".into()),
            ..Default::default()
        };
        std::fs::write(b.join("system.toml"), "[system]\nname = \"p\"\n").unwrap();
        assert!(owned_entry_without_model(b, &owned));
        assert!(
            !owned_entry_without_model(b, &crate::orchestration::image::ImageBlock::default()),
            "a generated entry resolves its model"
        );
        std::fs::write(
            b.join("system.toml"),
            "[system]\nname = \"p\"\n\n[[component]]\npkg = \"probe\"\n\
             class = \"probe::P\"\nname = \"p\"\n",
        )
        .unwrap();
        assert!(
            !owned_entry_without_model(b, &owned),
            "a component row makes a model"
        );
        std::fs::write(b.join("system.toml"), "[system]\nname = \"p\"\n").unwrap();
        std::fs::create_dir_all(b.join("launch")).unwrap();
        assert!(
            !owned_entry_without_model(b, &owned),
            "an authored launch makes a model"
        );
    }

    /// Issue 2737 -- every reader that derives from an image's model maps its
    /// failure through one rule: for an owned entry with no model it is
    /// "nothing declared" (never refused under `NROS_PROBE_FAILURE=refuse`),
    /// and for any other image it stays a failure.
    #[test]
    fn a_failed_derivation_of_an_owned_entry_without_a_model_declares_nothing() {
        use crate::resolve::NotDerived;
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        std::fs::write(b.join("system.toml"), "[system]\nname = \"p\"\n").unwrap();
        let owned = crate::orchestration::image::ImageBlock {
            entry: Some("probe".into()),
            ..Default::default()
        };
        let failed = || NotDerived::Failed("cannot resolve the SystemModel".into());
        assert!(matches!(
            owned_entry_declares_nothing(b, &owned, failed()),
            NotDerived::NothingDeclared(_)
        ));
        assert!(
            matches!(
                owned_entry_declares_nothing(
                    b,
                    &crate::orchestration::image::ImageBlock::default(),
                    failed()
                ),
                NotDerived::Failed(_)
            ),
            "a generated entry has a model, so its failure stays a failure"
        );
    }

    /// Issue 2735 -- a standalone cross C/C++ leaf with no `[[component]]`
    /// and a program its census can run is sized on the leaf road and has no
    /// SystemModel; a component row, an authored `launch/`, a workspace
    /// bringup (`root` above it) or a leaf with no program keeps the model
    /// road's question.
    #[test]
    fn a_census_sized_leaf_with_no_component_has_no_model() {
        let t = tempfile::tempdir().unwrap();
        let leaf = t.path();
        let img = crate::orchestration::image::ImageBlock::default();
        std::fs::write(
            leaf.join("package.xml"),
            "<package><name>p</name></package>\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "find_package(Zephyr)\nproject(p)\nnano_ros_add_executable(p src/p.cpp ROS2_MAIN)\n",
        )
        .unwrap();
        let head = "[system]\nname = \"p\"\n\n[image.zephyr]\nboard = \"mps2-an385-zephyr\"\n";
        std::fs::write(leaf.join("system.toml"), head).unwrap();
        assert_eq!(
            leaf_sized_without_model(leaf, leaf, "zephyr", &img),
            Some(leaf),
            "no component, a program: the census sizes it"
        );
        assert_eq!(
            leaf_sized_without_model(t.path().parent().unwrap(), leaf, "zephyr", &img),
            None,
            "a bringup under a workspace root is not a standalone leaf"
        );
        std::fs::write(
            leaf.join("system.toml"),
            format!("{head}\n[[component]]\npkg = \"p\"\nname = \"p\"\n"),
        )
        .unwrap();
        assert_eq!(
            leaf_sized_without_model(leaf, leaf, "zephyr", &img),
            None,
            "a component row synthesises a launch, so a model"
        );
        std::fs::write(leaf.join("system.toml"), head).unwrap();
        std::fs::create_dir_all(leaf.join("launch")).unwrap();
        assert_eq!(
            leaf_sized_without_model(leaf, leaf, "zephyr", &img),
            None,
            "an authored launch makes a model"
        );
        std::fs::remove_dir(leaf.join("launch")).unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "find_package(Zephyr)\nproject(p)\n",
        )
        .unwrap();
        assert_eq!(
            leaf_sized_without_model(leaf, leaf, "zephyr", &img),
            None,
            "no program: no census sizes it (`NoProgram` refuses on its own)"
        );
    }

    use super::*;

    /// RFC-0120 D1 (phase-530 W2) -- layer 0 never runs `nros build`. The
    /// census used to take itself by spawning this binary's `build` verb; it
    /// now builds its host image through the host tool, and nothing in this
    /// file spawns the CLI again.
    #[test]
    fn the_census_spawns_no_nros() {
        // phase-530 W2 (M6): every file the census path is made of, scanned
        // for the two ways back into layer 2 -- locating this binary again,
        // and calling `nros build`'s own front door in-process.
        let spawn = ["current", "_exe()"].concat();
        let front_door = ["build::", "run("].concat();
        for (name, src) in [
            ("entity_census.rs", include_str!("entity_census.rs")),
            ("leaf_census.rs", include_str!("../leaf_census.rs")),
        ] {
            let code: String = src
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for needle in [&spawn, &front_door] {
                assert!(
                    !code.contains(needle.as_str()),
                    "{name} contains `{needle}` -- a census must not run `nros build`"
                );
            }
        }
    }

    /// A C/C++ leaf for a CROSS board whose one component states nothing:
    /// counted by its census by default (RFC-0120 D4).
    fn default_census_leaf(dir: &Path, component: &str) {
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.c"), "int main(void){return 0;}\n").unwrap();
        std::fs::write(
            dir.join("CMakeLists.txt"),
            "project(x C)\nnano_ros_add_executable(c_talker src/main.c)\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("system.toml"),
            format!(
                "[system]\nname = \"x\"\nrmw = \"zenoh\"\n\n{component}\n\
                 [image.nuttx]\nboard = \"qemu-armv7a-nuttx\"\n"
            ),
        )
        .unwrap();
    }

    /// phase-530 W2 (M6) -- a census leaf whose host build FAILS (sources
    /// that call an RTOS API, say) is refused naming both fixes, and the
    /// default is said to be the reason.
    #[test]
    fn a_failed_host_census_build_is_refused_naming_both_fixes() {
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n",
        );
        let ran = std::cell::Cell::new(0);
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|_| {
                ran.set(ran.get() + 1);
                Ok(std::process::ExitStatus::from_raw(1 << 8))
            },
        };
        let err = take_leaf_census_with(td.path(), None, 5, false, &host).expect_err("refused");
        let msg = format!("{err:#}");
        assert_eq!(
            ran.get(),
            1,
            "the configure failed, so nothing was built after it"
        );
        assert!(msg.contains("entities = [\""), "names the tight fix: {msg}");
        assert!(
            msg.contains("entities = \"defaults\""),
            "names the loose fix: {msg}"
        );
        assert!(msg.contains("the default for a C/C++ leaf"), "{msg}");
    }

    /// A census taken from a CROSS configure's hook inherits the `CC`/`CXX`
    /// that CMake exports to its children; the host census build must not
    /// compile with them (template-copy-out's mps2-an385-freertos copy did).
    #[test]
    fn the_host_census_build_drops_the_enclosing_configures_compiler() {
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n",
        );
        let removed = std::cell::RefCell::new(Vec::new());
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|cmd| {
                let gone: Vec<String> = cmd
                    .get_envs()
                    .filter(|(_, v)| v.is_none())
                    .map(|(k, _)| k.to_string_lossy().into_owned())
                    .collect();
                removed.borrow_mut().push(gone);
                Ok(std::process::ExitStatus::from_raw(1 << 8))
            },
        };
        let _ = take_leaf_census_with(td.path(), None, 5, false, &host);
        let removed = removed.into_inner();
        assert!(!removed.is_empty(), "the host configure ran");
        for gone in &removed {
            for var in CROSS_COMPILER_ENV {
                assert!(gone.iter().any(|g| g == var), "{var} not removed: {gone:?}");
            }
        }
    }

    /// The `-DNROS_INTERFACE_SEARCH_PATH=` the host census configure ran with,
    /// when the host steps record every command they are handed.
    fn census_search_arg(cmds: &[Vec<String>]) -> Option<String> {
        cmds.first()?
            .iter()
            .find_map(|a| a.strip_prefix("-DNROS_INTERFACE_SEARCH_PATH="))
            .map(str::to_string)
    }

    /// Issue 2805 -- the host census build of an OWNED entry configures the
    /// entry's package alone, so the workspace's own message packages are on
    /// its interface search path only if the census build puts them there, as
    /// the cross build's generated root does. Without it a `<depend>` on one
    /// generated nothing and the entry failed to compile.
    #[test]
    fn an_owned_census_build_searches_the_workspaces_own_interfaces() {
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        let ws = td.path().canonicalize().unwrap();
        let pkg_xml = |name: &str, body: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                 <version>0.1.0</version>\n{body}</package>\n"
            )
        };
        let write = |rel: &str, text: &str| {
            let p = ws.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("src/local_msgs/package.xml", &pkg_xml("local_msgs", ""));
        write("src/local_msgs/msg/Tally.msg", "int32 count\n");
        write(
            "src/tests/entry/package.xml",
            &pkg_xml("entry", "  <depend>local_msgs</depend>\n"),
        );
        write(
            "src/tests/entry/CMakeLists.txt",
            "project(entry C)\nnano_ros_add_executable(entry main.c)\n",
        );
        write("src/bringup/package.xml", &pkg_xml("bringup", ""));
        write(
            "src/bringup/system.toml",
            "[system]\nname = \"b\"\n\n[image.tx]\nboard = \"threadx-linux\"\nentry = \"entry\"\n",
        );
        let cmds = std::cell::RefCell::new(Vec::new());
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|cmd| {
                cmds.borrow_mut().push(
                    cmd.get_args()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect::<Vec<_>>(),
                );
                Ok(std::process::ExitStatus::from_raw(1 << 8))
            },
        };
        let pkg = ws.join("src/tests/entry");
        let _ = take_owned_census(&ws, &pkg, "b", "tx", 5, false, &host);
        let cmds = cmds.into_inner();
        let search = census_search_arg(&cmds)
            .unwrap_or_else(|| panic!("the configure names no interface search path: {cmds:?}"));
        let first = search.split(';').next().unwrap_or_default();
        assert_eq!(
            Path::new(first),
            ws.join("src"),
            "the workspace's `src/` leads the search path: {search}"
        );
    }

    /// Issue 2805 -- a program outside any workspace (a standalone leaf) has
    /// no workspace `src/` to add, so the census build adds none.
    #[test]
    fn a_standalone_leaf_census_build_adds_no_workspace_search_path() {
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n",
        );
        let cmds = std::cell::RefCell::new(Vec::new());
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|cmd| {
                cmds.borrow_mut().push(
                    cmd.get_args()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect::<Vec<_>>(),
                );
                Ok(std::process::ExitStatus::from_raw(1 << 8))
            },
        };
        let _ = take_leaf_census_with(td.path(), None, 5, false, &host);
        let cmds = cmds.into_inner();
        assert!(!cmds.is_empty(), "the host configure ran");
        assert_eq!(census_search_arg(&cmds), None, "{cmds:?}");
    }

    /// Issue 3130 -- every census host build carries the construction floor
    /// (the probe's), so no table a constructor registers into can stop the
    /// census at a crate default. And the floor is a CONSTANT: two leaves
    /// with different components get the same environment and the same
    /// shared cargo root, so issue 2235's shared runtime keeps one key
    /// whether a leaf declares 3 parameters or 300.
    #[test]
    fn every_census_host_build_carries_one_constant_construction_floor() {
        use std::os::unix::process::ExitStatusExt;
        type Seen = Vec<(Vec<String>, Vec<(String, String)>)>;
        let take = |component: &str| -> Seen {
            let td = tempfile::tempdir().unwrap();
            default_census_leaf(td.path(), component);
            let seen = std::cell::RefCell::new(Vec::new());
            let host = HostSteps {
                missing: &|_, _| Vec::new(),
                run: &|cmd| {
                    seen.borrow_mut().push((
                        cmd.get_args()
                            .map(|a| a.to_string_lossy().into_owned())
                            // The build dir is per leaf by design.
                            .filter(|a| !a.contains(&*td.path().to_string_lossy()))
                            .collect(),
                        cmd.get_envs()
                            .filter(|(k, _)| *k != "PATH")
                            .map(|(k, v)| {
                                (
                                    k.to_string_lossy().into_owned(),
                                    v.map(|v| v.to_string_lossy().into_owned())
                                        .unwrap_or_default(),
                                )
                            })
                            .collect(),
                    ));
                    Ok(std::process::ExitStatus::from_raw(1 << 8))
                },
            };
            let _ = take_leaf_census_with(td.path(), None, 5, false, &host);
            seen.into_inner()
        };
        let small = take("[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n");
        let large = take(
            "[[component]]\npkg = \"y\"\nclass = \"y::Big\"\nname = \"big\"\n\n\
             [[component]]\npkg = \"y\"\nclass = \"y::Big\"\nname = \"big2\"\n",
        );
        assert!(!small.is_empty(), "the host configure ran");
        let (_, env) = &small[0];
        for (k, v) in census_host_env() {
            assert!(
                env.iter().any(|(ek, ev)| ek == k && *ev == v),
                "the census host configure states {k}={v}: {env:?}"
            );
        }
        assert!(
            env.iter()
                .any(|(k, v)| k == "NROS_PARAMS_MAX_PARAMETERS"
                    && v.parse::<usize>().unwrap() > 32),
            "the parameter store is floored above the crate default: {env:?}"
        );
        let shared = |seen: &Seen| {
            seen[0]
                .0
                .iter()
                .find(|a| a.starts_with("-DNROS_SHARED_CARGO_ROOT="))
                .cloned()
        };
        assert_eq!(small[0].1, large[0].1, "one environment, so one cargo key");
        assert_eq!(shared(&small), shared(&large), "one shared cargo root");
    }

    /// Fix round 2 -- a COMPONENT-LESS leaf has no `[[component]]` to write
    /// a fix into, so its refusal names `[system] entities = "defaults"`.
    #[test]
    fn a_failed_host_census_of_a_component_less_leaf_names_the_system_fix() {
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(td.path(), "");
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|_| Ok(std::process::ExitStatus::from_raw(1 << 8)),
        };
        let msg = format!(
            "{:#}",
            take_leaf_census_with(td.path(), None, 5, false, &host).expect_err("refused")
        );
        assert!(
            msg.contains("[system] entities = \"defaults\""),
            "names the system-level fix: {msg}"
        );
        assert!(
            !msg.contains("`[[component]]`:"),
            "points at no component it does not have: {msg}"
        );
    }

    /// Issue 2418 -- a leaf whose program registers no ROS entity (a
    /// self-test whose `main` is the test, `rv-virt-threadx/c/errno-isolation`)
    /// states `entities = []`, and is then sized from that: no host build, no
    /// census run, and every reader answers from the empty declaration rather
    /// than refusing for a census that could never be taken.
    #[test]
    fn a_leaf_that_registers_nothing_states_it_and_runs_no_census() {
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\nentities = []\n",
        );
        let host = HostSteps {
            missing: &|_, _| panic!("a declared leaf needs no host toolchain"),
            run: &|_| panic!("a declared leaf runs no host census build"),
        };
        take_leaf_census_with(td.path(), None, 5, false, &host).expect("nothing to take");
        assert!(!leaf_census_path(td.path()).exists(), "no census written");
        let read = crate::leaf_entity_env::declared_entities(td.path(), None)
            .expect("the declaration answers");
        assert_eq!(
            read.map(|d| d.len()),
            Some(0),
            "an empty declaration, stated"
        );
        crate::cmd::sizing_descriptor::leaf_declaration(td.path(), None)
            .expect("the composer answers from the declaration");
    }

    /// Issue 2418 -- a census whose host build succeeds but whose RUN fails
    /// and writes nothing (the self-test's RTOS-shaped setup failed on the
    /// host) names the fix for a program that registers nothing --
    /// `entities = []` on the component -- beside the two sizing fixes, and
    /// keeps the run's own error.
    #[test]
    fn a_failed_census_run_names_the_empty_declaration() {
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n",
        );
        let bin = td.path().join("build/census-host/c_talker");
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|_| {
                // The "build": leave a program that fails like the
                // self-test did, writing no census.
                std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
                crate::test_support::write_executable_stub(
                    &bin,
                    "#!/bin/sh\necho 'verdict SETUP failed'\nexit 1\n",
                );
                Ok(std::process::ExitStatus::from_raw(0))
            },
        };
        let err = take_leaf_census_with(td.path(), None, 5, false, &host).expect_err("refused");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("`entities = []` on its `[[component]]`"),
            "names the empty declaration: {msg}"
        );
        assert!(
            msg.contains("entities = \"defaults\"") && msg.contains("entities = [\"publisher"),
            "names the sizing fixes too: {msg}"
        );
        assert!(
            msg.contains("wrote nothing"),
            "keeps the run's own error: {msg}"
        );
        assert!(msg.contains("the default for a C/C++ leaf"), "{msg}");
    }

    /// Issue 2418 -- a component-less leaf has no component to write
    /// `entities = []` on, so it is told to add one.
    #[test]
    fn a_failed_census_run_of_a_component_less_leaf_says_to_add_the_component() {
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(td.path(), "");
        let msg = census_run_failure(td.path(), "");
        assert!(
            msg.contains("adding a `[[component]]` with `entities = []`"),
            "{msg}"
        );
    }

    /// Issue 2378 -- two takers of one stale leaf (two fixture rows of
    /// `examples/zephyr/c/talker`, configured at once) never run its host
    /// census build at the same time: they shared `census-host`, and each
    /// configure deleted the other's try_compile files. The host step here
    /// counts how many runs overlap; each one fails, so the second taker finds
    /// no census and must run too, after the first, never during it.
    #[test]
    fn two_takers_of_one_leaf_never_build_its_census_at_once() {
        use std::{
            os::unix::process::ExitStatusExt,
            sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            },
        };
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n",
        );
        let in_flight = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let runs = Arc::new(AtomicUsize::new(0));
        let takers: Vec<_> = (0..2)
            .map(|_| {
                let (in_flight, most, runs) = (in_flight.clone(), most.clone(), runs.clone());
                let leaf = td.path().to_path_buf();
                std::thread::spawn(move || {
                    let run = move |_: &mut Command| {
                        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        runs.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        Ok(std::process::ExitStatus::from_raw(1 << 8))
                    };
                    let host = HostSteps {
                        missing: &|_, _| Vec::new(),
                        run: &run,
                    };
                    let _ = take_leaf_census_with(&leaf, None, 5, false, &host);
                })
            })
            .collect();
        for t in takers {
            t.join().unwrap();
        }
        assert_eq!(
            runs.load(Ordering::SeqCst),
            2,
            "both takers ran a host configure"
        );
        assert_eq!(
            most.load(Ordering::SeqCst),
            1,
            "two host census configures of one leaf overlapped"
        );
    }

    /// phase-530 W2 (C3) -- a missing host tool is named, and nothing runs.
    #[test]
    fn a_missing_host_tool_refuses_before_anything_runs() {
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(
            td.path(),
            "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n",
        );
        let host = HostSteps {
            missing: &|_, _| {
                vec![crate::builder::preflight::Missing {
                    what: "a host C++ compiler".into(),
                    remedy: "install one".into(),
                }]
            },
            run: &|_| panic!("nothing may run on a host that cannot build"),
        };
        let msg = format!(
            "{:#}",
            take_leaf_census_with(td.path(), None, 5, false, &host).expect_err("refused")
        );
        assert!(
            msg.contains("a host C++ compiler") && msg.contains("install one"),
            "{msg}"
        );
    }

    /// phase-530 W2 (M6) -- the READERS apply the default, not only the
    /// classifier: with no census taken, the leaf reader and the descriptor's
    /// composer both refuse naming `take --leaf` (where before W2 they
    /// answered "nothing declared" and the image was sized at the crate
    /// defaults); a component-less leaf with a program is read the same way;
    /// `"defaults"` on the component or on `[system]` reads nothing.
    #[test]
    fn the_readers_apply_the_census_default() {
        let read = |dir: &Path| crate::leaf_entity_env::declared_entities(dir, None);
        let compose = |dir: &Path| crate::cmd::sizing_descriptor::leaf_declaration(dir, None);
        let component = "[[component]]\npkg = \"x\"\nclass = \"x::T\"\nname = \"t\"\n";
        for body in [component.to_string(), String::new()] {
            let td = tempfile::tempdir().unwrap();
            default_census_leaf(td.path(), &body);
            let e = format!("{:#}", read(td.path()).expect_err("no census taken"));
            assert!(e.contains("entity-census take --leaf"), "{e}");
            let e = format!("{:#}", compose(td.path()).err().expect("no census taken"));
            assert!(e.contains("entity-census take --leaf"), "{e}");
        }
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(td.path(), &format!("{component}entities = \"defaults\"\n"));
        assert!(read(td.path()).unwrap().is_none());
        assert!(compose(td.path()).unwrap().inventory.is_none());
        let td = tempfile::tempdir().unwrap();
        default_census_leaf(td.path(), "");
        std::fs::write(
            td.path().join("system.toml"),
            "[system]\nname = \"x\"\nrmw = \"zenoh\"\nentities = \"defaults\"\n\
             [image.nuttx]\nboard = \"qemu-armv7a-nuttx\"\n",
        )
        .unwrap();
        assert!(read(td.path()).unwrap().is_none());
        assert!(compose(td.path()).unwrap().inventory.is_none());
    }

    /// Issue 1419 -- the cargo road's layout: each image is its own cargo root
    /// at `<build>/<coord>/<entry>/`, its binary under that root's target dir.
    /// A Rust host entry is a census producer, so `take` must find it there.
    #[test]
    fn a_cargo_image_root_binary_is_found() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir
            .path()
            .join("posix-zenoh/linux_entry/target/nros-relwithdebinfo/linux_entry");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"elf").unwrap();
        assert_eq!(
            locate_entry_binary(dir.path(), "linux_entry").expect("found"),
            bin
        );
    }

    /// Issue 2043 -- a ported ament workspace names its program in the host
    /// build's manifest: one executable is the census's program; with several,
    /// the `[[component]] name` picks one, and nothing picking one refuses.
    #[test]
    fn the_census_program_manifest_names_the_binary() {
        let td = tempfile::tempdir().unwrap();
        let leaf = td.path();
        std::fs::write(leaf.join("CMakeLists.txt"), "project(ws CXX)\n").unwrap();
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"ws\"\n\n[[component]]\npkg = \"p\"\nname = \"two\"\n\
             entities = \"census\"\n\n[image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        let build = leaf.join("build").join("census-host");
        std::fs::create_dir_all(build.join("nros")).unwrap();
        let manifest = census_program_path(&build);

        std::fs::write(&manifest, "executable=one=/b/one\nsource=/w/src/p\n").unwrap();
        assert_eq!(
            census_program_binary(leaf, &build).unwrap(),
            PathBuf::from("/b/one")
        );
        let (_, sources) = read_census_program(&build).unwrap();
        assert_eq!(sources, [PathBuf::from("/w/src/p")]);

        std::fs::write(&manifest, "executable=one=/b/one\nexecutable=two=/b/two\n").unwrap();
        assert_eq!(
            census_program_binary(leaf, &build).unwrap(),
            PathBuf::from("/b/two")
        );

        std::fs::write(&manifest, "executable=one=/b/one\nexecutable=three=/b/3\n").unwrap();
        let e = census_program_binary(leaf, &build).unwrap_err().to_string();
        assert!(
            e.contains("one, three") && e.contains("[[component]] name"),
            "{e}"
        );
    }

    /// phase-583 -- the host build's manifest says when an owned entry builds
    /// several programs (each then gets a census of its own); one program is
    /// today's path.
    #[test]
    fn the_manifest_says_when_an_owned_entry_builds_several_programs() {
        let td = tempfile::tempdir().unwrap();
        let build = td.path().join("census-host");
        std::fs::create_dir_all(build.join("nros")).unwrap();
        let manifest = census_program_path(&build);
        std::fs::write(
            &manifest,
            "executable=prog_a=/b/a
source=/w/src/p
",
        )
        .unwrap();
        assert_eq!(several_census_programs(&build), None);
        std::fs::write(
            &manifest,
            "executable=prog_a=/b/a
executable=prog_b=/b/b
",
        )
        .unwrap();
        let programs = several_census_programs(&build).expect("two programs");
        assert_eq!(programs, ["prog_a", "prog_b"]);
        assert!(several_census_programs(&td.path().join("absent")).is_none());
    }

    /// GitHub #6507 -- a census written by an older recorder is STALE, never
    /// read: a recorder before version 9 filed the RESOLVED name with kind
    /// `absolute`, and the check now resolves a written name through the
    /// launch remaps, so reading one would remap it a second time.
    #[test]
    fn a_census_from_an_older_recorder_reads_stale_and_names_both_versions() {
        let td = tempfile::tempdir().unwrap();
        let leaf = td.path();
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        std::fs::write(leaf.join("src/main.cpp"), "int main(){return 0;}\n").unwrap();
        let bin = leaf.join("build/census-host/prog");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"\x7fELF").unwrap();
        let out = leaf_census_path(leaf);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let current = crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION;
        let write = |version: u32| {
            let census = Census {
                schema: CENSUS_SCHEMA,
                entry: "prog".into(),
                provenance: Provenance {
                    tool: "test".into(),
                    inputs: collect_inputs(leaf, &bin, None, &[]).unwrap(),
                    producer: None,
                },
                incomplete: None,
                stated: None,
                census: serde_json::json!({"version": version, "nodes": []}),
            };
            std::fs::write(&out, serde_json::to_string(&census).unwrap()).unwrap();
        };

        write(current);
        assert!(matches!(census_freshness(&out, leaf), Freshness::Fresh));

        write(current - 1);
        match census_freshness(&out, leaf) {
            Freshness::Stale(why) => assert_eq!(
                why,
                format!("recorder schema {}; this tree reads {current}", current - 1)
            ),
            Freshness::Fresh => panic!("an older recorder's census read fresh"),
            Freshness::Missing(why) => panic!("an older recorder's census read missing: {why}"),
        }
    }

    /// Issue 2086 -- a census of a program that creates several nodes (a
    /// ported `manual_composition`) sizes ONE inventory row per node, so the
    /// node table holds them all; it states the parameters it recorded, for
    /// the Zephyr road's parameter-store axis; and the host census build's
    /// `find_package(Zephyr)` stub is a config file `find_package` accepts.
    #[test]
    fn a_census_of_several_nodes_sizes_a_row_per_node_and_counts_its_parameters() {
        let td = tempfile::tempdir().unwrap();
        let leaf = td.path();
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        std::fs::write(leaf.join("src/main.cpp"), "int main(){return 0;}\n").unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "project(x CXX)\nnano_ros_add_executable(composed src/main.cpp)\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"x\"\nrmw = \"zenoh\"\n\n[[component]]\npkg = \"x\"\n\
             class = \"x::Talker\"\nname = \"composed\"\nentities = \"census\"\n\n\
             [image.zephyr]\nboard = \"mps2-an385-zephyr\"\n",
        )
        .unwrap();
        let publisher = |topic: &str| {
            serde_json::json!({"id": topic,
                "unresolved_topic": {"value": topic, "kind": "absolute"},
                "interface": {"package": "std_msgs", "name": "msg/String", "kind": "message"}})
        };
        let node = |id: &str, topic: &str| {
            serde_json::json!({"id": id,
                "unresolved_name": {"value": id, "kind": "relative"},
                "publishers": [publisher(topic)],
                "subscribers": [], "services": [], "service_clients": [],
                "timers": [], "actions": [], "action_clients": []})
        };
        let recorded = serde_json::json!({
            "version": crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION,
            "package": "x", "component": "composed",
            "nodes": [node("talker", "/chatter"), node("relay", "/relayed")],
            "parameters": [{"name": "rate", "node": "talker", "type": "double"}]});
        let bin = leaf.join("build/census-host/composed");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"\x7fELF").unwrap();
        let out = leaf_census_path(leaf);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let census = Census {
            schema: CENSUS_SCHEMA,
            entry: "composed".into(),
            provenance: Provenance {
                tool: "test".into(),
                inputs: collect_inputs(leaf, &bin, None, &[]).unwrap(),
                producer: None,
            },
            incomplete: None,
            stated: None,
            census: recorded,
        };
        std::fs::write(&out, serde_json::to_string(&census).unwrap()).unwrap();
        assert!(matches!(census_freshness(&out, leaf), Freshness::Fresh));

        let nodes = crate::leaf_entity_env::census_node_entities(leaf)
            .unwrap()
            .unwrap();
        let ids: Vec<&str> = nodes.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["talker", "relay"]);
        assert!(nodes.iter().all(|(_, rows)| rows.len() == 1), "{nodes:?}");

        let decl = crate::cmd::sizing_descriptor::leaf_declaration(leaf, None).unwrap();
        assert!(decl.census_backed);
        let cmake = decl.inventory.expect("the census answers").to_cmake();
        assert!(
            cmake.contains("set(NROS_DERIVED_EXECUTOR_MAX_NODES 2)"),
            "one row per node, not one per component:\n{cmake}"
        );

        assert_eq!(
            crate::leaf_entity_env::census_parameter_count(leaf),
            Some(1)
        );

        let stub = write_zephyr_census_stub(&leaf.join("build/census-host"), &[], false).unwrap();
        let text = std::fs::read_to_string(stub.join("ZephyrConfig.cmake")).unwrap();
        assert!(text.contains("set(Zephyr_FOUND TRUE)"), "{text}");
        assert!(
            !text.contains("zephyr_interface"),
            "the stub must not look like Zephyr to find_package(nano_ros)"
        );
    }

    /// Issue 2900 -- an owned entry's census is stale when the entry's
    /// `CMakeLists.txt` or `package.xml` changes, or a workspace dependency's
    /// source does, by content; and a census recorded before those were
    /// inputs (the binary alone) is not believed.
    #[test]
    fn an_owned_census_goes_stale_when_the_entrys_build_files_change() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let pkg = ws.join("src/entry_pkg");
        let dep = ws.join("src/dep_lib");
        std::fs::create_dir_all(pkg.join("src")).unwrap();
        std::fs::create_dir_all(dep.join("include")).unwrap();
        std::fs::write(pkg.join("CMakeLists.txt"), "project(entry_pkg)\n").unwrap();
        std::fs::write(pkg.join("package.xml"), "<package/>\n").unwrap();
        std::fs::write(pkg.join("src/main.c"), "int main(void){return 0;}\n").unwrap();
        std::fs::write(dep.join("include/dep.h"), "#define DEP 1\n").unwrap();
        let bin = ws.join("build/census-host/entry_pkg");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"\x7fELF").unwrap();
        let dirs = vec![pkg.clone(), dep.clone()];
        let out = ws.join("census.json");
        let write = |inputs: Vec<Input>| {
            let census = Census {
                schema: CENSUS_SCHEMA,
                entry: "entry_pkg".into(),
                provenance: Provenance {
                    tool: "test".into(),
                    inputs,
                    producer: None,
                },
                incomplete: None,
                stated: None,
                census: serde_json::json!({
                    "version": crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION,
                    "nodes": []}),
            };
            std::fs::write(&out, serde_json::to_string(&census).unwrap()).unwrap();
        };
        // Issue 2983 -- fresh to EVERY reader: the take's own check reads the
        // census against the package, the configure stamp against the
        // project root.
        let fresh = || {
            let by_pkg = matches!(census_freshness(&out, &pkg), Freshness::Fresh);
            let by_project = matches!(census_freshness(&out, ws), Freshness::Fresh);
            assert_eq!(by_pkg, by_project, "the package and the project disagree");
            by_pkg
        };

        // The shape before this fix: the binary alone. Fresh by digest, and
        // still not believed.
        write(collect_inputs(&pkg, &bin, None, &[]).unwrap());
        assert!(fresh());
        assert!(!records_entry_build_file(&out));

        write(collect_inputs(&pkg, &bin, None, &dirs).unwrap());
        assert!(fresh() && records_entry_build_file(&out));
        // Every row names its file absolutely; none is the empty path the
        // stamp resolved to the whole workspace.
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        for row in doc["provenance"]["inputs"].as_array().unwrap() {
            let path = row["path"].as_str().unwrap();
            assert!(Path::new(path).is_absolute(), "{row}");
        }
        // The shape issue 2983 found (rows relative to the package): stale to
        // the project, so not believed, and re-taken.
        let relative: Vec<Input> = collect_inputs(&pkg, &bin, None, &dirs)
            .unwrap()
            .into_iter()
            .map(|i| Input {
                path: Path::new(&i.path)
                    .strip_prefix(&pkg)
                    .map_or(i.path.clone(), |r| r.to_string_lossy().into_owned()),
                ..i
            })
            .collect();
        write(relative);
        assert!(matches!(census_freshness(&out, &pkg), Freshness::Fresh));
        assert!(!matches!(census_freshness(&out, ws), Freshness::Fresh));
        assert!(!records_entry_build_file(&out));
        for edit in [
            pkg.join("CMakeLists.txt"),
            pkg.join("package.xml"),
            dep.join("include/dep.h"),
        ] {
            write(collect_inputs(&pkg, &bin, None, &dirs).unwrap());
            assert!(fresh());
            let before = std::fs::read_to_string(&edit).unwrap();
            std::fs::write(&edit, format!("{before}# edited\n")).unwrap();
            assert!(!fresh(), "editing {} left the census fresh", edit.display());
        }
    }

    /// Issue 2983 -- every census road, read back the way `nros configure`'s
    /// stamp reads it: `census_freshness(<census>, <project root>)`
    /// (`configure_stamp::currency`). A census its taker reads as fresh must
    /// be fresh to the stamp too, or the host configure runs unseeded. The
    /// owned road recorded its rows relative to the entry PACKAGE and failed
    /// exactly this; the others are here so the next road cannot.
    #[test]
    fn every_census_road_reads_fresh_against_the_project_root() {
        use crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION;
        let write = |out: &Path, entry: &str, inputs: Vec<Input>| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            let census = Census {
                schema: CENSUS_SCHEMA,
                entry: entry.into(),
                provenance: Provenance {
                    tool: "test".into(),
                    inputs,
                    producer: None,
                },
                incomplete: None,
                stated: None,
                census: serde_json::json!({"version": RECORDER_SCHEMA_VERSION, "nodes": []}),
            };
            std::fs::write(out, serde_json::to_string(&census).unwrap()).unwrap();
        };
        let fresh =
            |census: &Path, root: &Path| matches!(census_freshness(census, root), Freshness::Fresh);

        // A workspace with an owned entry package and a sibling it depends on.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let pkg = root.join("src/entry_pkg");
        let dep = root.join("src/dep_lib");
        std::fs::create_dir_all(pkg.join("src")).unwrap();
        std::fs::create_dir_all(dep.join("include")).unwrap();
        std::fs::write(pkg.join("CMakeLists.txt"), "project(entry_pkg)\n").unwrap();
        std::fs::write(pkg.join("package.xml"), "<package/>\n").unwrap();
        std::fs::write(pkg.join("src/main.c"), "int main(void){return 0;}\n").unwrap();
        std::fs::write(dep.join("include/dep.h"), "#define DEP 1\n").unwrap();
        let bringup_dir = root.join("src/b_bringup");
        std::fs::create_dir_all(&bringup_dir).unwrap();
        std::fs::write(bringup_dir.join("system.toml"), "[system]\n").unwrap();
        let bin = root.join("build/nros/census-host/b_bringup/img/entry_pkg");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"\x7fELF").unwrap();

        // Owned, taken: run with `workspace = <the package>` (as
        // `census_host_program` runs it), read against the project root.
        let owned = owned_census_path(&root, "b_bringup", "img");
        let dirs = owned_entry_dirs(&pkg, &[]);
        write(
            &owned,
            "entry_pkg",
            collect_inputs(&pkg, &bin, None, &dirs).unwrap(),
        );
        assert!(fresh(&owned, &pkg), "the owned census, by its taker");
        assert!(
            fresh(&owned, &root),
            "the owned census, by the configure stamp"
        );
        std::fs::write(pkg.join("src/main.c"), "int main(void){return 1;}\n").unwrap();
        assert!(!fresh(&owned, &root), "an edit must still make it stale");

        // Owned, stated empty (`runs_nano_ros = false`): its own producer.
        record_stated_empty_census(
            &root,
            &pkg,
            "b_bringup",
            "stated",
            &bringup_dir.join("system.toml"),
        )
        .unwrap();
        let stated = owned_census_path(&root, "b_bringup", "stated");
        assert!(
            fresh(&stated, &root),
            "the stated census, by the configure stamp"
        );

        // Model: the workspace road runs with `workspace = <the project>`,
        // and its census sits beside the model (`model_census_fixture`).
        let model = model_census_fixture(&root);
        assert!(
            fresh(&census_path_for_model(&model), &root),
            "the model census, by the configure stamp"
        );

        // Leaf: a standalone leaf IS its project, and its census is taken
        // with `workspace = <the leaf>`.
        let leaf = root.join("leaf");
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        std::fs::write(leaf.join("CMakeLists.txt"), "project(leaf)\n").unwrap();
        std::fs::write(leaf.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(leaf.join("src/main.c"), "int main(void){return 0;}\n").unwrap();
        let leaf_bin = leaf.join("build/census-host/leaf");
        std::fs::create_dir_all(leaf_bin.parent().unwrap()).unwrap();
        std::fs::write(&leaf_bin, b"\x7fELF").unwrap();
        let leaf_out = leaf_census_path(&leaf);
        write(
            &leaf_out,
            "leaf",
            collect_inputs(&leaf, &leaf_bin, None, &[]).unwrap(),
        );
        assert!(
            fresh(&leaf_out, &leaf),
            "the leaf census, by the configure stamp"
        );
    }

    /// Issue 2899 -- the census project include adds the owned entry's
    /// workspace dependencies once, after the top `project()`, with
    /// `nano_ros` found first and dependencies in order; with none it adds
    /// nothing, so the leaf road's include is unchanged.
    #[test]
    fn the_census_include_adds_the_entrys_workspace_dependencies_in_order() {
        assert_eq!(census_deps_cmake(&[]), "");
        let dep = |name: &str, dir: &str| ProbeDep {
            name: name.to_string(),
            dir: PathBuf::from(dir),
            needs: Vec::new(),
        };
        let text = census_deps_cmake(&[
            dep("base_lib", "/ws/src/base_lib"),
            dep("mid_lib", "/ws/src/mid_lib"),
        ]);
        let guard = text
            .find("if(CMAKE_CURRENT_SOURCE_DIR STREQUAL CMAKE_SOURCE_DIR)")
            .expect("only the top project adds them");
        let once = text.find("_NROS_CENSUS_DEPS_ADDED").expect("added once");
        let find = text
            .find("find_package(nano_ros REQUIRED)")
            .expect("nano_ros first");
        let base = text
            .find(r#"add_subdirectory("/ws/src/base_lib" "nros-census-deps/base_lib")"#)
            .expect("base_lib added");
        let mid = text
            .find(r#"add_subdirectory("/ws/src/mid_lib" "nros-census-deps/mid_lib")"#)
            .expect("mid_lib added");
        assert!(
            guard < once && once < find && find < base && base < mid,
            "{text}"
        );
        assert_eq!(text.matches("_NROS_CENSUS_DEP_DIRS").count(), 2, "{text}");
        assert_eq!(text.matches("endif()").count(), 2, "{text}");

        let tmp = tempfile::tempdir().unwrap();
        let stub =
            write_zephyr_census_stub(tmp.path(), &[dep("base_lib", "/ws/src/base_lib")], false)
                .unwrap();
        let include = std::fs::read_to_string(stub.join(CENSUS_PROJECT_INCLUDE)).unwrap();
        assert!(include.contains("enable_language(C)"), "{include}");
        assert!(include.contains("nros-census-deps/base_lib"), "{include}");
    }

    /// Issue 3011 -- an owned entry nested below `src/` (ASI's FreeRTOS test
    /// entry at `src/asi_tests/asi_unit_test`) that `<depend>`s on a library
    /// at `src/asi_common` takes its census with that library added: the
    /// closure scans the workspace's whole `src/`, not the entry's parent,
    /// so the census build sees the library's include directories.
    #[test]
    fn a_nested_entrys_census_adds_its_workspace_dependency() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let entry = src.join("asi_tests/asi_unit_test");
        let lib = src.join("asi_common");
        for (dir, name, deps) in [
            (&entry, "asi_unit_test", "  <depend>asi_common</depend>\n"),
            (&lib, "asi_common", ""),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(
                dir.join("package.xml"),
                format!(
                    "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                     <version>0.0.0</version>\n{deps}</package>\n"
                ),
            )
            .unwrap();
            std::fs::write(dir.join("CMakeLists.txt"), format!("project({name})\n")).unwrap();
        }

        let deps = owned_entry_closure(&entry).unwrap();
        assert_eq!(
            deps.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["asi_common"]
        );
        assert_eq!(
            owned_entry_dirs(&entry, &deps),
            [entry.clone(), lib.clone()]
        );
        let stub = write_zephyr_census_stub(&tmp.path().join("build"), &deps, false).unwrap();
        let include = std::fs::read_to_string(stub.join(CENSUS_PROJECT_INCLUDE)).unwrap();
        let add = format!(
            r#"add_subdirectory("{}" "nros-census-deps/asi_common")"#,
            lib.to_string_lossy()
        );
        assert!(include.contains(&add), "{include}");
    }

    /// Issue 1556 items 4-5 -- a standalone leaf's census, end to end through
    /// the reader every leaf consumer calls (`leaf_entity_env::declared_entities`):
    ///
    /// * `entities = "census"` + a current census -> the census's entities,
    ///   with an action's RMW constituents folded back into the action; no
    ///   `entities` at all -> the census too (RFC-0120 D4, a C/C++ cross
    ///   leaf); `entities = "defaults"` -> nothing, census or not;
    /// * `entities = "census"` + a stale or missing census -> refused, naming
    ///   `take --leaf`;
    /// * the host census build (`NROS_LEAF_CENSUS_HOST`) reads neither;
    /// * a declaration that DISAGREES with a current census is refused;
    /// * editing `system.toml` does not stale the census (it is not the
    ///   program), editing `src/` does.
    #[test]
    fn a_leaf_census_feeds_the_leaf_reader_and_cross_checks_a_declaration() {
        let td = tempfile::tempdir().unwrap();
        let leaf = td.path();
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        std::fs::write(leaf.join("src/main.c"), "int main(void){return 0;}\n").unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "project(x C)\nnano_ros_add_executable(c_server src/main.c)\n",
        )
        .unwrap();
        let system = |entities: &str| {
            format!(
                "[system]\nname = \"x\"\nrmw = \"zenoh\"\n\n[[component]]\npkg = \"x\"\n\
                 class = \"x::S\"\nname = \"s\"\n{entities}\n[image.nuttx]\n\
                 board = \"qemu-armv7a-nuttx\"\n"
            )
        };
        std::fs::write(leaf.join("system.toml"), system("")).unwrap();
        assert_eq!(leaf_executable_name(leaf).unwrap(), "c_server");

        // The run's raw recorder document: an action server, as the RMW sees it.
        let row = |topic: &str, name: &str| {
            serde_json::json!({"id": topic,
                "unresolved_topic": {"value": topic, "kind": "absolute"},
                "unresolved_name": {"value": topic, "kind": "absolute"},
                "interface": {"package": "example_interfaces", "name": name, "kind": "message"}})
        };
        let recorded = serde_json::json!({"version": crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION, "package": "c_server",
            "component": "c_server", "nodes": [{"id": "s",
            "services": [row("/fib/_action/send_goal", "action/Fibonacci_SendGoal"),
                         row("/fib/_action/cancel_goal", "srv/CancelGoal"),
                         row("/fib/_action/get_result", "action/Fibonacci_GetResult")],
            "publishers": [row("/fib/_action/feedback", "action/Fibonacci_FeedbackMessage"),
                           row("/fib/_action/status", "msg/GoalStatusArray")],
            "subscribers": [], "timers": [], "actions": []}]});
        let bin = leaf.join("build/census-host/c_server");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"\x7fELF").unwrap();
        let out = leaf_census_path(leaf);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let write_census = || {
            let census = Census {
                schema: CENSUS_SCHEMA,
                entry: "c_server".into(),
                provenance: Provenance {
                    tool: "test".into(),
                    inputs: collect_inputs(leaf, &bin, None, &[]).unwrap(),
                    producer: None,
                },
                incomplete: None,
                stated: None,
                census: recorded.clone(),
            };
            std::fs::write(&out, serde_json::to_string(&census).unwrap()).unwrap();
        };
        write_census();
        assert!(matches!(census_freshness(&out, leaf), Freshness::Fresh));

        let read = |l: &Path| crate::leaf_entity_env::declared_entities(l, None);
        // RFC-0120 D4 -- no `entities` at all on a C/C++ cross leaf: it is
        // counted by its census by default, so the census answers.
        let got = read(leaf).unwrap().expect("the census answers by default");
        assert_eq!(got.len(), 1, "{got:?}");
        // `entities = "defaults"` is the written opt-out: nothing is stated,
        // and a census on disk is not read.
        std::fs::write(
            leaf.join("system.toml"),
            system("entities = \"defaults\"\n"),
        )
        .unwrap();
        assert!(read(leaf).unwrap().is_none(), "opted out, no answer");

        // `entities = "census"`: the census answers.
        std::fs::write(leaf.join("system.toml"), system("entities = \"census\"\n")).unwrap();
        assert!(matches!(census_freshness(&out, leaf), Freshness::Fresh));
        let got = read(leaf).unwrap().expect("the census answers");
        assert_eq!(got.len(), 1, "one action, not five constituents: {got:?}");
        assert_eq!(
            got[0].kind,
            crate::entity_inventory::EntityKind::ActionServer
        );
        assert_eq!(
            got[0].type_name.as_deref(),
            Some("example_interfaces/action/Fibonacci")
        );

        // A matching declaration is accepted; editing system.toml did not
        // stale the census.
        std::fs::write(
            leaf.join("system.toml"),
            system("entities = [\"action_server:example_interfaces/action/Fibonacci:/fib\"]\n"),
        )
        .unwrap();
        assert!(matches!(census_freshness(&out, leaf), Freshness::Fresh));
        assert_eq!(read(leaf).unwrap().unwrap().len(), 1);

        // A declaration that disagrees with the census is refused.
        std::fs::write(
            leaf.join("system.toml"),
            system("entities = [\"service_server:example_interfaces/srv/AddTwoInts:/add\"]\n"),
        )
        .unwrap();
        let err = read(leaf).unwrap_err().to_string();
        assert!(err.contains("the code creates"), "{err}");

        // A source edit stales the census. Opted in, that REFUSES and names the
        // command -- never a silent fall back to the hosted defaults.
        std::fs::write(leaf.join("system.toml"), system("entities = \"census\"\n")).unwrap();
        std::fs::write(leaf.join("src/main.c"), "int main(void){return 1;}\n").unwrap();
        assert!(matches!(census_freshness(&out, leaf), Freshness::Stale(_)));
        let err = read(leaf).unwrap_err().to_string();
        assert!(
            err.contains("stale") && err.contains("entity-census take --leaf"),
            "{err}"
        );
        // Missing: the same refusal.
        std::fs::remove_file(&out).unwrap();
        let err = read(leaf).unwrap_err().to_string();
        assert!(
            err.contains("missing") && err.contains("entity-census take --leaf"),
            "{err}"
        );
        // A declared list with no census to check it against still answers.
        std::fs::write(
            leaf.join("system.toml"),
            system("entities = [\"action_server:example_interfaces/action/Fibonacci:/fib\"]\n"),
        )
        .unwrap();
        assert_eq!(read(leaf).unwrap().unwrap().len(), 1);
    }

    /// GitHub #6805 -- a model's census from a CLI that recorded no launch
    /// nodes is stale, so the tree that hit the issue is cured by one take.
    #[test]
    fn a_model_census_that_records_no_launch_nodes_is_stale() {
        let ws = tempfile::tempdir().unwrap();
        let model = model_census_fixture(ws.path());
        let path = census_path_for_model(&model);
        assert!(matches!(
            census_freshness(&path, ws.path()),
            Freshness::Fresh
        ));
        std::fs::write(&model, "meta: { version: 6 }\nstructure: {}\n").unwrap();
        let rel = "build/nros/models/bringup/m.yaml";
        let mut doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut add = |row: serde_json::Value| {
            doc["provenance"]["inputs"]
                .as_array_mut()
                .unwrap()
                .push(row);
            std::fs::write(&path, doc.to_string()).unwrap();
            census_freshness(&path, ws.path())
        };
        let old = add(serde_json::json!({
            "role": "model", "path": rel, "digest": file_digest(&model).unwrap()
        }));
        let Freshness::Stale(why) = old else {
            panic!("a census with no launch nodes must be stale");
        };
        assert!(why.contains("which nodes its launch starts"), "{why}");
        let digest = crate::orchestration::metadata_refresh::launch_nodes_digest(&model).unwrap();
        let new = add(serde_json::json!({
            "role": "launch_nodes", "path": rel, "digest": digest
        }));
        assert!(matches!(new, Freshness::Fresh));
    }

    #[test]
    fn a_missing_binary_names_every_path_it_tried() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = locate_entry_binary(dir.path(), "island_entry")
            .expect_err("no binary was built")
            .to_string();
        assert!(err.contains("src/island_entry/island_entry"), "{err}");
        assert!(err.contains("--binary"), "{err}");
    }

    /// Issue 1419 -- the census of a model is keyed by the MODEL, so the
    /// native entry that writes it and the cross configure that reads it name
    /// one file although they are different entries in different build dirs.
    #[test]
    fn the_census_of_a_model_lives_beside_the_model_whoever_asks() {
        let model = Path::new("/ws/build/nros/models/demo_bringup/system_model.yaml");
        assert_eq!(
            census_path_for_model(model),
            Path::new("/ws/build/nros/models/demo_bringup/system_model.census.json")
        );
        // Two launch files of one bringup are two models and two censuses.
        let other = Path::new("/ws/build/nros/models/demo_bringup/service_server_model.yaml");
        assert_ne!(census_path_for_model(model), census_path_for_model(other));
    }

    /// Issue 1419 -- `nros build`'s layout, `<build>/<root>/cmake/<entry>`,
    /// is found; two roots holding one entry name is refused, not picked.
    #[test]
    fn an_nros_build_image_root_is_searched_and_an_ambiguity_refuses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let native = dir.path().join("posix-zenoh-linux").join("cmake");
        std::fs::create_dir_all(&native).unwrap();
        std::fs::write(native.join("linux_entry"), b"").unwrap();
        std::fs::create_dir_all(dir.path().join("threadx-linux-zenoh").join("cmake")).unwrap();
        assert_eq!(
            locate_entry_binary(dir.path(), "linux_entry").expect("found"),
            native.join("linux_entry")
        );

        let second = dir.path().join("posix-cyclonedds-linux").join("cmake");
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(second.join("linux_entry"), b"").unwrap();
        let err = locate_entry_binary(dir.path(), "linux_entry")
            .expect_err("two roots, one name")
            .to_string();
        assert!(err.contains("2 image roots"), "{err}");
        assert!(err.contains("posix-zenoh-linux"), "{err}");
        assert!(err.contains("posix-cyclonedds-linux"), "{err}");
    }

    /// A contract and a census that agree: one talker, one publisher on
    /// `/chatter`, no timer. Written into `dir`; returns (contract, census).
    fn agreeing_pair(dir: &Path, incomplete: Option<&str>) -> (PathBuf, PathBuf) {
        let contract = dir.join("system.contract.yaml");
        std::fs::write(
            &contract,
            "version: 1\nnodes:\n  talker:\n    pub:\n      chatter: {}\ntopics:\n  /chatter:\n    \
             type: std_msgs/msg/Int32\n    pub: [talker/chatter]\n",
        )
        .unwrap();
        let mut census = serde_json::json!({
            "schema": CENSUS_SCHEMA,
            "entry": "linux_entry",
            "provenance": { "tool": "test", "inputs": [] },
            "census": {
                "version": 3,
                "nodes": [{
                    "id": "talker",
                    "unresolved_name": { "value": "talker", "kind": "relative" },
                    "namespace": null,
                    "publishers": [{
                        "id": "/chatter",
                        "unresolved_topic": { "value": "/chatter", "kind": "absolute" },
                        "interface": { "package": "std_msgs", "name": "msg/Int32", "kind": "message" },
                    }],
                    "subscribers": [], "services": [], "service_clients": [],
                    "actions": [], "action_clients": [], "timers": [],
                }],
                "parameters": [],
            },
        });
        if let Some(why) = incomplete {
            census[INCOMPLETE_KEY] = serde_json::Value::String(why.to_string());
        }
        let path = dir.join("system_model.census.json");
        std::fs::write(&path, census.to_string()).unwrap();
        (contract, path)
    }

    fn check_args(contract: &Path, census: &Path) -> CheckArgs {
        CheckArgs {
            census: Some(census.to_path_buf()),
            contract: Some(contract.to_path_buf()),
            inventory: None,
            system_toml: None,
            model: None,
            strict: true,
            require_fresh: false,
            workspace: None,
            entry: None,
        }
    }

    /// Issue 1419 -- the negative control for the test below: the same pair,
    /// complete, passes.
    #[test]
    fn a_complete_census_that_agrees_with_its_contract_passes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (contract, census) = agreeing_pair(dir.path(), None);
        check_census(check_args(&contract, &census)).expect("contract states the code");
    }

    /// Issue 1419 -- a census whose run stopped early refuses even when every
    /// row it holds is confirmed: nothing after the failure was observed, so a
    /// partial observation cannot confirm that the contract is complete.
    #[test]
    fn an_incomplete_census_refuses_whatever_its_rows_say() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (contract, census) =
            agreeing_pair(dir.path(), Some("the census run exited exit status: 250"));
        let err = check_census(check_args(&contract, &census))
            .expect_err("an incomplete census confirms nothing")
            .to_string();
        assert!(err.contains("census INCOMPLETE"), "{err}");
        assert!(err.contains("exit status: 250"), "{err}");
    }

    /// Issue 1419 -- with no `--census`, the check reads the census of
    /// `--model`, which is where `run --model` writes it; with neither, it
    /// refuses rather than guess a path.
    #[test]
    fn with_no_census_named_the_check_needs_a_model_to_find_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (contract, _) = agreeing_pair(dir.path(), None);
        let mut args = check_args(&contract, Path::new("unused"));
        args.census = None;
        let err = check_census(args)
            .expect_err("nothing names a census")
            .to_string();
        assert!(err.contains("no --census and no --model"), "{err}");
    }

    /// Issue 1419 -- the remedy is ONE pasteable command for the image asking.
    /// A generated entry is `<image>_entry` and the model sits under its
    /// bringup, so both halves of `<bringup>:<image>` are known here.
    #[test]
    fn the_remedy_names_take_for_the_image_asking() {
        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("src/demo_bringup");
        std::fs::create_dir_all(bringup.join("config")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        let model = bringup.join("config/system_model.yaml");
        let remedy = super::census_remedy(Some("threadx_entry"), Some(&model));
        assert!(
            remedy.contains("nros configure --census demo_bringup:threadx"),
            "{remedy}"
        );
        // Neither half known: still the verb, with the shape spelled out.
        let bare = super::census_remedy(None, None);
        assert!(
            bare.contains("nros configure --census <bringup>:"),
            "{bare}"
        );
    }

    /// Issue 1419 -- `take` picks the census producer by MODEL and by board
    /// PLATFORM: a host image of the same bringup resolved from the same
    /// launch and arguments, the first by id when several share it, and never
    /// a host image of another launch.
    #[test]
    fn take_picks_the_first_host_sibling_of_the_same_model() {
        use crate::orchestration::image::ImageBlock;

        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[[model]]\nlaunch = \"multihost.launch.xml\"\nout = \"robot1_model.yaml\"\nargs = { host = \"robot1\" }\n",
        )
        .unwrap();
        let img = |board: &str, launch: Option<&str>, args: &[(&str, &str)]| ImageBlock {
            board: Some(board.to_string()),
            launch: launch.map(str::to_string),
            args: args
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..ImageBlock::default()
        };
        let row = |id: &str, block: ImageBlock| {
            (
                "demo_bringup".to_string(),
                bringup.clone(),
                id.to_string(),
                block,
            )
        };
        // Sorted by id, as `plan::all_images` returns them.
        let images = vec![
            row("linux", img("linux", None, &[])),
            row("linux_cyclonedds", img("linux", None, &[])),
            row(
                "linux_robot1",
                img("linux", Some("multihost.launch.xml"), &[("host", "robot1")]),
            ),
            row("zephyr", img("native_sim/native/64", None, &[])),
        ];
        let is_host = |b: &ImageBlock| b.board.as_deref() == Some("linux");

        let pick = |model_rel: &str| {
            super::census_producer_for(&images, "demo_bringup", model_rel, &is_host)
                .map(|(_, _, id, _)| id.as_str())
        };
        assert_eq!(pick("config/system_model.yaml"), Some("linux"));
        assert_eq!(pick("config/robot1_model.yaml"), Some("linux_robot1"));
        assert_eq!(pick("config/nobody_model.yaml"), None);
        assert_eq!(
            super::census_producer_for(
                &images,
                "other_bringup",
                "config/system_model.yaml",
                &is_host
            )
            .map(|(_, _, id, _)| id.as_str()),
            None,
            "a sibling is in the SAME bringup"
        );
    }

    /// Issue 3084 -- a cross image whose (launch, args) also serves a host
    /// image reads its OWN per-target model, and that model shares the
    /// census the host image takes: the producer is found from the cross
    /// image's (launch, args), and its census path is the host model's.
    #[test]
    fn a_cross_image_on_a_target_split_reuses_the_host_census() {
        use crate::orchestration::image::ImageBlock;

        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("island_bringup");
        std::fs::create_dir_all(bringup.join("config")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        // What `nros sync` leaves for a launch served on posix and zephyr.
        let host_model = bringup.join("config/system_model.yaml");
        let zephyr_model = bringup.join("config/system_model.zephyr.yaml");
        std::fs::write(&host_model, "").unwrap();
        std::fs::write(&zephyr_model, "").unwrap();

        let block = |board: &str| ImageBlock {
            board: Some(board.to_string()),
            ..ImageBlock::default()
        };
        let row = |id: &str, b: ImageBlock| {
            (
                "island_bringup".to_string(),
                bringup.clone(),
                id.to_string(),
                b,
            )
        };
        let images = vec![
            row("native", block("linux")),
            row("zephyr", block("zephyr")),
        ];
        let is_host = |b: &ImageBlock| b.board.as_deref() == Some("linux");

        // The zephyr image reads its own model...
        assert_eq!(
            crate::cmd::ws::image_model_rel(&bringup, &images[1].3).unwrap(),
            "config/system_model.zephyr.yaml"
        );
        assert_eq!(
            crate::cmd::ws::image_model_rel(&bringup, &images[0].3).unwrap(),
            "config/system_model.yaml"
        );
        // ...its census is taken by the host image at the same launch and args...
        let rel = super::image_model_rel(&bringup, &images[1].3).unwrap();
        assert_eq!(
            super::census_producer_for(&images, "island_bringup", &rel, &is_host)
                .map(|(_, _, id, _)| id.as_str()),
            Some("native")
        );
        // ...and both models name one census file.
        assert_eq!(
            census_path_for_model(&zephyr_model),
            census_path_for_model(&host_model)
        );
        assert_eq!(
            census_path_for_model(&zephyr_model),
            bringup.join("config/system_model.census.json")
        );
    }

    /// Issue 3084 -- the census is shared across TARGETS only. A cross image
    /// at different launch arguments is a different system, and with no host
    /// image at its arguments there is still no producer; a dotted model name
    /// with no unsplit model beside it keeps its own census.
    #[test]
    fn a_cross_image_at_other_args_still_has_no_producer() {
        use crate::orchestration::image::ImageBlock;

        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("island_bringup");
        std::fs::create_dir_all(bringup.join("config")).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[[model]]\nlaunch = \"system.launch.xml\"\nout = \"rtss_model.yaml\"\nargs = { core = \"rtss\" }\n",
        )
        .unwrap();
        let images = vec![
            (
                "island_bringup".to_string(),
                bringup.clone(),
                "native".to_string(),
                ImageBlock {
                    board: Some("linux".to_string()),
                    ..ImageBlock::default()
                },
            ),
            (
                "island_bringup".to_string(),
                bringup.clone(),
                "zephyr".to_string(),
                ImageBlock {
                    board: Some("zephyr".to_string()),
                    args: [("core".to_string(), "rtss".to_string())]
                        .into_iter()
                        .collect(),
                    ..ImageBlock::default()
                },
            ),
        ];
        let is_host = |b: &ImageBlock| b.board.as_deref() == Some("linux");
        let rel = super::image_model_rel(&bringup, &images[1].3).unwrap();
        assert_eq!(rel, "config/rtss_model.yaml");
        assert!(super::census_producer_for(&images, "island_bringup", &rel, &is_host).is_none());
        // It has a host image, so that is a mismatch to report, not a
        // board-only bringup; without the `native` image it is one.
        assert!(super::bringup_has_host_image(
            &images,
            "island_bringup",
            &is_host
        ));
        assert!(!super::bringup_has_host_image(
            &images[1..],
            "island_bringup",
            &is_host
        ));

        // GitHub #6808 -- and a DECLARED dotted model keeps its own beside
        // the default model too, with its target splits sharing that one.
        std::fs::write(
            bringup.join("system.toml"),
            "[[model]]\nlaunch = \"system.launch.xml\"\nout = \"system_model.vp.yaml\"\nargs = { mode = \"vp\" }\n",
        )
        .unwrap();
        for m in ["system_model.yaml", "system_model.vp.yaml"] {
            std::fs::write(bringup.join("config").join(m), "").unwrap();
        }
        for (model, census) in [
            ("system_model.yaml", "system_model.census.json"),
            ("system_model.freertos.yaml", "system_model.census.json"),
            ("system_model.vp.yaml", "system_model.vp.census.json"),
            (
                "system_model.vp.freertos.yaml",
                "system_model.vp.census.json",
            ),
        ] {
            assert_eq!(
                census_path_for_model(&bringup.join("config").join(model)),
                bringup.join("config").join(census),
                "{model}"
            );
        }

        let dotted = bringup.join("config/a.b.yaml");
        assert_eq!(
            census_path_for_model(&dotted),
            bringup.join("config/a.b.census.json")
        );
    }

    #[test]
    fn the_summary_counts_across_nodes_and_kinds() {
        let recorded = serde_json::json!({
            "version": 2,
            "nodes": [
                {
                    "id": "one",
                    "subscribers": [{"id": "a"}, {"id": "b"}],
                    "publishers": [{"id": "c"}],
                    "timers": [{"kind": "wall"}, {"kind": "guard_condition"}],
                    "services": [],
                },
                {
                    "id": "two",
                    "subscribers": [{"id": "d"}],
                    "publishers": [],
                    "services": [{"id": "e"}],
                },
            ],
            // Top level, keyed by node -- the recorder's shape, not a
            // per-node array.
            "parameters": [
                {"node": "one", "name": "rate"},
                {"node": "two", "name": "x"},
                {"node": "two", "name": "y"},
            ],
        });
        let line = summarise(&recorded);
        assert!(line.contains("2 node(s)"), "{line}");
        assert!(line.contains("3 sub"), "{line}");
        assert!(line.contains("1 pub"), "{line}");
        assert!(line.contains("1 service server"), "{line}");
        assert!(line.contains("2 timer slot(s)"), "{line}");
        assert!(line.contains("3 parameter(s)"), "{line}");
    }

    /// phase-530 W6 (RFC-0120 D7) -- a census document with one publisher per
    /// `pubs`, a binary digest `bin` and a callback source line `line`.
    fn census_doc(pubs: usize, bin: &str, line: u64) -> serde_json::Value {
        let publishers: Vec<serde_json::Value> = (0..pubs)
            .map(|i| serde_json::json!({ "id": format!("/chatter{i}#1"), "declaration_slot": i }))
            .collect();
        serde_json::json!({
            "schema": "nros.entity_census/1",
            "entry": "t",
            "provenance": { "tool": "nros-cli", "inputs": [
                { "role": "binary", "path": "build/census-host/t", "digest": bin }
            ]},
            "census": {
                "callbacks": [ { "id": "timer0", "kind": "timer",
                    "source": { "artifact": "src/main.c", "line": line, "column": null } } ],
                "nodes": [ { "id": "talker", "publishers": publishers } ],
                "trace": { "generator": "x", "source_artifacts": [ "src/main.c" ] },
                "version": 4
            }
        })
    }

    /// Issue 3038 -- the state that hid the defect: the host twin is gone and
    /// a fresh, complete census it took is still on disk. Refused, as a
    /// clean build dir would be; it used to be read.
    #[test]
    fn a_fresh_census_with_no_declared_producer_is_refused() {
        let doc = census_doc(1, "sha256:aa", 10);
        assert_eq!(
            reuse_decision(None, &Freshness::Fresh, Some(&doc)),
            Reuse::NoProducer
        );
        // And with nothing on disk, the refusal it always had.
        assert_eq!(
            reuse_decision(None, &Freshness::Missing("none".into()), None),
            Reuse::NoProducer
        );
    }

    /// Issue 3038 -- the producer is recorded, and a census another host
    /// image took is re-taken; one from before the record is kept.
    #[test]
    fn a_census_is_kept_only_from_the_declared_producer() {
        let mut doc = census_doc(1, "sha256:aa", 10);
        assert_eq!(
            reuse_decision(Some("b:linux"), &Freshness::Fresh, Some(&doc)),
            Reuse::Keep,
            "a census from before the record is kept"
        );
        doc["provenance"]["producer"] = serde_json::json!("b:linux");
        assert_eq!(
            reuse_decision(Some("b:linux"), &Freshness::Fresh, Some(&doc)),
            Reuse::Keep
        );
        assert!(matches!(
            reuse_decision(Some("b:linux_new"), &Freshness::Fresh, Some(&doc)),
            Reuse::Retake(Some(why)) if why.contains("`b:linux`") && why.contains("`b:linux_new`")
        ));
        assert_eq!(
            reuse_decision(
                Some("b:linux"),
                &Freshness::Stale("moved".into()),
                Some(&doc)
            ),
            Reuse::Retake(None)
        );
        let mut incomplete = doc.clone();
        incomplete[INCOMPLETE_KEY] = serde_json::json!("stopped");
        assert_eq!(
            reuse_decision(Some("b:linux"), &Freshness::Fresh, Some(&incomplete)),
            Reuse::Retake(None)
        );
    }

    /// Issue 3038 -- `run` writes the producer it is handed into the
    /// provenance, and omits the key when it has none.
    #[test]
    fn the_provenance_records_its_producer() {
        let with = serde_json::to_value(Provenance {
            tool: "t".into(),
            inputs: Vec::new(),
            producer: Some("b:linux".into()),
        })
        .unwrap();
        assert_eq!(with["producer"], "b:linux");
        let without = serde_json::to_value(Provenance {
            tool: "t".into(),
            inputs: Vec::new(),
            producer: None,
        })
        .unwrap();
        assert!(without.get("producer").is_none(), "{without}");
    }

    /// phase-530 W6 -- the census digest is what a host configure depends on,
    /// so it moves with the ENTITIES and with nothing else: a body edit moves
    /// the binary and the source lines, and must cost no re-configure.
    #[test]
    fn the_census_digest_moves_with_the_entities_only() {
        let base = census_entities_digest(&census_doc(1, "sha256:aa", 10));
        assert_eq!(
            base,
            census_entities_digest(&census_doc(1, "sha256:bb", 42)),
            "a body edit (new binary, moved lines) changed the census digest"
        );
        assert_ne!(
            base,
            census_entities_digest(&census_doc(2, "sha256:aa", 10)),
            "adding a publisher left the census digest unchanged"
        );
        let mut incomplete = census_doc(1, "sha256:aa", 10);
        incomplete[INCOMPLETE_KEY] = serde_json::json!("stopped");
        assert_ne!(
            base,
            census_entities_digest(&incomplete),
            "an incomplete census digests like a complete one"
        );
    }

    /// phase-530 W6 -- the digest file is written write-if-changed, beside the
    /// census: an unchanged digest keeps its mtime, so ninja's restat sees no
    /// change and runs no re-configure.
    #[test]
    fn the_census_digest_file_is_written_only_when_it_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let census = dir.path().join("leaf.census.json");
        std::fs::write(&census, census_doc(1, "sha256:aa", 1).to_string()).unwrap();
        let digest = write_census_digest(&census).unwrap();
        assert_eq!(digest, dir.path().join("leaf.census.digest"));
        let first = std::fs::read_to_string(&digest).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&digest)
            .unwrap()
            .set_modified(old)
            .unwrap();
        std::fs::write(&census, census_doc(1, "sha256:bb", 7).to_string()).unwrap();
        write_census_digest(&census).unwrap();
        assert_eq!(
            std::fs::metadata(&digest).unwrap().modified().unwrap(),
            old,
            "an unchanged digest was rewritten"
        );
        std::fs::write(&census, census_doc(2, "sha256:bb", 7).to_string()).unwrap();
        write_census_digest(&census).unwrap();
        assert_ne!(std::fs::read_to_string(&digest).unwrap(), first);
    }

    /// W6 fix round 1 -- an incomplete census digests by THAT it is incomplete,
    /// never by the prose reason, which names the binary's path and exit
    /// status and so moves on a rebuild that creates nothing new.
    #[test]
    fn an_incomplete_census_digests_by_its_flag_not_its_prose() {
        let mut a = census_doc(1, "sha256:aa", 1);
        a[INCOMPLETE_KEY] = serde_json::json!("the census run of `/x/a` exited 3");
        let mut b = census_doc(1, "sha256:bb", 1);
        b[INCOMPLETE_KEY] = serde_json::json!("the census run of `/y/b` exited 4");
        assert_eq!(census_entities_digest(&a), census_entities_digest(&b));
        assert_ne!(
            census_entities_digest(&a),
            census_entities_digest(&census_doc(1, "sha256:aa", 1))
        );
    }

    /// Ruling R40 -- under a non-Ninja generator the census step fails the
    /// build that moved the digest, because that build's knobs were read
    /// before the step ran.
    #[test]
    fn a_moved_digest_fails_a_build_step_that_asks() {
        let same = Some("sha256:a".to_string());
        assert!(refuse_if_digest_moved(&same, &same).is_ok());
        let err = refuse_if_digest_moved(&same, &Some("sha256:b".into()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("entities changed; build again"), "{err}");
        assert!(refuse_if_digest_moved(&None, &Some("sha256:b".into())).is_err());
    }

    /// W6 fix round 1 -- a host census build that fails DURING a build is a
    /// broken host build (a compile error, say), not a leaf whose sources
    /// call an RTOS API: that diagnosis belongs to the configure-time take,
    /// where the leaf has never been counted.
    #[test]
    fn a_host_build_failure_mid_build_names_the_build_not_an_rtos_api() {
        let leaf = Path::new("/p/leaf");
        let build = Path::new("/p/leaf/build/census-host");
        let mid = host_build_failure(leaf, build, "the build", "exit status: 1", true, "");
        assert!(!mid.contains("RTOS API"), "{mid}");
        assert!(mid.contains("host census build"), "{mid}");
        assert!(mid.contains("/p/leaf/build/census-host"), "{mid}");
        let first = host_build_failure(leaf, build, "the build", "exit status: 1", false, "");
        assert!(first.contains("RTOS API"), "{first}");
        assert!(first.contains("entities = \"defaults\""), "{first}");
    }

    /// Ruling R42 -- a workspace census beside its model, recording one
    /// component source tree, written as `run` writes it.
    fn model_census_fixture(ws: &Path) -> PathBuf {
        use crate::orchestration::metadata_refresh as mr;
        std::fs::create_dir_all(ws.join("src/comp")).unwrap();
        std::fs::write(ws.join("src/comp/node.cpp"), "// PUB /a\n").unwrap();
        let digest = mr::source_digest(&ws.join("src/comp")).unwrap();
        let dir = ws.join("build/nros/models/bringup");
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("m.yaml");
        std::fs::write(&model, "").unwrap();
        let doc = serde_json::json!({
            "schema": CENSUS_SCHEMA,
            "entry": "linux_entry",
            "provenance": { "tool": "x", "inputs": [
                { "role": "source_tree", "path": "src/comp", "digest": digest }
            ]},
            "census": { "version": mr::RECORDER_SCHEMA_VERSION, "nodes": [] },
        });
        std::fs::write(census_path_for_model(&model), doc.to_string()).unwrap();
        model
    }

    /// Issue 2960 -- a workspace image's census tree is its own, beside the
    /// image's `build/<coord>/cmake` and outside the owned road's
    /// `build/nros/census-host/<bringup>/<image>`; nothing else maps.
    #[test]
    fn a_census_host_build_gets_its_own_tree_per_coordinate() {
        // Spelled from a coordinate, as `cmake_build_dir_for` does.
        let coord = "posix-zenoh-linux-service_bringup-linux_service_server";
        let image_tree = format!("build/{coord}/cmake");
        assert_eq!(
            census_image_build_dir(&image_tree),
            Some(format!("build/nros/census-image/{coord}"))
        );
        // Nothing else maps: no coordinate, another road's dir, another root,
        // or a census tree itself.
        for other in [
            format!("build/{}", "cmake"),
            format!("build/{coord}/{}", "cargo"),
            format!("out/{coord}/{}", "cmake"),
            format!("build/nros/census-image/{coord}"),
        ] {
            assert_eq!(census_image_build_dir(&other), None, "{other}");
        }
    }

    /// Issue 2960 -- the census retarget moves the configure's `-B` and the
    /// build's `--build` when they spell the image's tree exactly, and REFUSES
    /// a command that spells it any other way rather than leaving it building
    /// into `build/<coord>/cmake` while the census tree is recorded.
    #[test]
    fn the_census_retarget_moves_an_exact_spelling_and_refuses_any_other() {
        use crate::builder::handoff::Handoff;
        let coord = "posix-zenoh-linux-b-linux";
        let image_tree = format!("build/{coord}/cmake");
        let census_tree = format!("build/nros/census-image/{coord}");
        let plan = |configure_dir: &str, build_dir: &str| crate::cmd::build::ResolvedBuild {
            launch_exec: None,
            qualified: "b:linux".to_string(),
            board: "linux".to_string(),
            platform: "posix".to_string(),
            driver: crate::builder::plan::Driver::CMake,
            handoff: Some(Handoff::new("cmake", ["--build", build_dir])),
            rmw: Some("zenoh".to_string()),
            entry_package: Some("linux_entry".to_string()),
            target: None,
            profile: None,
            cmake_build_dir: Some(image_tree.clone()),
            capabilities: Vec::new(),
            stack_floor_image: None,
            stack_floor: None,
            link: None,
            sysroot: None,
            stack_floor_raise: false,
            kernel: None,
            entry_root: None,
            configure: Some(Handoff::new("cmake", ["-S", "src", "-B", configure_dir])),
            record: Default::default(),
            output: None,
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: None,
            package_depends: None,
        };
        let root = Path::new("/w");

        // The exact spelling: both commands and the plan's dir move.
        let mut plans = vec![plan(&image_tree, &image_tree)];
        let got = retarget_to_census_tree(root, &mut plans).expect("an exact spelling moves");
        assert_eq!(got, Some(root.join(&census_tree)));
        let p = &plans[0];
        assert_eq!(p.cmake_build_dir.as_deref(), Some(census_tree.as_str()));
        let args = |h: &Option<Handoff>| -> Vec<String> {
            h.as_ref()
                .unwrap()
                .args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            args(&p.configure),
            ["-S", "src", "-B", census_tree.as_str()]
        );
        assert_eq!(args(&p.handoff), ["--build", census_tree.as_str()]);

        // Any other spelling of the image's tree, in either command, is refused.
        let absolute = format!("/w/{image_tree}");
        let trailing = format!("{image_tree}/");
        for (configure_dir, build_dir, step) in [
            (absolute.as_str(), image_tree.as_str(), "configure"),
            (image_tree.as_str(), trailing.as_str(), "build"),
        ] {
            let mut plans = vec![plan(configure_dir, build_dir)];
            let err = retarget_to_census_tree(root, &mut plans)
                .expect_err("a spelling the retarget cannot match must be refused");
            let msg = err.to_string();
            assert!(msg.contains("census host build"), "{msg}");
            assert!(msg.contains(&format!("its {step} command")), "{msg}");
            assert!(msg.contains(&image_tree), "{msg}");
        }
    }

    /// Issue 2960 -- the census hashes the binary it RAN, in its own tree, so
    /// a rebuild of the image's shared tree (the native fixture row, `nros
    /// build <bringup>:linux`) leaves it fresh, and a change to the census
    /// build's own binary makes it stale.
    #[test]
    fn a_rebuilt_shared_tree_leaves_the_census_fresh_and_a_census_tree_change_does_not() {
        use crate::orchestration::metadata_refresh as mr;
        let ws = tempfile::tempdir().expect("tempdir");
        let ws = ws.path();
        let census_bin = ws.join("build/nros/census-image/c/linux_entry");
        let shared_bin = ws.join("build/c/cmake/linux_entry");
        for b in [&census_bin, &shared_bin] {
            std::fs::create_dir_all(b.parent().unwrap()).unwrap();
            std::fs::write(b, "census variant").unwrap();
        }
        let dir = ws.join("build/nros/models/bringup");
        std::fs::create_dir_all(&dir).unwrap();
        let census = census_path_for_model(&dir.join("m.yaml"));
        let doc = serde_json::json!({
            "schema": CENSUS_SCHEMA,
            "entry": "linux_entry",
            "provenance": { "tool": "x", "inputs": [
                { "role": "binary", "path": "build/nros/census-image/c/linux_entry",
                  "digest": file_digest(&census_bin).unwrap() }
            ]},
            "census": { "version": mr::RECORDER_SCHEMA_VERSION, "nodes": [] },
        });
        std::fs::write(&census, doc.to_string()).unwrap();
        assert!(matches!(census_freshness(&census, ws), Freshness::Fresh));
        std::fs::write(&shared_bin, "the image as nros build makes it").unwrap();
        assert!(
            matches!(census_freshness(&census, ws), Freshness::Fresh),
            "a rebuild of the shared tree must not touch the census"
        );
        std::fs::write(&census_bin, "a census build of changed code").unwrap();
        assert!(matches!(census_freshness(&census, ws), Freshness::Stale(_)));
    }

    /// Issue 2960 (release blocker B35) -- a census taken before the census
    /// host build had its own tree recorded the image's shared binary. With
    /// those bytes unchanged it must still read STALE, because `take --image`
    /// (the fixture prepass, `nros build`) re-takes exactly when
    /// `census_freshness` is not fresh; if it read fresh, the image's next row
    /// build would make it stale with nothing left to re-take it. The control:
    /// a census in the current layout with an unchanged binary stays FRESH, so
    /// a take is not repeated on every run.
    #[test]
    fn a_census_recording_the_shared_tree_is_stale_by_layout_and_a_current_one_is_not() {
        use crate::orchestration::metadata_refresh as mr;
        let coord = "posix-zenoh-linux-b-linux";
        let ws = tempfile::tempdir().expect("tempdir");
        let ws = ws.path();
        let dir = ws.join("build/nros/models/bringup");
        std::fs::create_dir_all(&dir).unwrap();
        let census = census_path_for_model(&dir.join("m.yaml"));
        let write_census = |rel: &str| {
            let bin = ws.join(rel);
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            std::fs::write(&bin, "the binary the take ran").unwrap();
            let doc = serde_json::json!({
                "schema": CENSUS_SCHEMA,
                "entry": "linux_entry",
                "provenance": { "tool": "x", "inputs": [
                    { "role": "binary", "path": rel, "digest": file_digest(&bin).unwrap() }
                ]},
                "census": { "version": mr::RECORDER_SCHEMA_VERSION, "nodes": [] },
            });
            std::fs::write(&census, doc.to_string()).unwrap();
        };

        // The old layout, bytes unchanged: stale, naming why.
        let old = format!("build/{coord}/{}/linux_entry", "cmake");
        write_census(&old);
        match census_freshness(&census, ws) {
            Freshness::Stale(why) => assert!(why.contains(&old), "{why}"),
            _ => panic!("an old-layout census must read stale"),
        }

        // The current layout, bytes unchanged: fresh, so no re-take.
        write_census(&format!("build/nros/census-image/{coord}/linux_entry"));
        assert!(matches!(census_freshness(&census, ws), Freshness::Fresh));
    }

    /// Issue 2960 (B35) -- only the workspace road's old shared tree matches;
    /// the owned and leaf roads' census binaries never do, whatever their
    /// subdirectories are called.
    #[test]
    fn only_the_old_shared_tree_layout_matches() {
        let ws = Path::new("/w");
        let coord = "posix-zenoh-linux-b-linux";
        let shared = format!("build/{coord}/{}", "cmake");
        for yes in [
            format!("{shared}/linux_entry"),
            format!("{shared}/src/linux_entry/linux_entry"),
            format!("/w/{shared}/linux_entry"),
        ] {
            assert!(binary_in_shared_tree_layout(&yes, ws), "{yes}");
        }
        for no in [
            // The workspace road's census tree.
            format!("build/nros/census-image/{coord}/linux_entry"),
            // An OWNED entry's census tree, even with a `cmake` level.
            format!("build/nros/census-host/b/linux/{}/linux_entry", "cmake"),
            format!("build/nros/{}/linux_entry", "cmake"),
            // A standalone LEAF's census tree, even with a `cmake` level.
            "build/census-host/c_talker".to_string(),
            format!("build/census-host/{}/c_talker", "cmake"),
            // The tree itself, another root, another checkout.
            shared.clone(),
            format!("out/{coord}/{}/linux_entry", "cmake"),
            format!("/elsewhere/{shared}/linux_entry"),
        ] {
            assert!(!binary_in_shared_tree_layout(&no, ws), "{no}");
        }
    }

    /// Issue 2960 -- a record from before the census tree moved rebuilds the
    /// image's shared tree. It is treated as no record: a stale census then
    /// refuses naming the take (which rebuilds into the census tree), and the
    /// shared tree is never rebuilt as the census variant.
    #[test]
    fn a_record_that_names_the_shared_tree_is_not_rerun() {
        let coord = "posix-zenoh-linux-b-linux";
        let ws = tempfile::tempdir().expect("tempdir");
        let model = model_census_fixture(ws.path());
        let census = census_path_for_model(&model);
        let shared = HostBuildRecord {
            workspace: ws.path().to_path_buf(),
            build_dir: ws.path().join("build"),
            entry: "linux_entry".into(),
            steps: vec![HostBuildStep {
                // A step that would fail loudly if it ran.
                program: "false".into(),
                args: vec!["--build".into(), format!("build/{coord}/cmake")],
                cwd: Some(ws.path().to_path_buf()),
                env: vec![],
            }],
        };
        assert!(record_names_shared_tree(&shared));
        let ours = HostBuildRecord {
            steps: vec![HostBuildStep {
                args: vec!["--build".into(), format!("build/nros/census-image/{coord}")],
                ..shared.steps[0].clone()
            }],
            ..shared.clone()
        };
        assert!(!record_names_shared_tree(&ours));
        write_host_build_record(&census, &shared).unwrap();
        std::fs::write(
            ws.path().join("src/comp/node.cpp"),
            "// PUB /a\n// PUB /b\n",
        )
        .unwrap();
        let err = format!(
            "{:#}",
            take_model_in_build_with(&model, ws.path(), 5, false, true, &Default::default())
                .unwrap_err()
        );
        assert!(err.contains("nros configure --census"), "{err}");
    }

    /// Ruling R42 -- where a workspace take records the host sibling's build
    /// step, and that the record round-trips. It is not a census.
    #[test]
    fn the_host_build_record_sits_beside_the_census_and_round_trips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let census = dir.path().join("m.census.json");
        assert_eq!(
            host_build_record_path(&census),
            dir.path().join("m.census.host-build.json")
        );
        let rec = HostBuildRecord {
            workspace: dir.path().to_path_buf(),
            build_dir: dir.path().join("build"),
            entry: "linux_entry".into(),
            steps: vec![HostBuildStep {
                program: "cmake".into(),
                args: vec!["--build".into(), "build/x".into()],
                cwd: Some(dir.path().to_path_buf()),
                env: vec![("NROS_LEAF_CENSUS_HOST".into(), "1".into())],
            }],
        };
        write_host_build_record(&census, &rec).unwrap();
        assert_eq!(read_host_build_record(&census), Some(rec));
    }

    /// Ruling R42 -- in a build, a FRESH workspace census costs no host build:
    /// the take writes the digest beside the model and returns.
    #[test]
    fn a_fresh_model_census_in_a_build_runs_nothing_and_writes_its_digest() {
        let ws = tempfile::tempdir().expect("tempdir");
        let model = model_census_fixture(ws.path());
        take_model_in_build_with(&model, ws.path(), 5, false, true, &Default::default()).unwrap();
        assert!(census_digest_path(&census_path_for_model(&model)).is_file());
    }

    /// Ruling R42 -- a STALE workspace census with no recorded host build
    /// (taken by an older CLI) refuses, naming the take that records one.
    #[test]
    fn a_stale_model_census_with_no_recorded_host_build_names_the_take() {
        let ws = tempfile::tempdir().expect("tempdir");
        let model = model_census_fixture(ws.path());
        std::fs::write(
            ws.path().join("src/comp/node.cpp"),
            "// PUB /a\n// PUB /b\n",
        )
        .unwrap();
        let err = format!(
            "{:#}",
            take_model_in_build_with(&model, ws.path(), 5, false, true, &Default::default())
                .unwrap_err()
        );
        assert!(err.contains("nros configure --census"), "{err}");
    }

    /// Issue 2431 -- `[census] on_stale = "warn"` (or `on_missing`) lands in
    /// the build step as it does in the configure's check: a warning, a
    /// constant digest, and the build goes on. `refuse`, the default, still
    /// refuses (the test above).
    #[test]
    fn a_census_the_system_waives_warns_in_the_build_step_too() {
        use crate::orchestration::cargo_metadata_schema::SystemCensus;
        let ws = tempfile::tempdir().expect("tempdir");
        let model = model_census_fixture(ws.path());
        std::fs::write(
            ws.path().join("src/comp/node.cpp"),
            "// PUB /a\n// PUB /b\n",
        )
        .unwrap();
        let warn: SystemCensus =
            toml::from_str("on_missing = \"warn\"\non_stale = \"warn\"\n").unwrap();
        assert!(!warn.on_stale.refuses());
        take_model_in_build_with(&model, ws.path(), 5, false, true, &warn).unwrap();
        let digest = census_digest_path(&census_path_for_model(&model));
        let first = std::fs::read_to_string(&digest).unwrap();
        assert!(first.contains("on_stale"), "{first}");
        // Write-if-changed, and never `--fail-if-changed`: a second build
        // with the same verdict leaves the digest alone and passes.
        take_model_in_build_with(&model, ws.path(), 5, true, true, &warn).unwrap();
        assert_eq!(std::fs::read_to_string(&digest).unwrap(), first);
    }

    // GitHub #5308 -- a launch that includes a second node launch folds
    // in BOTH contracts; discovery returns every one, in the model's order, and
    // never a recorded input that is not a contract or is not on disk.
    #[test]
    fn every_contract_the_model_folds_in_is_discovered() {
        let tmp = tempfile::tempdir().unwrap();
        let bringup = tmp.path();
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::create_dir_all(bringup.join("config")).unwrap();
        std::fs::write(bringup.join("system.toml"), "[system]\n").unwrap();
        for f in [
            "launch/talker.contract.yaml",
            "launch/listener.contract.yaml",
        ] {
            std::fs::write(bringup.join(f), "version: 1\n").unwrap();
        }
        let mut m = ros_launch_manifest_model::SystemModel::default();
        m.meta.inputs = [
            "system.toml",
            "launch/talker.contract.yaml",
            "launch/system.launch.xml",
            "launch/listener.contract.yaml",
            "launch/gone.contract.yaml",
        ]
        .into_iter()
        .map(|path| ros_launch_manifest_model::InputHash {
            path: path.into(),
            sha256: String::new(),
        })
        .collect();
        let model = bringup.join("config/system_model.yaml");
        std::fs::write(&model, serde_yaml_ng::to_string(&m).unwrap()).unwrap();
        assert_eq!(
            discover_contracts(Some(&model)),
            vec![
                bringup.join("launch/talker.contract.yaml"),
                bringup.join("launch/listener.contract.yaml"),
            ]
        );
        assert!(discover_contracts(None).is_empty());
    }

    /// Issue 2396 -- a model with no contract has nothing to take in a build,
    /// whether its census was never taken or has gone stale, and its digest
    /// is written once, to a constant, so the configure input it is exists
    /// and does not move on the next build.
    #[test]
    fn a_model_with_no_contract_has_nothing_to_take_and_a_stable_digest() {
        let ws = tempfile::tempdir().expect("tempdir");
        let dir = ws.path().join("build/nros/models/bringup");
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("m.yaml");
        std::fs::write(&model, "").unwrap();
        let digest = census_digest_path(&census_path_for_model(&model));
        // Never taken: the public entry asks the model, which folds in none.
        take_model_in_build(&model, ws.path(), 5, false).unwrap();
        assert!(!census_path_for_model(&model).exists());
        assert_eq!(
            std::fs::read_to_string(&digest).unwrap(),
            NO_CONTRACT_DIGEST
        );
        // A non-Ninja step passes `--fail-if-changed`; the digest appearing
        // on a first build must not fail it, since no knob came from a census.
        std::fs::remove_file(&digest).unwrap();
        take_model_in_build(&model, ws.path(), 5, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(&digest).unwrap(),
            NO_CONTRACT_DIGEST
        );
        // Stale: a census that no longer describes the code.
        let ws2 = tempfile::tempdir().expect("tempdir");
        let model2 = model_census_fixture(ws2.path());
        std::fs::write(ws2.path().join("src/comp/node.cpp"), "// PUB /b\n").unwrap();
        take_model_in_build_with(&model2, ws2.path(), 5, false, false, &Default::default())
            .unwrap();
    }

    /// Issue 2871 -- a workspace with one owned entry `entry` (a program,
    /// `nano_ros_add_executable`) and a bringup `bringup` whose image `tx`
    /// (board `threadx-linux`) builds it, declaring no component.
    fn owned_entry_ws(ws: &Path, image_extra: &str) -> (PathBuf, PathBuf) {
        let pkg_xml = |name: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                 <version>0.1.0</version>\n</package>\n"
            )
        };
        let write = |rel: &str, text: &str| {
            let p = ws.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("src/entry/package.xml", &pkg_xml("entry"));
        write(
            "src/entry/CMakeLists.txt",
            "project(entry C)\nnano_ros_add_executable(entry src/main.c)\n",
        );
        write("src/entry/src/main.c", "int main(void) { return 0; }\n");
        write("src/bringup/package.xml", &pkg_xml("bringup"));
        write(
            "src/bringup/system.toml",
            &format!(
                "[system]\nname = \"b\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.tx]\nboard = \
                 \"threadx-linux\"\nentry = \"entry\"\n{image_extra}"
            ),
        );
        (ws.join("src/bringup"), ws.join("src/entry"))
    }

    /// Issue 2871 -- an owned entry whose image states `runs_nano_ros =
    /// false` gets an EMPTY census without its program being built or run:
    /// the census is fresh against the package, names the statement, retires
    /// a past not-taken record, and sizes the image for zero entities (a
    /// census-backed declaration with an empty inventory, not the refused
    /// counts of a census not taken, issue 2806).
    #[test]
    fn an_entry_stating_it_runs_no_nano_ros_gets_an_empty_census_unrun() {
        use super::*;
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        let (bringup_dir, pkg) = owned_entry_ws(ws, "runs_nano_ros = false\n");
        assert!(owned_entry_census_applies(&bringup_dir, &pkg));
        let image = crate::orchestration::image::ImageBlock {
            board: Some("threadx-linux".into()),
            entry: Some("entry".into()),
            runs_nano_ros: Some(false),
            ..Default::default()
        };
        let not_taken = owned_census_not_taken_path(ws, "bringup", "tx");
        std::fs::create_dir_all(not_taken.parent().unwrap()).unwrap();
        std::fs::write(&not_taken, "an earlier take failed\n").unwrap();
        let host = HostSteps {
            missing: &|_, _| panic!("a stated empty census checks no host toolchain"),
            run: &|cmd| panic!("a stated empty census runs nothing: {cmd:?}"),
        };
        take_owned_entry(
            ws,
            &pkg,
            "bringup",
            &bringup_dir,
            "tx",
            &image,
            5,
            false,
            &host,
        )
        .unwrap();

        let out = owned_census_path(ws, "bringup", "tx");
        assert!(matches!(census_freshness(&out, &pkg), Freshness::Fresh));
        // The configure stamp checks it against the WORKSPACE, not the package.
        assert!(matches!(census_freshness(&out, ws), Freshness::Fresh));
        assert!(census_digest_path(&out).is_file());
        assert!(!not_taken.exists(), "the not-taken record is retired");
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert!(
            doc["stated"]
                .as_str()
                .unwrap()
                .contains("runs_nano_ros = false"),
            "{doc}"
        );
        assert!(incomplete_reason(&doc).is_none());
        let nodes = crate::leaf_entity_env::census_node_entities_at(&out, &pkg)
            .unwrap()
            .unwrap();
        assert!(nodes.is_empty(), "{nodes:?}");

        let decl =
            crate::cmd::sizing_descriptor::owned_declaration(&bringup_dir, "tx", &pkg, Some(ws))
                .unwrap();
        assert!(decl.census_backed);
        assert!(decl.census_refused.is_none(), "{:?}", decl.census_refused);
        let inventory = decl.inventory.expect("an inventory");
        assert!(inventory.is_empty());
        // The real empty answer: every count derives, with zero demand from
        // the program itself (what the runtime's own families add, from the
        // bringup's features, is counted as for any image), where an empty
        // inventory nobody stated refuses ("no components were registered").
        match inventory.derive() {
            crate::entity_inventory::Derivation::Derived(k) => {
                assert_eq!(k.entity_total, 0, "{k:?}");
                assert_eq!(k.max_nodes, 0, "{k:?}");
                assert!(k.per_component.is_empty(), "{k:?}");
                assert!(k.per_kind.values().all(|n| *n == 0), "{k:?}");
            }
            crate::entity_inventory::Derivation::Refused { reason } => {
                panic!("a stated empty census refused its counts: {reason}")
            }
        }
        assert!(matches!(
            crate::entity_inventory::EntityInventory::new("unstated").derive(),
            crate::entity_inventory::Derivation::Refused { .. }
        ));

        // A second configure rewrites nothing: the census and its digest keep
        // their bytes.
        let before = std::fs::read_to_string(&out).unwrap();
        take_owned_entry(
            ws,
            &pkg,
            "bringup",
            &bringup_dir,
            "tx",
            &image,
            5,
            false,
            &host,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), before);
    }

    /// Issue 2871, the negative control -- the same entry WITHOUT the
    /// statement: its host build runs, the program exits 0 in census mode and
    /// writes nothing, and the take still refuses with the message it always
    /// had, recording no census.
    #[test]
    fn an_unstated_entry_that_writes_no_census_still_refuses() {
        use super::*;
        use std::os::unix::process::ExitStatusExt;
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        let (bringup_dir, pkg) = owned_entry_ws(ws, "");
        let image = crate::orchestration::image::ImageBlock {
            board: Some("threadx-linux".into()),
            entry: Some("entry".into()),
            ..Default::default()
        };
        // A program that exits 0 and writes nothing: `true`, linked where
        // the host build would have left `entry` (no file is written and
        // executed, so no ETXTBSY race with other tests).
        let truth = ["/usr/bin/true", "/bin/true"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())
            .expect("a `true` program");
        let ran = std::cell::RefCell::new(0usize);
        let host = HostSteps {
            missing: &|_, _| Vec::new(),
            run: &|cmd| {
                *ran.borrow_mut() += 1;
                let args: Vec<String> = cmd
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                if args.first().map(String::as_str) == Some("--build") {
                    let exe = Path::new(&args[1]).join("entry");
                    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
                    let _ = std::fs::remove_file(&exe);
                    std::os::unix::fs::symlink(truth, &exe).unwrap();
                }
                Ok(std::process::ExitStatus::from_raw(0))
            },
        };
        let err = take_owned_entry(
            ws,
            &pkg,
            "bringup",
            &bringup_dir,
            "tx",
            &image,
            5,
            false,
            &host,
        )
        .expect_err("an unstated entry that writes no census refuses");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("exited 0 in census mode but wrote no census"),
            "{msg}"
        );
        assert!(
            msg.contains("runs_nano_ros = false"),
            "the remedy is named: {msg}"
        );
        assert_eq!(*ran.borrow(), 2, "the host configure and build ran");
        assert!(!owned_census_path(ws, "bringup", "tx").exists());
        assert!(!owned_census_not_taken_path(ws, "bringup", "tx").exists());
    }
}

/// Issue 3150 -- `path --image` names the census each kind of image's build is
/// sized from, placed by the function that image's taker writes it through.
/// Every expectation below CALLS that placer; none restates the path.
#[cfg(test)]
mod image_census_path_tests {
    use super::*;
    use crate::orchestration::image::ImageBlock;

    /// A workspace with bringup `b_bringup` (its `system.toml` is `system`)
    /// and an owned package `entry_pkg` whose `CMakeLists.txt` is `cmake`.
    fn workspace(system: &str, cmake: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let pkg = root.join("src/entry_pkg");
        std::fs::create_dir_all(pkg.join("src")).unwrap();
        std::fs::write(pkg.join("CMakeLists.txt"), cmake).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<package><name>entry_pkg</name></package>\n",
        )
        .unwrap();
        let bringup_dir = root.join("src/b_bringup");
        std::fs::create_dir_all(&bringup_dir).unwrap();
        std::fs::write(bringup_dir.join("system.toml"), system).unwrap();
        (tmp, root, bringup_dir)
    }

    const PROGRAM: &str = "project(entry_pkg)\nnano_ros_add_executable(entry_pkg src/main.c)\n";

    fn owned_image() -> ImageBlock {
        ImageBlock {
            entry: Some("entry_pkg".to_string()),
            ..ImageBlock::default()
        }
    }

    fn paths(
        root: &Path,
        bringup_dir: &Path,
        image: &ImageBlock,
        host: bool,
    ) -> std::result::Result<Vec<PathBuf>, String> {
        image_census_paths(root, &[], "b_bringup", bringup_dir, "img", image, host).unwrap()
    }

    #[test]
    fn an_owned_cross_image_reads_its_owned_census() {
        let (_t, root, bringup_dir) = workspace("[system]\n", PROGRAM);
        assert_eq!(
            census_road(&root, &[], &bringup_dir, "img", &owned_image(), false).unwrap(),
            CensusRoad::Owned(root.join("src/entry_pkg")),
        );
        assert_eq!(
            paths(&root, &bringup_dir, &owned_image(), false),
            Ok(vec![owned_census_path(&root, "b_bringup", "img")]),
        );
    }

    #[test]
    fn an_owned_entry_with_several_programs_reads_one_census_each() {
        let (_t, root, bringup_dir) = workspace("[system]\n", PROGRAM);
        let list = owned_programs_path(&root, "b_bringup", "img");
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, "talker\nlistener\n").unwrap();
        assert_eq!(
            paths(&root, &bringup_dir, &owned_image(), false),
            Ok(vec![
                owned_program_census_path(&root, "b_bringup", "img", "talker"),
                owned_program_census_path(&root, "b_bringup", "img", "listener"),
            ]),
        );
    }

    #[test]
    fn a_host_owned_image_has_no_census_unless_its_bringup_asks() {
        let (_t, root, bringup_dir) = workspace("[system]\n", PROGRAM);
        let why = paths(&root, &bringup_dir, &owned_image(), true).unwrap_err();
        assert!(why.contains("host image"), "{why}");
        assert!(why.contains("entities = \"census\""), "{why}");

        let (_t, root, bringup_dir) = workspace(
            "[system]\nname = \"b\"\nrmw = \"zenoh\"\ndomain_id = 0\nentities = \"census\"\n",
            PROGRAM,
        );
        assert_eq!(
            paths(&root, &bringup_dir, &owned_image(), true),
            Ok(vec![owned_census_path(&root, "b_bringup", "img")]),
        );
    }

    #[test]
    fn an_owned_entry_that_builds_no_program_has_no_census() {
        let (_t, root, bringup_dir) = workspace("[system]\n", "project(entry_pkg)\n");
        assert_eq!(
            census_road(&root, &[], &bringup_dir, "img", &owned_image(), false).unwrap(),
            CensusRoad::NoModel,
        );
        let why = paths(&root, &bringup_dir, &owned_image(), false).unwrap_err();
        assert!(why.contains("no system model"), "{why}");
    }

    #[test]
    fn a_model_road_image_reads_the_census_beside_its_model() {
        let (_t, root, bringup_dir) = workspace("[system]\n", PROGRAM);
        let image = ImageBlock::default();
        assert_eq!(
            census_road(&root, &[], &bringup_dir, "img", &image, false).unwrap(),
            CensusRoad::Model,
        );
        // The model the image resolves to, where `nros sync` writes it: the
        // workspace build candidate `ensure_model` finds a produced model at,
        // not the bringup-relative path the image names.
        let rel = image_model_rel(&bringup_dir, &image).unwrap();
        let model = nros_orchestration_ir::model_location::model_search_paths(&bringup_dir, &rel)
            .into_iter()
            .find(|c| c.starts_with(root.join("build")))
            .expect("a workspace build candidate");
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::write(&model, "").unwrap();
        for host in [false, true] {
            assert_eq!(
                paths(&root, &bringup_dir, &image, host),
                Ok(vec![census_path_for_model(&model)]),
                "host = {host}: a host image reads the census of its model too"
            );
        }
    }

    #[test]
    fn a_census_sized_leaf_reads_its_leaf_census() {
        let t = tempfile::tempdir().unwrap();
        let leaf = t.path().canonicalize().unwrap();
        std::fs::write(
            leaf.join("package.xml"),
            "<package><name>p</name></package>\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "find_package(Zephyr)\nproject(p)\nnano_ros_add_executable(p src/p.cpp ROS2_MAIN)\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"p\"\n\n[image.zephyr]\nboard = \"mps2-an385-zephyr\"\n",
        )
        .unwrap();
        let image = ImageBlock::default();
        assert_eq!(
            image_census_paths(&leaf, &[], "p", &leaf, "zephyr", &image, false).unwrap(),
            Ok(vec![leaf_census_path(&leaf)]),
        );
    }
}
