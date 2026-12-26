//! `nros ws …` — workspace-level msg-pkg surface.
//!
//! Phase 210.B.3 + 210.D.1 (locked design). Subcommands:
//!
//! * `env` — print shell export for `NROS_INTERFACE_SEARCH_PATH`.
//! * `list` / `status` / `clean` / `doctor` — workspace msg-pkg utilities.
//!
//! The codegen + `[patch.crates-io]` writer — once a `sync` subcommand here —
//! was promoted to the top-level `nros sync` (phase-265 W5); its implementation
//! is [`run_sync`], still in this module, dispatched from `Cmd::Sync`.
//!
//! **Dual-mode (`cargo`-style):** every subcommand works on BOTH layouts —
//! a multi-pkg colcon workspace (`<root>/src/<pkg>/package.xml`) AND a
//! single standalone pkg (`<root>/package.xml`). Detection runs at command
//! time:
//!
//!   * **colcon-mode** iff `<root>/src/` exists AND at least one
//!     immediate subdir contains `package.xml`.
//!   * **single-pkg mode** iff `<root>/package.xml` exists and the colcon
//!     check fails.
//!
//! Mirrors `cargo build` which works at either a workspace root or a
//! standalone pkg dir without special arg.
//!
//! See `docs/roadmap/phase-210-ros-convention-codegen.md` for the
//! full design (patch authority detection, colcon-shape build dir,
//! the chicken-egg motivation for a pre-cargo sync step).

use crate::atomic_file::atomic_write;
use cargo_nano_ros::provider_scan;
use clap::{Args as ClapArgs, Subcommand, ValueEnum};
use eyre::{Result, WrapErr, bail, eyre};
use rosidl_bindgen::ament::Package;
use rosidl_codegen::RosEdition;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub command: Sub,
}

#[derive(Debug, Subcommand)]
pub enum Sub {
    /// Print shell export adding <dir> (default `./src`) to
    /// `NROS_INTERFACE_SEARCH_PATH`. `eval "$(nros ws env)"`.
    #[command(hide = true)]
    Env(EnvArgs),

    /// List discovered msg + rust-consumer pkgs in the workspace (or
    /// single pkg). Prints kind, name, dir per row.
    // Phase 210.F.3.
    // RFC-0117 D5: the old spelling of `nros list`.
    #[command(hide = true)]
    List(ListArgs),

    /// Freshness check — non-fatal sibling of `sync --check`. Prints a
    /// one-line summary of `n up-to-date / n stale / n missing`.
    Status(StatusArgs),

    /// Remove `generated/` + the auto-managed
    /// `[patch.crates-io]` block from each Rust consumer's patch authority
    /// Cargo.toml. Leaves user-written sections alone.
    // RFC-0117 D5: the old spelling of `nros clean`.
    #[command(hide = true)]
    Clean(CleanArgs),

    /// Lint workspace pkgs: warn on missing `<member_of_group>
    /// rosidl_interface_packages</member_of_group>` markers, malformed
    /// `package.xml`, stale patch blocks. Mirrors the sync detection.
    Doctor(DoctorArgs),

    /// Write the central `<checkout>/nros-patch.toml` and nothing else.
    ///
    /// Leaf `.cargo/config.toml` files reach the universal-trio patches
    /// through one `include = ["…/nros-patch.toml"]` line, and a missing
    /// `include` target is a hard cargo error during manifest parse. This
    /// writes that file without a full `nros sync`, for a build of standalone
    /// leaves that has no workspace to sync.
    ///
    /// This is the same writer `sync` calls: the patch table must agree with
    /// sync's byte for byte or the leaves resolve against different crates.
    // Issue 1038. 47 tracked leaf `.cargo/config.toml` files reach the
    // universal-trio patches through one `include` line, and a missing target
    // fails four frames deep, naming neither the leaf nor `nros sync`. Until
    // now the only thing that wrote that file was a full `nros sync`, which
    // needs a workspace; a lane building only STANDALONE leaves has no
    // workspace to sync, so it got the file by side effect from whichever
    // neighbouring lane happened to build workspace fixtures first.
    // `threadx-riscv64` is the one lane with no such neighbour, which is why
    // it is the one that failed. Not a second spelling of the content.
    //
    // Hidden: a build-system seam, like `model-dims`.
    #[command(name = "central-patch", hide = true)]
    CentralPatch(CentralPatchArgs),

    /// Print the `execution.tasks` dim keys a committed SystemModel declares,
    /// one per line, sorted.
    ///
    /// Uses the same extraction as the sync-time guard. Reads a file; needs
    /// no ROS.
    // Issue 0380. Hidden: a build-system seam, same role as
    // `codegen-fingerprint`. It exists so `scripts/check-model-dims.sh` can ASK
    // for the dim set instead of re-parsing YAML in shell — the extraction that
    // the sync-time guard uses stays the only implementation.
    #[command(name = "model-dims", hide = true)]
    ModelDims(ModelDimsArgs),

    /// Write the host stand-in for a device-only library: a C source whose
    /// functions trap, a version script, and the symbols no stub can stand in
    /// for.
    // Issue 3030. Hidden: a build-system seam, called by
    // `nano_ros_device_link_libraries` on the metadata probe's host build.
    #[command(name = "device-stub", hide = true)]
    DeviceStub(DeviceStubArgs),

    /// The old spelling of `nros router config`, which the `nros_zenoh_tools`
    /// command package provides. Runs that package with the arguments
    /// unchanged.
    // phase-516 W1b, RFC-0074 enforcement point 1; moved to a command package
    // by phase-527 W5 (RFC-0119 D8). Hidden: the extension verb is the
    // spelling to learn.
    #[command(
        name = "router-config",
        hide = true,
        disable_help_flag = true,
        disable_version_flag = true
    )]
    RouterConfig(crate::cmd::extension::AliasArgs),

    // phase-341's `check-board-projections` verb lived here. RETIRED by
    // phase-445 W6 with the per-leaf `.cargo/nros-board.toml` projection it
    // checked: the board's `cargo_config` now reaches a leaf through the
    // generated `build/<image>/nros-cargo.toml` (RFC-0098 D1), which is
    // rewritten on every sync and every build, so there is no committed mirror
    // left to drift.
    /// Print one deploy's resolved board facts and site config as `KEY=VALUE`
    /// lines, for whoever is about to invoke cargo.
    ///
    /// The delivery seam: cargo config is discovered from the invocation CWD
    /// upward and corrosion runs cargo from the workspace root, so a leaf's own
    /// `.cargo/config.toml` never reaches a workspace member. The process
    /// environment does, and its owner is the invoker (cmake, `just`, west).
    // phase-351 W5.
    #[command(name = "board-facts", hide = true)]
    BoardFacts(crate::cmd::board_facts::BoardFactsArgs),

    /// The entity facts an image's archive build hands cargo (`KEY=VALUE`).
    #[command(name = "entity-facts", hide = true)]
    EntityFacts(crate::cmd::image_entity_facts::EntityFactsArgs),

    /// Seed `<dir>/Cargo.lock` from the registry pin set the index names.
    ///
    /// For an invoker that runs cargo in a leaf itself (the fixture builder),
    /// so its first resolve starts from the pins exactly as `nros build`'s
    /// does. An existing lock in a checkout is moved back onto the pins, as
    /// `nros build` moves it: a persistent tree otherwise never sees a pin
    /// move. Prints what it did.
    // phase-485 W2 (RFC-0104 D3); moving an existing lock is issue 1937.
    #[command(name = "seed-lock", hide = true)]
    SeedLock(SeedLockArgs),

    /// Write (or, with `--check`, only report) the `# nros-managed` message
    /// rows of every Rust package.
    ///
    /// Works on a workspace or a single-package leaf: the step `nros sync` and
    /// `nros build` both run, without codegen. For a script that drives cargo
    /// itself after editing a `package.xml`, and for checking a tree is
    /// already in that state.
    // phase-517 W8.
    #[command(name = "managed-deps", hide = true)]
    ManagedDeps(ManagedDepsArgs),

    /// Check, after the build, that the locks a plain `cargo` resolved hold
    /// to the pin set.
    ///
    /// The same check `nros build` makes on its own roots. Every registry
    /// entry must be pinned at its version. With `--complete`, every
    /// `locks/leaf-only-pins.toml` entry must also be resolved by one of the
    /// roots, which is only a fair question when they are every leaf.
    // Issue 1937.
    #[command(name = "check-lock", hide = true)]
    CheckLock(CheckLockArgs),

    /// Print a single-package leaf's deployment from its `system.toml`, as
    /// `KEY=VALUE` lines.
    ///
    /// The deployment is the board, RMW, domain, network identity, and the
    /// C/C++ deploy token. The seam for a build system that cannot link the
    /// reader: the C/C++ `find_package(nano_ros)` asks this before it imports
    /// nano-ros. The answer is `nros_orchestration_ir::leaf_system`'s, the same
    /// reader `nros::main!` and `nros sync` use.
    // phase-445 W3 (RFC-0098 D3/D5).
    #[command(name = "leaf-system", hide = true)]
    LeafSystem(crate::cmd::leaf_system::LeafSystemArgs),

    /// Print a bringup's default session RMW file for one backend, checked.
    ///
    /// Prints `NROS_RMW_CONFIG_FILE=<path>` and
    /// `NROS_RMW_CONFIG_FORMAT=<format>` (nothing when there is none). The
    /// seam for the CMake road, which bakes the file but must not encode how
    /// it is found: `[image.<id>] rmw_config`, `[system] rmw_config`, then the
    /// backend's conventional file, by the same rule `nros sync` checks.
    // RFC-0109 D6 (phase-514 W3b).
    #[command(name = "rmw-config", hide = true)]
    RmwConfig(RmwConfigArgs),

    /// Write a bridged `[[domain]]`'s RMW session properties as a C header.
    ///
    /// For a hand-written multi-session C/C++ caller: its RMW file lowered on
    /// the host, the same answer `nros sync` writes into `nros-bridge.toml`
    /// for a Rust image. Writes `static const <type> <symbol>[N]` and
    /// `<symbol>_LEN` to `--out`, and prints `NROS_RMW_CONFIG_FILE=<path>`
    /// (the source, for a build's re-run edge). CMake:
    /// `nros_session_properties_header()`.
    // Issue 2123; host lowering is RFC-0109 D8.
    #[command(name = "session-properties", hide = true)]
    SessionProperties(SessionPropertiesArgs),

    /// Print the QEMU `-nic` value for a leaf's image.
    ///
    /// Built from its `[image.<id>.run] nic` (SLIRP, bridge or TAP), the board's NIC
    /// `--model`, the image's MAC. An image that states no network gets QEMU's
    /// own user-mode network; one on a physical-only network (no `nic`) is
    /// refused, because no emulated image can join it.
    ///
    /// For a launcher that cannot link the resolver (a `just` recipe, a
    /// container entrypoint). `nros_tests` renders the same value from the
    /// resolved file with the same function.
    // phase-497 W3 (RFC-0103 D10a).
    #[command(name = "qemu-nic")]
    QemuNic(crate::cmd::leaf_system::QemuNicArgs),

    /// Compose this image's declared entities into an inventory and derive
    /// `NROS_EXECUTOR_MAX_CBS` from it.
    ///
    /// Reads the image's `nano_ros_node_register(... ENTITIES …)`
    /// declarations: a launch file names a node and never says what that node
    /// wires; the register call does.
    ///
    /// Prints the env transport (`KEY=VALUE`) on stdout — the same carrier and
    /// the same reason as `board-facts` — and optionally
    /// writes the canonical JSON and the `include()`able CMake projection.
    ///
    /// REFUSES, printing nothing, when any component in the image declared no
    /// entities: a partial inventory derives a slot count smaller than the
    /// image needs, and a short `MAX_CBS` fails entity creation at boot.
    // phase-403 W9 (issue 0965). The sibling question to the retired
    // `entity-facts` (phase-486), asked of a source that can answer it.
    // `entity-facts` read the resolved SystemModel and abstained on every one
    // in this tree, because a launch file names a node and never says what
    // that node wires; the register call does.
    #[command(name = "entity-inventory", hide = true)]
    EntityInventory(crate::cmd::entity_inventory::EntityInventoryArgs),

    /// Run an entry's own native binary to record a census of what the code
    /// actually creates, node by node.
    ///
    /// The model roads read the resolved model and `entity-inventory` reads
    /// what the components declare; a census is evidence that a declaration is
    /// true. The entry's hosted boot funnel, run with `NROS_CENSUS_OUT` set,
    /// writes what crossed the ABI and exits where it would have spun.
    ///
    /// Native only, by construction and not by policy: the switch is read in
    /// the hosted boot funnel, the one place with the `env` capability, which
    /// no RTOS board has.
    // phase-463 W2 (issue 1419). The third question in the family above, asked
    // of the only source that can answer it: both other roads read
    // declarations, and nothing in the tree checked that a declaration is
    // true.
    #[command(name = "entity-census", hide = true)]
    EntityCensus(crate::cmd::entity_census::EntityCensusArgs),

    /// Read back the sizing descriptor `nros sync` wrote for an entry.
    ///
    /// The descriptor is `<build>/nros/sizing/<entry>.toml`.
    ///
    /// The READ side of the one artifact every backend sizes from. A Rust build
    /// script links `nros-sizing-descriptor` and needs no verb; cmake cannot,
    /// so it asks here and gets an `include()`able projection
    /// (`--output-cmake`). Plain stdout is the human report, refusals included.
    ///
    /// A missing descriptor is an error, not an empty answer: the caller named
    /// a path, and "it wasn't there so I said nothing" is a silent default.
    // phase-454 W4 (RFC-0100 D4). The silent default is what RFC-0100 D6
    // exists to forbid.
    #[command(name = "sizing-descriptor", hide = true)]
    SizingDescriptor(crate::cmd::sizing_descriptor::SizingDescriptorArgs),

    /// Print a standalone Zephyr Rust leaf's derived sizes, for the west
    /// configure that builds it.
    ///
    /// Writes the entity-inventory fragment the
    /// module's knob resolver loads (C lane) and the sizing descriptor named to
    /// cargo (Rust lane), both from ONE inventory over the leaf's probe
    /// sidecars. Prints `NROS_SIZING_DESCRIPTOR=<path>` and one `input <path>`
    /// line per file read; prints nothing for a directory that is not such a
    /// leaf.
    // Issue 1662.
    #[command(name = "west-leaf-sizing", hide = true)]
    WestLeafSizing(crate::cmd::west_leaf_sizing::WestLeafSizingArgs),

    /// Derive message-bound knobs from JSON bound tables, as the Rust twin of
    /// `nros_derive_message_bound_knobs`.
    ///
    /// `nros build` seeds the west road's bound fragment with the same
    /// composer; this verb lets the cmake suite compare the two.
    // phase-439 W6.
    #[command(name = "message-bound-knobs", hide = true)]
    MessageBoundKnobs(crate::cmd::message_bound_knobs::MessageBoundKnobsArgs),

    /// List packages that announce a provision, across the search path.
    ///
    /// A provision is
    /// `<export><nano_ros_provides kind="rmw" name="zenoh"/></export>`.
    ///
    /// The search path is an ordered list of roots, and this is where you read
    /// it: the nano-ros tree, this workspace, then
    /// `[workspace] package_paths` from `<ws>/nros.toml`, then
    /// `NROS_PACKAGE_PATH`. Each root prints with its origin, a MISSING marker
    /// when it is not a directory, and each provision prints what it shadows.
    ///
    /// Source-time discovery: nano-ros builds per-target static objects for
    /// RTOS targets with no dynamic linking, so there is no install step for
    /// an ament index to live in. The scan reads only `package.xml`; a
    /// provider's descriptor is read only when it is the one selected.
    ///
    /// Use it to see which backends you can pick and where they came from,
    /// and to explain a shadowed provider.
    // phase-348 W1; the ordered search path is phase-420 W6. Visible rather
    // than hidden, unlike the gate seams above: "which backends can I pick,
    // and where did they come from" is a question a user asks, and it is the
    // answer to a shadowed-provider surprise.
    #[command(name = "providers", hide = true)]
    Providers(ProvidersArgs),

    /// Print where interface packages are looked for, in order, and why each
    /// place is on the list. The first place that has a package decides.
    // RFC-0152 D2.
    #[command(name = "interface-paths")]
    InterfacePaths(InterfacePathsArgs),

    /// Print the workspace's packages in dependency order, one per line.
    ///
    /// A build configures each after everything it depends on. Derived from
    /// `package.xml`'s existing `<depend>` tags.
    ///
    /// Ties break by name, so the order is reproducible across machines. A
    /// dependency cycle is an error naming every package on it.
    // phase-348 W4. Derived from `<depend>`, not a second dependency
    // declaration: the file is already parsed by the discovery scan, and a
    // second source of the same fact is the defect the provider index guards
    // against, one level up.
    #[command(name = "order", hide = true)]
    Order(OrderArgs),

    /// Lower one declared RMW name to the build facts its descriptor declares.
    ///
    /// Uses the same provider scan as `providers`, so a backend's
    /// `nros-rmw.toml` is what cmake builds from. An unknown name means no
    /// provider on the search path announced it.
    // phase-439 W4 (RFC-0094 D5). This is the seam that makes a backend's
    // `nros-rmw.toml` load-bearing. `cmake/NanoRosRmwDispatch.cmake` used to be
    // GENERATED from the table baked into this binary — an `if/elseif` chain
    // over the four backends in one checkout, with an `else()` `FATAL_ERROR`
    // naming a closed set. So an out-of-tree provider that
    // `providers --resolve rmw:acme` found was then reported unknown by the
    // very next step (issue 1214). cmake now ASKS, exactly as
    // `nano_ros_load_providers` does, and an unknown name is "no provider
    // announced this" rather than "not one of the four we compiled".
    #[command(name = "rmw-dispatch", hide = true)]
    RmwDispatch(RmwDispatchArgs),
}

#[derive(Debug, ClapArgs)]
pub struct RmwDispatchArgs {
    /// The declared RMW name — canonical (`zenoh`) or any announced alias
    /// (`rmw-zenoh`). Omit it with `--known`.
    pub name: Option<String>,

    /// Workspace to scan as the second search root. Defaults to the cwd.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// nano-ros source tree to scan as the FIRST search root.
    #[arg(long)]
    pub nano_ros_root: Option<PathBuf>,

    /// Read this provider index instead of scanning. Same identity rule as
    /// `providers --index`: an index built for other roots is rejected.
    #[arg(long, value_name = "PATH")]
    pub index: Option<PathBuf>,

    /// Scan, and leave the index current for the next reader.
    #[arg(long, value_name = "PATH", conflicts_with = "index")]
    pub write_index: Option<PathBuf>,

    /// Emit `KEY<TAB>VALUE` rows cmake can read with `string(REPLACE)`.
    ///
    /// The cmake seam, same shape and same reason as `providers --lines`:
    /// cmake has no JSON parser, and a second parser of the descriptor would
    /// drift.
    // A second parser of the descriptor is the drift class this wave
    // (phase-439 W4) exists to delete.
    #[arg(long)]
    pub lines: bool,

    /// List every rmw name a provider on the search path announces, instead of
    /// dispatching one. This is what feeds `NROS_RMW_KNOWN`.
    #[arg(long)]
    pub known: bool,
}

#[derive(Debug, ClapArgs)]
pub struct OrderArgs {
    /// Workspace to scan. Defaults to the cwd. Scanned as a single root — this
    /// is about build order WITHIN one workspace, so the nano-ros tree is not
    /// part of it.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// Print `name<TAB>dir` instead of a path per line.
    #[arg(long)]
    pub lines: bool,

    /// Restrict the output to these package dirs (relative to the workspace),
    /// preserving dependency order. The cmake seam: a workspace still chooses
    /// its SUBDIRS *set* — platform filtering is a selection, not a dependency
    /// — and asks only for that set to be ORDERED.
    #[arg(long = "subdir", value_name = "DIR")]
    pub subdirs: Vec<PathBuf>,
}

#[derive(Debug, ClapArgs)]
pub struct ProvidersArgs {
    /// Workspace to scan as the second search root. Defaults to the cwd.
    ///
    /// Also the directory `<ws>/nros.toml` is read from, and the directory a
    /// relative `package_paths` / `NROS_PACKAGE_PATH` entry resolves against.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// nano-ros source tree to scan as the FIRST search root. Defaults to the
    /// monorepo containing the workspace, else the one containing this `nros`
    /// binary.
    #[arg(long)]
    pub nano_ros_root: Option<PathBuf>,

    /// Only list provisions of this kind (`rmw`, `board`, `platform`, …).
    #[arg(long)]
    pub kind: Option<String>,

    /// Emit JSON rather than a table.
    #[arg(long)]
    pub json: bool,

    /// Emit one TAB-separated row per provision:
    /// `kind<TAB>name<TAB>package<TAB>root_index<TAB>dir`.
    ///
    /// The cmake seam — cmake has no JSON parser, so it ASKS for a shape it can
    /// read with `string(REPLACE)`. Same role as `ws model-dims`: there is never
    /// a second parser of the index to drift from this one.
    #[arg(long, conflicts_with = "json")]
    pub lines: bool,

    /// Scan, then write the result to this path as a reusable index.
    // phase-348 W3.
    #[arg(long, value_name = "PATH")]
    pub write_index: Option<PathBuf>,

    /// Read this index instead of scanning. Errors if it is missing, of an
    /// unknown version, or was built for a different search path — an index for
    /// other roots is WRONG rather than stale, and serving it would answer a
    /// question nobody asked.
    #[arg(long, value_name = "PATH", conflicts_with = "write_index")]
    pub index: Option<PathBuf>,

    /// Rescan and compare against this index; exit non-zero listing every
    /// difference. The safety net a file watch cannot provide: a package.xml
    /// that did not exist when the index was written is in nobody's watch list.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["index", "write_index"])]
    pub check_index: Option<PathBuf>,

    /// Resolve one `<kind>:<name>` and report the winner plus everything it
    /// shadows.
    ///
    /// Exits non-zero on ambiguity or an unknown name. This is the answer to
    /// "why is my patched backend not being used": a later search root
    /// overlays an earlier one, and the loser is named rather than silently
    /// dropped.
    // phase-348 W5.
    #[arg(long, value_name = "KIND:NAME")]
    pub resolve: Option<String>,

    /// `--base-paths`, as on `nros build`, `nros list` and `nros sync`: list
    /// the providers the search path holds with these as its source roots.
    // phase-527 W2d.
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,
}

#[derive(Debug, ClapArgs)]
pub struct ModelDimsArgs {
    /// Path to a committed `system_model.yaml`.
    pub model: PathBuf,
}

#[derive(Debug, ClapArgs)]
pub struct DeviceStubArgs {
    /// The device library, a shared object in the device's sysroot.
    pub library: PathBuf,
    /// Where to write `stub.c`, `stub.map` and `unstubbable.txt`.
    #[arg(long)]
    pub out_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Shell {
    /// POSIX-shell `export VAR=…` (bash/zsh/sh).
    Posix,
    /// Fish-shell `set -gx VAR …`.
    Fish,
}

#[derive(Debug, ClapArgs)]
pub struct InterfacePathsArgs {
    /// The workspace, or a package configured on its own. Defaults to the
    /// current directory.
    pub workspace: Option<PathBuf>,

    /// Also print every package the list resolves, with its directory.
    #[arg(long)]
    pub packages: bool,

    /// Emit JSON rather than text.
    #[arg(long)]
    pub json: bool,

    /// `--base-paths`, as `nros build` takes it.
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,
}

/// The whole list for `workspace`: its own roots, what the user exported, the
/// ament prefixes and the bundled packages.
pub(crate) fn interface_paths_for(
    workspace: &Path,
    base_paths: &[PathBuf],
) -> Vec<cargo_nano_ros::interface_paths::InterfacePath> {
    let roots = workspace_interface_paths(workspace, base_paths).unwrap_or_default();
    let exported = crate::cmd::configure::user_interface_search_path()
        .map(|v| v.to_string_lossy().into_owned());
    // search-path-edge: the ament half of the list, read where it is composed.
    let ament = std::env::var("AMENT_PREFIX_PATH").ok();
    cargo_nano_ros::interface_paths::interface_paths(roots, exported.as_deref(), ament.as_deref())
}

fn run_interface_paths(args: InterfacePathsArgs) -> Result<()> {
    let ws = match args.workspace {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("resolving the current directory")?,
    };
    let paths = interface_paths_for(&ws, &args.sources.base_paths);
    let packages = args
        .packages
        .then(|| cargo_nano_ros::interface_paths::packages(&paths));
    if args.json {
        let mut doc = serde_json::json!({ "paths": paths });
        if let Some(found) = &packages {
            let rows: Vec<_> = found
                .iter()
                .map(|(name, at)| {
                    serde_json::json!({ "name": name, "dir": at.dir, "origin": at.origin, "copies": at.copies })
                })
                .collect();
            doc["packages"] = rows.into();
        }
        println!("{}", serde_json::to_string_pretty(&doc)?);
        return Ok(());
    }
    for (i, p) in paths.iter().enumerate() {
        let missing = if p.dir.is_dir() {
            ""
        } else {
            "; not a directory"
        };
        println!(
            "{}. {}  ({}{missing})",
            i + 1,
            p.dir.display(),
            p.origin.reason()
        );
    }
    for (name, at) in packages.iter().flatten() {
        println!("{name}  {}", at.dir.display());
        for other in at.copies.iter().skip(1) {
            println!(
                "{name}  {}  (a second copy: refused when used)",
                other.display()
            );
        }
    }
    Ok(())
}

#[derive(Debug, ClapArgs)]
pub struct EnvArgs {
    /// Workspace root containing pkg subdirs with `package.xml`. Defaults
    /// to `./src` (the colcon-standard layout).
    pub workspace: Option<PathBuf>,

    /// Output shell flavour.
    #[arg(long, value_enum, default_value = "posix")]
    pub shell: Shell,
}

#[derive(Debug, Clone, ClapArgs)]
pub struct SyncArgs {
    /// Workspace root (the dir containing `src/`). Defaults to cwd.
    pub workspace: Option<PathBuf>,

    /// Output dir for the generated message crates, relative to the
    /// workspace. Models and other sync output stay under `build/`.
    // Phase 212 convention is `generated/`. Not colcon's `--build-base`, which
    // names all build output; this one names only the generated crates, so it
    // carries its own name (RFC-0117 D4). `--build-dir` stays as a hidden
    // alias so existing callers keep working.
    #[arg(
        long = "generated-base",
        alias = "build-dir",
        value_name = "DIR",
        default_value = "generated"
    )]
    pub build_dir: PathBuf,

    /// ROS 2 edition (`humble` | `iron` | `jazzy`).
    ///
    /// When omitted, inherits `[system].ros_edition` from a `system.toml` at
    /// the workspace root, else `humble`.
    // RFC-0056 W2b auto-lowering.
    #[arg(long)]
    pub ros_edition: Option<String>,

    /// Single-package leaf only: sync for this `[image.<id>]`.
    ///
    /// Covers its adapter crate, its `build/<id>/nros-cargo.toml`, and message
    /// codegen for its ROS edition. A leaf may declare one image per RMW and
    /// edition; without this flag the leaf's own rule applies (one image, or
    /// `[system] default_images`).
    // Issue 1305.
    #[arg(long, value_name = "ID", add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::images))]
    pub image: Option<String>,

    /// Don't write — just print what would happen.
    #[arg(long)]
    pub dry_run: bool,

    /// Exit non-zero if any patch block is missing or stale (CI hook;
    /// also used by `nros ws status`).
    #[arg(long)]
    pub check: bool,

    /// Verbose codegen output.
    #[arg(short, long)]
    pub verbose: bool,

    /// nano-ros source tree to scan as the FIRST provider search root.
    ///
    /// The same root every provider lookup reads, so the provider index this
    /// writes is the one later commands read.
    // Same flag and same meaning as `nros dev ws providers --nano-ros-root` —
    // see `provider_search_path`, which exists because two spellings of the
    // root list make every read "built for other roots". `DIR`, not the
    // field's name: `NANO_ROS_ROOT` is a retired cmake spelling.
    #[arg(long, value_name = "DIR")]
    pub nano_ros_root: Option<PathBuf>,

    /// `--base-paths`: the same flag, with the same meaning, as on `nros
    /// build` and `nros list` — the source roots the provider index is built
    /// over. The nano-ros underlay and `NROS_PACKAGE_PATH` stay.
    // Issue 0646 introduced the flag here; phase-527 W2d gave it one meaning.
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,

    /// Skip the provider index entirely (`<ws>/build/nros/providers.json`).
    ///
    /// The index is a CACHE for later commands, not an input to this sync, so a
    /// caller that will not read it can skip the scan outright. Same shape as
    /// `--no-metadata` above: name the expensive optional step and let the
    /// caller decline it.
    #[arg(long)]
    pub no_provider_index: bool,

    /// Write resolved SystemModels here instead of into each bringup's
    /// `config/`.
    ///
    /// This makes them build output rather than committed source. Consumers
    /// find them through the same search order
    /// (`nros_orchestration_ir::model_location`): export `NROS_MODEL_DIR` to
    /// the same path for the build.
    // phase-330 W4 (RFC-0063).
    #[arg(long)]
    pub model_dir: Option<PathBuf>,

    /// Skip the source-metadata refresh.
    ///
    /// The refresh compiles a host probe per Node pkg, which is the slow part of a cold sync; skipping
    /// it leaves any existing sidecars untouched and makes bakes fall back to
    /// the SystemModel's entity lower bound.
    // phase-307 W2.
    #[arg(long)]
    pub no_metadata: bool,

    /// Probe again every component whose probe failed on an earlier sync.
    ///
    /// A failure is remembered (`<node>.json.unprobeable` beside the sidecar)
    /// until the package, the runtime or the CLI changes. Use this when the
    /// cause was elsewhere, such as an installed ROS package or the toolchain.
    // #5499.
    #[arg(long, conflicts_with = "no_metadata")]
    pub reprobe: bool,

    /// The nano-ros SDK root the probes and board lookups read.
    ///
    /// Defaults to a walk-up from the workspace, then this `nros` binary's own
    /// SDK root. It adds nothing to the patch block: the canonical shape
    /// carries nros-* runtime crates as path-deps in the user's own
    /// `[dependencies]`, so duplicating them there triggers cargo's "patch
    /// unused" warnings.
    // The default ladder is RFC-0103 D6; the canonical shape is Phase 212's.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    // phase-530 W1, Ruling R13.
    /// Never touch the network. Passed to the `cargo update --workspace`
    /// that prunes a single-package leaf's freshly seeded `Cargo.lock`, the
    /// one step of a sync that resolves crates.
    #[arg(long)]
    pub offline: bool,

    /// Ruling R45 — the interface search path this sync resolves interface
    /// packages over: an ARGUMENT, set by configure from its one derivation
    /// (`configure::interface_search_path_for`), never a process variable.
    #[arg(skip)]
    pub interface_search_path: Option<std::ffi::OsString>,

    /// Issue 2467 — the Zephyr west workspace the caller named
    /// (`nros build --zephyr-workspace`), carried into the configure that
    /// `nros build` runs first so its planning and preflight resolve the same
    /// Zephyr the build will. Not a sync flag and not a digest input: it says
    /// where a toolchain is, not what configure writes. `None`: the ladder
    /// (`$ZEPHYR_BASE`, `$NROS_ZEPHYR_WORKSPACE`, the store workspace).
    #[arg(skip)]
    pub zephyr_workspace: Option<PathBuf>,
}

#[derive(Debug, ClapArgs)]
pub struct ListArgs {
    /// Workspace root (cwd or first ancestor containing `src/`). Defaults
    /// to cwd.
    pub workspace: Option<PathBuf>,

    /// List in build order, as `colcon list -t`. Default: sorted.
    ///
    /// This and every flag below switch the listing to `colcon list`'s:
    /// one `name<TAB>path<TAB>(type)` line per package, found the way
    /// `nros build` finds them.
    #[arg(short = 't', long)]
    pub topological_order: bool,

    /// Print only each package's name, as `colcon list -n`.
    #[arg(short = 'n', long, conflicts_with = "paths_only")]
    pub names_only: bool,

    /// Print only each package's path, as `colcon list -p`.
    #[arg(short = 'p', long)]
    pub paths_only: bool,

    /// Print one JSON object: each package `nros build` would discover and
    /// select, with its path and build type (the `colcon list` view).
    #[arg(long, conflicts_with_all = ["names_only", "paths_only"])]
    pub json: bool,

    /// Which packages, as `nros build` selects them.
    #[command(flatten)]
    pub selection: crate::cmd::build::SelectionArgs,
}

impl ListArgs {
    /// Whether any `colcon list` flag was given.
    fn colcon_shape(&self) -> bool {
        let s = &self.selection;
        self.topological_order
            || self.names_only
            || self.paths_only
            || !s.selection().is_empty()
            || !s.sources.base_paths.is_empty()
    }
}

#[derive(Debug, ClapArgs)]
pub struct StatusArgs {
    pub workspace: Option<PathBuf>,
    #[arg(long, default_value = "generated")]
    pub build_dir: PathBuf,
}

#[derive(Debug, ClapArgs)]
pub struct CleanArgs {
    pub workspace: Option<PathBuf>,
    #[arg(long, default_value = "generated")]
    pub build_dir: PathBuf,
    /// Don't write — just print what would be removed.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, ClapArgs)]
pub struct ManagedDepsArgs {
    /// Workspace root or single-package leaf (default: the current directory).
    pub workspace: Option<PathBuf>,
    #[arg(long, default_value = "generated")]
    pub build_dir: PathBuf,
    /// Write nothing; exit non-zero if any manifest would change.
    #[arg(long)]
    pub check: bool,
}

fn run_managed_deps(a: ManagedDepsArgs) -> Result<()> {
    let (ws_root, scan, build_root) = scan_for_query(a.workspace.as_deref(), &a.build_dir)?;
    let search = crate::cmd::configure::interface_search_path_for(&ws_root, &[]);
    let changed = write_managed_msg_deps(&scan, search.as_deref(), &build_root, a.check)?;
    for m in &changed {
        let verb = if a.check { "would change" } else { "wrote" };
        println!("managed-deps: {verb} {}", m.display());
    }
    if a.check && !changed.is_empty() {
        bail!(
            "{} manifest(s) do not carry the message rows their package.xml implies; \
             run `nros configure` (or `nros dev lock managed-deps`)",
            changed.len()
        );
    }
    Ok(())
}

#[derive(Debug, ClapArgs)]
pub struct SeedLockArgs {
    /// The cargo root (the directory holding its `Cargo.toml`).
    pub dir: PathBuf,
    /// The nano-ros root whose index names the pin set; resolved the usual
    /// way (walk-up, then this binary's own SDK root) when absent.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,
}

fn run_seed_lock(a: SeedLockArgs) -> Result<()> {
    use crate::orchestration::registry_pins::{Seed, seed};
    // Only a cargo ROOT reads its own `Cargo.lock`: a lock written beside a
    // workspace member is never read, and would sit there reading as if it
    // were. Ask cargo which root the manifest belongs to.
    let manifest = a.dir.join("Cargo.toml");
    let out = crate::builder::handoff::build_tool_command("cargo")
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .arg("--manifest-path")
        .arg(&manifest)
        .output()
        .wrap_err("run `cargo locate-project`")?;
    if !out.status.success() {
        eyre::bail!(
            "cargo cannot load {}: {}",
            manifest.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let ws_manifest = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let same = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    if same(&ws_manifest) != same(&manifest) {
        println!(
            "member {} (its root is {})",
            a.dir.display(),
            ws_manifest.display()
        );
        return Ok(());
    }
    let root = crate::orchestration::nano_ros_root::resolve(a.nano_ros_path, &a.dir);
    match seed(&a.dir, root.as_deref())? {
        Seed::Present => {
            println!("present {}", a.dir.join("Cargo.lock").display());
            realign_present(&a.dir, root.as_deref())?;
        }
        Seed::Seeded { pins } => println!(
            "seeded {} from {}",
            a.dir.join("Cargo.lock").display(),
            pins.display()
        ),
        Seed::NoPinSet => println!("no-pin-set {}", a.dir.display()),
    }
    Ok(())
}

/// An existing lock in a checkout, moved onto the pins. What cannot be moved
/// (a crate in no pinned range) is left for the build to resolve and for
/// `ws check-lock` to report afterwards, so it is said here and never fatal.
fn realign_present(dir: &Path, root: Option<&Path>) -> Result<()> {
    use crate::orchestration::{drift, nano_ros_root, registry_pins::pin_file};
    let Some(root) = root.filter(|r| nano_ros_root::is_checkout(r)) else {
        return Ok(());
    };
    let Some(pins) = pin_file(root)? else {
        return Ok(());
    };
    let label = dir.display().to_string();
    let left = drift::realign_or_reseed(dir, &label, &pins)?;
    if !left.is_empty() {
        eprintln!(
            "seed-lock: {} entr(ies) of {} stay off the pin set until it holds them:",
            left.len(),
            dir.join("Cargo.lock").display()
        );
        for d in &left {
            eprintln!("  {d}");
        }
    }
    Ok(())
}

#[derive(Debug, ClapArgs)]
pub struct CheckLockArgs {
    /// Cargo roots whose `Cargo.lock` to check.
    pub dirs: Vec<PathBuf>,
    /// A file naming one cargo root per line (the fixture build's ledger).
    /// Repeats are checked once.
    #[arg(long)]
    pub ledger: Option<PathBuf>,
    /// The roots are EVERY leaf, so a keep entry none of them resolves is
    /// stale and fails too.
    #[arg(long)]
    pub complete: bool,
    /// The nano-ros root whose index names the pin set.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,
}

fn run_check_lock(a: CheckLockArgs) -> Result<()> {
    use crate::orchestration::{
        drift,
        registry_pins::{LEAF_ONLY_PINS, compat_range, parse_keep, parse_registry, pin_file},
    };
    let mut dirs: std::collections::BTreeSet<PathBuf> = a.dirs.into_iter().collect();
    if let Some(ledger) = &a.ledger {
        let text = std::fs::read_to_string(ledger)
            .wrap_err_with(|| format!("read {}", ledger.display()))?;
        dirs.extend(
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(PathBuf::from),
        );
    }
    let cwd = std::env::current_dir()?;
    let Some(root) = crate::orchestration::nano_ros_root::resolve(a.nano_ros_path, &cwd) else {
        eyre::bail!("check-lock: no nano-ros root to read a pin set from");
    };
    let Some(pins) = pin_file(&root)? else {
        eyre::bail!("check-lock: {} names no registry pin set", root.display());
    };
    let mut drifts = Vec::new();
    let mut used = std::collections::BTreeSet::new();
    let mut checked = 0usize;
    for dir in &dirs {
        let lock = dir.join("Cargo.lock");
        let Ok(text) = std::fs::read_to_string(&lock) else {
            // A workspace member, or a root whose build never resolved.
            continue;
        };
        checked += 1;
        for p in parse_registry(&text)? {
            used.insert((p.name.clone(), compat_range(&p.version)));
        }
        let label = dir.strip_prefix(&root).unwrap_or(dir).display().to_string();
        drifts.extend(drift::check_cargo_root(dir, &label, &pins)?);
    }
    let mut stale = Vec::new();
    if a.complete {
        let keep_path = root.join(LEAF_ONLY_PINS);
        if let Ok(t) = std::fs::read_to_string(&keep_path) {
            stale = parse_keep(&t)?
                .into_iter()
                .filter(|k| !used.contains(k))
                .collect();
        }
    }
    println!(
        "check-lock: {checked} lock(s), {} drift(s){}",
        drifts.len(),
        if a.complete {
            format!(", {} unused keep entr(ies)", stale.len())
        } else {
            String::new()
        }
    );
    if drifts.is_empty() && stale.is_empty() {
        return Ok(());
    }
    let mut msg = String::new();
    if !drifts.is_empty() {
        msg.push_str(&drift::report(&drifts));
    }
    if !stale.is_empty() {
        msg.push_str(&format!(
            "\n{} keeps a range none of these {checked} leaves resolves; retire it with \
             `nros update --pins --prune` after deleting the entry:\n",
            LEAF_ONLY_PINS
        ));
        for (n, r) in &stale {
            msg.push_str(&format!("  {n} {r}\n"));
        }
    }
    eyre::bail!("{msg}")
}

#[derive(Debug, ClapArgs)]
pub struct DoctorArgs {
    pub workspace: Option<PathBuf>,
    #[arg(long, default_value = "generated")]
    pub build_dir: PathBuf,
}

pub fn run(args: Args) -> Result<()> {
    match args.command {
        Sub::Env(a) => run_env(a),
        Sub::List(a) => run_list(a),
        Sub::Status(a) => run_status(a),
        Sub::Clean(a) => run_clean(a),
        Sub::Doctor(a) => run_doctor(a),
        Sub::ModelDims(a) => run_model_dims(a),
        Sub::DeviceStub(a) => {
            crate::orchestration::device_stub::write(&a.library, &a.out_dir)
                .map_err(|e| eyre::eyre!("{e}"))?;
            Ok(())
        }
        Sub::RouterConfig(a) => {
            crate::cmd::extension::run_alias("router", "config", a.args, "nros_zenoh_tools")
        }
        Sub::CentralPatch(a) => run_central_patch(a),
        Sub::BoardFacts(a) => crate::cmd::board_facts::run(a),
        Sub::EntityFacts(a) => crate::cmd::image_entity_facts::run(a),
        Sub::SeedLock(a) => run_seed_lock(a),
        Sub::ManagedDeps(a) => run_managed_deps(a),
        Sub::CheckLock(a) => run_check_lock(a),
        Sub::LeafSystem(a) => crate::cmd::leaf_system::run(a),
        Sub::RmwConfig(a) => run_rmw_config(a),
        Sub::SessionProperties(a) => run_session_properties(a),
        Sub::QemuNic(a) => crate::cmd::leaf_system::qemu_nic(a),
        Sub::EntityInventory(a) => crate::cmd::entity_inventory::run(a),
        Sub::EntityCensus(a) => crate::cmd::entity_census::run(a),
        Sub::SizingDescriptor(a) => crate::cmd::sizing_descriptor::run(a),
        Sub::WestLeafSizing(a) => crate::cmd::west_leaf_sizing::run(a),
        Sub::MessageBoundKnobs(a) => crate::cmd::message_bound_knobs::run(a),
        Sub::Providers(a) => run_providers(a),
        Sub::InterfacePaths(a) => run_interface_paths(a),
        Sub::Order(a) => run_order(a),
        Sub::RmwDispatch(a) => run_rmw_dispatch(a),
    }
}

// =============================================================================
// `nros ws rmw-dispatch` — phase-439 W4 (RFC-0094 D5)
// =============================================================================

/// Build the provider search path and scan (or read the index) the way
/// `run_providers` does.
///
/// Shared rather than copied: the roots are part of an index's IDENTITY —
/// `is_valid_for` REJECTS an index written against a different root list — so
/// two spellings of "which roots" would make every cached read fail, which is
/// exactly the failure `provider_search_path` was factored out to prevent one
/// level up.
fn scan_providers_for(
    workspace: Option<PathBuf>,
    nano_ros_root: Option<PathBuf>,
    index: Option<&Path>,
    write_index: Option<&Path>,
) -> Result<provider_scan::ScanResult> {
    let workspace = match workspace {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let workspace = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.clone());
    let search_path = match nano_ros_root {
        Some(r) => {
            let r = r.canonicalize().unwrap_or(r);
            provider_search_path_with(Some(&r), &workspace, &[])?
        }
        None => provider_search_path(&workspace)?,
    };
    warn_missing_roots(&search_path);
    let roots = search_path.paths();

    let result = match index {
        Some(path) => {
            let idx = provider_scan::ProviderIndex::read(path)?;
            if !idx.is_valid_for(&roots) {
                bail!(
                    "provider index {} was built for roots {:?}, not {:?} — \
                     an index for other roots is wrong, not merely stale",
                    path.display(),
                    idx.roots,
                    roots
                );
            }
            provider_scan::ScanResult {
                providers: idx.providers,
                errors: Vec::new(),
                inputs: idx.inputs,
                ..Default::default()
            }
            .with_origins(&search_path)
        }
        None => provider_scan::scan_search_path(&search_path)?,
    };
    // A package.xml that could not be parsed is the reason a provider the user
    // expected is missing; never bury it.
    for e in &result.errors {
        eprintln!("warning: {}: {}", e.path.display(), e.message);
    }
    if let Some(path) = write_index {
        provider_scan::ProviderIndex::from_scan(&roots, &result).write(path)?;
    }
    Ok(result)
}

fn run_rmw_dispatch(args: RmwDispatchArgs) -> Result<()> {
    use cargo_nano_ros::rmw_resolver::{known_rmw_in, resolve_rmw_in};

    let rmw_ws = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok());
    let scan = scan_providers_for(
        args.workspace,
        args.nano_ros_root,
        args.index.as_deref(),
        args.write_index.as_deref(),
    )?;

    if args.known {
        let names = known_rmw_in(&scan);
        if args.lines {
            println!("NROS_RMW_KNOWN\t{}", names.join(";"));
        } else {
            for n in &names {
                println!("{n}");
            }
        }
        return Ok(());
    }

    let name = args.name.ok_or_else(|| {
        eyre!("`nros dev rmw dispatch` takes an rmw NAME, or `--known` to list them")
    })?;
    // RFC-0119 D4 — an rmw override is not refused, but one nobody declared
    // warns once, as colcon's does. A stale declaration is still an error.
    if let Some(ws) = &rmw_ws {
        use cargo_nano_ros::provider_overrides::{PolicyResolveError, resolve_provider};
        // An unreadable system.toml is some other command's error to report;
        // a configure must not fail here over it.
        let policy = crate::provider_overrides::policy(ws, &[]).unwrap_or_else(|e| {
            eprintln!("warning: provider overrides not read: {e}");
            cargo_nano_ros::provider_overrides::OverridePolicy::new(ws, &Default::default(), &[])
        });
        match resolve_provider(
            &scan,
            cargo_nano_ros::rmw_descriptor::RMW_KIND,
            &name,
            &policy,
        ) {
            Ok(r) => {
                for w in &r.warnings {
                    eprintln!("warning: {w}");
                }
            }
            Err(PolicyResolveError::Override(e)) => bail!("{e}"),
            // Reported by the resolution below, with the known names.
            Err(PolicyResolveError::Scan(_)) => {}
        }
    }

    let r = resolve_rmw_in(&scan, &name).map_err(|e| {
        // The known list is part of the DIAGNOSTIC, never part of the decision:
        // it is derived from this same scan, so it cannot go stale against the
        // answer the way the generated `FATAL_ERROR`'s hand-spelled one did.
        eyre!(
            "{e}\n\nnames announced on this search path: {}",
            known_rmw_in(&scan).join(", ")
        )
    })?;
    let rows = dispatch_rows(&r);

    if args.lines {
        for (k, v) in &rows {
            println!("{k}\t{v}");
        }
    } else {
        for (k, v) in &rows {
            println!("{k} = {v}");
        }
    }
    Ok(())
}

/// The `nros dev rmw dispatch` rows for one resolved backend, in order: what
/// `nros_rmw_dispatch()` (cmake/NanoRosRmwDispatch.cmake) sets. Factored out
/// so the capability-refusal parity test hands cmake exactly what a configure
/// does, never a second reading of the descriptor.
#[must_use]
pub fn dispatch_rows(
    r: &cargo_nano_ros::rmw_resolver::ResolvedRmwIn,
) -> Vec<(&'static str, String)> {
    let d = &r.descriptor;

    // ON/OFF rather than true/false: the value is consumed by `if()` in cmake,
    // where both spellings work but only one reads as a cmake boolean.
    let bool_cmake = |b: bool| if b { "ON" } else { "OFF" };
    vec![
        ("NROS_RMW_NAME", r.declared.clone()),
        ("NROS_RMW_PACKAGE", r.package.clone()),
        ("NROS_RMW_PACKAGE_DIR", r.package_dir.display().to_string()),
        ("NROS_RMW_CMAKE_DIR", r.cmake_dir.display().to_string()),
        ("NROS_RMW_LINK_STRATEGY", d.link_strategy.clone()),
        ("NROS_RMW_RLIB_DEP", d.rlib_dep.clone()),
        ("NROS_RMW_EDITION_FEATURE", d.edition_feature.clone()),
        ("NROS_RMW_CARGO_FEATURE", r.cargo_feature.clone()),
        ("NROS_RMW_C_DEFINE_TOKEN", r.c_define_token.clone()),
        ("NROS_RMW_CPP_DEFINE", d.cpp_define.clone()),
        ("NROS_RMW_CMAKE_TARGET", d.cmake_target.clone()),
        (
            "NROS_RMW_NEEDS_CXX_LINKER",
            bool_cmake(d.needs_cxx_linker).to_string(),
        ),
        (
            "NROS_RMW_CAPABILITIES",
            d.capabilities
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(";"),
        ),
        // `[rmw.facts]` as `name=ON|OFF` pairs, absent = unknown: what
        // `nros_capability_features` refuses a service axis on
        // (`services=OFF`), the same fact `backend_link` reads on the Rust roads.
        (
            "NROS_RMW_FACTS",
            d.facts
                .iter()
                .map(|(k, v)| format!("{k}={}", bool_cmake(*v)))
                .collect::<Vec<_>>()
                .join(";"),
        ),
        ("NROS_RMW_PER_MESSAGE_HOOK", d.per_message_hook.clone()),
        // RFC-0071 D9 (phase-506 W4a) — what a generated C/C++ umbrella needs to
        // depend on the backend crate directly and anchor its registration,
        // instead of selecting it through an `nros-c` / `nros-cpp` feature.
        ("NROS_RMW_REGISTER_CRATE", d.register_crate.clone()),
        // Issue 2726 -- whether a generated image crate bundles this backend,
        // decided once, here (`RmwDescriptor::image_crate_bundles`, which the
        // NuttX make road's refusal also asks). `nros_image_backend()` reads
        // the row instead of deciding it again from the two above.
        (
            "NROS_RMW_IMAGE_BUNDLED",
            bool_cmake(d.image_crate_bundles()).to_string(),
        ),
        ("NROS_RMW_REGISTER_FN", d.register_fn.clone()),
        (
            "NROS_RMW_REGISTER_DIR",
            if d.register_crate.is_empty() {
                String::new()
            } else {
                r.package_dir.join(&d.register_dir).display().to_string()
            },
        ),
        (
            "NROS_RMW_PLATFORM_FEATURES",
            d.platform_features
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";"),
        ),
        (
            "NROS_RMW_CAPABILITY_FEATURES",
            d.capabilities
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";"),
        ),
    ]
}

// =============================================================================
// `nros ws order` — phase-348 W4
// =============================================================================

fn run_order(args: OrderArgs) -> Result<()> {
    use cargo_nano_ros::provider_scan;

    let workspace = match args.workspace {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let workspace = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.clone());

    let (pkgs, scan) = provider_scan::scan_workspace_packages(&workspace)?;
    for e in &scan.errors {
        eprintln!("warning: {}: {}", e.path.display(), e.message);
    }
    if pkgs.is_empty() {
        bail!(
            "no package.xml under {} — `ws order` orders the packages of ONE \
             workspace, so an empty result means the path is wrong rather than \
             that the workspace has no order",
            workspace.display()
        );
    }

    // The requested subdirs, resolved, ARE the caller's preferred order — a
    // workspace's authored SUBDIRS list, which already works. Preferring it on
    // ties means the sort only ever moves what a declared dependency requires
    // moving, so a workspace whose entries declare no `<exec_depend>` keeps
    // building exactly as before rather than being reshuffled by name.
    let preference: Vec<PathBuf> = args
        .subdirs
        .iter()
        .map(|s| {
            let p = if s.is_absolute() {
                s.clone()
            } else {
                workspace.join(s)
            };
            p.canonicalize().unwrap_or(p)
        })
        .collect();

    let ordered =
        provider_scan::topological_order_with_priority(&pkgs, &preference).map_err(|cycle| {
            eyre::eyre!(
                "dependency cycle among workspace packages: {cycle}\n  \
             every package listed is on the cycle or behind it; \
             `<depend>` in these package.xml files describes a loop, and no \
             build order satisfies it"
            )
        })?;

    // A requested subdir set is FILTERED from the full order, never ordered on
    // its own: package B may sit between two requested packages without being
    // requested itself, and dropping it before the sort would lose the edge
    // that orders them.
    // (as the caller spelled it, resolved for matching). The ORIGINAL spelling
    // is echoed back, never the resolved one: `canonicalize()` follows
    // symlinks, and this repo's own worktree is commonly reached through one
    // (the home-directory alias the top-level CLAUDE.md warns about). Handing
    // cmake a re-spelled absolute path makes `add_subdirectory()` stop
    // recognising it as part of the source tree — the caller gets its own list
    // back, permuted.
    let wanted: Option<Vec<(PathBuf, PathBuf)>> = if args.subdirs.is_empty() {
        None
    } else {
        Some(
            args.subdirs
                .iter()
                .map(|s| {
                    let p = if s.is_absolute() {
                        s.clone()
                    } else {
                        workspace.join(s)
                    };
                    (s.clone(), p.canonicalize().unwrap_or(p))
                })
                .collect(),
        )
    };

    let mut emitted = 0usize;
    for p in &ordered {
        let shown = match &wanted {
            Some(w) => match w.iter().find(|(_, resolved)| *resolved == p.dir) {
                Some((original, _)) => original.clone(),
                None => continue,
            },
            None => p.dir.clone(),
        };
        emitted += 1;
        if args.lines {
            println!("{}\t{}", p.name, shown.display());
        } else {
            println!("{}", shown.display());
        }
    }

    // A requested subdir that matched nothing is a typo or a moved package, and
    // silently emitting a shorter list would drop it from the build.
    if let Some(w) = &wanted
        && emitted != w.len()
    {
        let missing: Vec<String> = w
            .iter()
            .filter(|(_, resolved)| !ordered.iter().any(|p| p.dir == *resolved))
            .map(|(original, _)| original.display().to_string())
            .collect();
        bail!(
            "requested subdir(s) with no package.xml under {}: {}",
            workspace.display(),
            missing.join(", ")
        );
    }
    Ok(())
}

// =============================================================================
// `nros ws providers` — phase-348 W1 (listing) / W3 (the index)
// =============================================================================

/// The provider index a workspace's build tree caches, `<ws>/build/nros/`.
///
/// Same root as the SystemModels (`build/nros/models/`), for the same reason:
/// it is a build artifact, never committed, and regenerable from source at any
/// time.
pub fn provider_index_path(ws_root: &Path) -> PathBuf {
    ws_root.join("build").join("nros").join("providers.json")
}

/// Resolve the search path the way `nros ws providers` does, so the index sync
/// writes is the index that command would read. One implementation, or the two
/// disagree about roots and every read is rejected as "built for other roots".
///
/// phase-420 W6 — this is now four sources, not two: the nano-ros tree, the
/// workspace, `[workspace] package_paths` from `<ws>/nros.toml`, and
/// `NROS_PACKAGE_PATH`. Composition and precedence live in
/// [`provider_scan::build_search_path`]; the only thing done HERE is reading
/// the two ambient sources, so that function stays a pure one and every test of
/// it can name its inputs.
pub fn provider_search_path(workspace: &Path) -> Result<provider_scan::SearchPath> {
    provider_search_path_for(workspace, &[])
}

/// [`provider_search_path`] with `--base-paths`: the flag replaces the SOURCE
/// roots ([`source_roots`]) and leaves the nano-ros underlay and
/// `NROS_PACKAGE_PATH` in place (RFC-0119 D4, phase-527 W2d).
///
/// # Errors
///
/// A `--base-paths` entry that is not a directory, or an unreadable
/// `nros.toml`.
pub fn provider_search_path_for(
    workspace: &Path,
    base_paths: &[PathBuf],
) -> Result<provider_scan::SearchPath> {
    provider_search_path_with(
        nano_ros_underlay(workspace).as_deref(),
        workspace,
        base_paths,
    )
}

/// [`provider_search_path_for`] for a RUNNER lookup: the implicit nano-ros
/// root narrows to its runner packages ([`provider_scan::InTreeScope::Runners`]);
/// every root the user names keeps its full walk.
///
/// # Errors
///
/// As [`provider_search_path_for`].
pub fn runner_search_path_for(
    workspace: &Path,
    base_paths: &[PathBuf],
) -> Result<provider_scan::SearchPath> {
    provider_search_path_scoped(
        nano_ros_underlay(workspace).as_deref(),
        workspace,
        base_paths,
        provider_scan::InTreeScope::Runners,
    )
}

/// [`provider_search_path_for`] for an RMW lookup (RFC-0071 D14): the
/// implicit nano-ros root narrows to its `packages/rmw/`
/// ([`provider_scan::InTreeScope::Rmw`]); every root the user names keeps its
/// full walk, so a workspace provider is found beside the in-tree backends.
///
/// # Errors
///
/// As [`provider_search_path_for`].
pub fn rmw_search_path_for(
    workspace: &Path,
    base_paths: &[PathBuf],
) -> Result<provider_scan::SearchPath> {
    provider_search_path_scoped(
        nano_ros_underlay(workspace).as_deref(),
        workspace,
        base_paths,
        provider_scan::InTreeScope::Rmw,
    )
}

/// The nano-ros tree that is root 0: the checkout the workspace sits in, else
/// this binary's own SDK root.
fn nano_ros_underlay(workspace: &Path) -> Option<PathBuf> {
    crate::abi_guard::find_monorepo_root(workspace)
        // Then this binary's own SDK root (RFC-0103 D6, amended 2026-10-12):
        // the checkout an in-tree `nros` was built in, or a released one's
        // `share/nano-ros` (phase-447 A2). The providers under
        // `packages/interfaces/` are what let `std_msgs` and friends resolve,
        // so without this rung a released `nros` finds no message packages.
        .or_else(nros_launcher::checkout::own_sdk_root)
}

/// **The workspace's source roots — the one list** every verb uses
/// (RFC-0119 D4, phase-527 W2d): build discovery for `nros build`, `nros
/// list` and the build inside `nros run`/`flash`/`monitor`, and the source
/// tier of the provider search path for `nros sync` and every resolution.
///
/// Without `--base-paths`: the workspace and its `nros.toml [workspace]
/// package_paths`. With it: exactly those directories, relative to the
/// workspace. Composition is [`provider_scan::source_roots`]; the only thing
/// done here is reading `package_paths`.
///
/// # Errors
///
/// A `--base-paths` entry that is not a directory, or an unreadable
/// `nros.toml`.
pub fn source_roots(workspace: &Path, base_paths: &[PathBuf]) -> Result<provider_scan::SearchPath> {
    let package_paths = if base_paths.is_empty() {
        crate::orchestration::nros_config::workspace_package_paths(workspace).wrap_err_with(
            || {
                format!(
                    "reading [workspace] package_paths from {}",
                    workspace.join("nros.toml").display()
                )
            },
        )?
    } else {
        Vec::new()
    };
    let roots = provider_scan::source_roots(workspace, &package_paths, base_paths)
        .map_err(|e| eyre::eyre!("{e}"))?;
    // #6346 — a root outside the workspace is not under the configure stamp's
    // walk, so what is discovered there is recorded as a search (a no-op
    // outside a configure).
    let ws = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    for root in roots.paths() {
        let abs = std::fs::canonicalize(&root).unwrap_or(root);
        if !abs.starts_with(&ws) {
            crate::configure_stamp::record_search(&abs, crate::configure_stamp::Search::Packages);
        }
    }
    Ok(roots)
}

/// The directories a lookup of the workspace's OWN packages walks: the
/// [`source_roots`], with the workspace root itself read as `home`.
///
/// `home` is where the caller's layout keeps the workspace's packages when no
/// `--base-paths` is given: `<ws>/src` for sync's scan and an image's `entry`
/// lookup, the workspace itself for the `<depend>` check. With `--base-paths`
/// the workspace root is not in the list, so `home` is unused and every
/// lookup walks exactly the roots the flag names. Each root keeps its origin
/// and its `exists` flag; a caller skips the ones that are not directories.
///
/// # Errors
///
/// As [`source_roots`].
pub fn package_roots(
    workspace: &Path,
    base_paths: &[PathBuf],
    home: &Path,
) -> Result<provider_scan::SearchPath> {
    let mut roots = source_roots(workspace, base_paths)?;
    for r in &mut roots.roots {
        if r.origin == provider_scan::RootOrigin::Workspace {
            r.path = home.to_path_buf();
            r.exists = home.is_dir();
        }
    }
    Ok(roots)
}

/// [`package_roots`] as the directories to walk: the roots that exist, in
/// order, each once.
///
/// # Errors
///
/// As [`source_roots`].
pub fn package_root_dirs(
    workspace: &Path,
    base_paths: &[PathBuf],
    home: &Path,
) -> Result<Vec<PathBuf>> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for r in package_roots(workspace, base_paths, home)?.roots {
        if r.exists && !dirs.contains(&r.path) {
            dirs.push(r.path);
        }
    }
    Ok(dirs)
}

/// The workspace's bringups: every package under a [`package_root_dirs`] root
/// (`<ws>/src` and `package_paths`, or exactly the `--base-paths` roots), at
/// any depth, that carries a `system.toml`, sorted. A root's direct child with
/// a `system.toml` and no `package.xml` counts too. Found by the one walk
/// ([`nros_pkg_index::package_dirs`]).
///
/// The one spelling of "the bringups under `src/`" for every reader that is
/// not the planner (issue 3121), so `--base-paths` means the same thing to
/// each of them. A single-package leaf's own root `system.toml` is the
/// caller's to read first: it is not a bringup UNDER a root.
///
/// # Errors
///
/// As [`source_roots`].
pub fn bringup_dirs(workspace: &Path, base_paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut found: BTreeSet<PathBuf> = BTreeSet::new();
    // source-root: resolver-home
    for root in package_root_dirs(workspace, base_paths, &workspace.join("src"))? {
        found.extend(
            nros_pkg_index::package_dirs(&root)
                .dirs
                .into_iter()
                .filter(|d| *d != root),
        );
        let children = std::fs::read_dir(&root).into_iter().flatten().flatten();
        found.extend(
            children
                .map(|e| e.path())
                .filter(|d| !nros_pkg_index::walk_prunes(d)),
        );
    }
    Ok(found
        .into_iter()
        .filter(|d| d.join("system.toml").is_file())
        .collect())
}

/// How sync and the `ws` queries read a workspace's layout.
enum SyncLayout {
    /// The root IS the one package (a single-package leaf).
    SinglePkg,
    /// Packages under [`package_roots`]: `<ws>/src` plus `package_paths`, or
    /// exactly the `--base-paths` roots.
    Roots(provider_scan::SearchPath),
}

/// Decide [`SyncLayout`] for `ws_root`. `verb` prefixes the refusal.
///
/// Without `--base-paths`: colcon-style iff `src/` holds a package at any
/// depth; else single-package iff the root carries a `package.xml` (`src/`
/// may then be the cargo source dir); else refused. With `--base-paths` the
/// flag names the source roots, so the layout is those roots whatever the
/// root holds.
fn sync_layout(ws_root: &Path, base_paths: &[PathBuf], verb: &str) -> Result<SyncLayout> {
    let src = ws_root.join("src"); // source-root: resolver-home
    if base_paths.is_empty() {
        let colcon_layout = src.is_dir() && has_pkg_subdir(&src);
        if !colcon_layout {
            if ws_root.join("package.xml").is_file() {
                return Ok(SyncLayout::SinglePkg);
            }
            bail!(
                "{verb}: no `src/<pkg>/package.xml` and no `package.xml` at root \
                 under {} — expected colcon-style workspace or single-pkg dir \
                 (or name the source roots with `--base-paths`)",
                ws_root.display()
            );
        }
    }
    Ok(SyncLayout::Roots(package_roots(ws_root, base_paths, &src)?))
}

/// The roots a [`SyncLayout::Roots`] scan walks, for a message.
fn roots_display(roots: &provider_scan::SearchPath) -> String {
    roots
        .roots
        .iter()
        .filter(|r| r.exists)
        .map(|r| r.path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// [`provider_search_path_for`] with the nano-ros root already decided — the
/// shape `--nano-ros-root` and `nros sync` need, and the one place the
/// environment is read.
fn provider_search_path_with(
    nano_ros_root: Option<&Path>,
    workspace: &Path,
    base_paths: &[PathBuf],
) -> Result<provider_scan::SearchPath> {
    provider_search_path_scoped(
        nano_ros_root,
        workspace,
        base_paths,
        provider_scan::InTreeScope::Whole,
    )
}

fn provider_search_path_scoped(
    nano_ros_root: Option<&Path>,
    workspace: &Path,
    base_paths: &[PathBuf],
    scope: provider_scan::InTreeScope,
) -> Result<provider_scan::SearchPath> {
    let sources = source_roots(workspace, base_paths)?;
    let env = std::env::var(provider_scan::PACKAGE_PATH_ENV).ok();
    Ok(provider_scan::search_path_over_scoped(
        nano_ros_root,
        &sources,
        workspace,
        env.as_deref(),
        scope,
    ))
}

/// The provider search path with NO source roots: the nano-ros underlay and
/// `NROS_PACKAGE_PATH` only. What command dispatch scans when the current
/// directory is not a workspace (phase-527 W4), so a mistyped verb in `$HOME`
/// does not walk `$HOME`.
#[must_use]
pub fn provider_search_path_without_sources(workspace: &Path) -> provider_scan::SearchPath {
    let env = std::env::var(provider_scan::PACKAGE_PATH_ENV).ok();
    provider_scan::search_path_over(
        nano_ros_underlay(workspace).as_deref(),
        &provider_scan::SearchPath::default(),
        workspace,
        env.as_deref(),
    )
}

/// The source roots that lie outside the workspace, one line each — what
/// `nros doctor` and `nros run --why` print so a root the user did not expect
/// is never silent (phase-527 W2d).
#[must_use]
pub fn render_outside_roots(workspace: &Path, path: &provider_scan::SearchPath) -> String {
    use std::fmt::Write as _;
    let ws = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let mut out = String::new();
    for r in path.roots.iter().filter(|r| r.origin.is_source()) {
        if !r.path.starts_with(&ws) {
            let _ = writeln!(
                out,
                "source root {} ({}) is outside the workspace",
                r.path.display(),
                r.origin.label()
            );
        }
    }
    out
}

/// Print every configured root that is not a directory, once, on stderr.
///
/// RFC-0087 D6's decided middle: a missing root is neither a silent skip nor
/// fatal. Fatal is wrong because the default path's own workspace entry is
/// legitimately absent and a porter's `NROS_PACKAGE_PATH` may name a tree that
/// exists on only some machines — making it fatal would refuse `nros sync` on
/// this monorepo. Silent is wrong because nobody types a path they did not mean
/// to exist, so its absence is a typo or a moved tree, and that is precisely the
/// "why is my provider not found" hour this wave exists to end.
///
/// The default roots are exempt (see `RootOrigin::warns_when_missing`), so this
/// prints nothing at all on an unconfigured workspace.
fn warn_missing_roots(path: &provider_scan::SearchPath) {
    for root in path.missing() {
        match &root.as_written {
            Some(written) => eprintln!(
                "warning: provider search root {} ({}, written `{written}`) is not a \
                 directory — nothing was scanned there",
                root.path.display(),
                root.origin.label(),
            ),
            None => eprintln!(
                "warning: provider search root {} ({}) is not a directory — nothing \
                 was scanned there",
                root.path.display(),
                root.origin.label(),
            ),
        }
    }
}

/// The provider search roots for one `nros sync`, honouring the colcon-style
/// scope flags (issue 0646).
///
/// - `--base-paths` replaces the SOURCE roots, the same list `nros build`
///   walks ([`source_roots`]); the underlay and `NROS_PACKAGE_PATH` stay
///   (phase-527 W2d — until then it replaced the whole path, underlay
///   included, which no other verb did);
/// - `--nano-ros-root` replaces only the underlay root, and matches `nros ws
///   providers`' flag of the same name;
/// - the default — [`provider_search_path`], the one implementation shared
///   with that command.
fn provider_roots_for_sync(
    ws_root: &Path,
    base_paths: &[PathBuf],
    nano_ros_root: Option<&Path>,
) -> Result<provider_scan::SearchPath> {
    match nano_ros_root {
        Some(root) => provider_search_path_with(Some(root), ws_root, base_paths),
        None => provider_search_path_for(ws_root, base_paths),
    }
}

/// The provider scan sync ran, for a reader after it (phase-581 W1: the
/// configuration catalog). Reads `<ws>/build/nros/providers.json` when it was
/// written for these roots, else scans them: the same roots and the same
/// result, so the catalog sees exactly the packages sync indexed.
///
/// # Errors
///
/// An unreadable `nros.toml`, a bad `--base-paths` entry, or a failed scan.
pub(crate) fn sync_provider_scan(
    ws_root: &Path,
    base_paths: &[PathBuf],
    nano_ros_root: Option<&Path>,
) -> Result<provider_scan::ScanResult> {
    let search_path = provider_roots_for_sync(ws_root, base_paths, nano_ros_root)?;
    let roots = search_path.paths();
    if let Ok(idx) = provider_scan::ProviderIndex::read(&provider_index_path(ws_root))
        && idx.is_valid_for(&roots)
    {
        return Ok(provider_scan::ScanResult {
            providers: idx.providers,
            errors: Vec::new(),
            inputs: idx.inputs,
            ..Default::default()
        }
        .with_origins(&search_path));
    }
    provider_scan::scan_search_path(&search_path)
}

/// Refresh `<ws>/build/nros/providers.json` over an explicit root list. Warns
/// rather than failing — see the call site in `run_sync`.
fn write_provider_index_with(
    ws_root: &Path,
    search_path: &provider_scan::SearchPath,
    verbose: bool,
) {
    use cargo_nano_ros::provider_scan;

    warn_missing_roots(search_path);
    let roots = search_path.paths();
    let path = provider_index_path(ws_root);
    let scan = match provider_scan::scan_roots(&roots) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sync: warning: provider scan failed, index not written: {e:#}");
            return;
        }
    };
    for err in &scan.errors {
        eprintln!(
            "sync: warning: {}: {} (not indexed)",
            err.path.display(),
            err.message
        );
    }
    let index = provider_scan::ProviderIndex::from_scan(&roots, &scan);
    match index.write(&path) {
        Ok(()) => {
            if verbose {
                println!(
                    "sync: provider index {} ({} provider(s), {} package(s) scanned)",
                    path.display(),
                    index.providers.len(),
                    index.inputs.len()
                );
            }
        }
        Err(e) => eprintln!("sync: warning: could not write {}: {e:#}", path.display()),
    }
}

fn run_providers(args: ProvidersArgs) -> Result<()> {
    use cargo_nano_ros::provider_scan;

    let workspace = match args.workspace {
        Some(w) => w,
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let workspace = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.clone());
    // Root 0 is the nano-ros tree, and an OUT-OF-TREE workspace is not inside
    // it — walking up from the workspace alone finds nothing, which would drop
    // every in-tree backend from the search path and make the scan useless for
    // exactly the user this feature is for. `provider_search_path` owns that
    // fallback, and `nros sync` calls the SAME function: an index written
    // against a different root list is rejected on read, so two spellings of
    // "which roots" would make every cached read fail.
    let base_paths = &args.sources.base_paths;
    let search_path = match args.nano_ros_root {
        Some(r) => {
            let r = r.canonicalize().unwrap_or(r);
            provider_search_path_with(Some(&r), &workspace, base_paths)?
        }
        None => provider_search_path_for(&workspace, base_paths)?,
    };
    // phase-420 W6 — before anything is reported ABOUT the roots, report the
    // roots that are not there. A configured root that silently contributes
    // nothing is indistinguishable in every listing below from one that
    // genuinely holds no providers.
    warn_missing_roots(&search_path);
    let roots = search_path.paths();

    // --check-index rescans and compares; it never prints a listing, because
    // its answer is "current" or "here is exactly what moved".
    if let Some(path) = &args.check_index {
        let index = provider_scan::ProviderIndex::read(path)?;
        if !index.is_valid_for(&roots) {
            bail!(
                "provider index {} was built for roots {:?}, but this invocation \
                 searches {:?} — regenerate it rather than comparing against it",
                path.display(),
                index.roots,
                roots
            );
        }
        let fresh = provider_scan::scan_roots(&roots)?;
        let diff = provider_scan::diff_index(&index, &fresh);
        if diff.is_empty() {
            println!(
                "provider index {} is current ({} provider(s), {} package(s) scanned)",
                path.display(),
                fresh.providers.len(),
                fresh.packages_seen()
            );
            return Ok(());
        }
        eprintln!("provider index {} is STALE:", path.display());
        for p in &diff.added_inputs {
            eprintln!("  new package.xml:     {}", p.display());
        }
        for p in &diff.removed_inputs {
            eprintln!("  removed package.xml: {}", p.display());
        }
        for c in &diff.changed_provisions {
            eprintln!("  provision {c}");
        }
        bail!("re-run `nros configure` (or reconfigure) to refresh the provider index");
    }

    // An index read replaces the scan entirely — that is the point of having
    // one. Reconstructed into a ScanResult so every output path below has a
    // single shape to render, rather than a scanned branch and an indexed
    // branch that can disagree about formatting.
    let result = match &args.index {
        Some(path) => {
            let index = provider_scan::ProviderIndex::read(path)?;
            if !index.is_valid_for(&roots) {
                bail!(
                    "provider index {} was built for roots {:?}, not {:?} — \
                     an index for other roots is wrong, not merely stale",
                    path.display(),
                    index.roots,
                    roots
                );
            }
            provider_scan::ScanResult {
                providers: index.providers,
                errors: Vec::new(),
                inputs: index.inputs,
                ..Default::default()
            }
            .with_origins(&search_path)
        }
        None => provider_scan::scan_search_path(&search_path)?,
    };

    // Report failures on stderr whatever the format: a package.xml that could
    // not be parsed is the reason a provider the user expected is missing, and
    // burying that in a JSON field nobody prints is how "it just isn't found"
    // becomes an hour of debugging.
    for e in &result.errors {
        eprintln!("warning: {}: {}", e.path.display(), e.message);
    }

    if let Some(path) = &args.write_index {
        let index = provider_scan::ProviderIndex::from_scan(&roots, &result);
        index.write(path)?;
        if !args.lines && !args.json {
            println!(
                "wrote provider index {} ({} provider(s), {} input(s))",
                path.display(),
                index.providers.len(),
                index.inputs.len()
            );
            return Ok(());
        }
    }

    if let Some(spec) = &args.resolve {
        let (kind, name) = spec.split_once(':').ok_or_else(|| {
            eyre::eyre!("--resolve takes KIND:NAME (e.g. `rmw:zenoh`), got {spec:?}")
        })?;
        let r =
            provider_scan::resolve_unique(&result, kind, name).map_err(|e| eyre::eyre!("{e}"))?;
        // The root's ORIGIN, not only its index: "root[3] won" is unactionable
        // until you know whether root 3 came from the repository's `nros.toml`
        // or from a variable exported in this shell — those have different
        // fixes, and only one of them is visible in a diff.
        let origin = |i: usize| {
            search_path
                .roots
                .get(i)
                .map(|r| r.origin.label())
                .unwrap_or("?")
        };
        println!(
            "{kind}:{name} -> {}  [{}]  root[{}] ({})",
            r.winner.dir.display(),
            r.winner.package,
            r.winner.root_index,
            origin(r.winner.root_index),
        );
        // Shadowing is a legitimate workflow, so it is reported rather than
        // rejected — but never silently, because a user's overlay quietly
        // losing is the failure that costs an afternoon.
        for s in &r.shadowed {
            println!(
                "  shadows  {}  [{}]  root[{}] ({})",
                s.dir.display(),
                s.package,
                s.root_index,
                origin(s.root_index),
            );
        }
        // RFC-0119 D4 — what a build or run resolving this name would do with
        // the override. Said, not done: this is a listing.
        if let Ok(policy) = crate::provider_overrides::policy(&workspace, &[]) {
            use cargo_nano_ros::provider_overrides::{PolicyResolveError, resolve_provider};
            match resolve_provider(&result, kind, name, &policy) {
                Ok(p) => {
                    if let Some(o) = &p.overriding {
                        println!("  override {}", o.status.label());
                    }
                    for w in &p.warnings {
                        println!("  warning  {w}");
                    }
                }
                Err(PolicyResolveError::Override(e)) => {
                    println!("  REFUSED when resolved: {e}");
                }
                Err(PolicyResolveError::Scan(_)) => {}
            }
        }
        return Ok(());
    }

    if args.lines {
        // Unfiltered by --kind on purpose: cmake filters the rows it wants, and
        // a `--lines --kind rmw` that silently dropped board rows would make a
        // caller's "no board providers" indistinguishable from "I asked wrong".
        print!(
            "{}",
            provider_scan::ProviderIndex::from_scan(&roots, &result).to_lines()
        );
        return Ok(());
    }

    let kind = args.kind.as_deref();
    let matching = |p: &&provider_scan::ProviderPackage| match kind {
        Some(k) => p.provides.iter().any(|pr| pr.kind == k),
        None => true,
    };

    // phase-420 W6 — computed over the WHOLE scan, then filtered by `--kind`
    // when rendering. Computing it over the filtered set instead would let
    // `--kind rmw` report a board collision as if it were not there, which is
    // the "a narrower question got a different answer" shape `--lines` already
    // documents one branch up.
    let shadowed: Vec<provider_scan::Shadowing> = provider_scan::shadowing(&result)
        .into_iter()
        .filter(|s| kind.is_none_or(|k| s.kind == k))
        .collect();

    // RFC-0119 D4 — every override, with whether the workspace declared it.
    // A listing never refuses (a stray copy nobody selects must not get in the
    // way); it says what a resolution of each name would do.
    let policy = match crate::provider_overrides::policy(&workspace, &[]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("warning: provider overrides not read: {e}");
            cargo_nano_ros::provider_overrides::OverridePolicy::new(
                &workspace,
                &Default::default(),
                &[],
            )
        }
    };
    let override_rows = cargo_nano_ros::provider_overrides::report(&result, &policy);

    if args.json {
        let rows: Vec<serde_json::Value> = result
            .providers
            .iter()
            .filter(matching)
            .map(|p| {
                serde_json::json!({
                    "package": p.package,
                    "dir": p.dir,
                    "root": roots[p.root_index],
                    "provides": p.provides.iter()
                        .filter(|pr| kind.is_none_or(|k| pr.kind == k))
                        .map(|pr| serde_json::json!({"kind": pr.kind, "name": pr.name}))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                // `roots` keeps its shape — a flat array of paths, indexable by
                // the `root_index` every other surface prints. The provenance
                // is ADDED beside it rather than folded into it, so a consumer
                // reading `roots[i]` today still reads a path tomorrow.
                "roots": roots,
                "search_path": search_path.roots.iter().map(|r| serde_json::json!({
                    "path": r.path,
                    "origin": r.origin.label(),
                    "exists": r.exists,
                    "as_written": r.as_written,
                    // phase-527 W2d — a source root outside the workspace is
                    // allowed, and never silent.
                    "outside_workspace": r.origin.is_source()
                        && !r.path.starts_with(&workspace),
                })).collect::<Vec<_>>(),
                "packages_seen": result.packages_seen(),
                "providers": rows,
                // Where the declarations were read from (RFC-0119 D4): the
                // file, and its table, so a reader knows what to edit.
                "overrides_file": policy.file.label(),
                "overrides_read_from": policy.declared_in,
                "overrides": override_rows.iter().map(|r| {
                    use cargo_nano_ros::provider_overrides::ReportRow;
                    match r {
                        ReportRow::Override(o) => serde_json::json!({
                            "kind": o.kind,
                            "name": o.name,
                            "winner": o.winner.dir,
                            "shadowed": o.shadowed.iter().map(|p| &p.dir).collect::<Vec<_>>(),
                            "status": o.status.label(),
                        }),
                        ReportRow::Stale(e) => serde_json::json!({
                            "status": "stale", "message": e.to_string(),
                        }),
                        ReportRow::Duplicate(e) => serde_json::json!({
                            "status": "duplicate", "message": e.to_string(),
                        }),
                        ReportRow::Unused { name, as_written } => serde_json::json!({
                            "name": name, "declared": as_written, "status": "unused",
                        }),
                    }
                }).collect::<Vec<_>>(),
                "shadowing": shadowed.iter().map(|s| serde_json::json!({
                    "kind": s.kind,
                    "name": s.name,
                    "same_root_tie": s.same_root_tie,
                    "winner": {"package": s.winner.package, "dir": s.winner.dir,
                               "root": s.winner.root_index},
                    "shadowed": s.shadowed.iter().map(|p| serde_json::json!({
                        "package": p.package, "dir": p.dir, "root": p.root_index,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            }))?
        );
        return Ok(());
    }

    print!(
        "{}",
        render_provider_listing(&search_path, &result, kind, &shadowed)
    );
    print!("{}", render_outside_roots(&workspace, &search_path));
    print!(
        "{}",
        crate::provider_overrides::render_report(&result, &policy)
    );
    Ok(())
}

/// The human-readable `nros ws providers` table.
///
/// Split out from [`run_providers`] so the shadowing report is TESTABLE. It is
/// the surface RFC-0087 D6 specifies ("prints each package's kind, the root it
/// came from, and what it hid"), and a report nothing asserts on is a report
/// that quietly stops reporting — which is the failure this whole wave is
/// about.
fn render_provider_listing(
    search_path: &provider_scan::SearchPath,
    result: &provider_scan::ScanResult,
    kind: Option<&str>,
    shadowed: &[provider_scan::Shadowing],
) -> String {
    use std::fmt::Write as _;

    let matching = |p: &&provider_scan::ProviderPackage| match kind {
        Some(k) => p.provides.iter().any(|pr| pr.kind == k),
        None => true,
    };
    let mut out = String::new();

    for (i, root) in search_path.roots.iter().enumerate() {
        let _ = writeln!(
            out,
            "root[{i}] {path}  ({origin}){missing}",
            path = root.path.display(),
            origin = root.origin.label(),
            missing = if root.exists {
                ""
            } else {
                "  MISSING — nothing scanned"
            },
        );
    }

    let mut listed = 0usize;
    for p in result.providers.iter().filter(matching) {
        for pr in p
            .provides
            .iter()
            .filter(|pr| kind.is_none_or(|k| pr.kind == k))
        {
            // RFC-0087 D6 — "each package's kind, the root it came from, and
            // what it hid". The first two were already here; the third is what
            // separates a search PATH from a pile, and it is printed on the row
            // the reader is already looking at rather than in a section they
            // would have to know to scroll to.
            let contest = shadowed
                .iter()
                .find(|s| s.kind == pr.kind && s.name == pr.name);
            let _ = writeln!(
                out,
                "  {kind:<9} {name:<18} {pkg:<22} root[{root}] {dir}{note}",
                kind = pr.kind,
                name = pr.name,
                pkg = p.package,
                root = p.root_index,
                dir = p.dir.display(),
                // Named on the loser's own row too: a reader scanning the flat
                // list must not take a row that will never be selected for one
                // that will. A TIE marks every row it involves, the
                // highest-precedence one included — there is no winner among
                // them, so singling one out would name a selection that will
                // not happen.
                note = match contest {
                    Some(s) if s.same_root_tie => "  (AMBIGUOUS — see below)".to_string(),
                    Some(s) if s.winner.dir != p.dir =>
                        format!("  (shadowed by root[{}])", s.winner.root_index),
                    _ => String::new(),
                },
            );
            // What this one hid, on the winner's row.
            if let Some(s) = contest.filter(|s| s.winner.dir == p.dir && !s.same_root_tie) {
                for hidden in &s.shadowed {
                    let _ = writeln!(
                        out,
                        "      shadows  {pkg:<22} root[{root}] {dir}",
                        pkg = hidden.package,
                        root = hidden.root_index,
                        dir = hidden.dir.display(),
                    );
                }
            }
            listed += 1;
        }
    }

    // The denominator matters: "0 providers" from a scan that saw 200 packages
    // is a migration in progress, while "0 providers" from one that saw 0 is a
    // search path pointing somewhere wrong. Without this they look identical.
    let _ = writeln!(
        out,
        "{listed} provision(s) from {} package(s) with an export, {} package(s) scanned",
        result.providers.iter().filter(matching).count(),
        result.packages_seen(),
    );

    // A count, not a repetition of the rows: the rows above already name every
    // loser, and the number exists so a reader who was not looking for
    // shadowing still learns that some happened.
    let (ties, overlays): (Vec<_>, Vec<_>) = shadowed.iter().partition(|s| s.same_root_tie);
    if !overlays.is_empty() {
        let _ = writeln!(
            out,
            "{n} contested provision(s), {hidden} package(s) shadowed: a LATER search \
             root overlays an earlier one, and every loser is named on the winner's row.",
            n = overlays.len(),
            hidden = overlays.iter().map(|s| s.shadowed.len()).sum::<usize>()
        );
    }
    // Ambiguity is not shadowing and must not be counted as it: there is no
    // winner to name, and a build that asks for one of these by name gets
    // `ResolveError::Ambiguous` rather than a provider.
    //
    // Reported as a FACT, not as a defect. Some families are legitimately
    // claimed twice in one root and separated by their descriptor — `board`
    // `threadx` is claimed by `nros-board-threadx-linux` and
    // `nros-board-threadx-qemu-riscv64`, and `provider_scan::candidates`
    // exists for exactly that (phase-348 W2's finding: a flat "two packages,
    // one name is an error" rule would reject a shipping arrangement). So this
    // says what is true of a by-NAME lookup and does not prescribe a rename
    // that would be wrong advice for half the cases it prints on.
    for s in ties {
        let _ = writeln!(
            out,
            "AMBIGUOUS {kind}:{name} — claimed by {n} packages in root[{root}], which \
             has no internal precedence, so `--resolve {kind}:{name}` refuses. A caller \
             with its own discriminator (a board descriptor's `target_contains`) still \
             resolves it; anything else needs one of them renamed or moved to another root.",
            kind = s.kind,
            name = s.name,
            n = s.shadowed.len() + 1,
            root = s.winner.root_index,
        );
    }
    out
}

// =============================================================================
// `nros ws env`
// =============================================================================

fn run_env(args: EnvArgs) -> Result<()> {
    let roots = resolve_env_roots(args.workspace.as_deref())?;
    print!("{}", env_line(&roots, args.shell));
    Ok(())
}

/// The shell line `nros ws env` prints for `roots`, the user's own value
/// kept after them. Issue 3141: one root prints exactly what one root always
/// printed; several are `:`-joined (POSIX) or separate list items (fish).
fn env_line(roots: &[PathBuf], shell: Shell) -> String {
    let entries: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
    match shell {
        Shell::Posix => format!(
            "export NROS_INTERFACE_SEARCH_PATH=\"{}:${{NROS_INTERFACE_SEARCH_PATH:-}}\"\n",
            join_search_path_shell(&entries)
        ),
        Shell::Fish => {
            let items: Vec<String> = entries.iter().map(|e| format!("\"{e}\"")).collect();
            format!(
                "set -gx NROS_INTERFACE_SEARCH_PATH {} $NROS_INTERFACE_SEARCH_PATH\n",
                items.join(" ")
            )
        }
    }
}

/// [`resolve_env_root`], and with no explicit path the rest of the
/// directory's interface roots ([`interface_search_roots`], issue 3141).
fn resolve_env_roots(arg: Option<&Path>) -> Result<Vec<PathBuf>> {
    if arg.is_some() {
        return Ok(vec![resolve_env_root(arg)?]);
    }
    interface_search_roots(&std::env::current_dir()?, &[])
}

/// Resolve the dir the cmake-side smart Find-stub will scan as a
/// `NROS_INTERFACE_SEARCH_PATH` entry. Mirrors `sync`'s dual-mode
/// detection so a `cd <my_pkg> && eval "$(nros ws env)"` from inside a
/// standalone pkg works the same as one run at a colcon workspace root.
///
/// Resolution order:
///   1. Explicit path arg → use it.
///   2. `<cwd>/src/<sub>/package.xml` exists → use `<cwd>/src`.
///   3. `<cwd>/package.xml` exists → use `<cwd>`: the package is the entry.
///      Never its parent: an entry is searched at any depth, and a
///      package's parent may be a home directory.
///   4. Fallback → `<cwd>/src` (legacy default; may not exist).
fn resolve_env_root(arg: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = arg {
        return std::fs::canonicalize(p).map_err(|e| eyre!("ws env: {}: {e}", p.display()));
    }
    interface_search_root(&std::env::current_dir()?)
}

/// [`resolve_env_root`]'s rules 2-4, from `cwd` rather than the process's
/// working directory. `nros configure` asks it for the project it configures
/// (phase-530 W1, RFC-0120 D2: configure computes the interface search path
/// itself, retiring `eval "$(nros dev ws env)"`).
pub(crate) fn interface_search_root(cwd: &Path) -> Result<PathBuf> {
    let src = cwd.join("src"); // source-root: interface-search-path
    if src.is_dir() && has_pkg_subdir(&src) {
        return std::fs::canonicalize(&src).map_err(|e| eyre!("ws env: {}: {e}", src.display()));
    }
    if cwd.join("package.xml").is_file() {
        return std::fs::canonicalize(cwd).map_err(|e| eyre!("ws env: {}: {e}", cwd.display()));
    }
    // Fallback — caller might not be in a pkg/workspace dir. Use ./src
    // and surface the error from canonicalize if it doesn't exist.
    std::fs::canonicalize(&src).map_err(|e| {
        eyre!(
            "ws env: {}: {e}\n\
                            (no `src/<pkg>/package.xml` colcon layout and no `package.xml` \
                            at cwd — pass an explicit path arg)",
            src.display()
        )
    })
}

/// Issue 3141 -- every directory the interface search path names for `ws`,
/// in order: the ONE list each writer of `NROS_INTERFACE_SEARCH_PATH` renders
/// in its own spelling.
///
/// 1. [`interface_search_root`] (canonical `<ws>/src`, or a standalone
///    package's parent), exactly as before;
/// 2. the other [`package_root_dirs`] (`nros.toml` `package_paths`, or exactly
///    the `--base-paths` roots), canonical, in resolver order;
/// 3. for a standalone package, the interface packages beside it
///    ([`sibling_interface_packages`]).
///
/// Every reader searches an entry at any depth, as colcon does, so a grouped
/// workspace (`src/<group>/<pkg>`) needs no entry of its own.
///
/// The user's exported value is not in it: each writer appends that itself.
/// Each directory appears once. Same-name packages in two roots are refused
/// by [`scan_workspace`], as by every lookup.
///
/// Entry 1 is absent when the workspace has no `src/` and is not itself a
/// package: a workspace configured only through `package_paths` still gets
/// those (#6219).
///
/// # Errors
///
/// When there is no interface root at all: [`interface_search_root`]'s
/// error, as before.
pub(crate) fn interface_search_roots(ws: &Path, base_paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    Ok(workspace_interface_paths(ws, base_paths)?
        .into_iter()
        .map(|p| p.dir)
        .collect())
}

/// [`interface_search_roots`], each entry with the reason it is listed.
///
/// # Errors
///
/// As [`interface_search_roots`].
fn workspace_interface_paths(
    ws: &Path,
    base_paths: &[PathBuf],
) -> Result<Vec<cargo_nano_ros::interface_paths::InterfacePath>> {
    use cargo_nano_ros::interface_paths::{InterfacePath, Origin};
    let first = interface_search_root(ws);
    let mut out: Vec<InterfacePath> = Vec::new();
    let mut add = |dir: &Path, origin: Origin| {
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !out.iter().any(|p| p.dir == dir) {
            out.push(InterfacePath { dir, origin });
        }
    };
    if let Ok(first) = &first {
        add(first, Origin::Workspace);
    }
    // `package_roots` reads the workspace root as `home`; its `src` is
    // entry 1's own directory in a colcon layout.
    // source-root: interface-search-path
    let home = ws.join("src");
    if let Ok(sources) = package_roots(ws, base_paths, &home) {
        for r in &sources.roots {
            let origin = match r.origin {
                _ if !r.exists => continue,
                provider_scan::RootOrigin::Workspace => Origin::Workspace,
                provider_scan::RootOrigin::PackagePaths => Origin::PackagePaths,
                provider_scan::RootOrigin::BasePaths => Origin::BasePaths,
                // The nano-ros tree and NROS_PACKAGE_PATH hold providers.
                _ => continue,
            };
            add(&r.path, origin);
        }
        if ws.join("package.xml").is_file() && !has_pkg_subdir(&home) {
            for sibling in sibling_interface_packages(ws) {
                add(&sibling, Origin::Beside);
            }
        }
    }
    match first {
        Err(e) if out.is_empty() => Err(e),
        _ => Ok(out),
    }
}

/// The interface packages in the same directory as the standalone package at
/// `pkg_dir`, sorted: a package configured on its own finds the message
/// package checked out beside it. Only the directory's own children are
/// looked at, never below them.
pub(crate) fn sibling_interface_packages(pkg_dir: &Path) -> Vec<PathBuf> {
    let Ok(own) = std::fs::canonicalize(pkg_dir) else {
        return Vec::new();
    };
    let Some(entries) = own.parent().and_then(|p| std::fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|d| *d != own && !nros_pkg_index::walk_prunes(d))
        .filter(|d| {
            std::fs::read_to_string(d.join("package.xml"))
                .is_ok_and(|body| crate::interface_package::is_interface_package(d, &body))
        })
        .collect();
    out.sort();
    out
}

/// Issue 3141 -- `NROS_INTERFACE_SEARCH_PATH` entries joined for CMake and a
/// `-D`: a `;` list. One entry is that entry's text alone.
pub(crate) fn join_search_path_cmake<S: AsRef<str>>(entries: &[S]) -> String {
    entries
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(";")
}

/// Issue 3141 -- the same entries joined for a POSIX shell line: `:`, the
/// separator a user's own exported value uses.
pub(crate) fn join_search_path_shell<S: AsRef<str>>(entries: &[S]) -> String {
    entries
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(":")
}

// =============================================================================
// `nros sync` — pre-cargo codegen + patch-table writer
// =============================================================================

/// Scanned workspace pkg.
#[derive(Debug, Clone)]
struct WsPkg {
    name: String,
    dir: PathBuf,
    manifest: PathBuf,
    /// True iff msg pkg (member_of_group=rosidl_interface_packages OR
    /// msg/srv/action dirs).
    is_msg_pkg: bool,
    /// True iff `Cargo.toml` at root.
    is_rust_pkg: bool,
    /// Pkg names declared in `<*depend>` tags (filtered for ROS-meta).
    deps: Vec<String>,
    /// Phase 212.M-F.21 — `false` for path-dep targets imported into
    /// `scan` purely so their `<*depend>` rows can be unioned into the
    /// consumer's dep set. These pkgs are NOT cargo-build entry points
    /// and must not become `[patch.crates-io]` authorities. `true` for
    /// the originally-requested single-pkg dir or every workspace-mode
    /// scan hit.
    is_patch_consumer: bool,
}

impl WsPkg {
    /// True iff this pkg needs a `[patch.crates-io]` authority — a Rust pkg
    /// that builds against the generated msg crates / nros-* runtime via
    /// cargo, so cargo must resolve those path-patches from its authority.
    ///
    /// Phase-265 W5b: a pkg that BOTH defines msgs (`is_msg_pkg`, e.g. an
    /// inline `msg/` dir) AND carries a hand `Cargo.toml` is still a consumer
    /// — `native/custom-msg`, `zephyr .../talker-aemv8r`. The old filter
    /// excluded `is_msg_pkg`, silently dropping these ("no Rust consumer
    /// pkgs"). Pure interface packages never carry a *source* `Cargo.toml`
    /// (the crate is generated into `generated/`), so `is_rust_pkg` already
    /// excludes them without the `!is_msg_pkg` guard. `is_patch_consumer`
    /// still excludes path-dep import targets (the Entry→Component walk).
    fn needs_patch_authority(&self) -> bool {
        self.is_rust_pkg && self.is_patch_consumer
    }
}

// phase-267 W1c/C3e — generate `<bringup>/nros-bridge.toml` for every bringup
// whose `system.toml` declares a `[[bridge]]`. Plans the bringup (resolving each
// bridge topic NAME to its ROS type from the node pkgs' synthetic `publishes`
// metadata — pre-build, no sidecar), then renders the runtime bridge config the
// entry's `nros_bridge::run_from_config` consumes. No bridge ⇒ no file written
// (and a stale one is removed). Non-bridge workspaces never plan here.
// R-code UX — materialize each bringup's SystemModel as part of `nros
// sync`, so the user's canonical flow (sync → west/cargo/cmake) never
// hand-runs the resolver. For every pkg with a `launch/` dir: resolve
// `config/system_model.yaml` when it is missing or older than any input
// (launch XMLs, system.toml). When the helper is absent, a model that needs no
// refresh is used as-is; a model that DOES need one is a hard error, never a
// silent staleness.
// Multi-launch bringups also refresh per-launch `config/<name>_model.yaml`
// siblings that were previously committed (variant models stay opt-in:
// only refreshed, never created, for non-default launches).
//
// Issue 0320 / phase-460 W1 (issue 1420) -- ~~`model_provenance_stale`~~ moved to
// `crate::model_gate::provenance_stale`. It lived here where only `run_sync`
// could call it, which is how a refused resolve left a model every OTHER
// consumer trusted; now every door calls the one gate.

/// Issue 1460 — the file a resolve writes before it is promoted to `model`.
///
/// It was `<model>.resolving`, one name for every resolve of that model, so two
/// `nros sync` processes resolving the same model (two lanes syncing one
/// workspace, a hand run beside a recipe) shared it: the first to finish
/// renamed the file away, and the other died reading or renaming a staged file
/// that it had just been told existed. The name now carries the process id and
/// a per-process sequence number, so no two resolves can reach the same staged
/// file. The promotion stays a `rename` within one directory, so it remains
/// atomic, and a racing resolve of the same model still ends with one complete
/// model in place rather than a mix. Every reader of the models directory
/// selects by suffix (`_model.yaml`, `.census.json`, ...), so a staged name
/// left behind by a killed process is never read as a model.
fn staged_model_path(model: &Path) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = model.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".resolving.{}.{seq}", std::process::id()));
    model.with_file_name(name)
}

/// Issue 0427 — record the resolver PIN (`NROS_PLAY_LAUNCH_SHA`) into a freshly
/// resolved model's `meta.resolver`, so [`crate::model_gate::provenance_stale`] treats a
/// resolver change as staleness. Overwrites the resolver's own unreliable
/// self-version (it stamped `0.1.0` at v0.1.4). Called on the STAGED file before
/// it is promoted, so a mid-resolve failure leaves no half-stamped model.
/// #6636 (rlm register K20) -- a model resolved against another target's
/// platform file carries that target's `measured:` facts folded into its
/// contracts, and `meta.target` names that target. The census borrow
/// (#6091) files such a model for the host, so before it is written, its
/// timer jitter is replaced by the host's own measured jitter: the host
/// platform file beside the launch (`<stem>.system.<target>.yaml`), or none
/// when the host has no platform file or measured nothing. Returns what it
/// did, for the sync's own line.
fn refold_for_own_target(staged: &Path, launch: &Path, own_target: &str) -> Result<String> {
    let stem = launch
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.trim_end_matches(".launch.xml"))
        .unwrap_or_default();
    let platform = launch.with_file_name(format!("{stem}.system.{own_target}.yaml"));
    let measured = if platform.is_file() {
        Some(
            ros_launch_manifest_sched::platform::parse_platform_file(&platform)
                .map_err(|e| eyre::eyre!("read {}: {e}", platform.display()))?
                .measured,
        )
    } else {
        None
    };
    let raw = std::fs::read_to_string(staged)
        .wrap_err_with(|| format!("read staged model {}", staged.display()))?;
    let mut model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
        .map_err(|e| eyre::eyre!("parse staged model {}: {e}", staged.display()))?;
    let folded_for = model.meta.target.clone().unwrap_or_default();
    if !nros_orchestration_ir::target_facts::refold_for_target(
        &mut model,
        own_target,
        measured.as_ref(),
    ) {
        return Ok(String::new());
    }
    let yaml = model
        .to_yaml_string()
        .map_err(|e| eyre::eyre!("serialize staged model {}: {e}", staged.display()))?;
    std::fs::write(staged, yaml)
        .wrap_err_with(|| format!("write staged model {}", staged.display()))?;
    Ok(match measured {
        Some(_) => format!(
            "; its timer jitter is {own_target}'s own `measured:` ({}), not {folded_for}'s",
            platform.display()
        ),
        None => format!(
            "; {folded_for}'s measured timer jitter was dropped, since {own_target} has no \
             platform file measuring its own"
        ),
    })
}

fn stamp_resolver_pin(staged: &Path) -> Result<()> {
    let raw = std::fs::read_to_string(staged)
        .wrap_err_with(|| format!("read staged model {}", staged.display()))?;
    let mut model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
        .map_err(|e| eyre::eyre!("parse staged model {}: {e}", staged.display()))?;
    model.meta.resolver = Some(ros_launch_manifest_model::ResolverInfo {
        tool: "nros-launch-resolve".into(),
        version: crate::configure_stamp::resolver_pin(),
    });
    let yaml = model
        .to_yaml_string()
        .map_err(|e| eyre::eyre!("serialize staged model {}: {e}", staged.display()))?;
    std::fs::write(staged, yaml)
        .wrap_err_with(|| format!("write staged model {}", staged.display()))?;
    Ok(())
}

// phase-326 (issue 0364) — the exact launch-argument binding a committed
// model was resolved from (`meta.args`). Re-resolving MUST replay it: the
// binding reaches the parser, where `<arg>` defaults and `if=`/`unless=`
// conditions evaluate, so a per-host variant model
// (`multihost_robot1_model.yaml`, resolved with `host:=robot1`) re-resolved
// without its binding would silently become the default configuration.
// Unparsable/missing model ⇒ empty binding (the plain resolve).
// phase-330 W4.0 / phase-460 W1 -- `launch_include_names` moved to
// `crate::model_gate`, whose launch-tree walk asks the same question.

/// issue 0409 direction 3 — a resolved model must actually CARRY the params its
/// inputs declared.
///
/// The stale-resolver failure was silent because nothing checked the output: a
/// binary predating `apply_params_to_nodes` writes a well-formed model with
/// every `[[component]].params` / `params_files` quietly absent.
///
/// The check has to separate two absences that look identical in the file:
///
/// - **dropped** — the launch tree HAS the node, so the projection had a target
///   and produced nothing. That is the data loss.
/// - **unbound** — the component declares params but this variant's launch tree
///   contains no matching node. Legitimate (a component absent from one
///   variant), and `features/`'s bringups do it today because W2b prefixed the
///   component names while the launch files kept the bare ones.
///
/// A correct resolver already reports the second case in `meta.diagnostics`
/// ("declares params but has no matching launch node"), so its DIAGNOSTIC is
/// the evidence that it considered the declaration at all. A stale one emits
/// neither params nor diagnostics — which is exactly what this rejects.
///
/// Matching is by PACKAGE, not by name: the node records `pkg`, and the
/// component/node name mismatch above would make a name comparison report
/// dropped params for every correctly-unbound component.
fn verify_params_projected(model_path: &Path, system_toml: &Path) -> Result<()> {
    if !system_toml.is_file() {
        return Ok(());
    }
    let Ok(raw) = nros_system_include::read_to_string(system_toml) else {
        return Ok(());
    };
    let Ok(sys) = toml::from_str::<toml::Value>(&raw) else {
        return Ok(());
    };
    // (component name, pkg) for every component declaring params.
    let declaring: Vec<(String, String)> = sys
        .get("component")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|c| {
                    c.get("params")
                        .and_then(|p| p.as_table())
                        .is_some_and(|t| !t.is_empty())
                        || c.get("params_files")
                            .and_then(|p| p.as_array())
                            .is_some_and(|a| !a.is_empty())
                })
                .filter_map(|c| {
                    Some((
                        c.get("name")?.as_str()?.to_string(),
                        c.get("pkg")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    if declaring.is_empty() {
        return Ok(());
    }

    let Ok(text) = std::fs::read_to_string(model_path) else {
        return Ok(());
    };
    let Ok(model) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text) else {
        return Ok(());
    };

    let diagnostics: String = model
        .get("meta")
        .and_then(|m| m.get("diagnostics"))
        .and_then(|d| d.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|d| d.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();

    let nodes = model
        .get("structure")
        .and_then(|s| s.get("nodes"))
        .and_then(|n| n.as_mapping());

    let mut dropped: Vec<String> = Vec::new();
    for (name, pkg) in &declaring {
        // A node from this component's package, if the variant instantiates one.
        let node = nodes.and_then(|m| {
            m.iter()
                .find(|(_, v)| v.get("pkg").and_then(|p| p.as_str()) == Some(pkg.as_str()))
        });
        match node {
            Some((key, value)) => {
                let has_params = value
                    .get("params")
                    .and_then(|p| p.as_mapping())
                    .is_some_and(|m| !m.is_empty());
                if !has_params {
                    dropped.push(format!(
                        "  `{name}` (pkg {pkg}) → node {} has no params",
                        key.as_str().unwrap_or("?")
                    ));
                }
            }
            None if diagnostics.contains(name.as_str()) => {} // reported unbound: legitimate
            None => dropped.push(format!(
                "  `{name}` (pkg {pkg}) → no node from this pkg, and no diagnostic explaining why"
            )),
        }
    }

    if dropped.is_empty() {
        return Ok(());
    }
    bail!(
        // See issue 0409.
        "the resolver did not project these declared params:\n{}\n\n\
         A resolver predating `apply_params_to_nodes` (rlm v0.1.1) writes a well-formed\n\
         model with every `params` / `params_files` silently absent. Rebuild it:\n\
         \n    ./scripts/bootstrap.sh      (contributors: just setup-launch-resolve)\n\
         \n\
         If a component is deliberately absent from this variant, the resolver says so in\n\
         `meta.diagnostics` and this check accepts it — an empty diagnostics list next to a\n\
         declaring component is the signal that nothing looked at the declaration.",
        dropped.join("\n")
    )
}

/// The WARNING-severity entries of a resolved model's `meta.diagnostics`
/// (issue 1372).
///
/// The resolver renders each checker finding as `[<rule>] <severity>: <msg>`,
/// optionally prefixed by the scope file. Errors never reach a written model
/// (the resolver refuses emission), and infos are deliberately left in the
/// file. An unreadable model yields nothing: this is a report, and the
/// consumers that NEED the model already refuse one they cannot parse.
fn resolver_warnings(model_path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(model_path) else {
        return Vec::new();
    };
    let Ok(model) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text) else {
        return Vec::new();
    };
    model
        .get("meta")
        .and_then(|m| m.get("diagnostics"))
        .and_then(|d| d.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|d| d.as_str())
                .filter(|d| d.contains("] warning:"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn model_recorded_args(model_path: &Path) -> Vec<(String, String)> {
    let Ok(raw) = std::fs::read_to_string(model_path) else {
        return Vec::new();
    };
    let Ok(model) = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw) else {
        return Vec::new();
    };
    model.meta.args.into_iter().collect()
}

/// phase-330 / issue 0392 C — a throwaway ament prefix over the workspace's own
/// packages, so `$(find-pkg-share <pkg>)` resolves WITHOUT an install step.
///
/// A nav2-style launch file includes its sibling by
/// `$(find-pkg-share secondary_node)/launch/…`, which the resolver answers
/// through `AMENT_PREFIX_PATH` — i.e. from INSTALLED packages. The fixture's
/// packages exist only as sources, so the resolve died with "Package
/// 'secondary_node' not found. Ensure the package is installed and sourced."
///
/// The planner used to synthesise exactly this (the fixture's launch file still
/// carries a comment describing it), but that path went with the launch-XML
/// parser in phase-296 R4 and nothing replaced it for the resolver. This
/// restores it: `<tmp>/share/<pkg>` symlinks to each package's source dir,
/// PREPENDED to any existing `AMENT_PREFIX_PATH` so a real ROS install is still
/// found for everything else.
///
/// Issue 1861 — each package is also REGISTERED, with the empty marker
/// `<tmp>/share/ament_index/resource_index/packages/<pkg>` a real install
/// carries. The resolver finds a package the way `ament_index` does (play_launch
/// `aab9507a`, inside our `d23720c7` pin): a prefix counts only if it registers
/// the package, so the symlinks alone found nothing and `nav2_compat_smoke`
/// failed its resolve on every pin since.
///
/// The directory lives as long as the returned handle; the caller holds it for
/// the duration of the sync.
#[cfg(unix)]
fn synth_ament_prefix(scan: &[WsPkg]) -> Option<(tempfile::TempDir, std::ffi::OsString)> {
    let dir = tempfile::TempDir::new().ok()?;
    let share = dir.path().join("share");
    let index = share.join("ament_index/resource_index/packages");
    std::fs::create_dir_all(&index).ok()?;
    let mut linked = 0usize;
    for pkg in scan {
        let dest = share.join(&pkg.name);
        if dest.exists() {
            continue;
        }
        if std::os::unix::fs::symlink(&pkg.dir, &dest).is_ok()
            && std::fs::write(index.join(&pkg.name), "").is_ok()
        {
            linked += 1;
        }
    }
    if linked == 0 {
        return None;
    }
    let mut value = std::ffi::OsString::from(dir.path());
    if let Some(existing) = std::env::var_os("AMENT_PREFIX_PATH")
        && !existing.is_empty()
    {
        value.push(":");
        value.push(existing);
    }
    Some((dir, value))
}

#[cfg(not(unix))]
fn synth_ament_prefix(_scan: &[WsPkg]) -> Option<(tempfile::TempDir, std::ffi::OsString)> {
    None
}

/// phase-531 W2 (RFC-0121 D2/D7) — the warning for a `system.toml` beside a
/// package's code, one line per package.
///
/// `system.toml` is the project layer and lives only in a bringup package
/// (`package.xml` + `system.toml`, no build file). A `system.toml` beside a
/// `Cargo.toml` or `CMakeLists.txt` is the standalone shape RFC-0121 retires.
/// This is a warning while the tree migrates (phase-531 W6); W7 step 9 makes it
/// a refusal. The predicate is `leaf_system::is_package_dir`, the one the
/// readers use, so the warning fires exactly where the leaf road would be
/// taken.
fn system_toml_beside_code_warnings(dirs: &[&Path]) -> Vec<String> {
    use nros_orchestration_ir::leaf_system;
    system_toml_beside_code(dirs)
        .into_iter()
        .map(|d| {
            // Issue 2394: the user-tier home is `nros configure --migrate`;
            // the refusal is RFC-0121 D7 (phase-531 W7 step 9).
            format!(
                "sync: warning: {} sits beside the package's code; `system.toml` belongs in a \
                 bringup package (`package.xml` + `system.toml`, no build file). \
                 `nros configure --migrate` moves it and says what it moved. A later release \
                 refuses this layout.",
                d.join(leaf_system::SYSTEM_TOML).display(),
            )
        })
        .collect()
}

/// Issue 3093 -- the remedy for a resolve of a HOST model that the
/// resolver's `supervised-fit` refused for want of a supervision tick.
///
/// The resolver's own remedy says to state the monitor's tick in the platform
/// file. On the host that number has nothing behind it: nano-ros implements no
/// posix supervision timer, so a `<stem>.system.posix.yaml` tick is a figure
/// nobody measured. Say so, and name the honest options -- different ones when
/// the host image sits beside cross images of the same launch and arguments,
/// where it is the census producer and runs no monitor at all.
///
/// Empty unless the refusal is that one, for the host target.
///
/// `beside_cross` names the cross target whose platform file `nros configure`
/// also resolved the census model against ([`census_borrow_target`]); when
/// this text is shown, that resolve was refused as well.
pub(crate) fn host_tick_remedy(
    stderr: &str,
    target: Option<&str>,
    beside_cross: Option<&str>,
) -> String {
    let host = nros_orchestration_ir::model_location::HOST_SCHED_TARGET;
    let is_host = target.is_none_or(|t| t == host);
    if !is_host || !is_tick_refusal(stderr) {
        return String::new();
    }
    let common = "\nnano-ros: this model is resolved for the host (`posix`), and the refusal \
                  above asks its platform file for a supervision tick. nano-ros implements no \
                  supervision timer on the host, so no tick there is a measured fact: a \
                  `<stem>.system.posix.yaml` that states one only quiets the check.";
    if let Some(cross) = beside_cross {
        format!(
            "{common} Here the host image shares its launch and arguments with cross images, \
             so it is the census producer: the census runs each component once and never runs \
             a monitor. Its model is therefore also resolved against the `{cross}` board's \
             platform file (`<stem>.system.{cross}.yaml`) for its supervision terms, and that \
             resolve was refused too. Options: (1) state the board's supervision tick and \
             switch, and the mechanism of each supervised budget (`realization:`), in \
             `<stem>.system.{cross}.yaml`; (2) remove the host image and set \
             `[census] on_missing = \"warn\"`, so the cross images build without a census \
             check of their contracts; (3) supervise these budgets with `mechanism: executor` \
             and an analysed bound for every callback, which needs no tick."
        )
    } else {
        format!(
            "{common} Options: (1) supervise these budgets with `mechanism: executor` and an \
             analysed bound for every callback, which needs no tick; (2) state a tick in \
             `<stem>.system.posix.yaml` only if you have measured one on this host; (3) drop \
             `supervise:` from the budgets this host image runs."
        )
    }
}

/// Whether `stderr` is the resolver's `supervised-fit` refusal for want of a
/// supervision tick in the target's platform file.
fn is_tick_refusal(stderr: &str) -> bool {
    stderr.contains("[supervised-fit]")
        && stderr.contains("the detection delay is unknown")
        && stderr.contains("supervision: { tick }")
}

/// Whether `stderr` refuses a model because its target's platform file states
/// no supervision terms: no tick (`supervised-fit`), or no mechanism for a
/// supervised budget (`realization-unstated`).
fn is_supervision_terms_refusal(stderr: &str) -> bool {
    is_tick_refusal(stderr) || stderr.contains("realization-unstated")
}

// #6091 -- the census producer's model borrows a cross board's platform file.
/// The cross target whose platform file a refused HOST resolve is retried
/// against, or `None` when no retry applies.
///
/// A retry applies only to a host model whose images share their launch and
/// arguments with cross images (`first_cross` is then the first cross target,
/// sorted, of that model), and only when the host resolve was refused for
/// want of supervision terms. The host image there is the census producer: it
/// runs each component once and never a monitor, so the host has no
/// supervision terms to state. Every cross model is resolved and
/// supervision-checked against its own platform file anyway, so borrowing one
/// board's terms for the census model checks nothing twice and hides nothing.
pub(crate) fn census_borrow_target<'a>(
    stderr: &str,
    sched_target: Option<&str>,
    first_cross: Option<&'a str>,
) -> Option<&'a str> {
    let host = nros_orchestration_ir::model_location::HOST_SCHED_TARGET;
    let cross = first_cross?;
    (sched_target == Some(host) && cross != host && is_supervision_terms_refusal(stderr))
        .then_some(cross)
}

/// For a model whose images span several targets (`by_target`, keyed by
/// target), the cross target a refused census resolve borrows its supervision
/// terms from: the first cross target in sorted order, so the choice is the
/// same on every run. `None` unless one of the targets is the host's.
fn census_borrow_candidate(
    by_target: &std::collections::BTreeMap<String, Vec<String>>,
) -> Option<&str> {
    let host = nros_orchestration_ir::model_location::HOST_SCHED_TARGET;
    if !by_target.contains_key(host) {
        return None;
    }
    by_target.keys().map(String::as_str).find(|t| *t != host)
}

/// The platform file the resolver says it read (`Scheduling platform file
/// [<channel>]: <path>` on its stderr), if it named one.
fn resolver_platform_file(stderr: &str) -> Option<String> {
    stderr.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("Scheduling platform file [")?;
        let (_, path) = rest.split_once("]: ")?;
        Some(path.trim().to_string()).filter(|p| !p.is_empty())
    })
}

/// The line put AHEAD of the resolver's output when the contract checker
/// refused a spelling a migration rewrites (`stderr` names one), or `""`.
///
/// It names `nros configure --migrate` and the SOURCE files under `bringup`
/// it rewrites: the checker reads a copy under `build/` and names that, and an
/// edit there is overwritten by the next configure. The line avoids the words
/// the quarantine marker's `check` searches for, so the marker still records
/// the checker's own line.
pub(crate) fn migration_remedy(stderr: &str, bringup: &Path) -> String {
    if !crate::rlm_migrate::names_a_migration(stderr) {
        return String::new();
    }
    // The files the migration would change, so the line never names a file it
    // leaves alone.
    let sources: Vec<String> = crate::rlm_migrate::pending_files(bringup)
        .into_iter()
        .map(|p| p.display().to_string())
        .collect();
    let what = if sources.is_empty() {
        format!("the contracts under {}", bringup.display())
    } else {
        sources.join(", ")
    };
    format!(
        "To fix: run `{}` in this project; it rewrites the old spellings in {what}. The \
         checker below names a copy under build/, which the next configure regenerates \
         from that source.\n",
        crate::rlm_migrate::REMEDY
    )
}

/// The directories of `dirs` holding a `system.toml` beside package code: the
/// warning above and `nros configure --migrate` ask the same predicate.
pub(crate) fn system_toml_beside_code(dirs: &[&Path]) -> Vec<PathBuf> {
    use nros_orchestration_ir::leaf_system;
    dirs.iter()
        .filter(|d| d.join(leaf_system::SYSTEM_TOML).is_file() && leaf_system::is_package_dir(d))
        .map(|d| d.to_path_buf())
        .collect()
}

/// phase-445 W3 — the launch file of a single-package leaf, synthesised from
/// the `[[component]]` rows of its `system.toml` into
/// `<leaf>/build/nros/launch/<leaf-dir>/system.launch.xml`.
///
/// `None` when `leaf` is not such a leaf (no `system.toml`, not a package, or
/// still on the retiring manifest keys) or declares no component. Written only
/// when the content changes: the model's staleness check compares its mtime
/// against the launch files', so a rewrite on every sync would re-resolve it
/// on every sync.
fn synthesise_leaf_launch(leaf: &Path) -> Result<Option<PathBuf>> {
    use nros_orchestration_ir::leaf_system;
    if !leaf.join(leaf_system::SYSTEM_TOML).is_file() || !leaf_system::is_package_dir(leaf) {
        return Ok(None);
    }
    let Some(decl) = leaf_system::read(leaf).map_err(|e| eyre::eyre!(e))? else {
        return Ok(None);
    };
    if decl.components.is_empty() {
        return Ok(None);
    }
    let pkg_name = crate::orchestration::launch_synth::discover_pkg_name(leaf).ok();
    let exec = pkg_name
        .as_deref()
        .and_then(|p| crate::orchestration::launch_synth::discover_exec_target(leaf, p).ok());
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
    };
    let mut xml = String::from(
        // See phase-445 W3, RFC-0098 D3.
        "<?xml version=\"1.0\"?>\n\
         <!-- Generated by `nros configure` from this leaf's system.toml [[component]] rows.\n     Do not edit; edit system.toml. -->\n<launch>\n",
    );
    for c in &decl.components {
        let (Some(pkg), Some(name)) = (c.pkg.as_deref().or(pkg_name.as_deref()), c.name.as_deref())
        else {
            bail!(
                "{}: every leaf `[[component]]` needs `pkg` and `name`",
                decl.origin_path().display()
            );
        };
        let exec = exec.as_deref().unwrap_or(name);
        xml.push_str(&format!(
            "  <node pkg=\"{}\" exec=\"{}\" name=\"{}\"/>\n",
            esc(pkg),
            esc(exec),
            esc(name)
        ));
    }
    xml.push_str("</launch>\n");
    // Issue 1813 — the bringup is named by its DIRECTORY, never by
    // `[system] name`: `model_location::model_search_paths` keys every model
    // lookup on `bringup_dir.file_name()`, and `nros plan`'s SYSTEM_PKG only
    // names its output dir. Naming this launch dir anything else is how issue
    // 1296's "no SystemModel" came back.
    let leaf_name = leaf
        .file_name()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("leaf"));
    let dir = leaf
        .join("build")
        .join("nros")
        .join("launch")
        .join(leaf_name);
    let file = dir.join("system.launch.xml");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(xml.as_str()) {
        std::fs::create_dir_all(&dir)
            .wrap_err_with(|| format!("sync: create {}", dir.display()))?;
        std::fs::write(&file, &xml).wrap_err_with(|| format!("sync: write {}", file.display()))?;
    }
    carry_leaf_contract(leaf, &dir)?;
    Ok(Some(dir))
}

/// The generated launch directory of `bringup` and the default model
/// resolved from it, removed when the bringup no longer generates a launch
/// file. Only `nros sync`'s own output under `<ws>/build/` is touched: an
/// authored `launch/` makes [`synthesise_bringup_launch`] return before this.
fn retire_generated_launch(bringup: &Path) -> Result<()> {
    use nros_orchestration_ir::model_location;
    let Some(generated) = model_location::generated_launch_root(bringup) else {
        return Ok(());
    };
    if generated.is_dir() {
        std::fs::remove_dir_all(&generated)
            .wrap_err_with(|| format!("remove {}", generated.display()))?;
    }
    let Some(build_root) = generated
        .ancestors()
        .find(|a| a.ends_with("build"))
        .map(Path::to_path_buf)
    else {
        return Ok(());
    };
    for model in model_location::model_search_paths(bringup, "config/system_model.yaml") {
        if model.starts_with(&build_root) && model.is_file() {
            std::fs::remove_file(&model).wrap_err_with(|| format!("remove {}", model.display()))?;
        }
    }
    Ok(())
}

/// phase-531 W3 (RFC-0121 D3) — the launch file of a bringup with no
/// `launch/` directory, generated from its `[[component]]` rows into
/// `<ws>/build/nros/launch/<bringup>/system.launch.xml`
/// ([`nros_orchestration_ir::model_location::generated_launch_dir`], where
/// every reader looks through `model_location::launch_dir`).
///
/// `None` when `bringup` is not a bringup (no `system.toml`, or one beside
/// code, which is [`synthesise_leaf_launch`]'s) or has its own `launch/`. A
/// bringup with neither `launch/` nor a `[[component]]` row has nothing to
/// run and is refused, naming both remedies. Written only when the content
/// changes, for the same staleness reason as the leaf's.
fn synthesise_bringup_launch(bringup: &Path) -> Result<Option<PathBuf>> {
    use nros_orchestration_ir::{leaf_system, model_location};
    let system = bringup.join(leaf_system::SYSTEM_TOML);
    if !system.is_file() || leaf_system::is_package_dir(bringup) || bringup.join("launch").is_dir()
    {
        return Ok(None);
    }
    let text = nros_system_include::read_to_string(&system)
        .wrap_err_with(|| format!("read {}", system.display()))?;
    let rows = component_rows(&text).map_err(|e| eyre::eyre!("{}: {e}", system.display()))?;
    let Some(dir) = model_location::generated_launch_dir(bringup) else {
        // Issue 2862 -- a launch to generate and no workspace to put it in is
        // refused, naming why, rather than written beside nothing.
        if !rows.is_empty() {
            let why = model_location::workspace_root(bringup)
                .err()
                .unwrap_or_default();
            eyre::bail!(
                "{}: cannot generate its launch file: {why}",
                system.display()
            );
        }
        return Ok(None);
    };
    // RFC-0071 D19 — a bringup whose every image names an OWNED entry runs
    // that entry's own `main`; there is nothing to launch and nothing to say.
    let all_owned = text.parse::<toml::Table>().ok().is_some_and(|t| {
        t.get("image")
            .and_then(|i| i.as_table())
            .is_some_and(|imgs| {
                !imgs.is_empty()
                    && imgs
                        .values()
                        .all(|b| b.get("entry").and_then(|e| e.as_str()).is_some())
            })
    });
    if rows.is_empty() {
        // Nothing generates a launch file for this bringup any more, so one a
        // previous sync generated (and the model resolved from it) is a
        // museum: a planner that finds it sizes the image for components the
        // bringup no longer has. Both are this sync's own output.
        retire_generated_launch(bringup)?;
    }
    if rows.is_empty() && all_owned {
        return Ok(None);
    }
    if rows.is_empty() {
        // RFC-0121 D3 refuses this. Until phase-531 W7 retires the
        // hand-written entry package (step 8), a bringup whose image boots an
        // entry of its own legitimately names neither, so it is a warning that
        // names both remedies, and the bringup resolves no model, as before.
        eprintln!(
            "nros: warning: {}: this bringup has no `launch/` directory and no \
             `[[component]]` row, so nothing says what it runs and no system model is \
             resolved for it. Add a `[[component]]` row (pkg, class, name) to system.toml, \
             or add `launch/system.launch.xml`.",
            system.display()
        );
        return Ok(None);
    }
    let xml = render_component_launch(&rows);
    let write = |file: &Path, body: &str| -> Result<()> {
        if std::fs::read_to_string(file).ok().as_deref() != Some(body) {
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)
                    .wrap_err_with(|| format!("sync: create {}", parent.display()))?;
            }
            std::fs::write(file, body)
                .wrap_err_with(|| format!("sync: write {}", file.display()))?;
        }
        Ok(())
    };
    write(&dir.join("system.launch.xml"), &xml)?;
    // The mirror root's `system.toml` (`model_location::generated_launch_root`):
    // what the resolver records as `system.toml`, so the model matches the
    // authored layout's byte for byte. Consumers read the bringup's own.
    // Issue 2587 — so it is the file's OWN bytes, never the expansion `text`
    // above: the model gate hashes the bringup's file, and a re-serialized
    // copy made every model built through this mirror read as stale.
    let own = nros_system_include::read_own_text(&system)
        .wrap_err_with(|| format!("read {}", system.display()))?;
    write(&model_location::resolve_system_toml(bringup), &own)?;
    // A bringup's contract sidecar sits beside its launch file; with the
    // launch file generated, the authored one beside system.toml is carried,
    // exactly as for a leaf.
    carry_leaf_contract(bringup, &dir)?;
    Ok(Some(dir))
}

/// The `(pkg, name)` of every `[[component]]` row of a `system.toml`. A row
/// missing either is an error: the generated launch file needs both.
pub(crate) fn component_rows(system_toml: &str) -> Result<Vec<(String, String)>, String> {
    let doc: toml::Table = toml::from_str(system_toml).map_err(|e| e.to_string())?;
    let rows = doc
        .get("component")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    rows.iter()
        .map(|row| {
            let get = |k: &str| row.get(k).and_then(|v| v.as_str()).map(str::to_string);
            match (get("pkg"), get("name")) {
                (Some(p), Some(n)) => Ok((p, n)),
                _ => Err("every `[[component]]` row needs `pkg` and `name`".to_string()),
            }
        })
        .collect()
}

/// The generated launch file of a bringup (RFC-0121 D3): one `<node>` per
/// `[[component]]` row, `exec` = the node name (the workspace spelling for a
/// library node, as `examples/workspaces/*` author it).
pub(crate) fn render_component_launch(rows: &[(String, String)]) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
    };
    let mut xml = String::from(
        // See phase-531 W3, RFC-0121 D3.
        "<?xml version=\"1.0\"?>\n\
         <!-- Generated by nros from this bringup's system.toml [[component]] rows.\n     \
         Add launch/system.launch.xml to the bringup to replace it. -->\n<launch>\n",
    );
    for (pkg, name) in rows {
        xml.push_str(&format!(
            "  <node pkg=\"{}\" exec=\"{}\" name=\"{}\"/>\n",
            esc(pkg),
            esc(name),
            esc(name)
        ));
    }
    xml.push_str("</launch>\n");
    xml
}

/// The contract sidecar a single-package leaf authors, carried beside the
/// launch file this sync synthesised for it.
///
/// phase-454 W12 (RFC-0100 D3). The resolver finds a contract through the
/// PROVIDER-SIDECAR channel — `<launch-file-dir>/<stem>.contract.yaml` — and a
/// leaf's launch file lives in a generated directory, which is not somewhere a
/// user can author anything. So the leaf states its contract where it states
/// everything else about its deployment, **beside `system.toml`**, and sync
/// carries it to where the resolver looks.
///
/// Carried rather than symlinked, and write-if-changed, for the same two
/// reasons the launch file itself is: the copy's mtime is what makes an edited
/// contract re-resolve the model (`resolve_system_models` reads the launch
/// directory's input horizon), and rewriting identical bytes every sync would
/// re-resolve it forever.
///
/// A leaf with its OWN `launch/` directory never reaches here — it authors the
/// sidecar beside its launch file like any bringup does.
fn carry_leaf_contract(leaf: &Path, dir: &Path) -> Result<()> {
    let authored = leaf.join(LEAF_CONTRACT);
    let carried = dir.join("system.contract.yaml");
    // NOT `.ok()`: only ABSENCE means "no contract authored". An unreadable
    // file is an error to report, not a declaration to drop — dropping it here
    // would delete the carried copy and silently size the image from nothing,
    // which is the shape this whole model exists to remove.
    let body = match std::fs::read_to_string(&authored) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // An earlier sync may have carried one that has since been deleted,
            // and leaving that behind would let a deleted declaration keep
            // sizing the image.
            if carried.is_file() {
                std::fs::remove_file(&carried)
                    .wrap_err_with(|| format!("sync: remove {}", carried.display()))?;
            }
            return Ok(());
        }
        Err(e) => bail!("sync: read {}: {e}", authored.display()),
    };
    if std::fs::read_to_string(&carried).ok().as_deref() != Some(body.as_str()) {
        std::fs::create_dir_all(dir).wrap_err_with(|| format!("sync: create {}", dir.display()))?;
        std::fs::write(&carried, &body)
            .wrap_err_with(|| format!("sync: write {}", carried.display()))?;
    }
    Ok(())
}

/// Where a single-package leaf authors its contract sidecar — beside
/// `system.toml`, which is where it states everything else about its
/// deployment (RFC-0098 D3).
pub const LEAF_CONTRACT: &str = "system.contract.yaml";

/// The scheduling target(s) of the images one resolved model serves.
#[derive(Debug, PartialEq, Eq)]
enum Targets {
    /// No image names this model, or none has a target (a board with no RTOS).
    None,
    One(String),
    /// Target -> the image ids on it.
    Several(std::collections::BTreeMap<String, Vec<String>>),
}

/// The scheduling target of `board` -- the key a `[tasks.<name>.<rtos>]` table
/// and a `<stem>.system.<target>.yaml` platform file use: the catalog's board
/// platform when a catalog is loaded, the static board table otherwise.
pub(crate) fn board_sched_target(
    board: &str,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
) -> &'static str {
    catalog
        .and_then(|c| crate::orchestration::image::resolve_board_id(c, "", board).ok())
        .map(|d| d.platform.sched_task_rtos_key())
        .unwrap_or_else(|| nros_entry_lower::sched_task_rtos_key_for(board))
}

/// The model `image` of the bringup at `bringup_dir` is resolved into,
/// bringup-relative: the per-target model when `nros sync` split its (launch,
/// args) by target, the shared one otherwise
/// (`model_location::launch_to_model_rel_for_target`). Every locator that has
/// an IMAGE in hand asks this, so it reads the model sync resolved for that
/// image's target.
pub(crate) fn image_model_rel(
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
) -> std::result::Result<String, String> {
    let args: Vec<(String, String)> = image
        .args
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let target = image.board.as_deref().map(|board| {
        let known = nros_entry_lower::sched_task_rtos_key_for(board);
        if !known.is_empty() {
            return known;
        }
        // A board only a package declares: the catalog, as sync reads it.
        let catalog =
            crate::orchestration::nano_ros_root::resolve(None, bringup_dir).and_then(|root| {
                crate::orchestration::board_descriptor::BoardCatalog::load_with_packages(
                    &root,
                    &[bringup_dir.to_path_buf()],
                )
                .ok()
            });
        board_sched_target(board, catalog.as_ref())
    });
    nros_orchestration_ir::model_location::launch_to_model_rel_for_target(
        bringup_dir,
        image.launch.as_deref(),
        &args,
        target,
    )
}

// Issue 2601.
/// The scheduling targets of the images in `bringup_dir`'s `system.toml` whose
/// (launch, args) resolve to the model named `model_name`, by the rule a
/// `[tasks.<name>.<rtos>]` key uses: the board's platform, through `catalog`
/// when one is loaded and the entry board keys otherwise.
fn model_sched_targets(
    bringup_dir: &Path,
    model_name: &str,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
) -> Targets {
    use nros_orchestration_ir::model_location::launch_to_model_rel;
    let Ok(text) = nros_system_include::read_to_string(bringup_dir.join("system.toml")) else {
        return Targets::None;
    };
    let Ok(sys) = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&text)
    else {
        return Targets::None;
    };
    let mut by_target: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (id, img) in crate::cmd::build::effective_images(&sys) {
        let img = match &sys.image_defaults {
            Some(base) => img.with_base(base),
            None => img,
        };
        let args: Vec<(String, String)> = img
            .args
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let Ok(rel) = launch_to_model_rel(bringup_dir, img.launch.as_deref(), &args) else {
            continue;
        };
        if Path::new(&rel).file_name().and_then(|n| n.to_str()) != Some(model_name) {
            continue;
        }
        let Some(board) = img.board.as_deref() else {
            continue;
        };
        let key = board_sched_target(board, catalog);
        if !key.is_empty() {
            by_target.entry(key.to_string()).or_default().push(id);
        }
    }
    match by_target.len() {
        0 => Targets::None,
        1 => Targets::One(by_target.into_keys().next().unwrap_or_default()),
        _ => Targets::Several(by_target),
    }
}

// GitHub #6808.
/// Refuse two models that would be one file, naming the images of each: the
/// second resolved would replace the first, and its census with it. Either two
/// `[[model]]` rows name one `out`, or a row names the file a per-target split
/// is written to. `splits` gives a model's images by target when it is split.
fn refuse_shared_model_files(
    bringup_dir: &Path,
    cfg: &nros_orchestration_ir::system_launch::SystemLaunch,
    splits: impl Fn(&str) -> std::collections::BTreeMap<String, Vec<String>>,
) -> Result<()> {
    use nros_orchestration_ir::model_location as ml;
    let file = |out: &str| {
        Path::new(out)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(out)
            .to_string()
    };
    let what = |d: &nros_orchestration_ir::system_launch::ModelDecl| {
        let args: Vec<String> = d.args.iter().map(|(k, v)| format!("{k}:={v}")).collect();
        let ids = images_resolved_for(bringup_dir, &d.launch, &args);
        format!(
            "the `[[model]]` of `{}`{} ({})",
            d.launch,
            if args.is_empty() {
                String::new()
            } else {
                format!(" with {}", args.join(" "))
            },
            images_phrase(&ids)
        )
    };
    let refuse = |name: &str, a: String, b: String| {
        bail!(
            "sync: {}: two models would be one file, `{name}`:\n  {a}\n  {b}\nThe one resolved \
             last would replace the other, and its census with it. Give the `[[model]]` another \
             `out` in system.toml.",
            bringup_dir.display()
        )
    };
    let mut bases: Vec<String> = vec!["system_model.yaml".to_string()];
    for (i, d) in cfg.models.iter().enumerate() {
        let name = file(&d.out);
        if let Some(first) = cfg.models[..i]
            .iter()
            .find(|o| file(&o.out) == name && (&o.launch, &o.args) != (&d.launch, &d.args))
        {
            return refuse(&name, what(first), what(d));
        }
        bases.push(name);
    }
    for base in &bases {
        for (target, ids) in splits(base) {
            if target == ml::HOST_SCHED_TARGET {
                continue;
            }
            let split = ml::target_model_rel(base, &target);
            if let Some(d) = cfg.models.iter().find(|d| file(&d.out) == split) {
                let a = format!("`{base}` for target `{target}` ({})", images_phrase(&ids));
                return refuse(&split, a, what(d));
            }
        }
    }
    Ok(())
}

fn images_phrase(ids: &[String]) -> String {
    match ids {
        [] => "no image uses it".to_string(),
        [one] => format!("image `{one}`"),
        _ => format!("images `{}`", ids.join("`, `")),
    }
}

/// The images of `bringup_dir` that launch `launch` with exactly `args`
/// (`k:=v`).
fn images_resolved_for(bringup_dir: &Path, launch: &str, args: &[String]) -> Vec<String> {
    let Some(sys) = nros_system_include::read_to_string(bringup_dir.join("system.toml"))
        .ok()
        .and_then(|t| {
            toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&t).ok()
        })
    else {
        return Vec::new();
    };
    let default =
        nros_orchestration_ir::system_launch::SystemLaunch::read(&bringup_dir.join("system.toml"))
            .unwrap_or_default();
    crate::cmd::build::effective_images(&sys)
        .into_iter()
        .filter(|(_, img)| {
            let img = match &sys.image_defaults {
                Some(base) => img.with_base(base),
                None => img.clone(),
            };
            let theirs: Vec<String> = img.args.iter().map(|(k, v)| format!("{k}:={v}")).collect();
            img.launch.as_deref().unwrap_or(default.default_launch()) == launch && theirs == args
        })
        .map(|(id, _)| id)
        .collect()
}

/// Delete the per-target splits of `model` (`<stem>.<target>.yaml` beside it)
/// that are not in `wanted`. A split the bringup no longer needs would
/// otherwise keep answering the model locators, which read the split off the
/// tree (`model_location::launch_to_model_rel_for_target`).
// GitHub #6808.
/// A model `cfg` declares is never one, whatever its name looks like.
fn retire_target_splits(
    cfg: &nros_orchestration_ir::system_launch::SystemLaunch,
    model: &Path,
    wanted: &[String],
) -> Result<()> {
    let (Some(dir), Some(name)) = (model.parent(), model.file_name().and_then(|n| n.to_str()))
    else {
        return Ok(());
    };
    let Some(stem) = name.strip_suffix(".yaml") else {
        return Ok(());
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for e in rd.flatten() {
        let p = e.path();
        let Some(n) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(target) = n
            .strip_prefix(stem)
            .and_then(|r| r.strip_prefix('.'))
            .and_then(|r| r.strip_suffix(".yaml"))
        else {
            continue;
        };
        if target.is_empty()
            || !target
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            || wanted.iter().any(|w| w == target)
            || nros_orchestration_ir::model_location::declares_model(cfg, n)
        {
            continue;
        }
        std::fs::remove_file(&p).wrap_err_with(|| format!("sync: retire {}", p.display()))?;
    }
    Ok(())
}

fn resolve_system_models(scan: &[WsPkg], verbose: bool, model_dir: Option<&Path>) -> Result<()> {
    // Issue 0285 — resolve the helper by ABSOLUTE PATH, never through PATH.
    //
    // This used to run `play_launch` by bare name. `play_launch` is also an
    // unrelated ROS 2 record/replay tool, so on a host that had that one the
    // wrong binary won and every `nros sync` died with "unrecognized
    // subcommand 'resolve'", taking the whole fixture build with it. Probing
    // the capability instead of the name made that degrade rather than fail,
    // but it could not make the RIGHT tool findable.
    //
    // Now we ship our own `nros-launch-resolve`, built from the pinned
    // play_launch submodule and versioned with this CLI, and look for it next
    // to the running `nros` binary. Nothing on PATH can shadow it — and,
    // equally deliberate, we never put it ON PATH, so we cannot shadow a
    // user's real `play_launch` either.
    //
    // Absent used to be a DEGRADE: warn once, use whatever models are committed,
    // carry on. That is wrong, and it cost a full fixture sweep to notice. The
    // helper is a setup step (`just setup-launch-resolve`, now reached from
    // `just setup` and `just build-test-fixtures`), so absent means the tree is
    // mis-provisioned — not that the user chose to skip refreshing.
    //
    // Worse, the degrade was silent in the only way that matters: it printed
    // per-workspace noise whether or not anything was actually stale, so the
    // message carried no signal, and a genuinely stale model sailed through it
    // into a build. Museum SystemModels are exactly the fixture-mtime treadmill
    // this repo keeps getting bitten by.
    //
    // The rule is now: refresh, or fail. Absence is only tolerated when nothing
    // needs refreshing, in which case it is not a degrade at all and says
    // nothing. `blocked` collects everything that DID need the helper so one
    // error names them all rather than the user fixing them one run at a time.
    let play_launch = launch_resolver_path();
    // Issue 2601 -- the board catalog, to give each model the scheduling target
    // of the images it serves. Loaded once; `None` (no nano-ros root found)
    // falls back to the entry board keys.
    let catalog = scan.first().and_then(|first| {
        let root = crate::orchestration::nano_ros_root::resolve(None, &first.dir)?;
        let dirs: Vec<PathBuf> = scan.iter().map(|p| p.dir.clone()).collect();
        crate::orchestration::board_descriptor::BoardCatalog::load_with_packages(&root, &dirs).ok()
    });
    // issue 0409 — verify the resolver BEFORE trusting its output. A binary
    // compiled from a different play_launch checkout does not fail; it produces
    // a model that is missing DATA (one predating rlm v0.1.1 drops every
    // `[[component]].params` / `params_files` projection, silently, exit 0).
    // The CLI refuses a stale SELF for the same reason (0363/0197); the
    // resolver had no such guard.
    if let Some(pl) = &play_launch {
        verify_resolver_pin(pl)?;
    }
    // Held for the whole function: dropping the TempDir removes the symlinks.
    let ament = synth_ament_prefix(scan);
    // phase-330 / issue 0392 C — includes are collected WORKSPACE-WIDE, not per
    // package. A nav2-style bringup includes its fragment from another package
    // (`$(find-pkg-share secondary_node)/launch/secondary.launch.xml`), so a
    // scan limited to sibling launch files does not see it — and the fragment's
    // own package then looks like a bringup whose single launch file is its
    // default, earning a spurious `system_model.yaml` that bakes a fragment as
    // if it were a system.
    let workspace_included: std::collections::HashSet<String> = scan
        .iter()
        .flat_map(|p| {
            let dir = p.dir.join("launch");
            let mut names = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".launch.xml"))
                    {
                        names.extend(crate::model_gate::launch_include_names(&path));
                    }
                }
            }
            names
        })
        .collect();
    let mut blocked: Vec<String> = Vec::new();
    for pkg in scan {
        let mut launch_dir = pkg.dir.join("launch");
        if !launch_dir.is_dir() {
            // phase-445 W3 (RFC-0098 D3) — a single-package leaf that states
            // its deployment in `system.toml` resolves a model the way a
            // bringup does, from a launch file SYNTHESISED from its
            // `[[component]]` rows, so `nros ws entity-facts --bringup-dir
            // <leaf>` answers for it (RFC-0098 D7). Nothing is authored twice:
            // the rows ARE the launch description of a one-package system.
            //
            // phase-531 W3 (RFC-0121 D3) — and so does a BRINGUP with no
            // `launch/`: its launch file is generated from the same rows into
            // `<ws>/build/nros/launch/<bringup>/`.
            match synthesise_leaf_launch(&pkg.dir)? {
                Some(dir) => launch_dir = dir,
                None => match synthesise_bringup_launch(&pkg.dir)? {
                    Some(dir) => launch_dir = dir,
                    None => continue,
                },
            }
        }
        let cfg_dir = pkg.dir.join("config");
        let system_toml = pkg.dir.join("system.toml");
        // issue 1895 — `[system] default_launch` + `[[model]]`, read typed and
        // ONCE per bringup. The raw reads this replaced dropped a malformed
        // row without a word, so a declared variant could stop being resolved.
        let launch_cfg = nros_orchestration_ir::system_launch::SystemLaunch::read(&system_toml)
            .map_err(|e| eyre::eyre!("{e}"))?;
        // Input mtime horizon: launch XMLs + system.toml.
        let mut newest_input: Option<std::time::SystemTime> = None;
        let mut launches: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&launch_dir) {
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or_default();
                // phase-454 W12 — a CONTRACT sidecar is an input to the model
                // exactly as the launch file is: the resolver reads it through
                // the provider-sidecar channel and writes its QoS into
                // `contracts.*_endpoints`, which is what the sizing descriptor
                // then derives from. Before this it was in no horizon at all, so
                // editing a `qos.depth` left a model that still carried the old
                // one and an image sized from a declaration nobody could see.
                let is_input = p.extension().and_then(|s| s.to_str()) == Some("xml")
                    || name.ends_with(".contract.yaml");
                if !is_input {
                    continue;
                }
                if let Ok(md) = p.metadata()
                    && let Ok(mt) = md.modified()
                {
                    newest_input = Some(newest_input.map_or(mt, |c| c.max(mt)));
                }
                if p.extension().and_then(|s| s.to_str()) == Some("xml") {
                    launches.push(p);
                }
            }
        }
        if launches.is_empty() {
            continue;
        }
        if let Ok(md) = system_toml.metadata()
            && let Ok(mt) = md.modified()
        {
            newest_input = Some(newest_input.map_or(mt, |c| c.max(mt)));
        }
        let stale = |model: &std::path::Path| -> bool {
            match (model.metadata().and_then(|m| m.modified()), newest_input) {
                (Ok(mm), Some(ni)) => mm < ni,
                (Err(_), _) => true,
                _ => false,
            }
        };
        // Targets: the default model always; committed variant models refresh.
        let mut targets: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
        let default_launch = {
            // `[system] default_launch` else system.launch.xml else the single file.
            let named = launch_cfg
                .default_launch
                .as_deref()
                .map(|s| launch_dir.join(s));
            named
                .filter(|p| p.is_file())
                .or_else(|| {
                    let sys = launch_dir.join("system.launch.xml");
                    sys.is_file().then_some(sys)
                })
                .or_else(|| (launches.len() == 1).then(|| launches[0].clone()))
        };
        // …and the same applies to the DEFAULT: if a package's only launch file
        // is an include fragment, it has no system to resolve at all.
        let default_launch = default_launch.filter(|dl| {
            dl.file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|n| !workspace_included.contains(n))
        });
        if let Some(dl) = &default_launch {
            targets.push((dl.clone(), cfg_dir.join("system_model.yaml")));
        }
        // phase-330 W4.0 — DERIVE the plain variants from the launch tree
        // instead of from the committed `config/` scan below. Until this, the
        // committed `*_model.yaml` files were not merely the artifact, they
        // were the DECLARATION of which variants exist, so W4.a could not
        // delete them without silently stopping variant regeneration.
        //
        // The rule: every launch file that is not the default and is not
        // INCLUDED by another launch file is an entry, and gets
        // `<stem>_model.yaml`. Includes are pulled in by their parent's
        // resolve, so resolving them separately would bake a fragment as if it
        // were a system (`launch`'s `sensors.launch.xml` is exactly
        // that case).
        //
        // Binding variants (`<stem>_<binding>_model.yaml`) are NOT derivable —
        // they come from launch ARGUMENTS (`host:=robot1`) that only the
        // committed model's `meta.args` records — so they stay declarative and
        // are read from `[[model]]` below.
        let included: std::collections::HashSet<String> = launches
            .iter()
            .flat_map(|lf| crate::model_gate::launch_include_names(lf))
            .chain(workspace_included.iter().cloned())
            .collect();
        // A launch file with `[[model]]` declarations is fully described by
        // them: `multihost.launch.xml` exists only to be resolved as
        // `host:=robot1` and `host:=robot2`, and its unbound resolve is not a
        // system anyone deploys — the `all` default leaves nodes that the
        // deploy blocks then fail to place. So declarations REPLACE derivation
        // for their launch file rather than adding to it.
        let declared_launches: std::collections::HashSet<String> =
            launch_cfg.models.iter().map(|d| d.launch.clone()).collect();
        for lf in &launches {
            if Some(lf) == default_launch.as_ref() {
                continue;
            }
            let Some(fname) = lf.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if included.contains(fname) || declared_launches.contains(fname) {
                continue;
            }
            let stem = fname.trim_end_matches(".launch.xml");
            if stem.is_empty() {
                continue;
            }
            let out = cfg_dir.join(format!("{stem}_model.yaml"));
            if !targets.iter().any(|(_, m)| *m == out) {
                targets.push((lf.clone(), out));
            }
        }
        // phase-330 W4.0 — `[[model]]` declarations: the binding variants,
        // moved OUT of the committed filenames and into `system.toml` so the
        // inputs carry them. `launch` + `out` + `args`.
        for decl in &launch_cfg.models {
            let lf = launch_dir.join(&decl.launch);
            if !lf.is_file() {
                continue;
            }
            let out = cfg_dir.join(&decl.out);
            if !targets.iter().any(|(_, m)| *m == out) {
                targets.push((lf, out));
            }
        }
        // Committed variant models stay opt-in: only refreshed, never
        // created. Two spellings per launch `<stem>.launch.xml`:
        //   * `<stem>_model.yaml` — the plain resolve;
        //   * `<stem>_<variant>_model.yaml` — phase-326 (issue 0364): a
        //     resolve with launch-argument bindings, recorded in the model's
        //     own `meta.args` and replayed on refresh (e.g.
        //     `multihost_robot1_model.yaml` from `host:=robot1`).
        // A variant filename is claimed by the LONGEST matching launch stem,
        // so `multihost_extra_model.yaml` belongs to
        // `multihost_extra.launch.xml`, not `multihost.launch.xml`, when
        // both launch files exist.
        let stems: Vec<(String, &std::path::PathBuf)> = launches
            .iter()
            .filter_map(|lf| {
                let stem = lf
                    .file_name()
                    .and_then(|s| s.to_str())?
                    .trim_end_matches(".launch.xml")
                    .to_string();
                (!stem.is_empty()).then_some((stem, lf))
            })
            .collect();
        if let Ok(rd) = std::fs::read_dir(&cfg_dir) {
            let mut variants: Vec<std::path::PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.ends_with("_model.yaml") && n != "system_model.yaml")
                })
                .collect();
            variants.sort();
            for variant in variants {
                let name = variant.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let claimed = stems
                    .iter()
                    .filter(|(stem, _)| {
                        name == format!("{stem}_model.yaml")
                            || name.starts_with(&format!("{stem}_"))
                    })
                    .max_by_key(|(stem, _)| stem.len());
                if let Some((stem, lf)) = claimed {
                    // The default launch's plain resolve is
                    // `system_model.yaml`, already targeted above — its
                    // `<stem>_model.yaml` sibling would duplicate it.
                    // Binding variants (`<stem>_<v>_model.yaml`) refresh
                    // even for the default launch.
                    if Some(*lf) == default_launch.as_ref() && name == format!("{stem}_model.yaml")
                    {
                        continue;
                    }
                    targets.push(((*lf).clone(), variant));
                }
            }
        }
        // phase-330 W4 — redirect outputs to the build location when asked. The
        // target LIST is still derived from the committed `config/` scan: which
        // variants exist is declared by those files today, which is the second
        // prerequisite W4 still owes (see the phase doc). Only the destination
        // moves here.
        let targets: Vec<(std::path::PathBuf, std::path::PathBuf)> = match model_dir {
            None => targets,
            Some(dir) => targets
                .into_iter()
                .map(|(launch, model)| {
                    let name = model
                        .file_name()
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|| std::path::PathBuf::from("system_model.yaml"));
                    // NAMESPACE BY BRINGUP. A flat output dir collides the
                    // moment a workspace has two bringups: `ws-lifecycle-cpp`
                    // had `demo_bringup` and ~~`managed_bringup`~~, both producing
                    // `system_model.yaml`, and the second silently overwrote the
                    // first. It presented as "regeneration dropped a node",
                    // which is exactly the kind of false loss that would have
                    // made W4.a look unsafe for the wrong reason.
                    // Namespace by the bringup DIR name, not pkg.name — the
                    // consumer ladder (model_location) only knows the dir, and
                    // the two differ for standalone self-bringups
                    // (`talker/` vs pkg `threadx_linux_rs_talker`).
                    (
                        launch,
                        dir.join(
                            pkg.dir
                                .file_name()
                                .map(std::path::PathBuf::from)
                                .unwrap_or_else(|| std::path::PathBuf::from(&pkg.name)),
                        )
                        .join(name),
                    )
                })
                .collect(),
        };
        // Issue 2601 / RFC-0063 amendment 2026-12-02 -- a model is resolved
        // for the scheduling target of the images it serves. One (launch,
        // args) whose images span several targets gets one model PER target:
        // the unsplit name for the host (`posix`), `<stem>.<target>.yaml`
        // for every other, each resolved with its own `--target` so its
        // platform file is read. A split this run does not make is deleted,
        // because the model locators read "is there a split?" off the tree.
        let mut resolved: Vec<(std::path::PathBuf, std::path::PathBuf, Option<String>)> =
            Vec::new();
        // Issue 3093 -- the host models that sit beside cross images of the
        // same (launch, args): the host image there is the census producer,
        // and a supervised-fit refusal of its model needs its own remedy.
        // #6091 -- each maps to the first cross target (sorted), whose
        // platform file such a refused resolve is retried against
        // (`census_borrow_target`).
        let mut host_beside_cross: std::collections::BTreeMap<std::path::PathBuf, String> =
            std::collections::BTreeMap::new();
        refuse_shared_model_files(&pkg.dir, &launch_cfg, |name| {
            match model_sched_targets(&pkg.dir, name, catalog.as_ref()) {
                Targets::Several(by_target) => by_target,
                Targets::None | Targets::One(_) => Default::default(),
            }
        })?;
        for (launch, model) in targets {
            let model_name = model.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let wanted: Vec<String> =
                match model_sched_targets(&pkg.dir, model_name, catalog.as_ref()) {
                    Targets::None => {
                        resolved.push((launch, model.clone(), None));
                        Vec::new()
                    }
                    Targets::One(t) => {
                        resolved.push((launch, model.clone(), Some(t)));
                        Vec::new()
                    }
                    Targets::Several(by_target) => {
                        let host = nros_orchestration_ir::model_location::HOST_SCHED_TARGET;
                        if let Some(first) = census_borrow_candidate(&by_target) {
                            host_beside_cross.insert(model.clone(), first.to_string());
                        }
                        resolved.push((
                            launch.clone(),
                            model.clone(),
                            by_target.contains_key(host).then(|| host.to_string()),
                        ));
                        let split: Vec<String> =
                            by_target.into_keys().filter(|t| t != host).collect();
                        for t in &split {
                            let name = nros_orchestration_ir::model_location::target_model_rel(
                                model_name, t,
                            );
                            resolved.push((
                                launch.clone(),
                                model.with_file_name(name),
                                Some(t.clone()),
                            ));
                        }
                        split
                    }
                };
            retire_target_splits(&launch_cfg, &model, &wanted)?;
        }
        for (launch, model, sched_target) in resolved {
            // Issue 0320 — staleness is BOTH mtime AND content-addressed. The
            // mtime gate watches only `launch/*.xml` + `system.toml`, but a
            // committed model's `meta.inputs` hashes more (sibling includes, the
            // `--sched` file) and can carry a non-portable absolute path from the
            // machine that generated it. Re-hashing the recorded inputs catches
            // both the wider input set (issue 0196 class) and the 43 legacy
            // absolute-path models, which are otherwise never mtime-stale.
            let provenance = model
                .exists()
                .then(|| crate::model_gate::provenance_stale(&model, Some(pkg.dir.as_path())))
                .flatten();
            // phase-460 W1 (issue 1420) -- a marker left by a refused resolve
            // forces a re-resolve whatever the inputs say now: only a
            // SUCCESSFUL resolve may clear it.
            let refused = crate::model_gate::marker_path(&model).is_file();
            if !stale(&model) && provenance.is_none() && !refused {
                // phase-486 W1 — a current model still gets its overlay (a
                // function of `system.toml` alone, written only if changed), so
                // a tree synced before W1 gains one without a re-resolve.
                if model.exists() && system_toml.is_file() {
                    write_beside_model(&model, &system_toml, &pkg.name)?;
                }
                continue;
            }
            let Some(pl) = &play_launch else {
                // Reached only when this model is stale or missing — `stale()`
                // already let the current ones through above.
                blocked.push(format!(
                    "  {} — {} is {} ({})",
                    pkg.name,
                    model.strip_prefix(&pkg.dir).unwrap_or(&model).display(),
                    match (&provenance, model.exists()) {
                        (Some(why), _) => why.as_str(),
                        (None, true) => "older than its inputs",
                        (None, false) if refused => "refused by its last resolve",
                        (None, false) => "missing",
                    },
                    launch
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("launch"),
                ));
                continue;
            };
            let dest_dir = model.parent().unwrap_or(&cfg_dir).to_path_buf();
            std::fs::create_dir_all(&dest_dir)
                .wrap_err_with(|| format!("sync: create {}", dest_dir.display()))?;
            // phase-326 (issue 0364) — replay the exact binding the committed
            // model records, so a variant model refreshes as ITSELF rather
            // than as the default configuration.
            // phase-330 W4.0 — a `[[model]]` declaration is authoritative; the
            // committed model's own `meta.args` is the FALLBACK, kept so a
            // tree with no declarations still refreshes its variants exactly as
            // before. Once W4.a deletes the committed copies, only the
            // declaration remains — which is the point.
            // A per-target model has the declared args of the model it splits.
            let shared_name = model.file_name().and_then(|s| s.to_str()).map(|n| {
                match (
                    &sched_target,
                    nros_orchestration_ir::model_location::target_split_of(&launch_cfg, n),
                ) {
                    (Some(t), Some((base, split))) if *t == split => base,
                    _ => n.to_string(),
                }
            });
            let declared_args: Vec<(String, String)> = shared_name
                .as_deref()
                .and_then(|name| {
                    launch_cfg
                        .models
                        .iter()
                        .find(|d| d.out == name)
                        .map(|d| d.args.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                })
                .unwrap_or_default();
            let args = if declared_args.is_empty() {
                model_recorded_args(&model)
            } else {
                declared_args
            };
            // Issue 0320 — state the bringup package root explicitly so
            // `meta.inputs[].path` are recorded relative to it structurally,
            // rather than the resolver inferring it as the launch file's
            // grandparent (which emits absolute paths for a non-standard layout).
            //
            // phase-531 W3 — a bringup whose launch file is generated resolves
            // from the generated tree's mirror root, which holds a copy of its
            // `system.toml`, so the model is the authored layout's
            // (`model_location::generated_launch_root`).
            let (input_root, resolve_system) =
                if !nros_orchestration_ir::leaf_system::is_package_dir(&pkg.dir) {
                    (
                        nros_orchestration_ir::model_location::launch_root(&pkg.dir),
                        nros_orchestration_ir::model_location::resolve_system_toml(&pkg.dir),
                    )
                } else {
                    (pkg.dir.clone(), system_toml.clone())
                };
            // phase-330 W5.a — the issue-0380 dim-loss refusal is RETIRED: it
            // protected a COMMITTED model from destructive regeneration, and
            // committed models no longer exist (W4.a). Dims live in the
            // resolver INPUTS (system.toml), so a re-resolve cannot lose them;
            // the staged write remains for atomicity only.
            let staged = staged_model_path(&model);
            let resolve = |target: Option<&str>| {
                let mut cmd = std::process::Command::new(pl);
                if let Some((_, prefix)) = &ament {
                    cmd.env("AMENT_PREFIX_PATH", prefix);
                }
                cmd.arg(&launch);
                for (k, v) in &args {
                    cmd.arg(format!("{k}:={v}"));
                }
                cmd.arg("--bringup-root").arg(&input_root);
                // Issue 2601 -- resolve for the target the model's images run
                // on, so its `<stem>.system.<target>.yaml` platform file is
                // read. The resolver's default is `posix`, which a Zephyr
                // image is not.
                if let Some(target) = target {
                    cmd.arg("--target").arg(target);
                }
                if resolve_system.is_file() {
                    cmd.arg("--system").arg(&resolve_system);
                }
                cmd.arg("-o").arg(&staged);
                cmd.output()
                    .wrap_err_with(|| format!("sync: spawn nros-launch-resolve for {}", pkg.name))
            };
            let mut out = resolve(sched_target.as_deref())?;
            // #6091 -- the census producer's model, refused on the host for
            // want of supervision terms, is resolved once more against the
            // first cross target's platform file, the way that target's own
            // split model is (`--target <cross>`, so both read the same file,
            // and the file lands in `meta.inputs` for provenance).
            let first_cross = host_beside_cross.get(&model).map(String::as_str);
            let mut borrowed: Option<(String, Option<String>)> = None;
            let mut retry_refusal = String::new();
            if !out.status.success()
                && let Some(cross) = census_borrow_target(
                    &String::from_utf8_lossy(&out.stderr),
                    sched_target.as_deref(),
                    first_cross,
                )
            {
                let _ = std::fs::remove_file(&staged);
                let retry = resolve(Some(cross))?;
                let retry_err = String::from_utf8_lossy(&retry.stderr).into_owned();
                if retry.status.success() {
                    borrowed = Some((cross.to_string(), resolver_platform_file(&retry_err)));
                    out = retry;
                } else {
                    retry_refusal = format!(
                        "\nnano-ros: this host model's images share their launch and arguments \
                         with cross images, so it was also resolved against the `{cross}` \
                         platform file; that resolve was refused too:\n{retry_err}"
                    );
                }
            }
            if !out.status.success() {
                let _ = std::fs::remove_file(&staged);
                // The checker names `play_launch migrate` for a spelling it
                // no longer reads, a tool nano-ros does not ship: name the one
                // it does, first, and the source file it rewrites (the checker
                // names the copy under build/).
                let raw = String::from_utf8_lossy(&out.stderr);
                let remedy = migration_remedy(&raw, &pkg.dir);
                let stderr = format!(
                    "{remedy}{}{retry_refusal}{}",
                    crate::rlm_migrate::name_nros_remedy(&raw),
                    host_tick_remedy(&raw, sched_target.as_deref(), first_cross)
                );
                // phase-460 W1 (issue 1420) -- QUARANTINE. The previous model
                // was intact by every check it would ever meet (its recorded
                // inputs are those of the resolve that SUCCEEDED), so leaving
                // it in place let every consumer derive from a contract the
                // tree no longer states. Move it aside and leave a marker
                // naming the check and the input; `model_gate::verify`
                // refuses on that marker at every door until a resolve
                // succeeds -- even if the inputs are edited back.
                let lines = || stderr.lines().map(str::trim).filter(|l| !l.is_empty());
                let check = lines()
                    .find(|l| l.contains("refusing"))
                    .or_else(|| lines().find(|l| l.contains("error")))
                    .or_else(|| lines().next())
                    .unwrap_or("nros-launch-resolve exited non-zero");
                let input = match (&provenance, model.exists(), refused) {
                    (Some(why), _, _) => why.clone(),
                    (None, true, _) => "older than its inputs (mtime)".to_string(),
                    (None, false, true) => "still refused from the previous resolve".to_string(),
                    (None, false, false) => "no previous model".to_string(),
                };
                let kept = crate::model_gate::quarantine(&model, check, &input)
                    .wrap_err_with(|| format!("sync: quarantine {}", model.display()))?;
                let marker = crate::model_gate::marker_path(&model);
                // #7592 -- a refusal refuses this model's consumers, and only
                // those: the marker is what makes every door refuse it. So
                // record the refusal, report it now, and resolve the package's
                // other launch files, which images that never launch this one
                // still need. `nros sync` / `nros configure` exit non-zero
                // naming every refusal once they are done; `nros build` goes
                // on, and an image that consumes this model is refused at its
                // own model door.
                let refusal = format!(
                    "sync: nros-launch-resolve failed for `{}` ({}):\n{}\n{}",
                    pkg.name,
                    launch.display(),
                    stderr,
                    match kept {
                        Some(k) => format!(
                            "The previous model was moved to {} and {} marks it refused: \
                             every consumer refuses the model until a resolve succeeds.",
                            k.display(),
                            marker.display()
                        ),
                        None => format!(
                            "{} marks the model refused: every consumer refuses it until a \
                             resolve succeeds.",
                            marker.display()
                        ),
                    },
                );
                eprintln!("{refusal}");
                SYNC_REFUSALS.with(|r| r.borrow_mut().push(refusal));
                continue;
            }
            // issue 0409 direction 3 — assert the resolver actually PERFORMED the
            // params projection before promoting the staged file. Everything
            // upstream of here verifies the TOOL; this verifies the OUTPUT, which
            // is the property that was silently lost.
            verify_params_projected(&staged, &system_toml).wrap_err_with(|| {
                format!("sync: resolved model for `{}` is missing data", pkg.name)
            })?;
            // #6636 (K20) -- a borrowed resolve folded the cross target's
            // facts; the model is filed for the host, so it carries the host's.
            let refolded = match &borrowed {
                Some(_) => refold_for_own_target(
                    &staged,
                    &launch,
                    sched_target
                        .as_deref()
                        .unwrap_or(nros_orchestration_ir::model_location::HOST_SCHED_TARGET),
                )
                .wrap_err_with(|| format!("sync: re-fold the host's facts for `{}`", pkg.name))?,
                None => String::new(),
            };
            // Issue 0427 — stamp the resolver pin so a later resolver change makes
            // this model stale (`model_gate::provenance_stale`) instead of reading fresh
            // forever on unchanged inputs.
            stamp_resolver_pin(&staged)
                .wrap_err_with(|| format!("sync: stamp resolver pin for `{}`", pkg.name))?;
            std::fs::rename(&staged, &model)
                .wrap_err_with(|| format!("sync: commit resolved model {}", model.display()))?;
            // phase-486 W1 — the nano-ros facts the model no longer owns.
            if system_toml.is_file() {
                write_beside_model(&model, &system_toml, &pkg.name)?;
            }
            // phase-460 W1 -- only a SUCCESSFUL resolve clears the refusal marker.
            crate::model_gate::clear(&model)
                .wrap_err_with(|| format!("sync: clear refusal marker for {}", model.display()))?;
            if verbose {
                println!("sync: resolved {}", model.display());
            } else {
                println!(
                    "sync: resolved {} → {}",
                    launch
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("launch"),
                    model.strip_prefix(&pkg.dir).unwrap_or(&model).display()
                );
            }
            if let Some((cross, file)) = &borrowed {
                eprintln!(
                    "sync: {}: the host image is this launch's census producer and runs no \
                     monitor; resolved against {cross}'s platform file ({}) for its \
                     supervision terms{refolded}",
                    model.strip_prefix(&pkg.dir).unwrap_or(&model).display(),
                    file.as_deref().unwrap_or("none named by the resolver")
                );
            }
            // Issue 1372 -- the resolver's WARNINGS reach the author. A
            // checker warning (an error refuses emission) is embedded in
            // `meta.diagnostics` and was read by nothing: a contract stating
            // `trigger.timer.rate_hz: 10` beside `min_rate_hz: 30` got its
            // `[min-rate-mismatch]` written into a build artifact and no line
            // of output. Infos stay in the model; they say a declaration is
            // redundant, which is not something to interrupt a sync for.
            for w in resolver_warnings(&model) {
                eprintln!("sync: {}: {w}", pkg.name);
            }
        }
    }
    if !blocked.is_empty() {
        // Issue 2205 — the ladder's own account of where it looked, shared
        // with `nros locate tool nros-launch-resolve`.
        let help = std::env::current_exe()
            .map(|exe| {
                crate::orchestration::model_location::launch_resolver_missing_help_for_exe(
                    &exe, None,
                )
            })
            .unwrap_or_else(|e| format!("`nros-launch-resolve` not found ({e})"));
        eyre::bail!(
            "sync: {} SystemModel(s) need resolving:\n{}\n\n{help}\n\n\
             Refusing to continue with stale models — a museum SystemModel builds \
             clean and then places nodes wrong at runtime.",
            blocked.len(),
            blocked.join("\n"),
        );
    }
    Ok(())
}

/// Locate `nros-launch-resolve` (issue 0285).
///
/// Mirrors `nros_cli_bin()` in `scripts/build/cargo.sh` — the repo's existing
/// SSoT for finding the CLI — with ONE deliberate omission: no `$PATH` step.
/// A PATH lookup is precisely the bug this fixes, since an unrelated ROS 2
/// `play_launch` won that race. Resolution order:
///
///   1. `$NROS_LAUNCH_RESOLVE` — explicit override, the twin of `$NROS_CLI`
///      (packaging, CI, and tests that ship the helper elsewhere);
///   2. this checkout's build — the checkout owning the running binary,
///      else the one it was compiled from — which `cargo.sh` also prefers so
///      each worktree carries its own tools with no cross-tree skew;
///   3. a sibling of the running `nros` — the installed layout;
///   4. `<store>/bin/`. A store resolver from another play_launch pin is
///      refused below (issue 0409), so this rung cannot skew silently.
///
/// The ladder is `model_location::launch_resolver_from` (issue 1850).
///
/// issue 0409 — refuse a `nros-launch-resolve` built from a different
/// `play_launch` checkout than this `nros`.
///
/// Both binaries stamp the submodule commit they compiled in (`build.rs`), so a
/// mismatch means the resolver's vendored layer-2 differs from the one this CLI
/// was built against — and that difference shows up as MISSING CONTENT in
/// generated models, not as an error.
///
/// Unverifiable is not the same as wrong. When either side stamped `unknown`
/// (a tarball build, a vendored drop with no git) or the binary does not
/// support `--version` (an older resolver predating this check), the pin cannot
/// be compared and the run proceeds: refusing there would break legitimate
/// installs to catch a dev-tree hazard.
fn verify_resolver_pin(resolver: &std::path::Path) -> Result<()> {
    const OURS: &str = env!("NROS_PLAY_LAUNCH_SHA");
    // The `--version` probe runs even when OURS is `unknown`. It answers TWO
    // questions and only one of them is about the pin: the other is "can this
    // binary run at all", which matters on every build.
    let Ok(out) = std::process::Command::new(resolver)
        .arg("--version")
        .output()
    else {
        return Ok(()); // could not spawn; the caller's own not-found check reports that
    };
    if !out.status.success() {
        // A resolver that CANNOT LOAD is not a resolver that predates
        // `--version`, and treating them alike is why a missing interpreter
        // surfaced as a raw loader message N packages later:
        //
        //   sync: nros-launch-resolve failed for `pkg` (bringup.launch.py):
        //   …: error while loading shared libraries: libpython3.10.so.1.0:
        //   cannot open shared object file: No such file or directory
        //
        // The resolver embeds CPython (pyo3) because `.launch.py` files ARE
        // Python and ROS compatibility requires executing them, so `libpython`
        // is a hard DT_NEEDED — the loader fails before `main`, and the binary
        // itself can never report it. This is the one place that can.
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("error while loading shared libraries") {
            let missing = stderr
                .split("error while loading shared libraries: ")
                .nth(1)
                .and_then(|s| s.split(':').next())
                .unwrap_or("libpython")
                .trim()
                .to_string();
            let host = std::process::Command::new("python3")
                .arg("-c")
                .arg("import sys;print('%d.%d' % sys.version_info[:2])")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty());
            bail!(
                "sync: `{}` cannot start — it needs `{}`, which this host does not have.\n\
                 \n\
                 nano-ros supports Python launch files because they are part of the ROS 2\n\
                 standard, so the resolver embeds CPython and links one specific\n\
                 `libpython`. That link is resolved by the loader BEFORE the program runs,\n\
                 which is why the message above comes from `ld.so` and not from us.\n\
                 \n\
                 {}\n\
                 Fix it either way:\n\
                 \n    just setup-launch-resolve     # rebuild against THIS host's interpreter\n\
                 \n  or install the interpreter it was built for ({}).\n\
                 \n\
                 XML and YAML launch files need no interpreter; only `.launch.py` does.",
                resolver.display(),
                missing,
                match &host {
                    Some(v) => format!(
                        "This host's `python3` is {v}; the resolver was built against a different one."
                    ),
                    None => "No `python3` was found on this host at all.".to_string(),
                },
                missing,
            );
        }
        return Ok(()); // predates `--version`; nothing to compare
    }
    if OURS == "unknown" {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(theirs) = text
        .split_once("play_launch ")
        .map(|(_, rest)| rest.trim_end_matches([')', '\n', ' ']).trim())
    else {
        return Ok(());
    };
    if theirs == "unknown" || theirs == OURS {
        return Ok(());
    }
    // Issue 2711 -- say WHY a foreign resolver answered when it is because
    // this checkout has none of its own.
    let fallthrough = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            crate::orchestration::model_location::launch_resolver_fallthrough_note(
                &exe, None, resolver,
            )
        })
        .map(|n| format!("\n\n{n}"))
        .unwrap_or_default();
    bail!(
        // See issue 0409.
        "sync: `{}` was built from play_launch {} but this `nros` was built from {}.\n\
         \n\
         A resolver from a different layer-2 checkout does not fail — it writes models that are\n\
         MISSING DATA (one predating rlm v0.1.1 drops every `params` / `params_files`\n\
         projection, silently). Rebuild it so both agree:\n\
         \n    ./scripts/bootstrap.sh      (contributors: just setup-launch-resolve){}",
        resolver.display(),
        &theirs[..theirs.len().min(12)],
        &OURS[..OURS.len().min(12)],
        fallthrough,
    )
}

/// `nros-launch-resolve` for this CLI — the ONE ladder,
/// `model_location::launch_resolver_bin_for_exe` (issue 1850 folded this
/// file's private `resolver_from` onto it). `nros locate tool
/// nros-launch-resolve` prints the same answer for the shell.
fn launch_resolver_path() -> Option<std::path::PathBuf> {
    crate::orchestration::model_location::launch_resolver_bin_for_exe(
        &std::env::current_exe().ok()?,
        None,
    )
}

/// phase-315 W1 — write one selection facade per ENTRY package.
///
/// The bringup owns the declaration, the entry consumes it, and the two are
/// different packages, so this needs both: it finds the workspace's
/// `system.toml` (the bringup) and then every package one of its images claims
/// (issue 1289 — the claim, not a manifest table, is what makes an entry).
///
/// A workspace with no `system.toml` has nothing to derive from and is left
/// alone — that is the STANDALONE shape, where the build command is the
/// selector (`cargo build --features …`, the twin of C++'s `-DNROS_RMW=…`)
/// and a facade would have no input. See phase-315 W3.
fn generate_facade_crates(
    ws_root: &std::path::Path,
    base_paths: &[PathBuf],
    scan: &[WsPkg],
    build_root: &std::path::Path,
    sdk_root: Option<&std::path::Path>,
    verbose: bool,
) -> Result<Vec<PathBuf>> {
    let mut written: Vec<PathBuf> = Vec::new();
    // The bringups: every package that declares a system. Issue 2556 — a
    // workspace may hold several (RFC-0121 D2), and each entry takes its
    // facade from the bringup whose images claim it (`write_facade_in` returns
    // `None` for a package a bringup does not claim). An entry several
    // bringups claim gets one facade only if they derive the same features
    // for it: cargo unifies features per PACKAGE, so one crate cannot carry
    // two selections, and picking one silently is the defect this replaced.
    let mut bringups: Vec<(
        &WsPkg,
        crate::orchestration::cargo_metadata_schema::SystemToml,
    )> = Vec::new();
    for p in scan.iter().filter(|p| p.dir.join("system.toml").is_file()) {
        let system_toml = p.dir.join("system.toml");
        let raw = nros_system_include::read_to_string(&system_toml)
            .wrap_err_with(|| format!("sync: read {}", system_toml.display()))?;
        let sys: crate::orchestration::cargo_metadata_schema::SystemToml = toml::from_str(&raw)
            .wrap_err_with(|| format!("sync: parse {}", system_toml.display()))?;
        bringups.push((p, sys));
    }
    if bringups.is_empty() {
        return Ok(written);
    }

    // Entry packages come from CARGO's member list, not from `scan`.
    //
    // `scan` is ament-driven: a package enters it by having a `package.xml`.
    // Nine workspace entries do not have one — they are cargo workspace members
    // and nothing else, which is legal (the workspace ROOT is their patch
    // authority, so the rest of sync works on them). Keying facade generation
    // off `scan` silently skipped exactly those nine, and the skip was
    // invisible: sync succeeded, and the entries kept their hand-written
    // features, which is the state that looks correct.
    //
    // Cargo's `members` list is the truth for "what is in this workspace" here,
    // because the facade's whole mechanism is cargo feature unification.
    let mut candidates: Vec<(String, PathBuf)> = scan
        .iter()
        .filter(|p| p.is_rust_pkg)
        .map(|p| (p.name.clone(), p.dir.clone()))
        .collect();
    for dir in cargo_workspace_members(ws_root) {
        if !candidates.iter().any(|(_, d)| *d == dir) {
            let name = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            candidates.push((name, dir));
        }
    }

    // RFC-0071 D14 — one RMW index for every facade this sync writes.
    let rmws = crate::orchestration::rmw_index::for_workspace(ws_root)?;
    for (pkg_name, pkg_dir) in &candidates {
        // The CARGO manifest — NOT `WsPkg::manifest`, which is the ament
        // `package.xml`, and which the cargo-only members do not have at all.
        let cargo_toml = pkg_dir.join("Cargo.toml");
        if !cargo_toml.is_file() {
            continue;
        }
        // A leaf (a package with its own `system.toml`) names its adapter by
        // its CARGO package name, which is what `nros::main!` and the leaf
        // road ask for (`CARGO_PKG_NAME`, `depends_on_adapter`); its ament name
        // may differ. An entry a bringup claims keeps the name the claim uses.
        let leaf_cargo_name = pkg_dir
            .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
            .is_file()
            .then(|| crate::cmd::leaf_settings::leaf_package(pkg_dir))
            .flatten();
        let pkg_name: &String = leaf_cargo_name.as_ref().unwrap_or(pkg_name);
        let write = |bringup: &WsPkg,
                     sys: &crate::orchestration::cargo_metadata_schema::SystemToml,
                     root: &std::path::Path| {
            crate::orchestration::facade::write_facade_in(
                &rmws,
                ws_root,
                base_paths,
                pkg_name,
                pkg_dir,
                &cargo_toml,
                &bringup.dir,
                sys,
                root,
                sdk_root,
                None,
            )
            .wrap_err_with(|| format!("sync: facade for {pkg_name}"))
        };
        // With one bringup there is nothing to compare: write it directly.
        // With several, ask each into a scratch root first (the facade writes
        // only under the root it is given), keep the ones that claim this
        // package, and refuse a disagreement before anything real is written.
        let owner = if bringups.len() == 1 {
            Some(0)
        } else {
            std::fs::create_dir_all(build_root)
                .wrap_err_with(|| format!("sync: create {}", build_root.display()))?;
            let scratch = tempfile::Builder::new()
                .prefix(".facade-claims-")
                .tempdir_in(build_root)
                .wrap_err("sync: scratch dir for the facade comparison")?;
            let mut claims: Vec<(usize, Vec<String>, Vec<String>)> = Vec::new();
            for (i, (b, sys)) in bringups.iter().enumerate() {
                let root = scratch.path().join(i.to_string());
                if let Some(f) = write(b, sys, &root)? {
                    claims.push((i, f.nros_features, f.board_features));
                }
            }
            if let [(first, nf, bf), rest @ ..] = claims.as_slice() {
                if let Some((other, onf, obf)) =
                    rest.iter().find(|(_, onf, obf)| onf != nf || obf != bf)
                {
                    eyre::bail!(
                        "sync: the entry `{pkg_name}` is built by images of two bringups that \
                         select different features for it, and one crate can carry only one \
                         selection.\n  `{a}`: nros[{an}] board[{ab}]\n  `{b}`: nros[{bn}] \
                         board[{bb}]\nGive each bringup its own entry package, or make the two \
                         bringups declare the same capabilities and RMW for the images that \
                         build `{pkg_name}`.",
                        a = bringups[*first].0.name,
                        an = nf.join(", "),
                        ab = bf.join(", "),
                        b = bringups[*other].0.name,
                        bn = onf.join(", "),
                        bb = obf.join(", "),
                    );
                }
                Some(*first)
            } else {
                None
            }
        };
        let Some(owner) = owner else {
            continue;
        };
        let (bringup, sys) = &bringups[owner];
        let Some(f) = write(bringup, sys, build_root)? else {
            continue;
        };
        written.push(f.dir.clone());
        if f.changed || verbose {
            println!(
                "sync: selection facade {} → nros[{}] {}",
                f.entry,
                f.nros_features.join(", "),
                if f.board_features.is_empty() {
                    String::new()
                } else {
                    format!("board[{}]", f.board_features.join(", "))
                },
            );
        }
    }
    Ok(written)
}

// GitHub #6713.
/// State in each facade's image facts what its components' code set on
/// their executors, from the probe sidecars the refresh just made current:
/// the facade is written before the refresh (the probe build needs it), so
/// its facts would otherwise describe the previous sync's sidecars. Only the
/// image-facts file is rewritten, and only when it changes.
fn restate_facade_executor_facts(
    ws_root: &std::path::Path,
    nano_ros: Option<&std::path::Path>,
    facades: &[PathBuf],
) -> Result<()> {
    if facades.is_empty() {
        return Ok(());
    }
    let Some(by_component) =
        crate::orchestration::image_facts::executor_facts_in(ws_root, nano_ros)
    else {
        return Ok(());
    };
    for dir in facades {
        crate::orchestration::facade::restate_executor_facts(dir, &by_component)
            .wrap_err_with(|| format!("sync: restate the executor facts in {}", dir.display()))?;
    }
    Ok(())
}

/// Cargo workspace members of `ws_root`, as absolute directories.
///
/// Deliberately simple: `members` entries are literal relative paths in every
/// nano-ros example workspace. Glob members (`src/*`) are expanded, since cargo
/// allows them and one of these workspaces could grow one; anything else is
/// skipped rather than guessed at.
fn cargo_workspace_members(ws_root: &std::path::Path) -> Vec<PathBuf> {
    let Ok(raw) = std::fs::read_to_string(ws_root.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(v) = toml::from_str::<toml::Value>(&raw) else {
        return Vec::new();
    };
    let Some(members) = v
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in members.iter().filter_map(|m| m.as_str()) {
        if let Some(prefix) = m.strip_suffix("/*") {
            if let Ok(rd) = std::fs::read_dir(ws_root.join(prefix)) {
                out.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        } else {
            let p = ws_root.join(m);
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out
}

fn generate_bridge_configs(
    ws_root: &std::path::Path,
    scan: &[WsPkg],
    build_root: &std::path::Path,
    verbose: bool,
) -> Result<()> {
    for pkg in scan {
        let system_toml = pkg.dir.join("system.toml");
        if !system_toml.is_file() {
            continue;
        }
        let raw = nros_system_include::read_to_string(&system_toml).unwrap_or_default();
        let has_bridge = toml::from_str::<toml::Value>(&raw)
            .ok()
            .and_then(|v| {
                v.get("bridge")
                    .and_then(|b| b.as_array())
                    .map(|a| !a.is_empty())
            })
            .unwrap_or(false);
        let dest = pkg
            .dir
            .join(nros_orchestration_ir::session_properties::BRIDGE_CONFIG);
        if !has_bridge {
            continue;
        }

        // R-code — plan from the bringup's committed SystemModel when
        // present (every in-tree bridge workspace has one); launch-synth
        // resolution survives only for modelless bringups. Both temp guards
        // (synth XML / synthesized record) live in `_guards` through
        // plan_system.
        // phase-330 W4.0b — bridge bringups resolve through the shared order too.
        let model_path = crate::orchestration::model_location::resolve_model_path(
            &pkg.dir,
            "config/system_model.yaml",
        );
        let mut _guard_record = None;
        let (plan_launch_file, plan_record_file) = if model_path.exists() {
            // The bridge plan record is topology; it reads no capability switch.
            let model = crate::orchestration::model_ingest::load_model(&model_path, None)?;
            let record = crate::orchestration::model_ingest::plan_record_from_model(&model);
            let tmp = tempfile::NamedTempFile::new()?;
            std::fs::write(tmp.path(), serde_json::to_string_pretty(&record)?)?;
            let rec_path = tmp.path().to_path_buf();
            _guard_record = Some(tmp);
            (model_path.clone(), Some(rec_path))
        } else {
            // R-code.1 — the launch-synth fallback is deleted; a bridge
            // bringup declares system semantics, so it must resolve a model.
            eyre::bail!(
                // See phase-296 R4.
                "sync: bridge bringup `{}` has no committed SystemModel \
                 (config/system_model.yaml) — the launch-synth fallback was \
                 removed; resolve one with `play_launch \
                 resolve … --system {}/system.toml`",
                pkg.name,
                pkg.dir.display()
            );
        };
        // One plan per answer: the bringup's (every image without an
        // override), and -- issue 2062 -- one per image whose `rmw_config`
        // overrides a bridged domain's file, since that changes the session
        // the bridge opens for that domain and nothing else.
        let plan_for = |image: Option<&str>| -> Result<Option<String>> {
            let out_dir = match image {
                Some(id) => build_root
                    .join(&pkg.name)
                    .join(format!("nros-bridge-plan-{id}")),
                None => build_root.join(&pkg.name).join("nros-bridge-plan"),
            };
            let output = crate::orchestration::planner::plan_system(
                crate::orchestration::planner::PlanOptions {
                    system_pkg: pkg.name.clone(),
                    workspace_root: ws_root.to_path_buf(),
                    launch_file: plan_launch_file.clone(),
                    record_file: plan_record_file.clone(),
                    out_root: out_dir,
                    metadata_files: Vec::new(),
                    manifest_files: Vec::new(),
                    launch_args: Vec::new(),
                    rmw: None,
                    image: image.map(str::to_string),
                    // Issue 0951 — this bridge plan runs inside the user's
                    // workspace, not a nano-ros checkout, so the resolver's own
                    // ladder (an autodetect walk, then the binary's own root) is the
                    // right answer rather than a path invented here.
                    nano_ros_path: None,
                },
            )
            .wrap_err_with(|| format!("sync: plan bridge bringup {}", pkg.name))?;
            let plan_json = std::fs::read_to_string(&output.plan_path)?;
            let plan: crate::orchestration::plan::NrosPlan = serde_json::from_str(&plan_json)
                .wrap_err_with(|| format!("sync: parse plan for bridge bringup {}", pkg.name))?;
            Ok(crate::orchestration::bridge_gen::render_bridge_runtime_config(&plan, ws_root))
        };
        let write_or_drop = |dest: &std::path::Path, cfg: Option<String>| -> Result<()> {
            match cfg {
                Some(cfg) => {
                    // Issue 0498 — sync-owned and read by the runtime, so atomic.
                    atomic_write(dest, &cfg)
                        .wrap_err_with(|| format!("sync: write {}", dest.display()))?;
                    if verbose {
                        println!("sync: wrote {}", dest.display());
                    }
                }
                // A `[[bridge]]` whose plan carried no resolvable bridge — drop
                // any stale file so the entry doesn't boot an outdated config.
                None => {
                    let _ = std::fs::remove_file(dest);
                }
            }
            Ok(())
        };
        write_or_drop(&dest, plan_for(None)?)?;

        let overriding: Vec<String> =
            toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
                .map(|sys| {
                    sys.resolved_images()
                        .into_iter()
                        .filter(|(_, img)| {
                            matches!(
                                img.rmw_config,
                                Some(crate::orchestration::image::RmwConfigSel::PerDomain(_))
                            )
                        })
                        .map(|(id, _)| id)
                        .collect()
                })
                .unwrap_or_default();
        for id in &overriding {
            let per_image = pkg
                .dir
                .join(nros_orchestration_ir::session_properties::bridge_config_for(id));
            write_or_drop(&per_image, plan_for(Some(id))?)?;
        }
        // An image that no longer overrides must fall back to the bringup's
        // file, so its old per-image file goes.
        remove_stale_per_image_bridge_configs(&pkg.dir, &overriding);
    }
    Ok(())
}

/// Issue 2062 — remove every `nros-bridge.<image>.toml` in `dir` whose image is
/// not in `keep`. Only names of that exact shape are touched.
fn remove_stale_per_image_bridge_configs(dir: &std::path::Path, keep: &[String]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name
            .strip_prefix("nros-bridge.")
            .and_then(|r| r.strip_suffix(".toml"))
        else {
            continue;
        };
        if !id.is_empty()
            && nros_orchestration_ir::session_properties::bridge_config_for(id) == name
            && !keep.iter().any(|k| k == id)
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Join `rel` onto `base`, folding `.` and `..` textually.
///
/// `Path::join` + `is_file()` would walk the real filesystem, which fails when
/// an intermediate component does not exist yet. Nothing here touches disk.
fn lexically_join(base: &Path, rel: &Path) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in rel.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Issue 1404 — remove a workspace-root `Cargo.toml` the pre-RFC-0098 builder
/// GENERATED, before anything reads it.
///
/// RFC-0098 D9 left a workspace with no root build file, and `nros build`
/// deletes a stale generated one (`cargo_root::retire`), but only when it
/// builds that workspace. Sync is what every lane runs first, and a stale root
/// that names a member since deleted makes cargo refuse the WHOLE workspace at
/// manifest parse. That surfaced as `cargo metadata` failing for an unrelated
/// package deep in a fixture-build log. Only a file carrying the generator's
/// own marker is removed. An authored `[workspace]` is left alone: a
/// repository may keep its own cargo workspace (GitHub #7057), a
/// single-package Rust leaf legitimately carries one, and sync must never
/// delete a file a person wrote.
fn retire_generated_workspace_root(ws_root: &Path) -> Result<Option<PathBuf>> {
    use crate::builder::cargo_root::{RootState, retire, state};
    if state(ws_root) != RootState::Generated {
        return Ok(None);
    }
    retire(ws_root).map_err(|e| eyre!("sync: {e}"))
}

/// phase-531 W6 — drop the per-image settings `include` a LEAF-era sync left in
/// what is now a workspace root's `.cargo/config.toml`.
///
/// A single-package leaf's sync wrote `<leaf>/.cargo/config.toml` with an
/// `include` of `build/<image>/nros-cargo.toml`, that image's settings file.
/// `nros dev migrate-bringup` turns the leaf into a one-package workspace, but
/// the file is gitignored, so every checkout that synced the leaf keeps the
/// include. The workspace road runs cargo from `build/<coord>/<entry>/` with
/// `--config <entry>/nros-cargo.toml`; cargo also walks up, loads the root
/// config, follows its include to ANOTHER image's settings, and the two `env`
/// tables fail to merge (tier 2 on 8b83955cf5, `examples/linux/rust/talker`).
/// A fresh clone never has the include, which is why only a persistent tree
/// failed.
///
/// In a workspace an image's settings reach cargo only through `--config`, so
/// an `include` of any `nros-cargo.toml` at the root is always the leaf's
/// residue. Only those items are removed; everything else in the file (sync's
/// central-patch include and rows, or a person's keys) stays.
pub(crate) fn retire_leaf_settings_include(ws_root: &Path) -> Result<Option<PathBuf>> {
    let cfg = ws_root.join(".cargo").join("config.toml");
    let Ok(text) = std::fs::read_to_string(&cfg) else {
        return Ok(None);
    };
    let Ok(mut doc) = text.parse::<toml_edit::DocumentMut>() else {
        return Ok(None);
    };
    let Some(includes) = doc.get_mut("include").and_then(|i| i.as_array_mut()) else {
        return Ok(None);
    };
    let before = includes.len();
    includes.retain(|v| !v.as_str().is_some_and(|p| p.ends_with("nros-cargo.toml")));
    if includes.len() == before {
        return Ok(None);
    }
    if includes.is_empty() {
        doc.remove("include");
    }
    atomic_write(&cfg, &doc.to_string())?;
    Ok(Some(cfg))
}

/// The artifacts `nros sync` writes beside every resolved model, each a
/// function of the model and its bringup's `system.toml`: the nano-ros overlay
/// (phase-486 W1) and the router `downsampling` rule a declared arrival curve lowers
/// to (phase-516 W1a, RFC-0074 enforcement point 1).
///
/// The router rule is NOT fatal: it is deployed with a router, never built
/// into an image, so failing to lower it must not become a new way for sync
/// to stop. A failure says so and deletes any stale rule, because a reader
/// acts on whatever file sits at the path.
fn write_beside_model(model: &Path, system_toml: &Path, pkg_name: &str) -> Result<()> {
    nros_orchestration_ir::overlay::write_beside(model, system_toml)
        .map_err(|e| eyre::eyre!("sync: overlay for `{pkg_name}`: {e}"))?;
    let bringup_dir = system_toml.parent().unwrap_or_else(|| Path::new("."));
    // Which images cross a zenoh router: those linking the zenoh backend, the
    // default when nothing states an RMW (`SystemToml::resolved_rmw`).
    let routed = |rmw: Option<&str>| rmw.is_none_or(|r| r.is_empty() || r == "zenoh");
    match nros_orchestration_ir::router_rule::write_beside(model, bringup_dir, &routed) {
        Ok(Some(path)) => println!("sync: router rule → {}", path.display()),
        Ok(None) => {}
        Err(e) => {
            let stale = nros_orchestration_ir::router_rule::router_rule_path_for_model(model);
            let _ = std::fs::remove_file(&stale);
            eprintln!(
                "sync: warning: no router rule for `{pkg_name}` ({e}); a declared arrival curve \
                 is then enforced on the device alone"
            );
        }
    }
    Ok(())
}

thread_local! {
    /// How many times [`run_sync`] has started on this thread. `nros
    /// configure` reports the delta, so a configure that needs a second C1 to
    /// converge is visible (phase-530 W1).
    static SYNC_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// #7592 -- each model a resolve refused on this thread since the last
    /// [`take_sync_refusals`], as the message sync printed for it.
    static SYNC_REFUSALS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The models refused since the last call, as sync reported them, and
/// forget them. A refused model has a marker that refuses its consumers, so
/// sync goes on past it; the caller decides whether a refusal fails the
/// command (`nros sync`, `nros configure`) or only the images that consume
/// the model (`nros build`, `nros run`).
pub(crate) fn take_sync_refusals() -> Vec<String> {
    SYNC_REFUSALS.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// [`run_sync`] calls started on this thread so far.
pub(crate) fn sync_runs() -> usize {
    SYNC_RUNS.with(std::cell::Cell::get)
}

pub fn run_sync(args: SyncArgs) -> Result<()> {
    SYNC_RUNS.with(|n| n.set(n.get() + 1));
    // Captured before `args.workspace` is moved below; the scope flags are read
    // near the END of sync, and a partial move would otherwise force the whole
    // struct to be cloned.
    let base_paths = args.sources.base_paths.clone();
    let nano_ros_root = args.nano_ros_root.clone();
    let ws_root: PathBuf = match args.workspace {
        Some(p) => std::fs::canonicalize(&p).wrap_err_with(|| format!("sync: {}", p.display()))?,
        None => std::env::current_dir()?,
    };
    // Ruling R45 — the interface search path is configure's argument; a
    // caller that set none gets the same derivation configure makes.
    let search_owned = args
        .interface_search_path
        .clone()
        .or_else(|| crate::cmd::configure::interface_search_path_for(&ws_root, &base_paths));
    let search = search_owned.as_deref();
    // Issue 1304 — the probes' nano-ros path asks the ONE ladder
    // (`orchestration::nano_ros_root`), so an installed toolchain answers out of
    // its own `share/nano-ros`. Both rungs of the old two-rung chain were a
    // CHECKOUT (`--nano-ros-path`, then the retired `$NROS_REPO_DIR`), so on a machine with
    // neither, every C/C++ component reported "no producer … (no nano-ros
    // path)" and the bake fell back to the SystemModel bound — silently, since
    // that fallback is also the documented degradation.
    //
    // BELOW `ws_root` (phase-308 W1 captured it above) because the walk-up rung
    // starts there. `args.workspace` is already moved, so this reads the one
    // field it needs rather than borrowing `args` as a whole.
    let nano_ros_for_probes = crate::orchestration::metadata_refresh::probe_nano_ros_root(
        &ws_root,
        args.nano_ros_path.clone(),
    );
    // phase-429 W2 — the codegen version guard, before the first write. `sync`
    // emits generated msg crates and rewrites every consumer's
    // `.cargo/config.toml`; a mismatched emitter's output is what the user then
    // has to unpick, so the refusal belongs here rather than after.
    //
    // Anchor: a nano-ros checkout named on the COMMAND LINE wins (it IS the
    // runtime this workspace links), then the workspace itself, which the
    // resolver walks up from — the arm that reaches a C/C++-only workspace
    // with no `Cargo.lock`. Deliberately NOT the probes' own path above, whose
    // last rung is this binary's own root: that would measure every workspace
    // against whichever tree the binary came from. `runtime_root` consults
    // that root too, one rung lower, for a consumer that is inside no tree.
    {
        let anchor = nano_ros_root
            .clone()
            .or_else(|| args.nano_ros_path.clone())
            .unwrap_or_else(|| ws_root.clone());
        crate::abi_guard::check_workspace(&anchor, crate::abi_guard::Verb::Sync)?;
    }
    // Two layouts supported:
    //  * `src/`-based: workspace root has src/, src/<pkg>/ subdirs (colcon
    //    standard).
    //  * Single-pkg: workspace root IS the pkg dir (package.xml at root).
    //    Common for ported standalone examples (`examples/linux/rust/talker`).
    // Heuristic: colcon-style layout iff `src/` exists AND has at least one
    // immediate subdir with `package.xml`. Falls through to single-pkg mode
    // when the workspace root itself carries `package.xml` (the standalone
    // example shape; `src/` may exist as the cargo source dir).
    //
    // `--base-paths` names the source roots outright (colcon's flag), so with
    // it the layout is those roots, whatever the workspace root holds.
    let layout = sync_layout(&ws_root, &base_paths, "sync")?;
    let single_pkg_mode = matches!(layout, SyncLayout::SinglePkg);
    // The `src/` layout; the retirements below are about that shape only.
    let colcon_layout = base_paths.is_empty() && !single_pkg_mode;
    let scanned_under = match &layout {
        SyncLayout::SinglePkg => ws_root.display().to_string(),
        SyncLayout::Roots(roots) => roots_display(roots),
    };
    if colcon_layout && let Some(gone) = retire_generated_workspace_root(&ws_root)? {
        println!(
            // See issue 1404; the builder is the pre-RFC-0098 one.
            "sync: removed {} — a workspace root an older nros builder generated",
            gone.display()
        );
    }
    if colcon_layout && let Some(cfg) = retire_leaf_settings_include(&ws_root)? {
        println!(
            // See phase-531 W6; the leaf shape this workspace was migrated from.
            "sync: dropped a single-package image-settings include from {} — in a \
             workspace each image's settings reach cargo through --config",
            cfg.display()
        );
    }
    let build_root = if args.build_dir.is_absolute() {
        args.build_dir.clone()
    } else {
        ws_root.join(&args.build_dir)
    };

    let mut scan = Vec::new();
    if single_pkg_mode {
        scan_one_pkg_dir(&ws_root, &mut scan)?;
        // phase-445 W3 (RFC-0098 D3/D5) — a single-package leaf's deployment,
        // through the ONE reader. A leaf still carrying a retired manifest key
        // is refused HERE, before anything is written, naming the file to
        // write (phase-445 W5 deleted the fallback that read those keys).
        let read = match args.image.as_deref() {
            Some(id) => nros_orchestration_ir::leaf_system::read_image(&ws_root, id),
            None => nros_orchestration_ir::leaf_system::read(&ws_root),
        };
        if let Err(e) = read {
            bail!("sync: {e}");
        }
        // Refuse a leaf's misdeclared image before anything below runs cargo
        // on its manifest. Its adapter crate (`<pkg>_nros_derived`) is the
        // configure's to write, as an owned workspace entry's is.
        if let Some(nrp) = nano_ros_for_probes.as_deref() {
            crate::cmd::leaf_settings::check_leaf_image(&ws_root, nrp, args.image.as_deref())?;
        }
    } else if let SyncLayout::Roots(roots) = &layout {
        scan_workspace(&ws_root, roots, &mut scan)?;
        // A workspace PACKAGE can be a single-package leaf too (a `[package]`
        // manifest with its own `system.toml`, as the copy-out templates' Rust
        // packages are). Its declaration is checked here for the same reason
        // the single-package arm checks one; its adapter crate is written by
        // the configure with every other entry's.
        if let Some(nrp) = nano_ros_for_probes.as_deref() {
            for p in scan.iter().filter(|p| p.is_rust_pkg && !p.is_msg_pkg) {
                crate::cmd::leaf_settings::check_leaf_image(&p.dir, nrp, None)?;
            }
        }
    }
    // phase-531 W2 — every package sync scanned, in either layout, so a leaf
    // root and a leaf inside a workspace get the same warning.
    let scanned: Vec<&Path> = scan.iter().map(|p| p.dir.as_path()).collect();
    for w in system_toml_beside_code_warnings(&scanned) {
        eprintln!("{w}");
    }
    if scan.is_empty() {
        println!("sync: no pkgs under {scanned_under}");
        return Ok(());
    }
    // Phase 212.M-F.21 — Rust consumer's transitive msg deps via path-deps.
    // The pkg.xml `<*depend>` tags drive AMENT codegen + patch table,
    // but Entry pkgs typically don't list msg deps directly — they
    // inherit them through a path-dep on a Component pkg. Walk each
    // Rust consumer's `Cargo.toml [dependencies]`, resolve path-deps
    // against the scan, and union the dependent pkg's `deps` in. The
    // patch authority for the Entry pkg then carries every msg patch
    // the transitive build needs.
    augment_rust_consumer_deps_via_path_deps(&mut scan)?;
    // Only the interface packages some code package here needs. One that
    // nothing depends on (a vendored message repository's unused half) is
    // not generated, and a crate an earlier configure generated for it is
    // retired below with every other orphan.
    let (msg_pkgs, unneeded) = codegen_set(&scan);
    if !unneeded.is_empty() {
        println!(
            "sync: not generating {} interface package(s) no package here depends on: {}",
            unneeded.len(),
            unneeded.join(", ")
        );
    }
    let topo = topo_sort_msg_pkgs(&msg_pkgs)?;

    if args.verbose || args.dry_run {
        // RFC-0152 D3, GitHub #6206: why each one is generated.
        for (name, chain) in codegen_chains(&scan) {
            println!("sync: generating {name}: {chain}");
        }
        println!(
            "sync: scanned {} pkgs ({} msg, {} rust) under {}",
            scan.len(),
            msg_pkgs.len(),
            scan.iter().filter(|p| p.is_rust_pkg).count(),
            scanned_under
        );
        println!("sync: topo order: {topo:?}");
    }

    if args.check {
        return check_freshness(&ws_root, &build_root, &scan, &topo);
    }

    if args.dry_run {
        for name in &topo {
            let pkg = scan.iter().find(|p| &p.name == name).unwrap();
            let out = build_root.join(name);
            println!(
                "sync: WOULD codegen {} from {} → {}",
                name,
                pkg.manifest.display(),
                out.display()
            );
        }
        return Ok(());
    }

    // Captured before `args` is partially moved below (the nano_ros_path take).
    let no_metadata = args.no_metadata;
    let offline = args.offline;
    let verbose = args.verbose;

    let sync_image = args.image.clone();
    let edition = resolve_sync_edition(
        args.ros_edition.as_deref(),
        &ws_root,
        &base_paths,
        single_pkg_mode.then_some(sync_image.as_deref()),
    )?;

    // Track every pkg we generate so a later iteration (or AMENT-dep walk)
    // skips already-emitted ones. Keyed by pkg name.
    let mut emitted: HashSet<String> = HashSet::new();

    for name in &topo {
        let pkg = scan.iter().find(|p| &p.name == name).unwrap();
        // First materialize any AMENT-resolved cross-deps so the workspace
        // pkg's deps closure exists in build/ too. Skips workspace deps
        // (those are handled by topo order itself).
        codegen_ament_deps_for(
            &pkg.deps,
            &scan,
            search,
            CodegenDest {
                build_root: &build_root,
                ws_root: &ws_root,
            },
            edition,
            &mut emitted,
            args.verbose,
        )?;
        // Now generate the workspace pkg itself directly from its dir.
        if !emitted.contains(name) {
            codegen_workspace_pkg(
                pkg,
                &scan,
                search,
                CodegenDest {
                    build_root: &build_root,
                    ws_root: &ws_root,
                },
                edition,
                args.verbose,
            )?;
            emitted.insert(name.clone());
        }
    }
    // Also generate AMENT deps for every Rust consumer (pkg.xml deps).
    let rust_consumers: Vec<&WsPkg> = scan.iter().filter(|p| p.needs_patch_authority()).collect();
    for c in &rust_consumers {
        codegen_ament_deps_for(
            &c.deps,
            &scan,
            search,
            CodegenDest {
                build_root: &build_root,
                ws_root: &ws_root,
            },
            edition,
            &mut emitted,
            args.verbose,
        )?;
    }

    // #6405 — a generated message crate no package in this configure needs
    // any more (the package was ignored, removed or moved out of every root).
    // #6516 — only one an earlier configure PRODUCED: its ledger names it.
    for line in retire_orphan_generated(
        &build_root,
        &ws_root,
        &emitted,
        interface_index(search).is_some(),
    )? {
        println!("{line}");
    }
    write_emitted_ledger(&build_root, &emitted)?;

    write_generated_edition(&build_root, edition)?;

    // phase-517 W8 (RFC-0098 amendment, accepted 2026-10-26) — a message
    // `<depend>` reaches the package's `[dependencies]` as a `# nros-managed`
    // row. AFTER codegen, so the crates the rows name exist; BEFORE anything
    // below runs cargo on a consumer's manifest (the metadata probe), which
    // must already see them.
    for m in write_managed_msg_deps(&scan, search, &build_root, false)? {
        println!("sync: message dependencies → {}", m.display());
    }

    // phase-267 W1c/C3e — for each bringup declaring a `[[bridge]]`, plan it
    // (topic names→types resolve from the node pkgs' synthetic `publishes`
    // metadata, no build) and write `<bringup>/nros-bridge.toml` — the file the
    // entry's `nros_bridge::run_from_config` consumes at runtime.
    // R-code UX — resolve/refresh each bringup's committed SystemModel first
    // (the canonical input; bridge planning below consumes it).
    // phase-330 W4.0b — ONE knob for both halves. Consumers already read
    // `NROS_MODEL_DIR` (W3.b's search order), so sync honours the same env when
    // `--model-dir` is absent. Symmetric by construction: the variable that
    // says where models are READ is the variable that says where they are
    // WRITTEN. The alternative was threading `--model-dir` through 15 `just`
    // call sites, i.e. a second spelling of the same fact in 15 places.
    let model_dir = args.model_dir.clone().or_else(|| {
        std::env::var_os("NROS_MODEL_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    // phase-330 W4.a — the DEFAULT flips to the workspace build root: the
    // model is a build artifact (maintainer decision, W7), so with neither
    // `--model-dir` nor `NROS_MODEL_DIR` given, sync writes
    // `<ws>/build/nros/models/<bringup>/<model>` — the same location the
    // consumer ladder's workspace-build-root rung reads. Committed
    // `config/*.yaml` are deleted; nothing writes into the source tree.
    let model_dir = model_dir.or_else(|| Some(ws_root.join("build").join("nros").join("models")));
    resolve_system_models(&scan, args.verbose, model_dir.as_deref())?;
    generate_bridge_configs(&ws_root, &scan, &build_root, args.verbose)?;
    // The root the patch table points into, so a registry-style runtime dep
    // resolves to the same crate for the facade as for cargo (issue 2152).
    let facade_sdk_root =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &ws_root);
    let facades = generate_facade_crates(
        &ws_root,
        &base_paths,
        &scan,
        &build_root,
        facade_sdk_root.as_deref(),
        args.verbose,
    )?;

    // phase-348 W3 — the provider index, beside the models under
    // `<ws>/build/nros/`. Written HERE rather than after the Rust-consumer
    // work below, because that block returns early for a C/C++-only workspace:
    // placing it later would silently skip the index for exactly the
    // workspaces that have no cargo path to fall back on.
    //
    // A failure to write is a WARNING, not fatal. The index is a cache —
    // everything in it is rederivable by rescanning — so an unwritable build
    // dir must not take down a sync that otherwise succeeded.
    if args.no_provider_index {
        if args.verbose {
            println!("sync: provider index skipped (--no-provider-index)");
        }
    } else {
        write_provider_index_with(
            &ws_root,
            &provider_roots_for_sync(&ws_root, &base_paths, nano_ros_root.as_deref())?,
            args.verbose,
        );
    }

    if rust_consumers.is_empty() {
        println!("sync: no Rust consumer pkgs — patch tables not written.");
        // phase-308 W1 — a C/C++-only workspace has no Rust consumers, but it
        // DOES have components to probe. Returning here skipped the metadata
        // refresh entirely for exactly the workspaces the C/C++ producer
        // exists to serve.
        let probes = refresh_source_metadata(
            &ws_root,
            nano_ros_for_probes.clone(),
            no_metadata,
            args.reprobe,
            verbose,
            args.model_dir.as_deref(),
        )?;
        restate_facade_executor_facts(&ws_root, nano_ros_for_probes.as_deref(), &facades)?;
        finish_probes(&probes)?;
        println!("sync: done.");
        return Ok(());
    }

    // Group consumers by patch authority. Cargo workspace covers many
    // consumers via one umbrella; standalone pkgs are their own authority.
    let all_emitted: Vec<String> = {
        let mut v: Vec<String> = emitted.iter().cloned().collect();
        v.sort();
        v
    };
    let mut authority_to_pkgs: HashMap<PathBuf, Vec<String>> = HashMap::new();
    // phase-327 W5 — the deps each authority's consumers still DECLARE, so
    // the writer can tell a legitimately-removed dep from one this run
    // failed to generate (the narrowing guard in `write_patch_block`).
    let mut authority_to_requested: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut authority_to_leaves: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    // GitHub #5311 -- workspaces that EXCLUDE a consumer: an earlier
    // configure wrote that consumer's rows into their config.
    let mut excluding_roots: HashSet<PathBuf> = HashSet::new();
    // Issue 3121 -- a package a `--base-paths` root reaches OUTSIDE the
    // workspace stops its walk at that root: climbing on would make whatever
    // tree holds the root (a nano-ros checkout, say) the patch authority.
    let walk_boundary = |dir: &Path| -> PathBuf {
        let SyncLayout::Roots(roots) = &layout else {
            return ws_root.clone();
        };
        if dir.starts_with(&ws_root) {
            return ws_root.clone();
        }
        roots
            .roots
            .iter()
            .filter(|r| dir.starts_with(&r.path))
            .map(|r| r.path.clone())
            .min_by_key(|p| p.components().count())
            .unwrap_or_else(|| ws_root.clone())
    };
    for c in &rust_consumers {
        let (authority, excluded_by) = patch_authority_walk(&c.dir, &walk_boundary(&c.dir))?;
        excluding_roots.extend(excluded_by);
        // phase-333 W1 — only deps this consumer declares BY REGISTRY NAME can be
        // stranded by a narrower patch block; a path dep resolves without one.
        // `c.deps` comes from package.xml `<depend>` rows, which name every
        // message package the leaf uses whether or not its Cargo.toml resolves
        // them via the registry, so intersect the two.
        let registry_named: HashSet<String> = std::fs::read_to_string(c.dir.join("Cargo.toml"))
            .map(|body| registry_style_dep_names(&body).into_iter().collect())
            .unwrap_or_default();
        authority_to_requested
            .entry(authority.clone())
            .or_default()
            .extend(
                c.deps
                    .iter()
                    .filter(|d| registry_named.contains(*d))
                    .cloned(),
            );
        // Workspace mode keeps the locked shared-root topology (`3f07dd9f7`):
        // every consumer's authority carries the full emitted set. Single-pkg
        // mode is dependency-aware — only the msg crates this consumer
        // transitively depends on (its `<depend>` closure), so a node's
        // unconsumed self-codegen crate never lands a broken patch entry.
        let pkgs_for: Vec<String> = if single_pkg_mode {
            emitted_msg_dep_closure(&c.deps, &all_emitted, &build_root)
        } else {
            all_emitted.clone()
        };
        authority_to_pkgs
            .entry(authority.clone())
            .or_default()
            .extend(pkgs_for);
        // phase-351 W3 — which leaves answer to this authority, so its
        // `[patch.crates-io]` can carry the rows their BOARDS declare. A
        // workspace's authority is its ROOT, and one workspace can hold entries
        // for several boards, so this is a set union, not a single board.
        authority_to_leaves
            .entry(authority)
            .or_default()
            .push(c.dir.clone());
    }
    // phase-447 A2 — the shared four-rung ladder (RFC-0099 D3).
    let nano_ros_path = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path, &ws_root);

    // Phase 220.E — collect the union of `nros-*` (+ `nros` + `cyclonedds-sys`)
    // registry-style deps across every Rust consumer pointing at this
    // authority. Each authority gets a single patch block; if any
    // consumer references `nros-rmw-zenoh = "*"`, the authority's
    // block must carry the matching path entry — otherwise cargo
    // can't resolve the dep at all (it'll search crates.io and fail).
    let mut authority_to_extra: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for c in &rust_consumers {
        let authority = find_patch_authority(&c.dir, &walk_boundary(&c.dir))?;
        let cargo_toml = c.dir.join("Cargo.toml");
        let extras = match std::fs::read_to_string(&cargo_toml) {
            Ok(body) => extract_consumer_registry_nros_deps(&body),
            Err(_) => Vec::new(),
        };
        authority_to_extra
            .entry(authority)
            .or_default()
            .extend(extras);
    }

    // Phase 287 W9 (option E) — regenerate the central patch file once per
    // sync; every authority's config then reaches the universal-trio patches
    // through a single `include` line instead of per-leaf relative paths.
    let central_patch: Option<PathBuf> = match nano_ros_path.as_deref() {
        Some(nrp) => Some(write_central_patch_file(nrp)?),
        None => None,
    };
    // #272 — the central patch is reached via an `include = [...]` config key
    // that was NIGHTLY-ONLY before cargo 1.93 (stabilized there). On an older
    // build toolchain cargo silently drops the include and the build dies with
    // an unexplained `no matching package named 'nros'`. Warn LOUDLY once when
    // the workspace's effective cargo predates 1.93 — the reachability check
    // above only catches a missing FILE, not a cargo too old to read it.
    if central_patch.is_some() {
        warn_if_cargo_predates_config_include(&ws_root);
    }

    // GitHub #5311 -- an excluding workspace that is no consumer's
    // authority keeps no managed rows: an earlier configure (before exclusion
    // was honoured) left them there, and they dirty that workspace's lock.
    for root in excluding_roots {
        if !authority_to_pkgs.contains_key(&root) {
            strip_managed_patch_rows(&root)?;
        }
    }
    for (authority, pkgs) in authority_to_pkgs {
        let mut unique = pkgs;
        unique.sort();
        unique.dedup();
        let mut extras = authority_to_extra.remove(&authority).unwrap_or_default();
        extras.sort();
        extras.dedup();
        let requested = authority_to_requested
            .remove(&authority)
            .unwrap_or_default();
        let leaf_dirs = authority_to_leaves.remove(&authority).unwrap_or_default();
        write_patch_block(
            &authority,
            &build_root,
            &unique,
            nano_ros_path.as_deref(),
            &extras,
            central_patch.as_deref(),
            &requested,
            &leaf_dirs,
        )?;
    }

    // phase-341's board-projection pass ran here, writing each leaf's
    // `.cargo/nros-board.toml` and adding a third `include` entry. RETIRED by
    // phase-445 W6: the board's `cargo_config` reaches a leaf through the
    // generated `build/<image>/nros-cargo.toml` written below (RFC-0098 D1),
    // so only one writer maintains the `include` array now.

    // phase-530 W1 (RFC-0120 D2 C1, Ruling R10) -- a single-package cargo
    // leaf's lock is seeded from the pin set AND pruned here, BEFORE the
    // metadata probe: the lock sits in the component's package root, so the
    // probe must key on the lock the build will use. This was `nros build`
    // stage 4's seed plus its `cargo update --workspace` handoff; a configure
    // that only planned stage 4 seeded without pruning.
    if single_pkg_mode && let Some(nrp) = nano_ros_path.as_deref() {
        seed_and_prune_leaf_lock(&ws_root, nrp, sync_image.as_deref(), offline)?;
    }

    // Issue 2608 — a failed probe fails the command, but only after the leaf
    // settings below are written: they carry everything else this run made.
    let probes = refresh_source_metadata(
        &ws_root,
        nano_ros_path.clone(),
        no_metadata,
        args.reprobe,
        verbose,
        args.model_dir.as_deref(),
    )?;
    restate_facade_executor_facts(&ws_root, nano_ros_for_probes.as_deref(), &facades)?;

    // phase-445 W4b (RFC-0098 D1/D2) — a single-package leaf is a workspace of
    // one, and sync is what a user who drives cargo runs before `cargo build
    // --config build/<image>/nros-cargo.toml`. LAST, because the file carries
    // what everything above produced: the derived `[env]` reads the probe's
    // metadata (refreshed just above) and the model (resolved earlier).
    if single_pkg_mode
        && let Some(nrp) = nano_ros_path.as_deref()
        && let Some(img) =
            crate::cmd::leaf_settings::write(&ws_root, nrp, "sync", sync_image.as_deref())?
    {
        println!("sync: settings → {}", img.config_path.display());
    }
    // Issue 2777 -- a workspace PACKAGE can be a single-package leaf too (its
    // own `system.toml` declares an image), and a user who drives cargo in it
    // runs `cargo build --config build/<image>/nros-cargo.toml` exactly as in
    // a lone leaf. The arm above wrote that file only for a lone leaf, so in a
    // workspace the leaf had none: no settings, no sizing descriptor, and its
    // build carved no parameter store. Same writer, same moment (after the
    // probes); a member whose image is ambiguous (several, no
    // `default_images`) is named and left for `nros build <pkg>:<image>`.
    if !single_pkg_mode && let Some(nrp) = nano_ros_path.as_deref() {
        for p in scan.iter().filter(|p| p.is_rust_pkg && !p.is_msg_pkg) {
            match crate::cmd::leaf_settings::resolve_image(&p.dir, nrp, None) {
                Ok(Some(_)) => {
                    if let Some(img) = crate::cmd::leaf_settings::write(&p.dir, nrp, "sync", None)?
                    {
                        println!("sync: settings → {}", img.config_path.display());
                    }
                }
                Ok(None) => {}
                Err(e) => eprintln!(
                    "sync: {}: no leaf settings written ({e}); `nros build` names the image",
                    p.dir.display()
                ),
            }
        }
    }

    finish_probes(&probes)?;
    println!("sync: done.");
    Ok(())
}

/// Issue 2608 — the probes' verdict, decided once for both sync roads: an
/// error under the declared policy, or the failed count as the last line
/// before `sync: done.`.
fn finish_probes(probes: &crate::orchestration::metadata_refresh::RefreshReport) -> Result<()> {
    use crate::orchestration::metadata_refresh::ProbeFailurePolicy;
    probes.check_failures(ProbeFailurePolicy::from_env()?)?;
    if let Some(line) = probes.failure_summary() {
        eprintln!("sync: WARNING — {line}");
    }
    Ok(())
}

/// Seed a cargo leaf's missing `Cargo.lock` from the registry pin set and
/// prune it to the leaf's graph ([`crate::cmd::build::leaf_lock_prune`]). A
/// leaf that already has a lock, or is not a cargo leaf, is left alone. The
/// prune reads the leaf's generated settings (its `[patch.crates-io]` rows),
/// so they are written first; sync writes them again, complete, after the
/// probe.
fn seed_and_prune_leaf_lock(
    leaf: &Path,
    nano_ros: &Path,
    image: Option<&str>,
    offline: bool,
) -> Result<()> {
    use crate::orchestration::registry_pins::{Seed, seed};
    if leaf.join("Cargo.lock").exists() {
        return Ok(());
    }
    let Some(img) = crate::cmd::leaf_settings::resolve_image(leaf, nano_ros, image)? else {
        return Ok(());
    };
    crate::cmd::leaf_settings::write(leaf, nano_ros, "sync", image)?;
    if !matches!(seed(&img.leaf, Some(nano_ros))?, Seed::Seeded { .. }) {
        return Ok(());
    }
    prune_seeded_lock(&img, offline, |c| {
        c.stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::piped())
            .output()
    })
}

/// Prune the lock just seeded at `img`'s leaf, running the command through
/// `run` (injected, so a test needs no cargo and no network).
/// How many of cargo's last stderr lines a failed prune's error carries.
const PRUNE_STDERR_LINES: usize = 20;

/// The last `n` non-blank lines of a child's stderr, as an indented block
/// after a colon, or empty when it printed nothing.
fn stderr_tail(stderr: &[u8], n: usize) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return String::new();
    }
    let tail = &lines[lines.len().saturating_sub(n)..];
    let mut out = String::from(": cargo said:");
    for l in tail {
        out.push_str("\n    ");
        out.push_str(l);
    }
    out
}

fn prune_seeded_lock(
    img: &crate::cmd::leaf_settings::LeafImage,
    offline: bool,
    run: impl FnOnce(&mut std::process::Command) -> std::io::Result<std::process::Output>,
) -> Result<()> {
    let lock = img.leaf.join("Cargo.lock");
    let prune = crate::cmd::build::leaf_lock_prune(img, offline);
    println!(
        "sync: lock → seeded {} from the pin set; pruning (cargo update --workspace{})",
        lock.display(),
        if offline { " --offline" } else { "" }
    );
    // Issue 2627 -- cargo's stderr is captured, so a failure carries cargo's
    // own reason (a registry fetch, a lock held on a shared cargo directory,
    // a bad seeded lock). A bare exit status cannot say which, and a run
    // under a full gate keeps only the error chain. On success it is passed
    // through, so the user sees what cargo printed, as before.
    let failed = match run(&mut prune.command()) {
        Ok(out) if out.status.success() => {
            use std::io::Write as _;
            let _ = std::io::stderr().write_all(&out.stderr);
            return Ok(());
        }
        Ok(out) => format!(
            "failed ({}){}",
            out.status,
            stderr_tail(&out.stderr, PRUNE_STDERR_LINES)
        ),
        Err(e) => format!("could not run ({e})"),
    };
    // Ruling R13 -- a seeded lock that was never pruned is not a lock the
    // build may use, and a lock that EXISTS is never seeded again. Remove it,
    // so the next configure seeds and prunes from scratch.
    let removed = std::fs::remove_file(&lock).is_ok();
    bail!(
        "sync: `cargo update --workspace` {failed} pruning the lock seeded at {}{}",
        lock.display(),
        if removed {
            "; the seeded lock was removed, so the next run seeds it again"
        } else {
            ""
        }
    )
}

/// phase-308 W1 — resolve the nano-ros checkout the metadata probes build
/// against. Mirrors the resolution the patch-table path already does.
/// phase-307 W2 — the producer trigger.
///
/// Runs LAST, and the order is load-bearing: the metadata harness compiles the
/// Node pkg for real, so the generated interface crates must already exist
/// (codegen, above) and the `[patch.crates-io]` tables that redirect
/// `example_interfaces = "*"` at them must already be written (immediately
/// above). Running this any earlier fails to resolve the interface deps.
fn refresh_source_metadata(
    ws_root: &Path,
    nano_ros_path: Option<PathBuf>,
    no_metadata: bool,
    reprobe: bool,
    verbose: bool,
    model_dir: Option<&Path>,
) -> Result<crate::orchestration::metadata_refresh::RefreshReport> {
    // A service family a node package compiles and its bringup does not
    // declare has no slot in the image; said here, whatever else is skipped.
    if let Ok(ws) = crate::orchestration::workspace::Workspace::discover(ws_root)
        && let Ok(missing) = ws.undeclared_service_families()
    {
        for (system_toml, pkg, family) in missing {
            println!(
                "sync: warning — `{pkg}` turns on the `{family}` servers, but {} does not \
                 declare `{family}`, so the image sizes no slot for them and fails to \
                 register the node at boot; add it to `[system] features`",
                system_toml.display()
            );
        }
    }
    if no_metadata {
        return Ok(Default::default());
    }
    if reprobe {
        for marker in crate::orchestration::metadata_refresh::forget_recorded_failures(ws_root)? {
            println!("sync: --reprobe: forgot {}", marker.display());
        }
    }
    let report = crate::orchestration::metadata_refresh::refresh_stale_sidecars(
        ws_root,
        nano_ros_path.as_deref(),
        verbose,
        model_dir,
    )?;
    // phase-463 W4 (issue 1419) -- and the ENTITY CENSUS, in the same block,
    // BEFORE the early return: a workspace whose components all have current
    // sidecars is exactly the one whose census is worth a line, and returning
    // above it would make the report visible only when something else was
    // stale.
    report_census_freshness(ws_root);
    // Issue 1639 — before the early return, for the same reason as the census:
    // a rename whose new sidecar is already current is exactly when the old
    // one is removed, and the removal is worth a line.
    for path in &report.pruned {
        println!(
            "sync: source metadata — removed {} (its component is no longer declared)",
            path.display()
        );
    }
    for path in &report.undeclared_kept {
        println!(
            "sync: source metadata — {} names no declared component and was not \
             written by the probe, so it was kept; every reader of the directory \
             still counts it",
            path.display()
        );
    }
    if report.total() == 0
        && report.unsupported.is_empty()
        && report.failed.is_empty()
        && report.degraded.is_empty()
        && report.notes.is_empty()
    {
        return Ok(report);
    }
    println!(
        "sync: source metadata — {} rebuilt, {} already current",
        report.rebuilt.len(),
        report.fresh.len()
    );
    // Never silent: a component with no producer is a component whose entity
    // count a bake cannot know, and that is exactly how issue 0257's executor
    // ran out of callback slots at boot.
    for what in &report.unsupported {
        println!("sync: source metadata — no producer for {what}");
    }
    // Issue 2608 — a deploy-bound example's host probe failing is the designed
    // fallback (#0288), so it is said and not fatal; it is still not "no
    // producer".
    for what in &report.degraded {
        println!("sync: source metadata — kept the SystemModel bound for {what}");
    }
    // Issue 2640 -- a probe that ran on its defaults although launch instances
    // name the component.
    for note in &report.notes {
        println!("sync: {note}");
    }
    // Issue 2608 — a failed probe is a FAILURE, never "no producer": each is
    // named on its own line, and the command exits non-zero.
    for f in &report.failed {
        eprintln!("sync: source metadata — probe FAILED for {f}");
    }
    Ok(report)
}

/// phase-463 W4 (issue 1419) -- report each entry's census, and RUN NONE.
///
/// Sync resolves models and refreshes sidecars; it does not build binaries,
/// and the census producer is the entry's own native image. Making sync build
/// one would put a cross-cutting compile behind a command `regenerate-
/// bindings.sh` runs 22 times per fixture build -- issue 0641, which this
/// tree has already paid for once on the C/C++ probe. So sync does one thing
/// here: it says whether what is on disk still describes the code.
///
/// Content-addressed, through the SAME reader a configure's `--require-fresh`
/// calls (`cmd::entity_census::census_freshness`) rather than a second walk.
/// Two answers to "is this census fresh" is how a sync would come to say
/// `current` about a document a configure then refuses.
///
/// Silent when there is no census directory, because a workspace that has
/// never taken one is most of the tree and a line per sync saying so would be
/// noise. Never silent when there IS one: that is the state where a person
/// has a census and may believe it.
fn report_census_freshness(ws_root: &Path) {
    // Issue 1419 -- a census of a MODEL lives beside it
    // (`build/nros/models/<bringup>/<stem>.census.json`, the one place a cross
    // configure reads); the build-dir location is where a census taken against
    // no model goes. Both are reported, because both are documents a person
    // may believe.
    let build = ws_root.join("build");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(build.join(crate::cmd::entity_census::CENSUS_DIR)) {
        candidates.extend(entries.flatten().map(|e| e.path()));
    }
    if let Ok(bringups) = std::fs::read_dir(build.join("nros").join("models")) {
        for bringup in bringups.flatten() {
            if let Ok(files) = std::fs::read_dir(bringup.path()) {
                candidates.extend(files.flatten().map(|e| e.path()).filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".census.json"))
                }));
            }
        }
    }
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for path in candidates {
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        // `<entry>.recorded.json` is the RAW recorder document a run leaves
        // beside its census for a human to read, not a census.
        let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.ends_with(".recorded") {
            continue;
        }
        // Issue 1419 -- a census whose run stopped early is current AND not
        // to be believed; every check against it refuses, and sync says so.
        let incomplete = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| crate::cmd::entity_census::incomplete_reason(&v))
            .is_some();
        let verdict = match crate::cmd::entity_census::census_freshness(&path, ws_root) {
            crate::cmd::entity_census::Freshness::Fresh if incomplete => {
                "current but INCOMPLETE -- its run stopped before setup finished, so every \
                 check against it refuses"
                    .to_string()
            }
            crate::cmd::entity_census::Freshness::Fresh => "current".to_string(),
            crate::cmd::entity_census::Freshness::Missing(why)
            | crate::cmd::entity_census::Freshness::Stale(why) => {
                format!("STALE -- {}", why.replace('\n', "; "))
            }
        };
        // A model's census is named by the model it is of; a build-dir one by
        // the entry that took it.
        let (label, how) = match name.strip_suffix(".census") {
            Some(stem) => {
                let model = path.with_file_name(format!("{stem}.yaml"));
                let shown = model.strip_prefix(ws_root).unwrap_or(&model).display();
                // Issue 1419 -- `take` for the cross image that checks it: it
                // finds the native sibling, builds it to its fixed point and
                // runs it, which `run --entry <native entry>` left to the reader.
                let bringup = path
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "<bringup>".to_string());
                (format!("model {shown}"), format!(" {bringup}:<image>"))
            }
            // An entry's own census: the flag with no image covers every
            // image the configure does, this entry's among them.
            None => (format!("entry {name}"), String::new()),
        };
        rows.push((label, verdict, how));
    }
    rows.sort();
    for (label, verdict, how) in rows {
        println!("sync: source metadata -- entity census for {label} is {verdict}");
        if verdict.starts_with("STALE") {
            println!(
                // See issue 0641; the user-tier home is issue 2394's flag.
                "sync: source metadata -- take a new one with `nros configure --census{how}`{note} \
                 (it builds and runs the native image, so it takes longer); a plain configure \
                 does not",
                // The bringup is known here, the image is not: say what to
                // put in the placeholder so it does not read as complete.
                note = if how.is_empty() {
                    ""
                } else {
                    ", `<image>` being the image you build for the board,"
                }
            );
        }
    }
}

/// Where sync records the ROS edition `generated/` was produced for.
const GENERATED_EDITION_FILE: &str = ".nros-ros-edition";

/// Issue 1305 — record the edition the message crates under `build_root` were
/// generated for (their baked `TYPE_HASH`). A single-package leaf may declare
/// images on different editions, and `generated/` is ONE tree per leaf, so the
/// build of an image checks this before compiling ([`generated_edition`]).
/// Written only when it changes.
fn write_generated_edition(build_root: &Path, edition: RosEdition) -> Result<()> {
    if !build_root.is_dir() {
        return Ok(());
    }
    let path = build_root.join(GENERATED_EDITION_FILE);
    let want = format!("{}\n", edition.as_str());
    if std::fs::read_to_string(&path).ok().as_deref() == Some(want.as_str()) {
        return Ok(());
    }
    std::fs::write(&path, want).wrap_err_with(|| format!("sync: write {}", path.display()))
}

/// The edition `build_root`'s message crates were generated for, as the last
/// sync recorded it ([`write_generated_edition`]). `None` when no sync since
/// issue 1305 wrote one, or the record is unreadable.
pub(crate) fn generated_edition(build_root: &Path) -> Option<RosEdition> {
    std::fs::read_to_string(build_root.join(GENERATED_EDITION_FILE))
        .ok()
        .and_then(|s| RosEdition::parse(s.trim()))
}

fn parse_edition(s: &str) -> Result<RosEdition> {
    RosEdition::parse(s)
        .ok_or_else(|| eyre::eyre!("sync: unknown ROS edition '{s}' (humble | iron | jazzy)"))
}

/// Resolve the codegen edition (phase-304 W2b): an explicit `--ros-edition`
/// wins; otherwise auto-lower the declared edition from a `system.toml` at the
/// workspace root (declare once, RFC-0056); neither → humble (byte-identical).
/// The baked type_hash then matches the runtime `ros-<edition>` keyexpr feature.
///
/// `leaf_image` is `Some` for a single-package leaf (issue 1305): the edition is
/// then the IMAGE's — `[image.<id>]` > `[image_defaults]` > `[system]`, through
/// [`SystemToml::image_ros_edition`], the same resolver the selection writer
/// lowers to `ros-<edition>` — for the image named (`Some(Some(id))`) or the
/// leaf's own one (`Some(None)`: one image, or `[system] default_images`).
/// A workspace (`None`) keeps `[system] ros_edition`: its message crates are
/// shared by every image, so one edition is all it can generate.
///
/// [`SystemToml::image_ros_edition`]: crate::orchestration::cargo_metadata_schema::SystemToml::image_ros_edition
fn resolve_sync_edition(
    cli: Option<&str>,
    ws_root: &Path,
    base_paths: &[PathBuf],
    leaf_image: Option<Option<&str>>,
) -> Result<RosEdition> {
    if let Some(s) = cli {
        return parse_edition(s);
    }
    let sys_toml = ws_root.join("system.toml");
    if sys_toml.is_file() {
        let raw = nros_system_include::read_to_string(&sys_toml)
            .wrap_err_with(|| format!("sync: read {}", sys_toml.display()))?;
        let mut table: toml::Table = raw
            .parse()
            .wrap_err_with(|| format!("sync: parse {}", sys_toml.display()))?;
        // A leaf may leave `domain_id` to the runtime (`leaf_system` does);
        // the bringup schema requires it and nothing here reads it — the same
        // allowance the leaf's typed reader in `leaf_settings` makes.
        if leaf_image.is_some()
            && let Some(system) = table.get_mut("system").and_then(|s| s.as_table_mut())
        {
            system.entry("domain_id").or_insert(toml::Value::Integer(0));
        }
        let sys: crate::orchestration::cargo_metadata_schema::SystemToml = table
            .try_into()
            .wrap_err_with(|| format!("sync: parse {}", sys_toml.display()))?;
        let image = match leaf_image {
            None => None,
            Some(Some(id)) => Some(id.to_string()),
            Some(None) => nros_orchestration_ir::leaf_system::read(ws_root)
                .map_err(|e| eyre::eyre!("sync: {e}"))?
                .and_then(|l| l.image),
        };
        return sys
            .image_ros_edition(image.as_deref())
            .wrap_err_with(|| format!("sync: ros_edition in {}", sys_toml.display()));
    }
    if leaf_image.is_none()
        && let Some(e) = bringup_edition(ws_root, base_paths)?
    {
        return Ok(e);
    }
    Ok(RosEdition::Humble)
}

/// A WORKSPACE's edition, from its bringups (issue 2320).
///
/// A workspace keeps no `system.toml` at its root: `nros new <ws>` writes it in
/// `src/<pkg>_bringup/`. Reading only the root therefore generated every
/// workspace's messages as Humble whatever the bringup said, and a Jazzy image
/// published `TypeHashNotSupported` — which a Jazzy graph lists and never
/// delivers. The bringups are found the way the planner finds them; the
/// workspace's message crates are shared, so they must agree on one edition.
///
/// Searched: the workspace root itself, then each package root
/// ([`package_root_dirs`]: `src/` and `package_paths`); with `--base-paths`,
/// exactly those roots (issue 3121).
fn bringup_edition(ws_root: &Path, base_paths: &[PathBuf]) -> Result<Option<RosEdition>> {
    let mut found: Vec<(PathBuf, RosEdition)> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if base_paths.is_empty() {
        dirs.push(ws_root.to_path_buf());
    }
    // source-root: resolver-home
    for d in package_root_dirs(ws_root, base_paths, &ws_root.join("src"))? {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for b in crate::cmd::bringup::discover_bringups(&dir)
            .wrap_err_with(|| format!("sync: find the bringups under {}", dir.display()))?
        {
            // The workspace root is not a source root: only a bringup that is
            // its direct child counts, not a tree it happens to hold.
            if dir == ws_root && b.dir.parent() != Some(ws_root) {
                continue;
            }
            let path = b.dir.join("system.toml");
            let raw = nros_system_include::read_to_string(&path)
                .wrap_err_with(|| format!("sync: read {}", path.display()))?;
            let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
                toml::from_str(&raw).wrap_err_with(|| format!("sync: parse {}", path.display()))?;
            let e = sys
                .system
                .ros_edition()
                .wrap_err_with(|| format!("sync: ros_edition in {}", path.display()))?;
            found.push((path, e));
        }
    }
    let Some((_, first)) = found.first() else {
        return Ok(None);
    };
    if let Some((path, other)) = found.iter().find(|(_, e)| e != first) {
        bail!(
            "sync: this workspace's bringups name two ROS 2 editions ({} in {}, {} in {}); its \
             message crates are shared, so set one `ros_edition` in every bringup's \
             `[system]`, or pass --ros-edition",
            first.as_str(),
            found[0].0.display(),
            other.as_str(),
            path.display()
        );
    }
    Ok(Some(*first))
}

// The interface index over `search` (the run's interface search path, then
// ament when a ROS 2 env is sourced, then the bundled share dirs at
// packages/cli/interfaces/) — loaded once per process PER SEARCH PATH, never
// once per process: a process-wide cache froze the first project's path for
// every later project (Ruling R45). Used both to codegen AMENT dep pkgs and,
// on Iron+, to resolve cross-package nested `.msg` types for the REP-2011
// type hash.
pub(crate) fn interface_index(
    search: Option<&std::ffi::OsStr>,
) -> Option<&'static rosidl_bindgen::ament::AmentIndex> {
    type Cached = (
        Option<std::ffi::OsString>,
        Option<&'static rosidl_bindgen::ament::AmentIndex>,
    );
    static CACHE: std::sync::Mutex<Vec<Cached>> = std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, idx)) = cache.iter().find(|(k, _)| k.as_deref() == search) {
        return *idx;
    }
    let search_s = search.map(|s| s.to_string_lossy().into_owned());
    let idx = cargo_nano_ros::load_index_with_search_path(search_s.as_deref(), false)
        .ok()
        .map(|i| &*Box::leak(Box::new(i)));
    cache.push((search.map(std::ffi::OsStr::to_os_string), idx));
    idx
}

// A cross-package `.msg` resolver over the interface index (RIHS01 type-hash
// DAG closure). `generate_package` resolves same-package nested types itself;
// this covers `std_msgs` / `builtin_interfaces` / etc. Consulted only on Iron+
// (Humble emits a placeholder hash and never calls it).
fn ament_msg_resolver(
    search: Option<&std::ffi::OsStr>,
) -> impl Fn(&str) -> Option<rosidl_parser::Message> + use<> {
    let idx = interface_index(search);
    move |fqn: &str| {
        let idx = idx?;
        let mut parts = fqn.split('/');
        let pkg = parts.next()?;
        let name = parts.next_back()?;
        let package = idx.packages().get(pkg)?;
        package.load_message(name).ok()
    }
}

/// Where `nros sync` writes generated crates, and the workspace whose
/// `nros-codegen.toml` chain caps them (#6208). Passed together because every
/// codegen step needs both.
#[derive(Clone, Copy)]
struct CodegenDest<'a> {
    build_root: &'a Path,
    ws_root: &'a Path,
}

// RFC-0033 capacity config for generating ONE package on the cargo road
// (#6208). Every package, wherever it was resolved from, gets the WORKSPACE's
// `nros-codegen.toml` chain, the same file the cmake road reads from the
// consumer's source dir. A package outside the workspace (an ament share dir
// such as `/opt/ros/<distro>/share/<pkg>`, or a search-path root elsewhere)
// keeps its own chain underneath, and the workspace's wins on identical keys:
// the image being built is what decides how much room a field gets.
fn codegen_capacity_resolver(
    pkg_dir: &Path,
    ws_root: &Path,
) -> Result<rosidl_codegen::CapacityResolver> {
    Ok(rosidl_codegen::CapacityResolver::from_files(
        &generation_config_files(pkg_dir, ws_root),
    )?)
}

// Generate the workspace pkg directly (using its dir as a synthetic share_dir
// — `Package::from_share_dir` reads `package.xml` + scans msg/srv/action).
fn codegen_workspace_pkg(
    pkg: &WsPkg,
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
    dest: CodegenDest<'_>,
    edition: RosEdition,
    verbose: bool,
) -> Result<()> {
    let CodegenDest {
        build_root,
        ws_root,
    } = dest;
    let out_dir = build_root;
    std::fs::create_dir_all(out_dir)
        .wrap_err_with(|| format!("sync: mkdir {}", out_dir.display()))?;
    if verbose {
        println!(
            "sync: codegen workspace pkg {} → {}",
            pkg.name,
            out_dir.display()
        );
    } else {
        println!("sync: codegen {}", pkg.name);
    }
    let package = Package::from_share_dir(pkg.dir.clone())
        .wrap_err_with(|| format!("sync: read pkg {}", pkg.dir.display()))?;
    // Per-field capacity config (RFC-0033), discovered from the pkg source dir.
    let resolver = codegen_capacity_resolver(&pkg.dir, ws_root)?;
    let msg_resolve = ament_msg_resolver(search);
    rosidl_bindgen::generator::generate_package(
        &package,
        out_dir,
        edition,
        &resolver,
        &msg_resolve,
    )
    .map_err(|e| cargo_nano_ros::unreadable::explain(&pkg.name, e))
    .wrap_err_with(|| format!("sync: generate_package failed for {}", pkg.name))?;
    record_generated_stamp(&package, out_dir, ws_root, scan, search)?;
    // Codegen emits <out_dir>/<pkg>/{Cargo.toml,src/} with sibling `path =
    // "../<dep>"` deps. We keep that flat layout (no extra `rust/`
    // nesting) so the relative paths between generated crates resolve
    // correctly without a rewrite pass. This output tree holds Rust crates
    // only, so it is already per-language — the extra `rust/` colcon adds is
    // there to coexist with `<pkg>/c/`, `<pkg>/cpp/`, etc. inside the
    // same generator's output, which we don't have.
    Ok(())
}

// Codegen ONE ament-resolved package into `build_root/<pkg>/` and record what
// it was generated from. Sync's dependency walk and `nros build`'s regeneration
// (RFC-0104 D5) both come through here, so they cannot generate differently.
fn codegen_ament_pkg(
    amented: &Package,
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
    dest: CodegenDest<'_>,
    edition: RosEdition,
    verbose: bool,
) -> Result<()> {
    let CodegenDest {
        build_root,
        ws_root,
    } = dest;
    let out_dir = build_root;
    std::fs::create_dir_all(out_dir)?;
    if verbose {
        println!(
            "sync: codegen AMENT pkg {} → {}",
            amented.name,
            out_dir.display()
        );
    } else {
        println!("sync: codegen {}", amented.name);
    }
    let resolver = codegen_capacity_resolver(&amented.share_dir, ws_root)?;
    let msg_resolve = ament_msg_resolver(search);
    rosidl_bindgen::generator::generate_package(amented, out_dir, edition, &resolver, &msg_resolve)
        .map_err(|e| cargo_nano_ros::unreadable::explain(&amented.name, e))
        .wrap_err_with(|| format!("sync: generate_package failed for {}", amented.name))?;
    record_generated_stamp(amented, out_dir, ws_root, scan, search)
}

/// The `nros-codegen.toml` chain sync generates a package under, in merge
/// order: the walk up from the directory it is generated from, then, for a
/// package outside the workspace, the workspace's own walk, merged last so it
/// wins. Generation builds its resolver from this list and the package's
/// record hashes it (#6220), so an edit to any file in it moves the record and
/// `nros build` regenerates.
fn generation_config_files(pkg_dir: &Path, ws_root: &Path) -> Vec<PathBuf> {
    let mut files = rosidl_codegen::CapacityResolver::discover_files(pkg_dir, None);
    if !pkg_dir.starts_with(ws_root) {
        files.extend(rosidl_codegen::CapacityResolver::discover_files(
            ws_root, None,
        ));
    }
    files
}

// RFC-0104 D5 — where an interface package's inputs live, by name, resolved the
// way sync's generation resolves them: a workspace msg package first (it is
// generated from its own directory), then the interface index (ament env +
// bundled). The fingerprint's dependency closure walks through this, so it
// covers exactly what generation reads.
fn ament_lookup<'a>(
    scan: &'a [WsPkg],
    search: Option<&std::ffi::OsStr>,
) -> impl Fn(&str) -> Option<PathBuf> + 'a {
    let idx = interface_index(search);
    move |name: &str| {
        if let Some(p) = scan.iter().find(|p| p.is_msg_pkg && p.name == name) {
            return Some(p.dir.clone());
        }
        idx?.find_package(name).map(|p| p.share_dir.clone())
    }
}

// RFC-0104 D5 — write `<build_root>/<pkg>/nros-generated.toml`, the record of
// the ament inputs this generated crate came from.
fn record_generated_stamp(
    package: &Package,
    build_root: &Path,
    ws_root: &Path,
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
) -> Result<()> {
    let lookup = ament_lookup(scan, search);
    let stamp = rosidl_codegen::ament_stamp::Stamp::current(
        &package.name,
        &package.share_dir,
        &generation_config_files(&package.share_dir, ws_root),
        &lookup,
    )
    .wrap_err_with(|| format!("sync: fingerprint the ament inputs of {}", package.name))?;
    let path = rosidl_codegen::ament_stamp::Stamp::path_in(&build_root.join(&package.name));
    stamp
        .write(&path)
        .wrap_err_with(|| format!("sync: write {}", path.display()))?;
    Ok(())
}

/// #6516 — the ledger of the message crates configure itself produced, one
/// name per line, in the generated base. Configure owns only what it made: a
/// crate another generator wrote into the same directory (`nros
/// generate-px4-msgs`, a standalone `nros generate-rust`) is never in it, so
/// [`retire_orphan_generated`] can never remove one. Is a message crate, then,
/// the wrong test for "configure's output"? Yes: both generators stamp their
/// crates the same way, and the px4 compile-check leaf lost its 235-message
/// `px4_msgs` to every configure that followed its codegen.
const EMITTED_LEDGER: &str = ".nros-configure-emitted";

/// The crate names the previous configure's ledger lists, or `None` when
/// there is no ledger: a tree configured before it existed. Such a tree's
/// crates have no provenance, so none is retired. A crate left in place is a
/// smaller cost than one deleted that was not ours.
fn read_emitted_ledger(build_root: &Path) -> Option<HashSet<String>> {
    std::fs::read_to_string(build_root.join(EMITTED_LEDGER))
        .ok()
        .map(|t| {
            t.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
}

/// Record what this configure produced, for the next one's retirement. Only
/// where the generated base already exists: configure creates it when it
/// emits anything, and a run that emitted nothing has nothing to record.
fn write_emitted_ledger(build_root: &Path, emitted: &HashSet<String>) -> Result<()> {
    if !build_root.is_dir() {
        return Ok(());
    }
    let mut names: Vec<&String> = emitted.iter().collect();
    names.sort();
    let body: String = names.iter().map(|n| format!("{n}\n")).collect();
    let path = build_root.join(EMITTED_LEDGER);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
        std::fs::write(&path, body).wrap_err_with(|| format!("sync: write {}", path.display()))?;
    }
    Ok(())
}

/// #6405 — the generated message crates under `build_root` that this
/// configure did not generate or need (`emitted` is everything it generated
/// or found fresh, the whole dependency closure), and that an earlier
/// configure DID produce (#6516: its ledger names them). Each is removed when
/// configure owns the directory (the generated base is inside the
/// workspace) AND the interface index answered, so the closure is complete:
/// without the index no ament dependency is ever emitted, and a correct
/// `std_msgs` would read as an orphan. Otherwise each is only reported.
/// Facade and selection crates are never touched (they are not message
/// crates). Returns the lines to print.
fn retire_orphan_generated(
    build_root: &Path,
    ws_root: &Path,
    emitted: &HashSet<String>,
    closure_complete: bool,
) -> Result<Vec<String>> {
    let Ok(entries) = std::fs::read_dir(build_root) else {
        return Ok(Vec::new());
    };
    let produced = read_emitted_ledger(build_root);
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|d| {
            d.file_name()
                .is_some_and(|n| !emitted.contains(n.to_string_lossy().as_ref()))
                && is_generated_msg_crate(d)
        })
        .collect();
    candidates.sort();
    // The transition (#6516): a tree with no ledger yet. Its unneeded crates
    // may be an earlier configure's orphans or another generator's output, and
    // nothing here can tell which, so each is named once, on this run, and
    // kept. This run writes the ledger, and a later one is quiet: from then on
    // an orphan is only ever a crate a ledger names.
    let Some(produced) = produced else {
        return Ok(candidates
            .iter()
            .map(|dir| {
                let shown = dir.strip_prefix(ws_root).unwrap_or(dir).display();
                format!(
                    "sync: {shown} is not needed by any package here, and this tree has no \
                     record of which generated crates configure produced; left in place \
                     (remove it by hand if nothing else writes it)"
                )
            })
            .collect());
    };
    let orphans: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|d| {
            d.file_name()
                .is_some_and(|n| produced.contains(n.to_string_lossy().as_ref()))
        })
        .collect();
    let owned = closure_complete && build_root.starts_with(ws_root);
    let mut lines = Vec::new();
    for dir in orphans {
        let shown = dir
            .strip_prefix(ws_root)
            .unwrap_or(&dir)
            .display()
            .to_string();
        if owned {
            std::fs::remove_dir_all(&dir)
                .wrap_err_with(|| format!("sync: remove the orphan {}", dir.display()))?;
            lines.push(format!(
                "sync: removed {shown}: no package in this configure needs it any more"
            ));
        } else {
            lines.push(format!(
                "sync: {shown} is no longer needed by any package here; left in place \
                 (remove it by hand)"
            ));
        }
    }
    Ok(lines)
}

/// Is `dir` a generated MESSAGE crate (as opposed to a facade or selection
/// crate sync also writes under `generated/`)? The message generator, and
/// nothing else, states `[package.metadata.nros] ament_version`.
fn is_generated_msg_crate(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .is_some_and(|doc| {
            doc.get("package")
                .and_then(|p| p.get("metadata"))
                .and_then(|m| m.get("nros"))
                .and_then(|n| n.get("ament_version"))
                .is_some()
        })
}

/// One generated message crate whose record no longer matches its inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MovedGenerated {
    pub package: String,
    pub reason: String,
}

/// RFC-0104 D5 / issue 1780 — which of `<ws_root>/generated/*`'s message crates
/// were generated from ament inputs that have since moved.
///
/// The question only: [`refresh_generated`] acts on it. A crate whose package
/// this host no longer resolves cannot be checked or regenerated (sync does not
/// generate it either, and does not delete it), so it is reported in the second
/// list rather than refused — refusing would name `nros sync` as the fix for a
/// state sync cannot change.
fn moved_generated(
    ws_root: &Path,
    build_root: &Path,
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
) -> Result<(Vec<MovedGenerated>, Vec<String>)> {
    let lookup = ament_lookup(scan, search);
    let mut moved = Vec::new();
    let mut unresolved = Vec::new();
    let Ok(entries) = std::fs::read_dir(build_root) else {
        return Ok((moved, unresolved));
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if !is_generated_msg_crate(&dir) {
            continue;
        }
        let Some(share) = lookup(&name) else {
            unresolved.push(name);
            continue;
        };
        let current = rosidl_codegen::ament_stamp::Stamp::current(
            &name,
            &share,
            &generation_config_files(&share, ws_root),
            &lookup,
        )
        .wrap_err_with(|| {
            format!(
                "fingerprint the ament inputs of {} (for {})",
                name,
                ws_root.display()
            )
        })?;
        let f = current.freshness_against(&rosidl_codegen::ament_stamp::Stamp::path_in(&dir));
        if !f.is_fresh() {
            moved.push(MovedGenerated {
                reason: current.moved_reason(&f),
                package: name,
            });
        }
    }
    Ok((moved, unresolved))
}

/// `<ws_root>/generated` as [`moved_generated`] reads it: the scan it needs,
/// and its answer. `None` for a root with no `generated/`, or one sync cannot
/// scan — nothing sync generated, so nothing to check.
struct GeneratedScan {
    ws_root: PathBuf,
    scan: Vec<WsPkg>,
    build_root: PathBuf,
    moved: Vec<MovedGenerated>,
    unresolved: Vec<String>,
}

fn scan_generated(
    ws_root: &Path,
    base_paths: &[PathBuf],
    search: Option<&std::ffi::OsStr>,
) -> Result<Option<GeneratedScan>> {
    if !ws_root.join("generated").is_dir() {
        return Ok(None);
    }
    let Ok((ws_root, scan, build_root)) =
        scan_for_query_in(Some(ws_root), base_paths, Path::new("generated"))
    else {
        return Ok(None);
    };
    let (moved, unresolved) = moved_generated(&ws_root, &build_root, &scan, search)?;
    Ok(Some(GeneratedScan {
        ws_root,
        scan,
        build_root,
        moved,
        unresolved,
    }))
}

/// RFC-0120 D7 (phase-530 W1, Ruling R17) — the configure stamp's half of
/// issue 1780: the generated message crates under `<ws_root>/generated` whose
/// recorded ament inputs moved. The SAME comparison [`refresh_generated`]
/// acts on, so the two can never disagree about what moved.
pub(crate) fn ament_moved_packages(
    ws_root: &Path,
    base_paths: &[PathBuf],
    search: Option<&std::ffi::OsStr>,
) -> Result<Vec<MovedGenerated>> {
    Ok(scan_generated(ws_root, base_paths, search)?
        .map(|g| g.moved)
        .unwrap_or_default())
}

/// RFC-0104 D5 / issue 1780 — `nros build`'s half of the record `nros sync`
/// writes: regenerate every generated message crate under `<ws_root>/generated`
/// whose ament inputs moved since it was generated, BEFORE anything compiles.
///
/// Before this, `nros build` after `apt install --only-upgrade 'ros-humble-*'`
/// compiled the old generated code into a byte-identical binary — an image
/// talking a wire layout its ROS peers no longer have — and only an explicit
/// `nros sync` noticed. Regeneration goes through the same per-package codegen
/// sync uses, then the same dependency walk, so a dependency the upgraded
/// `package.xml` newly names is generated too. A root with no `generated/` (or
/// that sync cannot scan) has nothing sync generated, and is left alone.
pub(crate) fn refresh_generated(
    ws_root: &Path,
    base_paths: &[PathBuf],
    search: Option<&std::ffi::OsStr>,
    dry_run: bool,
) -> Result<Vec<String>> {
    let Some(GeneratedScan {
        ws_root,
        scan,
        build_root,
        moved,
        unresolved,
    }) = scan_generated(ws_root, base_paths, search)?
    else {
        return Ok(Vec::new());
    };
    for name in &unresolved {
        eprintln!(
            // See RFC-0104 D5.
            "nros build: warning: generated/{name} was generated from an interface package \
             this host no longer resolves (workspace, AMENT_PREFIX_PATH, bundled) — it cannot \
             be checked against its inputs. Delete it if nothing uses it."
        );
    }
    if moved.is_empty() {
        return Ok(Vec::new());
    }
    for m in &moved {
        eprintln!("nros build: {}", m.reason);
    }
    let names: Vec<String> = moved.iter().map(|m| m.package.clone()).collect();
    if dry_run {
        eprintln!(
            "nros build: --dry-run: would regenerate {} before building",
            names.join(", ")
        );
        return Ok(names);
    }
    // The edition the tree was generated FOR (issue 1305): a leaf's images may
    // differ in edition, and regenerating a moved crate must not switch it.
    let edition = match generated_edition(&build_root) {
        Some(e) => e,
        None => resolve_sync_edition(None, &ws_root, &[], None)?,
    };
    // Everything already on disk counts as emitted, so the dependency walk
    // below generates only what is MISSING (a dependency an upgraded
    // `package.xml` newly names), never a second copy of a fresh crate.
    let mut emitted: HashSet<String> = std::fs::read_dir(&build_root)
        .map(|it| {
            it.flatten()
                .filter(|e| is_generated_msg_crate(&e.path()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    for name in &names {
        let deps = if let Some(pkg) = scan.iter().find(|p| p.is_msg_pkg && &p.name == name) {
            codegen_workspace_pkg(
                pkg,
                &scan,
                search,
                CodegenDest {
                    build_root: &build_root,
                    ws_root: &ws_root,
                },
                edition,
                false,
            )?;
            pkg.deps.clone()
        } else {
            let Some(amented) = interface_index(search).and_then(|i| i.find_package(name)) else {
                eyre::bail!(
                    // See RFC-0104 D5.
                    "nros build: {name} moved and then could not be resolved to regenerate it; \
                     run `nros configure` in {}.",
                    ws_root.display()
                );
            };
            codegen_ament_pkg(
                amented,
                &scan,
                search,
                CodegenDest {
                    build_root: &build_root,
                    ws_root: &ws_root,
                },
                edition,
                false,
            )?;
            std::fs::read_to_string(amented.share_dir.join("package.xml"))
                .map(|b| extract_pkg_deps(&b))
                .unwrap_or_default()
        };
        codegen_ament_deps_for(
            &deps,
            &scan,
            search,
            CodegenDest {
                build_root: &build_root,
                ws_root: &ws_root,
            },
            edition,
            &mut emitted,
            false,
        )?;
    }
    eprintln!(
        // See RFC-0104 D5.
        "nros build: regenerated {} — `nros configure` is not needed for this",
        names.join(", ")
    );
    Ok(names)
}

// Resolve AMENT-side deps (the per-pkg.xml `<depend>` tags not in workspace)
// and codegen each via Package::from_share_dir over its AMENT share path.
fn codegen_ament_deps_for(
    deps: &[String],
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
    dest: CodegenDest<'_>,
    edition: RosEdition,
    emitted: &mut HashSet<String>,
    verbose: bool,
) -> Result<()> {
    // Pre-load the interface index once per invocation: the ament index
    // (when a ROS 2 env is sourced) merged over the bundled share dirs at
    // packages/cli/interfaces/ — so a host WITHOUT ROS 2 still resolves
    // std_msgs/builtin_interfaces instead of letting cargo fall through to
    // crates.io's yanked ROS crates (#204 probe finding).
    let Some(idx) = interface_index(search) else {
        return Ok(());
    };

    let in_workspace: HashSet<&str> = scan.iter().map(|p| p.name.as_str()).collect();
    let mut to_resolve: Vec<String> = deps
        .iter()
        .filter(|d| !in_workspace.contains(d.as_str()))
        .cloned()
        .collect();

    while let Some(dep) = to_resolve.pop() {
        if emitted.contains(&dep) {
            continue;
        }
        let Some(amented) = idx.packages().get(&dep).cloned() else {
            // AMENT doesn't know — silently skip (smart-stub semantics).
            continue;
        };
        codegen_ament_pkg(&amented, scan, search, dest, edition, verbose)?;
        emitted.insert(amented.name.clone());
        // Queue this pkg's own deps (parse its package.xml).
        let pxml = amented.share_dir.join("package.xml");
        if pxml.is_file() {
            let body = std::fs::read_to_string(&pxml).unwrap_or_default();
            for d in extract_pkg_deps(&body) {
                if !in_workspace.contains(d.as_str()) && !emitted.contains(&d) {
                    to_resolve.push(d);
                }
            }
        }
    }
    Ok(())
}

// --- Scan ----------------------------------------------------------------------

/// Does `dir` hold a package at any depth, as [`scan_workspace`] walks it? A
/// workspace whose `src/` groups every package one level down
/// (`src/<group>/<pkg>`) is a colcon workspace too.
fn has_pkg_subdir(dir: &Path) -> bool {
    provider_scan::scan_workspace_packages(dir).is_ok_and(|(found, _)| !found.is_empty())
}

fn scan_one_pkg_dir(pkg_dir: &Path, out: &mut Vec<WsPkg>) -> Result<()> {
    scan_one_pkg_dir_inner(pkg_dir, out, true)
}

fn scan_one_pkg_dir_inner(
    pkg_dir: &Path,
    out: &mut Vec<WsPkg>,
    is_patch_consumer: bool,
) -> Result<()> {
    let manifest = pkg_dir.join("package.xml");
    let body = std::fs::read_to_string(&manifest)?;
    let Some(name) = extract_pkg_name(&body) else {
        bail!(
            "sync: single-pkg mode: package.xml at {} has no <name>",
            manifest.display()
        );
    };
    let is_msg_pkg = crate::interface_package::is_interface_package(pkg_dir, &body);
    let is_rust_pkg = pkg_dir.join("Cargo.toml").is_file();
    let deps = extract_pkg_deps(&body);
    // Phase 212.M-F.21 — when single-pkg mode lands on an Entry pkg
    // (or any Rust consumer that path-deps on a sibling Component pkg),
    // walk those path-deps + add the targets as siblings in `out` so
    // `augment_rust_consumer_deps_via_path_deps` can union their msg
    // `<*depend>` rows. Without this, single-pkg mode's `scan` only
    // contains the Entry pkg itself + the transitive walk has no msg
    // pkgs to discover. Imports are flagged `is_patch_consumer=false` —
    // cargo only respects `[patch.crates-io]` from the pkg it invokes,
    // so writing patches into a path-dep target is dead weight (and the
    // wrong-direction relative paths corrupt the target's manifest).
    if is_rust_pkg && let Ok(cargo_body) = std::fs::read_to_string(pkg_dir.join("Cargo.toml")) {
        for path in extract_cargo_path_deps(&cargo_body) {
            let target = pkg_dir.join(&path);
            if target.join("package.xml").is_file()
                && std::fs::canonicalize(&target).ok() != std::fs::canonicalize(pkg_dir).ok()
            {
                scan_one_pkg_dir_inner(&target, out, false)?;
            }
        }
    }
    out.push(WsPkg {
        name,
        dir: pkg_dir.to_path_buf(),
        manifest,
        is_msg_pkg,
        is_rust_pkg,
        deps,
        is_patch_consumer,
    });
    Ok(())
}

/// Every package of a colcon-layout workspace: under each of `sources` (from
/// [`package_roots`]: `src/` and each `nros.toml` `[workspace] package_paths`
/// entry, or exactly the `--base-paths` roots), at any depth.
///
/// The walk is the provider scan's ([`provider_scan::scan_workspace_packages`]),
/// colcon's rule: recurse, stop at a `package.xml`, prune build output and any
/// directory carrying an ignore marker. So `src/<group>/<pkg>`, the layout
/// Autoware groups its packages in, is found as `nros build` finds it.
///
/// The same package NAME in two directories is refused, naming both: the scan
/// feeds one generated tree and one launch resolution per name, and keeping
/// whichever was met first would be a silent choice.
fn scan_workspace(
    ws_root: &Path,
    sources: &provider_scan::SearchPath,
    out: &mut Vec<WsPkg>,
) -> Result<()> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for r in &sources.roots {
        match r.origin {
            // The workspace's own packages live under `src/` in this layout
            // ([`package_roots`] has already read the workspace as `src/`).
            provider_scan::RootOrigin::Workspace => roots.push(r.path.clone()),
            provider_scan::RootOrigin::PackagePaths | provider_scan::RootOrigin::BasePaths
                if r.exists =>
            {
                roots.push(r.path.clone());
            }
            provider_scan::RootOrigin::PackagePaths => eprintln!(
                "warning: package_paths entry {} in {} is not a directory, so nothing was found \
                 there",
                r.path.display(),
                ws_root.join("nros.toml").display()
            ),
            // The nano-ros tree and NROS_PACKAGE_PATH hold providers, not this
            // workspace's packages.
            _ => {}
        }
    }
    let mut by_dir: BTreeSet<PathBuf> = BTreeSet::new();
    let mut by_name: std::collections::BTreeMap<String, PathBuf> =
        std::collections::BTreeMap::new();
    for root in roots {
        let (found, _) = provider_scan::scan_workspace_packages(&root)
            .wrap_err_with(|| format!("scanning {}", root.display()))?;
        for p in found {
            let key = std::fs::canonicalize(&p.dir).unwrap_or_else(|_| p.dir.clone());
            if !by_dir.insert(key) {
                // Overlapping roots (`src` and `src/vendor`) reach it twice.
                continue;
            }
            if let Some(first) = by_name.get(&p.name) {
                bail!(
                    "two packages are named `{}`: {} and {}. Rename one, or put an empty \
                     COLCON_IGNORE in the one this workspace should not build",
                    p.name,
                    first.display(),
                    p.dir.display()
                );
            }
            by_name.insert(p.name.clone(), p.dir.clone());
            if let Some(pkg) = ws_pkg_at(&p.dir)? {
                out.push(pkg);
            }
        }
    }
    Ok(())
}

/// The [`WsPkg`] for the package at `dir`, or `None` when its `package.xml`
/// names no package.
fn ws_pkg_at(dir: &Path) -> Result<Option<WsPkg>> {
    let manifest = dir.join("package.xml");
    let body = std::fs::read_to_string(&manifest)?;
    let Some(name) = extract_pkg_name(&body) else {
        return Ok(None);
    };
    Ok(Some(WsPkg {
        name,
        dir: dir.to_path_buf(),
        is_msg_pkg: crate::interface_package::is_interface_package(dir, &body),
        is_rust_pkg: dir.join("Cargo.toml").is_file(),
        deps: extract_pkg_deps(&body),
        manifest,
        is_patch_consumer: true,
    }))
}

fn extract_pkg_name(body: &str) -> Option<String> {
    let start = body.find("<name>")? + "<name>".len();
    let end = body[start..].find("</name>")? + start;
    Some(body[start..end].trim().to_string())
}

/// Phase 212.M-F.21 — walk each Rust consumer's `Cargo.toml [dependencies]`
/// + sibling `[dev-dependencies]` / `[build-dependencies]` tables for
///   `path = "..."` entries that resolve (by directory) to another `WsPkg`
///   in `scan`. For each such hit, union the target pkg's `deps` into the
///   consumer's `deps`. Idempotent — re-running deduplicates.
///
/// Concretely unblocks the Entry-pkg → Component-pkg path: the Entry
/// pkg's `package.xml` typically has no `<depend>` rows but its
/// `Cargo.toml` carries `freertos_rs_talker = { path = "../talker" }`.
/// The Component pkg's `package.xml` lists `<depend>std_msgs</depend>`
/// etc. — those msg deps need to land in the Entry pkg's patch table
/// (the patch authority cargo invokes).
fn augment_rust_consumer_deps_via_path_deps(scan: &mut [WsPkg]) -> Result<()> {
    // Index by canonical directory so we can resolve path-dep targets.
    let dir_to_pkg: std::collections::HashMap<PathBuf, usize> = scan
        .iter()
        .enumerate()
        .filter_map(|(i, p)| std::fs::canonicalize(&p.dir).ok().map(|d| (d, i)))
        .collect();

    // Snapshot pre-augmentation deps so transitivity is single-hop per pass.
    // (Multi-hop chains converge after a small fixed number of passes; we
    // keep it deterministic + bounded.)
    for _ in 0..4 {
        let snapshot: Vec<Vec<String>> = scan.iter().map(|p| p.deps.clone()).collect();
        let mut changed = false;
        for (i, pkg) in scan.iter_mut().enumerate() {
            if !pkg.is_rust_pkg {
                continue;
            }
            let cargo_toml = pkg.dir.join("Cargo.toml");
            let Ok(body) = std::fs::read_to_string(&cargo_toml) else {
                continue;
            };
            for path in extract_cargo_path_deps(&body) {
                let target = pkg.dir.join(&path);
                let Ok(canon) = std::fs::canonicalize(&target) else {
                    continue;
                };
                let Some(&j) = dir_to_pkg.get(&canon) else {
                    continue;
                };
                if i == j {
                    continue;
                }
                let target_deps = &snapshot[j];
                for d in target_deps {
                    if !pkg.deps.contains(d) {
                        pkg.deps.push(d.clone());
                        changed = true;
                    }
                }
            }
            pkg.deps.sort();
            pkg.deps.dedup();
        }
        if !changed {
            break;
        }
    }
    Ok(())
}

/// Extract `path = "<rel>"` values from `[dependencies]` /
/// `[dev-dependencies]` / `[build-dependencies]` tables. Loose TOML
/// scanner — handles single-line `pkg = { path = "..." }` form which
/// is the convention across nano-ros fixtures. Multi-line tables are
/// rare in fixture Cargo.tomls and skipped silently.
fn extract_cargo_path_deps(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_deps = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_deps = matches!(
                trimmed,
                "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]"
            );
            continue;
        }
        if !in_deps {
            continue;
        }
        // Match `<name> = { path = "<rel>", ... }` form.
        let Some(eq) = trimmed.find('=') else {
            continue;
        };
        let rhs = trimmed[eq + 1..].trim_start();
        if !rhs.starts_with('{') {
            continue;
        }
        if let Some(p) = rhs.find("path") {
            let after = &rhs[p + 4..];
            let after = after.trim_start().trim_start_matches('=').trim_start();
            if let Some(rest) = after.strip_prefix('"')
                && let Some(end) = rest.find('"')
            {
                out.push(rest[..end].to_string());
            }
        }
    }
    out
}

/// Phase 212.M-F.21 — walk up from `ws_root` looking for a nano-ros
/// source tree (marker: `packages/core/nros-core/Cargo.toml`). Used as
/// a fallback when `--nano-ros-path` is not given. In-tree fixtures +
/// examples sit several levels below the nano-ros root, so they need no
/// flag — patches still flow.
///
/// phase-447 A2 — the walk was written out here and identically in
/// `nros_launcher::checkout`, against the same marker file. One spelling now:
/// this is rung 3 of `orchestration::nano_ros_root`, and the marker it looks
/// for has a single definition (`MONOREPO_MARKER`).
pub(crate) fn autodetect_nano_ros_path(ws_root: &Path) -> Option<PathBuf> {
    nros_launcher::checkout::find_monorepo_root(ws_root)
}

fn extract_pkg_deps(body: &str) -> Vec<String> {
    extract_pkg_deps_tagged(
        body,
        &[
            "<depend>",
            "<build_depend>",
            "<exec_depend>",
            "<run_depend>",
            "<build_export_depend>",
        ],
    )
}

/// [`extract_pkg_deps`] over a chosen set of `<*depend>` tags.
fn extract_pkg_deps_tagged(body: &str, tags: &[&str]) -> Vec<String> {
    let mut deps = Vec::new();
    for tag in tags {
        let close = tag.replace("<", "</");
        let mut cursor = 0;
        while let Some(rel) = body[cursor..].find(tag) {
            let start = cursor + rel + tag.len();
            let Some(rel_close) = body[start..].find(close.as_str()) else {
                break;
            };
            let end = start + rel_close;
            let name = body[start..end].trim().to_string();
            if !name.is_empty() && !cargo_nano_ros::is_ros_meta_pkg(&name) {
                deps.push(name);
            }
            cursor = end;
        }
    }
    deps.sort();
    deps.dedup();
    deps
}

/// phase-517 W8 (RFC-0098 amendment 2026-10-25, accepted 2026-10-26) — does
/// `name` resolve to a MESSAGE package, i.e. one sync generates a crate for?
/// The same three sources generation reads, in its order: a workspace
/// interface package, a crate already generated under `build_root`, then the
/// interface index (ament env merged over the bundled set).
fn resolves_to_message_package(
    name: &str,
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
    build_root: &Path,
) -> bool {
    scan.iter().any(|p| p.is_msg_pkg && p.name == name)
        || is_generated_msg_crate(&build_root.join(name))
        || interface_index(search).is_some_and(|i| i.find_package(name).is_some())
}

/// Ruling R44 — does a sync of `project` generate messages that need an ament
/// install: a workspace interface package, or a `<depend>` sync's own
/// predicate ([`resolves_to_message_package`]) resolves to one? A project with
/// no message dependency configures with none, on any host.
///
/// Issue 2850 -- a dependency the bundled core interfaces satisfy
/// (`std_msgs`, `builtin_interfaces`, ...; a closed set, every dependency of
/// one is another) is generated from those, never from ament, so it needs
/// none: a cross build on a host with no ROS 2 configures.
///
/// The packages are the ones sync would scan: under `--base-paths` when the
/// caller names them (issue 3121), so the decision and C1 agree.
pub(crate) fn needs_ament_for_messages(
    project: &Path,
    base_paths: &[PathBuf],
    search: Option<&std::ffi::OsStr>,
) -> bool {
    let Ok((_, scan, build_root)) =
        scan_for_query_in(Some(project), base_paths, Path::new("generated"))
    else {
        // No package layout sync can scan: nothing for it to generate.
        return false;
    };
    let in_workspace: HashSet<&str> = scan.iter().map(|p| p.name.as_str()).collect();
    let bundled = cargo_nano_ros::bundled_interface_packages();
    scan.iter().any(|p| p.is_msg_pkg)
        || scan.iter().flat_map(|p| p.deps.iter()).any(|d| {
            !in_workspace.contains(d.as_str())
                && !bundled.contains(d.as_str())
                && resolves_to_message_package(d, &scan, search, &build_root)
        })
}

/// Does `src` hold a C or C++ translation unit (by the ONE extension table,
/// [`nros_lang::Language::of_source`])? Unknown extensions decide nothing.
fn compiles_c_family_sources(src: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(src) else {
        return false;
    };
    entries.flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            return compiles_c_family_sources(&path);
        }
        matches!(
            nros_lang::Language::of_source(&path.to_string_lossy()),
            Ok(nros_lang::SourceVerdict::Decides(
                nros_lang::Language::C | nros_lang::Language::Cpp
            ))
        )
    })
}

/// phase-517 W8 — write the `# nros-managed` message rows of every Rust package
/// in `scan` ([`crate::cmd::managed_deps`]): one per `<depend>` /
/// `<build_depend>` / `<exec_depend>` that resolves to a message package, as a
/// path relative from the package to `build_root/<pkg>`. Includes the packages
/// a single-package scan imported through path dependencies (a Zephyr leaf's
/// `node/`), since those are compiled against the same tree. Returns the
/// manifests whose bytes changed (would change, under `dry_run`).
fn write_managed_msg_deps(
    scan: &[WsPkg],
    search: Option<&std::ffi::OsStr>,
    build_root: &Path,
    dry_run: bool,
) -> Result<Vec<PathBuf>> {
    let build_root = std::fs::canonicalize(build_root).unwrap_or_else(|_| build_root.to_path_buf());
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut changed = Vec::new();
    for p in scan.iter().filter(|p| p.is_rust_pkg) {
        let Ok(dir) = std::fs::canonicalize(&p.dir) else {
            continue;
        };
        // A generated crate is the OUTPUT of this tree, never a consumer of it.
        if dir.starts_with(&build_root) || !seen.insert(dir.clone()) {
            continue;
        }
        // A C/C++ application with a Rust link root (the bare-metal C leaves,
        // issue 1512) reaches its messages through C bindings `nros generate c`
        // writes from the same `<depend>`s — a Rust message crate there is a
        // second, unused copy of every type.
        // source-root: package-src
        if compiles_c_family_sources(&dir.join("src")) {
            continue;
        }
        let body = std::fs::read_to_string(&p.manifest)
            .wrap_err_with(|| format!("sync: read {}", p.manifest.display()))?;
        let declared: std::collections::BTreeSet<String> =
            extract_pkg_deps_tagged(&body, &crate::cmd::managed_deps::MANAGED_DEPEND_TAGS)
                .into_iter()
                .filter(|d| d != &p.name)
                .collect();
        let desired: std::collections::BTreeMap<String, String> = declared
            .iter()
            .filter(|d| resolves_to_message_package(d, scan, search, &build_root))
            .map(|d| {
                let target = build_root.join(d);
                let rel = pathdiff::diff_paths(&target, &dir).unwrap_or(target);
                let rel = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                (d.clone(), rel)
            })
            .collect();
        let manifest = dir.join("Cargo.toml");
        if crate::cmd::managed_deps::write(&manifest, &declared, &desired, dry_run)? {
            changed.push(manifest);
        }
    }
    Ok(changed)
}

/// The interface packages of `scan` a configure generates, and the names of
/// the ones it leaves out.
///
/// The roots are the packages that carry code: every package that is not an
/// interface package, and an interface package that also has a `Cargo.toml`
/// or a `src/` directory (a node that defines its own messages). The set is
/// every interface package of `scan` a root reaches through `<*depend>` tags,
/// transitively, so a message package's own message dependencies come along.
/// Dependencies outside `scan` (ament, bundled) are not workspace packages
/// and are handled as before.
///
/// With no root at all (a workspace of message packages only) every interface
/// package is generated, as it always was: nothing here says which ones an
/// image will use, so dropping any would be a guess.
fn codegen_set(scan: &[WsPkg]) -> (Vec<&WsPkg>, Vec<String>) {
    let carries_code = |p: &WsPkg| {
        // source-root: package-src -- the package's own sources, not a root.
        !p.is_msg_pkg || p.dir.join("Cargo.toml").is_file() || p.dir.join("src").is_dir()
    };
    let all: Vec<&WsPkg> = scan.iter().filter(|p| p.is_msg_pkg).collect();
    let roots: Vec<&WsPkg> = scan.iter().filter(|p| carries_code(p)).collect();
    if roots.is_empty() {
        return (all, Vec::new());
    }
    let mut needed: HashSet<&str> = HashSet::new();
    let mut queue: Vec<&WsPkg> = roots;
    while let Some(p) = queue.pop() {
        if p.is_msg_pkg {
            needed.insert(p.name.as_str());
        }
        for d in &p.deps {
            if needed.contains(d.as_str()) {
                continue;
            }
            if let Some(m) = all.iter().find(|m| &m.name == d) {
                needed.insert(m.name.as_str());
                queue.push(m);
            }
        }
    }
    let (kept, left): (Vec<&WsPkg>, Vec<&WsPkg>) = all
        .into_iter()
        .partition(|p| needed.contains(p.name.as_str()));
    let mut left: Vec<String> = left.into_iter().map(|p| p.name.clone()).collect();
    left.sort();
    (kept, left)
}

/// Why each interface package [`codegen_set`] keeps is generated, by name:
/// the code package that reaches it and the `<*depend>` path, the first
/// found breadth-first from the code packages in name order (so the
/// shortest), or that nothing here carries code. What `configure --verbose`
/// prints (RFC-0152 D3).
// GitHub #6206.
fn codegen_chains(scan: &[WsPkg]) -> Vec<(String, String)> {
    let (kept, _) = codegen_set(scan);
    let kept: HashSet<&str> = kept.iter().map(|p| p.name.as_str()).collect();
    let carries_code = |p: &WsPkg| {
        // source-root: package-src -- the package's own sources, not a root.
        !p.is_msg_pkg || p.dir.join("Cargo.toml").is_file() || p.dir.join("src").is_dir()
    };
    let mut roots: Vec<&WsPkg> = scan.iter().filter(|p| carries_code(p)).collect();
    roots.sort_by(|a, b| a.name.cmp(&b.name));
    let by_name: HashMap<&str, &WsPkg> = scan.iter().map(|p| (p.name.as_str(), p)).collect();
    // name -> the path from a root to it, the root first.
    let mut path: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut queue: std::collections::VecDeque<Vec<String>> =
        roots.iter().map(|r| vec![r.name.clone()]).collect();
    while let Some(walk) = queue.pop_front() {
        let last = walk.last().expect("a walk starts at a root");
        let Some(p) = by_name.get(last.as_str()) else {
            continue;
        };
        if p.is_msg_pkg && kept.contains(p.name.as_str()) && !path.contains_key(&p.name) {
            path.insert(p.name.clone(), walk.clone());
        }
        let mut deps: Vec<&String> = p.deps.iter().collect();
        deps.sort();
        for d in deps {
            if kept.contains(d.as_str()) && !path.contains_key(d) && !walk.contains(d) {
                let mut next = walk.clone();
                next.push(d.clone());
                queue.push_back(next);
            }
        }
    }
    let mut out: Vec<(String, String)> = kept
        .iter()
        .map(|name| {
            let why = match path.get(*name) {
                Some(walk) if walk.len() == 1 => {
                    format!("{name} carries code of its own")
                }
                Some(walk) => format!("{} depends on it ({})", walk[0], walk.join(" -> ")),
                None => "no package here carries code, so every interface package is \
                         generated"
                    .to_string(),
            };
            (name.to_string(), why)
        })
        .collect();
    out.sort();
    out
}

/// The workspace interface packages a configure of the workspace at `ws`
/// generates ([`codegen_set`]), sorted. For a CMake project that builds some
/// of a workspace's packages (the metadata probe), so it builds the messages
/// the workspace's code uses and not the rest.
///
/// Rooted at every package that carries code, not only at the probed ones:
/// what reads the probe's output reads it for every package an image builds,
/// and an image's entry package can use a message package none of its nodes
/// does. Anything narrower than the configure's own set leaves such a reader
/// without a table the configure would have generated.
///
/// `None` when the workspace at `ws` cannot be scanned; the caller then builds
/// every interface package, as before.
pub(crate) fn workspace_codegen_set(ws: &Path) -> Option<Vec<String>> {
    let (_, scan, _) = scan_for_query(Some(ws), Path::new("generated")).ok()?;
    let (kept, _) = codegen_set(&scan);
    let mut names: Vec<String> = kept.into_iter().map(|p| p.name.clone()).collect();
    names.sort();
    Some(names)
}

fn topo_sort_msg_pkgs(pkgs: &[&WsPkg]) -> Result<Vec<String>> {
    let names: std::collections::HashSet<&str> = pkgs.iter().map(|p| p.name.as_str()).collect();
    let mut remaining: Vec<&&WsPkg> = pkgs.iter().collect();
    let mut emitted: Vec<String> = Vec::new();
    while !remaining.is_empty() {
        let pick_idx = remaining.iter().position(|p| {
            p.deps
                .iter()
                .filter(|d| names.contains(d.as_str()))
                .all(|d| emitted.contains(d))
        });
        match pick_idx {
            Some(idx) => emitted.push(remaining.remove(idx).name.clone()),
            None => {
                let names: Vec<&str> = remaining.iter().map(|p| p.name.as_str()).collect();
                bail!("sync: dependency cycle (or missing dep) among {names:?}");
            }
        }
    }
    Ok(emitted)
}

// --- Patch authority -----------------------------------------------------------

fn find_patch_authority(start: &Path, ws_root: &Path) -> Result<PathBuf> {
    Ok(patch_authority_walk(start, ws_root)?.0)
}

/// The cargo ROOT that resolves the package at `start`, and, when an enclosing
/// workspace EXCLUDES it, that workspace's manifest.
///
/// An enclosing `[workspace]` whose `exclude` names the package does not
/// resolve it: cargo treats the package as its own root, with its own lock.
/// Writing the `[patch.crates-io]` rows into the enclosing workspace's
/// `.cargo/config.toml` then applies them to a graph that never names those
/// crates, so every cargo command there records them as `[[patch.unused]]` in
/// that workspace's committed `Cargo.lock`. The excluded package is therefore
/// its own authority. The excluding manifest is returned too, so a configure
/// can clear rows an earlier configure left there.
// GitHub #5311.
fn patch_authority_walk(start: &Path, ws_root: &Path) -> Result<(PathBuf, Option<PathBuf>)> {
    let mut cur = start.to_path_buf();
    loop {
        let cargo = cur.join("Cargo.toml");
        if cargo.is_file() {
            let body = std::fs::read_to_string(&cargo)?;
            if has_workspace_table(&body) {
                if cur != start && workspace_excludes(&body, &cur, start) {
                    return Ok((start.join("Cargo.toml"), Some(cargo)));
                }
                return Ok((cargo, None));
            }
        }
        // RFC-0098 D9 (phase-445 W5) — a colcon-layout workspace has NO root
        // manifest any more, and its authority stays the workspace DIRECTORY:
        // `<ws>/.cargo/config.toml`, gitignored, exactly where the generated
        // root used to put it. Falling back to each package instead scattered
        // one config per node and left everything that runs cargo from inside
        // the workspace — the metadata probe under `build/`, a west app's
        // `rust_cargo_application()` — without the `[patch.crates-io]` rows its
        // registry-named deps need (`no matching package named nros`, measured
        // on `examples/templates/multi-node-workspace`). `nros build` itself
        // does not rely on this: each image's `nros-cargo.toml` carries its own
        // rows. W6 retires the writer.
        if cur == *ws_root {
            return Ok((ws_root.join("Cargo.toml"), None));
        }
        match cur.parent() {
            Some(p) => cur = p.to_path_buf(),
            None => return Ok((start.join("Cargo.toml"), None)),
        }
    }
}

/// Whether the `[workspace]` in `body` (the manifest in `root`) lists the
/// package at `pkg` under `exclude`. Cargo matches an exclude entry as a path
/// prefix relative to the workspace root, so a package inside an excluded
/// directory is excluded too.
fn workspace_excludes(body: &str, root: &Path, pkg: &Path) -> bool {
    let Ok(doc) = body.parse::<toml::Table>() else {
        return false;
    };
    let Some(excludes) = doc
        .get("workspace")
        .and_then(|w| w.get("exclude"))
        .and_then(|e| e.as_array())
    else {
        return false;
    };
    let pkg = lexically_join(Path::new("/"), pkg);
    excludes.iter().filter_map(|e| e.as_str()).any(|e| {
        let ex = lexically_join(Path::new("/"), &root.join(e.trim_end_matches('/')));
        pkg.starts_with(&ex)
    })
}

fn has_workspace_table(body: &str) -> bool {
    body.lines().any(|l| {
        let t = l.trim();
        t == "[workspace]" || t.starts_with("[workspace]")
    })
}

// --- Patch block writer --------------------------------------------------------

const BEGIN: &str = "# === BEGIN nros-managed [patch.crates-io] ===";
const END: &str = "# === END nros-managed [patch.crates-io] ===";

/// Phase 287 W9 (option E) — the crates whose `[patch.crates-io]` entries move
/// to the sync-generated CENTRAL `<checkout>/nros-patch.toml` (reached from each
/// leaf via one `include = [...]` line) instead of being emitted per-leaf.
///
/// Membership rule: a crate may live centrally only if it is registry-named in
/// EVERY Rust consumer's dependency graph — cargo warns "patch … was not used in
/// the crate graph" for a patch entry whose crate the graph never resolves
/// registry-style, and the central file is shared by all leaves. That limits the
/// set to the universal trio: `nros` (named by every consumer Cargo.toml) and
/// `nros-core`/`nros-serdes` (the hardcoded base of the managed set, named by
/// every generated msg crate). RMW crates are NOT universal (verified 2026-07-14:
/// a freertos entry's slim graph lacks `nros-rmw-cyclonedds-sys`/`-xrce-cffi`
/// and warns); board/driver/PAC crates even less so. Those stay per-leaf.
const CENTRAL_PATCH_CRATES: &[&str] = &["nros", "nros-core", "nros-serdes"];

/// File name of the central patch file at the nano-ros checkout root.
const CENTRAL_PATCH_FILE: &str = "nros-patch.toml";

/// Phase 287 W9 (option E) — write `<nano_ros_path>/nros-patch.toml`: the
/// central `[patch.crates-io]` for [`CENTRAL_PATCH_CRATES`], ABSOLUTE paths so
/// one generated file serves every leaf regardless of depth. Idempotent
/// (skip-write when content is unchanged, so repeated syncs don't churn the
/// mtime); atomic temp + rename otherwise.
/// #272 — the minor version of cargo that stabilized the `include` config key.
/// Before this, `include` is `-Z config-include` (nightly-only) and stable cargo
/// silently ignores it — dropping the central `[patch.crates-io]` and failing the
/// build with `no matching package named 'nros'`.
const CONFIG_INCLUDE_STABLE_MINOR: u64 = 93;

/// Parse the minor version out of `cargo --version` output
/// (`"cargo 1.96.0 (abc 2026-..)"` → `Some(96)`). `None` when the shape is
/// unrecognised (a custom/edge build) — the caller then stays quiet rather than
/// warn on a version it cannot read.
fn parse_cargo_minor(version_line: &str) -> Option<u64> {
    let ver = version_line.split_whitespace().nth(1)?; // "1.96.0"
    let mut parts = ver.split('.');
    let _major = parts.next()?;
    parts.next()?.parse::<u64>().ok()
}

/// Warn once if the workspace's effective cargo predates the `include` config-key
/// stabilization (1.93), so an external consumer on an old pinned toolchain gets
/// a clear diagnostic instead of a silent patch drop (#272). Best-effort: any
/// failure to run/parse `cargo --version` stays silent (never blocks sync).
/// Does the `cargo --version` warning apply to this workspace? — phase-367 W2.
///
/// Extracted so both arms are testable: a predicate embedded in a
/// side-effect-only function can only be verified by watching for a warning
/// that may legitimately not appear, which is no verification at all.
///
/// `false` for a workspace inside the nano-ros checkout, `true` outside it.
fn cargo_version_warning_applies(ws_root: &Path) -> bool {
    crate::abi_guard::find_monorepo_root(ws_root).is_none()
}

fn warn_if_cargo_predates_config_include(ws_root: &Path) {
    // phase-367 W2 — this warning is for an EXTERNAL consumer on an old pinned
    // toolchain (#272), and it is the single most expensive thing a warm
    // `nros sync` does.
    //
    // Measured on `examples/workspaces/mixed`: 0.160 s with the probe,
    // 0.093 s with it failing fast — **42 % of the run, to decide whether to
    // print a warning**. The cost was not `cargo --version` itself but the
    // `--locked` PATH shim it went through (retired, phase-485 W4), which fanned
    // out into `env` -> `bash` -> `dirname` -> `grep` -> the real cargo ->
    // `rustc -vV`; `strace -c` misattributed it to the children.
    //
    // An IN-REPO workspace cannot be the case the warning is for: the toolchain
    // is pinned by the checkout, and the build that follows uses the same
    // shim-wrapped cargo this repo ships. `find_monorepo_root` walks up for
    // `packages/core/nros-core/Cargo.toml`, so `Some` means "inside the
    // nano-ros tree" — exactly the population #272 excluded.
    //
    // A build runs ~101 syncs (issue 0649's census), so this is ~6.8 s per
    // fixture build spent deciding not to print anything.
    if !cargo_version_warning_applies(ws_root) {
        return;
    }
    // Run in the workspace root so a `rust-toolchain.toml` there selects the
    // SAME cargo the build will use, not whatever invoked `nros`.
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let Ok(out) = std::process::Command::new(cargo)
        .arg("--version")
        .current_dir(ws_root)
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let Some(minor) = parse_cargo_minor(&line) else {
        return;
    };
    if minor < CONFIG_INCLUDE_STABLE_MINOR {
        eprintln!(
            "warning: this workspace's cargo ({}) predates the `include` config-key \
             stabilization (cargo 1.{CONFIG_INCLUDE_STABLE_MINOR}). nros configure writes the \
             nros/nros-core/nros-serdes [patch.crates-io] rows into a central file reached \
             via `include = [\"…/nros-patch.toml\"]`, which stable cargo < 1.{CONFIG_INCLUDE_STABLE_MINOR} \
             SILENTLY IGNORES — the build will then fail `no matching package named 'nros'`. \
             Upgrade to cargo >= 1.{CONFIG_INCLUDE_STABLE_MINOR}, or add those three `path = ` rows \
             to `[patch.crates-io]` by hand.",
            line.trim(),
        );
    }
}

#[derive(Debug, ClapArgs)]
pub struct CentralPatchArgs {
    /// nano-ros checkout to write into. Defaults to the checkout containing the
    /// current directory, then the checkout this `nros` was built in.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// A cargo package the caller builds as members of its OWN generated root
    /// (the CMake runtime umbrella). Repeatable. With `--out`, the table also
    /// carries a row for every nano-ros crate these manifests name by version.
    // #6231.
    #[arg(long = "member", requires = "out")]
    pub members: Vec<PathBuf>,

    /// Write the central table plus the members' rows here instead of
    /// printing only the central file's path. The central file is still
    /// written.
    #[arg(long)]
    pub out: Option<PathBuf>,
}

/// issue 1038 — write the central patch file, with no workspace and no codegen.
fn run_central_patch(args: CentralPatchArgs) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let root = central_patch_root(
        args.nano_ros_path,
        &cwd,
        nros_launcher::checkout::own_checkout(),
    )?;
    let dst = write_central_patch_file(&root)?;
    if let Some(out) = args.out {
        let body = umbrella_patch_body(&root, &args.members)?;
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::atomic_file::atomic_write(&out, &body)?;
        println!("{}", out.display());
    } else {
        println!("{}", dst.display());
    }
    Ok(())
}

/// #6231 -- the `[patch.crates-io]` table for a generated cargo root whose
/// members are the caller's own packages: the CMake runtime umbrella
/// (`nros_ws_runtime`) and the census image's copy of it.
///
/// Such a root is built in a directory no leaf `.cargo/config.toml` covers, so
/// the central table was all it had. That table is the universal trio
/// ([`CENTRAL_PATCH_CRATES`]) by design: it is shared by every leaf, and a row a
/// graph never uses draws cargo's "patch was not used" warning. A member that
/// names any OTHER nano-ros crate by version (`nros-log = "*"`, `nros-node`,
/// a `nros-board-*`) then resolved it from crates.io. This table is the trio
/// plus a row for every managed crate the members name registry-style, found
/// by the same reader the leaf writer uses
/// ([`extract_consumer_registry_nros_deps`]), and followed through the
/// members' own path dependencies outside the nano-ros tree, since cargo needs
/// a patch for a registry name anywhere in the graph. Absolute paths, like the
/// central file: the root lives in a build directory.
pub(crate) fn umbrella_patch_body(nano_ros_path: &Path, members: &[PathBuf]) -> Result<String> {
    let nrp = nano_ros_path
        .canonicalize()
        .unwrap_or_else(|_| nano_ros_path.to_path_buf());
    let mut body = central_patch_body(&nrp);
    let mut wanted: Vec<String> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<PathBuf> = members.to_vec();
    while let Some(dir) = stack.pop() {
        let dir = dir.canonicalize().unwrap_or(dir);
        if dir.starts_with(&nrp) || !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(manifest) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        for name in extract_consumer_registry_nros_deps(&manifest) {
            if !CENTRAL_PATCH_CRATES.contains(&name.as_str()) && !wanted.contains(&name) {
                wanted.push(name);
            }
        }
        stack.extend(cargo_path_dependency_dirs(&manifest, &dir));
    }
    wanted.sort();
    for name in &wanted {
        let Some(sub) = nros_crate_subpath(name) else {
            continue;
        };
        let crate_root = nrp.join(&sub);
        if crate_root.join("Cargo.toml").is_file() {
            body.push_str(&format!(
                "{name} = {{ path = \"{}\" }}\n",
                crate_root.display()
            ));
        }
    }
    Ok(body)
}

/// The directories a manifest reaches by `path =` dependency, resolved against
/// the manifest's own directory (#6231).
fn cargo_path_dependency_dirs(cargo_body: &str, dir: &Path) -> Vec<PathBuf> {
    let Ok(doc) = cargo_body.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for table in ["dependencies", "build-dependencies"] {
        let Some(t) = doc.get(table).and_then(|i| i.as_table_like()) else {
            continue;
        };
        for (_, item) in t.iter() {
            let path = item
                .as_table_like()
                .and_then(|tl| tl.get("path"))
                .and_then(|p| p.as_str());
            if let Some(p) = path {
                out.push(dir.join(p));
            }
        }
    }
    out
}

/// Which checkout `nros ws central-patch` may WRITE into — issue 1641.
///
/// This used to be `--nano-ros-path`, else `$NROS_REPO_DIR`, else the current
/// directory itself. A linked worktree inherits `$NROS_REPO_DIR` from the shell
/// that spawned it, so from inside a worktree the command wrote the PARENT
/// checkout's central patch file — a silent cross-tree WRITE, not a misread.
///
/// The ladder puts the checkout that CONTAINS the current directory first, by
/// the CLI's one marker walk, which stops at the innermost marker and so
/// separates a nested agent worktree from its parent (issue 1391). When the
/// current directory is in no checkout, the checkout this `nros` was BUILT in
/// answers (RFC-0103 D6, amended 2026-10-12 — the variable is gone).
///
/// Deliberately NOT `nano_ros_root::resolve`, which answers "where is an SDK
/// root a build READS": its own-root rung includes the installed toolchain's
/// `share/nano-ros`, and writing into that is worse than the bug this fixes —
/// so `own_checkout` is the in-tree half alone.
/// And no longer "the current directory itself" as a last resort: that wrote a
/// patch file into whatever directory the command happened to run in.
fn central_patch_root(
    explicit: Option<PathBuf>,
    cwd: &Path,
    own_checkout: Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p);
    }
    if let Some(here) = nros_launcher::checkout::find_monorepo_root(cwd) {
        return Ok(here);
    }
    own_checkout.ok_or_else(|| {
        eyre::eyre!(
            "`nros dev lock central-patch`: {} is not inside a nano-ros checkout and \
             this `nros` was not built in one. Pass --nano-ros-path <checkout>.",
            cwd.display()
        )
    })
}

pub(crate) fn write_central_patch_file(nano_ros_path: &Path) -> Result<PathBuf> {
    let nrp = nano_ros_path
        .canonicalize()
        .unwrap_or_else(|_| nano_ros_path.to_path_buf());
    let body = central_patch_body(&nrp);
    let dst = nrp.join(CENTRAL_PATCH_FILE);
    // issue 0562 — the shared helper is both halves (skip-if-identical +
    // atomic rename); this used to be a third private copy.
    crate::atomic_file::atomic_write(&dst, &body)?;
    Ok(dst)
}

/// The central file's text for the canonical checkout `nrp`: ONE rendering,
/// for the file and for [`umbrella_patch_body`] (#6231).
fn central_patch_body(nrp: &Path) -> String {
    let mut body = String::from(
        "# Generated by `nros configure` — do not edit, do not commit (gitignored).\n\
         # The central [patch.crates-io] every\n\
         # Rust leaf reaches via one `include = [...]` line in .cargo/config.toml.\n\
         # Absolute paths: re-run `nros configure` after moving the checkout, AND\n\
         # after any of the patched crates moves WITHIN it (a stale copy of this\n\
         # file fails cargo with \"failed to load source for dependency `nros`\").\n\
         [patch.crates-io]\n",
    );
    for name in CENTRAL_PATCH_CRATES {
        let sub = nros_crate_subpath(name).expect("central crates are in the lookup table");
        let crate_root = nrp.join(&sub);
        if !crate_root.join("Cargo.toml").is_file() {
            continue;
        }
        body.push_str(&format!(
            "{name} = {{ path = \"{}\" }}\n",
            crate_root.display()
        ));
    }
    body
}

/// phase-327 W5 (issue 0368 F4 / the issue-0363 shape, leaf-local) — the
/// generated-crate entries a rewrite would DROP even though some consumer
/// still declares the dependency.
///
/// A crate got into the managed block because a previous sync generated it;
/// for it to leave, either the workspace genuinely dropped the dep (fine —
/// `requested` no longer names it) or THIS run failed to resolve it (no ROS
/// env and not in the bundled interfaces). The second case used to write a
/// narrower table that fails NOWHERE at sync time: the dropped entry
/// resolves from crates.io (yanked, unrelated crates) at the next build.
/// Observed live in issue 0368: a ROS-less host's sync silently removed
/// `example_interfaces`/`action_msgs`/`unique_identifier_msgs` from a
/// TRACKED `.cargo/config.toml`.
///
/// Line-based on the writer's own `# nros-managed` decor, scoped to entries
/// whose path points into the generated tree — runtime crates have their own
/// dead-path guard in [`render_managed_entries`].
fn narrowed_generated_entries(
    existing_body: &str,
    new_names: &HashSet<&str>,
    requested: &HashSet<String>,
) -> Vec<String> {
    let mut narrowed = Vec::new();
    for line in existing_body.lines() {
        let Some(rest) = line.trim_end().strip_suffix("# nros-managed") else {
            continue;
        };
        let Some((name, spec)) = rest.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if !spec.contains("generated/") {
            continue;
        }
        if requested.contains(name) && !new_names.contains(name) {
            narrowed.push(name.to_string());
        }
    }
    narrowed.sort();
    narrowed.dedup();
    narrowed
}

/// Every `execution.tasks.<sched_task>[.<scope>].<dim>` leaf a model declares.
///
/// Issue 0380 — the committed SystemModel is the SSoT for scheduling dims the
/// resolver's inputs cannot express (`zephyr.deadline_us`,
/// `nuttx.budget_us`/`period_us`, `threadx.preempt_threshold`/`time_slice_us`,
/// per-platform `core` pins). `system.toml` deliberately does not carry them.
///
/// So a re-resolve cannot reproduce them, and two regeneration commits
/// (`07650d0a1`, `6071bd150`) deleted the models and re-resolved — stripping 17
/// dims. Nothing failed at sync time; it surfaced a tier later as ~17 realtime
/// e2e tests reporting the RFC-0052 fail-loud violation they exist to catch.
///
/// Comparing key SETS, not values: a value that legitimately changes is a
/// re-resolve doing its job, whereas a key that DISAPPEARS is content the
/// inputs could never have produced.
fn execution_sched_task_dims(yaml: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(doc) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) else {
        // Unparseable: report nothing rather than guess. The caller treats an
        // empty prior set as "nothing to lose", which is the safe direction —
        // a guard that fires on a file it cannot read is a guard people disable.
        return out;
    };
    // `execution.tasks` since model schema 5 (rlm v0.3.11); a model committed
    // before it spells the table `execution.tiers`.
    let Some(sched_tasks) = doc
        .get("execution")
        .and_then(|e| e.get("tasks").or_else(|| e.get("tiers")))
    else {
        return out;
    };
    let serde_yaml_ng::Value::Mapping(sched_tasks) = sched_tasks else {
        return out;
    };
    for (sched_task, body) in sched_tasks {
        let Some(sched_task) = sched_task.as_str() else {
            continue;
        };
        let serde_yaml_ng::Value::Mapping(body) = body else {
            continue;
        };
        for (k, v) in body {
            let Some(k) = k.as_str() else { continue };
            match v {
                // A platform scope (`zephyr:`, `nuttx:`, …) — descend one level
                // so `high.zephyr.deadline_us` is distinguishable from a
                // generic `high.deadline_us`. They lower differently, which is
                // the entire point of the scoped tables.
                serde_yaml_ng::Value::Mapping(scope) => {
                    for (dim, _) in scope {
                        if let Some(dim) = dim.as_str() {
                            out.insert(format!("{sched_task}.{k}.{dim}"));
                        }
                    }
                }
                _ => {
                    out.insert(format!("{sched_task}.{k}"));
                }
            }
        }
    }
    out
}

/// `nros ws model-dims <model.yaml>` — issue 0380's read-only door onto
/// [`execution_sched_task_dims`], so the gate and the sync-time guard cannot disagree
/// about what a "dim" is.
fn run_model_dims(args: ModelDimsArgs) -> Result<()> {
    let raw = std::fs::read_to_string(&args.model)
        .wrap_err_with(|| format!("model-dims: read {}", args.model.display()))?;
    for dim in execution_sched_task_dims(&raw) {
        println!("{dim}");
    }
    Ok(())
}

/// The `[patch.crates-io]` rows this leaf's board descriptor declares, resolved
/// against the leaf (phase-351 W3).
///
/// Conservative: no checkout, no catalog, an unresolvable board, or an
/// out-of-tree leaf all
/// mean NO rows rather than a guess. A wrong row here would be written into ~700
/// leaf configs (issues 0457 / 0463), so silence is the safe direction — the
/// leaf then resolves exactly as it did before this wave.
/// The rows are resolved against the AUTHORITY directory, not the leaf: that is
/// the `.cargo/config.toml` they land in, and cargo resolves a config path
/// against the parent of `.cargo/`. For a workspace that is the ROOT, which is
/// also why this takes every leaf answering to one authority — one workspace can
/// hold entries for several boards, and the root config carries their union.
fn board_declared_patch_rows(
    authority_dir: &Path,
    leaf_dirs: &[PathBuf],
    nano_ros_path: Option<&Path>,
) -> Result<Vec<(String, String)>> {
    use crate::orchestration::board_descriptor::{BoardCatalog, DeployResolution};

    let Some(nrp) = nano_ros_path else {
        return Ok(Vec::new());
    };
    let nrp_c = nrp.canonicalize().unwrap_or_else(|_| nrp.to_path_buf());
    let Some(prefix) = leaf_to_root_prefix(authority_dir, &nrp_c) else {
        return Ok(Vec::new()); // out-of-tree consumer (#272)
    };
    let Ok(catalog) = BoardCatalog::load(&nrp_c) else {
        return Ok(Vec::new());
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for leaf in leaf_dirs {
        let Some(deploy) = leaf_projection_board(leaf)? else {
            continue; // not an Entry pkg — no board to inherit from
        };
        let DeployResolution::Board(descriptor) = catalog.resolve_deploy(&deploy) else {
            continue; // unknown or ambiguous — the projection pass says so
        };
        let Some(raw) = descriptor.cargo_config.as_deref() else {
            continue;
        };
        for row in board_patch_rows(raw, &prefix)? {
            if !out.contains(&row) {
                out.push(row);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// For a consumer outside the nano-ros checkout: make every row that points
/// into the checkout `nrp` absolute. Rendered relative to the consumer's
/// authority `auth`, such a row climbs out of the consumer's own checkout
/// (`../../../../../<sdk>/...`) and breaks as soon as either tree moves. Rows
/// that stay inside the consumer (its generated crates) keep their relative
/// path, which is what survives a move of the consumer.
fn absolutize_rows_into(entries: &mut [(String, String)], auth: &Path, nrp: &Path) {
    for (_, path) in entries.iter_mut() {
        let p = Path::new(path.as_str());
        if p.is_absolute() {
            continue;
        }
        let abs = lexically_join(auth, p);
        if abs.starts_with(nrp) {
            *path = abs.display().to_string();
        }
    }
}

/// Remove every `# nros-managed` `[patch.crates-io]` row (and the central
/// include) from the `.cargo/config.toml` beside `authority`, keeping user
/// content. A config with no managed row is left untouched.
fn strip_managed_patch_rows(authority: &Path) -> Result<()> {
    let cfg = authority
        .parent()
        .unwrap_or(authority)
        .join(".cargo/config.toml");
    let Ok(body) = std::fs::read_to_string(&cfg) else {
        return Ok(());
    };
    if !body.contains(NROS_MANAGED_TAG) {
        return Ok(());
    }
    let cleaned = render_patch_config(&body, &[], None)
        .wrap_err_with(|| format!("edit {}", cfg.display()))?;
    atomic_write(&cfg, &cleaned).wrap_err_with(|| format!("write {}", cfg.display()))?;
    println!(
        "configure: removed nros-managed patch rows from {} (that workspace excludes the \
         package they were for)",
        cfg.display()
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_patch_block(
    authority: &Path,
    build_root: &Path,
    pkgs: &[String],
    nano_ros_path: Option<&Path>,
    extra_runtime_crates: &[String],
    requested_central_patch: Option<&Path>,
    requested: &HashSet<String>,
    leaf_dirs: &[PathBuf],
) -> Result<()> {
    let central_patch = requested_central_patch;
    let authority_dir = authority.parent().unwrap();
    let mut entries = render_managed_entries(
        authority,
        build_root,
        pkgs,
        nano_ros_path,
        extra_runtime_crates,
        requested,
    )?;
    // phase-351 W3 — rows the leaf's BOARD declares (`nros-board-nuttx-qemu`'s
    // NuttX-patched `libc` for `-Z build-std`). They are in-repo relative paths,
    // so they stay INLINE in the tracked config like every other in-repo row
    // (issue 0463's split by ORIGIN) — the sidecar is only for `generated/`.
    entries.extend(board_declared_patch_rows(
        authority_dir,
        leaf_dirs,
        nano_ros_path,
    )?);
    // #272 — how this leaf reaches the central trio (`nros`/`nros-core`/
    // `nros-serdes`) depends on whether it lives INSIDE the nano-ros checkout:
    //
    // - IN-TREE example leaf: its `.cargo/config.toml` is COMMITTED, so it uses
    //   the relative `include = ["…/nros-patch.toml"]` line (a host-absolute path
    //   would break every other checkout). The reachability bail below turns the
    //   include's silent-drop failure modes into a loud error.
    // - OUT-OF-TREE consumer (colcon / autoware_sentinel): NOT committed, and the
    //   `include` has three fragile preconditions (cargo ≥ 1.93, a correct
    //   relative path, a present central file) — tripping any one fails the build
    //   with an unexplained `no matching package named 'nros'`. So inline the trio
    //   with ABSOLUTE paths directly and skip the include entirely — the failure
    //   class cannot occur.
    let external = match nano_ros_path {
        Some(nrp) => {
            let nrp_c = nrp.canonicalize().unwrap_or_else(|_| nrp.to_path_buf());
            let auth_c = authority_dir
                .canonicalize()
                .unwrap_or_else(|_| authority_dir.to_path_buf());
            !auth_c.starts_with(&nrp_c)
        }
        None => false,
    };

    let include_rel: Option<String> = if external {
        // Replace render's RELATIVE trio rows (nros-core/nros-serdes) with the
        // full ABSOLUTE trio (incl. `nros`, which render never emits). No include.
        if let Some(nrp) = nano_ros_path {
            let nrp_c = nrp.canonicalize().unwrap_or_else(|_| nrp.to_path_buf());
            entries.retain(|(name, _)| !CENTRAL_PATCH_CRATES.contains(&name.as_str()));
            // GitHub #5311 -- every other row into the nano-ros tree is
            // absolute too.
            let auth_c = authority_dir
                .canonicalize()
                .unwrap_or_else(|_| authority_dir.to_path_buf());
            absolutize_rows_into(&mut entries, &auth_c, &nrp_c);
            for name in CENTRAL_PATCH_CRATES {
                let Some(sub) = nros_crate_subpath(name) else {
                    continue;
                };
                let crate_root = nrp_c.join(&sub);
                if crate_root.join("Cargo.toml").is_file() {
                    entries.push((name.to_string(), crate_root.display().to_string()));
                }
            }
        }
        None
    } else {
        // In-tree: crates served by the central file drop out of the per-leaf
        // emit; the relative `include` line carries them instead.
        central_patch.map(|cp| {
            entries.retain(|(name, _)| !CENTRAL_PATCH_CRATES.contains(&name.as_str()));
            // Cargo resolves a relative `include` against the INCLUDING file's
            // directory (`<authority_dir>/.cargo/`).
            let cfg_dir = authority_dir.join(".cargo");
            pathdiff::diff_paths(cp, &cfg_dir)
                .unwrap_or_else(|| cp.to_path_buf())
                .display()
                .to_string()
        })
    };

    // 1) Write the managed [patch.crates-io] into `<authority_dir>/.cargo/config.toml`
    //    (phase-265: never the consumer Cargo.toml). Format-preserving toml_edit DOM.
    // #272 — fail loud when the include target is unreachable from this leaf.
    //
    // Issue 0463 corrected the reason. #272 recorded it as "cargo would
    // silently drop the patch and the build would die with an unexplained
    // `no matching package named 'nros'`". Measured on cargo 1.97.1, a missing
    // include is not dropped: it is a HARD error, raised while parsing the
    // manifest, so `cargo metadata` fails alongside the build. The check below
    // is still the right one — it is the message, not the behaviour, that was
    // wrong — but it now earns its keep by naming sync instead of pre-empting
    // a silent-resolution failure that does not occur.
    if let Some(inc) = include_rel.as_deref() {
        let target = std::path::Path::new(inc);
        let resolved = if target.is_absolute() {
            target.to_path_buf()
        } else {
            // Resolve the `..` segments LEXICALLY. The include is relative to
            // the config file, i.e. `<authority>/.cargo/`, and on a first sync
            // that directory does not exist yet — so a filesystem-walking
            // `is_file()` on the unnormalised path fails through the missing
            // component and reports a perfectly readable central patch file as
            // unreachable. phase-307 hit exactly that adding a new example
            // workspace: `nros sync` refused a workspace whose only sin was
            // being new.
            lexically_join(&authority_dir.join(".cargo"), target)
        };
        if !resolved.is_file() {
            bail!(
                // See issue 1920.
                "sync: central patch file `{}` is not readable from `{}` — \
                 cargo raises a missing `include` as a hard error while parsing \
                 the manifest, so every leaf reaching it becomes unreadable (not \
                 merely unbuildable). This sync wrote that file a moment ago, so \
                 re-running it cannot help: the relative `include` \
                 computed from `{}` does not lead back to it, which is a defect \
                 in that computation (a symlinked spelling of either path is the \
                 known way in), not stale state.",
                resolved.display(),
                authority_dir.display(),
                authority_dir.join(".cargo").display(),
            );
        }
    }
    // phase-327 W5 — refuse to NARROW an existing managed block: a
    // still-requested generated crate missing from the new entry set means
    // THIS run failed to resolve it (no ROS env, not in the bundled
    // interfaces), not that the workspace dropped the dep.
    let cfg_path = authority_dir.join(".cargo/config.toml");
    if let Ok(existing) = std::fs::read_to_string(&cfg_path) {
        let new_names: HashSet<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        let narrowed = narrowed_generated_entries(&existing, &new_names, requested);
        if !narrowed.is_empty() {
            bail!(
                "sync: refusing to write {} — it would DROP {} still-declared \
                 generated interface crate(s): {}.\n\
                 \x20 The interface index could not resolve them this run (no ROS 2 \
                 environment and not in the bundled set at packages/cli/interfaces/). \
                 A narrower [patch.crates-io] fails nowhere at sync time and resolves \
                 those deps from crates.io at the next build. \
                 Fix: source a ROS 2 env, vendor the package into \
                 packages/cli/interfaces/, or remove the dependency — then re-run \
                 `nros configure`.",
                cfg_path.display(),
                narrowed.len(),
                narrowed.join(", "),
            );
        }
    }
    // Issue 0457 — in-tree leaves get the gitignored sidecar; an out-of-tree
    // consumer keeps everything inline (#272: no `include` outside this checkout).
    write_patch_config(authority_dir, &entries, include_rel.as_deref(), !external)?;

    // 2) Migrate: vacate any legacy nros-managed `[patch.crates-io]` block from the
    //    consumer Cargo.toml (one-time; the patch now lives in config.toml). User
    //    patch rows + the rest of the manifest are preserved. Atomic temp + rename
    //    (the parallel-RMW-variant race the splice writer guarded still applies).
    // A colcon-layout workspace's authority is its DIRECTORY and has no
    // manifest (RFC-0098 D9) — nothing to migrate.
    let body = match std::fs::read_to_string(authority) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).wrap_err_with(|| format!("sync: read {}", authority.display())),
    };
    let migrated = strip_managed_patch_from_cargo(&body);
    if migrated != body {
        // issue 0562 — the fifth private copy of temp+rename; the shared helper
        // does the `migrated != body` check itself, but keep the explicit
        // guard so the one-time migration stays readable at the call site.
        crate::atomic_file::atomic_write(authority, &migrated)?;
    }

    println!(
        "sync: wrote [patch.crates-io] → {}",
        authority_dir.join(".cargo/config.toml").display()
    );
    Ok(())
}

/// Phase 265 (W3) — migrate a consumer Cargo.toml off the legacy nros-managed
/// `[patch.crates-io]` block (now that patches live in `.cargo/config.toml`).
/// Text-level (NOT toml_edit) so the rest of the hand-authored manifest is byte-
/// preserved: (1) remove every `BEGIN…END` managed region; (2) if a now-empty
/// `[patch.crates-io]` header remains (nothing but blanks until the next section /
/// EOF), drop the header + its trailing blanks too. User patch rows are kept.
fn strip_managed_patch_from_cargo(body: &str) -> String {
    let stripped = strip_managed_block(body);
    drop_empty_patch_crates_io_header(&stripped)
}

/// Remove a `[patch.crates-io]` (bare or quoted) header that has no entries before
/// the next `[section]` / EOF — only blank lines. Leaves a populated table intact.
fn drop_empty_patch_crates_io_header(body: &str) -> String {
    let lines: Vec<&str> = body.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0usize;
    while i < lines.len() {
        if is_patch_crates_io_header(lines[i]) {
            // Look ahead: is the table body empty (only blanks) until the next
            // section header / EOF?
            let mut j = i + 1;
            let mut empty = true;
            while j < lines.len() {
                let t = lines[j].trim();
                if t.is_empty() {
                    j += 1;
                    continue;
                }
                // Next table header → table ended; anything else → non-empty.
                empty = t.starts_with('[');
                break;
            }
            if empty {
                // Skip the header + the run of blank lines after it; also drop one
                // trailing blank separator already in `out` for a minimal diff.
                if out.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
                    out.pop();
                }
                i += 1;
                while i < lines.len() && lines[i].trim().is_empty() {
                    i += 1;
                }
                continue;
            }
        }
        out.push(lines[i]);
        i += 1;
    }
    let mut s = out.join("\n");
    if body.ends_with('\n') && !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// Phase 220.E — static lookup of every nano-ros runtime crate the
/// `nros sync` writer knows how to emit a `[patch.crates-io]` path entry
/// for. Mirrors the workspace layout under `<NROS_REPO_DIR>/packages/`.
///
/// If a consumer references an `nros-*` crate not in this table, the
/// writer logs a warning + skips (so a third-party `nros-foo` extension
/// doesn't break sync — the user can hand-patch outside the managed
/// region).
///
/// Order here doesn't matter; the emission pass dedupes + sorts
/// alphabetically for diff-stable output.
const fn nros_crate_path_lookup() -> &'static [(&'static str, &'static str)] {
    &[
        // Core runtime
        ("nros", "packages/api/nros"),
        // issue 1512 — the two LANGUAGE-SURFACE crates. They were missing, and
        // for as long as every C/C++ image was a cmake image that was invisible:
        // cmake imports them by MANIFEST PATH through Corrosion and never asks
        // for a patch row. A pure bare-metal board has no C startup and no
        // C-reachable board init, so its C image was rooted in cargo instead
        // (the `examples/mps2-an385-baremetal/c/*` roles; the talker moved to
        // the cmake road in phase-553 W5), and a cargo consumer names
        // `nros-c = { version = "*" }` like it names `nros`. Without the row,
        // `nros sync` skipped it as an unknown runtime crate and the leaf failed
        // to resolve with `no matching package named \`nros-c\` found`.
        //
        // `nros-cpp` rides along deliberately rather than being left for the
        // C++ sibling to discover: the two crates are one surface with two
        // spellings, and a table that knows one of them is the shape that made
        // this invisible in the first place.
        ("nros-c", "packages/api/nros-c"),
        ("nros-cpp", "packages/api/nros-cpp"),
        // The device-port crate (`Worker`, `Stage`). A Rust node driving an
        // accelerator or camera port names it registry-style beside `nros`.
        // It is NOT universal, so it gets a per-leaf row, never a central one.
        // Without this row, sync skips it as an unknown runtime crate and the
        // leaf fails with `no matching package named 'nros-device'`.
        ("nros-device", "packages/api/nros-device"),
        ("nros-core", "packages/core/nros-core"),
        ("nros-serdes", "packages/core/nros-serdes"),
        ("nros-platform", "packages/platform/nros-platform"),
        ("nros-platform-api", "packages/platform/nros-platform-api"),
        ("nros-platform-cffi", "packages/platform/nros-platform-cffi"),
        ("nros-node", "packages/core/nros-node"),
        ("nros-rmw", "packages/core/nros-rmw"),
        ("nros-rmw-cffi", "packages/rmw/cffi"),
        ("nros-log", "packages/core/nros-log"),
        // RFC-0140 D11 (phase-581 W10) -- the run-time env reader a package
        // names to hand its own rows (`nros_knob_build::emit`) to.
        ("nros-env", "packages/core/nros-env"),
        ("nros-macros", "packages/core/nros-macros"),
        ("nros-params", "packages/core/nros-params"),
        // Phase 277 W6 — crates the standalone examples reference registry-style
        // after the path-dep flip but that don't ride the `nros-board-*` generic
        // fallback (a support crate under core/, a driver, and a board PAC whose
        // package name has no `nros-` prefix).
        (
            "nros-platform-critical-section",
            "packages/platform/nros-platform-critical-section",
        ),
        // phase-291 (#211) — the zephyr-leaf build.rs bake helper; a
        // [build-dependencies] row in every zephyr rust example / ws entry.
        ("nros-zephyr-build", "packages/tooling/nros-zephyr-build"),
        // phase-581 W3 (RFC-0140 D5) -- the build-script helper a package
        // outside the tree names to read its own `nros-knobs.toml`
        // (`nros_knob_build::emit`), and the loader it reaches.
        ("nros-knob-build", "packages/tooling/nros-knob-build"),
        ("nros-knob-catalog", "packages/tooling/nros-knob-catalog"),
        // issue 1542 — the cc policy helper (strict declarations, issue 0383;
        // the gcc-safe frame pointer, issue 0478). A [build-dependencies] row in
        // any example whose build.rs drives `cc::Build`, the first being the
        // bare-metal C talker (a cmake component since phase-553 W5; its
        // `c/*` siblings still are).
        ("nros-cc-flags", "packages/tooling/nros-cc-flags"),
        // GitHub #6842 -- the boards' shared build helpers and facts, below
        // core in packages/tooling, so the `nros-board-*` board fallback
        // (`packages/boards/<name>`) must not answer for them. A board
        // package outside the tree build-depends on `nros-board-build`.
        ("nros-board-build", "packages/tooling/nros-board-build"),
        ("nros-board-facts", "packages/tooling/nros-board-facts"),
        (
            "nros-transport-callbacks",
            "packages/rmw/transport-callbacks",
        ),
        ("mps2-an385-pac", "packages/boards/mps2-an385-pac"),
        // RMW backends
        ("nros-rmw-zenoh", "packages/rmw/zenoh/nros-rmw-zenoh"),
        // RFC-0135 D2 (phase-577 W8) -- a FreeRTOS board crate outside the
        // tree names the zenoh-pico C library by registry name, as every
        // in-tree board crate names it by path (`rmw-zenoh = ["dep:zpico-sys"]`).
        ("zpico-sys", "packages/rmw/zenoh/zpico-sys"),
        // ... and its build script resolves paths the checkout's way.
        ("nros-build-paths", "packages/tooling/nros-build-paths"),
        (
            "nros-rmw-zenoh-staticlib",
            "packages/rmw/zenoh/nros-rmw-zenoh-staticlib",
        ),
        (
            "nros-rmw-cyclonedds",
            "packages/rmw/cyclonedds/nros-rmw-cyclonedds",
        ),
        (
            "nros-rmw-cyclonedds-sys",
            "packages/rmw/cyclonedds/nros-rmw-cyclonedds-sys",
        ),
        ("nros-rmw-xrce-cffi", "packages/rmw/xrce/nros-rmw-xrce-cffi"),
        (
            "nros-rmw-xrce-cffi-staticlib",
            "packages/rmw/xrce/nros-rmw-xrce-cffi-staticlib",
        ),
        // Transport / SDKs that consumers regularly reference as `version = "*"`
        ("cyclonedds-sys", "packages/rmw/cyclonedds/cyclonedds-sys"),
    ]
}

/// Phase 220.E — scan a consumer `Cargo.toml` body for `nros-*`,
/// `nros`, or `cyclonedds-sys` deps declared registry-style (`version =
/// "*"` or bare `"*"`). Returns crate names sorted + deduped.
///
/// Walks `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`,
/// and any `[target.<cfg>.dependencies]`-shaped table. Loose TOML scanner
/// matching the existing `extract_cargo_path_deps` style — handles the
/// single-line `name = { version = "*", ... }` form which is the only
/// shape current nano-ros examples use.
///
/// Path-style deps (`path = "..."`) are intentionally skipped — the
/// user already pinned a concrete location, no patch needed.
fn extract_consumer_registry_nros_deps(body: &str) -> Vec<String> {
    use toml_edit::{DocumentMut, Item, Value};

    // Phase 265 (W2) — toml_edit DOM walk. The inline `name = { version = … }`
    // and explicit `[dependencies.<name>]` (dotted) forms collapse to the SAME
    // DOM shape (a table-like dep item), so issue 0094 case B disappears. A
    // malformed manifest (won't parse) yields no extras — same as the old loose
    // scanner finding nothing.
    let doc: DocumentMut = match body.parse() {
        Ok(d) => d,
        Err(_) => return Vec::new(),
    };

    // Registry-style iff a version is declared (bare string, or a table — inline
    // or dotted — carrying a `version` key). A path-only table (canonical 212
    // path-dep) is skipped; a `version` + `path` table counts (the version
    // registers the dep in the crates.io namespace `[patch.crates-io]` operates on).
    fn is_registry_style(item: &Item) -> bool {
        match item {
            Item::Value(Value::String(_)) => true,
            Item::Value(Value::InlineTable(t)) => t.contains_key("version"),
            Item::Table(t) => t.contains_key("version"),
            _ => false,
        }
    }
    fn scan_deps(deps: Option<&Item>, out: &mut Vec<String>) {
        let Some(tbl) = deps.and_then(|i| i.as_table_like()) else {
            return;
        };
        for (name, item) in tbl.iter() {
            if is_managed_runtime_crate_name(name) && is_registry_style(item) {
                out.push(name.to_string());
            }
        }
    }

    let mut out: Vec<String> = Vec::new();
    let root = doc.as_table();
    for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
        scan_deps(root.get(kind), &mut out);
    }
    // `[target.<cfg>.<kind>]` tables.
    if let Some(target) = root.get("target").and_then(|i| i.as_table_like()) {
        for (_cfg, cfg_item) in target.iter() {
            if let Some(cfg_tbl) = cfg_item.as_table_like() {
                for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
                    scan_deps(cfg_tbl.get(kind), &mut out);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// True iff `name` is a crate the patch-block writer knows a workspace
/// path for. Restricts the 220.E extension surface to vetted names.
/// Names this manifest declares REGISTRY-style (a `version` key), regardless of
/// whether they are nros-managed. Used by the narrowing guard: only a dep the
/// consumer resolves by registry name can fall through to crates.io if its
/// `[patch.crates-io]` entry disappears. A PATH dep (RFC-0067 D1, phase-333 W1)
/// cannot — it names a directory, so dropping its patch is intentional and safe.
///
/// Without this distinction the guard reads `package.xml`'s `<depend>` rows —
/// which still list `std_msgs` because the leaf genuinely depends on those
/// messages — and blocks the very narrowing phase-333 performs.
pub(crate) fn registry_style_dep_names(body: &str) -> Vec<String> {
    use toml_edit::{DocumentMut, Item, Value};
    let Ok(doc) = body.parse::<DocumentMut>() else {
        return Vec::new();
    };
    // NOTE: deliberately different from `extract_consumer_registry_nros_deps`'s local
    // `is_registry_style` — here `path` + `version` must NOT count: cargo
    // resolves such a dep from the path (never the registry), so a narrower
    // patch table cannot strand it. It is the RFC-0067 recommended spelling
    // (`path = "…", version = "0.0.0"`), and counting it made the narrowing
    // guard refuse legitimate narrowing for path-migrated local interface
    // pkgs (issue 0395).
    fn is_registry_style(item: &Item) -> bool {
        match item {
            Item::Value(Value::String(_)) => true,
            Item::Value(Value::InlineTable(t)) => {
                t.contains_key("version") && !t.contains_key("path")
            }
            Item::Table(t) => t.contains_key("version") && !t.contains_key("path"),
            _ => false,
        }
    }
    fn scan(tables: &dyn toml_edit::TableLike, out: &mut Vec<String>) {
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(tbl) = tables.get(kind).and_then(|i| i.as_table_like()) {
                for (name, item) in tbl.iter() {
                    if is_registry_style(item) {
                        out.push(name.to_string());
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    let root = doc.as_table();
    scan(root, &mut out);
    // Issue 1265 -- and the `[target.<cfg>.<kind>]` tables. A cross-only leaf
    // keeps its board, HAL and panic handler TARGET-scoped so its node lib builds
    // for the host and the metadata probe can run; those deps are registry-named
    // all the same, and reading only the top-level tables dropped the board's
    // `[patch.crates-io]` row, which sends the cross build to crates.io for a
    // crate that is not published there. `extract_consumer_registry_nros_deps`
    // above already walked these tables; two readers of one manifest disagreed.
    if let Some(target) = root.get("target").and_then(|i| i.as_table_like()) {
        for (_cfg, cfg_item) in target.iter() {
            if let Some(cfg_tbl) = cfg_item.as_table_like() {
                scan(cfg_tbl, &mut out);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn is_managed_runtime_crate_name(name: &str) -> bool {
    nros_crate_path_lookup().iter().any(|(n, _)| *n == name)
        // RFC-0040 D-Q3 — board crates are managed too (a scaffolded embedded
        // project deps `nros-board-<x> = "*"`). Their path is derived uniformly
        // (`packages/boards/<name>`), not enumerated in the static table.
        || name.starts_with("nros-board-")
}

/// RFC-0040 D-Q3 — map a managed crate name to its `<NROS_REPO_DIR>`-relative
/// subpath. Core/RMW crates come from the static [`nros_crate_path_lookup`]
/// table; board crates follow the uniform `packages/boards/<name>` convention,
/// so any current or future `nros-board-*` resolves without a table entry.
pub(crate) fn nros_crate_subpath(name: &str) -> Option<String> {
    if let Some((_, p)) = nros_crate_path_lookup().iter().find(|(n, _)| *n == name) {
        Some((*p).to_string())
    } else if name.starts_with("nros-board-") {
        Some(format!("packages/boards/{name}"))
    } else {
        None
    }
}

/// Crate names in a generated msg crate's `[dependencies]` /
/// `[build-dependencies]` / `[dev-dependencies]` tables (registry + path).
/// Used to walk the emitted msg-crate dep graph. toml_edit, like W2.
fn cargo_dependency_names(cargo_body: &str) -> Vec<String> {
    let Ok(doc) = cargo_body.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
        if let Some(t) = doc.get(table).and_then(|i| i.as_table_like()) {
            for (k, _) in t.iter() {
                out.push(k.to_string());
            }
        }
    }
    out
}

/// Phase-265 W5b — the transitive closure of `seeds` over the emitted msg-crate
/// dependency graph, intersected with `emitted`. A standalone consumer's patch
/// should carry only the generated msg crates it actually depends on (its
/// `package.xml` `<depend>` rows + their transitive msg deps) — NOT every crate
/// the sync run emitted. This excludes a node's own auto-generated self-crate
/// when nothing consumes it (e.g. `native/custom-msg` hand-codes its msgs inline
/// and uses `std_msgs`; its `msg/` dir still triggers self-codegen, but the
/// unconsumed self-crate must not land a broken `[patch.crates-io]` path entry).
fn emitted_msg_dep_closure(seeds: &[String], emitted: &[String], build_root: &Path) -> Vec<String> {
    let set: HashSet<&str> = emitted.iter().map(String::as_str).collect();
    let mut result: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = seeds
        .iter()
        .filter(|s| set.contains(s.as_str()))
        .cloned()
        .collect();
    while let Some(c) = stack.pop() {
        if !result.insert(c.clone()) {
            continue;
        }
        if let Ok(body) = std::fs::read_to_string(build_root.join(&c).join("Cargo.toml")) {
            for d in cargo_dependency_names(&body) {
                if set.contains(d.as_str()) && !result.contains(&d) {
                    stack.push(d);
                }
            }
        }
    }
    let mut v: Vec<String> = result.into_iter().collect();
    v.sort();
    v
}

/// Phase 265 (issue 0094) — the managed `(crate_name, relative_path)` patch entries
/// for a consumer authority, in emit order (generated msg crates first, then the
/// deduped + alphabetised runtime crates). Single source of the managed-set + path
/// policy behind the toml_edit `write_patch_config`. Paths are relative to the
/// authority's directory.
fn render_managed_entries(
    authority: &Path,
    build_root: &Path,
    pkgs: &[String],
    nano_ros_path: Option<&Path>,
    extra_runtime_crates: &[String],
    registry_named: &HashSet<String>,
) -> Result<Vec<(String, String)>> {
    let authority_dir = authority.parent().unwrap();
    // Issue 0849 — every row is diffed against `authority_dir`; a root reached
    // through a symlink would climb out to `/` and back down the link, a second
    // spelling of the checkout the central patch file names by its realpath.
    let canonical_nrp = nano_ros_path.map(|p| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
    let nano_ros_path = canonical_nrp.as_deref();
    let mut out: Vec<(String, String)> = Vec::new();
    // issue 0363 — crates whose lookup-table path is dead. Collected rather than
    // failing on the first, so one run reports every stale mapping.
    let mut stale_paths: Vec<(String, String)> = Vec::new();

    // 1) Generated msg crates: a patch entry ONLY for names a consumer still
    //    declares registry-style (RFC-0067 D1, phase-333 W1).
    //
    // A PATH dep (`std_msgs = { path = "generated/std_msgs" }`) needs no patch —
    // it never consults a registry, from any cwd — and leaving one would make
    // cargo warn about an unused patch. Emitting nothing at all was wrong in the
    // other direction, and broke `examples/workspaces/features`: `custom_msgs` is
    // a WORKSPACE-LOCAL msg package whose consumers still say `custom_msgs = "*"`,
    // because the phase-333 sweep converted a fixed list of standard ROS names
    // and cannot know a user's own package names. It is also the copy-out
    // contract (RFC-0026): a user's project declares registry-style and relies on
    // this block, and `nros sync` must keep working for them.
    //
    // So the emitted set follows the CONSUMER's spelling: registry name in, patch
    // out; path dep in, nothing. Self-healing — a leaf converted to path deps
    // simply stops receiving an entry on its next sync.
    for pkg in pkgs {
        if !registry_named.contains(pkg) {
            continue;
        }
        let crate_root = build_root.join(pkg);
        let rel = pathdiff::diff_paths(&crate_root, authority_dir).unwrap_or(crate_root);
        out.push((pkg.clone(), rel.display().to_string()));
    }

    if let Some(nrp) = nano_ros_path {
        let mut wanted: Vec<String> = vec!["nros-core".to_string(), "nros-serdes".to_string()];
        // Phase 244 E3 — scan each generated pkg's Cargo.toml for registry-style
        // runtime deps the consumer never names directly.
        let mut gen_extras: Vec<String> = Vec::new();
        for pkg in pkgs {
            if let Ok(gen_body) = std::fs::read_to_string(build_root.join(pkg).join("Cargo.toml")) {
                gen_extras.extend(extract_consumer_registry_nros_deps(&gen_body));
            }
        }
        for extra in extra_runtime_crates.iter().chain(gen_extras.iter()) {
            if nros_crate_subpath(extra).is_some() {
                if !wanted.iter().any(|w| w == extra) {
                    wanted.push(extra.clone());
                }
            } else {
                eprintln!(
                    "sync: unknown runtime crate `{extra}` referenced as registry dep; \
                     no path mapping in the nros lookup table — skipping patch entry."
                );
            }
        }
        wanted.sort();
        wanted.dedup();
        for cname in &wanted {
            let sub = nros_crate_subpath(cname).expect("cname is a managed crate; subpath exists");
            let crate_root = nrp.join(&sub);
            if !crate_root.join("Cargo.toml").is_file() {
                // issue 0363 — a crate that IS in the lookup table but whose path
                // does not exist means the TABLE is stale (a package moved), not
                // that the crate is optional. Every one of the 23 table paths is
                // an in-repo directory with a TRACKED Cargo.toml, so this can only
                // be staleness.
                //
                // Silently `continue`-ing here is how a stale `nros` binary emitted
                // a patch table missing `nros-zephyr-build` after phase-321 moved
                // it out of packages/core/: the dropped dependency then resolves
                // from crates.io instead of the checkout, which fails NOWHERE and
                // silently builds against the wrong source.
                //
                // Note the asymmetry this removes: an UNKNOWN crate name already
                // warned loudly a few lines above; a known crate with a dead path
                // was the quiet one.
                eprintln!(
                    "sync: ERROR — managed crate `{cname}` maps to `{sub}`, which \
                     does not exist under {}.\n\
                     \x20 The nros lookup table is stale for this crate (a package \
                     moved?). Refusing to emit a patch table that silently omits it; \
                     rebuild the CLI (`./scripts/bootstrap.sh`, contributors `just setup-cli`) or fix nros_crate_path_lookup.",
                    nrp.display()
                );
                stale_paths.push((cname.clone(), sub.clone()));
                continue;
            }
            let rel = pathdiff::diff_paths(&crate_root, authority_dir).unwrap_or(crate_root);
            out.push((cname.clone(), rel.display().to_string()));
        }
    }
    if !stale_paths.is_empty() {
        // Hard stop. The alternative is writing a table we KNOW is incomplete,
        // and an incomplete [patch.crates-io] is worse than a stale one: a stale
        // path fails loudly at build, a missing entry resolves from crates.io.
        let list = stale_paths
            .iter()
            .map(|(n, s)| format!("  {n} -> {s}"))
            .collect::<Vec<_>>()
            .join("\n");
        eyre::bail!(
            "sync: {} managed crate(s) have a dead path in the nros lookup table:\n{list}\n\
             Refusing to write an incomplete [patch.crates-io] — a missing entry \
             resolves that dependency from crates.io instead of this checkout, which \
             fails nowhere. Rebuild the CLI (`./scripts/bootstrap.sh`, contributors `just setup-cli`); if that does not help, \
             nros_crate_path_lookup is stale.",
            stale_paths.len()
        );
    }
    Ok(out)
}

/// Phase 265 (issue 0094) — decor suffix tagging a sync-owned `[patch.crates-io]`
/// entry in a `.cargo/config.toml`. Distinguishes managed entries from user keys
/// (a hand `libc` patch, etc.) so re-sync evicts only its own.
pub(crate) const NROS_MANAGED_TAG: &str = "nros-managed";

/// True if a `[patch.crates-io]` value carries the `# nros-managed` decor marker.
pub(crate) fn item_is_nros_managed(item: &toml_edit::Item) -> bool {
    item.as_value()
        .and_then(|v| v.decor().suffix())
        .and_then(|s| s.as_str())
        .map(|s| s.contains(NROS_MANAGED_TAG))
        .unwrap_or(false)
}

/// Phase 265 (issue 0094) — write the managed `[patch.crates-io]` entries into
/// `<authority_dir>/.cargo/config.toml` via a format-preserving `toml_edit` DOM
/// (replacing the line-based `Cargo.toml` splice). Each managed entry is tagged
/// with a `# nros-managed` decor suffix; on re-sync only tagged keys are evicted,
/// so user content (a hand `libc` patch, `[target]`/`[env]` sections) is preserved.
/// Atomic temp + rename. Creates `.cargo/config.toml` if absent; removes an emptied
/// `[patch.crates-io]` / `[patch]` table.
fn write_patch_config(
    authority_dir: &Path,
    managed: &[(String, String)],
    include_rel: Option<&str>,
    sidecar: bool,
) -> Result<()> {
    let cfg_dir = authority_dir.join(".cargo");
    let cfg = cfg_dir.join("config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap_or_default();

    let out = render_patch_config_with(&text, managed, include_rel, sidecar)
        .wrap_err_with(|| format!("sync: edit {}", cfg.display()))?;

    // Atomic write (create `.cargo/` first).
    std::fs::create_dir_all(&cfg_dir)
        .wrap_err_with(|| format!("sync: mkdir {}", cfg_dir.display()))?;

    // Issue 0457 — the managed `[patch.crates-io]` block lives in its OWN
    // gitignored file, not in `config.toml`.
    //
    // The entries name generated message crates, whose existence and contents
    // come from the USER's ament install; the set also shifts as a leaf's
    // dependency graph resolves. Writing them into a TRACKED `config.toml`
    // made every sync dirty the worktree (the same `nros-log` row appearing
    // and disappearing across runs), and it committed host-derived paths —
    // the rule that already keeps `generated/` and `nros-patch.toml` out of
    // git. But the rest of the file (a `[build] target`, a QEMU `runner`,
    // linker rustflags) genuinely cannot be regenerated and MUST survive a
    // clone, so the file itself cannot simply be gitignored.
    //
    // Splitting on that seam gives both: `config.toml` keeps only authored
    // content plus an `include`, and everything sync owns sits beside it in a
    // file git never sees.
    // Issue 0463 — only the `generated/` rows are host-specific, so only they
    // go to the sidecar. Everything else is an in-repo relative path and stays
    // in the tracked config, where a clone can use it without running sync.
    let generated: Vec<(String, String)> = managed
        .iter()
        .filter(|(_, rel)| is_generated_path(rel))
        .cloned()
        .collect();
    let managed_path = cfg_dir.join(MANAGED_PATCH_FILE);
    if generated.is_empty() || !sidecar {
        // Nothing host-specific — leave no stale file behind.
        let _ = std::fs::remove_file(&managed_path);
    } else {
        // Same temp+rename as every other sync-owned file — one spelling,
        // in [`atomic_write`] (byte-identical temp names to what this wrote
        // inline before phase-341).
        atomic_write(&managed_path, &render_managed_patch_file(&generated))?;
    }

    // phase-445 W6 — both RETIRED sidecars are removed here, so a leaf that an
    // older sync wrote does not keep a file nothing writes beside an `include`
    // the render above has just evicted.
    //
    // `nros-managed-env.toml` (issue 0827) held the derived pool budgets and
    // the image's `NROS_DECLARED_*` facts; those are layer 2 of
    // `build/<image>/nros-cargo.toml` (`cmd::leaf_settings`), from the same
    // `leaf_entity_env::leaf_env` call. One file per IMAGE beats one per leaf:
    // several images can share a leaf and their facts differ (RFC-0098 D7).
    //
    // `nros-board.toml` was phase-341's board `cargo_config` projection; the
    // descriptor is rendered into the same generated settings file now
    // (RFC-0098 D1). The name is unambiguous HERE — a board DESCRIPTOR lives at
    // `packages/boards/*/nros-board.toml` and never inside a `.cargo/`.
    for retired in ["nros-managed-env.toml", "nros-board.toml"] {
        let _ = std::fs::remove_file(cfg_dir.join(retired));
    }

    atomic_write(&cfg, &out)?;
    Ok(())
}

/// Issue 0457 — basename of the per-leaf gitignored file holding sync's managed
/// `[patch.crates-io]` block. Sibling of `config.toml` inside `.cargo/`, reached
/// by an `include` entry that `render_patch_config` maintains.
const MANAGED_PATCH_FILE: &str = "nros-managed-patch.toml";

/// Render the standalone managed-patch file: a header saying who owns it and a
/// single `[patch.crates-io]` table of the managed entries, alphabetised.
///
/// No `# nros-managed` decor markers here — the whole FILE is managed, so the
/// per-key tag that distinguished sync's rows from user rows inside a shared
/// table has nothing left to distinguish.
/// Issue 0463 — a managed row is host-specific iff its path points into a
/// `generated/` tree: those crates are produced per host by `nros sync` from the
/// consumer's ament install. Every other row is an in-repo crate at a relative
/// path that is the same in any checkout.
fn is_generated_path(rel: &str) -> bool {
    rel.split(['/', '\\']).any(|seg| seg == "generated")
}

fn render_managed_patch_file(managed: &[(String, String)]) -> String {
    let mut sorted: Vec<(String, String)> = managed.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted.dedup_by(|a, b| a.0 == b.0);

    let mut out = String::new();
    out.push_str(
        "# Generated by `nros configure` — do not edit, do not commit (gitignored).\n\
         #\n\
         # These entries point at `generated/` message crates built from\n\
         # the USER's ament install, so they are host-specific and their membership\n\
         # moves as the leaf's dependency graph resolves. They live here rather than\n\
         # in `.cargo/config.toml` so that a TRACKED config.toml — which carries the\n\
         # authored `[build]` / `runner` / rustflags a clone cannot regenerate —\n\
         # never churns and never commits a host-derived path.\n\
         #\n\
         # Recreate with: nros configure\n\
         \n\
         [patch.crates-io]\n",
    );
    for (name, rel) in &sorted {
        out.push_str(&format!("{name} = {{ path = \"{rel}\" }}\n"));
    }
    out
}

// --- Which board a leaf deploys to (phase-341 W2, narrowed by phase-445 W6) ---
//
// A board's `cargo_config` in `packages/boards/*/nros-board.toml` is the SSoT
// for the leaf's `[build] target` / `[unstable] build-std` /
// `[target.<triple>]` link group (RFC-0032's "third leg"). Each leaf used to
// carry a HAND-COPIED mirror of it — the drift class issue 0440 caught losing
// the NuttX kernel-archive group in a package collapse, ~3680 undefined
// references visible only at link time on one platform.
//
// phase-341 replaced the mirror with a per-leaf PROJECTION,
// `<leaf>/.cargo/nros-board.toml`, committed and reached by a third `include`
// entry. phase-445 W6 retired that too (RFC-0098 D1): the descriptor is
// rendered into `build/<image>/nros-cargo.toml` on every sync and every build
// and handed to cargo with `--config`, so there is no committed copy left to
// drift and the leaf keeps no `.cargo/` of its own.
//
// What survives here is the QUESTION the projection had to answer first —
// which board — because sync still needs it to resolve the board's own
// `[patch.crates-io]` rows.

/// The board a Rust leaf deploys to, for its board-declared patch rows.
///
/// Read through the ONE deployment reader (`nros_orchestration_ir::
/// leaf_system`): `[image.<id>] board` from the leaf's own `system.toml`, else —
/// for an ENTRY inside a workspace — the bringup image that claims it
/// ([`workspace_entry_system`], phase-445 W5). A retired manifest key is an
/// error naming the file to write, never a guess. `None` for a node/library
/// crate, an entry no image claims, or a manifest-less directory.
fn leaf_projection_board(leaf_dir: &Path) -> Result<Option<String>> {
    use nros_orchestration_ir::leaf_system::read;
    let manifest = leaf_dir.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(None);
    }
    if let Some(l) = read(leaf_dir).map_err(|e| eyre::eyre!(e))? {
        return Ok(l.board);
    }
    let Some(pkg) = cargo_package_name_of(&manifest) else {
        return Ok(None);
    };
    // A node / library crate is claimed by no image: its board is its entry's.
    Ok(workspace_entry_system(leaf_dir, &pkg)?.and_then(|l| l.board))
}

/// The cargo package name of the manifest at `manifest`, or `None` when it is
/// unreadable or has no `[package]`.
///
/// Issue 1289 — this used to answer only for a manifest carrying an (empty)
/// `[package.metadata.nros.entry]` table, which made the TABLE the "is an
/// entry" test. That test is now the image claim ([`workspace_entry_system`]),
/// so any package's name is the question to ask.
pub(crate) fn cargo_package_name_of(manifest: &Path) -> Option<String> {
    let doc = std::fs::read_to_string(manifest)
        .ok()?
        .parse::<toml::Table>()
        .ok()?;
    doc.get("package")?
        .get("name")?
        .as_str()
        .map(str::to_string)
}

/// The image that claims the workspace ENTRY at `entry_dir`
/// (`leaf_system::claiming_image`, issue 1289), searched over every bringup of
/// the workspace the entry sits in. `None` is "not an entry".
///
/// The bringups are found the way `nros::main!` finds its own — the pkg-index
/// of the enclosing workspace root — so the macro and sync cannot disagree
/// about which file states an entry's board. A workspace this cannot index
/// answers `None`: this resolution is conservative for the same reason its
/// callers are, and skipping one is always safe. Two bringups
/// claiming one entry is an error, not a first match.
pub(crate) fn workspace_entry_system(
    entry_dir: &Path,
    entry_pkg: &str,
) -> Result<Option<nros_orchestration_ir::leaf_system::LeafSystem>> {
    let Ok(ws) = nros_pkg_index::detect_workspace_root(entry_dir) else {
        return Ok(None);
    };
    let Ok(index) = nros_pkg_index::build_pkg_index(&ws) else {
        return Ok(None);
    };
    let bringups: Vec<PathBuf> = index.pkgs().map(|(_, dir)| dir.to_path_buf()).collect();
    nros_orchestration_ir::leaf_system::claiming_image_any(
        entry_dir,
        entry_pkg,
        bringups.iter().map(PathBuf::as_path),
    )
    .map_err(|e| eyre!(e))
}

/// The leaf-relative prefix that reaches the nano-ros root — `"../"` per path
/// component, or `""` for a leaf that IS the root.
///
/// This is what a `${workspace}` placeholder resolves to. Cargo resolves both a
/// config `[patch]` path and an `[env]` `relative = true` value against the
/// parent of the `.cargo/` directory — the leaf dir — so one prefix serves both,
/// and the result is identical in every checkout (which is what makes it
/// committable). `None` for a leaf outside the checkout, which #272 already
/// declines to write into.
fn leaf_to_root_prefix(leaf_dir: &Path, nano_ros_root: &Path) -> Option<String> {
    let leaf = leaf_dir
        .canonicalize()
        .unwrap_or_else(|_| leaf_dir.to_path_buf());
    let root = nano_ros_root
        .canonicalize()
        .unwrap_or_else(|_| nano_ros_root.to_path_buf());
    let depth = leaf.strip_prefix(&root).ok()?.components().count();
    Some("../".repeat(depth))
}

/// The `[patch.crates-io]` rows a board descriptor declares, as
/// `(crate, leaf-relative path)` — sync's managed-entry shape.
///
/// phase-351 W3 made the descriptor the ONE spelling of a board's patch rows.
/// Before it, `nros-board-nuttx-qemu`'s patched `libc` reached a leaf three ways:
/// the descriptor row, a hand-authored row in each NuttX leaf config, and a
/// shell re-append. Phase-561 retired that fork, so no in-tree board declares
/// a patch row today. The mechanism is generic and stays, so that a board
/// that needs one has exactly one place to say it.
fn board_patch_rows(cargo_config: &str, leaf_prefix: &str) -> Result<Vec<(String, String)>> {
    let doc: toml::Value = toml::from_str(cargo_config)
        .wrap_err("parse a board descriptor's `cargo_config` for [patch] rows")?;
    let Some(patch) = doc.get("patch").and_then(|p| p.as_table()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (_registry, rows) in patch {
        let Some(rows) = rows.as_table() else {
            continue;
        };
        for (name, spec) in rows {
            let Some(path) = spec.get("path").and_then(|p| p.as_str()) else {
                continue;
            };
            out.push((name.clone(), path.replace("${workspace}/", leaf_prefix)));
        }
    }
    out.sort();
    Ok(out)
}

/// Pure DOM transform behind [`write_patch_config`]: given the existing
/// `.cargo/config.toml` text (empty string if absent) + the managed entries, return
/// the rewritten text with `[patch.crates-io]`'s nros-managed keys replaced. Format-
/// preserving (`toml_edit`); user keys + `[target]`/`[env]` untouched. No fs — pure +
/// unit-testable.
fn render_patch_config(
    existing: &str,
    managed: &[(String, String)],
    include_rel: Option<&str>,
) -> Result<String> {
    render_patch_config_with(existing, managed, include_rel, true)
}

/// [`render_patch_config`] with the sidecar split made explicit.
///
/// Issue 0457 × #272 — `sidecar` is false for an OUT-OF-TREE consumer, which
/// must not gain an `include` at all: outside this checkout the key has three
/// fragile preconditions (cargo ≥ 1.93, a correct relative path, a present
/// target) and tripping any one drops the patch SILENTLY. Those consumers keep
/// the managed entries inline in their own `config.toml`, which is theirs to
/// commit or ignore. In-tree leaves take the sidecar, because there the file is
/// ours and the churn it causes is ours to remove.
fn render_patch_config_with(
    existing: &str,
    managed: &[(String, String)],
    include_rel: Option<&str>,
    sidecar: bool,
) -> Result<String> {
    use toml_edit::{DocumentMut, Item, Table, Value, value};

    let mut doc: DocumentMut = existing.parse().wrap_err("parse .cargo/config.toml")?;

    // W9 option E — manage the top-level `include = [...]` array. Our entry is
    // recognised by its `nros-patch.toml` basename (evicted + re-added each
    // sync so a checkout-depth change re-points it); user include entries are
    // preserved, and an array left empty is removed. toml_edit keeps root
    // scalar keys ahead of tables when rendering, so the key lands in a valid
    // position even in a config that already carries [patch]/[env] tables.
    {
        // Decide BEFORE touching the document, and touch nothing when the
        // membership is already what it should be.
        //
        // `retain` + `insert(0, …)` is not formatting-neutral: toml_edit keeps
        // per-element decor, and evicting the first element hands its position
        // to a survivor that carries its own leading space. So a leaf committed
        // as `["../nros-patch.toml", "nros-board.toml"]` came back as
        // `[ "../nros-patch.toml", "nros-board.toml"]` — same membership, one
        // space, every tracked leaf config permanently dirty after any sync.
        // Measured on 20 leaves; it also blocks a rebase and invites `git add
        // -u` to commit sync output, which CLAUDE.md calls out by name.
        //
        // The sibling test `config_writer_quoted_user_header_no_duplicate`
        // already worked the decor rule out, but pinned idempotence FROM the
        // spaced form — feeding tight input with a survivor, which is what the
        // committed files actually are, was the uncovered case.
        //
        // Skipping the write also spares the mtime: an identical rewrite still
        // re-stales every fixture keyed on this leaf.
        let current: Vec<String> = doc
            .as_table()
            .get("include")
            .and_then(|i| i.as_value())
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let survivors: Vec<String> = current
            .iter()
            .filter(|s| {
                // phase-445 W6 — the two RETIRED targets are evicted as well as
                // the two live ones, so a config written by an older sync loses
                // its `nros-board.toml` / `nros-managed-env.toml` entries on the
                // next run instead of keeping an include to a file nothing
                // writes (cargo raises a missing include as a HARD manifest
                // error, issue 0463).
                !s.ends_with(CENTRAL_PATCH_FILE)
                    && !s.ends_with(MANAGED_PATCH_FILE)
                    && !s.ends_with("nros-managed-env.toml")
                    && !s.ends_with("nros-board.toml")
            })
            .cloned()
            .collect();
        let mut desired: Vec<String> = Vec::new();
        if let Some(rel) = include_rel {
            desired.push(rel.to_string());
        }
        desired.extend(survivors.iter().cloned());
        let want_sidecar = sidecar && managed.iter().any(|(_, rel)| is_generated_path(rel));
        if want_sidecar {
            desired.push(MANAGED_PATCH_FILE.to_string());
        }

        if current != desired {
            let inc_item = doc
                .as_table_mut()
                .entry("include")
                .or_insert_with(|| value(toml_edit::Array::new()));
            let arr = inc_item
                .as_value_mut()
                .and_then(|v| v.as_array_mut())
                .ok_or_else(|| eyre!("sync: `include` is not an array"))?;
            arr.retain(|v| {
                v.as_str()
                    .map(|s| {
                        !s.ends_with(CENTRAL_PATCH_FILE)
                            && !s.ends_with(MANAGED_PATCH_FILE)
                            && !s.ends_with("nros-managed-env.toml")
                            && !s.ends_with("nros-board.toml")
                    })
                    .unwrap_or(true)
            });
            if let Some(rel) = include_rel {
                arr.insert(0, rel);
            }
            // Issue 0457 — point at the sibling managed-patch file when there is
            // one. Relative to the INCLUDING file's directory, which is `.cargo/`
            // itself, so the bare basename is the whole path. Re-added each sync,
            // and dropped when the managed set empties, so a leaf that loses its
            // last generated dep does not keep an include to a deleted file.
            //
            // Issue 0463 — that last clause is load-bearing in a way 0457 did not
            // realise. It justified itself with "cargo ignores a missing include
            // SILENTLY"; on cargo 1.97.1 a missing include is a HARD error during
            // manifest parse, so an orphaned entry does not degrade the leaf, it
            // makes the leaf unreadable.
            //
            // The entry is therefore written ONLY when this leaf actually has a
            // host-specific row to put in the sidecar. Rows that are in-repo
            // (relative paths, identical in every checkout) stay inline in the
            // tracked config above, so a leaf with no `generated/` dep gets no
            // sidecar and no include at all, and resolves in a fresh clone with no
            // sync. What remains behind sync is exactly what sync alone can
            // produce — the ament-derived crates, which must not be in git.
            // `_require-leaf-includes` covers the leaves that do need it, saying
            // "run `nros sync`" before cargo says anything at all.
            if want_sidecar {
                arr.push(MANAGED_PATCH_FILE);
            }
            if arr.is_empty() {
                doc.as_table_mut().remove("include");
            }
        }
    }

    // Ensure [patch] then [patch.crates-io] tables exist.
    let patch_item = doc
        .as_table_mut()
        .entry("patch")
        .or_insert_with(|| Item::Table(Table::new()));
    let patch_tbl = patch_item
        .as_table_mut()
        .ok_or_else(|| eyre!("sync: [patch] is not a table"))?;
    patch_tbl.set_implicit(true);
    let cio_item = patch_tbl
        .entry("crates-io")
        .or_insert_with(|| Item::Table(Table::new()));
    let cio = cio_item
        .as_table_mut()
        .ok_or_else(|| eyre!("sync: [patch.crates-io] is not a table"))?;

    // Evict prior nros-managed keys (preserve user keys + their decor).
    //
    // Issue 0457 — this is now a MIGRATION as well as a refresh: the managed
    // set is written to the sibling `nros-managed-patch.toml`, so any tagged
    // key still sitting in `config.toml` was put there by an older sync and
    // must go, or the leaf would carry the same patch twice (and the tracked
    // file would keep churning, which is the whole point of the split).
    let stale: Vec<String> = cio
        .iter()
        .filter(|(_, v)| item_is_nros_managed(v))
        .map(|(k, _)| k.to_string())
        .collect();
    for k in stale {
        cio.remove(&k);
    }

    // Which rows live HERE, in the tracked config.
    //
    // Issue 0463 — the split is by ORIGIN, not by "sync wrote it". 0457 moved
    // the whole managed set to the sidecar, which stranded every leaf: the set
    // is mostly IN-REPO crates (`nros-log`, a board crate, `mps2-an385-pac` —
    // relative paths that are identical in every checkout), and a clone needs
    // those to resolve at all. Measured across the tree: 183 in-repo rows vs 88
    // `generated/` rows.
    //
    // Only the `generated/` rows are host-specific: those crates are built by
    // `nros sync` from the USER's ament install, so a committed row would name
    // a path no clone has — the rule that already keeps `generated/` itself and
    // the leaf `Cargo.lock` out of git. Those go to the sidecar; everything
    // else stays inline and tracked, stable across syncs.
    //
    // An out-of-tree consumer keeps EVERYTHING inline: #272 gives it no
    // `include`, and its config is its own to commit or ignore.
    let inline: Vec<(String, String)> = if sidecar {
        managed
            .iter()
            .filter(|(_, rel)| !is_generated_path(rel))
            .cloned()
            .collect()
    } else {
        managed.to_vec()
    };
    {
        let mut sorted = inline;
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        sorted.dedup_by(|a, b| a.0 == b.0);
        for (name, rel) in &sorted {
            let mut it = toml_edit::InlineTable::new();
            it.insert("path", Value::from(rel.as_str()));
            let mut item = value(Value::InlineTable(it));
            if let Some(v) = item.as_value_mut() {
                v.decor_mut().set_suffix(format!("  # {NROS_MANAGED_TAG}"));
            }
            cio.insert(name, item);
        }
    }

    // Drop emptied tables so an empty managed set leaves no bare header (0094 F).
    if cio.is_empty() {
        patch_tbl.remove("crates-io");
    }
    if patch_tbl.is_empty() {
        doc.as_table_mut().remove("patch");
    }

    Ok(doc.to_string())
}

/// Remove EVERY contiguous BEGIN..END region from `body` (including both
/// marker lines). Returns `body` unchanged if no markers found.
///
/// Issue 0094 case C — a prior crash or concurrent writer can leave more
/// than one managed block; strip them all so the next sync self-heals
/// instead of indefinitely carrying a stale duplicate.
fn strip_managed_block(body: &str) -> String {
    let mut out = body.to_string();
    while let Some(next) = strip_first_managed_block(&out) {
        out = next;
    }
    out
}

/// Remove the FIRST BEGIN..END region from `body`. Returns `None` when no
/// complete region is present (no BEGIN, or BEGIN without a following END).
fn strip_first_managed_block(body: &str) -> Option<String> {
    let begin_idx = body.find(BEGIN)?;
    let after_begin = begin_idx + BEGIN.len();
    let end_rel = body[after_begin..].find(END)?;
    let end_idx = after_begin + end_rel;
    let end_line_end = end_idx + END.len();
    // Consume the newline after END if present.
    let tail_start = if body[end_line_end..].starts_with('\n') {
        end_line_end + 1
    } else {
        end_line_end
    };
    let mut out = String::new();
    out.push_str(&body[..begin_idx]);
    // Drop a single trailing blank line above BEGIN if it was emitted as
    // a separator by a previous sync (keeps diffs minimal across re-runs).
    if out.ends_with("\n\n") {
        out.pop();
    }
    out.push_str(&body[tail_start..]);
    Some(out)
}

/// True iff `line` is a `[patch.crates-io]` table header, tolerating the
/// TOML-equivalent quoted form `[patch."crates-io"]` (or single-quoted) and
/// any trailing inline comment. Issue 0094 case A — cargo/toml_edit and hand
/// edits both occur, and the bare-`starts_with` match missed the quoted form,
/// causing a duplicate header to be emitted (which cargo rejects).
fn is_patch_crates_io_header(line: &str) -> bool {
    let t = line.trim_start();
    let Some(rest) = t.strip_prefix('[') else {
        return false;
    };
    let Some(close) = rest.find(']') else {
        return false;
    };
    let inner = &rest[..close];
    let segs: Vec<&str> = inner.split('.').collect();
    segs.len() == 2
        && strip_toml_key_quotes(segs[0].trim()) == "patch"
        && strip_toml_key_quotes(segs[1].trim()) == "crates-io"
}

/// Strip surrounding quotes from a TOML bare key wrapped in `"..."` or
/// `'...'`. Bare keys pass through unchanged.
fn strip_toml_key_quotes(key: &str) -> &str {
    let trimmed = key.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let first = bytes[0];
        let last = bytes[trimmed.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return &trimmed[1..trimmed.len() - 1];
        }
    }
    trimmed
}

// --- Check / freshness ---------------------------------------------------------

fn check_freshness(
    ws_root: &Path,
    build_root: &Path,
    scan: &[WsPkg],
    topo: &[String],
) -> Result<()> {
    let mut stale = false;
    for name in topo {
        let pkg = scan.iter().find(|p| &p.name == name).unwrap();
        let crate_root = build_root.join(name);
        let cargo = crate_root.join("Cargo.toml");
        if !cargo.is_file() {
            eprintln!(
                "sync --check: stale: {name} — no Cargo.toml at {}",
                cargo.display()
            );
            stale = true;
            continue;
        }
        let cargo_mt = std::fs::metadata(&cargo)?.modified()?;
        // #6218 — every interface folder, at whatever depth the package
        // groups them (`system/msg/`), not only `<pkg>/{msg,srv,action}`.
        for (_, d) in rosidl_codegen::interface_files::interface_dirs(&pkg.dir)? {
            for entry in std::fs::read_dir(d)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let mt = entry.metadata()?.modified()?;
                if mt > cargo_mt {
                    eprintln!(
                        "sync --check: stale: {name} — {} newer than generated crate",
                        entry
                            .path()
                            .strip_prefix(ws_root)
                            .unwrap_or(&entry.path())
                            .display()
                    );
                    stale = true;
                }
            }
        }
    }
    if stale {
        bail!("sync --check: some pkgs stale — run `nros configure` first.");
    }
    println!("sync --check: all good.");
    Ok(())
}

// =============================================================================
// Phase 210.F.3 — `nros ws {list,status,clean,doctor}` sibling subcommands.
// All dual-mode (single-pkg + colcon-style workspace), same detection as sync.
// =============================================================================

/// Run sync's scan+resolve step without codegen — for list/status/clean/
/// doctor. Returns the workspace root + scanned pkgs + the resolved
/// build_root. The optional `build_dir` arg defaults to `<ws_root>/build`.
/// The packages `nros list` prints for `workspace` (or the current
/// directory): `(name, kind, dir relative to the workspace)`.
pub(crate) fn package_rows(
    workspace: Option<&Path>,
) -> Result<Vec<(String, &'static str, PathBuf)>> {
    let (ws_root, scan, _) = scan_for_query(workspace, Path::new("build"))?;
    Ok(scan
        .iter()
        .map(|p| {
            let kind = match (p.is_msg_pkg, p.is_rust_pkg) {
                (true, true) => "msg+rust",
                (true, false) => "msg",
                (false, true) => "rust",
                (false, false) => "other",
            };
            let dir = p.dir.strip_prefix(&ws_root).unwrap_or(&p.dir).to_path_buf();
            (p.name.clone(), kind, dir)
        })
        .collect())
}

fn scan_for_query(
    workspace: Option<&Path>,
    build_dir: &Path,
) -> Result<(PathBuf, Vec<WsPkg>, PathBuf)> {
    scan_for_query_in(workspace, &[], build_dir)
}

/// [`scan_for_query`] over the caller's `--base-paths` (empty: the default
/// roots), through [`sync_layout`] like `nros sync` (issue 3121).
fn scan_for_query_in(
    workspace: Option<&Path>,
    base_paths: &[PathBuf],
    build_dir: &Path,
) -> Result<(PathBuf, Vec<WsPkg>, PathBuf)> {
    let ws_root: PathBuf = match workspace {
        Some(p) => std::fs::canonicalize(p).wrap_err_with(|| format!("ws: {}", p.display()))?,
        None => std::env::current_dir()?,
    };
    let mut scan = Vec::new();
    match sync_layout(&ws_root, base_paths, "ws")? {
        SyncLayout::SinglePkg => scan_one_pkg_dir(&ws_root, &mut scan)?,
        SyncLayout::Roots(roots) => scan_workspace(&ws_root, &roots, &mut scan)?,
    }
    let build_root = if build_dir.is_absolute() {
        build_dir.to_path_buf()
    } else {
        ws_root.join(build_dir)
    };
    Ok((ws_root, scan, build_root))
}

// --- list ---------------------------------------------------------------------

/// The `--json` schema of `nros list` (RFC-0133 D1, phase-569 W5c). Adding a
/// key keeps the version; removing or renaming one is a new version.
pub const LIST_SCHEMA: &str = "nros.list.v1";

/// One package, as `nros list --json` reports it.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct ListItem {
    /// The package's name.
    pub name: String,
    /// Its directory, relative to the workspace.
    pub path: String,
    /// `cargo`, `ros.<build_type>` or `ros`, as the table's third column.
    pub build_type: String,
}

fn run_list(args: ListArgs) -> Result<()> {
    if args.json || args.colcon_shape() {
        return run_list_colcon(&args);
    }
    // build_dir doesn't matter for list; use the default for the scan
    // helper's signature.
    let (ws_root, scan, _build_root) =
        scan_for_query(args.workspace.as_deref(), Path::new("build"))?;
    if scan.is_empty() {
        println!("ws list: no pkgs found.");
        return Ok(());
    }
    println!("ws list ({}):", ws_root.display());
    let mut kinds = (0usize, 0usize); // (msg, rust)
    for p in &scan {
        let kind = match (p.is_msg_pkg, p.is_rust_pkg) {
            (true, true) => "msg+rust",
            (true, false) => "msg",
            (false, true) => "rust",
            (false, false) => "other",
        };
        if p.is_msg_pkg {
            kinds.0 += 1;
        }
        if p.needs_patch_authority() {
            kinds.1 += 1;
        }
        println!(
            "  {kind:9}  {:24}  {}",
            p.name,
            p.dir.strip_prefix(&ws_root).unwrap_or(&p.dir).display()
        );
    }
    println!("ws list: {} msg, {} rust consumer", kinds.0, kinds.1);
    Ok(())
}

/// `nros list` with a `colcon list` flag: the packages `nros build` would
/// discover and select, in colcon's output shape.
///
/// Discovery is `nros build`'s ([`crate::builder::discover`]), not the sync
/// scan the plain listing uses, because the point of the colcon flags is that
/// `nros list --packages-up-to X` names exactly what `nros build
/// --packages-up-to X` builds.
// RFC-0117 D4 (phase-526 W3).
fn run_list_colcon(args: &ListArgs) -> Result<()> {
    use crate::builder::discover;
    let root: PathBuf = match &args.workspace {
        Some(p) => std::fs::canonicalize(p).wrap_err_with(|| format!("list: {}", p.display()))?,
        None => std::env::current_dir()?,
    };
    let members = discover::cargo_members_or_walk(&root);
    let sources = source_roots(&root, &args.selection.sources.base_paths)?;
    let found =
        discover::discover_in(&root, &sources, &members, None).map_err(|e| eyre::eyre!("{e}"))?;
    for w in &found.warnings {
        eprintln!("nros list: warning: {w}");
    }
    let found =
        discover::select(&found, &args.selection.selection()).map_err(|e| eyre::eyre!("{e}"))?;
    let mut items: Vec<ListItem> = found
        .packages
        .iter()
        .map(|p| ListItem {
            name: p.name.clone(),
            path: p
                .dir
                .strip_prefix(&root)
                .unwrap_or(&p.dir)
                .display()
                .to_string(),
            build_type: match (&p.build_type, found.cargo_only.contains(&p.dir)) {
                (_, true) => "cargo".to_string(),
                (Some(bt), false) => format!("ros.{bt}"),
                (None, false) => "ros".to_string(),
            },
        })
        .collect();
    if args.json {
        if !args.topological_order {
            items.sort_by(|a, b| a.name.cmp(&b.name));
        }
        return crate::cmd::frame::print_json(
            LIST_SCHEMA,
            "items",
            &items,
            &[("workspace", serde_json::json!(root))],
        );
    }
    let mut out: Vec<String> = Vec::new();
    for i in items {
        out.push(if args.names_only {
            i.name
        } else if args.paths_only {
            i.path
        } else {
            format!("{}\t{}\t({})", i.name, i.path, i.build_type)
        });
    }
    if !args.topological_order {
        // colcon sorts the printed lines, so `-p` is in path order and the
        // others in name order.
        out.sort();
    }
    for l in out {
        println!("{l}");
    }
    Ok(())
}

// --- status -------------------------------------------------------------------

fn run_status(args: StatusArgs) -> Result<()> {
    let (ws_root, mut scan, build_root) =
        scan_for_query(args.workspace.as_deref(), &args.build_dir)?;
    augment_rust_consumer_deps_via_path_deps(&mut scan)?;
    let (msg_pkgs, _) = codegen_set(&scan);
    if msg_pkgs.is_empty() {
        println!("ws status: no msg pkgs.");
        return Ok(());
    }
    let mut up_to_date = 0;
    let mut stale = 0;
    let mut missing = 0;
    for pkg in &msg_pkgs {
        let crate_root = build_root.join(&pkg.name);
        let cargo = crate_root.join("Cargo.toml");
        if !cargo.is_file() {
            missing += 1;
            continue;
        }
        let cargo_mt = match std::fs::metadata(&cargo).and_then(|m| m.modified()) {
            Ok(t) => t,
            Err(_) => {
                missing += 1;
                continue;
            }
        };
        let mut pkg_stale = false;
        // #6218 — the same interface folders `sync --check` reads.
        for (_, d) in rosidl_codegen::interface_files::interface_dirs(&pkg.dir)? {
            for e in std::fs::read_dir(d)?.flatten() {
                if e.file_type().map(|t| t.is_file()).unwrap_or(false)
                    && let Ok(mt) = e.metadata().and_then(|m| m.modified())
                    && mt > cargo_mt
                {
                    pkg_stale = true;
                    break;
                }
            }
            if pkg_stale {
                break;
            }
        }
        if pkg_stale {
            stale += 1;
        } else {
            up_to_date += 1;
        }
    }
    let _ = ws_root;
    println!(
        "ws status: {up_to_date} up-to-date, {stale} stale, {missing} missing \
         (of {} msg pkgs)",
        msg_pkgs.len()
    );
    Ok(())
}

// --- clean --------------------------------------------------------------------

fn run_clean(args: CleanArgs) -> Result<()> {
    let (ws_root, scan, build_root) = scan_for_query(args.workspace.as_deref(), &args.build_dir)?;
    let gen_dir = build_root;
    if gen_dir.is_dir() {
        if args.dry_run {
            println!("ws clean: WOULD rm -rf {}", gen_dir.display());
        } else {
            std::fs::remove_dir_all(&gen_dir)
                .wrap_err_with(|| format!("ws clean: rm {}", gen_dir.display()))?;
            println!("ws clean: removed {}", gen_dir.display());
        }
    } else {
        println!("ws clean: {} not present, skip", gen_dir.display());
    }
    // Phase 265 — strip the auto-managed `[patch.crates-io]` entries from every Rust
    // consumer's patch-authority `.cargo/config.toml` (the patch now lives there, not
    // the Cargo.toml). User keys (a hand `libc` patch) + `[target]`/`[env]` are kept.
    let rust_consumers: Vec<&WsPkg> = scan.iter().filter(|p| p.is_rust_pkg).collect();
    let mut authorities: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for c in &rust_consumers {
        if let Ok(a) = find_patch_authority(&c.dir, &ws_root) {
            authorities.insert(a);
        }
    }
    for authority in authorities {
        let cfg = authority
            .parent()
            .unwrap_or(&authority)
            .join(".cargo/config.toml");
        let body = match std::fs::read_to_string(&cfg) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if !body.contains(NROS_MANAGED_TAG) {
            continue;
        }
        if args.dry_run {
            println!(
                "ws clean: WOULD strip managed patches from {}",
                cfg.display()
            );
            continue;
        }
        // Re-render with an empty managed set + no include → evicts every
        // nros-managed key AND the W9 central-patch include entry; drops an
        // emptied table/array; preserves user content.
        let cleaned = render_patch_config(&body, &[], None)
            .wrap_err_with(|| format!("ws clean: edit {}", cfg.display()))?;
        // Issue 0498 — cargo may be reading this config; a truncated
        // `.cargo/config.toml` is a manifest-parse error four frames deep.
        atomic_write(&cfg, &cleaned)
            .wrap_err_with(|| format!("ws clean: write {}", cfg.display()))?;
        println!("ws clean: stripped managed patches from {}", cfg.display());
    }
    Ok(())
}

// --- doctor -------------------------------------------------------------------

fn run_doctor(args: DoctorArgs) -> Result<()> {
    let (ws_root, scan, build_root) = scan_for_query(args.workspace.as_deref(), &args.build_dir)?;
    let mut warnings = 0;
    println!("ws doctor ({})", ws_root.display());
    for pkg in &scan {
        // (a) package.xml well-formed?
        let body = match std::fs::read_to_string(&pkg.manifest) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("  ✗ {}: package.xml read error: {e}", pkg.name);
                warnings += 1;
                continue;
            }
        };
        // (b) msg pkg without member_of_group=rosidl_interface_packages
        let has_iface_group = body.contains("rosidl_interface_packages");
        let has_msg_dirs = rosidl_codegen::interface_files::has_interface_files(&pkg.dir);
        if has_msg_dirs && !has_iface_group {
            eprintln!(
                "  ⚠ {}: has msg/srv/action dirs but pkg.xml lacks \
                 <member_of_group>rosidl_interface_packages</member_of_group> \
                 — upstream colcon won't classify it as an interface pkg",
                pkg.name
            );
            warnings += 1;
        }
        // (c) rust consumer: is the patch authority config sane?
        if pkg.needs_patch_authority() {
            match find_patch_authority(&pkg.dir, &ws_root) {
                Ok(a) => {
                    let cfg = a
                        .parent()
                        .map(|d| d.join(".cargo/config.toml"))
                        .unwrap_or_default();
                    let body = std::fs::read_to_string(&cfg).unwrap_or_default();
                    if !body.contains(NROS_MANAGED_TAG) {
                        eprintln!(
                            "  ⚠ {}: no nros-managed [patch.crates-io] entries in \
                             patch authority config ({}). Run `nros configure`.",
                            pkg.name,
                            cfg.display()
                        );
                        warnings += 1;
                    }
                }
                Err(e) => {
                    eprintln!("  ⚠ {}: patch authority resolve failed: {e}", pkg.name);
                    warnings += 1;
                }
            }
        }
    }
    // (d) stale msg pkgs (same logic as status).
    let _ = build_root;
    if warnings == 0 {
        println!("ws doctor: no issues.");
    } else {
        println!("ws doctor: {warnings} warning(s).");
    }
    Ok(())
}
// =============================================================================
// Phase 210.D.1 regression tests — `[patch.crates-io]` dedup writer.
// =============================================================================

/// Issue 1861 — the synthesised prefix REGISTERS each package the way an
/// installed one does, so a resolver that asks `ament_index` finds it.
#[cfg(all(test, unix))]
mod synth_ament_prefix_tests {
    use super::*;

    #[test]
    fn every_linked_package_is_registered_in_the_resource_index() {
        let ws = tempfile::tempdir().unwrap();
        let pkg_dir = ws.path().join("secondary_node");
        std::fs::create_dir_all(pkg_dir.join("launch")).unwrap();
        let scan = vec![WsPkg {
            name: "secondary_node".into(),
            dir: pkg_dir.clone(),
            manifest: pkg_dir.join("package.xml"),
            is_msg_pkg: false,
            is_rust_pkg: false,
            deps: Vec::new(),
            is_patch_consumer: true,
        }];
        let (dir, value) = synth_ament_prefix(&scan).expect("one package linked");
        let prefix = dir.path();
        assert!(
            prefix
                .join("share/ament_index/resource_index/packages/secondary_node")
                .is_file(),
            "the package is registered"
        );
        assert!(prefix.join("share/secondary_node/launch").is_dir());
        assert!(
            value
                .to_string_lossy()
                .starts_with(&*prefix.to_string_lossy()),
            "the synthesised prefix is searched first"
        );
    }
}

// GitHub #6713 -- the facade's executor facts come from the sidecars the
// refresh makes current, so every refresh in `run_sync` is followed by the
// restate, and the restate never runs ahead of one.
#[cfg(test)]
mod executor_facts_order_tests {
    #[test]
    fn every_probe_refresh_in_sync_is_followed_by_the_executor_facts_restate() {
        let src = include_str!("ws.rs");
        let body = &src[src.find("fn run_sync(").expect("run_sync")..];
        let body = &body[..body.find("\n}\n").expect("run_sync's end")];
        let refreshes: Vec<usize> = body
            .match_indices("refresh_source_metadata(")
            .map(|(i, _)| i)
            .collect();
        let restates: Vec<usize> = body
            .match_indices("restate_facade_executor_facts(")
            .map(|(i, _)| i)
            .collect();
        assert!(
            !refreshes.is_empty(),
            "run_sync refreshes the probe sidecars"
        );
        assert_eq!(
            refreshes.len(),
            restates.len(),
            "one restate per refresh: {refreshes:?} vs {restates:?}"
        );
        for (r, s) in refreshes.iter().zip(&restates) {
            // The restate follows its refresh, before any later refresh.
            assert!(s > r, "the restate at {s} runs before the refresh at {r}");
        }
    }
}

#[cfg(test)]
mod per_image_bridge_config_tests {
    use super::remove_stale_per_image_bridge_configs;

    /// Issue 2062 — an image that stops overriding falls back to the bringup's
    /// file, so its old `nros-bridge.<image>.toml` goes; a kept image's file,
    /// the bringup's `nros-bridge.toml` and anything not of that shape stay.
    #[test]
    fn only_per_image_bridge_configs_no_image_keeps_are_removed() {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "nros-bridge.toml",
            "nros-bridge.lab.toml",
            "nros-bridge.old.toml",
            "nros-bridge.lab.toml.bak",
            "system.toml",
        ] {
            std::fs::write(d.path().join(f), "").unwrap();
        }
        remove_stale_per_image_bridge_configs(d.path(), &["lab".to_string()]);
        let mut left: Vec<String> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "nros-bridge.lab.toml",
                "nros-bridge.lab.toml.bak",
                "nros-bridge.toml",
                "system.toml"
            ]
        );
    }
}

#[cfg(test)]
mod system_toml_beside_code_tests {
    use super::system_toml_beside_code_warnings;

    /// phase-531 W2 — the warning names a `system.toml` beside a
    /// `Cargo.toml` or a `CMakeLists.txt`, the migration verb and the coming refusal,
    /// and says nothing about a bringup or a node package.
    #[test]
    fn warns_only_for_a_system_toml_beside_code() {
        let d = tempfile::tempdir().unwrap();
        let mk = |dir: &str, files: &[&str]| {
            let p = d.path().join(dir);
            std::fs::create_dir_all(&p).unwrap();
            for f in files {
                std::fs::write(p.join(f), "").unwrap();
            }
            p
        };
        let cargo_leaf = mk("cargo_leaf", &["Cargo.toml", "package.xml", "system.toml"]);
        let cmake_leaf = mk(
            "cmake_leaf",
            &["CMakeLists.txt", "package.xml", "system.toml"],
        );
        let bringup = mk("demo_bringup", &["package.xml", "system.toml"]);
        let node = mk("talker", &["Cargo.toml", "package.xml"]);
        let dirs = [
            cargo_leaf.as_path(),
            cmake_leaf.as_path(),
            bringup.as_path(),
            node.as_path(),
        ];
        let w = system_toml_beside_code_warnings(&dirs);
        assert_eq!(w.len(), 2, "{w:#?}");
        assert!(w[0].contains("cargo_leaf/system.toml"), "{}", w[0]);
        assert!(w[1].contains("cmake_leaf/system.toml"), "{}", w[1]);
        for line in &w {
            assert!(line.starts_with("sync: warning: "), "{line}");
            assert!(line.contains("nros configure --migrate"), "{line}");
            assert!(line.contains("refuses this layout"), "{line}");
        }
    }
}

#[cfg(test)]
mod staged_model_path_tests {
    use super::*;

    /// Issue 1460 — two resolves of one model must never share a staged file,
    /// and the staged name must stay beside the model (so the promotion is a
    /// same-directory rename) and must not read as a model to a suffix filter.
    #[test]
    fn two_resolves_of_one_model_stage_to_different_files() {
        let model = Path::new("/ws/build/nros/models/demo/multihost_robot1_model.yaml");
        let a = staged_model_path(model);
        let b = staged_model_path(model);
        assert_ne!(a, b, "two resolves share {}", a.display());
        for s in [&a, &b] {
            assert_eq!(s.parent(), model.parent());
            let name = s.file_name().unwrap().to_str().unwrap();
            assert!(
                name.starts_with("multihost_robot1_model.yaml.resolving."),
                "{name}"
            );
            assert!(
                !name.ends_with("_model.yaml") && !name.ends_with(".json"),
                "{name}"
            );
        }
    }
}

#[cfg(test)]
mod config_include_version_tests {
    use super::*;

    /// phase-367 W2 — the probe is skipped in-repo and KEPT for the external
    /// consumer it exists for (#272). Both arms, because skipping one is how a
    /// diagnostic gets deleted by an optimisation.
    #[test]
    fn cargo_version_warning_applies_only_outside_the_monorepo() {
        let repo = crate::abi_guard::find_monorepo_root(Path::new(env!("CARGO_MANIFEST_DIR")))
            .expect("these tests run inside the nano-ros checkout");
        assert!(
            !cargo_version_warning_applies(&repo),
            "an in-repo workspace pins its toolchain; the probe is 42% of a sync"
        );
        assert!(
            !cargo_version_warning_applies(&repo.join("examples/workspaces/mixed")),
            "a workspace nested in the checkout is still in-repo"
        );

        let outside = tempfile::tempdir().expect("tempdir");
        assert!(
            cargo_version_warning_applies(outside.path()),
            "an out-of-tree consumer is exactly who #272's warning is for — \
             skipping it there would delete the diagnostic"
        );
    }

    #[test]
    fn parses_minor_from_cargo_version_line() {
        assert_eq!(parse_cargo_minor("cargo 1.96.0 (abc 2026-01-01)"), Some(96));
        assert_eq!(parse_cargo_minor("cargo 1.93.0"), Some(93));
        assert_eq!(
            parse_cargo_minor("cargo 1.90.1 (deadbeef 2025-06-01)"),
            Some(90)
        );
    }

    #[test]
    fn unrecognised_version_line_parses_to_none() {
        assert_eq!(parse_cargo_minor(""), None);
        assert_eq!(parse_cargo_minor("cargo"), None);
        assert_eq!(parse_cargo_minor("cargo weird-build"), None);
    }

    #[test]
    fn stable_boundary_is_1_93() {
        // The warn gate: < 93 warns, >= 93 stays quiet. Lock the boundary so a
        // refactor can't silently move it off the actual stabilization release.
        assert_eq!(CONFIG_INCLUDE_STABLE_MINOR, 93);
        assert!(parse_cargo_minor("cargo 1.92.0").unwrap() < CONFIG_INCLUDE_STABLE_MINOR);
        assert!(parse_cargo_minor("cargo 1.93.0").unwrap() >= CONFIG_INCLUDE_STABLE_MINOR);
    }
}

#[cfg(test)]
mod launch_resolver_tests {
    use super::*;
    use crate::orchestration::model_location::{
        LAUNCH_RESOLVER, LaunchResolverLadder, launch_resolver_from,
    };

    fn touch(path: &std::path::Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
    }

    /// The ladder `nros sync` asks (`launch_resolver_bin_for_exe`), with every
    /// input stated and NO store, so the real `~/.nros` cannot answer.
    fn resolver_from(
        exe: &std::path::Path,
        explicit: Option<std::path::PathBuf>,
        own_root: Option<std::path::PathBuf>,
    ) -> Option<std::path::PathBuf> {
        launch_resolver_from(&LaunchResolverLadder {
            explicit,
            near: Some(exe),
            own_checkout: own_root,
            beside: exe.parent(),
            store: None,
        })
    }

    fn mark_checkout(root: &std::path::Path) {
        touch(&root.join(nros_launcher::checkout::MONOREPO_MARKER));
    }

    /// Issue 2205 — the refusal names every rung the lookup tried, with the
    /// path each would have answered, and the override for a binary the
    /// ladder cannot find on its own. It used to name one rung ("not next to
    /// the `nros` binary").
    #[test]
    fn a_missing_resolver_names_every_rung_it_tried() {
        use crate::orchestration::model_location::launch_resolver_missing_help;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        mark_checkout(&root);
        let exe = tmp.path().join("cli-target/release/nros");
        touch(&exe);
        let store = tmp.path().join("store");
        let ladder = LaunchResolverLadder {
            explicit: None,
            near: Some(&exe),
            own_checkout: Some(root.clone()),
            beside: exe.parent(),
            store: Some(store.clone()),
        };
        assert_eq!(launch_resolver_from(&ladder), None);
        let help = launch_resolver_missing_help(&ladder);
        for path in [
            crate::orchestration::model_location::launch_resolver_in_checkout(&root),
            exe.parent().unwrap().join(LAUNCH_RESOLVER),
            store.join("bin").join(LAUNCH_RESOLVER),
        ] {
            assert!(help.contains(&path.display().to_string()), "{help}");
        }
        assert!(help.contains("$NROS_LAUNCH_RESOLVE"), "{help}");
        assert!(help.contains("export NROS_LAUNCH_RESOLVE="), "{help}");
        assert!(help.contains("./scripts/bootstrap.sh"), "{help}");
        assert!(help.contains("scripts/install.sh"), "{help}");
    }

    /// Installed layout: the helper sits beside the `nros` binary.
    #[test]
    fn finds_the_helper_beside_the_nros_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin").join("nros");
        touch(&exe);
        let helper = tmp.path().join("bin").join(LAUNCH_RESOLVER);
        touch(&helper);

        assert_eq!(resolver_from(&exe, None, None), Some(helper));
    }

    /// Per-checkout layout: `nros` is at `packages/cli/target/release/nros`,
    /// but the helper is its OWN cargo workspace, so it lands under
    /// `packages/cli/nros-launch-resolve/target/release/` instead. Found via
    /// the binary's own root and via the walk-up, matching `nros_cli_bin()`.
    #[test]
    fn finds_the_in_tree_helper_by_own_root_and_by_walk_up() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let exe = root
            .join("packages")
            .join("cli")
            .join("target")
            .join("release")
            .join("nros");
        touch(&exe);
        let helper = root
            .join("packages")
            .join("cli")
            .join(LAUNCH_RESOLVER)
            .join("target")
            .join("release")
            .join(LAUNCH_RESOLVER);
        touch(&helper);
        mark_checkout(root);

        assert_eq!(
            resolver_from(&exe, None, Some(root.to_path_buf())),
            Some(helper.clone()),
            "the binary's own root should locate the per-checkout helper"
        );
        assert_eq!(
            resolver_from(&exe, None, None),
            Some(helper),
            "and the walk-up should find it on its own"
        );
    }

    /// issue 1641 — a worktree's CLI uses the worktree's resolver, even when the
    /// PARENT checkout is the own-root fallback. Built in the NESTED shape
    /// agent worktrees actually have (`<main>/.claude/worktrees/<id>`), where the
    /// parent's root is a strict prefix of the worktree's (issue 1391).
    #[test]
    fn a_worktree_cli_does_not_borrow_the_parents_resolver() {
        let tmp = tempfile::tempdir().unwrap();
        let in_tree = |root: &std::path::Path| {
            root.join("packages")
                .join("cli")
                .join(LAUNCH_RESOLVER)
                .join("target")
                .join("release")
                .join(LAUNCH_RESOLVER)
        };
        let parent = tmp.path().join("main");
        let worktree = parent.join(".claude").join("worktrees").join("x");
        touch(&in_tree(&parent));
        touch(&in_tree(&worktree));
        mark_checkout(&parent);
        mark_checkout(&worktree);
        let exe = worktree
            .join("packages")
            .join("cli")
            .join("target")
            .join("release")
            .join("nros");
        touch(&exe);

        assert_eq!(
            resolver_from(&exe, None, Some(parent.clone())),
            Some(in_tree(&worktree)),
            "the inherited parent must not outrank the running CLI's own checkout"
        );
    }

    /// The case the own-root rung exists for: a CLI whose target dir is in no
    /// checkout and ships no sibling resolver takes its own checkout's.
    #[test]
    fn an_out_of_tree_cli_takes_its_own_checkouts_resolver() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("sdk");
        let helper = checkout
            .join("packages")
            .join("cli")
            .join(LAUNCH_RESOLVER)
            .join("target")
            .join("release")
            .join(LAUNCH_RESOLVER);
        touch(&helper);
        let exe = tmp.path().join("opt").join("bin").join("nros");
        touch(&exe);

        assert_eq!(resolver_from(&exe, None, Some(checkout)), Some(helper));
    }

    /// A directory `find_monorepo_root` recognises — the real marker file.
    fn fake_checkout(root: &std::path::Path) -> std::path::PathBuf {
        touch(&root.join(nros_launcher::checkout::MONOREPO_MARKER));
        root.to_path_buf()
    }

    /// issue 1641 — `nros ws central-patch` from inside a worktree writes into
    /// the WORKTREE, even when the binary was built in the parent. Nested
    /// shape, as agent worktrees are.
    #[test]
    fn central_patch_from_a_worktree_does_not_write_into_the_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = fake_checkout(&tmp.path().join("main"));
        let worktree = fake_checkout(&parent.join(".claude").join("worktrees").join("x"));
        let cwd = worktree.join("examples");
        std::fs::create_dir_all(&cwd).unwrap();

        let got = central_patch_root(None, &cwd, Some(parent.clone())).unwrap();
        assert_eq!(
            got, worktree,
            "the write must land in the checkout cwd is in"
        );
        assert_ne!(got, parent);
    }

    #[test]
    fn central_patch_outside_every_checkout_takes_its_own_or_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let sdk = fake_checkout(&tmp.path().join("sdk"));
        let elsewhere = tmp.path().join("not-a-checkout");
        std::fs::create_dir_all(&elsewhere).unwrap();

        assert_eq!(
            central_patch_root(None, &elsewhere, Some(sdk.clone())).unwrap(),
            sdk
        );
        // It used to fall back to writing into `cwd` itself; now it refuses.
        let err = central_patch_root(None, &elsewhere, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--nano-ros-path"), "{err}");
        // An explicit path always wins, inside a checkout or not.
        assert_eq!(
            central_patch_root(Some(sdk.clone()), &elsewhere, None).unwrap(),
            sdk
        );
    }

    /// `$NROS_LAUNCH_RESOLVE` wins, mirroring `$NROS_CLI`; a non-existent
    /// override falls through instead of failing.
    #[test]
    fn env_override_wins_and_a_bad_one_falls_through() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin").join("nros");
        touch(&exe);
        let sibling = tmp.path().join("bin").join(LAUNCH_RESOLVER);
        touch(&sibling);
        let packaged = tmp.path().join("packaged").join(LAUNCH_RESOLVER);
        touch(&packaged);

        assert_eq!(
            resolver_from(&exe, Some(packaged.clone()), None),
            Some(packaged),
            "the override must win over the sibling"
        );
        assert_eq!(
            resolver_from(&exe, Some(tmp.path().join("nope")), None),
            Some(sibling),
            "a bad override must fall through to the normal search"
        );
    }

    /// Issue 0285, the property the whole fix exists for: resolution NEVER
    /// consults `$PATH`. A helper reachable only through PATH must not be
    /// found — that is exactly how an unrelated `play_launch` hijacked this
    /// call and took every platform's fixture build down with it.
    #[test]
    fn a_helper_only_on_path_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin").join("nros");
        touch(&exe);
        // Exists, but somewhere only PATH would reach.
        touch(
            &tmp.path()
                .join("usr")
                .join("local")
                .join("bin")
                .join(LAUNCH_RESOLVER),
        );

        assert_eq!(
            resolver_from(&exe, None, None),
            None,
            "a helper reachable only via PATH must NOT be used"
        );
    }

    /// issue 1641's rule, kept by the fold (issue 1850): a checkout that has
    /// not built its resolver falls to the STORE, never to another checkout's.
    #[test]
    fn an_unbuilt_checkout_takes_the_store_not_its_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("main");
        let worktree = parent.join(".claude").join("worktrees").join("x");
        mark_checkout(&parent);
        mark_checkout(&worktree);
        let parents = parent
            .join("packages/cli")
            .join(LAUNCH_RESOLVER)
            .join("target/release")
            .join(LAUNCH_RESOLVER);
        touch(&parents);
        // host-tool-path-ok: synthetic checkout under test — the layout is the fixture.
        let exe = worktree.join("packages/cli/target/release/nros");
        touch(&exe);
        let store = tmp.path().join("store");
        let stored = store.join("bin").join(LAUNCH_RESOLVER);
        touch(&stored);

        let got = launch_resolver_from(&LaunchResolverLadder {
            explicit: None,
            near: Some(&exe),
            own_checkout: Some(parent.clone()),
            beside: exe.parent(),
            store: Some(store),
        });
        assert_eq!(got, Some(stored));
    }

    /// No helper anywhere is a clean `None`, so the caller degrades to the
    /// committed model rather than failing the build.
    #[test]
    fn absent_helper_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin").join("nros");
        touch(&exe);
        assert_eq!(resolver_from(&exe, None, None), None);
    }
}

#[cfg(test)]
mod patch_block_tests {
    use super::*;

    /// `strip_managed_block` is a no-op when no BEGIN marker is present.
    #[test]
    fn strip_managed_block_noop_without_markers() {
        let body = "[package]\nname = \"x\"\n";
        assert_eq!(strip_managed_block(body), body);
    }

    fn wspkg(name: &str, is_msg: bool, is_rust: bool, is_consumer: bool) -> WsPkg {
        WsPkg {
            name: name.to_string(),
            dir: PathBuf::from(format!("/ws/{name}")),
            manifest: PathBuf::from(format!("/ws/{name}/package.xml")),
            is_msg_pkg: is_msg,
            is_rust_pkg: is_rust,
            deps: Vec::new(),
            is_patch_consumer: is_consumer,
        }
    }

    /// Phase-265 W5b — a Rust node that ALSO defines msgs (inline `msg/` dir,
    /// e.g. `native/custom-msg`) is still a patch consumer; the old
    /// `!is_msg_pkg` guard wrongly dropped it ("no Rust consumer pkgs").
    #[test]
    fn node_with_msg_dir_is_a_patch_consumer() {
        // is_rust + is_msg + consumer → needs an authority (the fix).
        assert!(wspkg("custom_msg", true, true, true).needs_patch_authority());
        // pure interface pkg (no source Cargo.toml) → excluded by is_rust.
        assert!(!wspkg("std_msgs", true, false, true).needs_patch_authority());
        // plain rust consumer → included.
        assert!(wspkg("talker", false, true, true).needs_patch_authority());
        // path-dep import target (Entry→Component walk) → not an authority.
        assert!(!wspkg("component", false, true, false).needs_patch_authority());
    }

    /// `cargo_dependency_names` collects keys across the three dep tables.
    #[test]
    fn cargo_dependency_names_spans_all_dep_tables() {
        let body = r#"
[dependencies]
std_msgs = "*"
nros = { path = "../nros" }
[build-dependencies]
cc = "1"
[dev-dependencies]
proptest = "1"
"#;
        let mut got = cargo_dependency_names(body);
        got.sort();
        assert_eq!(got, vec!["cc", "nros", "proptest", "std_msgs"]);
    }

    /// The closure keeps only seeds reachable through the emitted graph and
    /// drops a node's unconsumed self-crate. Hermetic: writes a tiny
    /// `generated/<crate>/Cargo.toml` graph under a temp build root.
    #[test]
    fn closure_excludes_unconsumed_self_crate() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // std_msgs depends on builtin_interfaces; the self-crate depends on
        // nothing emitted and is referenced by no one.
        for (c, deps) in [
            ("std_msgs", "builtin_interfaces = \"*\"\n"),
            ("builtin_interfaces", ""),
            ("native_rs_custom_msg", ""),
        ] {
            let dir = root.join(c);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[package]\nname = \"{c}\"\n\n[dependencies]\n{deps}"),
            )
            .unwrap();
        }
        let emitted = vec![
            "builtin_interfaces".to_string(),
            "native_rs_custom_msg".to_string(),
            "std_msgs".to_string(),
        ];
        // Seed with the consumer's `<depend>` (std_msgs only).
        let got = emitted_msg_dep_closure(&["std_msgs".to_string()], &emitted, root);
        assert_eq!(
            got,
            vec!["builtin_interfaces".to_string(), "std_msgs".to_string()],
            "closure must reach builtin_interfaces but exclude the unconsumed self-crate"
        );
    }

    /// Phase 220.E — consumer Cargo.toml scanner finds every
    /// `nros-*` / `nros` / `cyclonedds-sys` dep with a registry-style
    /// version (`"*"` or `{ version = "*", ... }`), even when other
    /// shapes appear in the same `[dependencies]` table. Path-style
    /// deps (no `version` key) are excluded.
    #[test]
    fn extract_consumer_registry_deps_basic() {
        let body = r#"
[package]
name = "demo"

[dependencies]
zephyr = "0.1"
log = "0.4"
nros = { version = "*", default-features = false }
nros-rmw-zenoh = { version = "*", optional = true }
nros-rmw-cyclonedds-sys = { path = "../foo/nros-rmw-cyclonedds-sys" }
std_msgs = { version = "*", default-features = false }
"#;
        let got = extract_consumer_registry_nros_deps(body);
        // nros + nros-rmw-zenoh recognized (registry).
        // nros-rmw-cyclonedds-sys EXCLUDED (path-only, no version key).
        // zephyr/log/std_msgs ignored (not in lookup table).
        assert_eq!(got, vec!["nros".to_string(), "nros-rmw-zenoh".to_string()]);
    }

    /// Bare-string version form `name = "*"` recognized.
    #[test]
    fn extract_consumer_registry_deps_bare_version() {
        let body = r#"
[dependencies]
nros-core = "*"
nros-serdes = "0.4"
"#;
        let got = extract_consumer_registry_nros_deps(body);
        assert_eq!(
            got,
            vec!["nros-core".to_string(), "nros-serdes".to_string()]
        );
    }

    /// Both `version` AND `path` is treated as registry-style (cargo
    /// workspace shape — version key wins for `[patch.crates-io]`
    /// matching purposes).
    #[test]
    fn extract_consumer_registry_deps_version_plus_path() {
        let body = r#"
[dependencies]
nros = { version = "0.4", path = "../api/nros" }
"#;
        let got = extract_consumer_registry_nros_deps(body);
        assert_eq!(got, vec!["nros".to_string()]);
    }

    /// Target-cfg-scoped `[target.<cfg>.dependencies]` tables are
    /// walked too — common shape for platform-specific deps.
    #[test]
    fn extract_consumer_registry_deps_target_cfg() {
        let body = r#"
[dependencies]
log = "0.4"

[target.'cfg(target_os = "linux")'.dependencies]
nros-rmw-zenoh = { version = "*" }
"#;
        let got = extract_consumer_registry_nros_deps(body);
        assert_eq!(got, vec!["nros-rmw-zenoh".to_string()]);
    }

    /// Issue 1265 -- the reader the leaf `[patch]` rows come from walks the same
    /// target tables. A cross-only leaf scopes its board to the target so its
    /// node lib host-builds for the metadata probe; reading only the top-level
    /// tables dropped the board's patch row and sent the cross build to
    /// crates.io.
    #[test]
    fn registry_style_dep_names_reads_target_cfg_tables() {
        let body = r#"
[dependencies]
nros = { version = "*", default-features = false }
std_msgs = { path = "generated/std_msgs" }

[target.'cfg(target_os = "none")'.dependencies]
nros-board-esp32-qemu = { version = "*" }
esp-hal = { version = "~1.0.0" }
"#;
        assert_eq!(
            registry_style_dep_names(body),
            vec![
                "esp-hal".to_string(),
                "nros".to_string(),
                "nros-board-esp32-qemu".to_string(),
            ]
        );
    }

    /// `cyclonedds-sys` lives under `packages/rmw/cyclonedds/` and is intentionally
    /// in the lookup table — it's the most common non-`nros-*`-prefixed
    /// runtime crate consumers reference registry-style.
    #[test]
    fn extract_consumer_registry_deps_cyclonedds_sys() {
        let body = r#"
[dependencies]
cyclonedds-sys = { version = "*" }
nros-foo-extension = { version = "*" }
"#;
        let got = extract_consumer_registry_nros_deps(body);
        // `cyclonedds-sys` in lookup, `nros-foo-extension` is not.
        assert_eq!(got, vec!["cyclonedds-sys".to_string()]);
    }

    /// Path-only deps (the canonical Phase 212 shape) produce an empty
    /// scan — no patch entries needed since cargo resolves them directly.
    #[test]
    fn extract_consumer_registry_deps_path_only_empty() {
        let body = r#"
[dependencies]
nros = { path = "../../../packages/api/nros" }
nros-rmw-zenoh = { path = "../../../packages/rmw/zenoh/nros-rmw-zenoh" }
"#;
        let got = extract_consumer_registry_nros_deps(body);
        assert!(got.is_empty(), "expected no registry deps, got: {got:?}");
    }

    /// issue 1512 — the two language-surface crates resolve to a patch row.
    ///
    /// A cargo-rooted C image (the shape the bare-metal mps2-an385 examples had
    /// until phase-553 gave that board a C start) names `nros-c` the way
    /// every Rust leaf names `nros`. Before this they were absent from the
    /// table, which `nros sync` reports as an unknown runtime crate and cargo
    /// then reports as `no matching package named 'nros-c' found` — two messages
    /// neither of which names the table.
    #[test]
    fn lookup_table_covers_language_surface_crates() {
        for (name, subpath) in [
            ("nros-c", "packages/api/nros-c"),
            ("nros-cpp", "packages/api/nros-cpp"),
        ] {
            assert!(
                is_managed_runtime_crate_name(name),
                "lookup table missing `{name}`"
            );
            assert_eq!(
                nros_crate_subpath(name),
                Some(subpath.to_string()),
                "`{name}` resolved to an unexpected subpath"
            );
        }
    }

    /// The lookup table covers every name the Phase 220 brief enumerates.
    #[test]
    fn lookup_table_covers_phase_220_e_minimum_set() {
        let must_have = [
            "nros",
            "nros-core",
            "nros-serdes",
            "nros-platform",
            "nros-platform-cffi",
            "nros-node",
            "nros-rmw",
            "nros-rmw-cffi",
            "nros-log",
            "nros-macros",
            "nros-rmw-zenoh",
            "nros-rmw-cyclonedds-sys",
            "nros-rmw-xrce-cffi",
            "cyclonedds-sys",
        ];
        for name in &must_have {
            assert!(
                is_managed_runtime_crate_name(name),
                "lookup table missing `{name}`"
            );
        }
    }

    /// Phase 277 W2.e — board crates (`packages/boards/*`) must resolve to a
    /// `[patch.crates-io]` path so `nros sync` can rewrite a scaffolded
    /// project's registry-style `nros-board-<x> = "*"` dep (W6 flips example
    /// board deps to registry-style). Board crates are NOT enumerated in the
    /// static [`nros_crate_path_lookup`] table — `is_managed_runtime_crate_name`
    /// / `nros_crate_subpath` recognize any `nros-board-`-prefixed name
    /// generically (RFC-0040 D-Q3) and derive `packages/boards/<name>`
    /// uniformly, since every current board crate's Cargo package name
    /// equals its directory name under `packages/boards/`. This test locks
    /// that resolution in for the concrete crates phase-277 cares about
    /// (verified against each crate's actual `Cargo.toml` `name =` field).
    #[test]
    fn board_crates_resolve_via_generic_fallback() {
        let boards = [
            "nros-board-linux",
            "nros-board-freertos",
            "nros-board-mps2-an385-freertos",
            "nros-board-threadx",
            "nros-board-threadx-qemu-riscv64",
            "nros-board-mps2-an385",
        ];
        for name in &boards {
            assert!(
                is_managed_runtime_crate_name(name),
                "board crate `{name}` not recognized as managed"
            );
            assert_eq!(
                nros_crate_subpath(name),
                Some(format!("packages/boards/{name}")),
                "board crate `{name}` resolved to an unexpected subpath"
            );
        }
    }

    /// Phase 277 W6 — the standalone-example manifest flip (path-dep →
    /// `version = "*"`) references three nros-owned crates that neither the
    /// pre-W6 static table nor the `nros-board-*` generic fallback covered:
    /// the critical-section support crate, the custom-transport driver crate,
    /// and the MPS2 PAC (a `packages/boards/` crate WITHOUT the `nros-board-`
    /// name prefix). Lock their table entries in so `nros sync` emits patch
    /// rows for them instead of the "unknown runtime crate" skip warning.
    #[test]
    fn lookup_table_covers_w6_example_flip_extras() {
        let extras = [
            (
                "nros-platform-critical-section",
                "packages/platform/nros-platform-critical-section",
            ),
            (
                "nros-transport-callbacks",
                "packages/rmw/transport-callbacks",
            ),
            ("mps2-an385-pac", "packages/boards/mps2-an385-pac"),
        ];
        for (name, subpath) in &extras {
            assert!(
                is_managed_runtime_crate_name(name),
                "lookup table missing `{name}`"
            );
            assert_eq!(
                nros_crate_subpath(name),
                Some((*subpath).to_string()),
                "`{name}` resolved to an unexpected subpath"
            );
        }
    }

    /// Issue 0094 case B — explicit dependency-table form
    /// `[dependencies.<name>]` (and target-scoped variants) must be scanned:
    /// a `version`-carrying entry needs a `[patch.crates-io]` path, a
    /// path-only entry does not.
    #[test]
    fn extract_consumer_registry_deps_explicit_table_form() {
        let body = r#"
[dependencies]
log = "0.4"

[dependencies.nros]
version = "*"
default-features = false

[dependencies.nros-rmw-zenoh]
path = "../rmw/zenoh/nros-rmw-zenoh"

[target.'cfg(target_os = "linux")'.dependencies.nros-core]
version = "*"
"#;
        let got = extract_consumer_registry_nros_deps(body);
        // nros + nros-core carry a version → registry → patched.
        // nros-rmw-zenoh is path-only → skipped.
        assert_eq!(got, vec!["nros".to_string(), "nros-core".to_string()]);
    }

    /// Issue 0094 case C — `strip_managed_block` removes EVERY managed
    /// region, not just the first, so a doubled block (from a prior crash
    /// or concurrent writer) is self-healed on the next sync.
    #[test]
    fn strip_managed_block_removes_all_blocks() {
        let body = format!(
            "[package]\nname = \"x\"\n\n{BEGIN}\nnros-core = {{ path = \"a\" }}\n{END}\n\n\
             {BEGIN}\nnros-serdes = {{ path = \"b\" }}\n{END}\n"
        );
        let out = strip_managed_block(&body);
        assert!(!out.contains(BEGIN), "leftover BEGIN marker:\n{out}");
        assert!(!out.contains(END), "leftover END marker:\n{out}");
        assert!(out.contains("name = \"x\""), "package head lost:\n{out}");
    }

    // --- phase-265: render_patch_config (.cargo/config.toml, toml_edit) ---

    fn mng(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(n, p)| (n.to_string(), p.to_string()))
            .collect()
    }

    /// Issue 0457 — the managed set lands in the SIDECAR file, and `config.toml`
    /// gains only the `include` that reaches it. An empty config must not come
    /// back carrying a `[patch.crates-io]` table at all: that table is what used
    /// to make a tracked config churn on every sync.
    #[test]
    fn config_writer_puts_managed_set_in_sidecar_not_config() {
        let managed = mng(&[
            ("nros-core", "../nros-core"),
            ("std_msgs", "generated/std_msgs"),
        ]);
        let out = render_patch_config("", &managed, None).unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        // Issue 0463 — the IN-REPO row stays here (a clone needs it to resolve);
        // only the `generated/` row, which is built per host, goes to the sidecar.
        let cio_here = doc["patch"]["crates-io"].as_table().unwrap();
        assert!(
            cio_here.get("nros-core").is_some(),
            "in-repo row must stay in config.toml:\n{out}"
        );
        assert!(
            cio_here.get("std_msgs").is_none(),
            "generated row must not stay in config.toml:\n{out}"
        );
        let inc: Vec<&str> = doc["include"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(inc, vec![MANAGED_PATCH_FILE], "include not wired:\n{out}");

        // The sidecar holds the entries, alphabetised, with no per-key tag
        // (the whole file is managed, so there is nothing to distinguish).
        let generated: Vec<(String, String)> = managed
            .iter()
            .filter(|(_, r)| is_generated_path(r))
            .cloned()
            .collect();
        let side = render_managed_patch_file(&generated);
        let sdoc: toml_edit::DocumentMut = side.parse().unwrap();
        let cio = sdoc["patch"]["crates-io"].as_table().unwrap();
        assert_eq!(
            cio.get("std_msgs").unwrap()["path"].as_str(),
            Some("generated/std_msgs")
        );
        let keys: Vec<&str> = cio.iter().map(|(k, _)| k).collect();
        assert_eq!(
            keys,
            vec!["std_msgs"],
            "sidecar holds only generated:\n{side}"
        );
    }

    /// Issue 0457 — an older sync wrote its managed keys straight into
    /// `config.toml`. Re-syncing must EVICT them (they now live in the sidecar)
    /// while leaving user keys alone, or the leaf carries each patch twice.
    #[test]
    fn config_writer_migrates_managed_keys_out_of_config() {
        let existing = "\
[patch.crates-io]
libc = { path = \"../../third-party/libc\" }
std_msgs = { path = \"generated/std_msgs\" }  # nros-managed
";
        let out = render_patch_config(existing, &mng(&[("std_msgs", "generated/std_msgs")]), None)
            .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        let cio = doc["patch"]["crates-io"].as_table().unwrap();
        assert!(
            cio.get("std_msgs").is_none(),
            "managed key not migrated out of config.toml:\n{out}"
        );
        assert_eq!(
            cio.get("libc").unwrap()["path"].as_str(),
            Some("../../third-party/libc"),
            "user key lost:\n{out}"
        );
    }

    /// Issue 0457 — no managed entries ⇒ no include to a file sync did not
    /// write. cargo HARD-ERRORS on a missing `include` (issue 0463), so a
    /// dangling one makes the leaf unparseable, not merely unpatched.
    #[test]
    fn config_writer_drops_sidecar_include_when_managed_set_empties() {
        let existing = format!("include = [\"{MANAGED_PATCH_FILE}\"]\n");
        let out = render_patch_config(&existing, &[], None).unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        assert!(
            doc.get("include").is_none(),
            "stale sidecar include kept:\n{out}"
        );
    }

    /// Build a fake nano-ros checkout with the trio crate manifests present.
    #[cfg(test)]
    fn fake_checkout() -> tempfile::TempDir {
        let nrp = tempfile::tempdir().unwrap();
        for name in CENTRAL_PATCH_CRATES {
            let d = nrp
                .path()
                .join(nros_crate_subpath(name).expect("trio in lookup table"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\n"),
            )
            .unwrap();
        }
        nrp
    }

    /// #272 — an OUT-OF-TREE consumer inlines the trio with ABSOLUTE paths and
    /// emits NO `include` line (which would otherwise silently drop on cargo
    /// < 1.93 / a wrong relative path / a missing central file).
    #[test]
    fn external_consumer_inlines_absolute_trio_no_include() {
        let nrp = fake_checkout();
        let central = write_central_patch_file(nrp.path()).unwrap();

        let ext = tempfile::tempdir().unwrap();
        let authority = ext.path().join("Cargo.toml");
        std::fs::write(&authority, "[package]\nname = \"consumer\"\n").unwrap();
        let build_root = ext.path().join("build");
        std::fs::create_dir_all(&build_root).unwrap();

        write_patch_block(
            &authority,
            &build_root,
            &[],
            Some(nrp.path()),
            &[],
            Some(&central),
            &HashSet::new(),
            &[],
        )
        .unwrap();

        let cfg = std::fs::read_to_string(ext.path().join(".cargo/config.toml")).unwrap();
        assert!(
            !cfg.contains("include"),
            "external must not use `include`:\n{cfg}"
        );
        let doc: toml_edit::DocumentMut = cfg.parse().unwrap();
        let cio = doc["patch"]["crates-io"].as_table().unwrap();
        for name in CENTRAL_PATCH_CRATES {
            let p = cio
                .get(name)
                .unwrap_or_else(|| panic!("trio `{name}` not inlined:\n{cfg}"))["path"]
                .as_str()
                .unwrap();
            assert!(
                std::path::Path::new(p).is_absolute(),
                "`{name}` path not absolute: {p}"
            );
        }
    }

    /// A leaf that names `nros-device` registry-style gets a per-leaf patch row
    /// for it, in-tree and out of tree alike, and the central file still holds
    /// only the universal trio: a central row would warn "patch was not used"
    /// in every leaf that does not use device ports.
    #[test]
    fn a_leaf_naming_nros_device_gets_its_own_patch_row_not_a_central_one() {
        let nrp = fake_checkout();
        let dev = nrp.path().join("packages/api/nros-device");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(
            dev.join("Cargo.toml"),
            "[package]\nname = \"nros-device\"\n",
        )
        .unwrap();
        let central = write_central_patch_file(nrp.path()).unwrap();
        let leaf_manifest = "[package]\nname = \"detector\"\n\n\
                             [dependencies]\nnros = \"*\"\nnros-device = \"*\"\n";
        let extras = extract_consumer_registry_nros_deps(leaf_manifest);
        assert!(
            extras.iter().any(|e| e == "nros-device"),
            "`nros-device` not read as a managed registry dep: {extras:?}"
        );

        let ext = tempfile::tempdir().unwrap();
        let in_tree = nrp.path().join("examples/detector");
        for (leaf_dir, absolute) in [(in_tree.as_path(), false), (ext.path(), true)] {
            std::fs::create_dir_all(leaf_dir).unwrap();
            let authority = leaf_dir.join("Cargo.toml");
            std::fs::write(&authority, leaf_manifest).unwrap();
            let build_root = leaf_dir.join("build");
            std::fs::create_dir_all(&build_root).unwrap();
            write_patch_block(
                &authority,
                &build_root,
                &[],
                Some(nrp.path()),
                &extras,
                Some(&central),
                &HashSet::new(),
                &[],
            )
            .unwrap();

            let cfg = std::fs::read_to_string(leaf_dir.join(".cargo/config.toml")).unwrap();
            let doc: toml_edit::DocumentMut = cfg.parse().unwrap();
            let row = doc["patch"]["crates-io"]
                .get("nros-device")
                .unwrap_or_else(|| panic!("no `nros-device` row:\n{cfg}"));
            let path = Path::new(row["path"].as_str().unwrap());
            assert_eq!(path.is_absolute(), absolute, "row path shape: {cfg}");
            let resolved = if absolute {
                path.to_path_buf()
            } else {
                leaf_dir.join(path)
            };
            assert_eq!(
                resolved.canonicalize().unwrap(),
                dev.canonicalize().unwrap(),
                "row does not reach the crate:\n{cfg}"
            );
        }

        let body = std::fs::read_to_string(&central).unwrap();
        assert!(
            !body.contains("nros-device"),
            "`nros-device` must not be central:\n{body}"
        );
    }

    /// #272 — an IN-TREE example leaf (under the checkout) keeps the relative
    /// `include` line and does NOT inline the trio (its config is committed).
    #[test]
    fn in_tree_leaf_uses_relative_include() {
        let nrp = fake_checkout();
        let central = write_central_patch_file(nrp.path()).unwrap();

        let authority = nrp.path().join("examples/foo/Cargo.toml");
        std::fs::create_dir_all(authority.parent().unwrap()).unwrap();
        std::fs::write(&authority, "[package]\nname = \"foo\"\n").unwrap();
        let build_root = nrp.path().join("build");
        std::fs::create_dir_all(&build_root).unwrap();

        write_patch_block(
            &authority,
            &build_root,
            &[],
            Some(nrp.path()),
            &[],
            Some(&central),
            &HashSet::new(),
            &[],
        )
        .unwrap();

        let cfg =
            std::fs::read_to_string(nrp.path().join("examples/foo/.cargo/config.toml")).unwrap();
        assert!(
            cfg.contains("include"),
            "in-tree leaf must use `include`:\n{cfg}"
        );
        let doc: toml_edit::DocumentMut = cfg.parse().unwrap();
        if let Some(cio) = doc
            .get("patch")
            .and_then(|p| p.get("crates-io"))
            .and_then(|c| c.as_table())
        {
            assert!(
                cio.get("nros").is_none(),
                "trio must be served by the include, not inlined:\n{cfg}"
            );
        }
    }

    #[test]
    fn config_writer_preserves_user_keys_and_sections() {
        // A hand `libc` patch + a [target] section must survive; libc stays UNtagged.
        let existing = "\
[target.thumbv7m-none-eabi]\n\
runner = \"qemu\"\n\n\
[patch.crates-io]\n\
libc = { path = \"../../third-party/nuttx/libc\" }\n";
        let out =
            render_patch_config(existing, &mng(&[("nros-core", "../nros-core")]), None).unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        assert!(doc.get("target").is_some(), "[target] lost:\n{out}");
        let cio = doc["patch"]["crates-io"].as_table().unwrap();
        assert!(cio.get("libc").is_some(), "user libc patch evicted:\n{out}");
        assert!(
            !item_is_nros_managed(cio.get("libc").unwrap()),
            "user libc wrongly tagged:\n{out}"
        );
        // Issue 0463 — an IN-REPO managed entry belongs here, tagged.
        assert!(
            item_is_nros_managed(cio.get("nros-core").expect("in-repo row kept")),
            "in-repo managed entry missing or untagged:\n{out}"
        );
    }

    #[test]
    fn config_writer_evicts_only_managed_on_resync() {
        // First sync, then re-sync with a DIFFERENT managed set: old managed keys gone,
        // a new one present, user key untouched.
        let existing = "[patch.crates-io]\nlibc = { path = \"x\" }\n";
        let s1 = render_patch_config(
            existing,
            &mng(&[
                ("std_msgs", "generated/std_msgs"),
                ("nros-core", "../nros-core"),
            ]),
            None,
        )
        .unwrap();
        // re-sync: std_msgs dropped (no longer generated), nros-serdes added.
        let s2 = render_patch_config(
            &s1,
            &mng(&[
                ("nros-core", "../nros-core"),
                ("nros-serdes", "../nros-serdes"),
            ]),
            None,
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = s2.parse().unwrap();
        let cio = doc["patch"]["crates-io"].as_table().unwrap();
        // Issue 0457 — config.toml keeps ONLY the user key across re-syncs; the
        // managed set (old and new alike) lives in the sidecar, which is why a
        // tracked config.toml no longer churns when the set moves.
        assert!(
            cio.get("std_msgs").is_none(),
            "stale managed std_msgs not evicted:\n{s2}"
        );
        assert!(
            cio.get("nros-serdes").is_some(),
            "in-repo managed entry must stay in config.toml:\n{s2}"
        );
        assert!(
            cio.get("libc").is_some(),
            "user libc lost on re-sync:\n{s2}"
        );
        // The host-specific part is what the sidecar carries.
        let side = render_managed_patch_file(&mng(&[("std_msgs", "generated/std_msgs")]));
        assert!(side.contains("std_msgs"), "generated row missing:\n{side}");
    }

    #[test]
    fn config_writer_idempotent() {
        let existing = "[patch.crates-io]\nlibc = { path = \"x\" }\n";
        let m = mng(&[
            ("nros-core", "../nros-core"),
            ("std_msgs", "generated/std_msgs"),
        ]);
        let a = render_patch_config(existing, &m, None).unwrap();
        let b = render_patch_config(&a, &m, None).unwrap();
        assert_eq!(a, b, "re-render not idempotent:\n--a--\n{a}\n--b--\n{b}");
    }

    #[test]
    fn config_writer_include_added_evicted_and_user_preserved() {
        // W9 option E — fresh config: include lands as a top-level array ahead
        // of the [patch.crates-io] table.
        let out = render_patch_config(
            "",
            &mng(&[("std_msgs", "generated/std_msgs")]),
            Some("../../../../nros-patch.toml"),
        )
        .unwrap();
        // Issue 0457 — the array now carries BOTH the central file and the
        // per-leaf sidecar; assert entry-wise rather than on the whole literal.
        let inc: Vec<String> = out.parse::<toml_edit::DocumentMut>().unwrap()["include"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            inc,
            vec!["../../../../nros-patch.toml", MANAGED_PATCH_FILE],
            "include missing or misordered:\n{out}"
        );
        assert!(out.parse::<toml_edit::DocumentMut>().is_ok());

        // Re-sync at a different depth re-points OUR entry, preserves a user one.
        let with_user = out.replace(
            "\"../../../../nros-patch.toml\",",
            "\"../../../../nros-patch.toml\", \"user.toml\",",
        );
        let repointed = render_patch_config(
            &with_user,
            &mng(&[("std_msgs", "generated/std_msgs")]),
            Some("../../nros-patch.toml"),
        )
        .unwrap();
        assert!(repointed.contains("\"../../nros-patch.toml\""));
        assert!(
            !repointed.contains("../../../../nros-patch.toml"),
            "stale include entry not evicted:\n{repointed}"
        );
        assert!(
            repointed.contains("\"user.toml\""),
            "user include entry lost:\n{repointed}"
        );

        // ws clean shape (no include) drops OUR entry; array with only user
        // entries survives; array left empty is removed entirely.
        let cleaned = render_patch_config(&repointed, &[], None).unwrap();
        assert!(!cleaned.contains("nros-patch.toml"));
        assert!(cleaned.contains("\"user.toml\""));
        let ours_only = render_patch_config("", &[], Some("../nros-patch.toml")).unwrap();
        let emptied = render_patch_config(&ours_only, &[], None).unwrap();
        assert!(
            !emptied.contains("include"),
            "emptied include array not removed:\n{emptied}"
        );
    }

    #[test]
    fn config_writer_empty_managed_removes_table() {
        // No managed entries + no user keys → [patch.crates-io] (and [patch]) removed (0094 F).
        let out = render_patch_config(
            "[patch.crates-io]\nnros-core = { path = \"x\" }  # nros-managed\n",
            &[],
            None,
        )
        .unwrap();
        assert!(
            !out.contains("[patch"),
            "empty managed left a patch table:\n{out}"
        );
    }

    #[test]
    fn migrate_strips_managed_block_and_empty_header() {
        // In-tree example shape: [patch.crates-io] holds ONLY the managed BEGIN/END
        // block → migration removes the block AND the now-empty header.
        let body = format!(
            "[package]\nname = \"x\"\n\n[dependencies]\nnros = \"*\"\n\n[patch.crates-io]\n{BEGIN}\n\
             # banner\nnros-core = {{ path = \"a\" }}\n{END}\n"
        );
        let out = strip_managed_patch_from_cargo(&body);
        assert!(
            !out.contains("[patch.crates-io]"),
            "empty patch header left:\n{out}"
        );
        assert!(
            !out.contains(BEGIN) && !out.contains(END),
            "markers left:\n{out}"
        );
        assert!(
            out.contains("name = \"x\"") && out.contains("nros = \"*\""),
            "manifest body lost:\n{out}"
        );
    }

    // GitHub #5311 -- a package its enclosing workspace EXCLUDES is its
    // own cargo root, so its patch rows go beside it, never into that
    // workspace's config (where every cargo command records them unused).
    #[test]
    fn an_excluded_package_is_its_own_patch_authority() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let write = |rel: &str, body: &str| {
            let p = ws.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"src/member\"]\nexclude = [\"src/placeholder\", \"vendor/\"]\n",
        );
        write("src/member/Cargo.toml", "[package]\nname = \"member\"\n");
        write(
            "src/placeholder/Cargo.toml",
            "[package]\nname = \"placeholder\"\n",
        );
        write("vendor/deep/x/Cargo.toml", "[package]\nname = \"x\"\n");

        let (a, by) = patch_authority_walk(&ws.join("src/member"), ws).unwrap();
        assert_eq!((a, by), (ws.join("Cargo.toml"), None));
        let (a, by) = patch_authority_walk(&ws.join("src/placeholder"), ws).unwrap();
        assert_eq!(a, ws.join("src/placeholder/Cargo.toml"));
        assert_eq!(by, Some(ws.join("Cargo.toml")));
        // An exclude entry is a path prefix: a package below it is excluded.
        let (a, _) = patch_authority_walk(&ws.join("vendor/deep/x"), ws).unwrap();
        assert_eq!(a, ws.join("vendor/deep/x/Cargo.toml"));
        // A sibling whose name merely STARTS like an excluded dir is not.
        assert!(!workspace_excludes(
            "[workspace]\nexclude = [\"src/place\"]\n",
            ws,
            &ws.join("src/placeholder")
        ));
    }

    // GitHub #5311 -- rows an earlier configure left in the excluding
    // workspace's config are removed; user rows stay.
    #[test]
    fn stale_managed_rows_leave_an_excluding_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join(".cargo")).unwrap();
        std::fs::write(ws.join("Cargo.toml"), "[workspace]\n").unwrap();
        let cfg = ws.join(".cargo/config.toml");
        std::fs::write(
            &cfg,
            "[patch.crates-io]\nnros = { path = \"/sdk/nros\" }  # nros-managed\nlibc = { path = \"/mine/libc\" }\n",
        )
        .unwrap();
        strip_managed_patch_rows(&ws.join("Cargo.toml")).unwrap();
        let after = std::fs::read_to_string(&cfg).unwrap();
        assert!(!after.contains("nros-managed"), "{after}");
        assert!(after.contains("libc"), "{after}");
        // Nothing managed: untouched.
        let before = after.clone();
        strip_managed_patch_rows(&ws.join("Cargo.toml")).unwrap();
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), before);
    }

    // GitHub #5311 -- an out-of-tree consumer's rows into the nano-ros
    // tree are absolute; its own generated rows stay relative.
    #[test]
    fn an_external_consumers_rows_into_the_sdk_are_absolute() {
        let mut rows = vec![
            (
                "nros-log".to_string(),
                "../../../../../opt/sdk/share/nano-ros/packages/core/nros-log".to_string(),
            ),
            (
                "std_msgs".to_string(),
                "build/nros/generated/std_msgs".to_string(),
            ),
            (
                "nros".to_string(),
                "/opt/sdk/share/nano-ros/packages/api/nros".to_string(),
            ),
        ];
        absolutize_rows_into(
            &mut rows,
            Path::new("/w/l4/src/autoware_si/x"),
            Path::new("/opt/sdk/share/nano-ros"),
        );
        assert_eq!(rows[0].1, "/opt/sdk/share/nano-ros/packages/core/nros-log");
        assert_eq!(rows[1].1, "build/nros/generated/std_msgs");
        assert_eq!(rows[2].1, "/opt/sdk/share/nano-ros/packages/api/nros");
    }

    #[test]
    fn migrate_keeps_user_patch_rows() {
        // A user (non-managed) patch row alongside the managed block: keep the row +
        // header, drop only the managed block.
        let body = format!(
            "[package]\nname = \"x\"\n\n[patch.crates-io]\nlibc = {{ path = \"z\" }}\n{BEGIN}\n\
             nros-core = {{ path = \"a\" }}\n{END}\n"
        );
        let out = strip_managed_patch_from_cargo(&body);
        assert!(
            out.contains("[patch.crates-io]"),
            "header wrongly dropped (had user row):\n{out}"
        );
        assert!(
            out.contains("libc = { path = \"z\" }"),
            "user row lost:\n{out}"
        );
        assert!(!out.contains(BEGIN), "managed block left:\n{out}");
    }

    #[test]
    fn config_writer_quoted_user_header_no_duplicate() {
        // Pre-existing quoted [patch."crates-io"] + user key → still ONE table via DOM
        // (0094 A immune by construction). Issue 0457: the managed entry goes to the
        // sidecar, so what this now guards is that the quoted user table survives
        // intact and un-duplicated — an out-of-tree consumer still merges in place.
        let existing = "[patch.\"crates-io\"]\nlibc = { path = \"x\" }\n";
        let out =
            render_patch_config(existing, &mng(&[("nros-core", "../nros-core")]), None).unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap(); // parses = no duplicate table
        let cio = doc["patch"]["crates-io"].as_table().unwrap();
        assert!(cio.get("libc").is_some(), "user key lost:\n{out}");
        assert!(
            cio.get("nros-core").is_some(),
            "in-repo managed entry must stay in config.toml:\n{out}"
        );

        // A leaf's `include` spelling no longer changes on sync AT ALL.
        //
        // It used to, and the mechanism was understood: `retain` evicts the
        // sync-managed entries and `insert(0, …)` puts the central one back;
        // toml_edit carries per-element decor, so whether the spacing survived
        // depended on whether anything survived retain. What that analysis
        // pinned was idempotence from each resulting state — not the states the
        // COMMITTED files are in. Tight input with a survivor was the uncovered
        // case, and it is what every tracked leaf actually holds, so a sync
        // rewrote 20 configs with a one-space difference: a permanently dirty
        // tree, a blocked rebase, and an invitation for `git add -u` to commit
        // sync output.
        //
        // The rule now is membership, not decor: if the array already says what
        // it should say, the document is not touched and the bytes are
        // identical. Both spellings are therefore stable, and the old
        // tight/spaced distinction is moot.
        let spaced_single = "include = [ \"../nros-patch.toml\"]\n";
        let only_managed =
            render_patch_config_with(spaced_single, &mng(&[]), Some("../nros-patch.toml"), false)
                .unwrap();
        assert!(
            only_managed.starts_with(spaced_single.trim_end()),
            "membership unchanged: sync must not renormalise the spelling:\n{only_managed}"
        );

        let spaced_pair = "include = [ \"../nros-patch.toml\", \"mine.toml\"]\n";
        let with_survivor =
            render_patch_config_with(spaced_pair, &mng(&[]), Some("../nros-patch.toml"), false)
                .unwrap();
        assert!(
            with_survivor.starts_with(spaced_pair.trim_end()),
            "a survivor keeps the array's decor, so this leaf never churns:\n{with_survivor}"
        );

        // The case the spacing analysis above did NOT cover, and the one every
        // committed leaf actually is: TIGHT input with a survivor. Feeding the
        // spaced form back proves idempotence from the spaced state only —
        // tight -> spaced is a one-way trip that happens exactly once per
        // clone, and it left 20 tracked configs permanently dirty after any
        // sync (blocking a rebase, and inviting `git add -u` to commit sync
        // output). Membership is unchanged here, so the bytes must be too.
        let tight = "include = [\"../nros-patch.toml\", \"mine.toml\"]\n";
        let unchanged =
            render_patch_config_with(tight, &mng(&[]), Some("../nros-patch.toml"), false).unwrap();
        assert!(
            unchanged.starts_with(tight.trim_end()),
            "membership unchanged, so the array must be byte-identical:\n  was: {tight}  now: {unchanged}"
        );

        // Same input, out-of-tree: merged in place, into the SAME quoted table.
        let ext = render_patch_config_with(
            existing,
            &mng(&[("nros-core", "../nros-core")]),
            None,
            false,
        )
        .unwrap();
        let edoc: toml_edit::DocumentMut = ext.parse().unwrap();
        let ecio = edoc["patch"]["crates-io"].as_table().unwrap();
        assert!(
            ecio.get("libc").is_some() && ecio.get("nros-core").is_some(),
            "external merge failed:\n{ext}"
        );
    }
}

// phase-341's `mod board_projection_tests` stood here — 15 tests over the
// per-leaf `.cargo/nros-board.toml` writer, its `include` bookkeeping and its
// conflict detector. All three are gone (phase-445 W6, RFC-0098 D1): the
// board's `cargo_config` reaches a leaf through `build/<image>/nros-cargo.toml`
// now, whose renderer is `builder::cargo_config` and whose tests live with it.

#[cfg(test)]
mod provenance_tests {
    // Issue 0320 — content-addressed staleness; the provenance tests themselves
    // live in `model_gate` now, this module keeps the narrowing guard's.
    use super::*;

    // The issue-0320 / issue-0427 provenance tests moved to
    // `crate::model_gate::tests` with the function (phase-460 W1).

    /// phase-327 W5 (issue 0368 F4) — the narrowing guard's decision table.
    /// A still-requested generated crate missing from the new entry set is a
    /// failed generation (refuse); a no-longer-requested one is a removed
    /// dependency (allow); runtime crates and user rows are out of scope.
    #[test]
    fn narrowing_guard_distinguishes_failed_generation_from_removed_dep() {
        let existing = r#"
[patch.crates-io]
libc = { path = "../../../third-party/nuttx/libc" }
example_interfaces = { path = "generated/example_interfaces" }  # nros-managed
action_msgs = { path = "generated/action_msgs" }  # nros-managed
std_msgs = { path = "generated/std_msgs" }  # nros-managed
nros-zephyr-build = { path = "../../packages/tooling/nros-zephyr-build" }  # nros-managed
"#;
        let requested: HashSet<String> = ["example_interfaces", "std_msgs", "rclcpp"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        // This run only produced std_msgs: example_interfaces (requested!)
        // would be dropped -> narrowing. action_msgs is absent from
        // `requested` -> legitimately removed, not flagged. The runtime
        // crate row (non-generated path) is never in scope, and the user's
        // own libc row (no decor) is invisible to the guard.
        let new_names: HashSet<&str> = ["std_msgs"].into_iter().collect();
        assert_eq!(
            narrowed_generated_entries(existing, &new_names, &requested),
            vec!["example_interfaces".to_string()]
        );

        // Full regeneration -> nothing narrowed.
        let full: HashSet<&str> = ["std_msgs", "example_interfaces"].into_iter().collect();
        assert!(narrowed_generated_entries(existing, &full, &requested).is_empty());

        // No existing managed block (fresh leaf) -> nothing to narrow.
        assert!(narrowed_generated_entries("", &new_names, &requested).is_empty());
    }
}

#[cfg(test)]
mod resolver_warnings_tests {
    use super::*;

    /// Issue 1372: the two entries are copied from a model the pinned resolver
    /// wrote for `derived-sched-tasks-cpp` with one promise raised above its timer
    /// (`min_rate_hz: 30` on a 10 Hz path). The warning is what `nros sync` now
    /// prints; the info beside it stays in the file.
    #[test]
    fn only_the_warnings_of_a_resolved_model_are_reported() {
        let dir = tempfile::TempDir::new().unwrap();
        let model = dir.path().join("system_model.yaml");
        std::fs::write(
            &model,
            "meta:\n  diagnostics:\n  \
             - 'system.launch.xml: [satisfiability] info: satisfiability analysis not run'\n  \
             - '[min-rate-mismatch] warning: publisher ''/op/status'' promises min_rate_hz 30 \
             on ''/status'', but the timers that drive it derive only 10.0000 Hz. (at \
             nodes./op.pub.status.min_rate_hz)'\nstructure: {}\n",
        )
        .unwrap();
        let got = resolver_warnings(&model);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("[min-rate-mismatch] warning:"),
            "{got:?}"
        );
        assert!(got[0].contains("min_rate_hz 30"), "{got:?}");

        std::fs::write(&model, "meta: {}\n").unwrap();
        assert!(resolver_warnings(&model).is_empty());
        assert!(resolver_warnings(&dir.path().join("absent.yaml")).is_empty());
    }
}

#[cfg(test)]
mod params_projection_tests {
    use super::*;

    /// Write a `system.toml` + model pair into a scratch dir and run the check.
    fn check(system_toml: &str, model_yaml: &str) -> Result<()> {
        let dir = tempfile::TempDir::new().unwrap();
        let sys = dir.path().join("system.toml");
        let model = dir.path().join("system_model.yaml");
        std::fs::write(&sys, system_toml).unwrap();
        std::fs::write(&model, model_yaml).unwrap();
        verify_params_projected(&model, &sys)
    }

    const DECLARING: &str = r#"
[[component]]
pkg = "c_param_talker_pkg"
class = "c_param_talker_pkg::Talker"
name = "c_params_param_talker"
params = { "an_int" = 42 }
"#;

    /// The projection happened: the node from that pkg carries params.
    #[test]
    fn projected_params_pass() {
        let model = r#"
meta:
  version: 1
structure:
  nodes:
    /param_talker:
      pkg: c_param_talker_pkg
      params:
        an_int: 42
"#;
        assert!(check(DECLARING, model).is_ok());
    }

    /// issue 0409 — the node EXISTS and has no params. The projection had a
    /// target and produced nothing: that is the silent data loss.
    #[test]
    fn dropped_params_are_rejected() {
        let model = r#"
meta:
  version: 1
structure:
  nodes:
    /param_talker:
      pkg: c_param_talker_pkg
"#;
        let err = check(DECLARING, model).unwrap_err().to_string();
        assert!(err.contains("did not project"), "unexpected error: {err}");
        assert!(
            err.contains("c_params_param_talker"),
            "must name the component: {err}"
        );
        assert!(
            err.contains("setup-launch-resolve"),
            "must give the remedy: {err}"
        );
    }

    /// A component absent from THIS variant is legitimate — and a correct
    /// resolver says so. The diagnostic is the evidence it looked.
    #[test]
    fn unbound_component_with_a_diagnostic_passes() {
        let model = r#"
meta:
  version: 1
  diagnostics:
  - "system config: [[component]] 'c_params_param_talker' declares params but has no matching launch node (absent in this variant?)"
structure:
  nodes:
    /other:
      pkg: some_other_pkg
"#;
        assert!(check(DECLARING, model).is_ok());
    }

    /// No node AND no diagnostic: nothing considered the declaration. That is
    /// the stale-resolver signature — it emits neither params nor diagnostics.
    #[test]
    fn unbound_without_a_diagnostic_is_rejected() {
        let model = r#"
meta:
  version: 1
structure:
  nodes:
    /other:
      pkg: some_other_pkg
"#;
        let err = check(DECLARING, model).unwrap_err().to_string();
        assert!(
            err.contains("no diagnostic explaining why"),
            "unexpected error: {err}"
        );
    }

    /// A bringup that declares no params is not this check's business.
    #[test]
    fn no_declarations_is_a_no_op() {
        let sys = r#"
[[component]]
pkg = "plain_pkg"
class = "plain_pkg::Talker"
name = "plain"
"#;
        assert!(check(sys, "meta:\n  version: 1\n").is_ok());
    }
}

// =============================================================================
// The search path and its shadowing report — phase-420 W6 (RFC-0087 D6)
// =============================================================================

#[cfg(test)]
mod search_path_tests {
    use super::*;
    use std::fs;

    fn provider_xml(name: &str, kind: &str, provides: &str) -> String {
        format!(
            r#"<?xml version="1.0"?>
<package format="3">
  <name>{name}</name>
  <version>0.0.0</version>
  <export>
    <nano_ros_provides kind="{kind}" name="{provides}"/>
  </export>
</package>"#
        )
    }

    fn write_provider(dir: &Path, name: &str, kind: &str, provides: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("package.xml"), provider_xml(name, kind, provides)).unwrap();
    }

    /// The whole path assembled the way the COMMAND assembles it, from a real
    /// `nros.toml` on disk: a third root, neither the nano-ros tree nor the
    /// workspace, is searched and its provider is selected by name.
    ///
    /// This is the wave's acceptance criterion, and the thing
    /// `serdes_resolver::tests::a_provider_in_the_user_workspace_reaches_the_default_search_path`
    /// deliberately could not reach — it proved the TWO-root case and said so.
    #[test]
    fn a_provider_in_a_third_configured_root_is_selected_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let nano_ros = tmp.path().join("nano-ros");
        let workspace = tmp.path().join("robot_ws");
        let third = tmp.path().join("elsewhere/nros-packages");
        fs::create_dir_all(&nano_ros).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        write_provider(&third.join("acme_rmw"), "acme_rmw", "rmw", "acme");
        fs::write(
            workspace.join("nros.toml"),
            format!("[workspace]\npackage_paths = [\"{}\"]\n", third.display()),
        )
        .unwrap();

        let path = provider_search_path_with(Some(&nano_ros), &workspace, &[])
            .expect("the search path assembles");
        assert_eq!(
            path.roots.iter().map(|r| r.origin).collect::<Vec<_>>(),
            vec![
                provider_scan::RootOrigin::NanoRosTree,
                provider_scan::RootOrigin::Workspace,
                provider_scan::RootOrigin::PackagePaths,
            ],
            "{:?}",
            path.roots,
        );

        let scan = provider_scan::scan_roots(&path.paths()).unwrap();
        let r = provider_scan::resolve_unique(&scan, "rmw", "acme")
            .expect("the out-of-repo provider resolves by name");
        assert_eq!(r.winner.package, "acme_rmw");
        assert_eq!(r.winner.root_index, 2);
    }

    /// Order decides a cross-root collision, end to end through the config
    /// file: the LATER root wins, and the loser is still in the scan so the
    /// report can name it.
    #[test]
    fn order_decides_a_cross_root_collision_through_the_config_file() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("ws");
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        fs::create_dir_all(&workspace).unwrap();
        write_provider(&first.join("p"), "from_first", "serdes", "flatbuf");
        write_provider(&second.join("p"), "from_second", "serdes", "flatbuf");
        fs::write(
            workspace.join("nros.toml"),
            format!(
                "[workspace]\npackage_paths = [\"{}\", \"{}\"]\n",
                first.display(),
                second.display()
            ),
        )
        .unwrap();

        let path = provider_search_path_with(None, &workspace, &[]).unwrap();
        let scan = provider_scan::scan_roots(&path.paths()).unwrap();
        let r = provider_scan::resolve_unique(&scan, "serdes", "flatbuf").unwrap();
        assert_eq!(r.winner.package, "from_second", "the later root wins");
        assert_eq!(
            r.shadowed
                .iter()
                .map(|p| p.package.as_str())
                .collect::<Vec<_>>(),
            vec!["from_first"],
        );
    }

    /// phase-527 W2d — `nros sync --base-paths` writes its index over the
    /// same root list every other verb uses: the underlay stays, and the
    /// flag's entries are the source tier.
    #[test]
    fn sync_base_paths_keep_the_underlay() {
        let tmp = tempfile::tempdir().unwrap();
        let nano = tmp.path().join("nano");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&nano).unwrap();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let base = [PathBuf::from("src")];
        let path = provider_roots_for_sync(&ws, &base, Some(&nano)).unwrap();
        assert_eq!(
            path.roots.iter().map(|r| r.origin).collect::<Vec<_>>(),
            vec![
                provider_scan::RootOrigin::NanoRosTree,
                provider_scan::RootOrigin::BasePaths
            ],
        );
        assert_eq!(
            path.roots[1].path,
            source_roots(&ws, &base).unwrap().roots[0].path,
            "the root `nros build --base-paths src` walks"
        );
        assert!(provider_roots_for_sync(&ws, &[PathBuf::from("nope")], Some(&nano)).is_err());
    }

    /// The report NAMES the hidden provider — on the winner's row, and again on
    /// the loser's own row so a reader scanning the flat list is not misled
    /// into using one that will never be selected.
    #[test]
    fn the_listing_names_the_provider_that_was_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let under = tmp.path().join("underlay");
        let over = tmp.path().join("overlay");
        write_provider(&under.join("shipped"), "shipped_zenoh", "rmw", "zenoh");
        write_provider(&over.join("patched"), "patched_zenoh", "rmw", "zenoh");

        let path = provider_scan::build_search_path(Some(&under), &over, &[], None);
        let scan = provider_scan::scan_roots(&path.paths()).unwrap();
        let shadowed = provider_scan::shadowing(&scan);
        let text = render_provider_listing(&path, &scan, None, &shadowed);

        assert!(
            text.contains("shadows  shipped_zenoh"),
            "the winner's row must say what it hid:\n{text}"
        );
        assert!(
            text.contains("shadowed by root[1]"),
            "and the loser's own row must say it lost, and to which root:\n{text}"
        );
        assert!(
            text.contains("1 contested provision(s), 1 package(s) shadowed"),
            "a reader who was not looking for shadowing still learns it happened:\n{text}"
        );
        assert!(
            !text.contains("AMBIGUOUS"),
            "a cross-root collision RESOLVES; only a same-root one is ambiguous:\n{text}"
        );
    }

    /// A same-root collision is reported as AMBIGUOUS rather than counted as
    /// shadowing: there is no winner to name, and `resolve_unique` refuses.
    #[test]
    fn a_same_root_collision_is_listed_as_ambiguous() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("one_root");
        write_provider(&root.join("a"), "acme_a", "rmw", "acme");
        write_provider(&root.join("b"), "acme_b", "rmw", "acme");

        let path = provider_scan::build_search_path(None, &root, &[], None);
        let scan = provider_scan::scan_roots(&path.paths()).unwrap();
        let shadowed = provider_scan::shadowing(&scan);
        let text = render_provider_listing(&path, &scan, None, &shadowed);

        assert!(text.contains("AMBIGUOUS rmw:acme"), "{text}");
        assert_eq!(
            text.matches("(AMBIGUOUS — see below)").count(),
            2,
            "BOTH rows of a tie are marked — there is no winner among them, so \
             singling one out would name a selection that will not happen:\n{text}"
        );
        assert!(
            !text.contains("Rename one"),
            "the message must not prescribe a rename: `board` `threadx` is \
             legitimately claimed twice in one root and separated by its \
             descriptor (phase-348 W2):\n{text}"
        );
        assert!(
            !text.contains("contested provision(s)"),
            "ambiguity is not shadowing — counting it as such would promise a \
             winner the build will refuse:\n{text}"
        );
    }

    /// A root that does not exist is REPORTED and not fatal. The listing marks
    /// it MISSING in place, keeping its index, so the reader can see that the
    /// root they configured contributed nothing — as distinct from being a root
    /// that holds no providers.
    #[test]
    fn a_nonexistent_configured_root_is_marked_missing_and_is_not_fatal() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("ws");
        let real = tmp.path().join("real");
        fs::create_dir_all(&workspace).unwrap();
        write_provider(&real.join("p"), "real_rmw", "rmw", "acme");
        fs::write(
            workspace.join("nros.toml"),
            format!(
                "[workspace]\npackage_paths = [\"{}/gone\", \"{}\"]\n",
                tmp.path().display(),
                real.display()
            ),
        )
        .unwrap();

        let path = provider_search_path_with(None, &workspace, &[])
            .expect("a missing root must not fail the assembly");
        assert_eq!(path.missing().len(), 1, "{:?}", path.roots);

        let scan = provider_scan::scan_roots(&path.paths())
            .expect("a missing root must not fail the scan");
        assert!(
            provider_scan::resolve_unique(&scan, "rmw", "acme").is_ok(),
            "the roots that ARE there still answer"
        );

        let text = render_provider_listing(&path, &scan, None, &provider_scan::shadowing(&scan));
        assert!(
            text.contains("MISSING — nothing scanned"),
            "a configured root that contributed nothing must say so:\n{text}"
        );
    }

    // ---- phase-445 W6: the two RETIRED include targets ---------------------

    /// Issue 0827's derived `[env]` sidecar and phase-341's board projection
    /// are gone (RFC-0098 D1). A config an older sync left behind still names
    /// them, and a missing include target is a HARD cargo error during manifest
    /// parse (issue 0463) — so the writer must EVICT both, not merely stop
    /// adding them.
    #[test]
    fn a_retired_include_target_is_evicted_on_the_next_sync() {
        for stale in ["nros-managed-env.toml", "nros-board.toml"] {
            let existing = format!("include = [\"{stale}\"]\n");
            let out = render_patch_config_with(&existing, &[], None, true).unwrap();
            assert!(!out.contains(stale), "stale include survived:\n{out}");
        }
        // A user's own include entry is not a retired one and survives.
        let out = render_patch_config_with("include = [\"mine.toml\"]\n", &[], None, true).unwrap();
        assert!(out.contains("mine.toml"), "{out}");
    }
}

#[cfg(test)]
mod retire_generated_root_tests {
    //! Issue 1404 — sync removes the generator's stale root, never an authored one.
    use super::*;

    #[test]
    fn a_generated_root_and_its_lock_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("Cargo.toml"),
            format!(
                "{} (phase-383 W3.a) — DO NOT EDIT.\n[workspace]\nmembers = [\"src/esp32_entry\"]\n",
                crate::builder::cargo_root::GENERATED_MARKER
            ),
        )
        .unwrap();
        std::fs::write(tmp.path().join("Cargo.lock"), "version = 4\n").unwrap();
        let gone = retire_generated_workspace_root(tmp.path()).unwrap();
        assert_eq!(gone, Some(tmp.path().join("Cargo.toml")));
        assert!(!tmp.path().join("Cargo.toml").exists());
        assert!(!tmp.path().join("Cargo.lock").exists());
    }

    /// The residue that stopped tier 2: a migrated leaf's sync-written config.
    #[test]
    fn a_leaf_era_settings_include_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".cargo");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        std::fs::write(
            &cfg,
            "include = [\"../../../../../nros-patch.toml\", \"../build/linux_cyclonedds/nros-cargo.toml\"]\n\
             \n[patch.crates-io]\n\
             nros-rmw-zenoh = { path = \"../x\" }  # nros-managed\n",
        )
        .unwrap();
        assert_eq!(
            retire_leaf_settings_include(tmp.path()).unwrap(),
            Some(cfg.clone())
        );
        let after = std::fs::read_to_string(&cfg).unwrap();
        assert!(!after.contains("nros-cargo.toml"), "{after}");
        assert!(
            after.contains("nros-patch.toml"),
            "sync's patch include stays: {after}"
        );
        assert!(after.contains("# nros-managed"), "patch rows stay: {after}");
        // A second run finds nothing to do.
        assert_eq!(retire_leaf_settings_include(tmp.path()).unwrap(), None);
    }

    #[test]
    fn a_config_without_a_settings_include_is_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".cargo");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        for body in [
            "include = [\"../nros-patch.toml\"]\n[build]\ntarget = \"x\"\n",
            "include = [\"../mine.toml\"]\n",
            "[patch.crates-io]\nlibc = { path = \"../libc\" }\n",
        ] {
            std::fs::write(&cfg, body).unwrap();
            assert_eq!(
                retire_leaf_settings_include(tmp.path()).unwrap(),
                None,
                "{body}"
            );
            assert_eq!(std::fs::read_to_string(&cfg).unwrap(), body);
        }
    }

    #[test]
    fn an_authored_workspace_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let authored = "[workspace]\nmembers = [\"src/a\"]\n";
        std::fs::write(tmp.path().join("Cargo.toml"), authored).unwrap();
        assert_eq!(retire_generated_workspace_root(tmp.path()).unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("Cargo.toml")).unwrap(),
            authored
        );
    }
}

// =============================================================================
// RFC-0104 D5 / issue 1780 — the generated-crate record and `nros build`'s check
// =============================================================================

// =============================================================================
// #6231 — the CMake runtime umbrella's patch table names its members' crates
// =============================================================================

#[cfg(test)]
mod umbrella_patch_tests {
    use super::*;
    use std::fs;

    fn krate(root: &Path, sub: &str, name: &str) {
        let d = root.join(sub);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\n"),
        )
        .unwrap();
    }

    /// A checkout holding the trio plus the crates a member may name.
    fn checkout(root: &Path) -> PathBuf {
        let nrp = root.join("nano-ros");
        krate(&nrp, "packages/api/nros", "nros");
        krate(&nrp, "packages/core/nros-core", "nros-core");
        krate(&nrp, "packages/core/nros-serdes", "nros-serdes");
        krate(&nrp, "packages/core/nros-log", "nros-log");
        krate(&nrp, "packages/core/nros-node", "nros-node");
        krate(&nrp, "packages/boards/nros-board-demo", "nros-board-demo");
        nrp
    }

    #[test]
    fn the_umbrella_table_names_every_nano_ros_crate_its_members_name() {
        let t = tempfile::tempdir().unwrap();
        let nrp = checkout(t.path());
        let ws = t.path().join("ws/src");
        // The member names nros-log and a board by version, and reaches a
        // workspace library by path that names nros-node by version.
        fs::create_dir_all(ws.join("node")).unwrap();
        fs::write(
            ws.join("node/Cargo.toml"),
            "[package]\nname = \"node\"\nversion = \"0.1.0\"\n[dependencies]\n\
             nros = { version = \"*\" }\nnros-log = { version = \"*\" }\n\
             nros-board-demo = \"*\"\nhelper = { path = \"../helper\" }\n",
        )
        .unwrap();
        fs::create_dir_all(ws.join("helper")).unwrap();
        fs::write(
            ws.join("helper/Cargo.toml"),
            "[package]\nname = \"helper\"\nversion = \"0.1.0\"\n[dependencies]\n\
             nros-node = { version = \"*\" }\n",
        )
        .unwrap();
        let body = umbrella_patch_body(&nrp, &[ws.join("node")]).unwrap();
        let nrp_c = nrp.canonicalize().unwrap();
        for (name, sub) in [
            ("nros", "packages/api/nros"),
            ("nros-core", "packages/core/nros-core"),
            ("nros-serdes", "packages/core/nros-serdes"),
            ("nros-log", "packages/core/nros-log"),
            ("nros-node", "packages/core/nros-node"),
            ("nros-board-demo", "packages/boards/nros-board-demo"),
        ] {
            let row = format!("{name} = {{ path = \"{}\" }}", nrp_c.join(sub).display());
            assert!(body.contains(&row), "missing `{row}`:\n{body}");
        }
        // One row per crate: the trio is not repeated.
        assert_eq!(body.matches("\nnros = ").count(), 1, "{body}");
    }

    #[test]
    fn with_no_members_the_umbrella_table_is_the_central_one() {
        // Negative control: nothing named, nothing added.
        let t = tempfile::tempdir().unwrap();
        let nrp = checkout(t.path());
        let nrp_c = nrp.canonicalize().unwrap();
        assert_eq!(
            umbrella_patch_body(&nrp, &[]).unwrap(),
            central_patch_body(&nrp_c)
        );
    }
}

#[cfg(test)]
mod generated_freshness_tests {
    use super::*;
    use rosidl_codegen::ament_stamp::Stamp;
    use std::fs;

    /// A colcon workspace with ONE workspace msg package, `my_msgs`, and a
    /// generated crate for it whose record is written from the CURRENT inputs —
    /// i.e. exactly what `nros sync` leaves behind. A workspace package resolves
    /// through the scan, so none of this depends on the host's ament install.
    fn synced_workspace(root: &Path) -> Vec<WsPkg> {
        let pkg = root.join("src/my_msgs");
        fs::create_dir_all(pkg.join("msg")).unwrap();
        fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>my_msgs</name><version>1.0.0</version>\
             <member_of_group>rosidl_interface_packages</member_of_group></package>\n",
        )
        .unwrap();
        fs::write(pkg.join("msg/Foo.msg"), "int32 a\n").unwrap();

        let out = root.join("generated/my_msgs");
        fs::create_dir_all(&out).unwrap();
        fs::write(
            out.join("Cargo.toml"),
            "[package]\nname = \"my_msgs\"\nversion = \"0.0.0\"\n\
             [package.metadata.nros]\nament_version = \"1.0.0\"\n",
        )
        .unwrap();
        // A sibling sync also writes that is NOT a message crate: never checked.
        let facade = root.join("generated/nros-derived");
        fs::create_dir_all(&facade).unwrap();
        fs::write(facade.join("Cargo.toml"), "[package]\nname = \"sel\"\n").unwrap();

        let (_, scan, _) = scan_for_query(Some(root), Path::new("generated")).unwrap();
        {
            let lookup = ament_lookup(&scan, None);
            Stamp::current(
                "my_msgs",
                &pkg,
                &generation_config_files(&pkg, root),
                &lookup,
            )
            .unwrap()
            .write(&Stamp::path_in(&out))
            .unwrap();
        }
        scan
    }

    fn moved_in(root: &Path, scan: &[WsPkg]) -> (Vec<MovedGenerated>, Vec<String>) {
        moved_generated(root, &root.join("generated"), scan, None).unwrap()
    }

    #[test]
    fn a_fresh_record_reports_nothing() {
        // Negative control: the same tree, untouched since "sync", is current.
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        let (moved, unresolved) = moved_in(t.path(), &scan);
        assert!(moved.is_empty(), "{moved:?}");
        assert!(unresolved.is_empty(), "{unresolved:?}");
    }

    #[test]
    fn an_interface_change_with_an_old_mtime_is_reported_as_moved() {
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        let msg = t.path().join("src/my_msgs/msg/Foo.msg");
        fs::write(&msg, "int32 a\nint32 m2_extra\n").unwrap();
        // The `.deb` shape: NEW content under an OLD mtime. A content record
        // still sees it; an mtime edge would not.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_577_836_800);
        fs::File::options()
            .write(true)
            .open(&msg)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let (moved, _) = moved_in(t.path(), &scan);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert_eq!(moved[0].package, "my_msgs");
        assert!(
            moved[0].reason.contains("ament inputs moved"),
            "{}",
            moved[0].reason
        );
    }

    #[test]
    fn a_package_xml_bump_is_reported_as_moved() {
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        let pxml = t.path().join("src/my_msgs/package.xml");
        let body = fs::read_to_string(&pxml).unwrap().replace("1.0.0", "1.0.1");
        fs::write(&pxml, body).unwrap();
        let (moved, _) = moved_in(t.path(), &scan);
        let names: Vec<&str> = moved.iter().map(|m| m.package.as_str()).collect();
        assert_eq!(names, ["my_msgs"]);
    }

    #[test]
    fn a_crate_with_no_record_is_reported() {
        // Generated before RFC-0104 D5: nothing says it is current.
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        fs::remove_file(Stamp::path_in(&t.path().join("generated/my_msgs"))).unwrap();
        let (moved, _) = moved_in(t.path(), &scan);
        assert_eq!(moved.len(), 1);
        assert!(moved[0].reason.contains("no record"), "{}", moved[0].reason);
    }

    #[test]
    fn a_crate_generated_by_another_toolchain_is_reported() {
        // Issue 1825 — a user project's pin moved from toolchain A to B. Same
        // ament inputs, same codegen VERSION (two releases can share one), so the
        // only difference is the emitter. `nros build` under B must regenerate,
        // not compile A's output; before the `emitter` field it read as current.
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        let record = Stamp::path_in(&t.path().join("generated/my_msgs"));
        let by_b = Stamp::read(&record).unwrap();
        Stamp {
            emitter: "a".repeat(64),
            ..by_b.clone()
        }
        .write(&record)
        .unwrap();
        let (moved, _) = moved_in(t.path(), &scan);
        let names: Vec<&str> = moved.iter().map(|m| m.package.as_str()).collect();
        assert_eq!(names, ["my_msgs"], "{moved:?}");
        assert!(
            moved[0].reason.contains("different emitter"),
            "{}",
            moved[0].reason
        );
        // Negative control: B's own record is current.
        by_b.write(&record).unwrap();
        assert!(moved_in(t.path(), &scan).0.is_empty());
    }

    #[test]
    fn an_unresolvable_crate_is_listed_apart_never_counted_fresh() {
        // A crate whose package this host no longer resolves cannot be checked:
        // it is reported, not silently treated as current, and not refused
        // (sync neither regenerates nor deletes it, so `nros sync` is no fix).
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        let ghost = t.path().join("generated/zz_nros_issue1780_ghost_msgs");
        fs::create_dir_all(&ghost).unwrap();
        fs::write(
            ghost.join("Cargo.toml"),
            "[package]\nname = \"g\"\n[package.metadata.nros]\nament_version = \"0.1.0\"\n",
        )
        .unwrap();
        let (moved, unresolved) = moved_in(t.path(), &scan);
        assert!(moved.is_empty(), "{moved:?}");
        assert_eq!(unresolved, ["zz_nros_issue1780_ghost_msgs"]);
    }

    /// #6405 — an orphan message crate is removed only where configure owns
    /// the directory and its closure is complete; a facade crate never.
    #[test]
    fn an_orphan_generated_crate_is_retired_only_when_owned_and_complete() {
        let make = |root: &Path| {
            for (name, msg) in [
                ("kept_msgs", true),
                ("gone_msgs", true),
                ("ws_facade", false),
            ] {
                let d = root.join("generated").join(name);
                std::fs::create_dir_all(&d).unwrap();
                let meta = if msg {
                    "\n[package.metadata.nros]\nament_version = \"1.0.0\"\n"
                } else {
                    ""
                };
                std::fs::write(
                    d.join("Cargo.toml"),
                    format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\n{meta}"),
                )
                .unwrap();
            }
        };
        let emitted: HashSet<String> = ["kept_msgs".to_string()].into();
        // The previous configure produced both (#6516: only its ledger's
        // crates may be retired).
        let make = |root: &Path| {
            make(root);
            write_emitted_ledger(
                &root.join("generated"),
                &["kept_msgs".to_string(), "gone_msgs".to_string()].into(),
            )
            .unwrap();
        };

        // Owned (inside the workspace) and complete: the orphan goes.
        let t = tempfile::tempdir().unwrap();
        make(t.path());
        let gen_dir = t.path().join("generated");
        let lines = retire_orphan_generated(&gen_dir, t.path(), &emitted, true).unwrap();
        assert!(!gen_dir.join("gone_msgs").exists(), "the orphan is removed");
        assert!(gen_dir.join("kept_msgs").exists(), "a needed crate stays");
        assert!(
            gen_dir.join("ws_facade").exists(),
            "a facade crate is never touched"
        );
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("removed generated/gone_msgs"),
            "{lines:?}"
        );

        // Closure incomplete (no interface index): reported, kept.
        let t = tempfile::tempdir().unwrap();
        make(t.path());
        let gen_dir = t.path().join("generated");
        let lines = retire_orphan_generated(&gen_dir, t.path(), &emitted, false).unwrap();
        assert!(gen_dir.join("gone_msgs").exists());
        assert!(lines[0].contains("left in place"), "{lines:?}");

        // A generated base outside the workspace: reported, kept.
        let t = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        make(other.path());
        let gen_dir = other.path().join("generated");
        let lines = retire_orphan_generated(&gen_dir, t.path(), &emitted, true).unwrap();
        assert!(gen_dir.join("gone_msgs").exists());
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("left in place"), "{lines:?}");
    }

    /// #6516 — a message crate another generator wrote into the generated
    /// base (the px4 compile-check leaf's `px4_msgs`, from `nros
    /// generate-px4-msgs`) is not configure's output, and configure never
    /// removes it, however owned and complete its own closure is. A crate an
    /// earlier configure produced still goes once nothing needs it.
    #[test]
    fn a_crate_another_generator_wrote_survives_configure() {
        let t = tempfile::tempdir().unwrap();
        let gen_dir = t.path().join("generated");
        for name in ["px4_msgs", "old_msgs"] {
            let d = gen_dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\n\
                     [package.metadata.nros]\nament_version = \"1.0.0\"\n"
                ),
            )
            .unwrap();
        }
        // An earlier configure produced `old_msgs`; `px4_msgs` came from
        // elsewhere.
        write_emitted_ledger(&gen_dir, &["old_msgs".to_string()].into()).unwrap();
        let emitted: HashSet<String> = HashSet::new();
        let lines = retire_orphan_generated(&gen_dir, t.path(), &emitted, true).unwrap();
        assert!(
            gen_dir.join("px4_msgs").exists(),
            "a crate configure never produced is not its to remove"
        );
        assert!(
            !gen_dir.join("old_msgs").exists(),
            "its own orphan still goes"
        );
        assert_eq!(lines.len(), 1, "{lines:?}");

        // No ledger at all (a tree configured before the ledger existed):
        // nothing is configure's, so nothing goes.
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("generated/legacy_msgs");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("Cargo.toml"),
            "[package]\nname = \"legacy_msgs\"\nversion = \"0.0.0\"\n\
             [package.metadata.nros]\nament_version = \"1.0.0\"\n",
        )
        .unwrap();
        let lines =
            retire_orphan_generated(&t.path().join("generated"), t.path(), &emitted, true).unwrap();
        assert!(d.exists());
        assert_eq!(
            lines.len(),
            1,
            "named once, on the transition run: {lines:?}"
        );
        assert!(lines[0].contains("left in place"), "{lines:?}");
        // That run writes the ledger (configure does, after retiring); the
        // next is quiet about a crate configure never produced.
        write_emitted_ledger(&t.path().join("generated"), &emitted).unwrap();
        let lines =
            retire_orphan_generated(&t.path().join("generated"), t.path(), &emitted, true).unwrap();
        assert!(d.exists());
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[test]
    fn only_message_crates_are_checked() {
        let t = tempfile::tempdir().unwrap();
        synced_workspace(t.path());
        assert!(is_generated_msg_crate(&t.path().join("generated/my_msgs")));
        assert!(!is_generated_msg_crate(
            &t.path().join("generated/nros-derived")
        ));
    }

    #[test]
    fn refresh_is_a_no_op_without_a_generated_tree() {
        let t = tempfile::tempdir().unwrap();
        assert!(
            refresh_generated(t.path(), &[], None, false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn dry_run_names_the_moved_package_and_writes_nothing() {
        let t = tempfile::tempdir().unwrap();
        synced_workspace(t.path());
        let record = Stamp::path_in(&t.path().join("generated/my_msgs"));
        let before = fs::read_to_string(&record).unwrap();
        fs::write(
            t.path().join("src/my_msgs/msg/Foo.msg"),
            "int32 a\nint32 b\n",
        )
        .unwrap();
        assert_eq!(
            refresh_generated(t.path(), &[], None, true).unwrap(),
            ["my_msgs"]
        );
        assert_eq!(fs::read_to_string(&record).unwrap(), before);
    }

    /// #6220 — a `nros-codegen.toml` decides the generated types' storage, so
    /// adding one at the workspace root, or editing the package's own, moves
    /// the crate and `nros build` regenerates it, naming the config.
    #[test]
    fn a_package_outside_the_workspace_records_the_workspace_chain_last() {
        // The resolver generation builds and the record it writes read ONE
        // list, so an outside package's record must name the workspace's file
        // too, after its own: that is the file that wins.
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        let ext = t.path().join("share/ext_msgs");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&ext).unwrap();
        fs::write(ws.join("nros-codegen.toml"), "").unwrap();
        fs::write(ext.join("nros-codegen.toml"), "").unwrap();
        assert_eq!(
            generation_config_files(&ext, &ws),
            vec![ext.join("nros-codegen.toml"), ws.join("nros-codegen.toml")]
        );
        // Inside the workspace the walk already reaches the workspace's file,
        // so it is not appended a second time.
        let inner = ws.join("src/my_msgs");
        fs::create_dir_all(&inner).unwrap();
        assert_eq!(
            generation_config_files(&inner, &ws),
            vec![ws.join("nros-codegen.toml")]
        );
    }

    #[test]
    fn a_codegen_config_edit_is_reported_as_moved() {
        let t = tempfile::tempdir().unwrap();
        let scan = synced_workspace(t.path());
        fs::write(
            t.path().join("nros-codegen.toml"),
            "[defaults]\nstring = 64\n",
        )
        .unwrap();
        let (moved, _) = moved_in(t.path(), &scan);
        let names: Vec<&str> = moved.iter().map(|m| m.package.as_str()).collect();
        assert_eq!(names, ["my_msgs"], "{moved:?}");
        assert!(
            moved[0].reason.contains("nros-codegen.toml"),
            "{}",
            moved[0].reason
        );

        // Regenerated under the new chain, it is current again; then an edit
        // to the package's own file moves it once more.
        let pkg = t.path().join("src/my_msgs");
        {
            let lookup = ament_lookup(&scan, None);
            Stamp::current(
                "my_msgs",
                &pkg,
                &generation_config_files(&pkg, t.path()),
                &lookup,
            )
            .unwrap()
            .write(&Stamp::path_in(&t.path().join("generated/my_msgs")))
            .unwrap();
        }
        assert!(moved_in(t.path(), &scan).0.is_empty());
        fs::write(pkg.join("nros-codegen.toml"), "[defaults]\nstring = 8\n").unwrap();
        assert_eq!(moved_in(t.path(), &scan).0.len(), 1);
    }
}

/// `nros ws rmw-config` arguments.
#[derive(Debug, clap::Args)]
pub struct RmwConfigArgs {
    /// The bringup (or single-package leaf) directory holding `system.toml`.
    pub path: std::path::PathBuf,
    /// The backend the build links (`zenoh`, `cyclonedds`, …).
    #[arg(long)]
    pub rmw: String,
    /// The image this build is; empty or absent ⇒ the file every image on
    /// `--rmw` agrees on.
    #[arg(long)]
    pub image: Option<String>,
}

/// `nros ws session-properties` arguments.
#[derive(Debug, clap::Args)]
pub struct SessionPropertiesArgs {
    /// The bringup directory holding `system.toml`.
    pub path: std::path::PathBuf,
    /// The bridged `[[domain]]` whose session this table opens.
    #[arg(long)]
    pub domain: String,
    /// The image this build is, when it overrides the domain's file
    /// (`[image.<id>] rmw_config = { <domain> = "<file>" }`).
    #[arg(long)]
    pub image: Option<String>,
    /// The C identifier of the table.
    #[arg(long)]
    pub symbol: String,
    /// The row type: `nros_cpp_session_property_t` (for `NrosCppSessionSpec`)
    /// or `rclc_session_property_t` (for `rclc_session_spec_t`).
    #[arg(long, default_value = "nros_cpp_session_property_t")]
    pub row_type: String,
    /// The header to write. Rewritten only when its text changes.
    #[arg(long)]
    pub out: std::path::PathBuf,
}

fn run_session_properties(a: SessionPropertiesArgs) -> Result<()> {
    let image = a.image.as_deref().filter(|i| !i.is_empty());
    let (src, header) = crate::orchestration::rmw_config::domain_session_header(
        &a.path,
        &a.domain,
        image,
        &a.row_type,
        &a.symbol,
    )
    .map_err(|e| eyre::eyre!("{e}"))?;
    if std::fs::read_to_string(&a.out).ok().as_deref() != Some(header.as_str()) {
        if let Some(parent) = a.out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&a.out, header)?;
    }
    println!("NROS_RMW_CONFIG_FILE={}", src.display());
    Ok(())
}

fn run_rmw_config(a: RmwConfigArgs) -> Result<()> {
    let image = a.image.as_deref().filter(|i| !i.is_empty());
    let file = crate::orchestration::rmw_config::default_session_file(&a.path, &a.rmw, image)
        .map_err(|e| eyre::eyre!("{e}"))?;
    if let Some(f) = file {
        println!("NROS_RMW_CONFIG_FILE={}", f.path.display());
        println!("NROS_RMW_CONFIG_FORMAT={}", f.format);
    }
    Ok(())
}

#[cfg(test)]
mod managed_msg_deps_tests {
    //! phase-517 W8 — the sync step end to end over a real directory tree:
    //! scan, resolve, relative path, write, and the no-op second run.
    use super::*;
    use std::fs;

    fn pkg_xml(name: &str, deps: &[&str], extra: &str) -> String {
        let deps: String = deps
            .iter()
            .map(|d| format!("  <depend>{d}</depend>\n"))
            .collect();
        format!(
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n{deps}{extra}</package>\n"
        )
    }

    fn msg_pkg(dir: &Path, name: &str) {
        fs::create_dir_all(dir.join("msg")).unwrap();
        fs::write(dir.join("msg/Foo.msg"), "int32 x\n").unwrap();
        fs::write(
            dir.join("package.xml"),
            pkg_xml(
                name,
                &[],
                "  <member_of_group>rosidl_interface_packages</member_of_group>\n",
            ),
        )
        .unwrap();
    }

    const NODE_TOML: &str = "[package]\nname = \"node\"\n\n[dependencies]\nheapless = \"0.8\"\n";

    fn colcon_ws(root: &Path, node_deps: &[&str]) -> PathBuf {
        msg_pkg(&root.join("src/zz_w8_msgs"), "zz_w8_msgs");
        let node = root.join("src/node");
        fs::create_dir_all(&node).unwrap();
        fs::write(node.join("package.xml"), pkg_xml("node", node_deps, "")).unwrap();
        if !node.join("Cargo.toml").is_file() {
            fs::write(node.join("Cargo.toml"), NODE_TOML).unwrap();
        }
        node.join("Cargo.toml")
    }

    fn sync_rows(root: &Path) -> Vec<PathBuf> {
        let (_, scan, build_root) = scan_for_query(Some(root), Path::new("generated")).unwrap();
        write_managed_msg_deps(&scan, None, &build_root, false).unwrap()
    }

    #[test]
    fn adding_a_depend_adds_the_row_and_a_second_sync_writes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let manifest = colcon_ws(t.path(), &["zz_w8_msgs", "zz_w8_not_an_interface"]);
        assert_eq!(sync_rows(t.path()).len(), 1);
        let body = fs::read_to_string(&manifest).unwrap();
        assert_eq!(
            body,
            format!(
                "{NODE_TOML}zz_w8_msgs = {{ path = \"../../generated/zz_w8_msgs\", default-features = false }}  # nros-managed\n"
            )
        );
        // Idempotent: no write at all, so the mtime fixtures key on is kept.
        let before = fs::metadata(&manifest).unwrap().modified().unwrap();
        assert!(sync_rows(t.path()).is_empty());
        assert_eq!(fs::metadata(&manifest).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn removing_the_depend_removes_the_row() {
        let t = tempfile::tempdir().unwrap();
        let manifest = colcon_ws(t.path(), &["zz_w8_msgs"]);
        sync_rows(t.path());
        colcon_ws(t.path(), &[]);
        assert_eq!(sync_rows(t.path()).len(), 1);
        assert_eq!(fs::read_to_string(&manifest).unwrap(), NODE_TOML);
    }

    #[test]
    fn a_c_application_with_a_rust_link_root_gets_no_rust_message_crate() {
        let t = tempfile::tempdir().unwrap();
        let manifest = colcon_ws(t.path(), &["zz_w8_msgs"]);
        let src = manifest.parent().unwrap().join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("main.rs"), "").unwrap();
        fs::write(src.join("talker.c"), "").unwrap();
        assert!(sync_rows(t.path()).is_empty());
        assert_eq!(fs::read_to_string(&manifest).unwrap(), NODE_TOML);
        // Negative control: the same package with Rust sources only is managed.
        fs::remove_file(src.join("talker.c")).unwrap();
        assert_eq!(sync_rows(t.path()).len(), 1);
    }

    #[test]
    fn an_untagged_row_is_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let manifest = colcon_ws(t.path(), &["zz_w8_msgs"]);
        let user = format!("{NODE_TOML}zz_w8_msgs = {{ path = \"../../generated/zz_w8_msgs\" }}\n");
        fs::write(&manifest, &user).unwrap();
        assert!(sync_rows(t.path()).is_empty());
        assert_eq!(fs::read_to_string(&manifest).unwrap(), user);
    }

    #[test]
    fn a_nested_package_gets_a_path_relative_to_itself() {
        // The Zephyr leaf shape: a single-package leaf whose `node/` crate is
        // reached through a path dependency and compiles against the LEAF's
        // `generated/` tree.
        let t = tempfile::tempdir().unwrap();
        let leaf = t.path();
        fs::write(leaf.join("package.xml"), pkg_xml("leaf", &[], "")).unwrap();
        fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"leaf\"\n\n[dependencies]\nnode = { path = \"node\" }\n",
        )
        .unwrap();
        let node = leaf.join("node");
        fs::create_dir_all(&node).unwrap();
        fs::write(
            node.join("package.xml"),
            pkg_xml("node", &["zz_w8_msgs"], ""),
        )
        .unwrap();
        fs::write(node.join("Cargo.toml"), NODE_TOML).unwrap();
        // Already generated (by an earlier sync): that alone resolves it.
        let generated = leaf.join("generated/zz_w8_msgs");
        fs::create_dir_all(&generated).unwrap();
        fs::write(
            generated.join("Cargo.toml"),
            "[package]\nname = \"zz_w8_msgs\"\n[package.metadata.nros]\nament_version = \"0.1.0\"\n",
        )
        .unwrap();
        let written = sync_rows(leaf);
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(
            fs::read_to_string(node.join("Cargo.toml"))
                .unwrap()
                .contains("zz_w8_msgs = { path = \"../generated/zz_w8_msgs\", default-features = false }  # nros-managed")
        );
        // The leaf itself declares nothing, and the generated crate is output,
        // never a consumer — neither is edited.
        assert!(
            !fs::read_to_string(leaf.join("Cargo.toml"))
                .unwrap()
                .contains("nros-managed")
        );
        assert!(
            !fs::read_to_string(generated.join("Cargo.toml"))
                .unwrap()
                .contains("nros-managed")
        );
    }
}

#[cfg(test)]
mod leaf_lock_prune_tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .to_path_buf()
    }

    /// The frozen Rust cargo leaf's declaration files
    /// (`tests/fixtures/rust-leaf/listener`, manifests named `*.in`), copied,
    /// with a lock standing in for the one `seed` just wrote.
    fn seeded_leaf(tag: &str) -> crate::cmd::leaf_settings::LeafImage {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rust-leaf/listener");
        let leaf = crate::test_support::scratch_dir(tag).join("listener");
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        for f in ["Cargo.toml", "package.xml", "system.toml"] {
            std::fs::copy(src.join(format!("{f}.in")), leaf.join(f)).unwrap();
        }
        std::fs::copy(src.join("src/lib.rs"), leaf.join("src/lib.rs")).unwrap();
        std::fs::write(leaf.join("Cargo.lock"), "# seeded\n").unwrap();
        crate::cmd::leaf_settings::resolve_image(&leaf, &repo_root(), None)
            .unwrap()
            .expect("the listener is a cargo leaf")
    }

    /// A finished child with `code` and `stderr`, as `Command::output` gives it.
    fn output(code: i32, stderr: &str) -> std::process::Output {
        std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn args_of(c: &std::process::Command) -> Vec<String> {
        c.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    /// Ruling R13: `nros configure --offline` reaches the C1 prune, as
    /// `nros build --offline` reached stage 4's.
    #[test]
    fn offline_configure_passes_offline_to_the_prune() {
        let img = seeded_leaf("prune-offline");
        for offline in [true, false] {
            let mut seen = Vec::new();
            prune_seeded_lock(&img, offline, |c| {
                seen = args_of(c);
                Ok(output(0, ""))
            })
            .unwrap();
            assert_eq!(&seen[..2], ["update", "--workspace"], "{seen:?}");
            assert_eq!(
                seen.iter().any(|a| a == "--offline"),
                offline,
                "offline={offline}: {seen:?}"
            );
        }
    }

    /// Ruling R13: a prune that fails leaves no seeded-but-unpruned lock
    /// behind, so the next configure seeds again instead of accepting it.
    #[test]
    fn failed_prune_removes_the_seeded_lock() {
        let img = seeded_leaf("prune-fails");
        let lock = img.leaf.join("Cargo.lock");
        let err = prune_seeded_lock(&img, true, |_| {
            Ok(output(
                101,
                "    Updating crates.io index\nerror: failed to get `heapless` as a dependency\n",
            ))
        })
        .expect_err("a failed prune is an error");
        let err = format!("{err}");
        assert!(err.contains("cargo update --workspace"), "{err}");
        // Issue 2627 -- the failure says why, in cargo's own words.
        assert!(err.contains("failed to get `heapless`"), "{err}");
        assert!(
            !lock.exists(),
            "the unpruned lock at {} survived",
            lock.display()
        );
    }
}

#[cfg(test)]
mod bringup_launch_tests {
    use super::*;

    fn bringup(tag: &str, system: &str) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("src").join(format!("{tag}_bringup"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.xml"), "<package/>").unwrap();
        std::fs::write(dir.join("system.toml"), system).unwrap();
        (t, dir)
    }

    /// phase-531 W3 (RFC-0121 D3) — a bringup with no `launch/` gets its
    /// launch file generated under `<ws>/build/nros/launch/<bringup>/`, which
    /// is where every reader looks (`model_location::launch_dir`).
    /// Issue 2587 — the mirror's `system.toml` is the file's own BYTES. The
    /// resolver records the mirror's digest and the model gate compares it
    /// with the bringup's file, so a re-serialized copy (comments dropped,
    /// keys reordered) made every model built through it read as stale.
    #[test]
    fn the_mirror_system_toml_is_the_bringups_own_bytes() {
        let text = "# a comment the re-serializer would drop\n[system]\nname = \"s\"\n\n\
                    [[component]]\npkg = \"sensor_node\"\n\
                    class = \"sensor_node::Talker\"\nname = \"sensor_node\"\n";
        let (t, dir) = bringup("sensor", text);
        synthesise_bringup_launch(&dir).unwrap().unwrap();
        let mirror = std::fs::read_to_string(
            t.path()
                .join("build/nros/launch/sensor_bringup/system.toml"),
        )
        .unwrap();
        assert_eq!(
            mirror, text,
            "the mirror must be byte-identical to the bringup's file"
        );
    }

    #[test]
    fn a_bringup_without_launch_gets_one_generated_from_its_rows() {
        let (t, dir) = bringup(
            "sensor",
            "[system]\nname = \"s\"\n\n[[component]]\npkg = \"sensor_node\"\n\
             class = \"sensor_node::Talker\"\nname = \"sensor_node\"\n",
        );
        let got = synthesise_bringup_launch(&dir).unwrap().unwrap();
        assert_eq!(
            got,
            t.path().join("build/nros/launch/sensor_bringup/launch")
        );
        assert!(
            t.path()
                .join("build/nros/launch/sensor_bringup/system.toml")
                .is_file(),
            "the mirror root carries system.toml"
        );
        assert_eq!(
            nros_orchestration_ir::model_location::launch_dir(&dir),
            got,
            "readers see the generated directory"
        );
        let xml = std::fs::read_to_string(got.join("system.launch.xml")).unwrap();
        assert!(
            xml.contains(r#"<node pkg="sensor_node" exec="sensor_node" name="sensor_node"/>"#),
            "{xml}"
        );
        // An authored `launch/` replaces it, and readers move with it.
        std::fs::create_dir_all(dir.join("launch")).unwrap();
        assert_eq!(synthesise_bringup_launch(&dir).unwrap(), None);
        assert_eq!(
            nros_orchestration_ir::model_location::launch_dir(&dir),
            dir.join("launch")
        );
    }

    /// Neither `launch/` nor a `[[component]]` row: nothing is generated (a
    /// warning names both remedies; the refusal waits for phase-531 W7).
    #[test]
    fn a_bringup_with_nothing_to_run_generates_nothing() {
        let (t, dir) = bringup("empty", "[system]\nname = \"e\"\n");
        assert_eq!(synthesise_bringup_launch(&dir).unwrap(), None);
        assert!(!t.path().join("build").exists());
    }

    /// A `system.toml` beside code is the leaf's, never this function's.
    #[test]
    fn a_leaf_is_not_a_bringup() {
        let (_t, dir) = bringup("leaf", "[system]\nname = \"l\"\n");
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"l\"\n").unwrap();
        assert_eq!(synthesise_bringup_launch(&dir).unwrap(), None);
    }
}

#[cfg(test)]
mod sync_edition_tests {
    use super::resolve_sync_edition;
    use rosidl_codegen::RosEdition;

    fn bringup(ws: &std::path::Path, name: &str, edition: &str) {
        let d = ws.join("src").join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("package.xml"),
            format!("<package format=\"3\"><name>{name}</name><version>0.1.0</version></package>"),
        )
        .unwrap();
        std::fs::write(
            d.join("system.toml"),
            format!(
                "[system]\nname = \"{name}\"\nrmw = \"zenoh\"\ndomain_id = 0\nros_edition = \"{edition}\"\n"
            ),
        )
        .unwrap();
    }

    /// Issue 2320 — `nros new <ws>` keeps `system.toml` under
    /// `src/<pkg>_bringup/`, and a workspace sync read only the root, so a
    /// Jazzy workspace generated Humble messages (`TypeHashNotSupported`).
    #[test]
    fn a_workspace_takes_its_edition_from_its_bringups() {
        let d = tempfile::tempdir().unwrap();
        bringup(d.path(), "robot_bringup", "jazzy");
        assert_eq!(
            resolve_sync_edition(None, d.path(), &[], None).unwrap(),
            RosEdition::Jazzy
        );
        // The flag still wins, and no bringup at all keeps the default.
        assert_eq!(
            resolve_sync_edition(Some("humble"), d.path(), &[], None).unwrap(),
            RosEdition::Humble
        );
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_sync_edition(None, empty.path(), &[], None).unwrap(),
            RosEdition::Humble
        );
    }

    /// Shared message crates have one edition, so two bringups that disagree
    /// are refused with both files named, never resolved by whichever comes
    /// first.
    #[test]
    fn bringups_that_disagree_on_the_edition_are_refused() {
        let d = tempfile::tempdir().unwrap();
        bringup(d.path(), "a_bringup", "jazzy");
        bringup(d.path(), "b_bringup", "humble");
        let e = format!(
            "{:#}",
            resolve_sync_edition(None, d.path(), &[], None).unwrap_err()
        );
        assert!(e.contains("a_bringup") && e.contains("b_bringup"), "{e}");
    }

    /// Issue 3121 -- with `--base-paths` the bringups are found under the
    /// named roots, not `src/`: a workspace keeping its bringup in a peer root
    /// generated Humble messages for a Jazzy system.
    #[test]
    fn a_base_paths_bringup_sets_the_edition() {
        let d = tempfile::tempdir().unwrap();
        // The bringup lives in `peers/`, which only `--base-paths` names.
        bringup(&d.path().join("peers_root"), "robot_bringup", "jazzy");
        let peers = d.path().join("peers_root/src");
        assert_eq!(
            resolve_sync_edition(None, d.path(), &[peers], None).unwrap(),
            RosEdition::Jazzy
        );
        assert_eq!(
            resolve_sync_edition(None, d.path(), &[], None).unwrap(),
            RosEdition::Humble
        );
    }
}

#[cfg(test)]
mod ament_decision_tests {
    use super::needs_ament_for_messages;
    use std::path::PathBuf;

    /// Issue 3121 -- configure's "does C1 need an ament install?" reads the
    /// packages sync would scan, so a workspace message package reached only
    /// through `--base-paths` needs one. Without the flag this workspace (no
    /// `src/`, no root `package.xml`) has no layout, so nothing to generate.
    #[test]
    fn a_base_paths_message_package_needs_ament() {
        let d = tempfile::tempdir().unwrap();
        let pkg = d.path().join("peers/my_msgs");
        std::fs::create_dir_all(pkg.join("msg")).unwrap();
        std::fs::write(pkg.join("msg/Foo.msg"), "int32 a\n").unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>my_msgs</name><version>0.1.0</version></package>",
        )
        .unwrap();
        assert!(needs_ament_for_messages(
            d.path(),
            &[PathBuf::from("peers")],
            None
        ));
        assert!(!needs_ament_for_messages(d.path(), &[], None));
    }
}

#[cfg(test)]
mod bringup_dirs_tests {
    use super::bringup_dirs;
    use std::path::{Path, PathBuf};

    fn bringup(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("system.toml"), "[system]\n").unwrap();
    }

    /// Issue 3121 -- the one bringup lookup: `src/*` and `package_paths` by
    /// default, exactly the `--base-paths` roots with the flag, build output
    /// never.
    #[test]
    fn bringups_are_found_under_the_package_roots() {
        let d = tempfile::tempdir().unwrap();
        let ws = d.path();
        bringup(&ws.join("src/a_bringup"));
        bringup(&ws.join("vendor/b_bringup"));
        bringup(&ws.join("src/build"));
        bringup(&ws.join("peers/c_bringup"));
        std::fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"vendor\"]\n",
        )
        .unwrap();
        assert_eq!(
            bringup_dirs(ws, &[]).unwrap(),
            [ws.join("src/a_bringup"), ws.join("vendor/b_bringup")]
        );
        assert_eq!(
            bringup_dirs(ws, &[PathBuf::from("peers")]).unwrap(),
            [ws.join("peers/c_bringup")]
        );
    }
}

#[cfg(test)]
mod scan_workspace_tests {
    use super::scan_workspace;
    use std::path::Path;

    fn pkg(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir.join("launch")).unwrap();
        std::fs::write(
            dir.join("package.xml"),
            format!("<package format=\"3\"><name>{name}</name></package>"),
        )
        .unwrap();
    }

    fn names(ws: &Path) -> Vec<String> {
        let mut scan = Vec::new();
        scan_workspace(
            ws,
            &super::package_roots(ws, &[], &ws.join("src")).unwrap(),
            &mut scan,
        )
        .unwrap();
        let mut n: Vec<String> = scan.into_iter().map(|p| p.name).collect();
        n.sort();
        n
    }

    // GitHub #3871 (issue 2584).
    /// `nros configure` resolves every package `scan_workspace` returns, so a
    /// package that opts out with any ignore marker must not be returned. A
    /// contract-only bringup kept under `src/` for a separate
    /// `play_launch check` used to fail the whole workspace's configure.
    #[test]
    fn a_package_with_an_ignore_marker_is_not_scanned() {
        for marker in nros_pkg_index::IGNORE_MARKERS {
            let d = tempfile::tempdir().unwrap();
            pkg(&d.path().join("src/kept"), "kept");
            pkg(&d.path().join("src/contract_only"), "contract_only");
            std::fs::write(d.path().join("src/contract_only").join(marker), "").unwrap();
            assert_eq!(names(d.path()), ["kept"], "{marker}");
        }
    }

    // GitHub #3858 (issue 2566).
    /// Autoware groups its packages one level down, `src/<group>/<pkg>`. They
    /// are found as colcon and `nros build` find them, and the walk stops at a
    /// package: nothing inside one is a sibling package.
    #[test]
    fn grouped_packages_are_found_and_a_package_is_not_entered() {
        let d = tempfile::tempdir().unwrap();
        pkg(&d.path().join("src/flat"), "flat");
        pkg(&d.path().join("src/control/controller"), "controller");
        pkg(&d.path().join("src/control/deep/planner"), "planner");
        pkg(&d.path().join("src/flat/test/fixture"), "fixture");
        assert_eq!(names(d.path()), ["controller", "flat", "planner"]);
    }

    /// A `[workspace] package_paths` entry in `nros.toml` is a source root too.
    #[test]
    fn package_paths_entries_are_scanned() {
        let d = tempfile::tempdir().unwrap();
        pkg(&d.path().join("src/app"), "app");
        pkg(&d.path().join("vendor/group/lib_pkg"), "lib_pkg");
        std::fs::write(
            d.path().join("nros.toml"),
            "[workspace]\npackage_paths = [\"vendor\"]\n",
        )
        .unwrap();
        assert_eq!(names(d.path()), ["app", "lib_pkg"]);
    }

    /// The same name in two directories is refused, naming both, rather than
    /// keeping whichever the walk met first.
    #[test]
    fn one_name_in_two_directories_is_refused() {
        let d = tempfile::tempdir().unwrap();
        pkg(&d.path().join("src/a/twin"), "twin");
        pkg(&d.path().join("src/b/twin"), "twin");
        let mut scan = Vec::new();
        let e = scan_workspace(
            d.path(),
            &super::package_roots(d.path(), &[], &d.path().join("src")).unwrap(),
            &mut scan,
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("`twin`") && e.contains("src/a/twin") && e.contains("src/b/twin"),
            "{e}"
        );
    }

    #[test]
    fn a_grouped_src_is_a_colcon_layout() {
        let d = tempfile::tempdir().unwrap();
        pkg(&d.path().join("src/control/controller"), "controller");
        assert!(super::has_pkg_subdir(&d.path().join("src")));
    }
}

#[cfg(test)]
mod model_sched_target_tests {
    use super::{Targets, model_sched_targets};

    fn bringup(system_toml: &str) -> tempfile::TempDir {
        let td = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(td.path().join("launch")).unwrap();
        std::fs::write(td.path().join("launch/system.launch.xml"), "<launch/>\n").unwrap();
        std::fs::write(td.path().join("system.toml"), system_toml).unwrap();
        td
    }

    /// Issue 2601 -- the model every Zephyr image resolves from is resolved
    /// for `zephyr`, so its `<stem>.system.zephyr.yaml` platform file is read.
    /// It used to take the resolver's default, `posix`, for every image.
    #[test]
    fn a_model_takes_the_target_of_the_images_it_serves() {
        let b = bringup(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             default_launch = \"system.launch.xml\"\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n\n\
             [image.qemu]\nboard = \"mps2-an385-zephyr\"\n",
        );
        assert_eq!(
            model_sched_targets(b.path(), "system_model.yaml", None),
            Targets::One("zephyr".into())
        );
    }

    /// `[image_defaults] board` reaches every image, and a `[[model]]`
    /// variant takes the target of the image that binds it, not the default
    /// model's.
    #[test]
    fn a_variant_and_a_default_board_are_followed() {
        let b = bringup(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             default_launch = \"system.launch.xml\"\n\n\
             [[model]]\nlaunch = \"system.launch.xml\"\nout = \"safe_model.yaml\"\n\
             args = { branch = \"safe\" }\n\n\
             [image_defaults]\nboard = \"zephyr\"\n\n\
             [image.zephyr_default]\n\n\
             [image.host_safe]\nboard = \"linux\"\nargs = { branch = \"safe\" }\n",
        );
        assert_eq!(
            model_sched_targets(b.path(), "system_model.yaml", None),
            Targets::One("zephyr".into())
        );
        assert_eq!(
            model_sched_targets(b.path(), "safe_model.yaml", None),
            Targets::One("posix".into())
        );
    }

    /// Images on two targets sharing one model are named, not resolved for
    /// either.
    #[test]
    fn images_on_two_targets_sharing_a_model_are_reported() {
        let b = bringup(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             default_launch = \"system.launch.xml\"\n\n\
             [image.linux]\nboard = \"linux\"\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n",
        );
        let Targets::Several(by) = model_sched_targets(b.path(), "system_model.yaml", None) else {
            panic!("two targets");
        };
        assert_eq!(by["posix"], ["linux"]);
        assert_eq!(by["zephyr"], ["zephyr"]);
    }
}

#[cfg(test)]
mod multi_bringup_facade_tests {
    //! Issue 2556 — a workspace with several bringups gets a selection facade
    //! per entry, from the bringup whose images claim it; an entry two
    //! bringups claim with different selections is refused.
    use super::*;

    struct Ws {
        _t: tempfile::TempDir,
        root: PathBuf,
    }

    fn ws(bringups: &[(&str, &str)], entries: &[&str]) -> (Ws, Vec<WsPkg>) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().to_path_buf();
        let nros = root.join("nros");
        std::fs::create_dir_all(&nros).unwrap();
        std::fs::write(
            nros.join("Cargo.toml"),
            "[package]\nname = \"nros\"\n\n[features]\nros-humble = []\nros-jazzy = []\n\
             param-services = []\nlifecycle = []\n",
        )
        .unwrap();
        let mut scan = Vec::new();
        for (name, system) in bringups {
            let d = root.join("src").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("system.toml"), system).unwrap();
            scan.push(pkg(name, &d, false));
        }
        for name in entries {
            let d = root.join("src").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n\
                     [dependencies]\nnros = {{ path = \"../../nros\" }}\n"
                ),
            )
            .unwrap();
            scan.push(pkg(name, &d, true));
        }
        (Ws { _t: t, root }, scan)
    }

    fn pkg(name: &str, dir: &Path, rust: bool) -> WsPkg {
        WsPkg {
            name: name.to_string(),
            dir: dir.to_path_buf(),
            manifest: dir.join("package.xml"),
            is_msg_pkg: false,
            is_rust_pkg: rust,
            deps: Vec::new(),
            is_patch_consumer: true,
        }
    }

    fn system(name: &str, features: &str, image: &str) -> String {
        format!(
            "[system]\nname = \"{name}\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             features = [{features}]\n\n[image.{image}]\nboard = \"linux\"\n"
        )
    }

    /// A bringup whose images turn the stock node interfaces off, so its
    /// selection differs from one that keeps them (the stock default would
    /// otherwise give every bringup `param-services`).
    fn system_off(name: &str, image: &str) -> String {
        format!(
            "[system]\nname = \"{name}\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             node_interfaces = \"none\"\n\n[image.{image}]\nboard = \"linux\"\n"
        )
    }

    fn facade(ws: &Ws, entry: &str) -> String {
        std::fs::read_to_string(
            ws.root
                .join("generated/nros-derived")
                .join(entry)
                .join("Cargo.toml"),
        )
        .unwrap_or_default()
    }

    #[test]
    fn each_entry_takes_the_facade_of_the_bringup_that_claims_it() {
        let (w, scan) = ws(
            &[
                ("a_bringup", &system("a", "\"param_services\"", "alpha")),
                ("b_bringup", &system_off("b", "beta")),
            ],
            &["alpha_entry", "beta_entry"],
        );
        generate_facade_crates(&w.root, &[], &scan, &w.root.join("generated"), None, false)
            .unwrap();
        let alpha = facade(&w, "alpha_entry");
        let beta = facade(&w, "beta_entry");
        assert!(
            alpha.contains("param-services"),
            "a's entry carries a's capability:\n{alpha}"
        );
        assert!(!beta.is_empty(), "b's entry gets a facade too");
        assert!(
            !beta.contains("param-services"),
            "b's entry does not carry a's capability:\n{beta}"
        );
    }

    #[test]
    fn an_entry_two_bringups_select_differently_is_refused_naming_both() {
        let (w, scan) = ws(
            &[
                ("a_bringup", &system("a", "\"param_services\"", "shared")),
                ("b_bringup", &system_off("b", "shared")),
            ],
            &["shared_entry"],
        );
        let err =
            generate_facade_crates(&w.root, &[], &scan, &w.root.join("generated"), None, false)
                .expect_err("two selections for one crate");
        let msg = format!("{err:#}");
        for needle in [
            "shared_entry",
            "a_bringup",
            "b_bringup",
            "own entry package",
        ] {
            assert!(msg.contains(needle), "{needle:?} missing from:\n{msg}");
        }
        assert!(
            facade(&w, "shared_entry").is_empty(),
            "nothing is written on a refusal"
        );
    }

    #[test]
    fn an_entry_two_bringups_select_alike_gets_one_facade() {
        let (w, scan) = ws(
            &[
                ("a_bringup", &system("a", "\"param_services\"", "shared")),
                ("b_bringup", &system("b", "\"param_services\"", "shared")),
            ],
            &["shared_entry"],
        );
        generate_facade_crates(&w.root, &[], &scan, &w.root.join("generated"), None, false)
            .unwrap();
        assert!(facade(&w, "shared_entry").contains("param-services"));
        let leftovers: Vec<_> = std::fs::read_dir(w.root.join("generated"))
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".facade-claims-")
            })
            .collect();
        assert!(leftovers.is_empty(), "the scratch root is removed");
    }
}

#[cfg(test)]
mod list_json_tests {
    use super::*;

    #[test]
    fn list_json_schema_is_pinned() {
        // Renaming a key or the schema name is a new version (RFC-0133 D1).
        assert_eq!(LIST_SCHEMA, "nros.list.v1");
        let item = ListItem {
            name: "talker".into(),
            path: "src/talker".into(),
            build_type: "ros.ament_cmake".into(),
        };
        let doc = crate::cmd::frame::json_doc(
            LIST_SCHEMA,
            "items",
            &[item],
            &[("workspace", serde_json::json!("/ws"))],
        )
        .unwrap();
        assert_eq!(
            doc,
            serde_json::json!({
                "schema": "nros.list.v1",
                "workspace": "/ws",
                "items": [{"name": "talker", "path": "src/talker", "build_type": "ros.ament_cmake"}],
            })
        );
    }
}

#[cfg(test)]
mod target_split_tests {
    /// GitHub #6808 -- two images whose models would be one file are refused,
    /// naming both; the layout of that issue is two files and is not.
    #[test]
    fn two_models_in_one_file_are_refused_naming_both_images() {
        let check = |outs: &[(&str, &str)], split: bool| {
            let dir = tempfile::tempdir().unwrap();
            let mut toml = String::from(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                 [image.linux]\nboard = \"linux\"\n[image.rtos]\nboard = \"zephyr\"\n",
            );
            for (mode, out) in outs {
                toml.push_str(&format!(
                    "[[model]]\nlaunch = \"system.launch.xml\"\nout = \"{out}\"\n\
                     args = {{ mode = \"{mode}\" }}\n\
                     [image.{mode}]\nboard = \"linux\"\nargs = {{ mode = \"{mode}\" }}\n"
                ));
            }
            std::fs::write(dir.path().join("system.toml"), &toml).unwrap();
            let cfg =
                nros_orchestration_ir::system_launch::SystemLaunch::from_toml_str(&toml).unwrap();
            super::refuse_shared_model_files(dir.path(), &cfg, |name| {
                if split && name == "system_model.yaml" {
                    [("posix", "linux"), ("zephyr", "rtos")]
                        .map(|(t, i)| (t.to_string(), vec![i.to_string()]))
                        .into()
                } else {
                    Default::default()
                }
            })
            .map_err(|e| e.to_string())
        };
        check(&[("vp", "system_model.vp.yaml")], true).unwrap();
        // Declared with the split's name, and no split: nothing shares it.
        check(&[("vp", "system_model.zephyr.yaml")], false).unwrap();

        let e = check(&[("vp", "system_model.zephyr.yaml")], true).unwrap_err();
        assert!(
            e.contains("image `rtos`") && e.contains("image `vp`"),
            "{e}"
        );
        let e = check(&[("vp", "x.yaml"), ("hw", "x.yaml")], false).unwrap_err();
        assert!(e.contains("image `vp`") && e.contains("image `hw`"), "{e}");
    }

    /// Issue 3084 -- sync deletes the per-target models it did not write this
    /// run and leaves everything else beside the model alone: the model, its
    /// census, a quarantined copy, and the splits it still wants.
    #[test]
    fn retiring_splits_removes_only_the_unwanted_targets() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("system_model.yaml");
        for name in [
            "system_model.yaml",
            "system_model.zephyr.yaml",
            "system_model.nuttx.yaml",
            "system_model.census.json",
            "system_model.refused-20261202T000000Z.yaml",
            "other_model.zephyr.yaml",
        ] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        // GitHub #6808 -- declared, so not a split, for all its name.
        std::fs::write(dir.path().join("system_model.vp.yaml"), "").unwrap();
        let cfg = nros_orchestration_ir::system_launch::SystemLaunch::from_toml_str(
            "[[model]]\nlaunch = \"system.launch.xml\"\nout = \"system_model.vp.yaml\"\n",
        )
        .unwrap();
        super::retire_target_splits(&cfg, &model, &["zephyr".to_string()]).unwrap();
        let left = |n: &str| dir.path().join(n).is_file();
        assert!(left("system_model.yaml"));
        assert!(left("system_model.zephyr.yaml"));
        assert!(!left("system_model.nuttx.yaml"));
        assert!(left("system_model.census.json"));
        assert!(left("system_model.refused-20261202T000000Z.yaml"));
        assert!(left("other_model.zephyr.yaml"));
        assert!(left("system_model.vp.yaml"));
    }
}

#[cfg(test)]
mod host_tick_remedy_tests {
    use super::{
        census_borrow_candidate, census_borrow_target, host_tick_remedy, resolver_platform_file,
    };

    // Issue 3093 -- the resolver's refusal, as the island measured it.
    const REFUSAL: &str = "error: [supervised-fit] error: safety_island.contract.yaml:946: \
        hazard 'hpc_loss': `nodes.mrm_handler.paths.call_mrm.max_latency` is supervised, but its \
        overrun case cannot be checked: the detection delay is unknown: state the monitor's tick \
        in the platform file (`supervision: { tick }` in `<stem>.system.<target>.yaml`) \
        [requirement SG-01]\nError: refusing to emit a SystemModel: 7 contract error(s)";

    #[test]
    fn a_census_producer_is_told_it_runs_no_monitor() {
        let note = host_tick_remedy(REFUSAL, Some("posix"), Some("zephyr"));
        assert!(
            note.contains("implements no supervision timer on the host"),
            "{note}"
        );
        assert!(note.contains("census producer"), "{note}");
        assert!(note.contains("on_missing = \"warn\""), "{note}");
        // #6091 -- configure already resolved it against the board's file,
        // so the remedy names that file, never a hand-written posix one.
        assert!(note.contains("<stem>.system.zephyr.yaml"), "{note}");
        assert!(
            !note.contains("state the cross board's tick in"),
            "the old by-hand option is gone: {note}"
        );
        // The quarantine marker records the first line naming `refusing` or
        // `error`: the note must not become that line.
        assert!(
            !note.contains("refusing") && !note.contains("error"),
            "{note}"
        );
    }

    #[test]
    fn a_host_image_alone_gets_the_options_without_the_census() {
        for target in [None, Some("posix")] {
            let note = host_tick_remedy(REFUSAL, target, None);
            assert!(note.contains("implements no supervision timer"), "{note}");
            assert!(!note.contains("census producer"), "{note}");
            assert!(note.contains("mechanism: executor"), "{note}");
        }
    }

    #[test]
    fn a_cross_target_or_another_refusal_gets_nothing() {
        // A cross board's platform file can state a real tick: the resolver's
        // own remedy is right there.
        assert_eq!(
            host_tick_remedy(REFUSAL, Some("zephyr"), Some("zephyr")),
            ""
        );
        assert_eq!(
            host_tick_remedy(
                "error: [qos-depth] something else\nError: refusing to emit a SystemModel",
                Some("posix"),
                Some("zephyr")
            ),
            ""
        );
    }

    // #6091 -- the census model's retry against a cross platform file.
    const UNSTATED: &str = "error [bringup.contract.yaml]: [realization-unstated] error: \
        bringup.contract.yaml: `nodes.handler.paths.call_mrm.max_latency` is supervised, and \
        neither the contract nor the target's platform file states its mechanism\n\
        Error: refusing to emit a SystemModel: 1 contract error(s)";

    #[test]
    fn a_refused_census_model_borrows_the_first_cross_target() {
        assert_eq!(
            census_borrow_target(REFUSAL, Some("posix"), Some("freertos")),
            Some("freertos")
        );
        // The other half of the same want: no mechanism for a supervised
        // budget, which the host platform file has no reason to state either.
        assert_eq!(
            census_borrow_target(UNSTATED, Some("posix"), Some("zephyr")),
            Some("zephyr")
        );
    }

    #[test]
    fn no_retry_without_a_cross_image_or_for_another_refusal() {
        // A host-only launch: there is no board to borrow from, and the
        // existing remedy stays.
        assert_eq!(census_borrow_target(REFUSAL, Some("posix"), None), None);
        // A cross model is resolved against its own file already.
        assert_eq!(
            census_borrow_target(REFUSAL, Some("zephyr"), Some("zephyr")),
            None
        );
        assert_eq!(census_borrow_target(REFUSAL, None, Some("zephyr")), None);
        // Any other refusal is the host model's own to answer.
        assert_eq!(
            census_borrow_target(
                "error: [qos-depth] something else\nError: refusing to emit a SystemModel",
                Some("posix"),
                Some("zephyr")
            ),
            None
        );
    }

    #[test]
    fn the_borrowed_target_is_the_first_cross_target_sorted() {
        let by = |ts: &[&str]| -> std::collections::BTreeMap<String, Vec<String>> {
            ts.iter()
                .map(|t| (t.to_string(), vec![format!("img_{t}")]))
                .collect()
        };
        assert_eq!(
            census_borrow_candidate(&by(&["zephyr", "posix", "freertos", "nuttx"])),
            Some("freertos")
        );
        assert_eq!(
            census_borrow_candidate(&by(&["posix", "zephyr"])),
            Some("zephyr")
        );
        // No host image: no census producer to resolve.
        assert_eq!(census_borrow_candidate(&by(&["freertos", "zephyr"])), None);
        assert_eq!(census_borrow_candidate(&by(&["posix"])), None);
    }

    #[test]
    fn k20_refolds_a_borrowed_model_with_the_hosts_own_facts() {
        let t = tempfile::tempdir().unwrap();
        let launch = t.path().join("system.launch.xml");
        let staged = t.path().join("model.yaml");
        let model = "meta:\n  version: 1\n  target: zephyr\n\
                     structure:\n  scopes: {}\n  nodes: {}\n\
                     contracts:\n  node_paths:\n    /ctrl/loop/tick:\n      input: []\n      \
                     output: [/ctrl/loop/out]\n      trigger:\n        kind: timer\n        \
                     value:\n          rate_hz: 10.0\n      timer_jitter_ms: 5.0\n";
        let jitter = |p: &std::path::Path| {
            let m = ros_launch_manifest_model::SystemModel::from_yaml_str(
                &std::fs::read_to_string(p).unwrap(),
            )
            .unwrap();
            (
                nros_orchestration_ir::target_facts::timer_jitter_ms(&m, "/ctrl/loop/tick"),
                m.meta.target,
            )
        };
        // No host platform file: zephyr's jitter is dropped, not kept.
        std::fs::write(&staged, model).unwrap();
        let said = super::refold_for_own_target(&staged, &launch, "posix").unwrap();
        assert!(said.contains("dropped"), "{said}");
        assert_eq!(jitter(&staged), (None, Some("posix".into())));
        // A host platform file that measured the timer: its jitter is read.
        std::fs::write(
            t.path().join("system.system.posix.yaml"),
            "target: posix\npriority_assignment: rate_monotonic\nmeasured:\n  timers:\n    loop/tick: { jitter: 2ms }\n",
        )
        .unwrap();
        std::fs::write(&staged, model).unwrap();
        let said = super::refold_for_own_target(&staged, &launch, "posix").unwrap();
        assert!(said.contains("posix's own"), "{said}");
        assert_eq!(jitter(&staged), (Some(2.0), Some("posix".into())));
        // A model already for the host is not rewritten.
        let before = std::fs::read_to_string(&staged).unwrap();
        assert_eq!(
            super::refold_for_own_target(&staged, &launch, "posix").unwrap(),
            ""
        );
        assert_eq!(std::fs::read_to_string(&staged).unwrap(), before);
    }

    #[test]
    fn the_platform_file_is_read_off_the_resolver_stderr() {
        assert_eq!(
            resolver_platform_file(
                "Scheduling platform file [provider]: /b/launch/bringup.system.zephyr.yaml\n\
                 SystemModel: out.yaml (2 nodes)"
            )
            .as_deref(),
            Some("/b/launch/bringup.system.zephyr.yaml")
        );
        assert_eq!(resolver_platform_file("SystemModel: out.yaml"), None);
    }
}

#[cfg(test)]
mod interface_group_folder_tests {
    use super::*;

    /// #6218 — the issue's minimal repro on the sync road: a source interface
    /// package listing `system/msg/Foo.msg` in `rosidl_generate_interfaces`
    /// is an interface package, and `nros sync`'s codegen emits `Foo` for it.
    /// Before, the scan read only `<pkg>/msg/` and the crate came out empty.
    #[test]
    fn sync_generates_a_message_kept_in_a_group_folder() {
        let t = tempfile::tempdir().unwrap();
        let pkg = t.path().join("ext/grouped_msgs");
        std::fs::create_dir_all(pkg.join("system/msg")).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>grouped_msgs</name>\n  \
             <version>1.0.0</version>\n  \
             <member_of_group>rosidl_interface_packages</member_of_group>\n</package>\n",
        )
        .unwrap();
        std::fs::write(
            pkg.join("CMakeLists.txt"),
            "rosidl_generate_interfaces(${PROJECT_NAME} system/msg/Foo.msg)\n",
        )
        .unwrap();
        std::fs::write(pkg.join("system/msg/Foo.msg"), "uint8 state\n").unwrap();

        let ws_pkg = ws_pkg_at(&pkg).unwrap().expect("a package");
        assert!(ws_pkg.is_msg_pkg);
        let out = t.path().join("generated");
        let scan = vec![ws_pkg.clone()];
        let dest = CodegenDest {
            build_root: &out,
            ws_root: t.path(),
        };
        codegen_workspace_pkg(&ws_pkg, &scan, None, dest, RosEdition::Humble, false).unwrap();

        let crate_root = out.join("grouped_msgs");
        let foo = crate_root.join("src/msg/foo.rs");
        assert!(foo.is_file(), "no {}", foo.display());
        let module = std::fs::read_to_string(crate_root.join("src/msg/mod.rs")).unwrap();
        assert!(
            module.contains("Foo"),
            "src/msg/mod.rs names no Foo:\n{module}"
        );
    }

    /// The same package on the freshness walk: an edit to the grouped file
    /// reads as stale.
    #[test]
    fn a_group_folder_file_is_a_freshness_input() {
        let t = tempfile::tempdir().unwrap();
        let pkg = t.path().join("src/grouped_msgs");
        std::fs::create_dir_all(pkg.join("system/msg")).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>grouped_msgs</name></package>",
        )
        .unwrap();
        let build = t.path().join("generated");
        std::fs::create_dir_all(build.join("grouped_msgs")).unwrap();
        std::fs::write(build.join("grouped_msgs/Cargo.toml"), "").unwrap();
        // Written after the crate, so newer than it.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(pkg.join("system/msg/Foo.msg"), "uint8 state\n").unwrap();
        let scan = vec![ws_pkg_at(&pkg).unwrap().unwrap()];
        let err = check_freshness(t.path(), &build, &scan, &["grouped_msgs".to_string()])
            .expect_err("the grouped file is newer than the crate");
        assert!(format!("{err:#}").contains("stale"), "{err:#}");
    }
}

/// Issue 3141 -- a package for another module's tests to build a workspace
/// from.
#[cfg(test)]
pub(crate) fn interface_search_roots_test_pkg(dir: &Path, name: &str, msg: bool) {
    interface_search_roots_tests::pkg(dir, name, msg);
}

#[cfg(test)]
mod interface_search_roots_tests {
    //! Issue 3141 -- the one list of interface roots, and the `nros ws env`
    //! line rendered from it.
    use super::*;

    /// A package at `dir` named `name`: an interface package when `msg`.
    pub(crate) fn pkg(dir: &Path, name: &str, msg: bool) {
        std::fs::create_dir_all(dir).unwrap();
        let group = if msg {
            "<member_of_group>rosidl_interface_packages</member_of_group>"
        } else {
            ""
        };
        std::fs::write(
            dir.join("package.xml"),
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>{name}</name>\
                 <version>0.0.0</version><description>d</description>\
                 <maintainer email=\"a@b.c\">a</maintainer><license>MIT</license>{group}\
                 </package>\n"
            ),
        )
        .unwrap();
        if msg {
            std::fs::create_dir_all(dir.join("msg")).unwrap();
            std::fs::write(dir.join("msg/Thing.msg"), "int32 x\n").unwrap();
        }
    }

    fn canon(p: &Path) -> PathBuf {
        std::fs::canonicalize(p).unwrap()
    }

    #[test]
    fn a_plain_workspace_lists_its_interface_root_alone() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        pkg(&ws.join("src/top_msgs"), "top_msgs", true);
        pkg(&ws.join("src/talker"), "talker", false);
        let roots = interface_search_roots(ws, &[]).unwrap();
        assert_eq!(roots, [interface_search_root(ws).unwrap()]);
        assert_eq!(roots, [canon(&ws.join("src"))]);
    }

    #[test]
    fn package_paths_roots_follow_and_a_nested_package_adds_no_entry() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        pkg(&ws.join("src/top_msgs"), "top_msgs", true);
        pkg(&ws.join("src/grp/nested_msgs"), "nested_msgs", true);
        pkg(&ws.join("src/apps/talker"), "talker", false);
        pkg(&ws.join("extra/x_msgs"), "x_msgs", true);
        std::fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        )
        .unwrap();
        assert_eq!(
            interface_search_roots(ws, &[]).unwrap(),
            [canon(&ws.join("src")), canon(&ws.join("extra"))]
        );
    }

    /// A package configured on its own names itself and the interface
    /// packages beside it, never its parent: an entry is searched at any
    /// depth, and the parent may hold anything.
    #[test]
    fn a_standalone_package_names_itself_and_its_sibling_interfaces() {
        let td = tempfile::tempdir().unwrap();
        let d = td.path();
        pkg(&d.join("node"), "node", false);
        pkg(&d.join("my_msgs"), "my_msgs", true);
        pkg(&d.join("other_node"), "other_node", false);
        pkg(&d.join("unrelated/deep_msgs"), "deep_msgs", true);
        assert_eq!(
            interface_search_roots(&d.join("node"), &[]).unwrap(),
            [canon(&d.join("node")), canon(&d.join("my_msgs"))]
        );
    }

    #[test]
    fn base_paths_roots_replace_package_paths_after_the_interface_root() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path().join("ws");
        pkg(&ws.join("src/top_msgs"), "top_msgs", true);
        pkg(&ws.join("extra/x_msgs"), "x_msgs", true);
        std::fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        )
        .unwrap();
        let other = td.path().join("other");
        pkg(&other.join("o_msgs"), "o_msgs", true);
        assert_eq!(
            interface_search_roots(&ws, std::slice::from_ref(&other)).unwrap(),
            [canon(&ws.join("src")), canon(&other)]
        );
    }

    /// The readers take the first `<entry>/<pkg>` they meet; the resolver
    /// refuses one name in two places. So the list must never offer a
    /// reader the choice the resolver refuses.
    #[test]
    fn a_name_in_two_roots_is_never_offered_twice() {
        let td = tempfile::tempdir().unwrap();
        let ws = td.path();
        pkg(&ws.join("src/top_msgs"), "top_msgs", true);
        pkg(&ws.join("src/g1/dup_msgs"), "dup_msgs", true);
        pkg(&ws.join("extra/g2/dup_msgs"), "dup_msgs", true);
        std::fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"extra\"]\n",
        )
        .unwrap();
        let roots = interface_search_roots(ws, &[]).unwrap();
        let holding_dup = roots
            .iter()
            .filter(|r| r.join("dup_msgs/package.xml").is_file())
            .count();
        assert!(holding_dup <= 1, "{roots:?}");
        assert_eq!(roots, [canon(&ws.join("src")), canon(&ws.join("extra"))]);
    }

    #[test]
    fn env_line_with_one_root_is_the_text_it_always_was() {
        let one = [PathBuf::from("/w/src")];
        assert_eq!(
            env_line(&one, Shell::Posix),
            "export NROS_INTERFACE_SEARCH_PATH=\"/w/src:${NROS_INTERFACE_SEARCH_PATH:-}\"\n"
        );
        assert_eq!(
            env_line(&one, Shell::Fish),
            "set -gx NROS_INTERFACE_SEARCH_PATH \"/w/src\" $NROS_INTERFACE_SEARCH_PATH\n"
        );
        let two = [PathBuf::from("/w/src"), PathBuf::from("/w/extra")];
        assert_eq!(
            env_line(&two, Shell::Posix),
            "export NROS_INTERFACE_SEARCH_PATH=\"/w/src:/w/extra:${NROS_INTERFACE_SEARCH_PATH:-}\"\n"
        );
        assert_eq!(
            env_line(&two, Shell::Fish),
            "set -gx NROS_INTERFACE_SEARCH_PATH \"/w/src\" \"/w/extra\" $NROS_INTERFACE_SEARCH_PATH\n"
        );
    }

    #[test]
    fn the_joins_are_one_list_per_side() {
        assert_eq!(join_search_path_cmake(&["a"]), "a");
        assert_eq!(join_search_path_cmake(&["a", "b"]), "a;b");
        assert_eq!(join_search_path_shell(&["a"]), "a");
        assert_eq!(join_search_path_shell(&["a", "b"]), "a:b");
    }
}

// =============================================================================
// #6208 — a workspace's RFC-0033 caps reach a package resolved from outside it
// =============================================================================

#[cfg(test)]
mod ament_codegen_caps_tests {
    use super::*;
    use std::fs;

    /// An interface package OUTSIDE the workspace, the shape of an ament share
    /// dir (`/opt/ros/<distro>/share/ext_msgs`) or a search-path root elsewhere:
    /// a nested type, an unbounded string, and an unbounded sequence of the
    /// nested type, all three named by the workspace's `nros-codegen.toml`.
    fn external_pkg(root: &Path) -> PathBuf {
        let pkg = root.join("share/ext_msgs");
        fs::create_dir_all(pkg.join("msg")).unwrap();
        fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>ext_msgs</name><version>1.0.0</version>\
             <member_of_group>rosidl_interface_packages</member_of_group></package>\n",
        )
        .unwrap();
        fs::write(pkg.join("msg/KeyValue.msg"), "string key\nstring value\n").unwrap();
        fs::write(
            pkg.join("msg/Status.msg"),
            "string message\nKeyValue[] values\n",
        )
        .unwrap();
        pkg
    }

    fn generate(ws: &Path, share: &Path, out: &Path) -> String {
        let package = Package::from_share_dir(share.to_path_buf()).unwrap();
        codegen_ament_pkg(
            &package,
            &[],
            None,
            CodegenDest {
                build_root: out,
                ws_root: ws,
            },
            RosEdition::Humble,
            false,
        )
        .unwrap();
        let mut text = String::new();
        // Every generated file, manifests included: the assertions name Rust
        // types, which only the sources carry.
        for entry in walkdir_files(&out.join("ext_msgs")) {
            text.push_str(&fs::read_to_string(&entry).unwrap_or_default());
        }
        text
    }

    fn walkdir_files(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    files.push(p);
                }
            }
        }
        files
    }

    #[test]
    fn a_workspace_cap_reaches_a_package_resolved_from_outside_it() {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(
            ws.join("nros-codegen.toml"),
            "[fields]\n\
             \"ext_msgs/Status.message\" = { cap = 128, mode = \"inline\" }\n\
             \"ext_msgs/Status.values\" = 8\n\
             \"ext_msgs/KeyValue.value\" = 32\n",
        )
        .unwrap();
        let share = external_pkg(t.path());
        let rust = generate(&ws, &share, &t.path().join("out"));
        assert!(
            rust.contains("heapless::String<128>"),
            "Status.message cap lost:\n{rust}"
        );
        assert!(
            rust.contains("heapless::String<32>"),
            "KeyValue.value cap lost:\n{rust}"
        );
        assert!(
            rust.lines()
                .any(|l| l.contains("values") && l.contains(", 8>")),
            "Status.values cap lost:\n{rust}"
        );
    }

    #[test]
    fn without_a_workspace_config_the_defaults_apply() {
        // Negative control: the same package, a workspace with no config.
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        let share = external_pkg(t.path());
        let rust = generate(&ws, &share, &t.path().join("out"));
        assert!(!rust.contains("heapless::String<128>"), "{rust}");
        assert!(rust.contains("heapless::String<256>"), "{rust}");
    }
}

#[cfg(test)]
mod codegen_set_tests {
    use super::*;
    use std::fs;

    fn interface_pkg(dir: &Path, name: &str, deps: &[&str]) {
        fs::create_dir_all(dir.join("msg")).unwrap();
        let deps: String = deps
            .iter()
            .map(|d| format!("<depend>{d}</depend>"))
            .collect();
        fs::write(
            dir.join("package.xml"),
            format!(
                "<package format=\"3\"><name>{name}</name><version>1.0.0</version>{deps}\
                 <member_of_group>rosidl_interface_packages</member_of_group></package>\n"
            ),
        )
        .unwrap();
        fs::write(dir.join("msg/Report.msg"), "int32 value\n").unwrap();
    }

    fn c_node_pkg(dir: &Path, name: &str, deps: &[&str]) {
        fs::create_dir_all(dir.join("src")).unwrap();
        let deps: String = deps
            .iter()
            .map(|d| format!("<depend>{d}</depend>"))
            .collect();
        fs::write(
            dir.join("package.xml"),
            format!(
                "<package format=\"3\"><name>{name}</name><version>1.0.0</version>{deps}\
                 </package>\n"
            ),
        )
        .unwrap();
        fs::write(dir.join("CMakeLists.txt"), "project(x C)\n").unwrap();
        fs::write(dir.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
    }

    /// A workspace vendoring two message repositories through
    /// `package_paths`, and one node that uses a single control package.
    fn vendored_workspace(root: &Path) {
        fs::write(
            root.join("nros.toml"),
            "[workspace]\npackage_paths = [\"external\"]\n",
        )
        .unwrap();
        let aw = root.join("external/autoware_msgs");
        interface_pkg(
            &aw.join("autoware_common_msgs"),
            "autoware_common_msgs",
            &["builtin_interfaces", "std_msgs"],
        );
        interface_pkg(
            &aw.join("autoware_control_msgs"),
            "autoware_control_msgs",
            &["autoware_common_msgs", "builtin_interfaces"],
        );
        interface_pkg(
            &aw.join("autoware_perception_msgs"),
            "autoware_perception_msgs",
            &["autoware_common_msgs", "std_msgs"],
        );
        interface_pkg(
            &aw.join("autoware_planning_msgs"),
            "autoware_planning_msgs",
            &["autoware_perception_msgs", "std_msgs"],
        );
        let t4 = root.join("external/tier4_autoware_msgs");
        interface_pkg(
            &t4.join("tier4_perception_msgs"),
            "tier4_perception_msgs",
            &["autoware_perception_msgs"],
        );
        interface_pkg(
            &t4.join("tier4_debug_msgs"),
            "tier4_debug_msgs",
            &["builtin_interfaces"],
        );
        c_node_pkg(
            &root.join("src/controller"),
            "controller",
            &["autoware_control_msgs", "std_msgs"],
        );
    }

    fn names(pkgs: &[&WsPkg]) -> Vec<String> {
        let mut v: Vec<String> = pkgs.iter().map(|p| p.name.clone()).collect();
        v.sort();
        v
    }

    /// Only what the node reaches, transitively through message-to-message
    /// dependencies; the rest of both repositories is left out.
    #[test]
    fn only_the_interface_packages_a_node_reaches_are_generated() {
        let t = tempfile::tempdir().unwrap();
        vendored_workspace(t.path());
        let (_, scan, _) = scan_for_query(Some(t.path()), Path::new("generated")).unwrap();
        assert_eq!(scan.iter().filter(|p| p.is_msg_pkg).count(), 6);
        let (kept, left) = codegen_set(&scan);
        assert_eq!(
            names(&kept),
            ["autoware_common_msgs", "autoware_control_msgs"]
        );
        assert_eq!(
            left,
            [
                "autoware_perception_msgs",
                "autoware_planning_msgs",
                "tier4_debug_msgs",
                "tier4_perception_msgs"
            ]
        );
    }

    /// `configure --verbose` says why each package is generated: the code
    /// package that reaches it and the shortest path (RFC-0152 D3).
    // GitHub #6206.
    #[test]
    fn each_generated_package_names_the_code_package_that_reaches_it() {
        let t = tempfile::tempdir().unwrap();
        vendored_workspace(t.path());
        let own = t.path().join("src/own_msgs_node");
        interface_pkg(&own, "own_msgs_node", &[]);
        fs::create_dir_all(own.join("src")).unwrap();
        let (_, scan, _) = scan_for_query(Some(t.path()), Path::new("generated")).unwrap();
        assert_eq!(
            codegen_chains(&scan),
            [
                (
                    "autoware_common_msgs".to_string(),
                    "controller depends on it (controller -> autoware_control_msgs -> \
                     autoware_common_msgs)"
                        .to_string()
                ),
                (
                    "autoware_control_msgs".to_string(),
                    "controller depends on it (controller -> autoware_control_msgs)".to_string()
                ),
                (
                    "own_msgs_node".to_string(),
                    "own_msgs_node carries code of its own".to_string()
                ),
            ]
        );
    }

    /// A node that carries its own messages is a root, so its interface
    /// package is generated although nothing depends on it.
    #[test]
    fn an_interface_package_with_code_is_a_root() {
        let t = tempfile::tempdir().unwrap();
        vendored_workspace(t.path());
        let own = t.path().join("src/own_msgs_node");
        interface_pkg(&own, "own_msgs_node", &["tier4_debug_msgs"]);
        fs::create_dir_all(own.join("src")).unwrap();
        let (_, scan, _) = scan_for_query(Some(t.path()), Path::new("generated")).unwrap();
        let (kept, _) = codegen_set(&scan);
        assert_eq!(
            names(&kept),
            [
                "autoware_common_msgs",
                "autoware_control_msgs",
                "own_msgs_node",
                "tier4_debug_msgs"
            ]
        );
    }

    /// The probe's set is the configure's: a message package that only a
    /// package with no component uses (an image's entry) is in it, and one
    /// no code uses is not.
    #[test]
    fn the_probe_set_is_the_configure_set() {
        let t = tempfile::tempdir().unwrap();
        vendored_workspace(t.path());
        c_node_pkg(
            &t.path().join("src/entry"),
            "entry",
            &["controller", "tier4_debug_msgs"],
        );
        let names = workspace_codegen_set(t.path()).unwrap();
        assert!(names.iter().any(|n| n == "tier4_debug_msgs"), "{names:?}");
        assert!(
            names.iter().any(|n| n == "autoware_control_msgs"),
            "{names:?}"
        );
        assert!(
            !names.iter().any(|n| n == "autoware_planning_msgs"),
            "{names:?}"
        );
    }

    /// A workspace of message packages only names no user of them, so every
    /// one is generated, as before.
    #[test]
    fn a_message_only_workspace_generates_everything() {
        let t = tempfile::tempdir().unwrap();
        vendored_workspace(t.path());
        fs::remove_dir_all(t.path().join("src/controller")).unwrap();
        interface_pkg(&t.path().join("src/local_msgs"), "local_msgs", &[]);
        let (_, scan, _) = scan_for_query(Some(t.path()), Path::new("generated")).unwrap();
        let (kept, left) = codegen_set(&scan);
        assert_eq!(kept.len(), 7);
        assert!(left.is_empty(), "{left:?}");
    }

    /// End to end through configure: the reached packages are generated, and
    /// a crate an earlier configure generated for a package outside the set
    /// is retired.
    #[test]
    fn configure_generates_the_closure_and_retires_what_left_it() {
        let t = tempfile::tempdir().unwrap();
        vendored_workspace(t.path());
        // What an earlier configure, which generated everything, left behind.
        let stale = t.path().join("generated/autoware_perception_msgs");
        fs::create_dir_all(&stale).unwrap();
        fs::write(
            stale.join("Cargo.toml"),
            "[package]\nname = \"autoware_perception_msgs\"\nversion = \"0.0.0\"\n\
             [package.metadata.nros]\nament_version = \"1.0.0\"\n",
        )
        .unwrap();
        // ... and its ledger, which is what makes the crate configure's to
        // retire (#6516).
        write_emitted_ledger(
            &t.path().join("generated"),
            &["autoware_perception_msgs".to_string()].into(),
        )
        .unwrap();
        // A crate ANOTHER generator wrote: not in any ledger, so it stays.
        let foreign = t.path().join("generated/px4_msgs");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(
            foreign.join("Cargo.toml"),
            "[package]\nname = \"px4_msgs\"\nversion = \"0.0.0\"\n\
             [package.metadata.nros]\nament_version = \"1.0.0\"\n",
        )
        .unwrap();
        let mut args = crate::cmd::configure::default_sync_args();
        args.workspace = Some(t.path().to_path_buf());
        args.no_metadata = true;
        args.no_provider_index = true;
        args.offline = true;
        run_sync(args).unwrap();
        let generated = t.path().join("generated");
        assert!(
            generated.join("px4_msgs").join("Cargo.toml").exists(),
            "configure must not remove a crate it did not produce (#6516)"
        );
        for kept in ["autoware_common_msgs", "autoware_control_msgs"] {
            assert!(
                is_generated_msg_crate(&generated.join(kept)),
                "{kept} is generated"
            );
        }
        for left in [
            "autoware_perception_msgs",
            "autoware_planning_msgs",
            "tier4_perception_msgs",
            "tier4_debug_msgs",
        ] {
            assert!(!generated.join(left).exists(), "{left} is not generated");
        }
    }
}
