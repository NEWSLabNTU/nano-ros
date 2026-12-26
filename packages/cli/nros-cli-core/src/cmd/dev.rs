//! `nros dev` — the developer and build-system tier (RFC-0117 D1/D3).
//!
//! Every verb here already existed under an older spelling, and its callers
//! (cmake, west, `just`, gates) parse its output, so this module adds
//! SPELLINGS and nothing else. A `dev` command is parsed into [`Args`] and
//! [`lower`]ed into the [`Cmd`] its old spelling parses into, before the stale
//! guard and the dispatch see it. One dispatch therefore serves both
//! spellings, and the guard's per-verb answer (`cmd_name` in `lib.rs`) cannot
//! differ between them.
//!
//! The old spellings stay as hidden variants of [`Cmd`] and of the nouns they
//! lived under (RFC-0117 D5: a dev alias is silent). [`ALIASES`] lists every
//! pair, and the test below proves each new spelling lowers to exactly what
//! its old spelling parses to.

use clap::{Args as ClapArgs, Subcommand};

use crate::cmd::{
    self, Cmd, board_facts, entity_census, entity_inventory, image_facts, leaf_system,
    message_bound_knobs, metadata, model_path, profile, sdk_front, sdk_path, sdk_root,
    sizing_descriptor, toolchain, west_leaf_sizing, ws,
};

#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub noun: Noun,
}

#[derive(Debug, Subcommand)]
pub enum Noun {
    /// Generate message bindings and baked sources for a build system.
    Codegen(cmd::codegen::Args),
    /// Facts about one image, for the configure step that builds it.
    #[command(subcommand)]
    Image(Image),
    /// Lower an RMW selection into the build facts its descriptor declares.
    #[command(subcommand)]
    Rmw(Rmw),
    /// Seed, check and rewrite the lockfiles and patch tables nros manages.
    #[command(subcommand)]
    Lock(Lock),
    /// The cargo build-profile table that cmake and shell recipes read.
    #[command(subcommand_negates_reqs = true)]
    Profile(profile::Args),
    /// Project a board descriptor for a build system.
    #[command(subcommand)]
    Board(Board),
    /// Workspace discovery: the interface search path, providers, build order.
    #[command(subcommand)]
    Ws(Ws),
    /// Where the SDK, its tools and the toolchain's manifest are.
    #[command(subcommand)]
    Sdk(Sdk),
    /// Collect component source metadata for orchestration planning.
    Metadata(metadata::Args),
    /// Check a runner package: built, answers `describe`, speaks our protocol.
    // phase-527 W7 (RFC-0119 D10). Born under `nros dev`: no old spelling.
    // Since issue 2294 the alias of the user-tier `nros check <name>`.
    #[command(subcommand)]
    Runner(cmd::extension_check::RunnerSub),
    /// Check a command package: built, its descriptor and executable usable.
    // phase-527 W7 (RFC-0119 D10). Born under `nros dev`: no old spelling.
    // Since issue 2294 the alias of the user-tier `nros check <name>`.
    #[command(subcommand)]
    Command(cmd::extension_check::CommandSub),
    /// Turn a standalone package into a workspace: a node package plus a
    /// bringup holding its system.toml.
    // RFC-0121 D8, phase-531 W6. Born under `nros dev`: no old spelling.
    #[command(name = "migrate-bringup")]
    MigrateBringup(cmd::migrate_bringup::Args),
    /// Generate a project's message bindings, cargo patch config and metadata
    /// sidecars, without configuring any image (no census, no host configure).
    // Issue 2318. Born under `nros dev`: no old spelling. The user verb is
    // `nros configure`, which runs this and then every image's stages.
    Bindings(BindingsArgs),
    /// The FIFO jobserver a fan-out pool hands its units.
    // Issue 2421. Born under `nros dev`: no old spelling.
    #[command(subcommand)]
    Jobserver(Jobserver),
    /// Check a probe build dir that shares one cargo build-dir per key: no
    /// crate built twice under two path spellings, and every uplifted image
    /// archive carrying its own root's code.
    // phase-559 W10. Born under `nros dev`: no old spelling. The probe runs
    // the same check after every build; this is its negative-control entry.
    #[command(name = "shared-build-dir-check")]
    SharedBuildDirCheck(SharedBuildDirCheckArgs),
    /// Whether a Zephyr SDK holds the GNU toolchain a board builds with, read
    /// from the board's YAML and the SDK's own arch table. Prints the toolchain
    /// when present; refuses, naming the fetch, when missing; prints nothing
    /// when the question cannot be asked (a board outside the Zephyr tree).
    // Issue 2913. Born under `nros dev`: no old spelling. The shell lanes ask
    // the rule `nros build` applies, rather than keeping a second copy.
    #[command(name = "zephyr-toolchain")]
    ZephyrToolchain(ZephyrToolchainArgs),
    /// Copy stdin to a TCP connection and the connection to stdout, until
    /// either side closes. QEMU runs one per guest connection to forward an
    /// emulated board's baked locator to a run's own router.
    // Issue 3045. Born under `nros dev`: no old spelling. `nros run --router
    // own` names it in a QEMU `guestfwd=...-cmd:` so a test needs no socat.
    Relay(RelayArgs),
    /// Forward between the CAN frame driver's `udp` datagrams and a SocketCAN
    /// interface, both ways, for an image whose `[image.<id>.can] driver =
    /// "udp"`. Counts what it refuses; prints the counters on exit.
    // RFC-0132, phase-478 I53 amendment (A4). Born under `nros dev`: a
    // test-bench tool, no old spelling.
    CanGateway(CanGatewayArgs),
    /// Write the design viewer's input: per bringup, one versioned JSON file
    /// (`build/nros/view/<bringup>.json`) holding the graph, the launch tree,
    /// the real-time views and the diagnostics, each element with its origin
    /// or the reason it has none.
    // GitHub #7848, RFC-0151 D10. Born under `nros dev`: `nros view` (#7849)
    // asks for it through `$NROS_CLI` (RFC-0119 D7).
    ViewData(cmd::view_data::Args),
}

/// `nros dev can-gateway`.
#[derive(Debug, ClapArgs)]
pub struct CanGatewayArgs {
    /// Where the gateway receives the image's frames: the image's `peer` and
    /// `port`, as the host sees them (`192.168.10.1:5555`).
    #[arg(long)]
    pub listen: String,
    /// Where frames from the bus go, and the one source a frame is taken
    /// from: the image's address and its `local_port` (`192.168.10.2:5555`).
    #[arg(long)]
    pub image: String,
    /// The SocketCAN interface (`vcan0`). FD frames pass when its MTU is the
    /// CAN FD MTU; on a classic interface an FD frame is refused and counted.
    #[arg(long)]
    pub can: String,
    /// Stop after this many seconds (default: until SIGINT or SIGTERM).
    #[arg(long)]
    pub duration: Option<u64>,
}

/// `nros dev relay`.
#[derive(Debug, ClapArgs)]
pub struct RelayArgs {
    /// The address to connect to (`127.0.0.1:45675`).
    pub to: String,
}

/// `nros dev zephyr-toolchain`.
#[derive(Debug, ClapArgs)]
pub struct ZephyrToolchainArgs {
    /// The board target, as west takes it (`qemu_cortex_a53/qemu_cortex_a53/smp`).
    #[arg(long)]
    pub board: String,
    /// The Zephyr tree (`ZEPHYR_BASE`).
    #[arg(long)]
    pub zephyr_base: std::path::PathBuf,
    /// The Zephyr SDK root (`ZEPHYR_SDK_INSTALL_DIR`).
    #[arg(long)]
    pub sdk: std::path::PathBuf,
}

/// `nros dev shared-build-dir-check`.
#[derive(Debug, ClapArgs)]
pub struct SharedBuildDirCheckArgs {
    /// The probe's CMake build dir (holds `nros-image-roots/` and `cargo/`).
    pub build_dir: std::path::PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum Jobserver {
    /// Point every make a configured build dir's CMake cache records at the
    /// make on PATH, when the recorded one is older than 4.4 (or gone) and so
    /// cannot join a FIFO jobserver. Prints each entry it rewrote.
    RepairMakes(RepairMakesArgs),
}

/// `nros dev jobserver repair-makes`.
#[derive(Debug, ClapArgs)]
pub struct RepairMakesArgs {
    /// Configured build dirs (each `CMakeCache.txt`, and its immediate
    /// subdirectories', as for a sysbuild). A dir with no cache is skipped.
    #[arg(required = true)]
    pub dirs: Vec<std::path::PathBuf>,
}

/// `nros dev bindings`: the project-wide part of `nros configure` alone.
#[derive(Debug, ClapArgs)]
pub struct BindingsArgs {
    #[command(flatten)]
    pub sync: ws::SyncArgs,
}

#[derive(Debug, Subcommand)]
pub enum Image {
    /// Print the resolved image as data, for a west build that derives its
    /// cargo invocation from `[image.*]`.
    Facts(image_facts::Args),
    /// Write an owned entry's adapter crate (`generated/nros-derived/<pkg>`)
    /// from its bringup, without a configure, for a tree compiled with plain
    /// cargo.
    Adapter(crate::cmd::materialize::AdapterArgs),
    /// Print the resolved SystemModel path for a bringup, launch file and
    /// arguments.
    #[command(name = "model-path")]
    ModelPath(model_path::Args),
    /// Print a single-package leaf's deployment: board, RMW, domain, network
    /// identity and the C/C++ deploy token.
    #[command(name = "leaf-system")]
    LeafSystem(leaf_system::LeafSystemArgs),
    /// Print one deploy's resolved board facts and site config as
    /// `KEY=VALUE` lines.
    #[command(name = "board-facts")]
    BoardFacts(board_facts::BoardFactsArgs),
    /// Print the entity facts an image's archive build hands cargo, as
    /// `KEY=VALUE` lines, from its inventory and sizing descriptor.
    #[command(name = "entity-facts")]
    EntityFacts(cmd::image_entity_facts::EntityFactsArgs),
    /// Read back the sizing descriptor `nros sync` wrote for an entry.
    ///
    /// Build plumbing: its output is read by the build. To read what the
    /// build derived for an image, run `nros image show <image> --derived`.
    // RFC-0133 D3 (ruled 2026-11-27): plumbing, not an old spelling.
    #[command(name = "sizing-descriptor")]
    SizingDescriptor(sizing_descriptor::SizingDescriptorArgs),
    /// A standalone Zephyr Rust leaf's derived sizes, for its west configure.
    #[command(name = "west-leaf-sizing")]
    WestLeafSizing(west_leaf_sizing::WestLeafSizingArgs),
    /// Compose an image's registered entity declarations into its inventory.
    ///
    /// Build plumbing: its output is read by the build. To see an image's
    /// nodes, run `nros image show <image> --nodes`.
    #[command(name = "entity-inventory")]
    EntityInventory(entity_inventory::EntityInventoryArgs),
    /// Run, check or locate the entity census an image's configure compares
    /// against its contract.
    ///
    /// Build plumbing: its output is read by the build. To see the topics,
    /// services and actions an image creates, run
    /// `nros image show <image> --topics`.
    #[command(name = "entity-census")]
    EntityCensus(entity_census::EntityCensusArgs),
    /// Print the dimensions of a resolved SystemModel.
    #[command(name = "model-dims", hide = true)]
    ModelDims(ws::ModelDimsArgs),
    #[command(name = "message-bound-knobs", hide = true)]
    MessageBoundKnobs(message_bound_knobs::MessageBoundKnobsArgs),
    /// Print a bringup's `system.toml` with its `include = [..]` fragments
    /// expanded, for a configure that reads the file without a TOML parser.
    #[command(name = "system-toml")]
    SystemToml(cmd::system_toml_expand::Args),
}

#[derive(Debug, Subcommand)]
pub enum Rmw {
    /// Lower one declared RMW name to the build facts its descriptor declares.
    ///
    /// Build plumbing: its output is read by the build. To see which RMW
    /// backends exist, run `nros rmw list`.
    Dispatch(ws::RmwDispatchArgs),
    /// Print a bringup's default session RMW file for one backend.
    Config(ws::RmwConfigArgs),
    /// A bridged domain's RMW session properties as a C header.
    #[command(name = "session-properties")]
    SessionProperties(ws::SessionPropertiesArgs),
}

#[derive(Debug, Subcommand)]
pub enum Lock {
    /// Seed `<dir>/Cargo.lock` from the registry pin set, when it has none.
    Seed(ws::SeedLockArgs),
    /// Hold the locks a plain `cargo` resolved to the pin set.
    Check(ws::CheckLockArgs),
    /// Write, or with `--check` report, the managed message rows of every
    /// Rust package.
    #[command(name = "managed-deps")]
    ManagedDeps(ws::ManagedDepsArgs),
    /// Print the `[patch.crates-io]` table a cmake runtime umbrella needs.
    #[command(name = "central-patch")]
    CentralPatch(ws::CentralPatchArgs),
}

#[derive(Debug, Subcommand)]
pub enum Board {
    /// Project a board descriptor into cmake variables.
    #[command(name = "cmake-vars")]
    CmakeVars(cmd::board::CmakeVarsArgs),
    /// Print a board's resolved network identity defaults.
    Net(cmd::board::NetArgs),
}

#[derive(Debug, Subcommand)]
pub enum Ws {
    /// Print the shell export adding a directory to the interface search path.
    Env(ws::EnvArgs),
    /// Print the workspace's packages in dependency order.
    Order(ws::OrderArgs),
    /// List packages that announce a provision, across the search path.
    ///
    /// Build plumbing: its output is read by the build. To see the RMW
    /// backends, boards, platforms or runners a workspace reaches, run
    /// `nros rmw list`, `nros board list`, `nros platform list` or
    /// `nros runner list`.
    Providers(ws::ProvidersArgs),
}

#[derive(Debug, Subcommand)]
pub enum Sdk {
    /// Point `$NROS_HOME/bin/<name>` at the newest installed version of a tool.
    Front(sdk_front::Args),
    /// Print the constructed install path of a provisioned tool.
    Path(sdk_path::Args),
    /// Print the nano-ros SDK root this toolchain resolves.
    Root(sdk_root::Args),
    /// Read, or stamp, the toolchain's `share/nros/manifest.toml`.
    Manifest(toolchain::ManifestArgs),
}

/// Lower a `dev` command into the [`Cmd`] its old spelling parses to.
pub fn lower(args: Args) -> Cmd {
    let ws = |command| Cmd::Ws(ws::Args { command });
    match args.noun {
        // `rust` and `system` are the old `generate-rust` and
        // `codegen-system`, gathered under the codegen noun.
        Noun::Codegen(mut a) => match a.command.take() {
            Some(cmd::codegen::Sub::Rust(r)) => Cmd::GenerateRust(r),
            Some(cmd::codegen::Sub::System(s)) => Cmd::CodegenSystem(s),
            other => {
                a.command = other;
                Cmd::Codegen(a)
            }
        },
        Noun::Image(v) => match v {
            Image::Facts(a) => Cmd::ImageFacts(a),
            Image::Adapter(a) => Cmd::ImageAdapter(a),
            Image::ModelPath(a) => Cmd::ModelPath(a),
            Image::LeafSystem(a) => ws(ws::Sub::LeafSystem(a)),
            Image::BoardFacts(a) => ws(ws::Sub::BoardFacts(a)),
            Image::EntityFacts(a) => ws(ws::Sub::EntityFacts(a)),
            Image::SizingDescriptor(a) => ws(ws::Sub::SizingDescriptor(a)),
            Image::WestLeafSizing(a) => ws(ws::Sub::WestLeafSizing(a)),
            Image::EntityInventory(a) => ws(ws::Sub::EntityInventory(a)),
            Image::EntityCensus(a) => ws(ws::Sub::EntityCensus(a)),
            Image::ModelDims(a) => ws(ws::Sub::ModelDims(a)),
            Image::MessageBoundKnobs(a) => ws(ws::Sub::MessageBoundKnobs(a)),
            Image::SystemToml(a) => Cmd::SystemTomlExpand(a),
        },
        Noun::Rmw(v) => match v {
            Rmw::Dispatch(a) => ws(ws::Sub::RmwDispatch(a)),
            Rmw::Config(a) => ws(ws::Sub::RmwConfig(a)),
            Rmw::SessionProperties(a) => ws(ws::Sub::SessionProperties(a)),
        },
        Noun::Lock(v) => match v {
            Lock::Seed(a) => ws(ws::Sub::SeedLock(a)),
            Lock::Check(a) => ws(ws::Sub::CheckLock(a)),
            Lock::ManagedDeps(a) => ws(ws::Sub::ManagedDeps(a)),
            Lock::CentralPatch(a) => ws(ws::Sub::CentralPatch(a)),
        },
        Noun::Profile(a) => Cmd::Profile(a.verb.into()),
        Noun::Board(v) => Cmd::Board(match v {
            Board::CmakeVars(a) => cmd::board::Args::CmakeVars(a),
            Board::Net(a) => cmd::board::Args::Net(a),
        }),
        Noun::Ws(v) => match v {
            Ws::Env(a) => ws(ws::Sub::Env(a)),
            Ws::Order(a) => ws(ws::Sub::Order(a)),
            Ws::Providers(a) => ws(ws::Sub::Providers(a)),
        },
        Noun::Sdk(v) => match v {
            Sdk::Front(a) => Cmd::SdkFront(a),
            Sdk::Path(a) => Cmd::SdkPath(a),
            Sdk::Root(a) => Cmd::SdkRoot(a),
            Sdk::Manifest(a) => Cmd::Toolchain(toolchain::Args {
                command: toolchain::Sub::Manifest(a),
            }),
        },
        Noun::Metadata(a) => Cmd::Metadata(a),
        // Born under `nros dev` with no older spelling to lower into: run as
        // they are (`crate::run`'s `Cmd::Dev` arm).
        noun @ (Noun::Runner(_)
        | Noun::Command(_)
        | Noun::MigrateBringup(_)
        | Noun::Bindings(_)
        | Noun::Jobserver(_)
        | Noun::SharedBuildDirCheck(_)
        | Noun::ZephyrToolchain(_)
        | Noun::Relay(_)
        | Noun::CanGateway(_)
        | Noun::ViewData(_)) => Cmd::Dev(Args { noun }),
    }
}

/// Verbs born under `nros dev`, which no older spelling lowers to, so they
/// have no row in [`ALIASES`].
pub const BORN_IN_DEV: &[&str] = &[
    "dev runner check",
    "dev command check",
    "dev migrate-bringup",
    "dev bindings",
    "dev jobserver repair-makes",
    "dev shared-build-dir-check",
    "dev zephyr-toolchain",
    "dev relay",
    "dev can-gateway",
    "dev view-data",
    "dev image entity-facts",
    "dev image system-toml",
    "dev image adapter",
];

/// Run a `nros dev` command [`lower`] left as it is.
///
/// # Errors
///
/// What the verb returns.
pub fn run_unlowered(args: Args) -> eyre::Result<()> {
    match args.noun {
        Noun::Runner(cmd::extension_check::RunnerSub::Check(a)) => {
            cmd::extension_check::runner_check(a)
        }
        Noun::Command(cmd::extension_check::CommandSub::Check(a)) => {
            cmd::extension_check::command_check(a)
        }
        Noun::MigrateBringup(a) => cmd::migrate_bringup::run(a),
        Noun::Bindings(a) => cmd::configure::bindings_only(a.sync).map(|_| ()),
        Noun::Jobserver(Jobserver::RepairMakes(a)) => repair_makes(&a),
        Noun::SharedBuildDirCheck(a) => {
            crate::orchestration::shared_build_dir::check(&a.build_dir)?;
            println!(
                "nros dev shared-build-dir-check: {} is safe to share",
                a.build_dir.display()
            );
            Ok(())
        }
        Noun::ZephyrToolchain(a) => {
            use crate::builder::zephyr::{ToolchainCheck, board_toolchain_check};
            match board_toolchain_check(&a.zephyr_base, &a.sdk, &a.board) {
                ToolchainCheck::Present(t) => {
                    println!("{}", t.toolchain);
                    Ok(())
                }
                ToolchainCheck::Missing(t) => eyre::bail!("{}", t.refusal(&a.board, &a.sdk)),
                ToolchainCheck::Unknown => Ok(()),
            }
        }
        Noun::Relay(a) => relay(&a.to, std::io::stdin(), std::io::stdout()),
        Noun::CanGateway(a) => crate::cmd::can_gateway::run(&a),
        Noun::ViewData(a) => cmd::view_data::run(a),
        other => unreachable!("`nros dev` lowers {other:?}"),
    }
}

/// `nros dev relay`: one connection to `to`, with `input` copied to it and
/// what it sends copied to `output`, until either side closes.
///
/// When `input` ends the connection's write half is shut, so the peer sees
/// the close; the copy back runs until the peer closes too.
///
/// # Errors
///
/// The connection could not be made.
pub fn relay(
    to: &str,
    mut input: impl std::io::Read + Send + 'static,
    mut output: impl std::io::Write,
) -> eyre::Result<()> {
    use eyre::WrapErr as _;
    let stream = std::net::TcpStream::connect(to)
        .wrap_err_with(|| format!("nros dev relay: connecting to {to}"))?;
    let _ = stream.set_nodelay(true);
    let mut up = stream
        .try_clone()
        .wrap_err("nros dev relay: cloning the connection")?;
    let pump = std::thread::spawn(move || {
        let _ = std::io::copy(&mut input, &mut up);
        let _ = up.shutdown(std::net::Shutdown::Write);
    });
    let mut down = stream;
    // Unbuffered both ways: QEMU's pipe and a zenoh frame both want each
    // write delivered as it comes, not when a buffer fills.
    let mut buf = [0u8; 16 * 1024];
    loop {
        match std::io::Read::read(&mut down, &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if output.write_all(&buf[..n]).is_err() || output.flush().is_err() {
                    break;
                }
            }
        }
    }
    let _ = down.shutdown(std::net::Shutdown::Both);
    drop(pump);
    Ok(())
}

/// `nros dev jobserver repair-makes` (issue 2421).
fn repair_makes(a: &RepairMakesArgs) -> eyre::Result<()> {
    use crate::builder::jobserver as js;
    let Some(new) = js::make_on_path() else {
        eprintln!("nros dev jobserver repair-makes: no make on PATH; caches left alone");
        return Ok(());
    };
    match js::tool_version(&new) {
        Some(v) if v >= js::MAKE_FIFO => {}
        v => {
            eprintln!(
                "nros dev jobserver repair-makes: the make on PATH ({}, {}) is older than \
                 4.4 itself; caches left alone",
                new.display(),
                v.map_or("no version".to_string(), |(a, b)| format!("{a}.{b}"))
            );
            return Ok(());
        }
    }
    for dir in &a.dirs {
        for r in js::repair_cached_makes(dir, &new, &|m| js::tool_version(m))? {
            let was = r
                .was_version
                .map_or("gone".to_string(), |(a, b)| format!("make {a}.{b}"));
            println!(
                "repaired {} {}: {} ({was}) -> {}, which can join a FIFO jobserver",
                r.cache.display(),
                r.key,
                r.was.display(),
                new.display()
            );
        }
    }
    Ok(())
}

/// Every old spelling a `dev` verb replaced, as `(old, new)` command paths.
///
/// The old spelling stays a hidden, silent alias (RFC-0117 D5). The tests
/// below hold this table complete in both directions: every `dev` verb has a
/// row, and every row's two spellings parse to the same command.
pub const ALIASES: &[(&str, &str)] = &[
    ("codegen", "dev codegen"),
    ("generate-rust", "dev codegen rust"),
    ("codegen-system", "dev codegen system"),
    ("image-facts", "dev image facts"),
    ("model-path", "dev image model-path"),
    ("ws leaf-system", "dev image leaf-system"),
    ("ws board-facts", "dev image board-facts"),
    ("ws sizing-descriptor", "dev image sizing-descriptor"),
    ("ws west-leaf-sizing", "dev image west-leaf-sizing"),
    ("ws entity-inventory", "dev image entity-inventory"),
    ("ws entity-census", "dev image entity-census"),
    ("ws model-dims", "dev image model-dims"),
    ("ws message-bound-knobs", "dev image message-bound-knobs"),
    ("ws rmw-dispatch", "dev rmw dispatch"),
    ("ws rmw-config", "dev rmw config"),
    ("ws session-properties", "dev rmw session-properties"),
    ("ws seed-lock", "dev lock seed"),
    ("ws check-lock", "dev lock check"),
    ("ws managed-deps", "dev lock managed-deps"),
    ("ws central-patch", "dev lock central-patch"),
    ("profile resolve", "dev profile resolve"),
    ("profile args", "dev profile args"),
    ("profile dir", "dev profile dir"),
    ("profile carve-out", "dev profile carve-out"),
    ("profile env", "dev profile env"),
    ("board cmake-vars", "dev board cmake-vars"),
    ("board net", "dev board net"),
    ("ws env", "dev ws env"),
    ("ws order", "dev ws order"),
    ("ws providers", "dev ws providers"),
    ("sdk-front", "dev sdk front"),
    ("sdk-path", "dev sdk path"),
    ("sdk-root", "dev sdk root"),
    ("toolchain manifest", "dev sdk manifest"),
    ("metadata", "dev metadata"),
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    #[derive(Debug, Parser)]
    #[command(name = "nros")]
    pub(crate) struct Cli {
        #[command(subcommand)]
        pub(crate) cmd: Cmd,
    }

    pub(crate) fn find<'a>(root: &'a clap::Command, path: &str) -> &'a clap::Command {
        path.split(' ').fold(root, |c, name| {
            c.find_subcommand(name)
                .unwrap_or_else(|| panic!("`nros {path}`: no subcommand `{name}`"))
        })
    }

    /// The argument and subcommand tree, without help text: two spellings
    /// over one `Args` type have the same shape, two different types do not.
    pub(crate) fn shape(c: &clap::Command) -> String {
        let mut args: Vec<String> = c
            .get_arguments()
            .map(|a| {
                format!(
                    "{}:{:?}:{:?}:{}",
                    a.get_id(),
                    a.get_long(),
                    a.get_short(),
                    a.is_required_set()
                )
            })
            .collect();
        args.sort();
        let mut subs: Vec<String> = c
            .get_subcommands()
            .map(|s| format!("{}{{{}}}", s.get_name(), shape(s)))
            .collect();
        subs.sort();
        format!("[{}]({})", args.join(","), subs.join(","))
    }

    /// A parseable argv for `path`: descend through required subcommands
    /// (taking the first), then supply every required argument with `1`, or
    /// its first possible value.
    pub(crate) fn argv(root: &clap::Command, path: &str) -> Vec<String> {
        let mut v: Vec<String> = std::iter::once("nros")
            .chain(path.split(' '))
            .map(String::from)
            .collect();
        let mut c = find(root, path);
        while c.is_subcommand_required_set() {
            c = c.get_subcommands().next().expect("a required subcommand");
            v.push(c.get_name().to_string());
        }
        let sample = |a: &clap::Arg| {
            a.get_possible_values()
                .first()
                .map(|p| p.get_name().to_string())
                .unwrap_or_else(|| "1".to_string())
        };
        let mut positional: Vec<&clap::Arg> = Vec::new();
        for a in c.get_arguments().filter(|a| a.is_required_set()) {
            if a.is_positional() {
                positional.push(a);
            } else if let Some(long) = a.get_long() {
                v.push(format!("--{long}"));
                v.push(sample(a));
            }
        }
        positional.sort_by_key(|a| a.get_index());
        v.extend(positional.into_iter().map(sample));
        v
    }

    pub(crate) fn parsed(argv: &[String]) -> Cmd {
        match Cli::try_parse_from(argv) {
            Ok(cli) => crate::cmd::lower(cli.cmd),
            Err(e) => panic!("`{}` does not parse: {e}", argv.join(" ")),
        }
    }

    #[test]
    fn every_alias_pair_parses_to_the_same_command() {
        let root = Cli::command();
        for (old, new) in ALIASES {
            assert_eq!(
                shape(find(&root, old)),
                shape(find(&root, new)),
                "`nros {old}` and `nros {new}` take different arguments"
            );
            let old_argv = argv(&root, old);
            let mut new_argv = argv(&root, new);
            // The tail after the command path must be the same for both, so
            // build the new argv from the old one's tail.
            let old_tail = &old_argv[1 + old.split(' ').count()..];
            new_argv.truncate(1 + new.split(' ').count());
            new_argv.extend(old_tail.iter().cloned());
            assert_eq!(
                format!("{:?}", parsed(&old_argv)),
                format!("{:?}", parsed(&new_argv)),
                "`{}` and `{}` lower to different commands",
                old_argv.join(" "),
                new_argv.join(" ")
            );
        }
    }

    #[test]
    fn every_dev_verb_has_an_alias_row() {
        let root = Cli::command();
        let dev = find(&root, "dev");
        let mut missing = Vec::new();
        for noun in dev.get_subcommands() {
            let noun_path = format!("dev {}", noun.get_name());
            // A noun that IS an old verb (codegen, profile, metadata) is one
            // row; its own subcommands came with it.
            if ALIASES.iter().any(|(_, new)| *new == noun_path) {
                continue;
            }
            for verb in noun.get_subcommands() {
                let path = format!("{noun_path} {}", verb.get_name());
                if !ALIASES.iter().any(|(_, new)| *new == path)
                    && !BORN_IN_DEV.contains(&path.as_str())
                {
                    missing.push(path);
                }
            }
        }
        assert!(
            missing.is_empty(),
            "dev verbs with no alias row: {missing:?}"
        );
    }

    #[test]
    fn old_dev_spellings_are_hidden() {
        let root = Cli::command();
        let shown: Vec<&str> = ALIASES
            .iter()
            .map(|(old, _)| *old)
            .filter(|old| !find(&root, old).is_hide_set())
            .collect();
        assert!(shown.is_empty(), "old spellings still in help: {shown:?}");
        assert!(
            find(&root, "dev").is_hide_set(),
            "`nros dev` must be hidden"
        );
    }
}

#[cfg(test)]
mod relay_tests {
    use super::relay;
    use std::io::{Read, Write};

    // Issue 3045: QEMU runs one relay per guest connection, so a client that
    // drops and re-dials gets a second relay to the same router. Two relays in
    // turn must each carry their own exchange, both ways.
    #[test]
    fn each_relay_carries_one_connection_and_a_second_one_reconnects() {
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let to = server.local_addr().unwrap().to_string();
        let echo = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut c, _) = server.accept().unwrap();
                let mut got = Vec::new();
                c.read_to_end(&mut got).unwrap();
                got.reverse();
                c.write_all(&got).unwrap();
            }
        });
        for word in ["first", "again"] {
            let mut out = Vec::new();
            relay(
                &to,
                std::io::Cursor::new(word.as_bytes().to_vec()),
                &mut out,
            )
            .unwrap();
            let want: Vec<u8> = word.bytes().rev().collect();
            assert_eq!(out, want, "relay for `{word}`");
        }
        echo.join().unwrap();
    }

    #[test]
    fn a_relay_with_nothing_to_reach_fails_naming_the_address() {
        // Port 0, which nothing can listen on, so the connect is refused at
        // once. A port freed by dropping a listener is a race: a parallel
        // test may bind it before the connect, which then succeeds (#6281).
        let to = "127.0.0.1:0";
        let e = relay(to, std::io::empty(), std::io::sink()).unwrap_err();
        assert!(format!("{e:#}").contains(to), "{e:#}");
    }
}
