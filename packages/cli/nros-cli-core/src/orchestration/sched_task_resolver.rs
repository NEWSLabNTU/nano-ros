//! Sched task resolver — re-export shim (Phase 228.E).
//!
//! The resolver + its result types moved to the shared
//! [`nros_orchestration_ir`] crate so the `nros::main!()` proc-macro can run
//! the exact same resolution at compile time (the CLI can't be a proc-macro
//! dep). This module re-exports them so existing `orchestration::sched_task_resolver::*`
//! references stay valid.
//!
//! The one shape change: [`resolve_sched_tasks`] now takes the decomposed
//! `system.toml` pieces (`sched_tasks`, `node_overrides`, `component_names`,
//! `callback_groups`) instead of a whole `SystemToml`, so the leaf crate stays
//! free of the full CLI config type. See [`crate::cmd::codegen_system`] for the
//! call site that adapts a `SystemToml` to it.

pub use nros_orchestration_ir::{
    DEFAULT_SCHED_TASK, ResolvedSchedTask, ResolvedSchedTaskTable, SchedTaskResolveError,
    resolve_sched_tasks,
};

use super::{
    cargo_metadata_schema::{CallbackGroupDecl, SystemComponentEntry, SystemToml},
    nros_config::NrosConfig,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Phase 228 / 256 W4.2 / 273 W2 — collect each system component's declared
/// callback-group → sched task bindings, keyed by the system `[[component]].name`
/// (the instance name `ResolvedSchedTask.members` use).
/// Shared by the C bake (`codegen_system`) and the Rust codegen (`generate`).
///
/// Phase 273 (RFC-0047 W2): `[[component]].group_tasks` is the source of truth
/// for the group → sched task binding. The package manifest's `callback_groups` sched task
/// field it replaced was honoured for one release and is now RETIRED — refused
/// at parse (`ComponentMetadata::retired_callback_groups`), so it is no rung.
///
/// phase-459 W1 (issue 1426): a second source below `group_tasks` - the cmake
/// keyword `CALLBACK_GROUPS`, read from the `nros-metadata.json` a configure
/// wrote. See [`metadata_callback_groups`] for why a cmake workspace never
/// reached the manifest rung, and what that cost.
pub fn collect_callback_groups(
    cfg: &NrosConfig,
    components: &[SystemComponentEntry],
) -> BTreeMap<String, Vec<CallbackGroupDecl>> {
    let from_metadata = metadata_callback_groups(&cfg.workspace_root);
    // GitHub #6976 -- the groups a Rust node's code states reach this road as
    // they reach the entry macro.
    let from_sidecars = sidecar_callback_groups(&cfg.workspace_root);
    let mut map = BTreeMap::new();
    for c in components {
        // Two sources, merged PER GROUP by the row builder every road uses
        // (`entry_groups::node_callback_groups`, issue 2454):
        //
        // * the groups the code DECLARES - the cmake keyword `CALLBACK_GROUPS`,
        //   read from the `nros-metadata.json` a configure wrote (phase-459 W1,
        //   issue 1426). It states WHICH groups exist, never where they run, so
        //   an unbound one sits on `DEFAULT_SCHED_TASK`: the shape
        //   `derive_sched_tasks_from_contracts` keys on (RFC-0052);
        // * the AUTHORED binding - `[[component]].group_tasks` (phase-273,
        //   RFC-0047), which decides where each group it names runs.
        //
        // Before issue 2454 an authored `group_tasks` replaced the declared set
        // wholesale, so a node binding one of its two groups lost the other,
        // and `codegen-system` derived a different schedule from `codegen entry`
        // for the same model. Precedence is per FACT, never per table
        // (CLAUDE.md, issue 1426): a binding decides its own group only.
        //
        // The package manifest's `callback_groups` was once a third rung; it is
        // refused at parse now (`ComponentMetadata::retired_callback_groups`).
        let mut declared = from_metadata.get(&c.name).cloned().unwrap_or_default();
        union_groups(
            &mut declared,
            from_sidecars.get(&(c.pkg.clone(), c.name.clone())),
        );
        let rows =
            nros_orchestration_ir::entry_groups::node_callback_groups(&declared, &c.group_tasks);
        if !rows.is_empty() {
            map.insert(c.name.clone(), rows);
        }
    }
    map
}

// GitHub #6976 -- one reader for both roads: the macro reads the same
// sidecars through the same function (`nros-macros` `source_metadata_sidecars`).
/// The callback groups each Rust node's code states (`node.callback_group(..)`),
/// from the source-metadata sidecars `nros sync` writes (`callbacks[].group`),
/// keyed `(package, executable)`.
///
/// Read through [`nros_orchestration_ir::entry_groups::groups_of_component`],
/// the function the entry macro reads them with, so the CLI roads and the macro
/// see the same group ids. An unreadable sidecar is skipped, as
/// [`load_workspace_metadata`](super::model_ingest::load_workspace_metadata)
/// skips it for the slot count.
pub fn sidecar_callback_groups(ws_root: &Path) -> BTreeMap<(String, String), Vec<String>> {
    let mut out: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    // GitHub #7683 -- every launch variant of a component whose variants
    // differ, unioned; one that cannot be read is said, not dropped quietly.
    let (docs, errors) = super::model_ingest::workspace_metadata_documents(ws_root);
    for why in errors {
        eprintln!("warning: callback groups not read: {why}");
    }
    for doc in docs {
        if let Some((key, ids)) = nros_orchestration_ir::entry_groups::groups_of_component(&doc) {
            union_groups(out.entry(key).or_default(), Some(&ids));
        }
    }
    out
}

/// Add each group id of `more` to `into` that it does not hold yet, keeping
/// the order each was first stated in.
pub fn union_groups(into: &mut Vec<String>, more: Option<&Vec<String>>) {
    for id in more.into_iter().flatten() {
        if !into.contains(id) {
            into.push(id.clone());
        }
    }
}

/// phase-459 W1 (issue 1426) - `CALLBACK_GROUPS` as a `codegen-system` input.
///
/// `nros_components_register_node(... CALLBACK_GROUPS main)` and
/// `nano_ros_add_node(... CALLBACK_GROUPS ...)` write the group ids into
/// `${CMAKE_BINARY_DIR}/nros-metadata.json` (`NanoRosNodeRegister.cmake`,
/// `_nros_metadata_emit`). Until this wave that file had exactly one consumer,
/// `codegen entry`'s `metadata::enrich_plan`, and `codegen-system` knew only two
/// sources - `[[component]].group_tasks`, which a workspace deriving its
/// schedule deliberately does not write, and the package manifest's (since
/// retired) `callback_groups`, read through `cfg.component_packages`, which is
/// empty for every workspace without a root `Cargo.toml`. So a C++ image
/// authored the keyword and every one of its nodes still arrived at
/// `derive_sched_tasks_from_contracts` groupless, went onto the default sched task, and the
/// derived schedule was empty. Issue 1426 measured that on the Autoware Safety
/// Island; this is the reader that closes it.
///
/// Returns `component name -> group ids`, where the name is the register call's
/// `EXECUTABLE` / `NAME` - the same string `[[component]].name` carries, which
/// is why the caller can key on it directly.
///
/// # Where it looks, and why not everywhere
///
/// The file is a CONFIGURE output, so it lives in a build tree, not beside the
/// sources: `${CMAKE_BINARY_DIR}/nros-metadata.json`. The search is therefore
/// bounded on purpose rather than a walk of the workspace - a tree that has
/// accumulated build directories will make a recursive scan open hundreds of
/// thousands of them, which is a measured failure mode here and not a
/// hypothetical one. Per root: the root itself, each immediate `build*` child,
/// and each child of those (colcon's `build/<pkg>/`). Three `read_dir` levels,
/// no deeper.
///
/// The roots are the workspace and - when it still looks like a workspace - its
/// parent. The second is not a guess: `nros_system_generate()` passes
/// `--workspace` the PARENT of the bringup package, so a Zephyr image whose
/// bringup is `<ws>/src/<bringup>` bakes with `--workspace <ws>/src` while its
/// `CMAKE_BINARY_DIR` is `<ws>/build-board`. One level up finds it; the walk
/// stops as soon as a candidate carries no workspace marker, so it never
/// wanders into a home directory.
///
/// # Merging several files, and the empty list
///
/// A workspace commonly holds several build trees (the island has four). Group
/// ids are UNIONED across the files that name a component, because an empty
/// `callback_groups` array is "this configure said nothing", not "this
/// component has no groups" - the island's own `build-board/nros-metadata.json`
/// carries `[]` for all four components simply because it never wrote the
/// keyword. Union is also the only monotone choice: a stale tree can add a
/// group that no longer exists (and W6 makes code/keyword disagreement a
/// refusal), but it can never silently delete one and shrink a schedule.
///
/// Unreadable or unparseable files are SKIPPED, silently. This is a
/// best-effort enrichment of a bake that must keep working for every workspace
/// that has no such file at all, and it is the same policy
/// [`load_workspace_metadata`](super::model_ingest::load_workspace_metadata)
/// applies to the source-metadata sidecars.
pub fn metadata_callback_groups(ws_root: &Path) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for path in metadata_doc_paths(ws_root) {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<CmakeMetadataDoc>(&raw) else {
            continue;
        };
        for c in doc.components {
            if c.callback_groups.is_empty() {
                continue;
            }
            out.entry(c.name).or_default().extend(c.callback_groups);
        }
    }
    out.into_iter()
        .map(|(name, ids)| (name, ids.into_iter().collect()))
        .collect()
}

/// The `nros-metadata.json` docs reachable from `ws_root` - see
/// [`metadata_callback_groups`] for the bound and the reason for it.
fn metadata_doc_paths(ws_root: &Path) -> Vec<PathBuf> {
    /// One level above the workspace, and no further: that is the whole of the
    /// `--workspace <ws>/src` + `CMAKE_BINARY_DIR <ws>/build-board` gap.
    const ANCESTORS: usize = 1;
    /// What makes a directory a plausible workspace root rather than whatever
    /// happens to contain one. The generated `Cargo.toml` / `CMakeLists.txt` of
    /// an RFC-0065 workspace are gitignored, so `.colcon_workspace` is the
    /// tracked marker and has to be in the list.
    const MARKERS: [&str; 4] = [
        ".colcon_workspace",
        "Cargo.toml",
        "CMakeLists.txt",
        "package.xml",
    ];

    let mut roots = vec![ws_root.to_path_buf()];
    let mut cur = ws_root.to_path_buf();
    for _ in 0..ANCESTORS {
        let Some(parent) = cur.parent().map(Path::to_path_buf) else {
            break;
        };
        if !MARKERS.iter().any(|m| parent.join(m).exists()) {
            break;
        }
        roots.push(parent.clone());
        cur = parent;
    }

    let mut out = Vec::new();
    let mut push_if_file = |p: PathBuf| {
        if p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    };
    for root in roots {
        push_if_file(root.join("nros-metadata.json"));
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for build_dir in entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_build_dir(p))
        {
            push_if_file(build_dir.join("nros-metadata.json"));
            let Ok(inner) = std::fs::read_dir(&build_dir) else {
                continue;
            };
            for pkg_dir in inner.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
                push_if_file(pkg_dir.join("nros-metadata.json"));
            }
        }
    }
    out
}

/// A `build` / `build-board` / build_native style directory. Name-based
/// because that is the only thing that distinguishes a build tree before it is
/// opened, and opening every directory is the cost this bound exists to avoid.
fn is_build_dir(p: &Path) -> bool {
    p.is_dir()
        && p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "build" || n.starts_with("build-") || n.starts_with("build_"))
}

/// The two fields of `nros-metadata.json` this reader needs.
///
/// Not [`crate::codegen::entry::metadata::ComponentIndex`], which parses the
/// same file for the typed entry: that index is keyed by `(pkg, exec)` for
/// CLASS enrichment and REFUSES a row from which no pkg can be derived. A
/// scheduling input must not make a bake fail because a stale build tree holds
/// a row with an unqualified class, so this reads the two fields it needs and
/// ignores the rest - `serde` skips unknown keys here by design.
#[derive(serde::Deserialize)]
struct CmakeMetadataDoc {
    #[serde(default)]
    components: Vec<CmakeComponentMeta>,
}

#[derive(serde::Deserialize)]
struct CmakeComponentMeta {
    name: String,
    #[serde(default)]
    callback_groups: Vec<String>,
}

/// Adapt a full [`SystemToml`] + its components' `callback_groups` to the
/// decomposed [`resolve_sched_tasks`] signature.
pub fn resolve_system_sched_tasks(
    system: &SystemToml,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    target_rtos: &str,
) -> Result<ResolvedSchedTaskTable, SchedTaskResolveError> {
    let component_names: BTreeSet<&str> =
        system.components.iter().map(|c| c.name.as_str()).collect();
    resolve_sched_tasks(
        &system.sched_tasks,
        &system.node_overrides,
        &component_names,
        callback_groups,
        target_rtos,
    )
}

/// The board id the selected target names, and where it was written.
///
/// Issue 0951 — `[image.<t>].board`. The `[deploy.<t>].board` and
/// `[deploy.<t>].kind` rungs retired with the table (phase-486 W8).
///
/// `None` when there is no target, or when the target names no image (or an
/// image with no board). The second case used to be every bake the Zephyr module made
/// — `nros_system_generate()` passed a `--target zephyr-<rmw>` it had
/// synthesised from Kconfig — so a sched-task Zephyr image read the host's sched task
/// tables (issue 1312, FIXED). The module names its ENTRY now
/// (`codegen-system --for-entry`) and the image that claims it answers here.
pub fn target_board_id(system: &SystemToml, target: Option<&str>) -> Option<(String, String)> {
    let t = target?;
    let board = system.image_for(t).and_then(|img| img.board)?;
    Some((format!("[image.{t}] board"), board))
}

/// The `[tasks.<name>.<rtos>]` key for the selected target, read from the BOARD
/// CATALOG (issue 1285 follow-up).
///
/// The board id from [`target_board_id`] is an IMAGE board id. That is the
/// catalog's namespace (`zephyr`, `qemu-armv7a-nsh`,
/// `esp32c3`), not the entry key table. So it resolves through
/// [`resolve_board_id`](super::image::resolve_board_id), the same rule
/// `nros build` uses for the image. The descriptor's `platform` then gives the
/// key through [`PlatformKind::sched_task_rtos_key`](super::board_descriptor::PlatformKind::sched_task_rtos_key).
///
/// This used to be a SUBSTRING match on the id with a `posix` fallback. That
/// read `native_sim/native/64`, a Zephyr board, as the host, and so would have
/// baked `[tasks.*.posix]` priorities into a Zephyr image. The same happened to
/// `qemu-cortex-a53`, `s32z270` and `an536`.
///
/// - No board id (no `--target`, or a target naming no image with a board): the
///   host's `posix`. That is the documented default, and nothing here is a guess
///   about a board.
/// - An id the catalog does not know, or one several descriptors claim: an
///   ERROR naming the known boards. `codegen-system` is a verb and can refuse,
///   and a wrong sub-table is a silent scheduling bug.
/// - A known board with no RTOS (`bare-metal`, `esp32`): `NO_RTOS_SCHED_TASK_KEY`.
pub fn derive_target_rtos(
    system: &SystemToml,
    target: Option<&str>,
    catalog: &super::board_descriptor::BoardCatalog,
) -> Result<&'static str, String> {
    Ok(derive_target_platform(system, target, catalog)?.sched_task_rtos_key())
}

/// The PLATFORM the selected target's image runs on, from the BOARD CATALOG.
///
/// Issue 1397 — the resolution [`derive_target_rtos`] is a view of. A bake
/// needs more than the sched task key: the executor capacity check needs the
/// platform's NAME (the RFC-0049 platforms-tree vocabulary, for the `max_cbs`
/// ladder) and whether the board honors per-entry sizing. Those used to be
/// read out of the `--target` BLOCK NAME, which is a third vocabulary and
/// answers neither question — it is right for `native`/`posix` only because an
/// image is conventionally named after its platform.
///
/// One resolution, so every consumer agrees about what the image IS. The
/// no-board default is the host, as documented on [`target_board_id`]: a
/// target naming no image board takes the system-wide default, which for every other question
/// this bake answers is the host too. Naming the image is what replaces the
/// default with an answer — see issue 1312.
pub fn derive_target_platform(
    system: &SystemToml,
    target: Option<&str>,
    catalog: &super::board_descriptor::BoardCatalog,
) -> Result<super::board_descriptor::PlatformKind, String> {
    let Some((origin, board)) = target_board_id(system, target) else {
        return Ok(super::board_descriptor::PlatformKind::Posix);
    };
    let descriptor = super::image::resolve_board_id(catalog, &origin, &board)?;
    // Issue 1519 — `target_board_id` holds an AUTHORED image board, so it
    // obeys the same rule `nros build` applies to it. (A deploy board could
    // name the downstream id, issue 0606; that arm retired with `[deploy.*]`,
    // phase-486 W8.)
    super::image::refuse_framework_board(&origin, &board, descriptor)?;
    Ok(descriptor.platform)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 0951 — `derive_target_rtos` had NO direct test for two phases.
    /// It decides which `[tasks.<name>.<rtos>]` sub-table is read, so a wrong
    /// answer silently applies another RTOS's scheduling parameters.
    mod target_rtos {
        use super::*;

        fn sys(body: &str) -> SystemToml {
            toml::from_str(&format!(
                "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n{body}"
            ))
            .expect("fixture parses")
        }

        /// The in-tree board catalog, with no `$NROS_EXTRA_BOARD_PATH` roots
        /// (env is process-global and racy under a parallel runner).
        fn catalog() -> crate::orchestration::board_descriptor::BoardCatalog {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
            crate::orchestration::board_descriptor::BoardCatalog::load_with_extra(&root, &[])
                .expect("in-tree board catalog")
        }

        fn rtos(s: &SystemToml, target: Option<&str>) -> Result<&'static str, String> {
            derive_target_rtos(s, target, &catalog())
        }

        #[test]
        fn an_image_board_decides() {
            let s = sys("[image.fw]\nboard=\"mps2-an385-freertos\"\n");
            assert_eq!(rtos(&s, Some("fw")), Ok("freertos"));
        }

        /// phase-486 W8 — `[deploy.*]` no longer parses, so no deploy rung
        /// (board or `kind`) can answer; the schema refuses it by name.
        #[test]
        fn a_deploy_block_is_refused_by_the_schema() {
            let e = toml::from_str::<SystemToml>(
                "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
                 [deploy.fw]\nkind=\"embedded\"\nboard=\"threadx-linux\"\n",
            )
            .expect_err("retired")
            .to_string();
            assert!(e.contains("`[deploy]` is retired"), "{e}");
        }

        /// No board id means the documented host default. It is not a lookup,
        /// so it needs no catalog. `zephyr-zenoh` is what the Zephyr module
        /// USED to pass (issue 1312): it names no block, so it landed here —
        /// which is why the fix was to make the module name its image, not to
        /// teach this function to read a platform out of the string.
        #[test]
        fn no_board_id_is_the_host_default() {
            let s = sys("[image.fw]\nboard=\"linux\"\n");
            let empty = crate::orchestration::board_descriptor::BoardCatalog::default();
            assert_eq!(rtos(&s, Some("fw")), Ok("posix"));
            for target in [Some("nope"), Some("zephyr-zenoh"), None] {
                assert_eq!(derive_target_rtos(&s, target, &empty), Ok("posix"));
            }
        }

        /// `[image_defaults]` folds under the block here as everywhere else —
        /// reaching into `system.image` directly would miss it.
        #[test]
        fn the_defaults_table_supplies_a_board_the_block_omits() {
            let s =
                sys("[image_defaults]\nboard=\"rv-virt-nuttx\"\n[image.fw]\nprofile=\"release\"\n");
            assert_eq!(rtos(&s, Some("fw")), Ok("nuttx"));
        }

        /// Issue 1285 follow-up. Every image board id an in-tree `system.toml`
        /// names, with the key its descriptor's platform gives. `""` is a board
        /// with no RTOS (bare-metal).
        #[test]
        fn every_in_tree_image_board_reads_its_platform() {
            for (id, want) in [
                ("linux", "posix"),
                ("zephyr", "zephyr"),
                ("threadx-linux", "threadx"),
                ("rv-virt-threadx", "threadx"),
                ("mps2-an385-freertos", "freertos"),
                ("freertos", "freertos"),
                ("freertos-posix", "freertos"),
                ("s32z270-freertos", "freertos"),
                ("mps3-an536-freertos", "freertos"),
                ("qemu-armv7a-nuttx", "nuttx"),
                ("nuttx", "nuttx"),
                ("rv-virt-nuttx", "nuttx"),
                ("nuttx-riscv", "nuttx"),
                ("mps2-an385-baremetal", ""),
            ] {
                let s = sys(&format!("[image.fw]\nboard=\"{id}\"\n"));
                assert_eq!(rtos(&s, Some("fw")), Ok(want), "`{id}`");
            }
        }

        /// Issue 1519 — an IMAGE authoring the framework's board id is refused
        /// here exactly as `nros build` refuses it.
        #[test]
        fn an_image_authoring_a_framework_board_id_is_refused() {
            let s = sys("[image.fw]\nboard=\"native_sim/native/64\"\n");
            let err = rtos(&s, Some("fw")).expect_err("framework id on an image");
            assert!(err.contains("board = \"zephyr\""), "names the fix: {err}");
        }

        /// Issue 1652 — the same rule for an ecosystem that had no typed field:
        /// NuttX's board-plus-config is refused on an IMAGE. (PlatformIO's
        /// `esp32dev` went with the esp32 board, phase-521 W6.)
        #[test]
        fn nuttx_framework_ids_are_refused_on_an_image() {
            let (framework_id, nano_ros, want) = ("qemu-armv7a-nsh", "nuttx", "nuttx");
            let s = sys(&format!("[image.fw]\nboard=\"{framework_id}\"\n"));
            let err = rtos(&s, Some("fw")).expect_err(framework_id);
            assert!(
                err.contains(&format!("board = \"{nano_ros}\"")),
                "names the fix: {err}"
            );
            // The name the refusal offers resolves, to the same platform.
            let s = sys(&format!("[image.fw]\nboard=\"{nano_ros}\"\n"));
            assert_eq!(rtos(&s, Some("fw")), Ok(want), "`{nano_ros}`");
        }

        /// Ids the substring match answered wrongly. `native_sim/native/64`
        /// is a Zephyr board (`packages/boards/zephyr`), and `native` in its
        /// name is the ROLE (a host process), not the platform. So its sched tasks
        /// are Zephyr `k_thread`s and read `[tasks.*.zephyr]`.
        #[test]
        fn substring_victims_read_their_platform() {
            for (id, was, now) in [
                ("qemu-cortex-a53", "posix", "zephyr"),
                ("mps2-an385-zephyr", "zephyr", "zephyr"),
                ("s32z270", "posix", "freertos"),
                ("an536", "posix", "freertos"),
                ("rtic-mps2-an385", "posix", ""),
            ] {
                let s = sys(&format!("[image.fw]\nboard=\"{id}\"\n"));
                assert_eq!(rtos(&s, Some("fw")), Ok(now), "`{id}` (was `{was}`)");
            }
        }

        /// An id no descriptor claims is refused, naming the line and its
        /// nearest board keys (RFC-0135 D8), with the verb that lists them
        /// all. That includes an id whose NAME contains an RTOS: the old match
        /// read `my-freertos-board` as FreeRTOS.
        #[test]
        fn an_unknown_board_is_refused_naming_the_nearest_ones() {
            let s = sys("[image.fw]\nboard=\"my-freertos-board\"\n");
            let err = rtos(&s, Some("fw")).expect_err("an unknown board must not resolve");
            assert!(
                err.contains("`[image.fw] board = \"my-freertos-board\"` matches no board"),
                "{err}"
            );
            assert!(err.contains("did you mean `freertos`"), "{err}");
            assert!(err.contains("nros board list"), "{err}");
        }

        /// `threadx` names both the Linux simulation and the riscv64 board. An
        /// id several descriptors claim is refused, as `nros build` refuses it.
        #[test]
        fn a_board_several_descriptors_claim_is_refused() {
            let s = sys("[image.fw]\nboard=\"threadx\"\n");
            let err = rtos(&s, Some("fw")).expect_err("ambiguous");
            assert!(err.contains("ambiguous"), "{err}");
        }
    }
    use crate::orchestration::{
        cargo_metadata_schema::{SystemComponentEntry, SystemToml},
        nros_config::NrosConfig,
    };

    /// Phase 273 (W2) — `collect_callback_groups` reads the binding from
    /// `[[component]].group_tasks`. An empty `NrosConfig` (no component
    /// packages) is sufficient: the manifest's `callback_groups` is refused at
    /// parse, so no rung consults `cfg.component_packages`.
    #[test]
    fn collect_reads_group_sched_tasks_from_the_system_toml() {
        let cfg = NrosConfig::default();
        let mut gt = BTreeMap::new();
        gt.insert("ctrl".to_string(), "high".to_string());
        gt.insert("telem".to_string(), "low".to_string());
        let components = vec![SystemComponentEntry {
            pkg: "ctrl_pkg".to_string(),
            class: "ctrl_pkg::Ctrl".to_string(),
            name: "ctrl_node".to_string(),
            group_tasks: gt,
            retired_group_tiers: Default::default(),
            params: Default::default(),
            params_files: Vec::new(),
            entities: None,
            dispatch: None,
            stack_bytes: None,
        }];
        let map = collect_callback_groups(&cfg, &components);
        let decls = map.get("ctrl_node").expect("ctrl_node must be in map");
        assert_eq!(decls.len(), 2);
        // Both groups resolved from group_tasks.
        let by_id: BTreeMap<&str, &str> = decls
            .iter()
            .map(|d| (d.id.as_str(), d.sched_task.as_str()))
            .collect();
        assert_eq!(by_id["ctrl"], "high");
        assert_eq!(by_id["telem"], "low");
    }

    /// Phase 273 (W2) — `resolve_system_sched_tasks` with `group_tasks` produces the
    /// expected `(component, group) → sched_context` mapping without needing
    /// `[[node_overrides]]`.
    #[test]
    fn resolve_system_sched_tasks_from_group_sched_tasks() {
        let system_toml_str = r#"
[system]
name = "test"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "ctrl_pkg"
class = "ctrl_pkg::Ctrl"
name = "ctrl_node"
group_tasks = { ctrl = "high" }

[[component]]
pkg = "telem_pkg"
class = "telem_pkg::Telem"
name = "telem_node"
group_tasks = { telem = "low" }

[tasks.high]
spin_period = "10000us"
[tasks.high.posix]
priority = 80

[tasks.low]
spin_period = "100000us"
[tasks.low.posix]
priority = 10
"#;
        let system: SystemToml = toml::from_str(system_toml_str).expect("parse system.toml");
        let cfg = NrosConfig::default();
        let callback_groups = collect_callback_groups(&cfg, &system.components);
        let table = resolve_system_sched_tasks(&system, &callback_groups, "posix")
            .expect("resolve_system_sched_tasks");
        assert!(
            !table.is_single_sched_task(),
            "two-sched-task plan must not be single-sched-task"
        );
        // highest-priority-first: high (80) = idx 0, low (10) = idx 1.
        assert_eq!(table.sched_tasks[0].name, "high");
        assert_eq!(table.sched_tasks[1].name, "low");
        assert!(
            table.sched_tasks[0]
                .members
                .contains(&("ctrl_node".to_string(), "ctrl".to_string())),
            "ctrl_node/ctrl must be in high sched task"
        );
        assert!(
            table.sched_tasks[1]
                .members
                .contains(&("telem_node".to_string(), "telem".to_string())),
            "telem_node/telem must be in low sched task"
        );
    }
    /// Phase 273 W4 (RFC-0047) — sub-node: ONE component with TWO groups on TWO
    /// sched tasks must resolve without error (NodeSpansSchedTasks v1 constraint lifted).
    #[test]
    fn resolve_system_sched_tasks_sub_node_two_groups_two_sched_tasks() {
        let system_toml_str = r#"
[system]
name = "test_subnode"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "subnode_pkg"
class = "subnode_pkg::SubNode"
name = "sub_node"
group_tasks = { ctrl = "high", telem = "low" }

[tasks.high]
spin_period = "10000us"
[tasks.high.posix]
priority = 80

[tasks.low]
spin_period = "100000us"
[tasks.low.posix]
priority = 10
"#;
        let system: SystemToml = toml::from_str(system_toml_str).expect("parse system.toml");
        let cfg = NrosConfig::default();
        let callback_groups = collect_callback_groups(&cfg, &system.components);
        let table = resolve_system_sched_tasks(&system, &callback_groups, "posix")
            .expect("sub-node must resolve");
        assert!(!table.is_single_sched_task(), "must be multi-sched-task");
        let high = table.sched_tasks.iter().find(|t| t.name == "high").unwrap();
        let low = table.sched_tasks.iter().find(|t| t.name == "low").unwrap();
        // Same node, both groups resolved to different sched tasks (the RFC-0047 sub-node proof).
        assert!(
            high.members
                .contains(&("sub_node".to_string(), "ctrl".to_string())),
            "sub_node/ctrl must be in high sched task"
        );
        assert!(
            low.members
                .contains(&("sub_node".to_string(), "telem".to_string())),
            "sub_node/telem must be in low sched task"
        );
    }

    /// phase-459 W1 (issue 1426) - the cmake keyword as the second source.
    mod cmake_metadata {
        use super::*;

        /// One `nros-metadata.json`, in the shape `_nros_metadata_emit()`
        /// writes it. The island's own file is byte-compatible with this; only
        /// its `callback_groups` arrays were empty, because it never wrote the
        /// keyword.
        fn doc(rows: &[(&str, &[&str])]) -> String {
            let comps: Vec<String> = rows
                .iter()
                .map(|(name, groups)| {
                    let gs: Vec<String> = groups.iter().map(|g| format!("\"{g}\"")).collect();
                    format!(
                        "    {{\"name\": \"{name}\", \"pkg\": \"{name}_pkg\", \
                         \"class\": \"{name}_pkg::C\", \"class_header\": \"h.hpp\", \
                         \"shape\": \"rclcpp\", \"sources\": [], \"deploy\": [], \
                         \"pkg_dir\": \"/nowhere\", \"lang\": \"cpp\", \
                         \"callback_groups\": [{}]}}",
                        gs.join(", ")
                    )
                })
                .collect();
            format!(
                "{{\n  \"components\": [\n{}\n  ],\n  \"applications\": [\n  ]\n}}\n",
                comps.join(",\n")
            )
        }

        fn write(path: &Path, body: &str) {
            std::fs::create_dir_all(path.parent().expect("has a parent")).expect("mkdir");
            std::fs::write(path, body).expect("write");
        }

        fn component(pkg: &str, name: &str) -> SystemComponentEntry {
            SystemComponentEntry {
                pkg: pkg.to_string(),
                class: format!("{pkg}::C"),
                name: name.to_string(),
                group_tasks: BTreeMap::new(),
                retired_group_tiers: Default::default(),
                params: Default::default(),
                params_files: Vec::new(),
                entities: None,
                dispatch: None,
                stack_bytes: None,
            }
        }

        fn cfg_at(root: &Path) -> NrosConfig {
            NrosConfig {
                workspace_root: root.to_path_buf(),
                ..NrosConfig::default()
            }
        }

        /// `cmake -S . -B build` at the workspace root: the file is one level
        /// down and the bake's `--workspace` is the root itself.
        #[test]
        fn a_build_tree_at_the_workspace_root_is_read() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(
                &tmp.path().join("build/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            let groups = metadata_callback_groups(tmp.path());
            assert_eq!(
                groups.get("ctrl_node").map(Vec::as_slice),
                Some(&["main".to_string()][..])
            );
        }

        /// colcon's per-package build tree, `build/<pkg>/`.
        #[test]
        fn a_per_package_build_tree_is_read() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(
                &tmp.path().join("build/ctrl_pkg/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            assert!(metadata_callback_groups(tmp.path()).contains_key("ctrl_node"));
        }

        /// The Zephyr road: `nros_system_generate()` passes `--workspace` the
        /// PARENT of the bringup package, so the bake's workspace is `<ws>/src`
        /// while `CMAKE_BINARY_DIR` is `<ws>/build-board`. This is the island's
        /// exact layout, and without the one-level walk-up the keyword it
        /// authors would still reach nothing.
        #[test]
        fn the_parent_build_tree_is_read_when_the_parent_is_a_workspace() {
            let tmp = tempfile::tempdir().expect("tempdir");
            std::fs::write(tmp.path().join(".colcon_workspace"), "").expect("marker");
            std::fs::create_dir_all(tmp.path().join("src")).expect("mkdir src");
            write(
                &tmp.path().join("build-board/nros-metadata.json"),
                &doc(&[("mrm_handler", &["main"])]),
            );
            assert!(
                metadata_callback_groups(&tmp.path().join("src")).contains_key("mrm_handler"),
                "the bake's workspace is <ws>/src; its build tree is one level up"
            );
        }

        /// The walk-up stops at a directory that carries no workspace marker,
        /// so a workspace in a home directory never reads its neighbours' build
        /// trees.
        #[test]
        fn the_walk_up_stops_at_a_directory_that_is_not_a_workspace() {
            let tmp = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir_all(tmp.path().join("ws")).expect("mkdir ws");
            write(
                &tmp.path().join("build/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            assert!(
                metadata_callback_groups(&tmp.path().join("ws")).is_empty(),
                "the parent carries no workspace marker, so it is not a root"
            );
        }

        /// An empty array is "this configure said nothing", not "no groups" -
        /// the island's four rows read exactly like this before it wrote the
        /// keyword. A second tree that DOES name the group must still win.
        #[test]
        fn an_empty_array_is_not_a_statement_and_several_trees_union() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(
                &tmp.path().join("build-stale/nros-metadata.json"),
                &doc(&[("ctrl_node", &[])]),
            );
            write(
                &tmp.path().join("build-board/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            assert_eq!(
                metadata_callback_groups(tmp.path()).get("ctrl_node"),
                Some(&vec!["main".to_string()])
            );
        }

        /// An unreadable or schema-drifted file is skipped, not fatal: this is
        /// an enrichment of a bake that must keep working for every workspace
        /// that has no such file at all.
        #[test]
        fn a_garbage_file_is_skipped() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(&tmp.path().join("build/nros-metadata.json"), "{not json");
            write(
                &tmp.path().join("build-2/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            assert!(metadata_callback_groups(tmp.path()).contains_key("ctrl_node"));
        }

        /// The whole point: a C/C++ component, no `group_tasks`, no cargo
        /// package entry - the two sources that existed - and the keyword still
        /// reaches `collect_callback_groups`, bound to `DEFAULT_SCHED_TASK`, which is
        /// the input shape `derive_sched_tasks_from_contracts` keys on.
        #[test]
        fn a_cmake_component_with_no_binding_gets_its_keyword_on_the_default_sched_task() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(
                &tmp.path().join("build/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            let map =
                collect_callback_groups(&cfg_at(tmp.path()), &[component("ctrl_pkg", "ctrl_node")]);
            let decls = map
                .get("ctrl_node")
                .expect("the keyword must reach the bake");
            assert_eq!(decls.len(), 1);
            assert_eq!(decls[0].id, "main");
            assert_eq!(
                decls[0].sched_task, DEFAULT_SCHED_TASK,
                "the keyword says WHICH groups exist, never where they run"
            );
        }

        /// An authored `group_tasks` decides where the groups it NAMES run, and
        /// nothing else: a declared group it does not bind stays, on the default
        /// sched task. Issue 2454 - this test used to pin the opposite (the
        /// binding hid `telem`), which made `codegen-system` disagree with
        /// `codegen entry` for the same model.
        #[test]
        fn an_authored_binding_decides_its_own_group_only() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(
                &tmp.path().join("build/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main", "telem"])]),
            );
            let mut c = component("ctrl_pkg", "ctrl_node");
            c.group_tasks.insert("main".to_string(), "high".to_string());
            let map = collect_callback_groups(&cfg_at(tmp.path()), &[c.clone()]);
            let decls = map.get("ctrl_node").expect("bound");
            let got: Vec<(&str, &str)> = decls
                .iter()
                .map(|d| (d.id.as_str(), d.sched_task.as_str()))
                .collect();
            assert_eq!(got, [("main", "high"), ("telem", DEFAULT_SCHED_TASK)]);
            // The same row `codegen entry` and `nros::main!` build.
            let entry = nros_orchestration_ir::entry_groups::node_callback_groups(
                &["main".to_string(), "telem".to_string()],
                &c.group_tasks,
            );
            assert_eq!(decls, &entry);
        }

        /// A component the metadata does not name is untouched - it stays
        /// groupless and `derive_sched_tasks_from_contracts` keeps it on the default
        /// sched task with the note issue 1371 persists.
        #[test]
        fn a_component_the_metadata_does_not_name_stays_groupless() {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(
                &tmp.path().join("build/nros-metadata.json"),
                &doc(&[("ctrl_node", &["main"])]),
            );
            let map = collect_callback_groups(
                &cfg_at(tmp.path()),
                &[component("telem_pkg", "telem_node")],
            );
            assert!(map.is_empty(), "{map:?}");
        }

        // GitHub #6976.
        /// A Rust node's sidecar as `nros sync` writes it: one timer callback
        /// in each of `groups`.
        fn rust_sidecar(pkg: &str, exec: &str, groups: &[&str]) -> String {
            let cbs: Vec<String> = groups
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    format!(
                        "{{\"id\":\"tick{i}\",\"kind\":\"timer\",\"group\":\"{g}\",\
                         \"effects\":[],\"source\":{{\"artifact\":\"src/lib.rs\",\
                         \"line\":null,\"column\":null}}}}"
                    )
                })
                .collect();
            format!(
                "{{\"version\":10,\"package\":\"{pkg}\",\"component\":\"{exec}\",\
                 \"language\":\"rust\",\"executable\":\"{exec}\",\
                 \"exported_symbol\":\"nros_component_{exec}\",\"nodes\":[],\
                 \"callbacks\":[{}],\"parameters\":[],\
                 \"trace\":{{\"generator\":\"test\",\"package_manifest\":\"package.xml\",\
                 \"source_artifacts\":[]}}}}",
                cbs.join(",")
            )
        }

        /// A colcon workspace with one Rust package whose sidecar states
        /// `groups` for `(pkg, exec)`.
        fn rust_workspace(pkg: &str, exec: &str, groups: &[&str]) -> tempfile::TempDir {
            let tmp = tempfile::tempdir().expect("tempdir");
            write(&tmp.path().join(".colcon_workspace"), "");
            write(
                &tmp.path().join(format!("src/{pkg}/package.xml")),
                &format!(
                    "<package format=\"3\"><name>{pkg}</name><version>0.1.0</version>\
                     <description>d</description><maintainer email=\"a@b.c\">a</maintainer>\
                     <license>Apache-2.0</license></package>\n"
                ),
            );
            write(
                &tmp.path().join(format!("src/{pkg}/metadata/{exec}.json")),
                &rust_sidecar(pkg, exec, groups),
            );
            tmp
        }

        /// The groups a Rust node's code states reach `codegen-system`, and
        /// they are the rows the entry macro builds from the same sidecar:
        /// `groups_of_component` for the ids, `node_callback_groups` for the
        /// rows.
        #[test]
        fn a_rust_nodes_stated_groups_reach_the_cli_as_they_reach_the_macro() {
            let tmp = rust_workspace("urgent_pkg", "urgent", &["main", "aux"]);
            let mut urgent = component("urgent_pkg", "urgent");
            urgent
                .group_tasks
                .insert("aux".to_string(), "background".to_string());
            let cli = collect_callback_groups(&cfg_at(tmp.path()), &[urgent.clone()]);

            let raw =
                std::fs::read_to_string(tmp.path().join("src/urgent_pkg/metadata/urgent.json"))
                    .expect("sidecar");
            let value: serde_json::Value = serde_json::from_str(&raw).expect("json");
            let (key, ids) = nros_orchestration_ir::entry_groups::groups_of_component(&value)
                .expect("identity keys");
            assert_eq!(key, ("urgent_pkg".to_string(), "urgent".to_string()));
            let macro_rows = nros_orchestration_ir::entry_groups::node_callback_groups(
                &ids,
                &urgent.group_tasks,
            );

            assert_eq!(cli.get("urgent"), Some(&macro_rows), "{cli:?}");
            let by_id: BTreeMap<&str, &str> = macro_rows
                .iter()
                .map(|d| (d.id.as_str(), d.sched_task.as_str()))
                .collect();
            assert_eq!(by_id.get("main"), Some(&DEFAULT_SCHED_TASK));
            assert_eq!(by_id.get("aux"), Some(&"background"));
        }

        /// A sidecar names its node by package and executable: another
        /// package's node of the same name gets none of its groups.
        #[test]
        fn a_sidecar_states_groups_only_for_its_own_package_and_executable() {
            let tmp = rust_workspace("urgent_pkg", "urgent", &["main"]);
            let map = collect_callback_groups(
                &cfg_at(tmp.path()),
                &[
                    component("other_pkg", "urgent"),
                    component("urgent_pkg", "burner"),
                ],
            );
            assert!(map.is_empty(), "{map:?}");
        }

        /// The cmake keyword and the Rust sidecar are unioned, each id once.
        #[test]
        fn the_cmake_keyword_and_the_rust_sidecar_are_one_set_of_ids() {
            let tmp = rust_workspace("urgent_pkg", "urgent", &["main", "aux"]);
            write(
                &tmp.path().join("build/nros-metadata.json"),
                &doc(&[("urgent", &["main", "extra"])]),
            );
            let map =
                collect_callback_groups(&cfg_at(tmp.path()), &[component("urgent_pkg", "urgent")]);
            let ids: Vec<&str> = map["urgent"].iter().map(|d| d.id.as_str()).collect();
            assert_eq!(ids.len(), 3, "{ids:?}");
            for id in ["main", "extra", "aux"] {
                assert!(ids.contains(&id), "{ids:?}");
            }
        }
    }
}
