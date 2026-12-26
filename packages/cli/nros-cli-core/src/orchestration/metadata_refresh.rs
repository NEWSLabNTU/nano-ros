//! phase-307 W2 — the producer trigger.
//!
//! [`metadata_build`](super::metadata_build) can produce a component's
//! `source-metadata.json`, and W1 made every shipping Rust Node pkg a
//! candidate. Neither is worth anything to a bake while the only way to run it
//! is a user typing `nros metadata --build`: a bake cannot depend on an input
//! that may or may not exist and may or may not describe the current source.
//!
//! This module is the ordering guarantee. `nros sync` calls
//! [`refresh_stale_sidecars`] as its last step — after interface codegen and
//! after the `[patch.crates-io]` tables are written, because the harness
//! compiles the Node pkg for real and its generated interface deps resolve
//! only through those patches.
//!
//! **Staleness is content-addressed, not mtime-based.** Every sidecar carries a
//! [`SourceMetadataProvenance`] digest of the sources it was derived from; a
//! refresh recomputes that digest and rebuilds only on a mismatch. mtimes were
//! rejected deliberately: a `git pull`, rebase, or `git stash pop` rewrites
//! tracked files without changing their content, and an mtime-keyed cache
//! reads STALE for the entire tree afterwards — the "fixture mtime treadmill"
//! this repo already pays for elsewhere. A digest is immune, and it also lets
//! a consumer tell a fresh sidecar from museum data without re-running
//! anything.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use eyre::{Result, WrapErr};
use sha2::Digest as _;

use super::{
    metadata_build::{MetadataBuildOptions, host_triple, probe_blocker},
    probe_seeds::{ProbeSeedRecord, SeedModels, Seeding, Variant},
    source_metadata::{
        ComponentLanguage, SidecarVariants, SourceMetadata, SourceMetadataProvenance,
        variant_sidecar_path, variants_dir,
    },
    workspace::{ComponentDeclaration, Workspace},
};

/// Directory names never hashed as component source: build output and the
/// sidecar dir itself (hashing the output would make the digest self-
/// referential).
use crate::build_output::is_build_output_dir;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// Sidecars produced or updated.
    pub rebuilt: Vec<PathBuf>,
    /// Sidecars whose digest already matched the sources.
    pub fresh: Vec<PathBuf>,
    /// Components skipped because no producer exists for their language yet
    /// (C/C++ — phase-307 W3). Reported, never silently dropped.
    pub unsupported: Vec<String>,
    /// Issue 2608 — components whose probe BUILD FAILED, now or at this exact
    /// source on an earlier sync (issue 1469's absorbing skip). A failure is
    /// not "no producer": the command reports it apart and exits non-zero
    /// ([`RefreshReport::check_failures`]).
    pub failed: Vec<ProbeFailure>,
    /// Issue 2608 — deploy-bound standalone examples (#0288) whose host probe
    /// failed. Their image is not built for the host, so falling back to the
    /// SystemModel bound is the designed outcome: reported, not fatal.
    pub degraded: Vec<String>,
    /// Issue 1639 — sidecars the probe wrote for a component no declaration
    /// names any more (a rename, a deletion), removed this pass.
    pub pruned: Vec<PathBuf>,
    /// Issue 1639 — `*.json` files in a sidecar directory that name no
    /// declared component and carry no probe provenance, so this pass did not
    /// write them and will not delete them. Every reader that globs the
    /// directory still sees them, so they are REPORTED.
    pub undeclared_kept: Vec<PathBuf>,
    /// Notes said beside the refresh and never fatal: a C/C++ component
    /// probed with host stubs for its device libraries (issue 3030), a
    /// component whose launch variants differ in structure (GitHub #7683).
    pub notes: Vec<String>,
}

/// Issue 2608 — what a failed probe does to the command's exit status.
///
/// Declared by the caller in `NROS_PROBE_FAILURE`, never inferred from a TTY
/// or `CI`: an interactive `nros build` / `configure` keeps `warn` (a person
/// reads the warning, and the build does run), while every lane where nobody
/// reads it -- the fixture builders, the `just` lanes, the release dry run --
/// declares `refuse` (issue 2520).
static PINNED_PROBE_FAILURE_POLICY: std::sync::OnceLock<ProbeFailurePolicy> =
    std::sync::OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProbeFailurePolicy {
    #[default]
    Warn,
    Refuse,
}

impl ProbeFailurePolicy {
    pub const ENV: &'static str = "NROS_PROBE_FAILURE";

    /// Read [`Self::ENV`]: unset or empty is `warn`; any other value than
    /// `warn` or `refuse` is an error, never a silent default.
    ///
    /// A policy [`Self::pin`]ned for this process wins over the environment.
    pub fn from_env() -> Result<Self> {
        if let Some(pinned) = PINNED_PROBE_FAILURE_POLICY.get() {
            return Ok(*pinned);
        }
        Self::parse(std::env::var(Self::ENV).ok().as_deref())
    }

    /// State the policy for the rest of this process, over whatever
    /// [`Self::ENV`] says. For an in-process caller whose subject is not the
    /// policy: a test binary must not change its verdict with the
    /// environment it was started from (the `just` lanes export `refuse`, a
    /// bare `cargo test` does not), and setting the variable instead would
    /// race every thread that reads the environment. The first pin wins; a
    /// later pin of a different policy is an error, never a silent switch.
    pub fn pin(policy: Self) -> Result<()> {
        let held = *PINNED_PROBE_FAILURE_POLICY.get_or_init(|| policy);
        if held != policy {
            eyre::bail!(
                "{} is already pinned to {held:?} in this process",
                Self::ENV
            );
        }
        Ok(())
    }

    fn parse(value: Option<&str>) -> Result<Self> {
        match value.map(str::trim) {
            None | Some("") | Some("warn") => Ok(Self::Warn),
            Some("refuse") => Ok(Self::Refuse),
            Some(other) => eyre::bail!(
                "{}={other:?} is not a policy; use `warn` or `refuse`",
                Self::ENV
            ),
        }
    }
}

/// Issue 2608 — one failed probe: which node, the first error line, and where
/// the whole error is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeFailure {
    /// `<package>::<component>`.
    pub node: String,
    /// The first line that reads as an error (see [`first_error_line`]).
    pub first_error: String,
    /// Where the full text is: the component's failure marker, when one was
    /// written.
    pub log: Option<PathBuf>,
    /// The probe of ONE launch variant of a component whose instances
    /// resolve to several value sets failed (GitHub #7683 D6, keeping #7684's
    /// rule). The default sizes a warning would keep are then known to be
    /// wrong for the images that variant serves, so
    /// [`RefreshReport::check_failures`] refuses it under either policy.
    pub launch_variant: bool,
}

impl ProbeFailure {
    fn new(node: String, text: &str, log: Option<PathBuf>) -> Self {
        Self {
            node,
            first_error: first_error_line(text),
            log,
            launch_variant: false,
        }
    }

    /// [`Self::new`] for the probe `unit`: a launch-variant failure when it
    /// is one variant of several.
    fn of_unit(node: &str, text: &str, log: Option<PathBuf>, unit: &ProbeUnit) -> Self {
        Self {
            launch_variant: unit.split,
            ..Self::new(unit.label(node), text, log)
        }
    }
}

impl std::fmt::Display for ProbeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.node, self.first_error)?;
        if let Some(log) = &self.log {
            write!(f, " (full error: {})", log.display())?;
        }
        Ok(())
    }
}

impl RefreshReport {
    pub fn total(&self) -> usize {
        self.rebuilt.len() + self.fresh.len()
    }

    /// Issue 2608 — the exit status a command reports for this refresh, under
    /// `policy`. A component with no producer, or a deploy-bound degrade, is
    /// never an error. A failed probe is an error under
    /// [`ProbeFailurePolicy::Refuse`], and under `Warn` when NO probe of the
    /// run succeeded (nothing was rebuilt or current), because then every
    /// component is on default sizes. A launch variant's failure
    /// ([`ProbeFailure::launch_variant`]) is an error under either policy.
    pub fn check_failures(&self, policy: ProbeFailurePolicy) -> Result<()> {
        if self.failed.is_empty() {
            return Ok(());
        }
        let all_failed = self.total() == 0;
        // GitHub #7684, kept by #7683 D6 -- the probe of one launch variant
        // failed: the default sizes a warning would keep are known to be wrong
        // for the images that variant serves (a board image measured an
        // 8-slot parameter store against 149 declared parameters, and refused
        // to boot), so no policy keeps them.
        let variants: Vec<&ProbeFailure> =
            self.failed.iter().filter(|f| f.launch_variant).collect();
        if !variants.is_empty() {
            let mut msg = format!(
                "{} metadata probe(s) of a launch variant failed: the component's launch \
                 instances resolve to different values, each probed with its own, and the \
                 default sizes a failed one would keep are wrong for the images it serves. \
                 This is refused under any NROS_PROBE_FAILURE:",
                variants.len()
            );
            for f in &variants {
                msg.push_str(&format!("\n  {f}"));
            }
            eyre::bail!(msg)
        }
        if policy == ProbeFailurePolicy::Warn && !all_failed {
            return Ok(());
        }
        let mut msg = format!(
            "{} metadata probe(s) failed, so their components have no source metadata \
             and would be built on default sizes:",
            self.failed.len()
        );
        for f in &self.failed {
            msg.push_str(&format!("\n  {f}"));
        }
        msg.push_str(&format!(
            "\nNote: {}.",
            crate::orchestration::metadata_probe_cmake::PROBE_ARGS_RULE
        ));
        if policy == ProbeFailurePolicy::Warn {
            msg.push_str(
                "\nNo probe in this workspace succeeded, so this is refused even under \
                          NROS_PROBE_FAILURE=warn.",
            );
        }
        eyre::bail!(msg)
    }

    /// Issue 2608 — the closing summary a command prints for this refresh, or
    /// `None` when no probe failed. It is the LAST line, so the count cannot
    /// scroll away behind a long build.
    pub fn failure_summary(&self) -> Option<String> {
        (!self.failed.is_empty()).then(|| {
            format!(
                "{} metadata probe(s) FAILED (listed above); their components keep default \
                 sizes. NROS_PROBE_FAILURE=refuse makes this an error.",
                self.failed.len()
            )
        })
    }
}

/// Refresh every stale source-metadata sidecar in the workspace.
///
/// `nano_ros` is the nano-ros checkout the harness path-depends on for `nros`;
/// without it no harness can be compiled and the whole step is skipped (a
/// user's workspace built against an installed SDK has no such path).
///
/// `model_dir` is the models directory the sync wrote into when it was told one
/// (`--model-dir`); `None` is `NROS_MODEL_DIR`, else `<ws>/build/nros/models`.
/// The C/C++ probes are seeded from the models there (issue 2640).
pub fn refresh_stale_sidecars(
    ws_root: &Path,
    nano_ros: Option<&Path>,
    verbose: bool,
    model_dir: Option<&Path>,
) -> Result<RefreshReport> {
    let mut report = RefreshReport::default();
    let workspace = Workspace::discover(ws_root)?;
    let declarations = workspace.component_declarations()?;
    // Issue 2721 -- what the probe build must hold a table for, computed once.
    let tables_needed = probe_tables_needed(ws_root, &declarations);
    // Issue 2425 — a bringup row whose workspace package no declaration
    // covers is a component this pass cannot probe. Said, never dropped: the
    // descriptor's answer for it is a refusal, which is safe and therefore
    // otherwise invisible.
    for (system_toml, pkg) in workspace.undeclared_component_rows()? {
        report.unsupported.push(format!(
            "{pkg} (named by `[[component]] pkg` in {}, but nothing in the package \
             declares a node -- its subscriptions are sized as buffered; give it a \
             `[package.metadata.nros.node]` table, or a `nano_ros_node_register` call \
             for a CMake package)",
            system_toml.display()
        ));
    }
    if declarations.is_empty() {
        return Ok(report);
    }
    // Issue 3037 -- a C/C++ probe is a HOST cmake build of the node, so it
    // needs what the entity census's host build needs: a host compiler,
    // cmake, ninja, the host Rust target and the store's pinned Corrosion.
    // Asked once, before any probe configures, so a missing one is named with
    // its remedy rather than found in a cmake log. Each C/C++ component is
    // then a failed probe carrying that line, which `check_failures` judges
    // under the run's policy like any other, and no failure marker is
    // recorded: its key holds the source, not the host, so it would outlive
    // the repair.
    let host_missing = declarations
        .iter()
        .any(|d| d.config.language != ComponentLanguage::Rust)
        .then(|| crate::builder::preflight::check_host_toolchain(ws_root, nano_ros))
        .filter(|missing| !missing.is_empty())
        .map(|missing| crate::builder::preflight::PreflightRefusal(missing).summary());
    // Issue 2640 (phase-566 D1) -- the launch values of every component, read
    // once from the models the sync just resolved.
    let seed_models = SeedModels::load(ws_root, model_dir);
    // Issue 1639 — before anything is probed, so a stale sidecar can never be
    // read by this pass either. GitHub #7683 -- nor a variant no launch
    // produces any more.
    let produced: std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<String>> =
        declarations
            .iter()
            .map(|d| {
                let seeding = seeding_of(&seed_models, d);
                let ids = if seeding.is_split() {
                    seeding.variants().iter().map(|v| v.id.clone()).collect()
                } else {
                    std::collections::BTreeSet::new()
                };
                (d.source_metadata_path(), ids)
            })
            .collect();
    prune_undeclared_sidecars(&declarations, &produced, &mut report);
    let probe_root = ws_root.join("build").join("nros-metadata");
    // RFC-0117 D8: the probe's arguments are the workspace-wide block's, set
    // before any freshness check so a change re-probes.
    crate::orchestration::metadata_probe_cmake::set_probe_cmake_args(
        &crate::orchestration::metadata_probe_cmake::probe_dir_for_workspace(&probe_root),
        &workspace.probe_cmake_args()?,
    )?;
    // Issue 0286 — resolved once, not per component.
    let host = host_triple();
    // GitHub #7683 -- what each C/C++ probe of this pass is, by
    // `(package, component, launch variant)`: its sidecar, key and `probe`
    // object come from it.
    type CppKey = (String, String, Option<String>);
    let mut cpp_units: std::collections::BTreeMap<CppKey, ProbeUnit> =
        std::collections::BTreeMap::new();
    // The C/C++ components of this pass with several launch variants, by
    // `(package, component)`: `<component>.json` is composed from their
    // sidecars once every probed variant succeeded.
    let mut cpp_split: std::collections::BTreeMap<
        (String, String),
        (&ComponentDeclaration, Seeding),
    > = std::collections::BTreeMap::new();
    // phase-313 — C/C++ components to probe in ONE workspace-scoped project.
    // Issue 2238 -- every C/C++ component the probe project ADDS (fresh or
    // not), beside the stale ones it re-probes.
    let mut cpp_members: Vec<crate::orchestration::metadata_probe_cmake::CmakeProbeOptions> =
        Vec::new();
    let mut cpp_batch: Vec<crate::orchestration::metadata_probe_cmake::CmakeProbeOptions> =
        Vec::new();

    for decl in &declarations {
        // #0288 — deploy-bound standalone examples (issue 0100: node + deploy
        // target in one crate) are no longer SKIPPED. Their board crates now
        // host-build (the layer-2 `skip_cross_build` gates), so the host probe
        // yields an EXACT executor size instead of the SystemModel's timer-blind
        // lower bound — the sizing SSoT this issue was about. The ones that
        // still cannot host-build are caught by `probe_blocker` just below;
        // anything that fails the probe itself degrades best-effort (Rust branch
        // further down) with a negative-cache marker so it is not rebuilt every
        // sync. `decl.deploy_bound` only selects that best-effort branch — a
        // REGULAR workspace package that fails to probe is a bug and still
        // hard-fails.
        // Issue 2972 -- ONE decision per component, which the configure
        // stamp's freshness check asks too (`plan_component`).
        let seeding = seeding_of(&seed_models, decl);
        // GitHub #7683 -- every variant current and only `<component>.json`
        // missing or stale: it is composed from them, no probe runs.
        if seeding.is_split()
            && !component_fresh(decl, nano_ros, &seeding)
            && probe_units(decl, nano_ros, &seeding)
                .iter()
                .all(ProbeUnit::fresh)
            && probe_blocker(&decl.package_root, Some(&host)).is_none()
            && let Ok(note) = compose_split_top(decl, nano_ros, &seeding)
        {
            report.notes.extend(note);
        }
        let plan = plan_component(
            decl,
            nano_ros,
            &host,
            &probe_root,
            tables_needed.as_deref(),
            &seeding,
        );
        if let ComponentPlan::Unsupported(why) = &plan {
            // Issue 0286 — the probe cannot produce a runnable binary for this
            // component (or cannot take its declaration). Degrade to the
            // sidecar-less bake (SystemModel bound) instead of failing the
            // whole build, which is what used to take the nuttx fixture lane
            // — and therefore `just ci` — down.
            report.unsupported.push(format!(
                "{}::{} ({why})",
                decl.config.package, decl.config.component
            ));
            continue;
        }
        if decl.config.language != ComponentLanguage::Rust
            && let Some(why) = &host_missing
        {
            report.failed.push(ProbeFailure {
                node: format!("{}::{}", decl.config.package, decl.config.component),
                first_error: format!("this host cannot build it: {why}"),
                log: None,
                launch_variant: false,
            });
            continue;
        }
        if decl.config.language != ComponentLanguage::Rust {
            // phase-313 — C/C++ probes are COLLECTED here and run as one
            // batch below, so the workspace builds the runtime (and the ~1.2 GB
            // of nested sizes-probe cargo builds) once rather than once per
            // component.
            match plan {
                // issue 0641 — a C/C++ probe that FAILED at this exact source is
                // not re-attempted until something changes. The Rust branch
                // below has had this since #0288; the batch path never did, so
                // an unprobeable component paid a full CMake configure + build
                // on EVERY sync, for ever. Measured on
                // `examples/workspaces/features`, whose probe project fails to
                // configure: 17 components, 1.2 s of cmake per sync, no
                // possible progress. `nros sync` is run 22 times by
                // `regenerate-bindings.sh` at the head of every fixture build.
                ComponentPlan::CppKnownFailure(known) => {
                    let (opts, unit) = *known;
                    // issue 1469 — carry the RECORDED CAUSE up, not just the
                    // fact of the skip. "probe failed at this source last sync;
                    // unchanged" named the node and nothing else, and because
                    // the skip never re-attempts, the error it stands for is
                    // reachable from no later sync at all. The marker holds the
                    // first error line; say it here, and where the whole file
                    // is, so the next reader starts at the cause.
                    // Issue 2608 — a recorded failure is a failure.
                    let why = recorded_unprobeable_reason(&opts.output_path).unwrap_or_else(|| {
                        "probe failed at this source on an earlier sync".to_string()
                    });
                    let node = format!("{}::{}", decl.config.package, decl.config.component);
                    // Issue 3030 -- a component the host probe cannot serve
                    // stays a degrade on every later sync, as on the first.
                    if why
                        .starts_with(crate::orchestration::metadata_probe_cmake::UNPROBEABLE_PREFIX)
                    {
                        report.degraded.push(format!(
                            "{} ({why}; recorded on an earlier sync, the source is unchanged)",
                            unit.label(&node)
                        ));
                    } else {
                        report.failed.push(ProbeFailure::of_unit(
                            &node,
                            &format!(
                                "{why} (recorded on an earlier sync; the source is unchanged)"
                            ),
                            Some(unprobeable_marker(&opts.output_path)),
                            &unit,
                        ));
                    }
                    if verbose {
                        println!(
                            "sync: metadata {}::{} — skipped; recorded failure in {}",
                            decl.config.package,
                            decl.config.component,
                            unprobeable_marker(&opts.output_path).display()
                        );
                    }
                }
                ComponentPlan::CppProbe(stale) => {
                    if seeding.is_split() {
                        cpp_split.insert(
                            (decl.config.package.clone(), decl.config.component.clone()),
                            (decl, seeding.clone()),
                        );
                    }
                    for (opts, unit) in stale {
                        cpp_units.insert(
                            (
                                opts.package.clone(),
                                opts.component.clone(),
                                opts.variant.clone(),
                            ),
                            unit,
                        );
                        cpp_members.push(opts.clone());
                        cpp_batch.push(opts);
                    }
                }
                // Already current — no probe needed, but still a MEMBER of the
                // probe project (issue 2238): its configure writes the
                // aggregate every member's row must stay in.
                ComponentPlan::CppFresh => {
                    if let Some(unit) = probe_units(decl, nano_ros, &seeding).first()
                        && let Ok(opts) = cpp_probe_member(decl, nano_ros, &probe_root, unit)
                    {
                        cpp_members.push(opts);
                    }
                    report.fresh.push(decl.source_metadata_path())
                }
                // The Rust plans and `Unsupported` (handled above) never reach
                // a C/C++ component.
                _ => {}
            }
            continue;
        }
        let sidecar = decl.source_metadata_path();
        // phase-566 W4 -- the Rust probe is seeded by the C/C++ rule (D1/D2).
        let node = format!("{}::{}", decl.config.package, decl.config.component);
        let units = match plan {
            ComponentPlan::RustFresh => {
                for u in probe_units(decl, nano_ros, &seeding) {
                    clear_unprobeable(&u.sidecar);
                }
                report.fresh.push(sidecar);
                continue;
            }
            // #0288 negative cache — a deploy-bound example whose probe failed
            // at THIS source last sync is not re-attempted (a full failing
            // build) until its sources change and the digest differs.
            ComponentPlan::RustKnownFailure(unit) => {
                // issue 1469, same class as the C/C++ branch above: the skip is
                // absorbing, so the marker's recorded cause is the only place the
                // reason survives.
                let why = match recorded_unprobeable_reason(&unit.sidecar) {
                    Some(line) => format!("; last error: {line}"),
                    None => String::new(),
                };
                report.degraded.push(format!(
                    "{} (deploy-bound: probe failed at this source last sync; unchanged{why})",
                    unit.label(&node)
                ));
                if verbose {
                    println!(
                        "sync: metadata {}::{} — skipped; recorded failure in {}",
                        decl.config.package,
                        decl.config.component,
                        unprobeable_marker(&unit.sidecar).display()
                    );
                }
                continue;
            }
            ComponentPlan::RustProbe(units) => units,
            // The C/C++ plans continued above.
            _ => continue,
        };
        // `RustProbe` is planned only with a nano-ros path.
        let Some(nano_ros) = nano_ros else {
            continue;
        };
        let mut all_ok = true;
        for unit in &units {
            let key = unit.key.clone();
            let opts = build_options(decl, nano_ros, &probe_root, unit);
            // GitHub #7127 -- a probe already run against these exact inputs, in
            // any workspace of this checkout, is this probe's answer.
            let kept = key
                .as_deref()
                .and_then(|k| probe_result_key(k, decl, &opts))
                .and_then(|k| Some((probe_result_path(nano_ros, &k)?, k)));
            let cached = kept
                .as_ref()
                .and_then(|(path, k)| reuse_probe_result(path, k, &unit.sidecar));
            if verbose {
                println!(
                    "sync: metadata {} — sources changed, {}",
                    unit.label(&node),
                    if cached.is_some() {
                        "reusing the probe result for these inputs"
                    } else {
                        "rebuilding"
                    }
                );
            }
            // Issue 2827 -- staged, so the stamp below is what puts it in place.
            let built = match cached {
                Some(staged) => Ok(staged),
                None => crate::orchestration::metadata_build::build_metadata_staged(&opts).inspect(
                    |staged| {
                        if let Some((path, k)) = kept.as_ref() {
                            keep_probe_result(path, k, staged);
                        }
                    },
                ),
            };
            match built {
                Ok(_staged) => {
                    clear_unprobeable(&unit.sidecar);
                    stamp_probe(
                        &unit.sidecar,
                        key.as_deref().unwrap_or(UNKEYED),
                        unit.record.clone(),
                    )?;
                    report.rebuilt.push(unit.sidecar.clone());
                }
                // #0288 — a deploy-bound standalone example degrades best-effort:
                // record the failure (negative cache) and fall back to the
                // SystemModel bound, exactly as before the flip, instead of failing
                // the whole sync. A REGULAR workspace package that fails to probe is
                // a real bug and still hard-fails.
                //
                // Issue 1817 — so is a deploy-bound package whose OWN manifest does
                // not resolve: that fails on every target, not just the host, so
                // the degrade would only move the error from `nros sync` (which
                // printed `done.` and exited 0) to the build. No marker either: a
                // resolution failure costs no compile to re-check.
                Err(why) if decl.deploy_bound => {
                    all_ok = false;
                    if let Some(cause) =
                        crate::orchestration::metadata_build::component_resolution_error(&opts)
                    {
                        eyre::bail!(
                            // issue 1817.
                            "{}::{}: cargo cannot resolve {}:\n{cause}\n\n\
                             This fails the image's own build too, so sync stops here rather \
                             than fall back to the SystemModel bound.",
                            decl.config.package,
                            decl.config.component,
                            decl.package_root.join("Cargo.toml").display()
                        );
                    }
                    let text = format!("{why:#}");
                    // Issue 3128 -- recorded against the runtime too, like C/C++.
                    if let Some(k) = key.as_deref().and_then(|k| negative_key(k, Some(nano_ros))) {
                        // A cargo probe path-depends on `nano_ros` itself, so that
                        // IS the compile root.
                        mark_unprobeable_with_reason(
                            &unit.sidecar,
                            &k,
                            Some(nano_ros),
                            Some(&text),
                        );
                    }
                    report.degraded.push(format!(
                        "{} (deploy-bound probe failed: {text})",
                        unit.label(&node)
                    ));
                    break;
                }
                // GitHub #7683 D6 -- a launch variant's failure names the
                // variant and the instances it serves.
                Err(why) => {
                    return Err(why).wrap_err_with(|| {
                        format!(
                            "refresh source metadata for `{}`{}",
                            decl.config.package,
                            if unit.split {
                                format!(": the probe of {} failed", unit.label(&node))
                            } else {
                                String::new()
                            }
                        )
                    });
                }
            }
        }
        if all_ok && seeding.is_split() {
            report
                .notes
                .extend(compose_split_top(decl, Some(nano_ros), &seeding)?);
            report.rebuilt.push(sidecar);
        }
    }

    // phase-313 — one project, one configure, one runtime build; the BUILD is
    // still per target so an uncompilable component costs only its own sidecar.
    if !cpp_batch.is_empty() {
        let dir = crate::orchestration::metadata_probe_cmake::probe_dir_for_workspace(&probe_root);
        if verbose {
            println!(
                "sync: metadata — probing {} C/C++ component(s) in one project",
                cpp_batch.len()
            );
        }
        // Issue 1593 — what the probe build dir ACTUALLY compiled, read back
        // from its cache after the run: the marker records it, so a marker
        // whose compile was another tree reads as stale, never as authority.
        let compile_root =
            || crate::orchestration::metadata_probe_cmake::cached_probe_root(&dir.join("build"));
        let rmws = workspace_image_rmws(&workspace);
        let rmw =
            crate::orchestration::metadata_probe_cmake::probe_rmw(rmws.iter().map(String::as_str));
        let sysroots = nano_ros
            .map(|nr| workspace_image_sysroots(&workspace, nr))
            .unwrap_or_default();
        // GitHub #7683 -- the split components one of whose variants failed:
        // their `<component>.json` is not recomposed.
        let mut split_failed: std::collections::BTreeSet<(String, String)> =
            std::collections::BTreeSet::new();
        match crate::orchestration::metadata_probe_cmake::run_probes(
            &dir,
            &cpp_members,
            &cpp_batch,
            rmw,
            &sysroots,
        ) {
            Ok(outcomes) => {
                // Matched by name, not zipped: a component dropped to let the
                // rest configure is reported AFTER the ones that ran (phase-367
                // W4), so the outcome order is not the batch order.
                for o in &outcomes {
                    let id = (o.package.clone(), o.component.clone(), o.variant.clone());
                    let Some(unit) = cpp_units.get(&id) else {
                        continue;
                    };
                    let node = format!("{}::{}", o.package, o.component);
                    // Issue 2640 -- the key the probe ran under, seeds included.
                    let key = unit.key.clone();
                    let output = unit.sidecar.clone();
                    if o.result.is_err() {
                        split_failed.insert((o.package.clone(), o.component.clone()));
                    }
                    match &o.result {
                        Ok(()) => {
                            // Stamp only on success; a failed probe leaves the
                            // previous sidecar (or none) untouched.
                            // Issue 2689 -- NOT `let _ =`. The stamp's parse
                            // is the schema gate on what the probe wrote; a
                            // swallowed failure left the sidecar unstamped, so
                            // it read as stale on every configure and nothing
                            // said why. Fail like the Rust road above does.
                            stamp_probe(
                                &output,
                                key.as_deref().unwrap_or(UNKEYED),
                                unit.record.clone(),
                            )
                            .wrap_err_with(|| {
                                format!(
                                    "stamp the C/C++ probe sidecar for `{}`",
                                    unit.label(&node)
                                )
                            })?;
                            if !o.without.is_empty() {
                                report.notes.push(probed_without_note(&node, &o.without));
                            }
                            report.rebuilt.push(output.clone());
                        }
                        // Issue 3030 -- the host probe cannot serve this
                        // component by design. Recorded, so the next sync at
                        // this source skips it, and reported as a degrade.
                        Err(why)
                            if why
                                .downcast_ref::<crate::orchestration::metadata_probe_cmake::Unprobeable>()
                                .is_some() =>
                        {
                            let _ = std::fs::remove_file(probe_staging_path(&output));
                            let text = format!("{why}");
                            mark_unprobeable_now(
                                &output,
                                key.as_deref(),
                                nano_ros,
                                compile_root().as_deref(),
                                &text,
                            );
                            report.degraded.push(format!("{} ({text})", unit.label(&node)));
                        }
                        Err(why) => {
                            // Issue 2827 -- a failed probe's partial output is
                            // nobody's: its staging file goes.
                            let _ = std::fs::remove_file(probe_staging_path(&output));
                            let text = format!("{why:#}");
                            // Issue 3128 -- recorded against the runtime too.
                            let negative = key.as_deref().and_then(|k| negative_key(k, nano_ros));
                            mark_unprobeable_now(
                                &output,
                                negative.as_deref(),
                                nano_ros,
                                compile_root().as_deref(),
                                &text,
                            );
                            report.failed.push(ProbeFailure::of_unit(
                                &node,
                                &text,
                                Some(unprobeable_marker(&output)),
                                unit,
                            ));
                        }
                    }
                }
                // GitHub #7683 -- `<component>.json` of each split component
                // whose probed variants all succeeded.
                for (k, (decl, seeding)) in &cpp_split {
                    if split_failed.contains(k) {
                        continue;
                    }
                    if probe_units(decl, nano_ros, seeding)
                        .iter()
                        .all(ProbeUnit::fresh)
                    {
                        report
                            .notes
                            .extend(compose_split_top(decl, nano_ros, seeding)?);
                        report.rebuilt.push(decl.source_metadata_path());
                    }
                }
            }
            // Issue 1593 — the build dir compiles another tree. That says
            // nothing about any component, so NO marker: report it, naming
            // both roots, and let the next sync try again.
            Err(why)
                if why
                    .downcast_ref::<crate::orchestration::metadata_probe_cmake::ProbeRootMismatch>()
                    .is_some() =>
            {
                for opts in &cpp_batch {
                    report
                        .failed
                        .push(ProbeFailure::new(opts.who(), &format!("{why}"), None));
                }
            }
            // A configure failure is the whole project, not one component, and
            // nothing a component's inputs key can fix: it was a compiler the
            // probe inherited, a missing tool, a broken cache. A marker keyed
            // on the components' sources outlived exactly such a fix and kept
            // every C/C++ component of five workspaces on DEFAULT sizes with
            // one quiet line each. So no marker, and a warning that says the
            // sizes are defaults until the probe configures.
            Err(why) => {
                // Issue 2608 -- every batched component's probe failed, so each
                // is a FAILURE. Still no marker (above): the next sync retries.
                let text = format!(
                    "probe project configure failed (nothing recorded; the next sync \
                     tries again): {why:#}"
                );
                for opts in &cpp_batch {
                    report
                        .failed
                        .push(ProbeFailure::new(opts.who(), &text, None));
                }
            }
        }
    }
    Ok(report)
}

/// phase-313 — build the probe options for one C/C++ component, or explain why
/// it cannot be probed.
///
/// `Ok(None)` = the sidecar is already current. `Err` = this component only;
/// the caller records it in the unsupported ledger and the bake falls back to
/// the SystemModel bound, which is what these components get today.
/// GitHub #7683 -- `Some` holds one probe per STALE launch variant (or the
/// one probe of a component with one variant, or none).
#[allow(clippy::type_complexity)]
fn cpp_probe_options(
    decl: &ComponentDeclaration,
    nano_ros: Option<&Path>,
    probe_root: &Path,
    seeding: &Seeding,
    tables_needed: Option<&[String]>,
) -> Result<
    Option<
        Vec<(
            crate::orchestration::metadata_probe_cmake::CmakeProbeOptions,
            ProbeUnit,
        )>,
    >,
    String,
> {
    let units = probe_units(decl, nano_ros, seeding);
    // The declaration's refusals first, as before the split (issue 2238).
    let first = cpp_probe_member(decl, nano_ros, probe_root, &units[0])?;
    // Issue 1578 — the same key as the Rust branch; `nano_ros` is known
    // present here (`cpp_probe_member` refused otherwise), so a `None` means
    // only that the closure list is missing, which is never fresh.
    // Issue 2640 -- and the launch values it is seeded with.
    let build_present = probe_build_present(probe_root, tables_needed);
    if component_fresh(decl, nano_ros, seeding) && build_present {
        return Ok(None);
    }
    let mut out = vec![(first, units[0].clone())];
    for u in &units[1..] {
        out.push((cpp_probe_member(decl, nano_ros, probe_root, u)?, u.clone()));
    }
    // Only the stale variants re-probe; with the probe build absent, every
    // one does (its outputs are the build's too, issue 2435).
    if build_present && out.iter().any(|(_, u)| u.fresh()) {
        out.retain(|(_, u)| !u.fresh());
    }
    Ok(Some(out))
}

/// Issue 2435 -- the probe's OUTPUTS are two: the sidecar beside the package
/// (`metadata/<component>.json`, in the source tree) and the probe project's
/// build, whose `nros-codegen/` holds the bound tables the message-bound seeds
/// read. A sidecar keyed on its inputs survives `rm -rf build`; the tables do
/// not. Judging freshness by the sidecar alone left a clean build dir with no
/// tables, so no message-bound seed was written on any C/C++ west road and the
/// promise check refused. The probe build is one per workspace, so its
/// absence makes every C/C++ component stale; its CMake cache marks a project
/// that was configured here.
///
/// Issue 2721 -- and its OUTPUTS, not a proxy for them. The CMake cache said
/// only that a configure had started here: a probe whose build failed, or
/// whose `nros-codegen/` was removed, left the cache behind, so the refresh
/// called every committed sidecar current, never re-ran the probe, and every
/// C/C++ west seed then found no bound table (measured: a forced configure
/// of `examples/workspaces/cpp` with the tables removed stayed without them
/// and refused 20 seeds). So the build must hold what the readers read: the
/// probe aggregate `nros-metadata.json`, and a bound table for every package
/// in the members' interface closure (`tables_needed`, the closure the seed
/// asks for). `None` -- the closure could not be resolved -- is never
/// present: the probe re-runs rather than trusting a smaller check.
fn probe_build_present(probe_root: &Path, tables_needed: Option<&[String]>) -> bool {
    let dir = crate::orchestration::metadata_probe_cmake::probe_dir_for_workspace(probe_root);
    let build = dir.join("build");
    let Some(needed) = tables_needed else {
        return false;
    };
    let codegen = build.join("nros-codegen");
    build.join("CMakeCache.txt").is_file()
        && crate::orchestration::metadata_probe_cmake::probe_args_current(&dir)
        && build.join("nros-metadata.json").is_file()
        && needed.iter().all(|pkg| {
            ["c", "cpp"].iter().any(|lang| {
                codegen
                    .join(format!("nano_ros_{lang}"))
                    .join(pkg)
                    .join(rosidl_codegen::INVENTORY_JSON_NAME)
                    .is_file()
            })
        })
}

/// Issue 2721 -- the interface packages the probe must hold a bound table for:
/// the closure over the workspace's C/C++ components and the workspace packages
/// they reach, by the seed's own functions. `None` when it cannot be resolved.
fn probe_tables_needed(
    ws_root: &Path,
    declarations: &[ComponentDeclaration],
) -> Option<Vec<String>> {
    let members: Vec<(&str, &Path)> = declarations
        .iter()
        .filter(|d| d.config.language != ComponentLanguage::Rust)
        .map(|d| (d.config.package.as_str(), d.package_root.as_path()))
        .collect();
    crate::orchestration::metadata_probe_cmake::tables_needed(ws_root, &members)
}

/// Issue 2238 -- the probe options of a C/C++ component whatever its
/// freshness: a fresh one is still a member of the probe project.
fn cpp_probe_member(
    decl: &ComponentDeclaration,
    nano_ros: Option<&Path>,
    probe_root: &Path,
    unit: &ProbeUnit,
) -> Result<crate::orchestration::metadata_probe_cmake::CmakeProbeOptions, String> {
    // Issue 2280 -- a package whose CMakeLists.txt calls
    // `find_package(Zephyr)` is a west application, and the probe adds it to a
    // HOST CMake project, where Zephyr's boilerplate refuses with "BOARD is not
    // being defined" (or, without ZEPHYR_BASE, cannot find Zephyr at all). That
    // failure printed a CMake error into every first `nros configure` of such a
    // leaf, poisoned the configure of every other component in the batch, and
    // ended in the same `unprobeable` answer this returns without running
    // cmake. RFC-0120 names the census, not the probe, as what sizes it.
    if crate::builder::west_app::cmakelists_finds_zephyr(&decl.package_root) {
        return Err(
            "a west application (its CMakeLists.txt calls find_package(Zephyr)), which a host \
             CMake probe cannot configure; such a leaf is sized from its census or its \
             declared entities instead"
                .into(),
        );
    }
    let Some(nano_ros) = nano_ros else {
        return Err("no nano-ros path".into());
    };
    let Some(class) = decl.class.clone() else {
        return Err("no declared CLASS — nothing to construct".into());
    };
    // GitHub #7189 -- a FACTORY registration names no header and needs none.
    let header = if decl.factory {
        String::new()
    } else {
        let Some(header) = decl.probe_header() else {
            return Err("no declared HEADER and none derivable from CLASS".into());
        };
        header
    };
    let Some(library_target) = decl.library_target.clone() else {
        return Err("no CMake library target to link".into());
    };
    let sidecar = unit.sidecar.clone();
    // Issue 2680 -- the workspace packages the probe adds before this one. A
    // cycle, or a dependency the host probe cannot configure, refuses the
    // component, naming why.
    let deps = crate::orchestration::probe_deps::workspace_deps(&decl.package_root)?;

    // Issue 1528 — the C-vs-C++ decision, with NO wildcard.
    //
    // This read `C => "c", _ => "cpp"`. It was CORRECT, and only because of a
    // predicate in another function: the one call site above is inside
    // `if decl.config.language != ComponentLanguage::Rust`, so `Rust` never
    // arrived (measured: 79 Rust declarations in the tree, 0 of them here).
    // But the guard and this decision are one fact spelled in two places, and
    // a wildcard is exactly the construct that keeps the compiler from
    // relating them — a fourth `Language` variant passes the `!= Rust` guard
    // and would have been called C++ here in silence. Issue 1062 is what that
    // lands as: an undefined reference against the other ABI seam, two layers
    // down in generated code, surfacing as one `no producer for <pkg>::<comp>`
    // line. So `Rust` is REFUSED rather than absorbed; the caller records the
    // reason in `RefreshReport::unsupported` and `nros sync` prints it, which
    // is the "a probe outcome carries its cause" property issue 1469 landed.
    //
    // The match itself lives in `metadata_probe_cmake::probe_language`, the
    // module that knows what the probe can serve; the emitter asks the same
    // function, so the refusal has one spelling (phase-469).
    let language = crate::orchestration::metadata_probe_cmake::probe_language(decl.config.language)
        .map_err(|why| {
            format!(
                "{why} — reaching the probe is a routing bug, since the caller's \
                     `language != Rust` guard should have sent it to `build_metadata`"
            )
        })?;
    Ok(
        crate::orchestration::metadata_probe_cmake::CmakeProbeOptions {
            package: decl.config.package.clone(),
            component: decl.config.component.clone(),
            executable: decl
                .config
                .linkage
                .resolved_executable(&decl.config.component),
            class,
            header,
            factory: decl.factory,
            language,
            shape: decl.probe_shape().to_string(),
            library_target,
            package_dir: decl.package_root.clone(),
            nano_ros_workspace: nano_ros.to_path_buf(),
            output_path: sidecar,
            probe_dir: probe_root.to_path_buf(),
            deps,
            seeds: unit.seeds(),
            variant: unit.split_id(),
        },
    )
}

/// Every image's resolved RMW across the workspace's `system.toml` files (a
/// file with no `[image.*]` contributes its system default). A file that does
/// not parse contributes nothing here; the build reports it where it is read.
/// Issue 3030 -- the note for a component probed with host stubs in place of
/// its device libraries.
fn probed_without_note(node: &str, libs: &[String]) -> String {
    format!(
        "metadata {node}: probed without its device libraries: {}",
        libs.join(", ")
    )
}

/// Issue 3030 -- the device sysroots the workspace's images locate (RFC-0144
/// D3), for the probe to read a node's device libraries from. An image whose
/// board or sysroot does not resolve adds none: its own build says why.
fn workspace_image_sysroots(workspace: &Workspace, nano_ros: &Path) -> Vec<PathBuf> {
    use crate::orchestration::cargo_metadata_schema::SystemToml;
    let mut out: Vec<PathBuf> = Vec::new();
    let Ok(catalog) = crate::orchestration::board_descriptor::BoardCatalog::load(nano_ros) else {
        return out;
    };
    for path in workspace
        .packages
        .iter()
        .filter_map(|p| p.system_toml.as_ref())
    {
        let Some(sys) = nros_system_include::read_to_string(path)
            .ok()
            .and_then(|raw| toml::from_str::<SystemToml>(&raw).ok())
        else {
            continue;
        };
        let Some(project) = path.parent() else {
            continue;
        };
        for (id, image) in &sys.image {
            let Ok(d) = crate::orchestration::image::resolve_image_board(&catalog, id, image)
            else {
                continue;
            };
            if let Ok(Some(s)) =
                crate::cmd::link_check::dynamic_sysroot(d, image.link, nano_ros, project)
                && !out.contains(&s.path)
            {
                out.push(s.path);
            }
        }
    }
    out
}

fn workspace_image_rmws(workspace: &Workspace) -> Vec<String> {
    use crate::orchestration::cargo_metadata_schema::SystemToml;
    let mut out = Vec::new();
    for path in workspace
        .packages
        .iter()
        .filter_map(|p| p.system_toml.as_ref())
    {
        let Some(sys) = nros_system_include::read_to_string(path)
            .ok()
            .and_then(|raw| toml::from_str::<SystemToml>(&raw).ok())
        else {
            continue;
        };
        if sys.image.is_empty() {
            out.push(sys.resolved_rmw(None, None));
        }
        for id in sys.image.keys() {
            out.push(sys.resolved_rmw(Some(id), None));
        }
    }
    out
}

fn build_options(
    decl: &ComponentDeclaration,
    nano_ros: &Path,
    probe_root: &Path,
    unit: &ProbeUnit,
) -> MetadataBuildOptions {
    let id = decl.config.component.clone();
    let name = id.rsplit("::").next().unwrap_or(&id).to_string();
    // GitHub #7683 -- one harness per launch variant, over the one shared
    // target dir, so the component's own crate builds once.
    let harness = match unit.split_id() {
        Some(v) => format!("{}__v{v}", id.replace("::", "__")),
        None => id.replace("::", "__"),
    };
    MetadataBuildOptions {
        component_id: id.clone(),
        class: decl.class.clone(),
        crate_name: decl.crate_name.clone(),
        package: decl.config.package.clone(),
        executable: Some(decl.config.linkage.resolved_executable(&name)),
        exported_symbol: Some(decl.config.linkage.resolved_exported_symbol(&name)),
        component: name,
        component_dir: decl.package_root.clone(),
        nano_ros_workspace: nano_ros.to_path_buf(),
        output_path: unit.sidecar.clone(),
        harness_dir: probe_root.join("metadata-probe").join(harness),
        // phase-566 W4 -- the values D2 chose, the C/C++ probe's own.
        seeds: unit.seeds(),
    }
}

/// Issue 1594 — the workspace's CURRENT probe sidecars, as one inventory, for a
/// consumer that joins their per-endpoint observations onto a model-road row.
///
/// Only FRESH sidecars count — the key [`refresh_stale_sidecars`] itself trusts
/// ([`probe_inputs_key`]). A stale one describes source that may since have
/// moved to another subscription entry point, and an `in_place: true` read off
/// it would price that endpoint at no receive region (issue 1578 measured a
/// stale `in_place` being reused). A stale, missing or unreadable sidecar is
/// SKIPPED with a note, which leaves its rows unobserved: the refusal, never
/// the under-size.
///
/// Two sidecars naming one component are both dropped: the join keys rows by
/// component, so either would be attributed to the other's endpoints.
///
/// Returns the inventory, the sidecar paths it CONSULTED (configure-time inputs —
/// issue 1018; stale ones included, issue 2361), and one note per skip.
pub fn fresh_probe_inventory(
    ws_root: &Path,
    nano_ros: Option<&Path>,
) -> Result<(
    crate::entity_inventory::EntityInventory,
    Vec<PathBuf>,
    Vec<String>,
)> {
    fresh_probe_inventory_for(ws_root, nano_ros, None)
}

/// GitHub #7683 (design D4) -- [`fresh_probe_inventory`] for the image `model`
/// resolves: a component with several launch variants is read from the
/// variant its instances in `model` resolve to ([`probe_rows_and_stale_for`]).
#[allow(clippy::type_complexity)]
pub fn fresh_probe_inventory_for(
    ws_root: &Path,
    nano_ros: Option<&Path>,
    model: Option<&ros_launch_manifest_model::SystemModel>,
) -> Result<(
    crate::entity_inventory::EntityInventory,
    Vec<PathBuf>,
    Vec<String>,
)> {
    use crate::entity_inventory::EntityInventory;

    let (rows, read, mut notes, _) = probe_rows_and_stale_for(ws_root, nano_ros, model)?;
    let mut inv = EntityInventory::new("source-metadata");
    for row in &rows {
        if rows
            .iter()
            .filter(|r| r.entities.component == row.entities.component)
            .count()
            > 1
        {
            notes.push(format!(
                "component `{}` has more than one probe sidecar in this workspace, so neither's \
                 observations are attributed",
                row.entities.component
            ));
            continue;
        }
        inv.insert(row.entities.clone());
    }
    notes.dedup();
    Ok((inv, read, notes))
}

/// Issue 1694 -- compose a model-road inventory with what the CODE of every
/// launched node was recorded to create, so a contract can refine the counts
/// of the endpoints it names and never shrink one below the code's.
///
/// `contract` is [`crate::entity_inventory::EntityInventory::from_model`]'s
/// answer for `model`. The result is
/// `recorded_for_launch(model, sidecars).merged_per_kind_max(contract)` --
/// the declaration on the left and the contract on the right, the direction
/// and the function the cmake road composes `nros-metadata.json` with -- so
/// every road that feeds a count from a contract applies ONE rule.
///
/// Never fatal: a workspace that does not discover leaves every launched node
/// `Absent`, which lets a contract that describes the node stand and refuses a
/// derivation for one it does not (the crate defaults, never a zero).
///
/// Returns the composed inventory, the sidecars READ (configure inputs, issue
/// 1018), and notes for the caller to print.
pub fn floor_by_recorded(
    ws_root: &Path,
    model: &ros_launch_manifest_model::SystemModel,
    contract: &crate::entity_inventory::EntityInventory,
    // Issue 2734 -- and the stale sidecars it skipped, for the verdict.
) -> (
    crate::entity_inventory::EntityInventory,
    Vec<PathBuf>,
    Vec<String>,
    Vec<StaleSidecar>,
) {
    let nano_ros = crate::orchestration::nano_ros_root::resolve(None, ws_root);
    let (rows, read, mut notes, stale) =
        match probe_rows_and_stale_for(ws_root, nano_ros.as_deref(), Some(model)) {
            Ok(v) => v,
            Err(e) => (
                Vec::new(),
                Vec::new(),
                vec![format!(
                    "no probe sidecar read ({e}); every launched node the contract does not \
                     describe refuses the derivation"
                )],
                Vec::new(),
            ),
        };
    let recorded = crate::entity_inventory::EntityInventory::recorded_for_launch(model, &rows);
    notes.dedup();
    (recorded.merged_per_kind_max(contract), read, notes, stale)
}

/// Issue 1694 -- THE contract inventory every model road composes: what
/// [`crate::entity_inventory::EntityInventory::from_model`] makes of `model`,
/// floored by [`floor_by_recorded`] when the road knows its workspace.
///
/// With no contract authored (`from_model` is `None`), the image's FRESH probe
/// sidecars stand as its declaration when they describe every launched node
/// ([`probe_inventory`], phase-517 W5); otherwise `None`, so the "no contract,
/// no change" control every caller guards on holds for every image the probe
/// does not fully describe. `who` prefixes the notes this prints.
///
/// `Err` when a package the model launches has a STALE probe sidecar: its code
/// was described and the description could not be read, so the counts are
/// declared and not derived. Each caller reports it under
/// `NROS_PROBE_FAILURE`, never as "nothing declared" (issue 2734).
pub fn contract_inventory(
    source: impl Into<String>,
    model: &nros_orchestration_ir::overlay::LoadedModel,
    workspace: Option<&Path>,
    who: &str,
) -> std::result::Result<Option<crate::entity_inventory::EntityInventory>, String> {
    let source = source.into();
    // Issue 2076 -- a `[[bridge]]`'s runtime-created rows, expanded HERE so
    // every consumer of this composition (knobs, descriptor rows, fragments)
    // reads them, not only the derivation; from the runtime's own config when
    // the workspace has it.
    let runtime = workspace.and_then(|ws| bridge_runtime_for(model, &source, ws, who));
    let Some(contract) =
        crate::entity_inventory::EntityInventory::from_model(source.clone(), model)
    else {
        let Some(ws) = workspace else {
            return Ok(None);
        };
        let nano_ros = crate::orchestration::nano_ros_root::resolve(None, ws);
        let (inv, _read, notes, stale) =
            probe_inventory_with(source, ws, nano_ros.as_deref(), model);
        for n in notes {
            eprintln!("{who}: {n}");
        }
        if inv.is_none()
            && let Some(why) = stale_launched_reason(model, &stale)
        {
            return Err(why);
        }
        return Ok(inv.map(|i| i.with_bridge_rows(runtime.as_ref())));
    };
    let Some(ws) = workspace else {
        return Ok(Some(contract.with_bridge_rows(None)));
    };
    let (floored, _read, notes, stale) = floor_by_recorded(ws, model, &contract);
    for n in notes {
        eprintln!("{who}: {n}");
    }
    // A stale floor is a missing floor: the contract alone may under-count
    // what the code creates (issue 1694's reason for the floor).
    if let Some(why) = stale_launched_reason(model, &stale) {
        return Err(why);
    }
    Ok(Some(floored.with_bridge_rows(runtime.as_ref())))
}

/// [`contract_inventory`] for a composer that keeps going without a
/// derivation: a stale launched sidecar is reported under
/// `NROS_PROBE_FAILURE` (a warning, or under `refuse` an error), and with no
/// refusal the image is composed as if the model described no wiring.
// Issue 2734.
pub fn contract_inventory_reported(
    source: impl Into<String>,
    model: &nros_orchestration_ir::overlay::LoadedModel,
    workspace: Option<&Path>,
    who: &str,
) -> Result<Option<crate::entity_inventory::EntityInventory>> {
    let source = source.into();
    match contract_inventory(source.clone(), model, workspace, who) {
        Ok(inv) => Ok(inv),
        Err(why) => {
            crate::resolve::report_not_derived(
                "entity counts not derived",
                &source,
                &crate::resolve::NotDerived::Failed(why),
            )?;
            Ok(None)
        }
    }
}

/// Issue 2076 -- the bringup's generated `nros-bridge.toml` (`nros sync`'s
/// `generate_bridge_configs`), for a model whose overlay declares a bridge.
///
/// The bringup is the directory the model was resolved into
/// (`build/nros/models/<bringup>/`), found among the workspace's packages. A
/// model with no bridge reads nothing. A file that is missing or does not
/// parse is `None` with a note, which leaves a forward-all bridge unresolved
/// and the derivation refused.
fn bridge_runtime_for(
    model: &nros_orchestration_ir::overlay::LoadedModel,
    source: &str,
    ws: &Path,
    who: &str,
) -> Option<crate::entity_inventory::BridgeRuntime> {
    if model.overlay.bridges.is_empty() {
        return None;
    }
    let bringup = Path::new(source)
        .parent()?
        .file_name()?
        .to_str()?
        .to_string();
    let workspace = Workspace::discover(ws).ok()?;
    let pkg = workspace
        .packages
        .iter()
        .find(|p| p.name == bringup && p.system_toml.is_some())?;
    let path = pkg.root.join("nros-bridge.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "{who}: {}: {e}; the bridge's rows are not read",
                path.display()
            );
            return None;
        }
    };
    match crate::entity_inventory::BridgeRuntime::parse(&text) {
        Ok(rt) => Some(rt),
        Err(e) => {
            eprintln!(
                "{who}: {}: {e}; the bridge's rows are not read",
                path.display()
            );
            None
        }
    }
}

/// phase-517 W5 (RFC-0100 amendment of 2026-10-25, accepted 2026-10-26) --
/// the declaration of a model-road image that authored NO contract, read from
/// what the probe recorded its launched nodes' code creating.
///
/// The probe RUNS each component's constructor against the recording backend
/// and counts what it registers -- the statement [`floor_by_recorded`] already
/// floors a contract with (issue 1694). With no contract it is the only
/// statement there is, so it stands, as [`Declaration::Stated`] rows whose
/// provenance is [`StatedBy::Probe`] (descriptor `basis = "probe"`).
///
/// ALL OR NOTHING. `Some` only when every node the launch tree starts has
/// exactly one FRESH sidecar (the [`fresh_probe_rows`] rule
/// [`refresh_stale_sidecars`] and issue 1594's join trust). A stale, missing
/// or unreadable sidecar for any one of them answers `None` -- the image then
/// refuses exactly as it did before this existed, and keeps its configured
/// pool knobs. A partial answer would turn "no contract, no change" into a
/// descriptor whose rows describe some of the image.
///
/// What the probe cannot see is an entity created AFTER construction (a
/// publisher opened in a callback); such a component needs a contract row,
/// which then wins through [`contract_inventory`]'s other arm.
///
/// [`Declaration::Stated`]: crate::entity_inventory::Declaration::Stated
/// [`StatedBy::Probe`]: crate::entity_inventory::StatedBy::Probe
pub fn probe_inventory(
    source: impl Into<String>,
    ws_root: &Path,
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> (
    Option<crate::entity_inventory::EntityInventory>,
    Vec<PathBuf>,
    Vec<String>,
) {
    let nano_ros = crate::orchestration::nano_ros_root::resolve(None, ws_root);
    let (inv, read, notes, _) = probe_inventory_with(source, ws_root, nano_ros.as_deref(), model);
    (inv, read, notes)
}

/// [`probe_inventory`] against a named nano-ros root (the probe key's
/// closure), so a test can stand one up.
fn probe_inventory_with(
    source: impl Into<String>,
    ws_root: &Path,
    nano_ros: Option<&Path>,
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> (
    Option<crate::entity_inventory::EntityInventory>,
    Vec<PathBuf>,
    Vec<String>,
    Vec<StaleSidecar>,
) {
    if model.structure.nodes.is_empty() {
        return (None, Vec::new(), Vec::new(), Vec::new());
    }
    let (rows, read, mut notes, stale) =
        match probe_rows_and_stale_for(ws_root, nano_ros, Some(&model.model)) {
            Ok(v) => v,
            Err(e) => {
                return (
                    None,
                    Vec::new(),
                    vec![format!(
                        "no probe sidecar read ({e}); with no contract, the image keeps its \
                     configured pool knobs"
                    )],
                    Vec::new(),
                );
            }
        };
    let launched = model.structure.nodes.len();
    let inv = match crate::entity_inventory::EntityInventory::from_probe(source, model, &rows) {
        Ok(inv) => Some(inv),
        Err(unrecorded) => {
            // Said only when the probe answered for SOME node: an image no
            // probe reached at all is the ordinary contract-less state, and the
            // derivation's own refusal already names it.
            if !unrecorded.is_empty() && unrecorded.len() < launched {
                notes.push(format!(
                    "no contract, and {} of {launched} launched node(s) have no fresh probe \
                     sidecar ({}), so the probe does not describe this image and it keeps its \
                     configured pool knobs",
                    unrecorded.len(),
                    unrecorded.join(", ")
                ));
            }
            None
        }
    };
    notes.dedup();
    (inv, read, notes, stale)
}

/// One FRESH probe sidecar, as [`fresh_probe_rows`] read it.
#[derive(Debug, Clone)]
pub struct ProbeRow {
    /// The sidecar's `executable` -- with `entities.pkg`, the
    /// `(package, executable)` key a launch-tree node (`pkg` + `exec`) names
    /// it by, which is the key `sidecar_slots::slots_of_component` counts on.
    pub executable: Option<String>,
    pub entities: crate::entity_inventory::ComponentEntities,
    /// Issue 2650 -- the sidecar's `parameter_description_max_len`: the
    /// longest parameter description its code set while the probe watched.
    /// `None` when the key is absent, which means the probe did NOT watch
    /// (a sidecar from before schema v6), never "no description".
    pub description_max_len: Option<usize>,
    /// Issue 2768 -- every parameter the component's code DECLARED while the
    /// probe watched, as `(name, type)`, in sidecar order. Reads are left out:
    /// a read claims no store slot.
    pub parameters: Vec<(String, ros_launch_manifest_model::ParamType)>,
    /// Issue 2964 -- the sidecar's `parameter_declarations_watched`: `true`
    /// only when [`Self::parameters`] is the component's whole declaration
    /// set. `None` (a sidecar from before schema v7, or a producer that did
    /// not watch) is no evidence that an empty list means zero.
    pub parameters_watched: Option<bool>,
    /// GitHub #6713 -- the sidecar's `executor`: what the component's code
    /// set on its executor while the probe watched. `None` when nobody
    /// watched (a sidecar from before schema v10).
    pub executor: Option<super::source_metadata::ExecutorSettings>,
}

/// The workspace's FRESH probe sidecars, one row each, under the freshness rule
/// [`fresh_probe_inventory`] documents -- that function and issue 1694's
/// count floor ([`crate::entity_inventory::EntityInventory::recorded_for_launch`])
/// read ONE set of sidecars through this.
///
/// The second value is every sidecar this CONSULTED -- fresh, stale or
/// unreadable -- because it is what a caller registers as configure inputs
/// (issue 1018), and the inputs must not depend on the state they track
/// (issue 2361). It used to be the fresh ones only, so a configure that found
/// the sidecars stale registered none of them, and the `nros configure` that
/// made them current again re-ran nothing: measured on the safety island, the
/// image stayed sized from the closure fallback (`registration_path` refused on
/// six subscriptions, `region 'DTCM' overflowed by 18336 bytes`) until a fresh
/// configure was forced. A sidecar that does not exist is not listed: a
/// configure input with no file is a ninja load error, and its directory is
/// not a safe stand-in (anything the configure writes there would re-date it
/// past `build.ninja`).
pub fn fresh_probe_rows(
    ws_root: &Path,
    nano_ros: Option<&Path>,
) -> Result<(Vec<ProbeRow>, Vec<PathBuf>, Vec<String>)> {
    probe_rows_and_stale(ws_root, nano_ros).map(|(rows, read, notes, _)| (rows, read, notes))
}

/// A probe sidecar that exists and is stale: the package it describes and why
/// it is stale (the moved input). The probe DID describe this package, so a
/// reader that loses its rows has lost a declaration, not found none.
// Issue 2734.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleSidecar {
    pub pkg: String,
    pub why: String,
}

/// What [`probe_rows_and_stale`] read: the fresh rows, every sidecar it
/// consulted, its notes, and the stale sidecars it skipped.
pub type ProbeRead = (Vec<ProbeRow>, Vec<PathBuf>, Vec<String>, Vec<StaleSidecar>);

/// [`fresh_probe_rows`], plus every stale sidecar it skipped, by package.
/// Workspace scope: each component's `<component>.json`.
pub fn probe_rows_and_stale(ws_root: &Path, nano_ros: Option<&Path>) -> Result<ProbeRead> {
    probe_rows_and_stale_for(ws_root, nano_ros, None)
}

/// GitHub #7683 (design D4) -- [`probe_rows_and_stale`] for the image
/// `model` resolves, when given: a component with several launch variants is
/// read from the variant its instances in `model` resolve to, so each image
/// is sized from its own probe. Instances of one component that resolve to
/// different variants within the one image read `<component>.json`, which is
/// their per-kind maximum -- or refuse when it is not. A variant sidecar that
/// is missing is refused naming the component and the id. A refusal is a
/// [`StaleSidecar`]: the probe described the package and its description
/// could not be read.
pub fn probe_rows_and_stale_for(
    ws_root: &Path,
    nano_ros: Option<&Path>,
    model: Option<&ros_launch_manifest_model::SystemModel>,
) -> Result<ProbeRead> {
    use crate::entity_inventory::ComponentEntities;

    let workspace = Workspace::discover(ws_root)?;
    let mut notes = Vec::new();
    let mut read: Vec<PathBuf> = Vec::new();
    let mut rows: Vec<ProbeRow> = Vec::new();
    let mut stale: Vec<StaleSidecar> = Vec::new();
    // Issue 2640 -- the key the refresh probed under includes the launch values.
    let seed_models = SeedModels::load(ws_root, None);
    for decl in workspace.component_declarations()? {
        let top = decl.source_metadata_path();
        if !top.is_file() {
            continue;
        }
        // Issue 2361 -- an input whatever its state, before any `continue`.
        read.push(top.clone());
        let seeding = seeding_of(&seed_models, &decl);
        // Which file this reader reads, and the seed field of its key.
        let picks = match pick_image_sidecar(&decl, &top, &seeding, model) {
            Ok(picks) => picks,
            Err(why) => {
                stale.push(StaleSidecar {
                    pkg: decl.config.package.clone(),
                    why: why.clone(),
                });
                notes.push(why);
                continue;
            }
        };
        for (sidecar, seed) in picks {
            if sidecar != top {
                read.push(sidecar.clone());
            }
            let fresh = seeded_probe_key(&decl.package_root, nano_ros, seed.as_deref())
                .is_some_and(|k| sidecar_is_fresh(&sidecar, &k));
            if !fresh {
                let note = format!(
                    "{}: stale against its sources (re-run `nros configure`), so neither its counts nor \
                     its registration observations are used. Moved: {}",
                    sidecar.display(),
                    stale_key_attribution(&sidecar, &decl.package_root, nano_ros, seed.as_deref())
                );
                // The package the stale sidecar describes, from the sidecar itself
                // (it still parses: staleness is about its key, not its shape).
                let pkg = std::fs::read_to_string(&sidecar)
                    .ok()
                    .and_then(|raw| crate::leaf_entity_env::declaration_from_probe(&raw).ok())
                    .map(|(pkg, _, _)| pkg)
                    .or_else(|| {
                        decl.package_root
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                    });
                if let Some(pkg) = pkg {
                    stale.push(StaleSidecar {
                        pkg,
                        why: note.clone(),
                    });
                }
                notes.push(note);
                continue;
            }
            let raw = std::fs::read_to_string(&sidecar)
                .wrap_err_with(|| format!("read {}", sidecar.display()))?;
            match crate::leaf_entity_env::declaration_from_probe(&raw) {
                Ok((pkg, component, declaration)) => {
                    // Issue 2689 -- through the STRICT reader, never a lenient
                    // `serde_json::Value`: one typed mirror of the sidecar, so a
                    // key this CLI does not know fails here the same way it fails
                    // the freshness check, instead of reading as absent. A fresh
                    // sidecar has already parsed (`sidecar_is_fresh`), so this
                    // only fails if it changed underfoot.
                    let doc: SourceMetadata = serde_json::from_str(&raw).map_err(|e| {
                        eyre::eyre!(
                            "{} does not parse as SourceMetadata ({e})",
                            sidecar.display()
                        )
                    })?;
                    let executable = doc.executable;
                    let description_max_len = doc
                        .parameter_description_max_len
                        .and_then(|n| usize::try_from(n).ok());
                    let parameters = doc
                        .parameters
                        .iter()
                        .filter_map(|p| p.declared_type().map(|t| (p.name.clone(), t)))
                        .collect();
                    rows.push(ProbeRow {
                        executable,
                        description_max_len,
                        parameters,
                        parameters_watched: doc.parameter_declarations_watched,
                        executor: doc.executor,
                        entities: ComponentEntities {
                            pkg,
                            class: component.clone(),
                            component,
                            declaration,
                        },
                    });
                }
                Err(e) => notes.push(format!("{}: {e}", sidecar.display())),
            }
        }
    }
    Ok((rows, read, notes, stale))
}

/// GitHub #7683 (design D4) -- the sidecar a reader of `model` reads for
/// `decl` (top-level path `top`), and the seed field of the key it is held
/// to. Without a model, or for a component with one variant (or none),
/// `<component>.json` under [`component_probe_key`].
fn pick_image_sidecar(
    decl: &ComponentDeclaration,
    top: &Path,
    seeding: &Seeding,
    model: Option<&ros_launch_manifest_model::SystemModel>,
) -> std::result::Result<Vec<(PathBuf, Option<String>)>, String> {
    let whole = || vec![(top.to_path_buf(), seeding.digest().map(str::to_string))];
    let listed = super::source_metadata::read_variants(top);
    let Some(model) = model else {
        // GitHub #7683 -- workspace scope: a component file that does not
        // stand for every variant is read as ALL of them, each held to its
        // own key (the rule `sidecar_variants::component_documents` states for
        // the readers that fold documents). A missing one is refused.
        return match listed {
            Some(v) if !v.dominates => v
                .ids
                .iter()
                .map(|id| {
                    let path = variant_sidecar_path(top, id);
                    if !path.is_file() {
                        return Err(format!(
                            "{}: its launch variants differ in structure, so every one is \
                             read, and variant `{id}` ({}) is missing; re-run `nros configure`",
                            top.display(),
                            path.display()
                        ));
                    }
                    // A variant the current launches no longer produce has no
                    // current key, so it reads as stale.
                    let seed = seeding.variants().iter().find(|x| &x.id == id).map_or_else(
                        || format!("sha256:no-launch-produces-{id}"),
                        |x| x.digest.clone(),
                    );
                    Ok((path, Some(seed)))
                })
                .collect(),
            _ => Ok(whole()),
        };
    };
    if listed.is_none() && !seeding.is_split() {
        return Ok(whole());
    }
    let exec = decl
        .config
        .linkage
        .resolved_executable(&decl.config.component);
    let instances = super::probe_seeds::model_instance_params(
        model,
        &decl.config.package,
        &exec,
        decl.class.as_deref(),
    );
    let mut ids: Vec<String> = instances
        .iter()
        .map(|(_, p)| super::probe_seeds::variant_id(p))
        .collect();
    ids.sort();
    ids.dedup();
    match instances.as_slice() {
        [] => Ok(whole()),
        [(_, params), ..] if ids.len() == 1 => {
            let path = super::source_metadata::sidecar_for_instance_at(top, params)?;
            if path == top {
                // `<component>.json` names no variants: a probe from before
                // the split, stale under the component-wide key.
                return Ok(whole());
            }
            Ok(vec![(
                path,
                Some(super::probe_seeds::variant_digest(params)),
            )])
        }
        _ => {
            super::source_metadata::check_top_serves_an_image(top).map_err(|why| {
                format!(
                    "{why} (this image launches {} instances of `{}::{}` resolving to the \
                     variants {})",
                    instances.len(),
                    decl.config.package,
                    decl.config.component,
                    ids.join(", ")
                )
            })?;
            Ok(whole())
        }
    }
}

/// The stale sidecars of packages `model` launches, as one failure reason, or
/// `None` when every launched package's sidecar is fresh or absent.
// Issue 2734 -- such an image's counts are declared and could not be read, so
// it is a failure to derive, never "nothing declared".
pub fn stale_launched_reason(
    model: &nros_orchestration_ir::overlay::LoadedModel,
    stale: &[StaleSidecar],
) -> Option<String> {
    let launched: std::collections::BTreeSet<&str> = model
        .structure
        .nodes
        .values()
        .filter_map(|n| n.pkg.as_deref())
        .collect();
    let hit: Vec<&StaleSidecar> = stale
        .iter()
        .filter(|s| launched.contains(s.pkg.as_str()))
        .collect();
    (!hit.is_empty()).then(|| {
        format!(
            "the probe's counts for {} launched component(s) are stale: {}",
            hit.len(),
            hit.iter()
                .map(|s| s.why.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        )
    })
}

/// Issue 1639 — remove the sidecars of components no declaration names.
///
/// The probe writes one `<dir>/<component>.json` per DECLARED component, and
/// every reader of that directory — `leaf_entity_env::inventory_for_leaf`
/// (the cargo-leaf sizing descriptor), `Workspace::source_metadata_files`
/// (the planner, model ingest, `nros metadata`) — globs `*.json` in it. So a
/// rename left the old component's sidecar behind and the next sync composed
/// it into the image: measured on `bins/in-place-subscriptions` after
/// ~~`five_listener`~~ → `eight_listener`, 13 subscription rows for an image
/// registering 8, and `ARENA_SIZE = 162,936` where the image needs 10,240.
///
/// Pruned here, at the one writer, rather than filtered at four readers: the
/// directory then means what every reader already assumes it means. Only
/// within a directory a declared sidecar lives in, and only a file the PROBE
/// wrote — one carrying [`SourceMetadataProvenance`], which [`stamp_provenance`]
/// sets on every successful probe. A `*.json` without it (a hand-written test
/// fixture) is not this pass's to delete; it is reported instead, because the
/// readers still see it. An orphaned `.json.unprobeable` marker is always this
/// module's, and goes with its component.
///
/// GitHub #7683 (design D5) -- and in each `<component>.variants/` directory
/// beside them, every variant sidecar `produced` does not name for that
/// component (a launch that changed its values, a component now launched with
/// one value set, or none), under the same rule: removed only when the probe
/// stamped it, reported otherwise. A variant directory left empty goes too.
fn prune_undeclared_sidecars(
    declarations: &[ComponentDeclaration],
    produced: &std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<String>>,
    report: &mut RefreshReport,
) {
    use std::collections::BTreeSet;
    let declared: BTreeSet<PathBuf> = declarations
        .iter()
        .map(ComponentDeclaration::source_metadata_path)
        .collect();
    let dirs: BTreeSet<PathBuf> = declared
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if let Some(stem) = name.strip_suffix(".variants")
                && path.is_dir()
            {
                let top = dir.join(format!("{stem}.json"));
                let empty = BTreeSet::new();
                let ids = produced.get(&top).unwrap_or(&empty);
                prune_variant_dir(&path, ids, report);
                continue;
            }
            if let Some(json) = name.strip_suffix(".unprobeable") {
                if json.ends_with(".json") && !declared.contains(&dir.join(json)) {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            if !name.ends_with(".json") || declared.contains(&path) {
                continue;
            }
            let probe_wrote = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<SourceMetadata>(&raw).ok())
                .is_some_and(|m| m.provenance.is_some());
            if probe_wrote && std::fs::remove_file(&path).is_ok() {
                let _ = std::fs::remove_file(unprobeable_marker(&path));
                report.pruned.push(path);
            } else if path.exists() {
                // `exists()` because several fixture rows of one leaf sync
                // concurrently (issue 0498): a sibling that pruned it first
                // is not a file this pass kept.
                report.undeclared_kept.push(path);
            }
        }
    }
}

/// GitHub #7683 -- [`prune_undeclared_sidecars`] for one `<component>.variants/`
/// directory: keep the sidecars of `ids`, remove every other the probe
/// stamped (and its failure marker), report the rest, and remove the
/// directory when nothing is left in it.
fn prune_variant_dir(
    dir: &Path,
    ids: &std::collections::BTreeSet<String>,
    report: &mut RefreshReport,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    let kept = |json: &str| {
        json.strip_suffix(".json")
            .is_some_and(|id| ids.contains(id))
    };
    for path in entries {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if let Some(json) = name.strip_suffix(".unprobeable") {
            if !kept(json) {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        if !name.ends_with(".json") || kept(&name) {
            continue;
        }
        let probe_wrote = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<SourceMetadata>(&raw).ok())
            .is_some_and(|m| m.provenance.is_some());
        if probe_wrote && std::fs::remove_file(&path).is_ok() {
            let _ = std::fs::remove_file(unprobeable_marker(&path));
            report.pruned.push(path);
        } else if path.exists() {
            report.undeclared_kept.push(path);
        }
    }
    // Only when empty: `remove_dir` refuses otherwise.
    let _ = std::fs::remove_dir(dir);
}

/// A sidecar is fresh iff it parses AND its recorded provenance digest matches
/// the sources on disk. An unparseable or unstamped sidecar is stale by
/// definition — that is the "museum data" case, and rebuilding is the only
/// answer that cannot be wrong.
fn sidecar_is_fresh(sidecar: &Path, digest: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(sidecar) else {
        return false;
    };
    let Ok(parsed) = serde_json::from_str::<SourceMetadata>(&raw) else {
        return false;
    };
    // GitHub #6512 -- a sidecar from another recorder schema is stale whatever
    // its inputs say: before schema 9 a C/C++ row could hold the name already
    // RESOLVED (`kind: absolute`), and the contract join reads a row's name as
    // WRITTEN, so reading one would resolve and remap it a second time.
    parsed.version == RECORDER_SCHEMA_VERSION
        && parsed.provenance.is_some_and(|p| p.inputs_digest == digest)
}

/// Record the digest the sidecar was derived from. Done CLI-side rather than in
/// the harness so the stamp is one implementation for every producer language
/// (W3's C/C++ probe gets it for free), and so the round-trip through
/// [`SourceMetadata`] doubles as schema validation of what the harness emitted.
///
/// Tests only since phase-566 W4: both probe roads stamp through
/// [`stamp_probe`], which also writes the seeds' `probe` object.
#[cfg(test)]
pub(crate) fn stamp_provenance(sidecar: &Path, digest: &str) -> Result<()> {
    stamp_probe(sidecar, digest, None)
}

/// Issue 2827 -- where a probe this process runs WRITES its sidecar:
/// `<sidecar>.probing.<pid>`, beside it, never the sidecar itself. The CLI
/// hands it to the probe as `NROS_METADATA_OUT`; the probe's own write and the
/// Rust road's path rewrite both land there, and [`stamp_probe`] moves the
/// stamped result into place in one rename.
///
/// Before, a probe wrote the sidecar unstamped at its final path and the stamp
/// followed later -- for a C/C++ batch, after EVERY probe had run. A second
/// configure of the same workspace reading in that window found a sidecar that
/// "records no probe-input digest" and refused the image (tier 1, run
/// 44874748326: `connect_facts_ws`'s units configuring at once). The pid makes
/// the staging file one writer's: two configures probing the same component
/// never write one file, so each rename carries a whole body and the last one
/// wins. The name does not end in `.json`, so no `metadata/*.json` reader
/// lists one.
pub(crate) fn probe_staging_path(sidecar: &Path) -> PathBuf {
    probe_staging_path_of(sidecar, std::process::id())
}

/// [`probe_staging_path`] for writer `writer`.
fn probe_staging_path_of(sidecar: &Path, writer: u32) -> PathBuf {
    let mut name = sidecar.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".probing.{writer}"));
    sidecar.with_file_name(name)
}

/// GitHub #7127 -- where a Rust probe's result for `key` is kept, checkout-wide.
///
/// The key ([`component_probe_key`]) is what freshness already trusts: the
/// component's sources, the CLI, the closure the probe compiles, the workspace
/// packages it adds, the knobs its build pins and the launch values it is
/// seeded with. Nothing workspace-specific is left in the result: the probe's
/// source artifacts are relativised to the component
/// (`relativise_source_artifacts`), and the provenance and seed record that do
/// name this workspace are added by [`stamp_probe`] AFTER, per workspace. So
/// two workspaces holding the same component under the same key get the same
/// answer, and the second need not compile it: measured, 12 of the 14 board
/// examples per role scaffold the same node, each a ~2.5 s probe build.
///
/// `None` where the probe has no checkout-wide directory (a read-only
/// installed SDK): every probe then builds, as before.
///
/// `key` is [`probe_result_key`], not the freshness key alone.
fn probe_result_path(nano_ros: &Path, key: &str) -> Option<PathBuf> {
    let dir =
        crate::orchestration::metadata_build::shared_probe_dir(nano_ros, "metadata-probe-results")?;
    Some(probe_result_file(&dir, key))
}

/// The key a kept result is filed under: the freshness key, plus the two
/// inputs the probe reads that it leaves out, because within ONE workspace
/// they rarely move while across a checkout's workspaces they may differ:
///
/// - the toolchain: `rustc -vV` as the probe resolves it (from the probe's own
///   cwd, so a `rust-toolchain.toml` pin bump files new results);
/// - every path dependency the component's manifest names outside the
///   nano-ros checkout, digested by content (`source_digest`): the generated
///   message crates, which come from the workspace's ament install, so a
///   Humble workspace and a Jazzy one holding the same node source do not
///   share a result.
///
/// `None` (so nothing is kept or reused) when either cannot be read.
fn probe_result_key(
    key: &str,
    decl: &ComponentDeclaration,
    opts: &crate::orchestration::metadata_build::MetadataBuildOptions,
) -> Option<String> {
    let rustc = crate::builder::handoff::build_tool_command("rustc")
        .arg("-vV")
        .current_dir(crate::orchestration::metadata_build::probe_cwd(opts))
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let mut out = format!(
        "{key}\nrustc:{}",
        String::from_utf8_lossy(&rustc.stdout).trim()
    );
    let manifest: toml::Table =
        toml::from_str(&std::fs::read_to_string(decl.package_root.join("Cargo.toml")).ok()?)
            .ok()?;
    let nano_ros = opts.nano_ros_workspace.canonicalize().ok();
    let mut deps = Vec::new();
    for section in ["dependencies", "build-dependencies"] {
        let Some(table) = manifest.get(section).and_then(toml::Value::as_table) else {
            continue;
        };
        for (name, spec) in table {
            let Some(path) = spec.get("path").and_then(toml::Value::as_str) else {
                continue;
            };
            let dir = decl.package_root.join(path).canonicalize().ok()?;
            if nano_ros.as_deref().is_some_and(|n| dir.starts_with(n)) {
                continue; // in the probe closure, already keyed
            }
            deps.push(format!("{section}.{name}:{}", source_digest(&dir).ok()?));
        }
    }
    deps.sort();
    for d in deps {
        out.push('\n');
        out.push_str(&d);
    }
    Some(out)
}

/// The file under `dir` that holds `key`'s result.
fn probe_result_file(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{:x}.json", sha2::Sha256::digest(key.as_bytes())))
}

/// A kept result: the whole [`probe_result_key`] it answers, and the probe's
/// output. The file NAME is a digest of the key; the key inside is what a
/// reader checks, so a file that parses but answers other inputs (a
/// collision, a hand copy, a write from an older layout) is never reused.
#[derive(serde::Serialize, serde::Deserialize)]
struct KeptProbeResult {
    key: String,
    metadata: serde_json::Value,
}

/// The result kept at `kept` for `key`, copied to `sidecar`'s staging path for
/// [`stamp_probe`] to read, or `None`: none kept, a kept file recording another
/// key, one whose metadata this CLI cannot parse, or a failed copy. The probe
/// then builds, so a damaged or foreign file costs time, never an answer.
fn reuse_probe_result(kept: &Path, key: &str, sidecar: &Path) -> Option<PathBuf> {
    let kept: KeptProbeResult = serde_json::from_str(&std::fs::read_to_string(kept).ok()?).ok()?;
    if kept.key != key {
        return None;
    }
    serde_json::from_value::<SourceMetadata>(kept.metadata.clone()).ok()?;
    let raw = serde_json::to_string_pretty(&kept.metadata).ok()?;
    let staged = probe_staging_path(sidecar);
    std::fs::create_dir_all(staged.parent()?).ok()?;
    crate::atomic_file::atomic_write(&staged, &raw).ok()?;
    Some(staged)
}

/// Keep a probe's `staged` result at `kept`, recording `key` beside it.
/// Written whole through `atomic_write` (a temp file and a rename), so a
/// reader sees the old file or the new one, never a part. Best effort: a
/// failure to keep it only means the next workspace builds its own.
fn keep_probe_result(kept: &Path, key: &str, staged: &Path) {
    let Some(metadata) = std::fs::read_to_string(staged)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
    else {
        return;
    };
    let Ok(body) = serde_json::to_string_pretty(&KeptProbeResult {
        key: key.to_string(),
        metadata,
    }) else {
        return;
    };
    if let Some(dir) = kept.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::atomic_file::atomic_write(kept, &body);
}

/// [`stamp_provenance`], and the sidecar's `probe` object: the launch values a
/// C/C++ probe ran with, or why it ran unseeded (issue 2640, phase-566 D4).
///
/// Reads the probe's output from [`probe_staging_path`] when it is there (a
/// probe that just ran) and removes it once the stamped sidecar is in place,
/// so the sidecar's path only ever holds a stamped file.
pub(crate) fn stamp_probe(
    sidecar: &Path,
    digest: &str,
    probe: Option<ProbeSeedRecord>,
) -> Result<()> {
    stamp_probe_from(&probe_staging_path(sidecar), sidecar, digest, probe)
}

/// [`stamp_probe`] reading writer `staged`'s output.
fn stamp_probe_from(
    staged: &Path,
    sidecar: &Path,
    digest: &str,
    probe: Option<ProbeSeedRecord>,
) -> Result<()> {
    let source = if staged.is_file() { staged } else { sidecar };
    let raw =
        std::fs::read_to_string(source).wrap_err_with(|| format!("read {}", source.display()))?;
    // Issue 2689 -- the serde error goes IN the message, not only in the
    // chain: it is what names the field (`unknown field
    // \`parameter_description_max_len\``), and a caller printing the top
    // context alone would otherwise say only "invalid".
    let mut parsed: SourceMetadata = serde_json::from_str(&raw).map_err(|e| {
        eyre::eyre!(
            "the probe sidecar at {} does not parse as this CLI's SourceMetadata ({e}); \
             a probe schema change the CLI's mirror (orchestration/source_metadata.rs) \
             has not caught up with",
            sidecar.display()
        )
    })?;
    parsed.provenance = Some(SourceMetadataProvenance {
        inputs_digest: digest.to_string(),
        generator: format!("nros {}", env!("CARGO_PKG_VERSION")),
    });
    parsed.probe = probe;
    let out = serde_json::to_string_pretty(&parsed)?;
    // Issue 0498 — atomic. Several fixture rows of ONE leaf (its zenoh / xrce /
    // cyclonedds coordinates) sync concurrently and contend for this path, which
    // is keyed by COMPONENT and so is not separated by the per-RMW target dirs.
    crate::atomic_file::atomic_write(sidecar, &out)?;
    if source == staged {
        std::fs::remove_file(staged)
            .wrap_err_with(|| format!("remove the probe's staged output {}", staged.display()))?;
    }
    Ok(())
}

/// #0288 — the NEGATIVE cache, sibling to the sidecar. A package that DEGRADES
/// (a deploy-bound standalone example whose probe cannot build, or a C/C++
/// component that fails its probe) would otherwise be re-attempted — a full,
/// failing cargo/cmake build — on EVERY sync. Recording the failed source
/// digest lets the next sync skip it until its sources change, at which point
/// the digest differs and it is retried. Keyed by the SAME `source_digest` the
/// positive cache uses, so a fix (or a board becoming host-buildable) that
/// changes no example source still retries — because the marker is cleared on
/// any successful probe below.
/// #5499 -- forget every recorded probe failure in the workspace, so the next
/// refresh probes those components again (`nros sync --reprobe`).
///
/// A failure is keyed on what this module can fingerprint ([`negative_key`]):
/// the package sources, the probe closure and the runtime. A cause outside all
/// of them -- a host ament package, a toolchain, an environment variable --
/// changes nothing it watches, so the marker keeps answering for a probe that
/// would now pass. This is the user's way to say so. Returns the markers
/// removed.
pub fn forget_recorded_failures(ws_root: &Path) -> Result<Vec<PathBuf>> {
    let workspace = Workspace::discover(ws_root)?;
    let mut removed = Vec::new();
    for decl in workspace.component_declarations()? {
        let top = decl.source_metadata_path();
        let marker = unprobeable_marker(&top);
        if std::fs::remove_file(&marker).is_ok() {
            removed.push(marker);
        }
        // GitHub #7683 -- and every launch variant's.
        let mut variant_markers: Vec<PathBuf> = std::fs::read_dir(variants_dir(&top))
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.to_string_lossy().ends_with(".json.unprobeable"))
            .collect();
        variant_markers.sort();
        for m in variant_markers {
            if std::fs::remove_file(&m).is_ok() {
                removed.push(m);
            }
        }
    }
    Ok(removed)
}

fn unprobeable_marker(sidecar: &Path) -> PathBuf {
    PathBuf::from(format!("{}.unprobeable", sidecar.display()))
}

/// Has this component's probe already failed, at this exact key?
///
/// Issue 1578 retired ~~`unprobeable_key`~~ (the package digest plus the CLI stamp,
/// C/C++ only) into [`probe_inputs_key`], which every freshness decision now
/// shares. Its reason survives inside that function: a NEGATIVE marker keyed
/// on less than what could fix the probe hides a repair. What changed is that
/// the POSITIVE cache is held to the same standard — issue 0641 called a stale
/// positive sidecar "fine — caught by the coverage gate", and #1578 was one
/// that nothing caught.
fn is_known_unprobeable_now(unit: &ProbeUnit, nano_ros: Option<&Path>) -> bool {
    unit.key
        .as_deref()
        .and_then(|k| negative_key(k, nano_ros))
        .is_some_and(|k| is_known_unprobeable(&unit.sidecar, &k, nano_ros))
}

/// Issue 3128 -- the key a recorded FAILURE is held to: the probe key plus
/// [`probe_runtime_digest`], or `None` (never honoured) when the runtime
/// cannot be fingerprinted.
///
/// The probe key ([`probe_inputs_key`]) deliberately leaves the RMW backends
/// out: what a SUCCESSFUL probe reports does not depend on them, and watching
/// them would re-probe every component on a backend edit. A FAILURE can come
/// from anything the probe compiles, and the C/C++ probe compiles a network
/// backend beside the recording one ([`super::metadata_probe_cmake::probe_rmw`]).
/// Keyed on the probe key alone, a failure in that backend was ABSORBING: a
/// worktree whose zenoh-pico submodule had drifted failed every C workspace
/// probe in `zpico.c`, and after `git submodule update` fixed it every later
/// sync replayed "recorded on an earlier sync; the source is unchanged" until
/// the markers were deleted by hand. Over-watch costs one re-probe of a
/// component that already failed; under-watch is that.
fn negative_key(key: &str, nano_ros: Option<&Path>) -> Option<String> {
    Some(format!("{key}:rt={}", probe_runtime_digest(nano_ros?)?))
}

/// Issue 3128 -- a fingerprint of the runtime a probe compiles against, beyond
/// [`probe_closure_digest`]'s crates: every RMW backend's in-tree sources
/// (`packages/rmw/`), each nested repository there by its checked-out commit
/// and its uncommitted state, the checked-out commit of every submodule of the
/// checkout (a backend's third-party source can live outside `packages/rmw/`,
/// as Cyclone's does), and `nros-sdk-index.toml`, which pins the sources the
/// store provides. `None` when `packages/rmw/` is absent.
///
/// Memoised per root for the life of the process: one `nros sync` asks it once
/// per C/C++ component, and nothing a sync does changes these inputs.
fn probe_runtime_digest(nano_ros: &Path) -> Option<String> {
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
    };
    static MEMO: OnceLock<Mutex<HashMap<PathBuf, Option<String>>>> = OnceLock::new();
    let memo = MEMO.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = memo.lock().expect("runtime digest memo").get(nano_ros) {
        return hit.clone();
    }
    let answer = compute_probe_runtime_digest(nano_ros);
    memo.lock()
        .expect("runtime digest memo")
        .insert(nano_ros.to_path_buf(), answer.clone());
    answer
}

fn compute_probe_runtime_digest(nano_ros: &Path) -> Option<String> {
    let rmw = nano_ros.join("packages").join("rmw");
    if !rmw.is_dir() {
        return None;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |bytes: &[u8], hash: &mut u64| {
        for b in bytes {
            *hash ^= u64::from(*b);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mut files = Vec::new();
    let mut nested = Vec::new();
    collect_runtime_sources(&rmw, &rmw, &mut files, &mut nested);
    files.sort();
    nested.sort();
    for rel in &files {
        mix(rel.to_string_lossy().as_bytes(), &mut hash);
        if let Ok(bytes) = std::fs::read(rmw.join(rel)) {
            mix(&bytes, &mut hash);
        }
    }
    for rel in &nested {
        mix(b"\0repo:", &mut hash);
        mix(rel.to_string_lossy().as_bytes(), &mut hash);
        let dir = rmw.join(rel);
        mix(git_out(&dir, &["rev-parse", "HEAD"]).as_bytes(), &mut hash);
        mix(
            git_out(&dir, &["status", "--porcelain", "--untracked-files=no"]).as_bytes(),
            &mut hash,
        );
    }
    mix(b"\0submodules:", &mut hash);
    mix(
        git_out(nano_ros, &["submodule", "status"]).as_bytes(),
        &mut hash,
    );
    mix(b"\0index:", &mut hash);
    if let Ok(bytes) = std::fs::read(nano_ros.join("nros-sdk-index.toml")) {
        mix(&bytes, &mut hash);
    }
    Some(format!("fnv1a64:{hash:016x}"))
}

/// [`collect_sources`] that stops at a nested repository (a submodule or any
/// directory with its own `.git`) and lists it in `nested` instead: its
/// commit and state stand for its files, which can be tens of megabytes.
fn collect_runtime_sources(
    root: &Path,
    dir: &Path,
    out: &mut Vec<PathBuf>,
    nested: &mut Vec<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if is_build_output_dir(&name) {
                continue;
            }
            if path.join(".git").exists() {
                if let Ok(rel) = path.strip_prefix(root) {
                    nested.push(rel.to_path_buf());
                }
                continue;
            }
            collect_runtime_sources(root, &path, out, nested);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_path_buf());
        }
    }
}

/// `git -C dir args` stdout, or a fixed token when git cannot answer (no
/// repository: an installed SDK), so the digest still forms and stays stable.
fn git_out(dir: &Path, args: &[&str]) -> String {
    nros_build_paths::git_env::nros_git_command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or_else(
            || "no-git".to_string(),
            |o| String::from_utf8_lossy(&o.stdout).into_owned(),
        )
}

/// Record a C/C++ probe failure against [`probe_inputs_key`], WITH its reason
/// (issue 1469 — the cause survives the cache that suppresses it).
///
/// `compile_root` is the tree the probe build dir's cache says it compiled
/// (issue 1593); `None` (no cache yet) falls back to `nano_ros`, which is what
/// the pinned configure asked for.
fn mark_unprobeable_now(
    sidecar: &Path,
    key: Option<&str>,
    nano_ros: Option<&Path>,
    compile_root: Option<&Path>,
    why: &str,
) {
    if let Some(key) = key {
        mark_unprobeable_with_reason(sidecar, key, compile_root.or(nano_ros), Some(why));
    }
}

/// What a sidecar is stamped with when no key could be formed. It never equals
/// a key [`probe_inputs_key`] returns (those are `fnv1a64:...` triples), so a
/// sidecar stamped with it is re-probed on the next sync — the "never fresh"
/// half of `None`.
pub(crate) const UNKEYED: &str = "unkeyed";

/// Issue 1593 — a marker is honoured only when its KEY matches AND the tree
/// its probe COMPILED (the `root:` line) is the tree this sync keys on. The key
/// describes the tree the CLI asked for; a cached probe build dir could compile
/// another one, and a failure recorded under the first key then stood for a
/// probe that never ran against it. A marker with no `root:` line predates the
/// rule and is not honoured either: it costs one re-probe, once.
fn is_known_unprobeable(sidecar: &Path, digest: &str, root: Option<&Path>) -> bool {
    let Ok(body) = std::fs::read_to_string(unprobeable_marker(sidecar)) else {
        return false;
    };
    marker_key(&body) == digest
        && match (marker_root(&body), root) {
            (Some(recorded), Some(want)) => same_tree(&recorded, want),
            _ => false,
        }
}

fn same_tree(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn marker_key(body: &str) -> &str {
    body.lines().next().unwrap_or("").trim()
}

const MARKER_ROOT: &str = "root: ";

/// The compile root a marker records — its second line, `root: <path>`.
fn marker_root(body: &str) -> Option<PathBuf> {
    body.lines()
        .nth(1)
        .and_then(|l| l.strip_prefix(MARKER_ROOT))
        .map(|p| PathBuf::from(p.trim()))
}

/// Why a prior sync gave up on this component, as it recorded it — `None` when
/// the marker predates issue 1469 or carried no reason.
fn recorded_unprobeable_reason(sidecar: &Path) -> Option<String> {
    let body = std::fs::read_to_string(unprobeable_marker(sidecar)).ok()?;
    let reason = body
        .lines()
        .skip(1)
        .filter(|l| !l.starts_with(MARKER_ROOT))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    (!reason.is_empty()).then_some(reason)
}

/// Record that the package's probe failed at `digest`, so it is not retried
/// until its sources change. Best-effort — a marker we cannot write just means
/// a wasted retry next sync, never a hard error.
///
/// The REASON is recorded beside the key because this skip is ABSORBING (issue
/// 1469). Once the marker exists, `nros sync` reports "probe failed at this
/// source last sync; unchanged" on every later run and never re-attempts, so the
/// compiler error that caused it is unreachable from any number of syncs — the
/// Autoware Safety Island's eight `E0428`s were recovered by deleting the marker
/// by hand. A cache entry that suppresses a diagnosis it does not record costs
/// every future reader the same excavation.
fn mark_unprobeable_with_reason(
    sidecar: &Path,
    digest: &str,
    compile_root: Option<&Path>,
    why: Option<&str>,
) {
    // Issue 1593 — no compile root, no marker: one that cannot say which tree
    // failed could only ever be honoured on faith.
    let Some(root) = compile_root else {
        return;
    };
    // Issue 2097 -- a failure that names an unprovisioned source is the HOST's,
    // not the inputs': its repair (`nros setup --source <name>`) changes
    // nothing the key covers, so a marker would outlive it and every later
    // sync would skip a probe that now passes. The image is then sized
    // without the sidecar (the safety island's DTCM overflowed by 2,548 B on
    // that bake) while the build's own warning says "run `nros sync`", which
    // could not help. No marker: the next sync retries, and fails fast and
    // loud again until the source (or tool: `nros setup --tool <name>`) is
    // provisioned.
    if why.and_then(unprovisioned_host_input).is_some() {
        clear_unprobeable(sidecar);
        return;
    }
    let mut body = format!("{digest}\n{MARKER_ROOT}{}\n", root.display());
    if let Some(line) = why.map(first_error_line).filter(|l| !l.is_empty()) {
        body.push_str(&line);
        body.push('\n');
    }
    // Issue 0498 — atomic, like the sidecar beside it: `is_known_unprobeable`
    // compares the marker's KEY against a digest, so a concurrent reader catching
    // a truncated one reads "not unprobeable" and pays the full failing probe
    // this marker exists to skip.
    let _ = crate::atomic_file::atomic_write(&unprobeable_marker(sidecar), &body);
}

/// The one line worth carrying up from a probe failure.
///
/// A probe failure's text is the component's whole build log — `run_step`
/// surfaces stdout AND stderr precisely so the useful part is not lost — which
/// is right for the sync that HITS it and far too much to store in a marker, or
/// to print on every later sync. So the marker keeps the first line that names
/// an error, which for a compiler is the line that says what is wrong:
/// `error[E0428]: the name … is defined multiple times`, or `error: static
/// assertion failed: NROS_UNBOUNDED__…`.
///
/// Falls back to the message's own first line (the `metadata probe <step> failed
/// for …` frame) when nothing matches, so a failure that is not a compile still
/// records something a reader can act on rather than nothing at all.
///
/// Issue 1898 — a cargo error keeps the root cause of its `Caused by:` chain,
/// and the cap shortens the head rather than cutting that cause off: a
/// `failed to get <dep>` line is ~200 characters of package path before the
/// part that says why.
fn first_error_line(why: &str) -> String {
    use nros_cargo_profile::diagnostic::{elide_keeping_cause, first_error_with_cause};
    const CAP: usize = 300;
    let pick = first_error_with_cause(why, |l| {
        // GitHub #7813 -- a progress line matched the remedy rule below and
        // hid the CMake error after it.
        if is_setup_progress(l) {
            return false;
        }
        let lower = l.to_ascii_lowercase();
        lower.starts_with("error")
            || lower.contains("error:")
            || lower.contains("error[")
            // CMake's own shape, `CMake Error at <file>:<line> (<cmd>):`, has
            // none of the three, so a configure failure recorded only the
            // `failed for `workspace` (exit 1):` header and every later sync
            // printed an empty "last error".
            || lower.starts_with("cmake error")
            // A LINK failure: the linker's own lines say what is wrong and
            // contain no "error", while `collect2: error: ld returned 1 exit
            // status` (which does) only says that it failed. It comes after
            // them, so these keep the marker on the cause: the
            // qemu-armv7a-nuttx typed-carrier probe recorded nothing but the
            // collect2 line, an empty failure record for an undefined
            // `__nros_c_component_<pkg>_create`.
            || lower.contains("undefined reference to")
            || lower.contains("multiple definition of")
            || lower.contains("cannot find -l")
            || lower.contains("undefined symbol:")
            // A host provisioning refusal names its own remedy and no
            // "error": the compiler launcher's missing-sccache line is the
            // cause, and the make lines after it only report exit 127.
            || lower.contains("nros setup --tool ")
            || lower.contains("nros setup --source ")
            // make's own failure line, `gmake[2]: *** [<rule>] Error 127`:
            // a last resort that still beats the probe's bare header.
            || (l.contains("*** [") && lower.contains("] error "))
    })
    .or_else(|| {
        why.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(str::to_string)
    })
    .unwrap_or_default();
    elide_keeping_cause(&with_cmake_message(why, pick), CAP)
}

/// A CMake error is a HEADER (`CMake Error at <file>:<line> (message):`) whose
/// text is on the indented lines below it, so keeping the header alone records
/// where it failed and not why. The record of a probe refused for a
/// `project()` that did not match its `package.xml` read only
/// `CMake Error at …/NanoRosPackageXml.cmake:96 (message):`. Append those
/// lines, joined, up to the first unindented one (`Call Stack …`, `-- …`, the
/// next header). A blank line inside the block is a paragraph break, not its
/// end.
// #6364 -- stopping at the first blank line cut a message whose interpolated
// part was empty (`"…rmw '${rmw}'.\n${_err}\n…"` with no `_err`) right after
// its first sentence, and dropped the rest, which said what to check.
fn with_cmake_message(why: &str, pick: String) -> String {
    if !pick.to_ascii_lowercase().starts_with("cmake error") {
        return pick;
    }
    let lines: Vec<&str> = why.lines().collect();
    let Some(at) = lines.iter().position(|l| l.trim() == pick) else {
        return pick;
    };
    let body: Vec<&str> = lines[at + 1..]
        .iter()
        .take_while(|l| l.trim().is_empty() || l.starts_with(char::is_whitespace))
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if body.is_empty() {
        pick
    } else {
        format!("{pick} {}", body.join(" "))
    }
}

/// Issue 2097 -- the source or tool a probe failure says to provision, `None`
/// when it names none.
///
/// Every "not provisioned" refusal in the tree names its remedy the same way:
/// the zenoh-pico and mbedTLS build scripts (`Run: nros setup --source
/// zenoh-pico`), `nros sdk-path`, and the Rust probe's own index-driven remedy
/// (#0390). So the remedy text is the test, not a per-source path list. A
/// false match costs one re-probe per sync, never a wrong sidecar.
///
/// A missing TOOL is the same class as a missing source: the compiler launcher
/// refuses with `run \`nros setup --tool sccache\``, and installing it changes
/// nothing the key covers either. Recording that failure left a marker that
/// outlived the tool install, so every later sync replayed "recorded on an
/// earlier sync; the source is unchanged" over a probe that now passed.
fn unprovisioned_host_input(why: &str) -> Option<&str> {
    ["nros setup --source ", "nros setup --tool "]
        .into_iter()
        .find_map(|remedy| remedy_target(why, remedy))
}

/// GitHub #7813 -- a progress line of `tools/setup.sh` (its `info`, prefix
/// `[setup] `), such as `[setup] fetching <dir> via nros setup --source <name>
/// ...`. It names the command without refusing, so it is neither a failure's
/// cause nor a missing input. The script's errors carry `tools/setup.sh: `
/// instead, and stay visible to both readers.
fn is_setup_progress(line: &str) -> bool {
    line.trim_start().starts_with("[setup] ")
}

/// The name after the first `remedy` in `why` that is followed by one.
/// GitHub #7813 -- not on one of `tools/setup.sh`'s `[setup] ` progress lines
/// ([`is_setup_progress`]), which mention the command without refusing.
fn remedy_target<'a>(why: &'a str, remedy: &str) -> Option<&'a str> {
    why.lines()
        .filter(|l| !is_setup_progress(l))
        .find_map(|line| {
            let at = line.find(remedy)?;
            let rest = line[at + remedy.len()..].trim_start();
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
                .unwrap_or(rest.len());
            let name = rest[..end].trim_end_matches('.');
            (!name.is_empty()).then_some(name)
        })
}

/// Drop the negative marker — the package probed successfully (or its sidecar
/// is now current), so a stale "unprobeable" must not shadow it.
fn clear_unprobeable(sidecar: &Path) {
    let _ = std::fs::remove_file(unprobeable_marker(sidecar));
}

/// Content digest of every source file under a package root.
///
/// FNV-1a over `(relative path, bytes)` for each file in sorted order, mixed
/// with the CLI version (a harness change must invalidate every sidecar). No
/// hash crate is pulled in for this: the digest guards a rebuild decision, not
/// a security boundary, and a collision costs one stale sidecar that the W5
/// coverage gate would catch.
/// Issue 1578 — THE freshness key for a metadata probe's sidecar: positive and
/// negative, Rust and C/C++.
///
/// What a probe REPORTS is decided by three things, and this is all three:
///
/// 1. the component's own sources — [`source_digest`], what the key used to be
///    alone;
/// 2. the CLI that wrote the harness — `NROS_CLI_PLANNING_STAMP`, baked from
///    the CLI's own sources by `build.rs`, because `CARGO_PKG_VERSION` (the only
///    CLI input `source_digest` mixes) moves on a release and not on a fix.
///    The PLANNING stamp (issue 2441), not the source stamp: the harness and
///    the probe driver are planning code (`cli-planning-set.txt` holds every
///    file `nros configure` reaches), and the source stamp also moves for a
///    leaf verb such as `nros doctor`, which re-probed every sidecar and so
///    re-ran every `nros configure` over an edit that changes neither;
/// 3. the nano-ros crates the probe COMPILES — [`probe_closure_digest`] over
///    `packages/cli/probe-source-dirs.txt`. This is the half #1578 was about:
///    the `in_place` flag a sidecar carries comes from `nros-node`, and a change
///    there left the sidecar "already current". Measured, it reused
///    `in_place: false` against a source saying `true`.
///
/// Before this there were THREE spellings of "the probe's inputs": the plain
/// digest (Rust, positive and negative), and digest + CLI stamp (C/C++,
/// negative only — issue 0641, whose comment called a stale POSITIVE sidecar
/// "fine — caught by the coverage gate"; #1578 is the counterexample, a stale
/// sidecar nothing caught).
///
/// `None` when there is no nano-ros path or no closure list, and `None` is
/// NEVER fresh: the sidecar is re-probed rather than trusted over a smaller key.
/// That is `cli-source-dirs.txt`'s rule for the CLI's own stamp (issue 0627).
pub fn probe_inputs_key(package_root: &Path, nano_ros: Option<&Path>) -> Option<String> {
    let parts = probe_inputs_parts(package_root, nano_ros);
    if parts.iter().any(|(_, v)| v.is_err()) {
        return None;
    }
    let v = |i: usize| parts[i].1.as_deref().unwrap_or_default().to_string();
    Some(format!(
        "{}:{}:{}:{}{}{}",
        v(0),
        v(1),
        v(2),
        v(3),
        v(4),
        v(5)
    ))
}

/// GitHub #7195 -- the `nros-codegen.toml` files whose `[fields]` /
/// `[defaults]` decide the generated message types the probe compiles
/// against: the same chain the probe's CMake generation discovers, from the
/// package's own directory up (RFC-0033 "Config discovery"). The workspace's
/// file sits OUTSIDE the package, so the package's source digest cannot see
/// it, and a bound added there left a probe failure cached as current.
///
/// Empty when no file applies, so a key with no config is unchanged;
/// otherwise `:bounds=<hex>`, colon-free after the label so a recorded key
/// still splits ([`split_recorded_key`]).
fn codegen_config_key(package_root: &Path) -> String {
    let files = rosidl_codegen::CapacityResolver::discover_files(package_root, None);
    if files.is_empty() {
        return String::new();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for f in &files {
        mix(f.to_string_lossy().as_bytes());
        // An unreadable file still names itself, so it cannot read as absent.
        mix(&std::fs::read(f).unwrap_or_default());
    }
    format!(":bounds={hash:016x}")
}

/// The labelled inputs [`probe_inputs_key`] folds, in key order. An `Err`
/// names why that input could not be computed (which makes the key `None`).
///
/// Issue 2720 -- one list for the key and for [`stale_key_attribution`], so
/// the diagnostic cannot name an input the key does not contain.
fn probe_inputs_parts(
    package_root: &Path,
    nano_ros: Option<&Path>,
) -> [(&'static str, Result<String, String>); 6] {
    let pkg = source_digest(package_root).map_err(|e| format!("{e}"));
    let closure = match nano_ros {
        None => Err("no nano-ros checkout resolved for the probe closure".to_string()),
        Some(root) => probe_closure_digest(root).ok_or_else(|| {
            format!(
                "no probe closure list at {}",
                root.join(PROBE_SOURCE_DIRS).display()
            )
        }),
    };
    // Issue 2680 -- and the workspace packages the probe adds before this one:
    // their names and sources. Empty without any, so such a key is unchanged.
    let deps = super::probe_deps::key_field(package_root)
        .ok_or_else(|| "the workspace packages this one depends on could not be digested".into());
    // Issue 2640 -- and the knobs the probe's build pins (store and executor
    // sizes): a sidecar from a probe built under other values is not this
    // probe's answer.
    [
        ("component sources", pkg),
        (
            "CLI planning stamp",
            Ok(env!("NROS_CLI_PLANNING_STAMP").to_string()),
        ),
        ("nano-ros crates the probe compiles", closure),
        (
            "probe knobs",
            Ok(super::metadata_probe_cmake::probe_knob_key()),
        ),
        ("workspace dependencies", deps),
        ("message field bounds", Ok(codegen_config_key(package_root))),
    ]
}

/// Issue 2720 -- say WHICH probe input makes a sidecar stale, with both
/// values, instead of one opaque "stale". The recorded digest is the key's
/// own text, so it splits back into the same five fields (issue 1018's
/// per-input attribution, applied to the probe key). Falls back to both whole
/// values when the recorded text does not split, e.g. one written under an
/// older key layout.
///
/// `seed` is the seed field of the key the sidecar is held to: the
/// component-wide [`Seeding::digest`] for `<component>.json`, a launch
/// variant's own digest for its sidecar (GitHub #7683).
pub(crate) fn stale_key_attribution(
    sidecar: &Path,
    package_root: &Path,
    nano_ros: Option<&Path>,
    seed: Option<&str>,
) -> String {
    let parsed = std::fs::read_to_string(sidecar)
        .ok()
        .and_then(|raw| serde_json::from_str::<SourceMetadata>(&raw).ok());
    // GitHub #6512 -- the recorder's schema is checked before any input.
    if let Some(v) = parsed.as_ref().map(|m| m.version)
        && v != RECORDER_SCHEMA_VERSION
    {
        return format!("recorder schema {v}; this tree reads {RECORDER_SCHEMA_VERSION}");
    }
    let recorded = parsed.and_then(|m| m.provenance).map(|p| p.inputs_digest);
    let Some(recorded) = recorded else {
        return "it records no probe-input digest".into();
    };
    let base = probe_inputs_parts(package_root, nano_ros);
    // Issue 2640's sixth input, appended by `component_probe_key`.
    let seeded = (
        "launch values the probe is seeded with",
        Ok(seed.map(|d| format!(":{d}")).unwrap_or_default()),
    );
    let parts: Vec<(&str, Result<String, String>)> =
        base.into_iter().chain(std::iter::once(seeded)).collect();
    let unknown: Vec<String> = parts
        .iter()
        .filter_map(|(label, v)| v.as_ref().err().map(|why| format!("{label}: {why}")))
        .collect();
    if !unknown.is_empty() {
        return format!(
            "its current key cannot be computed ({})",
            unknown.join("; ")
        );
    }
    let Some(old) = split_recorded_key(&recorded) else {
        let now = seeded_probe_key(package_root, nano_ros, seed).unwrap_or_default();
        return format!("recorded `{recorded}`, current `{now}`");
    };
    let moved: Vec<String> = parts
        .iter()
        .zip(old.iter())
        .filter_map(|((label, now), was)| {
            let now = now.as_deref().unwrap_or_default();
            (now != was).then(|| format!("{label}: recorded `{was}`, now `{now}`"))
        })
        .collect();
    if moved.is_empty() {
        format!("recorded `{recorded}` differs only in layout from the current key")
    } else {
        moved.join("; ")
    }
}

/// The seven fields of a recorded key: `fnv1a64:<h>`, planning stamp,
/// `fnv1a64:<h>`, knobs, an optional `:deps=...`, an optional `:bounds=<h>`
/// (GitHub #7195) and an optional `:sha256:<h>` seeding suffix (issue 2640).
fn split_recorded_key(recorded: &str) -> Option<[String; 7]> {
    let mut it = recorded.splitn(6, ':');
    let (a, b, plan, c, d, rest) = (
        it.next()?,
        it.next()?,
        it.next()?,
        it.next()?,
        it.next()?,
        it.next()?,
    );
    let (rest, seed) = match rest.rfind(":sha256:") {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (rest, bounds) = match rest.rfind(":bounds=") {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (knobs, deps) = match rest.find(":deps=") {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    Some([
        format!("{a}:{b}"),
        plan.to_string(),
        format!("{c}:{d}"),
        knobs.to_string(),
        deps.to_string(),
        bounds.to_string(),
        seed.to_string(),
    ])
}

/// Issue 2640 (phase-566 D4) -- one component's WHOLE probe key: the
/// package's [`probe_inputs_key`] and, when launch instances name the
/// component, the `sha256` digest over every value set they resolve to. A
/// component no launch names keeps the key it had before seeds existed. Every
/// freshness decision on `<component>.json` (the refresh's, its failure
/// marker's, and every reader that trusts it) asks this, so an edited
/// parameter file re-probes and a sidecar probed under other values is never
/// read as current. A launch variant's own sidecar is keyed by
/// [`variant_probe_key`].
pub fn component_probe_key(
    package_root: &Path,
    nano_ros: Option<&Path>,
    seeding: &Seeding,
) -> Option<String> {
    seeded_probe_key(package_root, nano_ros, seeding.digest())
}

/// GitHub #7683 (design D3) -- the key of one launch variant's sidecar: the
/// component's key with the variant's own digest in the seed field. With one
/// variant it equals [`component_probe_key`].
pub fn variant_probe_key(
    package_root: &Path,
    nano_ros: Option<&Path>,
    variant: &Variant,
) -> Option<String> {
    seeded_probe_key(package_root, nano_ros, Some(&variant.digest))
}

fn seeded_probe_key(
    package_root: &Path,
    nano_ros: Option<&Path>,
    seed: Option<&str>,
) -> Option<String> {
    let base = probe_inputs_key(package_root, nano_ros)?;
    Some(match seed {
        Some(d) => format!("{base}:{d}"),
        None => base,
    })
}

/// GitHub #7683 -- one probe a component needs: the component itself (no
/// launch instance, or one variant), or one of its launch variants.
#[derive(Clone, Debug)]
pub(crate) struct ProbeUnit {
    /// The values the probe is seeded with; `None` when nothing launches the
    /// component.
    variant: Option<Variant>,
    /// One variant of several: it writes `<component>.variants/<id>.json`.
    split: bool,
    /// Where its sidecar goes.
    sidecar: PathBuf,
    /// The key its sidecar is stamped with; `None` when none can be formed.
    key: Option<String>,
    /// Its sidecar's `probe` object.
    record: Option<ProbeSeedRecord>,
}

impl ProbeUnit {
    fn seeds(&self) -> Vec<(String, String)> {
        self.variant
            .as_ref()
            .map(|v| v.params.clone())
            .unwrap_or_default()
    }

    /// The variant id, when this unit is one of several.
    fn split_id(&self) -> Option<String> {
        self.split
            .then(|| self.variant.as_ref().map(|v| v.id.clone()))
            .flatten()
    }

    /// `node`, and for a variant of several the variant and what it serves.
    fn label(&self, node: &str) -> String {
        match (&self.variant, self.split) {
            (Some(v), true) => format!(
                "{node} (launch variant {}, serving {})",
                v.id,
                v.served_text()
            ),
            _ => node.to_string(),
        }
    }

    fn fresh(&self) -> bool {
        self.key
            .as_deref()
            .is_some_and(|k| sidecar_is_fresh(&self.sidecar, k))
    }
}

/// GitHub #7683 (design D1/D2) -- the probes `decl` needs under `seeding`. One
/// for a component no launch names or launched with one value set, writing
/// `<component>.json` exactly as before; one per variant otherwise, each
/// writing its own `<component>.variants/<id>.json`.
pub(crate) fn probe_units(
    decl: &ComponentDeclaration,
    nano_ros: Option<&Path>,
    seeding: &Seeding,
) -> Vec<ProbeUnit> {
    let top = decl.source_metadata_path();
    let split = seeding.is_split();
    if !split {
        return vec![ProbeUnit {
            variant: seeding.variants().first().cloned(),
            split,
            sidecar: top,
            key: component_probe_key(&decl.package_root, nano_ros, seeding),
            record: seeding.record(),
        }];
    }
    seeding
        .variants()
        .iter()
        .map(|v| ProbeUnit {
            variant: Some(v.clone()),
            split,
            sidecar: variant_sidecar_path(&top, &v.id),
            key: variant_probe_key(&decl.package_root, nano_ros, v),
            record: Some(v.record()),
        })
        .collect()
}

/// GitHub #7683 -- every sidecar of `decl` is current: `<component>.json`
/// under [`component_probe_key`] and, for a component with several launch
/// variants, each variant's under its own key.
fn component_fresh(
    decl: &ComponentDeclaration,
    nano_ros: Option<&Path>,
    seeding: &Seeding,
) -> bool {
    let top_fresh = component_probe_key(&decl.package_root, nano_ros, seeding)
        .is_some_and(|k| sidecar_is_fresh(&decl.source_metadata_path(), &k));
    top_fresh
        && (!seeding.is_split()
            || probe_units(decl, nano_ros, seeding)
                .iter()
                .all(ProbeUnit::fresh))
}

/// GitHub #7683 (design D2) -- write `<component>.json` for a component with
/// several launch variants, from their (current) sidecars: a copy of the
/// variant that is at least as large as every other in every entity kind,
/// or, when none is, of the largest by total (marked so every per-image
/// reader refuses it). Stamped with [`component_probe_key`] and the
/// component-wide `probe` object. Returns a note when no variant dominates.
fn compose_split_top(
    decl: &ComponentDeclaration,
    nano_ros: Option<&Path>,
    seeding: &Seeding,
) -> Result<Option<String>> {
    let top = decl.source_metadata_path();
    let units = probe_units(decl, nano_ros, seeding);
    let mut docs: Vec<serde_json::Value> = Vec::new();
    for u in &units {
        let raw = std::fs::read_to_string(&u.sidecar)
            .wrap_err_with(|| format!("read launch variant sidecar {}", u.sidecar.display()))?;
        docs.push(
            serde_json::from_str(&raw)
                .wrap_err_with(|| format!("parse {}", u.sidecar.display()))?,
        );
    }
    let ids: Vec<String> = units.iter().filter_map(ProbeUnit::split_id).collect();
    let dominant = super::source_metadata::dominating_variant(&docs);
    let pick = dominant.unwrap_or_else(|| {
        let total = |d: &serde_json::Value| -> usize {
            super::source_metadata::entity_kind_counts(d).values().sum()
        };
        (0..docs.len())
            .max_by_key(|&i| (total(&docs[i]), std::cmp::Reverse(i)))
            .unwrap_or(0)
    });
    let mut parsed: SourceMetadata = serde_json::from_value(docs[pick].clone())
        .wrap_err_with(|| format!("parse {}", units[pick].sidecar.display()))?;
    parsed.provenance = Some(SourceMetadataProvenance {
        inputs_digest: component_probe_key(&decl.package_root, nano_ros, seeding)
            .unwrap_or_else(|| UNKEYED.to_string()),
        generator: format!("nros {}", env!("CARGO_PKG_VERSION")),
    });
    parsed.probe = seeding.record();
    parsed.variants = Some(SidecarVariants {
        ids: ids.clone(),
        copy_of: ids.get(pick).cloned().unwrap_or_default(),
        dominates: dominant.is_some(),
    });
    crate::atomic_file::atomic_write(&top, &serde_json::to_string_pretty(&parsed)?)?;
    Ok(dominant.is_none().then(|| {
        format!(
            "metadata {}::{}: its launch variants ({}) differ in structure and none is the \
             largest in every entity kind, so {} serves the whole workspace only; each image \
             reads its own variant",
            decl.config.package,
            decl.config.component,
            ids.join(", "),
            top.display()
        )
    }))
}

/// Issue 2640 -- what `decl`'s probe is seeded with (phase-566 D2), whichever
/// harness probes it: the C/C++ probe project and the cargo harness take the
/// same seeds (phase-566 W4).
pub fn seeding_of(models: &SeedModels, decl: &ComponentDeclaration) -> Seeding {
    models.seeding(
        &decl.config.package,
        &decl
            .config
            .linkage
            .resolved_executable(&decl.config.component),
        decl.class.as_deref(),
    )
}

/// The generated list of crates a probe compiles, relative to a nano-ros root.
/// Written by `scripts/gen-probe-source-dirs.py`, gated by
/// `check-probe-source-dirs`.
pub const PROBE_SOURCE_DIRS: &str = "packages/cli/probe-source-dirs.txt";

/// FNV-1a over every source file under each directory the probe compiles, in
/// the checkout the probe compiles AGAINST (`nano_ros`, the same root the
/// harness is pointed at) — never this process's own tree.
///
/// Uncached on purpose: one call per component per sync, and a process-wide
/// cache would hand a caller that edits a file mid-process (a test, or a
/// long-running driver) the key of a tree that no longer exists — the very
/// failure this function closes.
///
/// `None` for a missing or empty list. An empty closure is a broken list, not
/// "nothing to watch": `nros` is always in its own closure.
pub fn probe_closure_digest(nano_ros: &Path) -> Option<String> {
    let list = std::fs::read_to_string(nano_ros.join(PROBE_SOURCE_DIRS)).ok()?;
    let dirs: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if dirs.is_empty() {
        return None;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |bytes: &[u8], hash: &mut u64| {
        for b in bytes {
            *hash ^= u64::from(*b);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    // In a git checkout the closure is what git would call the
    // tree's sources: tracked files plus untracked ones it does NOT ignore.
    // A filesystem walk also read whatever a concurrent build had just
    // written under these crates, so the key could move between two
    // configures with no source changed. Ignored files are build output by
    // the checkout's own definition; an untracked file git does not ignore
    // (a new `.rs` a `mod` names) is a real input and stays in.
    let listed = closure_files_from_git(nano_ros, &dirs);
    for d in dirs {
        let root = nano_ros.join(d);
        let mut files = match &listed {
            Some(by_dir) => by_dir.get(d).cloned().unwrap_or_default(),
            None => {
                let mut files = Vec::new();
                collect_sources(&root, &root, &mut files).ok()?;
                files
            }
        };
        files.sort();
        // The DIR name is mixed too, so a crate that moves is a different key
        // even if its bytes are identical.
        mix(d.as_bytes(), &mut hash);
        for rel in &files {
            mix(rel.to_string_lossy().as_bytes(), &mut hash);
            // Same tolerance as `source_digest`: a file that vanishes between
            // the walk and the read is build output a concurrent cargo removed.
            let Ok(bytes) = std::fs::read(root.join(rel)) else {
                continue;
            };
            mix(&bytes, &mut hash);
        }
    }
    Some(format!("fnv1a64:{hash:016x}"))
}

/// The closure's files per listed dir (relative to that dir),
/// from `git ls-files --cached --others --exclude-standard`, or `None` when
/// `nano_ros` is not a git checkout (an installed SDK root), where the caller
/// walks instead. Dot-named entries and build-output dirs are dropped, as the
/// walk drops them, so the two answers name the same kind of files.
fn closure_files_from_git(
    nano_ros: &Path,
    dirs: &[&str],
) -> Option<std::collections::BTreeMap<String, Vec<PathBuf>>> {
    // Only for the top of a checkout: a root that merely sits INSIDE some
    // other repository (an ignored dir of it) would list nothing, which is
    // not "no sources".
    let prefix = nros_build_paths::git_env::nros_git_command("git")
        .arg("-C")
        .arg(nano_ros)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .ok()?;
    if !prefix.status.success() || !prefix.stdout.trim_ascii().is_empty() {
        return None;
    }
    let out = nros_build_paths::git_env::nros_git_command("git")
        .arg("-C")
        .arg(nano_ros)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ])
        .args(dirs)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut by_dir: std::collections::BTreeMap<String, Vec<PathBuf>> = dirs
        .iter()
        .map(|d| ((*d).to_string(), Vec::new()))
        .collect();
    for path in out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let path = Path::new(std::str::from_utf8(path).ok()?);
        let Some((dir, rel)) = dirs
            .iter()
            .filter_map(|d| path.strip_prefix(d).ok().map(|r| (*d, r)))
            .max_by_key(|(d, _)| d.len())
        else {
            continue;
        };
        let skipped = rel.components().any(|c| {
            let name = c.as_os_str().to_string_lossy();
            name.starts_with('.')
        }) || rel
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .any(|c| is_build_output_dir(&c.as_os_str().to_string_lossy()));
        if !skipped {
            by_dir
                .entry(dir.to_string())
                .or_default()
                .push(rel.to_path_buf());
        }
    }
    Some(by_dir)
}

pub fn source_digest(package_root: &Path) -> Result<String> {
    let mut files = Vec::new();
    collect_sources(package_root, package_root, &mut files)?;
    files.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |bytes: &[u8], hash: &mut u64| {
        for b in bytes {
            *hash ^= u64::from(*b);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(env!("CARGO_PKG_VERSION").as_bytes(), &mut hash);
    for rel in &files {
        mix(rel.to_string_lossy().as_bytes(), &mut hash);
        // A file that vanishes between the walk and the read is build output a
        // concurrent cargo removed, not a source. `is_build_output_dir` should
        // already have excluded it — but with `incremental = true` (the
        // development profile since phase-336) cargo churns `.o` files under
        // dirs the walk has just listed, and a hard failure here took the whole
        // fixture build down. A genuinely missing SOURCE cannot disappear here
        // without also being absent from the walk.
        let Ok(bytes) = std::fs::read(package_root.join(rel)) else {
            continue;
        };
        mix(&bytes, &mut hash);
    }
    Ok(format!("fnv1a64:{hash:016x}"))
}

fn collect_sources(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if is_build_output_dir(&name) {
                continue;
            }
            collect_sources(root, &path, out)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

/// phase-530 W1 (Ruling R45) -- THE nano-ros root a project's probe sidecars
/// are keyed against ([`probe_inputs_key`]): the explicit `--nano-ros-path`,
/// else the one ladder. Sync's refresh stamps with it, the configure stamp
/// checks with it, and `nros build`'s resolve reads with it, so the three
/// can never key one sidecar against two roots.
pub fn probe_nano_ros_root(project: &Path, explicit: Option<PathBuf>) -> Option<PathBuf> {
    crate::orchestration::nano_ros_root::resolve(explicit, project)
}

/// phase-530 W1 -- the sidecars under `root` the resolve would refuse as
/// stale, as one line each. Freshness is the resolve's own
/// predicate ([`fresh_probe_rows`]) — [`sidecar_is_fresh`] against the WHOLE
/// [`probe_inputs_key`] (component sources, this CLI's source stamp, the
/// crates the probe compiles under `nano_ros`). Comparing the source part
/// alone left a sidecar a rebuilt CLI had staled reading as current, so
/// configure said "up to date" while the resolve dropped every sidecar.
///
/// A component with no sidecar yet is not listed (nothing recorded, nothing
/// stale); an unreadable or unstamped one is. Ruling R5: a sidecar stamped
/// [`UNKEYED`] (no key could be formed when it was probed) has nothing to
/// compare, so it is not listed either.
pub(crate) fn stale_sidecar_components(root: &Path, nano_ros: Option<&Path>) -> Vec<String> {
    let Ok(workspace) = Workspace::discover(root) else {
        return Vec::new();
    };
    let Ok(declarations) = workspace.component_declarations() else {
        return Vec::new();
    };
    let tables_needed = probe_tables_needed(root, &declarations);
    let mut out = Vec::new();
    // Issue 2640 -- the refresh's key includes the launch values.
    let seed_models = SeedModels::load(root, None);
    // Issue 2972 -- resolved once, as the refresh does.
    let host = host_triple();
    let probe_root = root.join("build").join("nros-metadata");
    for decl in &declarations {
        let sidecar = decl.source_metadata_path();
        let Ok(raw) = std::fs::read_to_string(&sidecar) else {
            // Issue 2972 -- a sidecar the probe SHOULD have written and that is
            // not there is stale, never skipped: skipping it called the
            // configure current, nothing re-ran the probe, and the build sized
            // the image from nothing (measured: a Pico listener 94,832 B over
            // RAM). A component the probe cannot cover keeps no sidecar on
            // purpose, and is not stale on that account.
            if plan_component(
                decl,
                nano_ros,
                &host,
                &probe_root,
                tables_needed.as_deref(),
                &seeding_of(&seed_models, decl),
            )
            .writes_sidecar()
            {
                out.push(format!(
                    "metadata sidecar `{}` is missing (deleted, or never written), so its \
                     component's probe must run before anything reads it",
                    sidecar.display()
                ));
            }
            continue;
        };
        let unkeyed = serde_json::from_str::<SourceMetadata>(&raw)
            .ok()
            .and_then(|m| m.provenance)
            .is_some_and(|p| p.inputs_digest == UNKEYED);
        let seeding = seeding_of(&seed_models, decl);
        // GitHub #7683 -- `<component>.json`, then each launch variant's.
        let stale_unit = probe_units(decl, nano_ros, &seeding)
            .into_iter()
            .filter(|u| u.split)
            .find(|u| !u.fresh());
        let fresh = unkeyed
            || component_probe_key(&decl.package_root, nano_ros, &seeding)
                .is_some_and(|k| sidecar_is_fresh(&sidecar, &k));
        if !fresh {
            out.push(format!(
                "metadata sidecar `{}` is stale. Moved: {}",
                sidecar.display(),
                stale_key_attribution(&sidecar, &decl.package_root, nano_ros, seeding.digest())
            ));
        } else if let Some(u) = stale_unit {
            out.push(format!(
                "metadata sidecar `{}` (a launch variant of `{}`) is stale. Moved: {}",
                u.sidecar.display(),
                sidecar.display(),
                stale_key_attribution(
                    &u.sidecar,
                    &decl.package_root,
                    nano_ros,
                    u.variant.as_ref().map(|v| v.digest.as_str()),
                )
            ));
        } else if decl.config.language != ComponentLanguage::Rust
            && !probe_build_present(
                &root.join("build").join("nros-metadata"),
                tables_needed.as_deref(),
            )
        {
            // Issue 2435 -- the same predicate the refresh applies: a C/C++
            // sidecar is current only beside the probe build that holds its
            // bound tables.
            out.push(format!(
                "metadata sidecar `{}` is not backed by a complete probe build: \
                 `build/nros-metadata` lacks the probe aggregate or a bound table the \
                 message-bound seeds read",
                sidecar.display()
            ));
        }
    }
    out
}

/// Issue 2972 -- what the refresh does with one component, decided ONCE.
///
/// [`refresh_stale_sidecars`] acts on it, and the configure stamp's freshness
/// check ([`stale_sidecar_components`]) asks it whether a MISSING sidecar is
/// one the refresh would write. They used to decide separately, and the
/// stamp's half skipped a sidecar it could not read, so a deleted one left the
/// configure current and the image was sized from nothing.
enum ComponentPlan {
    /// No probe covers it (a host blocker, a C/C++ declaration the probe
    /// refuses, no nano-ros path): it keeps no sidecar, on purpose.
    Unsupported(String),
    /// Its sidecar is current. Read from the SIDECAR ITSELF (its provenance
    /// digest), so a missing sidecar is never fresh; if either arm ever reads a
    /// separate stamp instead, a deleted sidecar reads current again (issue
    /// 2972).
    CppFresh,
    RustFresh,
    /// Its probe (or one launch variant's) failed at this exact source; not
    /// retried until it changes.
    /// Boxed: the two are large beside every other plan.
    CppKnownFailure(
        Box<(
            crate::orchestration::metadata_probe_cmake::CmakeProbeOptions,
            ProbeUnit,
        )>,
    ),
    RustKnownFailure(Box<ProbeUnit>),
    /// The refresh probes it and writes its sidecar(s): one probe per stale
    /// launch variant (GitHub #7683).
    CppProbe(
        Vec<(
            crate::orchestration::metadata_probe_cmake::CmakeProbeOptions,
            ProbeUnit,
        )>,
    ),
    RustProbe(Vec<ProbeUnit>),
}

impl ComponentPlan {
    /// Whether the refresh writes this component's sidecar on this pass.
    fn writes_sidecar(&self) -> bool {
        matches!(self, Self::CppProbe(_) | Self::RustProbe(_))
    }
}

/// The refresh's decision for `decl`. Order is the refresh's: a host blocker
/// first; a C/C++ component by `cpp_probe_options` (fresh, a refusal, or a
/// probe, unless a failure is recorded at this source); a Rust component by
/// its key (fresh, then a deploy-bound failure recorded at this source), and
/// only then the nano-ros path.
fn plan_component(
    decl: &ComponentDeclaration,
    nano_ros: Option<&Path>,
    host: &str,
    probe_root: &Path,
    tables_needed: Option<&[String]>,
    seeding: &Seeding,
) -> ComponentPlan {
    if let Some(blocker) = probe_blocker(&decl.package_root, Some(host)) {
        return ComponentPlan::Unsupported(blocker.to_string());
    }
    if decl.config.language != ComponentLanguage::Rust {
        return match cpp_probe_options(decl, nano_ros, probe_root, seeding, tables_needed) {
            Ok(Some(stale)) => {
                match stale
                    .iter()
                    .find(|(_, u)| is_known_unprobeable_now(u, nano_ros))
                {
                    Some((opts, unit)) => {
                        ComponentPlan::CppKnownFailure(Box::new((opts.clone(), unit.clone())))
                    }
                    None => ComponentPlan::CppProbe(stale),
                }
            }
            Ok(None) => ComponentPlan::CppFresh,
            Err(why) => ComponentPlan::Unsupported(why),
        };
    }
    // Issue 1578 — ONE key for every freshness decision below: the
    // component's sources, the CLI, and the nano-ros crates the probe
    // compiles. `None` (no nano-ros path, or no closure list) is never
    // fresh, so the probe re-runs rather than trusting a smaller key.
    // Issue 2640 -- and the launch values it is seeded with (phase-566 W4);
    // GitHub #7683 -- per launch variant.
    if component_fresh(decl, nano_ros, seeding) {
        return ComponentPlan::RustFresh;
    }
    let units = probe_units(decl, nano_ros, seeding);
    if decl.deploy_bound
        && let Some(u) = units.iter().find(|u| is_known_unprobeable_now(u, nano_ros))
    {
        return ComponentPlan::RustKnownFailure(Box::new(u.clone()));
    }
    if nano_ros.is_none() {
        // No harness is buildable. Not an error — a sidecar-less bake falls
        // back to the SystemModel bound — but never silently pretend the
        // sidecar is current.
        return ComponentPlan::Unsupported("no nano-ros path".to_string());
    }
    // Only the stale variants re-probe; the composition of `<component>.json`
    // reads every variant's current sidecar.
    let stale: Vec<ProbeUnit> = units.iter().filter(|u| !u.fresh()).cloned().collect();
    ComponentPlan::RustProbe(if stale.is_empty() { units } else { stale })
}

/// Newest mtime under a package root — diagnostics only (`nros ws status`).
/// Never a freshness input; see the module docs on why mtimes were rejected.
pub fn newest_source_mtime(package_root: &Path) -> Option<SystemTime> {
    let mut files = Vec::new();
    collect_sources(package_root, package_root, &mut files).ok()?;
    files
        .iter()
        .filter_map(|rel| {
            std::fs::metadata(package_root.join(rel))
                .ok()?
                .modified()
                .ok()
        })
        .max()
}

/// phase-463 W4 -- the recorder schema an entity census in THIS tree is read
/// against.
///
/// The SSoT is `nros::node_metadata::SOURCE_METADATA_SCHEMA_VERSION` in
/// `packages/core/nros-metadata/src/node_metadata.rs`; the two workspaces do not share a
/// crate, so the number is restated here and pinned by
/// `the_recorder_schema_version_matches_the_recorder` below rather than left
/// to drift. A census whose recorder schema is not this one is STALE by
/// definition and not "a document with a field I skipped" -- issue 0427's rule
/// for the resolver pin, applied to the recorder: the producer changed, so the
/// output would too, for byte-identical inputs.
pub const RECORDER_SCHEMA_VERSION: u32 = 16;

/// One input a derived artifact recorded, as it was recorded.
///
/// The digest carries its own algorithm (`sha256:` / `fnv1a64:`) because the
/// two kinds of input are hashed by different means for different reasons: a
/// FILE by content, a SOURCE TREE by [`source_digest`], the walk that already
/// decides when a sidecar is stale. [`recompute_digest`] dispatches on the
/// prefix rather than on the role, so a producer that adds a role does not
/// have to teach this reader anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedInput {
    pub role: String,
    /// Relative to the root the artifact was produced from.
    pub path: String,
    pub digest: String,
}

/// One recorded input that no longer describes what is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleInput {
    pub role: String,
    pub path: String,
    pub recorded: String,
    /// What the input hashes to now, or why it could not be hashed.
    pub current: String,
}

impl StaleInput {
    /// The one line a refusal prints per stale input.
    pub fn line(&self) -> String {
        format!(
            "{} `{}` changed since the census was taken (recorded {}, now {})",
            self.role, self.path, self.recorded, self.current
        )
    }
}

/// Recompute ONE recorded digest against the path it names.
///
/// Content-addressed, never mtime-based -- the rule this module's header
/// states and the reason it states it. `touch` on a source file leaves both
/// answers here unchanged, which is the property phase-463 W4's gate exists to
/// hold: only a CHANGE to what the code says makes a census stale.
pub fn recompute_digest(path: &Path, recorded: &str) -> Result<String, String> {
    if recorded.starts_with("fnv1a64:") {
        // A SOURCE TREE. `source_digest` walks it, skipping build output and
        // the sidecar dir, and mixes this crate's version -- so a CLI that
        // hashes differently also reads as stale, which is correct.
        if !path.is_dir() {
            return Err(format!("`{}` is not a directory any more", path.display()));
        }
        return source_digest(path).map_err(|e| format!("{e}"));
    }
    if recorded.starts_with("sha256:") {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        return Ok(format!("sha256:{:x}", sha2::Sha256::digest(&bytes)));
    }
    if recorded.starts_with(CAPABILITIES_DIGEST_PREFIX) {
        return capabilities_digest(path);
    }
    if recorded.starts_with(LAUNCH_NODES_DIGEST_PREFIX) {
        return launch_nodes_digest(path);
    }
    Err(format!(
        "unknown digest algorithm in `{recorded}` -- the census was written by a producer this          tree cannot verify"
    ))
}

/// The digest algorithm of a census's `capabilities` input (issue 1680).
pub const CAPABILITIES_DIGEST_PREFIX: &str = "capabilities:";

/// The capability axes a bringup's `system.toml` turns on, as a census
/// freshness digest: `capabilities:<axis>,<axis>` in registry order, or
/// `capabilities:` for none.
///
/// Issue 1680 -- the axes are a BUILD input of the census binary, not a
/// statement about the contract: `param_services` and `lifecycle` register
/// their service families through the RMW, which the recorder sees and
/// `census_callback_slots` counts, so a census taken under one set is not a
/// statement about an image built under another. Only the AXES are digested,
/// never the whole file: `system.toml` also holds `[census.waive]` and the
/// `[census]` policy, and editing either must not stale the evidence they are
/// applied to (the rule `is_freshness_input` states for the contract).
///
/// Readable rather than hashed, so a stale verdict says which axis moved.
/// Axes are read the one way the build reads them,
/// `SystemToml::capability_enabled` over the registry (the `[system]
/// features` list and the deprecated typed blocks), so this cannot disagree
/// with the build about what is on. A file that does not parse is an error,
/// which the caller reports as STALE rather than as "unchanged".
pub fn capabilities_digest(system_toml: &Path) -> Result<String, String> {
    let raw = nros_system_include::read_to_string(system_toml)
        .map_err(|e| format!("cannot read `{}`: {e}", system_toml.display()))?;
    let sys: super::cargo_metadata_schema::SystemToml = toml::from_str(&raw)
        .map_err(|e| format!("cannot parse `{}`: {e}", system_toml.display()))?;
    let axes: Vec<&str> = cargo_nano_ros::capability_resolver::CAPABILITIES
        .iter()
        .filter(|c| sys.capability_enabled(c.declared))
        .map(|c| c.declared)
        .collect();
    Ok(format!("{CAPABILITIES_DIGEST_PREFIX}{}", axes.join(",")))
}

// GitHub #6805.
/// The digest algorithm of a census's `launch_nodes` input.
pub const LAUNCH_NODES_DIGEST_PREFIX: &str = "launch-nodes:";

/// The nodes a resolved model launches, as a census freshness digest:
/// `launch-nodes:<node>,<node>#<hash>`. The names make a stale verdict say
/// which node came or went; the hash covers what the launch gives each one
/// (its program, parameters, remaps and lifecycle), which can change what it
/// creates.
///
/// Left out: what the contract contributes (`criticality`), because a contract
/// edit must not stale the census it is compared with, and the include tree a
/// node sits in, which changes nothing the node does.
pub fn launch_nodes_digest(model: &Path) -> Result<String, String> {
    let raw = std::fs::read_to_string(model)
        .map_err(|e| format!("cannot read `{}`: {e}", model.display()))?;
    let system = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
        .map_err(|e| format!("cannot parse `{}`: {e}", model.display()))?;
    let mut hash = sha2::Sha256::new();
    let mut names = Vec::new();
    for (name, node) in &system.structure.nodes {
        let mut node = node.clone();
        node.criticality = None;
        node.scope = String::new();
        let body = serde_json::to_string(&node).map_err(|e| format!("node `{name}`: {e}"))?;
        hash.update(format!("{name}={body}\n"));
        names.push(name.as_str());
    }
    let hash = format!("{:x}", hash.finalize());
    Ok(format!(
        "{LAUNCH_NODES_DIGEST_PREFIX}{}#{}",
        names.join(","),
        &hash[..16]
    ))
}

/// Every recorded input that is no longer current, in the order recorded.
///
/// An input that cannot be hashed at all (gone, or a tree that is now a file)
/// is STALE and not skipped: "I could not check" and "it still matches" are
/// the two answers a freshness gate may never confuse, which is the whole
/// defect issue 1419 is about one layer up.
pub fn stale_recorded_inputs(root: &Path, inputs: &[RecordedInput]) -> Vec<StaleInput> {
    let mut out = Vec::new();
    for input in inputs {
        let path = root.join(&input.path);
        let current = match recompute_digest(&path, &input.digest) {
            Ok(d) => d,
            Err(why) => why,
        };
        if current != input.digest {
            out.push(StaleInput {
                role: input.role.clone(),
                path: input.path.clone(),
                recorded: input.digest.clone(),
                current,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 2608 — a failed probe fails the command and names the node, its
    /// first error and where the full error is; the line a reader needs is the
    /// cause, not the `failed for` header above it.
    #[test]
    fn a_failed_probe_is_an_error_naming_node_and_cause() {
        let report = RefreshReport {
            failed: vec![ProbeFailure::new(
                "talker_pkg::talker".into(),
                "metadata probe build failed for `talker_pkg::talker` (exit 2):\n  \
                 Compiling zpico-sys v0.6.0\n  error: failed to run custom build command \
                 for `zpico-sys v0.6.0`",
                Some(PathBuf::from("m/talker.json.unprobeable")),
            )],
            ..Default::default()
        };
        let err = format!(
            "{:#}",
            report
                .check_failures(ProbeFailurePolicy::Refuse)
                .unwrap_err()
        );
        assert!(err.contains("1 metadata probe(s) failed"), "{err}");
        assert!(err.contains("talker_pkg::talker: "), "{err}");
        assert!(
            err.contains("error: failed to run custom build command"),
            "{err}"
        );
        assert!(err.contains("m/talker.json.unprobeable"), "{err}");
        assert!(!err.contains("no producer"), "{err}");
    }

    /// Issue 2608 — the negative control: a component with no producer, and a
    /// deploy-bound example whose host probe failed (#0288's designed
    /// fallback), are reported and NOT fatal.
    #[test]
    fn no_producer_and_deploy_bound_degrade_are_not_failures() {
        let report = RefreshReport {
            unsupported: vec!["pkg::node (no producer)".into()],
            degraded: vec!["ex::talker (deploy-bound probe failed: x)".into()],
            ..Default::default()
        };
        assert!(report.check_failures(ProbeFailurePolicy::Refuse).is_ok());
        assert!(report.check_failures(ProbeFailurePolicy::Warn).is_ok());
        assert_eq!(report.failure_summary(), None);
    }

    /// Issue 2680 -- a component dropped because a workspace DEPENDENCY the
    /// probe added could not configure is a failure like any other: it names
    /// the dependency and the CMake error, and the message still closes with
    /// the probe-args note, since a path such a dependency needs goes in the
    /// probe's one `[image_defaults.build] cmake_args`.
    #[test]
    fn a_dependency_blamed_failure_closes_with_the_probe_args_note() {
        use crate::orchestration::metadata_probe_cmake::{PROBE_ARGS_RULE, blame_reason};
        let why = blame_reason(
            Some("autoware_controller_libs"),
            "metadata probe configure failed for `workspace` (exit 1):\n\
             CMake Error at /ws/src/autoware/CMakeLists.txt:3 (find_package):\n\
               Could not find a package configuration file provided by \"Eigen3\"",
        );
        let report = RefreshReport {
            failed: vec![ProbeFailure::new(
                "controller_pkg::controller".into(),
                &why,
                None,
            )],
            ..Default::default()
        };
        let err = format!(
            "{:#}",
            report
                .check_failures(ProbeFailurePolicy::Refuse)
                .unwrap_err()
        );
        assert!(err.contains("controller_pkg::controller"), "{err}");
        assert!(
            err.contains("workspace dependency `autoware_controller_libs`"),
            "{err}"
        );
        assert!(
            err.ends_with(&format!("Note: {PROBE_ARGS_RULE}.")),
            "the probe-args note closes the message:\n{err}"
        );
    }

    fn one_failure() -> ProbeFailure {
        ProbeFailure::new("p::n".into(), "error: boom", None)
    }

    /// Issue 2608 — under `warn`, a failure beside a probe that worked is
    /// reported, not fatal, and the summary carries the count.
    #[test]
    fn warn_reports_a_partial_failure_and_counts_it() {
        let report = RefreshReport {
            rebuilt: vec![PathBuf::from("ok.json")],
            failed: vec![one_failure()],
            ..Default::default()
        };
        assert!(report.check_failures(ProbeFailurePolicy::Warn).is_ok());
        let line = report.failure_summary().expect("a summary");
        assert!(line.starts_with("1 metadata probe(s) FAILED"), "{line}");
        assert!(report.check_failures(ProbeFailurePolicy::Refuse).is_err());
    }

    /// GitHub #7684, kept by #7683 D6 -- the failed probe of one launch
    /// variant is refused under `warn` too, even beside a probe that worked:
    /// the default sizes it would keep are known to be wrong for the images
    /// that variant serves. The failure names the variant and what it serves.
    /// A component launched with one value set fails as an ordinary failure,
    /// still the warning above.
    #[test]
    fn a_launch_variant_probe_failure_is_refused_under_warn() {
        let dir = tmp("variant-failure-pkg");
        let decl = probeable_decl(&dir, ComponentLanguage::Cpp);
        let exec = decl
            .config
            .linkage
            .resolved_executable(&decl.config.component);
        let split = SeedModels::for_test(&[
            ("demo_pkg", &exec, "/a/talker", &[("ctrl_period", "0.03")]),
            ("demo_pkg", &exec, "/b/talker", &[("ctrl_period", "0.25")]),
        ]);
        let seeding = seeding_of(&split, &decl);
        assert!(seeding.is_split(), "{seeding:?}");
        let units = probe_units(&decl, None, &seeding);
        assert_eq!(units.len(), 2);
        let failed = ProbeFailure::of_unit("demo_pkg::talker", "error: boom", None, &units[1]);
        assert!(failed.launch_variant);
        let report = RefreshReport {
            rebuilt: vec![PathBuf::from("ok.json")],
            failed: vec![failed, one_failure()],
            ..Default::default()
        };
        let err = format!(
            "{:#}",
            report.check_failures(ProbeFailurePolicy::Warn).unwrap_err()
        );
        let v = units[1].variant.as_ref().unwrap();
        assert!(
            err.contains("of a launch variant failed")
                && err.contains(&format!("demo_pkg::talker (launch variant {}", v.id))
                && err.contains(&v.serves[0].instance)
                && !err.contains("p::n"),
            "{err}"
        );

        // One value set: an ordinary failure, still a warning.
        let one =
            SeedModels::for_test(&[("demo_pkg", &exec, "/a/talker", &[("ctrl_period", "0.03")])]);
        let units = probe_units(&decl, None, &seeding_of(&one, &decl));
        let plain = RefreshReport {
            rebuilt: vec![PathBuf::from("ok.json")],
            failed: vec![ProbeFailure::of_unit(
                "demo_pkg::talker",
                "error: boom",
                None,
                &units[0],
            )],
            ..Default::default()
        };
        assert!(plain.check_failures(ProbeFailurePolicy::Warn).is_ok());
    }

    /// Issue 2608's minimum — a run where EVERY probe failed refuses even
    /// under `warn`.
    #[test]
    fn warn_refuses_when_every_probe_failed() {
        let report = RefreshReport {
            failed: vec![one_failure(), one_failure()],
            ..Default::default()
        };
        let err = format!(
            "{:#}",
            report.check_failures(ProbeFailurePolicy::Warn).unwrap_err()
        );
        assert!(err.contains("2 metadata probe(s) failed"), "{err}");
        assert!(
            err.contains("No probe in this workspace succeeded"),
            "{err}"
        );
    }

    #[test]
    fn the_policy_reads_only_its_two_words() {
        assert_eq!(
            ProbeFailurePolicy::parse(None).unwrap(),
            ProbeFailurePolicy::Warn
        );
        assert_eq!(
            ProbeFailurePolicy::parse(Some("")).unwrap(),
            ProbeFailurePolicy::Warn
        );
        assert_eq!(
            ProbeFailurePolicy::parse(Some("refuse")).unwrap(),
            ProbeFailurePolicy::Refuse
        );
        assert!(ProbeFailurePolicy::parse(Some("strict")).is_err());
    }

    /// A probe configure that fails CMake's compiler check records CMake's
    /// error, not just the `failed for `workspace`` header — the shape CI
    /// printed as an empty "last error" for a ThreadX and a NuttX leaf.
    #[test]
    fn a_cmake_configure_error_is_the_recorded_reason() {
        let why = "metadata probe configure failed for `workspace` (exit 1):\n\
                   -- The C compiler identification is GNU 13.2.1\n\n\
                   CMake Error at /usr/share/cmake-3.22/Modules/CMakeTestCCompiler.cmake:69 (message):\n  \
                   The C compiler\n\n    \"/opt/arm-none-eabi-gcc\"\n\n  \
                   is not able to compile a simple test program.\n";
        let line = first_error_line(why);
        assert!(line.contains("CMake Error at"), "got {line:?}");
    }

    /// A scratch checkout with one closure crate, committed.
    fn closure_checkout(name: &str) -> PathBuf {
        let root = tmp(name);
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write(PROBE_SOURCE_DIRS, "crates/core\n");
        write("crates/core/Cargo.toml", "[package]\nname = \"core\"\n");
        write("crates/core/src/lib.rs", "pub fn f() {}\n");
        write(".gitignore", "*.ignored\n");
        for args in [&["init", "-q"][..], &["add", "-A"][..]] {
            let ok = nros_build_paths::git_env::nros_git_command("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        }
        root
    }

    #[test]
    fn the_closure_digest_ignores_what_a_concurrent_build_writes() {
        let root = closure_checkout("closure-ignored");
        let before = probe_closure_digest(&root).expect("a digest");
        // What a build writes beside the sources: an ignored file, and a
        // file under a build-output dir. Neither is a source.
        std::fs::write(root.join("crates/core/scratch.ignored"), "x").unwrap();
        std::fs::create_dir_all(root.join("crates/core/target/debug")).unwrap();
        std::fs::write(root.join("crates/core/target/debug/out"), "x").unwrap();
        // A byte-identical rewrite of a source.
        std::fs::write(root.join("crates/core/src/lib.rs"), "pub fn f() {}\n").unwrap();
        assert_eq!(
            probe_closure_digest(&root).as_deref(),
            Some(before.as_str())
        );
    }

    #[test]
    fn the_closure_digest_moves_with_a_real_source() {
        let root = closure_checkout("closure-moves");
        let before = probe_closure_digest(&root).expect("a digest");
        // An untracked file git does not ignore is a source someone is about
        // to add: a `mod` can name it, so the probe compiles it.
        std::fs::write(root.join("crates/core/src/new.rs"), "pub fn g() {}\n").unwrap();
        let added = probe_closure_digest(&root).expect("a digest");
        assert_ne!(added, before, "a new source did not move the key");
        std::fs::write(root.join("crates/core/src/lib.rs"), "pub fn f2() {}\n").unwrap();
        let edited = probe_closure_digest(&root).expect("a digest");
        assert_ne!(edited, added, "an edited source did not move the key");
    }

    #[test]
    fn outside_a_checkout_the_closure_digest_walks() {
        let root = tmp("closure-no-git");
        std::fs::create_dir_all(root.join("crates/core/src")).unwrap();
        std::fs::create_dir_all(root.join(PROBE_SOURCE_DIRS).parent().unwrap()).unwrap();
        std::fs::write(root.join(PROBE_SOURCE_DIRS), "crates/core\n").unwrap();
        std::fs::write(root.join("crates/core/src/lib.rs"), "pub fn f() {}\n").unwrap();
        let before = probe_closure_digest(&root).expect("a walked digest");
        std::fs::write(root.join("crates/core/src/lib.rs"), "pub fn f2() {}\n").unwrap();
        assert_ne!(
            probe_closure_digest(&root).expect("a walked digest"),
            before
        );
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = crate::test_support::scratch_dir(&format!("md-refresh-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir
    }

    /// GitHub #6805 -- the launch's nodes and what it gives them move the
    /// digest; the contract's half of a model does not.
    #[test]
    fn launch_nodes_digest_moves_with_the_launch_and_not_the_contract() {
        let dir = tmp("launch-nodes-digest");
        let model = dir.join("m.yaml");
        let of = |nodes: &str, rest: &str| {
            let text = format!("meta: {{ version: 6 }}\nstructure:\n  nodes:\n{nodes}{rest}");
            std::fs::write(&model, text).unwrap();
            launch_nodes_digest(&model).unwrap()
        };
        let a = "    /a: { scope: s.launch.xml, pkg: p, exec: a }\n";
        let b = "    /b: { scope: s.launch.xml, pkg: p, exec: b }\n";
        let one = of(a, "");
        assert!(one.starts_with("launch-nodes:/a#"), "{one}");
        let two = of(&format!("{a}{b}"), "");
        assert!(two.starts_with("launch-nodes:/a,/b#"), "{two}");
        // What the launch gives a node.
        let params = a.replace("exec: a", "exec: a, params: { rate: !int 5 }");
        let params = params.replace("!int ", "");
        assert_ne!(of(&params, ""), one);
        // The contract's label, and an include the node moved to.
        let labelled = a.replace("exec: a", "exec: a, criticality: high");
        assert_eq!(of(&labelled, ""), one);
        assert_eq!(of(&a.replace("s.launch.xml", "t.launch.xml"), ""), one);

        // Through the freshness path, an added node is stale and is named.
        of(&format!("{a}{b}"), "");
        let stale = stale_recorded_inputs(
            &dir,
            &[RecordedInput {
                role: "launch_nodes".into(),
                path: "m.yaml".into(),
                digest: one,
            }],
        );
        assert_eq!(stale.len(), 1);
        assert!(stale[0].line().contains("/b"), "{}", stale[0].line());
    }

    /// Issue 1680 -- the census's `capabilities` digest moves with the axes
    /// and with nothing else in the file.
    #[test]
    fn capabilities_digest_moves_with_the_axes_and_nothing_else() {
        let dir = tmp("capabilities-digest");
        let st = dir.join("system.toml");
        let base = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n";
        std::fs::write(&st, base).unwrap();
        let none = capabilities_digest(&st).unwrap();
        // phase-556 W13 -- no feature is the stock node interfaces.
        assert_eq!(none, "capabilities:param_services,rosout,sim_time");

        // The `[census]` policy and waivers live in the same file and are
        // applied TO the census; editing them must not stale it.
        std::fs::write(
            &st,
            format!("{base}\n[census]\non_missing = \"warn\"\non_stale = \"warn\"\n"),
        )
        .unwrap();
        assert_eq!(capabilities_digest(&st).unwrap(), none);

        // Both spellings of an axis read the same way the build reads them.
        std::fs::write(
            &st,
            base.replace(
                "domain_id = 0\n",
                "domain_id = 0\nfeatures = [\"lifecycle\", \"param_services\"]\n",
            ),
        )
        .unwrap();
        let listed = capabilities_digest(&st).unwrap();
        assert_eq!(
            listed,
            "capabilities:param_services,lifecycle,rosout,sim_time"
        );
        std::fs::write(&st, format!("{base}\n[safety]\nenabled = true\n")).unwrap();
        assert_eq!(
            capabilities_digest(&st).unwrap(),
            "capabilities:safety,param_services,rosout,sim_time"
        );

        // And through the freshness path: recorded under none, read after the
        // edit, it is STALE and the line names both axis sets.
        let stale = stale_recorded_inputs(
            &dir,
            &[RecordedInput {
                role: "capabilities".into(),
                path: "system.toml".into(),
                digest: none.clone(),
            }],
        );
        assert_eq!(stale.len(), 1, "{stale:?}");
        assert!(
            stale[0].line().contains("now capabilities:safety"),
            "{}",
            stale[0].line()
        );

        // A file that no longer parses is STALE, never "unchanged".
        std::fs::write(&st, "not = [toml").unwrap();
        assert_eq!(
            stale_recorded_inputs(
                &dir,
                &[RecordedInput {
                    role: "capabilities".into(),
                    path: "system.toml".into(),
                    digest: none,
                }],
            )
            .len(),
            1
        );
    }

    /// A probe-ready declaration in `dir`, carrying `language`.
    fn probeable_decl(dir: &Path, language: ComponentLanguage) -> ComponentDeclaration {
        use crate::orchestration::config::{
            ComponentConfig, ComponentLinkage, ComponentMetadataConfig, ComponentOverrides,
        };
        ComponentDeclaration {
            package_root: dir.to_path_buf(),
            manifest_path: dir.join("nros.toml"),
            class: Some("demo_pkg::Talker".into()),
            crate_name: None,
            deploy_bound: false,
            header: None,
            factory: false,
            shape: None,
            library_target: Some("demo_pkg".into()),
            config: ComponentConfig {
                version: 1,
                package: "demo_pkg".into(),
                component: "demo_pkg::talker".into(),
                class: Some("demo_pkg::Talker".into()),
                language,
                linkage: ComponentLinkage::default(),
                metadata: ComponentMetadataConfig {
                    source_metadata: "metadata/talker.json".into(),
                    generated_by: None,
                },
                overrides: ComponentOverrides::default(),
            },
        }
    }

    // phase-566 W4.
    /// A Rust component is seeded by the C/C++ rule: one launch instance seeds
    /// it, the seed digest joins its probe key (so a param-file edit re-probes
    /// it and the sizing join skips its old sidecar), and the cargo harness is
    /// handed the same values. Instances that disagree take D2's path.
    #[test]
    fn a_rust_component_is_seeded_by_the_c_and_cpp_rule() {
        let root = fake_nano_ros("rust-seeds-root");
        let dir = tmp("rust-seeds-pkg");
        let decl = probeable_decl(&dir, ComponentLanguage::Rust);
        let exec = decl
            .config
            .linkage
            .resolved_executable(&decl.config.component);

        let one = SeedModels::for_test(&[("demo_pkg", &exec, "/talker", &[("period_ms", "20")])]);
        let seeding = seeding_of(&one, &decl);
        assert!(
            matches!(seeding, Seeding::Seeded { .. }),
            "one instance seeds a Rust component: {seeding:?}"
        );
        let unseeded = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        let seeded = component_probe_key(&dir, Some(&root), &seeding).expect("keyed");
        assert_ne!(seeded, unseeded, "the seed digest is in the key");
        assert!(seeded.starts_with(&unseeded), "{seeded} extends {unseeded}");
        let unit = |s: &Seeding| probe_units(&decl, Some(&root), s).remove(0);
        let opts = build_options(&decl, &root, &dir.join("probe"), &unit(&seeding));
        assert_eq!(
            opts.seeds,
            vec![("period_ms".to_string(), "20".to_string())],
            "the harness gets the values the key names"
        );

        // No instance: the key and the harness are what they were before W4.
        let none = SeedModels::for_test(&[]);
        assert_eq!(seeding_of(&none, &decl), Seeding::None);
        assert_eq!(
            component_probe_key(&dir, Some(&root), &Seeding::None).as_deref(),
            Some(unseeded.as_str())
        );
        assert!(
            build_options(&decl, &root, &dir.join("probe"), &unit(&Seeding::None))
                .seeds
                .is_empty()
        );

        // GitHub #7683 -- differing instances: one fully seeded probe per
        // launch variant, each its own harness writing its own sidecar under
        // its own key; no key is left to its declaration default.
        let partial = SeedModels::for_test(&[
            (
                "demo_pkg",
                &exec,
                "/a/talker",
                &[("period_ms", "20"), ("gain", "1")],
            ),
            (
                "demo_pkg",
                &exec,
                "/b/talker",
                &[("period_ms", "20"), ("gain", "2")],
            ),
        ]);
        let seeding = seeding_of(&partial, &decl);
        assert!(seeding.is_split(), "{seeding:?}");
        let units = probe_units(&decl, Some(&root), &seeding);
        assert_eq!(units.len(), 2);
        let top = decl.source_metadata_path();
        let mut harnesses = std::collections::BTreeSet::new();
        for u in &units {
            let o = build_options(&decl, &root, &dir.join("probe"), u);
            assert_eq!(o.seeds.len(), 2, "fully seeded: {:?}", o.seeds);
            let v = u.variant.as_ref().unwrap();
            assert_eq!(
                o.output_path,
                crate::orchestration::source_metadata::variant_sidecar_path(&top, &v.id)
            );
            assert_eq!(
                u.key,
                variant_probe_key(&dir, Some(&root), v),
                "each variant is keyed by its own values"
            );
            assert_ne!(u.key, component_probe_key(&dir, Some(&root), &seeding));
            harnesses.insert(o.harness_dir);
        }
        assert_eq!(harnesses.len(), 2, "one harness per variant");
    }

    /// Issue 1528 — the probe's language is decided by an exhaustive match,
    /// and the two reachable answers are unchanged.
    ///
    /// The negative direction is the point: C still probes as `c` and C++ as
    /// `cpp`. What the wildcard used to cover in addition was `Rust`, which
    /// the caller's `language != Rust` guard has always excluded — so the
    /// refusal changes nothing that runs, and makes a fourth `Language`
    /// variant a compile error here instead of a silent C++ probe.
    #[test]
    fn the_probe_language_is_decided_with_no_wildcard() {
        let dir = tmp("probe-lang");
        let nano_ros = dir.join("nano-ros");
        let probe_root = dir.join("probe");

        for language in [ComponentLanguage::C, ComponentLanguage::Cpp] {
            let opts = cpp_probe_options(
                &probeable_decl(&dir, language),
                Some(&nano_ros),
                &probe_root,
                &Seeding::None,
                Some(&[]),
            )
            .unwrap_or_else(|why| panic!("{language:?} must be probeable: {why}"))
            .unwrap_or_else(|| panic!("{language:?}: no sidecar exists, so a probe is needed"));
            assert_eq!(opts.len(), 1, "one probe for a component nothing launches");
            assert_eq!(opts[0].0.language, language, "{language:?}");
        }

        let why = cpp_probe_options(
            &probeable_decl(&dir, ComponentLanguage::Rust),
            Some(&nano_ros),
            &probe_root,
            &Seeding::None,
            Some(&[]),
        )
        .expect_err("a Rust component has no cmake probe — it has the cargo harness");
        assert!(
            why.contains("cargo metadata harness"),
            "the refusal must say where a Rust component is produced instead: {why}"
        );
    }

    /// GitHub #7195 -- a workspace `nros-codegen.toml` decides the message
    /// types the probe compiles, so adding or editing one moves the key, and
    /// the stale reason names it. The workspace file sits outside the package,
    /// where the package's source digest cannot see it: a bound added there
    /// left a probe that had failed on the unbounded type cached as current.
    #[test]
    fn a_workspace_codegen_config_is_a_probe_input() {
        let root = fake_nano_ros("bounds-root");
        let ws = tmp("bounds-ws");
        let dir = ws.join("src/pkg");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "// the component\n").unwrap();
        let before = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        std::fs::write(
            ws.join("nros-codegen.toml"),
            "[fields]\n\"std_msgs/String.data\" = 32\n",
        )
        .unwrap();
        let bounded = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        assert_ne!(before, bounded, "adding a bound must re-probe");
        assert!(bounded.contains(":bounds="), "{bounded}");
        std::fs::write(
            ws.join("nros-codegen.toml"),
            "[fields]\n\"std_msgs/String.data\" = 64\n",
        )
        .unwrap();
        let edited = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        assert_ne!(bounded, edited, "editing a bound must re-probe");

        let decl = probeable_decl(&dir, ComponentLanguage::C);
        let sidecar = decl.source_metadata_path();
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&sidecar, sidecar_body("demo_pkg::talker", false)).unwrap();
        stamp_provenance(&sidecar, &bounded).unwrap();
        let why = stale_key_attribution(&sidecar, &dir, Some(&root), None);
        assert!(why.starts_with("message field bounds: recorded"), "{why}");
    }

    /// Issue 2435 -- a fresh sidecar is not a current probe when the probe's
    /// build is gone: the bound tables the message-bound seeds read live there,
    /// and `rm -rf build` removes them while the sidecar (in the source tree)
    /// survives. With the probe's build present, the same sidecar is current.
    /// Issue 2720 -- a stale sidecar names the input that moved, with both
    /// values, and a key the reader cannot compute says why. A recorded key
    /// splits back into the same fields the key is built from.
    #[test]
    fn a_stale_sidecar_names_the_input_that_moved() {
        let root = fake_nano_ros("attr-root");
        let dir = tmp("attr-pkg");
        std::fs::write(dir.join("src/lib.rs"), "// the component\n").unwrap();
        let decl = probeable_decl(&dir, ComponentLanguage::C);
        let sidecar = decl.source_metadata_path();
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&sidecar, sidecar_body("demo_pkg::talker", false)).unwrap();
        let key = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        let fields = split_recorded_key(&key).expect("a key splits into its fields");
        let parts = probe_inputs_parts(&dir, Some(&root));
        for ((label, now), was) in parts.iter().zip(fields.iter()) {
            assert_eq!(now.as_deref().unwrap(), was, "{label}");
        }
        assert_eq!(fields[6], "", "an unseeded key has no seeding field");
        assert_eq!(fields[5], "", "no nros-codegen.toml, no bounds field");
        // A seeded key splits too, the seed digest in its own field.
        let seeded_key = format!("{key}:sha256:00ff");
        let f = split_recorded_key(&seeded_key).expect("a seeded key splits");
        assert_eq!(f[6], ":sha256:00ff");
        assert_eq!(f[4], fields[4], "deps unchanged by the seed suffix");
        // GitHub #7195 -- and a key with message bounds, beside a seed.
        let bounded = format!("{key}:bounds=00000000000000ff:sha256:00ff");
        let f = split_recorded_key(&bounded).expect("a bounded key splits");
        assert_eq!(f[5], ":bounds=00000000000000ff");
        assert_eq!(f[6], ":sha256:00ff");
        assert_eq!(f[4], fields[4], "deps unchanged by the bounds field");

        // The planning stamp the sidecar was written under is not this CLI's.
        let old = key.replacen(env!("NROS_CLI_PLANNING_STAMP"), "0123456789abcdef", 1);
        stamp_provenance(&sidecar, &old).unwrap();
        let why = stale_key_attribution(&sidecar, &dir, Some(&root), None);
        assert!(
            why.starts_with("CLI planning stamp: recorded `0123456789abcdef`"),
            "{why}"
        );
        assert!(
            !why.contains("component sources"),
            "only the moved input: {why}"
        );

        // The component's own source moved.
        stamp_provenance(&sidecar, &key).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "// edited\n").unwrap();
        let why = stale_key_attribution(&sidecar, &dir, Some(&root), None);
        assert!(
            why.starts_with("component sources: recorded `fnv1a64:"),
            "{why}"
        );

        // No nano-ros checkout: the reader cannot compute a key at all.
        let why = stale_key_attribution(&sidecar, &dir, None, None);
        assert!(why.contains("no nano-ros checkout resolved"), "{why}");
    }

    #[test]
    fn a_fresh_sidecar_without_the_probe_build_is_probed_again() {
        let root = fake_nano_ros("probe-build-root");
        let dir = tmp("probe-build-pkg");
        std::fs::write(dir.join("src/lib.rs"), "// the component\n").unwrap();
        let decl = probeable_decl(&dir, ComponentLanguage::C);
        let sidecar = decl.source_metadata_path();
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&sidecar, sidecar_body("demo_pkg::talker", false)).unwrap();
        let key = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        stamp_provenance(&sidecar, &key).unwrap();
        assert!(sidecar_is_fresh(&sidecar, &key));

        let probe_root = dir.join("probe");
        let needed = ["std_msgs".to_string()];
        let probe = |label: &str| {
            cpp_probe_options(
                &decl,
                Some(&root),
                &probe_root,
                &Seeding::None,
                Some(&needed),
            )
            .expect("probeable")
            .is_some()
            .then_some(())
            .ok_or(label.to_string())
        };
        assert!(
            probe("none").is_ok(),
            "no probe build here, so its bound tables are missing: the component must be probed"
        );

        let build =
            crate::orchestration::metadata_probe_cmake::probe_dir_for_workspace(&probe_root)
                .join("build");
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(build.join("CMakeCache.txt"), "# configured\n").unwrap();
        // Issue 2721 -- a cache alone is a configure that STARTED here: a
        // failed build, or a removed `nros-codegen/`, leaves it behind.
        assert!(
            probe("cache only").is_ok(),
            "a CMake cache without the probe's outputs must not read as current"
        );
        std::fs::write(build.join("nros-metadata.json"), "{}").unwrap();
        assert!(
            probe("no table").is_ok(),
            "the aggregate without the bound table a seed reads must not read as current"
        );
        let table = build
            .join("nros-codegen/nano_ros_cpp/std_msgs")
            .join(rosidl_codegen::INVENTORY_JSON_NAME);
        std::fs::create_dir_all(table.parent().unwrap()).unwrap();
        std::fs::write(&table, "{}").unwrap();
        assert!(
            probe("all present").is_err(),
            "fresh sidecar, and the probe's outputs present: nothing to do"
        );
        // An unresolvable closure is never current.
        assert!(
            cpp_probe_options(&decl, Some(&root), &probe_root, &Seeding::None, None)
                .expect("probeable")
                .is_some()
        );
    }

    /// Issue 2280 -- a C/C++ package that is its own west application
    /// (`find_package(Zephyr)` in its CMakeLists.txt) is never handed to the
    /// host CMake probe, which would print Zephyr's "BOARD is not being
    /// defined" and fail the whole batch. An ament package, and a CMakeLists
    /// that names Zephyr only in a comment, still probe.
    #[test]
    fn a_west_application_is_not_handed_to_the_host_cmake_probe() {
        let dir = tmp("probe-west-leaf");
        let nano_ros = dir.join("nano-ros");
        let probe_root = dir.join("probe");
        let cmake = dir.join("CMakeLists.txt");

        std::fs::write(
            &cmake,
            "cmake_minimum_required(VERSION 3.20)\n\
             find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})\n\
             project(talker)\n",
        )
        .unwrap();
        for language in [ComponentLanguage::C, ComponentLanguage::Cpp] {
            let why = cpp_probe_options(
                &probeable_decl(&dir, language),
                Some(&nano_ros),
                &probe_root,
                &Seeding::None,
                Some(&[]),
            )
            .expect_err("a west application cannot be configured for the host");
            assert!(
                why.contains("find_package(Zephyr)") && why.contains("census"),
                "the refusal names the cause and what sizes the leaf instead: {why}"
            );
        }

        for text in [
            "cmake_minimum_required(VERSION 3.20)\nfind_package(ament_cmake REQUIRED)\n",
            "# unlike find_package(Zephyr), this is an ament package\nproject(demo_pkg)\n",
        ] {
            std::fs::write(&cmake, text).unwrap();
            cpp_probe_options(
                &probeable_decl(&dir, ComponentLanguage::Cpp),
                Some(&nano_ros),
                &probe_root,
                &Seeding::None,
                Some(&[]),
            )
            .unwrap_or_else(|why| panic!("an ament package still probes: {why}"))
            .expect("no sidecar exists, so a probe is needed");
        }
    }

    #[test]
    fn negative_cache_round_trip() {
        // #0288 — a deploy-bound probe failure is remembered by source digest,
        // retried when the source changes, and cleared on success.
        let dir = tmp("negcache");
        let sidecar = dir.join("metadata").join("comp.json");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();

        assert!(
            !is_known_unprobeable(&sidecar, "d1", Some(&dir)),
            "no marker yet"
        );

        mark_unprobeable_with_reason(&sidecar, "d1", Some(&dir), None);
        assert!(
            is_known_unprobeable(&sidecar, "d1", Some(&dir)),
            "recorded at d1"
        );
        assert!(
            !is_known_unprobeable(&sidecar, "d2", Some(&dir)),
            "a source change (new digest) must retry, not stay skipped"
        );

        clear_unprobeable(&sidecar);
        assert!(
            !is_known_unprobeable(&sidecar, "d1", Some(&dir)),
            "a successful probe / fix clears the marker so it stops shadowing"
        );
    }

    /// issue 1469 — the marker carries the reason, and carrying it must not
    /// change what the marker is FOR. The skip never re-attempts, so a marker
    /// that records no cause makes the compiler error unreachable from any
    /// number of syncs.
    #[test]
    fn a_marker_records_why_and_still_keys_on_the_digest() {
        let dir = tmp("negcache-reason");
        let sidecar = dir.join("metadata").join("comp.json");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();

        let log = "metadata probe build failed for `pkg::comp` (exit 2):\n\
                   \x20  Compiling nano-ros-cpp-ffi-nav_msgs v0.0.0\n\
                   error[E0428]: the name `builtin_interfaces_msg_time_t` is defined multiple times\n\
                   \x20 --> src/../../../pkg/nano_ros_cpp/…/types.rs:19:1\n";
        mark_unprobeable_with_reason(&sidecar, "d1", Some(&dir), Some(log));

        assert!(
            is_known_unprobeable(&sidecar, "d1", Some(&dir)),
            "the key is the FIRST LINE, so a reason must not break the skip"
        );
        assert!(
            !is_known_unprobeable(&sidecar, "d2", Some(&dir)),
            "a source change must still retry"
        );
        let why = recorded_unprobeable_reason(&sidecar).expect("a reason was recorded");
        assert_eq!(
            why, "error[E0428]: the name `builtin_interfaces_msg_time_t` is defined multiple times",
            "the recorded line must be the one that says what is wrong, not the frame around it"
        );

        // A marker with no reason still skips, and honestly reports that it
        // knows no reason (the `root:` line is not a reason).
        mark_unprobeable_with_reason(&sidecar, "d1", Some(&dir), None);
        assert!(
            is_known_unprobeable(&sidecar, "d1", Some(&dir)),
            "reason-less still matches"
        );
        assert_eq!(
            recorded_unprobeable_reason(&sidecar),
            None,
            "no reason recorded must read as None, never as an empty one"
        );
    }

    /// Issue 1593 — a marker records the tree its probe COMPILED, and is
    /// honoured only by a sync keyed on that tree. The key alone described the
    /// tree the CLI asked for, so a failure compiled against checkout B and
    /// keyed on checkout A skipped A's probe for ever.
    #[test]
    fn a_marker_from_another_compile_root_is_never_honoured() {
        let dir = tmp("negcache-root");
        let a = dir.join("checkout-a");
        let b = dir.join("checkout-b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let sidecar = dir.join("metadata").join("comp.json");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();

        // The probe build dir compiled B; this sync's key is A's.
        mark_unprobeable_with_reason(&sidecar, "kA", Some(&b), Some("error: from B"));
        assert!(
            !is_known_unprobeable(&sidecar, "kA", Some(&a)),
            "B's failure must not stand for a probe that never ran against A"
        );
        assert!(
            is_known_unprobeable(&sidecar, "kA", Some(&b)),
            "B's own sync honours it"
        );
        assert_eq!(
            recorded_unprobeable_reason(&sidecar).as_deref(),
            Some("error: from B"),
            "the root line is not mistaken for the reason"
        );

        // A marker written before the rule (key + reason, no root) is not
        // honoured: it cannot say which tree failed.
        std::fs::write(unprobeable_marker(&sidecar), "kA\nerror: legacy\n").unwrap();
        assert!(
            !is_known_unprobeable(&sidecar, "kA", Some(&a)),
            "legacy marker"
        );

        // And no root, no marker at all.
        clear_unprobeable(&sidecar);
        mark_unprobeable_with_reason(&sidecar, "kA", None, Some("error: x"));
        assert!(
            !unprobeable_marker(&sidecar).exists(),
            "rootless marker written"
        );
    }

    /// Issue 2097 -- a probe that failed because a source was not provisioned
    /// leaves no marker, so the sync after `nros setup --source` probes again.
    /// The text is the island's real failure (zpico-sys's build script, inside
    /// the C/C++ batch's cmake log). A compile error beside it still records.
    #[test]
    fn an_unprovisioned_source_failure_leaves_no_marker() {
        let dir = tmp("negcache-unprovisioned");
        let sidecar = dir.join("metadata").join("comp.json");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();

        let log = "metadata probe build failed for `autoware_mrm_handler::mrm_handler` (exit 2):\n\
                   error: failed to run custom build command for `zpico-sys v0.6.0 (/ws/packages/rmw/zenoh/zpico-sys)`\n\
                   \x20 thread 'main' panicked at /ws/packages/rmw/zenoh/nros-zpico-build/src/runner.rs:1731:9:\n\
                   \x20 zenoh-pico source not provisioned at \"/ws/packages/rmw/zenoh/zpico-sys/zenoh-pico\". \
                   Run: nros setup --source zenoh-pico (or git submodule update --init \
                   packages/rmw/zenoh/zpico-sys/zenoh-pico). -- #0390\n";
        assert_eq!(unprovisioned_host_input(log), Some("zenoh-pico"));
        assert_eq!(
            unprovisioned_host_input(
                "harness failed\n  -> a vendored source it resolves is not provisioned -- \
                 run: nros setup --source px4-rs"
            ),
            Some("px4-rs")
        );
        assert_eq!(
            unprovisioned_host_input("error[E0428]: defined twice"),
            None
        );
        assert_eq!(unprovisioned_host_input("nros setup --source "), None);

        // A marker from an earlier genuine failure at the same key must not
        // survive either: the probe that just ran says nothing about it.
        mark_unprobeable_with_reason(&sidecar, "k", Some(&dir), Some("error: real"));
        assert!(is_known_unprobeable(&sidecar, "k", Some(&dir)));
        mark_unprobeable_with_reason(&sidecar, "k", Some(&dir), Some(log));
        assert!(
            !is_known_unprobeable(&sidecar, "k", Some(&dir)),
            "an unprovisioned source is the host's state, outside the key: \
             a marker would skip the probe after `nros setup --source`"
        );
        assert!(!unprobeable_marker(&sidecar).exists());

        // The negative control: a compile error still records.
        mark_unprobeable_with_reason(&sidecar, "k", Some(&dir), Some("error: real"));
        assert!(is_known_unprobeable(&sidecar, "k", Some(&dir)));
    }

    /// The real make log of a C/C++ probe built through a compiler launcher
    /// whose pinned sccache is not installed: the cause names a TOOL remedy and
    /// contains no "error", and the make lines after it say only `Error 127`.
    const MISSING_SCCACHE_LOG: &str = "metadata probe build failed for `pkg::talker` (exit 2):\n\
        [ 29%] Building C object pkg/CMakeFiles/builtin_interfaces__nano_ros_c.dir/duration.c.o\n\
        nano-ros: sccache-no-jobserver: no usable sccache (pinned store copy or host install); \
        run `nros setup --tool sccache`, or configure without the compiler launcher\n\
        gmake[2]: *** [pkg/CMakeFiles/builtin_interfaces__nano_ros_c.dir/build.make:99: duration.c.o] Error 127\n\
        gmake[1]: *** [CMakeFiles/Makefile2:608: pkg/CMakeFiles/builtin_interfaces__nano_ros_c.dir/all] Error 2\n\
        gmake: *** [Makefile:91: all] Error 2\n";

    /// A probe that failed because a TOOL was not provisioned leaves no
    /// marker, exactly as a missing source does: installing the tool changes
    /// nothing the key covers, so a marker outlived the install and every
    /// later sync replayed the old failure over a probe that now passed.
    #[test]
    fn an_unprovisioned_tool_failure_leaves_no_marker() {
        let dir = tmp("negcache-unprovisioned-tool");
        let sidecar = dir.join("metadata").join("comp.json");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();

        assert_eq!(
            unprovisioned_host_input(MISSING_SCCACHE_LOG),
            Some("sccache")
        );
        assert_eq!(unprovisioned_host_input("nros setup --tool "), None);

        mark_unprobeable_with_reason(&sidecar, "k", Some(&dir), Some("error: real"));
        assert!(is_known_unprobeable(&sidecar, "k", Some(&dir)));
        mark_unprobeable_with_reason(&sidecar, "k", Some(&dir), Some(MISSING_SCCACHE_LOG));
        assert!(
            !is_known_unprobeable(&sidecar, "k", Some(&dir)),
            "a missing tool is the host's state, outside the key: a marker \
             would skip the probe after `nros setup --tool`"
        );
        assert!(!unprobeable_marker(&sidecar).exists());
    }

    /// The negative control: a failure of the package's OWN sources is still
    /// cached, so only host provisioning skips the marker. A source-side
    /// failure that merely MENTIONS setup elsewhere (no remedy target) and a
    /// plain compile error in a make log both record.
    #[test]
    fn a_source_side_failure_is_still_cached() {
        let dir = tmp("negcache-source-side");
        let sidecar = dir.join("metadata").join("comp.json");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();

        let compile = "metadata probe build failed for `p::c` (exit 2):\n\
            /ws/src/p/src/c.c:12:5: error: implicit declaration of function 'nros_foo'\n\
            gmake[2]: *** [p/CMakeFiles/c.dir/build.make:76: c.c.o] Error 1\n";
        assert_eq!(unprovisioned_host_input(compile), None);
        mark_unprobeable_with_reason(&sidecar, "k", Some(&dir), Some(compile));
        assert!(is_known_unprobeable(&sidecar, "k", Some(&dir)));
        assert_eq!(
            recorded_unprobeable_reason(&sidecar).as_deref(),
            Some("/ws/src/p/src/c.c:12:5: error: implicit declaration of function 'nros_foo'"),
            "the compiler's line, not make's"
        );
    }

    /// GitHub #7813 -- a progress line that only mentions `nros setup --source`
    /// (the bootstrap's `[setup] fetching <dir> via nros setup --source <name>
    /// ...`) is not the cause. It prints before CMake's own error, and keeping
    /// it recorded a download as the reason the configure failed.
    #[test]
    fn a_setup_progress_line_is_never_the_recorded_error() {
        let log = "metadata probe configure failed for `workspace` (exit 1):\n\
            [setup] fetching packages/rmw/zenoh/zpico-sys/mbedtls via nros setup --source mbedtls ...\n\
            -- The C compiler identification is GNU 11.4.0\n\
            CMake Error at /usr/share/cmake-3.22/Modules/FindPackageHandleStandardArgs.cmake:230 (message):\n  \
            Could NOT find Threads (missing: Threads_FOUND)\n\
            \n\
            -- Configuring incomplete, errors occurred!\n";
        let got = first_error_line(log);
        assert!(got.contains("Could NOT find Threads"), "{got}");
        assert!(!got.contains("[setup]"), "{got}");
        // Nor does it make the failure read as an unprovisioned source, which
        // would drop the marker that holds the full text.
        assert_eq!(unprovisioned_host_input(log), None);
        assert_eq!(
            unprovisioned_host_input(
                "[setup] fetching x via nros setup --source y ...\n\
                 Run: nros setup --source zenoh-pico\n"
            ),
            Some("zenoh-pico")
        );
        // A progress line alone still beats an empty record.
        assert_eq!(
            first_error_line("[setup] fetching x via nros setup --source y ...\n"),
            "[setup] fetching x via nros setup --source y ..."
        );
    }

    /// The recorded reason of a host provisioning failure is the line that
    /// names the remedy, never the probe's bare header: that header was all the
    /// marker held, and its "full error" pointer led to nothing more.
    #[test]
    fn the_recorded_line_of_a_missing_tool_names_the_remedy() {
        let got = first_error_line(MISSING_SCCACHE_LOG);
        assert!(got.contains("nros setup --tool sccache"), "{got}");
        // With no remedy line, make's own failure beats the header.
        let make_only = "metadata probe build failed for `p::c` (exit 2):\n\
            [ 29%] Building C object x.c.o\n\
            gmake[2]: *** [p/build.make:99: x.c.o] Error 127\n";
        assert_eq!(
            first_error_line(make_only),
            "gmake[2]: *** [p/build.make:99: x.c.o] Error 127"
        );
    }

    /// The pick is the ERROR line, and a failure with no error line still
    /// records something rather than nothing.
    #[test]
    fn the_recorded_line_is_the_error_or_the_first_line() {
        assert_eq!(
            first_error_line("a preamble\nerror: static assertion failed: NROS_UNBOUNDED__x\nmore"),
            "error: static assertion failed: NROS_UNBOUNDED__x"
        );
        assert_eq!(
            first_error_line("\n\nmetadata probe run failed for `p::c` (exit 101):\n"),
            "metadata probe run failed for `p::c` (exit 101):"
        );
        assert_eq!(first_error_line(""), "");
        // A link failure keeps the linker's cause, not collect2's summary.
        let link = "metadata probe build failed for `p::c` (exit 2):\n\
            [ 90%] Linking CXX executable probe_p__c\n\
            /usr/bin/ld: CMakeFiles/probe_p__c.dir/probe_p__c.cpp.o: in function `__nros_entry_setup()':\n\
            probe_p__c.cpp:(.text+0x6f): undefined reference to `__nros_c_component_p_create'\n\
            collect2: error: ld returned 1 exit status\n";
        let got = first_error_line(link);
        assert!(
            got.contains("undefined reference to `__nros_c_component_p_create'"),
            "{got}"
        );
        // A CMake error keeps its message, not only its `at <file>:<line>` header.
        let cm = "metadata probe configure failed for `ws` (exit 1):\n\
            CMake Error at /x/cmake/NanoRosPackageXml.cmake:96 (message):\n  \
            nano-ros: project(c_typed_carrier) in /x/CMakeLists.txt\n  \
            does not match the package name `p` in /x/package.xml.\n\
            \n\
            -- Configuring incomplete, errors occurred!\n";
        let got = first_error_line(cm);
        assert!(got.contains("does not match the package name `p`"), "{got}");
        assert!(!got.contains("Configuring incomplete"), "{got}");
        // #6364 -- a blank line INSIDE the message (an empty interpolation) is
        // a paragraph break: the text after it is kept, and the call stack
        // after the block is not.
        let gap = "CMake Error at /x/cmake/NanoRosRmwDispatch.cmake:237 (message):\n  \
            nros_rmw_dispatch: no provider announces rmw 'zenoh'.\n\
            \n  \
            A backend announces itself in its package.xml.\n\
            Call Stack (most recent call first):\n  \
            CMakeLists.txt:4 (nros_rmw_dispatch)\n\
            \n\
            -- Configuring incomplete, errors occurred!\n";
        let got = first_error_line(gap);
        assert!(got.contains("rmw 'zenoh'."), "{got}");
        assert!(got.contains("A backend announces itself"), "{got}");
        assert!(
            !got.contains("Call Stack") && !got.contains("CMakeLists.txt:4"),
            "{got}"
        );
        // At real path lengths the 300-character cap still keeps the mismatch.
        let real = "CMake Error at /mnt/renegade/aeon/nros-wt-orph/cmake/NanoRosPackageXml.cmake:96 (message):\n  \
            nano-ros: project(c_typed_carrier) in\n  \
            /mnt/renegade/aeon/nros-wt-orph/examples/rv-virt-threadx/c/typed-carrier/src/riscv64_threadx_c_typed_carrier/CMakeLists.txt\n  \
            does not match the package name `riscv64_threadx_c_typed_carrier` in\n  \
            /mnt/renegade/aeon/nros-wt-orph/examples/rv-virt-threadx/c/typed-carrier/src/riscv64_threadx_c_typed_carrier/package.xml.\n";
        let got = first_error_line(real);
        assert!(got.contains("project(c_typed_carrier)"), "{got}");
        assert!(got.contains("riscv64_threadx_c_typed_carrier"), "{got}");
        // lld's spelling of the same.
        assert!(
            first_error_line("ld.lld: error: undefined symbol: foo\n")
                .contains("undefined symbol: foo")
        );
        let long = format!("error: {}", "x".repeat(400));
        let got = first_error_line(&long);
        assert!(
            got.chars().count() == 301 && got.ends_with('…'),
            "a marker is a cache entry, not a log: got {} chars",
            got.chars().count()
        );
    }

    /// Issue 1898 — the marker keeps WHY a git dependency could not be got.
    /// The harness's own report is one ~300-character line (a package path in
    /// the middle), so cutting at the cap dropped exactly the root cause.
    #[test]
    fn the_recorded_line_keeps_a_cargo_root_cause_past_the_cap() {
        let path = "/w/runner/_work/nano-ros/nros-fixture-tree/packages/core/nros-macros";
        let why = format!(
            "metadata-mode harness failed (exit 101) for component 'reliable_talker': \
             error: failed to get `ros-launch-manifest-model` as a dependency of package \
             `nros-macros v0.6.0 ({path})` (root cause: failed to resolve address for \
             github.com: Temporary failure in name resolution; class=Net (12))"
        );
        assert!(why.chars().count() > 300, "the case must exceed the cap");
        let got = first_error_line(&why);
        assert!(got.chars().count() <= 301, "{got}");
        assert!(
            got.ends_with("Temporary failure in name resolution; class=Net (12))"),
            "{got}"
        );
        // And a raw cargo stream (a C/C++ probe's captured log) gets its cause
        // appended the same way.
        let raw = "error: failed to get `x` as a dependency of package `y`\n\n\
                   Caused by:\n  failed to load source for dependency `x`\n\n\
                   Caused by:\n  revspec 'v9' not found\n";
        assert_eq!(
            first_error_line(raw),
            "error: failed to get `x` as a dependency of package `y` \
             (root cause: revspec 'v9' not found)"
        );
    }

    #[test]
    fn digest_is_stable_and_content_sensitive() {
        let dir = tmp("digest");
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}").unwrap();
        let first = source_digest(&dir).unwrap();
        assert_eq!(first, source_digest(&dir).unwrap(), "stable across reads");
        std::fs::write(dir.join("src/lib.rs"), "fn b() {}").unwrap();
        assert_ne!(
            first,
            source_digest(&dir).unwrap(),
            "content change moves it"
        );
    }

    /// The whole point of content-addressing: rewriting a file with identical
    /// bytes (what `git pull` / `git stash pop` do to a whole tree) must NOT
    /// invalidate the sidecar.
    #[test]
    fn digest_ignores_mtime_churn() {
        let dir = tmp("mtime");
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}").unwrap();
        let first = source_digest(&dir).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}").unwrap();
        assert_eq!(first, source_digest(&dir).unwrap());
    }

    /// Build output must not feed the digest — otherwise every build
    /// invalidates the sidecar that the build just produced.
    #[test]
    fn digest_skips_build_output_and_the_sidecar_dir() {
        let dir = tmp("skip");
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}").unwrap();
        let before = source_digest(&dir).unwrap();
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::write(dir.join("target/debug/blob"), "junk").unwrap();
        std::fs::create_dir_all(dir.join("metadata")).unwrap();
        std::fs::write(dir.join("metadata/talker.json"), "{}").unwrap();
        assert_eq!(before, source_digest(&dir).unwrap());
    }

    /// phase-463 W4 -- the number restated at the top of this file is the
    /// recorder's own. Read from the recorder's source rather than trusted,
    /// because the two live in workspaces that share no crate.
    #[test]
    fn the_recorder_schema_version_matches_the_recorder() {
        let recorder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../core/nros-metadata/src/node_metadata.rs");
        // Issue 1552 — this crate is built from the checkout, never packaged, so
        // the sibling is always there; its absence is a moved file, and a test
        // that returned here PASSED having compared nothing.
        let text = std::fs::read_to_string(&recorder).unwrap_or_else(|e| {
            panic!(
                "{}: {e} — the recorder moved; update this path",
                recorder.display()
            )
        });
        let declared = text
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("pub const SOURCE_METADATA_SCHEMA_VERSION: u32 = ")?
                    .strip_suffix(';')?
                    .trim()
                    .parse::<u32>()
                    .ok()
            })
            .expect("the recorder declares its schema version");
        assert_eq!(
            declared, RECORDER_SCHEMA_VERSION,
            "the recorder moved to schema {declared}; every census written under \
             {RECORDER_SCHEMA_VERSION} is stale by definition and this constant has to say so"
        );
    }

    /// A fake nano-ros root: a closure list naming `packages/core/probed`, and
    /// that crate plus one the list does NOT name.
    /// Issue 2972 -- the plan the refresh acts on and the configure stamp
    /// asks of a MISSING sidecar, per arm. A deleted C/C++ sidecar is
    /// probed; a failure recorded at THIS source holds the probe off; a marker
    /// from an older source does not.
    #[test]
    fn a_missing_cpp_sidecar_plans_a_probe_unless_a_current_failure_is_recorded() {
        let root = fake_nano_ros("plan-cpp-root");
        let dir = tmp("plan-cpp-pkg");
        std::fs::write(dir.join("src/lib.rs"), "// the component\n").unwrap();
        let decl = probeable_decl(&dir, ComponentLanguage::C);
        let sidecar = decl.source_metadata_path();
        let probe_root = dir.join("probe");
        let host = host_triple();
        let plan = || plan_component(&decl, Some(&root), &host, &probe_root, None, &Seeding::None);
        assert!(!sidecar.exists());
        assert!(
            matches!(plan(), ComponentPlan::CppProbe(_)),
            "no sidecar: the refresh probes it"
        );
        assert!(plan().writes_sidecar());

        let key = component_probe_key(&dir, Some(&root), &Seeding::None).expect("keyed");
        // Issue 3128 -- a failure is recorded against the runtime too.
        let key = negative_key(&key, Some(&root)).expect("runtime keyed");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        mark_unprobeable_with_reason(&sidecar, &key, Some(&root), None);
        assert!(
            matches!(plan(), ComponentPlan::CppKnownFailure(..)),
            "a failure recorded at this source holds the probe off"
        );
        assert!(!plan().writes_sidecar());

        mark_unprobeable_with_reason(&sidecar, "fnv1a64:an-older-source", Some(&root), None);
        assert!(
            plan().writes_sidecar(),
            "a marker from an older source is re-probed, so the sidecar is expected"
        );
    }

    /// The Rust arm: the negative cache holds only for a deploy-bound component,
    /// and only at the source it recorded.
    #[test]
    fn a_missing_rust_sidecar_plans_a_probe_unless_a_current_failure_is_recorded() {
        let root = fake_nano_ros("plan-rust-root");
        let dir = tmp("plan-rust-pkg");
        std::fs::write(dir.join("src/lib.rs"), "// the component\n").unwrap();
        let mut decl = probeable_decl(&dir, ComponentLanguage::Rust);
        decl.deploy_bound = true;
        let sidecar = decl.source_metadata_path();
        let host = host_triple();
        let probe_root = dir.join("probe");
        let plan = || plan_component(&decl, Some(&root), &host, &probe_root, None, &Seeding::None);
        assert!(matches!(plan(), ComponentPlan::RustProbe { .. }));

        let key = probe_inputs_key(&dir, Some(&root)).expect("keyed");
        let key = negative_key(&key, Some(&root)).expect("runtime keyed");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        mark_unprobeable_with_reason(&sidecar, &key, Some(&root), None);
        assert!(matches!(plan(), ComponentPlan::RustKnownFailure(_)));
        assert!(!plan().writes_sidecar());

        mark_unprobeable_with_reason(&sidecar, "fnv1a64:an-older-source", Some(&root), None);
        assert!(plan().writes_sidecar());
        // And with no nano-ros path there is nothing to probe with.
        assert!(matches!(
            plan_component(&decl, None, &host, &probe_root, None, &Seeding::None),
            ComponentPlan::Unsupported(_)
        ));
    }

    fn fake_nano_ros(name: &str) -> PathBuf {
        let root = tmp(name);
        let list = root.join(PROBE_SOURCE_DIRS);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, "# generated\npackages/core/probed\n").unwrap();
        for krate in ["probed", "unprobed"] {
            let src = root.join("packages/core").join(krate).join("src");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("lib.rs"), "pub const IN_PLACE: bool = false;\n").unwrap();
        }
        // Issue 3128 -- a backend for the runtime half of a failure's key.
        let backend = root.join("packages/rmw/zenoh/zpico-sys/c");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("zpico.c"), "/* runtime A */\n").unwrap();
        root
    }

    /// Issue 3128 -- the negative control. A failure recorded against runtime
    /// A is re-probed at runtime B, whichever part of the runtime moved: a
    /// backend source, a nested repository's commit (the zenoh-pico submodule
    /// the defect was about), or the SDK index's pins. And a successful
    /// probe's key does not move with it, so a backend edit re-probes only
    /// what already failed.
    #[test]
    fn a_failure_recorded_against_one_runtime_is_re_probed_at_another() {
        let root = fake_nano_ros("runtime-key-root");
        let dir = tmp("runtime-key-pkg");
        std::fs::write(dir.join("src/lib.rs"), "// the component\n").unwrap();
        let decl = probeable_decl(&dir, ComponentLanguage::C);
        let sidecar = decl.source_metadata_path();
        let probe_root = dir.join("probe");
        let host = host_triple();
        let key = component_probe_key(&dir, Some(&root), &Seeding::None).expect("keyed");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        // The plan reads the memoised digest; this test moves the runtime
        // inside one process, so it records and compares with fresh ones.
        let negative = |root: &Path| {
            format!(
                "{key}:rt={}",
                compute_probe_runtime_digest(root).expect("digest")
            )
        };
        let known = |root: &Path, k: &str| is_known_unprobeable(&sidecar, k, Some(root));

        // A marker keyed the old way, on the probe key alone, is what the
        // defect replayed for ever. It is never honoured now: one re-probe.
        mark_unprobeable_with_reason(&sidecar, &key, Some(&root), Some("error: in zpico.c"));
        assert!(
            matches!(
                plan_component(&decl, Some(&root), &host, &probe_root, None, &Seeding::None),
                ComponentPlan::CppProbe(_)
            ),
            "a failure recorded without the runtime is re-probed"
        );

        let at_a = negative(&root);
        mark_unprobeable_with_reason(&sidecar, &at_a, Some(&root), Some("error: in zpico.c"));
        assert!(known(&root, &at_a), "the same runtime holds the probe off");
        assert!(
            matches!(
                plan_component(&decl, Some(&root), &host, &probe_root, None, &Seeding::None),
                ComponentPlan::CppKnownFailure(..)
            ),
            "the plan honours a failure recorded against this runtime"
        );

        // A backend source moves: runtime B.
        std::fs::write(
            root.join("packages/rmw/zenoh/zpico-sys/c/zpico.c"),
            "/* B */\n",
        )
        .unwrap();
        let at_b = negative(&root);
        assert_ne!(at_a, at_b, "a backend edit moves the runtime");
        assert!(
            !known(&root, &at_b),
            "a failure from runtime A is re-probed at runtime B"
        );
        assert_eq!(
            component_probe_key(&dir, Some(&root), &Seeding::None).as_deref(),
            Some(key.as_str()),
            "the POSITIVE key is unchanged: a backend edit re-probes only failures"
        );

        // A nested repository's commit moves (a submodule bump or drift).
        let sub = root.join("packages/rmw/zenoh/zpico-sys/zenoh-pico");
        std::fs::create_dir_all(&sub).unwrap();
        let git = |args: &[&str]| {
            let ok = nros_build_paths::git_env::nros_git_command("git")
                .arg("-C")
                .arg(&sub)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .expect("git runs")
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(sub.join("types.h"), "struct opts { int a; };\n").unwrap();
        git(&["add", "types.h"]);
        git(&["commit", "-q", "-m", "a"]);
        let at_c1 = compute_probe_runtime_digest(&root).unwrap();
        std::fs::write(
            sub.join("types.h"),
            "struct opts { int a; void *source_info; };\n",
        )
        .unwrap();
        let dirty = compute_probe_runtime_digest(&root).unwrap();
        assert_ne!(
            at_c1, dirty,
            "an uncommitted edit inside the nested repo moves it"
        );
        git(&["commit", "-q", "-am", "b"]);
        let at_c2 = compute_probe_runtime_digest(&root).unwrap();
        assert_ne!(
            at_c1, at_c2,
            "a new commit in the nested repo moves the runtime"
        );

        // The SDK index's pins move.
        std::fs::write(
            root.join("nros-sdk-index.toml"),
            "[tool.x]\nversion = \"1\"\n",
        )
        .unwrap();
        let pinned = compute_probe_runtime_digest(&root).unwrap();
        std::fs::write(
            root.join("nros-sdk-index.toml"),
            "[tool.x]\nversion = \"2\"\n",
        )
        .unwrap();
        assert_ne!(
            pinned,
            compute_probe_runtime_digest(&root).unwrap(),
            "a pin moves it"
        );

        // No backend tree: no runtime digest, so no failure is ever honoured.
        let bare = tmp("runtime-key-bare");
        assert!(compute_probe_runtime_digest(&bare).is_none());
        assert!(negative_key(&key, Some(&bare)).is_none());
    }

    /// Issue 1578 — THE reproduction, at the level the key decides it. A change
    /// to a crate the probe COMPILES must change the key while the component's
    /// own sources stay byte-identical. Before this, the key was the component's
    /// digest alone, so the sidecar read "already current" and a stale
    /// `in_place` was reused.
    #[test]
    fn a_change_to_a_crate_the_probe_compiles_changes_the_key() {
        let root = fake_nano_ros("probe-key-root");
        let pkg = tmp("probe-key-pkg");
        std::fs::write(pkg.join("src/lib.rs"), "// the component\n").unwrap();

        let before = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        // The component is UNTOUCHED; only the probed crate moves.
        std::fs::write(
            root.join("packages/core/probed/src/lib.rs"),
            "pub const IN_PLACE: bool = true;\n",
        )
        .unwrap();
        let after = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        assert_ne!(
            before, after,
            "a change to a crate the probe compiles must re-probe -- this is the \
             `in_place` flip #1578 measured being reused"
        );
    }

    // Issue 2640 -- the launch values a component is probed with are part of
    // its key, so editing a parameter file re-probes; a component no launch
    // names keeps the key it had before seeds existed.
    #[test]
    fn the_launch_values_a_component_is_probed_with_are_in_its_key() {
        let root = fake_nano_ros("probe-key-seeds");
        let pkg = tmp("probe-key-seeds-pkg");
        std::fs::write(pkg.join("src/lib.rs"), "// the component\n").unwrap();
        let base = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        assert_eq!(
            component_probe_key(&pkg, Some(&root), &Seeding::None),
            Some(base.clone())
        );
        let seeded = |v: &str| {
            SeedModels::for_test(&[("p", "e", "/c", &[("ctrl_period_ms", v)])])
                .seeding("p", "e", None)
        };
        let a = component_probe_key(&pkg, Some(&root), &seeded("20")).expect("keyed");
        let b = component_probe_key(&pkg, Some(&root), &seeded("25")).expect("keyed");
        assert!(a.starts_with(&base) && a != base, "{a}");
        assert_ne!(a, b, "another launch value must re-probe");
    }

    /// The other direction: a crate the probe does NOT compile must not re-probe
    /// every component. Over-watch is the safe side, but an unlisted crate is
    /// not over-watch, it is noise -- and the list is what makes the difference
    /// measurable.
    #[test]
    fn a_change_to_a_crate_the_probe_does_not_compile_keeps_the_key() {
        let root = fake_nano_ros("probe-key-unlisted");
        let pkg = tmp("probe-key-unlisted-pkg");
        std::fs::write(pkg.join("src/lib.rs"), "// the component\n").unwrap();

        let before = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        std::fs::write(
            root.join("packages/core/unprobed/src/lib.rs"),
            "pub const IN_PLACE: bool = true;\n",
        )
        .unwrap();
        assert_eq!(before, probe_inputs_key(&pkg, Some(&root)).expect("keyed"));

        // ...and the component's own change still moves it, as it always did.
        std::fs::write(pkg.join("src/lib.rs"), "// the component, edited\n").unwrap();
        assert_ne!(before, probe_inputs_key(&pkg, Some(&root)).expect("keyed"));
    }

    /// No list, or no nano-ros path, is NEVER fresh -- never a key over a
    /// smaller closure. `cli-source-dirs.txt`'s rule for the CLI stamp.
    #[test]
    fn a_missing_closure_list_is_never_fresh() {
        let pkg = tmp("probe-key-nolist-pkg");
        std::fs::write(pkg.join("src/lib.rs"), "// c\n").unwrap();
        let bare = tmp("probe-key-nolist-root");
        assert_eq!(probe_inputs_key(&pkg, Some(&bare)), None, "no list");
        assert_eq!(probe_inputs_key(&pkg, None), None, "no nano-ros path");

        // An EMPTY list is a broken list, not "nothing to watch".
        let list = bare.join(PROBE_SOURCE_DIRS);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, "# only a header\n").unwrap();
        assert_eq!(probe_inputs_key(&pkg, Some(&bare)), None, "empty list");

        // And the sentinel a keyless sidecar is stamped with can never read as
        // fresh against any key this function returns.
        let root = fake_nano_ros("probe-key-sentinel");
        let key = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        assert_ne!(key, UNKEYED);
    }

    /// phase-463 W4 -- the four answers `recompute_digest` can give, and the
    /// one that matters: TOUCHING a source file is not a change.
    #[test]
    fn a_recorded_source_tree_is_stale_by_content_and_not_by_mtime() {
        let dir = tmp("census-fresh");
        let pkg = dir.join("src/comp");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("node.cpp"), "// SUB: /a\n").unwrap();
        let recorded = source_digest(&pkg).unwrap();
        let inputs = vec![RecordedInput {
            role: "source_tree".into(),
            path: "src/comp".into(),
            digest: recorded.clone(),
        }];

        assert!(
            stale_recorded_inputs(&dir, &inputs).is_empty(),
            "nothing changed"
        );

        // TOUCH: same bytes, new mtime. This is the step the gate's fourth
        // move exercises, and the whole reason staleness is content-addressed.
        std::fs::write(pkg.join("node.cpp"), "// SUB: /a\n").unwrap();
        assert!(
            stale_recorded_inputs(&dir, &inputs).is_empty(),
            "a touch is not a change"
        );

        // A real edit -- one more entity the code creates.
        std::fs::write(pkg.join("node.cpp"), "// SUB: /a\n// SUB: /b\n").unwrap();
        let stale = stale_recorded_inputs(&dir, &inputs);
        assert_eq!(stale.len(), 1, "{stale:?}");
        assert_eq!(stale[0].role, "source_tree");
        assert!(stale[0].line().contains("src/comp"), "{}", stale[0].line());
        assert!(
            stale[0].line().contains(&recorded),
            "the refusal names the digest it expected: {}",
            stale[0].line()
        );
    }

    /// A recorded input that is GONE is stale, never skipped: "I could not
    /// check" must not read as "it still matches".
    #[test]
    fn an_input_that_cannot_be_hashed_is_stale_rather_than_skipped() {
        let dir = tmp("census-gone");
        let inputs = vec![
            RecordedInput {
                role: "binary".into(),
                path: "build/entry".into(),
                digest: "sha256:0".into(),
            },
            RecordedInput {
                role: "source_tree".into(),
                path: "src/vanished".into(),
                digest: "fnv1a64:0".into(),
            },
            RecordedInput {
                role: "mystery".into(),
                path: "x".into(),
                digest: "crc32:0".into(),
            },
        ];
        let stale = stale_recorded_inputs(&dir, &inputs);
        assert_eq!(stale.len(), 3, "{stale:?}");
        assert!(stale[0].current.contains("cannot read"), "{stale:?}");
        assert!(stale[1].current.contains("not a directory"), "{stale:?}");
        assert!(
            stale[2].current.contains("unknown digest algorithm"),
            "{stale:?}"
        );
    }

    /// phase-517 W5 (RFC-0100 Amendment 3) -- end to end over a real
    /// workspace: a contract-less model whose launched node has a FRESH
    /// sidecar is stated by it (`StatedBy::Probe`); the same sidecar gone
    /// stale against its sources leaves the image unstated, as before.
    #[test]
    fn a_fresh_sidecar_states_a_contract_less_image_and_a_stale_one_does_not() {
        use crate::entity_inventory::StatedBy;
        let root = fake_nano_ros("probe-inventory-root");
        let ws = tmp("probe-inventory-ws");
        let pkg = ws.join("src/talker_pkg");
        std::fs::create_dir_all(pkg.join("src")).unwrap();
        std::fs::create_dir_all(pkg.join("metadata")).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        )
        .unwrap();
        std::fs::write(
            pkg.join("nros.toml"),
            "[component]\nversion = 1\npackage = \"talker_pkg\"\ncomponent = \"talker\"\n\
             language = \"rust\"\n[component.metadata]\nsource_metadata = \"metadata/talker.json\"\n",
        )
        .unwrap();
        std::fs::write(pkg.join("src/lib.rs"), "// the component\n").unwrap();
        let sidecar = pkg.join("metadata/talker.json");
        std::fs::write(
            &sidecar,
            r#"{"version": @V@, "package": "talker_pkg", "component": "talker",
                "language": "rust", "executable": "talker", "exported_symbol": null,
                "nodes": [{"id": "talker", "declaration_slot": 0,
                    "source_default_name": "talker",
                    "unresolved_name": {"value": "talker", "kind": "relative"},
                    "namespace": null,
                    "publishers": [{"id": "/chatter", "declaration_slot": 0,
                        "unresolved_topic": {"value": "/chatter", "kind": "absolute"},
                        "interface": {"package": "std_msgs", "name": "msg/Int32",
                                      "kind": "message"},
                        "qos": {"reliability": "reliable", "durability": "volatile",
                                "history": "keep_last", "depth": 10,
                                "deadline_ms": null, "lifespan_ms": null,
                                "liveliness": "system_default",
                                "liveliness_lease_duration_ms": null,
                                "extensions": {}}}],
                    "subscribers": [],
                    "timers": [{"id": "on_tick", "declaration_slot": 1,
                                "period_ms": 1000, "period_us": 1000000, "kind": "wall",
                                "callback": "on_tick", "callback_slot": 0}],
                    "services": [], "actions": []}],
                "callbacks": [], "parameters": [],
                "trace": {"generator": "t", "package_manifest": "package.xml",
                          "source_artifacts": []}}"#
                .replace("@V@", &RECORDER_SCHEMA_VERSION.to_string()),
        )
        .unwrap();
        let key = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        stamp_provenance(&sidecar, &key).unwrap();

        let model = crate::entity_inventory::bare_without_stock(
            serde_yaml_ng::from_str(
                "meta: { version: 1 }\nstructure:\n  nodes:\n    /talker:\n      \
                 { scope: system.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }\n",
            )
            .unwrap(),
        );

        let (inv, read, notes, stale) = probe_inventory_with("m", &ws, Some(&root), &model);
        assert!(stale.is_empty(), "{stale:?}");
        let inv = inv.unwrap_or_else(|| panic!("a fresh sidecar states the image: {notes:?}"));
        assert_eq!(inv.stated_by(), StatedBy::Probe);
        assert_eq!(read, vec![sidecar.clone()]);
        let d = inv.derive();
        let k = d.knobs().expect("derives");
        assert_eq!((k.max_cbs, k.max_publishers), (1, 1), "{k:?}");

        // The component's source moves; the sidecar is now stale, so the probe
        // states nothing -- and, issue 2734, the verdict names the stale
        // launched component as a failure, never "nothing declared".
        std::fs::write(pkg.join("src/lib.rs"), "// the component, edited\n").unwrap();
        let (inv, _, notes, stale) = probe_inventory_with("m", &ws, Some(&root), &model);
        assert!(inv.is_none(), "a stale sidecar states nothing");
        assert!(
            notes.iter().any(|n| n.contains("stale")),
            "the skip is said: {notes:?}"
        );
        assert_eq!(
            stale.iter().map(|s| s.pkg.as_str()).collect::<Vec<_>>(),
            ["talker_pkg"]
        );
        let why = stale_launched_reason(&model, &stale).expect("a launched package is stale");
        assert!(
            why.contains("1 launched component(s) are stale") && why.contains("Moved:"),
            "{why}"
        );
        // A stale sidecar of a package this image does not launch is not its
        // failure.
        let other = nros_orchestration_ir::overlay::LoadedModel::bare(
            serde_yaml_ng::from_str(
                "meta: { version: 1 }\nstructure:\n  nodes:\n    /other:\n      \
                 { scope: system.launch.xml, pkg: other_pkg, exec: other, node_name: other }\n",
            )
            .unwrap(),
        );
        assert_eq!(stale_launched_reason(&other, &stale), None);

        // GitHub #6512 -- a C sidecar from the previous recorder schema, whose
        // inputs have NOT moved, is stale before the contract join can read
        // it: before schema 9 its names could be the RESOLVED ones, and the
        // join reads a row's name as written.
        std::fs::write(pkg.join("src/lib.rs"), "// the component\n").unwrap();
        let mut old_schema: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sidecar).unwrap()).unwrap();
        old_schema["version"] = serde_json::json!(RECORDER_SCHEMA_VERSION - 1);
        old_schema["language"] = serde_json::json!("c");
        let old_schema = serde_json::to_string(&old_schema).unwrap();
        std::fs::write(&sidecar, &old_schema).unwrap();
        let key = probe_inputs_key(&pkg, Some(&root)).expect("keyed");
        assert!(
            !sidecar_is_fresh(&sidecar, &key),
            "an older recorder's sidecar is stale even with its inputs unmoved"
        );
        assert_eq!(
            stale_key_attribution(&sidecar, &pkg, Some(&root), None),
            format!(
                "recorder schema {}; this tree reads {RECORDER_SCHEMA_VERSION}",
                RECORDER_SCHEMA_VERSION - 1
            )
        );
        let (inv, _, notes, stale) = probe_inventory_with("m", &ws, Some(&root), &model);
        assert!(inv.is_none(), "an older recorder's sidecar states nothing");
        assert!(
            notes.iter().any(|n| n.contains("recorder schema")),
            "the skip names the schema: {notes:?}"
        );
        assert_eq!(
            stale.iter().map(|s| s.pkg.as_str()).collect::<Vec<_>>(),
            ["talker_pkg"]
        );
    }

    #[test]
    fn a_missing_or_unstamped_sidecar_is_stale() {
        let dir = tmp("fresh");
        let sidecar = dir.join("metadata.json");
        assert!(!sidecar_is_fresh(&sidecar, "fnv1a64:0"), "missing ⇒ stale");
        std::fs::write(&sidecar, "not json").unwrap();
        assert!(!sidecar_is_fresh(&sidecar, "fnv1a64:0"), "garbage ⇒ stale");
    }

    /// A sidecar body as the probe leaves it: `stamped` adds the provenance
    /// [`stamp_provenance`] writes on every successful probe.
    /// Issue 2689 -- a probe sidecar this CLI's `SourceMetadata` cannot read
    /// fails the stamp LOUDLY, and the message names the key. The C/C++ batch
    /// used to drop this error (`let _ =`), which left every v6 sidecar
    /// unstamped and so stale, with nothing said.
    #[test]
    fn a_sidecar_the_mirror_cannot_read_fails_the_stamp_naming_the_key() {
        let dir = tmp("stamp-unknown-key");
        let sidecar = dir.join("talker.json");
        let body = sidecar_body("demo_pkg::talker", false).replacen(
            "\"nodes\"",
            "\"a_key_from_the_future\": 1, \"nodes\"",
            1,
        );
        std::fs::write(&sidecar, &body).unwrap();
        let why = format!(
            "{}",
            stamp_provenance(&sidecar, "fnv1a64:0").expect_err("an unknown key is refused")
        );
        assert!(
            why.contains("a_key_from_the_future"),
            "the error must name the key, got: {why}"
        );
        // Untouched: no stamp lands on a document the mirror rejected.
        assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), body);
    }

    /// Issue 2827 -- a probe's output reaches the sidecar's path only stamped.
    /// While a probe's unstamped output sits in its staging file, a reader of
    /// the sidecar (a second configure of the same workspace) finds the
    /// previous, stamped sidecar, never a body that "records no probe-input
    /// digest"; the stamp then moves the new one into place and removes the
    /// staging file. Before, the probe wrote the sidecar itself, and a C/C++
    /// batch stamped only after every probe had run.
    #[test]
    fn a_probe_output_reaches_the_sidecar_only_stamped() {
        let dir = tmp("staged-stamp");
        let sidecar = dir.join("listener.json");
        std::fs::write(&sidecar, sidecar_body("demo_pkg::listener", true)).unwrap();
        let staged = probe_staging_path(&sidecar);
        assert_eq!(
            staged,
            dir.join(format!("listener.json.probing.{}", std::process::id()))
        );
        assert!(
            !staged.to_string_lossy().ends_with(".json"),
            "a `metadata/*.json` reader must never list a staging file"
        );
        // The probe has run and written its unstamped body: the sidecar is
        // still the previous stamped one.
        std::fs::write(&staged, sidecar_body("demo_pkg::listener", false)).unwrap();
        assert!(
            sidecar_is_fresh(&sidecar, "fnv1a64:0"),
            "a concurrent reader sees the stamped sidecar, not the probe's output"
        );

        stamp_probe(&sidecar, "fnv1a64:1", None).unwrap();
        assert!(
            sidecar_is_fresh(&sidecar, "fnv1a64:1"),
            "the new output, stamped"
        );
        assert!(!staged.exists(), "the staging file is gone");

        // A stamp with nothing staged re-stamps the sidecar in place, as the
        // callers that stamp an existing sidecar rely on.
        stamp_provenance(&sidecar, "fnv1a64:2").unwrap();
        assert!(sidecar_is_fresh(&sidecar, "fnv1a64:2"));
    }

    /// Issue 2827 -- two configures probing the SAME component at once each
    /// stage under their own name and stamp into place, so the sidecar is
    /// always one writer's whole, stamped body: a reader polling it throughout
    /// never finds it unstamped, unparseable or missing, and the last stamp
    /// wins. With one shared staging name, one writer could move the other's
    /// half-written file into place.
    #[test]
    fn two_writers_staging_one_component_leave_a_whole_stamped_sidecar() {
        let dir = tmp("staged-two-writers");
        let sidecar = dir.join("listener.json");
        std::fs::write(&sidecar, sidecar_body("demo_pkg::listener", true)).unwrap();
        let a = probe_staging_path_of(&sidecar, 1);
        let b = probe_staging_path_of(&sidecar, 2);
        assert_ne!(a, b, "each writer stages under its own name");

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Issue 2870 -- the writers start only once the reader has read: under
        // load the reader thread could be scheduled after both writers had
        // finished, and then it never read at all.
        let reading = std::sync::Arc::new(std::sync::Barrier::new(3));
        let reader = {
            let (sidecar, stop, reading) = (sidecar.clone(), stop.clone(), reading.clone());
            std::thread::spawn(move || {
                let mut reads = 0usize;
                let mut first = true;
                while first || !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let raw =
                        std::fs::read_to_string(&sidecar).expect("the sidecar is never missing");
                    let parsed: SourceMetadata =
                        serde_json::from_str(&raw).expect("the sidecar is never half a body");
                    assert!(
                        parsed.provenance.is_some(),
                        "the sidecar is never unstamped"
                    );
                    reads += 1;
                    if first {
                        first = false;
                        reading.wait();
                    }
                }
                reads
            })
        };
        let writers: Vec<_> = [(a.clone(), "fnv1a64:a"), (b.clone(), "fnv1a64:b")]
            .into_iter()
            .map(|(staged, digest)| {
                let (sidecar, reading) = (sidecar.clone(), reading.clone());
                std::thread::spawn(move || {
                    reading.wait();
                    for _ in 0..200 {
                        std::fs::write(&staged, sidecar_body("demo_pkg::listener", false)).unwrap();
                        stamp_probe_from(&staged, &sidecar, digest, None).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(reader.join().unwrap() > 0, "the reader ran");
        assert!(
            sidecar_is_fresh(&sidecar, "fnv1a64:a") || sidecar_is_fresh(&sidecar, "fnv1a64:b"),
            "the last stamp wins, whole"
        );
        assert!(!a.exists() && !b.exists(), "no staging file is left");
    }

    fn sidecar_body(component: &str, stamped: bool) -> String {
        let provenance = if stamped {
            r#", "provenance": {"inputs_digest": "fnv1a64:0", "generator": "nros test"}"#
        } else {
            ""
        };
        format!(
            r#"{{"version": {RECORDER_SCHEMA_VERSION}, "package": "demo_pkg", "component": "{component}",
                "language": "rust", "executable": null, "exported_symbol": null,
                "nodes": [], "callbacks": [], "parameters": [],
                "trace": {{"generator": "t", "package_manifest": "package.xml",
                           "source_artifacts": []}}{provenance}}}"#
        )
    }

    /// GitHub #7127 -- a probe result kept under one key is handed to another
    /// workspace's sidecar staging path under the same key, and stamped there
    /// with that workspace's own provenance. A missing file, one recording
    /// another key, one whose metadata does not parse and one with no recorded
    /// key all build instead (`None`).
    #[test]
    fn a_kept_probe_result_is_reused_only_under_its_key() {
        let dir = tmp("probe-results");
        let results = dir.join("results");
        std::fs::create_dir_all(&results).unwrap();
        let (a, b) = (dir.join("a/metadata"), dir.join("b/metadata"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();

        // Workspace a probes and keeps its result.
        let staged_a = probe_staging_path(&a.join("talker.json"));
        std::fs::write(&staged_a, sidecar_body("talker", false)).unwrap();
        let kept = probe_result_file(&results, "key-1");
        keep_probe_result(&kept, "key-1", &staged_a);
        assert!(kept.is_file(), "the result is kept");

        // Workspace b, same key: reused, then stamped with b's digest.
        let sidecar_b = b.join("talker.json");
        let staged_b = reuse_probe_result(&kept, "key-1", &sidecar_b).expect("reused");
        assert_eq!(staged_b, probe_staging_path(&sidecar_b));
        stamp_probe(&sidecar_b, "key-1", None).unwrap();
        let body = std::fs::read_to_string(&sidecar_b).unwrap();
        assert!(body.contains("\"inputs_digest\": \"key-1\""), "{body}");
        assert!(!staged_b.exists(), "the stamp consumed the staging file");

        // Another key names another file, which is not there.
        let other = probe_result_file(&results, "key-2");
        assert_ne!(other, kept);
        assert!(reuse_probe_result(&other, "key-2", &sidecar_b).is_none());

        // A valid kept file that records ANOTHER key is refused, even at this
        // key's path (a collision, a copy, a hand edit).
        std::fs::copy(&kept, &other).unwrap();
        assert!(reuse_probe_result(&other, "key-2", &sidecar_b).is_none());
        assert!(!probe_staging_path(&sidecar_b).exists());

        // A kept file whose metadata this CLI cannot parse is not reused,
        // and neither is a bare sidecar with no recorded key.
        std::fs::write(
            &kept,
            r#"{"key": "key-1", "metadata": {"version": "garbage"}}"#,
        )
        .unwrap();
        assert!(reuse_probe_result(&kept, "key-1", &sidecar_b).is_none());
        std::fs::write(&kept, sidecar_body("talker", false)).unwrap();
        assert!(reuse_probe_result(&kept, "key-1", &sidecar_b).is_none());
        assert!(!probe_staging_path(&sidecar_b).exists());
    }

    /// Issue 1639 — a renamed component's old sidecar is REMOVED, so no reader
    /// that globs the directory can compose it into the image again.
    ///
    /// The declared one stays, a hand-written (unstamped) one stays and is
    /// REPORTED, and the old one's negative-cache marker goes with it, as does a
    /// marker whose component is gone. The leaf reader is asserted directly,
    /// because it is the one that sized issue 1639's 162,936-byte arena.
    #[test]
    fn a_renamed_components_old_sidecar_is_pruned() {
        let dir = tmp("prune");
        let md = dir.join("metadata");
        std::fs::create_dir_all(&md).unwrap();
        // `probeable_decl` declares `metadata/talker.json`.
        let decl = probeable_decl(&dir, ComponentLanguage::Rust);
        std::fs::write(md.join("talker.json"), sidecar_body("talker", true)).unwrap();
        std::fs::write(md.join("old_talker.json"), sidecar_body("old_talker", true)).unwrap();
        std::fs::write(md.join("old_talker.json.unprobeable"), "k").unwrap();
        std::fs::write(md.join("gone.json.unprobeable"), "k").unwrap();
        std::fs::write(md.join("hand.json"), sidecar_body("hand", false)).unwrap();
        std::fs::write(md.join("notes.txt"), "not a sidecar").unwrap();

        let (before, _) = crate::leaf_entity_env::inventory_for_leaf(&dir).unwrap();
        assert_eq!(
            before.len(),
            3,
            "precondition: the leaf reader globs all three sidecars"
        );

        let mut report = RefreshReport::default();
        prune_undeclared_sidecars(
            std::slice::from_ref(&decl),
            &Default::default(),
            &mut report,
        );

        assert_eq!(report.pruned, vec![md.join("old_talker.json")]);
        assert_eq!(report.undeclared_kept, vec![md.join("hand.json")]);
        assert!(
            md.join("talker.json").exists(),
            "the declared sidecar stays"
        );
        assert!(
            md.join("hand.json").exists(),
            "an unstamped file is not ours"
        );
        assert!(md.join("notes.txt").exists());
        assert!(!md.join("old_talker.json").exists());
        assert!(!md.join("old_talker.json.unprobeable").exists());
        assert!(!md.join("gone.json.unprobeable").exists());

        let (after, _) = crate::leaf_entity_env::inventory_for_leaf(&dir).unwrap();
        assert_eq!(
            after.len(),
            2,
            "the renamed-away component is no longer read"
        );

        // Idempotent: a second pass finds nothing more to remove.
        let mut again = RefreshReport::default();
        prune_undeclared_sidecars(std::slice::from_ref(&decl), &Default::default(), &mut again);
        assert!(again.pruned.is_empty());
    }
}

#[cfg(test)]
mod reprobe_tests {
    use super::*;

    /// #5499 -- `nros sync --reprobe` forgets a recorded failure, so the next
    /// refresh plans a probe instead of replaying the marker.
    #[test]
    fn forgetting_removes_a_recorded_failure_and_only_that() {
        let t = tempfile::tempdir().unwrap();
        let pkg = t.path().join("src/demo_pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>demo_pkg</name>\
             <version>0.0.0</version><description>t</description>\
             <maintainer email=\"a@b.c\">a</maintainer><license>MIT</license></package>",
        )
        .unwrap();
        std::fs::write(
            pkg.join("nros.toml"),
            "[component]\nversion = 1\npackage = \"demo_pkg\"\ncomponent = \"talker\"\n\
             language = \"cpp\"\n[component.linkage]\nexecutable = \"talker\"\n\
             [component.metadata]\nsource_metadata = \"metadata/talker.json\"\n",
        )
        .unwrap();
        let decls = Workspace::discover(t.path())
            .unwrap()
            .component_declarations()
            .unwrap();
        assert_eq!(decls.len(), 1);
        let sidecar = decls[0].source_metadata_path();
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        let marker = unprobeable_marker(&sidecar);
        std::fs::write(&marker, "key\nroot: /x\nwhy\n").unwrap();
        // A sibling that is not a declared component's marker stays.
        let stranger = sidecar.parent().unwrap().join("other.json.unprobeable");
        std::fs::write(&stranger, "k\n").unwrap();

        let removed = forget_recorded_failures(t.path()).unwrap();
        assert_eq!(removed, vec![marker.clone()]);
        assert!(!marker.exists());
        assert!(stranger.exists());
        // Nothing left to forget: a second run is a no-op, never an error.
        assert!(forget_recorded_failures(t.path()).unwrap().is_empty());
    }
}

/// GitHub #7683 -- each launch variant probed with its own values.
#[cfg(test)]
mod variant_tests {
    use super::*;
    use crate::orchestration::{
        config::{ComponentConfig, ComponentLinkage, ComponentMetadataConfig, ComponentOverrides},
        source_metadata::{check_top_serves_an_image, sidecar_for_instance_at, variants_dir},
    };
    use ros_launch_manifest_model::{NodeInstance, ParamValue, SystemModel};

    fn tmp(name: &str) -> PathBuf {
        let dir = crate::test_support::scratch_dir(&format!("md-variant-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/controller.cpp"), "// the component\n").unwrap();
        dir
    }

    /// A nano-ros root holding just the probe closure list the key reads.
    fn nano_ros(name: &str) -> PathBuf {
        let root = tmp(name);
        let list = root.join(PROBE_SOURCE_DIRS);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, "packages/core/probed\n").unwrap();
        let src = root.join("packages/core/probed/src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "\n").unwrap();
        root
    }

    fn decl(dir: &Path) -> ComponentDeclaration {
        ComponentDeclaration {
            package_root: dir.to_path_buf(),
            manifest_path: dir.join("nros.toml"),
            class: Some("ctl_pkg::Controller".into()),
            crate_name: None,
            deploy_bound: false,
            header: None,
            factory: false,
            shape: None,
            library_target: Some("ctl_pkg".into()),
            config: ComponentConfig {
                version: 1,
                package: "ctl_pkg".into(),
                component: "controller".into(),
                class: Some("ctl_pkg::Controller".into()),
                language: ComponentLanguage::Cpp,
                linkage: ComponentLinkage::default(),
                metadata: ComponentMetadataConfig {
                    source_metadata: "metadata/controller.json".into(),
                    generated_by: None,
                },
                overrides: ComponentOverrides::default(),
            },
        }
    }

    /// One image's model: the controller at `/control/controller` with
    /// `ctrl_period` set to `period`.
    fn model(period: &str) -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.nodes.insert(
            "/control/controller".into(),
            NodeInstance {
                pkg: Some("ctl_pkg".into()),
                exec: Some("controller".into()),
                params: [("ctrl_period".to_string(), ParamValue::Str(period.into()))].into(),
                ..Default::default()
            },
        );
        m
    }

    /// What D1 reads from `models`, each its own image (model path).
    fn seeding_over(d: &ComponentDeclaration, models: &[(&str, &SystemModel)]) -> Seeding {
        let rows: Vec<(String, Vec<(String, String)>)> = models
            .iter()
            .flat_map(|(_, m)| {
                super::super::probe_seeds::model_instance_params(m, "ctl_pkg", "controller", None)
            })
            .collect();
        let owned: Vec<Vec<(&str, &str)>> = rows
            .iter()
            .map(|(_, p)| p.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect())
            .collect();
        let inst: Vec<super::super::probe_seeds::TestInstance<'_>> = rows
            .iter()
            .zip(&owned)
            .map(|((fqn, _), p)| ("ctl_pkg", "controller", fqn.as_str(), p.as_slice()))
            .collect();
        seeding_of(&SeedModels::for_test(&inst), d)
    }

    /// A probe's output: `nodes` nodes, each with `timers` timers firing
    /// every `period_ms`.
    fn probe_output(period_ms: u64, nodes: usize, timers: usize) -> String {
        let node = |n: usize| {
            let tims: Vec<String> = (0..timers)
                .map(|i| {
                    format!(
                        r#"{{"id": "timer{n}_{i}", "period_ms": {period_ms}, "callback": "cb{n}_{i}"}}"#
                    )
                })
                .collect();
            format!(
                r#"{{"id": "node{n}", "unresolved_name": {{"value": "controller{n}", "kind": "relative"}},
                    "namespace": null, "publishers": [], "subscribers": [],
                    "timers": [{}], "services": [], "actions": []}}"#,
                tims.join(",")
            )
        };
        let nodes: Vec<String> = (0..nodes).map(node).collect();
        format!(
            r#"{{"version": {RECORDER_SCHEMA_VERSION}, "package": "ctl_pkg", "component": "controller",
                "language": "cpp", "executable": "controller", "exported_symbol": null,
                "nodes": [{}],
                "callbacks": [], "parameters": [],
                "trace": {{"generator": "t", "package_manifest": "package.xml", "source_artifacts": []}}}}"#,
            nodes.join(",")
        )
    }

    /// Stand in for the probe of `unit`: write its output where the probe
    /// would, and stamp it as the refresh does.
    fn probe(unit: &ProbeUnit, output: &str) {
        let staged = probe_staging_path(&unit.sidecar);
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::write(&staged, output).unwrap();
        stamp_probe(
            &unit.sidecar,
            unit.key.as_deref().expect("keyed"),
            unit.record.clone(),
        )
        .unwrap();
    }

    fn timer_period(path: &Path) -> u64 {
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        doc["nodes"][0]["timers"][0]["period_ms"].as_u64().unwrap()
    }

    /// The reduction of the case that measured it: two images launch the
    /// controller with `ctrl_period` 0.03 and 0.25. Each value set is probed
    /// into its own variant sidecar, `<component>.json` names both, and each
    /// image's per-image reader reads its own: 30 ms for one, 250 ms for the
    /// other.
    #[test]
    fn each_image_reads_the_probe_of_its_own_launch_values() {
        let root = nano_ros("repro-root");
        let dir = tmp("repro-pkg");
        let d = decl(&dir);
        let (fast, slow) = (model("0.03"), model("0.25"));
        let seeding = seeding_over(&d, &[("a", &fast), ("b", &slow)]);
        assert!(seeding.is_split(), "{seeding:?}");
        let units = probe_units(&d, Some(&root), &seeding);
        assert_eq!(units.len(), 2, "one probe per launch variant");
        let top = d.source_metadata_path();
        for u in &units {
            assert_eq!(u.sidecar.parent(), Some(variants_dir(&top).as_path()));
            assert_eq!(u.seeds().len(), 1, "fully seeded: {:?}", u.seeds());
            let period = if u.seeds()[0].1.contains("0.25") {
                250
            } else {
                30
            };
            probe(u, &probe_output(period, 1, 1));
        }
        assert!(
            !component_fresh(&d, Some(&root), &seeding),
            "precondition: `<component>.json` is not written yet"
        );
        let note = compose_split_top(&d, Some(&root), &seeding).unwrap();
        assert!(note.is_none(), "equal structure: one variant dominates");
        assert!(component_fresh(&d, Some(&root), &seeding));
        let listed = super::super::source_metadata::read_variants(&top).expect("variants");
        assert_eq!(listed.ids.len(), 2);
        assert!(listed.dominates);

        let read = |m: &SystemModel| {
            let (path, seed) = pick_image_sidecar(&d, &top, &seeding, Some(m))
                .unwrap()
                .remove(0);
            assert_ne!(path, top, "an image reads its own variant");
            let key = seeded_probe_key(&d.package_root, Some(&root), seed.as_deref()).unwrap();
            assert!(
                sidecar_is_fresh(&path, &key),
                "the image's key is its variant's"
            );
            timer_period(&path)
        };
        assert_eq!(read(&fast), 30);
        assert_eq!(read(&slow), 250);
        // Workspace scope still reads `<component>.json`.
        assert_eq!(
            pick_image_sidecar(&d, &top, &seeding, None).unwrap()[0].0,
            top
        );
    }

    /// A component launched with ONE value set keeps the sidecar and the key
    /// it had before variants existed: one probe, at `<component>.json`, under
    /// `<inputs>:sha256:<digest over its one map>`, with a `probe` object that
    /// names no variant and nothing it serves.
    #[test]
    fn a_component_with_one_launch_variant_keeps_its_sidecar_and_key() {
        use sha2::Digest as _;
        let root = nano_ros("one-root");
        let dir = tmp("one-pkg");
        let d = decl(&dir);
        let (a, b) = (model("0.03"), model("0.03"));
        let seeding = seeding_over(&d, &[("a", &a), ("b", &b)]);
        assert!(!seeding.is_split());
        let units = probe_units(&d, Some(&root), &seeding);
        assert_eq!(units.len(), 1);
        let top = d.source_metadata_path();
        assert_eq!(units[0].sidecar, top);
        // The key as it was spelled before: the seed digest over the one map.
        let mut h = sha2::Sha256::new();
        h.update(b"ctrl_period\x000.03\n\x1e");
        let before = format!(
            "{}:sha256:{:x}",
            probe_inputs_key(&dir, Some(&root)).unwrap(),
            h.finalize()
        );
        assert_eq!(units[0].key.as_deref(), Some(before.as_str()));
        assert_eq!(
            component_probe_key(&dir, Some(&root), &seeding).as_deref(),
            Some(before.as_str())
        );
        probe(&units[0], &probe_output(30, 1, 1));
        let raw = std::fs::read_to_string(&top).unwrap();
        for absent in ["\"variants\"", "\"variant\"", "\"serves\""] {
            assert!(!raw.contains(absent), "{absent} in {raw}");
        }
        assert!(component_fresh(&d, Some(&root), &seeding));
        assert!(!variants_dir(&top).exists(), "no variant directory");
        assert_eq!(
            pick_image_sidecar(&d, &top, &seeding, Some(&a)).unwrap()[0].0,
            top
        );
    }

    /// The prune removes a variant sidecar no launch produces any more -- only
    /// one the probe stamped -- with its failure marker, keeps the current
    /// variant and reports a hand-written file it did not write.
    #[test]
    fn the_prune_removes_a_variant_nothing_launches_and_only_a_stamped_one() {
        let dir = tmp("prune-pkg");
        let d = decl(&dir);
        let top = d.source_metadata_path();
        let vdir = variants_dir(&top);
        std::fs::create_dir_all(&vdir).unwrap();
        let stamped = |id: &str| {
            let mut doc: serde_json::Value = serde_json::from_str(&probe_output(30, 1, 1)).unwrap();
            doc["provenance"] =
                serde_json::json!({"inputs_digest": "fnv1a64:0", "generator": "nros test"});
            std::fs::write(vdir.join(format!("{id}.json")), doc.to_string()).unwrap();
        };
        stamped("aaaaaaaaaaaa");
        stamped("bbbbbbbbbbbb");
        std::fs::write(vdir.join("bbbbbbbbbbbb.json.unprobeable"), "k").unwrap();
        std::fs::write(vdir.join("cccccccccccc.json"), probe_output(30, 1, 1)).unwrap();
        std::fs::write(&top, probe_output(30, 1, 1)).unwrap();

        let produced = [(top.clone(), ["aaaaaaaaaaaa".to_string()].into())].into();
        let mut report = RefreshReport::default();
        prune_undeclared_sidecars(std::slice::from_ref(&d), &produced, &mut report);
        assert_eq!(report.pruned, vec![vdir.join("bbbbbbbbbbbb.json")]);
        assert_eq!(report.undeclared_kept, vec![vdir.join("cccccccccccc.json")]);
        assert!(
            vdir.join("aaaaaaaaaaaa.json").exists(),
            "the current variant stays"
        );
        assert!(!vdir.join("bbbbbbbbbbbb.json.unprobeable").exists());
        assert!(top.exists());

        // Launched with one value set now: every stamped variant goes.
        std::fs::remove_file(vdir.join("cccccccccccc.json")).unwrap();
        let mut again = RefreshReport::default();
        prune_undeclared_sidecars(std::slice::from_ref(&d), &Default::default(), &mut again);
        assert_eq!(again.pruned, vec![vdir.join("aaaaaaaaaaaa.json")]);
        assert!(!vdir.exists(), "an emptied variant directory goes too");
    }

    /// A per-image reader never answers from another variant: a variant file
    /// that is missing is refused naming the component's file and the id, in
    /// the source-metadata helper and in the sizing join's pick.
    #[test]
    fn a_missing_variant_sidecar_is_refused_naming_the_component_and_the_id() {
        let root = nano_ros("missing-root");
        let dir = tmp("missing-pkg");
        let d = decl(&dir);
        let (fast, slow) = (model("0.03"), model("0.25"));
        let seeding = seeding_over(&d, &[("a", &fast), ("b", &slow)]);
        for u in probe_units(&d, Some(&root), &seeding) {
            probe(&u, &probe_output(30, 1, 1));
        }
        compose_split_top(&d, Some(&root), &seeding).unwrap();
        let top = d.source_metadata_path();
        let gone = probe_units(&d, Some(&root), &seeding)
            .into_iter()
            .find(|u| u.seeds()[0].1.contains("0.25"))
            .unwrap();
        let id = gone.split_id().unwrap();
        std::fs::remove_file(&gone.sidecar).unwrap();

        let params = vec![("ctrl_period".to_string(), "0.25".to_string())];
        let why = sidecar_for_instance_at(&top, &params).unwrap_err();
        assert!(
            why.contains(&top.display().to_string()) && why.contains(&id),
            "{why}"
        );
        let why = pick_image_sidecar(&d, &top, &seeding, Some(&slow)).unwrap_err();
        assert!(why.contains(&id), "{why}");
        // The other image still reads its own.
        assert!(pick_image_sidecar(&d, &top, &seeding, Some(&fast)).is_ok());
    }

    /// Variants that differ in structure (one has a node more, the other more
    /// timers): `<component>.json` is still written, for
    /// the readers that see the whole workspace, and every per-image reader
    /// that would have to read it refuses, naming the variants.
    #[test]
    fn a_component_file_no_variant_dominates_is_refused_for_one_image() {
        let root = nano_ros("structure-root");
        let dir = tmp("structure-pkg");
        let d = decl(&dir);
        let (fast, slow) = (model("0.03"), model("0.25"));
        let seeding = seeding_over(&d, &[("a", &fast), ("b", &slow)]);
        for u in probe_units(&d, Some(&root), &seeding) {
            // One node with three timers against two nodes with one each.
            let out = if u.seeds()[0].1.contains("0.25") {
                probe_output(250, 2, 1)
            } else {
                probe_output(30, 1, 3)
            };
            probe(&u, &out);
        }
        let note = compose_split_top(&d, Some(&root), &seeding).unwrap();
        assert!(note.is_some_and(|n| n.contains("differ in structure")));
        let top = d.source_metadata_path();
        assert!(top.is_file(), "the component file is never dropped");
        assert!(component_fresh(&d, Some(&root), &seeding));
        let listed = super::super::source_metadata::read_variants(&top).unwrap();
        assert!(!listed.dominates);
        let why = check_top_serves_an_image(&top).unwrap_err();
        for id in &listed.ids {
            assert!(why.contains(id), "{why}");
        }

        // One image launching BOTH value sets must read the component file,
        // and refuses it.
        let mut both = model("0.03");
        both.structure.nodes.insert(
            "/backup/controller".into(),
            NodeInstance {
                pkg: Some("ctl_pkg".into()),
                exec: Some("controller".into()),
                params: [("ctrl_period".to_string(), ParamValue::Str("0.25".into()))].into(),
                ..Default::default()
            },
        );
        let why = pick_image_sidecar(&d, &top, &seeding, Some(&both)).unwrap_err();
        assert!(why.contains("differ in structure"), "{why}");
        // Each single-variant image still reads its own.
        assert!(pick_image_sidecar(&d, &top, &seeding, Some(&slow)).is_ok());
    }

    /// GitHub #7683 -- the workspace-scope probe rows (what the executor
    /// facts and the workspace inventory read) of a component whose variants
    /// differ in structure are EVERY variant, each held to its own key, never
    /// the copy; a missing one is refused.
    #[test]
    fn the_workspace_probe_rows_read_every_variant_of_a_non_dominating_component() {
        let root = nano_ros("ws-rows-root");
        let dir = tmp("ws-rows-pkg");
        let d = decl(&dir);
        let (fast, slow) = (model("0.03"), model("0.25"));
        let seeding = seeding_over(&d, &[("a", &fast), ("b", &slow)]);
        let units = probe_units(&d, Some(&root), &seeding);
        for u in &units {
            let out = if u.seeds()[0].1.contains("0.25") {
                probe_output(250, 2, 1)
            } else {
                probe_output(30, 1, 3)
            };
            probe(u, &out);
        }
        compose_split_top(&d, Some(&root), &seeding).unwrap();
        let top = d.source_metadata_path();
        let picks = pick_image_sidecar(&d, &top, &seeding, None).unwrap();
        assert_eq!(picks.len(), 2);
        for (path, seed) in &picks {
            assert_ne!(path, &top, "never the copy");
            let key = seeded_probe_key(&d.package_root, Some(&root), seed.as_deref()).unwrap();
            assert!(sidecar_is_fresh(path, &key), "{}", path.display());
        }
        std::fs::remove_file(&units[1].sidecar).unwrap();
        let why = pick_image_sidecar(&d, &top, &seeding, None).unwrap_err();
        assert!(why.contains(&units[1].split_id().unwrap()), "{why}");
    }
}
