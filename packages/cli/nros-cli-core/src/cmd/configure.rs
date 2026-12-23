//! `nros configure` (phase-530 W1, RFC-0120 D2) -- and `nros sync`, its alias.
//!
//! Configure is C1 (what `nros sync` did: message codegen, the metadata
//! probe, models, the leaf lock seed) plus C2-C6 (`nros build` stages 1-4:
//! discover, preflight, census, resolve, generate), under one per-project
//! lock. It never runs a target build tool and never calls `nros build`
//! (RFC-0120 D1): stage 4 is [`build::plan_builds`], which writes the
//! generated files and spawns nothing.
//!
//! Each image that planned records a stamp (`crate::configure_stamp`), so a
//! rerun with nothing changed is a no-op costing a digest comparison.

use std::path::{Path, PathBuf};

use clap::Parser;
use eyre::{Result, WrapErr};
use nros_orchestration_ir::leaf_system;

use crate::{
    cmd::{build, ws},
    configure_stamp::{self, Currency},
    file_lock::lock_exclusive_path,
};

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(flatten)]
    pub sync: ws::SyncArgs,

    /// Configure even when every image's stamp is current.
    #[arg(long)]
    pub force: bool,

    /// Take the entity census first: build the native image generated from
    /// the same launch file, run it, and record what it registers. Every
    /// image this configure covers, or only `BRINGUP:IMAGE`: the image whose
    /// build checks the census, usually a cross image, as in
    /// `nros build BRINGUP:IMAGE`. A plain configure only reports a census
    /// that is missing or stale, because taking one builds and runs a
    /// program.
    // Issue 2394, RFC-0117 amendment "user-tier verbs for 2394".
    #[arg(
        long,
        value_name = "BRINGUP:IMAGE",
        num_args = 0..=1,
        default_missing_value = "",
        conflicts_with_all = ["check", "dry_run"]
    )]
    pub census: Option<String>,

    /// Apply the known, reversible migrations first, printing every file
    /// moved and every key rewritten: a `system.toml` beside a package's code
    /// moves into a bringup package, and the project's contracts
    /// (`*.contract.yaml`) and `system.toml` files are rewritten from
    /// spellings the contract checker no longer reads to the current ones.
    /// A `system.toml`'s retired knob names
    /// (`[image.<id>.knobs.zephyr] heap_size`) are rewritten to the names a
    /// configure's refusal of them gives, the value scaled where the unit
    /// changed. A rewrite changes only the renamed keys; comments and layout
    /// stay.
    /// With an installed SDK, the project's `nros-sdk.lock` also accepts this
    /// release's pin for each vendored source and host tool it pinned
    /// differently, as `nros update --source` / `--tool` would.
    // Issue 2394, RFC-0117 amendment "user-tier verbs for 2394"; the move is
    // RFC-0121 D8.
    #[arg(long, conflicts_with_all = ["check", "dry_run"])]
    pub migrate: bool,
}

/// What one configure did. `run` prints it; tests read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Every image's stamp was current, so nothing ran.
    pub up_to_date: bool,
    /// Stamp keys of the images that planned and recorded a stamp.
    pub configured: Vec<String>,
    /// `(stamp key, reason)` of each image whose preflight refused it and
    /// which the caller did not name. No stamp is recorded for these.
    pub skipped: Vec<(String, String)>,
    /// `(stamp key, error)` of each image the caller did not name whose
    /// stages 2-4 failed for a reason other than a preflight refusal (Ruling
    /// R22). No stamp is recorded, so the next configure tries it again.
    /// The other images still configure; `nros configure` then exits
    /// non-zero naming these ([`run`]), while `nros build` / `nros run`
    /// ([`ensure_current`]) go on to the image they were asked for.
    pub not_configured: Vec<(String, String)>,
    /// `(stamp key, reason)` of each image the caller did not name whose
    /// census is missing or stale. Reported, with no stamp, so the next
    /// configure checks it again; not an error, because `nros build` of the
    /// image takes the census before it plans (GitHub #7040).
    pub census_not_taken: Vec<(String, String)>,
    /// How many times C1 (`ws::run_sync`) ran, counted where it starts. One
    /// when anything ran: a configure that must sync twice to converge is a
    /// defect (phase-530 W1, Ruling R10).
    pub sync_passes: usize,
    /// #7592 -- each model C1 refused, as sync reported it. Its marker
    /// refuses the model's consumers, so the other images still configure;
    /// `nros configure` then exits non-zero naming every one ([`run`]),
    /// while `nros build` / `nros run` ([`ensure_current`]) go on, and an
    /// image that consumes a refused model is refused at its model door.
    pub refused_models: Vec<String>,
}

/// One image to configure: the key its stamp lives under, the name
/// `plan_builds` is asked for, and whether the caller named it.
struct Target {
    key: String,
    select: String,
    named: bool,
}

pub fn run(args: Args) -> Result<()> {
    let scope = image_scope(&args);
    let out = configure(args)?;
    exit_for(&out, &scope)
}

/// The images a configure was scoped to: those named with `--image`, and
/// the one `--census <image>` names. Empty for a whole-project configure.
fn image_scope(args: &Args) -> Vec<String> {
    let mut scope: Vec<String> = args.sync.image.iter().cloned().collect();
    if let Some(want) = args.census.as_deref().filter(|w| !w.is_empty()) {
        scope.push(want.to_string());
    }
    scope
}

/// Whether stamp key `key` is one of the images in `scope`, by the same
/// match [`targets`] uses for a name.
fn in_scope(key: &str, scope: &[String]) -> bool {
    scope
        .iter()
        .any(|want| key == want || bare_id(key) == want.as_str())
}

/// How `nros configure` exits. A whole-project configure fails on any
/// refused model and any image left unconfigured. A configure scoped to
/// images (`--image`, `--census <image>`) fails only for those images: a
/// refused model or an unconfigured image outside the scope is reported as
/// a warning, because a CI job that configures one image must not fail on a
/// launch file that image never launches (#7592). An image in the scope
/// that consumes a refused model is refused at its model door, so it fails
/// either here or, if named, when it is planned.
fn exit_for(out: &Outcome, scope: &[String]) -> Result<()> {
    if scope.is_empty() {
        refuse_refused_models(&out.refused_models)?;
        return refuse_not_configured(out);
    }
    let (inside, outside): (Vec<_>, Vec<_>) = out
        .not_configured
        .iter()
        .cloned()
        .partition(|(k, _)| in_scope(k, scope));
    if !outside.is_empty() {
        let keys: Vec<&str> = outside.iter().map(|(k, _)| k.as_str()).collect();
        eprintln!(
            "configure: warning: {} image(s) outside the ones asked for not configured: {}",
            keys.len(),
            keys.join(", ")
        );
    }
    refuse_not_configured(&Outcome {
        not_configured: inside,
        ..Outcome::default()
    })?;
    if !out.refused_models.is_empty() {
        eprintln!(
            "configure: warning: {} SystemModel(s) refused, reported above; the image(s) \
             asked for ({}) do not depend on them, so this configure does not fail. A \
             configure of the whole project still does.",
            out.refused_models.len(),
            scope.join(", ")
        );
    }
    Ok(())
}

/// The exit a C1 that refused a model ends with, once every other model and
/// image is done: an error naming each refused model. Each was reported in
/// full as sync reached it; this repeats them so the error a script sees is
/// complete. A refused model that no image launches still fails `nros sync`
/// and `nros configure`, but never `nros build` of an image that does not
/// consume it.
fn refuse_refused_models(refused: &[String]) -> Result<()> {
    if refused.is_empty() {
        return Ok(());
    }
    Err(eyre::eyre!(
        "sync: {} SystemModel(s) refused; images that do not launch them were still \
         configured:\n\n{}",
        refused.len(),
        refused.join("\n\n")
    ))
}

/// The exit a configure ends with: an error naming every image it left
/// unconfigured (Ruling R22's `not configured` line), so a script running
/// `nros configure` stops on it instead of passing on a project that cannot
/// build. Each image was already reported and every other image configured
/// and stamped, so the error only counts them. An image this host cannot
/// build (`skipped`, a preflight refusal with a stamp) is not one: a
/// workspace that declares images for SDKs this host lacks still configures
/// clean. Nor is an image whose census is not taken yet
/// (`census_not_taken`): its build takes it.
fn refuse_not_configured(out: &Outcome) -> Result<()> {
    if out.not_configured.is_empty() {
        return Ok(());
    }
    let keys: Vec<&str> = out.not_configured.iter().map(|(k, _)| k.as_str()).collect();
    Err(eyre::eyre!(
        "configure: {} image(s) not configured: {} (each reason is printed above; \
         `nros build <image>` prints the whole error)",
        keys.len(),
        keys.join(", ")
    ))
}

/// What became of an image the caller did not name whose stages 2-4 failed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum UnnamedFailure {
    /// GitHub #7040 -- its census is missing or stale: "not taken yet", not
    /// "cannot build", because `nros build` takes the census before it plans
    /// the image. Reported with no stamp, so the next configure checks it
    /// again, and not an error.
    CensusNotTaken(String),
    /// Issue 2909 -- a host refusal (stage 3's `PreflightRefusal`, or
    /// planning's `ZephyrAbsent`): this host cannot build the image, so it is
    /// skipped WITH a stamp.
    Skipped(String),
    /// Ruling R22 -- any other failure: reported and left unconfigured with no
    /// stamp, so the next configure tries it again, and `nros configure` then
    /// exits non-zero naming it (`refuse_not_configured`). A census that
    /// disagrees with its contract lands here.
    NotConfigured(String),
}

/// Sort an unnamed image's failure by its TYPE, never its message text.
fn classify_unnamed_failure(e: &eyre::Report) -> UnnamedFailure {
    if let Some(c) = crate::cmd::entity_census::census_not_taken(e) {
        return UnnamedFailure::CensusNotTaken(c.summary());
    }
    if let Some(why) = crate::builder::preflight::host_refusal(e) {
        return UnnamedFailure::Skipped(why);
    }
    // A coded refusal keeps its head line (`error[NROS-…]: …`): the code is
    // the route to the rest, and `nros build` of the image prints the whole
    // refusal.
    let text = format!("{e:#}");
    UnnamedFailure::NotConfigured(if crate::diag::is_rendered(&text) {
        text.lines().next().unwrap_or_default().to_string()
    } else {
        text.lines().collect::<Vec<_>>().join(" ")
    })
}

/// [`run`], returning what it did.
pub fn configure(args: Args) -> Result<Outcome> {
    let project = project_root(args.sync.workspace.as_deref())?;
    // RFC-0129 D7: a refused shape stops the configure at its line.
    if !args.migrate {
        crate::fix::preflight(&project)?;
    }
    if args.migrate {
        // A configure that will refuse for a missing ROS environment says so
        // before migrating, so no "nothing to migrate" line reads as success
        // ahead of the refusal.
        refuse_missing_ament(
            &project,
            &args.sync.sources.base_paths,
            std::env::var_os(configure_stamp::AMENT_VAR).is_some(),
        )?;
        migrate(&project)?;
    }
    if let Some(want) = &args.census {
        let named: Vec<String> = args.sync.image.iter().cloned().collect();
        take_censuses(
            &project,
            &args.sync.sources.base_paths,
            want,
            &named,
            args.sync.offline,
        )?;
    }
    // `--check` and `--dry-run` keep the meaning they had on `nros sync`: a
    // check, and a print of what would be written. Neither writes, so neither
    // plans nor records a stamp.
    if args.sync.check || args.sync.dry_run {
        ws::take_sync_refusals();
        ws::run_sync(args.sync)?;
        return Ok(Outcome {
            refused_models: ws::take_sync_refusals(),
            ..Outcome::default()
        });
    }
    let named: Vec<String> = args.sync.image.iter().cloned().collect();
    configure_project(
        &project,
        args.sync,
        &named,
        args.force,
        args.census.is_some(),
        "configure",
    )
}

/// `nros dev bindings` (issue 2318): C1 alone — message bindings, the cargo
/// patch config, the metadata probe, models and the leaf lock seed — under
/// the project lock C1 shares with a full configure. It skips every image's
/// stages (discover, preflight, census, resolve, generate) and records no
/// stamp, because a stamp would claim images this run never planned; the
/// next `nros build` or `nros configure` still configures each one.
///
/// For tooling that wants the generated code and nothing it would build
/// (`just generate-bindings`): an image's census and a shared host
/// configure each compile a native image.
///
/// # Errors
///
/// What C1 returns, or a held project lock.
pub fn bindings_only(mut sync: ws::SyncArgs) -> Result<Outcome> {
    let project = project_root(sync.workspace.as_deref())?;
    sync.interface_search_path = interface_search_path_for(&project, &sync.sources.base_paths);
    let _lock = lock_exclusive_path(&configure_stamp::lock_path(&project))?;
    let before = ws::sync_runs();
    ws::take_sync_refusals();
    ws::run_sync(sync)?;
    refuse_refused_models(&ws::take_sync_refusals())?;
    Ok(Outcome {
        sync_passes: ws::sync_runs() - before,
        ..Outcome::default()
    })
}

/// Configure `project` for `images` (empty: every image the project
/// declares) unless every one is already current. `nros build` and `nros run`
/// call this before they plan (RFC-0120 D3); `dry_run` is theirs, handed to
/// stage 4 unchanged. `verb` is the caller's own (`build`, `run`): a refusal
/// tells the reader to run `nros <verb>` again, the command they typed.
///
/// Returns whether a DRY run found an image a real run would configure
/// (issue 2350): its model may be stale only because the dry run did not
/// refresh it, which the caller's model door is then told
/// ([`crate::model_gate::StaleModel::for_dry_run`]). Always `false` for a
/// real run, which configured.
pub fn ensure_current(
    project: &Path,
    images: &[String],
    dry_run: bool,
    offline: bool,
    verb: &str,
    zephyr_workspace: Option<&Path>,
    base_paths: &[PathBuf],
) -> Result<bool> {
    // phase-530 W2 (RFC-0120 D1) retired ~~`NROS_CONFIGURE_HELD`~~: nothing a
    // configure runs calls back into `nros build` or `nros configure` any
    // more. The census builds its host image through the host tool, in this
    // process, and its build sets `NROS_LEAF_CENSUS_HOST`, which every hook
    // honours; so no child waits on the lock this configure holds.
    let project = project_root(Some(project))?;
    let mut argv = vec![
        "configure".to_string(),
        project.to_string_lossy().into_owned(),
    ];
    // A leaf's sync generates for ONE image; a workspace's sync covers every
    // image, and `--image` means nothing to it.
    if is_leaf(&project)
        && let [one] = images
    {
        argv.push("--image".to_string());
        argv.push(bare_id(one).to_string());
    }
    if offline {
        argv.push("--offline".to_string());
    }
    let mut sync = SyncOnly::try_parse_from(&argv)
        .wrap_err("configure: building the sync arguments")?
        .sync;
    // Issue 2467 — the caller's `--zephyr-workspace`. Without it, a configure
    // run by `nros build --zephyr-workspace <ws>` planned every Zephyr image
    // on the default line's store workspace, and on a host that has only the
    // named one it refused with "no Zephyr found" before the build ever ran.
    sync.zephyr_workspace = zephyr_workspace.map(Path::to_path_buf);
    // Issue 3121 — the caller's `--base-paths`, so the configure it runs
    // scans the roots the caller's own lookups walk.
    sync.sources.base_paths = base_paths.to_vec();
    // Ruling R43: a dry run never configures, so it writes nothing (no C1
    // codegen, model, lock seed or stamp). It says what a real run would do,
    // and the caller plans from the project as it stands.
    if dry_run {
        let pending = would_configure(&project, &sync, images)?;
        for (key, why) in &pending {
            eprintln!("nros {verb}: --dry-run: would configure {key}: {why}");
        }
        return Ok(!pending.is_empty());
    }
    configure_project(&project, sync, images, false, false, verb).map(|_| false)
}

/// Ruling R43 — the `(stamp key, reason)` of every image a configure of
/// `project` would run for, by the same currency check, writing nothing.
fn would_configure(
    project: &Path,
    sync: &ws::SyncArgs,
    named: &[String],
) -> Result<Vec<(String, String)>> {
    let flags = configure_stamp::OutputFlags::of(sync);
    let targets = targets(project, named)?;
    let keys: Vec<(String, bool)> = if targets.is_empty() {
        vec![(configure_stamp::PROJECT_KEY.to_string(), false)]
    } else {
        targets.iter().map(|t| (t.key.clone(), t.named)).collect()
    };
    let mut out = Vec::new();
    for (key, named) in keys {
        if let Currency::Stale(why) = configure_stamp::is_current(project, &key, named, &flags)? {
            out.push((key, why));
        }
    }
    Ok(out)
}

/// `SyncArgs` with every default, the way the parser would build them.
pub(crate) fn default_sync_args() -> ws::SyncArgs {
    SyncOnly::try_parse_from(["configure"])
        .expect("`configure` with no flags parses")
        .sync
}

/// `SyncArgs` alone, for the parser.
#[derive(Parser)]
struct SyncOnly {
    #[command(flatten)]
    sync: ws::SyncArgs,
}

/// The missing-ROS refusal the configure would reach after `--migrate`,
/// asked first. It writes nothing and sets no environment: the configure
/// itself restores a recorded prefix later, by the same rule.
fn refuse_missing_ament(project: &Path, base_paths: &[PathBuf], ament_set: bool) -> Result<()> {
    let keys: Vec<String> = match targets(project, &[]) {
        Ok(t) if !t.is_empty() => t.into_iter().map(|t| t.key).collect(),
        _ => vec![configure_stamp::PROJECT_KEY.to_string()],
    };
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    recorded_env_to_restore_with(
        project,
        base_paths,
        interface_search_path_for(project, base_paths).as_deref(),
        &keys,
        ament_set,
        true,
        "configure --migrate",
    )
    .map(drop)
}

/// Issue 2394 -- `--migrate`: move every `system.toml` that sits beside a
/// package's code into a bringup package, through the one migration
/// (`migrate_bringup`), which prints each file it moves. The candidates are
/// the project itself and every package its workspace discovers, filtered by
/// the predicate configure's own warning uses.
fn migrate(project: &Path) -> Result<()> {
    let movable = migratable(project);
    let moved_any = !movable.is_empty();
    for dir in movable {
        eprintln!(
            "nros configure --migrate: moving {} into a bringup package",
            dir.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                .display()
        );
        crate::cmd::migrate_bringup::run(crate::cmd::migrate_bringup::Args {
            dir,
            dry_run: false,
            fixtures: None,
            fixtures_root: None,
        })?;
    }
    // After the moves, so a `system.toml` that moved is migrated where it
    // now lives. The rewrites are rlm's (`crate::rlm_migrate`).
    let rewritten = crate::rlm_migrate::migrate_tree(project)?;
    for f in &rewritten {
        let shown = f.file.strip_prefix(project).unwrap_or(&f.file);
        for e in &f.edits {
            eprintln!(
                "nros configure --migrate: {}:{}: {} ({})",
                shown.display(),
                e.line,
                e.path,
                e.rewrite
            );
        }
        for s in &f.skipped {
            eprintln!(
                "nros configure --migrate: {}: not rewritten, edit it by hand: {s}",
                shown.display()
            );
        }
        for m in &f.moved {
            eprintln!("nros configure --migrate: {}: {m}", shown.display());
        }
        if let Some(why) = &f.refused {
            eprintln!(
                "nros configure --migrate: {}{why} -- still refused after migrating",
                shown.display()
            );
        }
    }
    // On an installed SDK the project's `nros-sdk.lock` still pins what the
    // release that last built it had, and a build refuses a source or tool
    // off those pins. Accept this release's, through `nros update`'s own
    // writer. In a checkout the pin set is the tree's and moves only by
    // `nros update`, so nothing is accepted there.
    let mut accepted = Vec::new();
    if let Some(root) = crate::orchestration::nano_ros_root::resolve(None, project)
        && !crate::orchestration::nano_ros_root::is_checkout(&root)
    {
        let index =
            crate::orchestration::sdk_index::SdkIndex::load(&root.join("nros-sdk-index.toml"))?;
        accepted = crate::cmd::update::accept_sdk_pins(&index, project)?;
        for m in &accepted {
            eprintln!("nros configure --migrate: nros-sdk.lock accepts this SDK's {m}");
        }
    }
    if !moved_any && rewritten.is_empty() && accepted.is_empty() {
        eprintln!("nros configure --migrate: nothing to migrate");
    }
    // A contract the passes could not make parse is not migrated, whatever
    // the notes above said: stop here rather than report success over a
    // file the next configure refuses.
    let refused = rewritten.iter().filter(|f| f.refused.is_some()).count();
    if refused > 0 {
        eyre::bail!(
            "nros configure --migrate: {refused} contract(s) still refused after migrating; \
             edit the lines named above by hand, then rerun"
        );
    }
    Ok(())
}

/// The directories `--migrate` would move a `system.toml` out of: `project`
/// and every package its workspace discovers, by the predicate configure's own
/// warning uses. `nros doctor` asks this too, and writes nothing.
pub(crate) fn migratable(project: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![project.to_path_buf()];
    if let Ok(ws) = crate::orchestration::workspace::Workspace::discover(project) {
        dirs.extend(ws.packages.into_iter().map(|p| p.root));
    }
    dirs.sort();
    dirs.dedup();
    let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    ws::system_toml_beside_code(&refs)
}

/// Issue 2394 -- `--census [BRINGUP:IMAGE]`: take the census of `want`, or of
/// every image the configure covers when `want` is empty. A take with nothing
/// to do (a host image, a model with no contract, a fresh census) does
/// nothing; one that cannot run fails the configure, naming the image.
fn take_censuses(
    project: &Path,
    base_paths: &[PathBuf],
    want: &str,
    named: &[String],
    offline: bool,
) -> Result<()> {
    if is_leaf(project) {
        let image = if want.is_empty() {
            named.first().map(|n| bare_id(n).to_string())
        } else {
            Some(bare_id(want).to_string())
        };
        return crate::cmd::entity_census::take_leaf_for_configure(project, image.as_deref())
            .wrap_err_with(|| format!("nros configure --census: {}", project.display()));
    }
    let images: Vec<String> = if want.is_empty() {
        targets(project, named)?
            .into_iter()
            .map(|t| t.select)
            .collect()
    } else {
        targets(project, &[want.to_string()])?
            .into_iter()
            .map(|t| t.select)
            .collect()
    };
    for q in images {
        crate::cmd::entity_census::take_for_configure(project, base_paths, &q, offline)
            .wrap_err_with(|| format!("nros configure --census: `{q}`"))?;
    }
    Ok(())
}

/// The shared body of [`configure`] and [`ensure_current`].
/// Write `<build>/nros/knobs/catalog.toml` (phase-581 W1, RFC-0140 D4/D5):
/// core's registry plus every scanned package's `nros-knobs.toml` (each read
/// as a stamp input, so an edit to one re-runs the configure), built by
/// the same call `nros fix` and the preflight make in memory. The file is a
/// cache for cmake and Kconfig; a catalog that names one spelling twice stops
/// the configure.
fn write_knob_catalog(
    project: &Path,
    base_paths: &[PathBuf],
    nano_ros_root: Option<&Path>,
) -> Result<()> {
    let ws_root = project
        .canonicalize()
        .unwrap_or_else(|_| project.to_path_buf());
    let scan = ws::sync_provider_scan(&ws_root, base_paths, nano_ros_root)
        .wrap_err("configure: scanning providers for the configuration catalog")?;
    let catalog = crate::knob_catalog::build_workspace(&scan.providers, Some(&scan))?;
    // RFC-0140 D2: a package found in two roots is reported, never refused.
    for s in catalog.shadowed() {
        let others: Vec<String> = s.shadowed.iter().map(|p| p.display().to_string()).collect();
        eprintln!(
            "configure: package {} declares configuration rows in more than one root; using {}, \
             shadowing {}",
            s.package,
            s.winner.display(),
            others.join(", ")
        );
    }
    crate::knob_catalog::write(&catalog, &ws_root)?;
    Ok(())
}

/// The note a configure prints for an image it re-runs because the stamp is
/// stale, if any. A census this configure just took (`--census`) differs from
/// the one the recorded stamp read by construction: it is re-read, and not
/// reported as stale.
fn stale_note(took_census: bool, why: &str) -> Option<&str> {
    (!(took_census && configure_stamp::is_census_moved(why))).then_some(why)
}

fn configure_project(
    project: &Path,
    mut sync: ws::SyncArgs,
    named: &[String],
    force: bool,
    took_census: bool,
    verb: &str,
) -> Result<Outcome> {
    // Ruling R45: the interface search path is an ARGUMENT, derived once
    // here, and never read from or written to the process environment.
    sync.interface_search_path = interface_search_path_for(project, &sync.sources.base_paths);
    let flags = configure_stamp::OutputFlags::of(&sync);
    // Issue 2467 — captured before `run_sync` consumes `sync`.
    let zephyr_workspace = sync.zephyr_workspace.clone();
    let _lock = lock_exclusive_path(&configure_stamp::lock_path(project))?;

    let targets = targets(project, named)?;
    // Ruling R15: a project that declares no image (a bringup-less workspace)
    // still has inputs C1 reads, so it records ONE project-level stamp.
    let keys: Vec<(&str, bool)> = if targets.is_empty() {
        vec![(configure_stamp::PROJECT_KEY, false)]
    } else {
        targets.iter().map(|t| (t.key.as_str(), t.named)).collect()
    };
    // RFC-0120 D2 (Ruling R32): before the currency check AND C1, so both
    // see the environment this configure runs with — the recorded one where
    // the caller's leaves it unset.
    let stamp_keys: Vec<&str> = keys.iter().map(|(k, _)| *k).collect();
    for (var, value) in recorded_env_to_restore_with(
        project,
        &sync.sources.base_paths,
        sync.interface_search_path.as_deref(),
        &stamp_keys,
        std::env::var_os(configure_stamp::AMENT_VAR).is_some(),
        std::env::var_os(configure_stamp::LAUNCH_RESOLVE_VAR).is_some()
            || configure_stamp::current_launch_resolver().is_some(),
        verb,
    )? {
        set_env(var, Some(value.as_os_str()));
    }
    if !force {
        let mut all_current = true;
        for (key, named) in &keys {
            if let Currency::Stale(why) = configure_stamp::is_current(project, key, *named, &flags)?
            {
                if let Some(note) = stale_note(took_census, &why) {
                    eprintln!("configure: {key}: {note}");
                }
                all_current = false;
                break;
            }
        }
        if all_current {
            println!("configure: up to date ({} image(s))", targets.len());
            return Ok(Outcome {
                up_to_date: true,
                ..Outcome::default()
            });
        }
    }

    // ---- C1: what `nros sync` did -------------------------------------
    let nano_ros_path = sync.nano_ros_path.clone();
    let offline = sync.offline;
    // The source roots C1 scanned are the ones C2-C6 plan over (issue 3121).
    let base_paths = sync.sources.base_paths.clone();
    // #7190 — the inputs as this configure finds them, before it reads one.
    let inputs_at_start = configure_stamp::inputs_at_start(project, &flags)?;
    // Ruling R9/R14: which image holds a leaf's shared output (`generated/`),
    // recorded before C1 writes the first byte, so `nros build <other>`
    // moves it too.
    if is_leaf(project)
        && let [t] = targets.as_slice()
    {
        configure_stamp::record_leaf_selection(project, &t.key)?;
    }
    write_points::reach("leaf-selection", project)?;
    // Issue 2478 — what C1-C6 read outside the project is recorded from here.
    configure_stamp::begin_external_reads();
    let syncs_before = ws::sync_runs();
    // phase-581 W1 (RFC-0140 D4) — the catalog is built over the provider
    // scan sync runs. phase-581 W3 — and written BEFORE sync, because sync
    // writes the leaf's `nros-cargo.toml`, which names the catalog to cargo
    // (`NROS_KNOB_CATALOG`) only when it exists.
    write_knob_catalog(
        project,
        &sync.sources.base_paths,
        sync.nano_ros_root.as_deref(),
    )?;
    ws::take_sync_refusals();
    ws::run_sync(sync)?;
    let refused_models = ws::take_sync_refusals();
    write_points::reach("sync", project)?;

    // ---- C2-C6: `nros build` stages 1-4, one image at a time ----------
    let mut out = Outcome {
        refused_models,
        ..Outcome::default()
    };
    // phase-530 W3 (RFC-0120 D2) — the shared host-configure coordinate each
    // configured image is planned on, by stamp key.
    let mut coordinates: std::collections::BTreeMap<String, build::SharedConfigure> =
        Default::default();
    // phase-530 W4 (RFC-0120 D2) — where each configured image's answer
    // was resolved, by stamp key: the coordinate's union under a shared host
    // configure (W3), else the image's own resolve.
    let mut resolved: std::collections::BTreeMap<String, PathBuf> = Default::default();
    for t in &targets {
        let mut args = build_args(project, &t.select, &nano_ros_path, false, offline);
        args.zephyr_workspace = zephyr_workspace.clone();
        args.selection.sources.base_paths = base_paths.clone();
        match build::plan_builds(&args) {
            Ok(plans) => {
                let (coord, dir) = planned_facts(project, &plans);
                if let Some(d) = dir {
                    resolved.insert(t.key.clone(), d);
                }
                if let Some(coord) = coord {
                    coordinates.insert(t.key.clone(), coord);
                }
                out.configured.push(t.key.clone());
            }
            Err(e) if t.named => {
                return Err(e.wrap_err(format!("configure: image `{}`", t.key)));
            }
            Err(e) => match classify_unnamed_failure(&e) {
                UnnamedFailure::CensusNotTaken(why) => {
                    eprintln!(
                        "configure: {}: census not taken — {why}; `nros build {}` takes it, \
                         or run `nros configure --census {}`",
                        t.key, t.select, t.select
                    );
                    out.census_not_taken.push((t.key.clone(), why));
                }
                UnnamedFailure::Skipped(why) => {
                    eprintln!("configure: {}: skipped — {why}", t.key);
                    out.skipped.push((t.key.clone(), why));
                }
                UnnamedFailure::NotConfigured(chain) => {
                    eprintln!("configure: {}: not configured — {chain}", t.key);
                    out.not_configured.push((t.key.clone(), chain));
                }
            },
        }
    }

    write_points::reach("plan", project)?;

    // ---- the stamps: inputs as they are AFTER this configure wrote -----
    // #7592 -- a refused model withholds only what would hide the refusal.
    // Each image still records its stamp: a consumer of the refused model
    // reads stale on its own marker (`configure_stamp`'s refused-marker
    // check, scoped to the image's own model), so its next build configures
    // again and the sync reports the refusal; an image that does not launch
    // the refused file is current and builds. The project-wide stamp is
    // withheld, since nothing would make it stale.
    {
        let (stamp, moved) =
            configure_stamp::stamp_now(project, &flags)?.unless_inputs_moved(&inputs_at_start);
        if moved {
            eprintln!(
                "nros {verb}: note: an input changed while this configure ran; \
                 the next configure runs again"
            );
        }
        let project_wide = (targets.is_empty() && out.refused_models.is_empty())
            .then(|| configure_stamp::PROJECT_KEY.to_string());
        if targets.is_empty() && !out.refused_models.is_empty() {
            eprintln!(
                "nros {verb}: {} SystemModel(s) refused; no project configure stamp recorded, \
                 so the next run configures again",
                out.refused_models.len()
            );
        }
        for key in out.configured.iter().chain(project_wide.iter()) {
            let image_stamp = configure_stamp::Stamp {
                coordinate: coordinates.get(key).map(build::SharedConfigure::id),
                resolved_dir: resolved.get(key).cloned(),
                ..stamp.clone()
            };
            configure_stamp::record(project, key, &image_stamp)?;
        }
        // phase-530 W3 (RFC-0120 D2) — "a shared host configure gets one stamp
        // per coordinate", covering the union its resolve composed over.
        let mut recorded = std::collections::BTreeSet::new();
        for coord in coordinates.values() {
            if !recorded.insert(coord.clone()) {
                continue;
            }
            let dir = build::coordinate_resolve_dir(project, coord);
            let covers = build::read_coordinate_members(&dir)
                .map(|m| m.images)
                .unwrap_or_default();
            configure_stamp::record(
                project,
                &configure_stamp::coordinate_key(&coord.id()),
                &configure_stamp::Stamp {
                    covers,
                    ..stamp.clone()
                },
            )?;
        }
        // Ruling R15: a skipped image records the digest and its reason, so
        // an unchanged project does not reconfigure on every build.
        for (key, why) in &out.skipped {
            let skip = configure_stamp::Stamp {
                skipped: Some(why.clone()),
                ..stamp.clone()
            };
            configure_stamp::record(project, key, &skip)?;
        }
    }
    write_points::reach("stamped", project)?;
    out.sync_passes = ws::sync_runs() - syncs_before;
    // phase-569 W4b (RFC-0133 D7) — the names completion offers for this
    // project. Best effort: completion without a cache offers no workspace
    // names, which is never worth failing a configure for.
    if let Err(e) = write_completion_cache(project) {
        eprintln!("nros {verb}: note: completion cache not written: {e:#}");
    }
    Ok(out)
}

/// #7190 — a test seam at each point a configure has written something a
/// later configure reads. A test installs a hook for its own thread (the
/// configure tests run in-process, one configure per test thread), which
/// either edits an input there or returns `Err`, which ends the configure at
/// that point as an interrupt would. With no hook installed it does nothing.
#[doc(hidden)]
pub mod write_points {
    use std::{cell::RefCell, path::Path};

    /// The points, in the order a configure reaches them.
    pub const POINTS: &[&str] = &["leaf-selection", "sync", "plan", "stamped"];

    /// Called with the point's name and the project.
    pub type Hook = Box<dyn Fn(&str, &Path) -> eyre::Result<()>>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Install (or with `None`, remove) this thread's hook.
    pub fn set(hook: Option<Hook>) {
        HOOK.with_borrow_mut(|h| *h = hook);
    }

    pub(crate) fn reach(point: &str, project: &Path) -> eyre::Result<()> {
        debug_assert!(POINTS.contains(&point), "unlisted write point `{point}`");
        HOOK.with_borrow(|h| h.as_ref().map_or(Ok(()), |f| f(point, project)))
    }
}

/// A leaf's `[image.<id>]` ids, as its `system.toml` declares them.
fn leaf_image_ids(project: &Path) -> Vec<String> {
    nros_system_include::read_to_string(project.join("system.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("image")?.as_table().cloned())
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default()
}

/// The names a user types for a workspace's images: the bare id where one
/// bringup declares it, `<bringup>:<id>` where two do (`nros build` takes
/// both, and needs the qualified one only then).
fn user_image_names(qualified: &[String]) -> Vec<String> {
    let id = |q: &str| q.rsplit_once(':').map_or(q, |(_, i)| i).to_string();
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for q in qualified {
        *seen.entry(id(q)).or_default() += 1;
    }
    qualified
        .iter()
        .map(|q| if seen[&id(q)] == 1 { id(q) } else { q.clone() })
        .collect()
}

/// `build/nros/complete.json`: the project's images, packages and own RMW
/// providers, keyed by its provider search path. The RMW index is the one
/// this configure already built (memoised); the package walk is the one
/// `nros build` runs to plan.
fn write_completion_cache(project: &Path) -> Result<()> {
    use crate::cmd::complete::{CACHE_SCHEMA, Cache, index_names, search_key, write_cache};
    let images = if is_leaf(project) {
        leaf_image_ids(project)
    } else {
        user_image_names(&build::workspace_images(project)?)
    };
    let members = crate::builder::discover::cargo_members_or_walk(project);
    let packages = crate::builder::discover::discover(project, &members)
        .map(|d| d.packages.into_iter().map(|p| p.name).collect())
        .unwrap_or_default();
    let workspace_rmws = crate::orchestration::rmw_index::for_workspace(project)
        .map(|i| index_names(&i))
        .unwrap_or_default();
    let sdk_rmws: std::collections::BTreeSet<String> =
        crate::orchestration::nano_ros_root::resolve(None, project)
            .and_then(|r| crate::orchestration::rmw_index::for_sdk_root_path(&r).ok())
            .map(|i| index_names(&i).into_iter().collect())
            .unwrap_or_default();
    // `nros router`, not `nros dev fixture-hello`: completion offers the
    // verbs that sit beside the built-in ones.
    let commands = crate::cmd::extension::discover(project)
        .0
        .into_iter()
        .filter_map(|l| {
            let verb = l.spelling.strip_prefix("nros ")?;
            (!verb.contains(' ')).then(|| (verb.to_string(), l.summary))
        })
        .collect();
    // phase-569 W4d: the interface types, for `nros interface show <Tab>`. A
    // search path that does not load offers none; it never fails a configure.
    let interfaces = crate::interface_index::load(Some(project))
        .map(|i| crate::interface_index::type_names(&i))
        .unwrap_or_default();
    let cache = Cache {
        schema: CACHE_SCHEMA,
        commands,
        interfaces,
        search_path: search_key(project)?,
        images,
        packages,
        rmws: workspace_rmws
            .into_iter()
            .filter(|n| !sdk_rmws.contains(n))
            .collect(),
    };
    write_cache(project, &cache)
}

/// RFC-0120 D2 (Ruling R32) — the environment travels with the stamp. What
/// a configure of `project` must restore, in-process, from the first stamp
/// recorded under `keys`, for a caller whose environment lacks it (an
/// IDE-launched host configure has no sourced ROS shell):
///
/// - `AMENT_PREFIX_PATH` unset (`ament_set` false) → the recorded prefix;
/// - no `nros-launch-resolve` resolvable (`resolver_found` false) → the
///   recorded path, through the ladder's explicit rung, if it still exists.
///
/// With `AMENT_PREFIX_PATH` unset and NO stamp recorded at all there is
/// nothing to reuse, so configure refuses: source ROS 2 and run `nros <verb>`
/// again, `verb` being the command the reader typed (issue 2279). A stamp
/// that recorded no prefix (a run that had none) is a record: nothing to
/// restore, and no refusal.
#[cfg(test)]
pub(crate) fn recorded_env_to_restore(
    project: &Path,
    keys: &[&str],
    ament_set: bool,
    resolver_found: bool,
) -> Result<Vec<(&'static str, std::ffi::OsString)>> {
    recorded_env_to_restore_for(project, keys, ament_set, resolver_found, "configure")
}

/// [`recorded_env_to_restore`] for a refusal reached from `nros <verb>`.
#[cfg(test)]
pub(crate) fn recorded_env_to_restore_for(
    project: &Path,
    keys: &[&str],
    ament_set: bool,
    resolver_found: bool,
    verb: &str,
) -> Result<Vec<(&'static str, std::ffi::OsString)>> {
    recorded_env_to_restore_with(
        project,
        &[],
        interface_search_path_for(project, &[]).as_deref(),
        keys,
        ament_set,
        resolver_found,
        verb,
    )
}

/// [`recorded_env_to_restore`] with the interface search path the run uses.
pub(crate) fn recorded_env_to_restore_with(
    project: &Path,
    base_paths: &[PathBuf],
    search: Option<&std::ffi::OsStr>,
    keys: &[&str],
    ament_set: bool,
    resolver_found: bool,
    verb: &str,
) -> Result<Vec<(&'static str, std::ffi::OsString)>> {
    if ament_set && resolver_found {
        return Ok(Vec::new());
    }
    let Some(stamp) = keys.iter().find_map(|k| configure_stamp::read(project, k)) else {
        // Ruling R44: only a C1 with a message package to generate needs
        // ament; a project with none configures on any host. Issue 2850: nor
        // does one whose messages the bundled core interfaces supply.
        if !ament_set && ws::needs_ament_for_messages(project, base_paths, search) {
            // RFC-0120 D2: no record → refuse. Issue 2279: the remedy is a
            // command to retype, the one the reader ran.
            use crate::diag::{Diag, DiagExt};
            return Err(Diag::AmentPrefixUnset
                .refusal(format_args!(
                    "`{}` is unset, and `{}` has no earlier configure that recorded one",
                    configure_stamp::AMENT_VAR,
                    project.display()
                ))
                .help(format_args!(
                    "source ROS 2 in this shell (`source /opt/ros/<distro>/setup.bash`, or your \
                     overlay's `install/setup.bash`) and run `nros {verb}` again; later shells \
                     need not source it"
                ))
                .report());
        }
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    if !ament_set && let Some(prefix) = stamp.ament_prefix {
        out.push((configure_stamp::AMENT_VAR, prefix.into()));
    }
    if !resolver_found && let Some(resolver) = stamp.launch_resolve.filter(|r| r.is_file()) {
        out.push((
            configure_stamp::LAUNCH_RESOLVE_VAR,
            resolver.into_os_string(),
        ));
    }
    Ok(out)
}

/// The `build::Args` stage 4 runs with: one image, nothing else selected
/// (the template is `materialize.rs`'s literal).
pub(crate) fn build_args(
    project: &Path,
    image: &str,
    nano_ros_path: &Option<PathBuf>,
    dry_run: bool,
    offline: bool,
) -> build::Args {
    build::Args {
        images: vec![image.to_string()],
        workspace: Some(project.to_path_buf()),
        nano_ros_path: nano_ros_path.clone(),
        // Stage 4 never runs west, but stage 3's preflight and the handoff it
        // plans DO resolve a Zephyr (issue 2467): a caller that has one sets
        // this field on the returned `Args`.
        zephyr_workspace: None,
        board: None,
        all: false,
        emit: None,
        dry_run,
        verbose: false,
        explain_sizing: false,
        offline,
        selection: Default::default(),
        continue_on_error: false,
        cmake_args: Vec::new(),
        cargo_args: Vec::new(),
        profile: None,
        jobs: None,
        parallel_workers: None,
        build_base: None,
        check: None,
        allow_overriding: Vec::new(),
        native_args: Vec::new(),
    }
}

/// The shared host configure a plan builds on, as
/// [`build::SharedConfigure`]: its bringup and the coordinate of its
/// `build/<coord>/cmake`.
/// What an image's configure stamp records about its plan: the shared host
/// configure coordinate it is planned on, and where its answer was resolved.
/// Only a coordinate whose union stage 3.5 wrote counts: a stamp naming one
/// with no union would keep the image stale. The configure a shared
/// coordinate runs reads its union, so that is the answer `nros locate
/// configured` names; otherwise the image's own resolve.
fn planned_facts(
    project: &Path,
    plans: &[build::ResolvedBuild],
) -> (Option<build::SharedConfigure>, Option<PathBuf>) {
    let coord = plans.iter().find_map(shared_coordinate).filter(|c| {
        build::read_coordinate_members(&build::coordinate_resolve_dir(project, c)).is_some()
    });
    let dir = match &coord {
        Some(c) => Some(build::coordinate_resolve_dir(project, c)),
        None => plans.iter().find_map(|b| resolve_dir_of(project, b)),
    };
    (coord, dir)
}

/// Issue 2386 — record `key`'s configure stamp from the plan just made for
/// it, with the same facts a configure records at its end
/// ([`planned_facts`]), so the image's own host configure, which locates its
/// answer through the stamp (`nros_configured_locate`), can run NOW.
///
/// For a build that runs inside another image's configure: the census take
/// builds the HOST image a cross image is checked against, and on a
/// never-built workspace that host image has no stamp yet (stamps are written
/// after the configure's whole plan loop), so its cmake configure refused
/// "has not been configured" and the cross image then refused "census
/// missing". The flags are a default configure's, so a later configure with
/// other output flags reconfigures it, as it would any image.
pub(crate) fn record_planned(
    project: &Path,
    key: &str,
    plans: &[build::ResolvedBuild],
) -> Result<()> {
    let mut sync = default_sync_args();
    sync.interface_search_path = interface_search_path_for(project, &[]);
    let flags = configure_stamp::OutputFlags::of(&sync);
    let stamp = configure_stamp::stamp_now(project, &flags)?;
    let (coord, resolved_dir) = planned_facts(project, plans);
    if let Some(c) = &coord {
        let covers = build::read_coordinate_members(&build::coordinate_resolve_dir(project, c))
            .map(|m| m.images)
            .unwrap_or_default();
        configure_stamp::record(
            project,
            &configure_stamp::coordinate_key(&c.id()),
            &configure_stamp::Stamp {
                covers,
                ..stamp.clone()
            },
        )?;
    }
    configure_stamp::record(
        project,
        key,
        &configure_stamp::Stamp {
            coordinate: coord.as_ref().map(build::SharedConfigure::id),
            resolved_dir,
            ..stamp
        },
    )
}

fn shared_coordinate(plan: &build::ResolvedBuild) -> Option<build::SharedConfigure> {
    let dir = plan.cmake_build_dir.as_deref()?;
    let coord = Path::new(dir).parent()?.file_name()?.to_string_lossy();
    let (bringup, _) = plan.qualified.split_once(':')?;
    Some(build::SharedConfigure::new(bringup, coord))
}

/// phase-530 W4 (RFC-0120 D2) — the directory stage 3.5 resolved `build`'s
/// image into (`build/<bringup>__<id>/`, [`crate::resolve::dir_name_for`]),
/// when it wrote one. Recorded in the image's stamp, so a host configure
/// locates it by the image's identity (`nros locate configured`).
fn resolve_dir_of(project: &Path, build: &build::ResolvedBuild) -> Option<PathBuf> {
    let (bringup, id) = build.qualified.split_once(':')?;
    let dir = project
        .join("build")
        .join(crate::resolve::dir_name_for(bringup, id));
    dir.join(crate::resolve::RESOLVED_TOML_NAME)
        .is_file()
        .then_some(dir)
}

/// The project: `dir`, else the working directory, canonical.
///
/// A workspace that does not resolve is refused naming the absolute path
/// tried, and a positional shaped like an image selector gets a hint: the
/// positional is the WORKSPACE, so `nros configure demo_bringup:zephyr` used
/// to fail with an error that named no path at all.
fn project_root(dir: Option<&Path>) -> Result<PathBuf> {
    let cwd = std::env::current_dir().wrap_err("configure: resolving cwd")?;
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => cwd.clone(),
    };
    std::fs::canonicalize(&dir).map_err(|e| workspace_error(&cwd, &dir, e))
}

/// The refusal for a workspace argument `dir` that did not canonicalize.
fn workspace_error(cwd: &Path, dir: &Path, err: std::io::Error) -> eyre::Report {
    let tried = cwd.join(dir);
    let mut msg = format!("configure: workspace {}: {err}", tried.display());
    if let Some((bringup, image)) = image_selector_shape(dir) {
        msg.push_str(&format!(
            "\n  the positional argument is the workspace directory; to name an image, \
             use `nros configure --census {bringup}:{image}` or `nros configure --image {image}`"
        ));
    }
    eyre::eyre!(msg)
}

/// `Some((bringup, image))` when `dir` reads as a `<bringup>:<image>` selector
/// rather than a path: one component, one `:`, both halves non-empty.
fn image_selector_shape(dir: &Path) -> Option<(&str, &str)> {
    let s = dir.to_str()?;
    if s.contains(['/', '\\']) {
        return None;
    }
    let (bringup, image) = s.split_once(':')?;
    (!bringup.is_empty() && !image.is_empty() && !image.contains(':')).then_some((bringup, image))
}

/// The ONE place configure writes the process environment: `Some` sets
/// `var`, `None` removes it. Every writer serialises on one mutex. Its only
/// writer is the recorded environment a stamp restores for a caller that
/// lacks it (RFC-0120 D2, Ruling R32): `AMENT_PREFIX_PATH` and
/// `NROS_LAUNCH_RESOLVE`, read by C1's ament index and every child it spawns.
pub(crate) fn set_env(var: &str, value: Option<&std::ffi::OsStr>) {
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    // SAFETY: edition 2024 makes these unsafe because another thread may be
    // reading the environment. Configure's one writer (the recorded
    // environment) comes through here and is serialised on ENV_LOCK; the
    // CLI runs configure on one thread, and the readers are this CLI's own
    // verbs and the processes configure spawns from that thread, which
    // inherit a consistent copy.
    unsafe {
        match value {
            Some(v) => std::env::set_var(var, v),
            None => std::env::remove_var(var),
        }
    }
}

/// A single-package leaf: a `system.toml` beside a package manifest.
pub(crate) fn is_leaf(project: &Path) -> bool {
    project.join(leaf_system::SYSTEM_TOML).is_file() && leaf_system::is_package_dir(project)
}

/// `linux` for `pkg:linux` or `linux`.
fn bare_id(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// The images to configure, enumerated WITHOUT preflight (Ruling R3).
///
/// A leaf builds one image per invocation (issue 1305: its images share one
/// generated selection package and one `generated/` tree), so a leaf's list
/// is the image named, else the leaf's own rule (one image, or `[system]
/// default_images`). A workspace's is every image its bringups declare, or
/// the ones named.
fn targets(project: &Path, named: &[String]) -> Result<Vec<Target>> {
    if is_leaf(project) {
        let decl = match named {
            [] => leaf_system::read(project),
            [one] => leaf_system::read_image(project, bare_id(one)),
            many => eyre::bail!(
                "{} is a single-package leaf: configure one image at a time (asked for {})",
                project.display(),
                many.join(", ")
            ),
        }
        .map_err(|e| eyre::eyre!(e))?;
        let Some(decl) = decl else {
            return Ok(Vec::new());
        };
        let Some(id) = decl.image.clone().or_else(|| decl.board.clone()) else {
            return Ok(Vec::new());
        };
        return Ok(vec![Target {
            key: id.clone(),
            select: id,
            named: !named.is_empty(),
        }]);
    }
    let all = build::workspace_images(project)?;
    if named.is_empty() {
        return Ok(all
            .into_iter()
            .map(|q| Target {
                key: q.clone(),
                select: q,
                named: false,
            })
            .collect());
    }
    let mut out = Vec::new();
    for want in named {
        let hits: Vec<&String> = all
            .iter()
            .filter(|q| *q == want || bare_id(q) == want.as_str())
            .collect();
        match hits.as_slice() {
            [one] => out.push(Target {
                key: (*one).clone(),
                select: (*one).clone(),
                named: true,
            }),
            [] => eyre::bail!(
                "configure: no image `{want}` in {} (declared: {})",
                project.display(),
                all.join(", ")
            ),
            many => eyre::bail!(
                "configure: `{want}` names several images ({}); qualify it as `<bringup>:<id>`",
                many.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
    Ok(out)
}

const INTERFACE_SEARCH_VAR: &str = "NROS_INTERFACE_SEARCH_PATH";

/// The USER's `NROS_INTERFACE_SEARCH_PATH`: the one read of the variable,
/// once, at the edge. Configure never writes it (Ruling R45).
pub(crate) fn user_interface_search_path() -> Option<&'static std::ffi::OsString> {
    static USER: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    USER.get_or_init(|| std::env::var_os(INTERFACE_SEARCH_VAR))
        .as_ref()
}

/// THE default `NROS_INTERFACE_SEARCH_PATH` of `project` (Ruling R12): its
/// interface roots ([`ws::interface_search_roots`], issue 3141), `;`-joined.
/// One derivation for the value configure hands sync and for the configure
/// stamp's digest of an unset variable (`configure_stamp::input_digest_with`),
/// so the stamp's writer, a configure that checks it, and a reader that runs
/// no configure (`nros locate configured`) all digest the same project alike.
/// `base_paths` is the configure's `--base-paths` (the stamp's recorded one
/// for a reader). With one root the value is that root alone, as before.
pub(crate) fn default_interface_search_path(
    project: &Path,
    base_paths: &[PathBuf],
) -> Option<std::ffi::OsString> {
    let roots = ws::interface_search_roots(project, base_paths).ok()?;
    let entries: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
    Some(ws::join_search_path_cmake(&entries).into())
}

/// Issue 3146 -- the ONE search path: `roots` (the workspace's interface
/// roots, in order), then each entry of the user's exported value that is not
/// already among them. An exported value split on `:` or `;`, the two
/// separators every reader splits on; an empty one adds nothing.
pub(crate) fn merge_search_entries(
    roots: &[String],
    user: Option<&std::ffi::OsStr>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in roots {
        if !out.contains(r) {
            out.push(r.clone());
        }
    }
    if let Some(user) = user {
        for e in user.to_string_lossy().split([':', ';']) {
            if !e.is_empty() && !out.iter().any(|o| o == e) {
                out.push(e.to_string());
            }
        }
    }
    out
}

/// [`interface_search_path_for`] with the exported value an argument: the
/// workspace's interface roots ([`ws::interface_search_roots`]) then the
/// exported value, merged by [`merge_search_entries`] and `;`-joined. With
/// nothing exported it is [`default_interface_search_path`]; with no
/// interface root, the exported value alone, as before.
pub(crate) fn interface_search_path_with(
    project: &Path,
    base_paths: &[PathBuf],
    user: Option<&std::ffi::OsStr>,
) -> Option<std::ffi::OsString> {
    let user = user.filter(|u| !u.is_empty());
    let Ok(roots) = ws::interface_search_roots(project, base_paths) else {
        return user.map(std::ffi::OsStr::to_os_string);
    };
    let roots: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
    Some(ws::join_search_path_cmake(&merge_search_entries(&roots, user)).into())
}

/// The interface search path a configure of `project` runs with, passed as
/// an argument to sync, the stamp and `nros build` (Ruling R45). RFC-0120 D2:
/// configure computes it itself, which retires `eval "$(nros dev ws env)"`.
/// Derived per PROJECT (Ruling R12): a process that configures two projects
/// hands each its own.
///
/// Issue 3146 -- the workspace's roots FIRST, then the user's exported value,
/// the order every generated root and `-D` already used. An exported value
/// used to REPLACE the roots here, so with one exported the workspace's own
/// message packages fell out of sync's and the stamp's search path.
pub(crate) fn interface_search_path_for(
    project: &Path,
    base_paths: &[PathBuf],
) -> Option<std::ffi::OsString> {
    interface_search_path_with(
        project,
        base_paths,
        user_interface_search_path().map(std::ffi::OsString::as_os_str),
    )
}

/// Issues 2805 and 2876 -- the `-DNROS_INTERFACE_SEARCH_PATH=` a build of an
/// OWNED program inside workspace `ws` passes: the workspace's interface
/// roots first ([`ws::interface_search_roots`], issue 3141), then the
/// caller's exported value. The layering a generated CMake root and a
/// generated west application write into their own CMakeLists
/// (`cmake_root::interface_search_path_cmake`), as one `-D`, for the two
/// carriers whose CMakeLists `nros build` does not write: the host census
/// build of an owned program (2805) and an owned west entry's west line
/// (2876). `None` when `ws` has no interface root.
pub(crate) fn owned_interface_search_arg(ws: &Path, base_paths: &[PathBuf]) -> Option<String> {
    owned_interface_search_arg_with(
        ws,
        base_paths,
        user_interface_search_path().map(std::ffi::OsString::as_os_str),
    )
}

/// [`owned_interface_search_arg`] with the exported value an argument: the
/// value of [`interface_search_path_with`] (issue 3146: one answer).
pub(crate) fn owned_interface_search_arg_with(
    ws: &Path,
    base_paths: &[PathBuf],
    user: Option<&std::ffi::OsStr>,
) -> Option<String> {
    ws::interface_search_roots(ws, base_paths).ok()?;
    let value = interface_search_path_with(ws, base_paths, user)?;
    Some(format!(
        "-DNROS_INTERFACE_SEARCH_PATH={}",
        value.to_string_lossy()
    ))
}

#[cfg(test)]
mod tests {

    use super::*;

    /// #7592 -- a configure scoped to an image fails only for that image:
    /// a refused model, or an image left unconfigured, outside the scope is
    /// a warning. A whole-project configure fails on either.
    #[test]
    fn a_scoped_configure_fails_only_for_its_own_images() {
        let out = Outcome {
            refused_models: vec!["sync: nros-launch-resolve failed for `b` (floor)".into()],
            not_configured: vec![("b:floor_img".into(), "refused by its producer".into())],
            ..Outcome::default()
        };
        // Whole project: the refusal and the unconfigured image both fail it.
        let e = format!("{:#}", exit_for(&out, &[]).unwrap_err());
        assert!(e.contains("1 SystemModel(s) refused"), "{e}");
        // Scoped to another image, by bare and by qualified name: no failure.
        exit_for(&out, &["clean_img".into()]).expect("bare name outside the refusal");
        exit_for(&out, &["b:clean_img".into()]).expect("qualified name outside it");
        // Scoped to the image that consumes the refused model: it fails.
        for want in ["floor_img", "b:floor_img"] {
            let e = format!("{:#}", exit_for(&out, &[want.into()]).unwrap_err());
            assert!(e.contains("b:floor_img"), "{want}: {e}");
        }
        // A refusal with nothing unconfigured fails only a whole-project run.
        let only = Outcome {
            not_configured: vec![],
            ..out
        };
        assert!(exit_for(&only, &[]).is_err());
        exit_for(&only, &["floor_img".into()]).expect("no image of the scope failed");
    }

    fn not_taken(what: &str) -> crate::cmd::entity_census::CensusNotTaken {
        crate::cmd::entity_census::CensusNotTaken {
            what: what.into(),
            why: "no census at `x/system_model.census.json`".into(),
            remedy: "nros configure --census b:i".into(),
        }
    }

    // GitHub #7040
    /// A census that is missing or stale is "not taken yet" on an unnamed
    /// image, found by type through the context `plan_builds` wraps it in,
    /// and it does not fail the verb.
    #[test]
    fn an_unnamed_images_missing_census_is_reported_not_failed() {
        for what in ["missing", "stale"] {
            let e = eyre::Report::new(not_taken(what))
                .wrap_err("`b:i`: the census and the contract disagree, or the census no longer describes the code");
            assert_eq!(
                classify_unnamed_failure(&e),
                UnnamedFailure::CensusNotTaken(format!(
                    "census {what}: no census at `x/system_model.census.json`"
                )),
            );
        }
        let out = Outcome {
            census_not_taken: vec![("b:i".into(), "census missing: …".into())],
            ..Outcome::default()
        };
        assert!(refuse_not_configured(&out).is_ok(), "{out:?}");
    }

    // GitHub #7040
    /// The other failures keep their categories: a host refusal is skipped,
    /// and anything else, a census that disagrees with its contract among
    /// them, is not configured and fails the verb.
    #[test]
    fn other_unnamed_failures_keep_their_categories() {
        let refusal = eyre::Report::new(crate::builder::preflight::PreflightRefusal(vec![
            crate::builder::preflight::Missing {
                what: "Rust target `x`".into(),
                remedy: "rustup target add x".into(),
            },
        ]));
        assert!(matches!(
            classify_unnamed_failure(&refusal),
            UnnamedFailure::Skipped(_)
        ));
        let disagree = eyre::eyre!("the census and the contract disagree:\n  missing-in-census /a");
        assert_eq!(
            classify_unnamed_failure(&disagree),
            UnnamedFailure::NotConfigured(
                "the census and the contract disagree:   missing-in-census /a".into()
            ),
        );
        // A census refusal rendered to text loses its type, as the
        // never-ran-a-launched-node refusal does on purpose.
        let untyped = eyre::eyre!("{}", not_taken("missing"));
        assert!(matches!(
            classify_unnamed_failure(&untyped),
            UnnamedFailure::NotConfigured(_)
        ));
        let out = Outcome {
            not_configured: vec![("b:i".into(), "x".into())],
            ..Outcome::default()
        };
        assert!(refuse_not_configured(&out).is_err());
    }

    /// Issue 3141 -- with one interface root, the stamp's and sync's default
    /// search path and the owned `-D` are the texts they always were.
    #[test]
    fn one_root_search_path_texts_are_unchanged() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        crate::cmd::ws::interface_search_roots_test_pkg(&ws.join("src/a_msgs"), "a_msgs", true);
        let src = std::fs::canonicalize(ws.join("src")).unwrap();
        assert_eq!(
            default_interface_search_path(ws, &[]),
            Some(src.clone().into_os_string())
        );
        // Nothing exported: the texts they always were.
        assert_eq!(
            owned_interface_search_arg_with(ws, &[], None),
            Some(format!("-DNROS_INTERFACE_SEARCH_PATH={}", src.display()))
        );
        assert_eq!(
            interface_search_path_with(ws, &[], None),
            Some(src.into_os_string())
        );
    }

    /// Issue 3146 -- an exported value no longer REPLACES the workspace's
    /// roots: it follows them, once, in every carrier (sync's argument, the
    /// stamp's value, the owned `-D`), so a workspace's own message package
    /// is found with an unrelated directory exported.
    #[test]
    fn an_exported_value_follows_the_workspace_roots_once() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        crate::cmd::ws::interface_search_roots_test_pkg(&ws.join("src/a_msgs"), "a_msgs", true);
        let src = std::fs::canonicalize(ws.join("src")).unwrap();
        let src_s = src.display().to_string();
        let user = std::ffi::OsString::from(format!("/elsewhere:{src_s};/other"));
        let want = format!("{src_s};/elsewhere;/other");
        assert_eq!(
            interface_search_path_with(ws, &[], Some(&user)),
            Some(want.clone().into())
        );
        assert_eq!(
            owned_interface_search_arg_with(ws, &[], Some(&user)),
            Some(format!("-DNROS_INTERFACE_SEARCH_PATH={want}"))
        );
        // An empty export is no export.
        assert_eq!(
            interface_search_path_with(ws, &[], Some(std::ffi::OsStr::new(""))),
            Some(src.clone().into_os_string())
        );
        // No interface root: the exported value alone, as before.
        let bare = tempfile::tempdir().unwrap();
        assert_eq!(
            interface_search_path_with(bare.path(), &[], Some(&user)),
            Some(user.clone())
        );
        assert_eq!(
            owned_interface_search_arg_with(bare.path(), &[], Some(&user)),
            None
        );
        assert_eq!(
            interface_search_path_with(bare.path(), &[], Some(std::ffi::OsStr::new(""))),
            None
        );
    }

    /// Issue 3141 -- a message package under a `package_paths` root and one
    /// under a `--base-paths` root are on the default search path, with
    /// nothing exported, `;`-joined after the workspace's `src/`.
    #[test]
    fn package_paths_and_base_paths_roots_are_on_the_default_search_path() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path().join("ws");
        let pkg = crate::cmd::ws::interface_search_roots_test_pkg;
        pkg(&ws.join("src/a_msgs"), "a_msgs", true);
        pkg(&ws.join("extra/x_msgs"), "x_msgs", true);
        std::fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        )
        .unwrap();
        let other = td.path().join("other");
        pkg(&other.join("o_msgs"), "o_msgs", true);
        let c = |p: &Path| std::fs::canonicalize(p).unwrap().display().to_string();
        assert_eq!(
            default_interface_search_path(&ws, &[]),
            Some(format!("{};{}", c(&ws.join("src")), c(&ws.join("extra"))).into())
        );
        assert_eq!(
            default_interface_search_path(&ws, std::slice::from_ref(&other)),
            Some(format!("{};{}", c(&ws.join("src")), c(&other)).into())
        );
        let arg = owned_interface_search_arg(&ws, std::slice::from_ref(&other)).unwrap();
        assert!(
            arg.starts_with(&format!(
                "-DNROS_INTERFACE_SEARCH_PATH={};{}",
                c(&ws.join("src")),
                c(&other)
            )),
            "{arg}"
        );
    }
    use crate::builder::preflight::PreflightRefusal;

    fn record_ament(project: &Path, key: &str, ament: Option<&str>, resolver: Option<&Path>) {
        let stamp = configure_stamp::Stamp {
            format: configure_stamp::STAMP_FORMAT,
            digest: "sha256:0".into(),
            codegen_version: String::new(),
            ament_prefix: ament.map(str::to_string),
            launch_resolve: resolver.map(Path::to_path_buf),
            resolver_pin: Some(configure_stamp::resolver_pin()),
            cli_planning: Some(configure_stamp::cli_planning()),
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
        configure_stamp::record(project, key, &stamp).unwrap();
    }

    /// Issue 2386 -- a stamp recorded from a plan, before the configure's own
    /// end-of-run stamps, is a real one: it exists where the host configure
    /// looks (`nros_configured_locate`) and reads current to a later default
    /// configure, so that configure neither fails nor redoes the image.
    #[test]
    fn a_stamp_recorded_from_a_plan_is_current_to_a_default_configure() {
        let p = crate::test_support::scratch_dir("configure-record-planned");
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("system.toml"), "[system]\n").unwrap();
        let key = "action_bringup:linux_action_server";
        record_planned(&p, key, &[]).unwrap();
        let mut sync = default_sync_args();
        sync.interface_search_path = interface_search_path_for(&p, &[]);
        assert_eq!(
            configure_stamp::is_current(&p, key, false, &configure_stamp::OutputFlags::of(&sync))
                .unwrap(),
            Currency::Current
        );
    }

    /// A configure that took its own census says nothing about that census
    /// differing from the recorded one; every other stale reason, and the
    /// same reason without `--census`, is still printed.
    #[test]
    fn a_census_this_configure_took_is_not_reported_stale() {
        let moved = "entity census `build/nros/models/b/m.census.json` counts other \
                     entities than this configure read";
        assert!(configure_stamp::is_census_moved(moved));
        assert_eq!(stale_note(true, moved), None);
        assert_eq!(stale_note(false, moved), Some(moved));
        let inputs = "inputs changed: system.toml";
        assert_eq!(stale_note(true, inputs), Some(inputs));
    }

    /// `--migrate` fails, naming the file and line, when a contract it
    /// rewrote still does not parse. It used to print a "not rewritten" note
    /// and go on as if the project were migrated.
    #[test]
    fn migrate_fails_on_a_contract_still_refused_after_migrating() {
        let p = crate::test_support::scratch_dir("configure-migrate-still-refused");
        std::fs::write(
            p.join("gate.contract.yaml"),
            "nodes:\n  gate:\n    sub:\n      hb:\n        max_age: \
             { duration: $(param t) s, source: requirement }\n",
        )
        .unwrap();
        let err = format!("{:#}", migrate(&p).expect_err("a refused contract fails"));
        assert!(
            err.contains("1 contract(s) still refused after migrating"),
            "{err}"
        );
        let text = std::fs::read_to_string(p.join("gate.contract.yaml")).unwrap();
        assert!(
            text.contains("max_outage"),
            "the rewrite is still written: {text}"
        );
    }

    /// `--migrate` with no ROS sourced, on a project with messages to
    /// generate, refuses before it migrates anything: the refusal names the
    /// setup step and the command to rerun, and no "nothing to migrate" line
    /// can come first. A sourced shell passes the check.
    #[test]
    fn migrate_refuses_missing_ros_before_migrating() {
        let p = crate::test_support::scratch_dir("configure-migrate-no-ament");
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("msg")).unwrap();
        std::fs::write(p.join("msg/Foo.msg"), "int32 a\n").unwrap();
        std::fs::write(
            p.join("package.xml"),
            "<package format=\"3\"><name>my_msgs</name><version>0.1.0</version></package>",
        )
        .unwrap();

        let err = format!("{:?}", refuse_missing_ament(&p, &[], false).unwrap_err());
        assert!(err.contains(configure_stamp::AMENT_VAR), "{err}");
        assert!(err.contains("nros configure --migrate"), "{err}");
        assert!(!err.contains("nothing to migrate"), "{err}");
        refuse_missing_ament(&p, &[], true).unwrap();
    }

    /// RFC-0120 D2 (Ruling R32): a stale stamp, run with no sourced ROS
    /// shell, reuses the recorded `AMENT_PREFIX_PATH` (and resolver) for C1.
    /// Before this the recorded prefix was written and never read, so C1 ran
    /// with no ament and failed.
    #[test]
    fn stale_configure_reuses_the_recorded_ament_prefix() {
        let p = crate::test_support::scratch_dir("configure-reuse-ament");
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        let resolver = p.join("nros-launch-resolve");
        std::fs::write(&resolver, "").unwrap();
        record_ament(&p, "linux", Some("/opt/ros/humble"), Some(&resolver));

        let restore = recorded_env_to_restore(&p, &["linux"], false, false).unwrap();
        assert_eq!(
            restore,
            vec![
                (configure_stamp::AMENT_VAR, "/opt/ros/humble".into()),
                (
                    configure_stamp::LAUNCH_RESOLVE_VAR,
                    resolver.clone().into_os_string()
                ),
            ]
        );
        // A caller whose environment has both keeps its own.
        assert!(
            recorded_env_to_restore(&p, &["linux"], true, true)
                .unwrap()
                .is_empty()
        );
        // A recorded resolver that is gone is not restored.
        std::fs::remove_file(&resolver).unwrap();
        assert_eq!(
            recorded_env_to_restore(&p, &["linux"], false, false).unwrap(),
            vec![(configure_stamp::AMENT_VAR, "/opt/ros/humble".into())]
        );
    }

    /// RFC-0120 D2 (Ruling R32): nothing recorded and nothing in the
    /// environment — refuse, naming the setup step, rather than run C1 with
    /// no ament. A stamp that recorded NO prefix is still a record.
    ///
    /// Issue 2279: the refusal names the remedy as a command to retype, the
    /// verb the reader ran (`nros run` and `nros build` configure implicitly),
    /// and never "the setup step", which reads as `nros setup`.
    #[test]
    fn no_record_and_no_env_refuses_naming_the_setup_step() {
        let p = crate::test_support::scratch_dir("configure-no-ament");
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        // An interface package: C1 has messages to generate that the bundled
        // core interfaces do not supply.
        std::fs::write(p.join("package.xml"), package_xml("talker", &["std_msgs"])).unwrap();
        std::fs::create_dir_all(p.join("msg")).unwrap();
        std::fs::write(p.join("msg/Reading.msg"), "int32 value\n").unwrap();
        for verb in ["run", "build", "configure"] {
            let err = recorded_env_to_restore_for(&p, &["linux"], false, true, verb)
                .expect_err("no record and no AMENT_PREFIX_PATH must refuse");
            let msg = format!("{err:#}");
            assert!(msg.contains("AMENT_PREFIX_PATH"), "{msg}");
            assert!(msg.contains("source /opt/ros/<distro>/setup.bash"), "{msg}");
            assert!(msg.contains(&format!("run `nros {verb}` again")), "{msg}");
            assert!(!msg.contains("setup step"), "{msg}");
            for other in ["run", "build", "configure"].iter().filter(|o| **o != verb) {
                assert!(!msg.contains(&format!("`nros {other}`")), "{verb}: {msg}");
            }
        }
        // With the variable set there is nothing to reuse and nothing to refuse.
        assert!(
            recorded_env_to_restore(&p, &["linux"], true, true)
                .unwrap()
                .is_empty()
        );
        // A record with no prefix: nothing to restore, no refusal.
        record_ament(&p, "linux", None, None);
        assert!(
            recorded_env_to_restore(&p, &["linux"], false, true)
                .unwrap()
                .is_empty()
        );
    }

    fn package_xml(name: &str, deps: &[&str]) -> String {
        let deps: String = deps
            .iter()
            .map(|d| format!("<depend>{d}</depend>"))
            .collect();
        format!(
            "<package format=\"3\"><name>{name}</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license>{deps}</package>"
        )
    }

    /// Ruling R44: R32's refusal is for a C1 that NEEDS ament — one with a
    /// message package to generate. A project with no message dependency
    /// configures with no `AMENT_PREFIX_PATH` and no record, on any host.
    #[test]
    fn a_project_with_no_messages_configures_without_ament() {
        let p = crate::test_support::scratch_dir("configure-no-msgs");
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("package.xml"), package_xml("plain", &["rclrs"])).unwrap();
        assert!(
            recorded_env_to_restore(&p, &["linux"], false, true)
                .expect("no message to generate, so nothing needs ament")
                .is_empty()
        );
    }

    /// Issue 2850 -- a dependency the bundled core interfaces satisfy is
    /// generated from them, never from ament: a talker on `std_msgs` alone
    /// configures with no `AMENT_PREFIX_PATH` and no record, which is a cross
    /// build on a host with no ROS 2.
    #[test]
    fn a_project_on_core_messages_alone_configures_without_ament() {
        let p = crate::test_support::scratch_dir("configure-core-msgs");
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("package.xml"),
            package_xml("talker", &["std_msgs", "builtin_interfaces", "rclrs"]),
        )
        .unwrap();
        assert!(
            recorded_env_to_restore(&p, &["linux"], false, true)
                .expect("core messages need no ament")
                .is_empty()
        );
    }

    #[test]
    fn bare_id_strips_one_qualifier() {
        assert_eq!(bare_id("linux"), "linux");
        assert_eq!(bare_id("demo_bringup:linux"), "linux");
    }

    /// Issue 2909 -- planning's "no Zephyr found" is a HOST refusal like
    /// stage 3's, so configure skips it with a stamp; any other planning
    /// error is not one, and stays R22's unstamped "not configured".
    #[test]
    fn a_missing_zephyr_is_a_host_refusal_and_other_errors_are_not() {
        use crate::builder::preflight::{ZephyrAbsent, host_refusal};
        let e: eyre::Report = ZephyrAbsent("no Zephyr found, so `west build` ...".into()).into();
        let e = e.wrap_err("configure: image `demo_bringup:zephyr`");
        let why = host_refusal(&e).expect("typed through wrap_err");
        assert!(
            why.contains("Zephyr") && why.contains("--zephyr-workspace"),
            "{why}"
        );
        // `nros build <image>` still prints the planner's whole message.
        assert!(format!("{e:#}").contains("no Zephyr found, so `west build`"));
        let m = crate::builder::preflight::Missing {
            what: "Rust target `x`".into(),
            remedy: "rustup target add x".into(),
        };
        let r: eyre::Report = PreflightRefusal(vec![m]).into();
        assert_eq!(
            host_refusal(&r).as_deref(),
            Some("missing Rust target `x` (run: rustup target add x)")
        );
        assert_eq!(host_refusal(&eyre::eyre!("a malformed system.toml")), None);
    }

    #[test]
    fn a_preflight_refusal_survives_eyre_and_downcasts() {
        let m = crate::builder::preflight::Missing {
            what: "Rust target `x`".into(),
            remedy: "rustup target add x".into(),
        };
        let e: eyre::Report = PreflightRefusal(vec![m.clone()]).into();
        let e = e.wrap_err("context");
        let r = e
            .downcast_ref::<PreflightRefusal>()
            .expect("typed through wrap_err");
        assert_eq!(
            r.summary(),
            "missing Rust target `x` (run: rustup target add x)"
        );
        // The message is stage 3's report, unchanged.
        assert_eq!(
            PreflightRefusal(vec![m.clone()]).to_string(),
            crate::builder::preflight::report(&[m])
        );
    }
}

#[cfg(test)]
mod completion_cache_tests {
    use super::*;

    #[test]
    fn an_image_id_one_bringup_declares_is_offered_bare() {
        let q = ["a_bringup:linux", "a_bringup:zephyr", "b_bringup:zephyr"].map(String::from);
        assert_eq!(
            user_image_names(&q),
            ["linux", "a_bringup:zephyr", "b_bringup:zephyr"]
        );
    }

    #[test]
    fn a_leaf_offers_every_image_its_system_toml_declares() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("system.toml"),
            "[image.linux]\nboard = \"linux\"\n[image.linux_xrce]\nboard = \"linux\"\n",
        )
        .unwrap();
        assert_eq!(leaf_image_ids(dir.path()), ["linux", "linux_xrce"]);
    }
}
