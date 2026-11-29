//! `nros new <name>` — Phase 111.A.4.
//!
//! Forwards to `cargo_nano_ros::scaffold::scaffold_package` so the CLI
//! stays in lockstep with the shared scaffolding implementation.
//!
//! The node is the `--template` role (phase-517 W12), and the package flags
//! mirror `ros2 pkg create`: `--node-name`, `--dependencies`, `--license`,
//! `--description`, `--maintainer-name`, `--maintainer-email` and
//! `--destination-directory`. `--build-type` is not taken (`--lang` decides
//! it) and neither is `--library-name` (`--component` is the library shape).

use cargo_nano_ros::scaffold::{ComponentScaffoldConfig, PackageMeta, Role, scaffold_component_at};
use clap::Args as ClapArgs;
use eyre::{Result, bail};
use std::path::PathBuf;

use crate::cmd::{
    new_system::{BringupScaffold, scaffold_bringup},
    new_workspace,
    scaffold_deploy::{DeployScaffold, ScaffoldTable, scaffold_deploy},
};

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Project directory to create, or a mode keyword.
    ///
    /// The literal keyword `system` enters bringup-scaffold mode: `nros new
    /// system <name>_bringup --components <pkg1,pkg2,...>`.
    // Bringup-scaffold mode is Phase 212.F.
    pub name: Option<PathBuf>,

    /// The bringup package directory, or the package name in a package-scaffold mode.
    ///
    /// The bringup directory when the first positional is the literal
    /// `system`; the <name> when it is the literal `platform` or `board`.
    // Bringup-scaffold mode is Phase 212.F; the `platform` / `board`
    // package-scaffold modes are phase-290 W4.b.
    pub system_name: Option<PathBuf>,

    /// The platform a `nros new board <name>` targets.
    ///
    /// A platform directory name, e.g. `zephyr`, `bare-metal`, or one
    /// scaffolded via `nros new platform`.
    // phase-290 W4.b.
    #[arg(long = "for-platform")]
    pub for_platform: Option<String>,

    /// The built-in platform family a `nros new platform <name>` builds as,
    /// written as its `nros-platform.toml` `inherits` (e.g. `bare-metal`,
    /// `freertos`).
    ///
    /// A board naming the platform builds as the first built-in platform this
    /// chain reaches. Without it the line is written commented out, and a
    /// board naming the platform is refused until it is set.
    // Issue 2310.
    #[arg(long = "inherits")]
    pub inherits: Option<String>,

    /// Comma-separated component package names for
    /// `nros new system <bringup> --components <list>`.
    // Phase 212.F.
    #[arg(long, value_delimiter = ',')]
    pub components: Vec<String>,

    /// One component package name; repeatable.
    ///
    /// An alternative to `--components <a,b,c>` when commas in the shell are
    /// awkward. Merged with `--components`.
    // Phase 212.F. Merged at dispatch time.
    #[arg(long = "component-name")]
    pub component_name: Vec<String>,

    /// Workspace root holding the cargo `Cargo.toml` to update.
    ///
    /// Defaults to the parent of the bringup dir.
    // Phase 212.F.
    #[arg(long)]
    pub workspace_root: Option<PathBuf>,

    /// Parent dir under which the bringup package is created.
    ///
    /// Defaults to the current working directory.
    // Phase 212.F.
    #[arg(long)]
    pub into: Option<PathBuf>,

    /// Skip the optional `config/` sub-dir.
    // Phase 212.F.
    #[arg(long)]
    pub no_config: bool,

    /// Skip the optional `README.md`.
    // Phase 212.F.
    #[arg(long)]
    pub no_readme: bool,

    /// Target platform. In project mode give this or `--board`.
    ///
    /// `--board` alone reads the platform from the board. `linux` is the host
    /// board. `esp32` is not offered: ESP32 support is dormant.
    // ESP32 dormancy is issue 1525 — the scaffold code is kept, the front door
    // is closed.
    //
    // `linux` is the host board (phase-500 W1). `native` and `posix` were
    // deprecated aliases for it until phase-500 W5; they are still PARSED
    // (hidden from `--help`) only so `run` can refuse them naming `linux`,
    // instead of clap's bare "invalid value".
    #[arg(long, value_parser = platform_values())]
    pub platform: Option<String>,

    /// RMW backend, as `nros rmw list` names it. Defaults per mode: `zenoh`
    /// for project/component scaffolds (matches the tracked examples),
    /// `cyclonedds` for `--workspace` (needs no router — the quick-start
    /// default).
    // phase-569 W1 (RFC-0133 D2) — checked against the RMW index in `run`,
    // the list the build resolves `rmw = "…"` against, not a list here.
    #[arg(long, add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::rmws))]
    pub rmw: Option<String>,

    /// ROS edition (drives the `ros-<edition>` cargo feature). Defaults to the
    /// sourced ROS 2 (`$ROS_DISTRO`) when it is one of these, else humble.
    // RFC-0056; the `$ROS_DISTRO` default is issue 2260.
    #[arg(long = "ros-edition", value_parser = ["humble", "iron", "jazzy"])]
    pub ros_edition: Option<String>,

    /// Source language. Defaults per mode: `rust` for project/component
    /// scaffolds, `cpp` for `--workspace` (the quick-start language).
    #[arg(long, value_parser = ["rust", "c", "cpp"])]
    pub lang: Option<String>,

    /// The node the package holds: a talker (std_msgs/String on /chatter), a
    /// listener, an AddTwoInts `server` / `client`, or a Fibonacci
    /// `action-server` / `action-client` — the roles of the ROS demos, under
    /// the demos' own interfaces. Default: `talker`.
    #[arg(long, value_parser = template_values())]
    pub template: Option<String>,

    /// Retired: use `--template`.
    // RETIRED (phase-517 W12). Parsed, hidden, so it is refused naming its
    // replacement instead of with clap's bare "unexpected argument".
    #[arg(long = "use-case", hide = true)]
    pub use_case: Option<String>,

    /// Not taken from `ros2 pkg create`: refused, naming `--component`.
    // RFC-0117 D4 (phase-526 W3): a nano-ros library package is a component,
    // whose library is named by the package (crate name, exported symbol,
    // linkage all derived), so there is no second name to give. Parsed and
    // hidden so a ROS user's habit gets an answer, not clap's bare
    // "unexpected argument".
    #[arg(long = "library-name", hide = true, value_name = "NAME")]
    pub library_name: Option<String>,

    /// Not taken from `ros2 pkg create`: refused, naming `--lang`.
    // RFC-0117 D4: the build type is derived from the language and the board
    // (RFC-0087 D2), so the ROS flag would name a choice the user does not make.
    #[arg(long = "build-type", hide = true, value_name = "TYPE")]
    pub build_type: Option<String>,

    /// The node's ROS name (as `ros2 pkg create --node-name`). Default: the
    /// package name (`-` spelled `_`); for `--component`, the role's demo node
    /// name (`talker`, `add_two_ints_server`, …).
    #[arg(long = "node-name")]
    pub node_name: Option<String>,

    /// Extra `<depend>` packages for package.xml, after the template's own
    /// interface package (as `ros2 pkg create --dependencies`). Space- or
    /// comma-separated.
    #[arg(long, num_args = 1.., value_delimiter = ',')]
    pub dependencies: Vec<String>,

    /// package.xml `<license>` (as `ros2 pkg create --license`). Default:
    /// `Apache-2.0`.
    #[arg(long)]
    pub license: Option<String>,

    /// package.xml `<description>` (as `ros2 pkg create --description`).
    #[arg(long)]
    pub description: Option<String>,

    /// package.xml maintainer name (as `ros2 pkg create --maintainer-name`).
    /// Default: `git config user.name`.
    #[arg(long = "maintainer-name")]
    pub maintainer_name: Option<String>,

    /// package.xml maintainer email (as `ros2 pkg create --maintainer-email`).
    /// Default: `git config user.email`.
    #[arg(long = "maintainer-email")]
    pub maintainer_email: Option<String>,

    /// Directory to create the package in (as `ros2 pkg create
    /// --destination-directory`). Default: the current directory.
    #[arg(long = "destination-directory")]
    pub destination_directory: Option<PathBuf>,

    /// Scaffold a planned-mode component instead of a direct-mode binary project.
    ///
    /// A component is a reusable library node with an `nros::Component` and a
    /// folded `[component]` `nros.toml`. It is platform-agnostic (platform and
    /// RMW are chosen at deploy time), so `--platform` is not needed.
    // Phase 172 W.3.
    #[arg(long)]
    pub component: bool,

    /// Scaffold an `[image.<name>]` — a buildable image — into the bringup
    /// package's `system.toml` instead of a project.
    // RFC-0065 D6.
    #[arg(long)]
    pub image: Option<String>,

    /// Scaffold a `[host.<name>]` — a machine nodes run on — into the bringup
    /// package's `system.toml`.
    #[arg(long)]
    pub host: Option<String>,

    /// Deprecated: use `--image` or `--host`.
    ///
    /// `[deploy.*]` split into `[image.*]` (what is built) and `[host.*]`
    /// (where it runs). Still accepted, and dispatched by `--kind`: `self`
    /// scaffolds a host, anything else an image.
    // DEPRECATED by issue 0951.
    #[arg(long)]
    pub deploy: Option<String>,

    /// Scaffold a minimal multi-node workspace instead of a standalone project.
    ///
    /// The workspace holds node packages, a bringup and an entry: the
    /// canonical copy-out template with the RMW choice baked into every file
    /// that spells it. Defaults: `--lang cpp --rmw cyclonedds`.
    // phase-368 W8.
    #[arg(long)]
    pub workspace: bool,

    /// With `--workspace`: grow this single package into a workspace.
    ///
    /// Takes a package made by `nros new <name> --board <board>`. Its node
    /// moves to `<name>/src/<package>/` unchanged, and its `system.toml` moves
    /// to the bringup `<name>/src/<package>_bringup/`. `nros new node <name>`
    /// inside the workspace then adds a second node.
    // phase-525 W2 (RFC-0116 D6).
    #[arg(long, requires = "workspace", value_name = "PACKAGE")]
    pub from: Option<PathBuf>,

    // RFC-0119 D10.
    /// `runner` or `command`: scaffold a runner or command package.
    ///
    /// The package holds its `package.xml`, its descriptor and a stub on
    /// `nros-extension` (`--lang rust`, the default) or a CMake executable
    /// that speaks the protocol JSON itself (`--lang cpp`). Inside a workspace
    /// it lands in `src/<name>/`. Check it with `nros check <name>`.
    // `nros dev runner|command check <name>` are its aliases (issue 2294).
    // phase-527 W7. With `--deploy` this keeps its deprecated meaning (issue
    // 0951): `self` scaffolds a host, anything else an image.
    #[arg(long)]
    pub kind: Option<String>,

    /// Deprecated: accepted and ignored.
    ///
    /// The rustc triple comes from the board descriptor, so an image carries
    /// none.
    // DEPRECATED by issue 0951.
    #[arg(long)]
    pub target: Option<String>,

    /// The board the new workspace's bringup image runs on (`nros new <name>
    /// --board <board>`: the platform is the board's), or the board an
    /// `--image` is built for. With `--platform`
    /// instead, a project defaults to the platform's own board from the board
    /// catalog (`freertos` -> `mps2-an385-freertos`) and refuses, naming the
    /// candidates, when the platform has several (`threadx`).
    #[arg(long, add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::boards))]
    pub board: Option<String>,

    /// Copy one of the board's examples instead of scaffolding: `nros new
    /// <dir> --example <name> --board <board>`. `nros board show <board>`
    /// lists them.
    // phase-578 W5 (RFC-0135 D7).
    #[arg(long, requires = "board", value_name = "NAME")]
    pub example: Option<String>,

    /// Deploy mode: pick the bringup package whose `system.toml` to edit
    /// when the workspace exposes more than one.
    #[arg(long)]
    pub bringup: Option<String>,

    /// Inside a workspace: the bringup that runs the new node package.
    ///
    /// `nros new <node> --to <bringup>` adds the package under `src/`, a
    /// `[[component]]` row for it in the bringup's `system.toml` and an
    /// `<exec_depend>` in its `package.xml`. Without `--to` no bringup is
    /// touched.
    // phase-531 W4 (RFC-0121 D4).
    #[arg(long, value_name = "BRINGUP")]
    pub to: Option<String>,

    /// Deploy mode: also set the bringup `[system].default_launch` (bootstrap)
    #[arg(long)]
    pub from_launch: Option<String>,

    /// Fork an existing block of the same table (`[image.<name>]` with
    /// `--image`, `[host.<name>]` with `--host`).
    #[arg(long)]
    pub from_profile: Option<String>,

    /// Overwrite an existing directory / `[image.<name>]` or `[host.<name>]` table
    #[arg(long)]
    pub force: bool,
}

/// `--lang`, parsed ONCE, with each mode's own default (phase-469).
///
/// The three scaffold modes had three copies of this — two
/// `unwrap_or_else(|| "<default>".to_string())` and one that also re-validated
/// the value against a `match` on three literals. All three then handed a
/// String to a scaffolder that matched on it again and carried its own
/// "Unknown language" refusal.
///
/// The accepted SET is unchanged, and this is why: clap already restricts
/// `--lang` with `value_parser = ["rust", "c", "cpp"]`, so nothing outside that
/// set ever reaches here — the parse cannot widen what a user may type, and the
/// refusals it replaces were unreachable. [`nros_lang::Language::parse`] also
/// takes `c++`/`cxx`, which clap rejects first; if the flag's own list ever
/// grows to match, it grows THERE, in one place a reader can see.
pub(crate) fn language_arg(
    flag: Option<&str>,
    default: nros_lang::Language,
) -> Result<nros_lang::Language> {
    match flag {
        Some(s) => nros_lang::Language::parse(s).map_err(|e| eyre::eyre!("nros new --lang: {e}")),
        None => Ok(default),
    }
}

/// The `--template` values: the roles, in [`Role::ALL`] order.
fn template_values() -> clap::builder::PossibleValuesParser {
    clap::builder::PossibleValuesParser::new(Role::ALL.map(Role::name))
}

/// The two `ros2 pkg create` flags `nros new` does not take, refused with
/// what to write instead (RFC-0117 D4's "kept as our own" column).
fn refuse_ros_only_flags(args: &Args) -> Result<()> {
    if let Some(n) = &args.library_name {
        bail!(
            "nros new: `--library-name {n}` has no nano-ros counterpart. `ros2 pkg create` \
             adds a library target beside the node; a nano-ros library package is a \
             component, and its library takes the package's name. Write `nros new <name> \
             --component`."
        );
    }
    if let Some(t) = &args.build_type {
        bail!(
            "nros new: `--build-type {t}` is not a choice here: the build type follows from \
             the language and the board. Write `--lang rust|c|cpp` (and `--board <board>`)."
        );
    }
    Ok(())
}

/// phase-517 W12 — `--use-case` is REFUSED, naming `--template`. It accepted
/// `talker`/`listener`/`service`/`action` and wrote a talker for every one, so
/// mapping it silently would keep a word whose only behaviour was a TODO.
fn refuse_use_case(use_case: Option<&str>) -> Result<()> {
    let Some(u) = use_case else { return Ok(()) };
    let now = match u {
        "service" => "`--template server` (or `--template client`)".to_string(),
        "action" => "`--template action-server` (or `--template action-client`)".to_string(),
        other if Role::parse(other).is_some() => format!("`--template {other}`"),
        _ => "`--template <role>`".to_string(),
    };
    bail!(
        "nros new: `--use-case` is retired: write {now}. The roles are {}.",
        Role::ALL.map(Role::name).join(", ")
    );
}

/// The `--template` role, the node name and the package metadata a package or
/// component scaffold takes.
fn package_args(args: &Args) -> Result<(Role, Option<String>, PackageMeta)> {
    let role = match args.template.as_deref() {
        // clap has already restricted the value to `Role::ALL`.
        Some(t) => Role::parse(t).ok_or_else(|| eyre::eyre!("nros new: unknown --template {t}"))?,
        None => Role::Talker,
    };
    let dependencies = args
        .dependencies
        .iter()
        .flat_map(|d| d.split_whitespace())
        .map(str::to_string)
        .collect();
    Ok((
        role,
        args.node_name.clone(),
        PackageMeta {
            description: args.description.clone(),
            license: args.license.clone(),
            maintainer_name: args.maintainer_name.clone(),
            maintainer_email: args.maintainer_email.clone(),
            dependencies,
        },
    ))
}

/// The package flags, set: a mode that writes no package (`--workspace`,
/// `--image`, `nros new node`, …) refuses them rather than ignore them.
fn package_flags_given(args: &Args) -> Vec<&'static str> {
    let mut v = Vec::new();
    if args.template.is_some() {
        v.push("--template");
    }
    if args.node_name.is_some() {
        v.push("--node-name");
    }
    if !args.dependencies.is_empty() {
        v.push("--dependencies");
    }
    if args.license.is_some() {
        v.push("--license");
    }
    if args.description.is_some() {
        v.push("--description");
    }
    if args.maintainer_name.is_some() {
        v.push("--maintainer-name");
    }
    if args.maintainer_email.is_some() {
        v.push("--maintainer-email");
    }
    if args.destination_directory.is_some() {
        v.push("--destination-directory");
    }
    v
}

/// The `--platform` choices offered (and listed by `--help`).
pub(crate) const OFFERED_PLATFORMS: [&str; 6] = [
    "linux",
    "freertos",
    "nuttx",
    "threadx",
    "zephyr",
    "baremetal",
];

/// The rows of [`nros_entry_lower::RETIRED_BOARD_KEYS`] that retired a
/// `--platform` word: those whose replacement is itself an offered platform.
fn retired_platform_keys()
-> impl Iterator<Item = &'static (&'static str, &'static str, &'static str)> {
    nros_entry_lower::RETIRED_BOARD_KEYS
        .iter()
        .filter(|(_, now, _)| OFFERED_PLATFORMS.contains(now))
}

/// The `--platform` values: the offered set, plus the retired host aliases
/// (`nros_entry_lower::RETIRED_BOARD_KEYS`) HIDDEN, so they reach
/// [`refuse_retired_platform`] rather than a generic clap rejection.
fn platform_values() -> clap::builder::PossibleValuesParser {
    use clap::builder::PossibleValue;
    let offered = OFFERED_PLATFORMS.into_iter().map(PossibleValue::new);
    // Only a retired key whose replacement IS a `--platform` choice (the host
    // aliases -> `linux`); a retired BOARD key such as `qemu-mps2-an385`
    // (issue 2063) was never a platform word, so clap rejects it plainly.
    let retired = retired_platform_keys().map(|(old, _, _)| PossibleValue::new(*old).hide(true));
    clap::builder::PossibleValuesParser::new(offered.chain(retired))
}

/// phase-500 W5 — `--platform native|posix` is REFUSED, naming
/// `--platform linux`. W1 kept both as deprecated aliases of `linux` for one
/// cycle (released book pages typed them); the cycle is over, and an alias
/// that silently maps is how a reader learns a word the project retired.
fn refuse_retired_platform(platform: Option<&str>) -> Result<()> {
    let Some(p) = platform else { return Ok(()) };
    if let Some((_, now, why)) = retired_platform_keys().find(|(old, _, _)| *old == p) {
        bail!(
            "nros new: `--platform {p}` is not a platform choice: write `--platform {now}`. \
             {why}."
        );
    }
    Ok(())
}

/// `--rmw` in its canonical spelling, or a refusal naming the known RMWs.
///
/// The names come from the RMW index of the workspace the current directory
/// is in, else of the SDK root alone (RFC-0071 D14) — the same index the build
/// resolves `rmw = "…"` against, and the one `nros rmw list` prints.
fn checked_rmw(rmw: Option<String>) -> Result<Option<String>> {
    let Some(name) = rmw else {
        return Ok(None);
    };
    let cwd = std::env::current_dir().map_err(|e| eyre::eyre!("resolving cwd: {e}"))?;
    let index = crate::orchestration::rmw_index::for_dir(&cwd)?;
    match index.canonical(&name) {
        Some(canonical) => Ok(Some(canonical)),
        None => bail!(
            "no RMW named `{name}`; the known RMWs are: {}\n  \
             `nros rmw list` shows each one",
            index.known().join(", ")
        ),
    }
}

pub fn run(mut args: Args) -> Result<()> {
    args.rmw = checked_rmw(args.rmw.take())?;
    refuse_retired_platform(args.platform.as_deref())?;
    refuse_use_case(args.use_case.as_deref())?;
    refuse_ros_only_flags(&args)?;
    if let Some(example) = args.example.clone() {
        return new_from_example(&args, &example);
    }
    // Every mode returning before project/component mode writes no package,
    // so the package flags are refused there (phase-517 W12).
    let package_mode = !args.workspace
        && args.image.is_none()
        && args.host.is_none()
        && args.deploy.is_none()
        && !matches!(
            args.name.as_ref().and_then(|p| p.to_str()),
            Some("platform" | "board" | "node" | "entry" | "system")
        );
    if !package_mode {
        let given = package_flags_given(&args);
        if !given.is_empty() {
            bail!(
                "nros new: {} {} for a package (`nros new <name> --platform <p>`) or a \
                 `--component`; this mode writes no package",
                given.join(", "),
                if given.len() == 1 { "is" } else { "are" }
            );
        }
    }
    // phase-290 W4.b — package-scaffold modes: `nros new platform <name>` /
    // `nros new board <name> --for-platform <p>`.
    let keyword = args.name.as_ref().and_then(|p| p.to_str());
    if args.inherits.is_some() && keyword != Some("platform") {
        bail!("nros new: --inherits is for `nros new platform <name>`");
    }
    if keyword == Some("platform") || keyword == Some("board") {
        let pkg_name = args
            .system_name
            .as_ref()
            .and_then(|p| p.to_str())
            .ok_or_else(|| eyre::eyre!("`nros new {} <name>` requires a name", keyword.unwrap()))?
            .to_string();
        let into = args
            .into
            .clone()
            .map(Ok)
            .unwrap_or_else(std::env::current_dir)?;
        return if keyword == Some("platform") {
            crate::cmd::new_platform::scaffold_platform(&pkg_name, &into, args.inherits.as_deref())
        } else {
            let platform = args.for_platform.clone().ok_or_else(|| {
                eyre::eyre!("`nros new board <name>` requires --for-platform <platform>")
            })?;
            crate::cmd::new_platform::scaffold_board(&pkg_name, &platform, &into)
        };
    }

    // `nros new node <name>` — a NODE package. Board- and RMW-agnostic; see
    // `new_node`'s module docs for why `--platform linux` is not the way to
    // make one.
    if args
        .name
        .as_ref()
        .and_then(|p| p.to_str())
        .map(|s| s == "node")
        .unwrap_or(false)
    {
        let node_name = args
            .system_name
            .as_ref()
            .and_then(|p| p.to_str())
            .ok_or_else(|| eyre::eyre!("`nros new node <name>` requires a package name"))?
            .to_string();
        crate::cmd::new_entry::validate_entry_name(&node_name)?;

        let cwd = std::env::current_dir()?;
        let ws_root = args.workspace_root.clone().unwrap_or_else(|| cwd.clone());
        let into = args.into.clone().unwrap_or_else(|| ws_root.join("src"));
        // A bringup is optional here: a node package written before any system
        // exists is a legitimate order to work in, and refusing it would make
        // the scaffolds usable in exactly one sequence.
        let bringup_dir = match args.bringup.as_deref() {
            Some(b) => {
                let p = PathBuf::from(b);
                Some(if p.is_absolute() {
                    p
                } else if ws_root.join(b).join("system.toml").is_file() {
                    ws_root.join(b)
                } else {
                    ws_root.join("src").join(b)
                })
            }
            None => crate::cmd::new_entry::sole_bringup(&ws_root.join("src")).ok(),
        };

        let out = crate::cmd::new_node::scaffold_node(&crate::cmd::new_node::NodeScaffold {
            node_dir: into.join(&node_name),
            bringup_dir,
        })?;

        println!(
            "nros new node: scaffolded {} ({} file(s))",
            out.node_dir.display(),
            out.files.len()
        );
        if let Some(p) = &out.launched_in {
            println!("  added a <node> to {}", p.display());
        }
        match &out.declared_in {
            Some(p) => println!("  declared [[component]] in {}", p.display()),
            None => println!(
                "  no bringup found, so nothing declares it yet — add a \
                 [[component]] row, or pass --bringup <dir>"
            ),
        }
        return Ok(());
    }

    // `nros new entry <name> --platform zephyr` — a framework ENTRY package,
    // which is not a standalone project (see `new_entry`'s module docs for why
    // it is a separate noun rather than a `--platform` value on the form
    // above).
    if args
        .name
        .as_ref()
        .and_then(|p| p.to_str())
        .map(|s| s == "entry")
        .unwrap_or(false)
    {
        let entry_name = args
            .system_name
            .as_ref()
            .and_then(|p| p.to_str())
            .ok_or_else(|| eyre::eyre!("`nros new entry <name>` requires a package name"))?
            .to_string();
        crate::cmd::new_entry::validate_entry_name(&entry_name)?;

        let platform = args
            .platform
            .clone()
            .unwrap_or_else(|| "zephyr".to_string());
        if platform != "zephyr" {
            bail!(
                // See RFC-0065 D3.
                "`nros new entry` currently scaffolds Zephyr entries only \
                 (got --platform {platform}).\n  \
                 Every other platform builds through cargo or cmake, where the \
                 entry is GENERATED from the image and needs no package of its \
                 own."
            );
        }

        let cwd = std::env::current_dir()?;
        let ws_root = args.workspace_root.clone().unwrap_or_else(|| cwd.clone());
        let into = args.into.clone().unwrap_or_else(|| ws_root.join("src"));
        let bringup_dir = match args.bringup.as_deref() {
            Some(b) => {
                let p = PathBuf::from(b);
                if p.is_absolute() {
                    p
                } else if ws_root.join(b).join("system.toml").is_file() {
                    ws_root.join(b)
                } else {
                    // A bare package name is the natural spelling — `--bringup
                    // demo_bringup` rather than `--bringup src/demo_bringup`.
                    ws_root.join("src").join(b)
                }
            }
            None => crate::cmd::new_entry::sole_bringup(&ws_root.join("src"))?,
        };

        // Issue 1519 — `--board` is the image's `board`, so it is a NANO-ROS id
        // (`zephyr`), never the framework's (`native_sim/native/64`). The
        // scaffold still needs the framework's id for the one thing it writes
        // per board — Zephyr's own `boards/<west board>.conf` — so it resolves
        // the id through the catalog exactly as `nros build` does, which also
        // refuses a framework string here instead of writing it into the
        // user's `system.toml`. With no nano-ros checkout to read, the
        // authored id is all there is, which is what `west_build_board` falls
        // back to as well.
        let board = args.board.clone().unwrap_or_else(|| "zephyr".to_string());
        let west_board = match crate::orchestration::nano_ros_root::resolve(None, &ws_root) {
            Some(root) => {
                let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
                    .map_err(|e| eyre::eyre!("board catalog under {}: {e}", root.display()))?;
                let image = crate::orchestration::image::ImageBlock {
                    board: Some(board.clone()),
                    ..Default::default()
                };
                crate::orchestration::image::resolve_image_board(&catalog, &entry_name, &image)
                    .map_err(|e| eyre::eyre!("{e}"))?
                    .west_build_board(&board)
            }
            None => board.clone(),
        };
        let out = crate::cmd::new_entry::scaffold_entry(&crate::cmd::new_entry::EntryScaffold {
            entry_dir: into.join(&entry_name),
            bringup_dir: bringup_dir.clone(),
            workspace_root: ws_root,
            board,
            west_board,
            rmw: args.rmw.clone().unwrap_or_else(|| "zenoh".to_string()),
        })?;

        println!(
            "nros new entry: scaffolded {} ({} file(s))",
            out.entry_dir.display(),
            out.files.len()
        );
        let bringup_name = bringup_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<bringup>");
        println!(
            "  declared [image.{}] in {}/system.toml",
            out.image_id,
            bringup_dir.display()
        );
        println!("\nNext:");
        println!("  nros configure");
        println!(
            "  nros build {bringup_name}:{} --zephyr-workspace <dir>",
            out.image_id
        );
        return Ok(());
    }

    // Phase 212.F — system / bringup mode: `nros new system <name>_bringup
    // --components <list>`. The literal `system` keyword as the first
    // positional dispatches here.
    if args
        .name
        .as_ref()
        .and_then(|p| p.to_str())
        .map(|s| s == "system")
        .unwrap_or(false)
    {
        let bringup_path = args.system_name.clone().ok_or_else(|| {
            eyre::eyre!("`nros new system <name>_bringup` requires a bringup pkg name")
        })?;
        // Phase 212.F: validate the user-supplied name early so
        // `foo/bar`, `..`, absolute paths surface a clean diagnostic
        // before we touch the filesystem.
        crate::cmd::new_system::validate_bringup_name(&bringup_path)?;
        // Merge --components <a,b,c> with repeatable --component-name <x>.
        let mut components: Vec<String> = args.components.clone();
        components.extend(args.component_name.clone());
        if components.is_empty() {
            bail!(
                "`nros new system <bringup>` requires --components <pkg1,pkg2,...> \
                 (at least one component); --component-name <x> may be repeated as an alternative"
            );
        }
        let cwd = std::env::current_dir()?;
        // --into <dir> overrides cwd as the parent directory for the bringup.
        let into = args.into.clone().unwrap_or_else(|| cwd.clone());
        let bringup_dir = if bringup_path.is_absolute() {
            bringup_path
        } else {
            into.join(&bringup_path)
        };
        let pkg_name = bringup_dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| eyre::eyre!("invalid bringup package name"))?
            .to_string();
        let workspace_root = args
            .workspace_root
            .clone()
            .or_else(|| bringup_dir.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| cwd.clone());
        let out = scaffold_bringup(&BringupScaffold {
            bringup_dir: bringup_dir.clone(),
            pkg_name: pkg_name.clone(),
            components: components.clone(),
            workspace_root,
            emit_config: !args.no_config,
            emit_readme: !args.no_readme,
            force: args.force,
        })?;
        eprintln!(
            "nros new system: scaffolded bringup pkg {pkg_name} at {} ({} component(s))",
            out.bringup_dir.display(),
            components.len()
        );
        if let Some(ws) = out.workspace_cargo_toml.as_ref() {
            eprintln!(
                "nros new system: updated [workspace] exclude in {}",
                ws.display()
            );
        }
        let _ = out; // silence unused warning under future changes
        return Ok(());
    }

    // phase-527 W7 — `nros new <name> --kind runner|command`.
    if let Some(kind) = extension_kind(&args) {
        return crate::cmd::new_extension::scaffold(&args, kind);
    }

    // Issue 0951 — `[deploy.*]` split into `[image.*]` (what is BUILT) and
    // `[host.*]` (WHERE it runs), so the scaffolder asks which one.
    //
    // `--deploy` still works, dispatched by the `--kind` it already took:
    // `self` was always a machine and everything else a board build. That is
    // the same meaning the old flag had, routed to the table that now holds it,
    // rather than a rename that would quietly write the wrong one.
    let scaffold = match (&args.image, &args.host, &args.deploy) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) | (_, Some(_), Some(_)) => {
            eyre::bail!("--image, --host and --deploy are alternatives; pass one")
        }
        (Some(name), None, None) => Some((name.clone(), ScaffoldTable::Image)),
        (None, Some(name), None) => Some((name.clone(), ScaffoldTable::Host)),
        (None, None, Some(name)) => {
            let table = if args.kind.as_deref().unwrap_or("self") == "self" {
                ScaffoldTable::Host
            } else {
                ScaffoldTable::Image
            };
            let replacement = match table {
                ScaffoldTable::Host => "--host",
                ScaffoldTable::Image => "--image",
            };
            eprintln!(
                // See issue 0951.
                "nros new: --deploy is deprecated — `[deploy.*]` split \
                 into `[image.*]` (what is BUILT) and `[host.*]` (WHERE it runs). \
                 With --kind {}, this scaffolds {} block; use `{replacement}` \
                 directly.",
                args.kind.as_deref().unwrap_or("self"),
                match table {
                    ScaffoldTable::Image => "an [image.*]",
                    ScaffoldTable::Host => "a [host.*]",
                },
            );
            Some((name.clone(), table))
        }
        (None, None, None) => None,
    };
    if let Some((name, table)) = scaffold {
        return scaffold_deploy(&DeployScaffold {
            name,
            table,
            target: args.target,
            board: args.board,
            from_launch: args.from_launch,
            from_profile: args.from_profile,
            workspace_root: std::env::current_dir()?,
            bringup: args.bringup,
            force: args.force,
        });
    }

    let name = args
        .name
        .as_ref()
        .ok_or_else(|| eyre::eyre!("`nros new <name>` requires a project name"))?
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| eyre::eyre!("invalid project name"))?
        .to_string();

    // phase-525 W2 (RFC-0116 D6) — `nros new <ws> --workspace --from <pkg>`:
    // the single package grows into a workspace, carried over unchanged.
    if let Some(from) = &args.from {
        let given: Vec<&str> = [
            args.lang.as_ref().map(|_| "--lang"),
            args.rmw.as_ref().map(|_| "--rmw"),
            args.platform.as_ref().map(|_| "--platform"),
            args.board.as_ref().map(|_| "--board"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !given.is_empty() {
            bail!(
                "nros new --workspace --from: {} cannot be given; the package carries its own \
                 language, RMW and board in its system.toml",
                given.join(", ")
            );
        }
        let ws = PathBuf::from(&name);
        let bringup = cargo_nano_ros::single_package::grow_workspace(&ws, from, args.force)?;
        println!(
            "✓ Grew {} into the workspace {}: the node is src/{}, and its system.toml is \
             the bringup {}",
            from.display(),
            ws.display(),
            from.canonicalize()?
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            bringup.display()
        );
        println!();
        println!("Next steps:");
        println!("  cd {}", ws.display());
        println!(
            "  nros new node <second_node>   # a second node, declared in the bringup's system.toml"
        );
        println!("  nros configure");
        println!("  nros build");
        return Ok(());
    }

    // phase-368 W8 — workspace mode: `nros new <name> --workspace`.
    if args.workspace {
        let lang = language_arg(args.lang.as_deref(), nros_lang::Language::Cpp)?;
        let rmw = args.rmw.clone().unwrap_or_else(|| "cyclonedds".to_string());
        if args.platform.as_deref().unwrap_or("linux") != "linux" {
            bail!(
                "`nros new --workspace` scaffolds the host workspace shape; \
                 add embedded deploys afterwards with `nros new --deploy <name> \
                 --board <board>` (see the book's Growing Your Project section)."
            );
        }
        // RFC-0071 D14 — no workspace exists yet, so `--rmw` is checked
        // against the SDK root's backends alone.
        let cwd = std::env::current_dir().map_err(|e| eyre::eyre!("resolving cwd: {e}"))?;
        let rmws = crate::orchestration::rmw_index::for_sdk_root(&cwd)?;
        return cargo_nano_ros::workspace_scaffold::scaffold_workspace(
            &cargo_nano_ros::workspace_scaffold::WorkspaceScaffold {
                dir: PathBuf::from(&name),
                lang,
                rmw,
                force: args.force,
            },
            &rmws,
        );
    }

    // Component mode (Phase 172 W.3): a reusable planned-mode library node.
    // Platform-agnostic. Phase 172 W.3 landed Rust; Phase 219.M landed C++;
    // Phase 223 adds the C Node pkg scaffold using the same declarative
    // §212.L.9 shape.
    if args.component {
        // phase-469 — the validation that stood here (`match lang.as_str() {
        // "rust" | "cpp" | "c" => {} other => bail!(…) }`) was a third copy of
        // "which languages exist", behind clap's own `value_parser`, in front
        // of an identical refusal inside `scaffold_component`. Parsing once
        // leaves one answer and no copies.
        let lang = language_arg(args.lang.as_deref(), nros_lang::Language::Rust)?;
        let (template, node_name, meta) = package_args(&args)?;
        let dir = package_dir(&args, &name);
        return scaffold_component_at(
            &dir,
            &ComponentScaffoldConfig {
                name,
                template,
                node_name,
                meta,
                lang,
                force: args.force,
                workspace_member: false,
            },
        );
    }

    // phase-531 W4 (RFC-0121 D4) — inside a workspace, `nros new <node>`
    // adds a node package under `src/` (and, with `--to`, its component row);
    // outside one it writes a workspace. There is no single-package shape.
    let (template, node_name, meta) = package_args(&args)?;
    let cwd = std::env::current_dir()?;
    let lang_given = args.lang.as_deref();
    if args.destination_directory.is_none()
        && let Some(ws) = new_workspace::enclosing_workspace(&cwd)
    {
        let given: Vec<&str> = [
            args.board.as_ref().map(|_| "--board"),
            args.platform.as_ref().map(|_| "--platform"),
            args.rmw.as_ref().map(|_| "--rmw"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !given.is_empty() {
            bail!(
                "nros new: {} cannot be given inside the workspace {}: a node package names no \
                 board or RMW. `nros new {name}` adds the package; a board is an \
                 image in a bringup (`nros new --image <id> --board <board>`). To start a \
                 separate workspace, run this outside {}.",
                given.join(", "),
                ws.display(),
                ws.display()
            );
        }
        let lang = language_arg(lang_given, nros_lang::Language::Rust)?;
        let node = new_workspace::NodePackage {
            name: &name,
            template,
            node_name: node_name.as_deref(),
            meta,
            lang,
            force: args.force,
        };
        let edited = new_workspace::scaffold_into_workspace(&ws, &node, args.to.as_deref())?;
        println!(
            "nros new: added the node package src/{name}/ ({}, {}) to {}",
            template.name(),
            lang.as_str(),
            ws.display()
        );
        match edited {
            Some(b) => {
                println!(
                    "  declared it in {}: a [[component]] row and an <exec_depend>",
                    b.display()
                );
                if b.join("launch").is_dir() {
                    println!(
                        "  {} has its own launch/: add a <node pkg=\"{name}\" .../> there for \
                         it to run",
                        b.display()
                    );
                }
            }
            None => {
                println!("  no bringup runs it yet: `--to <bringup>` adds its [[component]] row")
            }
        }
        return Ok(());
    }
    if let Some(to) = &args.to {
        bail!(
            "nros new: `--to {to}` adds a node to a bringup of an existing workspace, and {} is \
             in none (no `src/` holding packages, no `nros.toml` above it)",
            cwd.display()
        );
    }

    // Outside a workspace: `nros new <ws> --board <b>` writes one.
    //
    // phase-525 W2 (RFC-0116 D6) — `--board` alone is the front door: the
    // platform is the board's, read from the board catalog, so a reader names
    // the thing they hold and never a platform word. `--platform` still works,
    // with the platform's own default board (phase-517 W2: resolved through
    // the board catalog, the join every road that builds it reads).
    let lang = language_arg(lang_given, nros_lang::Language::Rust)?;
    let (root, catalog) = load_root_catalog()?;
    let (platform, board) = match (&args.platform, &args.board) {
        (None, Some(word)) => board_platform(&catalog, word)?,
        (Some(p), b) => (p.clone(), project_board(&catalog, p, b.as_deref())?),
        (None, None) => bail!(
            "`nros new <workspace>` requires `--board <board>` (`nros board list` names them), \
             or `--platform <p>`"
        ),
    };
    let image = crate::orchestration::image::ImageBlock {
        board: Some(board.clone()),
        ..Default::default()
    };
    let descriptor = crate::orchestration::image::resolve_image_board(&catalog, &board, &image)
        .map_err(|e| eyre::eyre!("nros new: {e}"))?;
    refuse_node_on_board(lang, descriptor.canonical_name(), Some(descriptor))?;
    // The board's host-side serial port, when it states one: the first
    // image reaches the router over it, as a real board's first program does.
    let locator = crate::cmd::build::descriptor_board_net(descriptor, &board, Some(&root))?
        .host_serial
        .map(|s| format!("serial/{s}"));
    let ws_dir = package_dir(&args, &name);
    let node_pkg = new_workspace::node_package_name(&name);
    let rmw = args.rmw.clone().unwrap_or_else(|| "zenoh".to_string());
    let (edition, edition_from) = scaffold_edition(
        args.ros_edition.as_deref(),
        std::env::var("ROS_DISTRO").ok().as_deref(),
    );
    // Issue 2400 W4: a template whose measured floor is above the board's
    // default main stack states its own, derived from the row.
    let main_stack = new_workspace::template_main_stack(
        &root,
        &new_workspace::stack_floor_template_key(template, lang, &rmw, &board),
        descriptor.zephyr_board().is_some(),
        lang == nros_lang::Language::Rust,
        &rmw,
        &board,
    );
    let bringup = new_workspace::scaffold_project(&new_workspace::WorkspaceProject {
        dir: ws_dir.clone(),
        node: new_workspace::NodePackage {
            name: &node_pkg,
            template,
            node_name: node_name.as_deref(),
            meta,
            lang,
            force: args.force,
        },
        board: &board,
        image_id: &platform,
        rmw: &rmw,
        ros_edition: &edition,
        locator,
        main_stack,
    })?;
    let bringup_name = bringup
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    println!("✓ Created the workspace {}", ws_dir.display());
    println!(
        "  src/{node_pkg}/   the node: a {} {} (library)",
        lang.as_str(),
        template.name()
    );
    println!("  src/{bringup_name}/   what it runs on: `{board}`, image `{platform}`, {rmw}");
    println!("  ROS 2 edition: {edition} ({edition_from})");
    println!();
    println!("Next steps:");
    for line in workspace_next_steps(&ws_dir, &node_pkg, &board, descriptor) {
        println!("  {line}");
    }
    Ok(())
}

/// The next steps `nros new <ws> --board <b>` prints (issue 2282): `cd` into
/// the workspace, then the verb that starts the image on THIS board, from its
/// descriptor (`run_plan::start_verb`, the resolver's own choice). A board
/// with no target `nros` can start an image on gets the build and a line
/// that says so, never a `nros run` that refuses.
fn workspace_next_steps(
    ws_dir: &std::path::Path,
    node_pkg: &str,
    board: &str,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> Vec<String> {
    use nros_extension::plan::Verb;
    let mut v = vec![format!("cd {}", ws_dir.display())];
    match crate::cmd::run_plan::start_verb(descriptor) {
        Some(Verb::Flash) => v.push(format!("nros flash {node_pkg}")),
        Some(_) => v.push(format!("nros run {node_pkg}")),
        None => {
            v.push("nros build".to_string());
            v.push(format!(
                "# `{board}` states no target `nros` can start the image on (no runnable \
                 [board.run], no [board.flash]); run it the way its chapter shows"
            ));
        }
    }
    v
}

/// Issue 2260 — the edition a new workspace states, and why: `--ros-edition`,
/// else the sourced ROS 2 (`$ROS_DISTRO`) when nano-ros generates for it, else
/// the default. A humble image and a jazzy peer exchange nothing with no error,
/// so the scaffold follows the ROS 2 the user has rather than a constant.
fn scaffold_edition(cli: Option<&str>, ros_distro: Option<&str>) -> (String, &'static str) {
    if let Some(e) = cli {
        return (e.to_string(), "--ros-edition");
    }
    if let Some(e) = ros_distro
        .map(str::trim)
        .and_then(rosidl_codegen::RosEdition::parse)
    {
        return (e.as_str().to_string(), "the sourced ROS 2, $ROS_DISTRO");
    }
    (
        rosidl_codegen::DEFAULT_ROS_EDITION.to_string(),
        "the default; source a ROS 2 setup.bash or pass --ros-edition to pick another",
    )
}

/// The nano-ros tree `nros` builds against, and its board catalog.
/// `nros new <dir> --example <name> --board <board>` (phase-578 W5): copy
/// the example as it is. Every scaffold flag is refused, because none of them
/// would change what is copied.
fn new_from_example(args: &Args, example: &str) -> Result<()> {
    let mut given = package_flags_given(args);
    for (set, flag) in [
        (args.platform.is_some(), "--platform"),
        (args.lang.is_some(), "--lang"),
        (args.rmw.is_some(), "--rmw"),
        (args.ros_edition.is_some(), "--ros-edition"),
        (args.component, "--component"),
        (args.workspace, "--workspace"),
        (args.image.is_some(), "--image"),
        (args.host.is_some(), "--host"),
        (args.deploy.is_some(), "--deploy"),
    ] {
        if set {
            given.push(flag);
        }
    }
    if !given.is_empty() {
        bail!(
            "nros new --example: {} {} not taken with --example; the example is copied as it is",
            given.join(", "),
            if given.len() == 1 { "is" } else { "are" }
        );
    }
    let name = args
        .name
        .as_ref()
        .and_then(|p| p.to_str())
        .ok_or_else(|| eyre::eyre!("`nros new <dir> --example <name>` requires a directory"))?;
    if matches!(name, "platform" | "board" | "node" | "entry" | "system") {
        bail!("nros new --example: `{name}` is a mode keyword; name the directory to create");
    }
    let board = args.board.as_deref().expect("clap requires --board");
    let (root, catalog) = load_root_catalog()?;
    let dest = package_dir(args, name);
    let found = crate::cmd::board_examples::copy_example(
        &root, &catalog, board, example, &dest, args.force,
    )?;
    println!(
        "nros new: copied example `{}` for board `{board}` to {}",
        found.name,
        dest.display()
    );
    println!("  next: cd {} && nros build", dest.display());
    Ok(())
}

pub(crate) fn load_root_catalog() -> Result<(
    PathBuf,
    crate::orchestration::board_descriptor::BoardCatalog,
)> {
    let cwd = std::env::current_dir()?;
    let root = crate::orchestration::nano_ros_root::resolve(None, &cwd)
        .ok_or_else(|| eyre::eyre!("{}", crate::orchestration::nano_ros_root::not_found_help()))?;
    let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
        .map_err(|e| eyre::eyre!("board catalog under {}: {e}", root.display()))?;
    Ok((root, catalog))
}

/// `--board <word>` alone (phase-525 W2): the `--platform` word the board's
/// descriptor builds on, and the board as written. A board whose platform
/// `nros new` does not offer is refused naming it.
pub(crate) fn board_platform(
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    word: &str,
) -> Result<(String, String)> {
    let image = crate::orchestration::image::ImageBlock {
        board: Some(word.to_string()),
        ..Default::default()
    };
    let d = crate::orchestration::image::resolve_image_board(catalog, word, &image)
        .map_err(|e| eyre::eyre!("nros new: {e}"))?;
    let platform = d.platform.cmake_deploy().unwrap_or(d.platform.kebab());
    if !OFFERED_PLATFORMS.contains(&platform) {
        bail!(
            "nros new: `--board {word}` is a `{platform}` board, and `nros new` scaffolds no \
             package for that platform"
        );
    }
    Ok((platform.to_string(), word.to_string()))
}

/// The runner or command package `--kind` asks for (phase-527 W7), or `None`
/// for every other invocation. `--deploy` keeps `--kind`'s deprecated meaning,
/// and a `--kind` value that names neither kind is ignored, as it was.
#[must_use]
pub fn extension_kind(args: &Args) -> Option<crate::cmd::new_extension::ExtKind> {
    if args.deploy.is_some() {
        return None;
    }
    crate::cmd::new_extension::ExtKind::parse(args.kind.as_deref()?)
}

/// Where a package or component is created: `<--destination-directory>/<name>`,
/// else `<name>` under the current directory.
pub(crate) fn package_dir(args: &Args, name: &str) -> PathBuf {
    args.destination_directory
        .as_ref()
        .map_or_else(|| PathBuf::from(name), |d| d.join(name))
}

/// Issue 2376 — a C or C++ node needs a C/C++ entry, and the entry pipeline
/// has none for a board whose key has no family in
/// `nros_entry_lower::BOARD_KEYS`. The scaffold used to accept the pairing and
/// the first `nros build` failed at configure (`codegen entry-pack: unknown
/// board key`), which is how every C and C++ tab of the Tutorial broke. Ask
/// the SAME table the build asks, and name the boards on that chip the
/// pipeline does take.
///
/// Bare-metal mps2-an385 was the board this refused until phase-553 W4 gave
/// it a family (RFC-0130: a C/C++ package builds on the CMake road there
/// too). No in-tree board is refused now; the guard stays for a board from an
/// out-of-tree catalog that the entry table does not know.
pub(crate) fn refuse_c_family_without_entry(lang: nros_lang::Language, board: &str) -> Result<()> {
    if matches!(lang, nros_lang::Language::Rust)
        || crate::orchestration::board_key::board_family(board).is_ok()
    {
        return Ok(());
    }
    let stem = board.rsplit_once('-').map_or(board, |(s, _)| s);
    let siblings: Vec<&str> = nros_entry_lower::known_board_keys()
        .filter(|k| *k != board && k.starts_with(stem) && k.len() > stem.len())
        .collect();
    let hint = if siblings.is_empty() {
        "`nros board list` names the boards that have one.".to_string()
    } else {
        format!(
            "Boards on the same chip that have one: {}.",
            siblings.join(", ")
        )
    };
    bail!(
        "nros new: `--lang {}` on `{board}`: a C or C++ node needs a C/C++ entry, and this \
         board has none. {hint}",
        lang.as_str()
    )
}

/// Issue 3040 — the ONE question every scaffold path asks before a node meets a
/// board: does an entry exist for this node's language on this board? Both
/// directions: a C/C++ node needs a C/C++ entry (issue 2376,
/// [`refuse_c_family_without_entry`], read from the key), a Rust node needs
/// `nros::main!` to know the board ([`refuse_rust_without_entry`], read from
/// the descriptor). Called by `nros new <ws> --board`, `nros new <node> --to`
/// and `nros new --image <id> --board`. `board` is `None` when the catalog
/// cannot resolve the key: the Rust half is then left to the build, which
/// names the board.
pub(crate) fn refuse_node_on_board(
    lang: nros_lang::Language,
    key: &str,
    board: Option<&crate::orchestration::board_descriptor::BoardDescriptor>,
) -> Result<()> {
    refuse_c_family_without_entry(lang, key)?;
    match board {
        Some(b) => refuse_rust_without_entry(lang, b),
        None => Ok(()),
    }
}

/// Does `nros::main!` have an entry for this board? The macro answers in this
/// order (`nros-macros` `main_macro.rs`): the descriptor's `[board.entry] type`,
/// which `nros build` hands it as `NROS_BOARD_TYPE`, then the compiled-in
/// table `nros_orchestration_ir::board_path_for`. Ask the same two things.
pub(crate) fn has_rust_entry(
    board: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> bool {
    board
        .entry
        .as_ref()
        .and_then(|e| e.board_type.as_deref())
        .is_some_and(|t| !t.trim().is_empty())
        || board
            .names
            .iter()
            .any(|n| nros_orchestration_ir::board_path_for(n).is_some())
}

/// Issue 3040 — the mirror of [`refuse_c_family_without_entry`]: a Rust node
/// needs `nros::main!` to know the board. `mps3-an536-freertos` and
/// `s32z270-freertos` have only a C/C++ road, yet `nros new --board <b>`
/// (Rust by default) wrote a workspace whose first build failed with
/// `nros::main!: unknown board`. Refused before anything is written, naming
/// the language that does build there.
pub(crate) fn refuse_rust_without_entry(
    lang: nros_lang::Language,
    board: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> Result<()> {
    if !matches!(lang, nros_lang::Language::Rust) || has_rust_entry(board) {
        return Ok(());
    }
    let key = board.canonical_name();
    let c_family = crate::orchestration::board_key::board_family(key).is_ok();
    let hint = if c_family {
        "Write the node in C++ (`--lang cpp`) or C (`--lang c`), which this board builds."
    } else {
        "`nros board list` names the boards a Rust node builds on."
    };
    bail!(
        "nros new: `--lang rust` on `{key}`: a Rust node needs `nros::main!` to know the \
         board, and it has no Rust entry for `{key}`. {hint}"
    )
}

/// The `board` a C/C++ project scaffold for `--platform <platform>` writes
/// (phase-517 W2): `--board` when given — resolved the way `nros build`
/// resolves an image board, and required to be a board OF that platform —
/// else the platform's default board's
/// [`canonical_name`](crate::orchestration::board_descriptor::BoardDescriptor::canonical_name).
pub(crate) fn project_board(
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    platform: &str,
    given: Option<&str>,
) -> Result<String> {
    let Some(word) = given else {
        let d = catalog
            .default_board_for_platform(platform)
            .map_err(|e| eyre::eyre!("nros new --platform {platform}: {e}"))?;
        return Ok(d.canonical_name().to_string());
    };
    let image = crate::orchestration::image::ImageBlock {
        board: Some(word.to_string()),
        ..Default::default()
    };
    let d = crate::orchestration::image::resolve_image_board(catalog, platform, &image)
        .map_err(|e| eyre::eyre!("nros new: {e}"))?;
    if d.platform.cmake_deploy() != Some(platform) {
        bail!(
            "nros new: `--board {word}` is a `{}` board, not a `--platform {platform}` one",
            d.platform.cmake_deploy().unwrap_or(d.platform.kebab())
        );
    }
    Ok(word.to_string())
}

#[cfg(test)]
mod single_package_tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    fn catalog() -> crate::orchestration::board_descriptor::BoardCatalog {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        crate::orchestration::board_descriptor::BoardCatalog::load(&root).expect("catalog")
    }

    /// phase-525 W2 — `--board` alone names the platform.
    #[test]
    fn a_board_names_its_platform() {
        let cat = catalog();
        for (board, platform) in [
            ("linux", "linux"),
            ("mps2-an385-baremetal", "baremetal"),
            ("mps2-an385-freertos", "freertos"),
            ("zephyr", "zephyr"),
        ] {
            assert_eq!(
                board_platform(&cat, board).unwrap(),
                (platform.to_string(), board.to_string()),
                "{board}"
            );
        }
        assert!(board_platform(&cat, "no-such-board").is_err());
    }

    /// Issue 2282 -- the next steps start the image the way the board says:
    /// `nros run` only where the resolver would run it, `nros flash` for a
    /// board it flashes (the Pico W, hardware-only since RFC-0115 Amendment 1),
    /// and the build plus a note where the board names neither.
    #[test]
    fn the_next_steps_start_the_image_the_way_the_board_says() {
        use nros_extension::plan::Verb;
        let cat = catalog();
        let ws = std::path::Path::new("my_ws");
        for d in cat.descriptors() {
            let board = d.canonical_name();
            let lines = workspace_next_steps(ws, "my_node", board, d);
            assert_eq!(lines[0], "cd my_ws", "{board}");
            let want = match crate::cmd::run_plan::start_verb(d) {
                Some(Verb::Run) => "nros run my_node",
                Some(Verb::Flash) => "nros flash my_node",
                _ => "nros build",
            };
            assert_eq!(lines[1], want, "{board}: {lines:?}");
        }
        let line = |b: &str| {
            let d = cat
                .descriptors()
                .iter()
                .find(|d| d.canonical_name() == b)
                .unwrap_or_else(|| panic!("{b}"));
            workspace_next_steps(ws, "my_node", b, d)[1].clone()
        };
        assert_eq!(line("nucleo-f767zi-zephyr"), "nros run my_node");
        assert_eq!(line("rpi-pico-w-zephyr"), "nros flash my_node");
        assert_eq!(line("linux"), "nros run my_node");
    }

    /// phase-531 W4 (RFC-0121 D4) — `nros new <ws> --board <b> --template
    /// talker` writes a workspace: a library node package named for the
    /// workspace and its bringup, whose image names the board (and, for a
    /// board that states `[board.net] host_serial`, its serial locator).
    #[test]
    fn the_front_door_writes_a_workspace() {
        for (board, id, locator) in [
            ("linux", "linux", None),
            (
                "mps2-an385-baremetal",
                "baremetal",
                Some("serial/UART_0#baudrate=115200"),
            ),
        ] {
            let t = tempfile::tempdir().unwrap();
            let dest = t.path().to_str().unwrap();
            let cli = Cli::try_parse_from([
                "nros-new",
                "sensor_ws",
                "--board",
                board,
                "--template",
                "talker",
                "--destination-directory",
                dest,
            ])
            .unwrap();
            run(cli.args).unwrap_or_else(|e| panic!("{board}: {e}"));
            let ws = t.path().join("sensor_ws");
            assert!(ws.join("src/sensor_node/src/lib.rs").is_file(), "{board}");
            let bringup = ws.join("src/sensor_node_bringup");
            assert!(!bringup.join("launch").exists(), "{board}: wrote launch/");
            let system: toml::Table =
                toml::from_str(&std::fs::read_to_string(bringup.join("system.toml")).unwrap())
                    .unwrap();
            let images = system["image"].as_table().unwrap();
            assert_eq!(images.len(), 1, "{board}: {images:?}");
            assert_eq!(images[id]["board"].as_str(), Some(board));
            assert_eq!(images[id].get("locator").and_then(|l| l.as_str()), locator);
            for absent in ["Cargo.toml", "CMakeLists.txt", "system.toml"] {
                assert!(
                    !ws.join(absent).exists(),
                    "{board}: wrote {absent} at the root"
                );
            }
        }
    }

    /// `--from` only makes sense with `--workspace`.
    #[test]
    fn from_requires_workspace() {
        assert!(Cli::try_parse_from(["nros-new", "ws", "--from", "pkg"]).is_err());
        assert!(Cli::try_parse_from(["nros-new", "ws", "--workspace", "--from", "pkg"]).is_ok());
    }
}

#[cfg(test)]
mod retired_platform_tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    /// phase-500 W5 — `nros new --platform native|posix` PARSES (so the
    /// refusal can name the replacement) and then REFUSES, naming
    /// `--platform linux`, before any file is written. It once mapped both to
    /// `linux` with a deprecation notice (W1).
    #[test]
    fn a_retired_host_platform_is_refused_naming_linux() {
        for p in ["native", "posix"] {
            let cli = Cli::try_parse_from(["nros-new", "x", "--platform", p, "--lang", "rust"])
                .unwrap_or_else(|e| panic!("`--platform {p}` must reach the refusal: {e}"));
            let err = run(cli.args).expect_err("must refuse").to_string();
            assert!(
                err.contains(&format!("`--platform {p}`"))
                    && err.contains("write `--platform linux`"),
                "{p}: {err}"
            );
        }
        // The offered set does not advertise them.
        let help = Cli::command().render_long_help().to_string();
        let values = help
            .lines()
            .find(|l| l.contains("possible values: linux"))
            .unwrap_or_else(|| panic!("no --platform value list in help:\n{help}"));
        assert!(
            !values.contains("native") && !values.contains("posix"),
            "{values}"
        );
    }
}

#[cfg(test)]
mod project_board_tests {
    use super::*;
    use crate::orchestration::board_descriptor::BoardCatalog;
    use clap::CommandFactory;
    use std::path::Path;

    /// Issue 2260 — the flag wins, then a supported `$ROS_DISTRO`, then the
    /// default; an unsupported distro (rolling) falls through to the default.
    #[test]
    fn scaffold_edition_follows_flag_then_sourced_distro_then_default() {
        assert_eq!(scaffold_edition(Some("iron"), Some("jazzy")).0, "iron");
        assert_eq!(scaffold_edition(None, Some("jazzy")).0, "jazzy");
        assert_eq!(scaffold_edition(None, Some(" humble\n")).0, "humble");
        assert_eq!(
            scaffold_edition(None, Some("rolling")).0,
            rosidl_codegen::DEFAULT_ROS_EDITION
        );
        assert_eq!(
            scaffold_edition(None, None).0,
            rosidl_codegen::DEFAULT_ROS_EDITION
        );
    }

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// Every `--platform` value `nros new` OFFERS (hidden retired aliases
    /// excluded), read from the parser itself so a new platform is covered
    /// with no edit here.
    fn offered_platforms() -> Vec<String> {
        let cmd = Cli::command();
        let arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "platform")
            .expect("--platform");
        arg.get_possible_values()
            .into_iter()
            .filter(|v| !v.is_hide_set())
            .map(|v| v.get_name().to_string())
            .collect()
    }

    fn index_board_keys(root: &Path) -> std::collections::BTreeSet<String> {
        let text = std::fs::read_to_string(root.join("nros-sdk-index.toml")).expect("index");
        let doc: toml::Table = toml::from_str(&text).expect("parse index");
        doc["board"]
            .as_table()
            .expect("[board.*]")
            .keys()
            .cloned()
            .collect()
    }

    /// The board word resolves on every road that builds a C/C++ leaf:
    /// `nros build` (the image road), the cmake road (`nros ws leaf-system`,
    /// read by `find_package(nano_ros)` and the Zephyr module alike), and
    /// `nros setup` (the index join).
    fn assert_every_road_builds(cat: &BoardCatalog, root: &Path, platform: &str, board: &str) {
        let image = crate::orchestration::image::ImageBlock {
            board: Some(board.to_string()),
            ..Default::default()
        };
        let d = crate::orchestration::image::resolve_image_board(cat, platform, &image)
            .unwrap_or_else(|e| panic!("{platform}: `{board}` refused by the image road: {e}"));
        assert_eq!(
            d.platform.cmake_deploy(),
            Some(platform),
            "{platform}: `{board}` is not a board of the platform it was written for"
        );

        let deploy = crate::cmd::leaf_system::deploy_token(Some(cat), board);
        assert_eq!(deploy, platform, "{platform}: `{board}` deploys elsewhere");
        let provider = crate::cmd::leaf_system::cmake_board_provider(Some(cat), board);
        if provider.is_empty() {
            assert!(
                d.cmake_module.is_none(),
                "{platform}: `{board}` reads as its own platform on the cmake road, but its \
                 descriptor names the board module `{:?}` — the configure would look for \
                 `nano-ros-board-.cmake`",
                d.cmake_module
            );
        } else {
            let overlay = root
                .join("cmake/board")
                .join(format!("nano-ros-board-{provider}.cmake"));
            assert!(
                overlay.is_file(),
                "{platform}: `{board}` names board module `{provider}` and {} is missing",
                overlay.display()
            );
        }

        let keys = index_board_keys(root);
        cat.setup_board(board, &|k| keys.contains(k))
            .unwrap_or_else(|e| panic!("{platform}: `{board}` refused by `nros setup`: {e}"));
    }

    /// phase-517 W2 — for every platform `nros new` offers, a C and a C++
    /// project's written board resolves through the road that builds it (plan
    /// level, nothing compiled). `freertos`, `nuttx` and `baremetal` were
    /// written as the platform word and configured with an EMPTY board module;
    /// `threadx` named two boards.
    #[test]
    fn every_offered_platform_scaffolds_a_board_every_road_builds() {
        let root = repo_root();
        let cat = BoardCatalog::load(&root).expect("in-tree board catalog");
        let platforms = offered_platforms();
        assert!(platforms.len() >= 6, "offered: {platforms:?}");
        assert!(
            !platforms.iter().any(|p| p == "esp32"),
            "esp32 is dormant (issue 1525) and must not be offered"
        );
        let mut checked = 0;
        for platform in &platforms {
            for lang in ["c", "cpp"] {
                match project_board(&cat, platform, None) {
                    Ok(board) => {
                        // `linux` and `zephyr` ARE their platform's board, so
                        // the word may equal the platform; the roads decide.
                        assert_every_road_builds(&cat, &root, platform, &board);
                        checked += 1;
                    }
                    Err(e) => {
                        // A refusal must be a USABLE one: it names candidates,
                        // and each of them, given as `--board`, builds.
                        let e = e.to_string();
                        let named: Vec<&str> = e
                            .split('`')
                            .skip(1)
                            .step_by(2)
                            .filter(|w| *w != platform.as_str() && !w.starts_with("--"))
                            .collect();
                        assert!(named.len() >= 2, "{platform}/{lang}: {e}");
                        for b in named {
                            let got = project_board(&cat, platform, Some(b))
                                .unwrap_or_else(|e| panic!("{platform}: candidate `{b}`: {e}"));
                            assert_every_road_builds(&cat, &root, platform, &got);
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(
            checked >= 12,
            "only {checked} (platform, lang, board) rows checked"
        );
    }

    /// The measured defaults — the derivation, pinned so a catalog edit that
    /// moves one is a reviewed change.
    #[test]
    fn the_derived_defaults() {
        let cat = BoardCatalog::load(&repo_root()).expect("catalog");
        for (platform, want) in [
            ("freertos", "mps2-an385-freertos"),
            ("nuttx", "qemu-armv7a-nuttx"),
            ("baremetal", "mps2-an385-baremetal"),
            ("linux", "linux"),
            ("zephyr", "zephyr"),
        ] {
            assert_eq!(project_board(&cat, platform, None).unwrap(), want);
        }
        let e = project_board(&cat, "threadx", None)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("`threadx-linux`")
                && e.contains("`rv-virt-threadx`")
                && e.contains("--board"),
            "{e}"
        );
    }

    /// `--board` is resolved like an image board, and must belong to the
    /// platform: a framework id and a board of another platform are refused.
    #[test]
    fn a_given_board_is_resolved_and_must_match_the_platform() {
        let cat = BoardCatalog::load(&repo_root()).expect("catalog");
        assert_eq!(
            project_board(&cat, "freertos", Some("mps3-an536-freertos")).unwrap(),
            "mps3-an536-freertos"
        );
        let e = project_board(&cat, "nuttx", Some("mps2-an385-freertos"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("is a `freertos` board"), "{e}");
        let e = project_board(&cat, "zephyr", Some("native_sim/native/64"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("FRAMEWORK"), "{e}");
        let e = project_board(&cat, "threadx", Some("threadx"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("ambiguous"), "{e}");
    }
}

#[cfg(test)]
mod rust_entry_tests {
    use super::{has_rust_entry, refuse_node_on_board as check};
    use crate::orchestration::board_descriptor::BoardCatalog;
    use nros_lang::Language;

    fn catalog() -> BoardCatalog {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .to_path_buf();
        BoardCatalog::load(&root).unwrap()
    }

    /// Issue 3040 — over EVERY in-tree board: Rust is refused exactly where
    /// `nros::main!` has no entry, and every refusal names `--lang cpp` when the
    /// board has a C/C++ road. C and C++ are never refused by this check.
    #[test]
    fn rust_is_refused_exactly_on_the_boards_with_no_rust_entry() {
        let cat = catalog();
        let mut refused = Vec::new();
        for b in cat.descriptors() {
            // The one check every scaffold path calls; C/C++ is never
            // refused here, because every in-tree board has a C/C++ entry.
            for lang in [Language::C, Language::Cpp] {
                check(lang, b.canonical_name(), Some(b)).unwrap();
            }
            match check(Language::Rust, b.canonical_name(), Some(b)) {
                Ok(()) => assert!(has_rust_entry(b), "{} accepted", b.canonical_name()),
                Err(e) => {
                    assert!(!has_rust_entry(b), "{} refused", b.canonical_name());
                    let e = e.to_string();
                    assert!(e.contains("--lang cpp"), "{e}");
                    assert!(!e.contains("issue"), "{e}");
                    refused.push(b.canonical_name().to_string());
                }
            }
        }
        refused.sort();
        // The two measured on 2026-11-29 (`nros::main!: unknown board`). A
        // board gaining a Rust entry leaves this list; one losing it joins.
        for want in ["mps3-an536-freertos", "s32z270-freertos"] {
            assert!(
                refused.iter().any(|r| r == want),
                "{want} not refused: {refused:?}"
            );
        }
        for host in ["linux", "mps2-an385-freertos", "zephyr"] {
            assert!(!refused.iter().any(|r| r == host), "{host} refused");
        }
    }
}

#[cfg(test)]
mod c_family_entry_tests {
    use super::refuse_c_family_without_entry;
    use nros_lang::Language;

    /// Phase-553 W4 — bare metal has a C/C++ entry now, so the pairing the
    /// Tutorial taught is accepted at scaffold time.
    #[test]
    fn a_c_or_cpp_node_on_the_bare_metal_board_is_accepted() {
        for lang in [Language::C, Language::Cpp, Language::Rust] {
            for board in ["mps2-an385-baremetal", "mps2-an385-freertos", "linux"] {
                refuse_c_family_without_entry(lang, board).unwrap();
            }
        }
    }

    /// Issue 2376 — a board the entry table does not know is still refused,
    /// naming the boards on the same chip the entry pipeline takes.
    #[test]
    fn a_c_or_cpp_node_on_a_board_with_no_entry_family_is_refused() {
        for lang in [Language::C, Language::Cpp] {
            let e = refuse_c_family_without_entry(lang, "mps2-an385-custom")
                .unwrap_err()
                .to_string();
            assert!(e.contains("mps2-an385-freertos"), "{e}");
            assert!(e.contains(lang.as_str()), "{e}");
            assert!(!e.contains("issue"), "{e}");
        }
        refuse_c_family_without_entry(Language::Rust, "mps2-an385-custom").unwrap();
    }
}
