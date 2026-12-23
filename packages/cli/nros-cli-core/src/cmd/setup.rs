//! `nros setup` — Phase 187.2: resolve a board's toolchain/SDK package set from
//! the index and report the install plan. The actual fetch / source-build /
//! cache is Phase 187.3; this verb does the CLI + board→package resolution +
//! `--list` / `--licenses` / the per-host disposition plan.
//!
//! See `docs/design/0014-nros-setup-toolchain-management.md`.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, WrapErr, bail};

mod git_refs;
mod session;

use self::session::{
    Jobs, Mode, PlanInputs, PrereqState, SessionLedger, SessionPlan, run_pipelined,
};
use crate::orchestration::{
    python_provider,
    sdk_index::{SdkIndex, ToolPackage, ZephyrModule, host_key},
    sdk_store::{InstallAction, SourceDisposition, execute, provision_source, store_root},
};

#[derive(Debug, ClapArgs)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Args {
    /// Provisioning subcommands.
    ///
    /// `nros setup board <name> --zephyr-workspace <dir>` provisions a
    /// downstream Zephyr consumer's tree; omit it for the host-toolchain
    /// `nros setup <board>` flow below.
    // The downstream-consumer subcommand is Phase 215.J.2; the host-toolchain
    // `nros setup <board>` flow is the legacy one.
    #[command(subcommand)]
    pub command: Option<SetupCommand>,

    /// Board to set up (resolves its toolchain/SDK package set from the index
    /// `[board.*]` table).
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::boards))]
    pub board: Option<String>,

    /// List every package in the index + its version.
    #[arg(long)]
    pub list: bool,

    /// Show the license-gated packages + how to install them.
    #[arg(long)]
    pub licenses: bool,

    /// Print the directories an air-gapped copy of this host's setup needs,
    /// one per line: the nros store, then the rustup and cargo homes the
    /// builds use (nros leaves Rust in rustup's own homes). Feed it to `tar`.
    // Issue 2197 / phase-523 "Left" (maintainer, 2026-11-06).
    #[arg(long = "offline-dirs")]
    pub offline_dirs: bool,

    /// Install tools by name (instead of a board's whole set), e.g.
    /// `--tool qemu`. Repeatable, like `--source`: `--tool ninja --tool make`
    /// is ONE plan — one system-package ask for the union, one lock write.
    /// The `just <module> setup` recipes call this.
    // One plan for repeated `--tool`: phase-447 E1.
    #[arg(long = "tool", value_name = "NAME")]
    pub tools: Vec<String>,

    /// With `--tool`: install each named tool as its own plan, and let its
    /// index row's `need` decide what a failure means -- a `required` tool
    /// fails the run, an `opt-in` one prints a warning and the rest go on.
    /// What `just workspace cargo-tools` runs, so the recipe never states a
    /// tool's need a second time.
    // issue 2716.
    #[arg(long = "by-need", requires = "tools")]
    pub by_need: bool,

    /// Provision a single `[source.*]` package by name from the index.
    ///
    /// E.g. `--source freertos-kernel`. Repeatable. The index is the SSOT —
    /// `dest`/`ref`/`submodule` come from data, never a hardcoded path. The
    /// `just <module> setup` recipes call this instead of inlining
    /// `git submodule update <path>`.
    // Phase 195.B.
    #[arg(long = "source")]
    pub sources: Vec<String>,

    /// Provision the whole build-stage source union the repo's tests need.
    ///
    /// That is what `just test` / `build-test-fixtures` need (every RMW's
    /// `-sys` source + the platform sources the workspace graph path-deps),
    /// independent of the per-board `nros setup <board>` slice. The index's
    /// top-level `build_sources` is the SSOT. With `--check`, only VERIFY they
    /// are present and name `nros setup --source <name>` per missing — the
    /// preflight the two recipes run.
    // #0390.
    #[arg(long = "build-sources")]
    pub build_sources: bool,

    /// Fetch a checkout's root cargo workspace crates into the cargo cache
    /// (`cargo fetch --locked`), so a build or a gate that reads the crate
    /// graph offline (`cargo metadata --offline`) finds every dependency.
    ///
    /// The checkout defaults to the one whose index this run reads; name
    /// another to fetch its lock instead (a clean clone shares this host's
    /// cargo cache). A network failure is retried; any failure stops the run
    /// by name. A no-op when the cache already holds the lock's crates.
    // GitHub #7284.
    #[arg(long = "crates", value_name = "CHECKOUT", num_args = 0..=1)]
    pub crates: Option<Option<PathBuf>>,

    /// Install prefix override (only with `--tool`): place the tool here instead
    /// of the shared store, e.g. `--prefix build/qemu` so the test harness finds
    /// it where it already looks. Layout is identical (`<prefix>/bin/…`).
    #[arg(long)]
    pub prefix: Option<PathBuf>,

    /// Path to the SDK index.
    #[arg(long, default_value = "nros-sdk-index.toml")]
    pub index: PathBuf,

    /// RMW backend whose host daemon/tool to also provision.
    ///
    /// Orthogonal to the board: `zenoh` | `xrce` | `cyclonedds`. Defaults to
    /// `zenoh`. Resolves `board.packages ∪ rmw.packages`.
    // Phase 191.6.a.
    #[arg(long, add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::rmws))]
    pub rmw: Option<String>,

    /// Resolve + print the plan without fetching/building anything.
    #[arg(long)]
    pub dry_run: bool,

    /// Provision full git history instead of the per-source shallow default
    /// (`--depth 1`). Use when you want `git log` / `blame` / branching in a
    /// provisioned source or submodule. Overrides the index `shallow` for this
    /// invocation only — no shared-file edit. (An already-shallow checkout is
    /// deepened in place with `git -C <path> fetch --unshallow`.)
    #[arg(long, conflicts_with = "shallow")]
    pub full: bool,

    /// Force shallow (`--depth 1`) even for sources that set `shallow = false`
    /// in the index. The inverse of `--full`.
    #[arg(long)]
    pub shallow: bool,

    /// Print the native install command for the `[system.*]` OS packages.
    ///
    /// Resolves the `[system.*]` OS-package closure for the detected package
    /// manager and prints the one native install command (never runs it
    /// without `--sudo`). With `--check`, run each entry's presence probe
    /// instead and exit non-zero if anything is missing (the doctor surface).
    // phase-327 W2 (RFC-0062).
    #[arg(long)]
    pub system: bool,
    /// Provision from what this workspace declares.
    ///
    /// Reads every `package.xml` under the path and answers three questions
    /// the tree already states: what the code depends on (`<depend>`), which
    /// builder must exist (`<build_type>` / `<buildtool_depend>`), and where it
    /// deploys (the `[image.<id>] board` of the `system.toml` beside a
    /// package.xml).
    ///
    /// Prints the plan, then installs it: every image's board and RMW in one
    /// store plan, then the OS-package closure — installed with `--sudo`,
    /// otherwise printed as the command to run. `--check` stops after the
    /// plan. Plain `nros setup` inside a workspace means `--workspace .`.
    // RFC-0062 amendment 3 — provision from what THIS WORKSPACE declares,
    // instead of a scope the user has to know in advance. The deploy board is
    // RFC-0098 D3; the retired `<nano_ros deploy=…/>` tuple was the spelling
    // before phase-445 W3b. Install-after-plan is phase-517 W4.
    #[arg(long = "workspace", value_name = "PATH", num_args = 0..=1, default_missing_value = ".")]
    pub workspace_scan: Option<PathBuf>,
    /// Narrow `--system` to keys of these roles (repeatable).
    ///
    /// A scope's setup wants the HOST facts — `package` and `workspace` roles —
    /// and not `infra`: reporting every cross toolchain and emulator to someone
    /// provisioning `native` is noise, and noise is how a real missing package
    /// gets scrolled past.
    #[arg(long = "role", value_name = "ROLE")]
    pub roles: Vec<String>,

    /// Run presence probes and report present/missing/unknown instead of
    /// installing/printing; exits 1 when anything is missing. With
    /// `--system`, probes only the `[system.*]` class; alone, walks EVERY
    /// declared class — `[system.*]`, `[rust.*]`, `[python.*]` — printing a
    /// remedy computed from each entry.
    // phase-327 W3: doctor derives from the index, remedies are never
    // hand-written.
    #[arg(long)]
    pub check: bool,

    /// Execute the composed native install command instead of printing it.
    ///
    /// With `--system`, runs the native install command (which invokes sudo
    /// where the manager needs it). With `--tool`, a tool declaring its own
    /// `[tool.<name>] system = [..]` build deps installs them instead of
    /// printing a line to copy. With `<board>` and `--workspace`, the board
    /// plan's one system ask (its tools' and `[source.*]`s' `system = [..]`)
    /// is installed before any download. Any other use is refused.
    // `--tool` support is issue 1038; `<board>` / `--workspace` is issue 2099.
    // Every other arm refuses it in `route`, naming these four.
    //
    // NOT `requires = "system"`. It was, and that made the `--tool` half
    // UNREACHABLE: the implementation for it has existed since issue 1038 and
    // the parser rejected every invocation that could reach it, so
    // `nros setup --tool esp32-qemu --sudo` exited 2 on a clap usage error
    // while the doc comment promised it worked. Validated in `route` instead,
    // where the message can name the lines that take it.
    #[arg(long, conflicts_with = "check")]
    pub sudo: bool,

    /// How many packages to install at once.
    ///
    /// Default: this host's CPU count; `NROS_SETUP_JOBS` overrides the default,
    /// and this overrides both.
    ///
    /// Expect less than N times faster: the link saturates long before the
    /// cores do, and a tool built from source already uses the whole machine,
    /// so source builds run one at a time and the overlap that pays is one
    /// package's build or unpack beside another's download. Output stays per
    /// package and in plan order whatever the value.
    // phase-447 E3 / RFC-0099 D7.
    #[arg(long, short = 'j', value_name = "N")]
    pub jobs: Option<usize>,
}

/// `nros setup <subcommand>`.
// Phase 215.J.2.
#[derive(Debug, Subcommand)]
pub enum SetupCommand {
    /// Provision a downstream Zephyr consumer's tree for a nano-ros board.
    ///
    /// Fetches the board's RMW source, applies the zephyr-line patch set, adds
    /// the rust targets, and checks the `zephyr-lang-rust` pin — driven by the
    /// board's provisioning contract (`board.cmake` /
    /// `[package.metadata.nros.board]`).
    // See RFC-0014 §"Downstream Zephyr consumer provisioning" + phase-215.J.
    Board(BoardSetupArgs),
    /// Write a project `CMakePresets.json` that includes the per-board presets
    /// `nros setup <board>` wrote. Then `cmake --preset <board>` works.
    Presets(crate::cmd::init::Args),
}

#[derive(Debug, ClapArgs)]
pub struct BoardSetupArgs {
    /// Board crate suffix (after `nros-board-`), e.g. `fvp-aemv8r-smp`.
    pub name: String,

    /// The downstream consumer's Zephyr workspace dir (the tree containing
    /// `zephyr/` + `modules/lang/rust/`). The patch set is applied here.
    /// Default: the workspace `$ZEPHYR_BASE` is in, else
    /// `$NROS_ZEPHYR_WORKSPACE`, else the west workspace the current
    /// directory is in (as `nros build` finds it).
    #[arg(long)]
    pub zephyr_workspace: Option<PathBuf>,

    /// nano-ros SDK root (where the board crate, `scripts/zephyr/`, and
    /// `nros-sdk-index.toml` live). Default: `$NROS_WORKSPACE_ROOT`, a
    /// checkout enclosing cwd, then this `nros` binary's own SDK root.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// Path to the SDK index (relative paths resolve against the nano-ros
    /// workspace root). The RMW source's `dest` is index-driven.
    #[arg(long, default_value = "nros-sdk-index.toml")]
    pub index: PathBuf,

    /// Resolve + print the provisioning plan without fetching/patching.
    #[arg(long)]
    pub dry_run: bool,

    /// Create the west workspace first, on the Zephyr line the board
    /// declares: `west init` from that line's manifest (shipped with
    /// nano-ros, the one its own builds use), then `west update`. A workspace
    /// that exists but was never updated is completed with `west update`; one
    /// already holding `zephyr/` is used as it is. A workspace created for
    /// another line is refused before anything is fetched. Needs `west` on
    /// PATH and `--zephyr-workspace <dir>`.
    #[arg(long)]
    pub init: bool,
}

/// Which ONE arm of `nros setup` an invocation runs (issue 1935).
///
/// `run` used to decide this implicitly, by the order of its early `return`s:
/// whichever selector's arm came first won and every other selector on the
/// line was dropped without a word. `--tool X --source Y` was the reported
/// case (the tool installed, the sources never did, exit 0); the same shape
/// dropped `<board>` behind `--tool`/`--source`, `--source` behind `--check`,
/// and anything at all behind `--list`/`--licenses`/`--workspace`/`--system`/
/// `--build-sources`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    List,
    Licenses,
    OfflineDirs,
    Workspace,
    System,
    BuildSources,
    /// `--crates [<checkout>]`: fetch a checkout's root workspace crates.
    Crates,
    CheckTools,
    /// `--source <name> --check`: is each named source provisioned?
    CheckSources,
    CheckAll,
    /// `--tool` and/or `--source` — both halves run.
    Install,
    Board,
}

impl Route {
    /// What the arm does, for the refusal text.
    fn describe(self) -> &'static str {
        match self {
            Route::List => "`--list` (print the index)",
            Route::Licenses => "`--licenses` (print the license-gated packages)",
            Route::OfflineDirs => "`--offline-dirs` (print what an air-gapped copy needs)",
            Route::Workspace => "`--workspace` (plan from a workspace's package.xml files)",
            Route::System => "`--system` (the [system.*] OS-package closure)",
            Route::BuildSources => "`--build-sources` (the build-stage source union)",
            Route::Crates => "`--crates` (fetch a checkout's root workspace crates)",
            Route::CheckTools => "`--tool <name> --check` (is each named tool at its pin?)",
            Route::CheckSources => "`--source <name> --check` (is each named source provisioned?)",
            Route::CheckAll => "`--check` (the whole-index doctor walk)",
            Route::Install => "`--tool`/`--source` (install the named packages)",
            Route::Board => "`<board>` (the board's package set)",
        }
    }
}

/// Decide the [`Route`] from EVERY selector given, and refuse any selector the
/// chosen arm would not consume (issue 1935). Pure over `args`, so it runs
/// before the index is read and the whole selector table is unit-testable.
///
/// Precedence is the historical one — the arms are unchanged; what is new is
/// that a selector they would have ignored is an error naming it, never an
/// exit 0 over work that did not happen.
/// phase-517 W4 — `nros setup` with no board, no flag naming other work, run
/// at a workspace root ([`is_workspace_root`]): the
/// rosdep-shaped front door, `nros setup --workspace .`.
fn bare_in_workspace(args: &Args) -> bool {
    args.board.is_none()
        && !args.list
        && !args.licenses
        && !args.system
        && !args.build_sources
        && args.crates.is_none()
        && args.tools.is_empty()
        && args.sources.is_empty()
        && args.rmw.is_none()
        && args.prefix.is_none()
        && args.roles.is_empty()
        && std::env::current_dir()
            .map(|d| is_workspace_root(&d))
            .unwrap_or(false)
}

/// A colcon-shaped root: a `package.xml` here, or a package under `src/`
/// ([`nros_pkg_index::src_holds_package`], bounded on purpose — a deep walk
/// from any directory above a workspace would turn a bare `nros setup` into a
/// workspace install nobody asked for).
fn is_workspace_root(dir: &std::path::Path) -> bool {
    dir.join("package.xml").is_file() || nros_pkg_index::src_holds_package(&dir.join("src")) // source-root: workspace-recognition
}

/// Issue 2197 — the directories an air-gapped copy of this host's setup needs,
/// with why: the nros store, then the rustup and cargo homes. nros leaves the
/// Rust toolchain in rustup's own homes (maintainer, 2026-11-06), so an
/// offline host needs all three, which the probe found the book omitted.
///
/// The homes are rustup's own rule: `$RUSTUP_HOME`/`$CARGO_HOME`, else
/// `~/.rustup`/`~/.cargo`. A directory that does not exist is left out
/// (nothing to copy). The environment and the file system are parameters, so
/// the rule is testable without touching either.
fn offline_dirs(
    store: &Path,
    getenv: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    is_dir: &dyn Fn(&Path) -> bool,
) -> Vec<(PathBuf, &'static str)> {
    let home = getenv("HOME").map(PathBuf::from);
    let rust_home = |var: &str, dot: &str| {
        getenv(var)
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(dot)))
    };
    [
        (
            Some(store.to_path_buf()),
            "the nros store: SDK, tools, sources",
        ),
        (
            rust_home("RUSTUP_HOME", ".rustup"),
            "rustup's home: the pinned Rust toolchains and targets",
        ),
        (
            rust_home("CARGO_HOME", ".cargo"),
            "cargo's home: rustup's proxies and the crate registry cache",
        ),
    ]
    .into_iter()
    .filter_map(|(dir, why)| dir.filter(|d| is_dir(d)).map(|d| (d, why)))
    .collect()
}

fn route(args: &Args) -> Result<Route> {
    // (flag as the user typed it, given?)
    let given: [(&str, bool); 15] = [
        ("<board>", args.board.is_some()),
        ("--list", args.list),
        ("--licenses", args.licenses),
        ("--offline-dirs", args.offline_dirs),
        ("--workspace", args.workspace_scan.is_some()),
        ("--system", args.system),
        ("--build-sources", args.build_sources),
        ("--crates", args.crates.is_some()),
        ("--tool", !args.tools.is_empty()),
        ("--by-need", args.by_need),
        ("--source", !args.sources.is_empty()),
        ("--check", args.check),
        ("--rmw", args.rmw.is_some()),
        ("--prefix", args.prefix.is_some()),
        ("--role", !args.roles.is_empty()),
    ];
    let route = if args.list {
        Route::List
    } else if args.licenses {
        Route::Licenses
    } else if args.offline_dirs {
        Route::OfflineDirs
    } else if args.workspace_scan.is_some() || bare_in_workspace(args) {
        Route::Workspace
    } else if args.system {
        Route::System
    } else if args.build_sources {
        Route::BuildSources
    } else if args.crates.is_some() {
        Route::Crates
    } else if args.check && !args.tools.is_empty() {
        Route::CheckTools
    } else if args.check && !args.sources.is_empty() {
        Route::CheckSources
    } else if args.check {
        Route::CheckAll
    } else if !args.tools.is_empty() || !args.sources.is_empty() {
        Route::Install
    } else {
        Route::Board
    };
    // Issue 2099 — `--sudo` is validated here, from the route, so no arm can
    // drop it by returning early (`--list --sudo` exited 0 before this).
    if args.sudo
        && let Some(refusal) = sudo_refusal(route, args)
    {
        bail!("{refusal}");
    }
    // What each arm reads. `--dry-run`/`--full`/`--shallow`/`-j` shape HOW an
    // arm runs and never name work of their own.
    let consumes: &[&str] = match route {
        Route::List => &["--list"],
        Route::Licenses => &["--licenses"],
        Route::OfflineDirs => &["--offline-dirs"],
        Route::Workspace => &["--workspace", "--check"],
        Route::System => &["--system", "--check", "--role"],
        // GitHub #6914 -- `--source` names the members of the union a
        // narrowed run needs; the arm checks (or provisions) only those.
        Route::BuildSources => &["--build-sources", "--check", "--source"],
        Route::Crates => &["--crates"],
        Route::CheckTools => &["--check", "--tool"],
        Route::CheckSources => &["--check", "--source"],
        // The board is RESOLVED there (phase-422 W7), not dropped.
        Route::CheckAll => &["--check", "<board>"],
        // `--prefix` places a TOOL; with no `--tool` it has nothing to place.
        Route::Install if args.tools.is_empty() => &["--source"],
        Route::Install => &["--tool", "--by-need", "--source", "--prefix"],
        Route::Board => &["<board>", "--rmw"],
    };
    let dropped: Vec<String> = given
        .iter()
        .filter(|(flag, on)| *on && !consumes.contains(flag))
        .map(|(flag, _)| match (*flag, args.board.as_deref()) {
            ("<board>", Some(b)) => format!("<board> '{b}'"),
            (f, _) => f.to_string(),
        })
        .collect();
    if !dropped.is_empty() {
        bail!(
            // See issue 1935.
            "nros setup: {} cannot be combined with {} — that arm does not use {}, and \
             ignoring it would exit 0 over work that never happened. \
             Run them as separate `nros setup` commands.",
            dropped.join(", "),
            route.describe(),
            if dropped.len() == 1 { "it" } else { "them" },
        );
    }
    Ok(route)
}

/// Issue 2099 — `--sudo` means "run the plan's OS-package install", and four
/// arms have such a plan: a board, a workspace, `--system`, and `--tool`. Every
/// other arm installs nothing from the OS, so `--sudo` there is refused with the
/// lines that DO take it — never ignored, and never answered with a hint that
/// names a command which would refuse it again.
fn sudo_refusal(route: Route, args: &Args) -> Option<String> {
    let installs = match route {
        Route::System | Route::Workspace => true,
        Route::Board => args.board.is_some(),
        Route::Install => !args.tools.is_empty(),
        Route::List
        | Route::Licenses
        | Route::OfflineDirs
        | Route::BuildSources
        | Route::Crates
        | Route::CheckTools
        | Route::CheckSources
        | Route::CheckAll => false,
    };
    if installs {
        return None;
    }
    let what = if route == Route::Board {
        "no <board> was given".to_string()
    } else {
        format!("{} installs no OS packages", route.describe())
    };
    Some(format!(
        "nros setup: `--sudo` runs the OS-package install a plan asks for, and {what}.\n  \
         It applies to:\n    \
         nros setup <board> --sudo           the board's tools and sources\n    \
         nros setup --workspace [<path>] --sudo   every image's boards, then the OS closure\n    \
         nros setup --system --sudo          the [system.*] OS-package closure\n    \
         nros setup --tool <name> --sudo     that tool's own `[tool.<name>] system = [..]`"
    ))
}

/// The `nros setup … --sudo` line that re-runs `argv` with the install
/// executed — what a printed system ask offers beside its OS command (issue
/// 2099). Built from the caller's own selectors so the line it names is one
/// [`route`] accepts.
fn sudo_rerun_line(argv: &[&str]) -> String {
    let mut line = String::from("nros setup");
    for a in argv {
        line.push(' ');
        line.push_str(a);
    }
    line.push_str(" --sudo");
    line
}

/// Run a composed install command through `sh -c` — the production executor
/// behind [`install_system_ask`].
fn run_install_command(cmd: &str) -> Result<()> {
    let status = std::process::Command::new("sh")
        .args(["-c", cmd])
        .status()
        .wrap_err("spawn the native package manager")?;
    if !status.success() {
        bail!("system package install failed ({status}): {cmd}");
    }
    Ok(())
}

/// Issue 2099 — the ONE place a plan's OS-package ask is installed: `--system
/// --sudo`, `--tool <name> --sudo` and `<board> --sudo` all come here, so the
/// three cannot compose, announce or run the command differently. `exec` runs
/// the composed command; production passes [`run_install_command`], tests a
/// recorder (no test runs `sudo`). Returns whether a command ran.
fn install_system_ask(
    ask: &session::SystemAsk,
    prereqs: &std::collections::BTreeMap<String, crate::orchestration::sdk_index::PrereqDep>,
    manager: Option<&str>,
    ctx: &crate::orchestration::sdk_index::PrereqContext,
    who: &str,
    exec: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<bool> {
    if ask.os.is_empty() {
        return Ok(false);
    }
    let Some(mgr) = manager else {
        bail!(
            "{who}: system package(s) missing ({}) and no supported package manager detected \
             (apt/dnf/pacman/brew; map your platform in nros-sdk-index.toml)",
            ask.os.keys().cloned().collect::<Vec<_>>().join(", ")
        );
    };
    match ask.os_command(prereqs, mgr, ctx) {
        Some(cmd) => {
            println!("{who}: running:\n  {cmd}");
            exec(&cmd)?;
            Ok(true)
        }
        None => {
            println!("{who}: nothing to compose for {mgr}.");
            Ok(false)
        }
    }
}

/// Resolve a plan, and under `--sudo` install its OS ask BEFORE anything is
/// fetched, then resolve again — what the probes answer after the install
/// decides what is still asked (a store-provided key `--sudo` cannot install
/// stays). Shared by `--tool` and `<board>` (issue 2099), so both run the ask
/// through [`install_system_ask`] and neither consults the session ledger under
/// `--sudo`: "you were told" is not "installed".
#[allow(clippy::too_many_arguments)]
fn resolve_installing_system<'i>(
    resolve: &mut dyn FnMut(&std::collections::BTreeSet<String>) -> Result<SessionPlan<'i>>,
    ledger: &SessionLedger,
    run_sudo: bool,
    dry_run: bool,
    prereqs: &std::collections::BTreeMap<String, crate::orchestration::sdk_index::PrereqDep>,
    manager: Option<&str>,
    who: &str,
    exec: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<SessionPlan<'i>> {
    let asked = if run_sudo {
        Default::default()
    } else {
        ledger.asked()
    };
    let plan = resolve(&asked)?;
    if !run_sudo || dry_run || plan.system.is_empty() {
        return Ok(plan);
    }
    let ctx = crate::orchestration::sdk_index::PrereqContext::from_env();
    install_system_ask(&plan.system, prereqs, manager, &ctx, who, exec)?;
    resolve(&asked)
}

/// The [`Route::Install`] arm: BOTH halves of `--tool`/`--source`, tools
/// first (a source step may need a tool the same line asked for). The two
/// actions are parameters so the "both run" property is unit-testable without
/// a download (issue 1935).
fn run_install(
    args: &Args,
    tools: impl FnOnce(&[&str]) -> Result<()>,
    sources: impl FnOnce(&[String]) -> Result<()>,
) -> Result<()> {
    if !args.tools.is_empty() {
        // `--prefix` names ONE place; two tools unpacked into it would
        // overwrite each other's `bin/` and provenance marker.
        if args.prefix.is_some() && args.tools.len() > 1 {
            bail!(
                "nros setup: `--prefix` places ONE tool outside the store; got {} `--tool`s \
                 ({}). Give each its own invocation.",
                args.tools.len(),
                args.tools.join(", ")
            );
        }
        let names: Vec<&str> = args.tools.iter().map(String::as_str).collect();
        tools(&names)?;
    }
    if !args.sources.is_empty() {
        sources(&args.sources)?;
    }
    Ok(())
}

/// `--tool .. --by-need` (issue 2716): one plan per tool, in the order given,
/// and the index row's `need` decides what a failure means. A `required` tool
/// that fails fails the run, after the rest were tried; an `opt-in` one is a
/// warning. A name with no row, or a row with no `need`, counts as required:
/// a typo must not pass as an optional tool that failed quietly.
///
/// One plan per tool on purpose: a single plan makes the whole set's exit
/// status the only verdict (phase-447 E1), which is exactly what cannot tell a
/// coverage aid failing from the test runner failing.
fn install_by_need(
    index: &SdkIndex,
    names: &[&str],
    install_one: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<()> {
    use crate::orchestration::sdk_index::ToolNeed;

    let mut failed_required = Vec::new();
    for &name in names {
        let Err(e) = install_one(name) else {
            continue;
        };
        let need = index.tool.get(name).and_then(|t| t.need);
        if need == Some(ToolNeed::OptIn) {
            eprintln!("WARNING: {name} provisioning failed (need = \"opt-in\", non-fatal): {e:#}");
        } else {
            eprintln!("ERROR: {name} provisioning failed (need = \"required\"): {e:#}");
            failed_required.push(name);
        }
    }
    if !failed_required.is_empty() {
        bail!(
            "nros setup --by-need: {} required tool(s) failed: {}",
            failed_required.len(),
            failed_required.join(", ")
        );
    }
    Ok(())
}

/// Per-invocation shallow override from `--full` / `--shallow`: `None` = use the
/// per-source index default, `Some(false)` = full history, `Some(true)` = force
/// shallow.
fn shallow_override(args: &Args) -> Option<bool> {
    if args.full {
        Some(false)
    } else if args.shallow {
        Some(true)
    } else {
        None
    }
}

pub fn run(args: Args) -> Result<()> {
    // phase-569 W4 — after the first `nros setup` that provisions something,
    // the line that turns on completion, once. A run that only reads (a
    // list, a check, a dry run, `--offline-dirs`) does not count.
    let provisions = args.command.is_some()
        || !(args.check
            || args.dry_run
            || matches!(
                route(&args),
                Ok(Route::OfflineDirs | Route::List | Route::Licenses) | Err(_)
            ));
    run_setup(args)?;
    if provisions {
        let marker = crate::orchestration::store::root().join("state/completion-tip-shown");
        if let Some(tip) = completion_tip(&marker, std::env::var("SHELL").ok().as_deref()) {
            eprint!("{tip}");
        }
    }
    Ok(())
}

/// The completion tip, the first time it is asked for: the registration line
/// for `shell` (`$SHELL`), or the verb that prints it when the shell is not
/// one `nros` completes in. `None` once `marker` exists; asking writes it.
fn completion_tip(marker: &std::path::Path, shell: Option<&str>) -> Option<String> {
    if marker.exists() {
        return None;
    }
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    std::fs::write(marker, "").ok()?;
    let base = shell.and_then(|s| s.rsplit('/').next()).unwrap_or("");
    let body = match crate::cmd::complete::render(base) {
        Ok(text) => text,
        Err(_) => {
            "# Turn on `nros` completion: `nros completions <shell>` prints the line\n".into()
        }
    };
    Some(format!("\n{body}"))
}

fn run_setup(args: Args) -> Result<()> {
    if let Some(command) = args.command {
        return match command {
            SetupCommand::Board(b) => run_board(b),
            SetupCommand::Presets(a) => crate::cmd::init::run(a),
        };
    }

    // Issue 1935 — decided ONCE, from every selector on the line, before
    // anything is read or fetched. Each arm below is keyed on this answer, so
    // a selector the chosen arm does not consume is refused here rather than
    // dropped by whichever `return` happens to come first.
    let route = route(&args)?;

    // Reads no index: it names directories, and an air-gapped host may have
    // none to load yet.
    if route == Route::OfflineDirs {
        let store = crate::orchestration::store::root();
        let getenv = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        for (dir, why) in offline_dirs(&store, &getenv, &|p| p.is_dir()) {
            eprintln!("nros setup --offline-dirs: {} — {why}", dir.display());
            println!("{}", dir.display());
        }
        return Ok(());
    }

    let (index_path, mut index) = load_resolved_index(&args.index)?;

    if route == Route::List {
        print_list(&index);
        return Ok(());
    }
    if route == Route::Licenses {
        print_licenses(&index);
        return Ok(());
    }
    if route == Route::Workspace {
        let ws = args
            .workspace_scan
            .clone()
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        return run_workspace_install(&index, &index_path, &ws, &args);
    }
    if route == Route::System {
        // The index lives AT the repo root, so its parent is the base a
        // `path` probe resolves against (phase-398 W2). Derived rather than
        // re-discovered, so the probe and the provisioner cannot disagree
        // about where a checkout is.
        let root = index_path.parent().map(std::path::Path::to_path_buf);
        return run_system(
            &index,
            args.check,
            args.sudo,
            root.as_deref(),
            &args.roles,
            None,
        );
    }
    if route == Route::Crates {
        let checkout = args.crates.clone().flatten().unwrap_or_else(|| {
            index_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        });
        return run_crates(&checkout, args.dry_run);
    }
    // #0390 — must precede the generic `--check` below: `--build-sources --check`
    // is its own preflight, not the all-deps doctor pass.
    if route == Route::BuildSources {
        return run_build_sources(
            &index,
            &index_path,
            &args.sources,
            args.check,
            args.dry_run,
            shallow_override(&args),
        );
    }
    // `--tool <name> --check` asks about ONE tool. Without this the generic
    // `--check` below swallowed it and walked everything, so the targeted
    // question issue 0466 asks for ("is THIS tool at its pin?") could not be
    // put — which is why a drifted tool kept being discovered downstream.
    //
    // Repeatable since phase-447 E1: each named tool is asked, every answer is
    // printed, and the run fails if any one is off its pin.
    if route == Route::CheckTools {
        if let [one] = args.tools.as_slice() {
            return run_check_tool(&index, one);
        }
        let off: Vec<&str> = args
            .tools
            .iter()
            .filter(|t| match run_check_tool(&index, t) {
                Ok(()) => false,
                Err(e) => {
                    eprintln!("{e:#}");
                    true
                }
            })
            .map(String::as_str)
            .collect();
        if !off.is_empty() {
            bail!(
                "{} of {} tool(s) not at their pin: {}",
                off.len(),
                args.tools.len(),
                off.join(", ")
            );
        }
        return Ok(());
    }
    if route == Route::CheckSources {
        return run_check_sources(&index, &index_path, &args.sources);
    }
    if route == Route::CheckAll {
        // phase-422 W7 — a BOARD given here must still resolve, even though the
        // walk below is class-wide and the board does not narrow it.
        //
        // Measured: `nros setup not-a-board --check` printed the same
        // everything-is-fine report as `nros setup threadx-linux --check` and
        // exited 0, because this arm returned before the board was ever looked
        // up. So the one command a user runs to ASK whether their board is
        // provisionable answered yes for a name that is not a board — and W7's
        // whole subject is that `board=` values resolve. Without `--check` the
        // same typo is a clear error listing the known boards; the doctor
        // surface was the one that could not tell.
        //
        // The walk itself is deliberately NOT narrowed: `--check` alone probes
        // `[system.*]`, `[rust.*]` and `[python.*]`, which is a different axis
        // from a board's `[tool.*]`/`[source.*]` package set. Narrowing it is a
        // redesign of the doctor, not a fix for the silent typo, so the report
        // says what it covered instead of implying the board scoped it.
        let checked = args
            .board
            .as_deref()
            .map(|b| canonical_setup_board(&mut index, index_path.parent(), b))
            .transpose()?;
        if let Some(notice) = check_board_argument(&index, checked.as_deref())? {
            eprintln!("{notice}");
        }
        return run_check_all(&index, &index_workspace(&index_path));
    }

    if route == Route::Install {
        // Issue 1935 — `--tool` and `--source` are ONE request. This arm
        // used to `return install_tools(..)`, so `--tool X --source Y` installed
        // X, never looked at Y, and exited 0.
        return run_install(
            &args,
            |names| {
                let jobs = Jobs::from_env(args.jobs)?;
                let install = |names: &[&str]| {
                    install_tools(
                        &index,
                        names,
                        args.prefix.as_deref(),
                        args.dry_run,
                        args.sudo,
                        jobs,
                    )
                };
                if args.by_need {
                    install_by_need(&index, names, &mut |n| install(&[n]))
                } else {
                    install(names)
                }
            },
            |sources| {
                provision_named_sources(
                    &index,
                    &index_path,
                    sources,
                    args.dry_run,
                    shallow_override(&args),
                )
            },
        );
    }

    let board = match args.board.as_deref() {
        Some(b) => canonical_setup_board(&mut index, index_path.parent(), b)?,
        None => {
            bail!("nros setup: give a <board>, `--tool <name>`, `--list`, or `--licenses`")
        }
    };
    let board = board.as_str();
    let mut rerun = vec![board];
    if let Some(rmw) = args.rmw.as_deref() {
        rerun.extend(["--rmw", rmw]);
    }

    provision_boards(
        &index,
        &index_path,
        &[(board.to_string(), args.rmw.clone())],
        &args,
        &sudo_rerun_line(&rerun),
        None,
    )
}

/// Provision one or more boards in ONE session plan: the union of each
/// `(board, rmw)`'s package set, resolved once, fetched once (phase-517 W4 —
/// `nros setup` in a workspace installs every image's boards together, the way
/// `nros setup <board>` installs one).
///
/// `ws` is the workspace whose board packages the boards may come from
/// ([`setup_catalog`]); `None` is the current directory's.
fn provision_boards(
    index: &SdkIndex,
    index_path: &Path,
    boards: &[(String, Option<String>)],
    args: &Args,
    sudo_rerun: &str,
    ws: Option<&Path>,
) -> Result<()> {
    let mut packages: Vec<&str> = Vec::new();
    for (board, rmw) in boards {
        let own = resolve_packages_with_rmw(index, board, rmw.as_deref())?;
        eprintln!(
            "nros setup: {board} (rmw {}) needs {} package(s):",
            rmw.as_deref().unwrap_or("zenoh"),
            own.len()
        );
        for p in own {
            if !packages.contains(&p) {
                packages.push(p);
            }
        }
    }
    let board = boards
        .iter()
        .map(|(b, _)| b.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let board = board.as_str();
    let host = host_key();

    // phase-447 F1 (issue 1275) — a Zephyr board's real cost is not its
    // `packages` list. `packages = ["zephyr-sdk"]` is a ~1 GB toolchain; the
    // `west update` that `scripts/zephyr/setup.sh` runs on top of it fetches
    // the module set, which used to be 2.5 GB of vendor HALs nothing here
    // targets and which this command could not name, let alone price.
    for (b, _) in boards {
        report_zephyr_modules(index, b);
        // Issue 2802 -- the Arm FVP is user-provided and no index package, so
        // a board that runs on it says so here instead of installing it.
        if crate::cmd::arm_fvp::board_runs_on_fvp(index_path.parent(), b) {
            let found = crate::cmd::arm_fvp::locate(&crate::cmd::arm_fvp::FvpEnv::from_process());
            eprintln!("nros setup: {b} runs on the Arm FVP, which is user-provided");
            eprintln!("  {}", crate::cmd::arm_fvp::status_line(&found));
        }
    }

    let root = store_root();
    let workspace = index_workspace(index_path);
    let lock_path = project_lock_path();
    let ledger = SessionLedger::from_env();
    let prereqs = index.prereqs();
    let repo_root = index_path.parent().map(Path::to_path_buf);
    let offline = std::env::var_os("NROS_OFFLINE").is_some();

    // phase-447 E2 / RFC-0099 D7 — the WHOLE set is resolved before anything is
    // fetched: every `plan_install`, and one system-package ask for the union of
    // what its tools declare. The loop that used to interleave deciding with
    // downloading is `run_pipelined` now, over this plan (E3).
    //
    // Issue 2099 — under `--sudo` that ask is INSTALLED here, before any
    // download, through the same code `--tool --sudo` and `--system --sudo` use;
    // the plan is then resolved again over what the probes answer after it.
    let inputs = PlanInputs {
        root: &root,
        host: &host,
        prefix_override: None,
        mode: Mode::Board,
    };
    let mut state = |k: &str| prereq_state(index, &prereqs, k, repo_root.as_deref(), offline);
    let plan = resolve_installing_system(
        &mut |asked| SessionPlan::resolve(index, &packages, &inputs, &mut state, asked),
        &ledger,
        args.sudo,
        args.dry_run,
        &prereqs,
        detect_package_manager(),
        &format!("nros setup {board} --sudo"),
        &mut run_install_command,
    )?;
    // issue 0374 — announce the source builds together, before the first fetch.
    warn_source_builds(&plan.source_builds(), &host);
    announce_system_ask(
        index,
        &plan.system,
        &ledger,
        &format!(
            "nros setup: {board}'s tools and sources need system package(s) this host is \
             missing — asked once, before any download (not fatal here: the tools still \
             install, and one that cannot load a library fails its smoke check):"
        ),
        // Under `--sudo` the install already ran; what is still asked is what
        // it could not answer, so re-running with it would change nothing.
        (!args.sudo).then_some(sudo_rerun),
    );
    let unavailable = plan.unavailable();
    if !args.dry_run && !unavailable.is_empty() {
        bail!(
            "nros setup: {} has no prebuilt for {host} and no source recipe (add one to the \
             index, or set up that host's toolchain manually) — refused before anything was \
             fetched",
            unavailable
                .iter()
                .map(|(n, v)| format!("{n} {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    // Issue 1304 — every board's runtime is compiled by cargo: Corrosion builds
    // `nros-c`/`nros-cpp` out of the SDK root at configure time, so a host with
    // no Rust toolchain cannot build anything this command provisions for. It is
    // ensured BEFORE `run_pipelined` because a `[source.*]` step inside the
    // pipeline may be a cargo build itself, and because the plan's output is
    // folded in plan order — this line belongs above it, not interleaved.
    let rust = crate::orchestration::rust_toolchain::ensure(index, &host, args.dry_run)
        .wrap_err("provision a Rust toolchain (every board's runtime is compiled by cargo)")?;
    eprintln!("  {:<22} {}", "rust", rust.line);
    // phase-517 W10 — and the target each board's images cross-compile for,
    // read off the board descriptors that provision through these keys: the
    // one fact `nros build`'s preflight refuses on, installed here instead.
    let mut needs = board_rust_needs(&workspace, ws, index, boards);
    // Issue 2326 — the components the index declares for the default toolchain
    // (`[rust.toolchain.<rustup's>].components`), which the bootstrap's
    // `--profile minimal` leaves out: `llvm-tools` is what the book's static
    // memory recipe and `scripts/nros-mem-report.py` read an image with, and
    // installing it here is what lets them work offline afterwards.
    needs.extend(default_toolchain_components(index));
    let needs = also_on_the_pinned_build_toolchain(needs, index);
    let line = crate::orchestration::rust_toolchain::ensure_needs(&needs, args.dry_run)
        .map_err(|e| eyre::eyre!("nros setup: {e}"))?;
    eprintln!("  {:<22} {line}", "rust target");

    // A dry run is refused too: it says what the real run would do.
    plan.refuse_moved_pins(Some(&lock_path))?;
    let lock = (!args.dry_run).then_some(lock_path.as_path());
    let jobs = Jobs::from_env(args.jobs)?;
    let mut report = run_pipelined(
        &plan,
        &workspace,
        shallow_override(args),
        args.dry_run,
        jobs,
    )
    .finish(lock)?;
    // Folded by `finish` in PLAN order, with the lock — never in the order the
    // installs happened to complete (RFC-0099 D7).
    let bin_dirs = std::mem::take(&mut report.bin_dirs);
    // Issue 2321 — the compiler is recorded beside the tools it builds with.
    if let Some(path) = lock {
        record_rust_in_lock(path)?;
    }

    if args.dry_run {
        eprintln!("(--dry-run: nothing installed)");
    } else {
        let installed = report.installed || rust.changed;
        // phase-447 C1 — BEFORE the `ready` line, because a set containing a
        // package that cannot run is not ready and must never say so. The lock
        // is already saved: those files are on disk whatever the probes say.
        report.conclude(index)?;
        if installed {
            eprintln!(
                "nros setup: {board} ready; locked in {}",
                lock_path.display()
            );
        } else {
            eprintln!("nros setup: {board} — all packages already present");
        }
    }

    // RFC-0048 §6 / phase-287 W5 — emit the CMakePreset for this board so
    // `nros init` + `cmake --preset <board>` cross-configure with no hand-set
    // toolchain. Best-effort: a failure here never fails provisioning. The store
    // bin dirs fold onto its PATH in PLAN order (RFC-0099 D7).
    if !args.dry_run {
        for (b, _) in boards {
            if let Err(e) = emit_board_cmake_preset(b, &workspace, ws, &bin_dirs) {
                eprintln!("nros setup: CMakePreset not written for {b}: {e:#}");
            }
        }
    }
    Ok(())
}

/// What rustup must add for the descriptors behind `boards` — every descriptor
/// whose [`setup_key`](crate::orchestration::board_descriptor::BoardDescriptor::setup_key)
/// is one of these index keys, through the preflight rule
/// ([`crate::builder::preflight::rust_need`]). No catalog under `sdk_root`
/// contributes none: the build's own preflight still names a missing need.
/// The default toolchain's declared components, as setup needs (issue 2326).
fn default_toolchain_components(
    index: &SdkIndex,
) -> Vec<(Option<String>, crate::builder::preflight::RustNeed)> {
    let Some(r) = index.rust.rustup.as_ref() else {
        return Vec::new();
    };
    let Some(t) = index.rust.toolchain.get(&r.toolchain) else {
        return Vec::new();
    };
    t.components
        .iter()
        .map(|c| {
            (
                None,
                crate::builder::preflight::RustNeed::Component(c.clone()),
            )
        })
        .collect()
}

/// phase-548 W9 — a need on "rustup's default" is ALSO installed on the pinned
/// build toolchain (`[rust.toolchain.<rustup's>].channel`, the root
/// `rust-toolchain.toml` pin). A CMake build outside this checkout runs the pin
/// whenever it is installed (issue 1914's `nros_pin_default_rust_toolchain`,
/// and the RISC-V toolchain file's rust-lld/llvm-ar lookup since W9), so a
/// component or target added only to a default that differs from it — a host
/// whose default is a bare `nightly` — was provisioned where no CMake build
/// looked. The default's row stays: a cargo-road project outside the checkout
/// still runs rustup's default. Where the two are one toolchain, `ensure_needs`
/// finds the second row installed and does nothing.
fn also_on_the_pinned_build_toolchain(
    needs: Vec<(Option<String>, crate::builder::preflight::RustNeed)>,
    index: &SdkIndex,
) -> Vec<(Option<String>, crate::builder::preflight::RustNeed)> {
    let Some(pin) = index
        .rust
        .rustup
        .as_ref()
        .and_then(|r| index.rust.toolchain.get(&r.toolchain))
        .map(|t| t.channel.clone())
    else {
        return needs;
    };
    let mut out = needs.clone();
    for (tc, n) in needs {
        if tc.is_none() {
            let row = (Some(pin.clone()), n);
            if !out.contains(&row) {
                out.push(row);
            }
        }
    }
    out
}

fn board_rust_needs(
    sdk_root: &Path,
    ws: Option<&Path>,
    index: &SdkIndex,
    boards: &[(String, Option<String>)],
) -> Vec<(Option<String>, crate::builder::preflight::RustNeed)> {
    use crate::orchestration::board_descriptor::Toolchain;
    let Ok(Some(catalog)) = setup_catalog(sdk_root, ws) else {
        return Vec::new();
    };
    let is_key = |k: &str| index.board.contains_key(k);
    let mut out = Vec::new();
    for d in catalog.descriptors() {
        let Some(key) = d.setup_key(&is_key) else {
            continue;
        };
        if !boards.iter().any(|(b, _)| *b == key) {
            continue;
        }
        // The channel the board BUILDS with: a build-std board's pinned nightly
        // (the index's `[rust.toolchain.nightly-pinned]`, the one Corrosion's
        // configure asks for), else rustup's default. The Xtensa `esp`
        // toolchain is espup's, not rustup's, and is left to it.
        let channel = match d.toolchain {
            Toolchain::Nightly => index
                .rust
                .toolchain
                .get("nightly-pinned")
                .map(|t| t.channel.clone()),
            Toolchain::Stable | Toolchain::Esp => None,
        };
        if d.toolchain == Toolchain::Esp {
            continue;
        }
        if let Some(n) = crate::builder::preflight::rust_need(d, Some(sdk_root)) {
            let row = (channel.clone(), n);
            if !out.contains(&row) {
                out.push(row);
            }
        }
        // Issue 2151 — a Zephyr board has no `target` (west picks the C
        // lane's), but a Rust image on it compiles for the triple
        // zephyr-lang-rust picks, which the board states. Installed whatever
        // the image language: one `rustup target add` is cheap, and a later
        // Rust image then builds without another setup.
        if let Some(z) = d.zephyr.as_ref() {
            let needs = z
                .rust_target_for_host()
                .map(crate::builder::preflight::RustNeed::Target)
                .into_iter()
                .chain(
                    z.rust_components
                        .iter()
                        .cloned()
                        .map(crate::builder::preflight::RustNeed::Component),
                );
            for n in needs {
                let row = (channel.clone(), n);
                if !out.contains(&row) {
                    out.push(row);
                }
            }
        }
        // Issue 2312 — and the pinned nightly a C/C++ image's runtime builds
        // with on an embedded Zephyr triple, whatever the descriptor's
        // `toolchain` says: that one names zephyr-lang-rust's channel.
        if let Some((nightly, needs)) =
            crate::builder::preflight::zephyr_runtime_needs(d, Some(sdk_root))
        {
            for n in needs {
                let row = (Some(nightly.clone()), n);
                if !out.contains(&row) {
                    out.push(row);
                }
            }
        }
    }
    out
}

/// Issue 2151 — the `[prereq.*]` keys among `keys` this host is missing, by
/// the probe `nros setup --check` runs. A key the index does not declare, or
/// whose probe cannot answer here, is never reported.
pub(crate) fn missing_prereqs(index: &SdkIndex, keys: &[String]) -> Vec<String> {
    let prereqs = index.prereqs();
    keys.iter()
        .filter(|k| {
            matches!(
                prereq_state(index, &prereqs, k, None, false),
                PrereqState::Missing
            )
        })
        .cloned()
        .collect()
}

/// Resolve the board's `[board.cmake] toolchain_file` and write
/// `~/.nros/presets/<board>.json`. Skips boards that have no preset shape (e.g.
/// Zephyr, which uses `west build`, not `cmake --preset`).
fn emit_board_cmake_preset(
    board: &str,
    workspace: &Path,
    ws: Option<&Path>,
    bin_dirs: &[PathBuf],
) -> Result<()> {
    use crate::orchestration::{
        board_descriptor::{BoardCatalog, PlatformKind},
        cmake_preset,
    };

    // Presets are `include`d from an arbitrary project dir, so every emitted path
    // must be absolute. Canonicalize the repo root (fall back to the given path if
    // it can't be resolved).
    let workspace_abs =
        std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let workspace = workspace_abs.as_path();

    let catalog = match setup_catalog(workspace, ws)? {
        Some(c) => c,
        None => {
            BoardCatalog::load(workspace).map_err(|e| eyre::eyre!("load board catalog: {e}"))?
        }
    };
    let Some(desc) = catalog.descriptors().iter().find(|d| d.answers_to(board)) else {
        // Not a board descriptor (tool-only setup, alias mismatch) — no preset.
        return Ok(());
    };

    let toolchain_abs = desc
        .cmake
        .as_ref()
        .map(|c| workspace.join(&c.toolchain_file));
    // Cross boards carry a toolchain file; host posix emits a toolchain-less
    // preset (just `nano_ros_ROOT`). Everything else (Zephyr, …) has no
    // `cmake --preset` flow — skip.
    let is_host = matches!(desc.platform, PlatformKind::Posix);
    if toolchain_abs.is_none() && !is_host {
        return Ok(());
    }

    let path =
        cmake_preset::emit_board_preset(board, workspace, toolchain_abs.as_deref(), bin_dirs)?;
    eprintln!("nros setup: wrote CMakePreset {}", path.display());
    Ok(())
}

/// Verify the consumer's Zephyr checkout matches the board's declared
/// `zephyr_line` (major.minor), reading `<ws>/zephyr/VERSION`. Hard-errors on a
/// mismatch: the line-specific patch set (`patches/<line>.sh`) and nano-ros's
/// platform-zephyr code target that exact Zephyr API, so applying them to a
/// different line drifts silently into deep compile errors (issue 0054). A
/// missing/unparseable VERSION is a warning, not a hard stop (don't block an
/// unusual-but-valid layout).
const ZEPHYR_WS_FLAG: &str = "--zephyr-workspace";

/// The Zephyr workspace `nros setup board` patches, and what named it.
///
/// Issue 3005 -- `nros build` finds the project's workspace on its own, and
/// this verb, the one a user runs first, required the flag. It now asks
/// `nros build`'s own ladder (`build::zephyr_base_rung_with`, ONE resolver,
/// so the two cannot drift): `--zephyr-workspace`, `$ZEPHYR_BASE`,
/// `$NROS_ZEPHYR_WORKSPACE`, then the west workspace `cwd` is in. The
/// ladder's last rung, `Fallback` (the store's workspace, or a tree beside
/// the nano-ros checkout), is refused here: this verb writes the patch set
/// into what it resolves, and those trees are not the user's to patch. With
/// no rung the user's own, it refuses, naming the flag.
fn board_setup_zephyr_workspace(
    flag: Option<&Path>,
    zephyr_base: Option<std::ffi::OsString>,
    nros_workspace: Option<std::ffi::OsString>,
    cwd: &Path,
) -> Result<(PathBuf, &'static str)> {
    use crate::cmd::build::ZephyrRung;
    let base_named = zephyr_base
        .as_deref()
        .is_some_and(|b| !b.is_empty() && Path::new(b).is_dir());
    // No store workspace is passed, and `Fallback` is refused below, so the
    // line only steers rungs this verb never takes.
    let found = crate::cmd::build::zephyr_base_rung_with(
        flag,
        zephyr_base,
        nros_workspace,
        None,
        "3.7",
        cwd,
    );
    let (zephyr, label) = match found {
        Some((z, ZephyrRung::Named)) => (
            z,
            if flag.is_some() {
                ZEPHYR_WS_FLAG
            } else if base_named {
                "$ZEPHYR_BASE"
            } else {
                "$NROS_ZEPHYR_WORKSPACE"
            },
        ),
        Some((z, ZephyrRung::Project { .. })) => (z, "the west workspace this directory is in"),
        Some((_, ZephyrRung::Fallback)) | None => {
            // A flag or `$NROS_ZEPHYR_WORKSPACE` naming a tree with no
            // `zephyr/` yet resolves to nothing; say so on the value given.
            if let Some(f) = flag {
                return Ok((f.to_path_buf(), ZEPHYR_WS_FLAG));
            }
            bail!(
                "nros setup board: no Zephyr workspace to patch. Pass --zephyr-workspace <dir> \
                 (the west topdir holding `zephyr/` and `modules/`), set \
                 $NROS_ZEPHYR_WORKSPACE, or run this from inside that west workspace."
            )
        }
    };
    let ws = zephyr.parent().map(Path::to_path_buf).unwrap_or(zephyr);
    Ok((ws, label))
}

/// The directory under the workspace that holds the line's manifest, as west's
/// manifest repository. `self: path:` in both line manifests says `nros`.
const ZEPHYR_MANIFEST_PROJECT_DIR: &str = "nros";

// Issue 3085.
/// What `nros setup board --init` does to a workspace.
#[derive(Debug, PartialEq, Eq)]
enum ZephyrWsInit {
    /// `zephyr/` is there: nothing is fetched; the line check that follows
    /// still runs.
    Present,
    /// `.west/` is there and `zephyr/` is not: `west update` completes it.
    Update,
    /// No west workspace yet: `west init -l` from the line's manifest, then
    /// `west update`.
    Create,
}

/// Decide what `--init` does for `zephyr_line` at `ws`, and name the line's
/// manifest file. Reads only the workspace, so it refuses a workspace made for
/// another line before anything is fetched.
fn zephyr_ws_init_plan(ws: &Path, zephyr_line: &str) -> Result<(ZephyrWsInit, &'static str)> {
    use crate::orchestration::sdk_index::ZEPHYR_MANIFEST_LINES;
    let Some(&(_, manifest)) = ZEPHYR_MANIFEST_LINES
        .iter()
        .find(|(line, _)| *line == zephyr_line)
    else {
        let known: Vec<&str> = ZEPHYR_MANIFEST_LINES.iter().map(|(l, _)| *l).collect();
        bail!(
            "nros setup board --init: nano-ros carries no west manifest for Zephyr \
             {zephyr_line} (lines: {}).",
            known.join(", ")
        );
    };
    if ws.join("zephyr").is_dir() {
        return Ok((ZephyrWsInit::Present, manifest));
    }
    if ws.join(".west").is_dir() {
        let config = std::fs::read_to_string(ws.join(".west").join("config")).unwrap_or_default();
        let file = crate::cmd::build::west_config_value(&config, "manifest", "file")
            .unwrap_or_else(|| "west.yml".to_string());
        // Only nano-ros's own line manifests say which line they are; a user's
        // own manifest is updated, and the line check after the fetch reads
        // what it brought.
        if let Some((other, _)) = ZEPHYR_MANIFEST_LINES
            .iter()
            .find(|(line, f)| *f == file && *line != zephyr_line)
        {
            bail!(
                "nros setup board --init: the west workspace {} was created from `{file}`, \
                 nano-ros's Zephyr {other} manifest, but this board declares Zephyr \
                 {zephyr_line}. Nothing was fetched. Pass a different --zephyr-workspace \
                 directory for the {zephyr_line} line.",
                ws.display()
            );
        }
        return Ok((ZephyrWsInit::Update, manifest));
    }
    Ok((ZephyrWsInit::Create, manifest))
}

/// Run one step of `--init`, with the user's terminal, failing on a non-zero
/// exit. A missing `west` is named, not reported as an OS error.
fn run_init_step(cmd: &mut std::process::Command, what: &str) -> Result<()> {
    eprintln!("      $ {what}");
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
            "nros setup board --init: `{what}` could not start: its program is not on \
             PATH. West is Zephyr's own tool: install it with `pip install west`."
        ),
        Err(e) => return Err(eyre::eyre!("nros setup board --init: run `{what}`: {e}")),
    };
    if !status.success() {
        bail!("nros setup board --init: `{what}` failed ({status})");
    }
    Ok(())
}

// Issue 3085.
/// `nros setup board --init`: create or complete the west
/// workspace at `ws` on `zephyr_line`, the same steps `scripts/zephyr/setup.sh`
/// takes on a checkout. The manifest is the SDK root's own line manifest, so
/// the pins have one source. Returns whether `zephyr/` is there afterwards
/// (`false` only on a dry run that would have fetched it).
fn init_zephyr_workspace(root: &Path, ws: &Path, zephyr_line: &str, dry_run: bool) -> Result<bool> {
    let (plan, manifest) = zephyr_ws_init_plan(ws, zephyr_line)?;
    let update = || {
        run_init_step(
            crate::builder::handoff::build_tool_command("west")
                .arg("update")
                .current_dir(ws),
            "west update",
        )
    };
    match plan {
        ZephyrWsInit::Present => {
            eprintln!(
                "  (init) {} already holds zephyr/: nothing to fetch",
                ws.display()
            );
            Ok(true)
        }
        ZephyrWsInit::Update => {
            eprintln!(
                "  (init) {} is a west workspace with no zephyr/ yet: west update",
                ws.display()
            );
            if dry_run {
                return Ok(false);
            }
            update()?;
            Ok(true)
        }
        ZephyrWsInit::Create => {
            let src = root.join(manifest);
            if !src.is_file() {
                bail!(
                    "nros setup board --init: this nano-ros carries no {manifest} at {} \
                     (the Zephyr {zephyr_line} manifest). A release older than this \
                     option does not ship it.",
                    src.display()
                );
            }
            let project = ws.join(ZEPHYR_MANIFEST_PROJECT_DIR);
            let preflight = root.join("scripts/zephyr/line-preflight.sh");
            eprintln!(
                "  (init) new west workspace at {} on Zephyr {zephyr_line}, from {}",
                ws.display(),
                src.display()
            );
            if dry_run {
                eprintln!(
                    "      would copy {manifest} to {}, check the line's host \
                     preconditions, then `west init -l --mf {manifest}` and `west update`",
                    project.display()
                );
                return Ok(false);
            }
            std::fs::create_dir_all(&project)
                .wrap_err_with(|| format!("create {}", project.display()))?;
            std::fs::copy(&src, project.join(manifest))
                .wrap_err_with(|| format!("copy {} into {}", src.display(), project.display()))?;
            // The line's host preconditions (the 4.4 line's Python 3.12 venv)
            // need nothing from the fetch, so they are checked before it.
            run_init_step(
                crate::builder::handoff::build_tool_command("bash")
                    .arg(&preflight)
                    .arg(manifest)
                    .arg(ws),
                &format!("bash {} {manifest} {}", preflight.display(), ws.display()),
            )?;
            run_init_step(
                crate::builder::handoff::build_tool_command("west")
                    .args(["init", "-l", "--mf", manifest])
                    .arg(&project)
                    .current_dir(ws),
                &format!("west init -l --mf {manifest} {}", project.display()),
            )?;
            update()?;
            Ok(true)
        }
    }
}

fn verify_zephyr_line(zephyr_ws: &Path, zephyr_line: &str) -> Result<()> {
    let version_file = zephyr_ws.join("zephyr").join("VERSION");
    let text = match std::fs::read_to_string(&version_file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "  warning: cannot read {} ({e}) — skipping Zephyr-line check \
                 (board declares {zephyr_line}).",
                version_file.display()
            );
            return Ok(());
        }
    };
    let field = |key: &str| -> Option<String> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let (Some(major), Some(minor)) = (field("VERSION_MAJOR"), field("VERSION_MINOR")) else {
        eprintln!(
            "  warning: {} has no VERSION_MAJOR/MINOR — skipping Zephyr-line check.",
            version_file.display()
        );
        return Ok(());
    };
    let actual = format!("{major}.{minor}");
    if actual != zephyr_line {
        bail!(
            "nros setup board: consumer Zephyr is v{actual} but this board declares \
             zephyr_line={zephyr_line}. The {zephyr_line} patch set and nano-ros's \
             platform-zephyr code target the {zephyr_line} API; provisioning v{actual} \
             would drift into deep compile errors. Pin the consumer's zephyr to the \
             {zephyr_line} line (west.yml revision / submodule) and re-run."
        );
    }
    eprintln!("  zephyr check: consumer is v{actual} — matches board line {zephyr_line}");
    Ok(())
}

/// `nros setup board <name> --zephyr-workspace <dir>` (Phase 215.J.2).
///
/// Provisions a DOWNSTREAM Zephyr consumer's tree for a nano-ros board, driven
/// entirely by the board's provisioning contract (`board.cmake` /
/// `[package.metadata.nros.board]` — Phase 215.J.1). Reuses the existing
/// index-driven `--source` fetch + the workspace-parameterized patch scripts
/// (`scripts/zephyr/patches/<line>.sh $WORKSPACE`); no consumer-side
/// duplication, no forked index logic. Idempotent: source provisioning skips
/// when present, the patch scripts self-detect prior application, and
/// `rustup target add` is a no-op when installed.
fn run_board(args: BoardSetupArgs) -> Result<()> {
    // 1. Resolve the nano-ros workspace root (board crate + scripts + index).
    // phase-517 W2 — the same ladder `nros board` reads the catalog through,
    // so the installed track needs no `--workspace`.
    let root = crate::cmd::board::catalog_root(args.workspace)
        .wrap_err("nros setup board: could not locate the nano-ros SDK root")?;

    // 2. Validate the consumer's Zephyr workspace.
    //
    //    ABSOLUTE before anything else sees it. The patch set `cd`s to the SDK
    //    root before it reads its argument, so a relative `--zephyr-workspace .`
    //    used to resolve against the SDK root rather than the caller's cwd and
    //    fail as "doesn't look like a Zephyr workspace" over a workspace that
    //    was fine. The scripts resolve their argument too; this side makes the
    //    path every later step prints and passes the one the user meant.
    let cwd =
        std::env::current_dir().wrap_err("nros setup board: resolve the current directory")?;
    let (named, rung) = board_setup_zephyr_workspace(
        args.zephyr_workspace.as_deref(),
        std::env::var_os("ZEPHYR_BASE"),
        std::env::var_os("NROS_ZEPHYR_WORKSPACE"),
        &cwd,
    )?;
    let zephyr_ws = &std::path::absolute(&named).wrap_err_with(|| {
        format!(
            "nros setup board: resolve the Zephyr workspace `{}`",
            named.display()
        )
    })?;
    if rung != ZEPHYR_WS_FLAG {
        eprintln!(
            "nros setup board: Zephyr workspace {} (from {rung})",
            zephyr_ws.display()
        );
    }
    // 3. Read the board's provisioning contract.
    //
    //    RFC-0064 R5 D6 — from the DESCRIPTOR, resolved through the board
    //    catalog by name. It used to come from ~~`load_provisioning_contract`~~,
    //    which read `[package.metadata.nros.board]` if a Cargo.toml carried one
    //    and fell back to parsing `board.cmake`: two faces of the same facts,
    //    one of which had zero producers in the whole tree.
    //
    //    #6094 -- through the catalog `nros build` reads for the workspace the
    //    current directory is in, so a board package that workspace carries
    //    resolves here too.
    let catalog = match setup_catalog(&root, Some(&cwd))? {
        Some(c) => c,
        None => crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .map_err(|e| eyre::eyre!("load board catalog: {e}"))?,
    };
    let board = catalog
        .descriptors()
        .iter()
        .find(|d| d.answers_to(&args.name))
        .ok_or_else(|| {
            eyre::eyre!(
                "nros setup board: no board named `{}` (`nros board list` \
                 enumerates the known boards)",
                args.name
            )
        })?;
    let meta = board.provisioning.clone().unwrap_or_default();
    let Some(zephyr_line) = meta.zephyr_line.as_deref() else {
        bail!(
            "nros setup board: `{}` has no `zephyr_line` in its `[board.provisioning]` \
             block — it is not a Zephyr consumer board (nothing to provision). \
             Non-Zephyr boards are consumed via cargo path-deps, not `nros setup board`.",
            args.name
        );
    };

    // Issue 3085 -- `--init` creates (or completes) the west workspace from the
    // line's own manifest. It runs after the line is known and before the
    // tree is required, so the line is the board's, never the user's guess.
    if args.init {
        let fetched = init_zephyr_workspace(&root, zephyr_ws, zephyr_line, args.dry_run)?;
        if args.dry_run && !fetched {
            eprintln!(
                "  (--dry-run: the remaining steps need the fetched tree; re-run without \
                 --dry-run)"
            );
            return Ok(());
        }
    }
    if !zephyr_ws.join("zephyr").is_dir() {
        bail!(
            "nros setup board: --zephyr-workspace `{}` does not look like a Zephyr \
             workspace (no `zephyr/` subdir). Point it at the consumer's west \
             topdir (the tree containing `zephyr/` + `modules/`), or add --init to \
             create one on the board's Zephyr line.",
            zephyr_ws.display()
        );
    }

    // Verify the consumer's Zephyr matches the board's declared line BEFORE
    // touching the tree — the line-specific patch set + nano-ros's
    // platform-zephyr code target that exact Zephyr API, so a mismatched
    // checkout drifts silently into deep compile errors (issue 0054).
    verify_zephyr_line(zephyr_ws, zephyr_line)?;

    eprintln!(
        "nros setup board {}: provisioning consumer Zephyr tree at {}",
        args.name,
        zephyr_ws.display()
    );
    eprintln!(
        "  contract: zephyr_line={zephyr_line}, requires_rust={}, rmw_source={}, rust_targets=[{}]",
        !meta.rust_targets.is_empty(),
        meta.rmw_source.as_deref().unwrap_or("-"),
        meta.rust_targets.join(", "),
    );

    // (a) Fetch the board's RMW source — index-driven, into nano-ros's own
    //     tree (the consumer links it via `nano_ros_use_board()` /
    //     `add_subdirectory(packages/rmw/cyclonedds/...)`), same as `just zephyr setup`.
    if let Some(rmw_source) = meta.rmw_source.as_deref() {
        let index_path = if args.index.is_absolute() {
            args.index.clone()
        } else {
            root.join(&args.index)
        };
        eprintln!("  (a) RMW source: nros setup --source {rmw_source}");
        if args.dry_run {
            eprintln!("      (--dry-run: skipped)");
        } else {
            let index = SdkIndex::load(&index_path)
                .wrap_err_with(|| format!("load SDK index from {}", index_path.display()))?;
            provision_named_sources(
                &index,
                &index_path,
                std::slice::from_ref(&rmw_source.to_string()),
                false,
                None,
            )?;
        }
    }

    // (a2) The board's index tools (`[board.provisioning] tools`), installed
    //      through the index. A tool with no dist for this host warns.
    if !meta.tools.is_empty() {
        let tools_index_path = if args.index.is_absolute() {
            args.index.clone()
        } else {
            root.join(&args.index)
        };
        eprintln!("  (a2) board tools: {}", meta.tools.join(", "));
        if args.dry_run {
            for tool in &meta.tools {
                eprintln!("      nros setup --tool {tool}  (--dry-run: skipped)");
            }
        } else if !meta.tools.is_empty() {
            // phase-447 E1/E2 — ONE plan for the board's tools: one index read,
            // one system ask for their union, one lock write. This loaded the
            // index and wrote the lock once PER TOOL.
            let index = SdkIndex::load(&tools_index_path)
                .wrap_err_with(|| format!("load SDK index from {}", tools_index_path.display()))?;
            let names: Vec<&str> = meta.tools.iter().map(String::as_str).collect();
            // A tool with no dist for this host is a WARNING, not a failure:
            // a developer on another host can still provision the rest of the
            // tree and build the image -- they just cannot run it here.
            // Failing would deny them the build too. The plan collects per
            // tool, so one that cannot install does not stop the others, and
            // the error names each.
            if let Err(e) = Jobs::from_env(None)
                .and_then(|jobs| install_tools(&index, &names, None, false, false, jobs))
            {
                eprintln!("      WARNING: board tool(s) not installed: {e:#}");
                eprintln!("      The board's other provisioning steps continue.");
            }
        }
    }

    // (a3) Issue 2802 -- a board that runs on the Arm FVP. The model is
    //      USER-PROVIDED: nano-ros does not download or distribute it. Say
    //      so, and say whether it is found and through which setting. This
    //      step never fails and never downloads: a consumer's bootstrap runs
    //      this command on hosts with and without the model.
    if crate::cmd::arm_fvp::descriptor_runs_on_fvp(board) {
        let found = crate::cmd::arm_fvp::locate(&crate::cmd::arm_fvp::FvpEnv::from_process());
        eprintln!("  (a3) Arm FVP: user-provided (nano-ros does not install it)");
        eprintln!("      {}", crate::cmd::arm_fvp::status_line(&found));
    }

    // (b) Apply the zephyr-line patch set to the CONSUMER's tree. The patch
    //     scripts already take the workspace dir as $1.
    let patch_script = root
        .join("scripts")
        .join("zephyr")
        .join("patches")
        .join(format!("{zephyr_line}.sh"));
    if !patch_script.is_file() {
        bail!(
            "nros setup board: no patch set for Zephyr line `{zephyr_line}` at {} \
             (add scripts/zephyr/patches/{zephyr_line}.sh — see patches/README.md)",
            patch_script.display()
        );
    }
    eprintln!(
        "  (b) zephyr patches: bash {} {}",
        patch_script.display(),
        zephyr_ws.display()
    );
    if !args.dry_run {
        // Issue 3090 -- applied through the one helper, which records the
        // set's digest in the workspace so `nros build` can tell when a newer
        // release ships a different one.
        let rec = crate::orchestration::zephyr_patchset::apply(
            &root,
            zephyr_ws,
            zephyr_line,
            &crate::cmd::version::release_version(),
        )
        .map_err(|e| eyre::eyre!("nros setup board: {e:#}"))?;
        eprintln!(
            "  (b) recorded patch set {} in {}",
            rec.digest,
            zephyr_ws
                .join(crate::orchestration::zephyr_patchset::RECORD_FILE)
                .display()
        );
    }

    // (c) rustup target add: the targets the board needs, then the one a Rust
    //     image on it compiles for (`[board.zephyr] rust_target`, the triple
    //     `nros build`'s preflight asks for). Issue 2185 -- the generic
    //     `zephyr` board states the second one only, and as a template
    //     (`{host_arch}-unknown-none`), because native_sim's triple follows
    //     the build host; it is resolved here, never written down.
    let (rust_targets, image_target) = board_rust_targets(
        &meta.rust_targets,
        board
            .zephyr
            .as_ref()
            .and_then(crate::orchestration::board_descriptor::BoardZephyr::rust_target_for_host),
        crate::builder::zephyr::lang_rust_module_dir(zephyr_ws)
            .join("Kconfig")
            .is_file(),
    );
    if !rust_targets.is_empty() {
        eprintln!(
            "  (c) rust targets: rustup target add {}",
            rust_targets.join(" ")
        );
        if !args.dry_run {
            for target in &rust_targets {
                // Issue 2288 -- onto the toolchain the checkout pins, which is
                // the one its builds use; a bare `rustup` added it to whatever
                // the caller's cwd resolved to.
                let spawned = crate::builder::preflight::rustup_in(&root)
                    .args(["target", "add", target])
                    .status();
                // The image target is not the BOARD's requirement: a host with
                // no rustup builds C images on this board, and `nros build`
                // names the target when a Rust image needs it.
                let status = match spawned {
                    Err(e) if image_target.as_ref() == Some(target) => {
                        eprintln!(
                            "      note: no rustup ({e}); a Rust image on `{}` needs \
                             `rustup target add {target}`",
                            args.name
                        );
                        continue;
                    }
                    other => other.wrap_err("spawn rustup (is it on PATH?)")?,
                };
                if !status.success() {
                    bail!("nros setup board: `rustup target add {target}` failed ({status})");
                }
            }
        }
    }

    // (c2) Issue 2312 -- the pinned nightly the board's C/C++ runtime builds
    //      with (`-Z build-std` on an embedded triple), plus `rust-src`,
    //      `rustfmt` and the triple on it. Installed here because nothing else
    //      does: the descriptor's `toolchain` names zephyr-lang-rust's channel,
    //      and rustup's auto-install inside the cmake build was the only
    //      provisioner, and a partial one stopped the build.
    if let Some((nightly, needs)) =
        crate::builder::preflight::zephyr_runtime_needs(board, Some(&root))
    {
        eprintln!("  (c2) {}", zephyr_runtime_plan(&nightly, &needs));
        let rows: Vec<_> = needs
            .into_iter()
            .map(|n| (Some(nightly.clone()), n))
            .collect();
        if args.dry_run {
            eprintln!("      (--dry-run: skipped)");
        } else {
            let line = crate::orchestration::rust_toolchain::ensure_needs(&rows, false)
                .map_err(|e| eyre::eyre!("nros setup board: {e}"))?;
            eprintln!("      {line}");
        }
    }

    // (d) Ensure the zephyr-lang-rust module is in the consumer's tree. The
    //     fetch is west's: we verify and print the `projects:` entry to add
    //     (issue 2358), and never edit the consumer's manifest.
    if !meta.rust_targets.is_empty() {
        ensure_lang_rust_module(&root, zephyr_line, zephyr_ws);
    }

    if args.dry_run {
        eprintln!(
            "nros setup board {}: (--dry-run: nothing changed)",
            args.name
        );
    } else {
        eprintln!(
            "nros setup board {}: consumer Zephyr tree provisioned",
            args.name
        );
    }
    Ok(())
}

/// Issue 2312 -- step (c2)'s plan line: the rustup command that installs the
/// runtime nightly with everything on it, which is what `ensure_needs` does.
fn zephyr_runtime_plan(nightly: &str, needs: &[crate::builder::preflight::RustNeed]) -> String {
    use crate::builder::preflight::RustNeed;
    let components: Vec<&str> = needs
        .iter()
        .filter_map(|n| match n {
            RustNeed::Component(c) => Some(c.as_str()),
            RustNeed::Target(_) => None,
        })
        .collect();
    let targets: Vec<&str> = needs
        .iter()
        .filter_map(|n| match n {
            RustNeed::Target(t) => Some(t.as_str()),
            RustNeed::Component(_) => None,
        })
        .collect();
    format!(
        "runtime nightly: rustup toolchain install {nightly} --profile minimal \
         --component {} --target {}",
        components.join(","),
        targets.join(",")
    )
}

/// The targets `nros setup board` adds, and which of them is the image target
/// (issue 2185): the board's `[board.provisioning] rust_targets`, then the
/// triple a Rust image on it compiles for, when the workspace holds
/// zephyr-lang-rust and the list does not already name it. A workspace with no
/// zephyr-lang-rust builds no Rust image (a C-only workspace, as
/// `zephyr-west-app.md` allows), so it needs no target for one.
fn board_rust_targets(
    board_targets: &[String],
    image_target: Option<String>,
    has_lang_rust: bool,
) -> (Vec<String>, Option<String>) {
    let mut all = board_targets.to_vec();
    let image = image_target.filter(|t| has_lang_rust && !all.contains(t));
    all.extend(image.clone());
    (all, image)
}

/// Phase 215.J.2 step (d) — verify the `zephyr-lang-rust` module is present in
/// the consumer's tree, and print how to add it when it is not. Never mutates
/// the consumer's west manifest — the consumer keeps manifest authority.
///
/// Issue 2358 — the hint used to name the board's `west-downstream.yml` by an
/// absolute `self: import: file:` path. That file existed for one board, and
/// west 1.x refuses an absolute import path as malformed, so no Rust user
/// following it could add the module. It now prints a `projects:` entry at the
/// revision nano-ros pins for the board's Zephyr line.
fn ensure_lang_rust_module(nano_ros_root: &Path, zephyr_line: &str, zephyr_ws: &Path) {
    let module = crate::builder::zephyr::lang_rust_module_dir(zephyr_ws);
    if module.join("Kconfig").is_file() {
        eprintln!("  (d) zephyr-lang-rust: present at {}", module.display());
        return;
    }
    let remedy = crate::builder::zephyr::lang_rust_module_remedy(nano_ros_root, zephyr_line);
    eprintln!(
        "  (d) zephyr-lang-rust: MISSING at {}.\n      To build Rust images here, {remedy}",
        module.display()
    );
}

/// Install the named tools as ONE plan — `nros setup --tool a --tool b …`
/// (phase-447 E1/E2). `prefix_override` (from `--prefix`, one tool only) places
/// a tool outside the shared store — e.g. `build/qemu`, where the test harness
/// already reads — and such a placement is workspace-local, so the lock does not
/// track it.
///
/// Every name is resolved before anything is fetched, so a typo in the third
/// `--tool` fails before the first one downloads; the tools' declared system
/// deps are asked for ONCE, as a union; the lock is written once.
///
/// phase-327 W4 (issue 0368 F3) — a tool's `[tool.<name>] system = [..]` is a
/// dist's RUNTIME libs (libslirp) or a source recipe's BUILD deps (glib for
/// qemu's meson). Probed BEFORE any work, so the failure surface is "install
/// these packages" rather than a bare loader error out of a later smoke check —
/// or a dead configure 40 minutes into a source build. A tool whose deps are
/// missing is not installed; the tools beside it still are.
///
/// issue 1038 — `--sudo` INSTALLS them, exactly as it does for `--system`: one
/// command for the union, run once, before anything downloads. Without it the
/// command is printed and never run — installing system packages behind
/// someone's back is not a thing a build tool does uninvited.
fn install_tools(
    index: &SdkIndex,
    names: &[&str],
    prefix_override: Option<&Path>,
    dry_run: bool,
    run_sudo: bool,
    jobs: Jobs,
) -> Result<()> {
    let host = host_key();
    let root = store_root();
    let prereqs = index.prereqs();
    let offline = std::env::var_os("NROS_OFFLINE").is_some();
    let ledger = SessionLedger::from_env();
    let inputs = PlanInputs {
        root: &root,
        host: &host,
        prefix_override,
        mode: Mode::Tools,
    };
    let mut state = |k: &str| prereq_state(index, &prereqs, k, None, offline);
    let plan = resolve_installing_system(
        &mut |asked| SessionPlan::resolve(index, names, &inputs, &mut state, asked),
        &ledger,
        run_sudo,
        dry_run,
        &prereqs,
        detect_package_manager(),
        "nros setup --tool --sudo",
        &mut run_install_command,
    )?;
    warn_source_builds(&plan.source_builds(), &host);
    let rerun: Vec<&str> = names.iter().flat_map(|n| ["--tool", n]).collect();
    announce_system_ask(
        index,
        &plan.system,
        &ledger,
        "nros setup --tool: system package(s) this host is missing — asked once, before any \
         download; a tool that needs them is not installed (declared as [tool.<name>] \
         system = [..]):",
        Some(&sudo_rerun_line(&rerun)),
    );

    let lock_path = project_lock_path();
    plan.refuse_moved_pins(Some(&lock_path))?;
    let report =
        run_pipelined(&plan, Path::new("."), None, dry_run, jobs).finish(Some(&lock_path))?;
    if dry_run {
        eprintln!("(--dry-run: nothing installed)");
        return Ok(());
    }
    // Issue 1262 — SAY which file. The board path has printed "locked in <path>"
    // all along; `--tool` printed nothing, so the lock landing in the wrong
    // directory (or not at all, for a tool already in the store) was invisible
    // to the one person who could have noticed.
    if report.lock_written {
        eprintln!("nros setup --tool: locked in {}", lock_path.display());
    }
    report.conclude(index)
}

/// Print one plan's system-package ask and record it in the session ledger —
/// the one way an ask reaches the user from an install path (issue 1274).
fn announce_system_ask(
    index: &SdkIndex,
    ask: &session::SystemAsk,
    ledger: &SessionLedger,
    headline: &str,
    sudo_rerun: Option<&str>,
) {
    let ctx = crate::orchestration::sdk_index::PrereqContext::from_env();
    let text = ask.render(
        &index.prereqs(),
        detect_package_manager(),
        &ctx,
        headline,
        sudo_rerun,
    );
    if !text.is_empty() {
        eprint!("{text}");
    }
    ledger.record(ask.asked_keys());
}

/// Provision one or more `[source.*]` packages by name (`nros setup --source
/// <name> …`) — the index-driven replacement for inline `git submodule update
/// <path>` in the `just <module> setup` recipes (Phase 195.B; mirrors what
/// 187.6 did for `qemu`/`zenohd` via `--tool`). The index is the SSOT: `dest`,
/// `ref`, and `submodule` all come from data.
fn provision_named_sources(
    index: &SdkIndex,
    index_path: &Path,
    names: &[String],
    dry_run: bool,
    shallow_override: Option<bool>,
) -> Result<()> {
    let workspace = index_workspace(index_path);
    for name in names {
        let src = index
            .source
            .get(name.as_str())
            .ok_or_else(|| eyre::eyre!("nros setup --source: no [source.{name}] in the index"))?;
        let disp = provision_source(name, src, &workspace, dry_run, shallow_override)
            .wrap_err_with(|| format!("provision source {name}"))?;
        eprintln!(
            "nros setup --source {name}: {}",
            describe_source(name, src, &workspace, &disp)
        );
    }
    Ok(())
}

/// #0390 — is a `[source.*]` provisioned on disk? An uninitialised submodule is
/// an absent or EMPTY directory; a provisioned one has entries. `dest` is
/// workspace-relative.
fn source_present(
    name: &str,
    src: &crate::orchestration::sdk_index::SourcePackage,
    workspace: &Path,
) -> bool {
    crate::orchestration::sdk_store::source_dir_of(name, src, workspace)
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|mut d| d.next().is_some())
        .unwrap_or(false)
}

/// A build-stage source is present when the build will FIND it — asked of the
/// one location ladder every build reads (`nros locate`), not only of the place
/// `nros setup --source` would provision it. The two differ for a
/// `location = "store"` row checked out in the repo: a contributor editing that
/// checkout (the local-edit rung, which outranks the store) has a tree every
/// build uses, while the store copy for the ref may not exist at all — for an
/// unpublished commit it cannot. Asking only the store reported that tree
/// MISSING and refused `build-test-fixtures` on the workflow the index row
/// itself documents (phase-508).
fn build_source_present(
    index: &SdkIndex,
    name: &str,
    src: &crate::orchestration::sdk_index::SourcePackage,
    workspace: &Path,
) -> bool {
    source_present(name, src, workspace)
        || super::locate::locate_answer(index, workspace, name, None)
            .ok()
            .and_then(|a| std::fs::read_dir(&a.path).ok())
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
}

/// RFC-0097 D12 — what a TARGET BUILD will need that no board provisions.
///
/// `nros setup <board>` resolves a board's `[tool.*]`/`[source.*]` slice and
/// the chosen RMW's. `rosidl` rides `[rmw.cyclonedds]`, and the rmw defaults to
/// zenoh, so a plain board setup never reaches it — which is why a host with no
/// ROS first learned about it from a cyclone msg→IDL step failing mid-build.
/// The failure text there names the remedy correctly; the TIMING is what D12
/// fixes, by asking the question at `--check` time instead.
///
/// Presence is an OR over TWO rungs, and both are needed:
///
/// * the provisioned copy is populated — the answer `nros setup --source
///   <name>` produces, and the only one that holds on a host with no ROS. WHERE
///   that is comes from `source_dir_of`, never from `dest` directly: phase-440
///   moved `rosidl` to `location = "store"` and removed its `dest`, so a probe
///   that read the authored path would report the one build-stage source we
///   have as permanently MISSING;
/// * the entry's own `check` probe answers Present — a host that has the thing
///   from somewhere else entirely (ROS sourced, an explicit override). Without
///   this rung, `--check` would report MISSING and EXIT NONZERO on a correctly
///   configured host, which is worse than not reporting at all.
///
/// Returned rather than printed so the selection is unit-testable — the same
/// split `SessionPlan::source_builds` uses for issue 0374's reason.
fn build_stage_report(index: &SdkIndex, workspace: &Path) -> Vec<(String, ProbeResult, String)> {
    index
        .source
        .iter()
        .filter(|(_, src)| src.build_stage)
        .map(|(name, src)| {
            let present = build_source_present(index, name, src, workspace)
                || run_probe(src.check.as_ref()) == ProbeResult::Present;
            let state = if present {
                ProbeResult::Present
            } else {
                ProbeResult::Missing
            };
            (name.clone(), state, format!("nros setup --source {name}"))
        })
        .collect()
}

/// GitHub #7284 -- fetch `checkout`'s root workspace crates into the cargo
/// cache. A gate that reads the crate graph offline (`cargo metadata
/// --offline`, `required-features-reachable`) needs them, and a cache baked
/// into a CI image goes stale the day the lock moves past it; this runs
/// against the CURRENT lock. `--locked`: provisioning never moves a lock.
fn run_crates(checkout: &Path, dry_run: bool) -> Result<()> {
    // The index's parent is `""` when the index was named relative to the
    // working directory; an empty `current_dir` cannot be spawned in.
    let checkout = if checkout.as_os_str().is_empty() {
        Path::new(".")
    } else {
        checkout
    };
    let checkout = &std::fs::canonicalize(checkout).unwrap_or_else(|_| checkout.to_path_buf());
    let manifest = checkout.join("Cargo.toml");
    if !manifest.is_file() {
        bail!(
            "nros setup --crates: {} has no Cargo.toml, so there is no workspace to fetch",
            checkout.display()
        );
    }
    let manifest_arg = manifest.to_string_lossy().into_owned();
    let argv = [
        "cargo",
        "fetch",
        "--locked",
        "--manifest-path",
        manifest_arg.as_str(),
    ];
    if dry_run {
        println!(
            "nros setup --crates (dry run): would run `{}`",
            argv.join(" ")
        );
        return Ok(());
    }
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]).current_dir(checkout);
    crate::orchestration::sdk_store::run_fetch(&argv, cmd).wrap_err_with(|| {
        format!(
            "nros setup --crates: could not fetch the crates of {}; a build or gate \
             that reads its crate graph offline will refuse until this succeeds",
            manifest.display()
        )
    })?;
    println!(
        "  [OK]      crates of {} in the cargo cache",
        manifest.display()
    );
    fetch_git_refs(checkout)
}

/// GitHub #7550 -- resolve each git dependency of `checkout`'s lock by the
/// reference its source spells, so a root seeded WITHOUT that lock (a
/// generated image root) resolves it offline too. See `git_refs`.
fn fetch_git_refs(checkout: &Path) -> Result<()> {
    let lock = checkout.join("Cargo.lock");
    let Ok(text) = std::fs::read_to_string(&lock) else {
        return Ok(());
    };
    let refs = git_refs::git_refs(&text);
    if refs.is_empty() {
        return Ok(());
    }
    let dir = tempfile::Builder::new()
        .prefix("nros-git-ref-fetch.")
        .tempdir()
        .wrap_err("nros setup --crates: create a directory for the git reference fetch")?;
    std::fs::write(
        dir.path().join("Cargo.toml"),
        git_refs::fetch_manifest(&refs),
    )?;
    std::fs::write(dir.path().join("lib.rs"), "")?;
    let manifest = dir.path().join("Cargo.toml");
    let manifest_arg = manifest.to_string_lossy().into_owned();
    // `generate-lockfile` in a throwaway root of its own: it resolves (which
    // fetches each git reference) and downloads no registry crate. The lock it
    // writes is deleted with the directory; no tracked lock is in reach.
    let argv = [
        "cargo",
        "generate-lockfile",
        "--manifest-path",
        manifest_arg.as_str(),
    ];
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]).current_dir(dir.path());
    crate::orchestration::sdk_store::run_fetch(&argv, cmd).wrap_err_with(|| {
        format!(
            "nros setup --crates: could not fetch the git references {} names; a \
             generated root seeded from the registry pins cannot resolve them offline",
            lock.display()
        )
    })?;
    for g in &refs {
        let reference = g
            .reference
            .as_ref()
            .map_or_else(|| "default branch".to_string(), |(k, v)| format!("{k} {v}"));
        println!("  [OK]      git {} ({reference}) in the cargo cache", g.url);
    }
    Ok(())
}

/// #0390 — provision (or with `check`, VERIFY) the repo build stage's source
/// UNION (the index's top-level `build_sources`). `just test` links every RMW's
/// `-sys` and `build-test-fixtures` resolves graphs path-depping platform
/// sources, so the contributor build needs the whole set regardless of the
/// per-board slice `nros setup <board>` provisions. The `--check` mode is the
/// preflight those recipes run: it names `nros setup --source <name>` per missing
/// and exits non-zero, instead of letting the build die deep in a raw cargo /
/// build-script error naming a path with no mention of setup.
fn run_build_sources(
    index: &SdkIndex,
    index_path: &Path,
    only: &[String],
    check: bool,
    dry_run: bool,
    shallow: Option<bool>,
) -> Result<()> {
    if index.build_sources.is_empty() {
        bail!("nros setup --build-sources: the index declares no top-level `build_sources`");
    }
    // GitHub #6914 -- a run that needs part of the union names that part with
    // `--source`. A name outside the union is refused, never silently checked
    // as a member: it would read as "present" for a source no build stage has.
    if let Some(stray) = only.iter().find(|n| !index.build_sources.contains(n)) {
        bail!(
            "nros setup --build-sources --source {stray}: `{stray}` is not in the index's \
             `build_sources` (members: {})",
            index.build_sources.join(", ")
        );
    }
    let selected: Vec<String> = if only.is_empty() {
        index.build_sources.clone()
    } else {
        index
            .build_sources
            .iter()
            .filter(|n| only.contains(n))
            .cloned()
            .collect()
    };
    let index = &SdkIndex {
        build_sources: selected,
        ..index.clone()
    };
    // A name in `build_sources` with no `[source.*]` is a data bug — catch it
    // before it looks like a provisioning miss.
    for name in &index.build_sources {
        if !index.source.contains_key(name.as_str()) {
            bail!(
                "nros setup --build-sources: `{name}` is in `build_sources` but has no [source.{name}]"
            );
        }
    }

    if check {
        let workspace = index_workspace(index_path);
        let missing: Vec<&str> = index
            .build_sources
            .iter()
            .filter(|n| {
                !build_source_present(index, n.as_str(), &index.source[n.as_str()], &workspace)
            })
            .map(String::as_str)
            .collect();
        if missing.is_empty() {
            eprintln!(
                "nros setup --build-sources: all {} build-stage source(s) present",
                index.build_sources.len()
            );
            return Ok(());
        }
        eprintln!(
            "nros setup: {} build-stage source(s) not provisioned — the workspace build needs them:",
            missing.len()
        );
        for name in &missing {
            eprintln!("  [MISSING] {name}    run: nros setup --source {name}");
        }
        eprintln!("  (or provision them all:  nros setup --build-sources)");
        bail!(
            "{} build-stage source(s) missing — see the `nros setup --source` line(s) above",
            missing.len()
        );
    }

    let names: Vec<String> = index.build_sources.clone();
    provision_named_sources(index, index_path, &names, dry_run, shallow)
}

/// GitHub #7047 -- `nros setup --source <name>... --check`: is each NAMED
/// source provisioned? The same presence rule as `--build-sources --check`
/// ([`build_source_present`]), for any `[source.*]` entry, so a caller that
/// derives the sources a build needs (a fixture lane building a NuttX row
/// needs the NuttX kernel and apps) can ask about exactly those up front,
/// instead of meeting the gap as a build failure an hour in. An unknown name
/// is refused, never reported present.
fn run_check_sources(index: &SdkIndex, index_path: &Path, names: &[String]) -> Result<()> {
    if let Some(stray) = names
        .iter()
        .find(|n| !index.source.contains_key(n.as_str()))
    {
        bail!("nros setup --source {stray} --check: the index has no [source.{stray}]");
    }
    let workspace = index_workspace(index_path);
    let missing = missing_sources(index, names, &|name, src| {
        build_source_present(index, name, src, &workspace)
    });
    if missing.is_empty() {
        eprintln!(
            "nros setup --source --check: all {} named source(s) present",
            names.len()
        );
        return Ok(());
    }
    eprintln!(
        "nros setup: {} named source(s) not provisioned:",
        missing.len()
    );
    for name in &missing {
        eprintln!("  [MISSING] {name}    run: nros setup --source {name}");
    }
    bail!(
        "{} source(s) missing -- see the `nros setup --source` line(s) above",
        missing.len()
    );
}

/// The names in `names` that `present` says are not provisioned, in order and
/// without repeats. Split out so the selection is testable without a checkout.
fn missing_sources<'a>(
    index: &SdkIndex,
    names: &'a [String],
    present: &dyn Fn(&str, &crate::orchestration::sdk_index::SourcePackage) -> bool,
) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for name in names {
        if out.contains(&name.as_str()) {
            continue;
        }
        if let Some(src) = index.source.get(name.as_str())
            && !present(name, src)
        {
            out.push(name);
        }
    }
    out
}

/// Phase 187.6 — lazy install support: resolve the
/// board's index tools and install any not already in the store, so a first
/// platform build needs no separate `nros setup` (the PlatformIO auto-install
/// ergonomic). Only `[tool.*]` packages are installed; `[source.*]` build with
/// the app and `[gated.*]` are user-provided. Opt out with `NROS_NO_AUTO_SETUP`.
/// No-op (empty) when no index is found; an unavailable tool warns rather than
/// fails so the downstream platform build surfaces the real miss (e.g. a system-installed
/// toolchain the index doesn't host).
///
/// Returns the `bin/` dirs of the resolved tools present in the store — Method A
/// callers ([`activate_store_path`]) prepend these to the env so every spawned
/// child finds the toolchain, without any non-`nros` script resolving paths.
pub fn ensure_tools(board: &str, workspace: Option<&Path>) -> Result<Vec<PathBuf>> {
    if std::env::var_os("NROS_NO_AUTO_SETUP").is_some() {
        return Ok(Vec::new());
    }
    ensure_tools_from(board, locate_index(workspace))
}

/// [`ensure_tools`] with the index already located. The lookup reads host state
/// (the store's cached copy), so a test that means "no index" says so here
/// instead of hoping the host has never run `nros setup`.
fn ensure_tools_from(board: &str, index_path: Option<PathBuf>) -> Result<Vec<PathBuf>> {
    let Some(index_path) = index_path else {
        return Ok(Vec::new());
    };
    let mut index = SdkIndex::load(&index_path)?;
    let host = host_key();
    let root = store_root();
    let ws = index_workspace(&index_path);
    // Phase-577 W10 -- a catalog board with no index row brings its own
    // `[board.provisioning] tools`, here as under `nros setup <board>`. A
    // declaration that names a package the index lacks is refused, not
    // skipped: the board did state its needs, and one of them is wrong.
    let mut board = board.to_string();
    if !index.board.contains_key(&board)
        && let Ok(Some(catalog)) = setup_catalog(&ws, None)
        && let Some(key) = adopt_declared_board(&mut index, &catalog, &board)?
    {
        board = key;
    }
    let board = board.as_str();

    // Unknown board ⇒ no known package set — warn + skip (lazy auto-setup is
    // best-effort; the user provides tools). `nros setup` errors instead.
    // Auto-setup defaults to the zenoh RMW host set (rmw=None). The default
    // keeps the historical behaviour (e.g. native pulls `zenohd`).
    let packages = match resolve_packages_with_rmw(&index, board, None) {
        Ok(p) => p,
        Err(_) => {
            eprintln!(
                "nros: board '{board}' not in the SDK index — skipping auto-setup \
                 (provide its tools yourself, or list them in its nros-board.toml \
                 `[board.provisioning] tools`)"
            );
            return Ok(Vec::new());
        }
    };
    // phase-447 E2 — the same plan every install path builds. `Mode::Lazy`: an
    // unavailable tool warns and is skipped (auto-setup is best-effort about
    // what it CANNOT install), nothing is printed about what is already there,
    // and no system ask interrupts the build about to start. A tool it DID
    // install still owes its smoke answer (phase-447 C1 / RFC-0099 D5): that is
    // not the best-effort case, it is the silent success D5 exists to remove.
    let plan = SessionPlan::resolve(
        &index,
        &packages,
        &PlanInputs {
            root: &root,
            host: &host,
            prefix_override: None,
            mode: Mode::Lazy,
        },
        &mut |_| PrereqState::Present,
        &Default::default(),
    )?;
    let lock_path = project_lock_path();
    plan.refuse_moved_pins(Some(&lock_path))?;
    let mut report =
        run_pipelined(&plan, &ws, None, false, Jobs::from_env(None)?).finish(Some(&lock_path))?;
    let bin_dirs = std::mem::take(&mut report.bin_dirs);
    report.conclude(&index)?;
    Ok(bin_dirs.into_iter().filter(|b| b.is_dir()).collect())
}

/// `nros doctor --report` (phase-523 W4) — the toolchain an image of `board`
/// over `rmw` provisions, one line per package: its pinned version, where the store keeps
/// it and what `nros setup` would do with it now. Resolved through the SAME
/// plan `nros setup <board>` and the lazy auto-setup build ([`SessionPlan`]),
/// with nothing fetched, so the report and the install can never disagree about
/// a pin. A board the index does not know returns `Err`, which the report
/// prints rather than skips.
pub fn report_toolchain(index_path: &Path, board: &str, rmw: &str) -> Result<Vec<String>> {
    let mut index = SdkIndex::load(index_path)?;
    let host = host_key();
    let root = store_root();
    let ws = index_workspace(index_path);
    let key = canonical_setup_board(&mut index, Some(&ws), board)?;
    let packages = resolve_packages_with_rmw(&index, &key, Some(rmw))?;
    let plan = SessionPlan::resolve(
        &index,
        &packages,
        &PlanInputs {
            root: &root,
            host: &host,
            prefix_override: None,
            mode: Mode::Lazy,
        },
        &mut |_| PrereqState::Present,
        &Default::default(),
    )?;
    let mut lines = vec![format!("index board {key}, rmw {rmw}, on {host}")];
    for step in &plan.steps {
        match &step.kind {
            session::StepKind::Tool {
                tool,
                prefix,
                action,
                ..
            } => lines.push(format!(
                "{} {}: {}; {}{}",
                step.name,
                tool.version,
                prefix.display(),
                describe(action, &tool.version, &host),
                installed_identity(prefix)
            )),
            session::StepKind::Source(src) => lines.push(format!(
                "{} {}: source {}@{}",
                step.name,
                src.version,
                src.git.as_deref().unwrap_or("(in tree)"),
                src.git_ref.as_deref().unwrap_or("-")
            )),
            session::StepKind::Other(why) => lines.push(format!("{}: {why}", step.name)),
        }
    }
    Ok(lines)
}

/// What the installed prefix says it is (issue 2328): a prebuilt's digest, or
/// a source build's origin. Empty for a prefix not installed, or installed
/// before its marker recorded either.
fn installed_identity(prefix: &Path) -> String {
    let Some(p) = crate::orchestration::sdk_store::Provenance::read(prefix) else {
        return String::new();
    };
    match (&p.sha256, &p.git, &p.git_ref) {
        (_, Some(git), Some(r)) => format!("; source {git}@{r}"),
        (Some(sha), Some(url), None) => format!("; source {url} sha256 {sha}"),
        (Some(sha), None, _) => format!("; sha256 {sha}"),
        _ => String::new(),
    }
}

/// Method A — prepend the store `bin/` dirs (from [`ensure_tools`]) to this
/// process's `PATH` so child platform-tool invocations (cargo, cmake,
/// west, the `build[]`/`package[]` steps) find the toolchain on `PATH`. `nros`
/// is the single resolver; non-`nros` scripts/code never hunt for SDK paths.
/// A no-op when `dirs` is empty (no store tools / auto-setup skipped).
pub fn activate_store_path(dirs: &[PathBuf]) {
    if dirs.is_empty() {
        return;
    }
    let mut parts: Vec<PathBuf> = dirs.to_vec();
    if let Some(cur) = std::env::var_os("PATH") {
        parts.extend(std::env::split_paths(&cur));
    }
    set_process_path(parts);
}

/// The ONE place this process rewrites its own `PATH` — [`activate_store_path`]
/// (prepend), [`expose_store_tools`] (append) and the launcher's cargo bin
/// ([`crate::orchestration::rust_toolchain::expose_cargo_bin`]) all go through
/// it, so the edition-2024 `unsafe` lives here once.
pub(crate) fn set_process_path(parts: Vec<PathBuf>) {
    if let Ok(joined) = std::env::join_paths(parts) {
        // SAFETY: a CLI invocation pointing the child processes it is about to
        // spawn at its own toolchain; every caller runs before the command
        // spawns a thread or a child, so nothing reads the environment
        // concurrently.
        unsafe { std::env::set_var("PATH", joined) };
    }
}

/// phase-517 W10 — put the `bin/` dirs of the tools `nros setup <board>`
/// provisioned for `descriptor`'s board at the END of this process's `PATH`,
/// so a build's children find them by the bare names the board descriptors
/// use (`CC_thumbv7m_none_eabi = "arm-none-eabi-gcc"`).
///
/// Nothing called [`activate_store_path`] any more, so on a machine whose only
/// toolchain is the store — every user of an installed `nros` — the cargo road
/// failed in `zpico-sys`'s build script with `failed to find tool
/// "arm-none-eabi-gcc"` right after `nros setup mps2-an385-freertos` reported
/// it installed (measured replaying `bare-metal.md`, `freertos.md` and
/// `threadx.md` on the installed track; every contributor's `activate.sh`
/// puts the store on PATH, which is why nothing noticed).
///
/// APPENDED, not prepended, and nothing is installed: a toolchain the user put
/// on `PATH` keeps winning, and only what `nros setup` already placed in the
/// store is exposed — the lazy install [`ensure_tools`] performs is a different
/// decision this does not take on a build's behalf.
pub fn expose_store_tools(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    sdk_root: Option<&Path>,
) {
    let dirs = store_tool_dirs(descriptor, sdk_root);
    if dirs.is_empty() {
        return;
    }
    let mut parts: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let before = parts.len();
    for d in dirs {
        if !parts.contains(&d) {
            parts.push(d);
        }
    }
    if parts.len() == before {
        return;
    }
    set_process_path(parts);
}

/// The store `bin/` dirs of `descriptor`'s board's tools that EXIST — the
/// plan `nros setup <its key>` would run, resolved without running it.
fn store_tool_dirs(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    sdk_root: Option<&Path>,
) -> Vec<PathBuf> {
    let Some(index_path) = locate_index(sdk_root) else {
        return Vec::new();
    };
    let Ok(index) = SdkIndex::load(&index_path) else {
        return Vec::new();
    };
    let Some(key) = descriptor.setup_key(&|k| index.board.contains_key(k)) else {
        return Vec::new();
    };
    let Ok(packages) = resolve_packages_with_rmw(&index, &key, None) else {
        return Vec::new();
    };
    let root = store_root();
    let host = host_key();
    let Ok(plan) = SessionPlan::resolve(
        &index,
        &packages,
        &PlanInputs {
            root: &root,
            host: &host,
            prefix_override: None,
            mode: Mode::Lazy,
        },
        &mut |_| PrereqState::Present,
        &Default::default(),
    ) else {
        return Vec::new();
    };
    plan.bin_dirs().into_iter().filter(|b| b.is_dir()).collect()
}

/// Locate the SDK index for auto-setup: cwd, then the passed workspace, then
/// `$NROS_WORKSPACE`, then the STORE's cached copy, then the copy SHIPPED
/// BESIDE THE BINARY. `None` ⇒ auto-setup is a no-op (not every build runs near
/// a nano-ros workspace). Shared with `nros doctor`'s license-gate check
/// (187.7).
///
/// RFC-0097 D5 — this rung reads the cache and **never fetches**, where
/// [`resolve_index`] does. The two surfaces ask different questions: `nros
/// setup` is the verb whose job is provisioning, so reaching the network there
/// is what the user asked for; a BUILD reaching it is a surprise, and on an
/// offline host it would be a connect timeout on every single invocation. So a
/// build sees whatever `nros setup` already warmed, and the shipped copy
/// otherwise.
pub(crate) fn locate_index(workspace: Option<&Path>) -> Option<PathBuf> {
    locate_index_with(workspace, || {
        store_index(/* fetch */ false).ok().map(|(p, _)| p)
    })
}

/// [`locate_index`] with the store rung supplied by the caller. The store is
/// `~/.nros` on a developer host and absent on CI, so a test that reads it
/// asserts a fact about the machine rather than about the ladder.
fn locate_index_with(
    workspace: Option<&Path>,
    store: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let cwd = PathBuf::from(INDEX_FILE);
    if cwd.is_file() {
        return Some(cwd);
    }
    let ws = workspace
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("NROS_WORKSPACE").map(PathBuf::from));
    ws.map(|w| w.join(INDEX_FILE))
        .filter(|p| p.is_file())
        .or_else(store)
}

/// The one spelling of the index's file name.
pub(crate) const INDEX_FILE: &str = "nros-sdk-index.toml";

/// RFC-0097 D5 — where a `nros` with no checkout and NO SHIPPED INDEX fetches
/// the index from. A released `nros` reads its own shipped copy instead
/// (issue 2257, [`release_reads_shipped`]); what follows is D5's original
/// reasoning, kept for the binaries it still serves (a dev build run outside
/// a checkout) and amended for releases.
///
/// The index is a MANIFEST OF POINTERS into `nano-ros-sdk`'s per-tool releases.
/// It has no ABI, so a newer index is usable by an older CLI — which is the
/// whole point: 70 index commits per 60 days were each forcing a CLI release
/// purely because [`shipped_index`] read the copy baked into the release asset.
///
/// It tracks the branch rather than a release tag on purpose. A pin here would
/// re-create the coupling this removes — the index would move only when
/// something published it — and every artifact the index points at carries its
/// own `sha256`, which is the integrity that matters. The one thing a moving
/// index can do to an older CLI is add a SECTION it cannot parse
/// (`deny_unknown_fields`), and [`fetch_index`] refuses to cache anything this
/// binary cannot load, so that lands as "kept the copy I already had" rather
/// than as a broken install.
///
/// Override with `$NROS_INDEX_URL` — a mirror, an air-gapped copy, a test
/// server. Sibling of `scripts/install.sh`'s `NROS_INSTALL_URL`, and it relaxes
/// the same thing for the same reason: the scheme restriction below holds for
/// the URL we chose and not for one the operator typed.
pub(crate) const DEFAULT_INDEX_URL: &str =
    "https://raw.githubusercontent.com/nano-ros-project/nano-ros/main/nros-sdk-index.toml";

/// The store's copy of the index — `<store>/fetch/nros-sdk-index.toml`.
///
/// `fetch/` is RFC-0095 D2's download cache (`store::Category::Fetch`), which
/// is exactly what this is: a file pulled off the network and kept so the next
/// run need not pull it again. Derived from the store ROOT the caller passes —
/// never `~/.nros` and never a literal — because the root answers to
/// `$NROS_HOME` and a second spelling here is how the two come to
/// disagree.
pub(crate) fn index_cache_path(store: &Path) -> PathBuf {
    store.join("fetch").join(INDEX_FILE)
}

/// Which rung answered [`index_from_store`] — so a caller can say so, and so a
/// test can tell "used the cache" from "fetched it again".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IndexOrigin {
    /// The store already held it.
    Cached,
    /// Downloaded from `url` on this call.
    Fetched,
    /// The copy inside the release asset (`<prefix>/share/nros/`).
    Shipped,
}

/// RFC-0097 D5 — the index, from the store, fetching it if that is allowed.
///
/// Every input is a PARAMETER: the store root, the URL, whether the network may
/// be touched, whether a warm cache should be replaced, and where the shipped
/// fallback is. [`store_index`] is the thin wrapper that reads those from the
/// environment. That split is what makes this testable without a test mutating
/// process env — which in this crate is a cross-thread race, not a nuisance
/// (`tests/store_reclaim.rs`: "No test here touches `$NROS_HOME`,
/// `$NROS_HOME`").
///
/// Order, and why each rung is where it is:
///
/// 1. **the warm cache**, unless `refresh` — nothing is cheaper and nothing is
///    more predictable.
/// 2. **the network**, unless `offline` — the D5 behaviour: this CLI resolves
///    an index it did not ship with.
/// 3. **the warm cache again**, when a `refresh` fetch failed. A refresh that
///    cannot reach the network must not DELETE what the store already had.
/// 4. **the shipped copy** — the first-run-with-no-network case. A binary
///    installed on an air-gapped host still provisions from the table it was
///    released with.
/// 5. **an error that names the way out**, because at this point nothing on
///    this host can answer and a bare "no such file" would send the reader
///    looking for a file they were never going to have.
///
/// A cached copy this binary cannot LOAD is never served (issue 2184). The
/// cache has no pin and nothing ages it — a developer host's sat 26 days
/// behind `main`, from before `check-source-refs` gave every submodule source
/// its `git`/`ref`, so the current CLI refused the index its own store had
/// cached and named the CHECKOUT's gate as the remedy. [`fetch_index`] already
/// refuses to cache what it cannot parse; the symmetric rule is "do not keep
/// serving what you cannot parse": an unreadable cache is treated as `refresh`
/// (rungs 1 and 3 both skip it), the reader is told, and when nothing else
/// answers the error says the cache is the broken piece and how to replace it.
/// The cost is one extra parse of a ~170 KB TOML per resolve, which is nothing
/// next to the `curl` it saves on every other run.
pub(crate) fn index_from_store(
    store: &Path,
    url: &str,
    offline: bool,
    refresh: bool,
    shipped: Option<&Path>,
) -> Result<(PathBuf, IndexOrigin)> {
    let cache = index_cache_path(store);
    // `None` — no cache; `Some(Ok)` — readable; `Some(Err(why))` — present and
    // not loadable by THIS binary (parse or validation).
    let cached: Option<std::result::Result<(), String>> = cache.is_file().then(|| {
        SdkIndex::load(&cache)
            .map(|_| ())
            .map_err(|e| format!("{e:#}"))
    });
    let cache_readable = matches!(cached, Some(Ok(())));
    if cache_readable && !refresh {
        return Ok((cache, IndexOrigin::Cached));
    }
    if let Some(Err(why)) = &cached {
        eprintln!(
            "nros: the cached SDK index at {} cannot be read by this `nros` ({why}); \
             not serving it",
            cache.display()
        );
    }
    let why: String = if offline {
        format!(
            "the network was not consulted ($NROS_OFFLINE, or a build rather than `nros setup`), so {url} was not contacted"
        )
    } else {
        match fetch_index(&cache, url) {
            Ok(()) => return Ok((cache, IndexOrigin::Fetched)),
            Err(e) => format!("{e:#}"),
        }
    };
    if cache_readable {
        return Ok((cache, IndexOrigin::Cached));
    }
    if let Some(s) = shipped {
        return Ok((s.to_path_buf(), IndexOrigin::Shipped));
    }
    let cache_line = match &cached {
        Some(Err(why_cache)) => format!(
            "the copy cached at {} cannot be read by this `nros` and was not served: \
             {why_cache}\n  (the next fetch that succeeds replaces it)",
            cache.display()
        ),
        _ => format!("none cached at {}", cache.display()),
    };
    bail!(
        "no SDK index: none in the cwd, the enclosing checkout or the workspace, {}, \
         and none shipped beside this binary.\n  \
         {}\n  \
         Fix any one of:\n    \
         nros setup --index <path>          a copy you already have\n    \
         NROS_INDEX_URL=<url>              fetch it from a mirror\n    \
         unset NROS_OFFLINE                allow the default fetch ({url})",
        cache_line,
        why,
    )
}

/// Download `url` into the store's cache, atomically, and only if this binary
/// can actually READ what came back.
///
/// The validation is the load-bearing half. A captive portal answers 200 with
/// HTML; a mirror can serve a truncated file; and an index from a NEWER tree
/// may carry a section this build's `deny_unknown_fields` rejects. Any of those
/// written straight to the cache would poison every later run, including the
/// ones that would otherwise have been fine — so the download lands beside the
/// cache under a pid-unique name, is parsed AND validated there, and only then
/// takes the cache's place.
fn fetch_index(cache: &Path, url: &str) -> Result<()> {
    let dir = cache
        .parent()
        .ok_or_else(|| eyre::eyre!("index cache path {} has no parent", cache.display()))?;
    std::fs::create_dir_all(dir).wrap_err_with(|| format!("create {}", dir.display()))?;
    let tmp = dir.join(format!("{INDEX_FILE}.download-{}", std::process::id()));
    let tmp_str = tmp.to_string_lossy().into_owned();
    let mut cmd = vec![
        "curl",
        "-L",
        "--fail",
        "--silent",
        "--show-error",
        // An offline host must fail in seconds, not hang: this runs on the way
        // to a provisioning step, not as the step itself.
        "--connect-timeout",
        "10",
        "--max-time",
        "60",
    ];
    // Same rule as `scripts/install.sh`: the DEFAULT is a URL we chose, so it
    // holds the https line; a URL the operator typed is one they picked, and
    // refusing their `file://` mirror only pushes them to `curl` by hand.
    if url == DEFAULT_INDEX_URL {
        cmd.extend(["--proto", "=https", "--tlsv1.2"]);
    }
    cmd.extend(["-o", &tmp_str, url]);
    let out = Command::new(cmd[0])
        .args(&cmd[1..])
        .output()
        .wrap_err_with(|| format!("could not run curl to fetch {url}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        bail!(
            "could not fetch the SDK index from {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    if let Err(e) = SdkIndex::load(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).wrap_err_with(|| {
            format!("{url} did not answer with an index this `nros` can read (cache left alone)")
        });
    }
    // The ONE write discipline (issues 0498/0562, gate `check-atomic-sync-writes`).
    // A hand-rolled rename here would be atomic and nothing else; this is also
    // write-if-changed, so a refresh that fetches byte-identical content leaves
    // the cache's mtime alone instead of re-staling everything keyed on it.
    // The download still lands in `tmp` first, because the parse below must
    // happen before anything is published — a response this binary cannot read
    // must never become the cache.
    let bytes = std::fs::read(&tmp).wrap_err_with(|| format!("read {}", tmp.display()))?;
    let published = crate::atomic_file::atomic_write_bytes(cache, &bytes)
        .wrap_err_with(|| format!("install the fetched index at {}", cache.display()));
    let _ = std::fs::remove_file(&tmp);
    published?;
    Ok(())
}

/// [`index_from_store`] with the environment read for it, once, here.
///
/// `fetch` is the CALLER's decision (see [`locate_index`]); `$NROS_OFFLINE`
/// vetoes it either way, which is the same escape-hatch shape the rest of this
/// module uses.
///
/// Issue 2257 (RFC-0097 D5, amended 2026-11-06): a released `nros` reads the
/// index it SHIPS with ([`release_reads_shipped`]), and fetches nothing unless
/// the operator names a mirror with `$NROS_INDEX_URL`.
fn store_index(fetch: bool) -> Result<(PathBuf, IndexOrigin)> {
    let shipped = shipped_index();
    let url_env = std::env::var("NROS_INDEX_URL")
        .ok()
        .filter(|u| !u.is_empty());
    if let Some(own) = release_reads_shipped(shipped.as_deref(), url_env.is_some()) {
        return Ok((own.to_path_buf(), IndexOrigin::Shipped));
    }
    let store = crate::orchestration::store::root();
    let url = url_env.unwrap_or_else(|| DEFAULT_INDEX_URL.to_string());
    let offline = !fetch || std::env::var_os("NROS_OFFLINE").is_some();
    let refresh = std::env::var_os("NROS_INDEX_REFRESH").is_some();
    let got = index_from_store(&store, &url, offline, refresh, shipped.as_deref())?;
    if got.1 == IndexOrigin::Fetched {
        eprintln!("nros: fetched the SDK index → {}", got.0.display());
    }
    if got.1 == IndexOrigin::Cached
        && let Some(note) = cache_older_than_binary(
            &got.0,
            nros_launcher::checkout::canonical_current_exe().as_deref(),
        )
    {
        eprintln!("{note}");
    }
    Ok(got)
}

/// Phase-548 W5 — a cached index older than the `nros` reading it is SAID, with
/// the remedy, because nothing ages the cache: it is what a fetch left, however
/// long ago, and a binary built since may know boards and pins it does not.
/// `None` when either mtime is unreadable or the cache is the newer.
pub(crate) fn cache_older_than_binary(cache: &Path, exe: Option<&Path>) -> Option<String> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let (c, e) = (mtime(cache)?, mtime(exe?)?);
    let age = e.duration_since(c).ok()?;
    let days = age.as_secs() / 86_400;
    Some(format!(
        "nros: the SDK index cached at {} is older than this `nros` ({days} day(s) \
         before it was built); it may lack boards and pins this binary knows.\n  \
         NROS_INDEX_REFRESH=1 replaces it, or pass --index <path>.",
        cache.display()
    ))
}

/// Issue 2257 — the index a released `nros` provisions from: its own shipped
/// copy, unless the operator named a mirror (`$NROS_INDEX_URL`).
///
/// RFC-0097 D5 had a release fetch `main`'s index, on the ground that a
/// pointer table has no ABI. Measured otherwise (phase-523 W3 round one): the
/// index also pins the SOURCES the release's own SDK root compiles
/// (zenoh-pico `8d5ac2fe` on `nros-0.6.0-nros6`, `c78dbffd` on `main`), and
/// every reader except `nros setup` takes its pins from that root's copy
/// (`qemu_bin::for_sdk`, the build's source preflight, `nros locate`, the
/// drift check). So setup installed QEMU `-nros8` while the build asked for
/// `-nros7`, labelled a store source with one pin while filling it with
/// another (2256), and rewrote a committed lock (2258), each remedy looping.
/// One index per CLI: the shipped copy IS the SDK root's, so every reader
/// agrees. `None` — no shipped copy (a dev binary) or a named mirror — keeps
/// the store rung.
#[must_use]
pub(crate) fn release_reads_shipped(shipped: Option<&Path>, url_overridden: bool) -> Option<&Path> {
    (!url_overridden).then_some(shipped).flatten()
}

/// The index shipped inside the release, at `<prefix>/share/nros/` — phase-431
/// W5.
///
/// The index a released `nros` reads ([`release_reads_shipped`], issue 2257):
/// the same file the release's SDK root carries, so `nros setup` and every
/// reader of that root agree. RFC-0097 D5 had demoted it to a last resort
/// behind a fetched copy; that is amended.
///
/// Resolved from the running executable rather than from `$NROS_HOME`, so a
/// binary and the index it was released with stay together — two versions in
/// the store each answer with their own, which is what makes them independently
/// installable.
pub(crate) fn shipped_index() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let prefix = exe.parent()?.parent()?; // <prefix>/bin/nros -> <prefix>
    let candidate = prefix.join("share/nros").join(INDEX_FILE);
    candidate.is_file().then_some(candidate)
}

/// The index a command should read, given what the user passed.
///
/// `--index` defaults to the bare name `nros-sdk-index.toml`, which resolves
/// against the cwd — right inside a checkout, and unusable for a released
/// binary. So a DEFAULT that does not resolve goes to the store (fetching it
/// if the store has none — RFC-0097 D5), and only then to the shipped copy; a
/// path the user actually typed is never second-guessed.
///
/// Fallible since D5: when no rung answers, the error names the ways out
/// (`--index`, `$NROS_INDEX_URL`, `$NROS_OFFLINE`). It used to hand back the
/// bare default name and let `SdkIndex::load` report "no such file
/// nros-sdk-index.toml", which sends the reader looking in the cwd for a file
/// that was never going to be there.
///
/// Issue 2184 — between the cwd and the store sits **the checkout the cwd is
/// inside**: the same walk-up [`index_workspace`] (issue 1304) already does for
/// `dest`. Before it, `nros setup` run from any subdirectory of a checkout
/// provisioned from `~/.nros/fetch/nros-sdk-index.toml` — a copy nothing ages,
/// 26 days stale on the host that measured it — while the tree's own index sat
/// two directories up. The store cache is what a host WITHOUT a checkout reads;
/// it has no pin, so it is not RFC-0103 D3's "store, at the pin" rung, and a
/// checkout's own file is the source that cache was fetched from. `--index` and
/// `$NROS_INDEX_URL` keep outranking it (arg and env, D3's first two rungs): a
/// mirror the operator named is read even inside a checkout. The walk-up is
/// ONLY the enclosing checkout; the binary's own root
/// ([`crate::orchestration::nano_ros_root`]'s last rung) is a SEPARATE rung
/// after it and before the store (phase-548 W5, [`own_sdk_root_index`]). A
/// release's own root is `share/nano-ros/`, which carries the same file it
/// ships (issue 2257); an in-tree `nros` built in a checkout reads that
/// checkout's index from anywhere, as its build already did. So setup, build
/// and run read one index, and the store cache answers only a binary with no
/// root of its own or an operator-named mirror.
pub fn resolve_index(explicit: &Path) -> Result<PathBuf> {
    resolve_index_explained(explicit).map(|(p, _)| p)
}

/// Where the index a command reads came from — so a load failure can name the
/// way out for THAT origin (issue 2184: "run `check-source-refs.py --write`"
/// was aimed at the checkout while the broken file was the store's copy).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IndexWhence {
    /// A path the user typed (`--index <path>`).
    Explicit,
    /// The default name, found in the cwd, which is not a nano-ros root.
    Cwd,
    /// A nano-ros checkout's own `nros-sdk-index.toml` — the cwd is that root
    /// or inside it.
    Checkout,
    /// The store (RFC-0097 D5): cached, fetched on this call, or shipped.
    Store(IndexOrigin),
}

/// [`resolve_index`], saying which rung answered.
pub(crate) fn resolve_index_explained(explicit: &Path) -> Result<(PathBuf, IndexWhence)> {
    if explicit != Path::new(INDEX_FILE) {
        return Ok((explicit.to_path_buf(), IndexWhence::Explicit));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let own = own_sdk_root_index();
    resolve_default_index(
        explicit,
        enclosing_checkout_index(&cwd).as_deref(),
        own.as_ref().map(|(p, w)| (p.as_path(), *w)),
        std::env::var_os("NROS_INDEX_URL").is_some(),
        || store_index(/* fetch */ true),
    )
}

/// Phase-548 W5 — the index of the SDK root THIS binary belongs to: the
/// release's `share/nano-ros`, or the checkout an in-tree `nros` was built in.
///
/// That root is the one `nros build` and `nros run` read when no checkout
/// encloses the workspace ([`crate::orchestration::nano_ros_root`]'s last
/// rung), so its index is what they take their pins from (QEMU, sources). The
/// store cache has no pin and nothing ages it; serving it here, outside a
/// checkout, is how `nros setup` answered "unknown board" for two boards the
/// current index has while `nros run` asked for a QEMU the cache did not name.
/// Only the OWN-root rungs: the workspace walk-up is [`enclosing_checkout_index`].
fn own_sdk_root_index() -> Option<(PathBuf, IndexWhence)> {
    use crate::orchestration::nano_ros_root::{Rung, Rungs, resolve_explained_from};
    let (root, rung) = resolve_explained_from(Rungs {
        explicit: None,
        workspace: None,
        exe: nros_launcher::checkout::canonical_current_exe(),
        built_in: Some(nros_launcher::checkout::built_in_dir().to_path_buf()),
    })?;
    let whence = match rung {
        Rung::OwnShipped => IndexWhence::Store(IndexOrigin::Shipped),
        Rung::OwnCheckout => IndexWhence::Checkout,
        Rung::Explicit | Rung::Project | Rung::Workspace => return None,
    };
    let index = root.join(INDEX_FILE);
    index.is_file().then_some((index, whence))
}

/// The default rung order, with every input a parameter so the ORDER is
/// testable from a cwd that is itself inside a checkout (every test here is).
///
/// `default` is the bare name, resolved against the cwd; `checkout_index` is
/// the enclosing checkout's file (already known to exist); `own_root_index` is
/// this binary's own SDK root's file and its origin (phase-548 W5, read before
/// the store so setup, build and run agree); `url_overridden` is
/// `$NROS_INDEX_URL` being set; `store` is the D5 rung.
fn resolve_default_index(
    default: &Path,
    checkout_index: Option<&Path>,
    own_root_index: Option<(&Path, IndexWhence)>,
    url_overridden: bool,
    store: impl FnOnce() -> Result<(PathBuf, IndexOrigin)>,
) -> Result<(PathBuf, IndexWhence)> {
    if default.is_file() {
        let whence = if crate::orchestration::nano_ros_root::is_root(Path::new(".")) {
            IndexWhence::Checkout
        } else {
            IndexWhence::Cwd
        };
        return Ok((default.to_path_buf(), whence));
    }
    if !url_overridden && let Some(p) = checkout_index {
        return Ok((p.to_path_buf(), IndexWhence::Checkout));
    }
    if !url_overridden && let Some((p, whence)) = own_root_index {
        return Ok((p.to_path_buf(), whence));
    }
    store().map(|(p, origin)| (p, IndexWhence::Store(origin)))
}

/// `<root>/nros-sdk-index.toml` of the nano-ros checkout `start` is inside, if
/// there is one AND it holds the file. The walk is the launcher's
/// `find_monorepo_root` — the one answer to "is this a nano-ros root" — and
/// deliberately not the full `nano_ros_root` ladder (see [`resolve_index`]).
pub(crate) fn enclosing_checkout_index(start: &Path) -> Option<PathBuf> {
    let root = nros_launcher::checkout::find_monorepo_root(start)?;
    let index = root.join(INDEX_FILE);
    index.is_file().then_some(index)
}

/// Resolve the index and LOAD it, with a refusal that names the way out for
/// the path's origin (issue 2184).
///
/// `SdkIndex::load`'s own text says what is wrong with the file; this says
/// which file it was and what replaces it. The remedy differs by rung: a
/// store copy is replaced by a fetch, an explicit path by a different one, and
/// only a checkout's own index is fixed by the checkout's gate
/// (`check-source-refs.py --write`) — which is what the old message named for
/// EVERY origin, including a stale store cache that gate never reads.
pub fn load_resolved_index(explicit: &Path) -> Result<(PathBuf, SdkIndex)> {
    let (path, whence) = resolve_index_explained(explicit)?;
    let index = SdkIndex::load(&path).wrap_err_with(|| index_load_remedy(&path, whence))?;
    Ok((path, index))
}

/// The one-paragraph "which index, and the way out" for a failed load.
pub(crate) fn index_load_remedy(path: &Path, whence: IndexWhence) -> String {
    let p = path.display();
    match whence {
        IndexWhence::Explicit => format!(
            "could not use the SDK index named by --index ({p}).\n  \
             Fix the file, or pass --index <path> naming another; drop --index for the \
             default (the enclosing checkout's, else the store's)."
        ),
        IndexWhence::Cwd => format!(
            "could not use the SDK index in the current directory ({p}).\n  \
             Fix the file, pass --index <path>, or run from a directory without one for \
             the default (the enclosing checkout's, else the store's)."
        ),
        IndexWhence::Checkout => format!(
            "could not use this nano-ros checkout's own SDK index ({p}).\n  \
             Fix it in the checkout: `python3 scripts/check/check-source-refs.py --write` \
             rewrites the source pins; or pass --index <path> to read another copy."
        ),
        IndexWhence::Store(IndexOrigin::Cached) => format!(
            "could not use the SDK index cached in the store ({p}).\n  \
             NROS_INDEX_REFRESH=1 replaces it from {DEFAULT_INDEX_URL} (or $NROS_INDEX_URL); \
             or pass --index <path>."
        ),
        IndexWhence::Store(IndexOrigin::Fetched) => format!(
            "could not use the SDK index just fetched into the store ({p}).\n  \
             The index at {DEFAULT_INDEX_URL} (or $NROS_INDEX_URL) is newer than this `nros` \
             can read: upgrade `nros`, or pass --index <path> to a copy it can."
        ),
        IndexWhence::Store(IndexOrigin::Shipped) => format!(
            "could not use the SDK index shipped beside this `nros` ({p}).\n  \
             Reinstall the release, or pass --index <path>."
        ),
    }
}

/// The workspace root a `[source.*]` `dest` is resolved against: the directory
/// containing the index (Phase 195.B — `dest` is workspace-relative index data,
/// never a path baked into the binary). Falls back to `.` for a bare index name.
///
/// Issue 1304 — that holds only when the index sits IN a nano-ros root. An
/// index read from the store (`<store>/fetch/`, RFC-0097 D5) or out of the
/// release asset (`<prefix>/share/nros/`) sits in neither, so its parent said
/// nothing about where a source belongs, and an installed `nros setup linux`
/// ran `git ls-tree` in `~/.nros/fetch`. For those two the answer is the SDK
/// root a BUILD will read — the same four-rung ladder `nros build` and
/// `nros sdk-root` walk (RFC-0099 D3), so a checkout still wins for a
/// contributor and an installed toolchain gets its own `share/nano-ros`.
pub(crate) fn index_workspace(index: &Path) -> PathBuf {
    let store_cache = index_cache_path(&crate::orchestration::store::root());
    source_workspace(index, &[Some(store_cache), shipped_index()], || {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        crate::orchestration::nano_ros_root::resolve(None, &cwd)
    })
}

/// The `nros-sdk.lock` this invocation belongs to (issue 1262).
///
/// The ONE place `nros setup` turns a working directory into a lock path: the
/// three install paths (a board, `--tool`, and the lazy `ensure_tools` under
/// `nros build`) each spelled it `PathBuf::from(LOCK_FILE)` and so each wrote
/// wherever the user was standing. The derivation itself belongs to
/// [`crate::orchestration::store::lock_path_for`], beside the
/// `discover_pin_files` walk that READS
/// these files — a writer with its own idea of where a project is is a writer
/// whose output nobody consults.
///
/// An unreadable working directory falls back to the bare relative name, which
/// is the pre-1262 behaviour and the only thing left to do when the process
/// cannot say where it is.
///
/// Outside a project the lock is the STORE's (issue 2333,
/// [`crate::orchestration::store::setup_lock_path_for`]): a setup run in `~`
/// used to write `~/nros-sdk.lock`, which every project under `~` without a
/// pin of its own then shared.
fn project_lock_path() -> PathBuf {
    let store = crate::orchestration::store::root();
    match std::env::current_dir() {
        Ok(cwd) => crate::orchestration::store::setup_lock_path_for(&cwd, &store),
        Err(_) => crate::orchestration::store::store_lock(&store),
    }
}

/// [`index_workspace`] with its inputs as parameters — the store/shipped copies
/// of the index, and the ladder — so the choice is testable without the
/// environment.
fn source_workspace(
    index: &Path,
    detached: &[Option<PathBuf>],
    ladder: impl FnOnce() -> Option<PathBuf>,
) -> PathBuf {
    let beside = index
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    let this = canon(index);
    let is_detached = this.is_some()
        && detached
            .iter()
            .flatten()
            .any(|d| canon(d).is_some_and(|d| Some(d) == this));
    if is_detached && let Some(root) = ladder() {
        return root;
    }
    beside
}

/// One-line description of a source's provisioning outcome (Phase 195.B).
///
/// Takes `name` and `workspace` so the destination can come from
/// `source_dir_of` — the same derivation the installer uses. Reading `dest`
/// directly printed `-` for a `location = "store"` source, which has no `dest`
/// by construction: the line said the tool would provision rosidl to nowhere
/// (issue 1276, the display half).
fn describe_source(
    name: &str,
    src: &crate::orchestration::sdk_index::SourcePackage,
    workspace: &Path,
    disp: &SourceDisposition,
) -> String {
    use crate::orchestration::sdk_index::SourceProvision;
    let mode = match src.provision() {
        SourceProvision::Clone => format!(
            "clone {}@{}",
            src.git.as_deref().unwrap_or("?"),
            src.git_ref.as_deref().unwrap_or("?")
        ),
        SourceProvision::Submodule => {
            format!("submodule {}", src.submodule.as_deref().unwrap_or("?"))
        }
        SourceProvision::None => "built with the app".to_string(),
    };
    let outcome = match disp {
        SourceDisposition::Provisioned => "provisioned",
        SourceDisposition::AlreadyPresent => "already present (skip)",
        SourceDisposition::NoFetch => "no fetch step",
        SourceDisposition::Planned => "would provision (--dry-run)",
    };
    let where_ = crate::orchestration::sdk_store::source_dir_of(name, src, workspace)
        .map(|d| d.display().to_string())
        // Only a malformed entry reaches this, and `SdkIndex::validate` refuses
        // that shape — but a display helper must not be the thing that decides
        // a run fails.
        .unwrap_or_else(|| "<no location>".to_string());
    format!("source {} — {mode} → {where_} [{outcome}]", src.version)
}

/// Heads-up printed BEFORE any fetching starts when the index has no prebuilt
/// for this host and `nros setup` will therefore build the tool from source.
///
/// issue 0374 — installation.md promises "prebuilt toolchains per platform per
/// RMW", and for the book's own headline board that is not what happens:
/// `[tool.zenohd]` carries no `dist.<host>` row, so `nros setup linux` cargo-
/// builds zenoh 1.7.2. On a first run that took minutes, pulled a SECOND rust
/// toolchain (the zenoh checkout pins its own), and left 792 MB in the store —
/// none of it announced. The per-package plan line ("source build … (no
/// prebuilt for …)") is accurate but reads as a routing detail rather than as
/// "this will take a while", and a user who did not think to pass `--dry-run`
/// meets it as an unexplained stall. Say the cost in words, once, up front.
fn warn_source_builds(names: &[&str], host: &str) {
    if names.is_empty() {
        return;
    }
    eprintln!(
        "nros setup: {} package(s) have no prebuilt for {host} — BUILDING FROM SOURCE: {}",
        names.len(),
        names.join(", ")
    );
    eprintln!(
        "  Expect minutes (tens of minutes for a large recipe) and hundreds of MB under {} — \
         the source checkout and its build dir stay in the store.",
        store_root().display()
    );
    // Issue 0374 d4 — this used to say a recipe pinning its own Rust toolchain
    // "also makes rustup fetch that toolchain". It no longer does by default:
    // source recipes build with the workspace channel (RUSTUP_TOOLCHAIN), so
    // the only recipes that still pull one are those that opted out.
    eprintln!(
        "  Rust recipes build with this workspace's pinned channel, so no extra \
         toolchain is downloaded — unless a recipe sets `respect_toolchain = true`."
    );
    eprintln!("  `nros setup … --dry-run` prints the full plan and fetches nothing.");
}

/// Price the `west update` a Zephyr board will pay (phase-447 F1, issue 1275).
///
/// RFC-0099 D10 asks that the provisioner read manifest/index files as its
/// SSoT. For the Zephyr module set it did not: the set lived only in
/// `west.yml`'s `name-allowlist`, so this command could not name a single
/// module, and 2.5 GB of vendor HALs for silicon no board here targets was
/// fetched by every fresh workspace with nothing to warn a user in advance.
///
/// Prints for `[board.*]` rows with `platform = "zephyr"` only — that is the
/// one board class whose provisioning runs `west update`. Silent for every
/// other board rather than printing an empty section.
///
/// Deliberately printed on the REAL path too, not just `--dry-run`: a user who
/// did not think to ask for a plan is exactly the one who meets the download as
/// an unexplained stall (the same argument as [`warn_source_builds`]).
fn report_zephyr_modules(index: &SdkIndex, board: &str) {
    let Some(entry) = index.board.get(board) else {
        return;
    };
    if entry.platform.as_deref() != Some("zephyr") {
        return;
    }
    if index.zephyr_module.is_empty() {
        return;
    }

    let mut fetched: Vec<(&String, &ZephyrModule)> = index
        .zephyr_module
        .iter()
        .filter(|(_, m)| m.is_fetched())
        .collect();
    // Largest first: the point of the list is what it COSTS, and a reader
    // scanning for the expensive rows should not have to sort alphabetically
    // ordered megabytes in their head.
    fetched.sort_by_key(|(name, m)| (std::cmp::Reverse(m.approx_mb.unwrap_or(0)), *name));

    let total: u64 = fetched.iter().filter_map(|(_, m)| m.approx_mb).sum();
    eprintln!(
        "  west modules: {} fetched by `west update`, ~{} MB checked out:",
        fetched.len(),
        total
    );
    for (name, m) in &fetched {
        // `needed_by` empty on a FETCHED module is the interesting case — it
        // says we pay for something no board here was measured to need — so it
        // is called out rather than rendered as an empty list.
        let who = if m.needed_by.is_empty() {
            "no measured consumer".to_string()
        } else {
            m.needed_by.join(", ")
        };
        eprintln!(
            "    {:<16} {:>6} MB  [{}]  {}",
            name,
            m.approx_mb.map(|v| v.to_string()).unwrap_or_default(),
            m.lines.join("/"),
            who
        );
        if let Some(why) = &m.why {
            eprintln!("      {why}");
        }
    }

    let withheld: Vec<(&String, &ZephyrModule)> = index
        .zephyr_module
        .iter()
        .filter(|(_, m)| !m.is_fetched())
        .collect();
    if !withheld.is_empty() {
        let saved: u64 = withheld.iter().filter_map(|(_, m)| m.approx_mb).sum();
        eprintln!(
            "  west modules NOT fetched ({} declared, ~{} MB not paid): {}",
            withheld.len(),
            saved,
            withheld
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        eprintln!(
            "    A downstream that needs one adds it to its OWN manifest's \
             name-allowlist — an `import:`ed manifest composes, it does not \
             inherit ours as a ceiling."
        );
    }
    // Said here rather than in the index comment alone, because this is where
    // someone reads the number and then measures their own tree. `west update`
    // does not prune, so a populated workspace shows no change.
    eprintln!(
        "    (Sizes are of a populated workspace. `west update` never PRUNES, so \
         dropping a module reclaims nothing in an existing one — it is a \
         fresh-workspace saving.)"
    );
}

/// One-line description of the planned action (mirrors `disposition`, but for an
/// already-resolved [`InstallAction`]).
fn describe(action: &InstallAction, version: &str, host: &str) -> String {
    match action {
        InstallAction::Present => format!("present {version} (skip)"),
        InstallAction::Prebuilt { .. } => format!("prebuilt {version} (dist {host})"),
        // issue 1259 — unpacked here, post-install outstanding. Says which of
        // the two it is doing, because "already present" and "present but not
        // usable" print the same line otherwise, and that was the bug.
        InstallAction::Complete { why, .. } => {
            format!("completing {version} (unpacked; {why})")
        }
        // phase-447 D1 — a prebuilt refused by its floor says WHY, here in the
        // plan, so `--dry-run` shows the fallback before anything runs.
        InstallAction::Source {
            refused: Some(why), ..
        } => format!("source build {version} ({why})"),
        InstallAction::Source { .. } => format!("source build {version} (no prebuilt for {host})"),
        InstallAction::Refused { reason } => format!("REFUSED {version} ({reason})"),
        InstallAction::Unavailable => {
            format!("UNAVAILABLE {version} (no prebuilt for {host}, no source)")
        }
    }
}

/// A `--check` that was GIVEN a board must still resolve it — phase-422 W7.
///
/// Returns the notice to print, or `None` when no board was named. Split out of
/// `run` so the contract has a test at all — but be precise about what that
/// buys: the DEFECT was dispatch order (the `--check` arm returned before the
/// board was ever looked up), and a unit test on this function cannot see
/// dispatch order. It binds the rule; the single call site above is what makes
/// the rule reachable, and only running the binary proves that.
/// phase-517 W3 — the index key a board word provisions, through the one join
/// ([`BoardCatalog::setup_board`]): an index key answers itself, a descriptor
/// alias (`baremetal`) resolves to its key (`mps2-an385-baremetal`) and
/// says so. With no catalog to read (an index outside any SDK root) the word is
/// returned unchanged, so the index lookup that follows refuses it as before.
///
/// Phase-577 W10 -- a catalog board that reaches no index key but states
/// `[board.provisioning] tools` is provisioned from those: its entry is added
/// to `index` under the word ([`declared_board_entry`]), so every step after
/// this one (packages, the RMW axis, the build-road tools) treats it as an
/// index board.
pub fn canonical_setup_board(
    index: &mut SdkIndex,
    sdk_root: Option<&std::path::Path>,
    word: &str,
) -> Result<String> {
    canonical_setup_board_in(index, sdk_root, None, word)
}

/// [`canonical_setup_board`] for the workspace `dir` is in ([`setup_catalog`];
/// `None` is the current directory's).
fn canonical_setup_board_in(
    index: &mut SdkIndex,
    sdk_root: Option<&std::path::Path>,
    dir: Option<&std::path::Path>,
    word: &str,
) -> Result<String> {
    use crate::orchestration::board_descriptor::SetupBoard;
    if index.board.contains_key(word) {
        return Ok(word.to_string());
    }
    let Some(catalog) = (match sdk_root {
        Some(r) => setup_catalog(r, dir)?,
        None => None,
    }) else {
        return Ok(word.to_string());
    };
    if let Some(key) = adopt_declared_board(index, &catalog, word)? {
        let packages = &index.board[&key].packages;
        eprintln!(
            "nros setup: board `{word}` has no index row; provisioning what its \
             [board.provisioning] tools declare: {}",
            if packages.is_empty() {
                "(nothing)".to_string()
            } else {
                packages.join(", ")
            }
        );
        return Ok(key);
    }
    match catalog.setup_board(word, &|k| index.board.contains_key(k)) {
        Ok(SetupBoard::Key(k)) => Ok(k),
        Ok(SetupBoard::Alias { key, .. }) => {
            eprintln!("nros setup: board `{word}` is provisioned as `{key}`");
            Ok(key)
        }
        Err(why) => {
            let mut known: Vec<&str> = index.board.keys().map(String::as_str).collect();
            known.sort_unstable();
            bail!("nros setup: {why}. Index boards: {}.", known.join(", "))
        }
    }
}

/// The board catalog `nros setup` resolves a board against: the one `nros
/// build` resolves against for the workspace `dir` sits in
/// ([`crate::cmd::board::catalog_for_dir`]) -- the SDK's boards,
/// `$NROS_EXTRA_BOARD_PATH`, and the board packages the workspace carries --
/// so a board a workspace builds on is a board setup can provision (#6094).
/// `dir` is the workspace `--workspace` names, else the current directory.
///
/// `Ok(None)` when the SDK's own catalog does not load (an index outside any
/// SDK root): callers then pass the word through, as before.
///
/// # Errors
///
/// A board package in the workspace that does not load, which `nros build`
/// refuses too: provisioning around it would answer for a board that is not
/// the one the build reads.
fn setup_catalog(
    sdk_root: &Path,
    dir: Option<&Path>,
) -> Result<Option<crate::orchestration::board_descriptor::BoardCatalog>> {
    let here;
    let dir = match dir {
        Some(d) => d,
        None => {
            here = std::env::current_dir().wrap_err("nros setup: resolve the current directory")?;
            here.as_path()
        }
    };
    match crate::cmd::image_facts::workspace_root_from(dir) {
        Some(ws) => crate::cmd::board::workspace_catalog(sdk_root, &ws)
            .map(Some)
            .wrap_err_with(|| {
                format!(
                    "nros setup: the board packages of the workspace at {}",
                    ws.display()
                )
            }),
        None => Ok(crate::orchestration::board_descriptor::BoardCatalog::load(sdk_root).ok()),
    }
}

/// Phase-577 W10 -- the index entry a catalog board with no index row
/// declares: its `[board.provisioning] tools`, each an index package name.
/// `None` when the word reaches an index key (the alias road answers it), when
/// no single board answers to it, or when that board declares no
/// `[board.provisioning]` (the catalog's refusal then says what to add).
///
/// The entry comes with the key it is filed under: the board's first name,
/// whichever of its names the user typed, so two spellings of one board never
/// make two index rows.
///
/// # Errors
///
/// A declared name the index does not have, naming the board's file.
pub(crate) fn declared_board_entry(
    index: &SdkIndex,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    word: &str,
) -> Result<Option<(String, crate::orchestration::sdk_index::BoardEntry)>> {
    let is_key = |k: &str| index.board.contains_key(k);
    if catalog.setup_board(word, &is_key).is_ok() {
        return Ok(None);
    }
    let named: Vec<_> = catalog
        .descriptors()
        .iter()
        .filter(|d| d.answers_to(word) && d.setup_key(&is_key).is_none())
        .collect();
    let [d] = named.as_slice() else {
        return Ok(None);
    };
    let Some(prov) = d.provisioning.as_ref() else {
        return Ok(None);
    };
    let known = |n: &str| {
        index.tool.contains_key(n) || index.source.contains_key(n) || index.gated.contains_key(n)
    };
    let unknown: Vec<&str> = prov
        .tools
        .iter()
        .map(String::as_str)
        .filter(|n| !known(n))
        .collect();
    if !unknown.is_empty() {
        bail!(
            "nros setup: board `{word}` ({}) declares [board.provisioning] tools the SDK \
             index has no package for: {}. Each must name an index `[tool.*]`, `[source.*]` \
             or `[gated.*]` package (`nros toolchain list --available` names them).",
            d.source.as_deref().unwrap_or("its nros-board.toml"),
            unknown.join(", ")
        );
    }
    let key = d.names.first().cloned().unwrap_or_else(|| word.to_string());
    Ok(Some((
        key,
        crate::orchestration::sdk_index::BoardEntry {
            platform: Some(d.platform.kebab().to_string()),
            packages: prov.tools.clone(),
            ..Default::default()
        },
    )))
}

/// Phase-577 W10 -- add a declared board's entry ([`declared_board_entry`])
/// to `index` and return the key it is filed under. The one step both roads
/// take: `nros setup <board>` and the lazy auto-setup before a build.
///
/// # Errors
///
/// As [`declared_board_entry`].
pub(crate) fn adopt_declared_board(
    index: &mut SdkIndex,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    word: &str,
) -> Result<Option<String>> {
    let Some((key, entry)) = declared_board_entry(index, catalog, word)? else {
        return Ok(None);
    };
    index.board.insert(key.clone(), entry);
    Ok(Some(key))
}

fn check_board_argument(index: &SdkIndex, board: Option<&str>) -> Result<Option<String>> {
    let Some(board) = board else {
        return Ok(None);
    };
    resolve_packages(index, board)?;
    Ok(Some(format!(
        "nros setup: board '{board}' resolves. --check walks the \
         [system.*]/[rust.*]/[python.*] classes, which the board does not \
         narrow; use `nros setup {board}` to see its package set."
    )))
}

/// Resolve a board to its SDK package set from the index `[board.*]` table — the
/// board→toolchain SSOT (Phase 191.1). No board-name guessing: an unknown board
/// is a clear error listing the known boards, not a silent wrong package set
/// (the failure mode the old keyword heuristic had — it mis-resolved ESP32-C3 as
/// Xtensa). Adding a board is a `[board.<name>]` entry, no code change.
pub fn resolve_packages<'i>(index: &'i SdkIndex, board: &str) -> Result<Vec<&'i str>> {
    // phase-500 W5 — a retired board key (`native`, `posix`) is REFUSED naming
    // its replacement, ahead of the lookup: W1 kept `nros setup native` as a
    // deprecated alias of `linux` for one cycle, and that cycle is over.
    if let Some(hint) = nros_entry_lower::retired_board_key_hint(board) {
        bail!("nros setup: {hint}");
    }
    match index.board.get(board) {
        Some(entry) => Ok(entry.packages.iter().map(String::as_str).collect()),
        None => {
            let mut known: Vec<&str> = index.board.keys().map(String::as_str).collect();
            known.sort_unstable();
            bail!(
                "nros setup: unknown board '{board}'. Known boards: {}. \
                 Add a [board.{board}] entry to nros-sdk-index.toml.",
                if known.is_empty() {
                    "(none in index)".to_string()
                } else {
                    known.join(", ")
                }
            )
        }
    }
}

/// Resolve `board.packages ∪ rmw.packages` (Phase 191.6.a). RMW is an axis
/// orthogonal to the board: the board contributes its platform/toolchain
/// packages, the chosen RMW its host daemon/tool (`zenohd` / `xrce-agent` /
/// `cyclonedds`) — no `board×rmw` pair enumeration. `rmw=None` defaults to
/// `zenoh`. A legacy index with no `[rmw.*]` table adds no RMW packages; an
/// unknown RMW name errors (listing the known ones). The board's build-road
/// tools ([`road_build_tools`]) are folded in last.
pub fn resolve_packages_with_rmw<'i>(
    index: &'i SdkIndex,
    board: &str,
    rmw: Option<&str>,
) -> Result<Vec<&'i str>> {
    let mut packages = resolve_packages(index, board)?;
    // A legacy index without the RMW axis contributes no RMW packages.
    let rmw = rmw.unwrap_or("zenoh");
    match index.rmw.get(rmw) {
        _ if index.rmw.is_empty() => {}
        Some(entry) => {
            for pkg in &entry.packages {
                let p = pkg.as_str();
                if !packages.contains(&p) {
                    packages.push(p);
                }
            }
        }
        None => {
            let mut known: Vec<&str> = index.rmw.keys().map(String::as_str).collect();
            known.sort_unstable();
            bail!(
                "nros setup: unknown rmw '{rmw}'. Known RMWs: {}.",
                known.join(", ")
            );
        }
    }
    for tool in road_build_tools(index, board) {
        if !packages.contains(&tool) {
            packages.push(tool);
        }
    }
    Ok(packages)
}

// Issues 1839, 3037, 3042, 1304.
/// The build-road tools a board's set must carry.
///
/// RFC-0104 D10 took Corrosion's configure-time fetch away: a configure with no
/// Corrosion in the store refuses and names `nros setup`. The board's
/// `packages` list never named it, because the fetch used to cover for it, so
/// the book's own `nros setup linux` produced a host every C/C++ configure
/// refused. Whether a board needs them is not authored per board -- that would
/// be a second, hand-kept answer to a question the builder already decides. It
/// is [`crate::builder::plan::driver_for`] asked for a graph that crosses
/// languages: a platform with ANY road for one needs them, and one that refuses
/// (esp32) never does. The device road is not the question. Before an image
/// builds, `nros build` runs the host metadata probe of each of its C and C++
/// nodes and the entity census's host build, both host cmake builds that need
/// what they need whatever the board, so a `West` board (Zephyr, whose device
/// build is its own cmake project) needs them as much as a `CMake` one. A
/// Rust-only image does not use them; `nros setup` does not know the language,
/// so it provisions for the roads the board can take, exactly as it already
/// provisions Rust for every board.
///
/// WHICH tools is not answered here either: it is every store tool of
/// [`crate::builder::preflight::HOST_BUILD_NEEDS`], the declaration the
/// host-build preflight checks. It used to name Corrosion alone, so
/// `nros setup` left the census without ninja.
///
/// Empty for a board with no `platform` (nothing to ask); a tool missing from
/// the index (a legacy or test index) is skipped, since there is nothing to
/// install.
pub fn road_build_tools<'i>(index: &'i SdkIndex, board: &str) -> Vec<&'i str> {
    use crate::builder::plan::{Driver, driver_for};
    let Some(platform) = index.board.get(board).and_then(|b| b.platform.as_deref()) else {
        return Vec::new();
    };
    if !matches!(driver_for(platform, true), Ok(Driver::CMake | Driver::West)) {
        return Vec::new();
    }
    crate::builder::preflight::host_build_store_tools()
        .filter_map(|t| index.tool.get_key_value(t).map(|(k, _)| k.as_str()))
        .collect()
}

/// How `name` would be provisioned on `host`, per the index.
fn disposition(index: &SdkIndex, name: &str, host: &str) -> String {
    if let Some(tool) = index.tool.get(name) {
        if tool.dist_for(host).is_some() {
            format!("prebuilt {} (dist {host})", tool.version)
        } else if tool.source.is_some() {
            format!("source build {} (no prebuilt for {host})", tool.version)
        } else {
            format!(
                "UNAVAILABLE {} (no prebuilt for {host}, no source)",
                tool.version
            )
        }
    } else if let Some(src) = index.source.get(name) {
        format!("source {} (built with the app)", src.version)
    } else if let Some(g) = index.gated.get(name) {
        format!(
            "license-gated {} (set ${}{})",
            g.version,
            g.env,
            g.installer
                .as_deref()
                .map(|i| format!(", via {i}"))
                .unwrap_or_default()
        )
    } else {
        "NOT in index (add to nros-sdk-index.toml — 187.5)".to_string()
    }
}

// Listings go to STDOUT (pipeable: `nros setup --list | grep …`);
// progress/diagnostics elsewhere in this file stay on stderr.
fn print_list(index: &SdkIndex) {
    println!("nros toolchain list --available:");
    for (name, t) in &index.tool {
        println!("  [tool]   {name:<22} {}", t.version);
    }
    for (name, s) in &index.source {
        println!("  [source] {name:<22} {}", s.version);
    }
    for (name, g) in &index.gated {
        println!("  [gated]  {name:<22} {} (${})", g.version, g.env);
    }
    // issue 2716 -- what `just doctor` reads to warn about a retired tool's
    // store dir, so the shell never parses the index itself.
    for (name, r) in &index.retired {
        println!("  [retired] {name:<21} {} -- {}", r.since, r.reason);
    }
}

fn print_licenses(index: &SdkIndex) {
    if index.gated.is_empty() {
        println!("nros setup --licenses: no license-gated packages");
        return;
    }
    println!("nros setup --licenses (install these yourself; never fetched):");
    for (name, g) in &index.gated {
        println!(
            "  {name:<16} {} — set ${}{}",
            g.version,
            g.env,
            g.installer
                .as_deref()
                .map(|i| format!(" (via {i})"))
                .unwrap_or_default()
        );
    }
}

// ---------------------------------------------------------------------------
// phase-327 W2 (RFC-0062) — the `[system.*]` OS-package layer.
// ---------------------------------------------------------------------------

/// Detect the host's package manager: `/etc/os-release` `ID`/`ID_LIKE`
/// first (works even when several managers are installed), then a
/// `command -v` probe as fallback.
///
/// No macOS arm (issue 0916). This returned `Some("brew")` for
/// `env::consts::OS == "macos"`, added by phase-327 — after phase-260 dropped
/// macOS as a host, whose acceptance reads "No `apple`/`darwin`/`APPLE` branch
/// in nano-ros source/CMake/CI". `"macos"` is the same claim in a spelling that
/// criterion did not name, which is why it survived the sweep.
///
/// Removing it rather than keeping it is the honest end: nano-ros does not
/// BUILD on macOS (`nros-platform-posix/src/timer.c` calls `timer_create`,
/// which macOS does not implement; `nros-board-linux` calls
/// `sched_setaffinity`, which libc does not define for apple), so naming a
/// package manager there offers a first step down a road with no second one.
/// A macOS host now falls through to `None`, which callers already render as
/// "<no supported package manager detected>" — the same shape phase-260 W3
/// chose for the planner: "an explicit unsupported-host error, not a silent
/// route".
pub(crate) fn detect_package_manager() -> Option<&'static str> {
    if let Ok(os_release) = std::fs::read_to_string("/etc/os-release") {
        let mut ids = String::new();
        for line in os_release.lines() {
            if let Some(v) = line
                .strip_prefix("ID=")
                .or_else(|| line.strip_prefix("ID_LIKE="))
            {
                ids.push(' ');
                ids.push_str(v.trim_matches('"'));
            }
        }
        for token in ids.split_whitespace() {
            match token {
                "debian" | "ubuntu" => return Some("apt"),
                "fedora" | "rhel" | "centos" => return Some("dnf"),
                "arch" => return Some("pacman"),
                _ => {}
            }
        }
    }
    for (cmd, mgr) in [
        ("apt-get", "apt"),
        ("dnf", "dnf"),
        ("pacman", "pacman"),
        ("brew", "brew"),
    ] {
        if command_exists(cmd) {
            return Some(mgr);
        }
    }
    None
}

fn command_exists(cmd: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let p = dir.join(cmd);
        p.is_file()
            && std::fs::metadata(&p)
                .map(|m| {
                    use std::os::unix::fs::PermissionsExt;
                    m.permissions().mode() & 0o111 != 0
                })
                .unwrap_or(false)
    })
}

/// The composed native install command for `manager` over `packages`.
/// One command, the user's to run — sudo is spelled out where the manager
/// needs it (brew must NOT run under sudo).
///
/// # apt retries behind an `apt-get update`
///
/// A container image ships with an EMPTY `/var/lib/apt/lists`, and
/// `apt-get install` against an empty index does not say "no index" — it says
/// `E: Unable to locate package libglib2.0-dev` for a package that plainly
/// exists. So the failure reads as a bad package NAME, and the names were
/// checked and correct. That cost the nightly esp32 lane a third consecutive
/// red (behind issues 1025 and 1070, each of which had to be fixed before this
/// one became visible at all).
///
/// It is a RETRY rather than an unconditional `apt-get update &&` because an
/// update needs the NETWORK. A host that is offline with a warm index installs
/// fine today, and prefixing the update would break exactly that host to fix a
/// different one. Ordering it install-first keeps the warm path untouched — no
/// network, no wait — and pays the update only where the first attempt failed,
/// which is the cold-container case this exists for.
///
/// The cost is that a GENUINE failure (a package that really is missing) prints
/// its error twice. That is the right trade: the second one is the real answer,
/// and both name the package.
pub(crate) fn native_install_command(manager: &str, packages: &[String]) -> String {
    let list = packages.join(" ");
    match manager {
        "apt" => format!(
            "sudo apt-get install -y {list} \
             || {{ sudo apt-get update && sudo apt-get install -y {list}; }}"
        ),
        "dnf" => format!("sudo dnf install -y {list}"),
        "pacman" => format!("sudo pacman -S --needed {list}"),
        "brew" => format!("brew install {list}"),
        other => format!("<install via {other}: {list}>"),
    }
}

/// One entry's probe result.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProbeResult {
    Present,
    Missing,
    /// No probe declared, or the probe kind is not answerable on this host
    /// (e.g. `sharedlib` off Linux) — composed into the plan, not counted
    /// as missing.
    Unknown,
}

/// issue 0487 — probes are OR-ed: PRESENT if any declared probe finds the
/// dependency, MISSING only if at least one could answer and none did, UNKNOWN
/// if none was answerable on this host.
///
/// The schema used to allow exactly one probe, on the assumption that every
/// dependency has one right existence test. libgcrypt refuted it — Arch's 1.12
/// ships `libgcrypt.pc` and no `libgcrypt-config`, Ubuntu 22.04's 1.9 ships the
/// script and no `.pc` — so either probe alone is a false negative on one of
/// the two hosts. A false negative here does not degrade gracefully: it hard-
/// blocks `nros setup --tool esp32-qemu` and prints a sudo command for a
/// Which provider satisfies a prereq, and at what version (phase-404 W2/W3).
///
/// Walks `provider_chain()` IN ORDER and stops at the first provider that
/// satisfies — not the first that is merely present, which is the distinction
/// W1's version constraint bought.
///
/// ENGAGED ONLY when the entry authors `providers = [..]`. An entry with the
/// single `provider` field keeps its existing probe exactly, so this is
/// additive: no declared prerequisite changes behaviour until someone opts it
/// in. Zero entries used `providers` before phase-404, so the blast radius is
/// whatever the index opts in, one entry at a time.
///
/// `offline` drops `System` from consideration rather than reordering the
/// chain — RFC-0062 amendment 2 decides preference is a DEFAULT and offline is
/// an override, which is the same shape as every other escape hatch here.
fn satisfied_by(
    index: &SdkIndex,
    key: &str,
    dep: &crate::orchestration::sdk_index::PrereqDep,
    base: Option<&std::path::Path>,
    offline: bool,
) -> Option<(crate::orchestration::sdk_index::Provider, Option<String>)> {
    use crate::orchestration::sdk_index::Provider;
    for provider in dep.provider_chain() {
        match provider {
            Provider::System => {
                if offline {
                    continue;
                }
                if run_probe_in(dep.check.as_ref(), base) == ProbeResult::Present {
                    let version = dep
                        .check
                        .as_ref()
                        .and_then(|c| c.cmd.as_ref().zip(c.version.as_ref()))
                        .and_then(|(cmd, c)| probed_version(cmd, c));
                    return Some((Provider::System, version));
                }
            }
            Provider::Sdk => {
                // `source` names the `[tool.*]` key when it differs from the
                // prereq key; absent, the prereq key IS the tool key.
                let tool_key = dep.source.as_deref().unwrap_or(key);
                if let Some(tool) = index.tool.get(tool_key)
                    && tool_pin_status(index, tool_key, tool).0
                {
                    return Some((Provider::Sdk, Some(tool.version.clone())));
                }
            }
            Provider::Source | Provider::Submodule => {
                if run_probe_in(dep.check.as_ref(), base) == ProbeResult::Present {
                    return Some((provider, None));
                }
            }
        }
    }
    None
}

/// How a satisfied prereq is named in `--check` output (phase-404 W3).
///
/// Not cosmetic. The whole point of preferring a system copy is that we can
/// then TELL when it was preferred: without this line, a host that quietly used
/// its own `openocd` 0.11 looks identical to one running the pinned dist, and
/// "works on my machine" becomes unfalsifiable. Same reasoning as issue 0929's
/// smoke probes asserting on output rather than exit status.
fn provider_label(p: crate::orchestration::sdk_index::Provider, version: Option<&str>) -> String {
    use crate::orchestration::sdk_index::Provider;
    let name = match p {
        Provider::System => "system",
        Provider::Sdk => "sdk",
        Provider::Source => "source",
        Provider::Submodule => "submodule",
    };
    match version {
        Some(v) => format!("{name} {v}"),
        None => name.to_string(),
    }
}

/// Run `<cmd> <args>` and read the version out of what it prints (phase-404 W1).
///
/// Both streams: a tool is free to print its banner to either, and gdb prints
/// its whole startup diagnostic to stderr.
///
/// The environment is stripped the way issue 0929's smoke probes are, and for
/// the same reason — a version probe must measure the TOOL, not the caller's
/// shell.
fn probed_version(
    cmd: &str,
    c: &crate::orchestration::sdk_index::VersionConstraint,
) -> Option<String> {
    let args = c.run.as_deref().unwrap_or("--version");
    let out = std::process::Command::new(cmd)
        .args(args.split_whitespace())
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .output()
        .ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    crate::orchestration::sdk_index::extract_version(&text, c.after.as_deref())
}
/// package that is already installed.
fn run_probe(check: Option<&crate::orchestration::sdk_index::CheckProbe>) -> ProbeResult {
    run_probe_in(check, None)
}

/// [`run_probe`] with the base directory a `path` probe resolves against.
///
/// phase-398 W2. Split rather than threaded through all nine call sites,
/// because only a provider that HAS a checkout can answer a `path` probe — the
/// OS-package callers have no base and must keep passing none, which then reads
/// `Unknown` rather than inventing a root to test against.
fn run_probe_in(
    check: Option<&crate::orchestration::sdk_index::CheckProbe>,
    base: Option<&std::path::Path>,
) -> ProbeResult {
    let Some(check) = check else {
        return ProbeResult::Unknown;
    };
    let mut answered_missing = false;
    if let Some(cmd) = &check.cmd {
        if command_exists(cmd) {
            // phase-404 W1 — present is not the same as SATISFYING. A host
            // with `openocd` 0.11.0 answers this branch `Present` today, which
            // is what makes "prefer the system copy when it is good enough"
            // undecidable: nothing could express "good enough".
            match &check.version {
                None => return ProbeResult::Present,
                Some(c) => match probed_version(cmd, c) {
                    // Unreadable version is NOT satisfaction. A tool whose
                    // output we cannot parse might be any version, and
                    // guessing in the permissive direction is how a too-old
                    // system copy gets preferred over a correct dist.
                    None => answered_missing = true,
                    Some(found) => {
                        if crate::orchestration::sdk_index::version_satisfies(&found, c) {
                            return ProbeResult::Present;
                        }
                        answered_missing = true;
                    }
                },
            }
        } else {
            answered_missing = true;
        }
    }
    if let Some(lib) = &check.sharedlib
        && std::env::consts::OS == "linux"
        && let Ok(out) = std::process::Command::new("ldconfig").arg("-p").output()
    {
        let listing = String::from_utf8_lossy(&out.stdout);
        // PREFIX match: distros version the soname differently
        // (libclang-14.so.1 vs libclang.so.16), so `sharedlib = "libclang"`
        // matches any of them; an exact soname still works as a probe.
        if listing
            .lines()
            .any(|l| l.trim_start().starts_with(lib.as_str()))
        {
            return ProbeResult::Present;
        }
        answered_missing = true;
    }
    if let Some(hdr) = &check.header
        && std::env::consts::OS == "linux"
    {
        // issue 0603 — the probe for a `-dev` package whose consumer COMPILES
        // against it. `sharedlib` cannot answer this: it prefix-matches the
        // versioned SONAME the RUNTIME package ships, so mbedTLS read as
        // present on a host carrying only `libmbedtls14`, and the sweep died
        // twenty minutes later inside a vendored TU.
        //
        // Default search path only, and no compiler invocation: this runs for
        // every entry on every `nros setup`, and a probe that shells a compiler
        // would cost more than the check is worth. A package that installs
        // outside these roots wants `pkg_config` or `sharedlib` instead.
        let multiarch = ["aarch64-linux-gnu", "x86_64-linux-gnu"];
        let mut roots: Vec<std::path::PathBuf> = vec![
            std::path::PathBuf::from("/usr/include"),
            std::path::PathBuf::from("/usr/local/include"),
        ];
        roots.extend(
            multiarch
                .iter()
                .map(|m| std::path::PathBuf::from("/usr/include").join(m)),
        );
        if roots.iter().any(|r| r.join(hdr).exists()) {
            return ProbeResult::Present;
        }
        answered_missing = true;
    }
    if let Some(pc) = &check.pkg_config {
        // No pkg-config on the host: this probe cannot answer, which is NOT the
        // same as the dependency being absent — leave `answered_missing` alone.
        if let Ok(status) = std::process::Command::new("pkg-config")
            .args(["--exists", pc])
            .status()
        {
            if status.success() {
                return ProbeResult::Present;
            }
            answered_missing = true;
        }
    }
    // phase-398 W2 — `runs`: the resolved binary EXECUTES. `cmd` above is a
    // PATH lookup and cannot see a store dist at all; this is the probe the
    // libslirp failure needed, where the path existed and the loader disagreed.
    if let Some(line) = &check.runs {
        let mut it = line.split_whitespace();
        if let Some(exe) = it.next() {
            let args: Vec<&str> = it.collect();
            match std::process::Command::new(exe)
                .args(&args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                Ok(st) if st.success() => return ProbeResult::Present,
                // Ran and failed: a loader error, a missing sub-dependency, a
                // broken dist. That IS absent for our purposes.
                Ok(_) => answered_missing = true,
                // Could not spawn at all. `command_exists` distinguishes "not
                // installed" from "here but unrunnable"; without it this would
                // report a foreign-platform tool as broken rather than
                // unanswerable.
                Err(_) if command_exists(exe) => answered_missing = true,
                Err(_) => {}
            }
        }
    }
    // phase-398 W2 — `path`: a file inside the provider's checkout. Answerable
    // only with a base; without one the probe abstains rather than guessing a
    // root, which is the same `Unknown` discipline `sharedlib` uses off Linux.
    if let Some(rel) = &check.path {
        if let Some(base) = base {
            if base.join(rel).exists() {
                return ProbeResult::Present;
            }
            answered_missing = true;
        }
    }
    // RFC-0097 D12 — "can the build's interpreter import it", the question
    // `scripts/cyclonedds/msg_to_cyclone_idl.py` asks before choosing a rung.
    // A host with no `python3` cannot answer it, and "cannot ask" is not
    // "absent" — same discipline as `pkg_config` above.
    if let Some(module) = &check.python_import {
        if let Ok(st) = std::process::Command::new("python3")
            .args(["-c", &format!("import {module}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            if st.success() {
                return ProbeResult::Present;
            }
            answered_missing = true;
        }
    }
    // RFC-0097 D12 — an explicit override the build honours. Set-but-nowhere is
    // NOT satisfaction: that is a misconfiguration, and reporting it as present
    // is how the build failure lands with no clue attached.
    if let Some(var) = &check.env {
        match std::env::var_os(var) {
            Some(v) if std::path::Path::new(&v).is_dir() => return ProbeResult::Present,
            _ => answered_missing = true,
        }
    }
    if answered_missing {
        ProbeResult::Missing
    } else {
        ProbeResult::Unknown
    }
}

/// `nros setup --system [--check|--sudo]`.
///
/// Print mode composes ONE native install command for the packages whose
/// probe does not report present, plus a per-key `why` listing so the user
/// can prune — and exits 0 (a missing OS package must never abort the
/// sudo-less remainder of a setup flow; issue 0368 F1). `--check` reports
/// probe results and exits 1 on any missing (the doctor surface). `--sudo`
/// executes the composed command.
/// The part of the OS-package closure one caller asks for: the `[prereq.*]`
/// keys it names, and the `nros setup` arguments that ask for exactly them
/// again (for the printed `--sudo` re-run line).
struct SystemScope<'a> {
    keys: std::collections::BTreeSet<String>,
    rerun: &'a [&'a str],
}

fn run_system(
    index: &SdkIndex,
    check_only: bool,
    run_sudo: bool,
    repo_root: Option<&std::path::Path>,
    roles: &[String],
    only: Option<&SystemScope<'_>>,
) -> Result<()> {
    // W4's retirement notice, WIRED — the step phase-383 W1.f skipped, which is
    // why that deprecation reached nobody.
    for w in index
        .deprecated_system_table_warnings(crate::orchestration::image::deprecation_suppressed())
    {
        eprintln!("nros setup: {w}");
    }
    for k in index.duplicate_prereq_keys() {
        eprintln!(
            "nros setup: `{k}` is declared in BOTH [prereq.{k}] and [system.{k}]. \
             The [prereq.*] entry wins; delete the [system.*] one."
        );
    }

    // The line that installs exactly this ask (issue 2099) — `--check`
    // conflicts with `--sudo`, so it is never the line being run here.
    let mut rerun_argv = vec!["--system"];
    for r in roles {
        rerun_argv.extend(["--role", r.as_str()]);
    }
    let system_rerun = match only {
        Some(scope) => sudo_rerun_line(scope.rerun),
        None => sudo_rerun_line(&rerun_argv),
    };

    let mut prereqs = index.prereqs();
    if let Some(scope) = only {
        // phase-517 W4 — a workspace asks for the keys IT names (its builders'
        // host tools and its `<depend>`s), not the index's whole `[prereq.*]`
        // set, which also carries every other board's cross toolchain.
        prereqs.retain(|k, _| scope.keys.contains(k));
        if !prereqs.is_empty() {
            let names: Vec<&str> = prereqs.keys().map(String::as_str).collect();
            println!(
                "nros setup: OS packages the workspace names: {}",
                names.join(", ")
            );
        }
        if prereqs.is_empty() {
            println!("nros setup: the workspace names no OS package beyond its boards' own.");
            return Ok(());
        }
    }
    if !roles.is_empty() {
        // Narrowing is by ROLE, not by name: `just setup linux` wants the host
        // facts, and telling that user about `gcc-riscv64-unknown-elf` is noise
        // — which is how a real missing package gets scrolled past.
        let want: std::collections::BTreeSet<&str> = roles.iter().map(String::as_str).collect();
        for r in &want {
            if !matches!(*r, "package" | "workspace" | "infra" | "vendor") {
                bail!(
                    "nros setup --role {r}: unknown role. \
                     One of: package, workspace, infra, vendor."
                );
            }
        }
        prereqs.retain(|_k, d| {
            let name = match d.role {
                crate::orchestration::sdk_index::PrereqRole::Package => "package",
                crate::orchestration::sdk_index::PrereqRole::Workspace => "workspace",
                crate::orchestration::sdk_index::PrereqRole::Infra => "infra",
                crate::orchestration::sdk_index::PrereqRole::Vendor => "vendor",
                crate::orchestration::sdk_index::PrereqRole::Buildtool => "buildtool",
                // Unclassified must not silently vanish under a filter: it is
                // what `check-prereq-roles` exists to catch, so surface it.
                crate::orchestration::sdk_index::PrereqRole::Unclassified => "unclassified",
            };
            want.contains(name) || name == "unclassified"
        });
        if prereqs.is_empty() {
            println!(
                "nros setup --system --role {}: no key carries that role.",
                roles.join(",")
            );
            return Ok(());
        }
    }
    if prereqs.is_empty() {
        println!("nros setup --system: index declares no [prereq.*] / [system.*] entries.");
        return Ok(());
    }
    let manager = detect_package_manager();
    let ctx = crate::orchestration::sdk_index::PrereqContext::from_env();
    let offline = std::env::var_os("NROS_OFFLINE").is_some();
    // phase-447 E2 — ONE classification per entry, shared with the install
    // paths (`prereq_state`), so `--system` and a tool's own gate cannot
    // disagree about whether a key is missing or who provides it.
    type Row<'a> = (
        &'a String,
        &'a crate::orchestration::sdk_index::PrereqDep,
        PrereqState,
        Option<String>,
    );
    let states: Vec<Row<'_>> = prereqs
        .iter()
        .map(|(key, dep)| {
            let base = repo_root.and_then(|r| index.prereq_checkout_dir(key, dep, r));
            let (state, label) = classify_prereq(index, key, dep, base.as_deref(), offline);
            (key, dep, state, label)
        })
        .collect();
    let mut state_of = |k: &str| {
        states
            .iter()
            .find(|(key, ..)| key.as_str() == k)
            .map(|(_, _, s, _)| s.clone())
            .unwrap_or(PrereqState::Present)
    };
    let ledger = SessionLedger::from_env();
    // `--sudo` never consults the ledger: "you were told" is not "installed".
    let asked = if run_sudo {
        Default::default()
    } else {
        ledger.asked()
    };

    if check_only {
        let present = states
            .iter()
            .filter(|s| s.2 == PrereqState::Present)
            .count();
        let missing: Vec<&Row<'_>> = states
            .iter()
            .filter(|s| matches!(s.2, PrereqState::Missing | PrereqState::Store(_)))
            .collect();
        let unknown: Vec<&Row<'_>> = states
            .iter()
            .filter(|s| s.2 == PrereqState::Unknown)
            .collect();
        println!(
            "nros setup --system --check: {present} present, {} missing, {} unprobed",
            missing.len(),
            unknown.len()
        );
        // phase-404 W3 — say WHICH provider won, for every entry that had a
        // choice. Printed even when everything is green: the interesting case
        // is a green run whose provider is not the one you expected.
        for (key, _, _, label) in &states {
            if let Some(label) = label {
                println!("  [OK]      {key} — via {label}");
            }
        }
        for (key, dep, state, _) in &missing {
            let via = match state {
                PrereqState::Store(t) => format!(" (sudo-less: nros setup --tool {t})"),
                _ => String::new(),
            };
            println!(
                "  [MISSING] {key}{}{via}",
                dep.why
                    .as_deref()
                    .map(|w| format!(" — {w}"))
                    .unwrap_or_default()
            );
        }
        for (key, ..) in &unknown {
            println!("  [UNPROBED] {key} (no check declared / not answerable here)");
        }
        if missing.is_empty() {
            return Ok(());
        }
        let ask = session::SystemAsk::collect(
            missing.iter().map(|(k, ..)| (k.as_str(), "--system")),
            &mut state_of,
            &Default::default(),
            &asked,
            false,
        );
        if !ask.os.is_empty() && manager.is_none() {
            bail!(
                "{} system package(s) missing and no package manager detected",
                missing.len()
            );
        }
        ledger.record(ask.asked_keys());
        bail!(
            "{} system package(s) missing.\n{}",
            missing.len(),
            ask.remedy(&prereqs, manager, &ctx, Some(&system_rerun))
                .trim_end()
        );
    }

    let Some(mgr) = manager else {
        println!(
            "nros setup --system: no supported package manager detected \
             (apt/dnf/pacman/brew). The index declares {} [system.*] entries; \
             map your platform in nros-sdk-index.toml.",
            prereqs.len()
        );
        return Ok(());
    };

    // Compose over the entries not confirmed present (probe-first, so re-runs
    // shrink the command instead of repeating it). Since phase-447 E2 this is
    // the ROLE-FILTERED set, through the same chain-aware classification —
    // before, this arm re-read `index.prereqs()` and ran each entry's bare probe,
    // so `--role` narrowed `--check` only and a chain entry (ninja, which the
    // store provides) was asked of apt.
    //
    // phase-398 W5 — the rosdep backend that used to fill an unmapped manager
    // here is DELETED (RFC-0062, amended 2026-08-29). A key this index does
    // not map for this host is simply unmapped, and says so.
    let to_ask: Vec<&str> = states
        .iter()
        .filter(|s| s.2 != PrereqState::Present)
        .map(|s| s.0.as_str())
        .collect();
    if to_ask.is_empty() {
        println!("nros setup --system: every probed [system.*] entry is present.");
        return Ok(());
    }
    let ask = session::SystemAsk::collect(
        to_ask.iter().map(|k| (*k, "--system")),
        &mut state_of,
        &Default::default(),
        &asked,
        true,
    );
    let headline = format!(
        "nros setup --system ({mgr}): {} entr(ies) not confirmed present:",
        ask.os.len() + ask.store.len()
    );
    // Under `--sudo` the command is about to run, so offering to re-run with it
    // would name the line already being executed.
    let rerun = (!run_sudo).then_some(system_rerun.as_str());
    let text = ask.render(&prereqs, Some(mgr), &ctx, &headline, rerun);
    if !text.is_empty() {
        print!("{text}");
    }
    if run_sudo {
        install_system_ask(
            &ask,
            &prereqs,
            Some(mgr),
            &ctx,
            "nros setup --system --sudo",
            &mut run_install_command,
        )?;
    } else {
        ledger.record(ask.asked_keys());
    }
    Ok(())
}

/// One entry's state for the ask (phase-447 E2): present, missing from the OS,
/// unanswerable here — or missing from the system with a provider chain that
/// falls through to a store tool, which is a sudo-less remedy and never an apt
/// line. The provider label comes back too when a chain satisfied the entry,
/// for `--check`'s `[OK] … via` line (phase-404 W3).
fn classify_prereq(
    index: &SdkIndex,
    key: &str,
    dep: &crate::orchestration::sdk_index::PrereqDep,
    base: Option<&Path>,
    offline: bool,
) -> (PrereqState, Option<String>) {
    use crate::orchestration::sdk_index::Provider;
    if dep.providers.is_empty() {
        let state = match run_probe_in(dep.check.as_ref(), base) {
            ProbeResult::Present => PrereqState::Present,
            ProbeResult::Missing => PrereqState::Missing,
            ProbeResult::Unknown => PrereqState::Unknown,
        };
        return (state, None);
    }
    if let Some((p, v)) = satisfied_by(index, key, dep, base, offline) {
        return (PrereqState::Present, Some(provider_label(p, v.as_deref())));
    }
    let tool_key = dep.source.as_deref().unwrap_or(key);
    if dep.provider_chain().contains(&Provider::Sdk) && index.tool.contains_key(tool_key) {
        return (PrereqState::Store(tool_key.to_string()), None);
    }
    (PrereqState::Missing, None)
}

/// [`classify_prereq`] by key, for a plan's injected probe. A key the index
/// does not declare is `Unknown` — never invented as missing.
fn prereq_state(
    index: &SdkIndex,
    prereqs: &std::collections::BTreeMap<String, crate::orchestration::sdk_index::PrereqDep>,
    key: &str,
    repo_root: Option<&Path>,
    offline: bool,
) -> PrereqState {
    let Some(dep) = prereqs.get(key) else {
        return PrereqState::Unknown;
    };
    let base = repo_root.and_then(|r| index.prereq_checkout_dir(key, dep, r));
    classify_prereq(index, key, dep, base.as_deref(), offline).0
}

/// Is `[tool.<name>]` installed at the version the index pins? — issue 0466.
///
/// TWO store layouts are live and they carry DIFFERENT version vocabularies,
/// both declared in the index, so this reads them rather than normalising one
/// into the other:
///
///   * `nros setup --tool` installs a VERSIONED prefix,
///     `<store>/<tool>/<version>/`, keyed on the index's repack id
///     (`0.6.1-nros1`).
///   * the `just workspace install-*` recipes install an UNVERSIONED prefix and
///     stamp `<store>/<tool>/.installed-version` with the UPSTREAM tag
///     (`v0.6.1`) — which the index also declares, as `upstream`.
///
/// Returns `(present, what the store actually holds)`. The second half is the
/// diagnosis for "but I ran the installer": #0493's corrosion sat at 0.5.1
/// against a 0.6.1 pin and surfaced hours later as duplicate `#[no_mangle]`
/// symbols at link time.
///
/// Scope, stated rather than implied: this asks about the SHARED STORE. A tool
/// installed with `--prefix` (the workspace-local `build/qemu`)
/// is deliberately outside it and is not answered here — `--prefix` exists so a
/// checkout can pin its own copy, so "absent from the store" is the correct
/// answer for those, not a false negative.
fn tool_pin_status(index: &SdkIndex, name: &str, tool: &ToolPackage) -> (bool, Vec<String>) {
    let store = crate::orchestration::sdk_store::store_root();
    let _ = index;
    // issue 2716 -- the same presence rule `nros doctor` reports drift with.
    if crate::orchestration::sdk_store::pin_present(&store, name, tool) {
        return (true, Vec::new());
    }
    let stamped = std::fs::read_to_string(store.join(name).join(".installed-version"))
        .ok()
        .map(|v| v.trim().to_string());

    let mut held: Vec<String> = std::fs::read_dir(store.join(name))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    if let Some(found) = stamped {
        held.push(format!(".installed-version={found}"));
    }
    held.sort();
    (false, held)
}

/// The first `[tool.*].smoke` entry that does not work, with what it printed.
///
/// issue 0929. `system = [..]` proves the libraries resolve; this proves the
/// binary does something. `arm-none-eabi-gdb` is why both are needed: it links
/// nothing missing, exits 0, and prints NOTHING, because ARM's embedded Python
/// aborts during init. An exit-status probe calls that healthy.
///
/// Absent `smoke` means no opinion, not a pass — most dists have none yet, and
/// silence must not read as coverage.
fn failing_smoke(
    index: &SdkIndex,
    name: &str,
    tool: &crate::orchestration::sdk_index::ToolPackage,
) -> Option<(String, String)> {
    let _ = index;
    let store = crate::orchestration::sdk_store::store_root();
    let prefix = crate::orchestration::sdk_store::tool_prefix(&store, name, &tool.version);
    failing_smoke_at(&prefix, tool)
}

/// The caller's environment a smoke probe must NOT inherit — correctness, not
/// hygiene, and each name is here for a measured reason.
///
/// A smoke check must measure the DIST, not the caller's shell. On a host with
/// ROS sourced, `LD_LIBRARY_PATH` shadows a bundled library and `PYTHONPATH` /
/// `PYTHONHOME` redirect an embedded interpreter — both measured while
/// diagnosing 0929, where the ROS path in gdb's error text sent the first
/// diagnosis down a blind alley (issue 0774's class). Since phase-447 C1 this
/// also runs on the INSTALL path, where inheriting them would let a dist that
/// only works because of the caller's environment install as if it were fine.
///
/// A list rather than three chained calls so it can be asserted on: dropping a
/// name from it is the mutation this must not survive.
const SMOKE_STRIPPED_ENV: [&str; 3] = ["LD_LIBRARY_PATH", "PYTHONPATH", "PYTHONHOME"];

/// The same question asked of an EXPLICIT prefix — phase-447 C1's second caller.
///
/// [`failing_smoke`] derives the SHARED STORE prefix, which is the right one for
/// `--check`. The install path knows where it just unpacked, and that is not
/// always the store: `--tool <name> --prefix build/qemu` places a tool
/// workspace-locally on purpose, so a store-derived path would probe a
/// DIFFERENT copy (or, on a host that has never run `nros setup`, nothing at
/// all) and report a verdict about neither.
fn failing_smoke_at(
    prefix: &Path,
    tool: &crate::orchestration::sdk_index::ToolPackage,
) -> Option<(String, String)> {
    // issue 1259 — a probe's argv is relative to the tool's ROOT, which is the
    // prefix for every dist repackaged into the mirror shape and one level down
    // for an upstream tarball that carries its own top-level directory. Before
    // `subdir` there was no way to write a probe for the second kind that did
    // not restate the pinned version in the argv, and the smoke-or-reason
    // baseline recorded exactly that as the reason the Zephyr SDK had none.
    let root = tool.root_of(prefix);
    let host = crate::orchestration::sdk_index::host_key();
    // issue 1744 — a probe scoped to other hosts is not this host's to run.
    for probe in tool.smoke.iter().filter(|p| p.applies_to(&host)) {
        let mut argv = probe.run.split_whitespace();
        let Some(exe) = argv.next() else { continue };
        let mut cmd = std::process::Command::new(root.join(exe));
        cmd.args(argv);
        for var in SMOKE_STRIPPED_ENV {
            cmd.env_remove(var);
        }
        let out = cmd.output();
        let (text, note) = match out {
            Ok(o) => (
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                ),
                None,
            ),
            Err(e) => (String::new(), Some(format!("could not run it: {e}"))),
        };
        if let Some(n) = note {
            return Some((probe.run.clone(), n));
        }
        if !text.contains(&probe.expect) {
            let shown = if text.trim().is_empty() {
                format!(
                    "printed NOTHING; expected output containing `{}`",
                    probe.expect
                )
            } else {
                format!("expected `{}`, got:\n{}", probe.expect, text.trim())
            };
            return Some((probe.run.clone(), shown));
        }
    }
    None
}

/// Smoke failures observed while INSTALLING — phase-447 C1 / RFC-0099 D5.
///
/// A dist is ABI-bound and `host_key()` is `<os>-<arch>`: no OS version, no
/// libc. The dists are built on `ubuntu-22.04`, so every Linux x86_64 host is
/// offered them, including hosts that cannot run them. Download → verify sha256
/// → unpack → record answers "did the bytes arrive", never "do they run here",
/// so an unrunnable dist installed SUCCESSFULLY and the user met it later,
/// somewhere else, as a bare loader error with no mention of provisioning.
///
/// Moving `failing_smoke` onto this path prevents nothing. It converts a silent
/// success into a loud failure at the moment and the place the cause is known.
///
/// COLLECTED rather than raised, because a board resolves ~20 packages and the
/// nineteen that are fine are worth having on disk: bailing at the first bad one
/// would make the whole set hostage to it, and E3 (pipelined installs) makes
/// that worse. So every failure is reported together, at the end, and the run
/// still exits non-zero.
///
/// Only probed after an install ACTUALLY ran. An already-present prefix is not
/// re-probed — `--check` is the verb that asks about what is already there
/// (RFC-0099 D6 keeps a repeated `nros setup` cheap).
#[derive(Default)]
struct SmokeFailures {
    /// `(package, prefix, probe argv, what it printed)`.
    rows: Vec<(String, PathBuf, String, String)>,
    /// Packages whose probes were run and passed — the evidence that a clean
    /// report means "measured", not "asked nothing".
    passed: Vec<String>,
    /// Packages installed with no `smoke` at all. Absent `smoke` is no opinion,
    /// not a pass (`check-smoke-or-reason` is the ratchet that shrinks this).
    unprobed: Vec<String>,
}

impl SmokeFailures {
    /// Probe one just-installed tool at the prefix it was installed INTO.
    fn observe(&mut self, name: &str, prefix: &Path, tool: &ToolPackage) {
        if tool.smoke.is_empty() {
            self.unprobed.push(name.to_string());
            return;
        }
        match failing_smoke_at(prefix, tool) {
            Some((cmd, why)) => self
                .rows
                .push((name.to_string(), prefix.to_path_buf(), cmd, why)),
            None => self.passed.push(name.to_string()),
        }
    }

    /// The whole report as text — built rather than printed so a test can read
    /// it. The acceptance for C1 is about what the message SAYS (the probe, and
    /// what it printed), which an `eprintln!`-only path cannot assert.
    ///
    /// `index` is read for the one thing that decides what a user can DO about
    /// it: whether the package has a `[tool.<name>.source]` recipe to fall back
    /// to. Saying "install it another way" without knowing whether another way
    /// exists is the shape of advice that wastes an afternoon.
    fn render(&self, index: &SdkIndex) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        // Silence is stated, not implied. `failing_smoke`'s own contract is
        // that absent `smoke` is NO OPINION — so a run that installed five
        // unprobed packages and printed nothing would read as five that passed.
        // `check-smoke-or-reason` is the ratchet that shrinks this list; this
        // line is what makes its size visible to whoever is standing there.
        if !self.unprobed.is_empty() {
            let _ = writeln!(
                out,
                "nros setup: {} installed package(s) declare no `smoke` probe, so nothing \
                 measured whether they run: {}",
                self.unprobed.len(),
                self.unprobed.join(", ")
            );
        }
        if self.rows.is_empty() {
            return out;
        }
        let _ = writeln!(
            out,
            "\nnros setup: {} of {} newly installed package(s) do NOT run on this host:",
            self.rows.len(),
            self.rows.len() + self.passed.len()
        );
        for (name, prefix, cmd, why) in &self.rows {
            let _ = writeln!(out, "  [BROKEN]  {name} — `{cmd}` does not work");
            for line in why.lines().take(4) {
                let _ = writeln!(out, "            {line}");
            }
            let _ = writeln!(out, "            installed at {}", prefix.display());
            let fallback = index
                .tool
                .get(name.as_str())
                .is_some_and(|t| t.source.is_some());
            if fallback {
                let _ = writeln!(
                    out,
                    "            [tool.{name}.source] exists — building from source is the \
                     fallback"
                );
            } else {
                let _ = writeln!(
                    out,
                    "            [tool.{name}] has no source recipe, so this host has no \
                     second way to get it"
                );
            }
        }
        let _ = writeln!(
            out,
            // See RFC-0099 D5.
            "\n  The download verified and unpacked; the binaries do not RUN here. A dist is\n  \
             ABI-bound and the host key is `<os>-<arch>` — no OS version, no libc,\n  \
             so it was offered to this host without anything proving it fits.\n  \
             Report it with the line above; the files are left in place to diagnose."
        );
        out
    }

    /// Install one tool and immediately ask whether it RUNS.
    ///
    /// The ONE place the two steps are paired. Three paths install a
    /// `[tool.*]` — `nros setup <board>`, `nros setup --tool`, and the lazy
    /// `ensure_tools` — and wiring the probe into each separately is exactly
    /// how #222 fixed four resolvers and left thirty (CLAUDE.md's "one shared
    /// helper, never a second spelling"). Reaching `execute` without coming
    /// through here is what a reviewer should look for.
    fn execute_and_probe(
        &mut self,
        action: &InstallAction,
        name: &str,
        tool: &ToolPackage,
        prefix: &Path,
    ) -> Result<crate::orchestration::sdk_store::Provenance> {
        let prov = execute(action, name, tool, prefix)?;
        self.observe(name, prefix, tool);
        Ok(prov)
    }

    /// Fold another collector's verdicts in after this one's. A session gives
    /// each step its own collector and folds them in PLAN order at the end
    /// (phase-447 E2), so the report cannot depend on which install finished
    /// first once E3 runs them concurrently.
    fn absorb(&mut self, other: SmokeFailures) {
        self.rows.extend(other.rows);
        self.passed.extend(other.passed);
        self.unprobed.extend(other.unprobed);
    }

    /// How many newly installed packages failed their probe. The verdict
    /// itself is `session::SessionReport::conclude`, which reports these
    /// together with any install that failed outright.
    fn broken(&self) -> usize {
        self.rows.len()
    }
}

/// Issue 0466 finding (b) — is ONE tool at the version the index pins?
///
/// The generic `--check` walks every class and answers "is anything missing".
/// This answers the question a build actually raises: the pin moved, or the
/// store holds a stale prefix, and the consequence appears somewhere else
/// (#0493: corrosion 0.5.1 against a 0.6.1 pin, surfacing as duplicate
/// `#[no_mangle]` symbols at link time). Exit 1 when the pinned prefix is
/// absent, and NAME what the store holds instead — that list is the whole
/// diagnosis for "but I ran the installer".
fn run_check_tool(index: &SdkIndex, name: &str) -> Result<()> {
    let Some(tool) = index.tool.get(name) else {
        bail!("nros setup: no [tool.{name}] in the index (see `nros toolchain list --available`)");
    };
    let (present, held) = tool_pin_status(index, name, tool);
    if present {
        // issue 0926 — PINNED is not USABLE. The `system = [..]` probe below
        // lived only in the install path, behind the already-present
        // short-circuit, so a dist that is provisioned and cannot start
        // reported `[OK]` here. That is the gap issue 0368 F3 was filed for,
        // one path over: "nothing consulted it on the path where the tool is
        // used". Measured on a 22.04 host — `openocd` present at the pinned
        // version and dead on `libftdi.so.1`, `arm-none-eabi-gdb` dead on
        // `libncursesw.so.5`.
        let prereqs = index.prereqs();
        let missing: Vec<&str> = tool
            .system
            .iter()
            .filter(|k| {
                prereqs
                    .get(k.as_str())
                    .is_some_and(|d| run_probe(d.check.as_ref()) == ProbeResult::Missing)
            })
            .map(|k| k.as_str())
            .collect();
        if missing.is_empty() {
            // issue 0929 — every library resolves; now ask whether it RUNS.
            // Not the same question, and the difference is what let a toolchain
            // with a dead debugger report `[OK]`.
            if let Some((cmd, why)) = failing_smoke(index, name, tool) {
                println!(
                    "  [BROKEN]  tool    {name} {} — installed, every declared \
                     library present, and `{cmd}` does not work:",
                    tool.version
                );
                for line in why.lines().take(4) {
                    println!("            {line}");
                }
                bail!("nros setup --tool {name} --check: present but not working");
            }
            println!("  [OK]      tool    {name} {}", tool.version);
            return Ok(());
        }
        let entries: Vec<(&String, &crate::orchestration::sdk_index::PrereqDep)> = prereqs
            .iter()
            .filter(|(k, _)| missing.contains(&k.as_str()))
            .collect();
        let hint = detect_package_manager()
            .map(|mgr| {
                native_install_command(
                    mgr,
                    &compose_packages(
                        &entries,
                        mgr,
                        &crate::orchestration::sdk_index::PrereqContext::from_env(),
                    ),
                )
            })
            .unwrap_or_else(|| "<no supported package manager detected>".to_string());
        println!(
            "  [BROKEN]  tool    {name} {} — installed, but {} system \
             package(s) it needs are missing: {}",
            tool.version,
            missing.len(),
            missing.join(", ")
        );
        println!("            Install with:  {hint}");
        bail!("nros setup --tool {name} --check: present but unusable");
    }
    println!(
        "  [MISSING] tool    {name} {} (run: nros setup --tool {name})",
        tool.version
    );
    if !held.is_empty() {
        println!("            the store holds: {}", held.join(", "));
        println!(
            // See issue 0493, issue 0500.
            "            Installed is not the same as PINNED — that gap is how a landed\n\
             \x20           fix stays inert, and the store ACCUMULATES, so a\n\
             \x20           stale prefix can shadow the pin."
        );
    }
    bail!("nros setup --tool {name} --check: not at the pinned version")
}

/// phase-327 W3 — the generic walker: probe every declared class and print a
/// remedy COMPUTED from the entry. Exit 1 when anything is missing.
fn run_check_all(index: &SdkIndex, workspace: &Path) -> Result<()> {
    let mut missing = 0usize;
    // Separate from `missing` only because the `report` closure below captures
    // that one mutably; both are summed at the end.
    let mut broken = 0usize;
    // Issue 1481 — present, and the wrong copy of it. Neither `missing` nor
    // `broken`, so it is counted apart and reported in its own words.
    let mut shadowed = 0usize;
    let mut report = |class: &str, name: &str, ok: ProbeResult, remedy: String| match ok {
        ProbeResult::Present => println!("  [OK]      {class:<7} {name}"),
        ProbeResult::Missing => {
            println!("  [MISSING] {class:<7} {name} (run: {remedy})");
            missing += 1;
        }
        ProbeResult::Unknown => println!("  [UNPROBED] {class:<6} {name}"),
    };

    // Issue 1128 — read the environment once, expand purely (see PrereqContext).
    let doctor_ctx = crate::orchestration::sdk_index::PrereqContext::from_env();
    // Prerequisites — the composed native command is the remedy. Through
    // `prereqs()` so the doctor surface covers `[prereq.*]` and `[system.*]`
    // alike; a doctor that walked one table would report a shrinking half of
    // the SSoT as the migration runs.
    let manager = detect_package_manager();
    let prereqs = index.prereqs();
    for (key, dep) in &prereqs {
        let remedy = match manager {
            Some(mgr) if !dep.packages_for(mgr, &doctor_ctx).is_empty() => {
                native_install_command(mgr, &dep.packages_for(mgr, &doctor_ctx))
            }
            _ => format!("map [prereq.{key}] for this host in nros-sdk-index.toml"),
        };
        report("system", key, run_probe(dep.check.as_ref()), remedy);
    }

    // [tool.*] — issue 0466 finding (b): "a landed fix is not an applied fix".
    // This class was the ONE `run_check_all` never walked, so a provisioned tool
    // that had drifted behind its pin was invisible here and surfaced later as
    // something else entirely — #0493's corrosion 0.5.1-vs-0.6.1 presented as a
    // duplicate-symbol LINK failure, hours from its cause.
    //
    // Presence is asked of the PINNED version's prefix specifically, not of the
    // tool in general, because the store ACCUMULATES: `~/.nros/sdk/<tool>/` can
    // hold several versions at once and `find_package` takes the first prefix
    // that resolves (issue 0500). So an installed-but-wrong version is reported
    // as MISSING with the pin named, and any OTHER versions present are listed —
    // that list is the thing which explains a "but I installed it" build
    // failure.
    for (name, tool) in &index.tool {
        let (present, held) = tool_pin_status(index, name, tool);
        let label = if held.is_empty() {
            format!("{name} {}", tool.version)
        } else {
            format!("{name} {} (store holds: {})", tool.version, held.join(", "))
        };
        // issue 0929 — the same two questions this class already learned to ask
        // one verb over: is the pin THERE, and does it WORK. Reporting a tool
        // whose binaries are dead as `[OK]` is what made a broken debugger
        // invisible to `nros setup --check` as well as to `--tool X --check`;
        // a fix on one path only would have left the other lying.
        let smoke_failure = present.then(|| failing_smoke(index, name, tool)).flatten();
        if let Some((cmd, why)) = smoke_failure {
            println!("  [BROKEN]  tool    {label} — `{cmd}` does not work");
            for line in why.lines().take(2) {
                println!("            {line}");
            }
            broken += 1;
            continue;
        }
        let ok = if present {
            ProbeResult::Present
        } else {
            ProbeResult::Missing
        };
        report("tool", &label, ok, format!("nros setup --tool {name}"));
    }

    // RFC-0097 D12 — the BUILD stage. Every class above is something a BOARD
    // pulls in, which is why `nros setup <board>` could pre-empt all of them
    // and none of them was the one that bit: `rosidl` rides
    // `[rmw.cyclonedds]`, the rmw defaults to zenoh, and a host with no ROS met
    // it as a build failure deep inside the cyclone msg→IDL step. A setup check
    // must report what a BUILD will need, not only what a board will.
    for (name, ok, remedy) in build_stage_report(index, workspace) {
        report("build", &name, ok, remedy);
    }

    // [rust.toolchain.*] — `rustup toolchain list` + per-component listing.
    let toolchain_list = command_stdout("rustup", &["toolchain", "list"]);
    for (alias, tc) in &index.rust.toolchain {
        let installed = toolchain_list.lines().any(|l| {
            l.split_whitespace().next() == Some(tc.channel.as_str())
                || l.starts_with(&format!("{}-", tc.channel))
        });
        let present = if installed {
            let comps = command_stdout(
                "rustup",
                &[
                    "component",
                    "list",
                    "--toolchain",
                    &tc.channel,
                    "--installed",
                ],
            );
            tc.components.iter().all(|c| {
                comps
                    .lines()
                    .any(|l| l == c.as_str() || l.starts_with(&format!("{c}-")))
            })
        } else {
            false
        };
        report(
            "rust",
            &format!("toolchain {alias} ({})", tc.channel),
            if present {
                ProbeResult::Present
            } else {
                ProbeResult::Missing
            },
            format!(
                "rustup toolchain install --profile minimal {}{}",
                tc.channel,
                tc.components
                    .iter()
                    .map(|c| format!(" && rustup component add --toolchain {} {c}", tc.channel))
                    .collect::<String>()
            ),
        );
    }

    // [rust.target.*] — installed-target listing per toolchain.
    for (alias, target) in &index.rust.target {
        // A row naming no toolchain belongs to the BUILD toolchain — the one
        // `[rust.rustup]` installs — and is checked there by name. Leaving
        // `--toolchain` off asked rustup's cwd-dependent resolution instead,
        // which is not the toolchain a build uses (issue 1672).
        let channel = target
            .toolchain
            .as_ref()
            .or(index.rust.rustup.as_ref().map(|r| &r.toolchain))
            .and_then(|a| index.rust.toolchain.get(a))
            .map(|tc| tc.channel.as_str());
        let mut rustup_args = vec!["target", "list", "--installed"];
        if let Some(ch) = channel {
            rustup_args.extend(["--toolchain", ch]);
        }
        let listing = command_stdout("rustup", &rustup_args);
        let present = listing.lines().any(|l| l.trim() == target.triple);
        report(
            "rust",
            &format!("target {alias} ({})", target.triple),
            if present {
                ProbeResult::Present
            } else {
                ProbeResult::Missing
            },
            format!(
                "rustup {}target add {}",
                channel.map(|c| format!("+{c} ")).unwrap_or_default(),
                target.triple
            ),
        );
    }

    // [rust.cargo-tool.*] — the declared probe, else `cargo install --list`.
    let cargo_installed = command_stdout("cargo", &["install", "--list"]);
    for (alias, tool) in &index.rust.cargo_tool {
        let probed = match &tool.check {
            Some(c) => run_probe(Some(c)),
            None => {
                if cargo_installed
                    .lines()
                    .any(|l| l.starts_with(&format!("{} ", tool.crate_name)))
                {
                    ProbeResult::Present
                } else {
                    ProbeResult::Missing
                }
            }
        };
        report(
            "rust",
            &format!("cargo-tool {alias} ({})", tool.crate_name),
            probed,
            format!(
                "cargo install {}{}{}",
                tool.crate_name,
                tool.version
                    .as_deref()
                    .map(|v| format!(" --version {v}"))
                    .unwrap_or_default(),
                if tool.locked { " --locked" } else { "" }
            ),
        );
    }

    // [python.*] — issue 1481. The remedy PREFERS apt where this host's apt can
    // satisfy the entry, because a `pip3 install --user` copy precedes
    // `/usr/lib/python3/dist-packages` on `sys.path` and shadows the build the
    // `ros-<edition>-*` packages were compiled against. pip is what a host
    // without that package gets, with the reason named.
    let apt_cache = python_provider::AptCache::detect();
    let apt_query = apt_cache
        .as_ref()
        .map(|c| c as &dyn python_provider::AptQuery);
    let interpreter = python_provider::Interpreter::detect();
    // Issue 1483 — `[source.*.python]` dependencies join OUR entries here,
    // their apt names read from the pinned rosdep snapshot beside the index.
    let rosdep_snapshot = {
        let p = crate::orchestration::rosdep_snapshot::default_path(workspace);
        if p.is_file() {
            Some(crate::orchestration::rosdep_snapshot::RosdepSnapshot::load(
                &p,
            )?)
        } else {
            None
        }
    };
    let python_layer = index.python_layer(rosdep_snapshot.as_ref());
    for (alias, py) in &python_layer {
        let provider = python_provider::resolve(py, doctor_ctx.os_release.as_deref(), apt_query);
        // An entry with no `check` is probed by IMPORTING its module. Five of
        // the eight had no probe at all, so they reported `[UNPROBED]` — and an
        // unprobed entry never prints a remedy, which is why this layer's
        // remedy could be wrong for as long as it was.
        let probed = match &py.check {
            Some(c) => run_probe(Some(c)),
            None => match interpreter.module_origin(&py.module()) {
                Some(_) => ProbeResult::Present,
                None => ProbeResult::Missing,
            },
        };
        report(
            "python",
            &format!("{alias} ({})", py.pip),
            probed,
            python_remedy(py, &provider),
        );
        // A `~/.local` copy winning the import while apt's is installed is a
        // SECOND build of the same library, and the one that a ROS-built
        // extension will not have been compiled against. Named, not silent.
        if let python_provider::PythonProvider::Apt {
            packages,
            installed: true,
        } = &provider
            && let Some(origin) = interpreter.shadowing_user_copy(&py.module())
        {
            println!(
                "  [SHADOWED] python {alias} ({}) — apt's {} is installed, but \
                 `import {}` resolves {origin}",
                py.pip,
                packages.join(" "),
                py.module()
            );
            println!(
                "            (run: python3 -m pip uninstall {} — apt's copy then answers)",
                py.pip
            );
            shadowed += 1;
        }
    }

    // A shadow is its OWN verdict, not a kind of "missing" and not a kind of
    // "broken": every declared dependency is present, and the defect is WHICH
    // copy answers. Folding it into either count would make the summary line
    // say something false, so it gets its own sentence and its own bail.
    if shadowed > 0 && missing + broken == 0 {
        bail!(
            "nros setup --check: {shadowed} python package(s) are provided by apt AND shadowed \
             by a pip --user copy (above). Nothing is missing — the `ros-<edition>-*` packages \
             are built against the versions apt locks, and a ~/.local copy precedes \
             /usr/lib/python3/dist-packages on sys.path, so it wins every import."
        );
    }

    if missing + broken > 0 {
        if broken > 0 && missing == 0 {
            bail!(
                "nros setup --check: {broken} tool(s) installed but NOT WORKING \
                 (above). Nothing is missing — reinstalling will not help."
            );
        }
        bail!(
            "nros setup --check: {missing} declared dependenc(ies) missing, \
             {broken} installed but not working (remedies above)"
        );
    }
    println!("nros setup --check: every probed declared dependency is present.");
    Ok(())
}

/// Captured stdout of a probe command; empty string when it cannot run (the
/// caller's listing check then reports missing, which carries the right
/// remedy anyway).
/// Record the default `rustc` in the project lock (issue 2321). A host whose
/// `rustc` cannot be run records nothing rather than a guess.
fn record_rust_in_lock(path: &std::path::Path) -> Result<()> {
    use crate::orchestration::sdk_store::{RustRecord, SdkLock};
    crate::orchestration::rust_toolchain::expose_cargo_bin();
    let Some(rust) = RustRecord::from_verbose_version(&command_stdout("rustc", &["-Vv"])) else {
        return Ok(());
    };
    let mut l = SdkLock::load(path)?;
    if l.rust.as_ref() != Some(&rust) {
        l.rust = Some(rust);
        l.save(path)?;
    }
    Ok(())
}

fn command_stdout(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The install line for one `[python.*]` entry on this host — issue 1481.
///
/// apt where apt can satisfy it, pip otherwise, and the pip arm always SAYS why
/// it is not apt: on a host whose apt clearly has the package, an unexplained
/// `pip3 install --user` is exactly the advice this issue exists to stop, and a
/// reader cannot tell a considered fallback from the old unconditional string.
fn python_remedy(
    py: &crate::orchestration::sdk_index::PythonDep,
    provider: &python_provider::PythonProvider,
) -> String {
    use python_provider::{PipBecause, PythonProvider};
    match provider {
        PythonProvider::Apt { packages, .. } => native_install_command("apt", packages),
        PythonProvider::Pip(because) => {
            let pip = format!(
                "pip3 install --user {}{}",
                py.pip,
                py.version
                    .as_deref()
                    .map(|v| format!("=={v}"))
                    .unwrap_or_default()
            );
            let why = match because {
                PipBecause::Refused(reason) => format!("no apt package: {reason}"),
                PipBecause::NotPackagedOnThisRelease => {
                    "apt does not package it on this release".to_string()
                }
                PipBecause::NoAptHost => "this host has no apt".to_string(),
                PipBecause::NoCandidate(pkg) => {
                    format!("apt has no candidate for {pkg} here")
                }
                PipBecause::PinUnmet {
                    package,
                    candidate,
                    want,
                } => format!("apt's {package} is {candidate}, and the pin is {want}"),
            };
            format!("{pip} — {why}")
        }
    }
}

fn compose_packages(
    entries: &[(&String, &crate::orchestration::sdk_index::PrereqDep)],
    manager: &str,
    ctx: &crate::orchestration::sdk_index::PrereqContext,
) -> Vec<String> {
    let mut pkgs: Vec<String> = entries
        .iter()
        .flat_map(|(_, dep)| dep.packages_for(manager, ctx))
        .collect();
    pkgs.sort();
    pkgs.dedup();
    pkgs
}

#[cfg(test)]
mod tests {
    /// Issue 3005 -- `setup board` resolves through `nros build`'s ladder: in
    /// every environment below it lands on the tree `nros build` takes, by the
    /// same rung, and where `nros build` would fall back to the store it
    /// refuses, naming the flag.
    #[test]
    fn setup_board_takes_the_rung_nros_build_takes() {
        use crate::cmd::build::{ZephyrRung, zephyr_base_rung_with};
        let tmp = tempfile::tempdir().unwrap();
        let west = |dir: &Path| {
            std::fs::create_dir_all(dir.join(".west")).unwrap();
            std::fs::create_dir_all(dir.join("zephyr")).unwrap();
            std::fs::write(dir.join("zephyr/Kconfig.zephyr"), "").unwrap();
            std::fs::write(dir.join(".west/config"), "[manifest]\npath = zephyr\n").unwrap();
            std::fs::canonicalize(dir).unwrap()
        };
        let project = west(&tmp.path().join("project"));
        let named = west(&tmp.path().join("named"));
        let env_ws = west(&tmp.path().join("env"));
        let store = west(&tmp.path().join("store"));
        let app = project.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();

        type Case<'a> = (
            &'a str,
            Option<&'a Path>,
            Option<PathBuf>,
            Option<PathBuf>,
            &'a Path,
        );
        let cases: [Case; 5] = [
            (
                "flag",
                Some(&named),
                Some(env_ws.join("zephyr")),
                None,
                &app,
            ),
            (
                "$ZEPHYR_BASE",
                None,
                Some(named.join("zephyr")),
                Some(env_ws.clone()),
                &app,
            ),
            (
                "$NROS_ZEPHYR_WORKSPACE",
                None,
                None,
                Some(env_ws.clone()),
                &app,
            ),
            ("project", None, None, None, &app),
            ("store only", None, None, None, &elsewhere),
        ];
        for (what, flag, base, ws, cwd) in cases {
            let build = zephyr_base_rung_with(
                flag,
                base.clone().map(Into::into),
                ws.clone().map(Into::into),
                Some(store.clone()),
                "3.7",
                cwd,
            );
            let setup =
                board_setup_zephyr_workspace(flag, base.map(Into::into), ws.map(Into::into), cwd);
            match build {
                Some((_, ZephyrRung::Fallback)) => {
                    let err = setup.unwrap_err().to_string();
                    assert!(err.contains("--zephyr-workspace"), "{what}: {err}");
                }
                Some((zephyr, _)) => assert_eq!(
                    setup.unwrap().0,
                    zephyr.parent().unwrap(),
                    "{what}: setup board and nros build disagree"
                ),
                None => panic!("{what}: nros build resolved nothing"),
            }
        }
    }

    use super::*;

    #[test]
    fn the_completion_tip_is_shown_once() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("state/completion-tip-shown");
        let first = completion_tip(&marker, Some("/bin/bash")).unwrap();
        assert!(first.contains("source <(COMPLETE=bash nros)"), "{first}");
        assert_eq!(completion_tip(&marker, Some("/bin/bash")), None);
    }

    #[test]
    fn an_unknown_shell_gets_the_verb_that_prints_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let tip = completion_tip(&dir.path().join("m"), Some("/bin/tcsh")).unwrap();
        assert!(tip.contains("nros completions <shell>"), "{tip}");
    }

    /// phase-523 W4 — `nros doctor --report` lists a board's toolchain from the
    /// SAME plan `nros setup` resolves: the RMW an image names chooses its host
    /// package, every line names a pin, and two reads of one host agree, which
    /// is what lets an auditor file the output.
    #[test]
    fn the_report_toolchain_follows_the_image_rmw_and_is_reproducible() {
        let index = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        let cyclone = report_toolchain(&index, "linux", "cyclonedds").expect("linux resolves");
        assert!(
            cyclone[0].starts_with("index board linux, rmw cyclonedds, on "),
            "{cyclone:?}"
        );
        assert!(
            cyclone.iter().any(|l| l.starts_with("cyclonedds ")),
            "{cyclone:?}"
        );
        let zenoh = report_toolchain(&index, "linux", "zenoh").expect("linux resolves");
        assert!(
            !zenoh.iter().any(|l| l.starts_with("cyclonedds ")),
            "{zenoh:?}"
        );
        assert_eq!(
            cyclone,
            report_toolchain(&index, "linux", "cyclonedds").unwrap()
        );
        assert!(report_toolchain(&index, "no-such-board", "zenoh").is_err());
    }

    /// Issue 1481 — the remedy `nros setup --check` PRINTS. This was an
    /// unconditional `pip3 install --user <pip>` for every `[python.*]` entry
    /// on every host, so on the Ubuntu hosts the book already sends to apt the
    /// tool contradicted the documentation and told the user to install a copy
    /// that shadows the build `ros-<edition>-*` was compiled against.
    #[test]
    fn a_python_remedy_names_apt_where_apt_can_satisfy_it() {
        use crate::orchestration::sdk_index::PythonDep;
        let empy = PythonDep {
            pip: "empy".into(),
            module_name: Some("em".into()),
            version: Some("3.3.4".into()),
            apt: vec!["python3-empy".to_string()].into(),
            ..PythonDep::default()
        };
        let apt = python_remedy(
            &empy,
            &python_provider::PythonProvider::Apt {
                packages: vec!["python3-empy".into()],
                installed: false,
            },
        );
        assert!(
            apt.starts_with("sudo apt-get install -y python3-empy"),
            "{apt}"
        );
        assert!(
            !apt.contains("pip3 install"),
            "a host whose apt has the pinned version must not be told to pip it: {apt}"
        );

        // The pip arm keeps the pin AND says why it is not apt — on a host that
        // plainly has `python3-empy`, an unexplained pip line is the advice
        // this issue exists to stop, and a reader cannot otherwise tell a
        // considered fallback from the old unconditional string.
        let pip = python_remedy(
            &empy,
            &python_provider::PythonProvider::Pip(python_provider::PipBecause::NoCandidate(
                "python3-empy".into(),
            )),
        );
        assert!(pip.starts_with("pip3 install --user empy==3.3.4"), "{pip}");
        assert!(
            pip.contains("apt has no candidate for python3-empy"),
            "{pip}"
        );

        // `west` and `clang-format` stay pip, and carry the recorded reason
        // rather than looking overlooked.
        let west = PythonDep {
            pip: "west".into(),
            apt_refused: Some("PyPI only — no distro packages it".into()),
            ..PythonDep::default()
        };
        let line = python_remedy(&west, &python_provider::resolve(&west, Some("jammy"), None));
        assert!(line.contains("pip3 install --user west"), "{line}");
        assert!(line.contains("PyPI only"), "{line}");
    }

    /// Issue 1262, the CALL SITES — every lock path this command writes comes
    /// from [`project_lock_path`], never from the bare constant.
    ///
    /// The derivation itself is unit-tested in `orchestration::store`, but that
    /// test could not have caught 1262: the bug was three install paths — a
    /// board, `--tool`, and the lazy `ensure_tools` — each spelling
    /// `PathBuf::from(LOCK_FILE)` inline, a RELATIVE path resolved against
    /// wherever the user stood. Fixing one and leaving two is exactly the class
    /// CLAUDE.md warns about, and a behavioural test cannot reach it without
    /// `set_current_dir` (a process-global that leaks between parallel tests,
    /// issue 1101). So the invariant is asserted on the SOURCE: the constant is
    /// mentioned exactly once outside prose, inside the one resolver.
    #[test]
    fn no_install_path_spells_the_lock_file_name_for_itself() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cmd");
        for rel in ["setup.rs", "setup/session.rs"] {
            let path = root.join(rel);
            let src = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            // The `#[cfg(test)]` modules below are excluded: this very test
            // names the constant, and a self-referential scan is no scan.
            let code = src.split("\n#[cfg(test)]").next().unwrap_or_default();
            let uses: Vec<(usize, &str)> = code
                .lines()
                .enumerate()
                .map(|(i, l)| (i + 1, l.trim()))
                .filter(|(_, l)| l.contains("LOCK_FILE") && !l.starts_with("//"))
                .collect();
            // None at all: even the unreadable-cwd fallback is the store's
            // lock (`store::store_lock`, issue 2333), never a bare name.
            let expected: &[&str] = &[];
            let found: Vec<&str> = uses.iter().map(|(_, l)| *l).collect();
            assert_eq!(
                found,
                expected,
                "{}: a lock path must come from `project_lock_path()`, which \
                 anchors it to the project (issue 1262); found {:?}",
                path.display(),
                uses
            );
        }
    }

    /// phase-447 D1 — the plan line says WHY a prebuilt was refused, so
    /// `--dry-run` shows the fallback and its reason before anything runs; an
    /// ordinary no-dist source build keeps its old wording.
    #[test]
    fn describe_names_a_floor_refusal() {
        use crate::orchestration::sdk_store::SourceFetch;
        let src = |refused: Option<&str>| InstallAction::Source {
            fetch: SourceFetch::Git {
                git: "g".into(),
                git_ref: "r".into(),
            },
            configure: None,
            install: None,
            respect_toolchain: false,
            refused: refused.map(str::to_string),
        };
        let line = describe(&src(Some("needs glibc >= 2.35")), "1", "linux-x86_64");
        assert!(line.contains("needs glibc >= 2.35"), "{line}");
        let plain = describe(&src(None), "1", "linux-x86_64");
        assert!(plain.contains("no prebuilt for linux-x86_64"), "{plain}");
        let refused = describe(
            &InstallAction::Refused {
                reason: "needs glibc >= 2.35".into(),
            },
            "1",
            "linux-x86_64",
        );
        assert!(
            refused.starts_with("REFUSED") && refused.contains("2.35"),
            "{refused}"
        );
    }

    /// phase-431 W5 — a path the user TYPED is never second-guessed; only the
    /// default falls back to the copy shipped beside the binary.
    ///
    /// The fallback exists because a released `nros` has no checkout to find an
    /// index in, and without one `nros setup <board>` fails outright — which
    /// would make the shipped binary unable to do the thing it is installed
    /// for. But an explicit `--index` names a file the caller chose, and
    /// silently reading a different one is how a build gets provisioned from a
    /// table nobody looked at.
    #[test]
    fn an_explicit_index_is_never_replaced_by_the_shipped_one() {
        let typed = Path::new("some/other/index.toml");
        assert_eq!(resolve_index(typed).unwrap(), typed.to_path_buf());

        // The default, when it resolves in the cwd, is also left alone: inside
        // a checkout the tree's own index must win over any shipped copy.
        let dir = crate::test_support::scratch_path("resolve_index_cwd");
        std::fs::create_dir_all(&dir).unwrap();
        let here = dir.join("nros-sdk-index.toml");
        std::fs::write(&here, "").unwrap();
        assert_eq!(resolve_index(&here).unwrap(), here);
        std::fs::remove_dir_all(&dir).ok();
    }

    // ---- RFC-0097 D5: the index is fetched into the store, not read out of
    // the release asset -------------------------------------------------------
    //
    // Every test below drives `index_from_store` with EXPLICIT parameters and a
    // `file://` URL. No process environment is touched (these run as threads —
    // `tests/store_reclaim.rs`: "No test here touches `$NROS_HOME`,
    // `$NROS_HOME`"), and no test reaches the network: `curl` speaks `file://`,
    // so the fetch under test is the REAL fetch, not a mock of one.

    /// Issue 2257 — a release reads its own shipped index, and fetches only
    /// for a mirror the operator named; a binary with no shipped copy keeps
    /// the store rung.
    #[test]
    fn a_release_reads_its_shipped_index_unless_a_mirror_is_named() {
        let shipped = Path::new("/prefix/share/nros/nros-sdk-index.toml");
        assert_eq!(release_reads_shipped(Some(shipped), false), Some(shipped));
        assert_eq!(release_reads_shipped(Some(shipped), true), None);
        assert_eq!(release_reads_shipped(None, false), None);
    }

    /// A parseable index, distinguishable by the tool name it declares.
    fn index_text(tool: &str) -> String {
        format!("[tool.{tool}]\nversion = \"1.0\"\n")
    }

    /// `file://` URL for a path — what stands in for the network here.
    fn file_url(p: &Path) -> String {
        format!("file://{}", p.display())
    }

    /// D5's headline: **a CLI resolves an index it did not ship with.**
    ///
    /// The shipped copy is present and readable, and it still loses — that is
    /// the whole decision. Before this, `shipped_index()` was the answer, so
    /// every one of the 70 index commits per 60 days needed a CLI release to
    /// reach anyone.
    #[test]
    fn a_fetched_index_beats_the_copy_shipped_in_the_asset() {
        let dir = crate::test_support::scratch_dir("d5_fetch_beats_shipped");
        let store = dir.join("store");
        let upstream = dir.join("upstream-index.toml");
        std::fs::write(&upstream, index_text("only-upstream-has-me")).unwrap();
        let shipped = dir.join("shipped-index.toml");
        std::fs::write(&shipped, index_text("shipped-and-old")).unwrap();

        let (got, origin) = index_from_store(
            &store,
            &file_url(&upstream),
            /* offline */ false,
            /* refresh */ false,
            Some(&shipped),
        )
        .expect("a reachable URL resolves");

        assert_eq!(origin, IndexOrigin::Fetched);
        assert_eq!(got, index_cache_path(&store));
        let idx = SdkIndex::load(&got).expect("the cached copy parses");
        assert!(
            idx.tool.contains_key("only-upstream-has-me"),
            "the resolved index must be the FETCHED one, not the shipped one: {:?}",
            idx.tool.keys().collect::<Vec<_>>()
        );
    }

    /// The cache lives under the STORE ROOT it was given — never `~/.nros` and
    /// never any other literal. Two different roots must never share a file.
    #[test]
    fn the_cache_is_derived_from_the_store_root_it_was_given() {
        let dir = crate::test_support::scratch_dir("d5_cache_under_store");
        let a = dir.join("store-a");
        let b = dir.join("store-b");
        assert!(index_cache_path(&a).starts_with(&a));
        assert_ne!(index_cache_path(&a), index_cache_path(&b));

        let upstream = dir.join("up.toml");
        std::fs::write(&upstream, index_text("t")).unwrap();
        let (got, _) =
            index_from_store(&a, &file_url(&upstream), false, false, None).expect("fetch");
        // The path it FETCHED to is the path the helper derives — asserting a
        // prefix instead would let the two drift apart while both still sit
        // somewhere under the store.
        assert_eq!(
            got,
            index_cache_path(&a),
            "fetched somewhere the helper does not name"
        );
        assert!(
            got.starts_with(&a),
            "the cache landed at {} — outside the store root {}",
            got.display(),
            a.display()
        );
        // `starts_with` alone does NOT say this: `<store>/sdk/fetch/...` has the
        // store as a prefix too, and `<store>/sdk` is exactly where this landed
        // once already (phase-440 — `sdk_store::store_root()` IS `<store>/sdk`).
        // The index cache is a store-level artifact and a PEER of the SDK tree,
        // never a child of it: it describes which SDK to install, so it cannot
        // live inside the thing it describes.
        let sdk_root = a.join("sdk");
        assert!(
            !got.starts_with(&sdk_root),
            "the cache landed at {} — inside the SDK tree {}, not beside it",
            got.display(),
            sdk_root.display()
        );
        assert!(
            !index_cache_path(&b).exists(),
            "the other store was written"
        );
    }

    /// A warm cache answers without a fetch. Proven by pointing the URL at a
    /// file that does not exist: if anything reached for it, this fails.
    #[test]
    fn a_warm_cache_answers_without_fetching() {
        let dir = crate::test_support::scratch_dir("d5_warm_cache");
        let store = dir.join("store");
        let cache = index_cache_path(&store);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, index_text("cached")).unwrap();

        let (got, origin) = index_from_store(
            &store,
            &file_url(&dir.join("there-is-no-such-file.toml")),
            /* offline */ false,
            /* refresh */ false,
            None,
        )
        .expect("the cache alone is enough");
        assert_eq!(origin, IndexOrigin::Cached);
        assert_eq!(got, cache);
    }

    /// `nros setup --check` with a warm cache works with NO network: the
    /// offline arm never contacts the URL and still resolves. This is also the
    /// rung `locate_index` uses for every build (it passes `fetch = false`).
    #[test]
    fn offline_with_a_warm_cache_resolves_and_never_contacts_the_url() {
        let dir = crate::test_support::scratch_dir("d5_offline_warm");
        let store = dir.join("store");
        let cache = index_cache_path(&store);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, index_text("cached")).unwrap();

        // A URL that WOULD resolve, to prove the offline arm is what answered.
        let upstream = dir.join("up.toml");
        std::fs::write(&upstream, index_text("upstream")).unwrap();

        let (got, origin) =
            index_from_store(&store, &file_url(&upstream), true, false, None).expect("warm cache");
        assert_eq!(origin, IndexOrigin::Cached);
        assert_eq!(got, cache);
        let idx = SdkIndex::load(&got).unwrap();
        assert!(
            idx.tool.contains_key("cached"),
            "offline resolved the upstream copy — it must not have looked"
        );
    }

    /// The acceptance the shipped copy still exists for: a FIRST run, no cache,
    /// no network. It must still work.
    #[test]
    fn a_first_run_with_no_network_and_no_cache_falls_back_to_the_shipped_copy() {
        let dir = crate::test_support::scratch_dir("d5_first_run_offline");
        let store = dir.join("store");
        let shipped = dir.join("shipped.toml");
        std::fs::write(&shipped, index_text("shipped")).unwrap();

        // Both shapes of "no network": refused (offline) and attempted-and-failed.
        for (offline, url) in [
            (true, file_url(&dir.join("unreachable.toml"))),
            (false, file_url(&dir.join("unreachable.toml"))),
        ] {
            let (got, origin) = index_from_store(&store, &url, offline, false, Some(&shipped))
                .expect("the shipped copy is the fallback");
            assert_eq!(origin, IndexOrigin::Shipped, "offline={offline}");
            assert_eq!(got, shipped, "offline={offline}");
            assert!(
                !index_cache_path(&store).exists(),
                "a failed fetch must leave no cache behind (offline={offline})"
            );
        }
    }

    /// With nothing left to try, the error names the way out — `--index`,
    /// `$NROS_INDEX_URL`, `$NROS_OFFLINE` — and the cache path it looked at.
    ///
    /// The old behaviour handed back the bare name `nros-sdk-index.toml` and
    /// let `SdkIndex::load` say "no such file", which sends the reader hunting
    /// in their cwd for a file that was never going to be there.
    #[test]
    fn with_nothing_to_fall_back_on_the_error_names_the_offline_path() {
        let dir = crate::test_support::scratch_dir("d5_no_rung_left");
        let store = dir.join("store");
        let err = index_from_store(
            &store,
            &file_url(&dir.join("unreachable.toml")),
            /* offline */ true,
            false,
            None,
        )
        .expect_err("no cwd index, no cache, no shipped copy — nothing can answer");
        let msg = format!("{err:#}");
        for needle in [
            "NROS_INDEX_URL",
            "NROS_OFFLINE",
            "--index",
            &index_cache_path(&store).display().to_string(),
        ] {
            assert!(
                msg.contains(needle),
                "the failure text must name `{needle}`:\n{msg}"
            );
        }
    }

    /// A response this binary cannot READ must not become the cache.
    ///
    /// Three real shapes collapse into this one: a captive portal answering 200
    /// with HTML, a truncated mirror, and an index from a newer tree carrying a
    /// section `deny_unknown_fields` rejects. Any of them written to the cache
    /// would poison every later run — including the runs that would otherwise
    /// have been fine, because rung 1 never re-fetches.
    #[test]
    fn a_response_this_binary_cannot_parse_never_becomes_the_cache() {
        let dir = crate::test_support::scratch_dir("d5_garbage_response");
        let store = dir.join("store");
        let garbage = dir.join("portal.html");
        std::fs::write(&garbage, "<html><body>Sign in to the WiFi</body></html>").unwrap();
        let shipped = dir.join("shipped.toml");
        std::fs::write(&shipped, index_text("shipped")).unwrap();

        let (got, origin) = index_from_store(
            &store,
            &file_url(&garbage),
            false,
            false,
            Some(shipped.as_path()),
        )
        .expect("an unreadable answer falls through to the shipped copy");
        assert_eq!(origin, IndexOrigin::Shipped);
        assert_eq!(got, shipped);
        assert!(
            !index_cache_path(&store).exists(),
            "the unparseable download was installed as the cache"
        );
    }

    /// `$NROS_INDEX_REFRESH` replaces a warm cache — and a refresh that CANNOT
    /// reach the network keeps what the store already had rather than deleting
    /// it. A refresh must never leave a host worse off than not asking.
    #[test]
    fn a_refresh_replaces_the_cache_but_a_failed_one_keeps_it() {
        let dir = crate::test_support::scratch_dir("d5_refresh");
        let store = dir.join("store");
        let cache = index_cache_path(&store);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, index_text("old")).unwrap();

        let upstream = dir.join("new.toml");
        std::fs::write(&upstream, index_text("new")).unwrap();
        let (got, origin) =
            index_from_store(&store, &file_url(&upstream), false, true, None).expect("refetch");
        assert_eq!(origin, IndexOrigin::Fetched);
        assert!(
            SdkIndex::load(&got).unwrap().tool.contains_key("new"),
            "the refresh did not replace the cache"
        );

        let (got, origin) = index_from_store(
            &store,
            &file_url(&dir.join("gone.toml")),
            false,
            /* refresh */ true,
            None,
        )
        .expect("a failed refresh still resolves");
        assert_eq!(origin, IndexOrigin::Cached);
        assert!(
            SdkIndex::load(&got).unwrap().tool.contains_key("new"),
            "a failed refresh destroyed the cache it could not replace"
        );
    }

    // ---- Issue 2184: the enclosing checkout outranks the store cache, and an
    // unreadable cache is never served -----------------------------------------
    //
    // Every test here drives the pure halves (`resolve_default_index`,
    // `enclosing_checkout_index`, `index_from_store`) with a scratch checkout
    // and a scratch store. The test process's cwd IS inside a checkout, which is
    // exactly why the checkout is a parameter rather than read from the cwd.

    /// A directory that answers `find_monorepo_root`: the marker file at its
    /// root, and an index beside it unless `with_index` is false.
    fn scratch_checkout(dir: &Path, with_index: bool) -> PathBuf {
        let marker = dir.join(nros_launcher::checkout::MONOREPO_MARKER);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "").unwrap();
        if with_index {
            std::fs::write(dir.join(INDEX_FILE), index_text("checkout")).unwrap();
        }
        dir.to_path_buf()
    }

    /// The store rung as a closure that records whether it was reached.
    fn counting_store(
        hits: &std::cell::Cell<u32>,
        answer: PathBuf,
    ) -> impl FnOnce() -> Result<(PathBuf, IndexOrigin)> + '_ {
        move || {
            hits.set(hits.get() + 1);
            Ok((answer, IndexOrigin::Cached))
        }
    }

    /// The walk finds the checkout's index from any depth inside it, and finds
    /// nothing for a checkout without one or for a directory outside every
    /// checkout — a root with no index must fall to the store, not to a
    /// "no such file" at `<root>/nros-sdk-index.toml`.
    #[test]
    fn the_enclosing_checkout_index_is_found_from_a_subdirectory() {
        let dir = crate::test_support::scratch_dir("i2184_walk");
        let root = scratch_checkout(&dir.join("co"), true);
        let deep = root.join("tmp/nx_rv/scratch");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(
            enclosing_checkout_index(&deep),
            Some(root.join(INDEX_FILE)),
            "a subdirectory three deep must resolve to the checkout's own index"
        );
        assert_eq!(enclosing_checkout_index(&root), Some(root.join(INDEX_FILE)));

        let bare = scratch_checkout(&dir.join("bare"), false);
        assert_eq!(
            enclosing_checkout_index(&bare.join("x")),
            None,
            "a checkout without an index is not an answer"
        );
        let outside = dir.join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        assert_eq!(enclosing_checkout_index(&outside), None);
    }

    /// The headline: with the default name and a cwd inside a checkout, the
    /// checkout's index answers and the store is NOT consulted — before this,
    /// `nros setup` from `tmp/` read `~/.nros/fetch/nros-sdk-index.toml`.
    #[test]
    fn inside_a_checkout_its_index_outranks_the_store_cache() {
        let dir = crate::test_support::scratch_dir("i2184_order");
        let root = scratch_checkout(&dir.join("co"), true);
        let checkout_index = root.join(INDEX_FILE);
        let store_copy = dir.join("store/fetch").join(INDEX_FILE);
        let hits = std::cell::Cell::new(0);

        let (got, whence) = resolve_default_index(
            &dir.join("no-such-default.toml"),
            Some(&checkout_index),
            None,
            /* url_overridden */ false,
            counting_store(&hits, store_copy.clone()),
        )
        .unwrap();
        assert_eq!(
            (got, whence),
            (checkout_index.clone(), IndexWhence::Checkout)
        );
        assert_eq!(
            hits.get(),
            0,
            "the store rung ran although the checkout answered"
        );

        // No enclosing checkout — the installed track — is unchanged: the store
        // answers, and its origin is carried through.
        let (got, whence) = resolve_default_index(
            &dir.join("no-such-default.toml"),
            None,
            None,
            false,
            counting_store(&hits, store_copy.clone()),
        )
        .unwrap();
        assert_eq!(
            (got, whence),
            (store_copy, IndexWhence::Store(IndexOrigin::Cached))
        );
        assert_eq!(hits.get(), 1);
    }

    /// Phase-548 W5 acceptance: outside every checkout, a STALE fetched index
    /// in the store loses to this binary's own SDK root's index, so a board
    /// only the current index has resolves — the measured failure was
    /// `nros setup mps2-an385-zephyr` answering "unknown board" off a 26-day-old
    /// `~/.nros/fetch` copy while `nros run` read the root's pins.
    #[test]
    fn outside_a_checkout_the_own_root_index_beats_a_stale_store_cache() {
        let dir = crate::test_support::scratch_dir("p548w5_own_root");
        let stale = dir.join("store/fetch").join(INDEX_FILE);
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, "[board.old-board]\npackages = []\n").unwrap();
        let own = dir.join("own-root").join(INDEX_FILE);
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(
            &own,
            "[board.old-board]\npackages = []\n\n[board.only-current-board]\npackages = []\n",
        )
        .unwrap();
        let hits = std::cell::Cell::new(0);

        let (got, whence) = resolve_default_index(
            &dir.join("no-such-default.toml"),
            /* checkout_index */ None,
            Some((&own, IndexWhence::Checkout)),
            /* url_overridden */ false,
            counting_store(&hits, stale.clone()),
        )
        .unwrap();
        assert_eq!((got.clone(), whence), (own.clone(), IndexWhence::Checkout));
        assert_eq!(hits.get(), 0, "the stale store cache was consulted");
        let mut index = SdkIndex::load(&got).unwrap();
        assert_eq!(
            canonical_setup_board(&mut index, None, "only-current-board").unwrap(),
            "only-current-board"
        );
        assert!(
            !SdkIndex::load(&stale)
                .unwrap()
                .board
                .contains_key("only-current-board"),
            "the seeded cache must be the stale one, or this proves nothing"
        );

        // A release's own root carries the shipped origin through, so a load
        // failure names the reinstall remedy rather than the checkout gate.
        let (_, whence) = resolve_default_index(
            &dir.join("no-such-default.toml"),
            None,
            Some((&own, IndexWhence::Store(IndexOrigin::Shipped))),
            false,
            counting_store(&hits, stale.clone()),
        )
        .unwrap();
        assert_eq!(whence, IndexWhence::Store(IndexOrigin::Shipped));

        // An operator-named mirror still outranks the own root (D3's env rung).
        let (got, _) = resolve_default_index(
            &dir.join("no-such-default.toml"),
            None,
            Some((&own, IndexWhence::Checkout)),
            /* url_overridden */ true,
            counting_store(&hits, stale.clone()),
        )
        .unwrap();
        assert_eq!(got, stale);
        assert_eq!(hits.get(), 1);
    }

    /// The cache rung that remains (no own root, no mirror) SAYS when it is
    /// older than the binary, with the remedy; a newer cache says nothing.
    #[test]
    fn a_cache_older_than_the_binary_is_said_with_its_remedy() {
        let dir = crate::test_support::scratch_dir("p548w5_cache_age");
        let cache = dir.join(INDEX_FILE);
        let exe = dir.join("nros");
        std::fs::write(&cache, "").unwrap();
        std::fs::write(&exe, "").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(26 * 86_400);
        std::fs::File::options()
            .write(true)
            .open(&cache)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let note = cache_older_than_binary(&cache, Some(&exe)).expect("an older cache is said");
        assert!(note.contains("NROS_INDEX_REFRESH=1"), "{note}");
        assert!(note.contains("day(s) before it was built"), "{note}");

        std::fs::File::options()
            .write(true)
            .open(&exe)
            .unwrap()
            .set_modified(old - std::time::Duration::from_secs(86_400))
            .unwrap();
        assert_eq!(cache_older_than_binary(&cache, Some(&exe)), None);
        assert_eq!(cache_older_than_binary(&cache, None), None);
    }

    /// `$NROS_INDEX_URL` is the env rung and keeps outranking the checkout: an
    /// operator who named a mirror gets the mirror, even standing in a tree.
    /// An explicit `--index` never reaches the ladder at all.
    #[test]
    fn an_index_url_or_an_explicit_path_still_outranks_the_checkout() {
        let dir = crate::test_support::scratch_dir("i2184_env_wins");
        let root = scratch_checkout(&dir.join("co"), true);
        let checkout_index = root.join(INDEX_FILE);
        let store_copy = dir.join("store/fetch").join(INDEX_FILE);
        let hits = std::cell::Cell::new(0);

        let (got, whence) = resolve_default_index(
            &dir.join("no-such-default.toml"),
            Some(&checkout_index),
            None,
            /* url_overridden */ true,
            counting_store(&hits, store_copy.clone()),
        )
        .unwrap();
        assert_eq!(
            (got, whence),
            (store_copy, IndexWhence::Store(IndexOrigin::Cached))
        );
        assert_eq!(
            hits.get(),
            1,
            "$NROS_INDEX_URL set, yet the store was skipped"
        );

        let typed = dir.join("typed.toml");
        assert_eq!(
            resolve_index_explained(&typed).unwrap(),
            (typed.clone(), IndexWhence::Explicit)
        );
    }

    /// A cached copy this binary cannot load triggers the refresh rung instead
    /// of being served: the fetch replaces it. `fetch_index` refuses to cache
    /// what it cannot parse; this is the symmetric half.
    #[test]
    fn an_unreadable_cache_is_refetched_not_served() {
        let dir = crate::test_support::scratch_dir("i2184_stale_cache");
        let store = dir.join("store");
        let cache = index_cache_path(&store);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        // Parses as TOML, fails `validate`: the 2184 shape (a `submodule` source
        // from before `check-source-refs` stated `git`/`ref`).
        std::fs::write(
            &cache,
            "[source.cyclonedds-src]\nversion = \"0.10.5\"\nsubmodule = true\ndest = \"x\"\n",
        )
        .unwrap();
        assert!(
            SdkIndex::load(&cache).is_err(),
            "the fixture must be unloadable"
        );

        let upstream = dir.join("new.toml");
        std::fs::write(&upstream, index_text("new")).unwrap();
        let (got, origin) = index_from_store(
            &store,
            &file_url(&upstream),
            /* offline */ false,
            /* refresh */ false,
            None,
        )
        .expect("an unreadable cache falls through to the fetch");
        assert_eq!(origin, IndexOrigin::Fetched);
        assert_eq!(got, cache);
        assert!(
            SdkIndex::load(&got).unwrap().tool.contains_key("new"),
            "the fetch did not replace the unreadable cache"
        );
    }

    /// When the refetch cannot happen (offline, or failed), the unreadable copy
    /// is STILL not served: the shipped copy answers, and with none the error
    /// names the cache as the broken piece rather than "none cached".
    #[test]
    fn an_unreadable_cache_is_never_the_fallback_either() {
        let dir = crate::test_support::scratch_dir("i2184_stale_cache_offline");
        let store = dir.join("store");
        let cache = index_cache_path(&store);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, "<html>Sign in</html>").unwrap();
        let shipped = dir.join("shipped.toml");
        std::fs::write(&shipped, index_text("shipped")).unwrap();

        for (offline, url) in [
            (true, file_url(&dir.join("unreachable.toml"))),
            (false, file_url(&dir.join("unreachable.toml"))),
        ] {
            let (got, origin) = index_from_store(&store, &url, offline, false, Some(&shipped))
                .expect("the shipped copy is the fallback");
            assert_eq!(origin, IndexOrigin::Shipped, "offline={offline}");
            assert_eq!(got, shipped, "offline={offline}");
        }

        let err = index_from_store(
            &store,
            &file_url(&dir.join("unreachable.toml")),
            /* offline */ true,
            false,
            None,
        )
        .expect_err("an unreadable cache, no network, no shipped copy — nothing can answer");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("cannot be read by this `nros`"),
            "the error must say the cache is the broken piece:\n{msg}"
        );
        assert!(
            !msg.contains("none cached"),
            "a cache that exists must not be reported as absent:\n{msg}"
        );
        for needle in ["NROS_INDEX_URL", "NROS_OFFLINE", "--index"] {
            assert!(msg.contains(needle), "must still name `{needle}`:\n{msg}");
        }
        assert!(
            cache.is_file(),
            "an unreadable cache is left for the next fetch to replace"
        );
    }

    /// The remedy is per ORIGIN: `check-source-refs.py --write` only for a
    /// checkout's own index, `NROS_INDEX_REFRESH` for the store copy, `--index`
    /// for an explicit path — and never the checkout's gate for a store copy,
    /// which is what the measured refusal said.
    #[test]
    fn the_load_remedy_names_the_way_out_for_the_origin() {
        let p = Path::new("/some/nros-sdk-index.toml");
        let checkout = index_load_remedy(p, IndexWhence::Checkout);
        assert!(
            checkout.contains("check-source-refs.py --write"),
            "{checkout}"
        );
        let cached = index_load_remedy(p, IndexWhence::Store(IndexOrigin::Cached));
        assert!(cached.contains("NROS_INDEX_REFRESH=1"), "{cached}");
        assert!(!cached.contains("check-source-refs"), "{cached}");
        let explicit = index_load_remedy(p, IndexWhence::Explicit);
        assert!(explicit.contains("--index <path>"), "{explicit}");
        assert!(!explicit.contains("check-source-refs"), "{explicit}");
        for whence in [
            IndexWhence::Cwd,
            IndexWhence::Store(IndexOrigin::Fetched),
            IndexWhence::Store(IndexOrigin::Shipped),
        ] {
            let m = index_load_remedy(p, whence);
            assert!(m.contains(&p.display().to_string()), "{whence:?}: {m}");
            assert!(m.contains("--index"), "{whence:?}: {m}");
        }
    }

    // ---- RFC-0097 D12: `setup --check` covers the BUILD stage ---------------

    /// An index declaring one build-stage source with a probe that cannot be
    /// satisfied on any host. `dest` is relative to the workspace the report
    /// resolves against.
    fn build_stage_index(dest: &str) -> SdkIndex {
        SdkIndex::parse(&format!(
            "[source.rosidl]\nversion = \"humble\"\n\
             git = \"https://example/rosidl\"\nref = \"deadbeef\"\n\
             dest = \"{dest}\"\nbuild_stage = true\n\
             check = {{ python_import = \"nros_no_such_module_exists\" }}\n"
        ))
        .expect("the build-stage schema parses")
    }

    /// The D12 acceptance: on a host that has neither the vendored copy nor the
    /// thing itself, `--check` REPORTS it, by name, with the remedy.
    ///
    /// The state before this: `run_check_all` walked `[prereq.*]`, `[tool.*]`,
    /// `[rust.*]` and `[python.*]` and no `[source.*]` at all, so a full
    /// `nros setup --check` on this tree printed 101 lines and mentioned
    /// `rosidl` zero times. The first mention a no-ROS host got was a cyclone
    /// msg→IDL step failing mid-build.
    #[test]
    fn a_build_stage_source_neither_vendored_nor_present_is_reported_with_its_remedy() {
        let ws = crate::test_support::scratch_dir("d12_missing");
        let index = build_stage_index("third-party/ros/rosidl");

        let got = build_stage_report(&index, &ws);
        assert_eq!(got.len(), 1, "one build-stage source was declared");
        let (name, state, remedy) = &got[0];
        assert_eq!(name, "rosidl");
        assert_eq!(*state, ProbeResult::Missing);
        assert_eq!(remedy, "nros setup --source rosidl");
    }

    /// The vendored copy, once provisioned, satisfies it — the answer the
    /// remedy actually produces, and the only rung a host with no ROS has.
    #[test]
    fn a_provisioned_vendored_copy_satisfies_the_build_stage_check() {
        let ws = crate::test_support::scratch_dir("d12_vendored");
        let dest = "third-party/ros/rosidl";
        std::fs::create_dir_all(ws.join(dest)).unwrap();
        std::fs::write(ws.join(dest).join("README.md"), "x").unwrap();

        let got = build_stage_report(&build_stage_index(dest), &ws);
        assert_eq!(got[0].1, ProbeResult::Present);
    }

    /// The OTHER rung: a host that has the thing from somewhere else needs
    /// nothing provisioned, and reporting it MISSING there would exit `--check`
    /// nonzero on a correctly configured host. `sys` stands in for
    /// `rosidl_adapter` — importable on every host that has python3 at all.
    #[test]
    fn a_host_that_already_has_it_is_not_told_to_provision_a_vendored_copy() {
        let ws = crate::test_support::scratch_dir("d12_probe_rung");
        let index = SdkIndex::parse(
            "[source.rosidl]\nversion = \"humble\"\n\
             git = \"https://example/rosidl\"\nref = \"deadbeef\"\n\
             dest = \"third-party/ros/rosidl\"\nbuild_stage = true\n\
             check = { python_import = \"sys\" }\n",
        )
        .unwrap();
        assert!(
            !ws.join("third-party/ros/rosidl").exists(),
            "nothing is vendored — the probe must be what answers"
        );
        assert_eq!(build_stage_report(&index, &ws)[0].1, ProbeResult::Present);
    }

    /// GitHub #7047 -- `--source <name> --check` reports exactly the named
    /// sources that are absent, once each and in the order asked, and says
    /// nothing about a source nobody named.
    #[test]
    fn check_sources_reports_only_the_named_sources_that_are_absent() {
        let index = SdkIndex::parse(
            "[source.kernel]\nversion = \"1\"\ngit = \"https://example/k\"\nref = \"a\"\ndest = \"k\"\n\
             [source.apps]\nversion = \"1\"\ngit = \"https://example/a\"\nref = \"b\"\ndest = \"a\"\n\
             [source.other]\nversion = \"1\"\ngit = \"https://example/o\"\nref = \"c\"\ndest = \"o\"\n",
        )
        .unwrap();
        let names: Vec<String> = ["kernel", "apps", "kernel"].map(String::from).to_vec();
        let only_apps = |n: &str, _: &crate::orchestration::sdk_index::SourcePackage| n == "apps";
        assert_eq!(missing_sources(&index, &names, &only_apps), vec!["kernel"]);
        let none = |_: &str, _: &crate::orchestration::sdk_index::SourcePackage| false;
        assert_eq!(
            missing_sources(&index, &names, &none),
            vec!["kernel", "apps"]
        );
        let all = |_: &str, _: &crate::orchestration::sdk_index::SourcePackage| true;
        assert!(missing_sources(&index, &names, &all).is_empty());
    }

    /// phase-508 — a `location = "store"` row checked out in THIS repo is
    /// present when the checkout holds it, even with no store copy for the ref.
    /// That is the local-edit workflow the zenoh-pico row documents: the
    /// checkout outranks the store, every build reads it, and for an
    /// unpublished commit no store copy can exist. Asking only the store said
    /// MISSING and refused `build-test-fixtures`; the empty checkout below is
    /// the negative control, so the store path alone is not what answers.
    #[test]
    fn a_store_row_checked_out_in_the_repo_is_present_without_a_store_copy() {
        let ws = crate::test_support::scratch_dir("d12_store_row_checkout");
        let marker = ws.join(nros_build_paths::CHECKOUT_MARKER);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "").unwrap();
        let dest = "third-party/zp";
        std::fs::create_dir_all(ws.join(dest)).unwrap();
        let index = SdkIndex::parse(&format!(
            "[source.zp]\nversion = \"0.0.0-test-never-stored\"\nlocation = \"store\"\n\
             git = \"https://example/zp\"\nref = \"0123456789abcdef0123456789abcdef01234567\"\n\
             dest = \"{dest}\"\nsubmodule = \"{dest}\"\nbuild_stage = true\n"
        ))
        .unwrap();
        assert_eq!(
            build_stage_report(&index, &ws)[0].1,
            ProbeResult::Missing,
            "an empty checkout is not a tree"
        );
        std::fs::write(ws.join(dest).join("version.txt"), "0.0.0").unwrap();
        assert_eq!(build_stage_report(&index, &ws)[0].1, ProbeResult::Present);
    }

    /// A source that is NOT `build_stage` stays off this report. Every
    /// `[source.*]` in the tree would otherwise be reported — the cross-only
    /// kernels a native-only user never builds included — and `--check` would
    /// fail on a host with nothing wrong with it.
    #[test]
    fn an_ordinary_source_is_not_a_build_stage_row() {
        let ws = crate::test_support::scratch_dir("d12_not_build_stage");
        let index = SdkIndex::parse(
            "[source.freertos-kernel]\nversion = \"11\"\n\
             git = \"https://example/f\"\nref = \"v11\"\ndest = \"third-party/f\"\n",
        )
        .unwrap();
        assert!(build_stage_report(&index, &ws).is_empty());
    }

    /// The DATA half of D12, asserted against the tree's own index — a code
    /// path with no `build_stage = true` anywhere reports nothing and passes
    /// every test above.
    #[test]
    fn the_shipped_index_declares_rosidl_as_a_build_stage_source() {
        let index_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(INDEX_FILE);
        let index = SdkIndex::load(&index_path)
            .unwrap_or_else(|e| panic!("load {}: {e:#}", index_path.display()));
        let rosidl = index
            .source
            .get("rosidl")
            .expect("[source.rosidl] is in this tree's index");
        assert!(
            rosidl.build_stage,
            "rosidl rides [rmw.cyclonedds], which `nros setup <board>` never \
             resolves (rmw defaults to zenoh) — it must be on the --check report"
        );
        let check = rosidl
            .check
            .as_ref()
            .expect("without a probe, every ROS host reports MISSING and --check exits nonzero");
        // `rosidl_adapter.cli`, not `rosidl_adapter` — issue 1457/1484. The
        // package alone imports with none of its third-party deps present, so
        // the narrower module answered PRESENT for an interpreter that could
        // not run `msg2idl.py`. The probe asks what the script asks.
        assert_eq!(check.python_import.as_deref(), Some("rosidl_adapter.cli"));
        assert_eq!(check.env.as_deref(), Some("NROS_ROSIDL_ADAPTER_BIN_DIR"));
    }

    /// A `build_stage` entry that nothing can LOCATE is refused at LOAD: the
    /// report asks whether its provisioned directory is populated, so such an
    /// entry would be reported MISSING forever with a remedy that provisions
    /// nothing visible.
    #[test]
    fn a_build_stage_source_nothing_can_locate_is_refused() {
        let err = SdkIndex::parse("[source.x]\nversion = \"1\"\nbuild_stage = true\n")
            .unwrap()
            .validate()
            .expect_err("nothing names where it lives");
        assert!(
            format!("{err:#}").contains("build_stage"),
            "the refusal must name the field: {err:#}"
        );
    }

    /// The other half of that rule, and the case the FIRST version of it got
    /// wrong: a store source has no `dest` ON PURPOSE (RFC-0095 D1/D2 — the path
    /// is derived from name + version so nobody can spell it twice), and
    /// `rosidl` is simultaneously the only build-stage source we have. A rule
    /// spelled `build_stage && dest.is_none()` therefore refused the SHIPPED
    /// index, which is every `nros` failing to read its own manifest.
    ///
    /// `the_shipped_index_declares_rosidl_as_a_build_stage_source` loads the
    /// real file and would have caught it too; this pins the rule directly, so
    /// the reason survives even if the shipped entry changes shape again.
    #[test]
    fn a_build_stage_source_in_the_store_needs_no_dest() {
        SdkIndex::parse("[source.x]\nversion = \"1\"\nbuild_stage = true\nlocation = \"store\"\n")
            .unwrap()
            .validate()
            .expect(
                "a store source derives its path; requiring `dest` here refuses the real index",
            );
    }

    /// issue 0603 — a `header` probe answers about the `-dev` package, where
    /// `sharedlib` answers about the runtime one.
    ///
    /// The regression this pins: `sharedlib` PREFIX-matches, so
    /// `sharedlib = "libmbedtls.so"` accepted the `libmbedtls.so.14` that the
    /// RUNTIME package ships, and the gate reported a header-less host as ready.
    /// A header the compiler can actually reach is the honest test.
    #[test]
    fn header_probe_answers_missing_for_an_absent_header() {
        use crate::orchestration::sdk_index::CheckProbe;
        if std::env::consts::OS != "linux" {
            return; // probe is Linux-only by construction; `Unknown` elsewhere.
        }
        let absent = CheckProbe {
            header: Some("nros-nonexistent-probe/should-not-exist.h".into()),
            ..Default::default()
        };
        assert_eq!(run_probe(Some(&absent)), ProbeResult::Missing);

        // A header every Linux toolchain has, to prove the probe is not simply
        // always-missing — which would trade a false positive for a false
        // negative and hard-block `nros setup` on an already-provisioned host.
        let present = CheckProbe {
            header: Some("stdio.h".into()),
            ..Default::default()
        };
        assert_eq!(run_probe(Some(&present)), ProbeResult::Present);
    }

    fn board_index() -> SdkIndex {
        SdkIndex::parse(
            "[board.mps2-an385-freertos]\npackages=[\"arm-none-eabi-gcc\",\"qemu\",\"freertos-kernel\",\"lwip\"]\n\
             [board.rv-virt-threadx]\npackages=[\"riscv-none-elf-gcc\",\"qemu\",\"threadx\"]\n\
             [board.esp32-c3-baremetal]\narch=\"riscv32\"\npackages=[]\n\
             [board.linux]\npackages=[\"zenohd\"]\n\
             [board.gated-example]\npackages=[\"arm-none-eabi-gcc\",\"a-gated-sdk\"]\n",
        )
        .unwrap()
    }

    #[test]
    fn resolves_board_package_sets_from_index() {
        let idx = board_index();
        let fr = resolve_packages(&idx, "mps2-an385-freertos").unwrap();
        assert!(fr.contains(&"arm-none-eabi-gcc") && fr.contains(&"qemu"));
        assert!(fr.contains(&"freertos-kernel") && fr.contains(&"lwip"));

        let tx = resolve_packages(&idx, "rv-virt-threadx").unwrap();
        assert!(
            tx.contains(&"riscv-none-elf-gcc") && tx.contains(&"qemu") && tx.contains(&"threadx")
        );

        // A retired board is refused by name, not resolved to nothing.
        let err = resolve_packages(&idx, "esp32-c3-baremetal").unwrap_err();
        assert!(
            format!("{err:#}").contains("real-time wait promise"),
            "{err:#}"
        );
        assert_eq!(resolve_packages(&idx, "linux").unwrap(), vec!["zenohd"]);
        // A board whose set mixes a hosted tool with a license-gated one.
        let gated = resolve_packages(&idx, "gated-example").unwrap();
        assert!(gated.contains(&"arm-none-eabi-gcc") && gated.contains(&"a-gated-sdk"));

        // Unknown board → error (no silent wrong guess), lists known boards.
        let err = resolve_packages(&idx, "totally-unknown")
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown board") && err.contains("linux"));
    }

    /// phase-500 W5 — `nros setup native` (W1's deprecated alias of `linux`)
    /// and `nros setup posix` REFUSE, naming `linux`, on every path that
    /// takes a board: the provisioning lookup, `--check`, and the RMW union.
    /// Even an index that still carried the old row cannot answer for it.
    #[test]
    fn a_retired_host_board_key_is_refused_naming_linux() {
        let stale = SdkIndex::parse(
            "[board.native]\npackages=[\"zenohd\"]\n[board.posix]\npackages=[]\n\
             [board.linux]\npackages=[\"zenohd\"]\n",
        )
        .unwrap();
        for key in ["native", "posix"] {
            for err in [
                resolve_packages(&stale, key).unwrap_err().to_string(),
                resolve_packages_with_rmw(&stale, key, None)
                    .unwrap_err()
                    .to_string(),
                check_board_argument(&stale, Some(key))
                    .unwrap_err()
                    .to_string(),
            ] {
                assert!(
                    err.contains(&format!("board `{key}`")) && err.contains("write `linux`"),
                    "{key}: {err}"
                );
            }
        }
        assert_eq!(resolve_packages(&stale, "linux").unwrap(), vec!["zenohd"]);
    }

    #[test]
    fn check_validates_a_board_argument_it_does_not_otherwise_use() {
        // phase-422 W7. `--check` walks the `[system.*]`/`[rust.*]`/`[python.*]`
        // classes and a board does not narrow that, so the board argument used
        // to be dropped on the floor: `nros setup not-a-board --check` printed
        // the same all-clear as `nros setup linux --check` and exited 0. The
        // one command a user runs to ASK whether a board is provisionable
        // answered yes for a name that is not a board.
        //
        // This test binds the RULE, not the dispatch order that broke it —
        // see the note on `check_board_argument`.
        let idx =
            SdkIndex::parse("[tool.zenohd]\nversion=\"1\"\n[board.linux]\npackages=[\"zenohd\"]\n")
                .unwrap();

        // No board named: nothing to validate, nothing to say.
        assert!(check_board_argument(&idx, None).unwrap().is_none());

        // A real board resolves, and the notice says what --check actually
        // covered rather than implying the board scoped it.
        let notice = check_board_argument(&idx, Some("linux")).unwrap().unwrap();
        assert!(notice.contains("linux") && notice.contains("does not"));

        // The regression itself: an unknown board must be an ERROR here, not a
        // pass, and must still list what is known.
        let err = check_board_argument(&idx, Some("not-a-board"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unknown board") && err.contains("linux"),
            "{err}"
        );
    }

    #[test]
    fn resolve_with_rmw_unions_board_and_rmw_packages() {
        let idx = SdkIndex::parse(
            "[tool.zenohd]\nversion=\"1\"\n[tool.xrce-agent]\nversion=\"1\"\n\
             [rmw.zenoh]\npackages=[\"zenohd\"]\n[rmw.xrce]\npackages=[\"xrce-agent\"]\n\
             [board.linux]\npackages=[]\n[board.mps2-an385-freertos]\npackages=[\"qemu\"]\n",
        )
        .unwrap();
        // Default RMW is zenoh.
        assert_eq!(
            resolve_packages_with_rmw(&idx, "linux", None).unwrap(),
            vec!["zenohd"]
        );
        // Explicit RMW swaps the daemon, board contributes the rest.
        assert_eq!(
            resolve_packages_with_rmw(&idx, "linux", Some("xrce")).unwrap(),
            vec!["xrce-agent"]
        );
        let fr = resolve_packages_with_rmw(&idx, "mps2-an385-freertos", Some("xrce")).unwrap();
        assert!(fr.contains(&"qemu") && fr.contains(&"xrce-agent"));
        // Unknown RMW errors (lists known).
        assert!(resolve_packages_with_rmw(&idx, "linux", Some("nope")).is_err());
        // Legacy index without an [rmw.*] table → board set unchanged.
        let legacy = SdkIndex::parse("[board.linux]\npackages=[\"zenohd\"]\n").unwrap();
        assert_eq!(
            resolve_packages_with_rmw(&legacy, "linux", None).unwrap(),
            vec!["zenohd"]
        );
    }

    #[test]
    fn every_board_with_a_c_or_cpp_road_carries_the_host_build_tools_and_others_do_not() {
        // Issues 1839, 3042. A synthetic index, so the rule is bound
        // independently of what the shipped index happens to list.
        let idx = SdkIndex::parse(
            "[tool.corrosion]\nversion=\"1\"\n[tool.ninja]\nversion=\"1\"\n\
             [tool.zenohd]\nversion=\"1\"\n\
             [rmw.zenoh]\npackages=[\"zenohd\"]\n\
             [board.linux]\nplatform=\"posix\"\npackages=[]\n\
             [board.fr]\nplatform=\"freertos\"\npackages=[\"qemu\"]\n\
             [board.zephyr]\nplatform=\"zephyr\"\npackages=[]\n\
             [board.esp]\nplatform=\"esp32\"\npackages=[]\n\
             [board.bare]\npackages=[]\n",
        )
        .unwrap();
        let tools: Vec<&str> = crate::builder::preflight::host_build_store_tools().collect();
        assert_eq!(tools, ["ninja", "corrosion"]);
        // A West board too (issue 3037): its device build is its own cmake
        // project, but the host builds of a C/C++ node still need them.
        for b in ["linux", "fr", "zephyr"] {
            let set = resolve_packages_with_rmw(&idx, b, None).unwrap();
            for t in &tools {
                assert!(set.contains(t), "{b} lacks {t}: {set:?}");
            }
        }
        // esp32 has no cross-language road; a board with no platform has
        // nothing to ask.
        for b in ["esp", "bare"] {
            let set = resolve_packages_with_rmw(&idx, b, None).unwrap();
            for t in &tools {
                assert!(!set.contains(t), "{b} has {t}: {set:?}");
            }
        }
        // An index without a tool installs nothing it cannot name.
        let only_corrosion = SdkIndex::parse(
            "[tool.corrosion]\nversion=\"1\"\n[board.linux]\nplatform=\"posix\"\npackages=[]\n",
        )
        .unwrap();
        assert_eq!(road_build_tools(&only_corrosion, "linux"), ["corrosion"]);
        let no_tool = SdkIndex::parse("[board.linux]\nplatform=\"posix\"\npackages=[]\n").unwrap();
        assert!(road_build_tools(&no_tool, "linux").is_empty());
    }

    /// Issue 2068, against the REAL index: on a host with neither, `nros setup`
    /// for each NuttX board asks for the kconfig-frontends tools and `unzip` — the two host
    /// tools the kernel build needs, which nothing tied to a NuttX board before
    /// `[source.*]` could carry a `system` list. Same plan, same state probe
    /// shape the board path builds; only the host's answers are injected.
    #[test]
    fn shipped_index_nuttx_setup_asks_for_the_kernel_builds_host_tools() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        let idx = SdkIndex::load(&path).unwrap();
        let root = crate::test_support::scratch_dir("nuttx-host-tools");
        let host = host_key();
        for board in ["qemu-armv7a-nuttx", "rv-virt-nuttx"] {
            let pkgs = resolve_packages_with_rmw(&idx, board, None).unwrap();
            let lacking = ["kconfig-frontends", "unzip"];
            let plan = SessionPlan::resolve(
                &idx,
                &pkgs,
                &PlanInputs {
                    root: &root,
                    host: &host,
                    prefix_override: None,
                    mode: Mode::Board,
                },
                &mut |k| {
                    if lacking.contains(&k) {
                        PrereqState::Missing
                    } else {
                        PrereqState::Present
                    }
                },
                &Default::default(),
            )
            .unwrap();
            for key in lacking {
                assert!(
                    plan.system.os.contains_key(key),
                    "{board}: `{key}` not asked; asked = {:?}",
                    plan.system.os.keys().collect::<Vec<_>>()
                );
            }
            let text = plan.system.render(
                &idx.prereqs(),
                Some("apt"),
                &crate::orchestration::sdk_index::PrereqContext::from_env(),
                "ask:",
                None,
            );
            assert!(
                text.contains("kconfig-frontends-nox") && text.contains("unzip"),
                "{board}: the apt command names both:\n{text}"
            );
        }
    }

    /// Issue 2099, against the REAL index: `nros setup <nuttx board> --sudo`
    /// RUNS the plan's ask — one composed command naming both packages, through
    /// the same `install_system_ask` `--tool --sudo` uses — before anything is
    /// fetched, then resolves again over what the probes answer after it. The
    /// executor is a recorder: no test runs `sudo`.
    #[test]
    fn shipped_index_nuttx_board_sudo_installs_the_plans_ask_once() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        let idx = SdkIndex::load(&path).unwrap();
        let prereqs = idx.prereqs();
        let root = crate::test_support::scratch_dir("nuttx-board-sudo");
        let host = host_key();
        let ledger = SessionLedger::at(&root.join("asked"));
        for board in ["qemu-armv7a-nuttx", "rv-virt-nuttx"] {
            let pkgs = resolve_packages_with_rmw(&idx, board, None).unwrap();
            let inputs = PlanInputs {
                root: &root,
                host: &host,
                prefix_override: None,
                mode: Mode::Board,
            };
            for (sudo, dry_run, want_runs) in [(true, false, 1), (false, false, 0), (true, true, 0)]
            {
                let installed = std::cell::Cell::new(false);
                let mut ran: Vec<String> = Vec::new();
                let mut state = |k: &str| {
                    if ["kconfig-frontends", "unzip"].contains(&k) && !installed.get() {
                        PrereqState::Missing
                    } else {
                        PrereqState::Present
                    }
                };
                let plan = resolve_installing_system(
                    &mut |asked| SessionPlan::resolve(&idx, &pkgs, &inputs, &mut state, asked),
                    &ledger,
                    sudo,
                    dry_run,
                    &prereqs,
                    Some("apt"),
                    "test",
                    &mut |cmd| {
                        ran.push(cmd.to_string());
                        installed.set(true);
                        Ok(())
                    },
                )
                .unwrap();
                let case = format!("{board} sudo={sudo} dry_run={dry_run}");
                assert_eq!(ran.len(), want_runs, "{case}: ran {ran:?}");
                if let Some(cmd) = ran.first() {
                    assert!(cmd.starts_with("sudo apt-get install -y"), "{case}: {cmd}");
                    assert!(
                        cmd.contains("kconfig-frontends-nox") && cmd.contains("unzip"),
                        "{case}: {cmd}"
                    );
                    assert!(
                        plan.system.is_empty(),
                        "{case}: the plan was not resolved again after the install"
                    );
                } else {
                    assert!(
                        plan.system.os.contains_key("kconfig-frontends")
                            && plan.system.os.contains_key("unzip"),
                        "{case}: without an install the ask stands"
                    );
                }
            }
        }
    }

    /// Issue 2099 — the ask's printed hint names a line that accepts `--sudo`,
    /// or no line at all; never the bare "(or re-run with --sudo)" that was
    /// printed on paths refusing it.
    #[test]
    fn a_printed_ask_offers_the_callers_own_sudo_line_or_none() {
        let idx = SdkIndex::parse("[prereq.k1]\napt = [\"p1\"]\n").unwrap();
        let mut state = |_: &str| PrereqState::Missing;
        let ask = session::SystemAsk::collect(
            [("k1", "qemu-armv7a-nuttx")],
            &mut state,
            &Default::default(),
            &Default::default(),
            false,
        );
        let ctx = crate::orchestration::sdk_index::PrereqContext::from_env();
        let line = sudo_rerun_line(&["qemu-armv7a-nuttx"]);
        let offered = ask.render(&idx.prereqs(), Some("apt"), &ctx, "ask:", Some(&line));
        assert!(
            offered.contains("or run `nros setup qemu-armv7a-nuttx --sudo`"),
            "{offered}"
        );
        let plain = ask.render(&idx.prereqs(), Some("apt"), &ctx, "ask:", None);
        assert!(plain.contains("Install with:\n  sudo apt-get"), "{plain}");
        for text in [&offered, &plain] {
            assert!(!text.contains("re-run with --sudo"), "{text}");
        }
    }

    /// No package manager: the shared installer refuses naming the keys, and
    /// runs nothing.
    #[test]
    fn install_system_ask_without_a_manager_refuses_and_runs_nothing() {
        let idx = SdkIndex::parse("[prereq.k1]\napt = [\"p1\"]\n").unwrap();
        let mut state = |_: &str| PrereqState::Missing;
        let ask = session::SystemAsk::collect(
            [("k1", "b")],
            &mut state,
            &Default::default(),
            &Default::default(),
            false,
        );
        let ctx = crate::orchestration::sdk_index::PrereqContext::from_env();
        let mut ran = 0;
        let err = install_system_ask(&ask, &idx.prereqs(), None, &ctx, "who", &mut |_| {
            ran += 1;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(ran, 0);
        assert!(format!("{err}").contains("k1"), "{err}");
    }

    #[test]
    fn shipped_index_linux_setup_provisions_what_a_cmake_configure_needs() {
        // Issues 1839, 3037, 3042, against the REAL index: every board with
        // any road for a C/C++ node -- a West board too -- plans a superset
        // of the store tools the host build of those nodes needs, as the ONE
        // declaration the preflight checks states them; every other board
        // plans none. The book's `nros setup linux --rmw <any>` among them.
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nros-sdk-index.toml");
        let idx = SdkIndex::load(&path).unwrap();
        let tools: Vec<&str> = crate::builder::preflight::host_build_store_tools().collect();
        assert!(!tools.is_empty());
        for t in &tools {
            assert!(
                idx.tool.contains_key(*t),
                "nros-sdk-index.toml lost [tool.{t}], which the host build of C/C++ nodes needs"
            );
        }
        for rmw in idx.rmw.keys() {
            let set = resolve_packages_with_rmw(&idx, "linux", Some(rmw)).unwrap();
            for t in &tools {
                assert!(set.contains(t), "linux --rmw {rmw} lacks {t}: {set:?}");
            }
        }
        for (name, b) in &idx.board {
            let platform = b.platform.as_deref().unwrap_or_else(|| {
                panic!("[board.{name}] has no platform, so its road cannot be asked")
            });
            let c_or_cpp_road = matches!(
                crate::builder::plan::driver_for(platform, true),
                Ok(crate::builder::plan::Driver::CMake | crate::builder::plan::Driver::West)
            );
            let set = resolve_packages_with_rmw(&idx, name, None).unwrap();
            for t in &tools {
                assert_eq!(
                    set.contains(t),
                    c_or_cpp_road,
                    "[board.{name}] {t}: {set:?}"
                );
            }
        }
        // And the refusal that names this verb is the one the configure prints.
        let cmake = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../cmake/NanoRosCorrosion.cmake"),
        )
        .unwrap();
        assert!(
            cmake.contains("nros setup --tool corrosion") && cmake.contains("nros setup <board>")
        );
    }

    #[test]
    fn locate_index_falls_back_to_workspace() {
        let ws = crate::test_support::scratch_dir("idx");
        std::fs::create_dir_all(&ws).unwrap();
        // The store rung is injected: on a host that has run `nros setup` the
        // real one answers `~/.nros/fetch/nros-sdk-index.toml`, and this test
        // asserted `None` against it (red on every such host, green on CI).
        let store = ws.join("store-copy.toml");
        // No index in the workspace yet → the store rung answers (cwd has none
        // under `cargo test`), and with no store either → None.
        assert_eq!(locate_index_with(Some(&ws), || None), None);
        assert_eq!(
            locate_index_with(Some(&ws), || Some(store.clone())),
            Some(store.clone())
        );
        // With one present → the workspace copy wins over the store.
        let idx = ws.join("nros-sdk-index.toml");
        std::fs::write(&idx, "[tool.qemu]\nversion=\"1\"\n").unwrap();
        assert_eq!(
            locate_index_with(Some(&ws), || Some(store.clone())),
            Some(idx)
        );
        std::fs::remove_dir_all(&ws).ok();
    }

    #[test]
    fn ensure_tools_noop_without_index() {
        // No index ⇒ Ok no-op. Stated, not arranged: a temp workspace with no
        // index still reaches the STORE's copy on a host that has run `nros
        // setup`, where `linux` resolves `zenohd` and this "no-op" provisions.
        assert_eq!(
            ensure_tools_from("linux", None).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn disposition_reflects_index_state() {
        let idx = SdkIndex::parse(
            "[tool.qemu]\nversion=\"11.0\"\ndist.linux-x86_64={url=\"u\",sha256=\"h\"}\n\
             [tool.riscv-none-elf-gcc]\nversion=\"14\"\n[tool.riscv-none-elf-gcc.source]\ngit=\"g\"\nref=\"r\"\n\
             [source.freertos-kernel]\nversion=\"10.6.2\"\n\
             [gated.nv-spe-fsp]\nversion=\"36.3\"\nenv=\"NV_SPE_FSP_DIR\"\n",
        )
        .unwrap();
        assert!(disposition(&idx, "qemu", "linux-x86_64").starts_with("prebuilt"));
        assert!(disposition(&idx, "qemu", "macos-arm64").starts_with("UNAVAILABLE"));
        assert!(disposition(&idx, "riscv-none-elf-gcc", "macos-arm64").starts_with("source build"));
        assert!(disposition(&idx, "freertos-kernel", "linux-x86_64").starts_with("source "));
        assert!(disposition(&idx, "nv-spe-fsp", "linux-x86_64").starts_with("license-gated"));
        assert!(disposition(&idx, "openocd", "linux-x86_64").starts_with("NOT in index"));
    }

    /// issue 0374 — the up-front "BUILDING FROM SOURCE" heads-up must name
    /// exactly the tools this host compiles: a tool with a dist for the host is
    /// prebuilt, one without falls back to source, and `[source.*]` submodule
    /// packages are a checkout rather than a build. Getting this wrong in
    /// either direction is bad: a missed name is the unannounced multi-minute
    /// stall the issue was filed for, a spurious one trains users to ignore the
    /// warning.
    #[test]
    fn source_builds_lists_only_this_hosts_source_builds() {
        // qemu: dist for linux + a source fallback — prebuilt on linux, built
        // on any other host. zenohd: source only, built everywhere (the real
        // [tool.zenohd] shape that prompted this issue).
        let idx = SdkIndex::parse(
            "[tool.qemu]\nversion=\"11.0\"\ndist.linux-x86_64={url=\"u\",sha256=\"h\"}\n\
             [tool.qemu.source]\ngit=\"g\"\nref=\"r\"\n\
             [tool.zenohd]\nversion=\"1.7.2\"\n[tool.zenohd.source]\ngit=\"g\"\nref=\"r\"\n\
             [source.mbedtls]\nversion=\"3.x\"\n",
        )
        .unwrap();
        // An empty store, so nothing resolves to `Present`.
        let root = crate::test_support::scratch_dir("source-build-names");
        // Through the session plan (phase-447 E2), which is where the board
        // path reads it from — the heads-up and the install see ONE resolution.
        let builds = |pkgs: &[&'static str], host: &str| -> Vec<String> {
            SessionPlan::resolve(
                &idx,
                pkgs,
                &PlanInputs {
                    root: &root,
                    host,
                    prefix_override: None,
                    mode: Mode::Board,
                },
                &mut |_| PrereqState::Present,
                &Default::default(),
            )
            .unwrap()
            .source_builds()
            .into_iter()
            .map(str::to_string)
            .collect()
        };

        let pkgs = ["qemu", "zenohd", "mbedtls"];
        assert_eq!(
            builds(&pkgs, "linux-x86_64"),
            vec!["zenohd"],
            "only the dist-less [tool.*] entry is a source build on this host"
        );

        // Same index, a host the prebuilt does not cover: qemu joins the list.
        assert_eq!(builds(&pkgs, "macos-arm64"), vec!["qemu", "zenohd"]);

        // Nothing to build => nothing to warn about (warn_source_builds is a
        // no-op on an empty slice).
        assert!(builds(&["mbedtls"], "linux-x86_64").is_empty());
    }

    // ---- phase-404 W2/W3 ----

    /// The chain engages ONLY on `providers`, so every entry that predates
    /// phase-404 keeps its exact probe. This is what makes the change additive:
    /// zero entries used `providers` before, so nothing moved until the index
    /// opted `openocd` in.
    #[test]
    fn a_single_provider_entry_is_not_a_chain() {
        use crate::orchestration::sdk_index::{PrereqDep, Provider};
        let plain = PrereqDep::default();
        assert!(
            plain.providers.is_empty(),
            "the old shape stays out of the chain"
        );
        assert_eq!(plain.provider_chain(), vec![Provider::System]);

        let chained = PrereqDep {
            providers: vec![Provider::System, Provider::Sdk],
            ..Default::default()
        };
        assert_eq!(
            chained.provider_chain(),
            vec![Provider::System, Provider::Sdk],
            "order is preference, first satisfying wins"
        );
    }

    /// `--offline` DROPS system rather than reordering. Reordering would still
    /// let a system copy win when the store is empty, which is not what an
    /// air-gapped or reproducible build asked for.
    #[test]
    fn offline_removes_system_from_the_chain_it_does_not_reorder() {
        use crate::orchestration::sdk_index::Provider;
        let chain = [Provider::System, Provider::Sdk];
        let offline: Vec<_> = chain
            .iter()
            .copied()
            .filter(|p| !matches!(p, Provider::System))
            .collect();
        assert_eq!(offline, vec![Provider::Sdk]);
        assert!(
            !offline.contains(&Provider::System),
            "system must be absent, not merely last"
        );
    }

    #[test]
    fn the_provider_label_names_the_version_when_there_is_one() {
        use crate::orchestration::sdk_index::Provider;
        assert_eq!(
            provider_label(Provider::System, Some("0.12.0")),
            "system 0.12.0"
        );
        assert_eq!(
            provider_label(Provider::Sdk, Some("0.12.0-nros2")),
            "sdk 0.12.0-nros2"
        );
        assert_eq!(provider_label(Provider::Submodule, None), "submodule");
    }

    // ---- phase-447 C1 / RFC-0099 D5: smoke runs on the INSTALL path ---------
    //
    // Every test below builds a real prefix with a real executable in it, so
    // the probe spawns a process exactly as it does against a dist. A mock of
    // `failing_smoke_at` would assert only that the collector calls what it
    // calls.

    /// A fake dist prefix: `<dir>/bin/<name>` is a shell script printing `says`.
    ///
    /// Through `write_executable_stub` — issue 0476: holding the write
    /// descriptor while another test thread forks makes the exec `ETXTBSY`,
    /// 245 times in 1200 on this machine.
    #[cfg(unix)]
    fn fake_dist(dir: &Path, name: &str, says: &str) -> PathBuf {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        crate::test_support::write_executable_stub(
            &bin.join(name),
            &format!("#!/bin/sh\necho '{says}'\n"),
        );
        dir.to_path_buf()
    }

    #[cfg(unix)]
    fn tool_with_probe(run: &str, expect: &str) -> ToolPackage {
        let raw = format!(
            "[tool.t]\nversion = \"1.0\"\nsmoke = [{{ run = \"{run}\", expect = \"{expect}\" }}]\n"
        );
        SdkIndex::parse(&raw).unwrap().tool.remove("t").unwrap()
    }

    /// The probe measures the prefix it is GIVEN, not the shared store.
    ///
    /// `--tool <name> --prefix build/qemu` installs outside the store on
    /// purpose, so a store-derived path would answer about a different copy —
    /// or, on a host that has never run `nros setup`, about nothing.
    #[cfg(unix)]
    #[test]
    fn a_smoke_probe_measures_the_prefix_it_is_given() {
        let dir = crate::test_support::scratch_dir("c1_prefix_is_honoured");
        let good = fake_dist(&dir.join("good"), "widget", "widget 1.0");
        let bad = fake_dist(&dir.join("bad"), "widget", "Segmentation fault");
        let tool = tool_with_probe("bin/widget --version", "widget 1.0");

        assert!(failing_smoke_at(&good, &tool).is_none());
        let (cmd, why) = failing_smoke_at(&bad, &tool).expect("the bad prefix must fail");
        assert_eq!(cmd, "bin/widget --version");
        assert!(why.contains("Segmentation fault"), "{why}");

        // A prefix with nothing in it is a FAILURE, never a pass: that is the
        // "installed successfully, cannot run" case in its purest form.
        let (_, why) = failing_smoke_at(&dir.join("empty"), &tool).expect("absent binary fails");
        assert!(why.contains("could not run it"), "{why}");
    }

    /// The probe does not inherit the caller's loader environment — MEASURED,
    /// through the real spawn, by asking the child what it can see.
    ///
    /// This is correctness, not hygiene: with ROS sourced, `LD_LIBRARY_PATH`
    /// shadows a bundled library, so a dist that cannot run on its own passes
    /// because the caller's host lent it one. On the install path that is worse
    /// than on `--check` — it writes the lock and reports success.
    ///
    /// `PYTHONPATH`/`PYTHONHOME` are asserted against the list rather than
    /// through a spawn: poisoning either in this process reaches every other
    /// test's children too, and the interpreter half is exactly what took gdb's
    /// diagnosis down a blind alley in 0929.
    #[cfg(unix)]
    #[test]
    fn a_smoke_probe_does_not_inherit_the_callers_loader_environment() {
        assert!(SMOKE_STRIPPED_ENV.contains(&"LD_LIBRARY_PATH"));
        assert!(SMOKE_STRIPPED_ENV.contains(&"PYTHONPATH"));
        assert!(SMOKE_STRIPPED_ENV.contains(&"PYTHONHOME"));

        let dir = crate::test_support::scratch_dir("c1_env_stripping");
        // The stub reports what it INHERITED, so the assertion is on the
        // child's own view rather than on the parent's intent.
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        crate::test_support::write_executable_stub(
            &dir.join("bin").join("widget"),
            "#!/bin/sh\necho \"saw:[$LD_LIBRARY_PATH]\"\n",
        );
        let tool = tool_with_probe("bin/widget", "saw:[]");

        // A directory that does not exist: the loader skips it, so a sibling
        // test's child inheriting this for the length of the call is harmless.
        let poison = dir.join("no-such-lib-dir");
        let restore = std::env::var_os("LD_LIBRARY_PATH");
        unsafe { std::env::set_var("LD_LIBRARY_PATH", &poison) };
        let verdict = failing_smoke_at(&dir, &tool);
        match restore {
            Some(v) => unsafe { std::env::set_var("LD_LIBRARY_PATH", v) },
            None => unsafe { std::env::remove_var("LD_LIBRARY_PATH") },
        }

        // `expect` is `saw:[]`, so a probe that inherited the poison fails —
        // and the failure text is what the child actually saw.
        assert!(
            verdict.is_none(),
            "the probe inherited the caller's LD_LIBRARY_PATH: {verdict:?}"
        );
    }

    /// Acceptance, first half: the report NAMES the probe and what it printed.
    /// Second half: one broken package does not abort the other twenty.
    #[cfg(unix)]
    #[test]
    fn a_broken_package_is_reported_at_the_end_and_never_stops_the_others() {
        let dir = crate::test_support::scratch_dir("c1_report_at_the_end");
        let tool = tool_with_probe("bin/widget --version", "widget 1.0");
        let index = SdkIndex::parse(
            "[tool.broken]\nversion = \"1.0\"\n\
             [tool.fine]\nversion = \"1.0\"\n\
             [tool.fine.source]\ngit = \"https://example.invalid/x\"\nref = \"v1\"\n\
             install = \"true\"\n",
        )
        .unwrap();

        let mut smoke = SmokeFailures::default();
        smoke.observe(
            "first-ok",
            &fake_dist(&dir.join("a"), "widget", "widget 1.0"),
            &tool,
        );
        smoke.observe(
            "broken",
            &fake_dist(
                &dir.join("b"),
                "widget",
                "libfoo.so.1: cannot open shared object file",
            ),
            &tool,
        );
        // The loop reached this one, which is the whole point of collecting.
        smoke.observe(
            "later-ok",
            &fake_dist(&dir.join("c"), "widget", "widget 1.0"),
            &tool,
        );

        assert_eq!(smoke.rows.len(), 1, "only the broken one fails");
        assert_eq!(smoke.passed, vec!["first-ok", "later-ok"]);

        let text = smoke.render(&index);
        assert!(text.contains("[BROKEN]  broken"), "{text}");
        // The probe that was run …
        assert!(
            text.contains("`bin/widget --version` does not work"),
            "{text}"
        );
        // … and what it printed. Without this the user is told a name and a
        // verdict, and has to reproduce the run to learn anything.
        assert!(text.contains("cannot open shared object file"), "{text}");
        // A remedy that knows whether one exists. `broken` has no source recipe.
        assert!(text.contains("has no source recipe"), "{text}");
        let report = session::SessionReport {
            smoke,
            ..Default::default()
        };
        assert!(
            report.conclude(&index).is_err(),
            "the run must exit non-zero"
        );
    }

    /// A package with a `source` recipe is told so — the remedy differs, and
    /// the report must not offer a fallback that does not exist (nor withhold
    /// one that does).
    #[cfg(unix)]
    #[test]
    fn the_remedy_names_the_source_recipe_only_when_there_is_one() {
        let dir = crate::test_support::scratch_dir("c1_remedy");
        let index = SdkIndex::parse(
            "[tool.fine]\nversion = \"1.0\"\n\
             [tool.fine.source]\ngit = \"https://example.invalid/x\"\nref = \"v1\"\n\
             install = \"true\"\n",
        )
        .unwrap();
        let tool = tool_with_probe("bin/widget --version", "widget 1.0");
        let mut smoke = SmokeFailures::default();
        smoke.observe("fine", &fake_dist(&dir, "widget", "nope"), &tool);
        let text = smoke.render(&index);
        assert!(text.contains("[tool.fine.source] exists"), "{text}");
    }

    /// The acceptance, end to end and through the REAL install path: a dist
    /// that downloads, verifies and unpacks and then does not run fails HERE,
    /// at unpack, not at first use.
    ///
    /// It drives `install_tools` with a `file://` dist, so download →
    /// sha256 → `tar -xf` → provenance all really happen. A test that called
    /// the collector directly would prove the collector works and say nothing
    /// about whether anything calls it — which is the whole of C1.
    ///
    /// `--prefix` keeps it out of the shared store (and is the case
    /// `failing_smoke_at` exists for: a store-derived path would probe some
    /// other copy of `widget`, or none).
    #[cfg(unix)]
    #[test]
    fn a_dist_that_unpacks_and_cannot_run_fails_at_install() {
        let dir = crate::test_support::scratch_dir("c1_install_path_e2e");
        let stage = dir.join("stage");
        std::fs::create_dir_all(stage.join("bin")).unwrap();

        let pack = |says: &str, tag: &str| -> (PathBuf, String) {
            crate::test_support::write_executable_stub(
                &stage.join("bin").join("widget"),
                &format!("#!/bin/sh\necho '{says}'\n"),
            );
            let archive = dir.join(format!("{tag}.tar.gz"));
            let ok = std::process::Command::new("tar")
                .args([
                    "-czf".as_ref(),
                    archive.as_os_str(),
                    "-C".as_ref(),
                    stage.as_os_str(),
                    ".".as_ref(),
                ])
                .status()
                .expect("spawn tar (the install path itself needs it)");
            assert!(ok.success(), "tar failed building the fake dist");
            let out = std::process::Command::new("sha256sum")
                .arg(&archive)
                .output()
                .expect("spawn sha256sum (the install path itself needs it)");
            let sha = String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string();
            (archive, sha)
        };
        let index_for = |archive: &Path, sha: &str| {
            SdkIndex::parse(&format!(
                "[tool.widget]\nversion = \"1.0\"\n\
                 dist.{host} = {{ url = \"file://{url}\", sha256 = \"{sha}\" }}\n\
                 smoke = [{{ run = \"bin/widget --version\", expect = \"widget 1.0\" }}]\n",
                host = host_key(),
                url = archive.display(),
            ))
            .unwrap()
        };

        // POSITIVE CONTROL FIRST. Without it, a red below could just as well
        // mean the fake dist never installed at all, and the test would "prove"
        // C1 while measuring a broken tarball.
        let (archive, sha) = pack("widget 1.0", "good");
        let good_prefix = dir.join("good-prefix");
        install_tools(
            &index_for(&archive, &sha),
            &["widget"],
            Some(&good_prefix),
            false,
            false,
            Jobs::resolve(Some(2), None, None).unwrap(),
        )
        .expect("a dist that runs must install cleanly");
        assert!(good_prefix.join("bin/widget").is_file());

        // The case: same shape, and the binary does not do what it claims.
        let (archive, sha) = pack("widget: error while loading shared libraries", "bad");
        let bad_prefix = dir.join("bad-prefix");
        let err = install_tools(
            &index_for(&archive, &sha),
            &["widget"],
            Some(&bad_prefix),
            false,
            false,
            Jobs::resolve(Some(2), None, None).unwrap(),
        )
        .expect_err("a dist that cannot run must NOT install successfully");
        assert!(
            format!("{err:#}").contains("failed their smoke check"),
            "{err:#}"
        );
        // The files stay where they are — deleting them would destroy the one
        // copy anyone can diagnose.
        assert!(bad_prefix.join("bin/widget").is_file());
    }

    /// Absent `smoke` is NO OPINION, and the report says so out loud.
    ///
    /// This is the hole `check-smoke-or-reason` ratchets shut: without the
    /// line, a run that installed only unprobed packages prints nothing about
    /// running them and reads exactly like a run that measured them all.
    #[cfg(unix)]
    #[test]
    fn a_package_with_no_probe_is_named_rather_than_counted_as_passing() {
        let index = SdkIndex::parse("[tool.silent]\nversion = \"1.0\"\n").unwrap();
        let silent = index.tool["silent"].clone();
        let mut smoke = SmokeFailures::default();
        smoke.observe("silent", Path::new("/nonexistent"), &silent);

        assert!(smoke.passed.is_empty(), "silence is not a pass");
        assert!(smoke.rows.is_empty(), "silence is not a failure either");
        let text = smoke.render(&index);
        assert!(text.contains("declare no `smoke` probe"), "{text}");
        assert!(text.contains("silent"), "{text}");
        // …and it does not fail the install: no opinion means no verdict.
        let report = session::SessionReport {
            smoke,
            ..Default::default()
        };
        assert!(report.conclude(&index).is_ok());
    }
}

#[cfg(test)]
mod probe_kind_tests {
    use super::*;
    use crate::orchestration::sdk_index::CheckProbe;

    fn probe(c: CheckProbe, base: Option<&std::path::Path>) -> ProbeResult {
        run_probe_in(Some(&c), base)
    }

    /// RFC-0097 D12 — `python_import` asks the INTERPRETER, not the filesystem.
    ///
    /// The distinction it exists for: `scripts/cyclonedds/msg_to_cyclone_idl.py`
    /// refuses a `rosidl_adapter` whose scripts EXIST but cannot import, because
    /// "the directory existing is a PROXY; being importable is the property".
    /// A `path` probe cannot express that, and `runs` cannot express `python3
    /// -c "import x"` at all — it splits on whitespace and spawns directly, so
    /// `-c` would receive `'import`.
    #[test]
    fn python_import_answers_the_interpreter_not_the_filesystem() {
        if !command_exists("python3") {
            // The probe abstains where it cannot ask, and so does this test.
            return;
        }
        assert_eq!(
            probe(
                CheckProbe {
                    python_import: Some("sys".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Present,
            "a stdlib module must read Present, or the probe is always-missing"
        );
        assert_eq!(
            probe(
                CheckProbe {
                    python_import: Some("nros_definitely_not_installed".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Missing
        );
    }

    /// RFC-0097 D12 — `env` is present only when the variable names an existing
    /// DIRECTORY. Set-but-nowhere is a misconfiguration, and calling it present
    /// is how the build failure lands with no clue attached.
    #[test]
    fn env_probe_needs_the_variable_to_name_a_real_directory() {
        // A test-only name, so no concurrent test can be reading it (the idiom
        // `doctor.rs`'s gate tests use — this crate has no env lock).
        const VAR: &str = "NROS_TEST_PROBE_ENV_DIR";
        let c = || CheckProbe {
            env: Some(VAR.into()),
            ..Default::default()
        };
        let saved = std::env::var_os(VAR);
        // SAFETY: a uniquely-named variable this process alone reads; restored
        // before returning.
        unsafe { std::env::remove_var(VAR) };
        assert_eq!(probe(c(), None), ProbeResult::Missing, "unset");

        let dir = crate::test_support::scratch_dir("probe_env_dir");
        unsafe { std::env::set_var(VAR, &dir) };
        assert_eq!(probe(c(), None), ProbeResult::Present, "names a directory");

        unsafe { std::env::set_var(VAR, dir.join("no-such-child")) };
        assert_eq!(
            probe(c(), None),
            ProbeResult::Missing,
            "set to a path that is not there is a misconfiguration, not presence"
        );

        match saved {
            Some(v) => unsafe { std::env::set_var(VAR, v) },
            None => unsafe { std::env::remove_var(VAR) },
        }
    }

    /// `runs` distinguishes three states, and the third is the point: a tool
    /// that cannot be executed here (foreign platform, no emulator) is NOT
    /// absent, and must not vote (issue 0487's rule).
    #[test]
    fn runs_separates_broken_from_unrunnable() {
        assert_eq!(
            probe(
                CheckProbe {
                    runs: Some("true".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Present,
        );
        // Present on PATH, exits non-zero: a broken dist, a loader failure —
        // the libslirp shape. That IS absent for our purposes.
        assert_eq!(
            probe(
                CheckProbe {
                    runs: Some("false".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Missing,
        );
        // Not on PATH at all: unanswerable, not broken.
        assert_eq!(
            probe(
                CheckProbe {
                    runs: Some("nros-no-such-binary --x".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Unknown,
        );
    }

    /// `path` answers only with a base. Without one it abstains rather than
    /// testing against a guessed root — the same discipline `sharedlib` uses
    /// off Linux.
    #[test]
    fn path_needs_a_base_and_abstains_without_one() {
        let d = std::env::temp_dir().join(format!("nros-w2-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&d).expect("mkdir");
        std::fs::write(d.join("present.h"), "").expect("write");

        assert_eq!(
            probe(
                CheckProbe {
                    path: Some("present.h".into()),
                    ..Default::default()
                },
                Some(&d)
            ),
            ProbeResult::Present,
        );
        // The uninitialised-submodule case: the directory exists, the file does
        // not. That is exactly what "the path exists" could never catch.
        assert_eq!(
            probe(
                CheckProbe {
                    path: Some("absent.h".into()),
                    ..Default::default()
                },
                Some(&d)
            ),
            ProbeResult::Missing,
        );
        assert_eq!(
            probe(
                CheckProbe {
                    path: Some("present.h".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Unknown,
            "no base ⇒ abstain, never guess a root",
        );
        std::fs::remove_dir_all(&d).ok();
    }

    /// Probes stay OR-ed across the new kinds too: one answering PRESENT wins,
    /// which is issue 0487's libgcrypt rule applied to a stronger probe.
    #[test]
    fn the_new_kinds_compose_with_the_old_or() {
        assert_eq!(
            probe(
                CheckProbe {
                    cmd: Some("nros-no-such-binary".into()),
                    runs: Some("true".into()),
                    ..Default::default()
                },
                None
            ),
            ProbeResult::Present,
            "a failing cmd must not veto a passing runs",
        );
    }
}

/// phase-517 W4 — the `(index board key, rmw)` pairs a workspace's images
/// need, through W3's one join, plus one line per image that cannot be planned.
///
/// Issue 3154 — over the packages `nros build` discovers (`packages`, the
/// discovery `run_workspace_install` already runs for its `<depend>` check),
/// each image read through [`deploy_targets`], i.e. through `nros build`'s own
/// fold of `[image_defaults]`. Before, an image whose board was
/// `[image_defaults]`'s (the shape of an owned entry's images, several images
/// sharing one board) planned nothing, so neither its board's nor the census
/// host's sources were fetched.
///
/// #6094 -- a board with no index row that states `[board.provisioning]
/// tools` is added to `index` ([`adopt_declared_board`]), as `nros setup
/// <board>` adds it: a workspace's own board package is usually one.
fn workspace_boards(
    index: &mut SdkIndex,
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let mut boards: Vec<(String, Option<String>)> = Vec::new();
    let mut problems = Vec::new();
    for pkg in packages {
        let sys_path = pkg.dir.join("system.toml");
        if !sys_path.is_file() {
            continue;
        }
        let targets = match nros_system_include::read_to_string(&sys_path)
            .map_err(|e| e.to_string())
            .and_then(|sys| deploy_targets(&sys, catalog))
        {
            Ok(t) => t,
            Err(why) => {
                problems.push(format!("{}: {why}", sys_path.display()));
                continue;
            }
        };
        for t in targets {
            let word = t.board.clone().unwrap_or_else(|| t.deploy.clone());
            if word.contains("esp32") {
                // Dormant (issue 1525): not provisioned, and not a reason to
                // refuse the rest of the workspace.
                eprintln!(
                    "nros setup: skipping {}'s ESP32 image (`{word}`): not provisioned",
                    sys_path.display()
                );
                continue;
            }
            let key = if index.board.contains_key(&word) {
                Ok(word.clone())
            } else if let Some(cat) = catalog {
                match adopt_declared_board(index, cat, &word) {
                    Ok(Some(k)) => Ok(k),
                    Ok(None) => cat
                        .setup_board(&word, &|k| index.board.contains_key(k))
                        .map(|b| b.key().to_string()),
                    Err(e) => Err(format!("{e:#}")),
                }
            } else {
                Err(format!(
                    "`{word}` is not an index board key and no board catalog was found"
                ))
            };
            match key {
                Ok(k) => {
                    let pair = (k, t.rmw.clone());
                    if !boards.contains(&pair) {
                        boards.push(pair);
                    }
                }
                Err(why) => problems.push(format!("{}: {why}", sys_path.display())),
            }
        }
    }
    boards.sort();
    (boards, problems)
}

/// The zenoh router a zenoh image talks to — ROS's `rmw_zenohd` (RFC-0075) —
/// resolved in the order the scripts' `nros_zenohd_bin` uses:
/// `NROS_RMW_ZENOHD`, then each `AMENT_PREFIX_PATH` prefix, then
/// `/opt/ros/$ROS_DISTRO`. PATH and a `/opt/ros/*` glob are not searched.
pub(crate) fn resolve_rmw_zenohd() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("NROS_RMW_ZENOHD").map(std::path::PathBuf::from)
        && p.is_file()
    {
        return Some(p);
    }
    let rel = std::path::Path::new("lib/rmw_zenoh_cpp/rmw_zenohd");
    if let Some(paths) = std::env::var_os("AMENT_PREFIX_PATH") {
        for prefix in std::env::split_paths(&paths) {
            let p = prefix.join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let distro = std::env::var("ROS_DISTRO").ok()?;
    let p = std::path::Path::new("/opt/ros").join(distro).join(rel);
    p.is_file().then_some(p)
}

/// phase-517 W4 — `nros setup` inside a workspace (or `--workspace <dir>`):
/// report, then install every image's boards in one plan, then the OS-package
/// closure (installed with `--sudo`, otherwise printed). `--check` stops after
/// the report — the pre-W4 behaviour.
fn run_workspace_install(
    index: &SdkIndex,
    index_path: &Path,
    ws: &std::path::Path,
    args: &Args,
) -> Result<()> {
    // Owned: a workspace board that declares its own tools adds an index row
    // (`workspace_boards`), which every later step reads.
    let mut index = index.clone();
    let index = &mut index;
    let root = index_path.parent().map(std::path::Path::to_path_buf);
    // The nano-ros root by `nros build`'s own ladder: the index may be a fetched
    // copy whose directory holds no SDK.
    let nano_ros_root = crate::orchestration::nano_ros_root::resolve(None, ws);
    // #6094 -- the catalog `nros build` resolves this workspace's boards
    // against, its own board packages included, read once for every step.
    let catalog = match nano_ros_root.as_deref().or(root.as_deref()) {
        Some(r) => setup_catalog(r, Some(ws))?,
        None => None,
    };
    let mut keys = run_workspace_scan(index, ws, root.as_deref(), catalog.as_ref())?;
    // phase-517 W4 — every `<depend>` resolves through the ladder `nros build`
    // refuses on, so a name `nros setup` cannot provision stops HERE, before
    // anything is fetched, and not at the first build. One ladder: a second
    // spelling of it is what issue 1509 rules out.
    let found = crate::builder::discover::discover(ws, &[]).map_err(|e| eyre::eyre!("{e}"))?;
    crate::cmd::build::check_declared_depends(ws, &[], &found.packages, nano_ros_root.as_deref())
        .map_err(|e| eyre::eyre!("nros setup: {e}"))?;
    if args.check {
        return Ok(());
    }
    let (boards, problems) = workspace_boards(index, &found.packages, catalog.as_ref());
    if !problems.is_empty() {
        bail!(
            "nros setup: {} image(s) in {} cannot be provisioned:\n  {}",
            problems.len(),
            ws.display(),
            problems.join("\n  ")
        );
    }
    keys.extend(rust_image_prereqs(
        index,
        catalog.as_ref(),
        &boards,
        &found.packages,
    ));
    println!();
    if boards.is_empty() {
        println!(
            "nros setup: no image in {} names a board — nothing to provision.",
            ws.display()
        );
    } else {
        let ws_arg = ws.display().to_string();
        // Issue 3109 -- plus what a host census build links, which no image
        // may name. The router check below stays on the images' own RMWs.
        let mut plan = boards.clone();
        plan.extend(census_host_plan(index, &boards));
        provision_boards(
            index,
            index_path,
            &plan,
            args,
            &sudo_rerun_line(&["--workspace", &ws_arg]),
            Some(ws),
        )?;
    }
    if boards
        .iter()
        .any(|(_, r)| r.as_deref().unwrap_or("zenoh") == "zenoh")
    {
        match resolve_rmw_zenohd() {
            Some(p) => println!("nros setup: zenoh router: rmw_zenohd at {}", p.display()),
            None => {
                let distro = std::env::var("ROS_DISTRO").unwrap_or_else(|_| "humble".into());
                println!(
                    "nros setup: a zenoh image needs ROS's router, `rmw_zenohd`, and none was found \
                     (NROS_RMW_ZENOHD, AMENT_PREFIX_PATH, /opt/ros/{distro}).\n  \
                     Install it from the ROS apt source: \
                     sudo apt-get install ros-{distro}-rmw-zenoh-cpp ros-{distro}-zenoh-cpp-vendor\n  \
                     (a cyclonedds image needs no router)"
                );
            }
        }
    }
    let ws_arg = ws.display().to_string();
    let rerun = ["--workspace", ws_arg.as_str()];
    run_system(
        index,
        false,
        args.sudo,
        root.as_deref(),
        &[],
        Some(&SystemScope {
            keys,
            rerun: &rerun,
        }),
    )
}

// Issue 3109.
/// What a host census build needs that a workspace's own images may not name.
///
/// `nros build` takes the census of every CROSS image (a board whose platform
/// is not `posix`) by building its program for the host
/// (`entity_census::CENSUS_HOST_BOARD`). That build links
/// `entity_census::CENSUS_HOST_RMW` unless the leaf picks a backend, even
/// though the census run swaps in the recording backend and never transports
/// anything. A workspace whose images are all, say, cyclonedds therefore never
/// planned zenoh-pico, and an installed SDK -- which fetches sources only on
/// request -- refused the census with "zenoh-pico source not provisioned".
/// So a workspace with a cross image also plans the census host's pair. It
/// over-provisions a workspace whose every leaf picks its own backend; that is
/// one small source fetch, against a build that cannot start.
fn census_host_plan(
    index: &SdkIndex,
    boards: &[(String, Option<String>)],
) -> Option<(String, Option<String>)> {
    use crate::cmd::entity_census::{CENSUS_HOST_BOARD, CENSUS_HOST_RMW};
    let takes_census = boards.iter().any(|(key, _)| {
        index
            .board
            .get(key)
            .and_then(|b| b.platform.as_deref())
            .is_some_and(|p| p != "posix")
    });
    let pair = (
        CENSUS_HOST_BOARD.to_string(),
        Some(CENSUS_HOST_RMW.to_string()),
    );
    let planned = boards
        .iter()
        .any(|(k, r)| k == CENSUS_HOST_BOARD && r.as_deref().unwrap_or("zenoh") == CENSUS_HOST_RMW);
    (takes_census && !planned).then_some(pair)
}

/// Issue 2151 — the host prerequisites a Rust image needs on the workspace's
/// boards beyond a C one (`[board.zephyr] rust_prereqs`: zephyr-lang-rust's
/// bindgen needs `clang` and `libclang-dev`). Asked only when the workspace
/// holds a Rust package, so a C-only Zephyr workspace is asked for nothing new.
fn rust_image_prereqs(
    index: &SdkIndex,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
    boards: &[(String, Option<String>)],
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    if !packages
        .iter()
        .any(|p| !crate::routing::route(p).cmake_subdir)
    {
        return out;
    }
    let Some(catalog) = catalog else {
        return out;
    };
    let is_key = |k: &str| index.board.contains_key(k);
    for d in catalog.descriptors() {
        let Some(key) = d.setup_key(&is_key) else {
            continue;
        };
        if boards.iter().any(|(b, _)| *b == key)
            && let Some(z) = &d.zephyr
        {
            out.extend(z.rust_prereqs.iter().cloned());
        }
    }
    out
}

/// One deploy target a workspace declares.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct DeployTarget {
    deploy: String,
    board: Option<String>,
    rmw: Option<String>,
}

/// The deploy targets a `system.toml` declares: one per `[image.<id>]` that
/// names a board, directly or through `[image_defaults]`.
///
/// phase-445 W3b (RFC-0098 D3/D5) — this read `<nano_ros deploy=".."
/// board=".." rmw=".."/>` off each package.xml until that tuple was retired. A
/// package (a single-package leaf) or a bringup now names its board per image
/// in `system.toml`; the DEPLOY token is derived from the board through the
/// board catalog (`leaf_system::deploy_token`, the same derivation the C/C++
/// `find_package(nano_ros)` uses), and a board that IS its deploy family
/// (`linux`, `zephyr`) reports no separate board, as the tuple's
/// `deploy="native"` did.
///
/// Issue 3154 — the images are `nros build`'s (`build::image_set`, folded by
/// `plan::all_images`): board and RMW each `[image.<id>]` over
/// `[image_defaults]`, RMW then `[system] rmw`, then the default. This read
/// `[image.<id>] board` and `rmw` alone, so an image naming only its `entry`
/// under a shared `[image_defaults] board` planned nothing. A file the schema
/// refuses is an `Err`, as `nros build` refuses it.
fn deploy_targets(
    system_toml: &str,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
) -> std::result::Result<Vec<DeployTarget>, String> {
    let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
        toml::from_str(system_toml).map_err(|e| e.to_string())?;
    let set = crate::cmd::build::image_set(&sys);
    let mut out = Vec::new();
    for (_, _, _, img) in
        crate::builder::plan::all_images(&[(String::new(), std::path::PathBuf::new(), set)])
    {
        let Some(board) = img.board else {
            continue;
        };
        let deploy = crate::cmd::leaf_system::deploy_token(catalog, &board);
        out.push(DeployTarget {
            board: (board != deploy).then(|| board.clone()),
            deploy,
            rmw: img.rmw,
        });
    }
    Ok(out)
}

/// `nros setup --workspace <path>` — provision from what the workspace declares.
///
/// The problem this solves: every other form of `nros setup` requires the user
/// to already know the answer (a board, a `--tool`, a scope). Nothing read
/// their tree. Yet the tree states it in three places, and 90+ package.xml
/// files in this repo already carry the deploy export.
/// Every `package.xml` of the workspace `ws` ([`nros_pkg_index::package_dirs`])
/// — the set `nros setup --workspace` plans from.
fn workspace_package_xmls(ws: &std::path::Path) -> Vec<std::path::PathBuf> {
    nros_pkg_index::package_dirs(ws)
        .dirs
        .into_iter()
        .map(|d| d.join("package.xml"))
        .collect()
}

/// Print what a workspace declares, and return the `[prereq.*]` keys it names:
/// its builders' host tools and its `<depend>`s that are system keys (role
/// `package` or `buildtool`). Those keys are the workspace's own OS closure.
fn run_workspace_scan(
    index: &SdkIndex,
    ws: &std::path::Path,
    repo_root: Option<&std::path::Path>,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
) -> Result<std::collections::BTreeSet<String>> {
    use crate::orchestration::{prereq_resolve as pr, sdk_index::PrereqRole};

    let files = workspace_package_xmls(ws);

    if files.is_empty() {
        bail!(
            "nros setup --workspace {}: no package.xml found.\n  \
             This mode provisions from what a workspace DECLARES; an empty scan \
             would report success for provisioning nothing.",
            ws.display()
        );
    }

    use std::collections::BTreeMap;

    let prereqs = index.prereqs();
    let mut builders: BTreeMap<String, usize> = BTreeMap::new();
    let mut targets: BTreeMap<DeployTarget, usize> = BTreeMap::new();
    let mut deps: BTreeMap<String, usize> = BTreeMap::new();
    // The deploy token is derived from the board through the catalog; without
    // one (no checkout found) the board passes through verbatim.

    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for d in pr::depend_names(&text) {
            *deps.entry(d).or_default() += 1;
        }
        if let Some(bt) = pr::build_type(&text) {
            *builders.entry(bt).or_default() += 1;
        }
        // phase-445 W3b — the deployment is the `system.toml` beside the
        // package.xml (a single-package leaf, or a bringup), not the retired
        // `<nano_ros deploy=…/>` tuple.
        if let Some(sys) = f
            .parent()
            .map(|d| d.join("system.toml"))
            .and_then(|p| nros_system_include::read_to_string(p).ok())
        {
            // A refused file is reported by the install below, which stops on it.
            for t in deploy_targets(&sys, catalog).unwrap_or_default() {
                *targets.entry(t).or_default() += 1;
            }
        }
    }

    println!(
        "nros setup --workspace {}: {} package(s)\n",
        ws.display(),
        files.len()
    );

    println!("BUILDERS (from <build_type>) — each implies a toolchain that must exist:");
    // phase-435 W2 — the build_type AXIS. `buildtool_for_build_type` answers
    // "which `<buildtool_depend>` is a tautology here" (`SelfBuildtool`); this
    // answers the different question "and what does that builder shell out to
    // that the host must therefore have". They disagree exactly where phase-431
    // matters: `nros_cargo`'s buildtool is `nros`, which a user can now hold
    // prebuilt while having no cargo at all.
    let mut host_tools: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (bt, n) in &builders {
        let tool = pr::buildtool_for_build_type(bt).unwrap_or("(no buildtool implied)");
        let needs = index
            .build_type
            .get(bt)
            .map(|e| e.packages.clone())
            .unwrap_or_default();
        if needs.is_empty() {
            println!("  {bt:<16} x{n:<4} buildtool: {tool}");
        } else {
            println!(
                "  {bt:<16} x{n:<4} buildtool: {tool}   host tools: {}",
                needs.join(", ")
            );
            for k in needs {
                host_tools.entry(k).or_default().push(bt.clone());
            }
        }
    }

    if !host_tools.is_empty() {
        println!("\nHOST TOOLS the builders need (from <build_type>, not from a <depend>):");
        for (key, bts) in &host_tools {
            let probe = prereqs.get(key).and_then(|d| d.check.as_ref());
            let state = match run_probe(probe) {
                ProbeResult::Present => "present",
                ProbeResult::Missing => "MISSING",
                ProbeResult::Unknown => "unprobed",
            };
            println!("  {key:<28} {state:<9} ({})", bts.join(", "));
        }
    }

    // The scope vocabulary comes from `scripts/build/scope.sh`, the same table
    // the `just setup` dispatcher consults. Read, never restated: a deploy name
    // is NOT always a scope — `deploy="threadx"` splits into `threadx_linux`
    // and `threadx_riscv64` by board, and printing `just setup threadx` would
    // hand the user a command that does not resolve. A remedy that fails is
    // worse than no remedy, because it costs a round trip to disbelieve.
    let scopes: Vec<String> = repo_root
        .map(|r| r.join("scripts/build/scope.sh"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| {
            let i = t.find("_NROS_SCOPE_PLATFORMS=\"")? + "_NROS_SCOPE_PLATFORMS=\"".len();
            let rest = t.get(i..)?;
            let end = rest.find('"')?;
            Some(
                rest[..end]
                    .split_whitespace()
                    .map(str::to_string)
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default();

    println!("\nDEPLOY TARGETS (from system.toml [image.*] board) — the scope to provision:");
    if targets.is_empty() {
        println!("  (none declared — nothing here says where it deploys)");
    }
    for (t, n) in &targets {
        let board = t.board.as_deref().unwrap_or("-");
        let rmw = t.rmw.as_deref().unwrap_or("-");
        println!(
            "  deploy={:<10} board={:<26} rmw={:<10} x{}",
            t.deploy, board, rmw, n
        );
        // The USER spelling first, and only when it actually resolves. The
        // `board=` vocabulary in these exports is NOT the `[board.*]` key
        // vocabulary: of the five boards declared across this repo's examples,
        // only `threadx-linux` is an index key. Printing `nros setup <board>`
        // for the other four would hand an out-of-tree user — the one person
        // this mode exists for, and the one with no justfile — a command that
        // fails.
        // phase-517 W3 — resolved through the same join `nros setup <board>`
        // uses, so the command printed is the one that works.
        match (t.board.as_deref(), catalog.as_ref()) {
            (Some(b), _) if index.board.contains_key(b) => {
                println!("      provision with:  nros setup {b}");
            }
            (Some(b), Some(cat)) => match cat.setup_board(b, &|k| index.board.contains_key(k)) {
                Ok(sb) => println!("      provision with:  nros setup {}", sb.key()),
                Err(why) => println!("      board `{b}`: {why}"),
            },
            (Some(b), None) => {
                println!(
                    "      board `{b}` is not an index board key (no board catalog here to resolve it)"
                );
            }
            (None, _) => {}
        }
        // One arm, because both cases end in the same remedy: either no scope
        // list could be read at all, or the deploy name IS a scope. Split, the
        // two branches were byte-identical — `clippy::if_same_then_else` — and
        // the second also spelled a membership test as `iter().any(|s| *s ==
        // x)`, which is `clippy::manual_contains`. Both are `-D warnings` here,
        // so this was a hard error in `check test-targets`.
        //
        // Behaviour is unchanged. If the two cases were ever meant to say
        // DIFFERENT things — "no scopes readable" is not the same situation as
        // "your deploy is a scope" — that is a message to write, not a branch
        // to keep empty-handed, and it belongs with whoever knows which text
        // each deserves.
        // phase-500 W2 — the host deploy token and its `just setup` scope are
        // both `linux`, so the deploy name IS the scope again.
        let scope = t.deploy.clone();
        if scopes.is_empty() || scopes.contains(&scope) {
            println!("      contributors: ./scripts/bootstrap.sh  (or: just setup {scope})");
        } else {
            let candidates: Vec<&String> = scopes
                .iter()
                .filter(|s| s.starts_with(&format!("{}_", t.deploy)))
                .collect();
            if candidates.is_empty() {
                println!(
                    "      NO SCOPE matches `{}` — provision it by hand, or add the scope",
                    t.deploy
                );
            } else {
                let list: Vec<&str> = candidates.iter().map(|s| s.as_str()).collect();
                println!(
                    "      `{}` is not a scope; it splits by board. contributors: \
                     ./scripts/bootstrap.sh  (or: just setup <{}>)",
                    t.deploy,
                    list.join(" | ")
                );
            }
        }
    }

    // phase-447 D3 — the pinned rosdep snapshot, for names no `[prereq.*]` key
    // claims. Loaded unconditionally here (unlike `nros build`, which consults
    // it only when the ladder leaves work) because THIS verb's whole job is to
    // report what a workspace needs: a name it cannot classify is the answer
    // the user came for, not an error path.
    let snapshot = repo_root
        .map(crate::orchestration::rosdep_snapshot::default_path)
        .filter(|p| p.is_file())
        .map(|p| crate::orchestration::rosdep_snapshot::RosdepSnapshot::load(&p))
        .transpose()?;

    // Content dependencies, split by whether this tool can act on them.
    let mut package_role: Vec<(&String, &usize)> = Vec::new();
    let mut buildtool_role: Vec<(&String, &usize)> = Vec::new();
    let mut wrong_role: Vec<(&String, &str)> = Vec::new();
    let mut from_snapshot: Vec<(&String, &usize)> = Vec::new();
    let mut not_prereq = 0usize;
    for (name, n) in &deps {
        if !prereqs.contains_key(name)
            && let Some(snap) = &snapshot
            && snap.key.contains_key(name)
        {
            from_snapshot.push((name, n));
            continue;
        }
        match prereqs.get(name) {
            Some(dep) => match dep.role {
                PrereqRole::Package | PrereqRole::Unclassified => package_role.push((name, n)),
                // A buildtool named by a `<depend>` is not WRONG the way an
                // emulator is — rosdep wants `<buildtool_depend>cmake</>` and
                // ROS packages carry it. It is simply not a content dependency,
                // so it is reported on its own line rather than as an error
                // (RFC-0062 amendment 4, W1).
                PrereqRole::Buildtool => buildtool_role.push((name, n)),
                PrereqRole::Workspace => wrong_role.push((name, "workspace")),
                PrereqRole::Infra => wrong_role.push((name, "infra")),
                PrereqRole::Vendor => wrong_role.push((name, "vendor")),
            },
            None => not_prereq += 1,
        }
    }

    println!("\nSYSTEM PREREQUISITES this workspace names (role = package):");
    if package_role.is_empty() {
        println!("  (none — its dependencies are packages and messages, not system keys)");
    }
    for (name, n) in &package_role {
        let probe = prereqs.get(*name).and_then(|d| d.check.as_ref());
        let state = match run_probe(probe) {
            ProbeResult::Present => "present",
            ProbeResult::Missing => "MISSING",
            ProbeResult::Unknown => "unprobed",
        };
        println!("  {name:<28} x{n:<4} {state}");
    }

    if !buildtool_role.is_empty() {
        println!("\nBUILD TOOLS this workspace names (role = buildtool):");
        println!("These come from HOW it is built, not from what its content needs —");
        // See RFC-0062 amendment 4.
        println!("`<build_type>` already implies them.");
        for (name, n) in &buildtool_role {
            let probe = prereqs.get(*name).and_then(|d| d.check.as_ref());
            let state = match run_probe(probe) {
                ProbeResult::Present => "present",
                ProbeResult::Missing => "MISSING",
                ProbeResult::Unknown => "unprobed",
            };
            println!("  {name:<28} x{n:<4} {state}");
        }
    }

    // phase-447 D3 — its OWN section, never folded into the one above.
    //
    // That separation IS the acceptance criterion: a key resolved from the
    // vendored database must be visibly distinguishable from one this tree
    // declares. The rows above carry a `check` and print present/MISSING; these
    // carry none and can only print what a manager would install, so putting
    // them in one table would make "unprobed" read as "probe returned unknown".
    if !from_snapshot.is_empty() {
        let snap = snapshot.as_ref().expect("populated only when loaded");
        println!(
            "\nFROM THE PINNED ROSDEP SNAPSHOT (rosdistro {}):",
            snap.short_ref()
        );
        println!(
            "{} — nothing here has asked whether these are installed.",
            crate::orchestration::rosdep_snapshot::RosdepSnapshot::PROVENANCE_NOTE
        );
        println!("Declare a `[prereq.*]` key with a `check` to make presence diagnosable.");
        for (name, n) in &from_snapshot {
            let entry = &snap.key[*name];
            let mapped: Vec<String> = ["apt", "dnf", "pacman", "brew"]
                .into_iter()
                .filter(|m| !entry.packages_for(m).is_empty())
                .map(|m| format!("{m}: {}", entry.packages_for(m).join(" ")))
                .collect();
            println!("  {name:<28} x{n:<4} {}", mapped.join("   "));
        }
    }

    if !wrong_role.is_empty() {
        println!("\nDECLARED BUT NOT A CONTENT DEPENDENCY — these come from the deploy");
        // RFC-0062 amendment 3 leaves the refusal open.
        println!("target, not from a <depend>. Not an error today, but the declaration");
        println!("is a category error:");
        for (name, role) in &wrong_role {
            println!("  {name:<28} role = {role}");
        }
    }

    println!(
        "\n{not_prereq} declared name(s) are workspace packages, generated messages or \
         ROS packages — not system prerequisites."
    );
    let mut keys: std::collections::BTreeSet<String> = host_tools.into_keys().collect();
    keys.extend(
        package_role
            .iter()
            .chain(&buildtool_role)
            .map(|(name, _)| (*name).clone()),
    );
    Ok(keys)
}

#[cfg(test)]
mod workspace_scan_tests {
    use super::*;

    fn shipped_catalog() -> crate::orchestration::board_descriptor::BoardCatalog {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        crate::orchestration::board_descriptor::BoardCatalog::load(root)
            .expect("the shipped board catalog loads")
    }

    /// phase-517 W4 — a workspace's images plan as INDEX board keys with
    /// their RMWs, through W3's join: the C workspace's aliases (`freertos`,
    /// `nuttx`, …) arrive as the keys `nros setup` installs, with no image
    /// left unplannable.
    /// Bare `nros setup` installs a workspace only at a colcon-shaped root,
    /// never from any directory that merely has package.xml files far below.
    #[test]
    fn bare_setup_routes_to_a_workspace_only_at_its_root() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        assert!(is_workspace_root(&root.join("examples/workspaces/c")));
        assert!(!is_workspace_root(Path::new(env!("CARGO_MANIFEST_DIR"))));
        assert!(!is_workspace_root(&root.join("examples")));
    }

    /// Issue 3109 -- a cyclonedds-only workspace with a cross image still
    /// plans what its host census build links; a host-only one does not.
    #[test]
    fn a_cross_image_plans_the_census_host() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let index = SdkIndex::load(&root.join("nros-sdk-index.toml")).expect("index");
        let cyclone = |b: &str| (b.to_string(), Some("cyclonedds".to_string()));
        let census = Some(("linux".to_string(), Some("zenoh".to_string())));
        assert_eq!(
            census_host_plan(&index, &[cyclone("freertos-posix")]),
            census,
            "the ASI shape: a FreeRTOS image on cyclonedds"
        );
        let planned = resolve_packages_with_rmw(&index, "linux", Some("zenoh")).expect("linux");
        assert!(planned.contains(&"zenoh-pico"), "{planned:?}");
        assert_eq!(
            census_host_plan(&index, &[cyclone("linux")]),
            None,
            "a host image is the producer; nothing takes a census on the host"
        );
        assert_eq!(
            census_host_plan(
                &index,
                &[cyclone("freertos-posix"), ("linux".to_string(), None)]
            ),
            None,
            "already planned: the host image is on the default RMW"
        );
    }

    #[test]
    fn a_workspace_plans_every_image_as_an_index_board_key() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let mut index = SdkIndex::load(&root.join("nros-sdk-index.toml")).expect("index");
        let found = crate::builder::discover::discover(&root.join("examples/workspaces/c"), &[])
            .expect("discover");
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(root).expect("catalog");
        let (boards, problems) = workspace_boards(&mut index, &found.packages, Some(&catalog));
        assert!(problems.is_empty(), "unplannable images: {problems:?}");
        assert!(!boards.is_empty(), "the C workspace declares images");
        for (key, _) in &boards {
            assert!(
                index.board.contains_key(key),
                "`{key}` is not an index board key"
            );
        }
        assert!(
            boards.iter().any(|(k, _)| k == "linux"),
            "the host image plans as `linux`: {boards:?}"
        );
    }

    /// phase-517 W4 — a workspace's OS closure is the keys IT names (its
    /// builders' host tools), not the index's whole `[prereq.*]` set, which
    /// also carries every other board's cross toolchain.
    #[test]
    fn a_workspace_asks_only_for_the_os_keys_it_names() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let index = SdkIndex::load(&root.join("nros-sdk-index.toml")).expect("index");
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(root).expect("catalog");
        let keys = run_workspace_scan(
            &index,
            &root.join("examples/workspaces/c"),
            Some(root),
            Some(&catalog),
        )
        .expect("scan");
        assert!(
            keys.contains("cmake"),
            "an ament_cmake workspace names cmake: {keys:?}"
        );
        let all = index.prereqs();
        assert!(
            keys.iter().all(|k| all.contains_key(k)),
            "every key is a [prereq.*] key: {keys:?}"
        );
        assert!(
            keys.len() < all.len(),
            "the closure is narrowed: {} of {}",
            keys.len(),
            all.len()
        );
    }

    /// A leaf's `[image] board` is its deploy target; the DEPLOY token is
    /// derived from the board (`rv-virt-threadx` → `threadx`), never authored.
    #[test]
    fn an_image_board_yields_its_derived_deploy_and_rmw() {
        let sys = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                   [image.rv-virt-threadx]\nboard = \"rv-virt-threadx\"\n";
        let catalog = shipped_catalog();
        let got = deploy_targets(sys, Some(&catalog)).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].deploy, "threadx");
        assert_eq!(got[0].board.as_deref(), Some("rv-virt-threadx"));
        assert_eq!(got[0].rmw.as_deref(), Some("zenoh"));
    }

    /// A board that IS its deploy family (`linux`) names no separate board —
    /// the shape the retired `<nano_ros deploy="native"/>` had — and an image's
    /// own `rmw` beats the system default.
    #[test]
    fn a_family_board_reports_no_separate_board() {
        let sys = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                   [image.linux]\nboard = \"linux\"\nrmw = \"cyclonedds\"\n";
        let catalog = shipped_catalog();
        let got = deploy_targets(sys, Some(&catalog)).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].deploy, "linux");
        assert_eq!(got[0].board, None);
        assert_eq!(got[0].rmw.as_deref(), Some("cyclonedds"));
    }

    /// Without a catalog the board passes through verbatim rather than being
    /// guessed.
    #[test]
    fn no_catalog_passes_the_board_through() {
        let got =
            deploy_targets(&format!("{HEADER}[image.x]\nboard = \"my-board\"\n"), None).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].deploy, "my-board");
        assert_eq!(got[0].board, None);
    }

    /// A system.toml with no image contributes nothing rather than a default,
    /// and one `nros build` would refuse is refused here too.
    #[test]
    fn no_image_yields_no_target() {
        assert!(deploy_targets(HEADER, None).unwrap().is_empty());
        assert!(deploy_targets("not toml [", None).is_err());
        assert!(deploy_targets("[system]\nname = \"x\"\n", None).is_err());
    }

    /// A `[system]` header the schema accepts.
    const HEADER: &str = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n";

    /// Issue 3154 -- an image that names only its owned entry takes its board
    /// and RMW from `[image_defaults]`, as `nros build` folds them.
    #[test]
    fn an_image_defaults_board_and_rmw_are_the_images() {
        let sys = format!(
            "{HEADER}[image_defaults]\nboard = \"freertos-posix\"\nrmw = \"cyclonedds\"\n\n\
             [image.unit_test]\nentry = \"asi_unit_test\"\n\n\
             [image.unit_test_zenoh]\nentry = \"asi_unit_test\"\nrmw = \"zenoh\"\n"
        );
        let catalog = shipped_catalog();
        let got = deploy_targets(&sys, Some(&catalog)).unwrap();
        let pairs: Vec<_> = got
            .iter()
            .map(|t| (t.board.as_deref(), t.rmw.as_deref()))
            .collect();
        assert_eq!(
            pairs,
            [
                (Some("freertos-posix"), Some("cyclonedds")),
                (Some("freertos-posix"), Some("zenoh")),
            ],
            "{got:?}"
        );
    }

    /// Issue 3154 -- the safety island's shape: a test bringup whose only
    /// image builds an owned test entry for a cross board, the board stated
    /// once in `[image_defaults]`, on cyclonedds. `nros build` takes that
    /// image's census on the host, so `nros setup --workspace` must plan the
    /// census host's pair, whose packages carry zenoh-pico. Before, the image
    /// planned nothing at all: no board, so no census host.
    #[test]
    fn an_owned_test_entry_under_image_defaults_plans_the_census_host() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let mut index = SdkIndex::load(&root.join("nros-sdk-index.toml")).expect("index");
        let ws = crate::test_support::scratch_dir("setup-3154-owned-test-entry");
        let pkg_xml = |name: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                 <version>0.0.0</version>\n  <description>t</description>\n  \
                 <maintainer email=\"a@b.c\">m</maintainer>\n  <license>Apache-2.0</license>\n  \
                 <export><build_type>ament_cmake</build_type></export>\n</package>\n"
            )
        };
        let entry = ws.join("src/asi_tests/asi_unit_test");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("package.xml"), pkg_xml("asi_unit_test")).unwrap();
        std::fs::write(
            entry.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.22)\nproject(asi_unit_test C)\n",
        )
        .unwrap();
        let bringup = ws.join("src/unit_test_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(bringup.join("package.xml"), pkg_xml("unit_test_bringup")).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"unit_test\"\nrmw = \"cyclonedds\"\ndomain_id = 0\n\n\
             [image_defaults]\nboard = \"freertos-posix\"\n\n\
             [image.unit_test]\nentry = \"asi_unit_test\"\n",
        )
        .unwrap();

        let found = crate::builder::discover::discover(&ws, &[]).expect("discover");
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(root).expect("catalog");
        let (boards, problems) = workspace_boards(&mut index, &found.packages, Some(&catalog));
        assert!(problems.is_empty(), "unplannable images: {problems:?}");
        assert_eq!(
            boards,
            [("freertos-posix".to_string(), Some("cyclonedds".to_string()))],
            "the test entry's image plans its board"
        );
        let census = census_host_plan(&index, &boards);
        assert_eq!(
            census,
            Some(("linux".to_string(), Some("zenoh".to_string()))),
            "a cross image's census is taken on the host"
        );
        let own = resolve_packages_with_rmw(&index, "freertos-posix", Some("cyclonedds"))
            .expect("freertos-posix");
        assert!(
            !own.contains(&"zenoh-pico"),
            "the board's own plan does not carry zenoh-pico, so only the census host's can: {own:?}"
        );
        let host = resolve_packages_with_rmw(&index, "linux", Some("zenoh")).expect("linux");
        assert!(host.contains(&"zenoh-pico"), "{host:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Issue 1038's `--tool <name> --sudo` must PARSE.
    ///
    /// It did not, for as long as the feature existed: `--sudo` carried
    /// `requires = "system"`, so clap rejected the one spelling that reaches
    /// the `--tool` install path — exit 2 on a usage error, while the flag's
    /// own doc comment promised the form worked. The nightly esp32 lane ran
    /// this exact line and skipped every step after it.
    ///
    /// A parse-level test, because the defect was parse-level: the install code
    /// underneath was correct and unreachable, so no test of THAT could have
    /// failed.
    /// The apt command must survive an EMPTY package index.
    ///
    /// A container ships no `/var/lib/apt/lists`, and `apt-get install` there
    /// reports `Unable to locate package <real-package>` — a name error for a
    /// name that is correct. Retry behind an update, install-first so an
    /// OFFLINE host with a warm index never touches the network.
    #[test]
    fn apt_retries_behind_an_update_and_tries_install_first() {
        let pkgs = vec!["libglib2.0-dev".to_string(), "libpixman-1-dev".to_string()];
        let cmd = native_install_command("apt", &pkgs);

        // install FIRST: the warm/offline path must not begin with an update.
        assert!(
            cmd.starts_with("sudo apt-get install -y "),
            "an offline host with a warm index would now need the network:\n{cmd}"
        );
        assert!(
            cmd.contains("apt-get update"),
            "no retry behind an update:\n{cmd}"
        );
        // the retry must re-run the install, not just refresh the index
        let installs = cmd.matches("apt-get install -y").count();
        assert_eq!(installs, 2, "the retry does not re-install:\n{cmd}");
        for p in &pkgs {
            assert!(cmd.contains(p.as_str()), "{p} missing from:\n{cmd}");
        }
        // valid `sh -c` input: that is how it is RUN, and it is also printed.
        let st = std::process::Command::new("sh")
            .args(["-n", "-c", &cmd])
            .status()
            .expect("spawn sh -n");
        assert!(
            st.success(),
            "composed apt command is not valid shell:\n{cmd}"
        );
    }

    /// The other managers are untouched — brew must never gain a sudo, and
    /// none of them gains a retry they did not ask for.
    #[test]
    fn the_other_managers_are_unchanged() {
        let pkgs = vec!["z".to_string()];
        assert_eq!(
            native_install_command("dnf", &pkgs),
            "sudo dnf install -y z"
        );
        assert_eq!(
            native_install_command("pacman", &pkgs),
            "sudo pacman -S --needed z"
        );
        assert_eq!(native_install_command("brew", &pkgs), "brew install z");
        assert!(!native_install_command("brew", &pkgs).contains("sudo"));
    }

    #[test]
    fn sudo_parses_with_tool_as_well_as_system() {
        use clap::Parser;

        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }

        let tool = Cli::try_parse_from(["nros", "--tool", "esp32-qemu", "--sudo"])
            .expect("`--tool <name> --sudo` must parse (issue 1038)");
        assert!(tool.args.sudo);
        assert_eq!(tool.args.tools, ["esp32-qemu"]);

        let system = Cli::try_parse_from(["nros", "--system", "--sudo"])
            .expect("`--system --sudo` must parse");
        assert!(system.args.sudo && system.args.system);

        // Still mutually exclusive with `--check`: one reports, the other acts.
        assert!(Cli::try_parse_from(["nros", "--system", "--sudo", "--check"]).is_err());

        // `--sudo` alone parses now — it is rejected in `run()` with a message
        // naming both valid forms, which a clap `requires` cannot express.
        assert!(Cli::try_parse_from(["nros", "--sudo"]).is_ok());
    }

    /// phase-447 E1 — `--tool` repeats, like `--source` always has. That
    /// asymmetry was the only reason `ninja` and `make` were two processes (two
    /// index reads, two lock writes, two system asks), and the order given is
    /// the plan's order.
    #[test]
    fn tool_repeats_like_source_and_keeps_its_order() {
        use clap::Parser;

        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }

        let cli = Cli::try_parse_from(["nros", "--tool", "ninja", "--tool", "make"])
            .expect("a repeated --tool must parse");
        assert_eq!(cli.args.tools, ["ninja", "make"]);
        let one = Cli::try_parse_from(["nros", "--tool", "ninja"]).unwrap();
        assert_eq!(one.args.tools, ["ninja"]);
        let none = Cli::try_parse_from(["nros", "--system"]).unwrap();
        assert!(none.args.tools.is_empty());
    }

    /// Issue 2197 — rustup's own rule for its homes (env, else `~/.rustup` and
    /// `~/.cargo`), the store first, and a missing directory left out.
    #[test]
    fn offline_dirs_names_the_store_then_rustups_homes() {
        let store = Path::new("/h/.nros");
        let all = |_: &Path| true;
        let env = |k: &str| (k == "HOME").then(|| std::ffi::OsString::from("/h"));
        let got: Vec<PathBuf> = offline_dirs(store, &env, &all)
            .into_iter()
            .map(|d| d.0)
            .collect();
        assert_eq!(
            got,
            [
                PathBuf::from("/h/.nros"),
                PathBuf::from("/h/.rustup"),
                PathBuf::from("/h/.cargo")
            ]
        );
        let env = |k: &str| match k {
            "HOME" => Some("/h".into()),
            "RUSTUP_HOME" => Some("/opt/rustup".into()),
            "CARGO_HOME" => Some("/opt/cargo".into()),
            _ => None,
        };
        let got: Vec<PathBuf> = offline_dirs(store, &env, &all)
            .into_iter()
            .map(|d| d.0)
            .collect();
        assert_eq!(
            got[1..],
            [PathBuf::from("/opt/rustup"), PathBuf::from("/opt/cargo")]
        );
        let only_store = |p: &Path| p == store;
        assert_eq!(offline_dirs(store, &env, &only_store).len(), 1);
        // Combined with another selector, the arm that does not run it is
        // refused rather than dropped (issue 1935).
        assert!(routed(&["--offline-dirs", "--list"]).is_err());
        assert!(routed(&["--offline-dirs", "--tool", "qemu"]).is_err());
    }

    fn routed(argv: &[&str]) -> Result<Route> {
        use clap::Parser;

        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        let mut full = vec!["nros"];
        full.extend_from_slice(argv);
        route(&Cli::try_parse_from(full).expect("parses").args)
    }

    /// Issue 1935 — the reported case. `--tool X --source Y` is ONE install
    /// that runs both halves; it used to return after the tools.
    #[test]
    fn tool_and_source_together_route_to_one_install_of_both() {
        let argv = [
            "--tool",
            "arm-none-eabi-gcc",
            "--source",
            "freertos-kernel",
            "--source",
            "lwip",
        ];
        assert_eq!(routed(&argv).unwrap(), Route::Install);
        assert_eq!(routed(&["--source", "lwip"]).unwrap(), Route::Install);
        assert_eq!(
            routed(&["--tool", "ninja", "--tool", "make"]).unwrap(),
            Route::Install
        );
    }

    /// Issue 1935 — the Install arm RUNS both halves, in order. Routing alone
    /// is not the fix: the reported arm routed correctly and then returned
    /// after the tools.
    #[test]
    fn the_install_arm_runs_the_tools_and_then_the_sources() {
        use clap::Parser;

        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        let cli = Cli::try_parse_from([
            "nros",
            "--tool",
            "arm-none-eabi-gcc",
            "--source",
            "freertos-kernel",
            "--source",
            "lwip",
        ])
        .unwrap();
        let log = std::cell::RefCell::new(Vec::<String>::new());
        run_install(
            &cli.args,
            |t| {
                log.borrow_mut().push(format!("tools {}", t.join(",")));
                Ok(())
            },
            |s| {
                log.borrow_mut().push(format!("sources {}", s.join(",")));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            log.into_inner(),
            ["tools arm-none-eabi-gcc", "sources freertos-kernel,lwip"]
        );

        // A failed tool install stops before the sources, and says so (rc != 0).
        let ran_sources = std::cell::Cell::new(false);
        let err = run_install(
            &cli.args,
            |_| bail!("download failed"),
            |_| {
                ran_sources.set(true);
                Ok(())
            },
        );
        assert!(err.is_err() && !ran_sources.get());
    }

    /// Issue 2716 -- `--by-need` reads each tool's `need` from the index: an
    /// opt-in failure warns and the rest still run; a required failure (or a
    /// name with no row) fails the run, after the rest were tried.
    #[test]
    fn by_need_fails_only_on_a_required_tool() {
        let index = SdkIndex::parse(
            r#"
[tool.nextest]
version = "1"
need = "required"
[tool.llvm-cov]
version = "1"
need = "opt-in"
[tool.sweep]
version = "1"
need = "opt-in"
"#,
        )
        .unwrap();
        let tried = std::cell::RefCell::new(Vec::<String>::new());
        let failing = |fail: &'static [&'static str]| {
            let tried = &tried;
            move |n: &str| -> Result<()> {
                tried.borrow_mut().push(n.to_string());
                if fail.contains(&n) {
                    bail!("{n} failed")
                }
                Ok(())
            }
        };

        // Opt-in failures only: success, and every tool was tried in order.
        let names = ["nextest", "llvm-cov", "sweep"];
        install_by_need(&index, &names, &mut failing(&["llvm-cov", "sweep"])).unwrap();
        assert_eq!(*tried.borrow(), names);

        // A required failure fails the run, names the tool, and the opt-in
        // ones after it were still tried.
        tried.borrow_mut().clear();
        let err = install_by_need(&index, &names, &mut failing(&["nextest"]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("1 required tool(s) failed: nextest"), "{err}");
        assert_eq!(*tried.borrow(), names);

        // A name the index does not know is required, never quietly optional.
        let err = install_by_need(&index, &["typo"], &mut failing(&["typo"]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("typo"), "{err}");
    }

    /// `--by-need` belongs to `--tool`: clap refuses it alone, and the Install
    /// arm consumes it.
    #[test]
    fn by_need_rides_on_tool() {
        use clap::Parser;

        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        assert!(Cli::try_parse_from(["nros", "--by-need"]).is_err());
        let cli = Cli::try_parse_from(["nros", "--by-need", "--tool", "a", "--tool", "b"]).unwrap();
        assert!(cli.args.by_need);
        assert_eq!(route(&cli.args).unwrap(), Route::Install);
    }

    /// Issue 1935 — every combination the arms used to drop silently is
    /// now refused, and the refusal names the flag that would have been lost.
    #[test]
    fn a_selector_its_arm_would_drop_is_refused_by_name() {
        let cases: &[(&[&str], &str)] = &[
            (&["linux", "--tool", "ninja"], "<board>"),
            (&["linux", "--source", "lwip"], "<board>"),
            // GitHub #7047 -- `--check --source` is its own arm now, so a
            // board beside it is what that arm would drop.
            (&["--check", "--source", "lwip", "linux"], "<board>"),
            (
                &["--check", "--tool", "ninja", "--source", "lwip"],
                "--source",
            ),
            (&["--list", "--tool", "ninja"], "--tool"),
            (&["--licenses", "--source", "lwip"], "--source"),
            (&["--workspace", ".", "--tool", "ninja"], "--tool"),
            (&["--system", "--tool", "ninja"], "--tool"),
            (&["--system", "linux"], "<board>"),
            (&["--tool", "ninja", "--rmw", "xrce"], "--rmw"),
            (&["--check", "linux", "--rmw", "xrce"], "--rmw"),
            (&["--source", "lwip", "--prefix", "/x"], "--prefix"),
            (&["--tool", "ninja", "--role", "package"], "--role"),
            // GitHub #7284 -- `--crates` fetches; it has no check mode.
            (&["--crates", "--check"], "--check"),
        ];
        for (argv, flag) in cases {
            let err = routed(argv).expect_err(&format!("{argv:?} must be refused"));
            let msg = format!("{err:#}");
            assert!(
                msg.contains(&format!("nros setup: {flag}")) && msg.contains("cannot be combined"),
                "{argv:?}: refusal does not name {flag}: {msg}"
            );
        }
    }

    /// The combinations that already worked keep working — the table refuses
    /// only what an arm does not read.
    #[test]
    fn combinations_an_arm_consumes_still_route() {
        let cases: &[(&[&str], Route)] = &[
            (&["linux", "--rmw", "cyclonedds"], Route::Board),
            (&["linux"], Route::Board),
            (&[], Route::Board),
            (&["--check", "linux"], Route::CheckAll),
            // GitHub #6914 -- `--source` names the part of the union a
            // narrowed run checks.
            (
                &["--build-sources", "--check", "--source", "zenoh-pico"],
                Route::BuildSources,
            ),
            (&["--check"], Route::CheckAll),
            // GitHub #7047 -- a lane's derived sources, checked by name.
            (
                &[
                    "--check",
                    "--source",
                    "nuttx-kernel",
                    "--source",
                    "nuttx-apps",
                ],
                Route::CheckSources,
            ),
            (
                &["--check", "--tool", "ninja", "--tool", "make"],
                Route::CheckTools,
            ),
            (&["--system", "--check", "--role", "package"], Route::System),
            (&["--system", "--sudo"], Route::System),
            (&["--build-sources", "--check"], Route::BuildSources),
            // GitHub #7284 -- bare, and naming another checkout.
            (&["--crates"], Route::Crates),
            (&["--crates", "/tmp/clone"], Route::Crates),
            (
                &["--tool", "qemu", "--prefix", "build/qemu"],
                Route::Install,
            ),
            (&["--tool", "qemu", "--sudo"], Route::Install),
            // Issue 2099 — a board and a workspace install their plan's ask.
            (&["qemu-armv7a-nuttx", "--sudo"], Route::Board),
            (&["linux", "--rmw", "zenoh", "--sudo"], Route::Board),
            (&["--workspace", "--sudo"], Route::Workspace),
            (&["--list"], Route::List),
            (&["--licenses"], Route::Licenses),
            (&["--offline-dirs"], Route::OfflineDirs),
            (&["--workspace"], Route::Workspace),
        ];
        for (argv, want) in cases {
            assert_eq!(routed(argv).unwrap(), *want, "{argv:?}");
        }
    }

    /// Issue 2099 — `--sudo` on an arm with no OS install to run is REFUSED,
    /// never dropped, and the refusal names only lines that accept it. Before,
    /// `--list --sudo` / `--licenses --sudo` exited 0 (those arms returned
    /// before the check), and the message omitted `<board> --sudo`.
    #[test]
    fn sudo_on_an_arm_with_nothing_to_install_is_refused_with_lines_that_take_it() {
        let cases: &[&[&str]] = &[
            &["--sudo"],
            &["--list", "--sudo"],
            &["--licenses", "--sudo"],
            &["--build-sources", "--sudo"],
            &["--source", "nuttx", "--sudo"],
        ];
        for argv in cases {
            let msg = format!(
                "{:#}",
                routed(argv).expect_err(&format!("{argv:?} must be refused"))
            );
            assert!(msg.contains("`--sudo` runs"), "{argv:?}: {msg}");
            assert!(!msg.contains("re-run with --sudo"), "{argv:?}: {msg}");
            // Every line it offers is one `route` accepts, placeholders filled.
            let offered: Vec<&str> = msg
                .lines()
                .filter_map(|l| l.trim_start().strip_prefix("nros setup "))
                .collect();
            assert_eq!(offered.len(), 4, "{argv:?}: {msg}");
            for line in offered {
                let words: Vec<&str> = line
                    .split("   ")
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .map(|w| match w {
                        "<board>" => "qemu-armv7a-nuttx",
                        "<name>" => "qemu",
                        w => w,
                    })
                    .filter(|w| *w != "[<path>]")
                    .collect();
                assert!(
                    routed(&words).is_ok(),
                    "{argv:?}: the refusal offers `nros setup {line}`, which is refused too"
                );
            }
        }
    }

    /// Issue 2099 — the line a printed ask offers ("or run `…`") is built from
    /// the caller's own selectors, and every shape a call site builds routes to
    /// an arm that runs the install.
    #[test]
    fn every_sudo_rerun_line_an_ask_offers_is_accepted() {
        let shapes: &[(&[&str], Route)] = &[
            (&["qemu-armv7a-nuttx"], Route::Board),
            (&["rv-virt-nuttx", "--rmw", "zenoh"], Route::Board),
            (&["--tool", "qemu", "--tool", "ninja"], Route::Install),
            (&["--system"], Route::System),
            (&["--system", "--role", "package"], Route::System),
            (&["--workspace", "some/ws"], Route::Workspace),
        ];
        for (argv, want) in shapes {
            let line = sudo_rerun_line(argv);
            assert!(line.ends_with(" --sudo"), "{line}");
            let words: Vec<&str> = line.split_whitespace().skip(2).collect();
            assert_eq!(routed(&words).unwrap(), *want, "{line}");
        }
    }
}

/// Issue 1304 — where `[source.*]` provisioning lands, by where the index came
/// from.
#[cfg(test)]
mod source_workspace_tests {
    use super::*;

    fn index_in(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(INDEX_FILE);
        std::fs::write(&p, "").unwrap();
        p
    }

    /// The contributor's arm: an index read out of a checkout is IN a nano-ros
    /// root, so its directory is the answer and the ladder is never consulted.
    #[test]
    fn an_index_in_a_checkout_keeps_its_own_directory() {
        let root = crate::test_support::scratch_dir("srcws-checkout");
        let idx = index_in(&root.join("checkout"));
        let cache = index_in(&root.join("store/fetch"));
        let got = source_workspace(&idx, &[Some(cache)], || {
            panic!("the ladder must not be consulted for a checkout's own index")
        });
        assert_eq!(got, root.join("checkout"));
    }

    /// The defect: a fetched (store) or shipped index sits in no root, so the
    /// SDK root the ladder answers is where sources go — not `~/.nros/fetch`.
    #[test]
    fn a_store_or_shipped_index_provisions_into_the_sdk_root() {
        let root = crate::test_support::scratch_dir("srcws-detached");
        let cache = index_in(&root.join("store/fetch"));
        let shipped = index_in(&root.join("prefix/share/nros"));
        let sdk = root.join("prefix/share/nano-ros");
        for idx in [&cache, &shipped] {
            let got = source_workspace(idx, &[Some(cache.clone()), Some(shipped.clone())], || {
                Some(sdk.clone())
            });
            assert_eq!(
                &got,
                &sdk,
                "index {} provisioned outside the SDK root",
                idx.display()
            );
        }
    }

    /// With no rung answering, the historical answer stands rather than a
    /// guess — and the provisioning error that follows names that directory.
    #[test]
    fn with_no_sdk_root_to_answer_the_old_directory_stands() {
        let root = crate::test_support::scratch_dir("srcws-none");
        let cache = index_in(&root.join("store/fetch"));
        let got = source_workspace(&cache, &[Some(cache.clone())], || None);
        assert_eq!(got, root.join("store/fetch"));
    }
}

#[cfg(test)]
mod zephyr_runtime_setup_tests {
    use crate::builder::preflight::RustNeed;

    /// Issue 2312 — `nros setup nucleo-f767zi-zephyr` installs the pinned
    /// nightly the C/C++ runtime builds with, with cargo, rust-src, rustfmt and
    /// the board's triple on it, beside the stable needs it already had.
    #[test]
    fn setup_for_a_cortex_m_zephyr_board_installs_the_runtime_nightly() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let index = super::SdkIndex::load(&root.join("nros-sdk-index.toml")).expect("index");
        let nightly = crate::builder::preflight::pinned_nightly(Some(&root)).unwrap();
        assert_eq!(
            index
                .rust
                .toolchain
                .get("nightly-pinned")
                .map(|t| t.channel.clone()),
            Some(nightly.clone()),
            "the index and the file name one nightly"
        );
        let needs = super::board_rust_needs(
            &root,
            None,
            &index,
            &[("nucleo-f767zi-zephyr".to_string(), None)],
        );
        for n in [
            RustNeed::Component("cargo".into()),
            RustNeed::Component("rust-src".into()),
            RustNeed::Component("rustfmt".into()),
            RustNeed::Target("thumbv7em-none-eabi".into()),
        ] {
            assert!(
                needs.contains(&(Some(nightly.clone()), n.clone())),
                "{n:?} on {nightly} missing from {needs:?}"
            );
        }
        // zephyr-lang-rust's own target stays on the stable channel.
        assert!(needs.contains(&(None, RustNeed::Target("thumbv7em-none-eabi".into()))));
    }

    #[test]
    fn a_default_toolchain_need_is_also_installed_on_the_pinned_build_toolchain() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let index = super::SdkIndex::load(&root.join("nros-sdk-index.toml")).expect("index");
        let pin = index.rust.toolchain["stable"].channel.clone();
        let mut needs = super::board_rust_needs(
            &root,
            None,
            &index,
            &[("rv-virt-threadx".to_string(), None)],
        );
        needs.extend(super::default_toolchain_components(&index));
        let needs = super::also_on_the_pinned_build_toolchain(needs, &index);
        for n in [
            RustNeed::Component("llvm-tools".into()),
            RustNeed::Target("riscv64gc-unknown-none-elf".into()),
        ] {
            assert!(
                needs.contains(&(None, n.clone())),
                "{n:?} on rustup's default missing from {needs:?}"
            );
            assert!(
                needs.contains(&(Some(pin.clone()), n.clone())),
                "{n:?} on the pin {pin} missing from {needs:?}"
            );
        }
        // A row that already names its channel is left alone.
        let nightly = index.rust.toolchain["nightly-pinned"].channel.clone();
        let only = super::also_on_the_pinned_build_toolchain(
            vec![(
                Some(nightly.clone()),
                RustNeed::Component("rust-src".into()),
            )],
            &index,
        );
        assert_eq!(
            only,
            vec![(Some(nightly), RustNeed::Component("rust-src".into()))]
        );
    }

    #[test]
    fn the_board_setup_plan_line_is_one_rustup_command() {
        let line = super::zephyr_runtime_plan(
            "nightly-x",
            &[
                RustNeed::Component("cargo".into()),
                RustNeed::Component("rust-src".into()),
                RustNeed::Target("thumbv7em-none-eabihf".into()),
            ],
        );
        assert_eq!(
            line,
            "runtime nightly: rustup toolchain install nightly-x --profile minimal \
             --component cargo,rust-src --target thumbv7em-none-eabihf"
        );
    }
}

#[cfg(test)]
mod board_rust_targets_tests {
    use super::board_rust_targets;

    #[test]
    fn the_image_target_joins_only_a_rust_workspace_and_only_once() {
        let host = Some("x86_64-unknown-none".to_string());
        // The generic `zephyr` board: no list, a template-resolved triple.
        assert_eq!(
            board_rust_targets(&[], host.clone(), true),
            (vec!["x86_64-unknown-none".to_string()], host.clone())
        );
        assert_eq!(board_rust_targets(&[], host.clone(), false), (vec![], None));
        // mps2: the list already names the triple `[board.zephyr]` states.
        let m3 = vec!["thumbv7m-none-eabi".to_string()];
        assert_eq!(
            board_rust_targets(&m3, Some("thumbv7m-none-eabi".into()), true),
            (m3.clone(), None)
        );
        // A board that needs Rust keeps its list in a C-only workspace.
        assert_eq!(board_rust_targets(&m3, None, false), (m3, None));
    }
}

/// Phase-577 W10 -- a board package with no index row is provisioned from its
/// own `[board.provisioning] tools`.
#[cfg(test)]
mod declared_board_tests {
    use super::{adopt_declared_board, declared_board_entry};
    use crate::orchestration::{board_descriptor::BoardCatalog, sdk_index::SdkIndex};
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    /// One out-of-tree board package under `extra`, its descriptor's tail
    /// given.
    fn board(extra: &Path, key: &str, tail: &str) {
        let dir = extra.join(format!("nros-board-{key}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("nros-board.toml"),
            format!(
                "[[board]]\nnames = [\"{key}\"]\nplatform = \"freertos\"\n\
                 toolchain = \"stable\"\nentry_kind = \"board-run\"\n{tail}"
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("package.xml"),
            format!(
                "<package format=\"3\"><name>nros_board_{u}</name><version>0.1.0</version>\
                 <description>d</description><maintainer email=\"a@b.c\">a</maintainer>\
                 <license>MIT</license><export><nano_ros_provides kind=\"board\" \
                 name=\"{key}\"/></export></package>\n",
                u = key.replace('-', "_")
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_board_with_no_index_row_brings_its_declared_packages() {
        let index = SdkIndex::load(&root().join("nros-sdk-index.toml")).expect("index");
        let tmp = tempfile::tempdir().unwrap();
        let extra = tmp.path().join("boards");
        board(
            &extra,
            "acme-r5f",
            "\n[board.provisioning]\ntools = [\"freertos-kernel\", \"lwip\"]\n",
        );
        board(&extra, "acme-bare", "");
        board(
            &extra,
            "acme-typo",
            "\n[board.provisioning]\ntools = [\"freertos-kernal\"]\n",
        );
        let catalog =
            BoardCatalog::load_with_extra(&root(), std::slice::from_ref(&extra)).expect("catalog");

        let (key, e) = declared_board_entry(&index, &catalog, "acme-r5f")
            .expect("declared")
            .expect("an entry");
        assert_eq!(key, "acme-r5f");
        assert_eq!(e.packages, ["freertos-kernel", "lwip"]);
        assert_eq!(e.platform.as_deref(), Some("freertos"));

        // No `[board.provisioning]`: the catalog's refusal says what to add.
        assert!(
            declared_board_entry(&index, &catalog, "acme-bare")
                .unwrap()
                .is_none()
        );
        let why = catalog
            .setup_board("acme-bare", &|k| index.board.contains_key(k))
            .unwrap_err();
        assert!(why.contains("[board.provisioning] tools"), "{why}");

        // A name the index has no package for is refused, naming it.
        let err = declared_board_entry(&index, &catalog, "acme-typo")
            .unwrap_err()
            .to_string();
        assert!(err.contains("freertos-kernal"), "{err}");

        // An index board answers through the index, never a declaration.
        assert!(
            declared_board_entry(&index, &catalog, "mps3-an536-freertos")
                .unwrap()
                .is_none()
        );
    }

    /// The step both roads share: the entry lands in the index under the
    /// board's first name whichever name was typed, and a typo in the
    /// declaration is an error, never a silent skip (the lazy road once
    /// dropped it and built with no tools).
    #[test]
    fn adopting_a_declared_board_files_it_once_and_refuses_a_typo() {
        let mut index = SdkIndex::load(&root().join("nros-sdk-index.toml")).expect("index");
        let tmp = tempfile::tempdir().unwrap();
        let extra = tmp.path().join("boards");
        let dir = extra.join("nros-board-acme-r5f");
        board(
            &extra,
            "acme-r5f",
            "\n[board.provisioning]\ntools = [\"freertos-kernel\"]\n",
        );
        let toml = dir.join("nros-board.toml");
        let text = std::fs::read_to_string(&toml)
            .unwrap()
            .replace("names = [\"acme-r5f\"]", "names = [\"acme-r5f\", \"acme\"]");
        std::fs::write(&toml, text).unwrap();
        board(
            &extra,
            "acme-typo",
            "\n[board.provisioning]\ntools = [\"freertos-kernal\"]\n",
        );
        let catalog =
            BoardCatalog::load_with_extra(&root(), std::slice::from_ref(&extra)).expect("catalog");

        let key = adopt_declared_board(&mut index, &catalog, "acme")
            .expect("adopted")
            .expect("a key");
        assert_eq!(key, "acme-r5f");
        assert_eq!(index.board["acme-r5f"].packages, ["freertos-kernel"]);
        assert!(!index.board.contains_key("acme"));

        let err = adopt_declared_board(&mut index, &catalog, "acme-typo")
            .unwrap_err()
            .to_string();
        assert!(err.contains("freertos-kernal"), "{err}");
        assert!(!index.board.contains_key("acme-typo"));
    }
}

// Issue 3085 -- `nros setup board --init`.
#[cfg(test)]
mod zephyr_ws_init_tests {
    use super::*;
    use crate::orchestration::sdk_index::ZEPHYR_MANIFEST_LINES;

    fn west_ws(dir: &Path, manifest_file: &str) {
        std::fs::create_dir_all(dir.join(".west")).unwrap();
        std::fs::write(
            dir.join(".west/config"),
            format!("[manifest]\npath = nros\nfile = {manifest_file}\n"),
        )
        .unwrap();
    }

    #[test]
    fn an_empty_directory_is_created_from_the_lines_own_manifest() {
        let t = tempfile::tempdir().unwrap();
        for (line, file) in ZEPHYR_MANIFEST_LINES {
            assert_eq!(
                zephyr_ws_init_plan(t.path(), line).unwrap(),
                (ZephyrWsInit::Create, *file)
            );
        }
        // A directory that does not exist yet is created too.
        assert_eq!(
            zephyr_ws_init_plan(&t.path().join("new"), "4.4").unwrap().0,
            ZephyrWsInit::Create
        );
    }

    #[test]
    fn a_tree_holding_zephyr_is_used_as_it_is() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("zephyr")).unwrap();
        // Even with another line's manifest recorded: the line check after
        // this reads zephyr/VERSION, which is the authority on a fetched tree.
        west_ws(t.path(), "west.yml");
        assert_eq!(
            zephyr_ws_init_plan(t.path(), "4.4").unwrap().0,
            ZephyrWsInit::Present
        );
    }

    #[test]
    fn a_workspace_never_updated_is_completed() {
        let t = tempfile::tempdir().unwrap();
        west_ws(t.path(), "west-4.4.yml");
        assert_eq!(
            zephyr_ws_init_plan(t.path(), "4.4").unwrap(),
            (ZephyrWsInit::Update, "west-4.4.yml")
        );
        // A user's own manifest says nothing about its line, so it is updated.
        let u = tempfile::tempdir().unwrap();
        west_ws(u.path(), "my-app.yml");
        assert_eq!(
            zephyr_ws_init_plan(u.path(), "3.7").unwrap().0,
            ZephyrWsInit::Update
        );
    }

    #[test]
    fn a_workspace_made_for_another_line_is_refused_before_any_fetch() {
        let t = tempfile::tempdir().unwrap();
        west_ws(t.path(), "west.yml");
        let err = zephyr_ws_init_plan(t.path(), "4.4")
            .unwrap_err()
            .to_string();
        assert!(err.contains("west.yml"), "{err}");
        assert!(err.contains("Zephyr 3.7"), "{err}");
        assert!(err.contains("declares Zephyr 4.4"), "{err}");
        assert!(err.contains("Nothing was fetched"), "{err}");
    }

    #[test]
    fn an_unknown_line_names_the_lines_carried() {
        let t = tempfile::tempdir().unwrap();
        let err = zephyr_ws_init_plan(t.path(), "9.9")
            .unwrap_err()
            .to_string();
        for (line, _) in ZEPHYR_MANIFEST_LINES {
            assert!(err.contains(line), "{err}");
        }
    }

    #[test]
    fn a_dry_run_fetches_nothing_and_writes_nothing() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("ws");
        assert!(!init_zephyr_workspace(&root, &ws, "4.4", true).unwrap());
        assert!(!ws.exists(), "a dry run created {}", ws.display());
    }

    /// The installed path reads every line manifest from the SDK root, so the
    /// release must stage each one -- the tracked file itself, through the
    /// staging script's `git archive`, never a copy that could drift.
    #[test]
    fn the_release_stages_every_line_manifest() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let script = std::fs::read_to_string(root.join("scripts/stage-sdk-root.sh")).unwrap();
        let paths = script
            .split("PATHS=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .expect("stage-sdk-root.sh has a PATHS list");
        for (line, file) in ZEPHYR_MANIFEST_LINES {
            assert!(
                paths.lines().any(|p| p.trim() == *file),
                "the Zephyr {line} manifest {file} is not in stage-sdk-root.sh's PATHS"
            );
            assert!(
                script.contains(&format!("need -f {file} ")),
                "stage-sdk-root.sh does not verify it staged {file}"
            );
            assert!(root.join(file).is_file(), "{file} is not at the repo root");
        }
    }
}

/// #6094 -- a board package the WORKSPACE carries is provisionable by every
/// `nros setup` road that resolves a board, as it is buildable by `nros build`,
/// with no `$NROS_EXTRA_BOARD_PATH`.
#[cfg(test)]
mod workspace_board_package_tests {
    use super::{canonical_setup_board_in, setup_catalog, workspace_boards};
    use crate::orchestration::{board_descriptor::BoardCatalog, sdk_index::SdkIndex};
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    fn package_xml(name: &str, export: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
             <version>0.0.0</version>\n  <description>t</description>\n  \
             <maintainer email=\"t@example.com\">t</maintainer>\n  \
             <license>Apache-2.0</license>\n  <export>\n    \
             <build_type>nros_cmake</build_type>\n{export}  </export>\n</package>\n"
        )
    }

    /// A workspace holding two board packages and a bringup whose images
    /// name both: `acme-r5f` (no index row; declares its tools) and
    /// `acme-zephyr` (reaches the `zephyr` index key through its platform).
    fn workspace() -> tempfile::TempDir {
        let ws = tempfile::tempdir().unwrap();
        let src = ws.path().join("src");
        for (pkg, name, descriptor) in [
            (
                "acme_r5f_board",
                "acme-r5f",
                "[[board]]\nnames = [\"acme-r5f\"]\nplatform = \"freertos\"\n\
                 toolchain = \"stable\"\nentry_kind = \"board-run\"\n\n\
                 [board.provisioning]\ntools = [\"freertos-kernel\"]\n",
            ),
            (
                "acme_zephyr_board",
                "acme-zephyr",
                "[[board]]\nnames = [\"acme-zephyr\"]\nplatform = \"zephyr\"\n\
                 toolchain = \"stable\"\nentry_kind = \"zephyr-staticlib\"\n\
                 supported_netstacks = []\n\n[board.zephyr]\nwest_board = \"qemu_cortex_m3\"\n",
            ),
        ] {
            let dir = src.join(pkg);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("nros-board.toml"), descriptor).unwrap();
            std::fs::write(
                dir.join("package.xml"),
                package_xml(
                    pkg,
                    &format!("    <nano_ros_provides kind=\"board\" name=\"{name}\"/>\n"),
                ),
            )
            .unwrap();
        }
        let bringup = src.join("acme_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(bringup.join("package.xml"), package_xml("acme_bringup", "")).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image.r5f]\nboard = \"acme-r5f\"\n\n[image.z]\nboard = \"acme-zephyr\"\n",
        )
        .unwrap();
        ws
    }

    #[test]
    fn setup_board_resolves_a_workspace_board_package() {
        let ws = workspace();
        let bringup = ws.path().join("src/acme_bringup");
        let mut index = SdkIndex::load(&root().join("nros-sdk-index.toml")).expect("index");

        // The SDK's catalog alone does not have them: the case this guards.
        let sdk = BoardCatalog::load_with_extra(&root(), &[]).expect("catalog");
        let why = sdk
            .setup_board("acme-zephyr", &|k| index.board.contains_key(k))
            .unwrap_err();
        assert!(why.contains("neither an index board key"), "{why}");

        // From the workspace root and from inside a package alike.
        for dir in [ws.path(), bringup.as_path()] {
            let catalog = setup_catalog(&root(), Some(dir))
                .expect("loads")
                .expect("a catalog");
            assert!(
                catalog
                    .descriptors()
                    .iter()
                    .any(|d| d.answers_to("acme-r5f")),
                "{}",
                dir.display()
            );
        }
        let key =
            canonical_setup_board_in(&mut index, Some(&root()), Some(&bringup), "acme-zephyr")
                .expect("resolves");
        assert_eq!(key, "zephyr");
        let key = canonical_setup_board_in(&mut index, Some(&root()), Some(&bringup), "acme-r5f")
            .expect("adopted");
        assert_eq!(key, "acme-r5f");
        assert_eq!(index.board["acme-r5f"].packages, ["freertos-kernel"]);
    }

    #[test]
    fn setup_workspace_plans_a_workspace_board_package() {
        let ws = workspace();
        let mut index = SdkIndex::load(&root().join("nros-sdk-index.toml")).expect("index");
        let catalog = setup_catalog(&root(), Some(ws.path()))
            .expect("loads")
            .expect("a catalog");
        let found = crate::builder::discover::discover(ws.path(), &[]).expect("discover");
        let (boards, problems) = workspace_boards(&mut index, &found.packages, Some(&catalog));
        assert!(problems.is_empty(), "unplannable images: {problems:?}");
        let keys: Vec<&str> = boards.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["acme-r5f", "zephyr"]);
        assert_eq!(index.board["acme-r5f"].packages, ["freertos-kernel"]);
    }
}
