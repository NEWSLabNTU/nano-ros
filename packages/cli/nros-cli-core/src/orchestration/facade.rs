//! phase-315 W1 — the Rust selection facade.
//!
//! # Why this exists
//!
//! `system.toml` declares three axes for the whole system — ROS edition, RMW,
//! capability list — and C/C++ derive all three: the user writes
//! `find_package(nano_ros)` + `nano_ros_add_executable(...)` and names no
//! feature anywhere. Rust restated every one of them by hand, in the entry's
//! `Cargo.toml`, where the copies were free to disagree with the declaration.
//!
//! The mismatches are not equally loud. A transport-sched-task or capability
//! disagreement is a build error. An **edition** disagreement is not: codegen
//! bakes jazzy `type_hash`es while the runtime speaks humble, so the image
//! links, boots, and simply fails to interoperate (RFC-0056). That is the
//! failure this module removes.
//!
//! # Why a generated crate rather than a rewrite
//!
//! Cargo resolves features from **manifests**, before any nano-ros code runs.
//! A proc-macro can observe a mismatch — phase-314 made `nros::main!` assert on
//! one — but it cannot repair it, and `.cargo/config.toml` has no way to
//! express features. So the derivation has to reach cargo as a manifest.
//!
//! It could have reached cargo by rewriting the user's `Cargo.toml`.
//! Deliberately rejected: `nros sync` does not edit user-authored files, and a
//! sync that silently rewrites a hand-maintained manifest is the kind of thing
//! that survives right up until it clobbers an edit someone cared about.
//! Generated selection belongs in generated code.
//!
//! So: a tiny generated crate that depends on `nros` and the board crate with
//! the derived features. The entry depends on the facade; cargo's feature
//! unification carries the selection to the same `nros` / board packages the
//! entry already names. The facade has no code — the dependency edge IS the
//! payload.
//!
//! This is not a new mechanism. It is the shape the C++ path has used since
//! `nros_synth_runtime_umbrella` (`cmake/NanoRosRuntimeCrate.cmake`), which
//! generates `nros_ws_runtime` with `nros-cpp = { features = [...] }` for
//! exactly this reason, and is precisely why a C++ consumer names no features.
//! W1 gives Rust the twin it never had.

use eyre::{Result, WrapErr};
use std::path::{Path, PathBuf};

use crate::orchestration::{
    backend_link::{self, ImageBackend},
    cargo_metadata_schema::SystemToml,
    rmw_index::RmwIndex,
};

/// `nros`'s capability marker for a backend that registers per-type
/// descriptors at runtime (issue 1295; RFC-0071 — named for the capability).
const NEEDS_TYPE_DESCRIPTORS: &str = "needs-type-descriptors";

/// A generated facade, as written to disk.
#[derive(Debug, Clone)]
pub struct Facade {
    /// Entry package the facade selects for.
    pub entry: String,
    /// Directory holding the generated `Cargo.toml` + `src/lib.rs`.
    pub dir: PathBuf,
    /// Cargo package name — what the entry depends on.
    pub crate_name: String,
    /// The derived `nros` feature list, for logging and for W5's gate.
    pub nros_features: Vec<String>,
    /// The derived board-crate feature list.
    pub board_features: Vec<String>,
    /// The derived feature list for a direct `nros-rmw-*` backend dep, if any.
    pub backend_features: Vec<String>,
    /// True iff the on-disk manifest actually changed.
    pub changed: bool,
    /// RFC-0071 D19 — for an owned entry several images name, the adapter
    /// feature (`image-<id>`) the build turns on; `None` for every other
    /// adapter, whose one image is its whole content.
    pub image_feature: Option<String>,
}

/// The runtime deps a facade must re-declare in order to attach features to
/// them. Discovered from the ENTRY's own manifest rather than from a
/// deploy→board table, because no such table exists in the CLI: the board dep
/// IS the deploy declaration on the Rust side (`nros-board-linux` supplies the
/// `LinuxBoard` ZST that `nros::main!` resolves `deploy = "native"` onto).
/// Inventing a second mapping here would be a fourth copy of a selection that
/// phase-314 spent its whole length collapsing to one.
#[derive(Debug, Default)]
struct RuntimeDeps {
    /// Absolute path to the `nros` umbrella crate, from the entry's path dep.
    nros: Option<PathBuf>,
    /// Absolute path + package name of the `nros-board-*` crate.
    board: Option<(String, PathBuf)>,
    /// Absolute path + package name of a DIRECT `nros-rmw-*` backend dep.
    ///
    /// Some entries (the Zephyr ones) depend on the backend crate directly
    /// rather than only through the board. That dep needs the edition too, and
    /// this is not bookkeeping: the backend's `keyexpr` module cfg-gates the
    /// RIHS01 type-hash tail on `ros-iron`/`ros-jazzy` itself. Miss the forward
    /// and a jazzy build keeps the humble `TypeHashNotSupported` placeholder on
    /// the wire while everything compiles — the precise failure mode this phase
    /// exists to remove, reintroduced one dep to the left.
    rmw_backend: Option<(String, PathBuf)>,
    /// The entry marks that backend dependency `optional = true`.
    rmw_backend_optional: bool,
}

/// The RMW the IMAGE that names `entry_name` declares, if there is one.
///
/// Issue 0831. `[image.<id>].rmw` used to reach exactly one thing on the cargo
/// driver — `coordinate()`, which names the build DIRECTORY — while the backend
/// came from here, off `[system] rmw`. So `[image.linux_cyclonedds]` produced
/// `build/posix-cyclonedds/…` containing a zenoh binary: measured 0 occurrences
/// of "cyclone" and 1916 of "zenoh" in the artifact. A directory named for a
/// backend it does not contain reads as coverage, and two of tier 2's fourteen
/// coordinates were exactly that.
///
/// The facade is what selects the backend (through the board crate's `rmw-*`
/// feature), and it is already keyed per ENTRY. An image names an entry —
/// `package_name(image_id)` — so per-entry IS per-image, and the fix is to read
/// the RMW from the image rather than from the system header.
///
/// Matched FORWARD, `package_name(id) == entry_name`, never by stripping
/// `_entry` off the name: that function replaces `-`, `.` and `/` with `_`, so
/// the reverse is ambiguous and would silently pick the wrong image for an id
/// containing any of them.
///
/// `[image_defaults]` is folded in first, so an image inherits the workspace's
/// RMW exactly as the builder resolves it. `None` means no image names this
/// entry — a hand-written entry, or an unmigrated workspace — and the caller
/// falls back to `[system] rmw`, which is what those have always used.
/// `[image.<id>] producers` over `[image_defaults]`, `true` when unstated.
fn image_producers(image_id: Option<&str>, sys: &SystemToml) -> bool {
    let base = sys.image_defaults.clone().unwrap_or_default();
    image_id
        .and_then(|id| sys.image.get(id))
        .map_or(base.producers, |img| img.with_base(&base).producers)
        .unwrap_or(true)
}

fn image_rmw(image_id: Option<&str>, sys: &SystemToml) -> Option<String> {
    let base = sys.image_defaults.clone().unwrap_or_default();
    sys.image
        .get(image_id?)
        .and_then(|img| img.with_base(&base).rmw)
}

/// The backend the entry links: the image's own `rmw` (over
/// `[image_defaults]`), else `[system] rmw`. With no image in hand, the one
/// backend every image states also answers. Neither is a refusal that names
/// the image -- never a guessed default.
fn declared_rmw(image_id: Option<&str>, sys: &SystemToml) -> Result<String> {
    if let Some(id) = image_id.filter(|id| sys.image.contains_key(*id)) {
        return sys.rmw_for_image(id).map_err(|e| eyre::eyre!("{e}"));
    }
    sys.system_or_common_rmw().ok_or_else(|| {
        eyre::eyre!(
            "no backend for this entry: no `[image.<id>]` claims it and `[system] rmw` is \
             not stated -- state `[system] rmw`, or `rmw` in the image that builds it"
        )
    })
}

/// The `[image.<id>]` whose generated entry is `entry_name` — the forward
/// match [`image_rmw`] documents. Shared with the edition
/// ([`SystemToml::image_ros_edition`]), so the RMW and the edition of one
/// entry are read off the same image (issue 1305).
fn claimed_image_id(entry_name: &str, sys: &SystemToml) -> Option<String> {
    sys.image
        .keys()
        .find(|id| crate::builder::entry::package_name(id) == entry_name)
        .cloned()
}

/// RFC-0071 D19 — every image of `sys` that names `entry_name` as its OWNED
/// entry: the images whose `entry = "<pkg>"` names it, or, when none does, the
/// one whose derived `<id>_entry` name it is. The same rule
/// `leaf_system::for_entry` applies, so the adapter covers exactly the images
/// that can build the entry. Sorted (the map's order).
fn claimant_ids(entry_name: &str, entry_dir: &Path, sys: &SystemToml) -> Vec<String> {
    let base = sys.image_defaults.clone().unwrap_or_default();
    let dir_name = entry_dir.file_name().and_then(|n| n.to_str());
    let explicit: Vec<String> = sys
        .image
        .iter()
        .filter(|(_, img)| {
            img.with_base(&base)
                .entry
                .as_deref()
                .is_some_and(|e| e == entry_name || Some(e) == dir_name)
        })
        .map(|(id, _)| id.clone())
        .collect();
    if !explicit.is_empty() {
        return explicit;
    }
    claimed_image_id(entry_name, sys).into_iter().collect()
}

/// Every RMW an image's binary must LINK, not just the one it defaults to.
///
/// The image's own `rmw` plus one per declared `[[domain]]`. A bridge is the
/// case: `examples/workspaces/bridge-cyclonedds` declares
///
/// ```toml
/// [[domain]] name = "zen" rmw = "zenoh"
/// [[domain]] name = "dds" rmw = "cyclonedds"
/// [[bridge]] name = "gw" from = "zenoh:zen" to = "cyclonedds:dds"
/// ```
///
/// so its one binary needs BOTH backends compiled in — it selects per domain at
/// run time rather than having a single default. The hand-written entry listed
/// the extra backend crates by hand, which is exactly the authored knowledge
/// RFC-0065 D4 says should be derived: the bringup already declares it.
///
/// No new syntax and no new registry field, because the board crate already
/// carries one `rmw-*` feature per backend and enabling several is additive —
/// `rmw-cyclonedds` pulls `nros-rmw-cyclonedds-sys`, which depends on
/// `nros-rmw-cyclonedds`; `rmw-xrce` pulls `nros-rmw-xrce-cffi`. Those are the
/// same crates the two hand-written bridge entries name.
///
/// Ordered and deduped so the emitted manifest is stable across machines.
fn image_backends(image_id: Option<&str>, sys: &SystemToml) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(r) = image_rmw(image_id, sys) {
        out.push(r);
    }
    for d in &sys.domains {
        out.push(d.rmw.clone());
    }
    out.sort();
    out.dedup();
    out
}

/// Derive the selection for one OWNED entry and write its adapter crate,
/// `<entry>_nros_derived` (RFC-0071 D13).
///
/// An owned entry is one a person keeps: from `nros materialize` or `nros new
/// entry`. A generated entry states the same features itself
/// ([`entry_selection`]) and gets no adapter.
///
/// `bringup_dir` is the bringup `sys` was read from: an entry is the package
/// one of its images CLAIMS (`leaf_system::claiming_image`, issue 1289).
///
/// `generated_root` is the workspace's generated tree; the adapter goes in
/// [`nros_orchestration_ir::entry_names::ADAPTER_DIR`] under it. An entry whose
/// manifest still names the previous spelling (`<entry>_nros_selection`) gets
/// its adapter under THAT name and directory, with a warning naming the
/// rename, so it keeps building while it migrates.
///
/// `sdk_root` is the nano-ros root `nros sync`'s patch table points into. A
/// registry-style runtime dependency (`nros = { version = "*" }`, the shape
/// `nros new entry` writes) resolves through that table, so the facade finds
/// the crate at the same place cargo will (issue 2152).
///
/// Returns `Ok(None)` when the package is not an entry, or (with a warning) when
/// it names neither `nros` nor a board crate to attach features to. An entry
/// that names a board crate and not `nros` gets an adapter carrying only the
/// board half (issue 2448); one that also depends on the adapter it cannot get
/// is refused, naming the remedy.
///
/// The adapter over [`write_facade_in`] for a caller that holds no
/// [`RmwIndex`]: the index is the bringup's workspace's (RFC-0071 D14).
#[allow(clippy::too_many_arguments)]
pub fn write_facade(
    workspace: &Path,
    base_paths: &[PathBuf],
    entry_name: &str,
    entry_dir: &Path,
    entry_manifest: &Path,
    bringup_dir: &Path,
    sys: &SystemToml,
    generated_root: &Path,
    sdk_root: Option<&Path>,
    image: Option<&str>,
) -> Result<Option<Facade>> {
    // phase-545 W1: threaded from build/configure after phase-530 W2
    let rmws = crate::orchestration::rmw_index::for_dir(bringup_dir)?;
    write_facade_in(
        &rmws,
        workspace,
        base_paths,
        entry_name,
        entry_dir,
        entry_manifest,
        bringup_dir,
        sys,
        generated_root,
        sdk_root,
        image,
    )
}

/// [`write_facade`] with every RMW name resolved through `rmws`.
///
/// `image` is the image being built, when the caller knows it. It matters
/// only for an entry several images name (RFC-0071 D19): the adapter then
/// covers all of them, one cargo feature each, and the returned
/// [`Facade::image_feature`] is the one the caller turns on.
#[allow(clippy::too_many_arguments)]
pub fn write_facade_in(
    rmws: &RmwIndex,
    workspace: &Path,
    base_paths: &[PathBuf],
    entry_name: &str,
    entry_dir: &Path,
    entry_manifest: &Path,
    bringup_dir: &Path,
    sys: &SystemToml,
    generated_root: &Path,
    sdk_root: Option<&Path>,
    image: Option<&str>,
) -> Result<Option<Facade>> {
    // Not an entry ⇒ nothing to select for. Node packages stay silent about all
    // three axes (phase-314 W3) and get their selection through unification.
    //
    // Issue 1289 — "an entry" is the package an image CLAIMS (`entry = "<pkg>"`,
    // or the `<id>_entry` name the builder generates), never the presence of
    // an empty `[package.metadata.nros.entry]` table: that marker restated what
    // the bringup already said, and a package it marked that no image claimed
    // got a facade for an image that does not exist.
    //
    // RFC-0071 D19 — an entry several images name has ONE adapter covering
    // them all, so a caller building none of them (`nros sync`) still writes
    // it: the claim is then checked as the first of them.
    let claimants = claimant_ids(entry_name, entry_dir, sys);
    let probe = image.or(claimants.first().map(String::as_str));
    let Some(claim) = nros_orchestration_ir::leaf_system::claiming_image_as(
        entry_dir,
        entry_name,
        [bringup_dir],
        probe,
    )
    .map_err(|e| eyre::eyre!("facade: {entry_name}: {e}"))?
    else {
        return Ok(None);
    };

    let raw = std::fs::read_to_string(entry_manifest)
        .wrap_err_with(|| format!("facade: read {}", entry_manifest.display()))?;
    let manifest: toml::Value = toml::from_str(&raw)
        .wrap_err_with(|| format!("facade: parse {}", entry_manifest.display()))?;

    let deps = runtime_deps(&manifest, entry_dir, sdk_root);
    use nros_orchestration_ir::entry_names as names;
    // Issue 2448 — an entry with no `nros` dependency still gets an adapter
    // when it names a board crate: a board-only program (`run_bare`, a contract
    // check, a logging smoke) reaches the board and never `nros`, and the
    // image's board features (RMW, link set, `[board_config]`) reach it only
    // through the adapter. Such an adapter carries the board half and leaves
    // the `nros` axes (edition, capabilities) out. With neither crate there is
    // nothing to attach a feature to; that is never silent.
    if deps.nros.is_none() && deps.board.is_none() {
        // Issue 2453 — a standalone C/C++ leaf (the bare-metal `{c,cpp}/talker`
        // were the in-tree ones until phase-553 W5 made them cmake components)
        // names `nros-c`/`nros-cpp`, not `nros`, and reaches its board through
        // `<entry>_nros_selection = { path = "build/nros/selection" }`: the
        // LEAF road's selection package (RFC-0098 D6, issue 1305), which that
        // road generates with the board, backend and runtime crates in it. It
        // shares the adapter's legacy NAME and is not this crate, so the
        // image's features already reach the entry and there is nothing for
        // the facade to write. Only a dependency at the adapter's own home is
        // a request for the adapter.
        let legacy = names::legacy_adapter_crate_name(entry_name);
        if let Some(path) = dependency_path(&manifest, &legacy)
            && !is_adapter_home(&path, entry_name)
        {
            return Ok(None);
        }
        let wanted = [
            names::adapter_crate_name(entry_name),
            names::legacy_adapter_crate_name(entry_name),
        ];
        if let Some(adapter) = wanted.iter().find(|n| {
            dependency_path(&manifest, n).is_some_and(|p| is_adapter_home(&p, entry_name))
        }) {
            return Err(eyre::eyre!(
                "facade: entry `{entry_name}` depends on its adapter `{adapter}`, but \
                 names neither `nros` nor an `nros-board-*` crate, so the adapter has no \
                 dependency to carry the image's features. Add the image's board crate \
                 (`nros-board-<board> = {{ path = ..., default-features = false }}`) \
                 or `nros` to `{}`, or drop the `{adapter}` dependency.",
                entry_manifest.display(),
            ));
        }
        eprintln!(
            "sync: entry `{entry_name}` names neither `nros` nor an `nros-board-*` \
             crate, so no adapter is written for it and its image's features reach \
             it from nowhere. Add the board crate and `{} = {{ path = \
             \"<ws>/generated/{}/{entry_name}\" }}` to `{}`.",
            names::adapter_crate_name(entry_name),
            names::ADAPTER_DIR,
            entry_manifest.display(),
        );
        return Ok(None);
    }

    let legacy = names::legacy_adapter_crate_name(entry_name);
    // Only the facade's own previous home counts: the seven fixture entries
    // name the same spelling for the LEAF-shaped package at
    // `build/nros/selection`, which is not this crate (phase-531 W7 step 3).
    let legacy_home = format!("{}/{entry_name}", names::LEGACY_ADAPTER_DIR);
    let (crate_name, dir) = if dependency_path(&manifest, &legacy)
        .is_some_and(|p| p.trim_end_matches('/').ends_with(&legacy_home))
    {
        eprintln!(
            "sync: `{entry_name}` depends on `{legacy}`, the adapter's previous name. \
             Rename the dependency to `{new} = {{ path = \"<ws>/generated/{dir}/{entry_name}\" }}`; \
             the old name is written only while entries migrate.",
            new = names::adapter_crate_name(entry_name),
            dir = names::ADAPTER_DIR,
        );
        (
            legacy,
            generated_root
                .join(names::LEGACY_ADAPTER_DIR)
                .join(entry_name),
        )
    } else {
        (
            names::adapter_crate_name(entry_name),
            generated_root.join(names::ADAPTER_DIR).join(entry_name),
        )
    };
    let adapter = AdapterSite {
        rmws,
        workspace,
        base_paths,
        entry_name,
        entry_dir,
        manifest: &manifest,
        deps: &deps,
        sys,
        bringup_dir,
        crate_name: &crate_name,
        dir: &dir,
    };

    std::fs::create_dir_all(dir.join("src")) // source-root: writes
        .wrap_err_with(|| format!("facade: create {}", dir.display()))?;
    if claimants.len() <= 1 {
        let claimant = claimants.first().map(String::as_str);
        let one = adapter.render(claimant)?;
        let changed = write_if_changed(&dir.join("Cargo.toml"), &one.body)?;
        let mut lib = String::from(ADAPTER_LIB_HEADER);
        lib.push_str(&one.items);
        write_if_changed(&dir.join("src/lib.rs"), &lib)?; // source-root: writes
        write_image_facts(&dir, [(claimant.map(str::to_string), one.facts.clone())])?;
        return Ok(Some(one.into_facade(
            entry_name,
            &dir,
            &crate_name,
            changed,
            None,
        )));
    }

    // ---- RFC-0071 D19: one adapter for every image naming this entry -------
    //
    // One directory, so its content cannot depend on which image was built
    // last: every image gets a cargo feature, `image-<id>`, holding exactly
    // what its own single-image adapter would have stated, and the build turns
    // on the one it is building. The lock then covers every image's edges and
    // does not move between them.
    let building = image.and(claim.image.clone());
    let mut per_image = Vec::new();
    for id in &claimants {
        per_image.push((id.clone(), adapter.render(Some(id))?));
    }
    let (body, lib) = merge_image_adapters(&crate_name, entry_name, &per_image)?;
    let changed = write_if_changed(&dir.join("Cargo.toml"), &body)?;
    for (id, one) in &per_image {
        write_if_changed(
            &dir.join("src").join(format!("{}.rs", image_module(id))), // source-root: writes
            &one.items,
        )?;
    }
    write_if_changed(&dir.join("src/lib.rs"), &lib)?; // source-root: writes
    write_image_facts(
        &dir,
        per_image
            .iter()
            .map(|(id, one)| (Some(id.clone()), one.facts.clone())),
    )?;
    let Some(building) = building else {
        // No image being built (a sync): the adapter is written for all of
        // them, and there is no one feature to turn on.
        let (_, first) = per_image.into_iter().next().expect("several claimants");
        return Ok(Some(first.into_facade(
            entry_name,
            &dir,
            &crate_name,
            changed,
            None,
        )));
    };
    let (_, one) = per_image
        .into_iter()
        .find(|(id, _)| *id == building)
        .ok_or_else(|| eyre::eyre!("facade: {entry_name}: `{building}` does not name it"))?;
    let feature = image_feature(&building);
    Ok(Some(one.into_facade(
        entry_name,
        &dir,
        &crate_name,
        changed,
        Some(feature),
    )))
}

/// The head of an adapter's `src/lib.rs`. History: phase-315 (the adapter);
/// the macros are RFC-0071 D11.
const ADAPTER_LIB_HEADER: &str = "//! Generated by `nros configure`. Do not edit.\n\
     //!\n\
     //! Its `Cargo.toml` carries the cargo features derived from the\n\
     //! bringup's `system.toml`; cargo's feature unification is what\n\
     //! delivers them. The macros below are the backend registration\n\
     //! `nros::main!` expands.\n\
     #![no_std]\n\n";

/// RFC-0071 D19 — the adapter feature that selects image `id`.
pub fn image_feature(id: &str) -> String {
    format!("image-{id}")
}

/// The module holding image `id`'s items in a multi-image adapter.
fn image_module(id: &str) -> String {
    format!(
        "image_{}",
        id.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
    )
}

/// What one owned entry's adapter is derived from, before the image is chosen.
struct AdapterSite<'a> {
    rmws: &'a RmwIndex,
    /// The workspace and its `--base-paths`: the search path the runtime
    /// interface refusal asks (issue 3146).
    workspace: &'a Path,
    base_paths: &'a [PathBuf],
    entry_name: &'a str,
    entry_dir: &'a Path,
    manifest: &'a toml::Value,
    deps: &'a RuntimeDeps,
    sys: &'a SystemToml,
    /// The bringup `sys` was read from, whose board network files state the
    /// image's networks.
    bringup_dir: &'a Path,
    crate_name: &'a str,
    dir: &'a Path,
}

/// One image's adapter: the whole `Cargo.toml`, and the `lib.rs` items after
/// the header.
struct ImageAdapter {
    body: String,
    items: String,
    nros_features: Vec<String>,
    board_features: Vec<String>,
    backend_features: Vec<String>,
    // #6375 -- what the image's RMW states, for `nros::main!` to read.
    facts: nros_orchestration_ir::image_facts::ImageFacts,
}

impl ImageAdapter {
    fn into_facade(
        self,
        entry: &str,
        dir: &Path,
        crate_name: &str,
        changed: bool,
        image_feature: Option<String>,
    ) -> Facade {
        Facade {
            entry: entry.to_string(),
            dir: dir.to_path_buf(),
            crate_name: crate_name.to_string(),
            nros_features: self.nros_features,
            board_features: self.board_features,
            backend_features: self.backend_features,
            changed,
            image_feature,
        }
    }
}

impl AdapterSite<'_> {
    /// The adapter image `image_id` needs (`None`: no image claims the entry
    /// by name, so `[system]` answers, as it always has).
    fn render(&self, image_id: Option<&str>) -> Result<ImageAdapter> {
        let Self {
            rmws,
            workspace,
            base_paths,
            entry_name,
            entry_dir,
            manifest,
            deps,
            sys,
            bringup_dir,
            crate_name,
            dir,
        } = *self;
        // Issue 2448 — `None` for a board-only entry: its adapter carries the
        // board half and no `nros` axes.
        let nros_path = deps.nros.clone();
        // ---- the three declared axes --------------------------------------
        let declared_rmw = declared_rmw(image_id, sys)?;
        let edition = sys.image_ros_edition(image_id)?;
        // Issue 2423 — the capability axes THIS image declares, not only
        // `[system]`'s.
        let image_sys = sys.with_image_features(image_id);
        let Derived {
            nros_features,
            mut board_features,
            backend_features,
        } = derive(
            rmws,
            workspace,
            base_paths,
            entry_name,
            &image_sys,
            edition,
            &declared_rmw,
            &image_backends(image_id, sys),
            nros_path.as_deref(),
            deps.board.as_ref().map(|(_, p)| p.as_path()),
        )?;
        if let Some((_, bd)) = &deps.board {
            apply_image_link(rmws, image_id, sys, &declared_rmw, bd, &mut board_features);
        }
        // GitHub #7073 -- the callback trace the image's knobs ask for.
        let mut nros_features = nros_features;
        apply_image_trace(
            image_id,
            sys,
            nros_path.as_deref(),
            deps.board.as_ref().map(|(_, p)| p.as_path()),
            &mut nros_features,
            &mut board_features,
        );
        // Issue 1340 / 1419 -- the host board's census and profile producers,
        // on unless the image states `producers = false`: the same rule the
        // generated entry's board line follows (`image_dependency_lines`), so
        // an owned entry, and a leaf on its adapter, build what they did on the
        // leaf's selection package (phase-531 W7 step 3).
        if let Some((krate, _)) = &deps.board {
            board_features.extend(crate::builder::entry::host_producer_features(
                krate,
                image_producers(image_id, sys),
            ));
            let mut seen = std::collections::BTreeSet::new();
            board_features.retain(|f| seen.insert(f.clone()));
        }

        // RFC-0071 D19 — an OPTIONAL backend dependency of another backend
        // than this image's belongs to one of the entry's own features
        // (`zenoh-reply-slots = ["dep:nros-rmw-zenoh"]`). Re-declaring it here
        // would link that backend into this image too; the image's own
        // backend is still re-declared, which is what turns it on.
        let direct_backend = deps.rmw_backend.as_ref().filter(|(krate, _)| {
            !deps.rmw_backend_optional
                || krate.starts_with(&format!("nros-rmw-{}", declared_rmw.replace('_', "-")))
        });

        // ---- render --------------------------------------------------------
        let mut body = render_manifest(
            crate_name,
            dir,
            nros_path.as_deref(),
            &nros_features,
            deps.board.as_ref(),
            &board_features,
            direct_backend,
            &backend_features,
            entry_name,
            &image_sys,
            edition,
        );
        let mut backends = image_backends(image_id, sys);
        backends.push(declared_rmw.clone());

        // ---- RFC-0071 D15: the backends the board does not link ------------
        let owned = owned_image_backends(
            rmws,
            entry_name,
            entry_dir,
            manifest,
            &backends,
            &image_sys,
            edition,
            deps.board.as_ref().map(|(_, p)| p.as_path()),
            &board_features,
        )?;
        let mut reexports = String::new();
        for b in &owned {
            reexports.push_str(&format!(
                "#[doc(hidden)]\npub use ::{} as {};\n",
                b.krate.replace('-', "_"),
                backend_link::reexport_name(&b.krate)
            ));
            // Already re-declared above as the entry's own direct backend.
            if direct_backend.is_some_and(|(n, _)| *n == b.krate) {
                continue;
            }
            // Sorted: this adapter's line has always listed them in order.
            let mut features = backend_link::with_platform_features(
                &b.features,
                &b.dir,
                &entry_platform_features(manifest),
            );
            features.sort();
            body.push_str(&format!(
                "{} = {{ path = {:?}, default-features = false, features = [{}] }}\n",
                b.krate,
                rel_from(dir, &b.dir),
                features
                    .iter()
                    .map(|f| format!("\"{f}\""))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // The dependency edge is still most of the payload. The one piece of
        // code is the backend registration `nros::main!` expands (RFC-0071
        // D11): the facade is the generated place that knows which backends
        // this image links, so the macro names none of them.
        let mut items = backend_link::with_image_arm(
            &render_backend_macros(rmws, entry_name, &backends)?,
            &backend_link::image_arm(&owned, backend_link::Root::Reexported),
        );
        if !reexports.is_empty() {
            // RFC-0071 D15 — the backends this adapter links for the entry,
            // which depends on this crate and not on them: the exported
            // macro's `(image)` arm reaches each as `$crate::<re-export>`.
            items.push('\n');
            items.push_str(&reexports);
        }
        Ok(ImageAdapter {
            body,
            items,
            nros_features,
            board_features,
            backend_features: if direct_backend.is_some() {
                backend_features
            } else {
                Vec::new()
            },
            // #6305 -- and the tick of the timing profile the image selects.
            facts: nros_orchestration_ir::image_facts::ImageFacts {
                session_drive: crate::orchestration::image_facts::session_drive_for_image(
                    rmws,
                    sys,
                    image_id,
                    Some(&declared_rmw),
                    bringup_dir,
                    crate::orchestration::nano_ros_root::resolve(None, workspace).as_deref(),
                ),
                // GitHub #6820 -- an image built for measurement is refused.
                measure_whole_tail: crate::orchestration::image_facts::measure_whole_tail_for_image(
                    sys,
                    image_id,
                    bringup_dir,
                    crate::orchestration::nano_ros_root::resolve(None, workspace).as_deref(),
                ),
                // GitHub #7802 -- the executor capacity the image states.
                executor_capacity: crate::orchestration::image_facts::executor_capacity_for_image(
                    sys,
                    image_id,
                    bringup_dir,
                    crate::orchestration::nano_ros_root::resolve(None, workspace).as_deref(),
                ),
                // GitHub #6307 -- the board's core count.
                board_cores: crate::orchestration::image_facts::board_cores_for_image(
                    sys,
                    image_id,
                    bringup_dir,
                    crate::orchestration::nano_ros_root::resolve(None, workspace).as_deref(),
                ),
                // GitHub #6597 -- the hops a sample takes into this image.
                transport: crate::orchestration::image_facts::transport_for_image(
                    rmws,
                    sys,
                    image_id,
                    Some(&declared_rmw),
                    bringup_dir,
                    crate::orchestration::nano_ros_root::resolve(None, workspace).as_deref(),
                ),
                ..crate::orchestration::image_facts::image_facts(
                    rmws,
                    Some(&declared_rmw),
                    crate::orchestration::image_facts::timing_profile(
                        sys,
                        image_id,
                        image_id
                            .and_then(|id| sys.image_for(id))
                            .and_then(|img| img.board)
                            .as_deref(),
                    )
                    .map_err(|e| eyre::eyre!("{e}"))?,
                    // GitHub #6763 -- and the WCET profile it selects, held to
                    // its board's platform.
                    crate::orchestration::image_facts::wcet_profile(
                        sys,
                        image_id,
                        image_id
                            .and_then(|id| sys.image_for(id))
                            .and_then(|img| img.board)
                            .and_then(|b| crate::orchestration::board_key::board_family(&b).ok())
                            .map(crate::orchestration::image_facts::family_platform),
                    )
                    .map_err(|e| eyre::eyre!("{e}"))?,
                    // #6308 -- the networks' clock facts.
                    crate::orchestration::image_facts::image_clocks(sys, bringup_dir, image_id),
                    crate::orchestration::image_facts::lifecycle_activation_us(sys, image_id),
                )?
            },
        })
    }
}

/// RFC-0071 D19 — fold the single-image adapters of the images that name one
/// entry into one crate: every dependency optional and featureless, and per
/// image a feature `image-<id>` turning on its dependencies with its own
/// feature lists. The `lib.rs` holds one module per image, compiled only under
/// its feature, re-exported at the root so `$crate::<re-export>` paths hold.
fn merge_image_adapters(
    crate_name: &str,
    entry_name: &str,
    per_image: &[(String, ImageAdapter)],
) -> Result<(String, String)> {
    use std::collections::BTreeMap;
    // dependency → its path (must agree across images)
    let mut paths: BTreeMap<String, String> = BTreeMap::new();
    // image → its activations
    let mut features: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, one) in per_image {
        let doc: toml::Table = toml::from_str(&one.body)
            .wrap_err_with(|| format!("facade: {entry_name}: image `{id}`'s adapter"))?;
        let mut acts = Vec::new();
        if let Some(d) = doc.get("dependencies").and_then(|d| d.as_table()) {
            for (k, v) in d {
                let path = v
                    .get("path")
                    .and_then(|p| p.as_str())
                    .ok_or_else(|| eyre::eyre!("facade: {entry_name}: `{k}` has no path"))?;
                if v.get("default-features").and_then(|b| b.as_bool()) != Some(false) {
                    eyre::bail!(
                        "facade: {entry_name}: image `{id}`'s adapter keeps `{k}`'s default \
                         features, which one shared adapter cannot vary by image"
                    );
                }
                match paths.get(k) {
                    Some(p) if p != path => eyre::bail!(
                        "facade: {entry_name}: the images naming this entry reach `{k}` at two \
                         paths ({p}, {path}); one adapter cannot hold both"
                    ),
                    _ => {
                        paths.insert(k.clone(), path.to_string());
                    }
                }
                acts.push(format!("dep:{k}"));
                for f in v
                    .get("features")
                    .and_then(|f| f.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f.as_str())
                {
                    acts.push(format!("{k}/{f}"));
                }
            }
        }
        features.insert(image_feature(id), acts);
    }
    let ids: Vec<&str> = per_image.iter().map(|(id, _)| id.as_str()).collect();
    let quoted = |v: &[String]| {
        v.iter()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // RFC-0071 D19: one adapter feature per image.
    let mut body = format!(
        // source-root: writes
        "# GENERATED by `nros configure` / `nros build` — do not edit, do not commit.\n\
         #\n\
         # Selection adapter for the owned entry `{entry_name}`, which images {images}\n\
         # all name. Each image's selection is the feature\n\
         # `image-<id>`; `nros build` turns on the one it builds. Edit\n\
         # `system.toml`, not this file.\n\n\
         [package]\n\
         name = \"{crate_name}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\n\
         [lib]\n\
         path = \"src/lib.rs\"\n\n\
         [features]\n",
        images = ids.join(", "),
    );
    for (f, acts) in &features {
        body.push_str(&format!("{f} = [{}]\n", quoted(acts)));
    }
    body.push_str("\n[dependencies]\n");
    for (k, p) in &paths {
        body.push_str(&format!(
            "{k} = {{ path = {p:?}, default-features = false, optional = true }}\n"
        ));
    }
    let any = ids
        .iter()
        .map(|id| format!("feature = {:?}", image_feature(id)))
        .collect::<Vec<_>>()
        .join(", ");
    let mut lib = String::from(ADAPTER_LIB_HEADER);
    // RFC-0071 D19
    lib.push_str(&format!(
        "#[cfg(not(any({any})))]\n\
         compile_error!(\"`{crate_name}` serves several images and none is selected: build \
         `{entry_name}` with `nros build <bringup>:<image>`\");\n\n"
    ));
    for id in &ids {
        let f = image_feature(id);
        let m = image_module(id);
        lib.push_str(&format!(
            "#[cfg(feature = {f:?})]\nmod {m};\n#[cfg(feature = {f:?})]\n#[allow(unused_imports)]\npub use {m}::*;\n"
        ));
    }
    Ok((body, lib))
}

/// RFC-0071 D13 — what a GENERATED entry states itself, with no selection
/// package between it and the crates it selects.
///
/// The same derivation [`write_facade`] writes into a package ([`derive`]),
/// handed back for `builder::entry` to put on the entry's own dependency lines,
/// plus the registration macros a selection package's `lib.rs` used to hold,
/// rendered crate-local for the entry's source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntrySelection {
    /// Features on the `nros` umbrella: edition, capabilities and the
    /// type-descriptor marker.
    pub nros_features: Vec<String>,
    /// Features on the board crate: its non-RMW defaults, one `rmw-<x>` per
    /// linked backend, and the edition when the board forwards it.
    pub board_features: Vec<String>,
    /// Features on a direct `nros-rmw-*` dependency: the edition and the
    /// backend capabilities. Each is named only where that crate declares it.
    pub backend_features: Vec<String>,
    /// `__nros_register_backends!` and `__nros_register_type!`, as crate-local
    /// `macro_rules!` for the entry's crate root.
    pub registration: String,
    /// RFC-0071 D15 — the backends the board crate does not link, which the
    /// entry links itself through a direct path dependency and registers
    /// through the macro's `(image)` arm. A refusal is carried, not raised:
    /// only the writer knows whether the image has a west half, whose own
    /// backend dependency is D15's there ([`crate::builder::entry`]).
    pub image_backends: Vec<std::result::Result<ImageBackend, String>>,
}

/// Derive [`EntrySelection`] for the generated entry `entry_name` of the
/// bringup `sys` (RFC-0071 D13).
///
/// `board_dir` is the board crate the entry depends on, `None` for a board
/// with no crate.
///
/// The adapter over [`entry_selection_in`] for `cmd/build.rs`, which holds the
/// workspace: the index is the workspace's ([`rmw_index::for_workspace`],
/// memoised, so every image of one invocation shares one scan), so a provider
/// in the workspace (`rmw = "acme"`) resolves exactly as an in-tree one does
/// (RFC-0071 D14). Until phase-545 W3 this scanned the SDK root alone and
/// refused every workspace provider on the `nros build` road — issue 2295.
///
/// [`rmw_index::for_workspace`]: crate::orchestration::rmw_index::for_workspace
pub fn entry_selection(
    workspace: &Path,
    base_paths: &[PathBuf],
    entry_name: &str,
    sys: &SystemToml,
    nano_ros_root: &Path,
    board_dir: Option<&Path>,
) -> Result<EntrySelection> {
    let rmws = crate::orchestration::rmw_index::for_workspace(workspace)?;
    entry_selection_in(
        &rmws,
        workspace,
        base_paths,
        entry_name,
        sys,
        nano_ros_root,
        board_dir,
    )
}

/// [`entry_selection`] with every RMW name resolved through `rmws`.
pub fn entry_selection_in(
    rmws: &RmwIndex,
    workspace: &Path,
    base_paths: &[PathBuf],
    entry_name: &str,
    sys: &SystemToml,
    nano_ros_root: &Path,
    board_dir: Option<&Path>,
) -> Result<EntrySelection> {
    let nros_path = nano_ros_root.join("packages/api/nros");
    let claimed = claimed_image_id(entry_name, sys);
    let declared_rmw = declared_rmw(claimed.as_deref(), sys)?;
    let edition = sys.image_ros_edition(claimed.as_deref())?;
    let backends = image_backends(claimed.as_deref(), sys);
    // Issue 2700 -- the capability axes the CLAIMED image builds with: its own
    // `features` and `node_interfaces` over the system's, which the sizing
    // descriptor reads off the same image.
    let image_sys = sys.with_image_features(claimed.as_deref());
    let Derived {
        nros_features,
        mut board_features,
        backend_features,
    } = derive(
        rmws,
        workspace,
        base_paths,
        entry_name,
        &image_sys,
        edition,
        &declared_rmw,
        &backends,
        Some(&nros_path),
        board_dir,
    )?;
    if let Some(bd) = board_dir {
        apply_image_link(
            rmws,
            claimed.as_deref(),
            sys,
            &declared_rmw,
            bd,
            &mut board_features,
        );
    }
    // GitHub #7073 -- the callback trace the image's knobs ask for.
    let mut nros_features = nros_features;
    apply_image_trace(
        claimed.as_deref(),
        sys,
        Some(&nros_path),
        board_dir,
        &mut nros_features,
        &mut board_features,
    );
    let mut linked = backends;
    linked.push(declared_rmw);
    let image_backends = backend_link::image_backends(
        rmws,
        entry_name,
        &linked,
        &image_sys,
        edition,
        board_dir,
        &board_features,
    )?;
    Ok(EntrySelection {
        nros_features,
        board_features,
        backend_features,
        registration: render_backend_macros_local(rmws, entry_name, &linked)?,
        image_backends,
    })
}

/// The backend registration an image's entry expands, as two `macro_rules!`
/// the selection package exports (RFC-0071 D11, phase-506 W2).
///
/// `nros::main!` used to hold a closed `match` from backend name to crate
/// (~~`rmw_crate_ident`~~, issue 1298), which named three of the four backends.
/// The call now comes from each backend's own `[rmw.provides.cargo]` statement
/// and is written here, where the image's backend set is known.
///
/// Macros rather than functions because they expand IN THE ENTRY, which
/// already depends on its backend crates — the selection package does not
/// have to, and a backend reached only through a board feature still resolves.
///
/// * `__nros_register_backends!()` registers every backend the image links;
///   `__nros_register_backends!(gated)` gates each call on the entry's own
///   `rmw-<x>` feature, for an entry built with a Kconfig-chosen feature set.
/// * `__nros_register_type!("<rmw>", T)` stages `T` with a backend that needs
///   per-type descriptors, and expands to nothing for any other backend.
fn render_backend_macros(rmws: &RmwIndex, image: &str, backends: &[String]) -> Result<String> {
    render_backend_macros_inner(rmws, image, backends, false, true)
}

/// [`render_backend_macros`] for a generated entry's own source (RFC-0071
/// D13): crate-local `macro_rules!`, not exported, which `nros::main!` reaches
/// by bare name because they are defined above it. `unused_macros` is allowed
/// because only the Zephyr arm and a `[[bridge]]` entry call them, plus the
/// ordinary arms' `(image)` call for a backend the board does not link
/// (RFC-0071 D15, [`backend_link`]); every other backend the board registers
/// in its boot path.
fn render_backend_macros_local(
    rmws: &RmwIndex,
    image: &str,
    backends: &[String],
) -> Result<String> {
    render_backend_macros_inner(rmws, image, backends, false, false)
}

/// `image` names the image (or entry) in a refusal: a backend name the index
/// cannot resolve is RFC-0071 D5's error, naming the backend, the image and
/// the search, never a registration silently left out (D14).
fn render_backend_macros_inner(
    rmws: &RmwIndex,
    image: &str,
    backends: &[String],
    always_gated: bool,
    exported: bool,
) -> Result<String> {
    let mut rows = Vec::new();
    for b in backends {
        rows.push(rmws.resolve(b).map_err(|e| {
            eyre::eyre!("image `{image}` links rmw `{b}`, which does not resolve: {e}")
        })?);
    }
    rows.sort_by(|a, b| a.declared.cmp(&b.declared));
    rows.dedup_by(|a, b| a.declared == b.declared);
    let calls: Vec<(String, String)> = rows
        .iter()
        .filter(|r| !r.descriptor.register_crate.is_empty())
        .map(|r| {
            (
                r.cargo_feature.clone(),
                format!(
                    "::{}::{}()",
                    r.descriptor.register_crate.replace('-', "_"),
                    r.descriptor.register_fn
                ),
            )
        })
        .collect();
    let attrs = if exported {
        "#[doc(hidden)]\n#[macro_export]\n"
    } else {
        "#[allow(unused_macros)]\n"
    };
    let mut out = format!("{attrs}macro_rules! __nros_register_backends {{\n    () => {{{{\n");
    for (feature, call) in &calls {
        if always_gated {
            out.push_str(&format!(
                "        #[cfg(feature = {feature:?})]\n        {{\n            let _ = {call};\n        }}\n"
            ));
        } else {
            out.push_str(&format!("        let _ = {call};\n"));
        }
    }
    out.push_str("    }};\n    (gated) => {{\n");
    for (feature, call) in &calls {
        out.push_str(&format!(
            "        #[cfg(feature = {feature:?})]\n        {{\n            let _ = {call};\n        }}\n"
        ));
    }
    // phase-531 W6 — `(gated)` is the ZEPHYR arm's call, and on Zephyr a
    // backend with no rlib (`backend_link::is_cmake_only`: Cyclone DDS) is a
    // C/C++ library the nano-ros module compiles into the image. Its Rust call
    // above stays off (the entry declares the feature empty and does not enable
    // it), so what registers it is the module's `nros_app_register_backends`
    // stub, which calls the Kconfig-selected `nros_rmw_<x>_register`. The
    // hand-written leaves reached that stub through
    // `nros::zephyr_component_main!`; a generated entry expands `nros::main!`,
    // which called nothing, so the stub's object was garbage-collected along
    // with the backend's register function and the image booted with an empty
    // registry. This strong reference is the call AND the link anchor (the
    // staticlib DCE class, issues 0155/0163). Ungated: the stub is itself
    // Kconfig-gated, and registering a name twice overwrites the slot.
    if rows.iter().any(|r| backend_link::is_cmake_only(r)) {
        out.push_str(
            "        {\n            unsafe extern \"C\" {\n                \
             fn nros_app_register_backends();\n            }\n            \
             // SAFETY: the nano-ros Zephyr module defines this C hook; it takes\n            \
             // no arguments and only calls the backend's register entry.\n            \
             unsafe { nros_app_register_backends() };\n        }\n",
        );
    }
    out.push_str("    }};\n}\n\n");
    out.push_str(&format!("{attrs}macro_rules! __nros_register_type {{\n"));
    for r in rows
        .iter()
        .filter(|r| !r.descriptor.type_register_crate.is_empty())
    {
        out.push_str(&format!(
            "    ({:?}, $t:ty) => {{{{\n        let _ = ::{}::register::<$t>();\n    }}}};\n",
            r.declared,
            r.descriptor.type_register_crate.replace('-', "_")
        ));
    }
    out.push_str("    ($rmw:literal, $t:ty) => {{}};\n}\n");
    Ok(out)
}

/// The features one image's selection names, derived from its `system.toml`.
struct Derived {
    /// On the `nros` umbrella: edition, capabilities, RMW markers.
    nros_features: Vec<String>,
    /// On the board crate: its non-RMW defaults plus one `rmw-*` per backend.
    board_features: Vec<String>,
    /// On a direct `nros-rmw-*` backend dep: edition and backend capabilities.
    backend_features: Vec<String>,
}

/// Derive the three feature lists for one image (`entry_name` names it in
/// diagnostics). Issue 1305 — shared by the adapter ([`write_facade`]) and
/// the generated entry, so both select the same features from the same
/// declaration.
#[allow(clippy::too_many_arguments)]
fn derive(
    rmws: &RmwIndex,
    workspace: &Path,
    base_paths: &[PathBuf],
    entry_name: &str,
    sys: &SystemToml,
    edition: rosidl_codegen::RosEdition,
    declared_rmw: &str,
    backends: &[String],
    nros_path: Option<&Path>,
    board_dir: Option<&Path>,
) -> Result<Derived> {
    let rmw = rmws
        .resolve(declared_rmw)
        .map_err(|e| eyre::eyre!("facade: {entry_name}: {e}"))?;

    // `nros` carries the edition and the capabilities; the BOARD crate SELECTS
    // the RMW (phase-248 C5b — its `rmw-X` feature self-links and registers the
    // backend, and brings the concrete platform impl). Splitting them is not a
    // style choice: putting `rmw-zenoh` on `nros` selects nothing.
    //
    // Issue 1295 — but "selects nothing" is not "is never needed". A backend
    // that resolves type descriptors at RUNTIME needs `nros`'s
    // `needs-type-descriptors` (a capability marker, not a selector): without
    // it the generic path never registers a descriptor, and every generated
    // Rust entry on Cyclone opened its session and then died at the first node
    // with `NodeError::Transport(PublisherCreationFailed)`. The board's own
    // `rmw-cyclonedds` is `dep:nros-rmw-cyclonedds-sys` — the backend — so it
    // cannot stand in for this.
    //
    // Which backends need it is the DESCRIPTOR's statement
    // (`[rmw.provides.cargo] type_register_crate`), never a list here, and
    // `nros` names the capability rather than a backend (RFC-0071, phase-506
    // W4d — it was `nros/rmw-cyclonedds`).
    let mut nros_features = vec![edition.cargo_feature().to_string()];
    // Issue 2448 — no `nros` dependency, no `nros` axes. The capability loop
    // below still runs: its refusal is about the declaration, not the crate.
    //
    // Issue 2487 — a declared capability the backend does not carry is
    // REFUSED, never omitted. This warned and dropped the `nros` half, which
    // did not stop a node package naming `nros/safety-e2e` itself, so a
    // `safety` image on a backend with no CRC carrier built and reported every
    // sample valid. One predicate for every road:
    // `backend_link::undeclared_capability_refusal`.
    if let Some(refusal) = backend_link::undeclared_capability_refusal(rmws, &rmw, sys) {
        return Err(eyre::eyre!("image `{entry_name}`: {refusal}"));
    }
    // Issue 2704 -- and an enabled node interface whose runtime types this
    // backend cannot be given is refused, never booted without its services.
    // Issue 3146 -- asked of the workspace's search path (its interface roots,
    // then the exported value), as the west road asks it.
    let find_pkg = backend_link::workspace_interface_lookup(workspace, base_paths);
    if let Some(refusal) = backend_link::runtime_interface_types_refusal(&rmw, sys, &find_pkg) {
        return Err(eyre::eyre!("image `{entry_name}`: {refusal}"));
    }
    // A node that would serve services (the stock parameter services,
    // lifecycle) on a backend that cannot create them is refused, never booted
    // without them: `backend_link::unservable_services_refusal`.
    if let Some(refusal) = backend_link::unservable_services_refusal(entry_name, &rmw, sys) {
        return Err(eyre::eyre!("{refusal}"));
    }
    for cap in cargo_nano_ros::capability_resolver::CAPABILITIES {
        if !sys.capability_enabled(cap.declared) {
            continue;
        }
        if let Some(f) = cap.nros_feature {
            nros_features.push(f.to_string());
        }
    }
    // Issue 1295 — the type-descriptor marker, when ANY backend this image
    // links (a bridge links two) registers per-type descriptors.
    let mut needs_types = !rmw.descriptor.type_register_crate.is_empty();
    for extra in backends {
        match rmws.resolve(extra) {
            Ok(r) => needs_types |= !r.descriptor.type_register_crate.is_empty(),
            Err(e) => return Err(eyre::eyre!("facade: {entry_name}: {e}")),
        }
    }
    if needs_types && nros_path.is_some_and(|p| crate_declares_feature(p, NEEDS_TYPE_DESCRIPTORS)) {
        nros_features.push(NEEDS_TYPE_DESCRIPTORS.to_string());
    }

    nros_features.sort();
    nros_features.dedup();
    if nros_path.is_none() {
        nros_features.clear();
    }

    // Only emit a feature the board crate actually DECLARES.
    //
    // W1 assumed "the board crate carries the RMW". That holds for 18 of the 23
    // board crates and is false for five — `nros-board-zephyr` declares only
    // `sched_tasks` and `zephyr-edf`, because on Zephyr the RMW rides on the entry's
    // own `[features] rmw-zenoh` plus a direct `nros-rmw-zenoh` dep instead.
    // Emitting it unconditionally is not a silent mistake, it is a hard cargo
    // error that killed the whole zephyr fixture lane:
    //
    //     package zephyr_entry_nros_selection depends on `nros-board-zephyr`
    //     with feature `rmw-zenoh` but `nros-board-zephyr` does not have that
    //     feature. available features: sched tasks, zephyr-edf
    //
    // When the board has no such feature the facade stays silent about the RMW
    // for that dep — the entry's own selector is then the only one, which is
    // correct rather than a fallback.
    //
    // Issue 0831 — and the reason the dep is rendered `default-features = false`
    // below. Naming `rmw-cyclonedds` while the board's `default = ["rmw-zenoh"]`
    // still applies gets BOTH: cargo unions features, it cannot subtract a
    // default (issue 0270). The image then carries two backends and the runtime
    // refuses to pick — `more than one RMW backend is registered and no
    // $NROS_RMW selector was set` — which is honest but is not a working image.
    //
    // So the defaults are carved out and re-supplied MINUS any `rmw-*`: the
    // board keeps its `ethernet` / `image-runtime`, and the RMW is named once,
    // by the facade.
    let board_features: Vec<String> = match board_dir {
        Some(path) => {
            let mut f: Vec<String> = crate_default_features(path)
                .into_iter()
                .filter(|d| !d.starts_with("rmw-"))
                .collect();
            // One `rmw-*` per backend this image must LINK, not only its
            // default — see `image_backends`. A bridge needs two; every other
            // image resolves to exactly the one it already had.
            let mut wanted = vec![rmw.cargo_feature.clone()];
            for extra in backends {
                match rmws.resolve(extra) {
                    Ok(r) => wanted.push(r.cargo_feature.clone()),
                    // A domain naming an unknown RMW is the SYSTEM's error and
                    // is reported where the system is resolved; silently
                    // dropping it here would emit a facade missing a backend
                    // and fail at link with no mention of the declaration.
                    Err(e) => {
                        return Err(eyre::eyre!("facade: {entry_name}: {e}"));
                    }
                }
            }
            for cf in wanted {
                if crate_declares_feature(path, &cf) {
                    f.push(cf);
                }
            }
            // Issue 1305 — the EDITION on the board crate, for a board that
            // forwards it to its backend (`nros-board-linux`'s `ros-<ed>` =
            // `nros-rmw-zenoh?/ros-<ed>`). The umbrella's `ros-<ed>` reaches
            // `nros-node` only, and the zenoh keyexpr gates its RIHS01 tail on
            // the BACKEND's own feature, so without this a jazzy image would
            // advertise humble's `TypeHashNotSupported`. Asked of the crate,
            // like the RMW: a board with no such feature stays silent.
            if crate_declares_feature(path, edition.cargo_feature()) {
                f.push(edition.cargo_feature().to_string());
            }
            // Issue 2423 — target 3 of a capability row: the BOARD crate's
            // forward of the backend feature (`nros-board-linux`'s
            // `link-tls = ["nros-rmw-zenoh?/link-tls"]`). A board image links
            // its backend through the board, so without this an image's
            // `features = ["link-tls"]` reached no crate. Each one is asked of
            // the board, like the RMW and the edition: a board that does not
            // forward a feature stays silent and the backend line (target 2)
            // is the only carrier.
            for feat in backend_link::capability_features(&rmw, sys) {
                if crate_declares_feature(path, &feat) {
                    f.push(feat);
                }
            }
            f.sort();
            f.dedup();
            f
        }
        None => Vec::new(),
    };

    // A direct backend dep gets the edition (and any capability the backend
    // itself implements, e.g. safety-e2e's CRC path), NOT the `rmw-*` selector
    // — naming the backend crate already selects it. RFC-0071 D9's one
    // derivation, shared with every road's backend line (issue 2393).
    let backend_features = backend_link::derived_features(&rmw, sys, edition);

    Ok(Derived {
        nros_features,
        board_features,
        backend_features,
    })
}

/// The crate's own `[features] default` list.
///
/// Sibling of [`crate_declares_feature`], and read for the same reason: the
/// board crate is the authority on what it declares, not a table here.
///
/// Used to CARVE OUT the board's default RMW without losing the rest of its
/// defaults (issue 0831, the shape issue 0270 recorded). Boards do not put the
/// same things there — `nros-board-linux` defaults to `["rmw-zenoh"]`, but
/// `nros-board-esp32-qemu` and `nros-board-mps2-an385` default to
/// `["ethernet", "rmw-zenoh"]` and the NuttX boards to `["image-runtime"]`,
/// which carries two lang items. A blanket `default-features = false` would
/// silently drop `ethernet` and the panic handler along with the backend.
fn crate_default_features(dir: &Path) -> Vec<String> {
    let Ok(raw) = crate::configure_stamp::read_external(&dir.join("Cargo.toml")) else {
        return Vec::new();
    };
    toml::from_str::<toml::Value>(&raw)
        .ok()
        .and_then(|v| {
            v.get("features")?.get("default")?.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// phase-531 W4 — the link the image's locator names is a board feature
/// choice on the mps2 bare-metal crate (`serial` instead of `ethernet`),
/// exactly as for a leaf's selection package: the workspace scaffold's first
/// image dials the router over the board's UART. ONE spelling for both the
/// generated entry ([`entry_selection`]) and an owned entry's adapter
/// ([`write_facade`]), so the two cannot disagree about the link.
fn apply_image_link(
    rmws: &RmwIndex,
    image_id: Option<&str>,
    sys: &SystemToml,
    declared_rmw: &str,
    board_dir: &Path,
    board_features: &mut Vec<String>,
) {
    // GitHub #7695 -- an RMW whose descriptor states it has no wire
    // (`[rmw.facts] wire = false`) takes the board's transport-less form. An
    // unstated fact is unknown, so it keeps the link.
    let rmw_has_wire = rmws
        .resolve(declared_rmw)
        .ok()
        .and_then(|r| r.states_fact("wire"))
        != Some(false);
    let image = image_id.and_then(|id| sys.image.get(id).cloned());
    let base = sys.image_defaults.clone().unwrap_or_default();
    let locator = image
        .map(|i| i.with_base(&base))
        .and_then(|i| i.locator)
        .or_else(|| sys.system.locator.clone());
    let transport = locator
        .as_deref()
        .and_then(nros_orchestration_ir::leaf_system::link_kind_of_locator);
    crate::builder::entry::image_link_features(
        transport,
        declared_rmw,
        rmw_has_wire,
        board_features,
        |f| crate_declares_feature(board_dir, f),
    );
    board_features.sort();
    board_features.dedup();
}

/// The callback-trace features an image's knobs turn on (GitHub #7073).
///
/// `trace.callbacks` (`NROS_TRACE_CALLBACKS`) turns on `nros/trace-callbacks`,
/// the hooks. With a non-zero `trace.ring_bytes` (`NROS_TRACE_RING_BYTES`, by
/// default 8192) the BOARD's `trace-ring` is turned on too, which links the
/// portable timestamped ring and makes it the default sink. Only a board with
/// no platform recorder of its own declares `trace-ring`, so asking the crate,
/// as for the RMW, is what keeps the ring off Zephyr (whose recorder is CTF).
///
/// The value is the image's own (`[image.<id>.knobs]` over
/// `[image_defaults.knobs]`), with the environment above it, the knob ladder's
/// order. A value that is not a bool or an integer is left for the build's own
/// knob reader to refuse.
fn apply_image_trace(
    image_id: Option<&str>,
    sys: &SystemToml,
    nros_path: Option<&Path>,
    board_dir: Option<&Path>,
    nros_features: &mut Vec<String>,
    board_features: &mut Vec<String>,
) {
    let rows = image_id
        .and_then(|id| sys.image_for(id))
        .and_then(|image| crate::cmd::leaf_settings::image_block_layers(None, &image, None).ok())
        .unwrap_or_default();
    let read = |name: &str| -> Option<String> {
        std::env::var(name)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| rows.get(name).cloned())
    };
    let callbacks = read("NROS_TRACE_CALLBACKS").is_some_and(|v| knob_bool(&v));
    if !callbacks {
        return;
    }
    if nros_path.is_some_and(|p| crate_declares_feature(p, TRACE_CALLBACKS)) {
        nros_features.push(TRACE_CALLBACKS.to_string());
        nros_features.sort();
        nros_features.dedup();
    }
    let ring_bytes = read("NROS_TRACE_RING_BYTES")
        .map(|v| v.trim().parse::<u64>().unwrap_or(1))
        .unwrap_or(1);
    if ring_bytes > 0 && board_dir.is_some_and(|p| crate_declares_feature(p, TRACE_RING)) {
        board_features.push(TRACE_RING.to_string());
        board_features.sort();
        board_features.dedup();
    }
}

/// A knob bool as the build reads one: `1`, `y`, `yes`, `true` or `on`.
fn knob_bool(v: &str) -> bool {
    matches!(
        v.trim().trim_matches('"').to_ascii_lowercase().as_str(),
        "1" | "y" | "yes" | "true" | "on"
    )
}

/// `nros`'s callback-trace hooks (GitHub #7073).
const TRACE_CALLBACKS: &str = "trace-callbacks";
/// A board's portable trace ring, declared only by a board with no platform
/// recorder (GitHub #7073).
const TRACE_RING: &str = "trace-ring";

/// Does the crate at `dir` declare `feature` in its `[features]` table?
///
/// Read from the manifest rather than assumed from the crate's name: the board
/// crates genuinely disagree about whether they own the RMW axis, and guessing
/// from a naming convention is what produced the zephyr breakage.
///
/// (This paragraph had drifted onto [`crate_default_features`] below, where it
/// read as that function's first half; phase-470 W5.b2 put it back when it made
/// this the one spelling for all three callers.)
///
/// THE one spelling: `builder::west_app` and `builder::entry`'s derived board
/// features both ask through here. It was copied once already, byte for byte,
/// and W5.b2 wanted a third — three copies of a four-line predicate is how a
/// rule ends up true in two places and not the third.
pub(crate) fn crate_declares_feature(dir: &Path, feature: &str) -> bool {
    let Ok(raw) = crate::configure_stamp::read_external(&dir.join("Cargo.toml")) else {
        // Unreadable manifest: emit nothing rather than emit something cargo
        // will reject. A missing feature is a build the user can still fix; a
        // bogus one fails resolution outright.
        return false;
    };
    toml::from_str::<toml::Value>(&raw)
        .ok()
        .and_then(|v| v.get("features").and_then(|f| f.as_table()).cloned())
        .is_some_and(|t| t.contains_key(feature))
}

/// The `path` of the dependency `name` (hyphens folded) in any dependency
/// table of `manifest`, target-scoped ones included.
/// Whether a dependency `path` points at the facade's adapter for `entry`:
/// `<ws>/generated/<ADAPTER_DIR>/<entry>`, or its previous home under
/// `LEGACY_ADAPTER_DIR`. Anything else spelt with the adapter's legacy name is
/// the leaf road's selection package (issue 2453).
fn is_adapter_home(path: &str, entry: &str) -> bool {
    use nros_orchestration_ir::entry_names as names;
    let path = path.trim_end_matches('/');
    [names::ADAPTER_DIR, names::LEGACY_ADAPTER_DIR]
        .iter()
        .any(|dir| path.ends_with(&format!("{dir}/{entry}")))
}

fn dependency_path(manifest: &toml::Value, name: &str) -> Option<String> {
    let scopes = std::iter::once(manifest).chain(
        manifest
            .get("target")
            .and_then(|t| t.as_table())
            .into_iter()
            .flat_map(|t| t.values()),
    );
    scopes
        .filter_map(|s| s.get("dependencies").and_then(|d| d.as_table()))
        .flat_map(|deps| deps.iter())
        .find(|(k, _)| k.replace('-', "_") == name)
        .and_then(|(_, v)| v.get("path")?.as_str().map(str::to_string))
}

/// Pull the `nros`, `nros-board-*` and `nros-rmw-*` deps out of the entry's
/// manifest.
///
/// A PATH dep is taken as written. A registry-style one (no `path`) is located
/// where `nros sync`'s `[patch.crates-io]` sends it, `sdk_root` plus the same
/// crate lookup the patch writer uses, so the facade and the entry name one
/// package. Without that, a scaffolded entry got no facade at all, and
/// `nros::main!` refused it naming `nros sync` as the remedy (issue 2152).
fn runtime_deps(manifest: &toml::Value, entry_dir: &Path, sdk_root: Option<&Path>) -> RuntimeDeps {
    let mut out = RuntimeDeps::default();
    let Some(table) = manifest.get("dependencies").and_then(|d| d.as_table()) else {
        return out;
    };
    for (name, spec) in table {
        let wanted =
            name == "nros" || name.starts_with("nros-board-") || name.starts_with("nros-rmw-");
        if !wanted {
            continue;
        }
        let abs = match spec.get("path").and_then(|p| p.as_str()) {
            // Keep it lexical — `canonicalize` would resolve symlinked checkouts
            // to a path outside the workspace, and the manifest needs a path
            // cargo can read back relative to the facade.
            Some(rel) => crate::builder::paths::lexical_normalize(&entry_dir.join(rel)),
            None => {
                let Some(dir) = sdk_root
                    .zip(crate::cmd::ws::nros_crate_subpath(name))
                    .map(|(root, sub)| root.join(sub))
                    .filter(|d| d.join("Cargo.toml").is_file())
                else {
                    continue;
                };
                dir
            }
        };
        if name == "nros" {
            out.nros = Some(abs);
        } else if name.starts_with("nros-board-") {
            out.board = Some((name.clone(), abs));
        } else if name.starts_with("nros-rmw-") {
            out.rmw_backend_optional = spec.get("optional").and_then(|o| o.as_bool()) == Some(true);
            out.rmw_backend = Some((name.clone(), abs));
        }
    }
    out
}

/// RFC-0071 D15 for an OWNED entry: the backends its adapter links, because
/// the board does not and the entry does not depend on them itself.
///
/// * An owned entry with a west half (a Zephyr application, whose
///   `CMakeLists.txt` finds Zephyr) is skipped: its own backend dependency is
///   D15's (amended ruling 2), and its output is unchanged.
/// * A backend the entry names directly is linked by the entry; the adapter
///   still re-declares it for the features and registers it.
/// * Amended ruling 4 — when the entry depends on neither its adapter nor the
///   backend's crate, nothing would link the backend, and the configure is
///   refused.
#[allow(clippy::too_many_arguments)]
fn owned_image_backends(
    rmws: &RmwIndex,
    entry_name: &str,
    entry_dir: &Path,
    manifest: &toml::Value,
    linked: &[String],
    sys: &SystemToml,
    edition: rosidl_codegen::RosEdition,
    board_dir: Option<&Path>,
    board_features: &[String],
) -> Result<Vec<ImageBackend>> {
    if crate::builder::west_app::cmakelists_finds_zephyr(entry_dir) {
        return Ok(Vec::new());
    }
    use nros_orchestration_ir::entry_names as names;
    let keys = dependency_keys(manifest);
    let names_adapter = [
        names::adapter_crate_name(entry_name),
        names::legacy_adapter_crate_name(entry_name),
    ]
    .iter()
    .any(|n| keys.contains(n));
    let mut out = Vec::new();
    for row in backend_link::image_backends(
        rmws,
        entry_name,
        linked,
        sys,
        edition,
        board_dir,
        board_features,
    )? {
        let b = row.map_err(|e| eyre::eyre!("facade: {e}"))?;
        if !names_adapter && !keys.contains(&b.krate.replace('-', "_")) {
            // RFC-0071 D15
            return Err(eyre::eyre!(
                "facade: entry `{entry_name}` runs rmw `{rmw}`, which its board crate does \
                 not link, and the entry depends on neither its adapter `{adapter}` nor \
                 `{krate}`: nothing would link the backend. Add `{adapter} = {{ path = \
                 \"<ws>/generated/{dir}/{entry_name}\" }}` to its `[dependencies]`.",
                rmw = b.rmw,
                adapter = names::adapter_crate_name(entry_name),
                krate = b.krate,
                dir = names::ADAPTER_DIR,
            ));
        }
        out.push(b);
    }
    Ok(out)
}

/// Every dependency key of `manifest`, target-scoped tables included, with
/// hyphens folded to underscores.
fn dependency_keys(manifest: &toml::Value) -> Vec<String> {
    let scopes = std::iter::once(manifest).chain(
        manifest
            .get("target")
            .and_then(|t| t.as_table())
            .into_iter()
            .flat_map(|t| t.values()),
    );
    let mut keys = Vec::new();
    for scope in scopes {
        if let Some(deps) = scope.get("dependencies").and_then(|d| d.as_table()) {
            keys.extend(deps.keys().map(|k| k.replace('-', "_")));
        }
    }
    keys
}

/// The `platform-*` features an entry names on its `nros-platform`
/// dependency: the board's platform feature, as the generated entry states it
/// ([`crate::builder::entry::image_dependency_lines`]) and a materialised one
/// keeps it.
fn entry_platform_features(manifest: &toml::Value) -> Vec<String> {
    manifest
        .get("dependencies")
        .and_then(|d| d.get("nros-platform"))
        .and_then(|p| p.get("features"))
        .and_then(|f| f.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .filter(|f| f.starts_with("platform-"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn render_manifest(
    crate_name: &str,
    facade_dir: &Path,
    nros_path: Option<&Path>,
    nros_features: &[String],
    board: Option<&(String, PathBuf)>,
    board_features: &[String],
    backend: Option<&(String, PathBuf)>,
    backend_features: &[String],
    entry_name: &str,
    sys: &SystemToml,
    edition: rosidl_codegen::RosEdition,
) -> String {
    let feat_list = |f: &[String]| {
        f.iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut s = String::new();
    s.push_str(&format!(
        "# GENERATED by `nros configure` — do not edit, do not commit.\n\
         #\n\
         # Selection facade for entry `{entry_name}`, derived from the bringup\n\
         # `system.toml` of system `{}`:\n\
         #\n\
         #     ros_edition = {:?}\n\
         #     rmw         = {:?}\n\
         #     features    = {:?}\n\
         #\n\
         # The entry depends on this crate and names no features itself. Cargo\n\
         # unifies the features below onto the same `nros` / board packages the\n\
         # entry already depends on. Editing this file is pointless — the next\n\
         # `nros configure` overwrites it; edit `system.toml` instead.\n\n",
        sys.system.name,
        edition.as_str(),
        sys.system_or_common_rmw().unwrap_or_default(),
        sys.effective_features(),
    ));
    s.push_str(&format!(
        // source-root: writes
        "[package]\n\
         name = \"{crate_name}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\n\
         [lib]\n\
         path = \"src/lib.rs\"\n\n\
         [dependencies]\n"
    ));
    // Issue 2448 — a board-only entry has no `nros` dependency to unify onto.
    if let Some(nros_path) = nros_path {
        s.push_str(&format!(
            "nros = {{ path = {:?}, default-features = false, features = [{}] }}\n",
            rel_from(facade_dir, nros_path),
            feat_list(nros_features),
        ));
    }
    if let Some((name, path)) = board {
        // No features to contribute ⇒ omit the dep entirely. A bare path dep
        // would add an edge that changes nothing, and the facade exists only to
        // carry selection.
        if !board_features.is_empty() {
            s.push_str(&format!(
                "{name} = {{ path = {:?}, default-features = false, features = [{}] }}\n",
                rel_from(facade_dir, path),
                feat_list(board_features),
            ));
        }
    }
    if let Some((name, path)) = backend {
        s.push_str(&format!(
            "{name} = {{ path = {:?}, default-features = false, features = [{}] }}\n",
            rel_from(facade_dir, path),
            feat_list(backend_features),
        ));
    }
    s
}

/// Path of `target` as seen from `base`, lexically (no filesystem access, so a
/// not-yet-created facade dir works).
fn rel_from(base: &Path, target: &Path) -> String {
    let b: Vec<_> = base.components().collect();
    let t: Vec<_> = target.components().collect();
    let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
    let mut out: Vec<String> = std::iter::repeat_n("..".to_string(), b.len() - common).collect();
    out.extend(
        t[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().to_string()),
    );
    if out.is_empty() {
        ".".into()
    } else {
        out.join("/")
    }
}

/// Write only on change.
///
/// Not an optimisation. A churned mtime on a generated `Cargo.toml` re-triggers
/// every downstream cargo build, and this repo's whole fixture story is built
/// on mtimes — a generator that rewrites identical bytes every sync would stale
/// every fixture on every sync. Atomic (tmp + rename) so a killed sync cannot
/// leave a half-written manifest that cargo then parses.
/// #6375 -- the adapter's image-facts file: every image it serves, with the
/// facts the CLI resolved from that image's RMW descriptor. `nros::main!`
/// reads it ([`nros_orchestration_ir::image_facts`]), so the macro road states
/// the same facts as the system and entry roads, from the same producer.
fn write_image_facts(
    dir: &Path,
    images: impl IntoIterator<
        Item = (
            Option<String>,
            nros_orchestration_ir::image_facts::ImageFacts,
        ),
    >,
) -> Result<bool> {
    let path = dir.join(nros_orchestration_ir::image_facts::IMAGE_FACTS_FILE);
    let mut file = nros_orchestration_ir::image_facts::ImageFactsFile {
        images: images.into_iter().collect(),
    };
    // GitHub #6713 -- the executors' facts are stated after the probe refresh
    // ([`restate_executor_facts`]), which runs after this write. Carry what
    // that step last stated, so a sync whose sidecars did not move writes the
    // same bytes twice and moves no mtime.
    if let Some(old) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| nros_orchestration_ir::image_facts::ImageFactsFile::parse(&t, &path).ok())
    {
        for (image, f) in &mut file.images {
            if f.executors.is_none() {
                f.executors = old.images.get(image).and_then(|o| o.executors.clone());
            }
        }
    }
    write_if_changed(&path, &file.render())
}

// GitHub #6713.
/// State, in the adapter's image-facts file under `dir`, what each probed
/// component's code set on its executor: `by_component`, from the probe
/// sidecars the refresh just made current. Every image the adapter serves
/// generates its entry, so each takes the same facts. Writes only on change;
/// `false` when there is no image-facts file there or nothing moved.
pub fn restate_executor_facts(
    dir: &Path,
    by_component: &std::collections::BTreeMap<String, nros_orchestration_ir::rta::ExecutorPass>,
) -> Result<bool> {
    let path = dir.join(nros_orchestration_ir::image_facts::IMAGE_FACTS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(false);
    };
    let mut file = nros_orchestration_ir::image_facts::ImageFactsFile::parse(&text, &path)
        .map_err(|e| eyre::eyre!("{e}"))?;
    for f in file.images.values_mut() {
        f.executors = Some(by_component.clone());
    }
    write_if_changed(&path, &file.render())
}

fn write_if_changed(dst: &Path, body: &str) -> Result<bool> {
    // issue 0562 — one spelling. This was one of four private copies of the
    // same skip-if-identical logic; the shared helper now owns it, and the
    // sites that never had a copy (the probe-cmake writers, providers.json)
    // get the behaviour for free.
    crate::atomic_file::atomic_write_reporting(dst, body.as_bytes())
        .wrap_err_with(|| format!("facade: write {}", dst.display()))
}

/// Issue 2700 -- one bringup whose three images state the per-image switches,
/// and what each road must build and size for each. Shared by the per-road
/// tests (this module's, `cmd::leaf_settings`'s, `cmd::sizing_descriptor`'s),
/// so every road is held to ONE expectation.
#[cfg(test)]
pub(crate) mod image_features_fixture {
    use std::path::Path;

    /// `[system]` declares the stock interfaces; `small` opts out per image,
    /// `managed` opts in to `lifecycle` per image, `linux` states nothing.
    pub const SYSTEM: &str = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
         features = [\"param_services\", \"rosout\"]\n\n\
         [image.linux]\nboard = \"linux\"\n\n\
         [image.small]\nboard = \"linux\"\nnode_interfaces = \"none\"\n\n\
         [image.managed]\nboard = \"linux\"\nfeatures = [\"lifecycle\"]\n";

    /// A model with wiring, so the inventory composes over it.
    pub const MODEL: &str = "meta:\n  version: 1\nstructure:\n  nodes:\n    \
         /a: { scope: s.launch.xml, pkg: p, exec: a, node_name: a }\n  \
         topics:\n    /chatter:\n      type: std_msgs/msg/String\n      pub: [/a/chatter]\n";

    pub struct Case {
        pub image: &'static str,
        /// The `nros` cargo features the image builds with, per axis.
        pub param: bool,
        pub rosout: bool,
        pub lifecycle: bool,
        /// `[image] infra_families`.
        pub families: &'static str,
    }

    pub const CASES: &[Case] = &[
        Case {
            image: "linux",
            param: true,
            rosout: true,
            lifecycle: false,
            families: "param+rosout+clock",
        },
        Case {
            image: "small",
            param: false,
            rosout: false,
            lifecycle: false,
            families: "none",
        },
        Case {
            image: "managed",
            param: true,
            rosout: true,
            lifecycle: true,
            families: "param+lifecycle+rosout+clock",
        },
    ];

    impl Case {
        /// The `nros` cargo features of the build.
        pub fn assert_build(&self, nros_features: &[String]) {
            let has = |f: &str| nros_features.iter().any(|x| x == f);
            assert_eq!(
                has("param-services"),
                self.param,
                "{}: {nros_features:?}",
                self.image
            );
            assert_eq!(
                has("rosout"),
                self.rosout,
                "{}: {nros_features:?}",
                self.image
            );
            assert_eq!(
                has("lifecycle-services"),
                self.lifecycle,
                "{}: {nros_features:?}",
                self.image
            );
        }

        /// The capability axes of the build, by declared name.
        pub fn assert_axes(&self, axes: &[String]) {
            let has = |f: &str| axes.iter().any(|x| x == f);
            assert_eq!(
                has("param_services"),
                self.param,
                "{}: {axes:?}",
                self.image
            );
            assert_eq!(has("rosout"), self.rosout, "{}: {axes:?}", self.image);
            assert_eq!(has("lifecycle"), self.lifecycle, "{}: {axes:?}", self.image);
        }

        pub fn assert_families(&self, families: &str) {
            assert_eq!(families, self.families, "{}", self.image);
        }
    }

    /// The overlay `nros sync` writes beside the model for [`SYSTEM`].
    pub fn overlay() -> nros_orchestration_ir::overlay::Overlay {
        nros_orchestration_ir::overlay::Overlay::from_system_toml_str(
            SYSTEM,
            Path::new("system.toml"),
        )
        .expect("overlay")
    }

    /// [`MODEL`] with its overlay, read for `image`.
    pub fn model_for(image: Option<&str>) -> nros_orchestration_ir::overlay::LoadedModel {
        nros_orchestration_ir::overlay::LoadedModel {
            model: ros_launch_manifest_model::SystemModel::from_yaml_str(MODEL).expect("model"),
            overlay: overlay(),
            image: None,
        }
        .for_image(image)
    }

    /// `[image] infra_families` of the descriptor the model road writes for
    /// `model` (the cargo road's `write_image_descriptor` call), read back.
    pub fn descriptor_families(model: &nros_orchestration_ir::overlay::LoadedModel) -> String {
        let inv = crate::entity_inventory::EntityInventory::from_model("model", model)
            .expect("the model describes wiring");
        let dir = tempfile::tempdir().unwrap();
        let written =
            crate::sizing_descriptor::write_for_model(&crate::sizing_descriptor::ModelImage {
                build_dir: dir.path(),
                entry: "img",
                wiring: crate::sizing_descriptor::Wiring::Composed(&inv),
                target_triple: None,
                host_build: true,
                heap_budget_bytes: None,
                rmw: None,
                bound_inventories: &[],
                horizon: crate::sizing_descriptor::ModelHorizon::new("a test"),
            })
            .expect("write")
            .expect("a wired image earns a file");
        families_at(&written.path)
    }

    /// `[image] infra_families` of the descriptor at `path`.
    pub fn families_at(path: &Path) -> String {
        nros_sizing_descriptor::read(path)
            .expect("read back")
            .image
            .infra_families()
            .stated()
            .map(|f| f.tag().to_string())
            .expect("families stated")
    }
}

#[cfg(test)]
mod tests {
    // GitHub #6713 -- the facade's executor facts are the probe refresh's,
    // stated after it; the facade's own write, which runs before it, keeps
    // what that step last stated, so a sync that moved nothing writes nothing.
    #[test]
    fn the_executor_facts_are_restated_after_the_refresh_and_kept_by_the_facade_write() {
        use nros_orchestration_ir::{
            image_facts::{IMAGE_FACTS_FILE, ImageFactsFile},
            rta::ExecutorPass,
        };
        let dir = tempfile::tempdir().unwrap();
        let read = || {
            let path = dir.path().join(IMAGE_FACTS_FILE);
            ImageFactsFile::parse(&std::fs::read_to_string(&path).unwrap(), &path).unwrap()
        };
        let image = || {
            [(
                Some("board".to_string()),
                nros_orchestration_ir::image_facts::ImageFacts::default(),
            )]
        };
        // No facts file yet: nothing to restate.
        assert!(!super::restate_executor_facts(dir.path(), &Default::default()).unwrap());
        // The facade writes before the refresh: no executor facts yet.
        super::write_image_facts(dir.path(), image()).unwrap();
        assert_eq!(read().images[&Some("board".into())].executors, None);
        // The refresh found a component that now sets logical execution time.
        let snapshot: std::collections::BTreeMap<_, _> = [(
            "demo/snapshot".to_string(),
            ExecutorPass {
                logical_execution_time: true,
                narrow_trigger: false,
                opens_own_executor: false,
                registers_wake_source: false,
                pass_tail: None,
                pass_wake: None,
                measure_whole_tail: false,
                executor_capacity: None,
            },
        )]
        .into();
        assert!(super::restate_executor_facts(dir.path(), &snapshot).unwrap());
        assert_eq!(
            read().images[&Some("board".into())].executors.as_ref(),
            Some(&snapshot)
        );
        // The next sync: the facade write keeps them, and the restate of the
        // same sidecars changes nothing.
        assert!(!super::write_image_facts(dir.path(), image()).unwrap());
        assert!(!super::restate_executor_facts(dir.path(), &snapshot).unwrap());
    }
    use super::*;

    fn in_tree() -> RmwIndex {
        cargo_nano_ros::rmw_resolver::test_support::in_tree_index()
    }

    /// RFC-0071 D11 — the registration the macro expands is the descriptors'.
    /// A bridge image (zenoh + cyclonedds) registers both; only the backend with
    /// `needs-type-descriptors` gets a type arm; `uorb` names no crate and gets
    /// no call.
    #[test]
    fn backend_macros_come_from_the_descriptors() {
        let out = render_backend_macros(
            &in_tree(),
            "bridge",
            &[
                "zenoh".to_string(),
                "cyclonedds".to_string(),
                "uorb".to_string(),
                "zenoh".to_string(),
            ],
        )
        .unwrap();
        assert!(
            out.contains("macro_rules! __nros_register_backends"),
            "{out}"
        );
        assert_eq!(
            out.matches("let _ = ::nros_rmw_zenoh::register();").count(),
            2,
            "{out}"
        );
        assert_eq!(
            out.matches("let _ = ::nros_rmw_cyclonedds_sys::register();")
                .count(),
            2,
            "{out}"
        );
        assert!(out.contains("#[cfg(feature = \"rmw-zenoh\")]"), "{out}");
        assert!(out.contains("(\"cyclonedds\", $t:ty) =>"), "{out}");
        assert!(
            out.contains("::nros_rmw_cyclonedds::register::<$t>()"),
            "{out}"
        );
        assert!(!out.contains("(\"zenoh\", $t:ty)"), "{out}");
        assert!(!out.contains("uorb"), "{out}");
    }

    /// phase-531 W6 — a Zephyr image registers a backend with no rlib through
    /// the nano-ros module's C hook, and only the `(gated)` arm (the Zephyr
    /// arm's) calls it. An image whose backends are all Rust crates gets no
    /// reference: nothing it links would define the hook for it.
    #[test]
    fn the_zephyr_arm_calls_the_c_hook_for_a_backend_with_no_rlib() {
        let idx = in_tree();
        let hook = "unsafe { nros_app_register_backends() };";
        for render in [render_backend_macros, render_backend_macros_local] {
            let cyclone = render(&idx, "zephyr", &["cyclonedds".to_string()]).unwrap();
            assert_eq!(cyclone.matches(hook).count(), 1, "{cyclone}");
            let gated = cyclone.split("(gated) =>").nth(1).expect("a gated arm");
            assert!(gated.contains(hook), "{cyclone}");
            let ungated = cyclone.split("(gated) =>").next().unwrap();
            assert!(!ungated.contains(hook), "{cyclone}");

            // One call however many such backends, beside the Rust ones.
            let both = render(
                &idx,
                "zephyr",
                &["zenoh".to_string(), "cyclonedds".to_string()],
            )
            .unwrap();
            assert_eq!(both.matches(hook).count(), 1, "{both}");

            for rust_only in ["zenoh", "xrce"] {
                let out = render(&idx, "zephyr", &[rust_only.to_string()]).unwrap();
                assert!(!out.contains("nros_app_register_backends"), "{out}");
            }
        }
    }

    /// RFC-0071 D13 — the generated entry's copy of the macros is crate-local:
    /// the same calls, not exported.
    #[test]
    fn an_entrys_registration_is_crate_local() {
        let backends = ["zenoh".to_string(), "cyclonedds".to_string()];
        let idx = in_tree();
        let exported = render_backend_macros(&idx, "linux", &backends).unwrap();
        let local = render_backend_macros_local(&idx, "linux", &backends).unwrap();
        assert!(!local.contains("#[macro_export]"), "{local}");
        assert_eq!(
            local.matches("#[allow(unused_macros)]").count(),
            2,
            "{local}"
        );
        assert_eq!(
            local.replace("#[allow(unused_macros)]\n", ""),
            exported.replace("#[doc(hidden)]\n#[macro_export]\n", ""),
        );
    }

    /// RFC-0071 D14 — a name nothing provides is refused naming the backend,
    /// the image and the search. It used to be dropped by a `filter_map`, and
    /// the image then linked with no registration for it.
    #[test]
    fn an_unresolvable_backend_is_refused_never_dropped() {
        let e = render_backend_macros(&in_tree(), "linux_acme", &["acme".to_string()])
            .unwrap_err()
            .to_string();
        assert!(e.contains("image `linux_acme`"), "{e}");
        assert!(e.contains("rmw `acme`"), "{e}");
        assert!(e.contains("searched:"), "{e}");
    }

    /// GitHub #7073 -- the image's `trace.callbacks` turns on the trace hooks,
    /// and the ring on a board that declares one; nothing when it is off.
    fn trace_features(knobs: &str, board: &str) -> (Vec<String>, Vec<String>) {
        let sys: SystemToml = toml::from_str(&format!(
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image.img]\nboard = \"linux\"\n{knobs}"
        ))
        .unwrap();
        let root = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let mut nros = Vec::new();
        let mut boards = Vec::new();
        apply_image_trace(
            Some("img"),
            &sys,
            Some(&root.join("packages/api/nros")),
            Some(&root.join("packages/boards").join(board)),
            &mut nros,
            &mut boards,
        );
        (nros, boards)
    }

    #[test]
    fn an_image_without_trace_callbacks_gets_no_trace_feature() {
        assert_eq!(trace_features("", "nros-board-linux"), (vec![], vec![]));
        assert_eq!(
            trace_features(
                "[image.img.knobs]\ntrace = { callbacks = false }\n",
                "nros-board-linux"
            ),
            (vec![], vec![])
        );
    }

    #[test]
    fn trace_callbacks_turns_on_the_hooks_and_the_boards_ring() {
        let on = "[image.img.knobs]\ntrace = { callbacks = true }\n";
        for board in [
            "nros-board-linux",
            "nros-board-freertos-posix",
            "nros-board-mps3-an536-freertos",
            "nros-board-s32z270-freertos",
        ] {
            assert_eq!(
                trace_features(on, board),
                (
                    vec!["trace-callbacks".to_string()],
                    vec!["trace-ring".to_string()]
                ),
                "{board}"
            );
        }
    }

    #[test]
    fn a_board_with_its_own_recorder_gets_the_hooks_and_no_ring() {
        // Zephyr records the trace in CTF; its board crate declares no ring.
        let on = "[image.img.knobs]\ntrace = { callbacks = true }\n";
        assert_eq!(
            trace_features(on, "nros-board-zephyr"),
            (vec!["trace-callbacks".to_string()], vec![])
        );
    }

    #[test]
    fn a_zero_ring_size_keeps_the_hooks_and_drops_the_ring() {
        let on = "[image.img.knobs]\ntrace = { callbacks = true, ring_bytes = 0 }\n";
        assert_eq!(
            trace_features(on, "nros-board-linux"),
            (vec!["trace-callbacks".to_string()], vec![])
        );
    }

    /// RFC-0071 D14 — the facade answers from the scan: an `acme` image whose
    /// provider is a workspace package derives its selection and registers
    /// the backend the descriptor names.
    #[test]
    fn an_out_of_tree_backend_is_selected_through_the_scan() {
        let ws = tempfile::tempdir().unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::acme_index(ws.path());
        let sys: SystemToml = toml::from_str(
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             features = [\"safety\"]\n\n[image.linux_acme]\nboard = \"linux\"\nrmw = \"acme\"\n",
        )
        .unwrap();
        let root = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let board = root.join("packages/boards/nros-board-linux");
        let sel = entry_selection_in(
            &idx,
            &root,
            &[],
            "linux_acme_entry",
            &sys,
            &root,
            Some(&board),
        )
        .expect("acme resolves through the scan");
        assert!(
            sel.registration.contains("let _ = ::acme_rmw::register();"),
            "{}",
            sel.registration
        );
        // `safety` reaches the backend because ACME's descriptor declares it,
        // under the descriptor's own name (`[rmw.capabilities] safety =
        // "acme-safety"`): the one derivation every backend line uses
        // (`backend_link::derived_features`, issue 2393). It used to be the
        // capability registry's `safety-e2e`, a feature acme does not declare,
        // while the D15 dependency line named `acme-safety`.
        assert_eq!(
            sel.backend_features,
            vec!["acme-safety".to_string(), "ros-humble".to_string()],
        );
        // The in-tree board has no `rmw-acme`, so it selects no backend.
        assert!(
            !sel.board_features.iter().any(|f| f.starts_with("rmw-")),
            "{:?}",
            sel.board_features
        );
        // The in-tree answer is unknown to the SDK-only index, and refused.
        assert!(
            entry_selection_in(
                &in_tree(),
                &root,
                &[],
                "linux_acme_entry",
                &sys,
                &root,
                Some(&board)
            )
            .is_err()
        );
    }

    /// Issue 2487 — an image that declares `safety` on an RMW with no CRC
    /// carrier is REFUSED by the selection, never built with the axis
    /// dropped: a node package that names `nros/safety-e2e` itself would
    /// otherwise reach the backend's no-check `take_validated`, and every
    /// sample read as valid. The same image on zenoh selects.
    #[test]
    fn a_capability_the_images_rmw_does_not_carry_is_refused() {
        let root = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let board = root.join("packages/boards/nros-board-linux");
        let sys = |rmw: &str| -> SystemToml {
            toml::from_str(&format!(
                "[system]\nname = \"demo\"\nrmw = \"{rmw}\"\ndomain_id = 0\n\
                 features = [\"safety\"]\n\n[image.linux]\nboard = \"linux\"\n"
            ))
            .unwrap()
        };
        for rmw in ["cyclonedds", "xrce"] {
            let e = entry_selection_in(
                &in_tree(),
                &root,
                &[],
                "linux_entry",
                &sys(rmw),
                &root,
                Some(&board),
            )
            .expect_err("`safety` on an RMW with no CRC carrier must be refused")
            .to_string();
            assert!(e.contains("capability `safety`"), "{e}");
            assert!(e.contains(&format!("`{rmw}` RMW")), "{e}");
        }
        let sel = entry_selection_in(
            &in_tree(),
            &root,
            &[],
            "linux_entry",
            &sys("zenoh"),
            &root,
            Some(&board),
        )
        .expect("zenoh carries `safety`");
        assert!(
            sel.nros_features.iter().any(|f| f == "safety-e2e"),
            "{:?}",
            sel.nros_features
        );
    }

    /// GitHub #7351 -- the cargo road: `e2e-companion` asks for no backend
    /// carrier, so an image on Cyclone DDS selects with the umbrella's
    /// `safety-e2e`; `safety` beside it is still refused.
    #[test]
    fn e2e_companion_selects_on_cyclonedds_and_safety_beside_it_is_refused() {
        let root = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let board = root.join("packages/boards/nros-board-linux");
        let sys = |features: &str| -> SystemToml {
            toml::from_str(&format!(
                "[system]\nname = \"demo\"\nrmw = \"cyclonedds\"\ndomain_id = 0\n\
                 features = [{features}]\n\n[image.linux]\nboard = \"linux\"\n"
            ))
            .unwrap()
        };
        let select = |s: &SystemToml| {
            entry_selection_in(
                &in_tree(),
                &root,
                &[],
                "linux_entry",
                s,
                &root,
                Some(&board),
            )
        };
        let sel = select(&sys("\"e2e-companion\"")).expect("no backend carrier is asked for");
        assert!(
            sel.nros_features.iter().any(|f| f == "safety-e2e"),
            "{:?}",
            sel.nros_features
        );
        let e = select(&sys("\"e2e-companion\", \"safety\""))
            .expect_err("`safety` on Cyclone DDS stays refused")
            .to_string();
        assert!(e.contains("capability `safety`"), "{e}");
    }

    /// Issue 2700 -- the GENERATED workspace entry road. Each image's own
    /// `features` and `node_interfaces` reach BOTH halves: the selection the
    /// entry builds with (`entry_selection_in`) and the sizing descriptor's
    /// `infra_families`, composed from the model `nros build` loads for that
    /// image. The build used to derive from `[system]` alone and the
    /// inventory read the model with no image, so `small`'s opt-out and
    /// `managed`'s opt-in reached neither.
    #[test]
    fn a_generated_entry_builds_and_sizes_each_images_own_features() {
        use super::image_features_fixture as fx;
        let sys: SystemToml = toml::from_str(fx::SYSTEM).unwrap();
        let root = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let board = root.join("packages/boards/nros-board-linux");
        for case in fx::CASES {
            let sel = entry_selection_in(
                &in_tree(),
                &root,
                &[],
                &format!("{}_entry", case.image),
                &sys,
                &root,
                Some(&board),
            )
            .expect("selection");
            case.assert_build(&sel.nros_features);
            case.assert_families(&fx::descriptor_families(&fx::model_for(Some(case.image))));
        }
    }

    /// #6375 -- the facts `nros::main!` reads from the adapter are the facts the
    /// system road resolves for the same image (`image_facts` over
    /// `resolved_rmw`), for a slot-dispatching RMW and a queueing one. The
    /// derivation is one function of (model, facts), so equal facts are equal
    /// placements on every road. The timing and WCET profiles the image
    /// selects ride along.
    #[test]
    fn the_adapter_states_the_image_facts_the_system_road_resolves() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let sdk = cargo_nano_ros::rmw_resolver::test_support::checkout();
        for (rmw, expected) in [("xrce", Some(true)), ("zenoh", Some(false))] {
            let ws = tempfile::tempdir().unwrap();
            let root = ws.path();
            let bringup = root.join("src/demo_bringup");
            std::fs::create_dir_all(&bringup).unwrap();
            let system = format!(
                "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                 [image.linux]\nboard = \"linux\"\nrmw = \"{rmw}\"\n\n\
                 [timing.profiles.linux-1khz]\nboard = \"linux\"\nsource = \"stated\"\n\
                 tick_us = 1000\ncontext_switch_us = 3\ncrpd_us = 0\n\n\
                 [timing.select]\nlinux = \"linux-1khz\"\n\n\
                 [wcet.profiles.host-x86_64-release]\ncpu = \"x86_64\"\nclock_hz = 0\n\
                 profile = \"release\"\nmeasured_at_commit = \"c\"\ncounter_valid = true\n\
                 source = \"nros.wcet.measurements/1\"\n\
                 [wcet.profiles.host-x86_64-release.boundaries.\"/talker/on_timer\"]\n\
                 min_observed_cycles = 1\nmax_observed_cycles = 2\niterations = 3\n\
                 bound_cycles = 40\nsuspension = {{ s_us = 5 }}\n\n\
                 [wcet.select]\nlinux = \"host-x86_64-release\"\n"
            );
            std::fs::write(bringup.join("system.toml"), &system).unwrap();
            let sys: SystemToml = toml::from_str(&system).unwrap();
            let entry = root.join("src/linux_entry");
            std::fs::create_dir_all(&entry).unwrap();
            std::fs::write(
                entry.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"linux_entry\"\nversion = \"0.1.0\"\n\n\
                     [dependencies]\nnros = {{ path = \"{n}\" }}\n\
                     nros-board-linux = {{ path = \"{b}\" }}\n\
                     linux_entry_nros_derived = {{ path = \"../../generated/nros-derived/linux_entry\" }}\n",
                    n = sdk.join("packages/api/nros").display(),
                    b = sdk.join("packages/boards/nros-board-linux").display(),
                ),
            )
            .unwrap();
            let f = write_facade_in(
                &idx,
                &bringup,
                &[],
                "linux_entry",
                &entry,
                &entry.join("Cargo.toml"),
                &bringup,
                &sys,
                &root.join("generated"),
                None,
                None,
            )
            .unwrap()
            .expect("an entry");
            let system_road = crate::orchestration::image_facts::image_facts(
                &idx,
                Some(&sys.resolved_rmw(Some("linux"), None)),
                crate::orchestration::image_facts::timing_profile(
                    &sys,
                    Some("linux"),
                    Some("linux"),
                )
                .unwrap(),
                crate::orchestration::image_facts::wcet_profile(&sys, Some("linux"), Some("posix"))
                    .unwrap(),
                crate::orchestration::image_facts::image_clocks(&sys, &bringup, Some("linux")),
                crate::orchestration::image_facts::lifecycle_activation_us(&sys, Some("linux")),
            )
            .unwrap();
            assert_eq!(system_road.arrival_waits_a_pass, expected, "{rmw}");
            // GitHub #6852 -- who reads the sessions, resolved by the road
            // from the image's board platform (POSIX) and its knobs: zenoh's
            // own thread at the knob's default, XRCE's caller with the drain
            // cost no board states.
            let mut system_road = system_road;
            // GitHub #6597 -- and the hops a sample takes into the image.
            system_road.transport = crate::orchestration::image_facts::transport_on(
                &idx,
                &sys,
                Some("linux"),
                Some(&sys.resolved_rmw(Some("linux"), None)),
                "posix",
                &bringup,
                Some(&sdk),
                &crate::orchestration::board_descriptor::BoardCatalog::load(&sdk).unwrap(),
            );
            assert!(
                system_road.transport.is_some(),
                "{rmw}: the in-tree backends state a profile"
            );
            // GitHub #6307 -- and the board's word on its cores (the host's).
            system_road.board_cores = crate::orchestration::image_facts::board_cores_on(
                &sys,
                Some("linux"),
                &crate::orchestration::board_descriptor::BoardCatalog::load(&sdk).unwrap(),
            );
            assert_eq!(
                system_road.board_cores,
                Some(nros_orchestration_ir::cores::BoardCores::Host)
            );
            system_road.session_drive = crate::orchestration::image_facts::session_drive_on(
                &idx,
                &sys,
                Some("linux"),
                Some(&sys.resolved_rmw(Some("linux"), None)),
                "posix",
                &bringup,
                Some(&sdk),
                &crate::orchestration::board_descriptor::BoardCatalog::load(&sdk).unwrap(),
            );
            assert_eq!(
                system_road.session_drive,
                Some(match rmw {
                    "zenoh" => nros_orchestration_ir::rta::SessionDrive::Task,
                    // GitHub #6861: the image's one session, whose link
                    // is not known while it states no locator.
                    _ => nros_orchestration_ir::rta::SessionDrive::Caller {
                        c: None,
                        fact: "xrce.drive_io_cost".into(),
                        sessions: vec![nros_orchestration_ir::rta::SessionLink {
                            session: "linux".into(),
                            fact: "xrce.drive_io_cost".into(),
                            min_frame_gap_us: None,
                            unknown: Some(
                                "the image states no `locator`, so the link its session uses \
                                 is not known"
                                    .into(),
                            ),
                        }],
                        link_callback: Some(true),
                        // XRCE's heartbeat knob at its default.
                        session_deadline_us: Some(100_000),
                        session_deadline_unrated: None,
                        reconnect: Some(nros_orchestration_ir::rta::SessionReconnect::Off),
                    },
                }),
                "{rmw}"
            );
            // #6305, #6328 -- the profile reaches the macro road the same
            // way, overheads and all.
            let timing = system_road.timing.as_ref().expect("the selected profile");
            assert_eq!(
                (timing.tick_us, timing.context_switch_us, timing.crpd_us),
                (Some(1000), Some(3), Some(0)),
                "{rmw}"
            );
            // GitHub #6763 -- and so does the WCET profile it selects: each
            // callback's bound and suspension.
            let wcet = system_road
                .wcet
                .as_ref()
                .expect("the selected WCET profile");
            assert_eq!(wcet.bound_cycles("/talker/on_timer"), Some(40), "{rmw}");
            assert_eq!(
                wcet.suspension("/talker/on_timer"),
                Some(nros_orchestration_ir::rta::Suspension::Bounded { s_us: 5 }),
                "{rmw}"
            );
            for image in [Some("linux"), None] {
                let (macro_road, path) =
                    nros_orchestration_ir::image_facts::read_in(&f.dir, image).unwrap();
                assert!(path.is_some(), "{rmw}: the adapter has a facts file");
                assert_eq!(macro_road, system_road, "{rmw}, read as {image:?}");
            }
        }
    }

    /// RFC-0071 D15 for an OWNED entry: the adapter links an out-of-tree
    /// backend the board does not, re-exports it and registers it through
    /// its exported macro's `(image)` arm. Amended ruling 4: when the entry
    /// depends on neither its adapter nor the crate, nothing would link the
    /// backend, and the configure is refused.
    #[test]
    fn an_owned_entry_links_an_out_of_tree_backend_through_its_adapter() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let idx = cargo_nano_ros::rmw_resolver::test_support::acme_index(root);
        let sdk = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image.linux]\nboard = \"linux\"\nrmw = \"acme\"\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let sys: SystemToml = toml::from_str(system).unwrap();
        let entry = root.join("src/linux_entry");
        std::fs::create_dir_all(&entry).unwrap();
        let write_manifest = |extra: &str| {
            std::fs::write(
                entry.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"linux_entry\"\nversion = \"0.1.0\"\n\n\
                     [dependencies]\nnros = {{ path = \"{n}\" }}\n\
                     nros-board-linux = {{ path = \"{b}\" }}\n\
                     nros-platform = {{ path = \"{p}\", features = [\"platform-posix\"] }}\n{extra}",
                    n = sdk.join("packages/api/nros").display(),
                    b = sdk.join("packages/boards/nros-board-linux").display(),
                    p = sdk.join("packages/platform/nros-platform").display(),
                ),
            )
            .unwrap();
        };
        let generated = root.join("generated");
        let write = || {
            write_facade_in(
                &idx,
                &bringup,
                &[],
                "linux_entry",
                &entry,
                &entry.join("Cargo.toml"),
                &bringup,
                &sys,
                &generated,
                None,
                None,
            )
        };

        // Ruling 4 — no adapter, no direct dependency: refused.
        write_manifest("");
        let e = write().unwrap_err().to_string();
        assert!(
            e.contains("rmw `acme`") && e.contains("nothing would link the backend"),
            "{e}"
        );

        // With the adapter: it links, re-exports and registers acme.
        write_manifest(
            "linux_entry_nros_derived = { path = \"../../generated/nros-derived/linux_entry\" }\n",
        );
        let f = write().unwrap().expect("an entry");
        let cargo = std::fs::read_to_string(f.dir.join("Cargo.toml")).unwrap();
        let line = cargo
            .lines()
            .find(|l| l.starts_with("acme-rmw = "))
            .unwrap_or_else(|| panic!("{cargo}"));
        assert!(
            line.contains("../../../src/acme_rmw")
                && line.contains("default-features = false")
                && line.contains("\"ros-humble\"")
                && line.contains("\"platform-posix\""),
            "{line}"
        );
        toml::from_str::<toml::Value>(&cargo).expect("a manifest");
        let lib = std::fs::read_to_string(f.dir.join("src/lib.rs")).unwrap();
        assert!(
            lib.contains("pub use ::acme_rmw as __nros_backend_acme_rmw;")
                && lib.contains(
                    "    (image) => {{\n        let _ = $crate::__nros_backend_acme_rmw::register();"
                ),
            "{lib}"
        );
    }

    /// RFC-0071 D15 — an owned entry whose board links its backend gets an
    /// adapter with no `(image)` arm, and one with no adapter and no board
    /// crate in view is left alone (amended ruling 4: the board registers).
    #[test]
    fn an_owned_entry_on_a_board_that_links_its_backend_is_unchanged() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let sdk = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image.linux]\nboard = \"linux\"\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let sys: SystemToml = toml::from_str(system).unwrap();
        let entry = root.join("src/linux_entry");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("Cargo.toml"),
            format!(
                "[package]\nname = \"linux_entry\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nnros = {{ path = \"{n}\" }}\n\
                 nros-board-linux = {{ path = \"{b}\" }}\n",
                n = sdk.join("packages/api/nros").display(),
                b = sdk.join("packages/boards/nros-board-linux").display(),
            ),
        )
        .unwrap();
        let f = write_facade_in(
            &in_tree(),
            &bringup,
            &[],
            "linux_entry",
            &entry,
            &entry.join("Cargo.toml"),
            &bringup,
            &sys,
            &root.join("generated"),
            None,
            None,
        )
        .unwrap()
        .expect("an entry");
        let lib = std::fs::read_to_string(f.dir.join("src/lib.rs")).unwrap();
        assert!(
            !lib.contains("(image)") && !lib.contains("pub use"),
            "{lib}"
        );
        let cargo = std::fs::read_to_string(f.dir.join("Cargo.toml")).unwrap();
        assert!(!cargo.contains("nros-rmw-zenoh"), "{cargo}");
    }

    /// Issue 2448 — a board-only owned entry (it reaches the board crate and
    /// never `nros`) gets an adapter carrying the board half: the image's RMW
    /// on the board crate, and no `nros` line. An entry naming neither crate
    /// that depends on its adapter is refused naming the remedy; one that does
    /// not depend on it is skipped with a warning, as before.
    #[test]
    fn a_board_only_owned_entry_gets_an_adapter_without_the_nros_axes() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let sdk = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image.linux]\nboard = \"linux\"\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let sys: SystemToml = toml::from_str(system).unwrap();
        let entry = root.join("src/linux_entry");
        std::fs::create_dir_all(&entry).unwrap();
        let adapter_dep =
            "linux_entry_nros_derived = { path = \"../../generated/nros-derived/linux_entry\" }\n";
        let write_manifest = |deps: &str| {
            std::fs::write(
                entry.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"linux_entry\"\nversion = \"0.1.0\"\n\n\
                     [dependencies]\n{deps}"
                ),
            )
            .unwrap();
        };
        let write = || {
            write_facade_in(
                &in_tree(),
                &bringup,
                &[],
                "linux_entry",
                &entry,
                &entry.join("Cargo.toml"),
                &bringup,
                &sys,
                &root.join("generated"),
                None,
                None,
            )
        };

        // The board crate and the adapter, no `nros`.
        write_manifest(&format!(
            "nros-board-linux = {{ path = \"{b}\", default-features = false }}\n{adapter_dep}",
            b = sdk.join("packages/boards/nros-board-linux").display(),
        ));
        let f = write()
            .unwrap()
            .expect("a board-only entry still gets its adapter");
        let cargo = std::fs::read_to_string(f.dir.join("Cargo.toml")).unwrap();
        toml::from_str::<toml::Value>(&cargo).expect("a manifest");
        assert!(
            !cargo.lines().any(|l| l.starts_with("nros = ")),
            "no `nros` dependency to unify onto:\n{cargo}"
        );
        let board = cargo
            .lines()
            .find(|l| l.starts_with("nros-board-linux = "))
            .unwrap_or_else(|| panic!("{cargo}"));
        assert!(board.contains("\"rmw-zenoh\""), "{board}");
        assert!(f.nros_features.is_empty(), "{:?}", f.nros_features);

        // Neither crate, but the adapter is depended on: refused, with the remedy.
        write_manifest(adapter_dep);
        let e = write().unwrap_err().to_string();
        assert!(
            e.contains("names neither `nros` nor an `nros-board-*` crate")
                && e.contains("Add the image's board crate"),
            "{e}"
        );

        // Neither crate and no adapter dependency: nothing to write.
        write_manifest("");
        assert!(write().unwrap().is_none());

        // Issue 2453 — a standalone C/C++ leaf: `nros-c`, and the LEAF road's
        // selection package under the adapter's legacy name. That package
        // carries the board, so this is neither a refusal nor an adapter.
        write_manifest(
            "nros-c = { version = \"*\", default-features = false }\n\
             linux_entry_nros_selection = { path = \"build/nros/selection\" }\n",
        );
        assert!(write().unwrap().is_none());

        // The same legacy name at the adapter's previous home IS the adapter.
        write_manifest(
            "linux_entry_nros_selection = { path = \"../../generated/nros-selection/linux_entry\" }\n",
        );
        let e = write().unwrap_err().to_string();
        assert!(e.contains("depends on its adapter"), "{e}");
    }

    /// RFC-0071 D19 — one owned entry named by two images: one adapter whose
    /// content does not depend on the image being built, one feature per
    /// image, and the build told which to turn on. An optional backend
    /// dependency of the entry stays the entry's.
    #[test]
    fn an_owned_entry_named_by_two_images_gets_one_adapter_with_a_feature_each() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let sdk = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image_defaults]\nboard = \"linux\"\n\n\
                      [image.linux]\nentry = \"probe\"\n\n\
                      [image.linux_xrce]\nentry = \"probe\"\nrmw = \"xrce\"\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let sys: SystemToml = toml::from_str(system).unwrap();
        let entry = root.join("src/probe");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("Cargo.toml"),
            format!(
                "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n\n\
                 [features]\nslots = [\"dep:nros-rmw-zenoh\"]\n\n\
                 [dependencies]\nnros = {{ path = \"{n}\" }}\n\
                 nros-board-linux = {{ path = \"{b}\" }}\n\
                 nros-rmw-zenoh = {{ path = \"{z}\", optional = true }}\n",
                n = sdk.join("packages/api/nros").display(),
                b = sdk.join("packages/boards/nros-board-linux").display(),
                z = sdk.join("packages/rmw/zenoh/nros-rmw-zenoh").display(),
            ),
        )
        .unwrap();
        let write = |image: Option<&str>| {
            write_facade_in(
                &in_tree(),
                &bringup,
                &[],
                "probe",
                &entry,
                &entry.join("Cargo.toml"),
                &bringup,
                &sys,
                &root.join("generated"),
                None,
                image,
            )
            .unwrap()
            .expect("an entry")
        };
        let xrce = write(Some("linux_xrce"));
        assert_eq!(xrce.image_feature.as_deref(), Some("image-linux_xrce"));
        assert_eq!(xrce.crate_name, "probe_nros_derived");
        let cargo = std::fs::read_to_string(xrce.dir.join("Cargo.toml")).unwrap();
        let doc: toml::Table = toml::from_str(&cargo).unwrap();
        let features = doc["features"].as_table().unwrap();
        let acts = |f: &str| -> Vec<String> {
            features[f]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        assert!(acts("image-linux").contains(&"nros-board-linux/rmw-zenoh".to_string()));
        assert!(acts("image-linux_xrce").contains(&"nros-board-linux/rmw-xrce".to_string()));
        assert!(!acts("image-linux_xrce").contains(&"nros-board-linux/rmw-zenoh".to_string()));
        for (_, dep) in doc["dependencies"].as_table().unwrap() {
            assert_eq!(dep.get("optional").and_then(|o| o.as_bool()), Some(true));
        }
        // The entry's optional backend is re-declared only for the image whose
        // backend it is; the xrce image does not link zenoh.
        assert!(acts("image-linux").contains(&"dep:nros-rmw-zenoh".to_string()));
        assert!(
            !acts("image-linux_xrce")
                .iter()
                .any(|a| a.contains("nros-rmw-zenoh"))
        );
        let lib = std::fs::read_to_string(xrce.dir.join("src/lib.rs")).unwrap();
        assert!(lib.contains("#[cfg(feature = \"image-linux_xrce\")]\nmod image_linux_xrce;"));
        assert!(lib.contains("compile_error!"), "{lib}");
        assert!(xrce.dir.join("src/image_linux.rs").is_file());
        // Building the other image rewrites nothing.
        let zenoh = write(Some("linux"));
        assert_eq!(zenoh.image_feature.as_deref(), Some("image-linux"));
        assert!(!zenoh.changed, "the adapter moved between images");
        // A sync names no image and still writes it, selecting none.
        assert_eq!(write(None).image_feature, None);
    }

    /// Issue 2423, user ruling 2026-11-12 (option a) — an image's
    /// `features = ["link-tls"]` turns on the zenoh TLS link through the
    /// board's forward (`nros-board-linux/link-tls`), for that image only:
    /// a workspace image has no package of its own to name the backend
    /// feature, and its node packages may not (issue 1509).
    #[test]
    fn an_images_link_tls_reaches_its_board_and_no_other_image() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let sdk = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image_defaults]\nboard = \"linux\"\n\n\
                      [image.linux]\nentry = \"probe\"\n\n\
                      [image.linux_tls]\nentry = \"probe\"\nfeatures = [\"link-tls\"]\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let sys: SystemToml = toml::from_str(system).unwrap();
        assert!(
            sys.unknown_features().is_empty(),
            "link-tls is a known axis"
        );
        let entry = root.join("src/probe");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("Cargo.toml"),
            format!(
                "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nnros = {{ path = \"{n}\" }}\n\
                 nros-board-linux = {{ path = \"{b}\" }}\n",
                n = sdk.join("packages/api/nros").display(),
                b = sdk.join("packages/boards/nros-board-linux").display(),
            ),
        )
        .unwrap();
        let f = write_facade_in(
            &in_tree(),
            &bringup,
            &[],
            "probe",
            &entry,
            &entry.join("Cargo.toml"),
            &bringup,
            &sys,
            &root.join("generated"),
            None,
            Some("linux_tls"),
        )
        .unwrap()
        .expect("an entry");
        let cargo = std::fs::read_to_string(f.dir.join("Cargo.toml")).unwrap();
        let doc: toml::Table = toml::from_str(&cargo).unwrap();
        let features = doc["features"].as_table().unwrap();
        let acts = |f: &str| -> Vec<String> {
            features[f]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        assert!(
            acts("image-linux_tls").contains(&"nros-board-linux/link-tls".to_string()),
            "{cargo}"
        );
        assert!(
            !acts("image-linux").iter().any(|a| a.contains("link-tls")),
            "{cargo}"
        );
        // Backend-only: no `nros` half.
        assert!(!cargo.contains("nros/link-tls"), "{cargo}");

        // A typo in an image's features is the same refusal as in `[system]`.
        let typo: SystemToml = toml::from_str(&system.replace("link-tls", "link-tsl")).unwrap();
        assert_eq!(typo.unknown_features(), vec!["link-tsl".to_string()]);
    }

    #[test]
    fn rel_from_walks_up_then_down() {
        assert_eq!(
            rel_from(
                Path::new("/ws/build/nros-sync/facade/linux_entry"),
                Path::new("/repo/packages/api/nros")
            ),
            "../../../../../repo/packages/api/nros"
        );
        assert_eq!(rel_from(Path::new("/a/b"), Path::new("/a/b/c")), "c");
    }

    /// Issue 1295 / RFC-0071 — the type-descriptor marker follows the
    /// DESCRIPTOR (`type_register_crate`), and the umbrella it lands on names
    /// the capability, never a backend.
    #[test]
    fn the_type_descriptor_marker_follows_the_descriptor() {
        let idx = in_tree();
        let cyclone = idx.resolve("cyclonedds").unwrap();
        let zenoh = idx.resolve("zenoh").unwrap();
        assert!(!cyclone.descriptor.type_register_crate.is_empty());
        assert!(zenoh.descriptor.type_register_crate.is_empty());
        let nros = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/nros");
        assert!(crate_declares_feature(&nros, NEEDS_TYPE_DESCRIPTORS));
        assert!(!crate_declares_feature(&nros, "rmw-cyclonedds"));
    }

    /// Issue 2152 — a registry-style runtime dependency (the shape
    /// `nros new entry` writes) is located where `nros sync`'s patch table sends
    /// it. Before this the facade read `path` deps only, so a scaffolded entry
    /// got no selection package and `nros::main!` refused it.
    #[test]
    fn a_registry_style_entry_resolves_through_the_sdk_root() {
        let sdk = crate::builder::paths::lexical_normalize(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."),
        );
        let manifest: toml::Value = toml::from_str(
            "[dependencies]
\
             nros = { version = \"*\", default-features = false }\n\
             nros-board-zephyr = { version = \"*\" }\n\
             nros-rmw-zenoh = { version = \"*\", optional = true }\n\
             nros-platform = { version = \"*\" }\n\
             zephyr = \"0.1.0\"\n",
        )
        .unwrap();
        let entry = Path::new("/ws/src/zephyr_entry");

        let deps = runtime_deps(&manifest, entry, Some(&sdk));
        assert_eq!(deps.nros, Some(sdk.join("packages/api/nros")));
        assert_eq!(
            deps.board,
            Some((
                "nros-board-zephyr".to_string(),
                sdk.join("packages/boards/nros-board-zephyr")
            ))
        );
        assert_eq!(
            deps.rmw_backend,
            Some((
                "nros-rmw-zenoh".to_string(),
                sdk.join("packages/rmw/zenoh/nros-rmw-zenoh")
            ))
        );

        // No root to resolve against: nothing is guessed.
        let none = runtime_deps(&manifest, entry, None);
        assert!(none.nros.is_none() && none.board.is_none() && none.rmw_backend.is_none());
    }

    /// Issue 1289 — a facade is written for the package an image CLAIMS, and
    /// only that one. The empty `[package.metadata.nros.entry]` marker that
    /// used to decide it neither makes an unclaimed package an entry nor is
    /// needed by a claimed one.
    #[test]
    fn a_facade_follows_the_image_claim_not_an_entry_table() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let nros = root.join("nros");
        std::fs::create_dir_all(&nros).unwrap();
        std::fs::write(
            nros.join("Cargo.toml"),
            "[package]\nname = \"nros\"\n\n[features]\nros-humble = []\n",
        )
        .unwrap();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image.linux]\nboard = \"linux\"\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let sys: SystemToml = toml::from_str(system).unwrap();
        let pkg = |name: &str, extra: &str| {
            let d = root.join("src").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{extra}\n\
                     [dependencies]\nnros = {{ path = \"../../nros\" }}\n"
                ),
            )
            .unwrap();
            d
        };
        let generated = root.join("generated");
        let write = |name: &str, dir: &Path| {
            write_facade(
                &bringup,
                &[],
                name,
                dir,
                &dir.join("Cargo.toml"),
                &bringup,
                &sys,
                &generated,
                None,
                None,
            )
            .unwrap()
        };
        // Marked, but no image claims it: not an entry.
        let marked = pkg("talker_pkg", "[package.metadata.nros.entry]\n");
        assert!(
            write("talker_pkg", &marked).is_none(),
            "a marker no image backs is not an entry"
        );
        // Unmarked, claimed by name (`[image.linux]` -> `linux_entry`).
        let claimed = pkg("linux_entry", "");
        let f = write("linux_entry", &claimed).expect("an image claims it: a facade");
        assert_eq!(f.entry, "linux_entry");
        // RFC-0071 D13 — the adapter's one name and home.
        assert_eq!(f.crate_name, "linux_entry_nros_derived");
        assert_eq!(f.dir, generated.join("nros-derived/linux_entry"));
        // A manifest still naming the previous spelling keeps it while it
        // migrates.
        let legacy = pkg(
            "linux_entry",
            "\n[target.'cfg(unix)'.dependencies]\n\
             linux_entry_nros_selection = { path = \"../../generated/nros-selection/linux_entry\" }\n",
        );
        let f = write("linux_entry", &legacy).expect("still an entry");
        assert_eq!(f.crate_name, "linux_entry_nros_selection");
        assert_eq!(f.dir, generated.join("nros-selection/linux_entry"));
        // The same spelling for the LEAF-shaped package is not this crate.
        let leafish = pkg(
            "linux_entry",
            "\n[target.'cfg(unix)'.dependencies]\n\
             linux_entry_nros_selection = { path = \"build/nros/selection\" }\n",
        );
        let f = write("linux_entry", &leafish).expect("still an entry");
        assert_eq!(f.crate_name, "linux_entry_nros_derived");
    }

    #[test]
    fn normalize_collapses_the_entry_relative_hops() {
        // The exact shape a real entry produces: its `nros` dep is written
        // relative to itself, and joining leaves the hops embedded.
        assert_eq!(
            crate::builder::paths::lexical_normalize(Path::new(
                "/ws/src/linux_entry/../../../packages/api/nros"
            )),
            Path::new("/packages/api/nros")
        );
        assert_eq!(
            crate::builder::paths::lexical_normalize(Path::new("/a/./b/../c")),
            Path::new("/a/c")
        );
    }
}
