//! `nros codegen system` — Phase 212.E host-time system bake.
//!
//! Reads `<bringup>/system.toml` + `<bringup>/launch/system.launch.xml` and
//! emits the baked compile-time C config + component-registration glue that
//! every embedded RTOS adapter consumes (see
//! `docs/design/0072-rtos-integration-nano-ros-is-a-guest.md` §3).
//!
//! Outputs land under `<out>/nros-system/`:
//!
//! * `system_config.h` — `#define`s for domain, RMW, locator, QoS.
//! * `Cargo.toml`      — workspace stub for Rust components (only emitted if
//!   at least one component lives in a Rust package).
//! * `nros-plan.json`  — the resolved plan (a thin host-side record of the
//!   inputs the bake consumed; keeps `nros explain` /
//!   `nros check` self-contained).
//!
//! Optional `--ahead-of-vendor <kind>` mode emits hookless-vendor artifacts:
//!
//! * `--ahead-of-vendor pio`  — `library.json` snippet next to the bake dir.
//! * `--ahead-of-vendor px4`  — one `nros_<component>/` PX4-native module dir
//!   per component: `px4_add_module()` CMakeLists,
//!   `Kconfig` w/ `menuconfig MODULES_NROS_<NAME>`,
//!   and a `nros_<name>.cpp` stub entry point.
//!   See Phase 212.H.7 for the shape.

use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use clap::{Args as ClapArgs, ValueEnum};
use eyre::{Result, WrapErr, bail};
use serde::Serialize;

use std::collections::BTreeMap;

use crate::orchestration::{
    capability_resolver,
    cargo_metadata_schema::{SystemComponentEntry, SystemToml, validate_and_warn_capabilities},
    nros_config::{BringupPackageEntry, NrosConfig},
    sched_task_resolver::{
        ResolvedSchedTaskTable, collect_callback_groups, derive_target_platform,
        resolve_system_sched_tasks,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AheadOfVendor {
    /// Emit a PlatformIO `library.json` augment next to the bake dir.
    Pio,
    /// Emit one PX4-native `nros_<component>/` module dir per component
    /// (CMakeLists.txt + Kconfig + cpp/h stub).
    // See Phase 212.H.7.
    Px4,
}

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Workspace root (defaults to cwd).
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// Bringup package name (or path to its directory). Defaults to the
    /// workspace's `[workspace.metadata.nros].default_system`.
    #[arg(long)]
    pub bringup: Option<String>,

    /// Target triple (for cross-compile bake context; recorded into the
    /// plan but doesn't drive codegen logic).
    #[arg(long)]
    pub target: Option<String>,

    /// The ENTRY PACKAGE this bake is for — a package name, or a path to its
    /// directory (the shape `--bringup` above already accepts). The
    /// `[image.<id>]` that claims it supplies the target block, so a build
    /// shim never has to know the id.
    ///
    /// A framework configure (west) knows the application directory it was
    /// pointed at and nothing above it, so this, not `--target`, is the
    /// question it can answer. Same flag name and same resolver as
    /// `nros image-facts --for-entry` and `nros ws board-facts`, so the three
    /// cannot disagree about which image an entry belongs to.
    // Issue 1312. This is the question a framework configure actually has: a
    // west or ESP-IDF configure knows the APPLICATION DIRECTORY it was pointed
    // at and nothing above it, so `--target` — a block key — is the one thing
    // it cannot answer. `zephyr/cmake/nros_system_generate.cmake` answered it
    // anyway, with `--target zephyr-<rmw>` synthesised from Kconfig, and that
    // names no block in any bringup: everything `--target` selects fell back
    // to the system-wide default, and for the sched task resolver that default is
    // the HOST, so a Zephyr image baked here read `[tasks.*.posix]`.
    //
    // Same flag name and same resolver as `nros image-facts --for-entry` (and
    // as the `nros ws board-facts` the Zephyr lane already calls):
    // [`nros_orchestration_ir::leaf_system::for_entry`]. One vocabulary, so
    // the three cannot disagree about which image an entry belongs to — and
    // no substring of the target string is read, which is what the issue-1285
    // follow-up removed.
    #[arg(long = "for-entry", value_name = "PKG", conflicts_with = "target")]
    pub for_entry: Option<String>,

    /// nano-ros checkout holding `packages/boards`, for the board catalog a
    /// resolved target needs. Defaults to a walk up from the workspace, then
    /// this `nros` binary's own SDK root.
    ///
    /// The same top rung `nros image-facts` and `nros ws board-facts` take:
    /// the walk-up finds nothing for a downstream project whose nano-ros sits
    /// below it (`third-party/nano-ros`), and a build shim always knows where
    /// its own module tree is.
    // Issue 1263's reason. Before issue 1312 no bake this module made ever
    // resolved a board, so no bake ever needed a root — naming the image is
    // what makes this reachable, which is why the flag lands with it.
    #[arg(long = "nano-ros-path", value_name = "DIR")]
    pub nano_ros_path: Option<PathBuf>,

    /// Output directory (the `nros-system/` subdir is created inside this).
    /// Defaults to `<workspace>/build/<bringup>/`.
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Hookless-vendor mode (`pio` or `px4`). Emits vendor-native artifacts
    /// in addition to the standard bake tree.
    #[arg(long = "ahead-of-vendor", value_enum)]
    pub ahead_of_vendor: Option<AheadOfVendor>,

    /// Launch file to use when the bringup has several.
    ///
    /// The resolver picks `<bringup>/launch/<file>` (cwd / absolute as
    /// fallbacks).
    // Phase 212.L.6 — multi-launch disambiguation. `--launch` is the canonical
    // Phase 212.E flag name; `--file` is kept as an alias for back-compat with
    // the L.6 docs.
    #[arg(long = "launch", visible_alias = "file")]
    pub file: Option<String>,

    /// `<node exec="…">` override for synthesised launches (when the bringup
    /// pkg has multiple `[[bin]]` / `add_executable` targets).
    // Phase 212.L.6.
    #[arg(long = "exec")]
    pub exec: Option<String>,

    /// Consume a SystemModel (play_launch `resolve` output).
    ///
    /// The model's execution layer replaces the bringup's `[tasks.*]` +
    /// `[[node_overrides]]` (same resolver, same plan output as the
    /// equivalent `system.toml`).
    // RFC-0052 / phase-296 W1. Structure/contract layers: later waves.
    #[arg(long = "model", value_name = "system_model.yaml")]
    pub model: Option<PathBuf>,

    /// RMW override, the top of the precedence ladder.
    ///
    /// `--rmw` > `[image.<target>].rmw` > `[system].rmw` > `zenoh`. Forces
    /// the `NROS_SYSTEM_RMW*` define for this bake regardless of `system.toml`.
    // Phase 255 Wave 4.
    #[arg(long = "rmw")]
    pub rmw: Option<String>,

    /// The image's Zephyr `.config`. Refused for a non-Zephyr target.
    ///
    /// A derived sched task table (no authored `[tasks.*]`) is allocated out of the
    /// priority pool this image's Kconfig resolves rather than the
    /// Kconfig-defaults projection, so `nros-plan.json` records the numbers
    /// the image's entry runs. The Zephyr module passes `${DOTCONFIG}`.
    // Issue 1508; the priority pool is RFC-0079 section 4.1.
    #[arg(long, value_name = "PATH")]
    pub dotconfig: Option<PathBuf>,

    /// Where the real-time compiler writes its levels: each level, and the
    /// report, as versioned JSON, on every bake that compiles a schedule
    /// (even one a finding stops). Defaults to `nros/rt/` in the output
    /// directory. `nros build --emit` and `nros check --emit` render them as
    /// text.
    // RFC-0151 D7.
    #[arg(long, value_name = "DIR")]
    pub levels_dir: Option<PathBuf>,

    /// Check each level of the real-time compiler for consistency in a
    /// release build too. A debug build always checks.
    // RFC-0151 D2.
    #[arg(long)]
    pub validate_levels: bool,
}

/// `--for-entry`'s value → the entry's (directory, package name).
///
/// A package NAME or a path to its directory, the shape `--bringup` on this
/// same verb already accepts — because the cmake caller holds ONE value that is
/// both: `NanoRosImageAgreement.cmake` passes `APPLICATION_SOURCE_DIR` and
/// calls `get_filename_component(… NAME)` of it the entry package.
/// [`leaf_system::for_entry`](nros_orchestration_ir::leaf_system::for_entry)
/// matches an image's `entry =` against either spelling for exactly that
/// reason, so handing it both costs nothing and misses nothing.
fn entry_identity(value: &str, workspace: &Path) -> (PathBuf, String) {
    let p = Path::new(value);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace.join(p)
    };
    let name = if abs.is_dir() {
        abs.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(value)
            .to_string()
    } else {
        // A bare package name. `abs` is then a path that need not exist: the
        // leaf-`system.toml` rung simply finds nothing there and the answer
        // comes from the bringup, which is where a workspace entry's image
        // lives anyway.
        value.to_string()
    };
    (abs, name)
}

/// The `[image.<id>]` block this bake selects, from whichever
/// flag named it.
///
/// `--target` names the block itself. `--for-entry` names the entry PACKAGE and
/// the image that claims it answers — see [`Args::for_entry`] for why a build
/// shim can only ask the second way, and what issue 1312 measured when the
/// Zephyr module asked the first way with a string it had synthesised.
///
/// An entry no image claims is NOT an error: a plain framework application need
/// not be in a nano-ros workspace at all, and a bringup that declares no image
/// is legal. It degrades to `None` — the documented system-wide default — but
/// says so on the way past, because that default silently being the HOST is the
/// whole of 1312.
///
/// A `--target` that names no block IS an error (phase-459 W5). That is the
/// hand-run form of 1312: the value is a key into `[image.*]`,
/// and a key no block carries used to fall through every per-target reader to
/// the system-wide default, so `--target zephyr-cyclonedds` on the island baked
/// the HOST's sched task table into a Zephyr image with nothing said. The refusal
/// lists the keys the bringup does declare, with each one's board, because the
/// author's mistake is almost always to have typed the board or the platform
/// where the block key goes.
fn resolve_target_block(
    target: Option<&str>,
    for_entry: Option<&str>,
    system: &SystemToml,
    workspace: &Path,
    bringup_dir: &Path,
) -> Result<Option<String>> {
    if let Some(t) = target {
        return declared_target_block(t, system, bringup_dir).map(Some);
    }
    let Some(entry) = for_entry else {
        return Ok(None);
    };
    let (entry_dir, entry_pkg) = entry_identity(entry, workspace);
    let claimed =
        nros_orchestration_ir::leaf_system::for_entry(&entry_dir, &entry_pkg, bringup_dir)
            .map_err(|e| eyre::eyre!("codegen-system --for-entry {entry}: {e}"))?
            .and_then(|l| l.image);
    match claimed {
        Some(id) => {
            // issue 1312.
            eprintln!(
                "codegen-system: target `{id}` — the image claiming entry `{entry_pkg}` \
                 (--for-entry)"
            );
            Ok(Some(id))
        }
        None => {
            eprintln!(
                "codegen-system: NOTE — no `[image.*]` in {} claims the entry `{entry_pkg}`, \
                 so this bake takes the system-wide defaults, including the HOST sched task \
                 tables. Name it from the image this build is: `entry = \"{entry_pkg}\"`.",
                bringup_dir.display()
            );
            Ok(None)
        }
    }
}

/// phase-459 W5 - `--target <id>` must name an `[image.<id>]`
/// block of the bringup being baked; otherwise the bake is refused, naming the
/// blocks it could have named.
///
/// Before this, `sched_task_resolver::target_board_id` found nothing for such an id
/// and `derive_target_platform` answered the host's `posix`, so the only trace
/// of the mistake was a Zephyr image whose `run_sched_tasks` table carried
/// `[tasks.*.posix]` priorities (issue 1312 measured it; issue 1396 gated the
/// build shims and could not gate a hand-run). The build shims are unaffected:
/// the Zephyr, ESP-IDF and PlatformIO ones ask `--for-entry`, and the NuttX
/// one pins a real block key.
fn declared_target_block(target: &str, system: &SystemToml, bringup_dir: &Path) -> Result<String> {
    if system.image.contains_key(target) {
        return Ok(target.to_string());
    }
    let blocks: Vec<String> = system
        .image
        .keys()
        .map(|id| {
            let board = system.image_for(id).and_then(|img| img.board);
            match board {
                Some(b) => format!("[image.{id}]  board = \"{b}\""),
                None => format!("[image.{id}]"),
            }
        })
        .collect();
    let declared = if blocks.is_empty() {
        "This bringup declares no `[image.*]` block at all: drop `--target` \
         for the system-wide defaults, or declare `[image.<id>] board = \"<board>\"` and name \
         that <id>."
            .to_string()
    } else {
        format!(
            "The block keys it declares are:\n  {}\nName one of these, or pass `--for-entry \
             <pkg>` and let the image that claims the entry answer.",
            blocks.join("\n  ")
        )
    };
    bail!(
        // See issue 1312, phase-459 W5.
        "codegen-system --target `{target}`: no `[image.{target}]` block \
         in {}/system.toml. `--target` names a BLOCK KEY, not a board id or a platform-rmw \
         pair; a key no block carries used to resolve every per-target fact, the sched task RTOS \
         first among them, to the HOST. {declared}",
        bringup_dir.display()
    );
}

/// phase-459 W5 - the refusal, beside the function it belongs to.
#[cfg(test)]
mod resolve_target_block_tests {
    use super::*;

    fn sys(body: &str) -> SystemToml {
        toml::from_str(&format!(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n{body}"
        ))
        .expect("fixture parses")
    }

    /// Neither path is read when `--target` is given; the refusal is decided
    /// from the parsed bringup alone.
    fn resolve(target: Option<&str>, s: &SystemToml) -> Result<Option<String>> {
        let nowhere = Path::new("/nonexistent/derived-sched-tasks-cpp");
        resolve_target_block(target, None, s, nowhere, &nowhere.join("src/demo_bringup"))
    }

    #[test]
    fn resolve_target_block_refuses_a_key_no_block_carries_and_lists_the_blocks() {
        // The island's hand-run form: a platform-rmw pair where a block key
        // goes, on a bringup whose real Zephyr image is called something else.
        let s = sys("[image.zephyr_native_sim]\nboard=\"zephyr\"\n\
             [image.linux]\nboard=\"linux\"\n\
             [host.robot]\n");
        let err = resolve(Some("zephyr-cyclonedds"), &s)
            .expect_err("a key no block carries must not resolve to the host")
            .to_string();
        assert!(err.contains("--target `zephyr-cyclonedds`"), "{err}");
        assert!(
            err.contains("[image.zephyr_native_sim]  board = \"zephyr\""),
            "the refusal names the block to use, with its board: {err}"
        );
        assert!(err.contains("[image.linux]  board = \"linux\""), "{err}");
        assert!(
            !err.contains("robot"),
            "a host is a machine, not a build: it is no `--target` key: {err}"
        );
        assert!(
            err.contains("--for-entry"),
            "names the shim's way out: {err}"
        );
        assert!(!err.contains("issue"), "names no internal id: {err}");
    }

    #[test]
    fn resolve_target_block_accepts_an_image_key() {
        let s = sys("[image.zephyr_native_sim]\nboard=\"zephyr\"\n");
        assert_eq!(
            resolve(Some("zephyr_native_sim"), &s).expect("an image key resolves"),
            Some("zephyr_native_sim".to_string())
        );
    }

    #[test]
    fn resolve_target_block_on_a_bringup_with_no_blocks_says_to_drop_the_flag() {
        let s = sys("");
        let err = resolve(Some("linux"), &s)
            .expect_err("nothing to name")
            .to_string();
        assert!(err.contains("declares no `[image.*]` block"), "{err}");
        assert!(err.contains("drop `--target`"), "{err}");
    }

    #[test]
    fn resolve_target_block_without_a_target_is_still_the_documented_default() {
        // No `--target`, no `--for-entry`: the system-wide default, unchanged
        // by this wave. The refusal is for a key that was GIVEN and is wrong.
        let s = sys("[image.linux]\nboard=\"linux\"\n");
        assert_eq!(resolve(None, &s).expect("no flag, no refusal"), None);
    }
}

pub fn run(args: Args) -> Result<()> {
    let workspace = match args.workspace {
        Some(p) => p,
        None => std::env::current_dir().wrap_err("resolve cwd")?,
    };

    let cfg = NrosConfig::from_workspace(&workspace)
        .wrap_err_with(|| format!("load workspace at {}", workspace.display()))?;
    // RFC-0071 D14 — the one RMW index this bake resolves names through.
    let rmws = crate::orchestration::rmw_index::for_workspace(&workspace)?;

    let bringup = resolve_bringup(&cfg, args.bringup.as_deref())?;

    // Issue 1312 — the block this bake selects, resolved ONCE. Everything below
    // that used to read `args.target` reads this, so `--for-entry` and
    // `--target` cannot answer the same question differently in two places.
    let target = resolve_target_block(
        args.target.as_deref(),
        args.for_entry.as_deref(),
        &bringup.system,
        &workspace,
        bringup.manifest_path.parent().unwrap_or(&workspace),
    )?;
    // Issue 2189 -- the image this bake is, as a line a caller can read.
    // `nros_system_generate()` compares it with the image the Zephyr module's
    // Kconfig hook rendered, which ran before it and cannot see its bringup
    // argument; the stderr line above is prose for a person.
    if let Some(id) = &target {
        println!("NROS_SYSTEM_IMAGE={id}");
    }

    // Phase 261 W4 — validate `[system].features` (typo guard) + warn on the
    // deprecated typed capability blocks. Same checks in the planner so both
    // codegen paths agree.
    validate_and_warn_capabilities(&bringup.system)?;

    let out_dir = args
        .out
        .unwrap_or_else(|| workspace.join("build").join(&bringup.name));
    let bake_dir = out_dir.join("nros-system");
    // RFC-0151 D7 -- the levels, named after the image this bake is.
    let mut rt = crate::codegen::entry::RtRequest {
        options: nros_rt_driver::Options {
            validate_levels: args.validate_levels,
            ..Default::default()
        },
        levels: Some(nros_rt_driver::LevelsTo {
            dir: args
                .levels_dir
                .clone()
                .unwrap_or_else(|| out_dir.join("nros").join("rt")),
            image: target.clone().unwrap_or_else(|| bringup.name.clone()),
            // GitHub #7587: set once the model this bake reads is known.
            model_sha256: None,
        }),
        written: Default::default(),
        measure_whole_tail: false,
        executor_capacity: None,
        // GitHub #6307: this road puts the board's count in the facts.
        board_cores: None,
    };

    // RFC-0151 D7 -- until this bake writes or clears its levels, any there
    // are flagged as older than it.
    rt.begin().map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
    let component_kinds = classify_components(&cfg, &bringup.system.components);

    // Phase 228.B (RFC-0015) — resolve the per-sched-task table. Node packages declare
    // their callback groups in metadata; the system's `[tasks.*]` +
    // `[[node_overrides]]` map them to RTOS tasks. No sched tasks/groups declared →
    // the single `default` sched task (today's single-task output, unchanged).
    let callback_groups = collect_callback_groups(&cfg, &bringup.system.components);
    // Issue 1285 follow-up — the sched task RTOS is read from the BOARD CATALOG, which
    // is loaded only when the target actually names a board. With no board
    // id (no `--target`/`--for-entry`, or an entry no image claims) nothing is
    // looked up, so those bakes need no SDK root.
    // The workspace's own packages can carry descriptors, exactly as for
    // `nros build`, so a workspace-declared board resolves here too.
    // Issue 1397 — resolve the image's PLATFORM once; `target_rtos` is a view
    // of it, and so is what the executor capacity check reads below. The block
    // id is the author's namespace and answers neither question.
    // GitHub #6852 -- the catalog is kept for the image's board knob rung.
    let (target_platform, board_catalog) = {
        let catalog = if crate::orchestration::sched_task_resolver::target_board_id(
            &bringup.system,
            target.as_deref(),
        )
        .is_some()
        {
            let root = crate::orchestration::nano_ros_root::resolve(
                args.nano_ros_path.clone(),
                &workspace,
            )
            .ok_or_else(|| {
                eyre::eyre!(
                    "codegen-system: {}",
                    crate::orchestration::nano_ros_root::not_found_help()
                )
            })?;
            let pkg_dirs: Vec<PathBuf> = cfg
                .component_packages
                .values()
                .filter_map(|p| p.manifest_path.parent().map(Path::to_path_buf))
                .collect();
            crate::orchestration::board_descriptor::BoardCatalog::load_with_packages(
                &root, &pkg_dirs,
            )
            .map_err(|e| eyre::eyre!("board catalog under {}: {e}", root.display()))?
        } else {
            crate::orchestration::board_descriptor::BoardCatalog::default()
        };
        (
            derive_target_platform(&bringup.system, target.as_deref(), &catalog)
                .map_err(|e| eyre::eyre!("codegen-system: {e}"))?,
            catalog,
        )
    };
    let target_rtos = target_platform.sched_task_rtos_key().to_string();
    // phase-304 W2 (RFC-0056) — resolve + VALIDATE the declared ROS edition
    // (typo guard: an unknown `[system].ros_edition` fails the bake loudly, not
    // a silent humble fallback). Recorded so the operator sees the axis the
    // image targets; the full lowering (message-gen `--ros-edition` + the
    // `ros-<edition>` cargo feature + `generated/<edition>/`) is W2b.
    let ros_edition = bringup.system.system.ros_edition()?;
    eprintln!(
        // RFC-0056.
        "codegen-system: ROS edition = {} (type-hash + keyexpr format)",
        ros_edition.as_str()
    );
    // RFC-0052 W1 — a SystemModel's execution layer replaces the authored
    // sched task tables before resolution (checked artifact wins; fail-loud on
    // bindings that name unknown components/groups/sched tasks). `bringup` is a
    // borrow into `cfg`; model mode clones the entry so the substitution
    // stays local to this bake.
    let bringup_owned;
    let mut model_monitors: Vec<crate::orchestration::model_ingest::MonitorRow> = Vec::new();
    let mut model_ages: Vec<crate::orchestration::model_ingest::AgeRow> = Vec::new();
    let mut model_hazards: Vec<crate::orchestration::model_ingest::HazardRow> = Vec::new();
    // phase-462 W4 -- each contract mode's variant of the two tables above.
    let mut model_modes: Vec<(
        Vec<crate::orchestration::model_ingest::MonitorRow>,
        Vec<crate::orchestration::model_ingest::AgeRow>,
    )> = Vec::new();
    let mut model_transports: Vec<crate::orchestration::plan::PlanTransport> = Vec::new();
    // phase-462 W4c -- each mode's switch budget, and the model it is checked
    // against once the sched task table (whose spin periods bound it) is resolved.
    let mut model_mode_switch: Vec<(u32, String)> = Vec::new();
    let mut switch_model: Option<ros_launch_manifest_model::SystemModel> = None;
    // phase-509 P8 -- the model whose client/server pairs are checked against
    // the sched task table once it is resolved.
    let mut call_model: Option<ros_launch_manifest_model::SystemModel> = None;
    // R-code.2 — convention discovery: with no explicit `--model`, a committed
    // `<bringup>/config/system_model.yaml` IS the model. Users (and every
    // vendor seam that shells this verb — the zephyr module, the pio
    // extra_script, the fixture builder) never spell the flag; explicit
    // `--model` stays as the override for out-of-tree/variant models.
    let discovered_model: Option<PathBuf> = match args.model.clone() {
        Some(explicit) => Some(explicit),
        None => match bringup.manifest_path.parent() {
            None => None,
            // phase-330 W4.0b — same search order as every other consumer.
            // phase-460 W1 (issue 1420) -- with the refusal marker checked on
            // every rung: after a refused resolve no rung holds a file, and
            // baking with NO model is exactly the silent path.
            Some(d) => match crate::model_gate::verify_search(d, "config/system_model.yaml") {
                Ok(Some(conv)) => {
                    eprintln!(
                        "codegen-system: using committed SystemModel {} (convention \
                         discovery; pass --model to override)",
                        conv.display()
                    );
                    Some(conv)
                }
                Ok(None) => None,
                Err(refusal) => return Err(eyre::eyre!("codegen-system: {refusal}")),
            },
        },
    };
    // Issue 0259 — realizer verdicts for this bake, carried into
    // `nros-plan.json` so `nros explain` can show them. Declared out here
    // because the derivation happens inside the model-ingest arm below while
    // the plan is written after it. Empty unless the schedule was DERIVED;
    // declared sched tasks realize nothing and produce no verdicts.
    let mut sched_warnings: Vec<crate::orchestration::plan::PlanSchedWarning> = Vec::new();
    let bringup = if let Some(model_path) = &discovered_model {
        // phase-460 W1 (issue 1420) -- verify at this door, for the explicit
        // `--model` road as well (discovery verified on its ladder above).
        crate::model_gate::verify(model_path, bringup.manifest_path.parent())
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
        // GitHub #7587 -- the levels record which model they come from.
        if let Some(l) = rt.levels.as_mut() {
            l.model_sha256 = Some(
                crate::codegen::entry::model_sha256(model_path)
                    .map_err(|e| eyre::eyre!("codegen-system: {e}"))?,
            );
        }
        // Issue 2700 -- read for the image this bake is, so the service
        // families its type tables count are that image's.
        let model = crate::orchestration::model_ingest::load_model(model_path, target.as_deref())?;
        // issue 2432 - whether this bake derives the schedule, which runs the
        // real-time driver; asked once, here and below.
        let declined =
            nros_orchestration_ir::entry_groups::declined(&model, &target_rtos, &callback_groups);
        // RFC-0151 D6 (GitHub #6326) -- the contract-level checks the entry
        // road and `nros::main!` make before anything is baked, made here by
        // the same driver call (phase-462 W5: this is the Zephyr road, and
        // they are properties of the model, not of the road). GitHub #6812 --
        // a release derived later is left to the driver when this bake runs
        // it: its fixed point bounds it, or the driver re-makes the refusal.
        let checked = nros_rt_driver::check_contract(
            &model,
            nros_orchestration_ir::callback_record::FixedPointFollows::when(declined.is_none()),
            &format!("model `{}`", model_path.display()),
        );
        let report = checked.report("codegen-system");
        for line in &report.lines {
            eprintln!("{line}");
        }
        if let Some(error) = report.error {
            eyre::bail!("{error}");
        }
        call_model = Some(model.model.clone());
        // GitHub #6791 -- the tick of the timing profile the image selects, so a
        // timer-produced rate's tolerance is the release the analysis charges.
        let tick_us = {
            let board = target
                .as_deref()
                .and_then(|t| bringup.system.image_for(t))
                .and_then(|img| img.board);
            crate::orchestration::image_facts::timing_profile(
                &bringup.system,
                target.as_deref(),
                board.as_deref(),
            )
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?
            .and_then(|t| t.tick_us)
        };
        // R1-N1 — contracted-publisher monitors ride the bake.
        model_monitors =
            crate::orchestration::model_ingest::monitor_rows_with_tick(&model, tick_us)?;
        // W3b.5 — subscriber age contracts ride alongside.
        model_ages = crate::orchestration::model_ingest::age_rows(&model)?;
        // GitHub #7556 -- this bake installs no companion table, and needs
        // none: the entry it feeds installs one from the same model (a Rust
        // `nros::main!` entry, or a C/C++ `codegen entry`). The rows are still
        // checked here, so a carrier the image cannot use or an `e2e:
        // required` subscriber on an unprotected topic stops this bake as it
        // stops those entries. A vendor stub (`--ahead-of-vendor`) is an entry
        // of its own that installs none, so it is refused instead.
        if args.ahead_of_vendor.is_some() {
            nros_orchestration_ir::e2e_companion::refuse_unwired(
                &model,
                "--ahead-of-vendor entry stub",
            )
        } else {
            nros_orchestration_ir::e2e_companion::companion_rows(&model, |n| {
                nros_orchestration_ir::overlay::placed_here(&model, n)
            })
            .map(drop)
        }
        .map_err(|e| eyre::eyre!("codegen-system: model `{}`: {e}", model_path.display()))?;
        // GitHub #7582 -- likewise a requested deadline the executor keeps:
        // the entry this bake feeds installs the table, a vendor stub would
        // not, and the analysis would charge a deadline that never runs.
        if args.ahead_of_vendor.is_some()
            && let Some(r) = nros_orchestration_ir::qos_deadline::runtime_rows(&model, |n| {
                nros_orchestration_ir::overlay::placed_here(&model, n)
            })
            .first()
        {
            eyre::bail!(
                "codegen-system: model `{}`: the --ahead-of-vendor entry stub keeps no \
                 requested deadline, and the contract releases a reaction on the deadline of \
                 {}'s subscription to {}; detect it another way (`max_outage`)",
                model_path.display(),
                r.node_fqn,
                r.topic
            );
        }
        // phase-462 W3b -- the hazards this image observes, as rows of the two
        // tables above.
        model_hazards =
            crate::orchestration::model_ingest::hazard_rows(&model, &model_monitors, &model_ages);
        // phase-462 W4 -- a mode is a variant of those tables, refused when it
        // would change which endpoints they watch.
        model_modes = nros_orchestration_ir::mode_variants::all_variants_with_tick(&model, tick_us)
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?
            .into_iter()
            .map(|(v, rows, ages)| {
                for n in &v.not_lowered {
                    eprintln!("codegen-system: mode `{}`: not lowered: {n}", v.name);
                }
                (rows, ages)
            })
            .collect();
        // phase-462 W4c -- a mode's derived sched task deadlines are NOT baked on this
        // road: `system_monitors.rs` is installed by whichever entry includes
        // it, on sched contexts that entry creates, so no context id is known
        // here. Say so per moved sched task rather than drop it.
        if !model_modes.is_empty() {
            let moved = nros_orchestration_ir::mode_variants::mode_sched_task_deadlines(
                &model,
                &target_rtos,
                &callback_groups,
            )
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
            for t in &moved.sched_tasks {
                eprintln!(
                    "codegen-system: a mode moves sched task `{t}`'s deadline; not lowered on this \
                     road (the entry that includes system_monitors.rs owns its sched contexts)"
                );
            }
            for n in &moved.not_lowered {
                eprintln!("codegen-system: {n}");
            }
            model_mode_switch = nros_orchestration_ir::mode_variants::mode_switch_rows(&model);
            switch_model = Some(model.model.clone());
        }
        // R1-N3 — transports ride the bake plan.
        model_transports = crate::orchestration::model_ingest::plan_transports(&model)?;
        // Issue 0257 — refuse a bake whose modelled entity count cannot fit the
        // executor callback table the image compiles with, instead of shipping
        // an image that boots and dies on `create_* (code=-6 Full)`. Same count
        // + derivation the `nros::main!` bake uses (shared in
        // nros-orchestration-ir), so the two never disagree.
        // phase-307 W4 — where the workspace carries source-metadata sidecars
        // (produced by `nros sync`, W2), the count is EXACT: the recorder sees
        // the timers the model has no entity for. Per-node `max(model,
        // recorded)`, so a workspace with no sidecars keeps the pre-307 bound
        // and no existing build regresses.
        let census_slots = crate::cmd::entity_census::census_callback_slots(model_path, &workspace);
        if let Some(n) = census_slots {
            eprintln!(
                // phase-463 W6.
                "codegen-system: callback count from the census of this model: {n} slot(s) \
                 (the model/sidecar max is not consulted)"
            );
        }
        let metadata_slots = crate::orchestration::model_ingest::metadata_slot_counts(
            // GitHub #7683 -- every launch variant of a split component.
            &crate::orchestration::model_ingest::load_workspace_metadata(&workspace)?,
        );
        crate::orchestration::model_ingest::check_executor_capacity(
            &model,
            target_platform,
            crate::orchestration::model_ingest::declared_max_callbacks(&bringup.manifest_path),
            &metadata_slots,
            // phase-463 W6 -- the census of this model, when one is current,
            // is the exact count and retires the max above for this bake.
            census_slots,
        )?;
        // Issue 0284 — size (or gate) the CycloneDDS type registry from the same
        // model. Auto-manages `NROS_CYCLONEDDS_MAX_TYPES` in the workspace
        // `.cargo/config.toml [env]`: emits a derived power-of-two when the
        // distinct-type count exceeds the build default (so the image can't
        // RegistryFull at runtime), removes a now-stale managed line when the
        // model shrinks back under the default, and fails loud (inside `resolve`)
        // when a user pinned the env too small.
        let max_types = crate::orchestration::model_ingest::resolve_cyclonedds_max_types(&model)?;
        if crate::orchestration::model_ingest::manage_cyclonedds_max_types(&workspace, max_types)?
            && let Some(n) = max_types
        {
            eprintln!(
                // issue 0284.
                "codegen-system: sized NROS_CYCLONEDDS_MAX_TYPES = {n} \
                 (derived from the SystemModel)"
            );
        }
        // phase-454 W6.c — the SAME count sizes the C++ `descriptors.cpp` table,
        // which was hand-authored at 256 and drops registrations SILENTLY past
        // it. Emitted beside its sibling, from one count, so the two tables
        // cannot be sized from different readings of the model.
        let max_desc_types =
            crate::orchestration::model_ingest::resolve_cyclonedds_max_descriptor_types(&model)?;
        if crate::orchestration::model_ingest::manage_cyclonedds_max_descriptor_types(
            &workspace,
            max_desc_types,
        )? && let Some(n) = max_desc_types
        {
            eprintln!(
                // phase-454 W6.c.
                "codegen-system: sized NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES = {n} \
                 (derived from the SystemModel)"
            );
        }
        let mut owned = bringup.clone();
        crate::orchestration::model_ingest::apply_model_execution(
            &mut owned.system,
            &model,
            &target_rtos,
            &callback_groups,
        )?;
        eprintln!(
            "codegen-system: execution layer from SystemModel {} ({} sched task(s), {} binding(s))",
            model_path.display(),
            model.execution.tasks.len(),
            model.execution.bindings.len(),
        );
        // phase-296 W5.5 follow-up — an UNAUTHORED placement is derived from
        // the contract layer via the RFC-0052 realizer.
        //
        // issue 1426 — this asked `model.execution.tasks.is_empty()`, which is
        // a question about the TABLE where the rule is about a FACT: one
        // component binding to one authored `[tasks.ctrl.zephyr]` disabled the
        // derivation for every OTHER node in the image, leaving each on the
        // synthesised default sched task with its rate contract unread. Authored
        // still wins, per fact, and says so — the precedence is stated once, on
        // `placement_is_unauthored`, and all three sites that used to spell it
        // themselves now ask it.
        //
        // issue 2432 - and a bake that declines says why, in the line every
        // road prints (`entry_groups::declined` asks `placement_is_unauthored`).
        let lint_opts = nros_rt_driver::Options {
            lints: nros_rt_driver::lint_table(&bringup.system.lints, "system.toml")
                .map_err(|e| eyre::eyre!("codegen-system: {e}"))?,
            ..rt.options.clone()
        };
        // GitHub #7058 -- a bake with no callback group says when its contract
        // states timing that nothing then analyses.
        if let Some(why @ nros_orchestration_ir::entry_groups::Declined::NoCallbackGroups) =
            &declined
        {
            eprintln!("codegen-system: {why}");
            let no_facts = nros_orchestration_ir::image_facts::ImageFacts::default();
            let d = nros_rt_driver::declined(
                "codegen-system",
                &nros_rt_driver::Inputs {
                    model: &model,
                    callback_groups: &callback_groups,
                    facts: &no_facts,
                },
                &nros_rt_driver::Target {
                    rtos: &target_rtos,
                    priority_plan: None,
                },
                why,
                &lint_opts,
            );
            d.report.print().map_err(|e| eyre::eyre!(e))?;
        }
        if !matches!(
            declined,
            Some(nros_orchestration_ir::entry_groups::Declined::NoCallbackGroups)
        ) {
            // phase-495 W2 (rlm design issue 0052) - a node path the model
            // carries no `trigger` for is Unclassified in the shared
            // derivation: it is never guessed to be a timer, so it ranks
            // nothing and silently leaves the schedule. Say it once, by name,
            // beside the degradations the realizer records. The usual cause is
            // a `build/nros/models/` tree resolved by a play_launch older than
            // the pinned one, where the field did not exist yet; on such a
            // model this names every path.
            for path in nros_orchestration_ir::mapper_input::paths_without_trigger(&model) {
                eprintln!(
                    "codegen-system: derived-schedule note - path '{path}' carries no \
                     trigger in the model; it is unclassified and ranks nothing \
                     (re-run `nros configure` if the model predates the pinned resolver)"
                );
            }
            let image_plan = crate::orchestration::image_priority_plan::plan_for_image(
                &target_rtos,
                args.dotconfig.as_deref(),
                "codegen-system",
            )?;
            // #6319 -- the image's RMW, as this bake resolves it, and what its
            // backend states about its dispatch.
            // #6305 -- and the tick of the timing profile the image selects.
            let board = target
                .as_deref()
                .and_then(|t| bringup.system.image_for(t))
                .and_then(|img| img.board);
            let timing = crate::orchestration::image_facts::timing_profile(
                &bringup.system,
                target.as_deref(),
                board.as_deref(),
            )
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
            // GitHub #6763 -- and the WCET profile it selects, held to its
            // platform: each callback's C and suspension.
            let wcet = crate::orchestration::image_facts::wcet_profile(
                &bringup.system,
                target.as_deref(),
                Some(target_platform.kebab()),
            )
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
            let mut facts = crate::orchestration::image_facts::image_facts(
                &rmws,
                Some(
                    &bringup
                        .system
                        .resolved_rmw(target.as_deref(), args.rmw.as_deref()),
                ),
                timing,
                wcet,
                // #6308 -- the image's networks and their clock facts.
                bringup
                    .manifest_path
                    .parent()
                    .map(|dir| {
                        crate::orchestration::image_facts::image_clocks(
                            &bringup.system,
                            dir,
                            target.as_deref(),
                        )
                    })
                    .unwrap_or_default(),
                // #6309 -- the image's stated lifecycle activation.
                crate::orchestration::image_facts::lifecycle_activation_us(
                    &bringup.system,
                    target.as_deref(),
                ),
            )?;
            // GitHub #7582 -- the entry this system generates installs the
            // contract's requested-deadline table, so `image_facts` states
            // how its executor detects a missed deadline (see `codegen entry`).
            // GitHub #6713 -- this bake generates the entry, so what each
            // node's executor runs is what its component's code set, which
            // the workspace's fresh probe sidecars state.
            // GitHub #7683 -- this image's own launch variants.
            facts.executors = crate::orchestration::image_facts::executor_facts_for(
                &workspace,
                crate::orchestration::metadata_refresh::probe_nano_ros_root(
                    &workspace,
                    args.nano_ros_path.clone(),
                )
                .as_deref(),
                Some(&model.model),
            );
            // GitHub #6852 -- who reads the sessions: the backend's rx rows
            // over the image's platform and knobs; unknown when they cannot
            // be read (the boot worker's drain).
            // GitHub #6597 -- the hops a sample takes into this image: the
            // backend's profile over the image's platform and knobs.
            facts.transport = bringup.manifest_path.parent().and_then(|dir| {
                crate::orchestration::image_facts::transport_on(
                    &rmws,
                    &bringup.system,
                    target.as_deref(),
                    Some(
                        &bringup
                            .system
                            .resolved_rmw(target.as_deref(), args.rmw.as_deref()),
                    ),
                    target_platform.kebab(),
                    dir,
                    crate::orchestration::nano_ros_root::resolve(
                        args.nano_ros_path.clone(),
                        &workspace,
                    )
                    .as_deref(),
                    &board_catalog,
                )
            });
            // GitHub #6820 -- an image built for measurement is refused.
            facts.measure_whole_tail = bringup.manifest_path.parent().is_some_and(|dir| {
                crate::orchestration::image_facts::measure_whole_tail_on(
                    &bringup.system,
                    target.as_deref(),
                    dir,
                    crate::orchestration::nano_ros_root::resolve(
                        args.nano_ros_path.clone(),
                        &workspace,
                    )
                    .as_deref(),
                    &board_catalog,
                )
            });
            rt.measure_whole_tail = facts.measure_whole_tail;
            // GitHub #7802 -- the executor capacity the image states.
            facts.executor_capacity = bringup.manifest_path.parent().and_then(|dir| {
                crate::orchestration::image_facts::executor_capacity_on(
                    &bringup.system,
                    target.as_deref(),
                    dir,
                    crate::orchestration::nano_ros_root::resolve(
                        args.nano_ros_path.clone(),
                        &workspace,
                    )
                    .as_deref(),
                    &board_catalog,
                )
            });
            rt.executor_capacity = facts.executor_capacity;
            // GitHub #6307 -- the board's core count.
            facts.board_cores = crate::orchestration::image_facts::board_cores_on(
                &bringup.system,
                target.as_deref(),
                &board_catalog,
            );
            facts.session_drive = bringup.manifest_path.parent().and_then(|dir| {
                crate::orchestration::image_facts::session_drive_on(
                    &rmws,
                    &bringup.system,
                    target.as_deref(),
                    Some(
                        &bringup
                            .system
                            .resolved_rmw(target.as_deref(), args.rmw.as_deref()),
                    ),
                    target_platform.kebab(),
                    dir,
                    crate::orchestration::nano_ros_root::resolve(
                        args.nano_ros_path.clone(),
                        &workspace,
                    )
                    .as_deref(),
                    &board_catalog,
                )
            });
            // GitHub #7058 -- every sched task authored: the authored levels are
            // analysed as written, and nothing is applied.
            if let Some(why) = &declined {
                eprintln!("codegen-system: {why}");
                let d = nros_rt_driver::declined(
                    "codegen-system",
                    &nros_rt_driver::Inputs {
                        model: &model,
                        callback_groups: &callback_groups,
                        facts: &facts,
                    },
                    &nros_rt_driver::Target {
                        rtos: &target_rtos,
                        priority_plan: image_plan.as_ref(),
                    },
                    why,
                    &lint_opts,
                );
                if let Some(c) = &d.analysed {
                    rt.write(c)
                        .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
                }
                d.report.print().map_err(|e| eyre::eyre!(e))?;
            } else {
                let (derived, warnings) =
                    crate::orchestration::model_ingest::derive_execution_in_plan(
                        &mut owned.system,
                        &model,
                        &target_rtos,
                        &callback_groups,
                        image_plan.as_ref(),
                        &facts,
                        &rt,
                    )?;
                // Issue 0259 — the realizer's verdicts belong in the artifact, not
                // only in this bake's scrollback.
                sched_warnings = warnings;
                if derived > 0 {
                    eprintln!(
                        // The RFC-0052 realizer.
                        "codegen-system: derived {derived} scheduling sched task(s) from model \
                     contracts (every one of them a placement no \
                     `[tasks.*.{target_rtos}]` authored)"
                    );
                } else {
                    // Issue 1371 — the zero case is the one a reader needs: the
                    // per-node notes above say which, this says what it adds up to.
                    let groupless = sched_warnings
                        .iter()
                        .filter(|w| w.dim == crate::orchestration::model_ingest::GROUPLESS_DIM)
                        .count();
                    if groupless > 0 {
                        eprintln!(
                            "codegen-system: derived 0 scheduling sched tasks: {groupless} \
                         contracted node(s) declare no callback groups, so every callback \
                         runs on the default sched task"
                        );
                    }
                }
            }
        }
        bringup_owned = owned;
        &bringup_owned
    } else {
        // R-code.1 — a bringup that DECLARES system semantics (system.toml
        // present) must resolve them into a SystemModel; the direct
        // system.toml bake is removed. A config-less bringup (M-F.3
        // self-pkg, or a bare pkg with neither file) still takes the
        // default bake — there is nothing legacy about baking defaults.
        let toml_path = bringup
            .manifest_path
            .parent()
            .map(|d| d.join("system.toml"))
            .filter(|p| p.exists());
        if let Some(toml) = toml_path {
            // phase-336 W7 — see the note in `plan.rs`: the model is a build
            // artifact, so pointing users at a committed path told them to
            // create what `check-no-tracked-models` rejects.
            eyre::bail!(
                // See phase-330 W4.
                "codegen-system: `{}` declares system semantics but no \
                 SystemModel was found. It is a BUILD ARTIFACT, \
                 so generate it rather than committing one:\n  nros configure \
                 # writes <ws>/build/nros/models/<bringup>/\n(`--model <path>` \
                 overrides.)",
                toml.display(),
            );
        }
        bringup
    };
    let sched_task_table =
        resolve_system_sched_tasks(&bringup.system, &callback_groups, &target_rtos)
            .map_err(|e| eyre::eyre!("sched task resolution: {e}"))?;
    // RFC-0052 W2 — bake-time reject for knobs the selected target can't honor.
    nros_orchestration_ir::validate_sched_task_platform_applicability(
        &sched_task_table,
        &target_rtos,
    )
    .map_err(|e| eyre::eyre!(e))?;
    // GitHub #7058 -- a priority the board's kernel does not have.
    for warning in nros_orchestration_ir::check_sched_task_priorities(
        &sched_task_table,
        &target_rtos,
        crate::orchestration::image_facts::board_priorities_on(
            &bringup.system,
            target.as_deref(),
            &board_catalog,
        ),
    )
    .map_err(|e| eyre::eyre!("codegen-system: {e}"))?
    {
        eprintln!("codegen-system: warning: {warning}");
    }
    // phase-509 P8 (RFC-0108 D8.3) -- a blocking call whose server cannot
    // preempt the client, the same refusal the entry road and `nros::main!`
    // make. Until P9 a level is a sched task.
    if let Some(model) = &call_model {
        let levels = nros_orchestration_ir::blocking_calls::ImageLevels::from_sched_tasks(
            &sched_task_table,
            nros_orchestration_ir::rtos_realizer::sched_caps_for(&target_rtos).low_number_is_high,
            bringup.system.components.iter().map(|c| c.name.as_str()),
        );
        // GitHub #6326 -- the driver codes and levels them (RFC-0151 D6),
        // under the same `[lints]` table as the derivation's.
        let call_opts = nros_rt_driver::Options {
            lints: nros_rt_driver::lint_table(&bringup.system.lints, "system.toml")
                .map_err(|e| eyre::eyre!("codegen-system: {e}"))?,
            ..rt.options.clone()
        };
        nros_rt_driver::check_calls(model, &levels, &call_opts)
            .report("codegen-system")
            .print()
            .map_err(|e| eyre::eyre!(e))?;
        // Issue 2174 -- a server's `stale_after` on a backend that states it
        // carries no request source timestamp.
        let members: Vec<&str> = bringup
            .system
            .components
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        let rmw = bringup
            .system
            .resolved_rmw(target.as_deref(), args.rmw.as_deref());
        for w in crate::orchestration::service_facts::stale_after_warnings(
            &rmws,
            model,
            Some(&members),
            Some(&rmw),
        ) {
            eprintln!("codegen-system: warning: {w}");
        }
    }
    // phase-462 W4c -- a mode's switch must fit its reaction budget at the
    // slowest sched task's spin (the same refusal `nros::main!` and the entry road
    // make).
    if let Some(model) = &switch_model {
        let periods: Vec<(String, u64)> = sched_task_table
            .sched_tasks
            .iter()
            .map(|t| {
                (
                    t.name.clone(),
                    t.spin_period_us.or(t.period_us).unwrap_or(0),
                )
            })
            .collect();
        for n in nros_orchestration_ir::mode_variants::check_switch_latency(model, &periods)
            .map_err(|e| eyre::eyre!("codegen-system: {e}"))?
        {
            eprintln!("codegen-system: {n}");
        }
    }

    // Phase 212.L.6 — resolve the launch input. For a Path A bringup
    // pkg (no Cargo.toml, no CMakeLists.txt) we surface the resolver's
    // hard error unchanged; for synthesisable pkgs the synth XML is
    // dropped after the plan is recorded (codegen-system does not feed
    // the XML to the launch parser today — the bake reads system.toml
    // directly — but resolving now keeps the policy uniform across
    // verbs and rejects nonsense input early).
    //
    // The resolved file path (real or synth temp) is recorded into
    // `nros-plan.json::launch_file` so `nros check` / `nros explain` can
    // see what was used.

    // R-code — with a model in play the model IS the provenance; the
    // launch-file resolution survives only for the configless self-pkg
    // shape (whose synth records nothing anyway).
    // R-code.1 — provenance is the discovered model (None for the
    // configless self-pkg default bake; the launch-file resolution died
    // with launch_synth's resolver).
    let resolved_launch: Option<String> = discovered_model
        .as_ref()
        .map(|m| m.to_string_lossy().into_owned());

    emit_bake_tree(
        &rmws,
        &bake_dir,
        sched_warnings,
        bringup,
        &component_kinds,
        target.as_deref(),
        args.rmw.as_deref(),
        resolved_launch.as_deref(),
        &sched_task_table,
        model_monitors,
        model_ages,
        model_hazards,
        model_modes,
        &model_mode_switch,
        model_transports,
    )?;

    rt.clear_unwritten()
        .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;

    if let Some(mode) = args.ahead_of_vendor {
        emit_ahead_of_vendor(&out_dir, bringup, mode)?;
        // Phase 212.E.3 — also drop a `vendor_hint.json` skeleton inside
        // the bake tree describing the hookless-vendor intent. Downstream
        // PIO `extra_script.py` (H.6) + the PX4 board overlay generator
        // (H.7) read this to know which vendor-specific augment to apply
        // — keeps the contract uniform across kinds even though the rich
        // per-vendor artifacts (library.json / module dirs) live under
        // `<out>/`.
        write_if_changed(
            &bake_dir.join("vendor_hint.json"),
            &render_vendor_hint(bringup, mode),
        )?;
        // Issue 0247 — the vendor artifacts are deliberate SKELETONS (H.6/H.7
        // finish them); without a loud notice they read as complete output.
        // Name exactly what is missing and the manual step the operator owns.
        match mode {
            AheadOfVendor::Pio => eprintln!(
                "nros dev codegen system: WARNING — PlatformIO output is a SKELETON \
                 (H.6 pending): library.json carries no transport/framework \
                 selection and no extra_script.py is emitted. Manual PIO \
                 project wiring is required before this bake is usable."
            ),
            AheadOfVendor::Px4 => eprintln!(
                "nros dev codegen system: WARNING — PX4 output is a SKELETON (H.7 \
                 pending): module dirs are emitted but NO board overlay is \
                 generated. Enable each module by hand in your .px4board file \
                 (CONFIG_MODULES_NROS_<NAME>=y) before building the firmware."
            ),
        }
    }

    eprintln!(
        "nros dev codegen system: wrote bake tree at {}",
        bake_dir.display()
    );
    Ok(())
}

/// Whether a component's host package is a Rust workspace member or
/// something else (C/C++ cmake pkg, unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComponentLang {
    Rust,
    Other,
}

/// Resolve `--bringup` (name or path) → a `BringupPackageEntry`. Falls back
/// to the workspace's `default_system` pointer when no explicit hint given.
///
/// Path-style hints accept directory basenames that don't exactly match a
/// registered bringup-pkg cargo name — common when an example dir is named
/// `action-client` but its host pkg is `nros_zephyr_action_client`. The
/// resolver tries (in order):
///
/// 1. `<basename>` as-is.
/// 2. `<basename>` with hyphens → underscores (cargo-pkg-name style).
/// 3. `nros_<platform>_<basename-snake>` when the dir lives under
///    `examples/<platform>/<lang>/<basename>` (Phase 118 collapsed shape).
/// 4. Match by directory identity: any registered bringup pkg whose
///    `manifest_path.parent()` resolves to the same absolute dir as the
///    hint. This handles arbitrary naming without convention assumptions
///    (self-bringup pkgs especially — their `manifest_path` is the pkg's
///    Cargo.toml, so the parent IS the example dir).
///
/// Phase 220.I — landed to unblock `just zephyr build-fixtures` cyclonedds
/// variants under the Phase 118 collapsed `examples/<plat>/<lang>/<ex>/`
/// shape.
fn resolve_bringup<'a>(cfg: &'a NrosConfig, hint: Option<&str>) -> Result<&'a BringupPackageEntry> {
    let name = match hint {
        Some(h) => {
            // Treat as path first: if it points at an existing dir, try a
            // set of alias candidates derived from the path before giving up.
            let as_path = PathBuf::from(h);
            if as_path.is_dir() {
                match resolve_bringup_by_path(cfg, &as_path) {
                    Some((matched, kind)) => {
                        if std::env::var_os("NROS_DEBUG_BRINGUP_RESOLVER").is_some() {
                            eprintln!(
                                "nros dev codegen system: bringup path {h:?} → \
                                 matched `{matched}` via {kind}"
                            );
                        }
                        matched
                    }
                    None => {
                        let tried = bringup_alias_candidates(&as_path);
                        bail!(
                            "directory {h:?} does not match any bringup package \
                             in workspace; tried aliases {tried:?}; \
                             known bringup pkgs: {:?}",
                            cfg.bringup_packages.keys().collect::<Vec<_>>()
                        );
                    }
                }
            } else {
                h.to_string()
            }
        }
        None => cfg
            .workspace_metadata
            .default_system
            .clone()
            .ok_or_else(|| {
                eyre::eyre!(
                    "no --bringup hint and `[workspace.metadata.nros].default_system` \
                     is unset; supply `--bringup <name>`"
                )
            })?,
    };

    cfg.bringup_packages.get(&name).ok_or_else(|| {
        eyre::eyre!(
            "no bringup package `{name}` in workspace; known: {:?}",
            cfg.bringup_packages.keys().collect::<Vec<_>>()
        )
    })
}

/// Phase 220.I — derive bringup-pkg alias candidates from a directory path
/// (in lookup-priority order). Pure naming-convention helpers; the dir-
/// identity match (step 4 of `resolve_bringup`) lives in the caller because
/// it needs to compare against actual entries.
fn bringup_alias_candidates(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(base) = path.file_name().and_then(|s| s.to_str()) else {
        return out;
    };
    // 1. Exact basename.
    out.push(base.to_string());
    // 2. Hyphens → underscores.
    let snake = base.replace('-', "_");
    if snake != base {
        out.push(snake.clone());
    }
    // 3. `nros_<plat>_<basename-snake>` when path is under
    //    `examples/<plat>/<lang>/<basename>`. We walk ancestors looking
    //    for the `examples` segment + the two segments immediately after.
    if let Some(plat) = extract_examples_platform(path) {
        let candidate = format!("nros_{plat}_{snake}");
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

/// Walk path ancestors; when an ancestor's last component is `examples`,
/// the NEXT child component (working back toward `path`) is the platform.
/// Returns e.g. `"zephyr"` for `examples/zephyr/rust/action-client`.
fn extract_examples_platform(path: &Path) -> Option<String> {
    let comps: Vec<&str> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for (i, c) in comps.iter().enumerate() {
        if *c == "examples" && i + 1 < comps.len() {
            return Some(comps[i + 1].to_string());
        }
    }
    None
}

/// Phase 220.I — resolve a directory path to a bringup-pkg name using all
/// four strategies (alias candidates + dir-identity). Returns the matched
/// pkg name + a short tag describing which strategy matched (for the
/// debug log line).
fn resolve_bringup_by_path(cfg: &NrosConfig, dir: &Path) -> Option<(String, &'static str)> {
    // Steps 1–3: alias-name lookup.
    let aliases = bringup_alias_candidates(dir);
    for alias in &aliases {
        if cfg.bringup_packages.contains_key(alias) {
            return Some((alias.clone(), "alias"));
        }
    }
    // Step 4: dir-identity match. Canonicalize when possible (handles
    // symlinks + `..` segments); fall back to a logical compare.
    let want = std::fs::canonicalize(dir).ok();
    for (name, entry) in &cfg.bringup_packages {
        let Some(pkg_dir) = entry.manifest_path.parent() else {
            continue;
        };
        if let (Some(a), Ok(b)) = (want.as_ref(), std::fs::canonicalize(pkg_dir)) {
            if a == &b {
                return Some((name.clone(), "dir-identity"));
            }
        } else if pkg_dir == dir {
            return Some((name.clone(), "dir-identity"));
        }
    }
    None
}

/// For each component, decide whether its host package is a Rust workspace
/// member (so we should include it in the emitted Cargo.toml stub).
fn classify_components(
    cfg: &NrosConfig,
    components: &[SystemComponentEntry],
) -> Vec<(String, ComponentLang)> {
    components
        .iter()
        .map(|c| {
            let kind = if cfg.component_packages.contains_key(&c.pkg) {
                ComponentLang::Rust
            } else {
                ComponentLang::Other
            };
            (c.pkg.clone(), kind)
        })
        .collect()
}

/// Emit the standard `nros-system/` bake tree.
// Each argument is a distinct bake input; grouping them into a struct would
// only move the coupling, not remove it (issue 0379 lint cleanup, no refactor).
#[allow(clippy::too_many_arguments)]
fn emit_bake_tree(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    bake_dir: &Path,
    // Issue 0259 — realizer verdicts for this bake, written into the plan.
    sched_warnings: Vec<crate::orchestration::plan::PlanSchedWarning>,
    bringup: &BringupPackageEntry,
    component_kinds: &[(String, ComponentLang)],
    target: Option<&str>,
    cli_rmw: Option<&str>,
    resolved_launch: Option<&str>,
    sched_task_table: &ResolvedSchedTaskTable,
    monitors: Vec<crate::orchestration::model_ingest::MonitorRow>,
    ages: Vec<crate::orchestration::model_ingest::AgeRow>,
    hazards: Vec<crate::orchestration::model_ingest::HazardRow>,
    modes: Vec<(
        Vec<crate::orchestration::model_ingest::MonitorRow>,
        Vec<crate::orchestration::model_ingest::AgeRow>,
    )>,
    mode_switch: &[(u32, String)],
    transports: Vec<crate::orchestration::plan::PlanTransport>,
) -> Result<()> {
    fs::create_dir_all(bake_dir)
        .wrap_err_with(|| format!("create bake dir {}", bake_dir.display()))?;

    // Issue 2700 -- the capability axes of the image this bake is: its own
    // `features` and `node_interfaces` over the system's, the list its model
    // (and so its sizing) is read for.
    let image_sys = bringup.system.with_image_features(target);
    write_if_changed(
        &bake_dir.join("system_config.h"),
        &render_system_config_h(&image_sys, target, cli_rmw, rmws)?,
    )?;
    // Phase 261 W5 — the CMake twin of `system_config.h`: declares this system's
    // capability axes as `NROS_FEATURES`, which `nros_lower_system_features`
    // (root CMakeLists) lowers to the C/C++ build knobs. A C/C++ bringup `include()`s
    // it BEFORE `add_subdirectory(<nano-ros>)` so a declared `[safety]` reaches the
    // build (the option `nros-cpp` reads), not just the `#define` in source.
    write_if_changed(
        &bake_dir.join("system_config.cmake"),
        &render_system_config_cmake(&image_sys),
    )?;
    // Phase 258 (Track 2, follow-up): the `system_main.c` C-baker emit (extern
    // `nros_component_<name>_register()` decls + a ~~`nros_system_main()`~~ that
    // called them) is retired — the NULL-context ThreadX baker that compiled it
    // was dropped in Phase 246, and the `_register` symbols are gone post-257.
    // Adapters route through the typed `_install` carrier + `nros::main!`.

    let rust_pkgs: BTreeSet<&str> = component_kinds
        .iter()
        .filter(|(_, k)| *k == ComponentLang::Rust)
        .map(|(p, _)| p.as_str())
        .collect();
    if !rust_pkgs.is_empty() {
        write_if_changed(
            &bake_dir.join("Cargo.toml"),
            &render_cargo_workspace_stub(&rust_pkgs),
        )?;
    } else {
        // Idempotency: a previous run with Rust components may have left a
        // stale Cargo.toml; remove it so the directory matches the current
        // input.
        let stale = bake_dir.join("Cargo.toml");
        if stale.exists() {
            let _ = fs::remove_file(stale);
        }
    }

    // R1-N1 — baked monitor table (model mode; empty rows write nothing,
    // keeping legacy bakes byte-identical).
    if !monitors.is_empty() || !ages.is_empty() {
        write_if_changed(
            &bake_dir.join("system_monitors.rs"),
            &(crate::orchestration::model_ingest::render_monitor_rs_full(
                &monitors,
                &ages,
                &hazards,
                nros_orchestration_ir::contract_monitors::RenderPaths::NROS_NODE,
            ) + &nros_orchestration_ir::mode_variants::render_mode_tables_rs(
                &modes
                    .iter()
                    .map(|(r, a)| (r.as_slice(), a.as_slice()))
                    .collect::<Vec<_>>(),
                &nros_orchestration_ir::mode_variants::ModeExtras {
                    deadlines: Vec::new(),
                    switch: mode_switch.to_vec(),
                },
                nros_orchestration_ir::contract_monitors::RenderPaths::NROS_NODE,
            )),
        )?;
    }

    write_if_changed(
        &bake_dir.join("nros-plan.json"),
        &render_plan_json(
            bringup,
            sched_warnings,
            component_kinds,
            target,
            resolved_launch,
            sched_task_table,
            monitors,
            ages,
            transports,
        )?,
    )?;

    Ok(())
}

/// Write `contents` to `path` only if the on-disk bytes differ (preserves
/// mtimes, satisfies the idempotency contract).
fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    if let Ok(existing) = fs::read_to_string(path)
        && existing == contents
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .wrap_err_with(|| format!("create parent {}", parent.display()))?;
    }
    let mut f = fs::File::create(path).wrap_err_with(|| format!("create {}", path.display()))?;
    f.write_all(contents.as_bytes())
        .wrap_err_with(|| format!("write {}", path.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Renderers
// ---------------------------------------------------------------------------

fn render_system_config_h(
    sys: &SystemToml,
    target: Option<&str>,
    cli_rmw: Option<&str>,
    rmws: &crate::orchestration::rmw_index::RmwIndex,
) -> Result<String> {
    let mut out = String::new();
    out.push_str("/* Auto-generated by `nros dev codegen system` — do not edit. */\n");
    out.push('\n');
    out.push_str("#ifndef NROS_SYSTEM_CONFIG_H\n");
    out.push_str("#define NROS_SYSTEM_CONFIG_H\n");
    out.push('\n');
    out.push_str(&format!(
        "#define NROS_SYSTEM_NAME \"{}\"\n",
        c_escape(&sys.system.name)
    ));
    // Phase 256 Wave 8 — domain/locator resolve through the SSoT precedence too
    // (the image's bound `[host.*]` `domain_id`/`locator` override `[system]`), so the C
    // define matches the build for a given `--target`.
    out.push_str(&format!(
        "#define NROS_SYSTEM_DOMAIN_ID {}u\n",
        sys.resolved_domain_id(target)
    ));
    // Phase 255 — RMW resolves through the SSoT precedence ladder
    // (`[image.<target>].rmw` → `[system].rmw` → `zenoh`), the SAME
    // `resolved_rmw` the Rust planner uses, so the C define matches the build
    // for a given `--target`. `--rmw` (Wave 4) plumbs in as the top rung.
    let rmw = sys.resolved_rmw(target, cli_rmw);
    out.push_str(&format!("#define NROS_SYSTEM_RMW \"{}\"\n", c_escape(&rmw)));
    // Token form (`NROS_SYSTEM_RMW_<TOKEN>`) is the form vendor adapters key
    // off (#ifdef tests against a known set, matching the per-RMW Kconfig
    // overlays). The token is the provider's, resolved through the scan
    // (RFC-0071 D14). A `--target`/`--rmw` name nothing provides is refused
    // here rather than spelled from the name: a guessed token is a define no
    // backend's sources test for.
    let rmw_token = rmws
        .resolve(&rmw)
        .map(|r| r.c_define_token.clone())
        .map_err(|e| eyre::eyre!("system_config.h: {e}"))?;
    out.push_str(&format!("#define NROS_SYSTEM_RMW_{rmw_token}\n"));
    // phase-304 W2b (RFC-0056) — the ROS edition axis, informational for app
    // source (#ifdef the type-hash/keyexpr profile). Emitted ONLY for a
    // non-default edition so a `humble` (or absent) bake stays byte-identical to
    // pre-W2b. The edition is validated at bake, so unwrap → humble.
    let ros_edition = sys.system.ros_edition().unwrap_or_default();
    if ros_edition != rosidl_codegen::RosEdition::Humble {
        out.push_str(&format!(
            "#define NROS_SYSTEM_ROS_EDITION \"{}\"\n",
            ros_edition.as_str()
        ));
        out.push_str(&format!(
            "#define NROS_SYSTEM_ROS_EDITION_{}\n",
            ros_edition.as_str().to_ascii_uppercase()
        ));
    }
    // Informational for app source, like the edition defines above: nothing in
    // nano-ros reads NROS_SYSTEM_LOCATOR, and phase-405 W3 nearly deleted it as
    // dead because that intent was stated for the edition and not for this. It
    // is emitted so an app can #ifdef on where its image dials.
    if let Some(loc) = &sys.resolved_locator(target) {
        out.push_str(&format!(
            "#define NROS_SYSTEM_LOCATOR \"{}\"\n",
            c_escape(loc)
        ));
    }
    // Phase 254/261 — declared capability axes (RFC-0031 §Generalization). The bake
    // and the Rust planner read the SAME `system.toml`, so an enabled axis (e.g.
    // `[safety]`) yields both the Rust `nros/<feat>` lowering AND a `#define` for
    // C/C++ conditional compilation (the analog of `NROS_SYSTEM_RMW_<TOKEN>`). The
    // build feature is still selected by the CMake `*_token` flag; this macro only
    // INFORMS app source. Phase 261 W2 — registry-driven: loop the capability rows
    // in declaration order and emit each enabled axis's `c_define`, replacing the
    // hardcoded per-axis branches (a new axis costs one `Capability{}` row, no edit
    // here). Byte-identical for today's two axes (safety, param_services).
    for cap in capability_resolver::CAPABILITIES {
        if let Some(def) = cap.c_define
            && sys.capability_enabled(cap.declared)
        {
            out.push_str(&format!("#define {def}\n"));
        }
    }
    out.push_str(&format!(
        "#define NROS_SYSTEM_COMPONENT_COUNT {}\n",
        sys.components.len()
    ));
    out.push('\n');
    for (idx, c) in sys.components.iter().enumerate() {
        out.push_str(&format!(
            "#define NROS_SYSTEM_COMPONENT_{}_NAME \"{}\"\n",
            idx,
            c_escape(&c.name)
        ));
        out.push_str(&format!(
            "#define NROS_SYSTEM_COMPONENT_{}_PKG \"{}\"\n",
            idx,
            c_escape(&c.pkg)
        ));
        out.push_str(&format!(
            "#define NROS_SYSTEM_COMPONENT_{}_CLASS \"{}\"\n",
            idx,
            c_escape(&c.class)
        ));
    }
    // QoS placeholder — until the planner lowers QoS overrides into the
    // SystemToml, the bake emits a sentinel macro so adapters can detect the
    // absence rather than guess.
    out.push('\n');
    out.push_str("#define NROS_SYSTEM_QOS_DEFAULT 1\n");
    out.push('\n');
    out.push_str("#endif /* NROS_SYSTEM_CONFIG_H */\n");
    Ok(out)
}

/// Phase 261 W5 — the CMake twin of `render_system_config_h`: emit this system's
/// declared capability axes as `NROS_FEATURES` (the C/C++ projection of
/// `[system].features`), so a C/C++ bringup that `include()`s the file BEFORE
/// `add_subdirectory(<nano-ros>)` has the root `nros_lower_system_features` flip the
/// build knobs. Loops the registry + `capability_enabled`, mirroring the `#define`
/// loop above. Always emitted (empty list when no axis) so includers never break.
fn render_system_config_cmake(sys: &SystemToml) -> String {
    let enabled: Vec<&str> = capability_resolver::CAPABILITIES
        .iter()
        .filter(|c| sys.capability_enabled(c.declared))
        .map(|c| c.declared)
        .collect();
    format!(
        "# Generated by `nros dev codegen system` — do not edit.\n\
         # Declared capability axes for this system. `include()` BEFORE\n\
         # `add_subdirectory(<nano-ros>)`; the root `nros_lower_system_features` lowers\n\
         # each axis to its C/C++ build knob (e.g. safety -> NROS_SAFETY_E2E).\n\
         set(NROS_FEATURES \"{}\" CACHE STRING \"nano-ros capability axes\" FORCE)\n",
        enabled.join(";")
    )
}

fn render_cargo_workspace_stub(rust_pkgs: &BTreeSet<&str>) -> String {
    let mut out = String::new();
    out.push_str("# Auto-generated by `nros dev codegen system` — do not edit.\n");
    out.push_str("[workspace]\n");
    out.push_str("resolver = \"2\"\n");
    out.push_str("members = [\n");
    for p in rust_pkgs {
        out.push_str(&format!("    \"{p}\",\n"));
    }
    out.push_str("]\n");
    out
}

#[derive(Serialize)]
struct PlanComponent<'a> {
    name: &'a str,
    pkg: &'a str,
    class: &'a str,
    lang: &'a str,
}

#[derive(Serialize)]
struct PlanDoc<'a> {
    bringup: &'a str,
    system: &'a str,
    rmw: &'a str,
    domain_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    locator: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_file: Option<&'a str>,
    components: Vec<PlanComponent<'a>>,
    /// R1-N1 — contracted-publisher rate monitors (model mode only;
    /// empty/omitted otherwise so legacy plans stay byte-identical).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    monitors: Vec<crate::orchestration::model_ingest::MonitorRow>,
    /// W3b.5 — contracted-subscriber age rows (model mode only).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    age_monitors: Vec<crate::orchestration::model_ingest::AgeRow>,
    /// R1-N3 — transport/session declarations from the model's execution
    /// layer (model mode only; the board network bake's input, replacing
    /// the legacy [[transport]] system.toml read on the canonical path).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    transports: Vec<crate::orchestration::plan::PlanTransport>,
    /// Phase 228.B — resolved per-sched-task table. Omitted in the single-sched-task
    /// degenerate case so the bake output stays byte-identical to pre-228.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sched_tasks: Vec<PlanSchedTaskDoc<'a>>,
    /// Issue 0259 — what the realizer concluded while deriving this schedule.
    /// Omitted when empty so a plan with no verdicts stays byte-identical to
    /// one produced before this field existed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sched_warnings: Vec<crate::orchestration::plan::PlanSchedWarning>,
}

#[derive(Serialize)]
struct PlanSchedTaskDoc<'a> {
    name: &'a str,
    priority: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    stack_bytes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spin_period_us: Option<u64>,
    // RFC-0052 / phase-296 W2 — the full sched task surface rides the plan (the
    // pre-W2 doc silently dropped everything below).
    #[serde(skip_serializing_if = "Option::is_none")]
    core: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preempt_threshold: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sched_class: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    period_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deadline_us: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deadline_policy: Option<&'a str>,
    members: Vec<PlanSchedTaskMember<'a>>,
}

#[derive(Serialize)]
struct PlanSchedTaskMember<'a> {
    node: &'a str,
    group: &'a str,
}

// Each argument is a distinct plan input; grouping them into a struct would
// only move the coupling, not remove it (issue 0379 lint cleanup, no refactor).
#[allow(clippy::too_many_arguments)]
fn render_plan_json(
    bringup: &BringupPackageEntry,
    sched_warnings: Vec<crate::orchestration::plan::PlanSchedWarning>,
    component_kinds: &[(String, ComponentLang)],
    target: Option<&str>,
    resolved_launch: Option<&str>,
    sched_task_table: &ResolvedSchedTaskTable,
    monitors: Vec<crate::orchestration::model_ingest::MonitorRow>,
    ages: Vec<crate::orchestration::model_ingest::AgeRow>,
    transports: Vec<crate::orchestration::plan::PlanTransport>,
) -> Result<String> {
    let launch_file: Option<String> = resolved_launch
        .map(|s| s.to_string())
        .or_else(|| {
            // Issue 0951 — the SELECTED target's launch, from `[image.<t>]`.
            // An image's `launch` is relative to the bringup's `launch/`
            // directory (`validate_image_launch` joins it that way). The
            // `[deploy.<t>]` rung and the "any deploy block's launch" fallback
            // retired with the table (phase-486 W8).
            let t = target?;
            bringup
                .system
                .image_for(t)
                .and_then(|img| img.launch)
                .map(|l| format!("launch/{l}"))
        })
        .or_else(|| {
            // Fall back to the conventional path.
            let candidate = bringup.manifest_path.parent().map(|p| {
                nros_orchestration_ir::model_location::launch_dir(p).join("system.launch.xml")
            });
            candidate.and_then(|c| c.exists().then(|| c.to_string_lossy().into_owned()))
        });

    let components: Vec<PlanComponent> = bringup
        .system
        .components
        .iter()
        .zip(component_kinds.iter())
        .map(|(c, (_, kind))| PlanComponent {
            name: &c.name,
            pkg: &c.pkg,
            class: &c.class,
            lang: match kind {
                ComponentLang::Rust => "rust",
                ComponentLang::Other => "other",
            },
        })
        .collect();

    // Degenerate single-sched-task → omit (keeps pre-228 bake output byte-identical).
    let sched_tasks: Vec<PlanSchedTaskDoc> = if sched_task_table.is_single_sched_task() {
        Vec::new()
    } else {
        sched_task_table
            .sched_tasks
            .iter()
            .map(|t| PlanSchedTaskDoc {
                name: &t.name,
                priority: t.priority,
                stack_bytes: t.stack_bytes,
                spin_period_us: t.spin_period_us,
                core: t.core,
                preempt_threshold: t.preempt_threshold,
                sched_class: t.sched_class.as_deref(),
                class: t.class.as_deref(),
                period_us: t.period_us,
                budget_us: t.budget_us,
                deadline_us: t.deadline_us,
                deadline_policy: t.deadline_policy.as_deref(),
                members: t
                    .members
                    .iter()
                    .map(|(node, group)| PlanSchedTaskMember { node, group })
                    .collect(),
            })
            .collect()
    };

    // Phase 256 Wave 8 — resolve domain/locator for the selected target (deploy
    // override → system default), matching the C-define bake.
    let resolved_locator = bringup.system.resolved_locator(target);
    let system_rmw = bringup.system.system_or_common_rmw().unwrap_or_default();
    let doc = PlanDoc {
        bringup: &bringup.name,
        system: &bringup.system.system.name,
        rmw: &system_rmw,
        domain_id: bringup.system.resolved_domain_id(target),
        locator: resolved_locator.as_deref(),
        target,
        launch_file: launch_file.as_deref(),
        components,
        monitors,
        age_monitors: ages,
        transports,
        sched_tasks,
        sched_warnings,
    };
    let mut s = serde_json::to_string_pretty(&doc).wrap_err("serialize plan json")?;
    s.push('\n');
    Ok(s)
}

// ---------------------------------------------------------------------------
// Ahead-of-vendor emit
// ---------------------------------------------------------------------------

fn emit_ahead_of_vendor(
    out_dir: &Path,
    bringup: &BringupPackageEntry,
    mode: AheadOfVendor,
) -> Result<()> {
    match mode {
        AheadOfVendor::Pio => emit_pio(out_dir, bringup),
        AheadOfVendor::Px4 => emit_px4(out_dir, bringup),
    }
}

/// Phase 212.E.3 — render a `vendor_hint.json` skeleton documenting the
/// ahead-of-vendor intent. The shape is intentionally minimal v1 — H.6 +
/// H.7 will extend it as the PlatformIO `extra_script.py` and PX4 board
/// overlay generators come online. Today's downstream consumers only key
/// off `kind` + `bringup`.
///
/// TODO(E.3) — H.6 will need PIO-specific keys (transport, framework,
/// monitor speed); H.7 will need the per-component module name list +
/// the PX4 board-overlay path. Both are flat additions to this JSON;
/// the existing keys stay stable.
fn render_vendor_hint(bringup: &BringupPackageEntry, mode: AheadOfVendor) -> String {
    let kind = match mode {
        AheadOfVendor::Pio => "platformio",
        AheadOfVendor::Px4 => "px4",
    };
    let mut components: Vec<String> = bringup
        .system
        .components
        .iter()
        .map(|c| c.name.clone())
        .collect();
    components.sort();
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!("  \"kind\": \"{}\",\n", json_escape(kind)));
    out.push_str(&format!(
        "  \"bringup\": \"{}\",\n",
        json_escape(&bringup.name)
    ));
    out.push_str(&format!(
        "  \"system\": \"{}\",\n",
        json_escape(&bringup.system.system.name)
    ));
    out.push_str(&format!(
        "  \"rmw\": \"{}\",\n",
        json_escape(&bringup.system.system_or_common_rmw().unwrap_or_default())
    ));
    out.push_str("  \"components\": [");
    for (i, c) in components.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&format!("\"{}\"", json_escape(c)));
    }
    out.push_str("],\n");
    let todo_msg = match mode {
        AheadOfVendor::Pio => {
            "TODO(E.3): augment PlatformIO library.json with transport + framework"
        }
        AheadOfVendor::Px4 => {
            "TODO(E.3): emit PX4 board overlay flipping CONFIG_MODULES_NROS_<NAME>=y"
        }
    };
    out.push_str(&format!("  \"todo\": \"{}\"\n", json_escape(todo_msg)));
    out.push_str("}\n");
    out
}

fn emit_pio(out_dir: &Path, bringup: &BringupPackageEntry) -> Result<()> {
    fs::create_dir_all(out_dir).wrap_err_with(|| format!("create {}", out_dir.display()))?;
    // Minimal `library.json` snippet pointing at the staticlib build tree.
    // Full PIO integration (extra_script.py, transport selection) is
    // deferred to Phase 212.H.6; this emits the manifest skeleton only.
    let body = format!(
        "{{\n  \"name\": \"{}\",\n  \"version\": \"0.0.0\",\n  \
         \"description\": \"nano-ros bake for {} (auto-generated)\",\n  \
         \"build\": {{\n    \"srcDir\": \"nros-system\"\n  }}\n}}\n",
        json_escape(&bringup.name),
        json_escape(&bringup.system.system.name),
    );
    write_if_changed(&out_dir.join("library.json"), &body)?;
    Ok(())
}

fn emit_px4(out_dir: &Path, bringup: &BringupPackageEntry) -> Result<()> {
    // PX4 expects one module dir per `px4_add_module` call (see Phase 212.H.7
    // + `third-party/px4/PX4-Autopilot/src/modules/time_persistor/` for the
    // reference shape). For each component we emit:
    //
    //   <out>/nros_<name>/CMakeLists.txt   -- px4_add_module(...) invocation
    //   <out>/nros_<name>/Kconfig          -- menuconfig MODULES_NROS_<NAME>
    //   <out>/nros_<name>/nros_<name>.cpp  -- stub entry point
    //   <out>/nros_<name>/nros_<name>.h    -- stub header
    //
    // Modules emit disabled-by-default (Kconfig `default n`). Operators
    // opt-in via a board overlay (`CONFIG_MODULES_NROS_<NAME>=y` in the
    // `.px4board` file) — same gate as every other PX4 module.
    fs::create_dir_all(out_dir).wrap_err_with(|| format!("create {}", out_dir.display()))?;

    for c in &bringup.system.components {
        let name = c_ident(&c.name);
        let mod_name = format!("nros_{name}");
        let mod_dir = out_dir.join(&mod_name);
        fs::create_dir_all(&mod_dir).wrap_err_with(|| format!("create {}", mod_dir.display()))?;

        write_if_changed(
            &mod_dir.join("CMakeLists.txt"),
            &render_px4_cmakelists(&mod_name, &name, &c.class, &c.pkg),
        )?;
        write_if_changed(
            &mod_dir.join("Kconfig"),
            &render_px4_kconfig(&mod_name, &name, &bringup.name),
        )?;
        write_if_changed(
            &mod_dir.join(format!("{mod_name}.cpp")),
            &render_px4_module_cpp(&mod_name, &name, &c.class, &c.pkg),
        )?;
        write_if_changed(
            &mod_dir.join(format!("{mod_name}.h")),
            &render_px4_module_h(&mod_name, &name),
        )?;
    }

    // Mirror the other emit paths: drop a flat plan json next to the module
    // dirs so downstream tooling (PX4 board overlay generators, the H.7
    // gate) can read the resolved plan w/o re-parsing system.toml.
    let kinds = classify_components(
        // re-classify w/o a full NrosConfig — we only need the rust-ness for
        // the plan, and the px4 emit only fires after emit_bake_tree() which
        // already ran the real classify. For the side-car plan json we mark
        // everything as `other` since PX4 components are C++-only.
        &NrosConfig::default(),
        &bringup.system.components,
    );
    // PX4 side-car plan: no NrosConfig here (callback groups unavailable), so
    // the sched task table is the degenerate single sched task (omitted from the json).
    let px4_sched_tasks = resolve_system_sched_tasks(&bringup.system, &BTreeMap::new(), "posix")
        .unwrap_or(ResolvedSchedTaskTable {
            sched_tasks: Vec::new(),
        });
    write_if_changed(
        &out_dir.join("nros-plan.json"),
        &render_plan_json(
            bringup,
            // The px4 side-car plan derives no schedule (no callback groups
            // here), so there are no realizer verdicts to carry.
            Vec::new(),
            &kinds,
            Some("px4"),
            None,
            &px4_sched_tasks,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )?,
    )?;

    Ok(())
}

fn render_px4_cmakelists(mod_name: &str, name: &str, class: &str, pkg: &str) -> String {
    // Mirrors `src/modules/time_persistor/CMakeLists.txt`. `MODULE` must
    // match PX4's `modules__<dir>` convention; `MAIN` is the entry symbol
    // PX4 wires up via `px4_add_module`. The DEPENDS px4_work_queue is the
    // minimum any module needs to coexist on the nuttx/sitl work queue.
    format!(
        "############################################################################\n\
         # Auto-generated by `nros dev codegen system --ahead-of-vendor px4`.\n\
         #\n\
         # Component: {name}\n\
         # Class:     {class}\n\
         # Source:    {pkg}\n\
         ############################################################################\n\
         \n\
         px4_add_module(\n\
         \tMODULE modules__{mod_name}\n\
         \tMAIN {mod_name}\n\
         \tCOMPILE_FLAGS\n\
         \tSRCS\n\
         \t\t{mod_name}.cpp\n\
         \t\t{mod_name}.h\n\
         \tDEPENDS\n\
         \t\tpx4_work_queue\n\
         \t)\n"
    )
}

fn render_px4_kconfig(mod_name: &str, name: &str, bringup: &str) -> String {
    // PX4 module Kconfigs follow `menuconfig MODULES_<UPPER_NAME>` (see
    // `src/modules/time_persistor/Kconfig`). `default n` keeps the module
    // off in stock SITL configs until an operator opts in via a board
    // overlay (`CONFIG_MODULES_NROS_<NAME>=y`).
    let upper = mod_name.to_ascii_uppercase();
    format!(
        "menuconfig MODULES_{upper}\n\
         \tbool \"{name} (nano-ros component)\"\n\
         \tdefault n\n\
         \t---help---\n\
         \t\tnano-ros component `{name}`, generated from bringup `{bringup}`.\n\
         \t\tEnable to link this nano-ros component into the PX4 firmware.\n"
    )
}

fn render_px4_module_cpp(mod_name: &str, name: &str, class: &str, pkg: &str) -> String {
    // Minimal PX4 entry point. `<mod_name>_main(argc, argv)` matches what
    // `px4_add_module(MAIN ...)` expects; PX4_INFO is the px4-native log
    // sink. Wiring this to the nano-ros runtime is a follow-up — the H.7
    // acceptance only requires that PX4 can discover + parse the module.
    format!(
        "/*\n\
         * Auto-generated by `nros dev codegen system --ahead-of-vendor px4`.\n\
         *\n\
         * Component: {name}\n\
         * Class:     {class}\n\
         * Source:    {pkg}\n\
         */\n\
         \n\
         #include \"{mod_name}.h\"\n\
         #include <px4_platform_common/log.h>\n\
         #include <px4_platform_common/module.h>\n\
         \n\
         extern \"C\" __EXPORT int {mod_name}_main(int argc, char *argv[]);\n\
         \n\
         int {mod_name}_main(int argc, char *argv[])\n\
         {{\n\
         \t(void)argc;\n\
         \t(void)argv;\n\
         \tPX4_INFO(\"nros component {name} started\");\n\
         \treturn 0;\n\
         }}\n"
    )
}

fn render_px4_module_h(mod_name: &str, name: &str) -> String {
    let guard = mod_name.to_ascii_uppercase();
    format!(
        "/*\n\
         * Auto-generated by `nros dev codegen system --ahead-of-vendor px4`.\n\
         *\n\
         * Component: {name}\n\
         */\n\
         #ifndef {guard}_H\n\
         #define {guard}_H\n\
         \n\
         #ifdef __cplusplus\n\
         extern \"C\" {{\n\
         #endif\n\
         \n\
         int {mod_name}_main(int argc, char *argv[]);\n\
         \n\
         #ifdef __cplusplus\n\
         }}\n\
         #endif\n\
         \n\
         #endif /* {guard}_H */\n"
    )
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Escape a string for use inside a C double-quoted string literal.
fn c_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Lower a component name to a valid C identifier (replace non-alnum with `_`).
fn c_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    // Avoid leading digit.
    if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn config_h_for(sys: &SystemToml, target: Option<&str>, cli_rmw: Option<&str>) -> String {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        render_system_config_h(sys, target, cli_rmw, &idx).expect("an in-tree rmw")
    }

    fn config_h(sys: &SystemToml) -> String {
        config_h_for(sys, None, None)
    }

    /// RFC-0071 D14 — the RMW token is the scanned provider's: an `acme`
    /// image gets `NROS_SYSTEM_RMW_ACME`, and a name nothing provides is
    /// refused rather than spelled from the name.
    #[test]
    fn system_config_h_takes_the_rmw_token_from_the_scan() {
        let ws = tempfile::tempdir().unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::acme_index(ws.path());
        let sys: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"acme\"\ndomain_id=0\n").unwrap();
        let h = render_system_config_h(&sys, None, None, &idx).unwrap();
        assert!(h.contains("#define NROS_SYSTEM_RMW_ACME\n"), "{h}");
        let e = render_system_config_h(&sys, None, Some("dust-dds"), &idx)
            .unwrap_err()
            .to_string();
        assert!(e.contains("dust-dds") && e.contains("searched:"), "{e}");
    }

    /// Issue 0455 — scratch naming lives in ONE place; see
    /// `crate::test_support`. The local spellings this replaced differed
    /// from each other, and those differences were the bug.
    fn scratch_dir(test: &str) -> PathBuf {
        crate::test_support::scratch_dir(&format!("codegen_system_{test}"))
    }

    /// Write a "zephyr_native_sim" style fixture: 2 Rust components + bringup.
    fn write_rust_two_component_workspace(dir: &Path) {
        fs::write(
            dir.join("Cargo.toml"),
            r#"
[workspace]
resolver = "2"
members = ["talker_pkg", "listener_pkg", "demo_bringup"]

[workspace.metadata.nros]
default_system = "demo_bringup"
"#,
        )
        .unwrap();

        for pkg in ["talker_pkg", "listener_pkg"] {
            fs::create_dir_all(dir.join(pkg).join("src")).unwrap();
            fs::write(
                dir.join(pkg).join("Cargo.toml"),
                format!(
                    r#"
[package]
name = "{pkg}"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"

[package.metadata.nros.component]
default_namespace = "/demo"
"#
                ),
            )
            .unwrap();
            fs::write(dir.join(pkg).join("src/lib.rs"), "").unwrap();
        }

        fs::create_dir_all(dir.join("demo_bringup/launch")).unwrap();
        fs::create_dir_all(dir.join("demo_bringup/src")).unwrap();
        fs::write(
            dir.join("demo_bringup/Cargo.toml"),
            r#"
[package]
name = "demo_bringup"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
        )
        .unwrap();
        fs::write(dir.join("demo_bringup/src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("demo_bringup/system.toml"),
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 7
locator = "tcp/127.0.0.1:7447"

[[component]]
pkg = "talker_pkg"
class = "talker_pkg::TalkerNode"
name = "talker"

[[component]]
pkg = "listener_pkg"
class = "listener_pkg::ListenerNode"
name = "listener"

[image.zephyr_native_sim]
board = "zephyr"
launch = "system.launch.xml"
"#,
        )
        .unwrap();
        fs::write(
            dir.join("demo_bringup/launch/system.launch.xml"),
            "<launch></launch>\n",
        )
        .unwrap();
        // R-code.1 — a toml-declaring bringup must carry a committed model.
        fs::create_dir_all(dir.join("demo_bringup/config")).unwrap();
        fs::write(
            dir.join("demo_bringup/config/system_model.yaml"),
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /listener:
      scope: /
      pkg: listener_pkg
      exec: listener
    /talker:
      scope: /
      pkg: talker_pkg
      exec: talker
"#,
        )
        .unwrap();
    }

    /// Phase 228.B — two pinned nodes (control_node → high, telem_node → low)
    /// the system maps to `[tasks.*]` (v1 node-pinned-to-sched-task). The binding is
    /// `[[component]] group_tasks` (RFC-0047), never the node manifest.
    fn write_sched_task_workspace(dir: &Path) {
        fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"ctrl_pkg\", \"telem_pkg\"]\nexclude = [\"demo_bringup\"]\n\n[workspace.metadata.nros]\ndefault_system = \"demo_bringup\"\n",
        )
        .unwrap();
        fs::create_dir_all(dir.join("ctrl_pkg/src")).unwrap();
        fs::write(
            dir.join("ctrl_pkg/Cargo.toml"),
            r#"
[package]
name = "ctrl_pkg"
version = "0.1.0"
edition = "2021"
[lib]
path = "src/lib.rs"

[package.metadata.nros.node]
class = "ctrl_pkg::Control"
name = "control_node"
"#,
        )
        .unwrap();
        fs::write(dir.join("ctrl_pkg/src/lib.rs"), "").unwrap();
        fs::create_dir_all(dir.join("telem_pkg/src")).unwrap();
        fs::write(
            dir.join("telem_pkg/Cargo.toml"),
            r#"
[package]
name = "telem_pkg"
version = "0.1.0"
edition = "2021"
[lib]
path = "src/lib.rs"

[package.metadata.nros.node]
class = "telem_pkg::Telem"
name = "telem_node"
"#,
        )
        .unwrap();
        fs::write(dir.join("telem_pkg/src/lib.rs"), "").unwrap();

        fs::create_dir_all(dir.join("demo_bringup/launch")).unwrap();
        fs::write(
            dir.join("demo_bringup/launch/system.launch.xml"),
            "<launch></launch>\n",
        )
        .unwrap();
        fs::write(
            dir.join("demo_bringup/package.xml"),
            "<package format=\"3\"><name>demo_bringup</name><version>0.1.0</version><description>d</description><maintainer email=\"a@b.c\">a</maintainer><license>Apache-2.0</license></package>\n",
        )
        .unwrap();
        fs::write(
            dir.join("demo_bringup/system.toml"),
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "ctrl_pkg"
class = "ctrl_pkg::Control"
name = "control_node"
group_tasks = { ctrl = "high" }

[[component]]
pkg = "telem_pkg"
class = "telem_pkg::Telem"
name = "telem_node"
group_tasks = { telem = "low" }

[tasks.high]
spin_period = "1000us"
[tasks.high.posix]
priority = 80
stack_bytes = 8192
[tasks.low.posix]
priority = 10

[image.linux]
board = "linux"
launch = "system.launch.xml"
"#,
        )
        .unwrap();
        // R-code.1 — sched tasks now ride the committed model (discovery consumes it),
        // and so do the bindings: the resolver projects `group_tasks` into
        // `execution.bindings` (`<node FQN>/<group>: <sched_task>`).
        fs::create_dir_all(dir.join("demo_bringup/config")).unwrap();
        fs::write(
            dir.join("demo_bringup/config/system_model.yaml"),
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /control_node:
      scope: /
      pkg: ctrl_pkg
      exec: control_node
    /telem_node:
      scope: /
      pkg: telem_pkg
      exec: telem_node
execution:
  tasks:
    high:
      spin_period: 1000us
      posix:
        priority: 80
        stack_bytes: 8192
    low:
      posix:
        priority: 10
  bindings:
    /control_node/ctrl: high
    /telem_node/telem: low
"#,
        )
        .unwrap();
    }

    // GitHub #7058 item 1 -- a bake whose every sched task is authored is
    // analysed as written.
    /// Authored priorities (80 and 10) and a stated jitter: the bake writes
    /// the real-time levels of the authored schedule, keeps both priorities as
    /// written, and does not report the image unanalysed, so a `[lints]` row
    /// that denies `rt-not-analysed` stops nothing.
    #[test]
    fn a_bake_of_authored_priorities_analyses_them_as_written() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("authored_analysed");
        write_sched_task_workspace(&dir);
        let toml = dir.join("demo_bringup/system.toml");
        let text = fs::read_to_string(&toml).unwrap();
        fs::write(
            &toml,
            format!("{text}\n[lints]\nrt-not-analysed = \"deny\"\n"),
        )
        .unwrap();
        let yaml = dir.join("demo_bringup/config/system_model.yaml");
        let text = fs::read_to_string(&yaml).unwrap().replace(
            "execution:\n",
            "contracts:\n  node_paths:\n    /control_node/ctrl_path:\n      \
             output: []\n      max_jitter_ms: 2.0\nexecution:\n",
        );
        fs::write(&yaml, text).unwrap();
        let out = dir.join("build/demo_bringup");
        let levels = dir.join("build/levels");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: Some("linux".into()),
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: Some(levels.clone()),
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("an analysed image is not reported unanalysed");
        let mut written: Vec<String> = fs::read_dir(&levels)
            .expect("the levels were written")
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        written.sort();
        assert!(
            written.iter().any(|f| f.ends_with(".report.json")),
            "{written:?}"
        );
        let plan = fs::read_to_string(out.join("nros-system/nros-plan.json")).unwrap();
        assert!(plan.contains("\"priority\": 80") && plan.contains("\"priority\": 10"));
    }

    // GitHub #7058 -- the kernel's priority count is its board's, and a board
    // on a vendor's kernel may have more than nano-ros's own.
    /// Sched tasks at 10 and 3 on a workspace's own FreeRTOS board: a kernel
    /// it states as 32 runs them, one it states as 8 stops the bake naming
    /// the count, and one it does not state is an assumption, not a refusal.
    #[test]
    fn a_vendor_boards_own_priority_count_decides_what_the_bake_refuses() {
        crate::test_support::isolate_model_discovery();
        let bake = |tag: &str, sched: &str| {
            let dir = scratch_dir(&format!("vendor_priorities_{tag}"));
            write_sched_task_workspace(&dir);
            for (file, board) in [("system.toml", true), ("config/system_model.yaml", false)] {
                let path = dir.join("demo_bringup").join(file);
                let mut text = fs::read_to_string(&path)
                    .unwrap()
                    .replace("posix", "freertos")
                    .replace("priority = 10", "priority = 3")
                    .replace("priority: 10", "priority: 3")
                    .replace("priority = 80", "priority = 10")
                    .replace("priority: 80", "priority: 10");
                if board {
                    text = text.replace("board = \"linux\"", "board = \"vendor-r5f\"");
                }
                fs::write(&path, text).unwrap();
            }
            fs::write(
                dir.join("telem_pkg/nros-board.toml"),
                format!(
                    "[[board]]\nnames = [\"vendor-r5f\"]\nplatform = \"freertos\"\n\
                     toolchain = \"stable\"\nentry_kind = \"board-run\"\n\
                     supported_netstacks = []\n{sched}"
                ),
            )
            .unwrap();
            fs::write(
                dir.join("telem_pkg/package.xml"),
                "<package format=\"3\"><name>telem_pkg</name><version>0.1.0</version>\
                 <description>d</description><maintainer email=\"a@b.c\">a</maintainer>\
                 <license>Apache-2.0</license><export>\
                 <nano_ros_provides kind=\"board\" name=\"vendor-r5f\"/></export></package>",
            )
            .unwrap();
            run(Args {
                workspace: Some(dir.clone()),
                bringup: None,
                target: Some("linux".into()),
                out: Some(dir.join("build/demo_bringup")),
                ahead_of_vendor: None,
                file: None,
                exec: None,
                rmw: None,
                dotconfig: None,
                levels_dir: None,
                validate_levels: false,
                model: None,
                for_entry: None,
                nano_ros_path: None,
            })
            .map_err(|e| format!("{e:#}"))
        };
        bake("32", "[board.sched]\npriorities = 32\n").expect("the kernel has priority 10");
        bake("unstated", "").expect("an unstated count refuses nothing");
        let why = bake("8", "[board.sched]\npriorities = 8\n").unwrap_err();
        for part in ["`high`", "priority 10", "8 priorities"] {
            assert!(why.contains(part), "no {part:?} in: {why}");
        }
    }

    // GitHub #6307 -- the board's core count reaches the analysis on this
    // road, not only a Zephyr image's `.config`.
    /// The same workspace board, stating two cores and stating none: the
    /// realized level the bake writes records the board's count, and no count
    /// when the board states none, never an assumed one.
    #[test]
    fn a_boards_core_count_reaches_the_realized_level() {
        crate::test_support::isolate_model_discovery();
        let bake = |tag: &str, sched: &str| {
            let dir = scratch_dir(&format!("board_cores_{tag}"));
            write_sched_task_workspace(&dir);
            for (file, board) in [("system.toml", true), ("config/system_model.yaml", false)] {
                let path = dir.join("demo_bringup").join(file);
                let mut text = fs::read_to_string(&path)
                    .unwrap()
                    .replace("posix", "freertos")
                    .replace("priority = 10", "priority = 3")
                    .replace("priority: 10", "priority: 3")
                    .replace("priority = 80", "priority = 10")
                    .replace("priority: 80", "priority: 10");
                if board {
                    text = text.replace("board = \"linux\"", "board = \"vendor-r5f\"");
                }
                fs::write(&path, text).unwrap();
            }
            fs::write(
                dir.join("telem_pkg/nros-board.toml"),
                format!(
                    "[[board]]\nnames = [\"vendor-r5f\"]\nplatform = \"freertos\"\n\
                     toolchain = \"stable\"\nentry_kind = \"board-run\"\n\
                     supported_netstacks = []\n{sched}"
                ),
            )
            .unwrap();
            fs::write(
                dir.join("telem_pkg/package.xml"),
                "<package format=\"3\"><name>telem_pkg</name><version>0.1.0</version>\
                 <description>d</description><maintainer email=\"a@b.c\">a</maintainer>\
                 <license>Apache-2.0</license><export>\
                 <nano_ros_provides kind=\"board\" name=\"vendor-r5f\"/></export></package>",
            )
            .unwrap();
            let levels = dir.join("levels");
            run(Args {
                workspace: Some(dir.clone()),
                bringup: None,
                target: Some("linux".into()),
                out: Some(dir.join("build/demo_bringup")),
                ahead_of_vendor: None,
                file: None,
                exec: None,
                rmw: None,
                dotconfig: None,
                levels_dir: Some(levels.clone()),
                validate_levels: false,
                model: None,
                for_entry: None,
                nano_ros_path: None,
            })
            .expect("the bake builds");
            let rir = fs::read_dir(&levels)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .find(|p| p.to_string_lossy().ends_with(".rir.json"))
                .unwrap_or_else(|| panic!("no realized level under {}", levels.display()));
            let v: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&rir).unwrap()).unwrap();
            v["rir"]["cores"]["n_cores"].clone()
        };
        assert_eq!(
            bake("two", "[board.sched]\ncores = 2\n"),
            serde_json::json!(2)
        );
        assert_eq!(bake("unstated", ""), serde_json::Value::Null);
    }

    #[test]
    fn codegen_system_emits_resolved_sched_tasks() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("emits_resolved_sched_tasks");
        write_sched_task_workspace(&dir);
        let out = dir.join("build/demo_bringup");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: Some("linux".into()),
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen runs");

        let plan = fs::read_to_string(out.join("nros-system/nros-plan.json")).unwrap();
        // High sched task (priority 80) ordered before low (10); members carried.
        assert!(plan.contains("\"sched_tasks\""), "plan: {plan}");
        assert!(plan.contains("\"name\": \"high\""), "plan: {plan}");
        assert!(plan.contains("\"priority\": 80"));
        assert!(plan.contains("\"spin_period_us\": 1000"));
        assert!(plan.contains("\"group\": \"ctrl\""));
        let hi = plan.find("\"high\"").unwrap();
        let lo = plan.find("\"low\"").unwrap();
        assert!(hi < lo, "high sched task must precede low (priority order)");
    }

    /// RFC-0047 — a node manifest still carrying the retired `callback_groups`
    /// sched task binding stops `codegen-system` with an error that names the package
    /// and spells the `group_tasks` line to write. Its one reader (a `[WARN]`ing
    /// fallback rung in `collect_callback_groups`) is gone, so accepting the key
    /// would drop the binding and run every group on the default sched task.
    #[test]
    fn codegen_system_refuses_a_manifest_callback_groups_binding() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("refuses_manifest_callback_groups");
        write_sched_task_workspace(&dir);
        let manifest = dir.join("ctrl_pkg/Cargo.toml");
        let body = fs::read_to_string(&manifest).unwrap().replace(
            "name = \"control_node\"\n",
            "name = \"control_node\"\ncallback_groups = [ { id = \"ctrl\", tier = \"high\" } ]\n",
        );
        fs::write(&manifest, body).unwrap();
        let err = run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: Some("linux".into()),
            out: Some(dir.join("build/demo_bringup")),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect_err("a retired manifest binding must not be accepted");
        let msg = format!("{err:#}");
        assert!(msg.contains("ctrl_pkg"), "must name the package: {msg}");
        assert!(msg.contains("RETIRED"), "{msg}");
        assert!(
            msg.contains("group_tasks = { ctrl = \"high\" }"),
            "must spell the replacement binding: {msg}"
        );
    }

    /// `write_sched_task_workspace`, re-pointed at a ZEPHYR image (issue 1312).
    ///
    /// The bringup gains an `[image.*]` whose board the catalog resolves to
    /// Zephyr and which CLAIMS the west application beside it, and every sched task
    /// states BOTH a `posix` and a `zephyr` priority — so which sub-table the
    /// bake read is readable off the output rather than inferred. The model
    /// carries them too, because a model's execution layer REPLACES the
    /// authored sched tasks before resolution (RFC-0052 W1).
    fn write_zephyr_sched_task_workspace(dir: &Path) {
        write_sched_task_workspace(dir);
        // The west application. Its NAME is what the image claims; this is the
        // `zephyr_app/` of the in-tree `multi_pkg_workspace_zephyr` fixture.
        fs::create_dir_all(dir.join("zephyr_app")).unwrap();
        fs::write(
            dir.join("zephyr_app/CMakeLists.txt"),
            "# west application (nros_system_generate(demo_bringup))\n",
        )
        .unwrap();
        fs::write(
            dir.join("demo_bringup/system.toml"),
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "ctrl_pkg"
class = "ctrl_pkg::Control"
name = "control_node"
group_tasks = { ctrl = "high" }

[[component]]
pkg = "telem_pkg"
class = "telem_pkg::Telem"
name = "telem_node"
group_tasks = { telem = "low" }

[tasks.high]
spin_period = "1000us"
[tasks.high.posix]
priority = 80
[tasks.high.zephyr]
priority = 7
[tasks.low.posix]
priority = 10
[tasks.low.zephyr]
priority = 9

[image.zephyr_native_sim]
board = "zephyr"
launch = "system.launch.xml"
entry = "zephyr_app"
"#,
        )
        .unwrap();
        fs::write(
            dir.join("demo_bringup/config/system_model.yaml"),
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /control_node:
      scope: /
      pkg: ctrl_pkg
      exec: control_node
    /telem_node:
      scope: /
      pkg: telem_pkg
      exec: telem_node
execution:
  tasks:
    high:
      spin_period: 1000us
      posix:
        priority: 80
      zephyr:
        priority: 7
    low:
      posix:
        priority: 10
      zephyr:
        priority: 9
  bindings:
    /control_node/ctrl: high
    /telem_node/telem: low
"#,
        )
        .unwrap();
    }

    /// Issue 1312 — a Zephyr image baked through the Zephyr module's own
    /// invocation reads `[tasks.*.zephyr]`, and the `--target zephyr-<rmw>` the
    /// module used to pass read the HOST's sub-table instead.
    ///
    /// Both halves run the same bake over the same workspace, so the only
    /// difference is how the image was named. The second half was the DEFECT,
    /// asserted rather than described: `zephyr-zenoh` names no block, so every
    /// `--target`-driven answer fell back to the system-wide default, and the
    /// sched task resolver's default is `posix`. phase-459 W5 made that form a
    /// refusal, so the second half now asserts the refusal - through the whole
    /// verb, not just `resolve_target_block`, so the bake is proven to stop
    /// before it writes a plan.
    #[test]
    fn a_zephyr_image_named_by_its_entry_bakes_the_zephyr_sched_task_table() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("zephyr_entry_sched_tasks");
        write_zephyr_sched_task_workspace(&dir);

        let bake = |out: &Path, target: Option<&str>, for_entry: Option<String>| {
            run(Args {
                workspace: Some(dir.clone()),
                bringup: None,
                target: target.map(str::to_string),
                for_entry,
                // The module passes its own module tree (issue 1263's rung);
                // here the walk-up from the scratch workspace cannot answer.
                nano_ros_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")),
                out: Some(out.to_path_buf()),
                ahead_of_vendor: None,
                file: None,
                exec: None,
                rmw: Some("zenoh".into()),
                dotconfig: None,
                levels_dir: None,
                validate_levels: false,
                model: None,
            })
            .map(|()| fs::read_to_string(out.join("nros-system/nros-plan.json")).unwrap())
        };

        // As `zephyr/cmake/nros_system_generate.cmake` calls it: no --target,
        // the application directory named. `zephyr_app` is not derivable from
        // the image id (a GENERATED entry would be zephyr_native_sim_entry),
        // which is the case `entry =` exists for.
        let out = dir.join("build/for_entry");
        let app = dir.join("zephyr_app").display().to_string();
        let plan = bake(&out, None, Some(app)).expect("codegen runs");
        assert!(
            plan.contains("\"priority\": 7,") && plan.contains("\"priority\": 9,"),
            "the zephyr sub-tables (7/9) must be the baked priorities: {plan}"
        );
        assert!(
            !plan.contains("\"priority\": 80,") && !plan.contains("\"priority\": 10,"),
            "no posix priority may reach a zephyr image: {plan}"
        );

        // The defect this test exists for, now a refusal (phase-459 W5).
        let out_legacy = dir.join("build/legacy_target");
        let err = bake(&out_legacy, Some("zephyr-zenoh"), None)
            .expect_err("`--target zephyr-<rmw>` names no block and must not bake for the host")
            .to_string();
        assert!(
            err.contains("--target `zephyr-zenoh`")
                && err.contains("[image.zephyr_native_sim]  board = \"zephyr\""),
            "the refusal names the key given and the key to use: {err}"
        );
        assert!(
            !out_legacy.join("nros-system/nros-plan.json").exists(),
            "a refused bake writes no plan"
        );
    }

    /// `write_sched_task_workspace`, re-pointed at TWO images whose block names
    /// disagree with the boards they build (issue 1397).
    ///
    /// `[image.rt_host]` builds the HOSTED board and `[image.linux]` builds a
    /// ZEPHYR one, so neither block id is its platform's name — the case a
    /// reader of the block STRING gets backwards in both directions. The model
    /// registers nine callback entities (eight subscriptions + one service
    /// server), which derives twelve against a build default of four, so the
    /// capacity check has something to say about both.
    fn write_misnamed_image_workspace(dir: &Path) {
        write_sched_task_workspace(dir);
        fs::write(
            dir.join("demo_bringup/system.toml"),
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "ctrl_pkg"
class = "ctrl_pkg::Control"
name = "control_node"
group_tasks = { ctrl = "high" }

[[component]]
pkg = "telem_pkg"
class = "telem_pkg::Telem"
name = "telem_node"
group_tasks = { telem = "low" }

[tasks.high]
spin_period = "1000us"
[tasks.high.posix]
priority = 80
[tasks.high.zephyr]
priority = 7
[tasks.low.posix]
priority = 10
[tasks.low.zephyr]
priority = 9

# A hosted image whose block is named for its ROLE. `linux` is the host
# board's own id (`packages/boards/linux`, platform `posix`).
[image.rt_host]
board = "linux"
launch = "system.launch.xml"

# And a Zephyr image whose block carries the host's name. Legal: the block
# namespace is the author's, and nothing ties it to a platform.
[image.linux]
board = "zephyr"
launch = "system.launch.xml"
"#,
        )
        .unwrap();
        fs::write(
            dir.join("demo_bringup/config/system_model.yaml"),
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /control_node:
      scope: /
      pkg: ctrl_pkg
      exec: control_node
    /telem_node:
      scope: /
      pkg: telem_pkg
      exec: telem_node
  topics:
    /t0:
      type: std_msgs/Int32
      sub: [/control_node/t0]
    /t1:
      type: std_msgs/Int32
      sub: [/control_node/t1]
    /t2:
      type: std_msgs/Int32
      sub: [/control_node/t2]
    /t3:
      type: std_msgs/Int32
      sub: [/control_node/t3]
    /t4:
      type: std_msgs/Int32
      sub: [/telem_node/t4]
    /t5:
      type: std_msgs/Int32
      sub: [/telem_node/t5]
    /t6:
      type: std_msgs/Int32
      sub: [/telem_node/t6]
    /t7:
      type: std_msgs/Int32
      sub: [/telem_node/t7]
  services:
    /add:
      type: example_interfaces/srv/AddTwoInts
      server: [/control_node/add]
execution:
  tasks:
    high:
      spin_period: 1000us
      posix:
        priority: 80
      zephyr:
        priority: 7
    low:
      posix:
        priority: 10
      zephyr:
        priority: 9
  bindings:
    /control_node/ctrl: high
    /telem_node/telem: low
"#,
        )
        .unwrap();
    }

    /// Issue 1397 — the executor capacity check follows the image's BOARD, not
    /// the spelling of the block that names it.
    ///
    /// `--target` (and the `--for-entry` that resolves to the same block id)
    /// names an `[image.*]` BLOCK. `check_executor_capacity` used
    /// to read that same string as a PLATFORM name, which is true of
    /// `linux`/`posix` only because an image is conventionally named after
    /// its platform. Both halves below run one bake over one workspace and one
    /// model; the only difference is which image is named, and the two are
    /// each other's negative control — they get OPPOSITE verdicts, so a fix
    /// that simply inverted the predicate cannot pass both.
    #[test]
    fn an_image_takes_its_capacity_rule_from_its_board_not_its_block_name() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("misnamed_image_capacity");
        write_misnamed_image_workspace(&dir);

        let bake = |out: &Path, target: &str| {
            run(Args {
                workspace: Some(dir.clone()),
                bringup: None,
                target: Some(target.to_string()),
                for_entry: None,
                nano_ros_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")),
                out: Some(out.to_path_buf()),
                ahead_of_vendor: None,
                file: None,
                exec: None,
                rmw: Some("zenoh".into()),
                dotconfig: None,
                levels_dir: None,
                validate_levels: false,
                model: None,
            })
        };

        // A HOSTED board honors the per-entry sizing the entry bake emits
        // (`BoardEntry::run_with_deploy_sized`, phase-271), so the derived
        // twelve covers the nine and there is nothing for the operator to do.
        // Reading `rt_host` as a platform name makes it a firmware board: the
        // bake refuses a system that is in fact fine.
        bake(&dir.join("build/rt_host"), "rt_host").expect(
            "issue 1397: `rt_host` builds the hosted board, which honors the derived \
             sizing — the bake must not demand NROS_EXECUTOR_MAX_CBS for it",
        );

        // And the dangerous direction. A Zephyr board takes the default
        // `BoardEntry` body, drops the sizing and opens at the compiled
        // `MAX_CBS` — so nine entities against a table of four is the runtime
        // `create_* (code=-6 Full)` issue 0257 exists to catch at bake time.
        // Reading `linux` as a platform name says "hosted, it derives its way
        // out" and ships the image.
        let err = bake(&dir.join("build/linux"), "linux")
            .expect_err(
                "issue 1397: `linux` builds a ZEPHYR board, which ignores per-entry \
                 sizing — 9 entities do not fit the default 4",
            )
            .to_string();
        assert!(err.contains("registers 9 callback entities"), "got: {err}");
        assert!(err.contains("knobs.executor] max_cbs"), "got: {err}");
        assert!(!err.contains("0257"), "no tracker id in user text: {err}");
    }

    /// phase-296 W5.12 — a workspace whose committed model declares NO
    /// `execution.tasks`, only the CONTRACT layer (`node_paths` deadlines +
    /// pub rates). Same two pkgs (callback groups declared) as
    /// `write_sched_task_workspace`.
    fn write_derived_workspace(dir: &Path) {
        write_sched_task_workspace(dir);
        // Drop the authored `[tasks.*]` from system.toml — the model derives them.
        fs::write(
            dir.join("demo_bringup/system.toml"),
            r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "ctrl_pkg"
class = "ctrl_pkg::Control"
name = "control_node"

[[component]]
pkg = "telem_pkg"
class = "telem_pkg::Telem"
name = "telem_node"

[image.linux]
board = "linux"
launch = "system.launch.xml"
"#,
        )
        .unwrap();
        // The nodes' callback groups, with no sched task: the shape the derivation
        // keys on. A workspace that derives its schedule states its groups
        // without binding them - here through the cmake `CALLBACK_GROUPS`
        // keyword's `nros-metadata.json` (`metadata_callback_groups`), since
        // `group_tasks` would bind them and the node manifest's
        // `callback_groups` is retired.
        fs::create_dir_all(dir.join("build")).unwrap();
        fs::write(
            dir.join("build/nros-metadata.json"),
            r#"{
  "components": [
    {"name": "control_node", "pkg": "ctrl_pkg", "class": "ctrl_pkg::Control",
     "class_header": "h.hpp", "shape": "rclcpp", "sources": [], "deploy": [],
     "pkg_dir": "/nowhere", "lang": "cpp", "callback_groups": ["ctrl"]},
    {"name": "telem_node", "pkg": "telem_pkg", "class": "telem_pkg::Telem",
     "class_header": "h.hpp", "shape": "rclcpp", "sources": [], "deploy": [],
     "pkg_dir": "/nowhere", "lang": "cpp", "callback_groups": ["telem"]}
  ],
  "applications": []
}
"#,
        )
        .unwrap();
        // Contracts, no sched tasks: control is a tight 5 ms / 100 Hz loop, telem a
        // slack 100 ms / 10 Hz loop - the DAG ranking must place control above.
        //
        // phase-495 W2 - each loop carries its `trigger` and NO publisher rate
        // promise. The shared derivation reads the rate off the trigger and
        // refuses to guess one from an empty `input`, so a fixture written the
        // old way now derives no sched task at all; that refusal is the wave.
        fs::write(
            dir.join("demo_bringup/config/system_model.yaml"),
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /control_node:
      scope: /
      pkg: ctrl_pkg
      exec: control_node
      criticality: high
    /telem_node:
      scope: /
      pkg: telem_pkg
      exec: telem_node
      criticality: low
  topics:
    /cmd:
      type: std_msgs/Int32
      pub: [/control_node/cmd]
    /status:
      type: std_msgs/Int32
      pub: [/telem_node/status]
contracts:
  node_paths:
    /control_node/loop:
      output: [/control_node/cmd]
      trigger: {kind: timer, value: {rate_hz: 100.0}}
      max_latency_ms: 5.0
    /telem_node/loop:
      output: [/telem_node/status]
      trigger: {kind: timer, value: {rate_hz: 10.0}}
      max_latency_ms: 100.0
  pub_endpoints:
    /control_node/cmd: {}
    /telem_node/status: {}
"#,
        )
        .unwrap();
    }

    /// phase-296 W5.12 — end-to-end DERIVED-schedule bake: the full
    /// `codegen-system` verb turns a single-executor, contract-only model into
    /// resolved `derived-<node>` sched tasks with distinct priorities (control's
    /// tighter deadline ranks it above telem), through the SAME
    /// resolve→plan pipeline an authored sched task table uses. Proves the RFC-0052
    /// realizer path from the verb, not just the `derive_execution_from_contracts`
    /// unit (W5.6).
    #[test]
    fn codegen_system_derives_sched_tasks_from_contract_model() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("derives_from_contracts");
        write_derived_workspace(&dir);
        let out = dir.join("build/demo_bringup");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: Some("linux".into()),
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen runs on a contract-only model");

        let plan = fs::read_to_string(out.join("nros-system/nros-plan.json")).unwrap();
        // Both nodes derived a sched task (their declared callback groups bound to it).
        assert!(
            plan.contains("derived-control_node"),
            "control derived a sched task: {plan}"
        );
        assert!(
            plan.contains("derived-telem_node"),
            "telem derived a sched task: {plan}"
        );
        // Priority order: control's 5 ms deadline outranks telem's 100 ms, so
        // its derived sched task is emitted first (highest-priority-first).
        let ctrl = plan.find("derived-control_node").unwrap();
        let telem = plan.find("derived-telem_node").unwrap();
        assert!(
            ctrl < telem,
            "the tighter-deadline control sched task must precede telem (priority order): {plan}"
        );
    }

    /// The WCET profile the image selects reaches the bake's derivation: the
    /// timing level the real-time compiler writes carries each callback's C
    /// and suspension from it, and a host profile on a non-host image is
    /// refused before anything is derived.
    #[test]
    fn codegen_system_states_each_callbacks_cost_from_the_images_wcet_profile() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("wcet_from_selection");
        write_derived_workspace(&dir);
        let toml = dir.join("demo_bringup/system.toml");
        let mut sys = nros_system_include::read_own_text(&toml).unwrap();
        sys.push_str(
            r#"
[wcet.profiles.x86-1mhz]
cpu = "x86_64"
clock_hz = 1000000
profile = "release"
measured_at_commit = "c0ffee"
counter_valid = true
source = "nros.wcet.measurements/1"

[wcet.profiles.x86-1mhz.boundaries."/control_node/loop"]
min_observed_cycles = 100
max_observed_cycles = 200
iterations = 1000
bound_cycles = 400
suspension = { s_us = 9 }

[wcet.select]
linux = "x86-1mhz"
"#,
        );
        fs::write(&toml, &sys).unwrap();
        let out = dir.join("build/demo_bringup");
        let args = || Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: Some("linux".into()),
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        };
        run(args()).expect("codegen runs with a selected WCET profile");
        let tir: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(out.join("nros/rt/linux.tir.json")).unwrap())
                .unwrap();
        // GitHub #7587: the bake read a model, and its levels say which.
        let hash = tir["model_sha256"]
            .as_str()
            .expect("the tir names its model");
        assert!(
            hash.len() == 64
                && hash
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{hash}"
        );
        let mut stated = Vec::new();
        let mut unstated = Vec::new();
        find_records(
            &tir,
            &mut |r| match r.get("callback").and_then(|c| c.as_str()) {
                Some("/control_node/loop") => stated.push(r.clone()),
                Some("/telem_node/loop") => unstated.push(r.clone()),
                _ => {}
            },
        );
        assert!(
            !stated.is_empty(),
            "no record for /control_node/loop: {tir:#}"
        );
        for r in &stated {
            assert_eq!(r["exec_us"], 400, "{r:#}");
            assert_eq!(
                r["suspension"],
                serde_json::json!({"kind": "bounded", "s_us": 9}),
                "{r:#}"
            );
        }
        assert!(
            !unstated.is_empty(),
            "no record for /telem_node/loop: {tir:#}"
        );
        for r in &unstated {
            assert!(
                r["exec_us"].is_null(),
                "a boundary the profile omits: {r:#}"
            );
        }

        // A host profile is a fact about the build host, never a target's.
        let sys = sys
            .replace(
                "[wcet.profiles.x86-1mhz",
                "[wcet.profiles.host-x86_64-release",
            )
            .replace("linux = \"x86-1mhz\"", "linux = \"host-x86_64-release\"")
            .replace("board = \"linux\"", "board = \"mps2-an385\"");
        fs::write(&toml, sys).unwrap();
        let e = run(args()).expect_err("a host profile on a target image is refused");
        assert!(e.to_string().contains("host-x86_64-release"), "{e}");
    }

    /// The entry road (`codegen entry` over the same model) carries the WCET
    /// profile it is given into its derivation the same way: the timing level
    /// it writes states the callback's C and suspension.
    #[test]
    fn the_entry_road_states_each_callbacks_cost_from_its_wcet_profile() {
        use crate::codegen::entry::{RtRequest, metadata, plan_from_model};
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("entry_wcet");
        write_derived_workspace(&dir);
        let model = dir.join("demo_bringup/config/system_model.yaml");
        let mut plan = plan_from_model(&model, Some("linux".into()), None).expect("plan");
        let index = metadata::ComponentIndex::load(&dir.join("build/nros-metadata.json"))
            .expect("metadata");
        metadata::enrich_plan(&mut plan, &index).expect("enrich");
        let profile: crate::orchestration::cargo_metadata_schema::WcetProfile = toml::from_str(
            r#"
cpu = "x86_64"
clock_hz = 1000000
profile = "release"
measured_at_commit = "c0ffee"
counter_valid = true
source = "nros.wcet.measurements/1"

[boundaries."/control_node/loop"]
min_observed_cycles = 100
max_observed_cycles = 200
iterations = 1000
bound_cycles = 400
suspension = "none"
"#,
        )
        .unwrap();
        let levels = dir.join("rt");
        let rt = RtRequest {
            levels: Some(nros_rt_driver::LevelsTo {
                dir: levels.clone(),
                image: "linux".into(),
                model_sha256: None,
            }),
            ..RtRequest::default()
        };
        crate::codegen::entry::resolve_plan_sched_recorded(
            &mut plan,
            "posix",
            None,
            &rt,
            None,
            Some(("x86_64-m", &profile)),
            &Default::default(),
            None,
        )
        .expect("resolve");
        let tir: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(levels.join("linux.tir.json")).unwrap())
                .unwrap();
        let mut stated = Vec::new();
        find_records(&tir, &mut |r| {
            if r.get("callback").and_then(|c| c.as_str()) == Some("/control_node/loop") {
                stated.push(r.clone());
            }
        });
        assert!(
            !stated.is_empty(),
            "no record for /control_node/loop: {tir:#}"
        );
        for r in &stated {
            assert_eq!(r["exec_us"], 400, "{r:#}");
            assert_eq!(
                r["suspension"],
                serde_json::json!({"kind": "none"}),
                "{r:#}"
            );
        }
    }

    /// Every JSON object under `v` that names a `callback` and an `exec_us`.
    fn find_records(v: &serde_json::Value, f: &mut impl FnMut(&serde_json::Value)) {
        match v {
            serde_json::Value::Object(m) => {
                if m.contains_key("callback") && m.contains_key("exec_us") {
                    f(v);
                }
                m.values().for_each(|x| find_records(x, f));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| find_records(x, f)),
            _ => {}
        }
    }

    /// Workspace whose components live in non-Rust (C/C++) packages — i.e.
    /// the bringup names `pkg = "..."` entries that aren't registered in the
    /// cargo workspace's `component_packages`.
    fn write_pure_cpp_workspace(dir: &Path) {
        fs::write(
            dir.join("Cargo.toml"),
            r#"
[workspace]
resolver = "2"
members = ["demo_bringup"]

[workspace.metadata.nros]
default_system = "demo_bringup"
"#,
        )
        .unwrap();
        fs::create_dir_all(dir.join("demo_bringup/src")).unwrap();
        fs::write(
            dir.join("demo_bringup/Cargo.toml"),
            r#"
[package]
name = "demo_bringup"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
        )
        .unwrap();
        fs::write(dir.join("demo_bringup/src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("demo_bringup/system.toml"),
            r#"
[system]
name = "demo"
rmw = "cyclonedds"
domain_id = 0

[[component]]
pkg = "cpp_talker_pkg"
class = "cpp_talker_pkg::Talker"
name = "talker"
"#,
        )
        .unwrap();
        // R-code.1 — a toml-declaring bringup must carry a committed model.
        fs::create_dir_all(dir.join("demo_bringup/config")).unwrap();
        fs::write(
            dir.join("demo_bringup/config/system_model.yaml"),
            r#"
meta:
  version: 1
structure:
  scopes:
    /: {}
  nodes:
    /talker:
      scope: /
      pkg: cpp_talker_pkg
      exec: talker
"#,
        )
        .unwrap();
    }

    /// Phase 254 — `[safety]` and the `param_services` axis declared in
    /// `system.toml` (the SSoT both codegen paths read) emit C `#define`s for
    /// conditional compile, the analog of `NROS_SYSTEM_RMW_<TOKEN>`. Absent ⇒ no
    /// define.
    #[test]
    fn system_config_h_emits_capability_defines() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nfeatures=[\"param_services\"]\n\
             [safety]\ncrc=true\n",
        )
        .unwrap();
        let h = config_h(&sys);
        assert!(h.contains("#define NROS_SYSTEM_SAFETY_E2E\n"), "{h}");
        assert!(h.contains("#define NROS_SYSTEM_PARAM_SERVICES\n"), "{h}");

        // Absent: the stock parameter services (phase-556 W13), and no
        // other capability define.
        let bare: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n").unwrap();
        let hb = config_h(&bare);
        assert!(!hb.contains("NROS_SYSTEM_SAFETY_E2E"));
        assert!(hb.contains("#define NROS_SYSTEM_PARAM_SERVICES\n"), "{hb}");
        // Opted out: no capability define at all.
        let opted_out: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nnode_interfaces=\"none\"\n",
        )
        .unwrap();
        assert!(!config_h(&opted_out).contains("NROS_SYSTEM_PARAM_SERVICES"));

        // enabled = false → no define.
        let off: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n[safety]\nenabled=false\n",
        )
        .unwrap();
        assert!(!config_h(&off).contains("NROS_SYSTEM_SAFETY_E2E"));
    }

    /// Phase 261 W4 — `[system].features = [...]` lowers identically to the typed
    /// block on the C/C++ bake: `features = ["safety"]` emits the same
    /// `#define`s as the `[safety]` block. (The `[param_services]` block was the
    /// other typed spelling; it is refused since phase-486 W8.)
    #[test]
    fn system_config_h_features_list_equivalent_to_typed_blocks() {
        let via_features: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nfeatures=[\"safety\"]\n",
        )
        .unwrap();
        let via_typed: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n[safety]\n").unwrap();
        assert_eq!(
            config_h(&via_features),
            config_h(&via_typed),
            "features=[...] must lower byte-identically to the typed blocks"
        );
        assert!(config_h(&via_features).contains("#define NROS_SYSTEM_SAFETY_E2E\n"));
    }

    /// phase-304 W2b (RFC-0056) — a non-humble `[system].ros_edition` emits the
    /// `NROS_SYSTEM_ROS_EDITION` defines; humble/absent emits NONE (byte-identical
    /// to pre-W2b).
    #[test]
    fn system_config_h_emits_ros_edition_only_when_non_humble() {
        let humble: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n").unwrap();
        let absent = config_h(&humble);
        assert!(
            !absent.contains("NROS_SYSTEM_ROS_EDITION"),
            "humble/absent must emit no edition define:\n{absent}"
        );

        let jazzy: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nros_edition=\"jazzy\"\n",
        )
        .unwrap();
        let out = config_h(&jazzy);
        assert!(
            out.contains("#define NROS_SYSTEM_ROS_EDITION \"jazzy\"\n"),
            "{out}"
        );
        assert!(
            out.contains("#define NROS_SYSTEM_ROS_EDITION_JAZZY\n"),
            "{out}"
        );

        // Explicit humble is byte-identical to absent.
        let explicit_humble: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nros_edition=\"humble\"\n",
        )
        .unwrap();
        assert_eq!(config_h(&explicit_humble), absent);
    }

    /// Phase 261 W5 — the bake's `system_config.cmake` lists the enabled axes as
    /// `NROS_FEATURES`, from either the typed block or the `features = [...]`
    /// surface; absent ⇒ empty list.
    #[test]
    fn system_config_cmake_emits_features() {
        let on: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nfeatures=[\"safety\"]\n\
             node_interfaces=\"none\"\n",
        )
        .unwrap();
        assert!(
            render_system_config_cmake(&on).contains("set(NROS_FEATURES \"safety\""),
            "{}",
            render_system_config_cmake(&on)
        );
        // Typed block lowers identically.
        let typed: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nnode_interfaces=\"none\"\n[safety]\n",
        )
        .unwrap();
        assert_eq!(
            render_system_config_cmake(&on),
            render_system_config_cmake(&typed)
        );
        // No axis and opted out: an empty list.
        let bare: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nnode_interfaces=\"none\"\n",
        )
        .unwrap();
        assert!(render_system_config_cmake(&bare).contains("set(NROS_FEATURES \"\""));
    }

    /// phase-556 W13 -- the cmake list carries the node-interface switch:
    /// no switch (the default) and `stock` list the parameter services,
    /// `/rosout` and `use_sim_time` (phase-556 W11), and `none` drops them
    /// from what `features` declared.
    #[test]
    fn system_config_cmake_applies_the_node_interface_switch() {
        let sys = |extra: &str| -> SystemToml {
            toml::from_str(&format!(
                "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n{extra}"
            ))
            .unwrap()
        };
        assert!(
            render_system_config_cmake(&sys("node_interfaces = \"stock\"\n"))
                .contains("set(NROS_FEATURES \"param_services;rosout;sim_time\"")
        );
        assert!(
            render_system_config_cmake(&sys(
                "features = [\"rosout\", \"safety\"]\nnode_interfaces = \"none\"\n"
            ))
            .contains("set(NROS_FEATURES \"safety\"")
        );
        assert!(
            render_system_config_cmake(&sys(""))
                .contains("set(NROS_FEATURES \"param_services;rosout;sim_time\"")
        );
    }

    /// Phase 261 W4 — an unknown `[system].features` entry is a hard error (typo
    /// guard); a known entry validates.
    #[test]
    fn unknown_feature_is_rejected() {
        let bad: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nfeatures=[\"saftey\"]\n",
        )
        .unwrap();
        let err = validate_and_warn_capabilities(&bad)
            .unwrap_err()
            .to_string();
        assert!(err.contains("saftey"), "{err}");

        let ok: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nfeatures=[\"safety\"]\n",
        )
        .unwrap();
        assert!(validate_and_warn_capabilities(&ok).is_ok());
    }

    /// Phase 255 Wave 3 — the C `#define NROS_SYSTEM_RMW*` resolves through the
    /// SSoT precedence: `[image.<target>].rmw` overrides `[system].rmw` for that
    /// target; with no target the system default drives.
    #[test]
    fn system_config_h_rmw_honours_the_image_override() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             [image.linux]\nboard=\"linux\"\nrmw=\"cyclonedds\"\n",
        )
        .unwrap();

        // `--target native` → the image override wins.
        let h = config_h_for(&sys, Some("linux"), None);
        assert!(
            h.contains("#define NROS_SYSTEM_RMW \"cyclonedds\"\n"),
            "{h}"
        );
        assert!(h.contains("#define NROS_SYSTEM_RMW_CYCLONEDDS\n"), "{h}");
        assert!(!h.contains("NROS_SYSTEM_RMW_ZENOH"), "{h}");

        // No target → `[system].rmw` default.
        let hd = config_h(&sys);
        assert!(hd.contains("#define NROS_SYSTEM_RMW \"zenoh\"\n"), "{hd}");
        assert!(hd.contains("#define NROS_SYSTEM_RMW_ZENOH\n"), "{hd}");

        // Phase 255 Wave 4 — `--rmw xrce` tops the ladder, beating both the
        // image override and `[system].rmw`.
        let hc = config_h_for(&sys, Some("linux"), Some("xrce"));
        assert!(hc.contains("#define NROS_SYSTEM_RMW \"xrce\"\n"), "{hc}");
        assert!(hc.contains("#define NROS_SYSTEM_RMW_XRCE\n"), "{hc}");
    }

    /// Phase 256 Wave 8 — the C `#define NROS_SYSTEM_DOMAIN_ID` / `_LOCATOR`
    /// resolve through the target's override too, matching the build for a
    /// target. The override is the `[host.*]` the image binds (it was
    /// `[deploy.<t>]` until phase-486 W8).
    #[test]
    fn system_config_h_domain_locator_honour_the_host_override() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nlocator=\"tcp/sys:7447\"\n\
             [host.robot]\ndomain_id=7\nlocator=\"tcp/robot:7450\"\n\
             [image.robot]\nboard=\"linux\"\nargs={ host = \"robot\" }\n",
        )
        .unwrap();

        // `--target robot` → both overrides land in the defines.
        let h = config_h_for(&sys, Some("robot"), None);
        assert!(h.contains("#define NROS_SYSTEM_DOMAIN_ID 7u\n"), "{h}");
        assert!(
            h.contains("#define NROS_SYSTEM_LOCATOR \"tcp/robot:7450\"\n"),
            "{h}"
        );

        // No target → `[system]` defaults.
        let hd = config_h(&sys);
        assert!(hd.contains("#define NROS_SYSTEM_DOMAIN_ID 0u\n"), "{hd}");
        assert!(
            hd.contains("#define NROS_SYSTEM_LOCATOR \"tcp/sys:7447\"\n"),
            "{hd}"
        );
    }

    /// Issue 1809 (0.6.0) — EVERY `[deploy.*]` block is refused by name,
    /// naming both halves' homes: the placement fields phase-486 W8a already
    /// refused, and the build fields that parsed with a warning until now.
    #[test]
    fn every_deploy_block_is_refused_naming_its_new_homes() {
        for block in [
            "[deploy.robot]\nkind=\"flash\"\ndomain_id=7\nnodes=[\"/a\"]\n",
            "[deploy.fw]\nkind=\"embedded\"\nboard=\"freertos\"\n",
        ] {
            let e = toml::from_str::<SystemToml>(&format!(
                "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n{block}"
            ))
            .unwrap_err()
            .to_string();
            for want in ["`[deploy]` is retired", "[image.<id>]", "[host.<name>]"] {
                assert!(e.contains(want), "missing {want:?} in: {e}");
            }
        }
    }

    /// 212.E.T1 — fixture bringup w/ 2 Rust components produces the expected
    /// baked tree under `<out>/nros-system/`.
    #[test]
    fn codegen_system_emits_baked_headers_for_zephyr_native_sim() {
        crate::test_support::isolate_model_discovery();
        let dir = scratch_dir("emits_baked_headers_for_zephyr_native_sim");
        write_rust_two_component_workspace(&dir);

        let out = dir.join("build/demo_bringup");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            // phase-459 W5 - this used to pass the host TRIPLE as `--target`,
            // which names no block and is now refused; the system-wide
            // default is what that value always resolved to anyway.
            target: None,
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen runs");

        let bake = out.join("nros-system");
        let header = fs::read_to_string(bake.join("system_config.h")).unwrap();
        assert!(
            header.contains("#define NROS_SYSTEM_DOMAIN_ID 7u"),
            "header: {header}"
        );
        assert!(
            header.contains("#define NROS_SYSTEM_RMW \"zenoh\""),
            "header: {header}"
        );
        assert!(
            header.contains("#define NROS_SYSTEM_RMW_ZENOH"),
            "header: {header}"
        );
        assert!(header.contains("#define NROS_SYSTEM_LOCATOR \"tcp/127.0.0.1:7447\""));
        assert!(header.contains("#define NROS_SYSTEM_COMPONENT_COUNT 2"));
        assert!(header.contains("#define NROS_SYSTEM_COMPONENT_0_NAME \"talker\""));
        assert!(header.contains("#define NROS_SYSTEM_COMPONENT_1_NAME \"listener\""));

        // Phase 258 (Track 2, follow-up): system_main.c (the retired C-baker
        // `_register` entry) is no longer emitted — assert its absence.
        assert!(!bake.join("system_main.c").exists());

        let cargo_stub = fs::read_to_string(bake.join("Cargo.toml")).unwrap();
        assert!(cargo_stub.contains("\"talker_pkg\""));
        assert!(cargo_stub.contains("\"listener_pkg\""));

        let plan = fs::read_to_string(bake.join("nros-plan.json")).unwrap();
        assert!(plan.contains("\"bringup\": \"demo_bringup\""));
        assert!(plan.contains("\"system\": \"demo\""));
        // No block was named, so the plan records no target (the key is
        // skipped when `None`), rather than a triple that named nothing.
        assert!(!plan.contains("\"target\""), "{plan}");
        assert!(plan.contains("\"lang\": \"rust\""));
        // Launch file path recorded from the deploy block.
        // R-code.1 — provenance records the committed model, not the launch file.
        assert!(plan.contains("config/system_model.yaml"));
    }

    /// 212.E.T2 — re-running with identical inputs produces byte-identical
    /// outputs across all emitted files.
    #[test]
    fn codegen_system_idempotent_on_unchanged_input() {
        let dir = scratch_dir("idempotent_on_unchanged_input");
        write_rust_two_component_workspace(&dir);

        let out = dir.join("build/demo_bringup");
        let args = || Args {
            workspace: Some(dir.clone()),
            bringup: None,
            // phase-459 W5 - a triple names no block; see the sibling above.
            target: None,
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        };
        run(args()).expect("first run");

        let bake = out.join("nros-system");
        let snap: Vec<(String, Vec<u8>)> = ["system_config.h", "Cargo.toml", "nros-plan.json"]
            .iter()
            .map(|f| (f.to_string(), fs::read(bake.join(f)).expect("read")))
            .collect();

        run(args()).expect("second run");

        for (name, before) in snap {
            let after = fs::read(bake.join(&name)).expect("read");
            assert_eq!(before, after, "file `{name}` changed across runs");
        }
    }

    /// 212.E.T3 — bringup whose components live entirely outside the cargo
    /// workspace (i.e. C/C++ pkgs) → no Cargo.toml stub emitted.
    #[test]
    fn codegen_system_emits_only_for_rust_components_when_no_rust() {
        let dir = scratch_dir("emits_only_for_rust_when_no_rust");
        write_pure_cpp_workspace(&dir);

        let out = dir.join("build/demo_bringup");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: None,
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen runs");

        let bake = out.join("nros-system");
        assert!(bake.join("system_config.h").exists());
        assert!(!bake.join("system_main.c").exists());
        assert!(
            !bake.join("Cargo.toml").exists(),
            "no Rust components → no Cargo stub"
        );
        assert!(bake.join("nros-plan.json").exists());

        let plan = fs::read_to_string(bake.join("nros-plan.json")).unwrap();
        assert!(
            plan.contains("\"lang\": \"other\""),
            "non-Rust comp tagged: {plan}"
        );
    }

    /// 212.H.7 — `--ahead-of-vendor px4` emits PX4-native `nros_<name>/`
    /// module dirs (CMakeLists.txt + Kconfig + cpp + h) per component, plus
    /// a flat `nros-plan.json` next to them.
    #[test]
    fn codegen_system_ahead_of_vendor_emits_px4_module_dirs() {
        let dir = scratch_dir("ahead_of_vendor_px4_module_dirs");
        write_rust_two_component_workspace(&dir);

        let out = dir.join("build/demo_bringup");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            // phase-459 W5 - `px4` names no block of this bringup and the PX4
            // module emission reads no per-target fact, so no target.
            target: None,
            out: Some(out.clone()),
            ahead_of_vendor: Some(AheadOfVendor::Px4),
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen runs");

        for name in ["talker", "listener"] {
            let mod_dir = out.join(format!("nros_{name}"));
            assert!(mod_dir.is_dir(), "missing {}", mod_dir.display());

            let cmake = fs::read_to_string(mod_dir.join("CMakeLists.txt")).unwrap();
            assert!(
                cmake.contains("px4_add_module("),
                "no px4_add_module: {cmake}"
            );
            assert!(
                cmake.contains(&format!("MODULE modules__nros_{name}")),
                "missing MODULE marker: {cmake}"
            );
            assert!(
                cmake.contains(&format!("MAIN nros_{name}")),
                "missing MAIN marker: {cmake}"
            );
            assert!(
                cmake.contains(name),
                "missing component name reference: {cmake}"
            );

            let kconfig = fs::read_to_string(mod_dir.join("Kconfig")).unwrap();
            assert!(
                kconfig.contains(&format!(
                    "menuconfig MODULES_NROS_{}",
                    name.to_ascii_uppercase()
                )),
                "missing menuconfig: {kconfig}"
            );
            assert!(
                kconfig.contains("default n"),
                "expected default-off: {kconfig}"
            );

            let cpp = fs::read_to_string(mod_dir.join(format!("nros_{name}.cpp"))).unwrap();
            assert!(
                cpp.contains(&format!("int nros_{name}_main(int argc, char *argv[])")),
                "missing main entry: {cpp}"
            );
            assert!(cpp.contains("PX4_INFO("), "missing PX4_INFO: {cpp}");
            assert!(
                cpp.contains("px4_platform_common/module.h"),
                "missing module.h include: {cpp}"
            );

            let h = fs::read_to_string(mod_dir.join(format!("nros_{name}.h"))).unwrap();
            assert!(
                h.contains(&format!("int nros_{name}_main(int argc, char *argv[]);")),
                "missing main decl: {h}"
            );
        }

        let plan = fs::read_to_string(out.join("nros-plan.json")).unwrap();
        assert!(plan.contains("\"target\": \"px4\""), "plan: {plan}");
        assert!(plan.contains("\"name\": \"talker\""), "plan: {plan}");
        assert!(plan.contains("\"name\": \"listener\""), "plan: {plan}");

        // Standard bake still produced.
        assert!(out.join("nros-system/system_config.h").exists());
    }

    /// 212.E.T4 — `--ahead-of-vendor pio` mode emits `library.json` alongside
    /// the standard bake tree.
    #[test]
    fn codegen_system_ahead_of_vendor_emits_pio_library_json() {
        let dir = scratch_dir("ahead_of_vendor_pio_library_json");
        write_rust_two_component_workspace(&dir);

        let out = dir.join("build/demo_bringup");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: None,
            target: None,
            out: Some(out.clone()),
            ahead_of_vendor: Some(AheadOfVendor::Pio),
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen runs");

        let lib = out.join("library.json");
        assert!(lib.exists(), "library.json at {}", lib.display());
        let body = fs::read_to_string(&lib).unwrap();
        assert!(body.contains("\"name\": \"demo_bringup\""), "body: {body}");
        assert!(body.contains("\"srcDir\": \"nros-system\""), "body: {body}");
        // Standard bake still produced.
        assert!(out.join("nros-system/system_config.h").exists());
    }

    // ---- Phase 220.I — bringup-pkg dir → name alias resolver ---------------

    #[test]
    fn bringup_alias_candidates_hyphen_to_underscore() {
        let p = Path::new("/tmp/examples/zephyr/rust/action-client");
        let aliases = bringup_alias_candidates(p);
        assert!(aliases.contains(&"action-client".to_string()));
        assert!(aliases.contains(&"action_client".to_string()));
        assert!(aliases.contains(&"nros_zephyr_action_client".to_string()));
    }

    #[test]
    fn bringup_alias_candidates_no_examples_segment() {
        let p = Path::new("/tmp/scratch/action-client");
        let aliases = bringup_alias_candidates(p);
        assert!(aliases.contains(&"action-client".to_string()));
        assert!(aliases.contains(&"action_client".to_string()));
        // No `examples/<plat>/…` segment → no platform prefix candidate.
        assert!(!aliases.iter().any(|a| a.starts_with("nros_")));
    }

    /// Phase 220.I — invoking `nros codegen-system` with a path whose
    /// basename (`action-client`) does NOT match the bringup-pkg cargo
    /// name (`nros_zephyr_action_client`) still resolves, via either the
    /// `nros_<plat>_<snake>` alias OR dir-identity fallback. Reproduces the
    /// `just zephyr build-fixtures` cyclonedds variant failure.
    #[test]
    fn codegen_system_resolves_zephyr_alias() {
        let dir = scratch_dir("alias_collapsed_zephyr_shape");
        // Lay out a fake `examples/zephyr/rust/action-client/` bringup (a
        // member with a `system.toml` beside its manifest) under a workspace
        // root.
        let plat_dir = dir.join("examples/zephyr/rust");
        let ex_dir = plat_dir.join("action-client");
        fs::create_dir_all(ex_dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            r#"
[workspace]
resolver = "2"
members = ["examples/zephyr/rust/action-client"]
"#,
        )
        .unwrap();
        fs::write(
            ex_dir.join("Cargo.toml"),
            r#"
[package]
name = "nros_zephyr_action_client"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
        )
        .unwrap();
        fs::write(
            ex_dir.join("system.toml"),
            "[system]\nname = \"action_client\"\nrmw = \"cyclonedds\"\ndomain_id = 5\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n",
        )
        .unwrap();
        // R-code.1 — a bringup that declares a `system.toml` bakes from its
        // SystemModel.
        fs::create_dir_all(ex_dir.join("config")).unwrap();
        fs::write(
            ex_dir.join("config/system_model.yaml"),
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {}\n  nodes: {}\n",
        )
        .unwrap();
        fs::write(ex_dir.join("src/lib.rs"), "").unwrap();

        let out = dir.join("build/action-client");
        run(Args {
            workspace: Some(dir.clone()),
            // Reproduce the shim's call: --bringup <abs-path-to-dir>.
            bringup: Some(ex_dir.to_string_lossy().into_owned()),
            // phase-459 W5 - the shim used to synthesise `zephyr-cyclonedds`,
            // which names no block (issue 1312); the block key is `zephyr`.
            target: Some("zephyr".into()),
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("codegen-system resolves dir basename → cargo pkg name via alias");

        let header = fs::read_to_string(out.join("nros-system/system_config.h")).unwrap();
        assert!(
            header.contains("#define NROS_SYSTEM_DOMAIN_ID 5u"),
            "{header}"
        );
        assert!(
            header.contains("#define NROS_SYSTEM_RMW \"cyclonedds\""),
            "{header}"
        );
    }

    /// Phase 220.I — dir-identity fallback: when an example uses an
    /// arbitrary cargo name (e.g. native examples `native-rs-talker`) that
    /// matches none of the alias candidates, the resolver still picks the
    /// right bringup pkg by comparing `manifest_path.parent()` to the
    /// requested dir.
    #[test]
    fn codegen_system_resolves_dir_identity_for_arbitrary_pkg_name() {
        let dir = scratch_dir("alias_dir_identity_arbitrary_name");
        let ex_dir = dir.join("examples/linux/rust/talker");
        fs::create_dir_all(ex_dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            r#"
[workspace]
resolver = "2"
members = ["examples/linux/rust/talker"]
"#,
        )
        .unwrap();
        fs::write(
            ex_dir.join("Cargo.toml"),
            r#"
[package]
name = "native-rs-talker"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
        )
        .unwrap();
        fs::write(
            ex_dir.join("system.toml"),
            "[system]\nname = \"talker\"\nrmw = \"zenoh\"\ndomain_id = 11\n\n\
             [image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        // R-code.1 — a bringup that declares a `system.toml` bakes from its
        // SystemModel.
        fs::create_dir_all(ex_dir.join("config")).unwrap();
        fs::write(
            ex_dir.join("config/system_model.yaml"),
            "meta:\n  version: 1\nstructure:\n  scopes:\n    /: {}\n  nodes: {}\n",
        )
        .unwrap();
        fs::write(ex_dir.join("src/lib.rs"), "").unwrap();

        let out = dir.join("build/talker");
        run(Args {
            workspace: Some(dir.clone()),
            bringup: Some(ex_dir.to_string_lossy().into_owned()),
            target: Some("linux".into()),
            out: Some(out.clone()),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect("dir-identity fallback resolves arbitrary cargo name");
        let header = fs::read_to_string(out.join("nros-system/system_config.h")).unwrap();
        assert!(
            header.contains("#define NROS_SYSTEM_DOMAIN_ID 11u"),
            "{header}"
        );
    }

    /// Phase 220.I — when the path doesn't match any alias AND no bringup
    /// pkg lives in that dir, the error message lists the alias candidates
    /// tried (not just the canonical name) so users know how to rename.
    #[test]
    fn codegen_system_path_mismatch_error_lists_aliases_tried() {
        let dir = scratch_dir("alias_error_lists_candidates");
        // Workspace with one bringup pkg that DOES NOT match the dir we'll
        // probe — so the resolver exhausts all aliases + dir-identity.
        write_rust_two_component_workspace(&dir);
        let bogus = dir.join("examples/zephyr/rust/something-else");
        fs::create_dir_all(&bogus).unwrap();

        let err = run(Args {
            workspace: Some(dir.clone()),
            bringup: Some(bogus.to_string_lossy().into_owned()),
            target: None,
            out: Some(dir.join("build/out")),
            ahead_of_vendor: None,
            file: None,
            exec: None,
            rmw: None,
            dotconfig: None,
            levels_dir: None,
            validate_levels: false,
            model: None,
            for_entry: None,
            nano_ros_path: None,
        })
        .expect_err("expected resolver to fail");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("tried aliases"),
            "error should list aliases tried, got: {msg}"
        );
        assert!(msg.contains("something-else"), "msg: {msg}");
        assert!(msg.contains("something_else"), "msg: {msg}");
        assert!(
            msg.contains("nros_zephyr_something_else"),
            "msg should include platform-prefixed alias: {msg}"
        );
    }
}
