//! `nros build` — the workspace build entry point (RFC-0065, phase-383 W2.c).
//!
//! Five stages, and the last one replaces this process:
//!
//! ```text
//!   1. DISCOVER   package.xml ∪ cargo members → topological order
//!   2. RESOLVE    the image: argument > default_images > list and fail
//!   3. PREFLIGHT  toolchains / SDKs / sources present?
//!   4. GENERATE   msg bindings + model + the ROOT BUILD FILE  (W3/W4)
//!   5. EXEC       cargo / cmake / west — stderr untouched
//! ```
//!
//! Stage 4 is not wired yet. That is deliberate and shippable: RFC-0065 D3 says
//! a root is emitted only where one would otherwise be hand-written, and west
//! and ESP-IDF apps ship their own, so those targets go 1→2→3→5 today and work.
//! A cargo/cmake image reports what stage 4 will do and stops, rather than
//! silently building the wrong thing.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use clap::Parser;
use eyre::{Result, WrapErr};

use crate::model_gate::StaleModel;

use crate::builder::{
    discover,
    handoff::Handoff,
    plan::{self, Driver},
};

#[derive(Parser, Debug, Clone)]
pub struct Args {
    /// Image(s) to build — `linux`, or `<bringup>:linux` when two bringups
    /// declare the same id. Empty uses `[system] default_images`.
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::images))]
    pub images: Vec<String>,

    /// Workspace root. Defaults to the current directory.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// nano-ros SDK root holding `packages/boards`. Defaults to a walk-up
    /// from the workspace, then this `nros` binary's own SDK root.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// The west workspace holding Zephyr — the directory that contains
    /// `zephyr/`. Zephyr images only.
    ///
    /// The explicit rung of the resolution ladder, above `$ZEPHYR_BASE`,
    /// `$NROS_ZEPHYR_WORKSPACE`, the west workspace the project sits in (a
    /// `.west/` at or above it whose manifest names `zephyr`) and the store's
    /// workspace. An environment variable is ambient state that
    /// a user has to remember to set and cannot see in the command they ran;
    /// this makes the same fact reviewable in a script and in shell history.
    ///
    /// Pointing it at the `zephyr/` directory itself also works — that is the
    /// commonest way to get this wrong, and both spellings name one place.
    #[arg(long, value_name = "DIR")]
    pub zephyr_workspace: Option<PathBuf>,

    /// Build every declared image.
    #[arg(long)]
    pub all: bool,

    /// Build the image whose `[image.*] board` is this board.
    ///
    /// Matches the authored word (any case), any alias of the same board
    /// descriptor, or the `nros setup` index key the board provisions through
    /// (`nros build --board mps2-an385-baremetal` finds a `baremetal`
    /// image). One match builds exactly that image, as if it were named; several
    /// or none is refused, listing them — the image id stays the unit. Not
    /// with image arguments or `--all`.
    // phase-517 W6. The image id staying the unit is RFC-0065.
    #[arg(long, value_name = "BOARD", add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::boards))]
    pub board: Option<String>,

    /// Print the stages and the command that would run, then stop.
    ///
    /// Safe by construction: a `Handoff` performs no I/O until `exec`. It
    /// still GENERATES (stage 4 writes each image's generated files), which
    /// regenerates an application without building it.
    // A no-write answer is `nros dev image` (formerly `nros image-facts`).
    // The Zephyr fixture runner relies on the generate-without-build
    // behaviour (issue 1707); the no-write answer is issue 1716.
    #[arg(long)]
    pub dry_run: bool,

    /// After the build, print these levels of the real-time compiler as
    /// text: a comma-separated list of `tir`, `dir`, `rir` and `report`.
    ///
    /// Every build that derives a schedule from contracts writes the levels
    /// as versioned JSON under the build directory; this renders every one it
    /// finds, each under its file, so an image whose levels sit in two places
    /// (built on two roads, or under an old name) is printed twice. Levels a
    /// stopped build left from an earlier run are flagged. An image built by
    /// `nros::main!` has no levels yet, and this says so.
    // RFC-0151 D7.
    #[arg(long, value_name = "LIST")]
    pub emit: Option<String>,

    /// Also print the explanation behind each configure note.
    ///
    /// That is: why a pass re-runs, why a size was not derived. Sets
    /// `NROS_VERBOSE=1` for every native command; a correct build without it
    /// prints one line per fact.
    // phase-517 W5.
    #[arg(short, long)]
    pub verbose: bool,

    /// Print, in full, every sizing input the image leaves to a default.
    ///
    /// A build prints them as one summary line; this names each one, why it
    /// was not derived, and what declaring it would take. `NROS_EXPLAIN_SIZING=1`
    /// asks the same of any road (a cmake or west configure).
    // issue 2270.
    #[arg(long)]
    pub explain_sizing: bool,

    /// Do not fetch anything; fail naming what is missing.
    ///
    /// Note this is a SCOPED guarantee: stages 1–4 touch no network, and stage
    /// 5 gets the native tool's own offline spelling. It cannot promise an
    /// arbitrary user `CMakeLists.txt` refrains from fetching.
    // RFC-0065 D14.
    #[arg(long)]
    pub offline: bool,

    /// Which packages, as colcon selects them.
    #[command(flatten)]
    pub selection: SelectionArgs,

    /// Keep building the other packages when one fails.
    ///
    /// A package that depends on a failed one is skipped, as with colcon, and
    /// the command still exits non-zero, with the first failure's status. In
    /// a workspace with images, the unit is the image: each image is one
    /// merged build, so a failure inside it fails the whole image, and the
    /// next image is still attempted.
    // Why the image is the unit: RFC-0117 D4's table (phase-526 W3).
    #[arg(long)]
    pub continue_on_error: bool,

    /// Arguments for every CMake configure: a cmake image's, a west image's,
    /// and a cmake package's. A cargo image runs no CMake configure and
    /// ignores them.
    ///
    /// The `=` is required. The value is split with plain POSIX quoting (no
    /// expansion), so one flag can carry many arguments:
    /// `--cmake-args="-DA=1 -DB='x y'"`. The flag is repeatable, and the
    /// values add up in order. `--cmake-args=@<file>` reads one argument per
    /// line, with `#` comments. Allowed: `-D`, `-U`, `-W*`, `--log-level`,
    /// `--log-context`, `--debug-find`. A name `nros build` passes itself, or
    /// `-DCONFIG_*` (Zephyr Kconfig, which goes in the image's `conf`), is
    /// refused, saying where the setting goes. An image states its own in
    /// `[image.<id>.build] cmake_args`; these come after them.
    // RFC-0117 D7/D9 (phase-568 W2). colcon's space-separated form is refused
    // before clap runs (`refuse_space_separated_args`), with the rewrite shown.
    #[arg(
        long,
        value_name = "ARGS",
        require_equals = true,
        num_args = 1,
        allow_hyphen_values = true,
        action = clap::ArgAction::Append
    )]
    pub cmake_args: Vec<String>,

    /// Arguments for every cargo command of a cargo image. A CMake or west
    /// image ignores them.
    ///
    /// Split and repeated like `--cmake-args=`, and `@<file>` works too.
    /// Allowed: `--features`, `--no-default-features`, `--all-features`,
    /// `-v`, `-q`, `--timings`, `--locked`, `--offline`, `--frozen`. In a
    /// workspace, name a feature with its package (`--features=<pkg>/<feat>`).
    /// A feature the build chooses itself (the RMW, the platform, a board or
    /// capability feature) is refused: choose those in `system.toml`.
    // RFC-0117 D7/D9 (phase-568 W2b).
    #[arg(
        long,
        value_name = "ARGS",
        require_equals = true,
        num_args = 1,
        allow_hyphen_values = true,
        action = clap::ArgAction::Append
    )]
    pub cargo_args: Vec<String>,

    /// Build with this profile instead of the image's `profile`.
    ///
    /// It takes exactly what `[image.<id>] profile` takes: a cargo profile
    /// (`dev`, `release`, …) or a CMake build type (`Debug`, `Release`, …).
    /// It is a command-line spelling of that key for one build, not a new
    /// kind of profile.
    // RFC-0117 D7 (phase-568 W2b). Built-in profiles only.
    #[arg(long, value_name = "NAME", require_equals = true, add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::profiles))]
    pub profile: Option<String>,

    /// Run at most N jobs at once, in total. Default: the number of CPUs.
    ///
    /// Every tool below `nros build` (cargo, make, ninja, west's cmake)
    /// shares one GNU make jobserver of N tokens, so packages compiling side
    /// by side still run N jobs in total, not N each. A package starts once
    /// every package it depends on has finished; images build one at a time,
    /// each drawing on the same N. Under a `make -jN` that already provides a
    /// jobserver, `nros build` joins it instead. Ninja older than 1.13 does
    /// not read a jobserver and runs at its own width; a warning names it.
    // RFC-0117 D4: `-j` replaces colcon's `--parallel-workers`, which counts
    // packages only because colcon has no shared job pool.
    #[arg(
        short = 'j',
        long = "jobs",
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..)
    )]
    pub jobs: Option<u16>,

    /// colcon's `--parallel-workers`, refused with a pointer to `-j`. Hidden.
    // RFC-0117 D4: accepting it with either meaning would mislead a command
    // pasted from colcon, so it is refused by name.
    #[arg(
        long = "parallel-workers",
        hide = true,
        value_name = "N",
        value_parser = refuse_parallel_workers
    )]
    pub parallel_workers: Option<u16>,

    /// Where each package's build directory goes: `<DIR>/<package>/`.
    /// Default: `build`, under the workspace.
    ///
    /// Only for a workspace with no bringup. An image's generated tree has a
    /// fixed place under `build/`, which the cmake module and the image's other
    /// readers all expect, so moving it for one build would split them; it is
    /// refused there.
    // Those readers: `nros dev image`, the cmake module and the test fixtures.
    #[arg(long, value_name = "DIR")]
    pub build_base: Option<PathBuf>,

    /// Type-check the image instead of building it: `cargo check`, or
    /// `cargo clippy` with `--check=clippy`.
    ///
    /// Everything before the cargo command is the same as a build — the
    /// generated message crates, the `<pkg>_nros_derived` adapter crate, the
    /// image's settings file and its lock — because none of it is optional
    /// for a check either: an entry whose manifest names its adapter crate
    /// cannot even be LOADED until sync has written it, so a bare
    /// `cargo check` in a fresh checkout fails at manifest parse with an
    /// error that never says why. Only the final verb changes, so a check
    /// here and a build here see one dependency graph.
    ///
    /// Cargo images only; a cmake or west image is refused, since neither
    /// tool has a check that is not a build.
    #[arg(
        long,
        value_enum,
        value_name = "TOOL",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "check"
    )]
    pub check: Option<CheckTool>,

    /// Let a package replace another provider of this name, for this build
    /// only.
    ///
    /// colcon's flag. A replacement of the nano-ros provider nobody declared
    /// is refused for a runner or a command, and the same name in two source
    /// trees (the workspace and a `package_paths` entry) is refused for every
    /// kind; with this flag the later root wins. To make a choice permanent,
    /// add `<name> = "<package path>"` under `[workspace.overrides]` in
    /// `nros.toml` instead.
    // RFC-0119 D4.
    #[arg(long, value_name = "NAME", num_args = 1..)]
    pub allow_overriding: Vec<String>,

    /// Arguments after `--` go to the native tool verbatim.
    #[arg(last = true)]
    pub native_args: Vec<String>,
}

impl Args {
    /// Expand and validate `--cmake-args` (RFC-0117 D7/D9): each value is
    /// split with POSIX quoting, or read from `@<file>`, and every argument
    /// goes through the one allowlist, `builder::build_args::parse_cmake`.
    /// Afterwards `cmake_args` holds validated argv, one argument per entry.
    pub fn resolve_cmake_args(mut self) -> Result<Self> {
        self.cmake_args = expand_cmake_args(&self.cmake_args, Path::new("."))?;
        self.cargo_args = expand_cargo_args(&self.cargo_args, Path::new("."))?;
        Ok(self)
    }

    /// The profile this build uses for an image that states `stated`:
    /// `--profile=` when given, else the image's own.
    pub(crate) fn profile_for<'a>(&'a self, stated: Option<&'a str>) -> Option<&'a str> {
        self.profile.as_deref().or(stated)
    }
}

/// The CMake argv for the raw `--cmake-args` values, resolved against `cwd`
/// for `@file`.
pub(crate) fn expand_cmake_args(raw: &[String], cwd: &Path) -> Result<Vec<String>> {
    use crate::builder::build_args::{parse_cmake, split_posix};
    let mut words = Vec::new();
    for v in raw {
        if let Some(file) = v.strip_prefix('@') {
            words.extend(read_args_file(&cwd.join(file), file)?);
        } else {
            words.extend(split_posix(v).map_err(|r| eyre::eyre!("--cmake-args: {r}"))?);
        }
    }
    let parsed = parse_cmake(&words).map_err(|r| eyre::eyre!("--cmake-args: {r}"))?;
    Ok(parsed.iter().map(|a| a.to_argv()).collect())
}

/// The cargo words for the raw `--cargo-args` values, split (or read from
/// `@file`) and checked against the allowlist with no image in view. The
/// per-image checks (derived features, `<pkg>/<feat>`) run again at each
/// cargo command, through [`image_cargo_args`].
pub(crate) fn expand_cargo_args(raw: &[String], cwd: &Path) -> Result<Vec<String>> {
    use crate::builder::build_args::{CargoPolicy, parse_cargo, split_posix};
    let mut words = Vec::new();
    for v in raw {
        if let Some(file) = v.strip_prefix('@') {
            words.extend(read_args_file(&cwd.join(file), file)?);
        } else {
            words.extend(split_posix(v).map_err(|r| eyre::eyre!("--cargo-args: {r}"))?);
        }
    }
    let parsed = parse_cargo(&words, &CargoPolicy::default())
        .map_err(|r| eyre::eyre!("--cargo-args: {r}"))?;
    Ok(parsed.iter().map(|a| a.to_argv()).collect())
}

/// `--cargo-args` for one cargo image: refused if they name a feature the
/// build derives for it (its board's features, its platform feature, any
/// `rmw-*` selection feature, its capability features) or, where the cargo
/// root has more than one package, a feature not written `<pkg>/<feat>`.
pub(crate) fn image_cargo_args(
    args: &Args,
    image_id: &str,
    derived: impl IntoIterator<Item = String>,
    multi_package: bool,
) -> Result<Vec<String>> {
    use crate::builder::build_args::{CargoArg, CargoPolicy, parse_cargo};
    if args.cargo_args.is_empty() {
        return Ok(Vec::new());
    }
    let policy = CargoPolicy {
        derived_features: derived.into_iter().collect(),
        multi_package,
    };
    let parsed = parse_cargo(&args.cargo_args, &policy)
        .map_err(|r| eyre::eyre!("--cargo-args for image `{image_id}`: {r}"))?;
    // `rmw-*` chooses the RMW, which `[system] rmw` / `[image] rmw` states.
    for a in &parsed {
        if let CargoArg::Features(fs) = a
            && let Some(f) = fs
                .iter()
                .find(|f| f.rsplit('/').next().is_some_and(|x| x.starts_with("rmw-")))
        {
            eyre::bail!(
                "--cargo-args for image `{image_id}`: `--features={f}` chooses the RMW, which \
                 the build derives from `rmw` in system.toml; set it there"
            );
        }
    }
    Ok(parsed.iter().map(|a| a.to_argv()).collect())
}

/// The cargo features the build chooses for an image itself, from its board
/// descriptor (its board features and platform feature) and its capability
/// features. `rmw-*` is refused separately, by name.
fn derived_cargo_features(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    capabilities: &[String],
) -> Vec<String> {
    let mut v = descriptor.board_features.clone();
    v.push(descriptor.platform_feature.clone());
    if let Some(f) = descriptor.platform_feature.strip_prefix("nros/") {
        v.push(f.to_string());
    }
    v.extend(capabilities.iter().cloned());
    v
}

/// An `@file` of arguments: one per line, split with POSIX quoting, blank
/// lines and `#` comments skipped. An `@file` cannot name another.
fn read_args_file(path: &Path, shown: &str) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| eyre::eyre!("--cmake-args=@{shown}: cannot read {}: {e}", path.display()))?;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words = crate::builder::build_args::split_posix(t)
            .map_err(|r| eyre::eyre!("{shown}:{}: {r}", n + 1))?;
        if let Some(w) = words.iter().find(|w| w.starts_with('@')) {
            eyre::bail!("{shown}:{}: `{w}`: an @file cannot name another", n + 1);
        }
        out.extend(words);
    }
    Ok(out)
}

/// colcon's space-separated `--cmake-args A B` is refused before clap runs,
/// with the user's own arguments shown in the `=` form (RFC-0117 Migration).
/// `argv` is the `nros` command line after the program name. `None` when
/// there is nothing to refuse.
pub fn refuse_space_separated_args(argv: &[String]) -> Option<String> {
    let at = argv.iter().position(|t| t == "build")?;
    let rest = &argv[at + 1..];
    let flag_at = rest
        .iter()
        .take_while(|t| *t != "--")
        .position(|t| t == "--cmake-args")?;
    let vals: Vec<&String> = rest[flag_at + 1..]
        .iter()
        .take_while(|t| *t != "--" && !(t.starts_with("--") || is_short_build_flag(t)))
        .collect();
    let shown: Vec<String> = vals.iter().map(|v| shell_quote(v)).collect();
    let rewrite = if shown.is_empty() {
        "--cmake-args=\"<args>\"".to_string()
    } else {
        format!("--cmake-args=\"{}\"", shown.join(" ").replace('"', "\\\""))
    };
    Some(format!(
        "nros build takes `--cmake-args=<args>`, with `=`: the space-separated \
         colcon form cannot tell a CMake argument from the next `nros build` flag.\n  \
         instead of: --cmake-args {}\n  write:      {rewrite}\n\
         One value may hold many arguments, and the flag may be repeated.",
        shown.join(" ")
    ))
}

/// A short flag `nros build` itself takes (`-j4`, `-v`), which ends a colcon
/// `--cmake-args` run.
fn is_short_build_flag(t: &str) -> bool {
    t == "-v" || t == "-h" || (t.starts_with("-j") && t[2..].bytes().all(|b| b.is_ascii_digit()))
}

/// Single-quote a word for the shell when it needs it.
fn shell_quote(w: &str) -> String {
    if !w.is_empty()
        && w.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_=./:,+@%".contains(&b))
    {
        w.to_string()
    } else {
        format!("'{}'", w.replace('\'', "'\\''"))
    }
}

/// colcon's package-selection flags, shared by `nros build` and `nros list`
/// so the two select the same set.
///
/// The selection narrows what the build CONTAINS — the generated cargo root's
/// member list and the generated CMake root's subdirectories. It does not
/// narrow which images exist: an image is declared by a bringup's
/// `system.toml`, which is a property of the workspace, not of the selection,
/// so `nros build linux --packages-select talker_pkg` still means the `linux`
/// image, built from a narrowed workspace.
// RFC-0087 D7 (phase-420 W7) brought the first two; RFC-0117 D4 (phase-526
// W3) the rest. The divergences from colcon are on `builder::discover::select`.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct SelectionArgs {
    /// Only these packages — no dependencies, no dependents.
    ///
    /// colcon's flag, with two differences: a name matching no package is an
    /// error, not a warning, and a selection that leaves out a package a
    /// selected one depends on is refused, since there is no install prefix
    /// for it to come from. That holds for every selection flag.
    #[arg(long, value_name = "PKG", num_args = 1.., add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::packages))]
    pub packages_select: Vec<String>,

    /// These packages and everything they depend on, transitively.
    ///
    /// The selection flags compose as an INTERSECTION, which is colcon's
    /// composition too: each deselects independently, so adding one can only
    /// ever narrow the set.
    #[arg(long, value_name = "PKG", num_args = 1.., add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::packages))]
    pub packages_up_to: Vec<String>,

    /// These packages and everything that depends on them, transitively.
    ///
    /// A package here that depends on a workspace package left out is refused,
    /// as for every selection flag; add `--packages-up-to` for its
    /// dependencies. A cargo member with no `package.xml` is refused here: its
    /// dependents name it only in their `Cargo.toml`, which the selection does
    /// not read.
    #[arg(long, value_name = "PKG", num_args = 1.., add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::packages))]
    pub packages_above: Vec<String>,

    /// Leave these packages out.
    #[arg(long, value_name = "PKG", num_args = 1.., add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::packages))]
    pub packages_skip: Vec<String>,

    /// `--base-paths`.
    #[command(flatten)]
    pub sources: BasePathsArgs,
}

/// `--base-paths`, colcon's flag, with ONE meaning on every verb that takes
/// it: `nros build`, `nros list`, `nros sync`, `nros dev ws providers`, and
/// `nros run`/`flash`/`monitor`, whose implicit build passes it on (RFC-0117
/// D4, RFC-0119 D4, phase-527 W2d). One struct, flattened into each, so the
/// flag cannot be spelled or documented two ways.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct BasePathsArgs {
    /// The workspace's source roots, relative to the workspace (default:
    /// `.`, plus `nros.toml` `package_paths`).
    ///
    /// They replace the workspace and its `package_paths`, and nothing else:
    /// the nano-ros packages and `NROS_PACKAGE_PATH` stay on the search path.
    /// As in colcon, the roots are peers searched recursively, their order
    /// does not matter, a path repeated or inside another counts once, and a
    /// package name found in two of them is an error. A path that does not
    /// exist is an error; one that holds no package is a warning.
    #[arg(long = "base-paths", value_name = "PATH", num_args = 1..)]
    pub base_paths: Vec<PathBuf>,
}

impl SelectionArgs {
    /// The selection [`discover::select`] applies.
    #[must_use]
    pub fn selection(&self) -> discover::Selection {
        discover::Selection {
            select: self.packages_select.clone(),
            up_to: self.packages_up_to.clone(),
            above: self.packages_above.clone(),
            skip: self.packages_skip.clone(),
        }
    }
}

/// The cargo command `nros build --check` runs in place of `cargo build`.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckTool {
    /// `cargo check`.
    Check,
    /// `cargo clippy`. Lint flags go after a second `--`:
    /// `nros build --check=clippy -- -- -D warnings`.
    Clippy,
}

impl CheckTool {
    fn verb(self) -> &'static str {
        match self {
            CheckTool::Check => "check",
            CheckTool::Clippy => "clippy",
        }
    }
}

/// `nros build --check`: swap the final `cargo build` of every plan for
/// `tool`, and refuse an image no cargo command drives.
///
/// One pass over the finished plans rather than a branch at each of the three
/// places a cargo handoff is assembled (generated entry, single-package leaf,
/// workspace member): every one of them starts its arguments with `build`,
/// so the rewrite is the same everywhere, and a fourth road gets it for free.
fn retarget_to_check(plans: &mut [ResolvedBuild], tool: CheckTool) -> Result<()> {
    for p in plans.iter_mut() {
        if p.driver != Driver::Cargo {
            eyre::bail!(
                "`--check` type-checks a cargo image, and `{}` is built by {},                  which has no check that is not a build. Run `nros build {}`                  without `--check`.",
                p.qualified,
                p.driver.program(),
                p.qualified
            );
        }
        let Some(hand) = p.handoff.as_mut() else {
            continue;
        };
        match hand.args.first() {
            Some(a) if a == "build" => hand.args[0] = tool.verb().into(),
            other => eyre::bail!(
                "`{}`: expected the cargo handoff to start with `build`, found                  {other:?} — the `--check` rewrite does not know this road",
                p.qualified
            ),
        }
    }
    Ok(())
}

/// One resolved build: what to say, and what to run.
#[derive(Debug, Clone)]
pub struct ResolvedBuild {
    /// `<bringup>:<image>`.
    pub qualified: String,
    /// nano-ros board id as authored.
    pub board: String,
    /// The board's platform token, resolved through the board catalog.
    pub platform: String,
    pub driver: Driver,
    /// The native command. `None` when stage 4 must run first and is not
    /// implemented for this driver yet.
    pub handoff: Option<Handoff>,
    /// The image's RMW, resolved the one way (RFC-0085 D2).
    ///
    /// The fact two derivations most easily disagree about: a west build reads
    /// `CONFIG_NROS_RMW_*` out of Kconfig, while `[image.*]` says `rmw`, and
    /// nothing made them agree. Exposed so `nros image-facts` can hand cmake
    /// the image's answer instead of cmake inferring its own.
    pub rmw: Option<String>,
    /// The entry package this image builds, when one was resolved.
    pub entry_package: Option<String>,
    /// phase-583 W2 -- the program the bringup's launch file names for this
    /// image's owned entry (`<node pkg="<entry>" exec="...">`), when it names
    /// exactly one; `nros run` takes it when no `--exec` is given.
    pub launch_exec: Option<String>,
    /// The rustc target triple the board pins, if any.
    pub target: Option<String>,
    /// The cargo profile the image declares, if any.
    pub profile: Option<String>,
    /// phase-481 W4 — where a CMAKE-driver workspace image builds,
    /// `build/<coord>/cmake`, from [`cmake_coordinate`]: the one derivation,
    /// handed to readers (`nros image-facts`, the fixture-row check) so none
    /// restates it. `None` for every other driver.
    pub cmake_build_dir: Option<String>,
    /// The capability axes the image's `system.toml` declares
    /// ([`declared_capabilities_for`]) — what codegen generates calls for.
    ///
    /// Issue 1261: a west build picks nros-c/nros-cpp's cargo features from
    /// `NROS_FEATURES` during `find_package(Zephyr)`, and a hand-written
    /// application had no way to learn them but restating them. Exposed so
    /// `nros image-facts` hands the module the image's answer.
    pub capabilities: Vec<String>,

    /// Issue 2400 — `[image.<id>] stack_floor_image`, the key the image's
    /// stack allowance is filed under. Handed to cmake by `nros image-facts`.
    pub stack_floor_image: Option<String>,
    /// RFC-0144 D2 -- the image's `link` statement (`None`: it states none).
    /// On a board with `[board.linux]`, the linked ELF is checked against it.
    pub link: Option<nros_orchestration_ir::link_mode::LinkMode>,
    /// RFC-0144 D3 -- the located sysroot of a dynamic image (`None` for a
    /// static one): its link's, and `nros run`'s qemu loader prefix (D4).
    pub sysroot: Option<crate::cmd::link_check::Sysroot>,

    /// Issue 2400 W5 — on the cargo road, whether the stack the board states
    /// is checked after cargo, and how ([`crate::cmd::stack_floor`]). Set by
    /// [`crate::cmd::stack_floor::arm`] once every plan is resolved.
    pub stack_floor: Option<crate::cmd::stack_floor::StackFloorStep>,
    /// Issue 2400 W2b — `[image.<id>] stack_floor = "raise"`: a measured floor
    /// above the stated stack rebuilds the image once at the floor instead of
    /// failing. Handed to cmake by `nros image-facts`.
    pub stack_floor_raise: bool,

    /// A configure that must run BEFORE the handoff, for drivers that need one.
    ///
    /// cmake is the only such driver: `cmake --build` on an unconfigured tree
    /// fails, and configure+build is two invocations at our 3.22 floor
    /// (`--workflow` is 3.25+). Stage 5 execs ONE command and cannot do both,
    /// so the configure belongs to generation — which is what it is: writing
    /// the build system next to the root that was just written.
    ///
    /// Kept on the plan rather than performed during planning so planning
    /// never RUNS a native tool and `--dry-run` can PRINT it. [`run`] performs it.
    pub configure: Option<Handoff>,

    /// Issue 2149 — the NuttX kernel configure + export a cargo-built NuttX
    /// image compiles and links against, run before [`Self::configure`]. The
    /// cmake road's board module provisions it; the cargo road had no such
    /// stage, so the board crate's C failed on `nuttx/config.h`.
    pub kernel: Option<Handoff>,

    /// Issue 2167 — on the cargo road, which root this image's entry builds
    /// from, and the `cargo clean -p` [`run`] performs first when the target
    /// dir was last built from a different one.
    pub entry_root: Option<crate::builder::materialize::EntryRoot>,

    /// phase-485 W3 (RFC-0104 D4) — what the finished build leaves to read
    /// for the project lock: the cargo roots it resolved and the build
    /// directories whose records say which sources it read.
    pub record: crate::orchestration::project_lock::BuildRecord,

    /// phase-517 W6 — where the build puts its artifact, recorded from the
    /// values the native command was given (target dir, triple, profile, bin;
    /// cmake binary dir + executable; west `-d`). `None` for a query and for
    /// package mode. Read by [`crate::cmd::build_next::next_steps`].
    pub output: Option<crate::cmd::build_next::BuildOutput>,
    /// phase-517 W6 — the board descriptor the image resolved to, for the
    /// follow-up command (`runner`, triple, platform). `None` for a query.
    pub descriptor: Option<crate::orchestration::board_descriptor::BoardDescriptor>,
    /// phase-528 W1 — the image's `[image.<id>.flash|console]` (over
    /// `[image_defaults]`'s) and its locator: the image rung of the RunPlan
    /// ladder ([`crate::cmd::run_plan`]).
    pub run_tables: crate::cmd::run_plan::ImageTables,
    /// `Some` when this plan builds ONE package of a workspace with no bringup,
    /// in a build directory of its own: the names it `<depend>`s on. A plan
    /// named here must finish first, and a failed one skips this plan under
    /// `--continue-on-error`. `None` for an image, whose unit is the image.
    pub package_depends: Option<Vec<String>>,
    /// phase-569 W3 — where this image's sizing descriptor lands
    /// (`<build_dir>/nros/sizing/<entry>.toml`), from the same directory and
    /// entry each road's writer is handed. `nros image show --derived` reads
    /// it. `None` where the road writes none, or the plan cannot name it.
    pub sizing_descriptor: Option<PathBuf>,
}

/// What a plan is FOR — issue 1716.
///
/// Planning a build GENERATES: stage 4 writes each image's entry package, its
/// settings file, the generated west application, the resolved model and the
/// sizing descriptor, and retires a stale generated root. That is the point of
/// stage 4, and `--dry-run` relies on it — "generate, then print instead of
/// run" is how the Zephyr fixture runner regenerates an application before
/// `ninja` (issue 1707). A QUERY must not: `nros image-facts` runs inside a
/// Zephyr configure, after cmake has read the very application stage 4
/// rewrites, and its answer (board, platform, driver, rmw, entry, triple,
/// profile) is fixed by stage 3 anyway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Planning {
    /// Stages 1–4 — `nros build` (with or without `--dry-run`),
    /// `nros materialize`.
    Generate,
    /// Stages 1–3 — identify every image and stop. Writes nothing, deletes
    /// nothing; the plans carry no handoff and no configure.
    Query,
    /// [`Planning::Query`] that ALSO runs stage 3's toolchain preflight and
    /// stops right after it — the configure stamp's question "would this
    /// skipped image's preflight pass now?" (phase-530 W1, Ruling R19). Writes
    /// nothing, takes no census, generates nothing.
    Preflight,
}

/// Stages 1-4: everything up to the handoff, which runs NOTHING — no native
/// tool is spawned and nothing is exec'd.
///
/// It is NOT free of side effects, and this comment said it was until issue
/// 1716: stage 4 writes every planned image's generated files (and stage 3.5
/// its resolved model) — the generation `--dry-run` deliberately keeps. For an
/// answer with no writes at all, use [`plan_query`].
///
/// Separated from [`run`] so the composition is testable without a built
/// binary and without exec'ing anything. That separation is also why
/// `--dry-run` is trivially correct rather than a second code path.
pub fn plan_builds(args: &Args) -> Result<Vec<ResolvedBuild>> {
    plan_builds_with(args, StaleModel::Refuse)
}

/// [`plan_builds`] with the model door's policy for a stale model (issue
/// 2350): a dry run's front door passes what its implicit configure answered
/// ([`StaleModel::for_dry_run`]); everything else plans through
/// [`plan_builds`], which refuses.
pub fn plan_builds_with(args: &Args, stale: StaleModel) -> Result<Vec<ResolvedBuild>> {
    take_refused_consumers();
    plan_for(args, Planning::Generate, stale)
}

thread_local! {
    /// #7622 -- the images `--all` left out of this plan because the model
    /// they launch was refused by its producer, each as `` `<image>`: <the
    /// refusal> ``. `nros build` builds the rest and then fails naming them.
    static REFUSED_CONSUMERS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Take (and clear) the images the last plan's `--all` left out because
/// their model was refused (see [`REFUSED_CONSUMERS`]).
pub fn take_refused_consumers() -> Vec<String> {
    REFUSED_CONSUMERS.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// #7622 -- the refusal of workspace image `qual`'s model, when its producer
/// refused it (a refused-resolve marker on the model). `None` for a model
/// that is merely stale or absent: those are the model door's to judge, as
/// before.
fn refused_model_of(root: &Path, qual: &str) -> Option<crate::model_gate::Refusal> {
    let (dir, rel) = workspace_image_model(root, qual).ok().flatten()?;
    match crate::model_gate::open_with(&dir, &rel, StaleModel::Refuse) {
        Err(r @ crate::model_gate::Refusal::Refused { .. }) => Some(r),
        _ => None,
    }
}

/// Stages 1–3 only: every image identified exactly as [`plan_builds`]
/// identifies it, and NOTHING written, generated, resolved to disk or retired
/// (issue 1716). Each plan's `handoff` and `configure` are `None` — a query
/// names the image, it does not say how to build it.
///
/// The one caller is `nros image-facts`, which a Zephyr configure runs; see
/// [`Planning`] for why it must not regenerate what that configure just read.
pub fn plan_query(args: &Args) -> Result<Vec<ResolvedBuild>> {
    plan_for(args, Planning::Query, StaleModel::Refuse)
}

/// Stages 1–3 with the toolchain preflight, writing nothing ([`Planning::Preflight`]).
/// `Err` carrying a [`crate::builder::preflight::PreflightRefusal`] is a
/// refusal; `Ok` means every selected image's preflight passes.
pub(crate) fn preflight_query(args: &Args) -> Result<()> {
    plan_for(args, Planning::Preflight, StaleModel::Refuse).map(|_| ())
}

fn plan_for(args: &Args, planning: Planning, stale: StaleModel) -> Result<Vec<ResolvedBuild>> {
    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    // ABSOLUTE from here on. `--workspace .` is an ordinary invocation — the
    // fixture driver cd's into the workspace and passes exactly that — and
    // every generated file computes paths RELATIVE to this root against the
    // nano-ros checkout and the user's packages. `relative_or_err` needs two
    // absolute paths and correctly refuses otherwise, so a relative root
    // surfaced as "cannot express /abs/packages/api/nros relative to
    // ./build/posix-zenoh/linux_entry" — an error about the wrong thing.
    //
    // `canonicalize` rather than `absolute`: symlinked checkouts are normal
    // here, and two spellings of one directory would produce two different
    // relative paths in generated files that are supposed to be byte-identical.
    let root = std::fs::canonicalize(&root)
        .wrap_err_with(|| format!("resolving workspace root {}", root.display()))?;
    // The source roots `--base-paths` names; empty means the workspace's own
    // layout. Every package lookup below reads it (issue 3121).
    let base_paths: &[PathBuf] = &args.selection.sources.base_paths;

    // phase-517 W6 — `--board` is a way of NAMING an image, so it is resolved
    // to one here and the rest of planning sees exactly `nros build <image>`.
    if let Some(want) = &args.board {
        if let Some(why) = crate::cmd::build_next::refuse_board_with(&args.images, args.all) {
            eyre::bail!("{why}");
        }
        let nros_root =
            crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
        let image = crate::cmd::build_next::images_for_board(&root, nros_root.as_deref(), want)?;
        eprintln!("nros build: --board {want} selects `{image}`");
        let mut named = args.clone();
        named.board = None;
        named.images = vec![image];
        named.workspace = Some(root);
        return plan_for(&named, planning, stale);
    }

    // phase-445 W4b (RFC-0098 D1) — a single-package example is a workspace of
    // one: its own `Cargo.toml` is the cargo root, and its settings come from
    // `build/<image>/nros-cargo.toml`. Decided before discovery, because the
    // workspace road below would treat the package's own `[workspace]` marker
    // as a root build file to retire (D9) and generate an entry it does not need.
    if let Some(plans) = plan_single_package(args, &root, planning, stale)? {
        return Ok(plans);
    }
    // Issues 1296/1308 — and its C/C++ twin: the leaf's OWN `CMakeLists.txt`.
    if let Some(plans) = plan_single_package_cmake(args, &root, planning)? {
        return Ok(plans);
    }

    // ---- stage 1 --------------------------------------------------------
    let members = discover::cargo_members_or_walk(&root);
    let found = discover_sources(args, &root, &members)?;
    for w in &found.warnings {
        eprintln!("nros build: warning: {w}");
    }
    if found.packages.is_empty() {
        eyre::bail!(
            "no packages under {} - is this a workspace root? A workspace has \
             packages carrying `package.xml`, or a `[workspace] members` list.",
            root.display()
        );
    }

    // ---- stage 2 --------------------------------------------------------
    // Images come from the FULL workspace, before any selection: an image is
    // declared by a bringup's `system.toml` and is a property of the workspace,
    // exactly as the generated cargo root's member list is. A selection that
    // happened to drop a bringup package must not make its images cease to
    // exist — that would answer `--packages-select` with "this workspace
    // declares no `[image.*]`", an error about the wrong thing.
    let bringups = collect_images(&found.packages)?;
    // Every bringup directory — where a workspace ENTRY's board is stated
    // (`leaf_system::for_entry`, phase-445 W5), and so where the entry
    // classification below reads it.
    let bringup_dirs: Vec<PathBuf> = bringups.iter().map(|(_, d, _)| d.clone()).collect();

    // ---- stage 1b — the selection verbs (RFC-0087 D7, phase-420 W7) -----
    //
    // Filters the topological order stage 1 already computed; it does not sort
    // again. `all_packages` keeps the unnarrowed set, because
    // `check_declared_depends` walks the whole tree itself and would read a
    // deliberately-dropped package as an unresolved `<depend>`.
    let all_packages = found.packages.clone();
    let found =
        discover::select(&found, &args.selection.selection()).map_err(|e| eyre::eyre!("{e}"))?;
    // RFC-0119 D3 (phase-527 W2) — a runner or command package is a host
    // tool: it is built on its own for the host ([`plan_host_tools`]) and is
    // never a member of an image's generated root, so image planning sees the
    // workspace without it.
    let selected_host_tools = !found.host.is_empty();
    let found = found.without_host();
    // A selection that keeps nothing but host tools asks for no image:
    // `nros build --packages-select <command package>` builds that package
    // alone, as the refusal for an unbuilt command tells the user to run.
    if selected_host_tools && found.packages.is_empty() {
        return Ok(Vec::new());
    }

    let requested: Vec<String> = if args.all {
        plan::all_images(&bringups)
            .into_iter()
            .map(|(b, _, i, _)| plan::qualified(&b, &i))
            .collect()
    } else if args.images.is_empty()
        && let [node] = args.selection.packages_up_to.as_slice()
        && plan::resolve(&bringups, &[]).is_err()
    {
        // RFC-0121 D5 — `--packages-up-to <node>` with no image named, in a
        // workspace whose images need one: the node rung names it, through
        // the resolver every target verb uses. Only where the bare build
        // would have refused, so no build that resolves today changes; a
        // node no rung answers alone falls through to that refusal.
        let components = bringup_components(&bringups)?;
        match plan::name_target(&bringups, &components, Some(node)) {
            Ok((Some(q), rung @ plan::TargetRung::Node { .. })) => {
                eprintln!(
                    "nros build: --packages-up-to {node} selects `{q}` ({})",
                    rung.describe()
                );
                vec![q]
            }
            _ => Vec::new(),
        }
    } else {
        args.images.clone()
    };
    // RFC-0065 D1 / RFC-0098 D9 (phase-445 W5) — package mode, decided HERE,
    // before stage 2: a workspace with no bringup declares no image, so
    // `plan::resolve` would refuse it ("declares no `[image.*]`") before the
    // package-mode branch below could ever be reached. Only when nothing was
    // asked for by name, and only for a directory of packages: a root that is
    // itself a package is a single-package example, whose `system.toml` image
    // is the unit (RFC-0098 D3).
    let package_mode = args.images.is_empty()
        && !args.all
        && !nros_orchestration_ir::leaf_system::is_package_dir(&root)
        && !all_packages.iter().any(|p| is_bringup_dir(&p.dir));
    if !package_mode {
        refuse_image_mode_flags(args, "a workspace with images")?;
    }
    let resolved = if package_mode {
        Vec::new()
    } else {
        plan::resolve(&bringups, &requested).map_err(|e| eyre::eyre!("{e}"))?
    };
    // RFC-0117 D7: `--profile=` replaces each image's `profile` for this
    // build, before anything reads it, so every reader sees one answer.
    let resolved: Vec<_> = resolved
        .into_iter()
        .map(|(b, d, id, mut img)| {
            if let Some(p) = &args.profile {
                img.profile = Some(p.clone());
            }
            (b, d, id, img)
        })
        .collect();

    // The driver is chosen by the board's PLATFORM, never by its name - a
    // Zephyr board is spelled `native_sim/native/64`, which says nothing about
    // being Zephyr. Resolving it needs the board catalog, which lives in a
    // nano-ros checkout, NOT in the user's workspace.
    //
    // phase-447 A2 (RFC-0099 D3) — the ladder moved to
    // `orchestration::nano_ros_root`, and gained a fourth rung LAST: this
    // toolchain's own `share/nano-ros`. Before it, all three rungs were a
    // CHECKOUT, so a released `nros` reached the bail below on the first
    // release ever cut.
    let nano_ros_root =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
    // phase-398 W3 — every `<depend>` resolves, or the build stops.
    //
    // Runs once per invocation, before anything is generated, because an
    // undeclared prerequisite is cheapest to report before a toolchain is
    // touched (RFC-0065 D2's reasoning, applied to dependencies).
    check_declared_depends(&root, base_paths, &all_packages, nano_ros_root.as_deref())?;
    // RFC-0094 D3 / phase-439 W3 — a package that PARTICIPATES (carries a build
    // file) must carry the file its declared `<build_type>` needs.
    //
    // Reported here for the same reason as the line above: before a toolchain is
    // touched, naming every offender at once. And loudly, because the pre-W3
    // behaviour was a SILENT skip — the site routed the package by whichever
    // build file it happened to have and never read the declaration, so a
    // `<build_type>nros_cargo</build_type>` over a directory with only a
    // `CMakeLists.txt` built as cmake and looked correct.
    crate::routing::check_declarations(&all_packages).map_err(|e| eyre::eyre!("{e}"))?;

    // RFC-0065 D1 / RFC-0098 D9 (phase-445 W5) — a workspace with NO bringup
    // builds like colcon: every package, in dependency order, each with its own
    // driver and its own `build/<pkg>/`. There is no image to resolve (an image
    // is declared by a bringup) — which is what `nros build` said to
    // `examples/templates/{local-msg-package,workspace-shadowing}` until their
    // hand-written roots, the only thing that built them, were deleted. After
    // the dependency and declaration preflights above, which hold for either
    // mode.
    if package_mode {
        // Issue 1716 — a bringup-less workspace declares no image, so a query
        // has nothing to name; `plan_packages` would WRITE each package's
        // generated cmake root to answer a question nobody asked.
        if planning != Planning::Generate {
            return Ok(Vec::new());
        }
        return plan_packages(
            &root,
            &found,
            args,
            nano_ros_root.as_deref(),
            selected_host_tools,
            stale,
        );
    }

    // The workspace's OWN packages can carry board descriptors, so a board is
    // declared where everything else about this workspace is declared.
    let pkg_dirs: Vec<PathBuf> = found.packages.iter().map(|p| p.dir.clone()).collect();
    let catalog = match &nano_ros_root {
        Some(r) => {
            crate::orchestration::board_descriptor::BoardCatalog::load_with_packages(r, &pkg_dirs)
                .map_err(|e| eyre::eyre!("loading board descriptors from {}: {e}", r.display()))?
        }
        None => eyre::bail!("{}", crate::orchestration::nano_ros_root::not_found_help()),
    };

    // Does the package graph cross languages? A CMakeLists is the signal — but
    // NOT the one a framework entry carries.
    //
    // phase-383 W8.a: `nano-ros-rt-eval` is pure Rust and holds exactly one
    // CMakeLists, `src/zephyr_entry/CMakeLists.txt`, which belongs to WEST.
    // Counting it routed every native image through cmake, which would have
    // failed on a workspace with no C or C++ in it at all. A framework entry's
    // build file is its framework's, not evidence about the graph.
    let framework_entries = framework_entry_dirs(&found, &catalog, &bringup_dirs);
    let ws_non_rust: Vec<&str> = found
        .packages
        .iter()
        .filter(|p| !framework_entries.contains(&p.dir))
        // RFC-0094 D3 (phase-439 W3) — the package's DECLARED build type, not
        // the presence of a `CMakeLists.txt`. The two differ for a package that
        // carries both build files: a Rust node whose `CMakeLists.txt` registers
        // it with the workspace's cmake build is cmake-driven and says so, while
        // a crate with a C harness beside it is not, and file presence cannot
        // tell them apart. This is the same refinement W8.a made for framework
        // entries ("a framework entry's build file is its framework's, not
        // evidence about the graph"), reached from the declaration instead of
        // from a second directory probe.
        //
        // And not an interface package: a ROS message package's stock ament
        // `CMakeLists.txt` is colcon's, never configured here (issue 0862), so
        // it is no evidence of C/C++ in the graph. Without this a Rust image
        // beside one took the cmake road and its root had nothing to add.
        .filter(|p| crate::routing::cmake_node(p))
        .map(|p| p.name.as_str())
        .collect();

    // Does THIS IMAGE's graph cross languages? Not the workspace's.
    //
    // `examples/workspaces/safety` is the case the workspace-wide answer got
    // wrong: it holds C, C++ AND Rust node packages against one bringup, so
    // `has_non_rust` was true for every image and the two Rust images were
    // emitted as `nano_ros_add_executable` calls. That failed one layer down,
    // in the typed-entry codegen, with the Rust package named:
    //
    //     typed entry: launch node pkg `rust_safety_listener_pkg` exec
    //     `safe_listener` has no matching component in nros-metadata.json
    //
    // — correct, and about the wrong thing. It is the same refinement W8.a
    // already made once for framework entries ("a framework entry's build file
    // is its framework's, not evidence about the graph"), taken one level
    // finer: a C package the image never links is not evidence either.
    //
    // Evidence, not assumption: an image whose launch names NO known package
    // (unreadable file, `<include>`-only, a pkg outside this workspace) falls
    // back to the workspace answer rather than guessing Rust, because guessing
    // wrong toward cargo drops the C half of a graph silently, while guessing
    // wrong toward cmake fails loudly at configure.
    let image_has_non_rust = |image: &crate::orchestration::image::ImageBlock,
                              bringup_dir: &std::path::Path| {
        let pkgs = crate::orchestration::image::launch_node_pkgs(image, bringup_dir);
        let known: Vec<&String> = pkgs
            .iter()
            .filter(|n| found.packages.iter().any(|p| &p.name == *n))
            .collect();
        if known.is_empty() {
            return !ws_non_rust.is_empty();
        }
        known.iter().any(|n| ws_non_rust.contains(&n.as_str()))
    };

    // W4.b / phase-530 W3 — every image of `bringup` that lands on cmake
    // coordinate `coord`: the entries one generated root declares, and the
    // images one shared configure's union resolve covers. One predicate, so
    // the root and the resolve cannot disagree about who shares a configure.
    let coordinate_members = |bringup: &str, coord: &str| -> Vec<CoordinateMember> {
        members_on_coordinate(
            plan::all_images(&bringups),
            bringup,
            coord,
            |(b, bd, id, img)| {
                let d = crate::orchestration::image::resolve_image_board(&catalog, "", img).ok()?;
                (plan::driver_for_board(
                    d.platform.kebab(),
                    d.entry_kind,
                    d.cmake_links_image(),
                    image_has_non_rust(img, bd),
                ) == Ok(Driver::CMake))
                .then(|| cmake_coordinate(d.platform.kebab(), img, b, id, bd))
            },
        )
    };

    // issue 1582 — before ANY image is generated, and over EVERY image the
    // workspace declares rather than the ones requested: building one image is
    // enough to overwrite another's generated output, so the refusal cannot
    // wait for the second to be asked for. An image whose board or road does
    // not resolve claims nothing here; building it fails on its own terms.
    let claims: Vec<(String, Vec<PathBuf>)> = plan::all_images(&bringups)
        .into_iter()
        .filter_map(|(b, bd, id, img)| {
            let d = crate::orchestration::image::resolve_image_board(&catalog, &id, &img).ok()?;
            let platform = d.platform.kebab().to_string();
            let driver = plan::driver_for_board(
                &platform,
                d.entry_kind,
                d.cmake_links_image(),
                image_has_non_rust(&img, &bd),
            )
            .ok()?;
            Some((
                plan::qualified(&b, &id),
                generated_outputs(&root, base_paths, &id, &img, &platform, driver, &b, &bd),
            ))
        })
        .collect();
    if let Some(msg) = generated_output_collision_message(&generated_output_collisions(&claims)) {
        eyre::bail!("{msg}");
    }

    // GitHub #6760.
    let burst_images: BTreeSet<(String, String)> = resolved
        .iter()
        .map(|(b, _, id, _)| (b.clone(), id.clone()))
        .collect();
    let mut out = Vec::new();
    // phase-530 W3 -- each shared cmake configure's union, by
    // `SharedConfigure`, so it is composed once per plan.
    let mut coordinate_unions = CoordinateUnions::default();
    // Issue 2386 — the images whose census this plan has taken, so a shared
    // cmake configure's members are taken once however many were asked for.
    let mut census_taken: BTreeSet<String> = BTreeSet::new();
    // Issue #5456 -- the `--all` images left out because their board does not
    // build on the selected Zephyr line, each with its reason.
    let mut off_line: Vec<String> = Vec::new();
    for (bringup, bringup_dir, image_id, image) in resolved {
        let qual = plan::qualified(&bringup, &image_id);
        // #7622 -- under `--all`, an image whose model its producer refused
        // does not stop the images beside it: configure already carries on
        // past the refusal and leaves every other image current, so the
        // build builds them and fails at the end naming this one. Named on
        // its own (`nros build <image>`), it still fails here, at once.
        if args.all
            && let Some(refusal) = refused_model_of(&root, &qual)
        {
            eprintln!(
                "nros build: --all builds `{qual}` last of all: its model was refused, so it is \
                 reported at the end"
            );
            REFUSED_CONSUMERS.with(|r| r.borrow_mut().push(format!("`{qual}`: {refusal}")));
            continue;
        }
        let want_entry = crate::builder::entry::package_name(&image_id);
        // A `launch` that names no file is a typo, and W9.a wrote three of
        // them as PROSE fragments that survived two waves because nothing
        // built from the declarations. Caught here, against the bringup, with
        // the available names in the message.
        crate::orchestration::image::validate_image_launch(&image_id, &image, &bringup_dir)
            .map_err(|e| eyre::eyre!("{e}"))?;
        // Issue 2409 — a workspace's `generated/` holds ONE edition's message
        // crates, and an image of another edition would build with that
        // edition's runtime features over them (issue 2260's silent
        // no-delivery). Refused before anything is generated.
        if let Some(msg) = workspace_edition_mismatch(
            &qual,
            image.ros_edition.as_deref(),
            crate::cmd::ws::generated_edition(&root.join("generated")),
        ) {
            eyre::bail!("{msg}");
        }
        let descriptor =
            crate::orchestration::image::resolve_image_board(&catalog, &image_id, &image)
                .map_err(|e| eyre::eyre!("{e}"))?;
        // Issue #5456 -- `--all` names every image the SELECTED Zephyr line
        // can build. A board's `[board.zephyr] lines` say which lines it
        // builds on, so an image whose board does not list an exported
        // NROS_ZEPHYR_VERSION is not one of them: it is left out, with its
        // reason, rather than refusing every other image of the workspace
        // (a 3.7-only board in `examples/workspaces/cpp` stopped every 4.4
        // setup). An image NAMED on a line its board lacks is still refused
        // below.
        if args.all
            && descriptor.platform.kebab() == "zephyr"
            && let Err(why) =
                board_zephyr_line(std::env::var("NROS_ZEPHYR_VERSION").ok(), descriptor)
        {
            eprintln!("nros build: --all leaves out `{qual}`: {why}");
            off_line.push(format!("`{qual}`: {why}"));
            continue;
        }
        // RFC-0144 D3 -- a dynamic image's sysroot, from the bringup's
        // `[sources]`, its env, or a refusal naming both. Located once: the
        // link on either road and `nros run`'s loader prefix read this one.
        let image_sysroot = match nano_ros_root.as_deref() {
            Some(nr) => {
                crate::cmd::link_check::dynamic_sysroot(descriptor, image.link, nr, &bringup_dir)
                    .map_err(|e| eyre::eyre!("`{image_id}`: {e}"))?
            }
            None => None,
        };
        // RFC-0111 D3 / RFC-0112 D5 (phase-562 W2/W8) — the image's
        // `framework` against its board, for EVERY image and before anything
        // is generated, so `framework = "zephyr"` (or one the board does not
        // boot) is refused whatever road the image would take.
        let board_name = image.board.as_deref().unwrap_or_default();
        // RFC-0135 D8 (phase-577 W6) -- from here to stage 3, every check that
        // compares the image with its board ADDS its verdict to `compat`
        // instead of stopping at the first, so switching an image to a board
        // that cannot take it prints every reason in one run, before anything
        // is generated. Each check stays the authority for its own fact.
        let mut compat = crate::compat::Incompatible::new(
            &image_id,
            board_name,
            descriptor.source_file(nano_ros_root.as_deref()).as_deref(),
        );
        compat.collect(
            crate::diag::Diag::ImageFrameworkRefused,
            descriptor
                .image_framework(board_name, image.framework.as_deref())
                .map_err(|e| {
                    // RFC-0129 D7 -- at the image's line, and the board's.
                    crate::fix::framework_refusal(
                        &crate::fix::workspace_files(&root, base_paths),
                        &image_id,
                        board_name,
                        descriptor.source_file(nano_ros_root.as_deref()).as_deref(),
                        &format!("`{qual}` cannot be built: {e}"),
                    )
                    .report()
                }),
        );
        let platform = descriptor.platform.kebab().to_string();
        // Issue 2629 — refused on every road, not only the west one that
        // passes them: an image's FVP model parameters on a board that is no
        // FVP would otherwise be silently dropped.
        fvp_extra_flags_configure_arg(descriptor, &image, &image_id)
            .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
        // phase-463 W7 / RFC-0078 amendment 2026-10-07 — a HOST WCET profile
        // (`host-<arch>-<profile>`, what `$NROS_PROFILE_OUT` measures) is a fact
        // about the build host, never about a target's CPU. Only the native
        // image may select one; the bake of any other refuses, here, before
        // anything is generated. An unreadable `system.toml` is left to the
        // code whose job it is to report it.
        if let Ok(raw) = nros_system_include::read_to_string(bringup_dir.join("system.toml"))
            && let Ok(mut sys) =
                toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
        {
            // RFC-0109 D4 (phase-514 W2) — the board network files first.
            sys.fold_os_config(&bringup_dir)
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
            sys.wcet_profile_for_image(&image_id, &platform)
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
            // #6305 -- the timing profile it selects: one that names no
            // profile, cannot be believed, or is another board's.
            crate::orchestration::image_facts::timing_profile(
                &sys,
                Some(&image_id),
                sys.image_for(&image_id)
                    .and_then(|img| img.board)
                    .as_deref(),
            )
            .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
            // RFC-0103 D10b (phase-497 W1) — the address against its network.
            compat.collect(
                crate::diag::Diag::LinkNotOnBoard,
                sys.validate_image_networks()
                    .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}")),
            );
            // RFC-0136 D2 -- the alternatives groups, before the collision
            // check below trusts them.
            sys.validate_image_alternatives()
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
            // GitHub #7693 -- a backend from the image or `[system] rmw`;
            // neither is a refusal naming the image, never a guessed default.
            sys.rmw_for_image(&image_id)
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
            // RFC-0140 D10 (phase-581 W15) — an image whose board has no
            // process environment does not read the shell's variables: say
            // so, once per variable, for every RESPECT row the shell sets.
            if matches!(planning, Planning::Generate) && !descriptor.has_process_env() {
                use crate::env_build_note::{Stated, notes, print_once};
                let stated = |k: &str| -> Option<Stated<'static>> {
                    let (key, value) = match k {
                        "domain_id" => (
                            "domain_id",
                            Some(image.domain_id.unwrap_or(sys.system.domain_id).to_string()),
                        ),
                        "locator" => (
                            "locator",
                            image.locator.clone().or_else(|| sys.system.locator.clone()),
                        ),
                        "rmw" => (
                            "rmw",
                            image
                                .rmw
                                .clone()
                                .or_else(|| sys.system.stated_rmw().map(str::to_string)),
                        ),
                        _ => return None,
                    };
                    Some(Stated { key, value })
                };
                let lines = notes(
                    &image_id,
                    image.board.as_deref().unwrap_or_default(),
                    &|n| std::env::var(n).ok(),
                    &stated,
                );
                print_once(&qual, &lines);
            }
        }
        let board = image.board.clone().unwrap_or_default();
        // RFC-0103 D10 (phase-497 W2) — this image's network, resolved by the
        // one resolver over EVERY image of its bringup, so a duplicate address
        // or MAC on a shared network is refused before anything is built.
        let image_net = compat
            .collect(
                crate::diag::Diag::LinkNotOnBoard,
                workspace_image_net(&catalog, &bringup_dir, &image_id, nano_ros_root.as_deref())
                    .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}")),
            )
            .flatten();
        // phase-560 W9.d -- an endpoint on a link the RMW's port has no arm
        // for on this platform is refused here, not at the final link.
        compat.collect(
            crate::diag::Diag::LinkNotOnBoard,
            check_image_link_arms(
                &image_id,
                &board,
                &platform,
                image.rmw.as_deref().unwrap_or("zenoh"),
                image.locator.as_deref(),
                &bringup_dir,
                nano_ros_root.as_deref(),
            )
            .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}")),
        );
        compat_board_rows(
            &mut compat,
            &image_id,
            &board,
            descriptor,
            image.rmw.as_deref(),
            image.link_kind(),
            &root,
            nano_ros_root.as_deref(),
        );
        // A refusal here is RFC-0065 D3's third outcome, not an internal error:
        // the board and the language mix together name a combination nano-ros
        // has no road for, and the message says which. Bailing beats answering
        // with a road that would fail one stage later for a reason about a tool
        // rather than about the image.
        let driver = compat.collect(
            crate::diag::Diag::BoardNoBuildRoad,
            plan::driver_for_board(
                &platform,
                descriptor.entry_kind,
                descriptor.cmake_links_image(),
                image_has_non_rust(&image, &bringup_dir),
            )
            .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}")),
        );
        if let Some(driver) = driver {
            let sizing = sizing_descriptor_at(&SizingAt {
                driver,
                root: &root,
                platform: &platform,
                image: &image,
                bringup: &bringup,
                bringup_dir: &bringup_dir,
                image_id: &image_id,
                entry: &want_entry,
                rust_only: !image_has_non_rust(&image, &bringup_dir),
                resolved_dir: None,
                output: None,
            });
            compat_memory(&mut compat, &board, descriptor, sizing.as_deref());
        }

        // The Zephyr line comes from the board: an exported
        // NROS_ZEPHYR_VERSION naming a line the board does not build on is
        // refused here, before any workspace is resolved against it.
        if platform == "zephyr" {
            board_zephyr_line(std::env::var("NROS_ZEPHYR_VERSION").ok(), descriptor)
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
        }

        // ---- stage 3 ----------------------------------------------------
        // Before anything is generated or compiled: a missing prerequisite
        // fails HERE, naming the command that fixes it (RFC-0065 D2). Not for
        // a query (issue 2180): it compiles nothing, and its caller is a
        // configure that already has its toolchain.
        let mut missing = if planning != Planning::Query {
            crate::builder::preflight::check(descriptor, &root, nano_ros_root.as_deref())
        } else {
            Vec::new()
        };
        // Issue 2151 — a Rust image on Zephyr compiles for the triple
        // zephyr-lang-rust picks and runs bindgen, neither of which a C image
        // needs.
        if planning != Planning::Query
            && platform == "zephyr"
            && !image_has_non_rust(&image, &bringup_dir)
        {
            let index = nano_ros_root.as_deref().and_then(|r| {
                crate::orchestration::sdk_index::SdkIndex::load(&r.join("nros-sdk-index.toml")).ok()
            });
            missing.extend(crate::builder::preflight::check_zephyr_rust(
                descriptor,
                &root,
                nano_ros_root.as_deref(),
                |keys| {
                    index
                        .as_ref()
                        .map(|i| crate::cmd::setup::missing_prereqs(i, keys))
                        .unwrap_or_default()
                },
            ));
            // Issue 2358 — the module a Rust image compiles through, refused
            // here by name rather than as a Kconfig warning inside west.
            let zbase = zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor);
            missing.extend(crate::builder::preflight::check_zephyr_lang_rust(
                descriptor,
                zbase.as_deref(),
                &zephyr_runtime_remedy(descriptor, zbase.as_deref()),
            ));
        }
        // Issue 2312 — a C/C++ image on an embedded Zephyr triple builds its
        // runtime on the pinned nightly; refuse before cmake when that is
        // missing, rather than meeting rustup's auto-install inside it.
        if planning != Planning::Query
            && platform == "zephyr"
            && image_has_non_rust(&image, &bringup_dir)
        {
            missing.extend(crate::builder::preflight::check_zephyr_runtime(
                descriptor,
                &root,
                nano_ros_root.as_deref(),
                &zephyr_runtime_remedy(
                    descriptor,
                    zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor).as_deref(),
                ),
            ));
        }
        // Every verdict from the board checks above and the toolchain's, as
        // one report (RFC-0135 D8). Only missing tools: the preflight's own
        // refusal, unchanged, since `nros configure` treats that as a refusal
        // of this host rather than of the image.
        compat.missing(missing);
        compat.into_result()?;
        let driver = driver.expect("a driver that did not resolve is a reason, returned above");
        // Issue 2909 -- the preflight QUERY must answer for Zephyr's absence
        // too. A full plan refuses it at stage 4 (`ZephyrAbsent`, the west
        // command), so `nros configure` skips the image with a stamp; the
        // re-check of that stamp (Ruling R19) runs only stages 1-3, which
        // passed without a Zephyr, read "toolchain now present", and staled
        // the stamp on every run.
        if planning == Planning::Preflight
            && driver == Driver::West
            && zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor).is_none()
        {
            return Err(crate::builder::preflight::ZephyrAbsent(format!(
                "no Zephyr found, so `west build` cannot be run for `{image_id}`"
            ))
            .into());
        }
        crate::cmd::setup::expose_store_tools(descriptor, nano_ros_root.as_deref());

        // phase-581 W3 (RFC-0140 D5/D6) — the catalog configure wrote holds
        // the out-of-tree packages' knobs; an image states one only for a
        // package it links (its rmw, board or platform).
        let pkg_catalog = crate::knob_catalog::load_written(&root);
        if let Some(cat) = &pkg_catalog {
            crate::knob_catalog::refuse_unlinked_package_knobs(
                cat,
                &image_id,
                image.knobs.0.keys(),
                &crate::knob_catalog::linked_owners(
                    image.rmw.as_deref(),
                    Some(board.as_str()),
                    Some(descriptor.platform.kebab()),
                    nano_ros_root.as_deref(),
                ),
            )?;
        }

        // Issue 1716 — a QUERY stops here. Everything it answers is fixed by
        // now (the push below reads only the image, its board descriptor and
        // its driver), and everything after this line WRITES: the resolved
        // model (3.5), then the generated entry, settings file, west
        // application and sizing descriptor, and the retirement of a stale
        // generated root (4).
        if planning != Planning::Generate {
            let query_sizing = sizing_descriptor_at(&SizingAt {
                driver,
                root: &root,
                platform: &platform,
                image: &image,
                bringup: &bringup,
                bringup_dir: &bringup_dir,
                image_id: &image_id,
                entry: &want_entry,
                rust_only: !image_has_non_rust(&image, &bringup_dir),
                resolved_dir: None,
                output: None,
            });
            out.push(ResolvedBuild {
                kernel: None,
                configure: None,
                entry_root: None,
                cmake_build_dir: cmake_build_dir_for(
                    driver,
                    &platform,
                    &image,
                    &bringup,
                    &image_id,
                    &bringup_dir,
                ),
                qualified: qual,
                board,
                platform,
                driver,
                handoff: None,
                rmw: image.rmw.clone(),
                entry_package: Some(want_entry.clone()),
                launch_exec: None,
                target: descriptor.target.clone(),
                profile: image.profile.clone(),
                record: Default::default(),
                capabilities: owned_caps(&bringup_dir, Some(&image_id)),
                stack_floor_image: image.stack_floor_image.clone(),
                link: image.link,
                sysroot: image_sysroot.clone(),
                stack_floor: None,
                stack_floor_raise: image.stack_floor
                    == Some(crate::orchestration::image::StackFloorMode::Raise),
                output: None,
                descriptor: None,
                run_tables: Default::default(),
                sizing_descriptor: query_sizing,
                package_depends: None,
            });
            continue;
        }

        // ---- stage 3.4 — the census a CROSS image will be checked against --
        //
        // Issue 2137 — `nros build` is the orchestrator, so it takes the
        // census itself, before anything in this image is generated (stage
        // 3.5 reads it for the callback slots) and before the check that
        // reads it (stage 4 on the cargo/west-Rust roads, the configure on
        // the cmake road). Until this, only the fixture pre-pass took one,
        // so the documented user flow — `nros sync && nros build` — refused
        // every cross image whose model folds in a contract with `census
        // missing`, on a fresh clone and on a copy-out alike. Issue 0641's
        // reason not to build the native image applies to a CONFIGURE; this
        // is the driver one level up, which runs the host build as a
        // separate process before any configure starts.
        //
        // Issue 2386 — on the cmake road the image is configured together
        // with every image on its coordinate (phase-530 W3), and that one
        // configure checks each member's census. So the take covers every
        // member, by the same predicate the generated root and the union
        // resolve use; taking only the asked image left its siblings
        // `census missing` on a never-built workspace.
        if !args.dry_run && census_take_is_ours(descriptor.platform) {
            let mut take = vec![qual.clone()];
            if driver == Driver::CMake {
                let coord = cmake_coordinate(&platform, &image, &bringup, &image_id, &bringup_dir);
                take.extend(
                    coordinate_members(&bringup, &coord)
                        .into_iter()
                        .map(|(b, _, id, _)| plan::qualified(&b, &id)),
                );
            }
            // Issue 2735 -- a standalone leaf sized by its census has no model
            // for an image-qualified take to read; stage 4's
            // `configure_zephyr_leaf` takes its census on the leaf road.
            let leaf_road = crate::cmd::entity_census::leaf_sized_without_model(
                &root,
                &bringup_dir,
                &image_id,
                &image,
            )
            .is_some();
            for q in take {
                if !leaf_road && census_taken.insert(q.clone()) {
                    crate::cmd::entity_census::take_for_build(&root, base_paths, &q, args.offline);
                }
            }
        }

        // Issue 2754 (phase-583 W0) -- a cmake root adds only its bringup's
        // closure: the packages its configure's images reach (launch plans,
        // owned entries, `[[component]]` rows) and their workspace
        // `<depend>`s. Computed once here, read by every exclusion below.
        let root_closure = if driver == Driver::CMake && !bringup.is_empty() {
            let coord = cmake_coordinate(&platform, &image, &bringup, &image_id, &bringup_dir);
            match bringup_closure_dirs(
                &root,
                base_paths,
                &found,
                &bringup_dir,
                &coordinate_members(&bringup, &coord),
                stale,
            ) {
                Ok(kept) => Some(kept),
                // A plan made before any sync (no model yet) keeps the root
                // unscoped, as every root was before: wider, never a wrong
                // image. `nros build` resolves the models in its implicit
                // configure first, so a real build is scoped.
                Err(why) => {
                    eprintln!(
                        "nros build:   `{image_id}`: the root adds every workspace package \
                         ({why})"
                    );
                    None
                }
            }
        } else {
            None
        };

        // ---- stage 3.5 — the RESOLVE phase (RFC-0094 D1, phase-439 W2) ---
        //
        // ONE PLACE DECIDES A KNOB, every other place reads it. Between "is the
        // toolchain present" and "emit a root build file", because that is the
        // last point at which nothing has been generated and the first at which
        // the image is fully identified.
        //
        // It reads DECLARATIONS and never a compiled artifact. That is the
        // whole point: `nros-rmw-zenoh` is a DEPENDENCY of the leaf, so the
        // crate that must know the entity counts compiles before the crate
        // whose source declares them, and no build script, proc macro or
        // manifest key reaches backwards across that edge (issue 0827).
        //
        // It cannot FAIL a build. An image whose declarations this phase cannot
        // reach gets a `resolved.toml` that says so and no CMake projection, so
        // every downstream lane behaves exactly as it does today. Making the
        // resolve phase a new way for a build to stop would be a regression
        // paid by every image for the benefit of the few that derive.
        let resolved = resolve_image(
            &root,
            base_paths,
            &bringup,
            &bringup_dir,
            &image_id,
            &image,
            &platform,
            &board,
            nano_ros_root.as_deref(),
            descriptor.rx,
            // phase-439 W7 -- the roads whose configure reads the resolve
            // instead of recomposing: a C/C++ image on west (the generated
            // application) and, since phase-530 W5, on cmake, whose
            // `nano_ros_workspace()` hook now seeds every reader from it.
            resolve_composes_registered(driver, image_has_non_rust(&image, &bringup_dir), || {
                crate::builder::cmake_root::root_registered_packages(
                    &found,
                    &cmake_root_excluded(
                        &found,
                        &framework_entries,
                        &board,
                        &platform,
                        &bringup_dirs,
                        root_closure.as_ref(),
                    ),
                    &bringup_dir,
                )
                .into_keys()
                .collect()
            }),
            stale,
            crate::orchestration::metadata_refresh::ProbeFailurePolicy::from_env()?,
        )?;
        // Issue 2702 -- the parameter bounds this image's declarations need and
        // nothing states, as one refusal naming every line to add, before any
        // build script refuses them one at a time.
        if let Some(r) = &resolved
            && let (Some(inv), Some(model)) = (&r.inventory, &r.model)
            && let Some(sizing) = inv.param_declarations().sizing()
        {
            let rows = cmake_image_rows(
                descriptor,
                nano_ros_root.as_deref(),
                &image_id,
                &image,
                &bringup_dir,
                crate::knob_catalog::load_written(&root).as_ref(),
            )?;
            let seeds: Vec<(String, String)> = model
                .model
                .structure
                .nodes
                .iter()
                .flat_map(|(fqn, inst)| {
                    nros_orchestration_ir::launch_param_text::baked_params(inst, fqn)
                })
                .collect();
            let zenoh = image.rmw.as_deref().unwrap_or("zenoh") == "zenoh";
            let stated = |e: &str| {
                rows.get(e)
                    .cloned()
                    .or_else(|| std::env::var(e).ok())
                    .and_then(|v| v.trim().parse::<usize>().ok())
            };
            let shapes: Vec<[usize; 9]> = inv
                .param_declarations()
                .service_shapes()
                .unwrap_or_default()
                .iter()
                .map(|s| {
                    [
                        s.params,
                        s.name_bytes,
                        s.prefixes,
                        s.prefix_bytes,
                        s.strings,
                        s.byte_arrays,
                        s.bool_arrays,
                        s.word_arrays,
                        s.string_arrays,
                    ]
                })
                .collect();
            let missing = unstated_param_bounds(&sizing, &shapes, &seeds, zenoh, stated);
            if !missing.is_empty() {
                eyre::bail!("{}", param_bounds_refusal(&qual, &image_id, &missing));
            }
        }
        let resolved_dir = resolved.as_ref().map(|r| r.dir.clone());
        // The packages a cmake coordinate's generated root `add_subdirectory()`s
        // leave out: framework entries, and entries claimed by another board.
        let cmake_excluded = || {
            cmake_root_excluded(
                &found,
                &framework_entries,
                &board,
                &platform,
                &bringup_dirs,
                root_closure.as_ref(),
            )
        };
        // phase-530 W3 (RFC-0120 D6 case 3) — a cmake image is configured with
        // every image on its coordinate, so the configure is handed the UNION's
        // resolve, never this image's alone.
        // Issue 2520 -- a refusal from the union's seed, carried out of the
        // cache's closure and returned below.
        let mut coordinate_refusal: Option<eyre::Report> = None;
        let coordinate_dir = (driver == Driver::CMake)
            .then(|| {
                let coord = cmake_coordinate(&platform, &image, &bringup, &image_id, &bringup_dir);
                let id = SharedConfigure::new(&bringup, &coord);
                // Composed once per shared configure in one plan, however many
                // of its images were asked for.
                coordinate_unions.get_or_compose(&id, || {
                    let excluded = cmake_excluded();
                    let registered = crate::builder::cmake_root::root_registered_packages(
                        &found,
                        &excluded,
                        &bringup_dir,
                    );
                    // The root's language, by the rule stage 4 writes it with.
                    let lang = crate::builder::cmake_root::root_entry_lang(
                        &found,
                        &excluded,
                        &bringup_dir,
                    );
                    let composed = resolve_coordinate(
                        &root,
                        base_paths,
                        &id,
                        &coordinate_members(&bringup, &coord),
                        &registered,
                        lang,
                        crate::resolve::ImageIdent {
                            bringup: bringup.clone(),
                            entry: format!("@{coord}"),
                            board: board.clone(),
                            platform: platform.clone(),
                            rmw: image.rmw.clone().unwrap_or_default(),
                        },
                        nano_ros_root.as_deref(),
                        descriptor.rx,
                        stale,
                    );
                    composed.unwrap_or_else(|e| {
                        coordinate_refusal = Some(e);
                        None
                    })
                })
            })
            .flatten();
        if let Some(e) = coordinate_refusal {
            return Err(e);
        }

        // ---- stage 4 ----------------------------------------------------
        let mut cmake_configure: Option<Handoff> = None;
        // phase-485 W3 — the cargo roots this image resolves, for the project
        // lock's `[cargo.*]` record.
        let mut cargo_roots: Vec<std::path::PathBuf> = Vec::new();
        // ...and the directories THIS image builds into. Never the whole
        // `<ws>/build/`: that holds every other image's build too, and a
        // native image would be recorded as reading FreeRTOS.
        let mut record_dirs: Vec<std::path::PathBuf> = Vec::new();
        // GitHub #7667 -- the settings file each cargo root is built with.
        let mut cargo_settings: std::collections::BTreeMap<std::path::PathBuf, std::path::PathBuf> =
            std::collections::BTreeMap::new();
        let mut cargo_prepare: Option<Handoff> = None;
        let mut entry_root: Option<crate::builder::materialize::EntryRoot> = None;
        // phase-517 W6 — where this road puts the artifact, from the values
        // the native command below is given.
        let output: Option<crate::cmd::build_next::BuildOutput>;
        let handoff = match driver {
            Driver::Cargo => {
                // Issue 1419 — the cargo road's census check, BEFORE anything is
                // generated or compiled. A cross image's pools come from its
                // contract; the cmake road compares that contract with the code
                // at configure, and a cargo image never configures, so this is
                // its one point of comparison. A HOST image is the census
                // producer and checks nothing (the configure's `native` rule).
                if !args.dry_run
                    && stage4_checks_census(
                        Driver::Cargo,
                        descriptor.platform,
                        image_has_non_rust(&image, &bringup_dir),
                    )
                {
                    crate::cmd::entity_census::check_cargo_image(
                        &root,
                        &bringup_dir,
                        &image_id,
                        &image,
                    )
                    .wrap_err_with(|| {
                        format!(
                            // See issue 1419.
                            "`{qual}`: the census and the contract disagree, or the census no \
                             longer describes the code"
                        )
                    })?;
                }
                // RFC-0098 D9 — nros writes no root build file. A root the
                // phase-383 builder left behind (gitignored, so every checkout
                // that ran it still has one) may list members since deleted,
                // which cargo refuses at manifest parse; it is our output, so
                // it goes. An AUTHORED `[workspace]` is the user's file and is
                // left alone: the entry is its own cargo root (GitHub #7057).
                if let Some(p) =
                    crate::builder::cargo_root::retire(&root).map_err(|e| eyre::eyre!("{e}"))?
                {
                    eprintln!(
                        // See RFC-0098 D9; the root is phase-383's builder's output.
                        "nros build:   removed {} — a generated workspace root an older nros left; \
                         each image is its own cargo root now",
                        p.display()
                    );
                }

                // W3.b — generate the entry package. This is D4's headline
                // claim: the entry stops being hand-written.
                let generated = generate_entry(
                    &root,
                    base_paths,
                    &bringup_dir,
                    &bringup,
                    &image_id,
                    &image,
                    descriptor,
                    &platform,
                    nano_ros_root.as_deref(),
                    // The cargo driver is chosen only when the graph does NOT
                    // cross languages (`driver_for`), so this is `false` by
                    // construction here — passed as the predicate rather than
                    // as a literal so the two cannot drift apart.
                    image_has_non_rust(&image, &bringup_dir),
                    stale,
                )?;
                if let Some(d) = &generated.dir {
                    eprintln!("nros build:   entry → {}", d.display());
                }

                // W7.a — the declarative escapes reach cargo here. `panic` is
                // forwarded to the ENTRY (the macro consumes it) rather than to
                // cargo; `profile` names a cargo profile.
                if let Some(p) = image.panic.as_deref() {
                    crate::orchestration::image::validate_panic(Some(p))
                        .map_err(|e| eyre::eyre!("`[image.{image_id}]`: {e}"))?;
                }

                // `rmw` reaches the build on this driver too, since issue 0831.
                //
                // It used to be inert here and the build REFUSED an image whose
                // rmw differed from `[system] rmw`, because the backend came
                // from the `<entry>_nros_selection` facade and nothing
                // consulted the image — so `[image.linux_cyclonedds]` produced
                // `build/posix-cyclonedds/` holding a zenoh binary. The facade
                // now reads the image (`facade::image_rmw`), so the refusal is
                // gone and the coordinate directory names what it contains.
                // ---- which manifest is this image's cargo root -----------
                //
                // The generated entry, or a hand-written / materialised
                // `src/<entry>` that suppressed generation (RFC-0065 D13). Each
                // is its own root: there is no workspace to `-p` into
                // (RFC-0098 D9), so the build names the MANIFEST.
                let image_dir = generated_entry_dir(&root, &platform, &image, &image_id);
                // RFC-0071 D19 — the owned entry `[image.<id>] entry` names,
                // or `src/<id>_entry`.
                let owned_dir = owned_entry_dir(&root, base_paths, &image_id, &image)?;
                // `None` also covers "no `<id>_entry` under any package root":
                // `owned_entry_dir` already looked for one (issue 3121).
                let hand_written = owned_dir.clone();
                // The name the adapter is keyed on: what the image names, else
                // the derived `<id>_entry` (which a hand-written entry carries).
                let owned_name = image.entry.clone().unwrap_or_else(|| want_entry.clone());
                let lock_is_ours = generated.dir.is_some();
                let cargo_hand_written = hand_written
                    .as_ref()
                    .filter(|h| h.join("Cargo.toml").is_file());
                let manifest_dir = match (&generated.dir, cargo_hand_written) {
                    (Some(d), _) => d.clone(),
                    (None, Some(h)) => h.clone(),
                    // `--dry-run` answers "what would run" even when the launch
                    // cannot be resolved on this host, so it names the path the
                    // entry WILL be generated at.
                    (None, None) if args.dry_run => image_dir.clone(),
                    (None, None) => eyre::bail!(
                        // See RFC-0098 D9.
                        "`{qual}` has no entry package: the generated one could not be \
                         written (see the warning above) and there is no hand-written \
                         `src/{want_entry}`. With no workspace root there is \
                         nothing else for cargo to build."
                    ),
                };

                // RFC-0071 D13 — an OWNED entry (materialised, `nros new
                // entry`) takes its derived features and registration from
                // its adapter crate. Written here as well as by `nros
                // configure`, so a build straight after `nros materialize`
                // finds it (the heal the generated entry no longer needs).
                // Write-if-changed, so an up-to-date adapter costs nothing.
                let mut owned_features: Vec<String> = Vec::new();
                if generated.dir.is_none()
                    && let Some(hand_written) =
                        hand_written.as_ref().filter(|h| **h == manifest_dir)
                {
                    let toml_path = bringup_dir.join("system.toml");
                    let raw = nros_system_include::read_to_string(&toml_path)
                        .map_err(|e| eyre::eyre!("reading {}: {e}", toml_path.display()))?;
                    let sys = toml::from_str::<
                        crate::orchestration::cargo_metadata_schema::SystemToml,
                    >(&raw)
                    .map_err(|e| eyre::eyre!("parsing {}: {e}", toml_path.display()))?;
                    let facade = crate::orchestration::facade::write_facade(
                        &root,
                        base_paths,
                        &owned_name,
                        hand_written,
                        &hand_written.join("Cargo.toml"),
                        &bringup_dir,
                        &sys,
                        &root.join("generated"),
                        nano_ros_root.as_deref(),
                        Some(&image_id),
                    )
                    .map_err(|e| eyre::eyre!("writing the adapter for `{qual}`: {e}"))?;
                    // RFC-0071 D19 — an adapter several images share selects
                    // this one by feature.
                    if let Some(f) = facade.as_ref().and_then(|f| {
                        f.image_feature
                            .as_ref()
                            .map(|feat| format!("{}/{feat}", f.crate_name))
                    }) {
                        owned_features.push(f);
                    }
                    // RFC-0071 D19 — `node_features` on an image built from an
                    // owned entry names the ENTRY's own `[features]`: it is the
                    // cargo root, so no dependency edge can turn them on, and
                    // the command line does.
                    if !image.node_features.is_empty() {
                        let declared = std::fs::read_to_string(hand_written.join("Cargo.toml"))
                            .ok()
                            .and_then(|t| t.parse::<toml::Table>().ok())
                            .and_then(|t| t.get("features").and_then(|f| f.as_table()).cloned())
                            .map(|f| f.keys().cloned().collect())
                            .unwrap_or_default();
                        let per = crate::orchestration::image::resolve_image_features(
                            &image_id,
                            &image.node_features,
                            &[(owned_name.clone(), declared)],
                        )
                        .map_err(|e| eyre::eyre!("{e}"))?;
                        owned_features.extend(per.into_iter().flatten());
                    }
                }

                cargo_roots.push(manifest_dir.clone());
                record_dirs.push(image_dir.join("target"));

                // ---- the one settings file (RFC-0098 D1/D7) --------------
                //
                // Everything cargo needs for this image: the board's
                // `cargo_config` and triple, this image's target dir, its
                // entity facts and derived pool knobs as `[env]`, and the in-repo
                // `[patch]` rows. It REPLACES three carriers: the tracked
                // `<ws>/.cargo/config.toml`, `--target` on this command line,
                // and the per-invocation `NROS_DECLARED_*` environment the
                // handoff used to carry (phase-392 W5).
                let Some(nros_root) = nano_ros_root.as_deref() else {
                    eyre::bail!("no nano-ros checkout; the board catalog could not have loaded");
                };
                // phase-486 -- no `NROS_DECLARED_*` fact rides the settings file
                // any more: the node count and the service families are the
                // image's sizing descriptor's (`[image] model_nodes`,
                // `infra_families`), written below.
                let mut env = std::collections::BTreeMap::new();
                if let Some(r) = &resolved {
                    let tables = image_closure_tables(&root, r, &all_packages);
                    env.extend(derived_pool_env(r, &tables));
                }
                // phase-454 W14 (RFC-0100 D4) — the SECOND descriptor producer.
                //
                // A workspace image has no leaf inventories: its entity facts
                // come from the resolved SystemModel, and since
                // phase-457-payload W2 its bound tables from the workspace's
                // own `generated/` trees below. Each field is composed by the
                // leaf road's code from whatever of those it got, and refuses
                // only on an input that is missing (issue 1393, closed). D6
                // is what makes that safe to publish: `Fact::stated()` is the
                // only accessor that yields a value, so no consumer can read a
                // refusal as a default.
                //
                // Written UNDER `image_dir`, so the `[env]` row below is
                // relative to the cargo config's GRANDPARENT (`build/<coord>/`)
                // and the image stays self-contained — the same rule and the
                // same base the leaf road proved by copy-out (W11/W12).
                //
                // NO CONTRACT, NO FILE. `resolve_image` hands back an inventory
                // only when the model described wiring, and an all-refused
                // descriptor would move the `[meta] basis` every consumer
                // guards on in order to say nothing.
                let mut path_env: std::collections::BTreeMap<String, PathBuf> =
                    std::collections::BTreeMap::new();
                // The board facts, the same layer the single-package road
                // applies (`leaf_settings::board_fact_layer`), resolved from
                // this image's bringup. Without it the board crates' build
                // scripts saw no `NROS_BOARD_TOML` and compiled the platform
                // default network into a QEMU image (issue 1811).
                crate::cmd::leaf_settings::board_fact_layer(
                    &bringup_dir,
                    nros_root,
                    &board,
                    Some(&image_id),
                    image.rmw.as_deref(),
                    &mut env,
                    &mut path_env,
                )?;
                // RFC-0103 D10f (phase-497 W2) — the image's resolved network,
                // as the one text its board and `nros::main!` read.
                if let Some(n) = &image_net {
                    crate::orchestration::image_net::write(&root.join("build"), &image_id, n)
                        .map_err(|e| eyre::eyre!("{e}"))?;
                    env.insert(nros_board_facts::image_net::ENV.to_string(), n.text());
                }
                // Phase-535 W6 — the image's connect identity, as the
                // single-package road states it: an OWNED entry's board reads
                // it at compile time (`Config::from_image` on mps2-an385).
                if let Some(sys) =
                    nros_orchestration_ir::leaf_system::read_image(&bringup_dir, &image_id)
                        .map_err(|e| eyre::eyre!("{e}"))?
                {
                    crate::cmd::leaf_settings::entry_identity_env(&sys.network, &mut env);
                }
                // Issue 2062 — the image this build is, as the single-package
                // road states it (`leaf_settings`): `nros::main!` picks the
                // image's own `nros-bridge.<image>.toml` by it.
                env.insert(
                    nros_orchestration_ir::leaf_system::IMAGE_ENV.to_string(),
                    image_id.clone(),
                );
                // RFC-0109 D8 (phase-514 W3) — the session properties lowered
                // from the bringup's RMW file, for `nros::main!` to bake.
                if let Some(text) =
                    crate::orchestration::rmw_config::session_text(&bringup_dir, &image_id)
                        .map_err(|e| eyre::eyre!("{e}"))?
                {
                    // Issue 2096 — the zenoh-pico links the file's endpoints need.
                    crate::cmd::leaf_settings::session_link_build_implications(
                        Some(&text),
                        &mut env,
                    )?;
                    env.insert(
                        nros_orchestration_ir::session_properties::ENV.to_string(),
                        text,
                    );
                }
                let target = DescriptorTarget {
                    build_dir: &image_dir,
                    target_triple: descriptor.target.clone(),
                    // A board that pins no rustc triple builds for the
                    // host, and that is the ONE case where this
                    // process's own width is the target's.
                    host_build: descriptor.target.is_none(),
                    heap_budget_bytes: board_heap_budget(descriptor, &board, Some(nros_root)),
                    rmw: image.rmw.clone(),
                    road: "a workspace cargo image",
                    closure_wire_bound_refused: None,
                };
                // Issue 1706 -- with no wiring the descriptor states the
                // model's facts only; either way it is this road's only
                // carrier for them, named to cargo by path.
                if let Some((written, wired)) = write_image_descriptor(
                    &root,
                    resolved.as_ref(),
                    &image_id,
                    &target,
                    args.nano_ros_path.clone(),
                    generated.spawned_task_stacks,
                )? {
                    // phase-454 W6.c — the four Cyclone facts a
                    // `cc::Build` cannot read from a file. All four are
                    // refused on this road today (they are `[types]`
                    // maxima and the board heap), so this adds no row;
                    // it is here so the two producers stay one shape
                    // rather than two that happen to agree.
                    if wired {
                        for (k, v) in written.cyclonedds_env() {
                            env.insert(k, v);
                        }
                    }
                    path_env.insert(
                        nros_sizing_descriptor::DESCRIPTOR_ENV.to_string(),
                        written.path,
                    );
                }
                // phase-445 W6 — what the image's declared TRANSPORT implies,
                // then the APP rung. Same two layers, same order and the same
                // reasons as the single-package road
                // (`cmd::leaf_settings::{image_block_layers, write}`): a
                // schema key that is read on one of two roads is a key that
                // silently stops being true on the other, which is the defect
                // `leaf_system`'s own header records for the retired manifest
                // tables. `[image] env` is LAST, so it outranks the
                // implication and the derived pools and is outranked only by
                // the calling environment (nothing here writes `force`).
                crate::cmd::leaf_settings::refuse_off_platform_knobs(
                    &image_id,
                    image.knobs.0.keys(),
                    descriptor.platform.kebab(),
                )?;
                env.extend(crate::cmd::leaf_settings::image_block_layers(
                    Some(&image_id),
                    &image,
                    pkg_catalog.as_ref(),
                )?);
                // Issue 1869 (RFC-0100 D13) — a caller that names ONE target
                // dir for several images (the fixture lanes) gets a build dir
                // per CONFIGURATION inside it, and the descriptor as a class
                // copy, so equal configurations share every unit and different
                // ones never rebuild or reuse each other's. The user's road
                // names no target dir and is untouched.
                // Issue 2840 — one remap flag for every in-repo leaf of a
                // lane-wide class root, and the flag is keyed: it is a
                // rustflag, so leaves that differ in it must not share units.
                // GitHub #7713 — and every other host prefix the image compiles
                // from (the nano-ros tree, the store's sources, cargo's
                // registry), by the one rule (`builder::path_maps`).
                let remap_config = crate::builder::path_maps::PathMaps::for_build(
                    Some(nros_root),
                    Some(&crate::builder::shared_target::remap_prefix(
                        &root,
                        nros_root,
                        &|k| std::env::var(k).ok(),
                    )),
                )
                .cargo_rustflags_config();
                let shared_class = {
                    let getenv = |k: &str| std::env::var(k).ok();
                    match crate::builder::shared_target::caller_target_dir(
                        &args.native_args,
                        &getenv,
                        &root,
                    ) {
                        Some(tdir) => {
                            let extra = [
                                (
                                    "cargo_config",
                                    descriptor.cargo_config.as_deref().unwrap_or(""),
                                ),
                                ("target", descriptor.target.as_deref().unwrap_or("")),
                                ("remap", remap_config.as_str()),
                            ];
                            let class = crate::builder::shared_target::apply(
                                &crate::builder::shared_target::class_base(&tdir, &getenv),
                                &env,
                                &mut path_env,
                                &extra,
                            )
                            .map_err(|e| eyre::eyre!("`{image_id}`'s shared build class: {e}"))?;
                            crate::builder::shared_target::absolute_rows_under_class_root(
                                &mut env,
                                &mut path_env,
                                &getenv,
                            );
                            eprintln!(
                                "nros build:   shared target dir → build class {} ({})",
                                class.key,
                                class.dir.display()
                            );
                            (!crate::builder::shared_target::caller_names_build_dir(
                                &args.native_args,
                                &getenv,
                            ))
                            .then(|| class.build_dir())
                        }
                        None => None,
                    }
                };
                let config_path = image_dir.join(crate::builder::cargo_config::FILE_NAME);
                cargo_settings.insert(manifest_dir.clone(), config_path.clone());
                let sysroot = image_sysroot.as_ref().map(|s| s.path.as_path());
                crate::builder::cargo_config::write(
                    &crate::builder::cargo_config::CargoConfigSpec {
                        image_id: image_id.clone(),
                        board: board.clone(),
                        // RFC-0144 D2 -- the image's link mode picks the table.
                        cargo_config: descriptor
                            .cargo_config_for(image.link, sysroot)
                            .map_err(|e| eyre::eyre!("`{image_id}`: {e}"))?,
                        target: descriptor.target.clone(),
                        runner: descriptor.cargo_runner(),
                        nano_ros_root: nros_root.to_path_buf(),
                        workspace: root.clone(),
                        target_dir: image_dir.join("target"),
                        env,
                        path_env,
                        patches: registry_patches(&root, nros_root, &manifest_dir),
                        // Issue 2692 — the image's arch C flags, for every
                        // cc-rs build of its triple.
                        forced_env: crate::builder::cargo_config::arch_cflags_env_for(
                            nros_root,
                            descriptor,
                            "nros build",
                        )
                        .map_err(|e| eyre::eyre!("`{image_id}`: {e}"))?,
                        // GitHub #7712 -- the image's declared optimisation level.
                        opt_level: image.opt_level,
                        ..Default::default()
                    },
                    &config_path,
                )
                .map_err(|e| eyre::eyre!("writing the settings for `{image_id}`: {e}"))?;
                eprintln!("nros build:   settings → {}", config_path.display());
                // phase-531 W6 — a leaf-era root config that `include`s an
                // image's settings file is loaded by cargo beside `--config`
                // and clashes with it; sync drops it too, but a stamped
                // configure never reaches sync, and this is the run that reads it.
                if let Some(cfg) = crate::cmd::ws::retire_leaf_settings_include(&root)? {
                    eprintln!(
                        "nros build:   dropped a single-package image-settings include from {}",
                        cfg.display()
                    );
                }

                // Relative to the workspace root, which is the handoff's cwd, so
                // the printed command is the one a user can retype.
                let shown = |p: &std::path::Path| {
                    p.strip_prefix(&root)
                        .map(|r| r.display().to_string())
                        .unwrap_or_else(|_| p.display().to_string())
                };
                let manifest_arg = shown(&manifest_dir.join("Cargo.toml"));
                let config_arg = shown(&config_path);
                let mut a = vec![
                    "build".to_string(),
                    "--manifest-path".to_string(),
                    manifest_arg.clone(),
                    "--config".to_string(),
                    config_arg.clone(),
                    "--config".to_string(),
                    remap_config.clone(),
                ];
                // phase-550 W3b — NuttX's CPU flags, from the kernel export.
                if let Some(cpu) = nuttx_cpu_config_for(descriptor, nros_root) {
                    a.push("--config".to_string());
                    a.push(cpu.display().to_string());
                }
                if !owned_features.is_empty() {
                    a.push("--features".to_string());
                    a.push(owned_features.join(","));
                }
                // Issue 2623 -- the image's profile, else the board default
                // (`release` on a board, as the cmake road's `Release`); a
                // profile the caller names after `--` replaces either.
                if let Some(profile) =
                    cargo_profile_arg(image.profile.as_deref(), &platform, &args.native_args)
                {
                    // `--profile` rather than `--release`: a named profile is
                    // what `[image.<id>].profile` declares, and `release` is
                    // just one of its legal values.
                    a.push("--profile".to_string());
                    a.push(profile.to_string());
                }
                if args.offline {
                    // `--frozen` is `--locked --offline` by definition; issue
                    // 0676 records why `--offline` alone is the wrong spelling
                    // (it restricts the cache without pinning resolution).
                    a.push("--frozen".to_string());
                }
                // A GENERATED entry has a GENERATED lock beside it, and
                // `--frozen` above forbids creating or moving one:
                //
                //   error: cannot update the lock file … because --frozen
                //   was passed to prevent this
                //
                // `--locked` exists to stop a build silently re-resolving an
                // AUTHORED lock — a promise that someone else's build resolves
                // what yours did. This lock is build output of a manifest this
                // process just wrote, so there is no promise to protect. So
                // resolve it ONCE before the build, which itself stays locked.
                //
                // `update --workspace`, not `generate-lockfile`: it creates a
                // missing lock and otherwise touches only the entry itself, so
                // an unchanged image keeps every version it already resolved
                // instead of re-resolving the world on each build.
                // A hand-written entry's EXISTING lock is the user's and is
                // left alone; one with NO lock gets one created, because each
                // entry is its own cargo root now (RFC-0098 D9) and the lock
                // that used to cover it was the deleted workspace root's —
                // `--frozen` cannot build a root that has none.
                //
                // RFC-0104 D3 (phase-485 W2): a lock created here starts from
                // the registry pin set, so `update --workspace` keeps every
                // pinned version the manifests accept instead of resolving the
                // registry fresh.
                let rust_channel = crate::builder::preflight::board_rust_channel(
                    descriptor,
                    Some(nros_root),
                    Some(&manifest_dir),
                );
                // A lock that does not name the entry's own package has never
                // been resolved by cargo: it is a seed from the pin set that no
                // `update --workspace` pruned yet. Planning seeds it (planning
                // writes, issue 1716), so a `--dry-run` plan -- the fixture
                // builder's cache warm-up runs one before every row -- left a
                // raw seed behind, and the real build then took it for the
                // user's lock and skipped the prune. Where the pre-build realign
                // cannot resolve the root on its own (a NuttX entry, whose
                // `libc` patch exists only inside the build), `--frozen` then
                // refused to add the entry's path packages.
                let had_lock = lock_names_package(&manifest_dir);
                crate::orchestration::registry_pins::seed(&manifest_dir, Some(nros_root))?;
                // Issue 2512 — a hand-written entry's lock in a checkout that
                // no `[rust] locked_roots` row tracks is seeded build output
                // too, so a dependency that moved under it (a git tag, a pin
                // bump) is resolved here rather than refused by `--frozen`.
                let lock_is_ours = lock_is_ours || lock_is_seeded_output(&manifest_dir, nros_root);
                if lock_is_ours || !had_lock {
                    let mut u = vec![
                        "update".to_string(),
                        "--workspace".to_string(),
                        "--manifest-path".to_string(),
                        manifest_arg,
                        "--config".to_string(),
                        config_arg,
                    ];
                    if args.offline {
                        u.push("--offline".to_string());
                    }
                    cargo_prepare = Some(with_rust_channel(
                        Handoff::new("cargo", u).in_dir(&root),
                        rust_channel.as_deref(),
                    ));
                }
                if let Some(build_dir) = &shared_class {
                    // `build.build-dir` (cargo 1.91+): intermediates per class,
                    // final artifacts still uplifted into the caller's
                    // `--target-dir`. A TOML string, so the path is quoted.
                    a.push("--config".to_string());
                    a.push(format!(
                        "build.build-dir={}",
                        toml_edit::Value::from(build_dir.display().to_string())
                    ));
                }
                // RFC-0117 D7: `--cargo-args=`, checked against this image's
                // derived features. The generated entry is the cargo root here,
                // and the user's packages are its dependencies, so a feature
                // names its package.
                a.extend(image_cargo_args(
                    args,
                    &image_id,
                    derived_cargo_features(descriptor, &image.features),
                    true,
                )?);
                crate::builder::build_args::warn_passthrough_once(
                    crate::builder::build_args::PassRoad::Cargo,
                    &args.native_args,
                );
                // GitHub #7655 -- a target dir named only by the environment
                // must reach cargo on the command line, or `--config` hides it.
                a.extend(
                    crate::builder::shared_target::env_target_dir_args(
                        &args.native_args,
                        &|k| std::env::var(k).ok(),
                        &root,
                    )
                    .into_iter()
                    .flatten(),
                );
                a.extend(args.native_args.iter().cloned());
                // A caller-named target dir wins over the settings file's, as it
                // does for cargo itself (CLI/env above config).
                let caller_target = crate::builder::shared_target::caller_target_dir(
                    &args.native_args,
                    &|k| std::env::var(k).ok(),
                    &root,
                );
                let target_dir = caller_target
                    .clone()
                    .unwrap_or_else(|| image_dir.join("target"));
                // Issue 2167 — the generated and the owned entry share this
                // target dir and cargo cannot tell them apart; see `EntryRoot`.
                entry_root = cargo_package_name(&manifest_dir).map(|pkg| {
                    let mut c = vec![
                        "clean".to_string(),
                        "-p".to_string(),
                        pkg,
                        "--manifest-path".to_string(),
                        shown(&manifest_dir.join("Cargo.toml")),
                        "--config".to_string(),
                        shown(&config_path),
                    ];
                    if let Some(build_dir) = &shared_class {
                        c.push("--config".to_string());
                        c.push(format!(
                            "build.build-dir={}",
                            toml_edit::Value::from(build_dir.display().to_string())
                        ));
                    }
                    if let Some(t) = &caller_target {
                        c.push("--target-dir".to_string());
                        c.push(t.display().to_string());
                    }
                    if args.offline {
                        c.push("--offline".to_string());
                    }
                    crate::builder::materialize::EntryRoot {
                        marker: target_dir.join(crate::builder::materialize::ENTRY_ROOT_MARKER),
                        manifest_dir: manifest_dir.clone(),
                        clean: with_rust_channel(
                            Handoff::new("cargo", c).in_dir(&root),
                            rust_channel.as_deref(),
                        ),
                    }
                });
                output = Some(crate::cmd::build_next::cargo_output(
                    target_dir,
                    descriptor.target.as_deref().map(|t| {
                        crate::orchestration::board_descriptor::triple_of_build_target(t)
                            .to_string()
                    }),
                    crate::cmd::build_next::cargo_profile_dir(
                        cargo_profile_arg(image.profile.as_deref(), &platform, &args.native_args),
                        &args.native_args,
                    ),
                    &manifest_dir,
                ));
                // From the workspace root, which no longer carries anything: the
                // manifest and the settings are both NAMED. cargo still reads
                // `.cargo/config.toml` from the cwd's ancestors (it always does),
                // which is where a user's own toolchain preference belongs
                // (RFC-0098 D1) — and why the per-image settings are never put
                // in one.
                Some(with_rust_channel(
                    Handoff::new("cargo", a).in_dir(&root),
                    rust_channel.as_deref(),
                ))
            }
            Driver::CMake => {
                // Unlike cargo, cmake imposes no root/member hierarchy rule, so
                // this root DOES live under build/<coord> (RFC-0065 D8).
                let manifest_dir = root.join("build").join(cmake_coordinate(
                    &platform,
                    &image,
                    &bringup,
                    &image_id,
                    &bringup_dir,
                ));
                record_dirs.push(manifest_dir.clone());
                // W4.b — every image that lands on THIS coordinate.
                //
                // They share `build/<coord>/`, so emitting only the image being
                // built means the root is rewritten on every image switch and
                // the workspace never declares more than one executable at a
                // time. Same shape as the cargo root's member list, same
                // answer: the root is a property of the WORKSPACE.
                //
                // An image still carrying a hand-written package contributes
                // nothing — it is a discovered SUBDIR, and a second target of
                // that name would collide. Delete the package and the next
                // build emits its call (D13, incremental).
                let coord = cmake_coordinate(&platform, &image, &bringup, &image_id, &bringup_dir);
                // A C++ source ANYWHERE in a package, not just at its top, or a
                // Rust node -- `builder::discover::needs_cpp_entry`, the one
                // spelling the west application's `LANG` also reads (phase-470
                // W5.b3, issue 2644). The
                // SCOPE differs and stays here: this root serves the whole
                // workspace, a west application only the node packages one
                // image's launch file names.
                let entry_lang = crate::builder::cmake_root::root_entry_lang(
                    &found,
                    &cmake_excluded(),
                    &bringup_dir,
                );
                let cmake_entries = coordinate_members(&bringup, &coord)
                    .into_iter()
                    .filter_map(|(_, bd, id, img)| {
                        let name = crate::builder::entry::package_name(&id);
                        match hand_written_entry_dir(&root, base_paths, &id) {
                            Ok(Some(d)) if d.join("CMakeLists.txt").is_file() => return None,
                            Ok(_) => {}
                            Err(e) => return Some(Err(e)),
                        }
                        // RFC-0071 D19 — an image naming an owned entry builds
                        // that package, which the root already adds as a
                        // subdirectory; it emits no entry of its own.
                        match owned_entry_dir(&root, base_paths, &id, &img) {
                            Ok(Some(_)) => return None,
                            Ok(None) => {}
                            Err(e) => return Some(Err(e)),
                        }
                        if img.before_boot.is_some() {
                            return Some(Err(before_boot_not_on_c_road(&id)));
                        }
                        if !img.node_features.is_empty() {
                            return Some(Err(features_not_on_c_road(&id)));
                        }
                        let b = img.board.clone().unwrap_or_default();
                        let resolved = nros_orchestration_ir::leaf_system::read_image(&bd, &id);
                        Some(Ok(crate::builder::cmake_root::CmakeEntry {
                            image: id.clone(),
                            launch: img.launch.clone().unwrap_or_else(|| "default".to_string()),
                            args: img
                                .args
                                .iter()
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                            // The workspace's own language: the generated TU has
                            // to compile against what it links.
                            lang: entry_lang,
                            // The SAME candidate search the Rust entry uses:
                            // DEPLOY is what the macro looks up, and an image is
                            // not always named after a board.
                            // The BOARD, verbatim — not ~~`macro_deploy_token`~~.
                            //
                            // That function answers for the RUST macro's board
                            // table, which is keyed on tokens like `freertos`
                            // and does not know `mps2-an385-freertos`.
                            // `nano_ros_add_executable(DEPLOY …)` resolves
                            // against the board CATALOG, which does, and the
                            // hand-written entry said exactly the board id.
                            // Routing it through the macro's table picked the
                            // GENERIC freertos board, and nothing failed until
                            // the link, where the mps2 board's lwIP glue was
                            // absent: `undefined reference to lwip_setsockopt`.
                            deploy: if b.is_empty() {
                                platform.clone()
                            } else {
                                b.clone()
                            },
                            panic: img.panic.clone(),
                            // Issue 1946 — the image's domain, by the resolver
                            // the cargo and west roads read
                            // (`leaf_system`: `[image]`, its defaults, then
                            // `[system]`). Until this the CMake road carried
                            // none, and a stated domain was dropped silently.
                            domain_id: match &resolved {
                                Ok(sys) => sys.as_ref().and_then(|s| s.network.domain_id),
                                Err(e) => return Some(Err(eyre::eyre!("{e}"))),
                            },
                            // Phase-535 W3 — the locator and the network, per
                            // entry for the reason the domain is: the images of
                            // one configure dial different routers and hold
                            // different addresses.
                            locator: resolved
                                .as_ref()
                                .ok()
                                .and_then(|s| s.as_ref())
                                .and_then(|s| s.network.locator.clone()),
                            image_net: match workspace_image_net(
                                &catalog,
                                &bd,
                                &id,
                                nano_ros_root.as_deref(),
                            ) {
                                Ok(n) => n.map(|n| n.text()),
                                Err(e) => return Some(Err(e)),
                            },
                            name,
                        }))
                    })
                    .collect::<Result<Vec<_>>>()?;

                // phase-481 W4 — this configure's images resolve ONE configuration
                // (the coordinate is keyed on it), so its rows are this image's.
                // Handed to every cargo command the configure spawns by the
                // issue-1712 carrier (`NanoRosImageEnv.cmake`); removed when the
                // image states none.
                let image_rows = cmake_image_rows(
                    descriptor,
                    nano_ros_root.as_deref(),
                    &image_id,
                    &image,
                    &bringup_dir,
                    crate::knob_catalog::load_written(&root).as_ref(),
                )?;
                // Issue 2692 — and the image's arch C flags, forced, so every
                // cc-rs build the configure's cargo runs takes the profile.
                let arch_rows = match nano_ros_root.as_deref() {
                    Some(r) => crate::builder::cargo_config::arch_cflags_env_for(
                        r,
                        descriptor,
                        "nros build",
                    )
                    .map_err(|e| eyre::eyre!("`{image_id}`: {e}"))?,
                    None => Default::default(),
                };
                let image_env = crate::cmd::leaf_system::write_image_env(
                    &manifest_dir.join(crate::builder::cmake_root::IMAGE_ENV_FILE),
                    &image_rows,
                    &arch_rows,
                    // GitHub #7712 -- the image's declared optimisation level.
                    image.opt_level,
                )?
                .is_some();
                // RFC-0071 D19 — a configure whose images all build OWNED
                // entries emits no entry, and a bringup with no launch file
                // (none authored, none generated) has no model to plan. Such a
                // root still names SYSTEM, because the bringup's `[system]
                // features` are the capability axes the runtime is imported
                // with (a root naming none built the C parameters example
                // without `param_services`, which `nano_ros_workspace`
                // refuses), and adds NO_PLAN, which skips the metadata step:
                // the owned entries' own `main`s are the whole program.
                let has_launch = bringup_dir.join("launch").is_dir()
                    || nros_orchestration_ir::model_location::generated_launch_dir(&bringup_dir)
                        .is_some_and(|d| d.is_dir());
                // phase-583 W3 (RFC-0071 D20) -- an owned-entry bringup MAY carry
                // a launch file, to choose which of an entry's programs runs.
                // When every node it starts is an owned entry's program there is
                // still nothing to plan; a node from another package is refused.
                let launch_chooses_only = cmake_entries.is_empty()
                    && has_launch
                    && launch_only_chooses_programs(
                        &bringup,
                        &bringup_dir,
                        &image,
                        &coordinate_members(&bringup, &coord)
                            .into_iter()
                            .filter_map(|(_, _, _, img)| img.entry.clone())
                            .collect(),
                    )?;
                let plans_nothing =
                    cmake_entries.is_empty() && (!has_launch || launch_chooses_only);
                // RFC-0071 D19 — the identity the OWNED images of this
                // configure state (their packages are subdirectories, so no
                // per-entry call carries it), by the resolver a generated
                // entry's LOCATOR / DOMAIN_ID come from.
                let mut owned = Vec::new();
                // Issue 2433 -- the census that sizes an owned entry on a
                // cross board (the first owned image that has one).
                let mut owned_census = None;
                // Issue 3077 -- every owned entry these images build.
                let mut owned_entries: Vec<String> = Vec::new();
                for (_, bd, id, img) in coordinate_members(&bringup, &coord) {
                    let Ok(Some(owned_pkg)) = owned_entry_dir(&root, base_paths, &id, &img) else {
                        continue;
                    };
                    let rel = owned_pkg
                        .strip_prefix(&root)
                        .unwrap_or(&owned_pkg)
                        .to_string_lossy()
                        .into_owned();
                    if !owned_entries.contains(&rel) {
                        owned_entries.push(rel);
                    }
                    let net = nros_orchestration_ir::leaf_system::read_image(&bd, &id)
                        .map_err(|e| eyre::eyre!("{e}"))?
                        .map(|s| s.network);
                    // Issue 2433 — the board, verbatim: what a generated
                    // entry's DEPLOY says on this road (`cmake_entries` above).
                    let b = img.board.clone().unwrap_or_default();
                    // Issue 2433 -- on a cross board, the census of the owned
                    // entry sizes the image (the host image is the producer).
                    // On the host, what the bringup declares (no census: the
                    // host image is the census's producer): a managed-node
                    // count (issue 2904), or a service family the runtime
                    // serves on every node. #7439 -- the parameter services
                    // are on unless the image turns them off, so with no
                    // launch file and nothing written here, XRCE kept its
                    // header's 4 slots for a node that opens 6.
                    let declares_services =
                        nros_orchestration_ir::leaf_system::read_image(&bd, &id)
                            .ok()
                            .flatten()
                            .is_some_and(|s| {
                                let infra = crate::entity_inventory::InfraServices::from_features(
                                    &s.features,
                                    0,
                                );
                                s.lifecycle_managed_nodes.is_some()
                                    || infra.param_services
                                    || infra.lifecycle
                            });
                    // User ruling 2026-12-02 -- the census arm comes first:
                    // on a cross board it is issue 2433's, and on the host it
                    // applies only when the bringup opts in with `[system]
                    // entities = "census"` (`owned_entry_census_applies_to`).
                    // A host image that does not keeps issue 2904's
                    // declared-only arm.
                    let census = match owned_entry_dir(&root, base_paths, &id, &img) {
                        Ok(Some(pkg))
                            if crate::cmd::entity_census::owned_entry_census_applies_to(
                                &bd,
                                &pkg,
                                platform == "posix",
                            ) =>
                        {
                            Some(crate::builder::cmake_root::OwnedCensus {
                                // Issue 2862 -- its path, not `src/<name>`:
                                // a bringup may sit deeper below `src/`.
                                bringup: bd
                                    .strip_prefix(&root)
                                    .unwrap_or(&bd)
                                    .to_string_lossy()
                                    .into_owned(),
                                name: bringup.clone(),
                                image: id.clone(),
                                package: pkg
                                    .strip_prefix(&root)
                                    .unwrap_or(&pkg)
                                    .to_string_lossy()
                                    .into_owned(),
                                declared_only: false,
                            })
                        }
                        Ok(Some(pkg)) if platform == "posix" && declares_services => {
                            Some(crate::builder::cmake_root::OwnedCensus {
                                bringup: bd
                                    .strip_prefix(&root)
                                    .unwrap_or(&bd)
                                    .to_string_lossy()
                                    .into_owned(),
                                name: bringup.clone(),
                                image: id.clone(),
                                package: pkg
                                    .strip_prefix(&root)
                                    .unwrap_or(&pkg)
                                    .to_string_lossy()
                                    .into_owned(),
                                declared_only: true,
                            })
                        }
                        _ => None,
                    };
                    if owned_census.is_none() {
                        owned_census = census;
                    }
                    owned.push((
                        id,
                        crate::builder::cmake_root::OwnedIdentity {
                            deploy: Some(if b.is_empty() { platform.clone() } else { b }),
                            locator: net.as_ref().and_then(|n| n.locator.clone()),
                            domain_id: net.as_ref().and_then(|n| n.domain_id),
                            image: None,
                        },
                    ));
                }
                let owned_identity = crate::builder::cmake_root::OwnedIdentity::agree(&owned)
                    .map_err(|e| eyre::eyre!("{e}"))?;
                let root_excluded = cmake_root_excluded(
                    &found,
                    &framework_entries,
                    &board,
                    &platform,
                    &bringup_dirs,
                    root_closure.as_ref(),
                );
                // Issue 2754 -- a kept package that uses a left-out one without
                // `<depend>`ing on it is refused here, naming the line to add,
                // rather than failing in the host configure on a missing target.
                if let Some(kept) = &root_closure {
                    crate::builder::cmake_root::refuse_undeclared_workspace_uses(
                        &found, kept, &bringup,
                    )
                    .map_err(|e| eyre::eyre!("`{image_id}`: {e}"))?;
                }
                let cargo_nodes = crate::builder::cmake_root::root_cargo_nodes(
                    &found,
                    &root_excluded,
                    &bringup_dir,
                )
                .map_err(|e| eyre::eyre!("{e}"))?;
                let spec = crate::builder::cmake_root::CmakeRootSpec {
                    cargo_nodes,
                    entries: cmake_entries,
                    owned_identity,
                    owned_census,
                    owned_entries,
                    image_env,
                    // Issue 2841 -- the `-cfg<hash>` half of the coordinate.
                    images_only: image_config_digest(&image, &bringup_dir).is_some(),
                    workspace: root.clone(),
                    base_paths: base_paths.to_vec(),
                    system: bringup.clone(),
                    bringup_dir: bringup_dir.clone(),
                    plan: !plans_nothing,
                    platform: platform.clone(),
                    // phase-484 W4d — the board's OWN cmake module, not the
                    // alias the image happened to author: `board = "freertos"`
                    // names the mps2-an385 FreeRTOS board, whose module is
                    // `mps2-an385-freertos`. A descriptor that states none keeps
                    // the authored name (and cmake refuses a missing module).
                    board: descriptor
                        .cmake_module
                        .clone()
                        .or_else(|| image.board.clone()),
                    rmw: image.rmw.clone().unwrap_or_else(|| "zenoh".to_string()),
                    toolchain_file: descriptor.cmake.as_ref().map(|c| c.toolchain_file.clone()),
                    // RFC-0144 D2.
                    dynamic_loader: descriptor
                        .dynamic_loader_for(image.link)
                        .map_err(|e| eyre::eyre!("`{image_id}`: {e}"))?
                        .map(str::to_string),
                    nano_ros_root: nano_ros_root.clone().unwrap_or_default(),
                    excluded: root_excluded,
                };
                crate::builder::cmake_root::write(&found, &manifest_dir, &spec)
                    .map_err(|e| eyre::eyre!("{e}"))?;
                // Issue 2343 — the roots this image had in older layouts, left
                // beside this one by a tree that outlived the change: the
                // configuration's (before issue 2287) and the bringup's
                // (before issue 2702).
                let key = cmake_configuration_key(&platform, &image, &bringup_dir);
                for old in [key.clone(), format!("{key}-{bringup}")] {
                    retire_legacy_cmake_root(&root.join("build"), &old, &manifest_dir);
                }
                retire_orphaned_image_roots(
                    &root.join("build"),
                    &bringup,
                    &bringup_dir,
                    &manifest_dir,
                );
                let rel_src = manifest_dir
                    .strip_prefix(&root)
                    .unwrap_or(&manifest_dir)
                    .display()
                    .to_string();
                // The configure. Its own step, not the handoff.
                //
                // The comment here used to say "configure and build in one
                // handoff", and the args only ever configured — so `nros build`
                // on a cmake workspace wrote a build system and produced no
                // binary. CMake cannot do both in one invocation at our 3.22
                // floor (`--workflow` is 3.25+), and stage 5 execs exactly one
                // command, so the configure moves to generation where it
                // belongs: it WRITES the build system, next to the root file
                // this stage just wrote. [`run`] performs it before the exec.
                let mut a = vec![
                    "-S".to_string(),
                    rel_src.clone(),
                    "-B".to_string(),
                    format!("{rel_src}/cmake"),
                ];
                // The preamble path is passed rather than discovered inside the
                // generated file, so the generated file stays workspace-agnostic.
                let preamble = bringup_dir.join("cmake/preamble.cmake");
                if preamble.is_file() {
                    a.push(format!("-DNROS_WS_PREAMBLE={}", preamble.display()));
                }
                // Issue 1827 — the bringup this image is built from. The
                // configure's board-facts lookup asked the WORKSPACE, and a
                // workspace with two bringups (`realtime-c`) is an ambiguity
                // the verb refuses, so FreeRTOS images there got no
                // `FREERTOS_PORT` and `zpico-sys` panicked.
                a.push(format!("-DNROS_BRINGUP_DIR={}", bringup_dir.display()));
                // phase-581 W3 (RFC-0140 D5) — the merged configuration catalog.
                a.extend(crate::builder::knob_catalog_arg(&root));
                // RFC-0103 D10f (phase-497 W2) — the image's resolved network.
                // `nros_board_net_c` renders the C initializer from it.
                if let Some(n) = &image_net {
                    crate::orchestration::image_net::write(&root.join("build"), &image_id, n)
                        .map_err(|e| eyre::eyre!("{e}"))?;
                    // owned-define: NROS_IMAGE_NET
                    a.push(format!(
                        "-D{}={}",
                        nros_board_facts::image_net::ENV,
                        n.text()
                    ));
                }
                // RFC-0094 D1, RFC-0120 D2 (phase-530 W4) — WHICH image this
                // configure builds, so its readers locate the answer configure
                // resolved (`nros locate configured`) by identity. Never the
                // path itself: the retired `-DNROS_RESOLVED_DIR` was cached, so
                // it outlived the run that passed it. Kept off the generated
                // file, which stays workspace-agnostic. A shared coordinate's
                // image (phase-530 W3) locates its coordinate's union the same
                // way: `nros configure` records that as the image's answer.
                if coordinate_dir.is_some() || resolved_dir.is_some() {
                    a.push(format!("-DNROS_CONFIGURED_PROJECT={}", root.display()));
                    a.push(format!("-DNROS_CONFIGURED_IMAGE={qual}"));
                }
                // Issue 2702 (ruled 2026-11-22) -- the configure is this
                // image's alone (its coordinate names it), so its readers of
                // the capability axes (`nros config show`, the entity
                // inventory, the sizing descriptor, the entry's codegen) read
                // the image's own. `NROS_FEATURE_IMAGE`, which only those
                // readers take; `NROS_IMAGE` means more on a hand-written root.
                a.push(format!("-DNROS_FEATURE_IMAGE={image_id}"));
                // #6351 -- the platform the image's board declares.
                a.push(declared_platform_arg(descriptor.platform));
                // RFC-0144 D3 -- a dynamic image's sysroot, located here and
                // handed to the board's toolchain file. Off the generated root,
                // which stays machine-independent.
                if let Some(s) = &image_sysroot {
                    a.push(format!("-DNROS_SYSROOT={}", s.path.display()));
                }
                // Issue 1653 (RFC-0100 Amendment 1, "D4 revised") — the BOARD
                // heap, resolved here at stage 4 for every road, handed to the
                // configure the way the triple is. The configure does not read
                // `nros-board.toml` and must not learn to (a second reader of
                // the board's knobs, the shape RFC-0064 R5 D4 removed);
                // `nano_ros_entry()` passes it to the descriptor producer as
                // `--heap-budget-bytes`, so `[target] heap_budget_bytes` is
                // stated and Cyclone's D11 boot check is armed on this road.
                // Absent when the board states no `[knobs.memory]
                // heap_bytes`, which keeps the field REFUSED -- "nobody said".
                a.push(board_heap_configure_arg(
                    descriptor,
                    &board,
                    nano_ros_root.as_deref(),
                ));
                // RFC-0135 D2 -- a board package's own CMake module.
                a.push(board_module_configure_arg(
                    descriptor,
                    &board,
                    nano_ros_root.as_deref(),
                ));
                // phase-462 W6c -- the board's `[board.rx]`, on the same terms.
                a.extend(board_rx_configure_args(descriptor));
                // Issue 1304 — the ROOT this generated file's
                // `find_package(nano_ros)` resolves against. `nano_rosConfig.cmake`
                // sits at the SDK root and is located through `nano_ros_ROOT`,
                // which only `activate.sh` exports — so on a host with no
                // sourced shell the configure died with "Could not find a package
                // configuration file provided by nano_ros", after `nros build`
                // had already resolved that very root.
                //
                // PASSED, not baked into the generated file, for the reason the
                // preamble above is: the file stays
                // workspace-agnostic and byte-identical across machines (W3.c),
                // which an absolute store path written into it would not be.
                //
                // Before `native_args` so a caller's own `-Dnano_ros_ROOT` still
                // wins: cmake takes the last definition on the line.
                if let Some(nr) = &nano_ros_root {
                    a.extend(crate::builder::nano_ros_root_args(nr));
                }
                // phase-478 I24 -- this `nros` is the codegen tool, whatever
                // the build dir cached. Before `cmake_args`, so a caller's own
                // `-D_NANO_ROS_CODEGEN_TOOL` still wins.
                a.extend(crate::builder::codegen_tool_arg());
                a.extend(image_build_type_args(
                    &platform,
                    &image_id,
                    image.profile.as_deref(),
                )?);
                // RFC-0117 D7: the image's committed arguments, then the caller's.
                // RFC-0117 D8 — the caller's arguments: the image's committed
                // ones, `--cmake-args=`, then `--`. A `-D` among them last time
                // and not now is undefined, or the cache keeps it in force.
                let committed = image.build.cmake_argv(&image_id)?;
                let mut user = committed.clone();
                user.extend(args.cmake_args.iter().cloned());
                crate::builder::build_args::warn_passthrough_once(
                    crate::builder::build_args::PassRoad::Cmake,
                    &args.native_args,
                );
                user.extend(args.native_args.iter().cloned());
                let undefine = crate::builder::build_args::image_cmake_drift(
                    &manifest_dir.join("cmake"),
                    &user,
                    args.dry_run,
                )
                .wrap_err("record the image's CMake arguments")?;
                if args.dry_run {
                    let committed_src = format!("[image.{image_id}.build] cmake_args");
                    for line in crate::builder::build_args::arg_sources(
                        "CMake",
                        &qual,
                        &[
                            ("dropped since the last configure", &undefine),
                            (committed_src.as_str(), &committed),
                            ("--cmake-args=", &args.cmake_args),
                            ("after `--`", &args.native_args),
                        ],
                    ) {
                        eprintln!("{line}");
                    }
                    eprintln!(
                        "  Note: {}.",
                        crate::orchestration::metadata_probe_cmake::PROBE_ARGS_RULE
                    );
                }
                a.extend(undefine);
                a.extend(user);
                // phase-439 W7 / phase-530 W3 -- the record's digest, so the
                // configure's entity producer may read the union instead of
                // recomposing it (`nros_resolved_entity_take`); the west arm's
                // rule, on this road.
                let configure = Handoff::new("cmake", a).in_dir(&root);
                cmake_configure = Some(
                    match coordinate_dir
                        .as_ref()
                        .and_then(|d| crate::resolve::entity_record_digest(d))
                    {
                        Some(digest) => {
                            configure.with_env(crate::resolve::ENTITY_RECORD_ENV, digest)
                        }
                        None => configure,
                    },
                );
                // A generated entry is a top-level target of the generated
                // root; a hand-written `src/<entry>` package is a subdirectory
                // (the fixture locator's two shapes).
                // RFC-0071 D19 — a NAMED owned entry's executable is whatever
                // its own CMakeLists.txt calls it, under `pkg/<name>/`.
                let owned_entry = match image.entry {
                    Some(_) => owned_entry_dir(&root, base_paths, &image_id, &image)
                        .ok()
                        .flatten(),
                    None => None,
                };
                let named_owned = owned_entry.is_some();
                if named_owned && !args.dry_run {
                    // Its executable is read back from CMake after the build.
                    crate::builder::cmake_file_api::request_codemodel(&manifest_dir.join("cmake"))
                        .wrap_err("ask CMake to name the owned entry's executable")?;
                }
                output = Some(crate::cmd::build_next::BuildOutput::CMake {
                    owned_entry,
                    build_dir: manifest_dir.join("cmake"),
                    executable: (!named_owned).then(|| {
                        // A hand-written CMake entry is a SUBDIR of the root,
                        // so its binary sits under its workspace-relative path.
                        hand_written_entry_dir(&root, base_paths, &image_id)
                            .ok()
                            .flatten()
                            .filter(|d| d.join("CMakeLists.txt").is_file())
                            .and_then(|d| {
                                d.strip_prefix(&root)
                                    .ok()
                                    .map(|rel| format!("{}/{want_entry}", rel.display()))
                            })
                            .unwrap_or_else(|| want_entry.clone())
                    }),
                });
                Some(
                    Handoff::new(
                        "cmake",
                        vec!["--build".to_string(), format!("{rel_src}/cmake")],
                    )
                    .in_dir(&root),
                )
            }
            Driver::West => {
                // GitHub #3899 (issue 2593) -- a west build takes its
                // optimisation from Zephyr's Kconfig, and this road passes no
                // build type, so a stated `profile` would be dropped without a
                // word. Refused, naming where Zephyr states it.
                if let Some(p) = image.profile.as_deref() {
                    let whose = if args.profile.is_some() {
                        format!("`--profile={p}` asks for image `{image_id}`")
                    } else {
                        format!("image `{image_id}` states profile `{p}`")
                    };
                    eyre::bail!(
                        "{whose}, which a Zephyr build does not \
                         read: Zephyr takes its optimisation from Kconfig. Remove `profile` and \
                         state CONFIG_SPEED_OPTIMIZATIONS, CONFIG_SIZE_OPTIMIZATIONS or \
                         CONFIG_DEBUG_OPTIMIZATIONS in a fragment the image's `os_config` names."
                    );
                }
                // RFC-0109 D8 (phase-514 W3a) — a C/C++ west application bakes
                // the bringup's lowered RMW file through `nano_ros_entry()`. A
                // Rust one gets it through the resolve directory (issue 2051):
                // the table it lowers to, which the module names to the Rust
                // lane's cargo build and `zephyr_component_main!` installs.
                // Without a resolve directory there is no carrier,
                // and baking nothing would boot the image on the board's
                // default router, so that one case still refuses.
                if !image_has_non_rust(&image, &bringup_dir) {
                    let text =
                        crate::orchestration::rmw_config::session_text(&bringup_dir, &image_id)
                            .map_err(|e| eyre::eyre!("{e}"))?;
                    match &resolved_dir {
                        Some(d) => crate::orchestration::rmw_config::write_west_session_file(
                            d,
                            text.as_deref(),
                        )
                        .map_err(|e| eyre::eyre!("{e}"))?,
                        None if text.is_some() => eyre::bail!(
                            // See issue 2051.
                            "`{qual}`: this build ran no resolve phase, which is what carries \
                             the bringup's lowered RMW file to a Rust Zephyr application's \
                             cargo build. Build it with `nros build`, or state \
                             the endpoint as the image's `locator`"
                        ),
                        None => {}
                    }
                    // phase-530 W3 (issue 2233, RFC-0120 D6 case 2) — the two
                    // answers a Rust west application's configure has no
                    // producer for: its message bounds and its sizing descriptor.
                    if let Some(d) = &resolved_dir {
                        resolve_rust_west_image(
                            &root,
                            base_paths,
                            d,
                            &bringup_dir,
                            &image_id,
                            &image,
                            descriptor,
                            &board,
                            nano_ros_root.as_deref(),
                            resolved.as_ref(),
                            stale,
                        )?;
                    }
                } else if let Some(d) = &resolved_dir {
                    // A C/C++ west application decides in its own configure
                    // (`nano_ros_entry()`); a decision left by an earlier Rust
                    // build of this image must not speak for it.
                    let stale = d.join(RESOLVED_SIZING_DECISION_NAME);
                    if stale.exists() {
                        std::fs::remove_file(&stale)
                            .wrap_err_with(|| format!("removing {}", stale.display()))?;
                    }
                }
                // Issue 1419 — a RUST west application (`rust_cargo_application()`)
                // calls no `nano_ros_entry()`, so the configure-time census check
                // a C/C++ Zephyr entry runs never reaches it. Stage 4 is that
                // road's one point that holds the model and the image before any
                // compile -- the cargo road's reason, one driver over. A C/C++
                // west application keeps its configure check.
                if !args.dry_run
                    && stage4_checks_census(
                        Driver::West,
                        descriptor.platform,
                        image_has_non_rust(&image, &bringup_dir),
                    )
                {
                    crate::cmd::entity_census::check_cargo_image(
                        &root,
                        &bringup_dir,
                        &image_id,
                        &image,
                    )
                    .wrap_err_with(|| {
                        format!(
                            // See issue 1419.
                            "`{qual}`: the census and the contract disagree, or the census no \
                             longer describes the code"
                        )
                    })?;
                }
                // W5 — overlays reach Zephyr through EXTRA_CONF_FILE and
                // APPLICATION_CONFIG_DIR. Never CONF_FILE: that suppresses
                // Zephyr's own boards/ and socs/ discovery entirely.
                // The application is resolved FIRST: its directory is where a
                // Zephyr app keeps its own `prj-*.conf`, so the overlay search
                // needs it (issue 0892).
                //
                // phase-470 W5.a (issue 1288) — GENERATE it where we can, and
                // fall back to LOCATING a hand-written one where we cannot.
                // Which of the two is not a heuristic:
                //
                // * `[image.<id>] entry = "<pkg>"` names a package, and a name
                //   is the answer to the ambiguity `west_application_dir`
                //   exists to resolve. It must keep working until W5.b retires
                //   the last hand-written application, and it is checked FIRST
                //   because `entry` may name a package whose name is NOT
                //   `<id>_entry` — `[image.zephyr_robot1] entry =
                //   "zephyr_entry_robot1"` is exactly that, so generation would
                //   otherwise kick in beside a package it never looked at.
                // * otherwise `generate_entry` writes one, unless a
                //   hand-written `src/<id>_entry` suppresses it (D13's
                //   migration is a DELETION — that check lives there).
                //
                // The generated application is found BY CONSTRUCTION. It cannot
                // be found by the `DEPLOY`-token scan below: a Zephyr entry's
                // `DEPLOY` names the PLATFORM, so that scan answers a question
                // about the board it never reads (issue 1517).
                //
                // * a STANDALONE leaf whose own `CMakeLists.txt` is a Zephyr
                //   application (`examples/zephyr/<lang>/<example>/`) IS the
                //   application. Generating one beside it pointed west at a
                //   directory with no `prj.conf` (C/C++: "No prj.conf file(s)
                //   was found") or demanded a selection facade for an entry
                //   nobody needs (Rust).
                let leaf_app = (image.entry.is_none())
                    .then(|| zephyr_leaf_application(&root, &bringup_dir))
                    .flatten();
                // phase-530 W4 (RFC-0120 D5) -- a standalone Zephyr C/C++ leaf's
                // census (C4: the module hook took it before W4) and its
                // message-bound seed (C5), so a host configure of it reads
                // derived sizes on its first pass and its producers are held
                // to them.
                if let Some(leaf) = &leaf_app
                    && !args.dry_run
                    && image_has_non_rust(&image, &bringup_dir)
                {
                    configure_zephyr_leaf(
                        leaf,
                        &image_id,
                        descriptor.platform,
                        resolved_dir.as_deref(),
                    )?;
                }
                let generated = if image.entry.is_some() || leaf_app.is_some() {
                    GeneratedEntry::default()
                } else {
                    generate_entry(
                        &root,
                        base_paths,
                        &bringup_dir,
                        &bringup,
                        &image_id,
                        &image,
                        descriptor,
                        &platform,
                        nano_ros_root.as_deref(),
                        image_has_non_rust(&image, &bringup_dir),
                        stale,
                    )?
                };
                let app = match (&generated.dir, leaf_app.as_ref()) {
                    (Some(d), _) | (None, Some(d)) => {
                        eprintln!("nros build:   west application → {}", d.display());
                        d.clone()
                    }
                    // Issue 3050 -- an entry `nros materialize` wrote at
                    // `src/<entry>` is this image's application, a C/C++ one
                    // too: it has no `package.xml` (only its CMakeLists), so
                    // the package walk below never saw it and the build fell
                    // back to the bringup ("doesn't contain a CMakeLists.txt").
                    // The same predicate `generate_entry` stopped at.
                    (None, None) => match owned_entry_dir(&root, base_paths, &image_id, &image)? {
                        Some(d) if image.entry.is_none() => d,
                        _ => west_application_dir(
                            &image_id,
                            &image,
                            descriptor,
                            &found,
                            &catalog,
                            &bringup_dirs,
                        )?
                        .unwrap_or_else(|| bringup_dir.clone()),
                    },
                };
                // Issue 2405 -- a HAND-WRITTEN C/C++ west application (an
                // `entry =` package, not generated) gets the message-bound seed
                // a generated one gets in `generate_entry`, over the same
                // closure plus the entry's own package. Without it the
                // configure's bound readers ran unseeded and the promise check
                // refused the derived answer the configure then composed.
                if generated.dir.is_none()
                    && leaf_app.is_none()
                    && !args.dry_run
                    && image_has_non_rust(&image, &bringup_dir)
                    && let Some(d) = &resolved_dir
                {
                    seed_hand_written_west_bounds(
                        &root,
                        base_paths,
                        d,
                        &bringup_dir,
                        &image_id,
                        &app,
                        &image,
                        stale,
                    )?;
                }
                // The board id WEST knows, not the one the image authored —
                // `<bringup>/boards/<board>/` is the directory Zephyr's own
                // `boards/<board>.conf` discovery runs under, and Zephyr knows
                // the west spelling. `[image.zephyr] board = "zephyr"` and
                // `board = "native_sim/native/64"` are the same board, so they
                // must reach the same directory.
                let west_board = descriptor.west_build_board(&board);
                let mut overlays = crate::builder::zephyr::resolve_in(
                    &bringup_dir,
                    Some(&app),
                    &west_board,
                    &image,
                )
                .map_err(|e| eyre::eyre!("{e}"))?;
                // Issue 2864 -- where each `os_config` fragment was found:
                // an application's or board's copy of a shared fragment
                // overrides the bringup's, so say which one this build reads.
                for (name, path, rung) in &overlays.fragment_origins {
                    eprintln!(
                        "nros build:   os_config `{name}` from {} ({})",
                        rung.describe(),
                        path.display()
                    );
                }
                // Issue 2679 D4 -- the image's OWN fragments: a fragment that
                // sets a symbol the board network file renders is refused.
                let image_fragments = overlays.extra_conf_file.clone();
                // Issue 1288 — the board package's own Zephyr files (base
                // `prj.conf`, `boards/<flat>.{conf,overlay}`) reach a
                // GENERATED application here, by the rule
                // `nano_ros_use_board()` applies to a hand-written one
                // (`board_projection::board_files`, one derivation for both).
                // Same position too. #6107: they go as
                // `-DNROS_BOARD_CONF_FILE`, which the nano-ros module merges
                // AHEAD of the application's CONF_FILE, so the bringup's
                // `prj.conf` and `boards/<board>.conf` override the board, and
                // the image's `conf` fragments (extras) override both. As the
                // head of EXTRA_CONF_FILE they merged after the application's
                // own files and won over them.
                //
                // Issue 2177 — a HAND-WRITTEN workspace application gets them
                // too, unless its own `CMakeLists.txt` calls
                // `nano_ros_use_board()`, which would add them a second time.
                // This used to read "a hand-written application owns its
                // preamble and gets nothing added", which assumed every one of
                // them calls it — and the one `nros new entry` scaffolds does
                // not. So `nros new entry … --board mps2-an385-zephyr` built an
                // image with no network driver, no address and no locator. A
                // standalone LEAF is excluded for the other reason: the module
                // hook already gives it its board's files (`NROS_LEAF_CONF`).
                let applies_board_files = generated.dir.is_some()
                    || (leaf_app.is_none() && !calls_nano_ros_use_board(&app));
                if applies_board_files {
                    if let Some(dir) = nano_ros_root.as_deref().and_then(|r| {
                        crate::orchestration::board_projection::descriptor_dir(descriptor, r)
                    }) {
                        let files =
                            crate::orchestration::board_projection::board_files(&west_board, &dir);
                        overlays.board_conf_file = files.conf_files();
                        // #6121 -- and its devicetree overlay, on its own
                        // variable: applied ahead of the application's
                        // overlays, not as the head of the extras.
                        if let Some(o) = files.board_overlay {
                            overlays.board_dtc_overlay_file = vec![o];
                        }
                    }
                }
                // Issue 2679 -- the image's board network file, rendered into
                // Zephyr's `NET_CONFIG_*` and appended LAST, after the board's
                // and the image's fragments. A standalone leaf gets it from
                // the module hook (`NROS_LEAF_CONF`), as it gets its board's
                // files.
                if leaf_app.is_none()
                    && let Some(n) = &image_net
                    && !n.interfaces.is_empty()
                {
                    let conf = zephyr_net_fragment(
                        descriptor,
                        &board,
                        nano_ros_root.as_deref(),
                        &image_id,
                        n,
                        &image_fragments,
                        &image.os_config_files(),
                        &root.join("build"),
                    )
                    .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
                    overlays.append_net_fragment(conf);
                }
                // issue 0892 — Zephyr is not like the other drivers, and the
                // handoff has to say so.
                //
                // cargo and cmake let us OWN the root: we generate it from the
                // images and hand the tool a directory we wrote. west does not
                // work that way. The user owns the west workspace (`.west/`,
                // `zephyr/`, `modules/nano-ros/`, `apps/`), the application is a
                // stock Zephyr app whose `prj.conf` and `CMakeLists.txt` carry
                // authored Kconfig no image declaration expresses (RFC-0065
                // D5), and `west` refuses to run outside that workspace.
                //
                // So: point at the real APPLICATION, run from the USER's
                // workspace, and when that workspace cannot be found, print the
                // command instead of emitting one that cannot work. That last
                // part is `nros setup --system`'s sudo boundary applied here —
                // compose the command, hand it over, do not pretend.
                // `west build` has two argument zones and our single `--` can
                // only name one, so the passthrough is SPLIT by west's own flag
                // list rather than dropped whole into the second zone: that put
                // `-- --pristine` in front of cmake, which failed as
                // `CMake Error: Unknown argument --pristine`, naming the wrong
                // tool for the user's mistake.
                let (west_extra, mut cmake_extra) =
                    crate::builder::zephyr::split_native_args(&args.native_args)
                        .map_err(|e| eyre::eyre!("{e}"))?;
                // `--cmake-args` belong to CMake whatever their spelling, so
                // they skip the west/cmake split and go to the second zone.
                crate::builder::build_args::warn_passthrough_once(
                    crate::builder::build_args::PassRoad::West,
                    &cmake_extra,
                );
                cmake_extra.extend(image.build.cmake_argv(&image_id)?);
                cmake_extra.extend(args.cmake_args.iter().cloned());

                // `west_board` is resolved above, beside the overlay directory
                // it also names — one rule, on the descriptor
                // (`BoardDescriptor::west_build_board`, issue 1517). It used to
                // be spelled here and read only the OUTER `west_board`, which
                // no in-tree descriptor declares, so `nros build fvp` emitted
                // `-b fvp-aemv8r-smp` for a descriptor that states
                // `fvp_baser_aemv8r/fvp_aemv8r_aarch64/smp`.
                let mut a = vec!["build".to_string(), "-b".to_string(), west_board.clone()];
                // #6000 -- an owned entry that builds several programs: one
                // sysbuild image each (the module's sysbuild hook adds them).
                // The census taken above lists them; one program keeps the
                // plain west build, byte for byte.
                let zephyr_programs: Option<Vec<String>> =
                    if image.entry.is_some() && generated.dir.is_none() {
                        crate::cmd::entity_census::owned_programs(&root, &bringup, &image_id)
                    } else {
                        None
                    };
                if overlays.sysbuild || zephyr_programs.is_some() {
                    a.push("--sysbuild".to_string());
                }
                // A sysbuild build of several programs gets its own dir: its
                // layout (one image dir per program) is not a plain build's.
                let own_west_dir = {
                    let d = west_build_dir(&root, &platform, &image, &bringup, &image_id);
                    match &zephyr_programs {
                        Some(_) => d.with_file_name(format!(
                            "{}_sysbuild",
                            d.file_name().unwrap_or_default().to_string_lossy()
                        )),
                        None => d,
                    }
                };
                // Each program's image: the first is sysbuild's default image,
                // named after the application dir; the others are their own.
                let program_images: Vec<(String, String)> = zephyr_programs
                    .iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, p)| {
                        let image_name = if i == 0 {
                            app.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| p.clone())
                        } else {
                            p.clone()
                        };
                        (p.clone(), image_name)
                    })
                    .collect();
                // Issue 1669 -- each image configures into its OWN build dir,
                // `build/<coordinate>/<image>_west`, unless the caller names
                // one (`-- -d <dir>`, which the fixture lanes do: theirs wins).
                // West's default is `build/` under the cwd, which is the
                // workspace root here -- nros's own `build/` -- so the first
                // Zephyr image's tree landed beside the coordinate directories
                // and a second image of the same workspace was refused ("is
                // for application …, but source directory … was specified").
                // In the FIRST zone and before the positional: `-d` takes one
                // value, so it cannot swallow the application path.
                output = Some(crate::cmd::build_next::BuildOutput::West {
                    build_dir: if names_west_build_dir(&west_extra) {
                        crate::cmd::build_next::west_dir_from_args(&west_extra, &root)
                    } else {
                        Some(own_west_dir.clone())
                    },
                    programs: program_images.clone(),
                });
                if !names_west_build_dir(&west_extra) {
                    record_dirs.push(own_west_dir.clone());
                    a.push("-d".to_string());
                    a.push(own_west_dir.display().to_string());
                }
                a.push(app.display().to_string());
                // Issue 2281 -- the dir a repeat of the same command may build
                // without re-configuring: only nros's own dir, and only when
                // the caller handed west nothing of its own (a `-p`, a `-t`,
                // a `-d` are west's to act on).
                // Issue 3050 -- nros's own build dir configured for ANOTHER
                // application: `nros materialize` moved the image's entry from
                // the generated `build/<coord>/<entry>` to `src/<entry>`, and
                // west refuses a build dir whose cached application differs
                // ("please clean it, use --pristine …"). That rebuild is the
                // only answer, so it is made here, once, and said; a dir the
                // caller named with `-d` stays west's to judge.
                let own_dir_moved_app = (!names_west_build_dir(&west_extra)
                    && !west_extra_pristine_always(&west_extra))
                .then(|| own_west_dir.clone())
                .and_then(|dir| west_cache_other_application(&dir, &app).map(|old| (dir, old)));
                let reuse_dir = (west_extra.is_empty() && own_dir_moved_app.is_none())
                    .then(|| own_west_dir.clone());
                // AFTER the application path, which looks unusual and is the
                // point. `-p`/`--pristine` takes an OPTIONAL value
                // (`nargs='?'`), so argparse greedily reads whatever follows —
                // put it before the positional and west takes the application
                // path as the pristine mode:
                //
                //   west build: error: argument -p/--pristine: invalid choice:
                //   '…/src/zephyr_entry' (choose from 'auto', 'always', 'never')
                //
                // Placing the user's options last is correct for every flag
                // shape without this code having to model west's argparse
                // arities, and west accepts options after the positional.
                // Issue 2916 -- read before `west_extra` moves into the line.
                let cache_check_dir = if names_west_build_dir(&west_extra) {
                    crate::cmd::build_next::west_dir_from_args(&west_extra, &root)
                } else {
                    Some(west_build_dir(
                        &root, &platform, &image, &bringup, &image_id,
                    ))
                };
                let mut pristine_always = west_extra_pristine_always(&west_extra);
                a.extend(west_extra);
                if let Some((dir, old)) = &own_dir_moved_app {
                    // Said once per directory: a build plans more than once.
                    static SAID: std::sync::Mutex<BTreeSet<PathBuf>> =
                        std::sync::Mutex::new(BTreeSet::new());
                    if SAID.lock().map_or(true, |mut s| s.insert(dir.clone())) {
                        eprintln!(
                            "nros build: `{image_id}`: {} was configured for the application {}; \
                         the image's application is now {} (materialised), so it is rebuilt \
                         from scratch (`-p always`)",
                            dir.display(),
                            old.display(),
                            app.display()
                        );
                    }
                    a.push("-p".to_string());
                    a.push("always".to_string());
                    pristine_always = true;
                }
                // GitHub #6837 -- a build dir configured against another tree of
                // the SAME Zephyr line (a gate's private copy of the shared
                // workspace, then the shared one again, or the reverse) is
                // rebuilt from scratch for this tree, saying so. Issue 2916's
                // refusal below stays for a different LINE, which is the case
                // it was written for: there the wrong line's checks ran.
                if let (false, false, Some(dir)) = (pristine_always, args.dry_run, &cache_check_dir)
                {
                    if let Some(z) =
                        zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor)
                    {
                        if let Some(cached) = west_cache_other_zephyr_base(dir, &z) {
                            if same_zephyr_line_or_gone(&cached, &z) {
                                eprintln!(
                                    "nros build: `{image_id}`: {} was configured against {}, \
                                     another tree of this Zephyr line; rebuilt from scratch \
                                     for {} (`-p always`)",
                                    dir.display(),
                                    cached.display(),
                                    z.display()
                                );
                                a.push("-p".to_string());
                                a.push("always".to_string());
                                pristine_always = true;
                            }
                        }
                    }
                }
                let west_opts = crate::builder::zephyr::west_args(&overlays);
                // RFC-0120 D2 (phase-530 W4) — no resolve path on the west
                // line: the module hook runs `nros configure` for the image it
                // renders and locates the answer by identity, exactly as a
                // plain `west build` does, so the two roads read one answer.
                let mut resolved_opt: Vec<String> = Vec::new();
                // #6351 -- the platform the image's board declares, so an
                // application that is not a Zephyr app is refused at configure
                // instead of building for the host.
                resolved_opt.push(declared_platform_arg(descriptor.platform));
                // Issue 1653's west half -- the board heap, on the same
                // configure line the cmake arm hands it on. West emits no root
                // (RFC-0065 D3), but its second argument zone IS a cmake
                // command line, and the entry's descriptor producer reads the
                // cache variable the same way on both roads. A bare `west
                // build` passes nothing and the field stays refused, exactly as
                // a bare `cmake` does.
                resolved_opt.push(board_heap_configure_arg(
                    descriptor,
                    &board,
                    nano_ros_root.as_deref(),
                ));
                resolved_opt.extend(board_rx_configure_args(descriptor));
                resolved_opt.extend(board_snippets_configure_arg(descriptor));
                // Issue 2629 -- the FVP model's parameters, on the configure
                // line both run roads read back from `build.ninja`.
                resolved_opt.extend(fvp_extra_flags_configure_arg(
                    descriptor, &image, &image_id,
                )?);
                // phase-530 W2 -- an application that holds its own
                // `system.toml` (a leaf) may declare several images, and the
                // module hook selects one with `-DNROS_IMAGE`, as the cmake
                // leaf road passes it. Without it the hook rendered the leaf's
                // DEFAULT image over the asked one's conf files.
                if app
                    .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                    .is_file()
                {
                    resolved_opt.push(format!("-DNROS_IMAGE={image_id}"));
                } else if image.entry.is_some() && generated.dir.is_none() {
                    // Issue 2436 -- a HAND-WRITTEN entry is the image the
                    // bringup's `entry =` names, so it gets the statement a
                    // generated application writes into its own CMakeLists
                    // (`west_app::image_statement_cmake`). Without it the
                    // module hook saw an application with no `system.toml`
                    // and treated it as a guest: no `nros configure`, no
                    // seeds read, and no API row, so a TYPED entry missed
                    // the C++ runtime headers.
                    resolved_opt.extend(hand_written_image_args(&app, &bringup_dir, &image_id));
                    // Issue 2862 -- an owned C/C++ entry sized by its census
                    // (the cmake road's predicate, issue 2433): the module
                    // records its census facts before any reader.
                    if image_has_non_rust(&image, &bringup_dir)
                        && crate::cmd::entity_census::owned_entry_census_applies(&bringup_dir, &app)
                    {
                        resolved_opt.push(format!("-DNROS_OWNED_ENTRY={}", app.display()));
                    }
                    // Issue 2876 -- and the workspace's interface packages,
                    // the search path a generated app writes before its
                    // `find_package(Zephyr)` (issue 2610). An owned entry's
                    // CMakeLists is the user's, so it rides the west line.
                    resolved_opt.extend(crate::cmd::configure::owned_interface_search_arg(
                        &root, base_paths,
                    ));
                }
                // Issue 3090 -- the store's own west workspace carries the
                // patch set THIS release ships, applied (and reported) when it
                // records another one. A workspace the user named is theirs:
                // the patch check still refuses it with the remedy.
                if let Some(nr) = nano_ros_root.as_deref() {
                    ensure_store_zephyr_patchset(
                        nr,
                        zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor).as_deref(),
                    )
                    .map_err(|e| eyre::eyre!("`{qual}`: {e:#}"))?;
                }
                // Issue 1867 -- the image's `nros` module is THIS checkout. The
                // store workspace's manifest project carries none (issue 1258),
                // so without this every image built against it aborted at
                // Kconfig on `undefined symbol NROS`.
                if let Some(nr) = nano_ros_root.as_deref() {
                    // Issue 2861 -- an OWNED entry's own workspace modules ride
                    // the same `-D`; a generated app appends its set from its
                    // CMakeLists. One derivation: `owned_entry_zephyr_modules`.
                    let mut owned_modules = if image.entry.is_some() && generated.dir.is_none() {
                        owned_entry_zephyr_modules(&root, base_paths, &app)
                            .map_err(|e| eyre::eyre!("`{qual}`: {e}"))?
                    } else {
                        Vec::new()
                    };
                    // Issue 3051 -- and the modules the BOARD states
                    // (`[board.zephyr] modules`), on both roads: a generated
                    // app appends only its workspace modules to this entry.
                    owned_modules.extend(
                        board_zephyr_modules(
                            descriptor,
                            &board,
                            zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor)
                                .as_deref(),
                        )
                        .map_err(|e| eyre::eyre!("`{qual}`: {e}"))?,
                    );
                    // Issue 3090 (D3) -- a project's own zephyr-lang-rust goes
                    // LAST, so it is the one Zephyr resolves over the
                    // workspace's.
                    lang_rust_last(&mut owned_modules);
                    resolved_opt.push(crate::builder::zephyr::image_module_arg(nr, &owned_modules));
                    // Issue 1998 -- and the root the generated app's
                    // `find_package(nano_ros)` imports. The cmake roads pass it
                    // (issue 1304); without it a west configure died with
                    // "Could not find a package configuration file provided by
                    // nano_ros". Before `cmake_extra`, so a caller's own
                    // `-Dnano_ros_ROOT` still wins.
                    resolved_opt.extend(crate::builder::nano_ros_root_args(nr));
                }
                // phase-478 I24 -- this `nros` is the codegen tool, whatever
                // the build dir cached (the Zephyr lane adopts it into
                // `_NROS_ZEPHYR_CODEGEN_TOOL`). Before `cmake_extra`.
                resolved_opt.extend(crate::builder::codegen_tool_arg());
                // Issue 2314 -- and the workspace a Rust entry's `nros::main!`
                // indexes for its bringup. Without it the walk up from the
                // generated entry stopped at that entry's own `[workspace]`
                // table in any workspace with no `.colcon_workspace`.
                resolved_opt.push(crate::builder::workspace_root_arg(&root));
                // phase-581 W3 (RFC-0140 D5) -- the merged configuration catalog.
                resolved_opt.extend(crate::builder::knob_catalog_arg(&root));
                // #6000 -- the programs, and the names of the carriers this run
                // passes: sysbuild hands an image its variables only through
                // `zephyr_get`, so the module imports exactly these (never an
                // entry an earlier configure left in the sysbuild cache).
                if let Some(programs) = &zephyr_programs {
                    resolved_opt.extend(sysbuild_program_args(programs, &resolved_opt));
                }
                let mut tail: Vec<String> = Vec::new();
                tail.extend(west_opts);
                tail.extend(resolved_opt);
                tail.extend(cmake_extra);
                // Issue 2248 -- `west build` re-runs CMake whenever it is given
                // cmake options, so passing the same ones on every `nros build`
                // cost a configure per invocation. When the build dir's cache
                // already holds every one of them, west gets none and ninja
                // decides whether to re-configure, exactly as on a plain
                // `west build -d <dir>`.
                let west_dir = output.as_ref().and_then(|o| match o {
                    crate::cmd::build_next::BuildOutput::West { build_dir, .. } => {
                        build_dir.clone()
                    }
                    _ => None,
                });
                // Issue 3050 -- never under a pristine build: `-p always` wipes
                // the cache that held them, so the configure would run with
                // none (measured: no nano-ros module, every `NROS_*` symbol
                // undefined). That held for a caller's own `-p always` too.
                let already = !pristine_always
                    && west_dir
                        .as_deref()
                        .is_some_and(|d| west_build_dir_already_configured(d, &tail));
                if !tail.is_empty() && !already {
                    // Everything after `--` is a cmake option for the app.
                    a.push("--".to_string());
                    a.extend(tail);
                }
                // Resolved here, ENFORCED at exec. A plan is an answer to
                // "what would you run", and `--dry-run` must be able to answer
                // it from a machine with no west workspace at all — refusing
                // there withholds the very command the message tells the user
                // to run. `plan_builds` is also how the pipeline tests assert
                // driver selection, which needs no workspace either.
                let zbase = zephyr_base(&root, args.zephyr_workspace.as_deref(), descriptor);
                if zbase.is_none() && !args.dry_run {
                    let opts = crate::builder::zephyr::west_args(&overlays);
                    let line = format!(
                        "west {}{}{}",
                        a.join(" "),
                        if opts.is_empty() { "" } else { " -- " },
                        opts.join(" ")
                    );
                    // Issue 2909 -- typed, so `nros configure` treats it as a
                    // host refusal (skip with a stamp), not a broken image.
                    return Err(crate::builder::preflight::ZephyrAbsent(format!(
                        "no Zephyr found, so `west build` cannot be run for \
                         `{image_id}`.\n\n\
                         Zephyr differs from the other drivers: YOU own the west \
                         workspace and the application. `west build` needs a \
                         Zephyr — with `ZEPHYR_BASE` set it runs from anywhere, \
                         which is how a FREESTANDING application (one outside the \
                         west workspace) builds.\n\n\
                         Point nros at your workspace:\n\n    \
                         nros build {image_id} --zephyr-workspace <dir>\n\n\
                         where <dir> contains `zephyr/`. Or set it once for the \
                         shell:\n\n    \
                         export NROS_ZEPHYR_WORKSPACE=<dir>\n\n\
                         or run west yourself:\n\n    {line}\n\n\
                         (searched: --zephyr-workspace, $ZEPHYR_BASE, \
                         $NROS_ZEPHYR_WORKSPACE, \
                         $NROS_HOME/workspaces/zephyr/<line>, \
                         <workspace>/zephyr-workspace, \
                         ../nano-ros-workspace[-4.4]; <line> is {zline}, \
                         the board's)",
                        zline = board_zephyr_line(
                            std::env::var("NROS_ZEPHYR_VERSION").ok(),
                            descriptor
                        )
                        .unwrap_or_else(|_| zephyr_line(None))
                    ))
                    .into());
                }
                // Issue 2916 -- a build dir configured against ANOTHER Zephyr
                // tree (the other line) keeps that tree: Zephyr re-reads the
                // cached `ZEPHYR_BASE` over the environment's, so the build
                // ran the wrong line's checks (a 3.7 build asking for 4.4's
                // Python 3.12) against the wrong tree. Refused here, before
                // west, naming both trees and the one flag that rebuilds the
                // dir for this one; west's own `-p auto` does not notice a
                // different Zephyr.
                if let (Some(z), Some(dir), false, false) =
                    (&zbase, &cache_check_dir, pristine_always, args.dry_run)
                {
                    if let Some(cached) = west_cache_other_zephyr_base(dir, z) {
                        eyre::bail!(
                            "the build directory for `{image_id}` was configured \
                             against a different Zephyr tree:\n\n    \
                             build dir:      {}\n    \
                             configured for: {}\n    \
                             this build:     {}\n\n\
                             Zephyr keeps the tree a build directory was first \
                             configured with, so building on would mix the two. \
                             Rebuild it from scratch for this tree:\n\n    \
                             nros build {image_id} -- -p always\n\n\
                             (or pass `-- -d <dir>` to keep both builds).",
                            dir.display(),
                            cached.display(),
                            z.display()
                        );
                    }
                }
                // Run from the nros workspace with ZEPHYR_BASE set, which is
                // exactly what `west-fixtures.sh` does and what makes a
                // freestanding application work. No cwd gymnastics: the
                // application path is absolute.
                // #6093 -- the interpreter west runs under, by the shell
                // road's rule (`nros_zephyr_python`): the workspace's own venv
                // when it is usable at the tree's Python floor, never whichever
                // `west` comes first on PATH. Run as `<python> -m west`, so
                // west hands that interpreter to CMake as `WEST_PYTHON`; the
                // user's PATH is not changed, so tools that need the system
                // python still get it.
                let west_py = zbase
                    .as_deref()
                    .map(|z| crate::builder::zephyr::west_python(z, nano_ros_root.as_deref()));
                if let (Some(crate::builder::zephyr::WestPython::Unusable { floor, venv }), false) =
                    (&west_py, args.dry_run)
                {
                    let floor = floor.as_deref().unwrap_or("its floor");
                    eyre::bail!(
                        "no Python can build `{image_id}`: this Zephyr tree needs \
                         Python {floor} or newer with west installed, and none was \
                         found.\n\n    \
                         checked: $NROS_PYTHON, {}/bin/python3, the checkout's \
                         scripts/zephyr/.venv, python3 on PATH\n\n\
                         nano-ros does not create Python environments. Make the \
                         workspace's venv, then build again:\n\n    \
                         uv venv --python {floor} {venv}\n    \
                         {venv}/bin/python -m pip install west pyelftools PyYAML \
                         pykwalify packaging jsonschema anytree\n\n\
                         or point NROS_PYTHON at an interpreter that has them.",
                        venv.display(),
                        venv = venv.display(),
                    );
                }
                let h = match &west_py {
                    Some(crate::builder::zephyr::WestPython::Interpreter(py)) => {
                        let mut v = vec!["-m".to_string(), "west".to_string()];
                        v.extend(a);
                        Handoff::new(py.as_os_str(), v)
                    }
                    _ => Handoff::new("west", a),
                }
                .in_dir(&root);
                let mut h = match &zbase {
                    Some(z) => h.with_env("ZEPHYR_BASE", z.as_os_str()),
                    None => h,
                };
                // Issue 2147 -- the toolchain, by the fixture roads' rule
                // (`nros_zephyr_sdk_env`, issue 1811): always a variant, so
                // CMake 4 never meets Zephyr's empty `if()` operand, and for an
                // SDK board the SDK the tree's `SDK_VERSION` pins, never the
                // registry's first. A missing pin refuses at exec, like a
                // missing Zephyr, so `--dry-run` still prints the command.
                if let Some(z) = &zbase {
                    match west_toolchain(&west_board, z, nano_ros_root.as_deref()) {
                        Ok(t) => {
                            h = h.with_env("ZEPHYR_TOOLCHAIN_VARIANT", t.variant);
                            if let Some(sdk) = t.sdk {
                                h = h.with_env("ZEPHYR_SDK_INSTALL_DIR", sdk);
                            }
                        }
                        Err(e) if !args.dry_run => eyre::bail!("{e}"),
                        Err(_) => {}
                    }
                }
                // phase-439 W7 -- the configure may READ the resolve's entity
                // inventory only over a current configure: the digest rides the
                // environment, which ninja's own re-runs of cmake inherit and a
                // later reconfigure of the same build dir does not. (Since
                // phase-530 W4 the module hook also runs `nros configure` itself
                // and says so, which is the same guarantee on a plain `west
                // build`.) The record covers the registered rows, the model and
                // the workspace, not the probe sidecars that floor the counts.
                let h = match resolved_dir
                    .as_ref()
                    .and_then(|d| crate::resolve::entity_record_digest(d))
                {
                    Some(digest) => h.with_env(crate::resolve::ENTITY_RECORD_ENV, digest),
                    None => h,
                };
                // GitHub #7713 -- the image's prefix maps, for the module's
                // C compiles and both cargo lanes (`_nros_stack_floor_path_map`),
                // the west workspace's modules (zephyr-lang-rust) included.
                // Before the digest, so a moved checkout or store reconfigures.
                let mut h = h;
                crate::builder::path_maps::push_west_define(
                    &mut h,
                    crate::builder::path_maps::PathMaps::for_west_build(
                        nano_ros_root.as_deref(),
                        Some(&root),
                        zbase.as_deref(),
                    )
                    .cmake_define(),
                );
                // Issue 2281 -- last, so the digest covers the whole command,
                // the record digest above included.
                Some(crate::builder::zephyr::configure_once(
                    h,
                    reuse_dir.as_deref(),
                ))
            }
        };

        // Issue 2149 — the cargo road's NuttX kernel stage (the cmake road's
        // board module provisions its own).
        let nuttx_kernel = match (driver, nano_ros_root.as_deref()) {
            (Driver::Cargo, Some(nr)) => nuttx_kernel_step(descriptor, nr)
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?,
            _ => None,
        };
        let sizing_descriptor = sizing_descriptor_at(&SizingAt {
            driver,
            root: &root,
            platform: &platform,
            image: &image,
            bringup: &bringup,
            bringup_dir: &bringup_dir,
            image_id: &image_id,
            entry: &want_entry,
            rust_only: !image_has_non_rust(&image, &bringup_dir),
            resolved_dir: resolved_dir.as_deref(),
            output: output.as_ref(),
        });
        out.push(ResolvedBuild {
            sizing_descriptor,
            kernel: nuttx_kernel,
            configure: cmake_configure.or(cargo_prepare),
            entry_root,
            cmake_build_dir: cmake_build_dir_for(
                driver,
                &platform,
                &image,
                &bringup,
                &image_id,
                &bringup_dir,
            ),
            qualified: qual,
            board,
            platform,
            driver,
            handoff,
            // `image` is already merged with `[image_defaults]` by the
            // resolver, so this is the image's effective answer rather than
            // only what its own block spelled.
            rmw: image.rmw.clone(),
            entry_package: Some(want_entry.clone()),
            launch_exec: image
                .entry
                .as_deref()
                .and_then(|e| launch_exec_for(&bringup_dir, &image, e)),
            target: descriptor.target.clone(),
            profile: image.profile.clone(),
            record: crate::orchestration::project_lock::BuildRecord {
                project: root.clone(),
                cargo_roots,
                cargo_settings,
                build_dirs: record_dirs,
            },
            capabilities: owned_caps(&bringup_dir, Some(&image_id)),
            stack_floor_image: image.stack_floor_image.clone(),
            link: image.link,
            sysroot: image_sysroot.clone(),
            stack_floor: None,
            stack_floor_raise: image.stack_floor
                == Some(crate::orchestration::image::StackFloorMode::Raise),
            output,
            descriptor: Some(descriptor.clone()),
            run_tables: crate::cmd::run_plan::ImageTables {
                // GitHub #7116.
                guest_udp_ports: crate::orchestration::rmw_config::dds_guest_ports(
                    &bringup_dir,
                    &image_id,
                )
                .map_err(|e| eyre::eyre!("{e}"))?,
                ..crate::cmd::run_plan::ImageTables::from_block(&image, image_net.as_ref())
            },
            package_depends: None,
        });
    }
    // GitHub #6760.
    if planning == Planning::Generate {
        // A build plans more than once; each warning is said once.
        static SAID: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
        for line in batch_burst_warnings(&root, &bringups, &burst_images, stale) {
            if SAID
                .lock()
                .map(|mut s| s.insert(line.clone()))
                .unwrap_or(true)
            {
                eprintln!("nros: warning: {line}");
            }
        }
    }
    // Issue #5456 -- `--all` on a line no image of the workspace builds on
    // selects nothing, which is a refusal, never an empty success.
    if out.is_empty() && !off_line.is_empty() {
        eyre::bail!(
            "no image of this workspace builds on the selected Zephyr line:\n  {}",
            off_line.join("\n  ")
        );
    }
    // #7622 -- nothing left to build: the refusals are the whole answer.
    if out.is_empty() {
        let refused = REFUSED_CONSUMERS.with(|r| r.borrow().clone());
        if !refused.is_empty() {
            take_refused_consumers();
            eyre::bail!("{}", refused_consumers_message(&refused));
        }
    }
    Ok(out)
}

/// #7622 -- the error `nros build --all` ends with when it left images out
/// because their models were refused.
fn refused_consumers_message(refused: &[String]) -> String {
    format!(
        "{} image(s) not built because the model they launch was refused:\n  {}",
        refused.len(),
        refused.join("\n  ")
    )
}

/// phase-445 W4b — stages 2–4 for a single-package Rust leaf, or `None` when
/// `root` is not one (`cmd::leaf_settings::resolve`), leaving every other shape
/// to the workspace road unchanged.
///
/// The image is the leaf's own `[image.<id>]`; the build is the leaf's own
/// manifest, handed its generated settings file:
///
/// ```text
///   cargo build --manifest-path <leaf>/Cargo.toml --config <leaf>/build/<image>/nros-cargo.toml
/// ```
///
/// run from the directory ABOVE the leaf — see `cmd::leaf_settings` for the
/// measured reason (the leaf's own `.cargo/` would double the board's link
/// flags until W6 deletes it).
fn plan_single_package(
    args: &Args,
    root: &std::path::Path,
    planning: Planning,
    stale: StaleModel,
) -> Result<Option<Vec<ResolvedBuild>>> {
    // issue 1641 — the one ladder, not a hand-spelled one. This was
    // `explicit > env > walk-up`, the order 1510 fixed in `nano_ros_root` and
    // left standing here; RFC-0103 D6 (amended) has since removed the env rung.
    let Some(nros_root) =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), root)
    else {
        // The workspace road reports a missing checkout in its own words.
        return Ok(None);
    };
    // ---- stage 2 — the image: the one named, else the leaf's own rule -----
    //
    // Issue 1305 — a leaf may declare several images (one per RMW and ROS
    // edition). They share ONE generated selection package and ONE
    // `generated/` tree, so one image is built per invocation: two in one plan
    // would each rewrite what the other compiles against.
    let Some(pkg) = crate::cmd::leaf_settings::leaf_package(root) else {
        return Ok(None);
    };
    let named: Vec<&str> = args
        .images
        .iter()
        .map(|w| match w.split_once(':') {
            Some((p, id)) if p == pkg => id,
            _ => w.as_str(),
        })
        .collect();
    let image = match named.as_slice() {
        [] => None,
        [one] => Some(*one),
        many => eyre::bail!(
            // See issue 1305.
            "{} is a single-package leaf: build one image per `nros build` (asked for {}). \
             Its images share one generated selection package and one `generated/` tree, so build them one after another.",
            root.display(),
            many.join(", ")
        ),
    };
    let Some(img) = crate::cmd::leaf_settings::resolve_image(root, &nros_root, image)? else {
        return Ok(None);
    };
    plan_leaf_image(args, root, &nros_root, planning, img, stale)
}

/// Stage 1 over the source roots `--base-paths` names (or the default ones):
/// the ONE root list ([`crate::cmd::ws::source_roots`]), with the build's
/// `--allow-overriding` settling a duplicate package (phase-527 W2d).
fn discover_sources(
    args: &Args,
    root: &std::path::Path,
    members: &[PathBuf],
) -> Result<discover::Discovered> {
    let sources = crate::cmd::ws::source_roots(root, &args.selection.sources.base_paths)?;
    // Read only when the flag needs it; a duplicate reads the declarations
    // itself, so a clean workspace never pays for (or prints notes from) it.
    let policy = if args.allow_overriding.is_empty() {
        None
    } else {
        crate::provider_overrides::policy(root, &args.allow_overriding).ok()
    };
    discover::discover_in(root, &sources, members, policy.as_ref()).map_err(|e| eyre::eyre!("{e}"))
}

/// The selection flags on a single-package leaf: every name must be the
/// package, and skipping it leaves nothing. `--build-base`, `--base-paths` and
/// more than one parallel worker have nothing to act on in one package with a
/// fixed `build/<image>/`, so they are refused rather than ignored.
fn check_leaf_selection(args: &Args, root: &std::path::Path, package: &str) -> Result<()> {
    for (_, names) in args.selection.selection().flags() {
        for p in names {
            if p != package {
                eyre::bail!(
                    "`{p}` is not a package here: {} is a single-package example (`{package}`).",
                    root.display()
                );
            }
        }
    }
    if !args.selection.packages_skip.is_empty() {
        eyre::bail!(
            "`--packages-skip {package}` leaves nothing to build: {} is a single-package \
             example.",
            root.display()
        );
    }
    if !args.selection.sources.base_paths.is_empty() {
        eyre::bail!(
            "`--base-paths` looks for packages in a workspace; {} is a single package.",
            root.display()
        );
    }
    refuse_image_mode_flags(args, "a single-package example")
}

/// The prune that follows seeding a leaf's lock from the pin set: `cargo
/// update --workspace` over the leaf's own root and generated settings
/// (`build --manifest-path <m> --config <c>`, resolved instead of built),
/// because `--frozen` cannot prune a seed down to the leaf's graph
/// (RFC-0104 D3). One spelling for `nros build` (stage 4, as a handoff) and
/// `nros configure` (C1, run directly -- phase-530 W1, Ruling R10).
pub(crate) fn leaf_lock_prune(
    img: &crate::cmd::leaf_settings::LeafImage,
    offline: bool,
) -> Handoff {
    let (cwd, a) = crate::cmd::leaf_settings::build_command(img);
    let mut u = vec!["update".to_string(), "--workspace".to_string()];
    u.extend(a[1..].iter().cloned());
    if offline {
        u.push("--offline".to_string());
    }
    with_rust_channel(
        Handoff::new("cargo", u).in_dir(&cwd),
        img.rust_channel.as_deref(),
    )
}

/// `--build-base`, where the unit is an image rather than a package. Refused,
/// never ignored: a flag that is accepted and does nothing reads as though it
/// worked.
fn refuse_image_mode_flags(args: &Args, what: &str) -> Result<()> {
    if let Some(b) = &args.build_base {
        eyre::bail!(
            "`--build-base {}`: {what} builds into a fixed place under `build/`, which \
             `nros dev image facts`, the cmake module and the test fixtures read, so one build \
             cannot move it. `--build-base` applies to a workspace with no bringup, where each \
             package has its own build directory.",
            b.display()
        );
    }
    Ok(())
}

/// The value parser of the hidden `--parallel-workers`: always an error, so a
/// command pasted from colcon stops before anything runs and names `-j`.
fn refuse_parallel_workers(v: &str) -> std::result::Result<u16, String> {
    Err(format!(
        "nros build has no `--parallel-workers`. colcon counts packages there because it \
         has no shared job pool; every tool under `nros build` shares one, so the knob is \
         the job count: `nros build -j {v}`. Leave it out to use every CPU."
    ))
}

/// Stages 3–4 for one resolved image of a single-package leaf.
fn plan_leaf_image(
    args: &Args,
    root: &std::path::Path,
    nros_root: &std::path::Path,
    planning: Planning,
    img: crate::cmd::leaf_settings::LeafImage,
    stale: StaleModel,
) -> Result<Option<Vec<ResolvedBuild>>> {
    let nros_root = nros_root.to_path_buf();
    let qual = plan::qualified(&img.package, &img.image_id);
    check_leaf_selection(args, root, &img.package)?;

    // ---- stage 3 — preflight ----------------------------------------------
    let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&nros_root)
        .map_err(|e| eyre::eyre!("board catalog under {}: {e}", nros_root.display()))?;
    let Some(descriptor) = crate::cmd::board_facts::resolve_board(&catalog, &img.board) else {
        eyre::bail!(
            "{}",
            crate::cmd::board_facts::unresolved_board(&catalog, &img.board)
        );
    };
    // RFC-0103 D10 (phase-497 W2) — refused here, at preflight, with the
    // image named; `leaf_settings` resolves the same answer into the build.
    // RFC-0135 D8 -- every board verdict collected, as on the workspace road.
    let mut compat = crate::compat::Incompatible::new(
        &img.image_id,
        &img.board,
        descriptor.source_file(Some(&nros_root)).as_deref(),
    );
    // RFC-0111 D3 -- the framework against the board, by the check stage 4
    // asks again when it picks the entry surface (`leaf_settings`), so a
    // refusal there is reported here with the others.
    compat.collect(
        crate::diag::Diag::ImageFrameworkRefused,
        descriptor
            .image_framework(&img.board, img.decl.framework.as_deref())
            .map_err(|e| {
                crate::fix::framework_refusal(
                    &[img.decl.origin_path().to_path_buf()],
                    &img.image_id,
                    &img.board,
                    descriptor.source_file(Some(&nros_root)).as_deref(),
                    &e,
                )
                .report()
            }),
    );
    let image_net = compat
        .collect(
            crate::diag::Diag::LinkNotOnBoard,
            leaf_image_net(descriptor, &img.board, Some(&nros_root), &img.decl)
                .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}")),
        )
        .flatten();
    compat.collect(
        crate::diag::Diag::LinkNotOnBoard,
        check_leaf_link_arms(descriptor, &img.board, &img.decl, &nros_root)
            .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}")),
    );
    compat_board_rows(
        &mut compat,
        &img.image_id,
        &img.board,
        descriptor,
        img.decl.rmw.as_deref(),
        img.decl
            .network
            .locator
            .as_deref()
            .and_then(nros_orchestration_ir::leaf_system::link_kind_of_locator),
        root,
        Some(&nros_root),
    );
    compat_memory(
        &mut compat,
        &img.board,
        descriptor,
        Some(&crate::sizing_descriptor::descriptor_path_for_leaf(
            &img.leaf,
            &img.image_id,
        )),
    );
    crate::cmd::setup::expose_store_tools(descriptor, Some(&nros_root));
    // Issue 2180 — a query refuses nothing over the toolchain.
    let mut missing = if planning != Planning::Query {
        crate::builder::preflight::check(descriptor, root, Some(&nros_root))
    } else {
        Vec::new()
    };
    // The toolchain half only. preflight's sync probe is a WORKSPACE heuristic
    // (a `src/` with neither `generated/` nor `build/nros/`), and a leaf's
    // `src/` is its crate's sources: it would refuse a leaf with no message
    // dependency and no component, which sync gives nothing to write. What this
    // build actually reads from sync is checked precisely just below.
    missing.retain(|m| m.remedy != crate::builder::preflight::CONFIGURE_REMEDY);
    compat.missing(missing);
    compat.into_result()?;
    if planning == Planning::Preflight {
        return Ok(Some(Vec::new()));
    }
    // RFC-0098 D2 — sync runs before the build (RFC-0120 D3: `nros build`
    // runs it, as configure's C1). The two things it produces that this build
    // reads: the resolved model (the entity facts) and the generated message
    // crates the manifest path-depends on. Missing either after that is ONE
    // line naming the bug, never cargo's manifest error four frames down.
    // phase-460 W1 follow-up -- a model sync refused (or one whose inputs
    // moved since) is not "unsynced": it names its own remedy.
    // Issue 2350 -- unless a dry run's configure would re-resolve it first.
    if let Err(r) = crate::leaf_entity_env::leaf_model_path(root) {
        stale
            .admit(r)
            .map_err(|r| eyre::eyre!("{}: {r}", root.display()))?;
    }
    let unsynced: Vec<String> = unsynced_inputs(root, &img);
    if !unsynced.is_empty() && args.dry_run {
        // Ruling R43 — a dry run never configures, so it plans from the
        // project as it stands, and a never-configured one has no plan.
        eyre::bail!(
            "{} is not configured (missing {}), and a dry run never configures: it writes \
             nothing. Run `nros configure {}` first, or `nros build` without `--dry-run`.",
            root.display(),
            unsynced.join(", "),
            root.display()
        );
    }
    if !unsynced.is_empty() {
        // RFC-0120 D3 — `nros build` configures before it plans, so an
        // unsynced leaf here means that configure did not do its job.
        eyre::bail!(
            "internal error: configure ran and left {} unsynced — a bug (missing {}).\n  \
             `nros configure --force` in {} reconfigures it.",
            root.display(),
            unsynced.join(", "),
            root.display()
        );
    }

    // Issue 1305 — `generated/` holds ONE edition's type hashes, and the image
    // must be built against its own: a jazzy image over humble message crates
    // would advertise the RIHS01 keyexpr tail with a `TypeHashNotSupported`
    // hash, a mismatch no peer reports. Sync records the edition it generated
    // for; a tree from before that record is not second-guessed.
    let want = crate::cmd::leaf_settings::image_ros_edition(&img)?;
    if let Some(have) = crate::cmd::ws::generated_edition(&img.leaf.join("generated"))
        && have != want
    {
        eyre::bail!(
            // See issue 1305.
            "{}: image `{}` builds for ROS {}, and `generated/` was synced for {}.\n  \
             Run `nros configure --image {}` in {} first.",
            root.display(),
            img.image_id,
            want.as_str(),
            have.as_str(),
            img.image_id,
            root.display()
        );
    }

    // Issue 1716 — a query names the leaf's image and writes no settings file.
    if planning != Planning::Generate {
        return Ok(Some(vec![ResolvedBuild {
            qualified: qual,
            board: img.board.clone(),
            platform: img.platform.clone(),
            driver: Driver::Cargo,
            handoff: None,
            rmw: img.decl.rmw.clone(),
            entry_package: Some(img.package.clone()),
            launch_exec: None,
            target: img.target.clone(),
            profile: None,
            cmake_build_dir: None,
            capabilities: owned_caps(root, Some(&img.image_id)),
            stack_floor_image: img.decl.stack_floor_image.clone(),
            link: img.decl.link,
            sysroot: img.sysroot.clone(),
            stack_floor: None,
            stack_floor_raise: img.decl.stack_floor_raise,
            kernel: None,
            configure: None,
            entry_root: None,
            record: Default::default(),
            output: None,
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: Some(crate::sizing_descriptor::descriptor_path_for_leaf(
                &img.leaf,
                &img.image_id,
            )),
            package_depends: None,
        }]));
    }

    // ---- stage 4 — the one settings file ------------------------------------
    let Some((img, shared_class)) = crate::cmd::leaf_settings::write_shared(
        root,
        &nros_root,
        "nros build",
        Some(img.image_id.as_str()),
        &args.native_args,
    )?
    else {
        eyre::bail!(
            "{}: resolved as a single-package leaf, then not",
            root.display()
        );
    };
    eprintln!("nros build:   settings → {}", img.config_path.display());

    let (cwd, mut a) = crate::cmd::leaf_settings::build_command(&img);
    // GitHub #7713 — no host path in the image: the leaf, the nano-ros tree,
    // the store's sources and cargo's registry become stable names
    // (`builder::path_maps`), as on the workspace road. Under a lane-wide class
    // root an in-repo leaf maps the whole checkout, so every leaf of the class
    // passes the same flags (issue 2840).
    a.push("--config".to_string());
    a.push(
        crate::builder::path_maps::PathMaps::for_build(
            Some(&nros_root),
            Some(&crate::builder::shared_target::remap_prefix(
                &img.leaf,
                &nros_root,
                &|k| std::env::var(k).ok(),
            )),
        )
        .cargo_rustflags_config(),
    );
    // phase-550 W3b — NuttX's CPU flags, from the kernel export.
    if let Some(cpu) = nuttx_cpu_config_for(descriptor, &nros_root) {
        a.push("--config".to_string());
        a.push(cpu.display().to_string());
    }
    // RFC-0104 D3 (phase-485 W2): a leaf with no lock starts from the registry
    // pin set, and is resolved ONCE before the build — the same prepare step a
    // generated entry takes above, because `--frozen` (and the PATH shim's
    // `--locked`) cannot prune a seed down to the leaf's graph.
    // Asked before the seed: a raw seed an earlier plan left behind does not
    // name the leaf (issue 2451), so it is pruned too. Only that half of
    // `lock_is_resolved`: a leaf's lock is pruned by `nros configure` (Ruling
    // R10), so a configured leaf's lock is resolved wherever it lives, and
    // the seeded-output rule for an untracked lock in a checkout (issue
    // 2512) would re-resolve it on every build.
    let resolved = lock_names_package(&img.leaf);
    crate::orchestration::registry_pins::seed(&img.leaf, Some(&nros_root))?;
    // Issue 2149 — the NuttX kernel stage, as on the workspace cargo road.
    let leaf_kernel = nuttx_kernel_step(descriptor, &nros_root)
        .map_err(|e| eyre::eyre!("`{qual}` cannot be built: {e}"))?;
    // phase-530 W1 (Ruling R10): `nros configure` seeds and prunes in C1, so
    // after a configure the lock names the leaf and this is `None`.
    let prepare = (!resolved && img.leaf.join("Cargo.lock").is_file())
        .then(|| leaf_lock_prune(&img, args.offline));
    if args.offline {
        a.push("--frozen".to_string());
    }
    if let Some(class) = &shared_class {
        eprintln!(
            "nros build:   shared target dir → build class {} ({})",
            class.key,
            class.dir.display()
        );
        let getenv = |k: &str| std::env::var(k).ok();
        if !crate::builder::shared_target::caller_names_build_dir(&args.native_args, &getenv) {
            a.push("--config".to_string());
            a.push(format!(
                "build.build-dir={}",
                toml_edit::Value::from(class.build_dir().display().to_string())
            ));
        }
    }
    // RFC-0117 D7: `--profile=`, or the leaf image's own `profile`. Neither
    // reached this road before; an image that states neither keeps cargo's
    // own default, as it always has. A profile named after `--` still wins.
    let leaf_profile = args
        .profile_for(img.decl.profile.as_deref())
        .and_then(|p| cargo_profile_arg(Some(p), "posix", &args.native_args));
    if let Some(p) = leaf_profile {
        a.push("--profile".to_string());
        a.push(p.to_string());
    }
    // `--cargo-args=`: the leaf package is the cargo root, so a bare feature
    // is its own.
    a.extend(image_cargo_args(
        args,
        &img.image_id,
        derived_cargo_features(descriptor, &img.decl.features),
        false,
    )?);
    crate::builder::build_args::warn_passthrough_once(
        crate::builder::build_args::PassRoad::Cargo,
        &args.native_args,
    );
    // GitHub #7655 -- as on the workspace road.
    a.extend(
        crate::builder::shared_target::env_target_dir_args(
            &args.native_args,
            &|k| std::env::var(k).ok(),
            &cwd,
        )
        .into_iter()
        .flatten(),
    );
    a.extend(args.native_args.iter().cloned());
    let output = crate::cmd::build_next::cargo_output(
        crate::builder::shared_target::caller_target_dir(
            &args.native_args,
            &|k| std::env::var(k).ok(),
            &cwd,
        )
        .unwrap_or_else(|| crate::cmd::leaf_settings::target_dir(&img.leaf, &img.image_id)),
        img.target
            .as_deref()
            .map(|t| crate::orchestration::board_descriptor::triple_of_build_target(t).to_string()),
        crate::cmd::build_next::cargo_profile_dir(leaf_profile, &args.native_args),
        &img.leaf,
    );
    Ok(Some(vec![ResolvedBuild {
        qualified: qual,
        board: img.board.clone(),
        platform: img.platform.clone(),
        driver: Driver::Cargo,
        handoff: Some(with_rust_channel(
            Handoff::new("cargo", a).in_dir(&cwd),
            img.rust_channel.as_deref(),
        )),
        rmw: img.decl.rmw.clone(),
        entry_package: Some(img.package.clone()),
        launch_exec: None,
        target: img.target.clone(),
        profile: None,
        cmake_build_dir: None,
        kernel: leaf_kernel,
        entry_root: None,
        configure: prepare,
        record: crate::orchestration::project_lock::BuildRecord {
            project: root.to_path_buf(),
            cargo_roots: vec![img.leaf.clone()],
            cargo_settings: [(img.leaf.clone(), img.config_path.clone())].into(),
            build_dirs: img
                .config_path
                .parent()
                .map(|d| vec![d.to_path_buf()])
                .unwrap_or_default(),
        },
        capabilities: owned_caps(root, Some(&img.image_id)),
        stack_floor_image: img.decl.stack_floor_image.clone(),
        link: img.decl.link,
        sysroot: img.sysroot.clone(),
        stack_floor: None,
        stack_floor_raise: img.decl.stack_floor_raise,
        output: Some(output),
        descriptor: Some(descriptor.clone()),
        run_tables: crate::cmd::run_plan::ImageTables {
            // GitHub #7116.
            guest_udp_ports: crate::orchestration::rmw_config::leaf_dds_guest_ports(
                root, &img.decl,
            )
            .map_err(|e| eyre::eyre!("{e}"))?,
            ..crate::cmd::run_plan::ImageTables::from_leaf(&img.decl, image_net.as_ref())
        },
        sizing_descriptor: Some(crate::sizing_descriptor::descriptor_path_for_leaf(
            &img.leaf,
            &img.image_id,
        )),
        package_depends: None,
    }]))
}

/// A single-package C/C++ example (issues 1296, 1308): a `CMakeLists.txt` and a
/// `system.toml` side by side, no `Cargo.toml`, on a board whose road is cmake.
///
/// The build is the leaf's OWN `CMakeLists.txt` — the `cmake -B … && cmake
/// --build …` pair the book documents and the lanes run — configured into
/// `build/<image>/cmake` with `-DNROS_IMAGE=<id>`, which
/// `nano_ros_read_leaf_system` honours. RFC-0098 leaves a C/C++ leaf's CMake
/// side as it is ("What is NOT decided here"): the leaf reads its own
/// `system.toml` through `nros ws leaf-system`, so this road adds nothing to it
/// but the inputs a bare configure cannot know — the board's toolchain file,
/// its heap, and the nano-ros root.
///
/// It used to fall through to the WORKSPACE road, which generated a root for a
/// workspace of one: a synthesised typed `<id>_entry` whose BRINGUP named
/// `src/<[system] name>` (a directory no leaf has) and a metadata step asking
/// `nros plan` for `<[system] name>/launch/system.launch.xml`, which nothing
/// writes. Both are workspace facts; the leaf already declares its own
/// executable. `None` for anything else, so a west or idf leaf keeps the road
/// that handles (or refuses) it.
fn plan_single_package_cmake(
    args: &Args,
    root: &std::path::Path,
    planning: Planning,
) -> Result<Option<Vec<ResolvedBuild>>> {
    use nros_orchestration_ir::leaf_system;
    if !root.join("CMakeLists.txt").is_file()
        || root.join("Cargo.toml").is_file()
        || !root.join(leaf_system::SYSTEM_TOML).is_file()
    {
        return Ok(None);
    }
    let Some(nros_root) =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), root)
    else {
        return Ok(None);
    };
    let package = std::fs::read_to_string(root.join("package.xml"))
        .ok()
        .and_then(|x| crate::orchestration::prereq_resolve::package_name(&x))
        .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "leaf".to_string());
    // `--image <id>` or `<pkg>:<id>`; none ⇒ the leaf's own rule (one image,
    // or `[system] default_images`).
    let want = match args.images.as_slice() {
        [] => None,
        [one] => Some(
            one.strip_prefix(&format!("{package}:"))
                .unwrap_or(one)
                .to_string(),
        ),
        many => eyre::bail!(
            "{} is a single-package example: name one image, not {}",
            root.display(),
            many.len()
        ),
    };
    let decl = match &want {
        Some(id) => leaf_system::read_image(root, id),
        None => leaf_system::read(root),
    }
    .map_err(|e| eyre::eyre!(e))?;
    let Some(decl) = decl else {
        if let Some(id) = want {
            // See RFC-0098 D3.
            eyre::bail!("`{id}` is not an image of {}", root.display());
        }
        return Ok(None);
    };
    let Some(board) = decl.board.clone() else {
        // RFC-0098 D3.
        use crate::diag::{Diag, DiagExt};
        return Err(Diag::ImageNoBoard.err(format_args!(
            "{}: names no board",
            decl.origin_path().display()
        )));
    };
    let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&nros_root)
        .map_err(|e| eyre::eyre!("board catalog under {}: {e}", nros_root.display()))?;
    let Some(descriptor) = crate::cmd::board_facts::resolve_board(&catalog, &board) else {
        eyre::bail!(
            "{}",
            crate::cmd::board_facts::unresolved_board(&catalog, &board)
        );
    };
    let image_net = leaf_image_net(descriptor, &board, Some(&nros_root), &decl)
        .map_err(|e| eyre::eyre!("`{board}` cannot be built: {e}"));
    let link_arms = check_leaf_link_arms(descriptor, &board, &decl, &nros_root)
        .map_err(|e| eyre::eyre!("`{board}` cannot be built: {e}"));
    let platform = descriptor.platform.kebab().to_string();
    if plan::driver_for_board(
        &platform,
        descriptor.entry_kind,
        descriptor.cmake_links_image(),
        true,
    ) != Ok(Driver::CMake)
    {
        // Not this road's image, so not this road's verdicts: the road that
        // takes it reports them.
        return Ok(None);
    }
    check_leaf_selection(args, root, &package)?;
    let image_id = decl.image.clone().unwrap_or_else(|| board.clone());
    let qual = plan::qualified(&package, &image_id);
    // RFC-0135 D8 -- every board verdict collected, as on the workspace road.
    let mut compat = crate::compat::Incompatible::new(
        &image_id,
        &board,
        descriptor.source_file(Some(&nros_root)).as_deref(),
    );
    let image_net = compat
        .collect(crate::diag::Diag::LinkNotOnBoard, image_net)
        .flatten();
    compat.collect(crate::diag::Diag::LinkNotOnBoard, link_arms);
    compat_board_rows(
        &mut compat,
        &image_id,
        &board,
        descriptor,
        decl.rmw.as_deref(),
        decl.network
            .locator
            .as_deref()
            .and_then(nros_orchestration_ir::leaf_system::link_kind_of_locator),
        root,
        Some(&nros_root),
    );
    compat_memory(
        &mut compat,
        &board,
        descriptor,
        Some(&crate::sizing_descriptor::descriptor_path_for_leaf(
            root, &image_id,
        )),
    );

    // The toolchain half of preflight, as on the cargo leaf road; its sync
    // probe is a workspace heuristic, and this configure generates its own
    // message bindings.
    crate::cmd::setup::expose_store_tools(descriptor, Some(&nros_root));
    // Issue 2180 — a query refuses nothing over the toolchain.
    let mut missing = if planning != Planning::Query {
        crate::builder::preflight::check(descriptor, root, Some(&nros_root))
    } else {
        Vec::new()
    };
    missing.retain(|m| m.remedy != crate::builder::preflight::CONFIGURE_REMEDY);
    compat.missing(missing);
    compat.into_result()?;
    if planning == Planning::Preflight {
        return Ok(Some(Vec::new()));
    }
    // Issue 2137 -- the leaf half of the workspace road's stage 3.4: a leaf
    // whose components read their entities from the census (`entities =
    // "census"`, issue 1556) has its configure refuse without a fresh one,
    // and before this only the fixture pre-pass took it.
    if !args.dry_run
        && crate::leaf_census::entity_source(root, &decl).is_census()
        && census_take_is_ours(descriptor.platform)
    {
        crate::cmd::entity_census::take_leaf_for_build(root, &image_id);
    }

    let build_dir = format!("build/{image_id}/cmake");
    let output_dir = root.join(&build_dir);
    let mut a = vec![
        "-S".to_string(),
        ".".to_string(),
        "-B".to_string(),
        build_dir.clone(),
        format!("-DNROS_IMAGE={image_id}"),
        // #6351 -- the platform the image's board declares.
        declared_platform_arg(descriptor.platform),
    ];
    if let Some(c) = &descriptor.cmake {
        a.push(format!(
            "-DCMAKE_TOOLCHAIN_FILE={}",
            nros_root.join(&c.toolchain_file).display()
        ));
    }
    a.push(board_heap_configure_arg(
        descriptor,
        &board,
        Some(&nros_root),
    ));
    // RFC-0135 D2 -- a board package's own CMake module.
    a.push(board_module_configure_arg(
        descriptor,
        &board,
        Some(&nros_root),
    ));
    a.extend(board_rx_configure_args(descriptor));
    a.extend(crate::builder::nano_ros_root_args(&nros_root));
    // phase-478 I24 -- this `nros` is the codegen tool.
    a.extend(crate::builder::codegen_tool_arg());
    a.extend(image_build_type_args(
        &platform,
        &image_id,
        args.profile_for(decl.profile.as_deref()),
    )?);
    a.extend(
        crate::orchestration::image::ImageBuild {
            cmake_args: decl.build_cmake_args.clone(),
        }
        .cmake_argv(&image_id)?,
    );
    a.extend(args.cmake_args.iter().cloned());
    crate::builder::build_args::warn_passthrough_once(
        crate::builder::build_args::PassRoad::Cmake,
        &args.native_args,
    );
    a.extend(args.native_args.iter().cloned());
    // phase-569 W3 — `${CMAKE_PROJECT_NAME}` names the descriptor
    // (NanoRosLeafEntityFacts.cmake), which a leaf's package name is.
    let sizing_descriptor = nros_sizing_descriptor::descriptor_path(&output_dir, &package);
    Ok(Some(vec![ResolvedBuild {
        qualified: qual,
        board,
        platform,
        driver: Driver::CMake,
        handoff: Some(
            Handoff::new("cmake", vec!["--build".to_string(), build_dir.clone()]).in_dir(root),
        ),
        rmw: decl.rmw.clone(),
        entry_package: Some(package),
        launch_exec: None,
        target: descriptor.target.clone(),
        profile: None,
        cmake_build_dir: Some(build_dir),
        capabilities: owned_caps(root, Some(&image_id)),
        stack_floor_image: decl.stack_floor_image.clone(),
        link: decl.link,
        sysroot: None,
        stack_floor: None,
        stack_floor_raise: decl.stack_floor_raise,
        kernel: None,
        entry_root: None,
        configure: Some(Handoff::new("cmake", a).in_dir(root)),
        record: crate::orchestration::project_lock::BuildRecord {
            project: root.to_path_buf(),
            cargo_roots: Vec::new(),
            build_dirs: vec![root.join("build").join(&image_id)],
            ..Default::default()
        },
        output: Some(crate::cmd::build_next::BuildOutput::CMake {
            build_dir: output_dir,
            executable: crate::cmd::build_next::cmake_leaf_executable(root),
            owned_entry: None,
        }),
        descriptor: Some(descriptor.clone()),
        run_tables: crate::cmd::run_plan::ImageTables {
            // GitHub #7116.
            guest_udp_ports: crate::orchestration::rmw_config::leaf_dds_guest_ports(root, &decl)
                .map_err(|e| eyre::eyre!("{e}"))?,
            ..crate::cmd::run_plan::ImageTables::from_leaf(&decl, image_net.as_ref())
        },
        sizing_descriptor: Some(sizing_descriptor),
        package_depends: None,
    }]))
}

/// What a single-package build reads that only `nros configure` writes, and
/// is absent. See [`plan_single_package`].
fn unsynced_inputs(
    root: &std::path::Path,
    img: &crate::cmd::leaf_settings::LeafImage,
) -> Vec<String> {
    leaf_outputs_missing(root, !img.decl.components.is_empty())
}

/// phase-530 W1 — the ONE answer to "which of configure's outputs that a
/// leaf's build reads are gone": `nros build` refuses on it (an internal
/// error, since build configures first), and the configure stamp reads it so
/// that a deleted output makes the stamp stale instead of "up to date".
///
/// `has_components`: a leaf with no `[[component]]` has no synthesised launch
/// and so no model; the facts then stay absent by design and nothing is
/// missing.
pub(crate) fn leaf_outputs_missing(root: &std::path::Path, has_components: bool) -> Vec<String> {
    let mut out = Vec::new();
    // A REFUSED model (`Err`) is not missing: it names its own remedy, and
    // both callers report it on their own before asking this.
    if has_components && matches!(crate::leaf_entity_env::leaf_model_path(root), Ok(None)) {
        out.push("the resolved model under `build/nros/models/`".to_string());
    }
    for (name, p) in path_deps(root) {
        if p.split('/').next() == Some("generated") && !root.join(&p).join("Cargo.toml").is_file() {
            out.push(format!("the generated message crate `{name}` ({p})"));
        }
    }
    out
}

/// `(name, path)` of every `path` dependency (normal and build) in the
/// manifest at `dir/Cargo.toml`; empty when it is absent or unreadable.
fn path_deps(dir: &std::path::Path) -> Vec<(String, String)> {
    let Ok(doc) = std::fs::read_to_string(dir.join("Cargo.toml"))
        .map_err(|e| e.to_string())
        .and_then(|t| t.parse::<toml::Table>().map_err(|e| e.to_string()))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in ["dependencies", "build-dependencies"] {
        let Some(deps) = doc.get(key).and_then(|d| d.as_table()) else {
            continue;
        };
        for (name, spec) in deps {
            if let Some(p) = spec.get("path").and_then(|p| p.as_str()) {
                out.push((name.clone(), p.to_string()));
            }
        }
    }
    out
}

/// Issue 2297 -- the workspace counterpart of [`leaf_outputs_missing`]'s
/// crate check: a member package's path-dep into `<root>/generated/` whose
/// crate is gone. A workspace configure writes those crates for every member,
/// so the configure stamp reads this, and `rm -rf generated` makes it stale
/// instead of "up to date".
pub(crate) fn workspace_generated_missing(root: &std::path::Path) -> Vec<String> {
    use std::path::Component;
    let generated = root.join("generated");
    let mut out = Vec::new();
    for member in discover::cargo_members_or_walk(root) {
        let dir = if member.is_absolute() {
            member
        } else {
            root.join(member)
        };
        for (name, p) in path_deps(&dir) {
            // Lexical: the crate may be gone, so there is nothing to
            // canonicalize.
            let mut abs = std::path::PathBuf::new();
            for c in dir.join(&p).components() {
                match c {
                    Component::ParentDir => {
                        abs.pop();
                    }
                    Component::CurDir => {}
                    other => abs.push(other),
                }
            }
            if abs.starts_with(&generated) && !abs.join("Cargo.toml").is_file() {
                let rel = dir.strip_prefix(root).unwrap_or(&dir);
                out.push(format!(
                    "the generated message crate `{name}` ({}: {p})",
                    rel.display()
                ));
            }
        }
    }
    out
}

pub fn run(args: Args) -> Result<()> {
    let args = args.resolve_cmake_args()?;
    // GitHub #7715 -- a `CARGO_PROFILE_*_OPT_LEVEL` variable for a nano-ros
    // preset is outranked by the `--config` file this build passes (and by
    // the definition the cmake road hands Corrosion), so it would reach no
    // rustc. Refused before anything builds, from the caller's own
    // environment; a raw cmake or west configure refuses the same way at
    // `nros dev profile env`. Other preset keys wait for #7722.
    crate::cmd::profile::refuse_outranked_profile_env(crate::cmd::profile::caller_env())?;
    crate::sizing_descriptor::set_explain_sizing(args.explain_sizing);
    crate::build_notes::enter_driver(args.verbose);
    // phase-429 W2 — the codegen version guard, BEFORE planning. `nros build`
    // is RFC-0065's front door and was the one codegen path with no guard on
    // it at all; planning is where the generated root is written, so the check
    // has to precede it rather than sit beside the handoff.
    //
    // Anchor: an explicitly-named nano-ros checkout if the caller gave one —
    // that IS the runtime this build links — else the workspace, which the
    // resolver walks up from.
    let guard_anchor = match (&args.nano_ros_path, &args.workspace) {
        (Some(p), _) => p.clone(),
        (None, Some(ws)) => ws.clone(),
        (None, None) => std::env::current_dir()?,
    };
    crate::abi_guard::check_workspace(&guard_anchor, crate::abi_guard::Verb::Build)?;

    // RFC-0120 D3 (phase-530 W1) — configure implicitly, like cargo: a
    // stale or missing stamp runs `nros configure` for the image(s) this
    // build names, so a fresh clone builds with no `nros sync` first. That
    // configure is C1 too, so a `<depend>` added since the last configure
    // (package.xml and Cargo.toml are stamp inputs) reaches its managed row
    // and its generated crate there; build no longer runs that step itself.
    let (root, stale) = configure_implicitly(&args, "build")?;
    // Parsed before building, so a misspelt level fails in a second.
    let emit = args
        .emit
        .as_deref()
        .map(crate::cmd::rt_levels::parse)
        .transpose()?;

    // RFC-0104 D5 / issue 1780 — the generated message crates are the LOCAL
    // half, a function of the host's ament install. The configure stamp keys
    // on `AMENT_PREFIX_PATH`'s VALUE, and an `apt` upgrade moves the files
    // under an unchanged value, so a current stamp cannot answer this: a
    // crate whose recorded ament inputs moved is regenerated HERE, before
    // planning reads it, never compiled stale. The cmake and west roads ask
    // the same question of their own generated trees at configure (`nros
    // codegen --ament-witness`).
    let search =
        crate::cmd::configure::interface_search_path_for(&root, &args.selection.sources.base_paths);
    let regenerated = crate::cmd::ws::refresh_generated(
        &root,
        &args.selection.sources.base_paths,
        search.as_deref(),
        args.dry_run,
    )?;
    if !args.dry_run {
        observe_system(&args, &regenerated);
    }

    let mut plans = plan_with_host_tools_and(&args, stale)?;
    print_compact_log_notes(&plans);
    if args.verbose {
        for p in &mut plans {
            for h in p.configure.iter_mut().chain(p.handoff.iter_mut()) {
                h.env.push(("NROS_VERBOSE".into(), "1".into()));
            }
        }
    }
    if let Some(tool) = args.check {
        retarget_to_check(&mut plans, tool)?;
        // GitHub #7713 — the prefix maps too, so a check and a build of one
        // image keep one cmake cache and one cc-rs environment.
        let nros_root =
            crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
        arm_path_maps(&mut plans, nros_root.as_deref(), &root, &|k| {
            std::env::var(k).ok()
        });
        // Issue 2400 W2b / issue 2461 — the image's stack-floor key and raise
        // opt-in reach every cmake configure, freshly each time.
        crate::cmd::stack_floor_raise::arm_cmake(&mut plans);
    } else {
        let nros_root =
            crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
        arm_for_real_build(&mut plans, nros_root.as_deref(), &root);
    }
    pin_this_project(&args)?;
    if !args.dry_run {
        let drifts = drift_before_build(&plans, args.nano_ros_path.clone())?;
        if !drifts.is_empty() {
            eyre::bail!("{}", crate::orchestration::drift::report(&drifts));
        }
    }
    // One jobserver for every tool this build runs (RFC-0117 D4). Not for a
    // dry run, which runs nothing and prints commands a user can retype.
    let workers = default_jobs(args.jobs);
    let jobs = if args.dry_run {
        None
    } else {
        build_jobserver(&plans, workers)
    };
    if let Some(js) = &jobs {
        share_jobserver(&mut plans, &js.child_env());
    }
    match drive(
        &plans,
        args.dry_run,
        Schedule::of(&args, jobs.as_ref()),
        &perform,
    ) {
        Ok(()) => {
            if !args.dry_run {
                let drifts = record_project_lock(&plans, args.nano_ros_path.clone())?;
                if !drifts.is_empty() {
                    eyre::bail!(
                        "the build finished, but it resolved off the pin set.\n{}",
                        crate::orchestration::drift::report(&drifts)
                    );
                }
                if args.check.is_none() {
                    print_next_steps(&args, &plans);
                }
                // RFC-0151 D7 -- the levels this build's compilations wrote.
                if let Some(what) = &emit {
                    print!(
                        "{}",
                        crate::cmd::rt_levels::render(&root.join("build"), what)?
                    );
                }
            }
            // #7622 -- every other image built; the ones `--all` left out
            // for a refused model fail the verb now, all named.
            let refused = take_refused_consumers();
            if !refused.is_empty() {
                eyre::bail!("{}", refused_consumers_message(&refused));
            }
            Ok(())
        }
        // The native build already said why on its own stderr; exit with ITS
        // status, as `exec` did (RFC-0065 D1, amended by phase-485 W3).
        Err(e) => match e.downcast_ref::<ChildExit>() {
            Some(c) => {
                eprintln!("nros build: {e:#}");
                // `exit` runs no destructors, so the pool is dropped first:
                // otherwise every failed build left its FIFO directory in
                // the temp dir (issue 2254).
                drop(jobs);
                std::process::exit(c.code)
            }
            None => Err(e),
        },
    }
}

/// RFC-0120 D3 (phase-530 W1) — `nros build`'s and `nros run`'s implicit
/// configure: [`crate::cmd::configure::ensure_current`] for the image(s) the
/// build names, before anything plans. Returns the project root, resolved as
/// planning resolves it (`--workspace`, else the working directory).
///
/// Called from the two front doors only, NEVER from planning: configure
/// itself plans (stage 4) under the project's lock, which is not re-entrant.
/// No image named means configure's own default selection (an empty slice) —
/// never skipped, because a west or cmake leaf's selection marker moves only
/// through configure. `--board` names an image, so it is resolved to that
/// image here exactly as planning resolves it.
///
/// `verb` is the front door's own (`build`, `run`), for a refusal to name.
///
/// Also returns the model door's policy for the planning that follows (issue
/// 2350): a dry run that WOULD have configured admits a stale model, since
/// the real run re-resolves it first; every other run refuses one.
pub(crate) fn configure_implicitly(
    args: &Args,
    verb: &'static str,
) -> Result<(PathBuf, StaleModel)> {
    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    // RFC-0129 D7: a refused shape in a configuration file stops here, at its
    // line, before any reader meets it with only the table's name.
    crate::fix::preflight(&root)?;
    let images = match &args.board {
        Some(want) => {
            if let Some(why) = crate::cmd::build_next::refuse_board_with(&args.images, args.all) {
                eyre::bail!("{why}");
            }
            let nros_root =
                crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
            vec![crate::cmd::build_next::images_for_board(
                &root,
                nros_root.as_deref(),
                want,
            )?]
        }
        None => args.images.clone(),
    };
    let would_configure = crate::cmd::configure::ensure_current(
        &root,
        &images,
        args.dry_run,
        args.offline,
        verb,
        args.zephyr_workspace.as_deref(),
        &args.selection.sources.base_paths,
    )?;
    Ok((
        root,
        StaleModel::for_dry_run(args.dry_run, would_configure, verb),
    ))
}

/// RFC-0104 D9 (phase-485 W4) — what can be checked BEFORE the build: each
/// cargo root that already has a lock (realigned onto the pins in a checkout,
/// refused where that cannot be done), and each tool the project lock records.
/// phase-517 W6 — after a successful build, what to type next for each image
/// ([`crate::cmd::build_next::next_steps`]). Runs nothing. A plan with no
/// board descriptor (package mode) has no platform follow-up and prints none.
fn print_next_steps(args: &Args, plans: &[ResolvedBuild]) {
    let root = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let nros_root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
    let ctx = crate::orchestration::qemu_bin::for_sdk(nros_root.as_deref());
    let qemu = |exe: &str| crate::orchestration::qemu_bin::locate(exe, &ctx);
    for p in plans {
        let Some(d) = &p.descriptor else {
            continue;
        };
        // Issue 2809 — the Zephyr tree this build used, which a printed west
        // line needs outside the west workspace. Only a Zephyr board asks.
        let zbase = (d.platform == crate::orchestration::board_descriptor::PlatformKind::Zephyr)
            .then(|| zephyr_base(&root, args.zephyr_workspace.as_deref(), d))
            .flatten();
        let steps = crate::cmd::build_next::next_steps(p, d, &qemu, zbase.as_deref());
        let budget = d.memory.map(|m| crate::cmd::build_size::Budget {
            flash: m.flash,
            ram: m.ram,
        });
        // GitHub #7649 -- an archive is no linked image: the host process's
        // link decides its size, so there is nothing here to measure.
        let linked = match &p.output {
            Some(crate::cmd::build_next::BuildOutput::CargoStaticlib { .. }) => None,
            _ => steps.artifact.as_deref(),
        };
        print_size(&p.qualified, linked, budget.as_ref());
        print!("{}", crate::cmd::build_next::render(&p.qualified, &steps));
    }
}

/// phase-578 W1: the image's flash and RAM use, from the linked ELF. Silent
/// for a hosted program; a file it cannot read is a note, never a failed
/// build, since the build itself succeeded.
fn print_size(
    qualified: &str,
    artifact: Option<&std::path::Path>,
    budget: Option<&crate::cmd::build_size::Budget>,
) {
    let Some(elf) = artifact.filter(|a| a.is_file()) else {
        return;
    };
    match crate::cmd::build_size::of_path(elf) {
        // RFC-0135 D8 -- against the board's `[board.memory]`, the exact verdict
        // the pre-build lower bound defers to.
        Ok(Some(size)) => print!(
            "{}",
            crate::cmd::build_size::render(qualified, &size, budget)
        ),
        Ok(None) => {}
        Err(e) => eprintln!("nros build: no size report for `{qualified}`: {e}"),
    }
}

fn drift_before_build(
    plans: &[ResolvedBuild],
    nano_ros_path: Option<std::path::PathBuf>,
) -> Result<Vec<crate::orchestration::drift::Drift>> {
    let mut out = Vec::new();
    for p in plans {
        if p.record.project.as_os_str().is_empty() {
            continue;
        }
        let Some(nr) =
            crate::orchestration::nano_ros_root::resolve(nano_ros_path.clone(), &p.record.project)
        else {
            continue;
        };
        out.extend(cargo_drift(&p.record, &nr)?);
        // Tools only OUTSIDE a checkout. Inside one, every tool path is
        // CONSTRUCTED from the index pin (`<store>/<tool>/<pin>`, issue 1546),
        // so the build cannot use another version, and the lock's `[tool]` rows
        // are a gitignored history of past `nros setup` runs — measured stale on
        // this host for three tools a native build never touches. Where the
        // lock is the project's own record (RFC-0104 D4), a row the index
        // no longer names IS drift.
        if crate::orchestration::nano_ros_root::is_checkout(&nr) {
            continue;
        }
        let index_path = nr.join("nros-sdk-index.toml");
        if let Ok(index) = crate::orchestration::sdk_index::SdkIndex::load(&index_path) {
            let lock = crate::orchestration::sdk_store::SdkLock::load(
                &crate::orchestration::store::lock_path_for(&p.record.project),
            )?;
            out.extend(crate::orchestration::drift::tool_drift(
                &lock,
                &index,
                &crate::orchestration::sdk_index::host_key(),
            ));
        }
    }
    out.dedup();
    Ok(out)
}

/// The cargo kind for every root of one plan.
fn cargo_drift(
    rec: &crate::orchestration::project_lock::BuildRecord,
    nr: &std::path::Path,
) -> Result<Vec<crate::orchestration::drift::Drift>> {
    let Some(pins) = crate::orchestration::registry_pins::pin_file(nr)? else {
        return Ok(Vec::new());
    };
    let in_checkout = crate::orchestration::nano_ros_root::is_checkout(nr);
    let mut out = Vec::new();
    for root in &rec.cargo_roots {
        let label = root
            .strip_prefix(&rec.project)
            .ok()
            .map(|r| r.display().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root.display().to_string());
        out.extend(crate::orchestration::drift::enforce_cargo_root(
            root,
            &label,
            &pins,
            in_checkout,
            rec.cargo_settings
                .get(root)
                .map(std::path::PathBuf::as_path),
        )?);
    }
    Ok(out)
}

/// RFC-0104 D4 (phase-485 W3) — fold every finished plan into its project's
/// `nros-sdk.lock`: the sources it read, the West modules it used and each
/// cargo root's registry set. Returns what the build resolved off the pin set
/// (RFC-0104 D9, phase-485 W4): a lock the build created or moved, and a source
/// read at another commit than its pin.
///
/// After the build, never before: what a build READ is only on disk once it has
/// run. A failure to WRITE the lock is a warning; drift is not.
fn record_project_lock(
    plans: &[ResolvedBuild],
    nano_ros_path: Option<std::path::PathBuf>,
) -> Result<Vec<crate::orchestration::drift::Drift>> {
    let mut drifts = Vec::new();
    for p in plans {
        if p.record.project.as_os_str().is_empty() {
            continue;
        }
        let nr =
            crate::orchestration::nano_ros_root::resolve(nano_ros_path.clone(), &p.record.project);
        if let Some(nr) = &nr {
            drifts.extend(cargo_drift(&p.record, nr)?);
        }
        match crate::orchestration::project_lock::record(&p.record, nr.as_deref()) {
            Ok(r) => {
                if let Some(path) = r.written {
                    eprintln!("nros build:   recorded → {}", path.display());
                }
                drifts.extend(r.drifts);
            }
            Err(e) => eprintln!("nros build: warning: project lock not recorded: {e:#}"),
        }
    }
    drifts.dedup();
    Ok(drifts)
}

/// RFC-0104 D6 (phase-485 W6) — record what the host's system packages are and
/// say, once, what moved; warn on every build while one is outside its declared
/// range. Never refuses: the host's ROS is the user's, not ours to pin.
fn observe_system(args: &Args, regenerated: &[String]) {
    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => match std::env::current_dir() {
            Ok(d) => d,
            Err(_) => return,
        },
    };
    let prefixes = crate::orchestration::system_obs::ament_prefixes();
    if prefixes.is_empty() {
        return; // no ROS environment: nothing to observe, and nothing to say
    }
    let Some(nr) = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root)
    else {
        return;
    };
    let Ok(index) =
        crate::orchestration::sdk_index::SdkIndex::load(&nr.join("nros-sdk-index.toml"))
    else {
        return;
    };
    let lock_path = crate::orchestration::store::lock_path_for(&root);
    let Ok(mut lock) = crate::orchestration::sdk_store::SdkLock::load(&lock_path) else {
        return;
    };
    let generated = crate::orchestration::system_obs::generated_names(&root);
    let observed = crate::orchestration::system_obs::observe(&index.compat, &generated, &prefixes);
    for line in crate::orchestration::system_obs::report(&lock.system, &observed, regenerated) {
        eprintln!("{line}");
    }
    let before = lock.clone();
    for o in observed {
        lock.system.insert(
            o.name,
            crate::orchestration::system_obs::SystemRecord { version: o.version },
        );
    }
    if lock != before
        && let Err(e) = lock.save(&lock_path)
    {
        eprintln!("nros build: warning: system observations not recorded: {e:#}");
    }
}

/// RFC-0095 D9 — the first `nros build` writes the pin it used and says so.
///
/// AFTER planning and BEFORE the handoff, and both halves are deliberate. After,
/// because a directory that turns out not to be a workspace should not be left
/// carrying a toolchain pin; before, because stage 5 `exec`s and nothing can run
/// after it (issue 1206's lesson, one line over).
///
/// `--dry-run` writes nothing: a flag whose whole promise is "print, change
/// nothing" cannot be the thing that pins a project.
///
/// The workspace root is resolved the same way [`plan_builds`] resolves it. It
/// is deliberately NOT a second walk: the pin belongs beside the workspace the
/// build actually ran on, and `pin::find` then walks UP from there, which is how
/// `nros build` from a subdirectory finds a root-level pin rather than writing a
/// second one.
fn pin_this_project(args: &Args) -> Result<()> {
    if args.dry_run {
        return Ok(());
    }
    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    let Ok(exe) = std::env::current_exe() else {
        return Ok(());
    };
    // RFC-0097 D11 — a pin is a source edit, so an automated session does not
    // make one. The session is DETECTED here and passed in, because
    // `pin_on_first_build` is a pure function of its arguments and its tests
    // must not depend on whether the machine running them happens to set `$CI`
    // (which, in this repo's own CI, it does).
    let session = nros_launcher::session::Session::detect();
    let outcome = crate::orchestration::pin::pin_on_first_build(&root, &exe, &session)?;
    if let Some(line) = report_pin_outcome(&outcome)? {
        eprintln!("{line}");
    }
    Ok(())
}

/// Turn a [`PinOutcome`](crate::orchestration::pin::PinOutcome) into what the
/// build does about it: a line to print, nothing, or an ERROR.
///
/// Split out from [`pin_this_project`] so RFC-0097 D11's *build* half is
/// reachable by a test. It is the half that is easy to get wrong and impossible
/// to see: the refusal already exists as a value one crate over
/// (`PinOutcome::RefusedInCi`) and `toolchain_pin_dispatch.rs` covers it
/// thoroughly — but a caller that printed it as a warning and carried on would
/// pass every one of those tests while doing exactly the thing D11 forbids.
/// Without this seam the only way to that code path is a full `nros build`
/// against a real store, which is not a test anyone would keep.
pub(crate) fn report_pin_outcome(
    outcome: &crate::orchestration::pin::PinOutcome,
) -> Result<Option<String>> {
    let line = crate::orchestration::pin::describe(outcome);
    if outcome.is_refusal() {
        // Not a warning. Proceeding would build against a toolchain nobody
        // recorded, which is precisely the unreproducible build the pin exists
        // to prevent — and a CI job that goes green on it has hidden the
        // problem rather than found it.
        eyre::bail!(
            "{}",
            line.unwrap_or_else(|| "refusing to write a toolchain pin".to_string())
        );
    }
    Ok(line)
}

/// The build's one jobserver: joined from `MAKEFLAGS` when an outer make
/// provides one, otherwise created with `workers` tokens. `None` only when
/// neither works, which is said, and the build then runs as each tool decides.
///
/// Also says when a ninja that will run cannot read the pool, so its width is
/// never added to the others silently.
fn build_jobserver(
    plans: &[ResolvedBuild],
    workers: usize,
) -> Option<crate::builder::jobserver::Jobserver> {
    use crate::builder::jobserver::{self as js, Jobserver, Style};
    let generator = std::env::var("CMAKE_GENERATOR").ok();
    let has = |d: Driver| plans.iter().any(|p| p.driver == d);
    let mut pool = None;
    if let Ok(flags) = std::env::var("MAKEFLAGS") {
        match Jobserver::join(&flags) {
            Ok(found) => pool = found,
            Err(why) => eprintln!("nros build: not joining the calling make's jobserver: {why}"),
        }
    }
    let pool = match pool {
        Some(p) => p,
        None => {
            // Every driver, not only CMake: a west/Ninja build runs make
            // too (native_sim's runner), and a FIFO pool is fatal to a make
            // older than 4.4 (issue 2219). And not only the make on PATH: a
            // configured build dir runs the make its cache recorded (issue
            // 2241), so the oldest of all of them decides.
            let (make, which) = oldest_reachable_make(plans);
            let style = js::choose_style(make);
            if style == Style::Pipe {
                eprintln!(
                    "nros build: {which} is older than 4.4 and cannot read a FIFO jobserver; \
                     the jobserver is a pipe"
                );
            }
            match Jobserver::create(workers, style) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!(
                        "nros build: could not create a jobserver ({e}); each tool runs at \
                         its own width"
                    );
                    return None;
                }
            }
        }
    };
    let ninja_runs = has(Driver::West)
        || (has(Driver::CMake) && generator.as_deref().is_some_and(|g| g.contains("Ninja")));
    if ninja_runs {
        let why = match (pool.style(), js::tool_version("ninja")) {
            (Style::Pipe, _) => Some(
                "the jobserver is a pipe (a make this build runs is older than 4.4), which \
                 ninja does not read"
                    .to_string(),
            ),
            (Style::Fifo, Some(v)) if v < js::NINJA_CLIENT => Some(format!(
                "ninja {}.{} does not read a jobserver (1.13 and later do)",
                v.0, v.1
            )),
            _ => None,
        };
        if let Some(why) = why {
            eprintln!(
                "nros build: {why}; each ninja runs at its own width on top of the shared \
                 jobs."
            );
        }
    }
    Some(pool)
}

/// The oldest make the plans can run, and a phrase naming it: the make on
/// PATH, and every make a configured build dir's CMake cache recorded
/// (issue 2241). `None` when no make answers `--version`.
fn oldest_reachable_make(plans: &[ResolvedBuild]) -> (Option<(u32, u32)>, String) {
    use crate::builder::jobserver as js;
    let mut dirs: Vec<PathBuf> = Vec::new();
    for p in plans {
        dirs.extend(p.record.build_dirs.iter().cloned());
        dirs.extend(p.cmake_build_dir.iter().map(|d| p.record.project.join(d)));
        match &p.output {
            Some(crate::cmd::build_next::BuildOutput::CMake { build_dir, .. })
            | Some(crate::cmd::build_next::BuildOutput::West {
                build_dir: Some(build_dir),
                ..
            }) => dirs.push(build_dir.clone()),
            _ => {}
        }
    }
    let mut makes: Vec<PathBuf> = dirs.iter().flat_map(|d| js::cached_makes(d)).collect();
    makes.sort();
    makes.dedup();
    let mut oldest = js::tool_version("make").map(|v| (v, "the make on PATH".to_string()));
    for m in makes {
        if let Some(v) = js::tool_version(&m) {
            if oldest.as_ref().is_none_or(|(o, _)| v < *o) {
                oldest = Some((
                    v,
                    format!(
                        "make {} (named by a build dir's CMakeCache.txt)",
                        m.display()
                    ),
                ));
            }
        }
    }
    match oldest {
        Some((v, which)) => (Some(v), which),
        None => (None, "no make".to_string()),
    }
}

/// Give every child a plan runs (kernel step, configure, entry-root clean,
/// build) the jobserver's environment.
fn share_jobserver(plans: &mut [ResolvedBuild], env: &crate::builder::jobserver::ChildEnv) {
    for p in plans {
        let steps = p
            .kernel
            .iter_mut()
            .chain(p.configure.iter_mut())
            .chain(p.handoff.iter_mut())
            .chain(p.entry_root.iter_mut().map(|er| &mut er.clean));
        for h in steps {
            h.jobserver = env.clone();
        }
        // The stack-floor walk runs its callee orders on this pool too, so a
        // build's walks never add their width to the build's (issue 2414).
        if let Some(crate::cmd::stack_floor::StackFloorStep::Check(c)) = &mut p.stack_floor {
            c.rerun.jobserver = env.clone();
        }
    }
}

/// The native build's own failing exit status, carried out of [`drive`] so
/// `nros build` exits with it.
///
/// RFC-0065 D1 ended the pipeline in `exec`, which gave the caller the build's
/// status for free. Since phase-485 W3 every plan is WAITED on, because the
/// project lock is recorded after the build (RFC-0104 D4), and a process that
/// has become the build can record nothing. So the status is carried
/// explicitly: a CI step that keyed on `cargo`'s or `cmake`'s exit code still
/// sees it.
#[derive(Debug)]
pub(crate) struct ChildExit {
    pub code: i32,
    pub shown: String,
    /// phase-588 — the log the tool's output was kept in, when it was
    /// proxied; read by [`perform_plan`] to explain a failure.
    pub log: Option<PathBuf>,
    /// phase-588 W3 — what the log explains ([`explain_failure`]). Rendered
    /// AFTER the exit line, so the explanation is the last thing a user
    /// reads rather than sitting above the tool's long command line.
    pub explained: Option<String>,
}

impl std::fmt::Display for ChildExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}` exited {}", self.shown, self.code)?;
        if let Some(t) = &self.explained {
            write!(f, "\n\n{}", t.trim_end())?;
        }
        Ok(())
    }
}

impl std::error::Error for ChildExit {}

/// Perform one handover for real: run the native command as a child and wait.
///
/// With a [`Handoff::log`] (stage 5's build step, phase-588) the tool runs on
/// the pty proxy, which copies its output unchanged to the terminal and the
/// log ([`crate::builder::handoff::wait`]); without one its stdio is
/// inherited. Either way nothing is filtered, and the status is the tool's.
///
/// The seam [`drive`] is tested through: a test substitutes a recorder here so
/// it can observe every plan's handover without a compiler.
fn perform(hand: &Handoff) -> Result<()> {
    let (st, log) = match &hand.log {
        Some(log) => {
            let (st, log) =
                crate::builder::handoff::wait(hand, log).map_err(|e| eyre::eyre!("{e}"))?;
            (st, Some(log))
        }
        None => (
            crate::builder::handoff::run_inherited(hand).map_err(|e| eyre::eyre!("{e}"))?,
            None,
        ),
    };
    if st.success() {
        return Ok(());
    }
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&st);
    #[cfg(not(unix))]
    let signal: Option<i32> = None;
    let code = st.code().or(signal.map(|s| 128 + s)).unwrap_or(1);
    if let Some(refusal) = stale_lock_refusal(hand) {
        eprintln!("{refusal}");
    }
    Err(ChildExit {
        code,
        shown: hand.display(),
        // A signal stopped the tool (a Ctrl-C): its log ends mid-build and
        // explains nothing.
        log: log.filter(|_| signal.is_none()),
        explained: None,
    }
    .into())
}

/// phase-588 W1 — where the build step of `p` keeps its output:
/// `<image build dir>/<tool>.log`, the tool being the plan's driver (`west`,
/// `cmake`, `cargo`), the directory the one its output is recorded under
/// ([`crate::cmd::build_next::BuildOutput`]). `None` when the plan records
/// none (a west build into a `-d` that could not be read back).
fn log_path(p: &ResolvedBuild) -> Option<PathBuf> {
    use crate::cmd::build_next::BuildOutput as O;
    let dir = match p.output.as_ref()? {
        O::Cargo { target_dir, .. } | O::CargoStaticlib { target_dir, .. } => target_dir.clone(),
        O::CMake { build_dir, .. } => build_dir.clone(),
        O::West { build_dir, .. } => build_dir.clone()?,
    };
    Some(dir.join(format!("{}.log", p.driver.program())))
}

/// `p` with its build step's [`Handoff::log`] set ([`log_path`]).
fn with_log(p: &ResolvedBuild) -> std::borrow::Cow<'_, ResolvedBuild> {
    match (log_path(p), &p.handoff) {
        (Some(log), Some(_)) => {
            let mut p = p.clone();
            if let Some(h) = &mut p.handoff {
                h.log = Some(log);
            }
            std::borrow::Cow::Owned(p)
        }
        _ => std::borrow::Cow::Borrowed(p),
    }
}

/// After a failed build step, the explanation its log supports (issue 2836,
/// phase-588 W3), carried on the step's [`ChildExit`] so it prints with the
/// exit line, after the tool's own output, never instead of it.
fn explain_failure(p: &ResolvedBuild, e: &mut eyre::Report) {
    let Some(c) = e.downcast_mut::<ChildExit>() else {
        return;
    };
    let Some(log) = &c.log else {
        return;
    };
    let text = String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).into_owned();
    c.explained =
        crate::builder::link_explain::explain(&text, &crate::builder::link_explain::facts_for(p));
}

/// How [`drive`] runs the plans: `-j`, the build's shared jobserver, and
/// `--continue-on-error`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Schedule<'a> {
    /// The most plans running at once. One is the sequential loop. Images
    /// never overlap one another whatever this says: they share a generated
    /// root.
    pub workers: usize,
    /// Keep going past a failed plan, skipping what depends on it.
    pub continue_on_error: bool,
    /// The pool every plan's tools draw from. A plan runs on this process's
    /// own implicit token when it is free, and otherwise holds one token from
    /// the pool for as long as it runs, so plans and their tools together
    /// never exceed the pool. `None` runs plans without tokens (tests, dry
    /// runs).
    pub jobs: Option<&'a crate::builder::jobserver::Jobserver>,
}

impl Default for Schedule<'_> {
    fn default() -> Self {
        Schedule {
            workers: 1,
            continue_on_error: false,
            jobs: None,
        }
    }
}

/// `-j`, or the number of CPUs, as cargo and colcon default.
pub(crate) fn default_jobs(explicit: Option<u16>) -> usize {
    explicit.map_or_else(
        || std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
        usize::from,
    )
}

impl<'a> Schedule<'a> {
    fn of(args: &Args, jobs: Option<&'a crate::builder::jobserver::Jobserver>) -> Self {
        Schedule {
            workers: default_jobs(args.jobs),
            continue_on_error: args.continue_on_error,
            jobs,
        }
    }
}

/// Where one plan stands while [`drive`] runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanState {
    Pending,
    Running,
    Done,
    Failed,
    /// Not attempted: a plan it follows failed or was skipped.
    Skipped,
}

/// For each plan, the indices of the plans it must follow: the packages it
/// `<depend>`s on that are also being built. Images follow nothing.
fn plan_edges(plans: &[ResolvedBuild]) -> Vec<Vec<usize>> {
    plans
        .iter()
        .map(|p| {
            p.package_depends
                .iter()
                .flatten()
                .filter_map(|d| plans.iter().position(|q| &q.qualified == d))
                .collect()
        })
        .collect()
}

/// One plan's steps after the announcement: kernel, configure, entry-root
/// check, then the handover.
fn perform_plan(
    p: &ResolvedBuild,
    handover: &(dyn Fn(&Handoff) -> Result<()> + Sync),
) -> Result<()> {
    let p = &*with_log(p);
    let Some(hand) = &p.handoff else {
        eyre::bail!(
            // See RFC-0065 D3.
            // phase-383 W3 (cargo) / W4 (cmake).
            "stage 4 (generate the root build file) is not implemented yet.\n\
             `{}` needs a generated root, so it cannot be built through \
             `nros build` today. Build it the existing \
             way (cargo build / cmake --build).\n\
             Images on Zephyr boards work now - they need no generated \
             root.",
            p.qualified
        );
    };
    // The configure, for drivers that need one (cmake). Runs HERE rather
    // than during planning so planning never spawns a native tool — the
    // property that makes `--dry-run` trivially correct instead of a second
    // code path. (Planning does WRITE generated files; issue 1716.)
    if let Some(k) = &p.kernel {
        run_kernel_step(k)?;
    }
    if let Some(cfg) = &p.configure {
        run_configure(cfg)?;
    }
    if let Some(er) = &p.entry_root {
        run_entry_root_check(er)?;
    }
    if let Some(sf) = &p.stack_floor {
        crate::cmd::stack_floor::prepare(sf)?;
    }
    if let Err(mut e) = handover(hand) {
        explain_failure(p, &mut e);
        return Err(e);
    }
    // Issue 2400 W5 — after cargo has linked: walk the image and check the
    // stack its board states.
    if let Some(sf) = &p.stack_floor {
        crate::cmd::stack_floor::check(&p.qualified, sf)?;
    }
    // RFC-0144 D2 -- the linked ELF against the image's `link` statement.
    crate::cmd::link_check::after_build(p)?;
    // A Zephyr image built for more CPUs than its board states is refused.
    crate::cmd::core_count::after_build(p)?;
    // Issue 2400 W2b — an image that opted in to a stack raise is rebuilt once
    // at its measured floor when its walk asked for one.
    crate::cmd::stack_floor_raise::after_build(p, &run_configure, handover)
}

/// RFC-0120 D1 (phase-530 W2) -- build one planned HOST image through its own
/// host tool (cargo or CMake): the kernel, configure and handover steps stage
/// 5 would run, and nothing else. The workspace census builds its host sibling
/// this way: layer 0 may build a host image by calling the host tool, and
/// never runs `nros build` (which is layer 2). `env` is added to each step.
/// Issue 2960 -- every change a REAL build makes to its plans after planning
/// them, in one place, so that everything else that builds an image into the
/// same build dir builds it the same way.
///
/// The census `take` builds a workspace's host image into the directory
/// `nros build <bringup>:linux` and the native fixture rows build into. It
/// planned that image with `plan_builds` and built it without these two
/// steps, so the next `nros build` found a different cmake cache (the
/// stack-floor `-D`s) and a different cargo environment (the stack walk's
/// RUSTFLAGS/CFLAGS), re-ran the configure and RELINKED the binary the census
/// had just recorded. A cross configure checking that census while a
/// parallel fixture stage relinked it read a half-written file and refused it
/// as stale (run-matrix 45422927491, release blocker B32).
///
/// - Issue 2400 W5: arm the post-build stack walk (a type-check links nothing,
///   so `--check` does not come here).
/// - Issue 2400 W2b / issue 2461: give every cmake configure the image's
///   stack-floor key and raise opt-in, freshly each time.
pub(crate) fn arm_for_real_build(
    plans: &mut [ResolvedBuild],
    nros_root: Option<&std::path::Path>,
    workspace_root: &std::path::Path,
) {
    // Before the stack walk: it reads the cc-rs row this restates and adds its
    // own flags after it.
    arm_path_maps(plans, nros_root, workspace_root, &|k| std::env::var(k).ok());
    crate::cmd::stack_floor::arm(plans, nros_root, Some(workspace_root), &|k| {
        std::env::var_os(k)
    });
    crate::cmd::stack_floor_raise::arm_cmake(plans);
}

/// GitHub #7713 -- the image's prefix maps (`builder::path_maps`) on the two
/// carriers that are added to a planned command rather than written into it:
///
/// - a cmake configure gets them as `-DNROS_PATH_MAPS=<from>=<to>;...`, on
///   every configure, so the cache never keeps a stale list
///   (`cmake/NanoRosStackFloor.cmake` turns each into its flags);
/// - a cargo command for a cross triple gets the C maps in the cc-rs rows
///   `CFLAGS_<triple>` / `CXXFLAGS_<triple>` (`path_maps::arm_cargo_cc`),
///   unless a kernel step writes its cc-rs flags first (NuttX, below).
///
/// The cargo road's Rust maps are planned with the command (they key its
/// shared build class), and a west configure's before its digest
/// (`zephyr::configure_once`), so neither is added here.
pub(crate) fn arm_path_maps(
    plans: &mut [ResolvedBuild],
    nros_root: Option<&std::path::Path>,
    workspace_root: &std::path::Path,
    env: &dyn Fn(&str) -> Option<String>,
) {
    let ws = match nros_root {
        Some(r) => crate::builder::shared_target::remap_prefix(workspace_root, r, env),
        None => workspace_root.to_path_buf(),
    };
    let maps = crate::builder::path_maps::PathMaps::new(
        &crate::builder::path_maps::PathMapRoots::for_build(nros_root, Some(&ws), env),
    );
    if maps.is_empty() {
        return;
    }
    for p in plans.iter_mut() {
        match p.driver {
            Driver::CMake => {
                if let Some(cfg) = p.configure.as_mut() {
                    cfg.args.push(maps.cmake_define().into());
                }
            }
            // Not behind a kernel step (NuttX): it writes the `--config` file
            // that states the image's cc-rs flags (`TARGET_CFLAGS`, the
            // kernel's CPU flags) only when it runs, so the value a restated
            // `CFLAGS_<triple>` must keep is unknown here, and a row that
            // left it out would shadow it (cc-rs reads `CFLAGS_<triple>`
            // first).
            Driver::Cargo if p.kernel.is_some() => {}
            Driver::Cargo => {
                if let (Some(hand), Some(t)) = (p.handoff.as_mut(), p.target.as_deref()) {
                    let triple = crate::orchestration::board_descriptor::triple_of_build_target(t);
                    crate::builder::path_maps::arm_cargo_cc(hand, triple, &maps, env);
                }
            }
            Driver::West => {}
        }
    }
}

pub(crate) fn build_host_image(p: &ResolvedBuild, env: &[(&str, &str)]) -> Result<()> {
    let mut p = p.clone();
    for h in [&mut p.kernel, &mut p.configure, &mut p.handoff]
        .into_iter()
        .flatten()
    {
        for (k, v) in env {
            h.env.push(((*k).into(), (*v).into()));
        }
    }
    perform_plan(&p, &perform)
}

/// Stage 5 for every plan: announce it, then hand it over.
///
/// Split out of [`run`] for one reason — the loop is the thing that was wrong
/// (issue 1206) and it was the one part of `nros build` no test could reach.
/// `plan_builds` runs no tool and is heavily tested; `run` needs a real workspace on
/// disk; this needs neither.
///
/// `handover` performs one plan's command. Production passes [`perform`].
///
/// With `sched.workers` above one, up to that many plans run at once, each
/// starting once every plan it follows ([`plan_edges`]) is done. Plans are
/// still STARTED in the order given whenever more than one is ready, so a
/// run with one worker is exactly the sequential loop it always was.
/// GitHub #6770 -- `--dry-run`'s prefix for the configure a rebuild stands in
/// for ([`Handoff::configured_by`]). `zephyr-fixture-run-one.sh` strips it to
/// read the image's west plan.
pub const CONFIGURED_BY_PREFIX: &str = "# configured by: ";

fn drive(
    plans: &[ResolvedBuild],
    dry_run: bool,
    sched: Schedule<'_>,
    handover: &(dyn Fn(&Handoff) -> Result<()> + Sync),
) -> Result<()> {
    let total = plans.len();
    // The counter is the ONLY progress a multi-image build reports while it
    // runs — a user who sees `[3/7]` as the last line knows where it stopped,
    // and before this there was nothing that distinguished "built 7" from
    // "built 1 and said nothing about the other 6".
    let announce = |i: usize, p: &ResolvedBuild| {
        let where_ = if total > 1 {
            format!("[{}/{total}] ", i + 1)
        } else {
            String::new()
        };
        eprintln!(
            "nros build: {where_}{} -> board {} (platform {}), driver {}",
            p.qualified,
            p.board,
            p.platform,
            p.driver.program()
        );
    };

    if dry_run {
        for (i, p) in plans.iter().enumerate() {
            announce(i, p);
            let Some(hand) = &p.handoff else {
                return perform_plan(p, handover);
            };
            if let Some(k) = &p.kernel {
                println!("{}", k.display());
            }
            // GitHub #6770 -- a command, and the configure it stands in for
            // when the planner found that configure already done: the image's
            // plan does not depend on a build dir's state.
            let print = |h: &Handoff| {
                println!("{}", h.display());
                if let Some(by) = &h.configured_by {
                    println!("{CONFIGURED_BY_PREFIX}{}", by.display());
                }
            };
            if let Some(cfg) = &p.configure {
                print(cfg);
            }
            if let Some(er) = p.entry_root.as_ref().filter(|er| er.changed()) {
                println!("{}", er.clean.display());
            }
            print(hand);
        }
        return Ok(());
    }

    let edges = plan_edges(plans);
    let workers = sched.workers.clamp(1, total.max(1));
    // The third field: whether this process's implicit jobserver token is
    // free for the next plan to run on.
    let state = std::sync::Mutex::new((
        vec![PlanState::Pending; total],
        Vec::<(usize, eyre::Report)>::new(),
        true,
    ));
    let wake = std::sync::Condvar::new();

    // Pick the next plan to run, marking the plans a failure strands as
    // skipped on the way. `None` when nothing is left to start.
    let next = |st: &mut Vec<PlanState>, stop: bool| -> Option<Option<usize>> {
        loop {
            let mut progressed = false;
            for i in 0..total {
                if st[i] != PlanState::Pending {
                    continue;
                }
                if edges[i]
                    .iter()
                    .any(|&d| matches!(st[d], PlanState::Failed | PlanState::Skipped))
                {
                    st[i] = PlanState::Skipped;
                    let failed: Vec<&str> = edges[i]
                        .iter()
                        .filter(|&&d| matches!(st[d], PlanState::Failed | PlanState::Skipped))
                        .map(|&d| plans[d].qualified.as_str())
                        .collect();
                    eprintln!(
                        "nros build: skipping `{}`: it depends on {}, which did not build",
                        plans[i].qualified,
                        failed.join(", ")
                    );
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        if stop {
            return if st.contains(&PlanState::Running) {
                Some(None)
            } else {
                None
            };
        }
        // Images share a generated root and its target directory, so one
        // waits for another; packages (and host tools) overlap freely.
        let image_running =
            (0..total).any(|j| st[j] == PlanState::Running && plans[j].package_depends.is_none());
        let ready = (0..total).find(|&i| {
            st[i] == PlanState::Pending
                && edges[i].iter().all(|&d| st[d] == PlanState::Done)
                && !(image_running && plans[i].package_depends.is_none())
        });
        match ready {
            Some(i) => Some(Some(i)),
            None if st
                .iter()
                .any(|s| matches!(s, PlanState::Pending | PlanState::Running)) =>
            {
                Some(None)
            }
            None => None,
        }
    };

    let work = || {
        loop {
            let (i, implicit) = {
                let mut guard = state.lock().expect("drive state");
                loop {
                    let stop = !sched.continue_on_error && !guard.1.is_empty();
                    match next(&mut guard.0, stop) {
                        Some(Some(i)) => {
                            guard.0[i] = PlanState::Running;
                            break (i, std::mem::replace(&mut guard.2, false));
                        }
                        // Something is still running that may unblock a plan.
                        Some(None) => guard = wake.wait(guard).expect("drive state"),
                        None => {
                            wake.notify_all();
                            return;
                        }
                    }
                }
            };
            // Outside the lock: waiting for a token must not stop a finishing
            // plan from recording itself (and handing its token back).
            let token = match (implicit, sched.jobs) {
                (false, Some(js)) => Some(js.acquire()),
                _ => None,
            };
            let outcome = match token {
                Some(Err(ref e)) => Err(eyre::eyre!("waiting for a jobserver token: {e}")),
                _ => {
                    announce(i, &plans[i]);
                    perform_plan(&plans[i], handover)
                }
            };
            drop(token);
            let mut guard = state.lock().expect("drive state");
            if implicit {
                guard.2 = true;
            }
            match outcome {
                Ok(()) => guard.0[i] = PlanState::Done,
                Err(e) => {
                    guard.0[i] = PlanState::Failed;
                    guard.1.push((i, e));
                }
            }
            wake.notify_all();
        }
    };
    if workers == 1 {
        work();
    } else {
        // Issue 2478 — a build inside a configure (the census take records a
        // host image's stamp from here) reads configure inputs on these
        // workers, so they carry the configure's external-read record.
        let recorder = crate::configure_stamp::ExternalRecorder::current();
        std::thread::scope(|s| {
            for _ in 0..workers {
                let recorder = recorder.clone();
                s.spawn(move || {
                    if let Some(r) = &recorder {
                        r.install();
                    }
                    work();
                });
            }
        });
    }

    let (st, mut failures, _) = state.into_inner().expect("drive state");
    if failures.is_empty() {
        return Ok(());
    }
    // The first failure in plan order carries the exit status out.
    failures.sort_by_key(|(i, _)| *i);
    let not_built: Vec<&str> = (0..total)
        .filter(|&i| !matches!(st[i], PlanState::Done | PlanState::Failed))
        .map(|i| plans[i].qualified.as_str())
        .collect();
    let failed_names: Vec<&str> = failures
        .iter()
        .map(|(i, _)| plans[*i].qualified.as_str())
        .collect();
    let (first, e) = failures.remove(0);
    if total == 1 {
        return Err(e);
    }
    let unit = if plans[first].package_depends.is_some() {
        "package"
    } else {
        "image"
    };
    Err(e.wrap_err(if sched.continue_on_error {
        format!(
            "{} of {total} failed ({}); not built: {}",
            failed_names.len(),
            failed_names.join(", "),
            if not_built.is_empty() {
                "none".to_string()
            } else {
                not_built.join(", ")
            }
        )
    } else {
        format!(
            "building `{}` ({unit} {} of {total}) failed; nothing not yet \
             started was attempted",
            plans[first].qualified,
            first + 1
        )
    }))
}

/// Run a configure step, escalating an `--offline` failure to one
/// online retry.
///
/// `--offline` is an OPTIMIZATION on this path, never a semantic
/// choice. The step resolves a lock for a root this process just
/// generated, and issue 0676's frozen property belongs to the BUILD,
/// which stays `--locked` either way — so offline buys "do not touch
/// the network when the answer is already local", and nothing else.
///
/// Offline resolution fails for exactly one reason a retry fixes: the
/// registry cache does not hold some member's dependency yet. On CI
/// that cache is cold every run, which is why all three nightly
/// platform lanes died here — on `esp-backtrace` and
/// `panic-semihosting`, dependencies of workspace MEMBERS the built
/// platform never uses, reached only because `examples/workspaces/rust`
/// is one cargo workspace and resolving it resolves every member
/// (issue 0873). Reported as five OVERCLAIMED platforms, which is a
/// claim about the platforms rather than about our registry cache.
///
/// The retry cannot change WHAT resolves: the offline cache is a subset
/// of the registry, so a lock that resolves offline resolves identically
/// online. It changes only whether resolution can happen at all. A
/// genuinely missing package still fails, now with the registry's own
/// error instead of cargo's "offline mode (via `--offline`) can
/// sometimes cause surprising resolution failures" note.
fn run_configure(cfg: &Handoff) -> Result<()> {
    // phase-489 W6 — a cmake configure that cannot change anything is skipped:
    // `cmake -S -B` re-runs the whole configure on every call (20 of 20 rows of
    // a no-change C workspace re-run did), and `cmake --build`, which follows,
    // re-runs it itself when a registered input moved. See `cmake_configure`.
    // #5672 — the exported compiler launcher, empty too, as an explicit `-D`:
    // the environment alone never moves a launcher a cache already holds.
    let cfg = &crate::builder::cmake_configure::with_explicit_launchers(cfg, std::env::vars_os());
    let stamp = crate::builder::cmake_configure::ConfigureStamp::of(cfg);
    if let Some(s) = &stamp {
        if s.is_current() {
            eprintln!(
                "nros build: cmake configure up to date ({}); `cmake --build` re-checks its inputs",
                s.build_dir().display()
            );
            return Ok(());
        }
        s.invalidate();
    }
    run_configure_step(cfg)?;
    if let Some(s) = &stamp {
        s.record();
    }
    Ok(())
}

/// The file `cmake/toolchain/NanoRosCrossToolchain.cmake` writes in a build
/// dir when it refuses because the dir was configured with a different
/// compiler than the one that resolves now (phase-548 W6).
const TOOLCHAIN_CHANGED_MARKER: &str = ".nros-toolchain-changed";

/// phase-548 W6 — after a failed configure, if the toolchain file refused
/// because the resolved compiler changed (the pinned GCC was just installed,
/// say), make the dir configurable again the way `cmake --fresh` does: remove
/// its `CMakeCache.txt` and `CMakeFiles/`, and nothing else. Returns the
/// sentence to print, or `None` when the failure was something else.
///
/// CMake bakes the compiler into `CMakeFiles/<ver>/CMake<LANG>Compiler.cmake`
/// on the first configure and declares a change unrecoverable in place, so
/// this is the one state where removing configure state is the answer rather
/// than the `rm -rf` antipattern: no dependency edge can express it. The
/// build outputs stay, and `cmake --build` decides what they still need.
fn reconfigure_after_toolchain_change(build_dir: &std::path::Path) -> Result<Option<String>> {
    let marker = build_dir.join(TOOLCHAIN_CHANGED_MARKER);
    let Ok(text) = std::fs::read_to_string(&marker) else {
        return Ok(None);
    };
    let field = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or("?")
            .to_string()
    };
    let msg = format!(
        "nros build: {} was configured with a different {} compiler ({}); the toolchain \
         now resolves {} (via {}). Reconfiguring it fresh: its CMakeCache.txt and \
         CMakeFiles/ are regenerated, and nothing else is removed.",
        build_dir.display(),
        field("lang"),
        field("have"),
        field("want"),
        field("origin"),
    );
    for f in [build_dir.join("CMakeCache.txt"), marker] {
        match std::fs::remove_file(&f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).wrap_err_with(|| format!("removing {}", f.display())),
        }
    }
    let files = build_dir.join("CMakeFiles");
    if files.is_dir() {
        std::fs::remove_dir_all(&files)
            .wrap_err_with(|| format!("removing {}", files.display()))?;
    }
    Ok(Some(msg))
}

fn run_configure_step(cfg: &Handoff) -> Result<()> {
    // Issue 3137 — the configure's output is read, not streamed blind: its
    // first `CMake Error` block is what the user sees last, its follow-on
    // errors and the configure command go to a log in the build dir, and the
    // failure line names that log rather than the command.
    let verbose = crate::build_notes::verbose();
    let log_dir = crate::builder::cmake_configure::ConfigureStamp::of(cfg)
        .map(|s| s.build_dir().to_path_buf());
    let configure = |h: &Handoff| {
        crate::builder::configure_report::run(
            h.command(),
            &h.display(),
            log_dir.as_deref(),
            verbose,
        )
        .wrap_err_with(|| format!("running `{}`", h.display()))
    };
    let r = configure(cfg)?;
    if r.status.success() {
        return Ok(());
    }
    // phase-548 W6 — a configure refused for a changed compiler is
    // reconfigured fresh, once, and says so.
    if let Some(dir) = &log_dir
        && let Some(msg) = reconfigure_after_toolchain_change(dir)?
    {
        eprintln!("{msg}");
        let r = configure(cfg)?;
        if r.status.success() {
            return Ok(());
        }
        eyre::bail!(
            "configure failed after a fresh reconfigure: {}",
            r.failure_reason(verbose)
        );
    }

    let Some(online) = cfg.without_offline() else {
        eyre::bail!("configure failed: {}", r.failure_reason(verbose));
    };
    eprintln!(
        // See issue 0873.
        "nros build: warning: the configure failed against a cold registry cache; \
         retrying online"
    );
    let r = configure(&online)?;
    if !r.status.success() {
        eyre::bail!("configure failed: {}", r.failure_reason(verbose));
    }
    Ok(())
}

/// The capability axes a bringup's `system.toml` turns on — the axes a missing
/// selection facade would silently drop (phase-413 W2).
///
/// Empty when the file is absent or unparseable ON PURPOSE: this decides whether
/// to ESCALATE a warning into a hard error, and a system that cannot be read is
/// not evidence that a capability is declared. Whatever is wrong with it will be
/// reported by the code whose job that is, with better words than this has.
/// [`declared_capabilities_for`], owned, for a plan to carry.
///
/// Planning an image that logs in the compact format, and so builds without
/// the stock `/rosout`, records it for [`print_compact_log_notes`].
fn owned_caps(bringup_dir: &std::path::Path, image: Option<&str>) -> Vec<String> {
    if let Some(id) = image.filter(|id| compact_log_drops_rosout(bringup_dir, id)) {
        let bringup = bringup_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Ok(mut n) = COMPACT_LOG_NOTES.lock() {
            n.insert(format!("{bringup}:{id}"));
        }
    }
    declared_capabilities_for(bringup_dir, image)
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// The capability axes a bringup's `system.toml` turns on, as image `image`
/// sees them: its own `features` and `node_interfaces` (phase-556 W13) over
/// `[image_defaults]` and `[system]`. `None`, or an id no `[image.*]` names, is
/// the system alone. Empty when the file is absent or unparseable (see
/// [`owned_caps`]).
pub(crate) fn declared_capabilities_for(
    bringup_dir: &std::path::Path,
    image: Option<&str>,
) -> Vec<&'static str> {
    let Ok(raw) = nros_system_include::read_to_string(bringup_dir.join("system.toml")) else {
        return Vec::new();
    };
    let Ok(sys) = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
    else {
        return Vec::new();
    };
    let sys = sys.with_image_features(image);
    cargo_nano_ros::capability_resolver::CAPABILITIES
        .iter()
        .filter(|c| sys.capability_enabled(c.declared))
        .map(|c| c.declared)
        .collect()
}

/// `<bringup>:<image>` of each planned image that builds without the stock
/// `/rosout` because it logs in the compact format.
static COMPACT_LOG_NOTES: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Print the note, once per image, for each image this build builds that
/// drops the stock `/rosout`. Planning resolves every image of a bringup, so
/// the recorded set is narrowed to the plans actually selected.
// RFC-0145 D8.
fn print_compact_log_notes(plans: &[ResolvedBuild]) {
    let Ok(noted) = COMPACT_LOG_NOTES.lock() else {
        return;
    };
    let mut seen = std::collections::BTreeSet::new();
    for p in plans {
        if noted.contains(&p.qualified) && seen.insert(&p.qualified) {
            let image = p.qualified.rsplit(':').next().unwrap_or(&p.qualified);
            eprintln!(
                "nros build: {}",
                nros_orchestration_ir::node_interfaces::compact_log_note(image)
            );
        }
    }
}

/// Whether image `image` of the bringup at `bringup_dir` resolves to the stock
/// node interfaces without `/rosout`, because it logs in the compact format.
fn compact_log_drops_rosout(bringup_dir: &std::path::Path, image: &str) -> bool {
    let Ok(raw) = nros_system_include::read_to_string(bringup_dir.join("system.toml")) else {
        return false;
    };
    let Ok(sys) = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
    else {
        return false;
    };
    let dropped = Some(nros_orchestration_ir::node_interfaces::stock_without_rosout());
    // An image that named that same list itself lost nothing.
    let stated = sys
        .image_for(image)
        .and_then(|i| i.node_interfaces)
        .or(sys.system.node_interfaces);
    stated != dropped && sys.with_image_features(Some(image)).system.node_interfaces == dropped
}

/// A Path A bringup: a `system.toml` in a directory with no build file of its
/// own. A PACKAGE with a `system.toml` beside it is a single-package example
/// (RFC-0098 D3), not a bringup of the workspace around it.
fn is_bringup_dir(dir: &std::path::Path) -> bool {
    dir.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
        .is_file()
        && !nros_orchestration_ir::leaf_system::is_package_dir(dir)
}

/// Package mode's leaf arm: a workspace member that is a single-package leaf
/// (RFC-0098 D3, `leaf_settings::leaf_package`) with an image to build, planned
/// by the leaf road exactly as `nros build` run in its directory plans it.
/// `None` for any other member, and for a leaf that declares no image.
///
/// The workspace's selection flags already chose this package, so the leaf
/// planner gets none of them (they name workspace packages, and it refuses any
/// name but its own), nor `--build-base`: a leaf builds into its own
/// `build/<image>/`.
fn plan_leaf_member(
    pkg: &cargo_nano_ros::provider_scan::WorkspacePackage,
    args: &Args,
    nano_ros_root: Option<&std::path::Path>,
    stale: StaleModel,
) -> Result<Option<Vec<ResolvedBuild>>> {
    let Some(nros_root) = nano_ros_root else {
        return Ok(None);
    };
    if crate::cmd::leaf_settings::leaf_package(&pkg.dir).is_none() {
        return Ok(None);
    }
    let Some(img) = crate::cmd::leaf_settings::resolve_image(&pkg.dir, nros_root, None)? else {
        return Ok(None);
    };
    let mut leaf_args = args.clone();
    leaf_args.images.clear();
    leaf_args.selection = SelectionArgs::default();
    leaf_args.build_base = None;
    leaf_args.workspace = Some(pkg.dir.clone());
    plan_leaf_image(
        &leaf_args,
        &pkg.dir,
        nros_root,
        Planning::Generate,
        img,
        stale,
    )
}

/// Package mode (phase-445 W5): one plan per package of a bringup-less
/// workspace, in the dependency order stage 1 already computed — the colcon
/// shape RFC-0065 D1 names, with RFC-0098 D9's "no root build file".
///
/// * a CMake package gets a generated root at `build/<pkg>/CMakeLists.txt`
///   (the same emitter an image uses, `builder::cmake_root`, with this package
///   as its only subdir and no SYSTEM) — the nano-ros setup, the workspace's
///   interface search path and the rclcpp compat surface that a hand-written
///   umbrella used to spell out — configured into `build/<pkg>/cmake`;
/// * a cargo package that is a single-package leaf goes the leaf road
///   ([`plan_leaf_member`]);
/// * any other cargo package is built by cargo FROM ITS OWN DIRECTORY, so its own
///   `.cargo/config.toml` and `[patch]` rows apply exactly as `cd <pkg> &&
///   cargo build` would, into `build/<pkg>/target`;
/// * an interface package is not built on its own: its bindings are generated
///   into the packages that use it (`nros sync`, and the Find-stub on the cmake
///   side), which is why the hand-written roots never built it either.
fn plan_packages(
    root: &std::path::Path,
    found: &crate::builder::discover::Discovered,
    args: &Args,
    nano_ros_root: Option<&std::path::Path>,
    has_host_tools: bool,
    stale: StaleModel,
) -> Result<Vec<ResolvedBuild>> {
    let mut out = Vec::new();
    // colcon's `--build-base`, relative to the workspace as colcon's is to the
    // cwd it runs in.
    let build_base = match &args.build_base {
        Some(b) if b.is_absolute() => b.clone(),
        Some(b) => root.join(b),
        None => root.join("build"),
    };
    let shown = |p: &std::path::Path| {
        p.strip_prefix(root)
            .map(|r| r.display().to_string())
            .unwrap_or_else(|_| p.display().to_string())
    };
    for pkg in &found.packages {
        if crate::interface_package::dir_is_interface_package(&pkg.dir) {
            eprintln!(
                "nros build: {} — interface package; its bindings are generated into the \
                 packages that use it",
                pkg.name
            );
            continue;
        }
        let routing = crate::routing::route(pkg);
        let build_dir = build_base.join(&pkg.name);
        let (driver, configure, handoff) = if routing.cmake_subdir {
            let Some(nros_root) = nano_ros_root else {
                eyre::bail!(
                    "no nano-ros checkout found, so `{}`'s cmake root cannot be generated. \
                     Pass --nano-ros-path <checkout>.",
                    pkg.name
                );
            };
            // Every other package is excluded: this root builds ONE package
            // (its interface dependencies resolve through the Find-stub, and
            // its cmake dependencies are its own `find_package` calls).
            let excluded = found
                .packages
                .iter()
                .filter(|p| p.dir != pkg.dir)
                .map(|p| p.dir.clone())
                .collect();
            let spec = crate::builder::cmake_root::CmakeRootSpec {
                // One package, no bringup: nothing to derive from.
                cargo_nodes: Vec::new(),
                entries: Vec::new(),
                image_env: false,
                images_only: false,
                owned_identity: None,
                owned_census: None,
                owned_entries: Vec::new(),
                workspace: root.to_path_buf(),
                base_paths: args.selection.sources.base_paths.clone(),
                system: String::new(),
                // No bringup, so no generated entry reads it.
                bringup_dir: PathBuf::new(),
                plan: true,
                platform: "posix".to_string(),
                board: None,
                rmw: "zenoh".to_string(),
                toolchain_file: None,
                dynamic_loader: None,
                nano_ros_root: nros_root.to_path_buf(),
                excluded,
            };
            crate::builder::cmake_root::write(found, &build_dir, &spec)
                .map_err(|e| eyre::eyre!("`{}`: {e}", pkg.name))?;
            let rel = shown(&build_dir);
            let mut a = vec![
                "-S".to_string(),
                rel.clone(),
                "-B".to_string(),
                format!("{rel}/cmake"),
            ];
            // Issue 1304 — same seam as the workspace lane above; `nros_root` is
            // the root this arm already refuses to proceed without.
            a.extend(crate::builder::nano_ros_root_args(nros_root));
            // phase-478 I24 -- this `nros` is the codegen tool.
            a.extend(crate::builder::codegen_tool_arg());
            a.extend(args.cmake_args.iter().cloned());
            crate::builder::build_args::warn_passthrough_once(
                crate::builder::build_args::PassRoad::Cmake,
                &args.native_args,
            );
            a.extend(args.native_args.iter().cloned());
            (
                Driver::CMake,
                Some(Handoff::new("cmake", a).in_dir(root)),
                Handoff::new("cmake", vec!["--build".to_string(), format!("{rel}/cmake")])
                    .in_dir(root),
            )
        } else if let Some(plans) = plan_leaf_member(pkg, args, nano_ros_root, stale)? {
            // Issue 2777 -- a member that is a single-package leaf (its own
            // `system.toml` declares an image) is built as `nros build` in its
            // directory builds it. The plain cargo arm below hands cargo no
            // generated settings, so the leaf's sizing descriptor and board
            // facts never reached its crates: its build carved no parameter
            // store, and the stock parameter services then failed
            // `nros::main!`'s carve assert.
            out.extend(plans);
            continue;
        } else if routing.cargo_member {
            let target_dir = build_dir.join("target").display().to_string();
            let mut a = vec!["build".to_string(), "--target-dir".to_string(), target_dir];
            if args.offline {
                a.push("--frozen".to_string());
            }
            crate::builder::build_args::warn_passthrough_once(
                crate::builder::build_args::PassRoad::Cargo,
                &args.native_args,
            );
            a.extend(args.native_args.iter().cloned());
            // A package with no lock of its own gets one resolved first, as a
            // generated entry does: the PATH shim's project-wide `--locked`
            // cannot create one, and a lock-less leaf is legitimate (its
            // `generated/` message crates are per host, so its lock is not
            // committed — CLAUDE.md, `check-leaf-lockfiles`).
            // RFC-0104 D3 (phase-485 W2): seeded from the pin set first, so the
            // resolve below keeps every pinned version the manifests accept.
            //
            // "Has a lock" means a lock cargo RESOLVED, one that names the
            // package itself. Planning writes the seed (issue 1716), and the
            // fixture builder plans every row with `--dry-run` before building
            // it, so a raw seed is usually here already. Read as the user's
            // lock, it skipped the resolve, and `--frozen` then refused to add
            // the package's own path packages (the `local_msg_pkg` and
            // `multi_package_workspace` compile-check rows). This is the test
            // the generated-entry lane already makes (issue 2451). A lock in a
            // checkout that no `[rust] locked_roots` row tracks is seeded
            // output too (issue 2512), so it is re-resolved as well.
            let had_lock = lock_is_resolved(&pkg.dir, nano_ros_root);
            crate::orchestration::registry_pins::seed(&pkg.dir, nano_ros_root)?;
            let configure = (!had_lock).then(|| {
                let mut u = vec!["update".to_string(), "--workspace".to_string()];
                if args.offline {
                    u.push("--offline".to_string());
                }
                Handoff::new("cargo", u).in_dir(&pkg.dir)
            });
            (
                Driver::Cargo,
                configure,
                Handoff::new("cargo", a).in_dir(&pkg.dir),
            )
        } else {
            continue;
        };
        out.push(ResolvedBuild {
            qualified: pkg.name.clone(),
            board: "linux".to_string(),
            platform: "posix".to_string(),
            driver,
            handoff: Some(handoff),
            rmw: None,
            entry_package: None,
            launch_exec: None,
            target: None,
            profile: None,
            cmake_build_dir: None,
            capabilities: Vec::new(),
            stack_floor_image: None,
            link: None,
            sysroot: None,
            stack_floor: None,
            stack_floor_raise: false,
            kernel: None,
            entry_root: None,
            configure,
            record: crate::orchestration::project_lock::BuildRecord {
                project: root.to_path_buf(),
                cargo_roots: if driver == Driver::Cargo {
                    vec![pkg.dir.clone()]
                } else {
                    Vec::new()
                },
                build_dirs: vec![build_dir.clone(), pkg.dir.join("target")],
                ..Default::default()
            },
            output: None,
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: None,
            package_depends: Some(pkg.depends.iter().cloned().collect()),
        });
    }
    // A workspace whose only buildable packages are host tools builds those
    // (`plan_host_tools`), so it is not empty.
    if out.is_empty() && !has_host_tools {
        eyre::bail!(
            "no buildable package under {} — a workspace with no bringup builds each \
             package with its own build file, and none carries a Cargo.toml or \
             CMakeLists.txt it can build",
            root.display()
        );
    }
    Ok(out)
}

/// [`plan_builds`], with the workspace's host tools planned ahead of the
/// images (RFC-0119 D3, phase-527 W2). What `nros build` drives.
///
/// Separate from [`plan_builds`] because every other caller asks about IMAGES
/// (`nros run` wants exactly one, `nros image-facts` answers for each), and a
/// host tool is not one.
///
/// # Errors
///
/// As [`plan_builds`], or a host tool that cannot be planned.
pub fn plan_with_host_tools(args: &Args) -> Result<Vec<ResolvedBuild>> {
    plan_with_host_tools_and(args, StaleModel::Refuse)
}

/// [`plan_with_host_tools`] with the model door's policy (issue 2350), for
/// `nros build`'s own front door.
fn plan_with_host_tools_and(args: &Args, stale: StaleModel) -> Result<Vec<ResolvedBuild>> {
    let images = plan_builds_with(args, stale)?;
    // `--check` type-checks images; a host tool is not part of one.
    if args.check.is_some() {
        return Ok(images);
    }
    let mut out = plan_host_tools(args, &images)?;
    out.extend(images);
    Ok(out)
}

/// The runner names each image's plans resolve to — `run`, and `flash` —
/// keyed by the image's bringup package. A verb that does not resolve for a
/// board (`run` on real silicon) names no runner, and is not an error here:
/// `nros run` and `nros flash` report it when they are asked.
fn image_runner_names(images: &[ResolvedBuild]) -> BTreeMap<String, BTreeSet<String>> {
    use crate::cmd::run_plan;
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in images {
        let Some(descriptor) = p.descriptor.as_ref() else {
            continue;
        };
        let Some((bringup, _)) = p.qualified.split_once(':') else {
            continue;
        };
        let bench = run_plan::Bench::default();
        let invocation = run_plan::Invocation::default();
        for verb in [
            nros_extension::plan::Verb::Run,
            nros_extension::plan::Verb::Flash,
        ] {
            let inputs = run_plan::Inputs {
                image: &p.qualified,
                board: &p.board,
                descriptor,
                output: p.output.as_ref(),
                tables: &p.run_tables,
                bench: &bench,
                invocation: &invocation,
                exec: None,
            };
            if let Ok(plan) = run_plan::resolve(verb, inputs) {
                out.entry(bringup.to_string())
                    .or_default()
                    .insert(plan.runner.name);
            }
        }
    }
    out
}

/// The image -> runner package edges: for each bringup, the workspace
/// packages providing the runners its images name.
///
/// `wanted` is bringup -> runner names; `by_dir` maps a workspace host-tool
/// package's directory to its name. A name is resolved on the provider search
/// path under the workspace's override policy (RFC-0119 D4), so an undeclared
/// workspace runner that replaces nano-ros's own is REFUSED here — this is a
/// resolution of the name, not a listing — and a declared or allowed one gains
/// its edge. A name with no provider, or an ambiguous one, adds no edge: the
/// image's own run step reports it.
///
/// # Errors
///
/// An override the policy refuses (undeclared, stale declaration, protocol
/// mismatch).
pub fn runner_edges(
    scan: &cargo_nano_ros::provider_scan::ScanResult,
    wanted: &BTreeMap<String, BTreeSet<String>>,
    by_dir: &BTreeMap<PathBuf, String>,
    policy: &cargo_nano_ros::provider_overrides::OverridePolicy,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    use cargo_nano_ros::{
        package_xml::RUNNER_KIND,
        provider_overrides::{PolicyResolveError, resolve_provider},
    };
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (bringup, names) in wanted {
        for name in names {
            let r = match resolve_provider(scan, RUNNER_KIND, name, policy) {
                Ok(r) => r,
                Err(PolicyResolveError::Scan(_)) => continue,
                Err(PolicyResolveError::Override(e)) => eyre::bail!("{e}"),
            };
            for w in &r.warnings {
                eprintln!("warning: {w}");
            }
            let winner = r.resolution.winner.dir;
            let dir = winner.canonicalize().unwrap_or(winner);
            if let Some(pkg) = by_dir.get(&dir) {
                edges
                    .entry(bringup.clone())
                    .or_default()
                    .insert(pkg.clone());
            }
        }
    }
    Ok(edges)
}

/// Stage 4 for the host tools: every `runner` or `command` package the
/// selection keeps, each built for the host into its own directory
/// ([`crate::builder::host_tool`]).
///
/// An image depends on the package providing its runner (RFC-0119 D3): the
/// edge is added to the image's bringup package before the selection is
/// applied, so `--packages-up-to <bringup>` reaches the runner while the
/// image's own root still never lists it. Which package provides a runner name
/// is the provider search path's answer ([`crate::cmd::ws::provider_search_path`]),
/// so a runner resolved from outside the workspace — nano-ros's own, built by
/// `just setup-cli` or shipped prebuilt — adds no edge and is not built here.
fn plan_host_tools(args: &Args, images: &[ResolvedBuild]) -> Result<Vec<ResolvedBuild>> {
    use cargo_nano_ros::{package_xml::RUNNER_KIND, provider_scan};

    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let root = std::fs::canonicalize(&root)
        .wrap_err_with(|| format!("resolving workspace root {}", root.display()))?;
    // A single-package leaf is one package and holds no host tool.
    if nros_orchestration_ir::leaf_system::is_package_dir(&root) {
        return Ok(Vec::new());
    }
    let members = discover::cargo_members_or_walk(&root);
    let mut found = discover_sources(args, &root, &members)?;
    if found.host.is_empty() {
        return Ok(Vec::new());
    }

    // ---- the image -> runner edges ---------------------------------------
    let wanted = image_runner_names(images);
    let offered: BTreeSet<&str> = found
        .host
        .values()
        .flatten()
        .filter(|p| p.kind == RUNNER_KIND)
        .map(|p| p.name.as_str())
        .collect();
    // Scanning the search path costs a walk of the nano-ros tree, so it is
    // done only when a workspace runner could be the answer.
    if wanted
        .values()
        .flatten()
        .any(|n| offered.contains(n.as_str()))
    {
        let path =
            crate::cmd::ws::provider_search_path_for(&root, &args.selection.sources.base_paths)?;
        let scan = provider_scan::scan_search_path(&path)?;
        let by_dir: BTreeMap<PathBuf, String> = found
            .packages
            .iter()
            .filter(|p| found.host.contains_key(&p.dir))
            .map(|p| (p.dir.clone(), p.name.clone()))
            .collect();
        let policy = crate::provider_overrides::policy(&root, &args.allow_overriding)?;
        let wanted: BTreeMap<String, BTreeSet<String>> = wanted
            .into_iter()
            .map(|(b, names)| {
                let names = names
                    .into_iter()
                    .filter(|n| offered.contains(n.as_str()))
                    .collect();
                (b, names)
            })
            .collect();
        let edges = runner_edges(&scan, &wanted, &by_dir, &policy)?;
        for p in &mut found.packages {
            if let Some(runners) = edges.get(&p.name) {
                p.depends.extend(runners.iter().cloned());
            }
        }
    }

    let found =
        discover::select(&found, &args.selection.selection()).map_err(|e| eyre::eyre!("{e}"))?;
    let hosts = found.host_packages();
    if hosts.is_empty() {
        return Ok(Vec::new());
    }

    let nano_ros_root =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &root);
    let triple = crate::orchestration::metadata_build::host_triple();
    // phase-527 W7 — the tree's `nros-extension`, which a scaffolded runner
    // or command names by registry name. A checkout and a released SDK root
    // both carry it at this path.
    let extension_crate = nano_ros_root
        .as_deref()
        .map(|r| {
            r.join("packages/runners")
                .join(crate::builder::host_tool::EXTENSION_CRATE)
        })
        .filter(|p| p.join("Cargo.toml").is_file());
    let host_names: BTreeSet<&str> = hosts.iter().map(|p| p.name.as_str()).collect();
    let mut out = Vec::new();
    for pkg in hosts {
        // Asked before the seed below writes one (see `lock_is_resolved`).
        let has_lock = lock_is_resolved(&pkg.dir, nano_ros_root.as_deref());
        let routing = crate::routing::route(pkg);
        if routing.cargo_member {
            // RFC-0104 D3 — seeded from the pin set first, as every cargo root
            // nros build resolves is.
            crate::orchestration::registry_pins::seed(&pkg.dir, nano_ros_root.as_deref())?;
        }
        // Issue 2299 -- the package's own toolchain, by name, so its cargo
        // can run outside the workspace's `.cargo/config.toml`.
        let toolchain = routing
            .cargo_member
            .then(|| crate::builder::preflight::toolchain_at(&pkg.dir, nano_ros_root.as_deref()))
            .flatten();
        let Some(b) = crate::builder::host_tool::plan(
            &root,
            &pkg.name,
            &pkg.dir,
            routing,
            crate::builder::host_tool::Options {
                host_triple: &triple,
                offline: args.offline,
                has_lock,
                cmake_args: &args.cmake_args,
                extension_crate: extension_crate.as_deref().filter(|_| {
                    routing.cargo_member
                        && crate::builder::host_tool::depends_on_extension(&pkg.dir)
                }),
                toolchain: toolchain.as_deref(),
            },
        ) else {
            eyre::bail!(
                "`{}` provides a host tool and carries neither a Cargo.toml nor a \
                 CMakeLists.txt, so nros build cannot build it",
                pkg.name
            );
        };
        out.push(ResolvedBuild {
            qualified: pkg.name.clone(),
            board: "host".to_string(),
            platform: triple.clone(),
            driver: b.driver,
            handoff: Some(b.handoff),
            rmw: None,
            entry_package: None,
            launch_exec: None,
            target: Some(triple.clone()),
            profile: Some(crate::builder::host_tool::PROFILE.to_string()),
            cmake_build_dir: None,
            capabilities: Vec::new(),
            stack_floor_image: None,
            link: None,
            sysroot: None,
            stack_floor: None,
            stack_floor_raise: false,
            kernel: None,
            entry_root: None,
            configure: b.configure,
            record: crate::orchestration::project_lock::BuildRecord {
                project: root.clone(),
                cargo_roots: if b.driver == Driver::Cargo {
                    vec![pkg.dir.clone()]
                } else {
                    Vec::new()
                },
                build_dirs: vec![b.build_dir],
                ..Default::default()
            },
            output: None,
            descriptor: None,
            run_tables: Default::default(),
            // Only the host tools it depends on order it; an image never
            // waits on a host tool to build, it waits on it to RUN.
            sizing_descriptor: None,
            package_depends: Some(
                pkg.depends
                    .iter()
                    .filter(|d| host_names.contains(d.as_str()))
                    .cloned()
                    .collect(),
            ),
        });
    }
    Ok(out)
}

/// Generate the entry package for a cargo image (W3.b), returning its
/// directory. `None` when the launch tree cannot be resolved — reported as a
/// warning rather than a failure, because a workspace whose entries are still
/// hand-written must keep building through the migration (RFC-0065 D13).
//
// Eight arguments: this is the entry generator's whole input, every parameter is
// a distinct fact about the image being generated, and bundling them into a
// struct would move the argument list rather than shorten it.
//
// This allow is not new. It has been here since the eighth argument arrived, and
// phase-413 W2 inserted `declared_capabilities` BETWEEN it and this function, so
// both it and the doc comment above re-attached to that one-argument function —
// silently, because a detached attribute is still valid syntax on whatever
// follows it. Clippy then reported `too_many_arguments` against `generate_entry`,
// naming the item that LOST the attribute and never the insertion that took it.
#[allow(clippy::too_many_arguments)]
fn generate_entry(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    bringup_dir: &std::path::Path,
    bringup: &str,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    platform: &str,
    nano_ros_root: Option<&std::path::Path>,
    // phase-470 W5.b3 — does THIS image's node graph cross out of Rust? The
    // caller's `image_has_non_rust`, passed rather than re-derived: it reads the
    // discovered package set, which this function does not hold, and a second
    // derivation of "which language is this image" is exactly the drift class
    // that made ~~`has_cpp`~~ answer for the workspace when the question was about
    // the image.
    has_non_rust: bool,
    // Issue 2350 -- the front door's answer for a stale model.
    stale: StaleModel,
) -> Result<GeneratedEntry> {
    use crate::builder::entry::{BoardFacts, EntrySpec};

    let Some(nros_root) = nano_ros_root else {
        return Ok(GeneratedEntry::default());
    };

    // (launch, args) → model → plan → the node packages the launch names.
    let model_rel = match crate::cmd::ws::image_model_rel(bringup_dir, image) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("nros build: warning: cannot resolve launch for `{image_id}`: {e}");
            return Ok(GeneratedEntry::default());
        }
    };
    // phase-460 W1 follow-up -- the gated door, as every other consumer of a
    // resolved model. A refused or stale model stops the build here; only an
    // UNRESOLVABLE one keeps the warning below.
    let model_path = match open_model(bringup_dir, &model_rel, stale) {
        Ok(p) => p,
        Err(ModelDoor::Refused(r)) => eyre::bail!("`{image_id}`: {r}"),
        Err(ModelDoor::Unresolved(e)) => {
            eprintln!("nros build: warning: cannot resolve the model for `{image_id}`: {e}");
            return Ok(GeneratedEntry::default());
        }
    };

    // A workspace that still has its hand-written entry keeps it. Generating a
    // second one would be redundant at best and a conflicting `[[bin]]` name at
    // worst — and D13's migration is a DELETION: remove the hand-written entry
    // and the next build generates it. This is what makes the migration
    // incremental, one entry at a time.
    // Keyed on the MANIFEST, not the directory. `git rm -r src/<entry>` leaves
    // gitignored residue behind — `.cargo/` holds the sync-written sidecar —
    // so a directory-existence check reads a deleted entry as still present and
    // silently generates nothing. phase-383 W10 tripped over exactly that on
    // the first workspace it tried.
    if owned_entry_dir(root, base_paths, image_id, image)?.is_some() {
        return Ok(GeneratedEntry::default());
    }

    // GitHub #6812 -- the entry this generates is `nros::main!`, which makes
    // the safety stop for its own road, and the schedule is resolved below,
    // which runs the real-time driver or makes the stop when it derives
    // nothing; a release derived later is not refused before either.
    let mut plan = match crate::codegen::entry::plan_from_model_for(
        &model_path,
        image.board.clone(),
        Some(image_id),
        nros_orchestration_ir::callback_record::FixedPointFollows::Yes,
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("nros build: warning: cannot plan `{image_id}`: {e}");
            return Ok(GeneratedEntry::default());
        }
    };
    // phase-470 W5.b2 (issue 1288) — resolve the SCHEDULE, because the board
    // crate's feature set depends on it (`builder::entry::schedule_board_features`,
    // which owns the rationale). Same `resolve_sched_tasks` over the same model the
    // `nros::main!` expansion runs, so the feature and the code it gates cannot
    // disagree.
    //
    // A refusal here is REPORTED and not fatal: the macro resolves the same
    // table and will refuse with the same reason, at the point where the user
    // can read it against their own sched task table. Deriving no features from a
    // table that did not resolve is then a compile error naming the missing
    // `run_sched_tasks`, which is the loud half of the asymmetry that function
    // describes.
    //
    // GitHub #6996 -- an RTIC image's levels are keyed on `rtic`, as the macro
    // keys them.
    let overlay = nros_orchestration_ir::overlay::load_beside(&model_path)
        .map_err(|e| eyre::eyre!("nros build: image `{image_id}`: {e}"))?;
    let plan_rtos = crate::codegen::entry::image_sched_task_key(
        &overlay,
        Some(image_id),
        &plan.board,
        nros_entry_lower::sched_task_rtos_key_for(&plan.board),
    );
    let rtic_plan =
        crate::codegen::entry::rtic_priority_plan(&plan.board, plan_rtos, &descriptor.entry_types);
    if let Err(e) =
        crate::codegen::entry::resolve_plan_sched_in(&mut plan, plan_rtos, rtic_plan.as_ref())
    {
        eprintln!("nros build: warning: cannot resolve sched tasks for `{image_id}`: {e}");
    }

    // Issue 1706 -- a launch `<param>` seeds the parameter store through the
    // same declare path a `param_services` image uses, so the image needs the
    // store's heap whether or not it declares the axis. The decision (an
    // implied STORE, never implied services): a node that declares parameters
    // locally is legitimate ROS without the six services, so refusing it or
    // switching services on would both be wrong; what it cannot do without is
    // the allocation. A store reached only from APP code is invisible here and
    // is caught at run time instead, where the declaration is refused with the
    // number (`report_parameter_store_refused`).
    let launch_seeds_params = plan.nodes.iter().any(|n| !n.params.is_empty());

    let nodes = launch_closure(root, base_paths, &plan)
        .map_err(|e| eyre::eyre!("finding the packages of image `{image_id}`: {e}"))?;

    // Where the entry will be written — needed to make its dependency paths
    // relative, and computed before the spec because the spec carries them.
    // Also before the C/C++ branch below, which writes into it and nothing
    // else.
    let entry_dir_for_deps = root
        .join("build")
        .join(coordinate(platform, image))
        .join(crate::builder::entry::package_name(image_id));

    // ---- phase-470 W5.b3 (issue 1288) — the C/C++ west application --------
    //
    // A Zephyr image whose node graph crosses out of Rust gets an application
    // and NO cargo entry: `nano_ros_add_executable(... BRINGUP ...)` generates
    // the TU that carries `main`, so there is no `Cargo.toml`, no `src/lib.rs`
    // and no `build.rs` to write.
    //
    // Branching HERE, before the facade block, is the point: the selection
    // facade is a Rust crate that a Rust entry depends on, and it is emitted
    // per ENTRY PACKAGE. A C/C++ image has no entry crate to carry it, so
    // reaching that block would refuse a build over a facade nothing could
    // use. (The eight hand-written C/C++ applications never met it either —
    // they returned at the `hand_written` check above.)
    //
    // `has_non_rust` is the caller's `image_has_non_rust`, the same predicate
    // that routes a NATIVE image to the cmake driver. One predicate, so the
    // language a workspace is built in cannot differ by platform.
    if has_non_rust {
        if image.before_boot.is_some() {
            return Err(before_boot_not_on_c_road(image_id));
        }
        if !image.node_features.is_empty() {
            return Err(features_not_on_c_road(image_id));
        }
        let mut app = crate::builder::west_app::resolve_cmake(
            root,
            base_paths,
            &entry_dir_for_deps,
            bringup_dir,
            image_id,
            image.launch.as_deref(),
            &image.args,
            image.panic.as_deref(),
            platform,
            &nodes,
        )
        .map_err(|e| eyre::eyre!("generating the west application for `{image_id}`: {e}"))?;
        if launch_seeds_params {
            app.capabilities
                .push(crate::builder::west_app::PARAM_STORE_AXIS.to_string());
        }
        // phase-481 W1 -- the image, for the module hook's Kconfig fragment.
        // `nano_ros_add_executable(... TYPED)` is a C++ entry.
        app.image = Some(
            crate::builder::west_app::ImageStatement::new(
                &entry_dir_for_deps,
                bringup_dir,
                image_id,
                "cpp",
            )
            .map_err(|e| eyre::eyre!("generating the west application for `{image_id}`: {e}"))?,
        );
        crate::builder::west_app::write(&app, &entry_dir_for_deps)
            .map_err(|e| eyre::eyre!("generating the west application for `{image_id}`: {e}"))?;
        // phase-439 W6 (issue 1252) -- the image's message-bound fragment,
        // composed BEFORE the configure from the same closure, tables and
        // entity inventory the configure's composer will read, beside stage
        // 3.5's answer. The configure copies it in ahead of its first reader
        // (`nros_resolved_seed_message_bounds`), so a configure that agrees
        // spends no pass deriving it. Never fatal: no seed is today's
        // behaviour, and the reason is said once.
        if let Some(cm) = app.cmake.as_ref() {
            let resolved_dir = root
                .join("build")
                .join(crate::resolve::dir_name_for(bringup, image_id));
            let probe_codegen = probe_bound_tables(
                root,
                nros_lang::Language::parse(&cm.lang).unwrap_or(nros_lang::Language::Cpp),
            );
            let node_dirs: Vec<std::path::PathBuf> = nodes.iter().map(|(_, d)| d.clone()).collect();
            match crate::message_bound_knobs::write_west_seed(
                &resolved_dir,
                &probe_codegen,
                &node_dirs,
                crate::cmd::configure::interface_search_path_for(root, base_paths).as_deref(),
                crate::message_bound_knobs::SeedBasis::ClosureAllowed,
            ) {
                Ok(p) => eprintln!("nros build:   message bounds seeded → {}", p.display()),
                Err(nd) => crate::resolve::report_not_derived(
                    "message bounds not seeded",
                    &plan::qualified(bringup, image_id),
                    &nd,
                )?,
            }
        }
        return Ok(GeneratedEntry {
            dir: Some(entry_dir_for_deps),
            // A C/C++ west application: no Rust runner spawns its tasks.
            spawned_task_stacks: None,
        });
    }

    let launch = match image.launch.as_deref() {
        Some(f) => format!("{bringup}:{f}"),
        None => bringup.to_string(),
    };
    // Most specific first: the image id IS the deploy key when an image is
    // named after a board, but `[image.linux_service_server]` is not, and
    // `[image.robot1]` is not — so the board and platform back it up. ONE list,
    // consumed by both the deploy token and the board crate, because the macro
    // resolves the crate FROM the token: two searches could disagree, and the
    // disagreement is a generated entry that does not compile.
    let board_name = image.board.clone().unwrap_or_default();
    // BOARD first, then the image id, then the platform.
    //
    // The board is what the user DECLARED; the image id is a label that may or
    // may not happen to be a board token. Taking the id first resolved
    // `[image.freertos] board = "mps2-an385-freertos"` to the generic
    // `freertos` board — a real board, so nothing failed until the link, where
    // the mps2 board's lwIP glue was simply absent:
    //
    //   undefined reference to `lwip_setsockopt' … `lwip_socket_thread_init'
    //
    // The hand-written entry said `DEPLOY mps2-an385-freertos`. A generated one
    // must not quietly pick a different board than the image names — that is
    // issue 0798 with the roles reversed.
    let candidates = crate::builder::entry::deploy_candidates(
        &board_name,
        image_id,
        platform,
        &descriptor.names,
    );
    // RFC-0111 D3 (phase-562 W2) — the image's framework, resolved ONCE
    // against its board. The candidate search above only finds the board; it
    // no longer picks the framework.
    let framework = descriptor
        .image_framework(&board_name, image.framework.as_deref())
        .map_err(|e| {
            // RFC-0129 D7 -- at the image's line, and the board's.
            crate::fix::framework_refusal(
                &crate::fix::workspace_files(root, base_paths),
                image_id,
                &board_name,
                descriptor.source_file(nano_ros_root).as_deref(),
                &e,
            )
            .report()
        })?;

    // Where the entry will be written — needed to make its dependency paths
    // relative, and computed before the spec because the spec carries them.
    let entry_dir_for_deps = generated_entry_dir(root, platform, image, image_id);

    // Snapshotted before the spec takes `nodes`: the Zephyr arm below seeds its
    // `[patch]` walk from them (`registry_patches_from`).
    let spec_nodes_dirs: Vec<PathBuf> = nodes.iter().map(|(_, d)| d.clone()).collect();
    // phase-531 W6 -- and the names, which seed the interface closure a Rust
    // west application names for per-message type support.
    let spec_node_names: Vec<String> = nodes.iter().map(|(n, _)| n.clone()).collect();

    // Every Rust road reaches this spec, so the key is checked here once.
    crate::orchestration::image::validate_before_boot(image.before_boot.as_deref())
        .map_err(|e| eyre::eyre!("`[image.{image_id}]`: {e}"))?;
    // RFC-0121 D9 — the image's node features, resolved here once for every
    // Rust road against what each node package's manifest declares.
    let node_features = image_node_features(image_id, &image.node_features, &nodes)?;
    // The bringup's `system.toml`, the declaration the image belongs to: its
    // edition and capabilities reach the west half's backend dependency
    // (issue 2393) and, below, the entry's selection (RFC-0071 D13).
    let sys = {
        let toml_path = bringup_dir.join("system.toml");
        let raw = nros_system_include::read_to_string(&toml_path)
            .map_err(|e| eyre::eyre!("reading {}: {e}", toml_path.display()))?;
        toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
            .map_err(|e| eyre::eyre!("parsing {}: {e}", toml_path.display()))?
    };
    // GitHub #7649 -- the entry shape the image chose, through the one
    // resolver `nros::main!` asks too: a start/stop image's generated entry is
    // a staticlib, and an unbootable choice is refused here, at the image,
    // rather than as a compile error in a package nobody wrote.
    let entry_shape = nros_orchestration_ir::image_entry_shape(
        image.entry_shape.as_deref(),
        framework,
        Some(
            &descriptor
                .entry_shapes
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        ),
    )
    .map_err(|e| eyre::eyre!("`[image.{image_id}]` on board `{board_name}`: {e}"))?;
    let mut spec = EntrySpec {
        image_id: image_id.to_string(),
        launch,
        args: image.args.clone(),
        panic: image.panic.clone(),
        before_boot: image.before_boot.clone(),
        host_producers: image.producers.unwrap_or(true),
        nodes,
        node_features,
        nano_ros_root: nros_root.to_path_buf(),
        // Derived below, once the board crate is known.
        selection: None,
        // A `[[bridge]]` in the bringup makes the macro emit a call into
        // `nros_bridge`; nothing in the package graph implies it, and the
        // hand-written bridge entries listed it by hand.
        bringup_deps: {
            let mut v = Vec::new();
            let toml_path = bringup_dir.join("system.toml");
            if nros_system_include::read_to_string(&toml_path)
                .ok()
                .and_then(|t| t.parse::<toml::Value>().ok())
                .and_then(|d| {
                    d.get("bridge")
                        .map(|b| b.as_array().is_some_and(|a| !a.is_empty()))
                })
                .unwrap_or(false)
            {
                let rel = crate::builder::paths::entry_dep_rel(
                    &entry_dir_for_deps,
                    &nros_root.join("packages/rmw/bridge"),
                )
                .map_err(|e| eyre::eyre!("{e}"))?;
                v.push(format!(
                    "nros-bridge = {{ path = \"{rel}\", features = [\"std\", \"config\"] }}"
                ));
            }
            v.extend(
                bridge_entry_deps(bringup_dir, &entry_dir_for_deps, nros_root, &candidates)
                    .map_err(|e| eyre::eyre!("{e}"))?,
            );
            v
        },
        // phase-470 W5.a — the WEST APPLICATION half. A Zephyr staticlib entry
        // IS the west application's directory (`rust_cargo_application()` runs
        // cargo from `CMAKE_CURRENT_SOURCE_DIR` with no `--manifest-path`), so
        // its manifest has to carry what no settings file can reach it with.
        west: match descriptor.entry_kind {
            crate::orchestration::board_descriptor::EntryKind::ZephyrStaticlib => Some(
                crate::builder::west_app::resolve(
                    root,
                    base_paths,
                    &entry_dir_for_deps,
                    nros_root,
                    image_id,
                    image.rmw.as_deref(),
                    &sys,
                    &descriptor.platform_feature,
                    // Seeded from the NODE packages, because the entry manifest
                    // these rows go into has not been written yet.
                    &registry_patches_from(root, nros_root, &spec_nodes_dirs),
                )
                .and_then(|mut app| {
                    // Issue 1702 -- the declared axes reach Kconfig from the
                    // generated CMakeLists (see `capability_kconfig_cmake`).
                    app.capabilities = declared_capabilities_for(bringup_dir, Some(image_id))
                        .into_iter()
                        .map(str::to_string)
                        .collect();
                    if launch_seeds_params {
                        app.capabilities
                            .push(crate::builder::west_app::PARAM_STORE_AXIS.to_string());
                    }
                    // phase-481 W1 -- the image, for the module hook.
                    app.image = Some(crate::builder::west_app::ImageStatement::new(
                        &entry_dir_for_deps,
                        bringup_dir,
                        image_id,
                        "rust",
                    )?);
                    // phase-531 W6 -- a backend whose topic lookup is a
                    // per-message table (Cyclone DDS) needs the image's
                    // interface closure named, since a Rust application calls
                    // no `find_package(<pkg>)` to generate it.
                    if app.needs_message_typesupport {
                        app.typesupport_packages = interface_typesupport_specs(
                            root,
                            &entry_dir_for_deps,
                            &spec_node_names,
                        )
                        .map_err(|e| e.to_string())?;
                    }
                    Ok(app)
                })
                .map_err(|e| eyre::eyre!("{e}"))?,
            ),
            _ => None,
        },
        entry_shape,
    };
    let mut facts = BoardFacts::from_descriptor_for(descriptor, &candidates);
    // phase-470 W5.b2 (issue 1288) — the board-crate features this IMAGE's
    // schedule implies, on top of whatever its descriptor declares. The
    // descriptor's `board_features` is a property of the BOARD and cannot say
    // this: `sched_tasks` is true of an image whose bringup declares them and false of
    // its sibling on the same board. `builder::entry::schedule_board_features`
    // owns the derivation and the case against declaring it instead.
    if let Some(krate) = facts.board_crate.clone() {
        let crate_dir = nros_root.join(
            facts
                .crate_path
                .clone()
                .unwrap_or_else(|| format!("packages/boards/{krate}")),
        );
        facts
            .board_features
            .extend(crate::builder::entry::schedule_board_features(
                plan.resolved_sched_tasks.as_ref(),
                |f| crate::orchestration::facade::crate_declares_feature(&crate_dir, f),
            ));
        // Issue 1305 — the entry surface the image's resolved framework
        // drives (`board-entry` / `rtic` on the mps2 bare-metal crate), by the
        // same derivation a single-package leaf's selection package uses.
        facts
            .board_features
            .extend(crate::builder::entry::entry_surface_features(
                framework,
                |f| crate::orchestration::facade::crate_declares_feature(&crate_dir, f),
            ));
        facts.board_features.sort();
        facts.board_features.dedup();
    }
    // phase-535 W6 — the crates the image's framework names from the entry's
    // own crate root (`rtic` and the device crate, for RTIC).
    facts.crate_root_deps.extend(
        crate::builder::entry::framework_entry_deps(
            framework,
            &candidates,
            nros_root,
            &entry_dir_for_deps,
        )
        .map_err(|e| eyre::eyre!("`[image.{image_id}]`: {e}"))?,
    );
    // RFC-0071 D13 — the entry states its own features and registration; no
    // selection package is written for it. Derived from `sys` (above).
    {
        let board_dir = facts.board_crate.as_ref().map(|k| {
            nros_root.join(
                facts
                    .crate_path
                    .clone()
                    .unwrap_or_else(|| format!("packages/boards/{k}")),
            )
        });
        spec.selection = Some(
            crate::orchestration::facade::entry_selection(
                root,
                base_paths,
                &crate::builder::entry::package_name(image_id),
                &sys,
                nros_root,
                board_dir.as_deref(),
            )
            .map_err(|e| eyre::eyre!("deriving the selection for `{image_id}`: {e}"))?,
        );
    }
    let parent = entry_dir_for_deps
        .parent()
        .expect("generated_entry_dir always has a coordinate parent")
        .to_path_buf();
    let dir = crate::builder::entry::write(&spec, &facts, &parent)
        .map_err(|e| eyre::eyre!("generating the entry for `{image_id}`: {e}"))?;
    // The shell around it. AFTER the entry, because `is_materialized` guards
    // both and a user who took ownership owns the `CMakeLists.txt` too.
    if let Some(west) = &spec.west {
        crate::builder::west_app::write(west, &dir)
            .map_err(|e| eyre::eyre!("generating the west application for `{image_id}`: {e}"))?;
    }
    // Issues 2784, 2732 -- the stacks the entry allocates, each level's derived
    // from its members by the rule `nros::main!` runs
    // (`derive_level_stacks_for`): the RESOLVED table carries only authored
    // stacks, and a level that authors none would read as the port's default.
    let runner = if has_non_rust {
        nros_orchestration_ir::LevelRunner::C
    } else {
        nros_orchestration_ir::LevelRunner::Rust
    };
    // GitHub #6753 -- the Rust frame is per pointer width; the board's triple
    // says which (the triple `[target] pointer_bytes` is read from too).
    let pointer_bytes = descriptor
        .target
        .clone()
        .or_else(|| {
            descriptor
                .zephyr
                .as_ref()
                .and_then(|z| z.rust_target_for_host())
        })
        .and_then(|t| crate::sizing_descriptor::pointer_bytes_for_triple(&t));
    let stack_table =
        crate::codegen::entry::derived_stack_table(&plan, plan_rtos, runner, pointer_bytes)?;
    // Issue 2784 -- the sched tasks and their stacks, for the stack-floor
    // check's per-task roles (the C/C++ road reads `nros_priority_plan.json`).
    crate::cmd::stack_floor::write_sched_tasks(&dir, plan_rtos, &plan.board, stack_table.as_ref())?;
    // Issue 2732 -- what the image spawns, for the allocator that holds the
    // stacks: the ThreadX byte pool, the one port whose task stacks come out of
    // an allocator a build sizes (FreeRTOS, Zephyr and NuttX entries reserve
    // them as statics). Stated only for a Rust entry: it is the Rust runner's
    // boot rule that decides which task is spawned.
    let spawned_task_stacks = if has_non_rust {
        None
    } else {
        crate::orchestration::board_key::board_family(&plan.board)
            .ok()
            .filter(|f| *f == nros_entry_lower::BoardFamily::Threadx)
            .and_then(|family| {
                let single = nros_orchestration_ir::ResolvedSchedTaskTable {
                    sched_tasks: Vec::new(),
                };
                crate::sizing_descriptor::spawned_sched_task_stacks(
                    stack_table.as_ref().unwrap_or(&single),
                    family,
                )
            })
    };

    Ok(GeneratedEntry {
        dir: Some(dir),
        spawned_task_stacks,
    })
}

/// What [`generate_entry`] produced for one image.
#[derive(Debug, Default)]
struct GeneratedEntry {
    /// The generated entry package, or `None` when a hand-written one
    /// suppressed generation or the launch could not be resolved here.
    dir: Option<PathBuf>,
    /// Issue 2732 -- the stacks the entry spawns its sched tasks on, for the
    /// image's sizing descriptor.
    spawned_task_stacks: Option<crate::sizing_descriptor::SpawnedSchedTaskStacks>,
}

/// Issue 0827 — the pool knobs stage 3.5 DERIVED for this image, as `[env]`
/// rows for its settings file. Empty when the resolve refused (the common case:
/// only images whose launch carries a contract sidecar describe wiring).
///
/// Rendered by `leaf_entity_env::render_env_sidecar` and read back, not
/// re-spelled here: that renderer is where the knob NAMES, the consumer floors
/// (issue 1015) and the deliberate omission of `ZPICO_MAX_QUERYABLES` live, and
/// a second list would be the drift this repository keeps paying for.
///
/// Issue 2298 — the payload classes and the take buffer are derived here by
/// the leaf road's own functions, over the IMAGE's message closure
/// (`closure_tables`, from [`image_closure_tables`]) rather than the
/// workspace's whole `generated/` tree, so a workspace image and the leaf
/// build of the same node state the same sizes.
fn derived_pool_env(
    image: &ResolvedImage,
    closure_tables: &[PathBuf],
) -> std::collections::BTreeMap<String, String> {
    let resolved = &image.resolved;
    let Some(knobs) = resolved.knobs() else {
        return std::collections::BTreeMap::new();
    };
    let payload = match &image.inventory {
        Some(inv) => crate::leaf_payload_classes::payload_classes_over(closure_tables, inv),
        None => crate::leaf_payload_classes::PayloadClasses::Refused {
            reason: "the image's entity inventory was not composed".to_string(),
        },
    };
    let take = crate::leaf_take_buffer::take_buffer_over(closure_tables);
    for (what, reason) in [
        (
            "payload classes",
            match &payload {
                crate::leaf_payload_classes::PayloadClasses::Refused { reason } => Some(reason),
                _ => None,
            },
        ),
        (
            "take buffer",
            match &take {
                crate::leaf_take_buffer::TakeBuffer::Refused { reason } => Some(reason),
                _ => None,
            },
        ),
    ] {
        // Issue 2332 — a safe default, which the sizing summary line already
        // counts (`--explain-sizing` names it): detail, not a warning.
        if let Some(reason) = reason {
            crate::build_notes::detail(format!(
                "nros build:   {what} not derived for `{}`, so the crate default stands: {reason}",
                resolved.image.entry
            ));
        }
    }
    let body = crate::leaf_entity_env::render_env_sidecar(knobs, &payload, &take, &resolved.source);
    crate::leaf_entity_env::env_rows(&body)
}

/// phase-531 W6 — `nros_zephyr_interface_typesupport(PACKAGES …)` specs for
/// the interface closure of `seeds` (the image's node packages), in dependency
/// order: `<pkg>=<dir>` when the package is a member of this workspace (its
/// `.msg` files are in `<dir>`, written relative to `entry_dir` so the
/// generated file is the same on every machine), `<pkg>` otherwise (found through
/// `AMENT_PREFIX_PATH` at configure time, as `find_package(<pkg>)` would).
fn interface_typesupport_specs(
    root: &std::path::Path,
    entry_dir: &std::path::Path,
    seeds: &[String],
) -> Result<Vec<String>> {
    let (packages, _) = cargo_nano_ros::provider_scan::scan_workspace_packages(root)?;
    let order = crate::leaf_payload_classes::image_interface_packages(
        root,
        seeds.iter().cloned(),
        |name| {
            packages
                .iter()
                .find(|p| p.name == name)
                .map(|p| p.depends.iter().cloned().collect())
        },
    );
    order
        .into_iter()
        .map(|name| match packages.iter().find(|p| p.name == name) {
            Some(p) => crate::builder::paths::entry_dep_rel(entry_dir, &p.dir)
                .map(|rel| format!("{name}={rel}"))
                .map_err(|e| eyre::eyre!("{e}")),
            None => Ok(name),
        })
        .collect()
}

/// Issue 2298 — the bound tables of one image's message closure: the node
/// packages its resolved model instantiates, followed through the workspace's
/// `<depend>` graph into `generated/`.
///
/// Seeded from the MODEL's node instances (which the resolver reached through
/// every `<include>`), plus the per-component rows of the derivation, so a
/// component the model names only through its contract still counts.
fn image_closure_tables(
    root: &std::path::Path,
    image: &ResolvedImage,
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
) -> Vec<PathBuf> {
    let mut seeds: Vec<String> = image
        .resolved
        .per_component
        .iter()
        .map(|(pkg, ..)| pkg.clone())
        .collect();
    if let Some(model) = &image.model {
        seeds.extend(model.structure.nodes.values().filter_map(|n| n.pkg.clone()));
    }
    crate::leaf_payload_classes::image_closure_bound_tables(root, seeds, |name| {
        packages
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.depends.iter().cloned().collect())
    })
}

/// The `[patch.crates-io]` rows an image's cargo graph needs, as crate name →
/// absolute crate root.
///
/// Walks the entry manifest and, through PATH dependencies, every package it
/// reaches inside the workspace (`src/*`, `generated/*`), collecting the deps
/// each names REGISTRY-style. A name that is a generated message crate of this
/// workspace, or an in-repo nano-ros crate, gets a row; anything else is a real
/// registry crate and gets none. Only names the graph actually spells
/// registry-style, so cargo never warns about an unused patch — the same rule
/// sync's managed block follows (RFC-0067 D1).
///
/// The board descriptor's own `[patch]` rows (the NuttX `libc` fork) are merged
/// by `cargo_config::render`, not here.
pub(crate) fn registry_patches(
    ws_root: &std::path::Path,
    nano_ros_root: &std::path::Path,
    entry_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, PathBuf> {
    registry_patches_from(ws_root, nano_ros_root, &[entry_dir.to_path_buf()])
}

/// [`registry_patches`], seeded from several packages instead of one entry.
///
/// The Zephyr road needs this: its rows go INTO the entry manifest
/// (`builder::west_app` — the west driver has no settings file to put them
/// in), so they have to be derived BEFORE that manifest exists. Seeding from
/// the node packages the launch file names reaches the same closure, because
/// everything the entry contributes beyond them is a path dep outside the
/// workspace, which this walk does not follow anyway.
pub(crate) fn registry_patches_from(
    ws_root: &std::path::Path,
    nano_ros_root: &std::path::Path,
    seeds: &[PathBuf],
) -> std::collections::BTreeMap<String, PathBuf> {
    // Issue 0849 — rows are spelled from this root; a symlinked spelling beside
    // canonical seeds is two copies of every core crate to cargo.
    let nano_ros_root = &nano_ros_root
        .canonicalize()
        .unwrap_or_else(|_| nano_ros_root.to_path_buf());
    let mut out = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut queue: Vec<PathBuf> = seeds.to_vec();
    while let Some(dir) = queue.pop() {
        let dir = dir.canonicalize().unwrap_or(dir);
        if !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        for name in crate::cmd::ws::registry_style_dep_names(&body) {
            let generated = ws_root.join("generated").join(&name);
            if generated.join("Cargo.toml").is_file() {
                out.insert(name, generated);
            } else if let Some(sub) = crate::cmd::ws::nros_crate_subpath(&name) {
                let root = nano_ros_root.join(sub);
                if root.join("Cargo.toml").is_file() {
                    out.insert(name, root);
                }
            }
        }
        // Follow path deps inside the workspace, and any OUTSIDE nano-ros's
        // own tree: a board package's crate (RFC-0135 D2) is the entry's path
        // dep from wherever the package lives, and it registry-names the
        // nano-ros crates it needs, so its rows must be here. The nano-ros
        // crates path-depend on each other and never registry-name an
        // in-repo crate, so their walk is skipped.
        let Ok(doc) = body.parse::<toml::Value>() else {
            continue;
        };
        let mut tables: Vec<&toml::Value> = ["dependencies", "build-dependencies"]
            .iter()
            .filter_map(|k| doc.get(*k))
            .collect();
        if let Some(targets) = doc.get("target").and_then(|t| t.as_table()) {
            for t in targets.values() {
                tables.extend(
                    ["dependencies", "build-dependencies"]
                        .iter()
                        .filter_map(|k| t.get(*k)),
                );
            }
        }
        for deps in tables.into_iter().filter_map(|t| t.as_table()) {
            for spec in deps.values() {
                let Some(p) = spec.get("path").and_then(|p| p.as_str()) else {
                    continue;
                };
                let next = dir.join(p);
                let next = next.canonicalize().unwrap_or(next);
                if next.starts_with(ws_root) || is_board_package_crate(&next, nano_ros_root) {
                    queue.push(next);
                }
            }
        }
    }
    out
}

/// A path dep the registry-patch walk follows although it is outside the
/// workspace: any crate outside nano-ros's own crate directories. Those
/// (`packages/{api,boards,core,platform,rmw,...}`) path-depend on each other and
/// registry-name nothing the entry must patch; a board package's crate is
/// anywhere else, including a test fixture under `packages/testing`.
fn is_board_package_crate(dir: &std::path::Path, nano_ros_root: &std::path::Path) -> bool {
    match dir.strip_prefix(nano_ros_root) {
        Err(_) => true,
        Ok(rel) => !rel.starts_with("packages") || rel.starts_with("packages/testing"),
    }
}

/// The crates a BRIDGE entry must name directly, derived from the bringup.
///
/// `nros::main!` emits `::<crate>::register()` for every backend the bridge
/// spans and `::nros_rmw_cyclonedds::register::<M>()` for each non-flat egress
/// type, so those crates have to be in the ENTRY's dependency list — a feature
/// on the board crate compiles and links them but does not put their names in
/// scope. The two hand-written bridge entries listed them by hand; this is the
/// same list, derived.
///
/// **Backends.** The set is the image's own RMW plus every `[[domain]].rmw` —
/// the same derivation `facade::image_backends` and the MACRO's `bridge_rmws`
/// both make. The crate name is then read out of the BOARD crate's own
/// `rmw-<x> = ["dep:<crate>"]` feature rather than from a table here. That is
/// deliberate: a table here would be one more spelling of a fact the board
/// already states. (The macro carried a three-arm one, ~~`rmw_crate_ident`~~,
/// until issue 1298 moved it to each backend's `[rmw.provides.cargo]`.) If the
/// board ever names a crate that is not there, the build fails with the missing
/// name rather than silently linking the wrong backend.
///
/// **Message crates.** `nros sync` writes `<bringup>/nros-bridge.toml` with a
/// `[[register_type]] rust_path = "std_msgs::msg::Header"` per non-flat egress
/// type; the crate is the first segment, and it lives in `generated/`.
fn bridge_entry_deps(
    bringup_dir: &std::path::Path,
    entry_dir: &std::path::Path,
    nros_root: &std::path::Path,
    candidates: &[&str],
) -> Result<Vec<String>> {
    let Ok(text) = nros_system_include::read_to_string(bringup_dir.join("system.toml")) else {
        return Ok(Vec::new());
    };
    let Ok(doc) = text.parse::<toml::Value>() else {
        return Ok(Vec::new());
    };
    // Only a bringup that declares a bridge needs any of this.
    if doc
        .get("bridge")
        .and_then(|b| b.as_array())
        .is_none_or(|a| a.is_empty())
    {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();

    // ---- backends, via the board crate's own feature table -----------------
    let board_dir = crate::builder::entry::macro_board_crate(candidates)
        .map(|k| nros_root.join("packages/boards").join(k));
    let board_manifest = board_dir
        .as_ref()
        // Issue 2478 — the board crate's feature table is a configure input
        // outside the project, so the read is recorded for the stamp.
        .and_then(|d| crate::configure_stamp::read_external(&d.join("Cargo.toml")).ok())
        .and_then(|t| t.parse::<toml::Value>().ok());

    let mut rmws: Vec<String> = doc
        .get("domain")
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|d| d.get("rmw").and_then(|r| r.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    rmws.sort();
    rmws.dedup();

    for rmw in &rmws {
        let feature = format!("rmw-{rmw}");
        let Some(krate) = board_manifest
            .as_ref()
            .and_then(|m| m.get("features")?.get(&feature)?.as_array().cloned())
            .and_then(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .find_map(|v| v.strip_prefix("dep:").map(str::to_string))
            })
        else {
            // The board does not carry this backend. Not an error here: a board
            // that cannot host a domain is the SYSTEM's problem and is reported
            // where the system resolves, with the board named.
            continue;
        };
        // `packages/rmw/<family>/<crate>` — located rather than assumed, since
        // the family directory is not the crate name (`nros-rmw-xrce-cffi`
        // lives under `xrce/`).
        let Some(path) = ["zenoh", "cyclonedds", "xrce", "uorb", "dds"]
            .iter()
            .map(|fam| nros_root.join("packages/rmw").join(fam).join(&krate))
            .find(|p| p.join("Cargo.toml").is_file())
        else {
            continue;
        };
        let rel = crate::builder::paths::entry_dep_rel(entry_dir, &path)
            .map_err(|e| eyre::eyre!("{e}"))?;
        out.push(format!("{krate} = {{ path = \"{rel}\" }}"));
    }

    // ---- message crates named by the generated bridge config ---------------
    if let Ok(cfg) = std::fs::read_to_string(bringup_dir.join("nros-bridge.toml"))
        && let Ok(cfg) = cfg.parse::<toml::Value>()
    {
        let rows = cfg
            .get("register_type")
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();

        // A cyclonedds `register_type` makes the macro emit
        // `::nros_rmw_cyclonedds::register::<M>()` — the WRAPPER crate, not the
        // `-sys` one the board feature pulls. `-sys` depends on it, so it is
        // already linked; what is missing is only the NAME in the entry's
        // scope. Keyed on the row's own `rmw` field, which is what the macro
        // filters on, rather than on "cyclonedds is among the domains": a
        // bridge can span cyclonedds and still register no non-flat type, and
        // then the macro emits no such call.
        if rows
            .iter()
            .any(|t| t.get("rmw").and_then(|r| r.as_str()) == Some("cyclonedds"))
            && let Some(path) = ["cyclonedds"]
                .iter()
                .map(|fam| {
                    nros_root
                        .join("packages/rmw")
                        .join(fam)
                        .join("nros-rmw-cyclonedds")
                })
                .find(|p| p.join("Cargo.toml").is_file())
        {
            let rel = crate::builder::paths::entry_dep_rel(entry_dir, &path)
                .map_err(|e| eyre::eyre!("{e}"))?;
            out.push(format!("nros-rmw-cyclonedds = {{ path = \"{rel}\" }}"));
        }

        let mut msg_crates: Vec<String> = rows
            .iter()
            .filter_map(|t| t.get("rust_path")?.as_str())
            .filter_map(|p| p.split("::").next().map(str::to_string))
            .collect();
        msg_crates.sort();
        msg_crates.dedup();
        for m in msg_crates {
            let path = bringup_dir
                .parent()
                .and_then(|p| p.parent())
                .map(|ws| ws.join("generated").join(&m));
            let Some(path) = path.filter(|p| p.join("Cargo.toml").is_file()) else {
                continue;
            };
            let rel = crate::builder::paths::entry_dep_rel(entry_dir, &path)
                .map_err(|e| eyre::eyre!("{e}"))?;
            out.push(format!(
                "{m} = {{ path = \"{rel}\", default-features = false }}"
            ));
        }
    }

    Ok(out)
}

/// The deployment of a RUST entry package: its own `system.toml`, else the
/// bringup image that claims it (`leaf_system::for_entry`, phase-445 W5).
/// `None` for a package that is not a Rust entry, or one no image claims.
///
/// This is where the Rust half of "which board is this entry for" is answered
/// since RFC-0098 D5 retired `[package.metadata.nros.entry] deploy` — the same
/// reader `nros::main!` and `nros sync` use, so the three cannot disagree.
fn rust_entry_system(
    dir: &std::path::Path,
    bringup_dirs: &[PathBuf],
) -> Option<nros_orchestration_ir::leaf_system::LeafSystem> {
    let pkg = crate::cmd::ws::cargo_package_name_of(&dir.join("Cargo.toml"))?;
    // Issue 1289 — an entry is the package an image CLAIMS, never one a
    // manifest table marks. Conservative like before: an unreadable or
    // ambiguous claim answers `None` here (the build reports it elsewhere).
    nros_orchestration_ir::leaf_system::claiming_image_any(
        dir,
        &pkg,
        bringup_dirs.iter().map(PathBuf::as_path),
    )
    .ok()
    .flatten()
}

/// Deploy tokens a package's entry declaration names, if it is an entry.
///
/// Two spellings, because the two languages declare it in different files:
/// Rust in the `system.toml` image that claims the entry ([`rust_entry_system`]),
/// C/C++ in the `nano_ros_add_executable(… DEPLOY <token>…)` call. Both are read;
/// a package that is not an entry yields an empty list.
fn entry_deploy_tokens(dir: &std::path::Path, bringup_dirs: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(board) = rust_entry_system(dir, bringup_dirs).and_then(|l| l.board) {
        out.push(board);
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("CMakeLists.txt")) {
        for line in text.lines() {
            // Comments explain the keyword constantly, so only a line whose
            // FIRST token is DEPLOY is a declaration.
            let t = line.trim();
            if t.starts_with('#') {
                continue;
            }
            if let Some(rest) = t.strip_prefix("DEPLOY") {
                out.extend(
                    rest.trim_end_matches(')')
                        .split_whitespace()
                        .filter(|w| !w.starts_with("${"))
                        .map(|w| w.trim_matches('"').to_string()),
                );
            }
        }
    }
    out
}

/// The package dirs the generated cmake root leaves out: the framework's
/// entries, every entry for another board, and (issue 2754) every package
/// outside `closure`, the bringup's ([`bringup_closure_dirs`]). ONE spelling,
/// for the root's SUBDIRS and for the packages stage 3.5 composes the image's
/// seed over (`cmake_root::root_subdir_names`, phase-530 W5).
fn cmake_root_excluded(
    found: &crate::builder::discover::Discovered,
    framework_entries: &std::collections::BTreeSet<PathBuf>,
    board: &str,
    platform: &str,
    bringup_dirs: &[PathBuf],
    closure: Option<&std::collections::BTreeSet<PathBuf>>,
) -> std::collections::BTreeSet<PathBuf> {
    let mut e = framework_entries.clone();
    e.extend(entries_for_other_boards(
        found,
        board,
        platform,
        bringup_dirs,
    ));
    if let Some(kept) = closure {
        e.extend(
            found
                .packages
                .iter()
                .filter(|p| !kept.contains(&p.dir))
                .map(|p| p.dir.clone()),
        );
    }
    e
}

/// Issue 2754 -- the workspace packages a cmake root for one bringup's images
/// adds: the bringup package itself, the packages each image of the
/// configure reaches (its launch plan's nodes, its owned entry
/// `[image.<id>] entry`), the bringup's `[[component]]` rows, and every
/// workspace package those `<depend>` on, transitively ([`package_closure`],
/// the closure the west road already builds). It is colcon's
/// `--packages-up-to`, applied by default.
///
/// Another bringup's node packages and owned entries are outside it, so they
/// are never configured: a package that fails to compile outside its own
/// bringup (a header only its own images provide) cannot fail this one.
///
/// An owned-entry image with no `launch` of its own contributes its launch
/// closure only when the bringup's default launch resolves. When one that
/// names a launch, or any generated-entry image, does not resolve, the reason
/// is returned and the caller leaves the root unscoped.
fn bringup_closure_dirs(
    root: &Path,
    base_paths: &[PathBuf],
    found: &crate::builder::discover::Discovered,
    bringup_dir: &Path,
    members: &[CoordinateMember],
    stale: StaleModel,
) -> Result<std::collections::BTreeSet<PathBuf>, String> {
    let mut kept: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    kept.insert(bringup_dir.to_path_buf());
    let name_of = |dir: &Path| {
        found
            .packages
            .iter()
            .find(|p| p.dir == dir)
            .map(|p| p.name.clone())
    };
    let mut seeds: Vec<String> = name_of(bringup_dir).into_iter().collect();
    for (_, bd, id, img) in members {
        let owned = owned_entry_dir(root, base_paths, id, img).map_err(|e| e.to_string())?;
        if let Some(dir) = &owned {
            kept.insert(dir.clone());
            seeds.extend(name_of(dir));
        }
        match image_launch_node_dirs(root, base_paths, bd, img, stale) {
            Ok(dirs) => kept.extend(dirs),
            Err(e) if owned.is_none() || img.launch.is_some() => {
                return Err(format!("image `{id}`'s launch does not resolve yet: {e}"));
            }
            Err(_) => {}
        }
    }
    // The Rust node packages the root registers by derivation.
    for n in crate::builder::cmake_root::root_cargo_nodes(found, &Default::default(), bringup_dir)
        .unwrap_or_default()
    {
        kept.insert(n.dir);
        seeds.push(n.package);
    }
    for (_, dir) in package_closure(root, base_paths, seeds.iter().map(String::as_str))? {
        kept.insert(dir);
    }
    // `package_closure` keys by name and re-discovers; keep its answer in the
    // spelling `found` uses, so the exclusion compares like with like.
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let kept_canon: std::collections::BTreeSet<PathBuf> = kept.iter().map(|p| canon(p)).collect();
    Ok(found
        .packages
        .iter()
        .filter(|p| kept_canon.contains(&canon(&p.dir)))
        .map(|p| p.dir.clone())
        .chain(std::iter::once(bringup_dir.to_path_buf()))
        .collect())
}

/// Entry packages that belong to a DIFFERENT board than the one being built.
///
/// RFC-0065's Problem statement names this as one of the four jobs a
/// hand-written root does by hand: *"which entries belong to the active
/// platform, by hand"*. phase-383 W8.b caught the emitter skipping it —
/// `autoware-safety-island` has three FreeRTOS entries (an536, posix, s32z2)
/// and a `freertos-posix` build listed all three.
///
/// An entry naming NO deploy token is kept: it has expressed no opinion, and
/// silently dropping a package is the failure this whole phase exists to
/// remove.
fn entries_for_other_boards(
    found: &crate::builder::discover::Discovered,
    board: &str,
    platform: &str,
    bringup_dirs: &[PathBuf],
) -> std::collections::BTreeSet<PathBuf> {
    let mut out = std::collections::BTreeSet::new();
    for pkg in &found.packages {
        let tokens = entry_deploy_tokens(&pkg.dir, bringup_dirs);
        if tokens.is_empty() {
            continue;
        }
        if !deploy_names_target(&tokens, board, platform) {
            out.insert(pkg.dir.clone());
        }
    }
    out
}

/// Whether a package's `DEPLOY` tokens name the board being built. The
/// spellings `nano_ros_entry` and the RTOS typed carriers accept: the board,
/// the platform, and the platform's FAMILY (`threadx` for `threadx-riscv64`,
/// the token `nros_components_register_node(... DEPLOY threadx)` writes, which
/// the carrier arm dispatches on through `nros_platform_family`). Without the
/// family a ThreadX typed-carrier package was left out of its own image's
/// root as "another board's entry" (issue 1795's road, RFC-0071 D19).
fn deploy_names_target(tokens: &[String], board: &str, platform: &str) -> bool {
    let family = crate::orchestration::board_descriptor::PlatformKind::from_kebab(platform)
        .and_then(|k| k.cmake_deploy());
    tokens
        .iter()
        .any(|t| t.is_empty() || t == board || t == platform || family.is_some_and(|f| t == f))
}

/// Issue 2861 -- the Zephyr modules of an OWNED west entry: the workspace
/// packages its `package.xml` reaches through `<depend>` ([`package_closure`],
/// the generated app's closure, issue 2594) that carry `zephyr/module.yml`
/// ([`crate::builder::west_app::zephyr_module_dirs`], the ONE module-set
/// computation). The entry itself is the application, never a module of it.
fn owned_entry_zephyr_modules(
    root: &Path,
    base_paths: &[PathBuf],
    app: &Path,
) -> Result<Vec<PathBuf>, String> {
    let closure = owned_entry_closure(root, base_paths, app)?;
    crate::builder::west_app::zephyr_module_dirs(&closure)
}

/// The workspace packages an OWNED entry `<depend>`s on, transitively
/// ([`package_closure`] over the entry's own package), the entry itself left
/// out. Empty when `app` is no workspace package.
fn owned_entry_closure(
    root: &Path,
    base_paths: &[PathBuf],
    app: &Path,
) -> Result<Vec<(String, PathBuf)>, String> {
    let found = crate::builder::discover::discover_with(root, base_paths, &[])?;
    let app_phys = std::fs::canonicalize(app).unwrap_or_else(|_| app.to_path_buf());
    let Some(entry) = found
        .packages
        .iter()
        .find(|p| std::fs::canonicalize(&p.dir).unwrap_or_else(|_| p.dir.clone()) == app_phys)
    else {
        return Ok(Vec::new());
    };
    Ok(package_closure(root, base_paths, [entry.name.as_str()])?
        .into_iter()
        .filter(|(n, _)| n != &entry.name)
        .collect())
}

/// Issue 2862 -- [`owned_entry_closure`]'s directories, for the message-bound
/// seed of an owned entry with no model.
pub(crate) fn owned_entry_closure_dirs(
    root: &Path,
    base_paths: &[PathBuf],
    app: &Path,
) -> Result<Vec<PathBuf>, String> {
    Ok(owned_entry_closure(root, base_paths, app)?
        .into_iter()
        .map(|(_, d)| d)
        .collect())
}

/// The workspace packages an image is built from: the packages its launch plan
/// names, once each, plus every workspace package they `<depend>` on,
/// transitively. This is the closure a C/C++ west application
/// `add_subdirectory()`s (`builder::west_app::resolve_cmake`), and therefore the
/// packages whose components its configure registers.
///
/// Issue 2594 (phase-478 I10): this was the launch-named packages alone, so a
/// support library a node depends on never had its CMake run in a generated
/// app, and a support package that is a Zephyr module never joined
/// `ZEPHYR_EXTRA_MODULES` (I11). A dependency joins when it is a CMake package
/// (`routing::cmake_node`, the native cmake root's own predicate, which leaves
/// interface packages out) or a Zephyr module (`zephyr/module.yml`). Message
/// and other external names are not workspace packages and are skipped.
///
/// Order: BUILD order — every package after the workspace packages it reaches
/// through `<depend>`, ties broken by name (`provider_scan::topological_order`,
/// the order `nros dev ws order` gives the cmake road). The west application
/// adds its subdirs in this order, so a package whose standalone fallback
/// `add_subdirectory()`s a dependency finds it already added (issue 2756). A
/// cycle is refused by `discover`, naming its packages, before any order is
/// taken.
fn launch_closure(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    plan: &crate::codegen::entry::Plan,
) -> Result<Vec<(String, std::path::PathBuf)>, String> {
    package_closure(root, base_paths, plan.nodes.iter().map(|n| n.pkg.as_str()))
}

/// [`launch_closure`] over the launch-named package names `launched`.
///
/// Also what the metadata probe generates bound tables over (#7086): the seed
/// reads them for this closure, so the two walk one graph.
pub(crate) fn package_closure<'a>(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    launched: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<(String, std::path::PathBuf)>, String> {
    let found = crate::builder::discover::discover_with(root, base_paths, &[])?;
    // A launch-named package `discover` did not list (a cargo-only node, no
    // `package.xml`) is looked for by directory under the package roots.
    let package_roots = crate::cmd::ws::package_root_dirs(root, base_paths, &root.join("src")) // source-root: resolver-home
        .map_err(|e| format!("{e:#}"))?;
    let by_name: std::collections::BTreeMap<
        &str,
        &cargo_nano_ros::provider_scan::WorkspacePackage,
    > = found
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut nodes = Vec::new();
    for pkg in launched {
        if !seen.insert(pkg.to_string()) {
            continue;
        }
        let dir = by_name
            .get(pkg)
            .map(|p| p.dir.clone())
            .filter(|d| d.is_dir())
            .or_else(|| {
                package_roots
                    .iter()
                    .map(|r| r.join(pkg))
                    .find(|d| d.is_dir())
            });
        if let Some(dir) = dir {
            nodes.push((pkg.to_string(), dir));
        }
    }
    // Every workspace package the launch-named ones reach through `<depend>`.
    let mut reached: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    let mut stack: Vec<&str> = nodes.iter().map(|(n, _)| n.as_str()).collect();
    while let Some(name) = stack.pop() {
        let Some(pkg) = by_name.get(name) else {
            continue;
        };
        for dep in &pkg.depends {
            if let Some((k, _)) = by_name.get_key_value(dep.as_str())
                && reached.insert(k)
            {
                stack.push(k);
            }
        }
    }
    for pkg in &found.packages {
        if !reached.contains(pkg.name.as_str()) || seen.contains(&pkg.name) {
            continue;
        }
        if crate::routing::cmake_node(pkg) || pkg.dir.join("zephyr").join("module.yml").is_file() {
            seen.insert(pkg.name.clone());
            nodes.push((pkg.name.clone(), pkg.dir.clone()));
        }
    }
    // Build order: `discover` already returns the WHOLE workspace in
    // topological order (ties by name) and refuses a `<depend>` cycle, so the
    // closure takes each package's rank there. A restriction of a topological
    // order is still one, and interface packages that are not emitted keep
    // ordering their two ends. A launched name with no package.xml (the
    // `src/<pkg>` fallback) has no edges and keeps its place at the end.
    let rank: std::collections::HashMap<&str, usize> = found
        .packages
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.as_str(), i))
        .collect();
    nodes.sort_by_key(|(n, _)| rank.get(n.as_str()).copied().unwrap_or(usize::MAX));
    Ok(nodes)
}

/// The directory of the bound tables the metadata probe generated, for an
/// entry of language `lang` (`c` or `cpp`).
///
/// The probe generates per COMPONENT language, and a table prices a TYPE, so
/// either language's table is the same bound. The entry's language and the
/// probe's can differ: an image of C and Rust components gets the C++ entry
/// (issue 2644) while its only probe is the C component's. So take `lang`'s
/// tables when the probe wrote them, else the other language's.
fn probe_bound_tables(root: &Path, lang: nros_lang::Language) -> Vec<PathBuf> {
    use nros_lang::Language;
    let codegen = metadata_probe_build_dir(root).join("nros-codegen");
    let dir = |l: Language| codegen.join(format!("nano_ros_{}", l.as_str()));
    let other = match lang {
        Language::C => Language::Cpp,
        Language::Cpp | Language::Rust => Language::C,
    };
    // Issue 2924 -- BOTH roots, the preferred language's first, searched per
    // package (`write_west_seed_over`). Picking one root for the whole
    // closure lost every package the probe emitted under the other: a C
    // node's `std_msgs` / `builtin_interfaces` under `nano_ros_c` beside the
    // workspace's own interfaces under `nano_ros_cpp`.
    vec![dir(lang), dir(other)]
}

/// The build dir of `nros sync`'s metadata probe for this workspace, which
/// holds every workspace component's `nros-metadata.json` row and the codegen
/// output (`nros-codegen/`) the message-bound seed reads.
pub(crate) fn metadata_probe_build_dir(root: &std::path::Path) -> std::path::PathBuf {
    crate::orchestration::metadata_probe_cmake::probe_dir_for_workspace(
        &root.join("build").join("nros-metadata"),
    )
    .join("build")
}

/// phase-439 W7 (issue 1228) -- the population a C/C++ west image's configure
/// will register, from the metadata probe's rows of the packages its launch
/// plan names. `Err` says why there is none, and the resolve then composes from
/// the model alone and records no inputs, so the configure recomposes.
fn registered_population(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    bringup_dir: &std::path::Path,
    model_path: &std::path::Path,
    board: Option<String>,
    scope: RegisteredScope,
) -> Result<crate::entity_inventory::EntityInventory, String> {
    let probe = metadata_probe_build_dir(root).join("nros-metadata.json");
    let packages: std::collections::BTreeSet<String> = match scope {
        RegisteredScope::RootPackages(names) => names,
        RegisteredScope::LaunchClosure => {
            // The launch closure only: which packages, never a switch. It
            // bakes no image, so it leaves a release derived later to the road
            // that does (GitHub #6812).
            let plan = crate::codegen::entry::plan_from_model_for(
                model_path,
                board,
                None,
                nros_orchestration_ir::callback_record::FixedPointFollows::Yes,
            )
            .map_err(|e| format!("cannot plan the launch: {e}"))?;
            let packages: std::collections::BTreeSet<String> =
                launch_closure(root, base_paths, &plan)?
                    .into_iter()
                    .map(|(p, _)| p)
                    .collect();
            if packages.is_empty() {
                return Err("the launch plan names no workspace package".into());
            }
            packages
        }
    };
    if !probe.is_file() {
        return Err(format!(
            "no metadata probe at {} (run `nros configure`)",
            probe.display()
        ));
    }
    crate::cmd::entity_inventory::registered_from_probe(
        &probe,
        &packages,
        Some((root, Some(bringup_dir))),
    )
    .map_err(|e| format!("{e:#}"))
}

/// Stage 3.5 for ONE image — RFC-0094 D1, phase-439 W2.
///
/// Reads the declarations, runs [`EntityInventory::derive`] once through
/// [`crate::resolve::write`], and returns the directory the artifacts landed in
/// so stage 4 can hand it to a configure. `None` means the phase wrote nothing
/// AT ALL, which happens only when the filesystem refused — a declaration this
/// phase cannot READ still produces a `resolved.toml` saying so.
///
/// # Why this never bails
///
/// A `nros build` that worked yesterday must not stop working because a new
/// phase could not answer for an image. Every failure mode here is a WARNING
/// plus a refusal recorded in the artifact; the downstream lanes then behave
/// exactly as they did before this phase existed, because the CMake projection
/// — the only thing a build READS — is written only for a derived answer.
///
/// # What it does NOT read
///
/// `${CMAKE_BINARY_DIR}/nros-metadata.json`, which today's
/// `nros ws entity-inventory` call takes as its component set. That file is
/// written DURING a configure by `nano_ros_node_register()`, so reading it here
/// would recreate the producer-after-reader lag this phase exists to remove.
/// The declaration this phase reads instead is the contract sidecar beside the
/// launch file (`<bringup>/launch/<stem>.contract.yaml`), folded into the
/// resolved SystemModel — which is where phase-412 already put the statement of
/// what an image creates when it retired the `ENTITIES` argument.
/// `[knobs.memory] heap_bytes` for the board this image names.
///
/// The RFC-0049 board rung, read off the descriptor's own file. The leaf road
/// reaches the same number through `NROS_BOARD_TOML`, which `board_facts`
/// resolved for it; a workspace image has no such table, but it has the
/// descriptor, and the descriptor knows where it was parsed from.
///
/// `None` for an in-memory descriptor, a board that states no memory rung, or a
/// file that no longer parses — and `None` is an ANSWER here: `[target]` then
/// refuses `heap_budget_bytes`, which is Cyclone's "a board that states no heap
/// gets no judgement" (RFC-0100 D11).
///
/// An in-tree descriptor's `source` is RELATIVE TO THE NANO-ROS ROOT (it goes
/// into committed artifacts), so it is joined onto that root, the way
/// `board_facts` resolves `NROS_BOARD_TOML`. It used to be opened as given,
/// i.e. relative to the CWD: correct only when `nros build` ran from the
/// checkout root, and silently `None` -- the heap unstated, D11 inert -- from
/// the workspace directory a user actually builds in (found by issue 1653's
/// west measurement). An absolute `source` (an extra root or a workspace
/// board) is unaffected by the join.
fn board_heap_budget(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<usize> {
    let path = board_descriptor_file(descriptor, nano_ros_root)?;
    nros_board_build::platform_config::BoardKnobsFile::load_for_board(&path, Some(board))
        .ok()?
        .knobs
        .memory
        .heap_bytes
}

/// Phase 518 (issue 2072) -- the build type for a cmake configure of a BOARD
/// image, which `nros build` used to leave unset.
///
/// An empty `CMAKE_BUILD_TYPE` compiles C and C++ with no optimisation, and
/// the profile table maps it to cargo's `dev` profile for the Rust half. On a
/// host that is a debugging default; on an MCU it is a different program.
/// Measured on mps2-an385 FreeRTOS: a ported Autoware node's
/// `diagnostic_updater::Updater::publish_now` reserved 2.2 MB of stack for one
/// call. The fixture road always passed `Release`, so no test ran what
/// `nros build` produced.
///
/// `Release` for every platform but `posix`, whose images are host processes.
/// Pushed before the caller's `native_args`, so `-DCMAKE_BUILD_TYPE=Debug`
/// still wins: cmake takes the last definition on the line.
fn board_build_type_arg(platform: &str) -> Option<String> {
    (platform != "posix").then(|| "-DCMAKE_BUILD_TYPE=Release".to_string())
}

/// Issue 2623 -- the cargo twin of [`board_build_type_arg`]: the profile a
/// cargo image builds when it states none.
///
/// Cargo's own default is `dev`, so until this a Rust board image built
/// unoptimised while the same image in C or C++ built `Release`: 914,880 B of
/// flash against 515,536 B at `release` (mps2-an385 FreeRTOS talker), and
/// the MCU stack and timing of a different program, issue 2072's reason. So
/// `release` on every platform but `posix`, whose images are host processes
/// and keep cargo's default.
fn board_cargo_profile(platform: &str) -> Option<&'static str> {
    (platform != "posix").then_some("release")
}

/// The `--profile` `nros build` passes cargo: the image's stated profile, else
/// the board default ([`board_cargo_profile`]). `None` when the caller names a
/// profile after `--` (`--profile dev`, `--release`): that one wins, as
/// `-DCMAKE_BUILD_TYPE` does on the cmake road, and cargo refuses `--profile`
/// twice, so nothing is added beside it.
fn cargo_profile_arg<'a>(
    stated: Option<&'a str>,
    platform: &str,
    native_args: &[String],
) -> Option<&'a str> {
    let names_one = native_args.iter().take_while(|a| *a != "--").any(|a| {
        matches!(a.as_str(), "--release" | "-r" | "--profile") || a.starts_with("--profile=")
    });
    if names_one {
        return None;
    }
    stated.or_else(|| board_cargo_profile(platform))
}

// GitHub #3899 (issue 2593).
/// The build-type arguments of an image's CMake configure.
///
/// An image that states `profile` gets the build type it names
/// (`nros_cargo_profile::cmake_build_type`, which reads a cargo profile or a
/// CMake build type), and the runtime crates' cargo profile with it, so
/// C/C++ and Rust are built as one profile. This used to be dropped without a
/// word, so every non-host CMake image built Release whatever it stated. A
/// profile with no C/C++ meaning (a user's own cargo profile) is refused,
/// naming the CMake spelling. An image that states none keeps the board
/// default ([`board_build_type_arg`]). Pushed before the caller's
/// `native_args`, so a `-DCMAKE_BUILD_TYPE` after `--` still wins.
fn image_build_type_args(
    platform: &str,
    image_id: &str,
    profile: Option<&str>,
) -> eyre::Result<Vec<String>> {
    let Some(profile) = profile.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(board_build_type_arg(platform).into_iter().collect());
    };
    let Some(build_type) = nros_cargo_profile::cmake_build_type(profile) else {
        eyre::bail!(
            "image `{image_id}` states profile `{profile}`, which a CMake build cannot apply: \
             it is neither a CMake build type (Debug, Release, RelWithDebInfo, MinSizeRel) nor \
             a cargo profile one of them maps to (dev, release, nros-relwithdebinfo, \
             nros-minsizerel). State one of those, or drop `profile` from this image and \
             pass the build type yourself: `nros build {image_id} -- -DCMAKE_BUILD_TYPE=<type>`."
        );
    };
    let cargo = nros_cargo_profile::resolve(Some(build_type))
        .map_err(|e| eyre::eyre!("image `{image_id}`: {e}"))?;
    Ok(vec![
        format!("-DCMAKE_BUILD_TYPE={build_type}"),
        format!("-DNROS_CARGO_PROFILE={cargo}"),
    ])
}

/// Issue 1653 — the BOARD heap as a configure argument, for the two drivers
/// whose configure line `nros build` writes (cmake, and west's cmake zone).
///
/// `-DNROS_BOARD_HEAP_BUDGET_BYTES=<n>` when the board states `[knobs.memory]
/// heap_bytes`; the configure never reads the board file itself (RFC-0064 R5 D4).
/// ONE spelling for both arms: the west arm had none, which is the half issue
/// 1653 left open.
///
/// **ALWAYS emitted, empty when the board states nothing.** A `-D` is a CACHE
/// entry, so omitting the argument once a board stops stating a heap leaves the
/// previous value in `CMakeCache.txt`, and the descriptor goes on stating a heap
/// nobody states any more -- measured on both roads (`freertos_posix` kept
/// 111000, `zephyr_cyclonedds` 2097152, each after the board line was deleted).
/// The empty value is the configure's own spelling of "nobody said"
/// (`_nros_sizing_heap_args` treats it as unset), so the field goes back to
/// refused on the next configure.
/// RFC-0135 D2 (phase-577 W8) — the board package's own CMake module, as a
/// configure argument: `<package>/cmake/nano-ros-board-<board>.cmake`, beside
/// the board definition, when the package ships one. That is how a board
/// package outside nano-ros supplies its port, linker script and startup
/// (`cmake/NanoRosBoardModule.cmake`); an in-tree board's module lives in
/// nano-ros's own `cmake/board/` and passes nothing.
///
/// ALWAYS emitted, empty when there is none, for [`board_heap_configure_arg`]'s
/// reason: a `-D` is a cache entry, and an omitted one would keep a module the
/// image no longer selects.
fn board_module_configure_arg(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> String {
    format!(
        "-DNROS_BOARD_MODULE={}",
        board_package_module(descriptor, board, nano_ros_root)
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    )
}

/// The board package's `cmake/nano-ros-board-<module>.cmake`, if it ships one.
///
/// `<module>` is the definition's `cmake_module`, which is also the
/// `NROS_BOARD` the platform module asks for (`leaf_system`), and only
/// otherwise the board key. Two definitions in one package may share one
/// module: `fixture-r5f-tiarmclang` is `fixture-r5f-freertos` built with TI
/// Arm Clang, and keying on the board looked for a file that does not exist
/// (phase-575 W3).
pub(crate) fn board_package_module(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let source = std::path::Path::new(descriptor.source.as_deref()?);
    let source = if source.is_absolute() {
        source.to_path_buf()
    } else {
        nano_ros_root?.join(source)
    };
    let name = descriptor.cmake_module.as_deref().unwrap_or(board);
    let module = source
        .parent()?
        .join("cmake")
        .join(format!("nano-ros-board-{name}.cmake"));
    module.is_file().then_some(module)
}

fn board_heap_configure_arg(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> String {
    let value = board_heap_budget(descriptor, board, nano_ros_root)
        .map(|h| h.to_string())
        .unwrap_or_default();
    format!("-DNROS_BOARD_HEAP_BUDGET_BYTES={value}")
}

// Issue 2629.
/// The cmake cache variable that carries an FVP image's model parameters, spelled
/// once so the table of `-D` names `nros build` owns can name it rather than
/// find a literal.
pub(crate) const ARMFVP_EXTRA_FLAGS: &str = "ARMFVP_EXTRA_FLAGS";

/// Issue 2629 — an FVP image's model parameters as the configure argument
/// Zephyr's `armfvp.cmake` reads: `-DARMFVP_EXTRA_FLAGS=-C;<p>;…`, a CMake
/// list it APPENDS to the `run_armfvp` command it writes into `build.ninja`.
/// `west build -t run` and `nros run` (whose fvp runner runs that same
/// target) therefore boot one model with one set of flags, and no
/// environment is read at run time. `None` when the board's emulator is not
/// an FVP.
///
/// ALWAYS emitted on an FVP board, empty when nothing is stated, for the
/// reason [`board_heap_configure_arg`] gives: a `-D` is a cache entry, so
/// omitting it would keep a parameter an earlier configure cached.
fn fvp_extra_flags_configure_arg(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    image: &crate::orchestration::image::ImageBlock,
    image_id: &str,
) -> Result<Option<String>> {
    let run = descriptor.run.clone().unwrap_or_default();
    let flags = run
        .fvp_extra_flags(&image.run, image_id)
        .map_err(|e| eyre::eyre!("{e}"))?;
    Ok(flags.map(|f| format!("-D{ARMFVP_EXTRA_FLAGS}={}", f.join(";"))))
}

/// phase-462 W6c (RFC-0074) — the board's `[board.rx]` per-frame receive cost
/// as configure arguments, for the two drivers whose configure line `nros
/// build` writes. `cmake/NanoRosBoardRxCost.cmake` hands them to both CLI
/// producers that derive the zenoh read-task budget.
///
/// ALWAYS both, empty when the board states nothing, for
/// [`board_heap_configure_arg`]'s reason: a `-D` is a cache entry, and an
/// omitted one keeps the value a board no longer states.
/// Issue 2157 -- the board's Zephyr snippets, for the module hook to add to
/// `SNIPPET`.
///
/// A cache variable of our own, never `-DSNIPPET`: a user's `-S` reaches cmake
/// as `-DSNIPPET` in west's FIRST zone, and a second one after `--` would
/// replace it. The hook merges this with whatever the caller selected, and it
/// is what reaches a HAND-WRITTEN entry: the hook renders a `system.toml` only
/// for a leaf or a generated application, so without this a workspace entry
/// of the user's own (`nros new entry`) got no board snippet at all.
/// Issue 3051 -- the board's `[board.zephyr] modules`, each resolved in the
/// west workspace `zephyr_base` belongs to (its parent is the workspace
/// topdir). Empty with no Zephyr found: the build refuses that on its own
/// terms (`ZephyrAbsent`), and a dry run builds nothing. A stated module the
/// workspace does not hold is an error naming the directory and the remedy,
/// because building without it fails much later, deep in a header the HAL
/// would have provided.
fn board_zephyr_modules(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    zephyr_base: Option<&std::path::Path>,
) -> Result<Vec<PathBuf>, String> {
    use crate::orchestration::board_descriptor::BoardZephyrModule;
    let Some(z) = descriptor.zephyr.as_ref() else {
        return Ok(Vec::new());
    };
    let Some(topdir) = zephyr_base.and_then(std::path::Path::parent) else {
        return Ok(Vec::new());
    };
    z.modules
        .iter()
        .map(|m| match m {
            BoardZephyrModule::Workspace(rel) => {
                let dir = topdir.join(rel);
                if dir.join("zephyr/module.yml").is_file() {
                    Ok(dir)
                } else {
                    Err(format!(
                        "board `{board}` needs the Zephyr module `{rel}` (`[board.zephyr] \
                         modules`), and the west workspace at {} has no `{rel}/zephyr/module.yml`. \
                         Add its project to the workspace's west manifest and run `west update`, \
                         build against a workspace that has it (`--zephyr-workspace`), or name \
                         a copy outside the workspace with `{{ path = \"...\" }}`.",
                        topdir.display()
                    ))
                }
            }
            // Issue 3089 -- a module named by path, already absolute (the
            // descriptor anchored it to its own directory when it loaded).
            BoardZephyrModule::Path(p) => {
                let dir = PathBuf::from(&p.path);
                if dir.join("zephyr/module.yml").is_file() {
                    Ok(dir)
                } else {
                    Err(format!(
                        "board `{board}` names the Zephyr module {} (`[board.zephyr] modules`, \
                         `{{ path = ... }}`), and it has no `zephyr/module.yml`. A path is \
                         relative to the board's `nros-board.toml`.",
                        dir.display()
                    ))
                }
            }
        })
        .collect()
}

/// Issue 3090 (user ruling 2026-12-02, D3) -- a module directory that is a
/// zephyr-lang-rust (named `zephyr-lang-rust`, or at `modules/lang/rust`)
/// moves to the end, keeping every other module's order. A project carrying a
/// patched copy names it as a `{ path }` module, and the last one is the copy
/// Zephyr resolves over the west workspace's own.
fn lang_rust_last(modules: &mut Vec<PathBuf>) {
    let is_lang_rust = |p: &PathBuf| {
        p.file_name().is_some_and(|n| n == "zephyr-lang-rust") || p.ends_with("modules/lang/rust")
    };
    let (mut rest, lang): (Vec<_>, Vec<_>) = modules.drain(..).partition(|p| !is_lang_rust(p));
    rest.extend(lang);
    *modules = rest;
}

fn board_snippets_configure_arg(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> Option<String> {
    let z = descriptor.zephyr.as_ref()?;
    (!z.snippets.is_empty()).then(|| format!("-DNROS_BOARD_SNIPPETS={}", z.snippets.join(";")))
}

fn board_rx_configure_args(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> [String; 2] {
    let rx = descriptor.rx;
    [
        format!(
            "-DNROS_BOARD_RX_FRAME_COST_US={}",
            rx.map(|r| r.frame_cost_us.to_string()).unwrap_or_default()
        ),
        format!(
            "-DNROS_BOARD_RX_FLOOR_US={}",
            rx.and_then(|r| r.floor_us)
                .map(|f| f.to_string())
                .unwrap_or_default()
        ),
    ]
}

/// RFC-0103 D10 (phase-497 W2) — a board's `[board.net]`, from the
/// descriptor the catalog recorded for it. A board with no descriptor file
/// has no interfaces, so an image naming one is refused, never dropped.
/// RFC-0135 D8 (phase-577 W6) -- the comparisons whose facts D8 added to the
/// data, on every road: the image's link against the board's `[board.net]
/// links` (RFC-0109 D3), its RMW's `[rmw.needs]` against the board's
/// `[board.capabilities]`, and the vendor SDK root the board package names.
/// A board network file that does not read, and an RMW the index cannot
/// resolve, are left to the checks whose job it is to refuse them.
#[allow(clippy::too_many_arguments)]
fn compat_board_rows(
    compat: &mut crate::compat::Incompatible,
    image_id: &str,
    board: &str,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    rmw: Option<&str>,
    link: Option<&str>,
    root: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) {
    if let Ok(net) = descriptor_board_net(descriptor, board, nano_ros_root)
        && let Ok(links) = net.links()
    {
        compat.extend(crate::compat::link(image_id, link, board, links));
    }
    let rmw = rmw.unwrap_or("zenoh");
    if let Ok(rmws) = crate::orchestration::rmw_index::for_workspace(root)
        && let Ok(resolved) = rmws.resolve(rmw)
    {
        compat.extend(crate::compat::rmw_needs(
            rmw,
            resolved.needs(),
            board,
            descriptor.capabilities(),
        ));
    }
    let sdk_var = descriptor.sdk.as_ref().and_then(|s| s.root_env.as_deref());
    let sdk_value = sdk_var.and_then(|v| std::env::var(v).ok());
    compat.extend(crate::compat::sdk_root(
        board,
        sdk_var,
        sdk_value.as_deref(),
    ));
}

/// RFC-0135 D8, ruled 2026-11-26 -- the RAM the image's sizing descriptor
/// states in bytes, as a LOWER bound, against the board's `[board.memory]
/// ram`. Only a descriptor an earlier configure or sync wrote is read: before
/// the first one there is nothing stated, and the size report after the link
/// is the verdict. A descriptor that does not read is left to its consumers.
fn compat_memory(
    compat: &mut crate::compat::Incompatible,
    board: &str,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    sizing: Option<&std::path::Path>,
) {
    let Some(ram) = descriptor.memory.and_then(|m| m.ram) else {
        return;
    };
    if let Some(path) = sizing.filter(|p| p.is_file())
        && let Ok(desc) = nros_sizing_descriptor::read(path)
    {
        let floor = nros_sizing_descriptor::stated_ram_floor(&desc);
        compat.extend(crate::compat::memory(board, &floor, Some(ram)));
    }
}

pub(crate) fn descriptor_board_net(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> Result<nros_board_build::platform_config::BoardNet> {
    match board_descriptor_file(descriptor, nano_ros_root) {
        Some(path) => {
            crate::orchestration::image_net::board_net(&path, board).map_err(|e| eyre::eyre!("{e}"))
        }
        None => Ok(Default::default()),
    }
}

/// RFC-0132 D4-D6 (phase-560 W9.d) -- a board's [`BoardFacts`], from the
/// descriptor the catalog recorded for it: its `[board.net]`
/// ([`descriptor_board_net`]) and whether it runs as a host process.
pub(crate) fn descriptor_board_facts(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> Result<crate::orchestration::image_net::BoardFacts> {
    use crate::orchestration::image_net::BoardFacts;
    Ok(BoardFacts {
        net: descriptor_board_net(descriptor, board, nano_ros_root)?,
        name: board.to_string(),
        host_process: BoardFacts::host_process_of(
            descriptor.run.as_ref().is_some_and(|r| r.host),
            descriptor.flash.is_some(),
        ),
    })
}

/// A single-package leaf's resolved network (`None`: it states none).
pub(crate) fn leaf_image_net(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
    decl: &nros_orchestration_ir::leaf_system::LeafSystem,
) -> Result<Option<crate::orchestration::image_net::ImageNet>> {
    if !crate::orchestration::image_net::leaf_states_network(decl) {
        return Ok(None);
    }
    let facts = descriptor_board_facts(descriptor, board, nano_ros_root)?;
    // RFC-0132 D4-D6, then RFC-0109 D9 check 6 -- each layer-1 file goes to
    // the network's owner.
    crate::orchestration::image_net::resolve_leaf(decl, &facts)
        .map_err(|e| eyre::eyre!("on board `{board}`: {e}"))
}

/// phase-560 W9.d -- a workspace image's locator and RMW-file endpoints
/// against its RMW's port row for `platform`
/// (`crate::orchestration::link_arms`).
fn check_image_link_arms(
    image_id: &str,
    board: &str,
    platform: &str,
    rmw: &str,
    locator: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Result<()> {
    use crate::orchestration::link_arms;
    let mut endpoints: Vec<String> = locator.map(str::to_string).into_iter().collect();
    let text = crate::orchestration::rmw_config::session_text(bringup_dir, image_id)
        .map_err(|e| eyre::eyre!("{e}"))?;
    endpoints
        .extend(link_arms::session_endpoints(text.as_deref()).map_err(|e| eyre::eyre!("{e}"))?);
    link_arms::check_image(
        &link_arms::ImageLink {
            image: image_id,
            board,
            platform,
            rmw,
            endpoints: &endpoints,
        },
        bringup_dir,
        nano_ros_root,
    )
    .map_err(|e| eyre::eyre!("{e}"))
}

/// [`check_image_link_arms`] for a single-package leaf: its locator, else
/// its RMW file's endpoints.
fn check_leaf_link_arms(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    decl: &nros_orchestration_ir::leaf_system::LeafSystem,
    nros_root: &std::path::Path,
) -> Result<()> {
    let Some(dir) = decl.origin_path().parent() else {
        return Ok(());
    };
    let image = decl.image.as_deref().unwrap_or("default");
    let platform = descriptor.platform.kebab().to_string();
    let rmw = decl.rmw.as_deref().unwrap_or("zenoh");
    match decl.network.locator.as_deref() {
        Some(l) => {
            let endpoints = vec![l.to_string()];
            crate::orchestration::link_arms::check_image(
                &crate::orchestration::link_arms::ImageLink {
                    image,
                    board,
                    platform: &platform,
                    rmw,
                    endpoints: &endpoints,
                },
                dir,
                Some(nros_root),
            )
            .map_err(|e| eyre::eyre!("{e}"))
        }
        // The RMW file, only where one can apply (as `leaf_settings` reads it).
        None if crate::cmd::leaf_settings::may_name_rmw_file(dir) => {
            check_image_link_arms(image, board, &platform, rmw, None, dir, Some(nros_root))
        }
        None => Ok(()),
    }
}

/// Issue 2679 -- a Zephyr image's network fragment: its resolved network
/// rendered into Zephyr's `NET_CONFIG_*` against its board's `[board.net]`
/// (one interface, no stated MAC), checked against the image's own
/// `fragments` (none may set a rendered symbol), and written to
/// `<build_dir>/nros/net/<image>.conf`. Answers the path written.
#[allow(clippy::too_many_arguments)]
pub(crate) fn zephyr_net_fragment(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
    image: &str,
    net: &crate::orchestration::image_net::ImageNet,
    fragments: &[std::path::PathBuf],
    net_files: &[String],
    build_dir: &std::path::Path,
) -> Result<std::path::PathBuf> {
    use crate::orchestration::image_net as n;
    let board_net = descriptor_board_net(descriptor, board, nano_ros_root)?;
    let body = n::zephyr_conf(net, &board_net, image)
        .map_err(|e| eyre::eyre!("on board `{board}`: {e}"))?;
    let net_files: Vec<String> = net_files
        .iter()
        .filter(|f| f.ends_with(".toml"))
        .cloned()
        .collect();
    n::check_zephyr_fragments(&body, fragments, &net_files).map_err(|e| eyre::eyre!("{e}"))?;
    n::write_zephyr_conf(build_dir, image, &body).map_err(|e| eyre::eyre!("{e}"))
}

/// A workspace image's resolved network, from its bringup's `system.toml`,
/// with every image of that bringup resolved alongside it so a collision on a
/// shared network is refused naming both.
pub(crate) fn workspace_image_net(
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    bringup_dir: &std::path::Path,
    image_id: &str,
    nano_ros_root: Option<&std::path::Path>,
) -> Result<Option<crate::orchestration::image_net::ImageNet>> {
    let path = bringup_dir.join("system.toml");
    let Ok(raw) = nros_system_include::read_to_string(&path) else {
        return Ok(None);
    };
    let mut sys = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
        .map_err(|e| eyre::eyre!("{}: {e}", path.display()))?;
    // RFC-0109 D4 (phase-514 W2) — the board network files the images name.
    sys.fold_os_config(bringup_dir)
        .map_err(|e| eyre::eyre!("{}: {e}", path.display()))?;
    let mut all = crate::orchestration::image_net::resolve_system(
        &sys,
        |id| {
            let img = match &sys.image_defaults {
                Some(base) => sys.image[id].with_base(base),
                None => sys.image[id].clone(),
            };
            let board = img.board.clone().unwrap_or_default();
            let d = crate::orchestration::image::resolve_image_board(catalog, id, &img)?;
            descriptor_board_facts(d, &board, nano_ros_root).map_err(|e| format!("{e}"))
        },
        // Issue 2679 -- the RMW's `[rmw.host] peer`, over the bringup's
        // workspace index.
        |rmw| crate::orchestration::image_net::host_peer_in(bringup_dir, rmw),
    )
    .map_err(|e| eyre::eyre!("{}: {e}", path.display()))?;
    Ok(all.remove(image_id))
}

pub(crate) fn board_descriptor_file(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let src = std::path::Path::new(descriptor.source.as_deref()?);
    if src.is_absolute() {
        return Some(src.to_path_buf());
    }
    Some(nano_ros_root?.join(src))
}

/// What stage 3.5 resolved for one image.
///
/// The INVENTORY rides beside [`crate::resolve::Resolved`] rather than inside
/// it, and that is not tidiness. `Resolved` is the `resolved.toml` artifact's
/// data model and holds only derived VALUES — *"`Refused` carries prose and NO
/// numbers"* — while phase-454 W14's second descriptor producer needs the ROWS:
/// every endpoint's kind, type, topic and four QoS policies. Folding those into
/// `Resolved` would put a second, wider schema behind a file that publishes a
/// narrower one.
struct ResolvedImage {
    /// `build/<bringup>__<entry>/`, where `resolved.toml` was written.
    dir: std::path::PathBuf,
    resolved: crate::resolve::Resolved,
    /// The composed inventory, when the model described wiring at all.
    ///
    /// `None` is the ordinary state: 109 of 114 resolvable models describe no
    /// wiring, and `EntityInventory::from_model` returns `None` for each. It is
    /// also the signal that NO descriptor is written for this image — "no
    /// contract, no change" (phase-454 W12's control, held on this road too).
    inventory: Option<crate::entity_inventory::EntityInventory>,
    /// The resolved model the inventory was composed from -- issue 1594's
    /// observation join needs its contract and its remaps. `Some` exactly when
    /// `inventory` is, except for an inventory the bringup stated empty
    /// (`[system] entities = []`), which has no model.
    model: Option<nros_orchestration_ir::overlay::LoadedModel>,
    /// The bringup's `[census.waive]` rows, which the observation join
    /// honours for an endpoint this boot never creates (#6615).
    waivers: crate::contract_join::CensusWaivers,
    /// Issue 1706 -- the bringup's parameter-store families, whenever the
    /// model RESOLVED, wiring or not: a model with no wiring writes no full
    /// descriptor, and still says whether the image builds a store.
    store_infra: Option<crate::entity_inventory::InfraServices>,
    /// Issue 2482 -- `store_infra` came from `system.toml` alone, because the
    /// image boots an OWNED entry with no launch and so has no model: its
    /// families are stated, its node count is not (the program creates its
    /// nodes in its own code). The descriptor then refuses `model_nodes`.
    nodes_unknown: bool,
}

/// `resolved.toml`'s `[locations]` — phase-484 W6c (RFC-0103 D7).
///
/// Every `[source.*]` row of the nano-ros root's index that the ONE ladder
/// answers for, with this workspace as the project (its `system.toml`
/// `[sources]` is rung 3). A row the ladder cannot answer is left out rather
/// than recorded as a refusal: the index names every platform's trees, most of
/// which a given image never reads, and `nros locate --all --why` already
/// explains a miss. Empty when there is no nano-ros root or its index will not
/// load — the record is never a reason for a build to stop.
/// Why [`open_model`] gave no model.
enum ModelDoor {
    /// `nros sync` refused it, or its provenance no longer holds.
    Refused(crate::model_gate::Refusal),
    /// No model, and none could be resolved from the inputs.
    Unresolved(String),
}

/// phase-460 W1 follow-up -- the one door `nros build` opens a resolved model
/// through. A model `nros sync` produced is verified like at every other door
/// (`model_gate::open`: the refusal marker on every rung, the resolver pin,
/// the recorded and the launch-tree inputs). Only when no rung
/// holds a model does it resolve one from the inputs (`ensure_model`, which
/// itself refuses on a marker), so a model this build resolved a moment ago
/// is current by construction.
///
/// `stale` is the front door's policy for a stale model (issue 2350).
fn open_model(
    bringup_dir: &std::path::Path,
    model_rel: &str,
    stale: StaleModel,
) -> Result<std::path::PathBuf, ModelDoor> {
    match crate::model_gate::open_with(bringup_dir, model_rel, stale) {
        Err(r) => Err(ModelDoor::Refused(r)),
        Ok(Some(p)) => Ok(p),
        Ok(None) => nros_orchestration_ir::model_location::ensure_model(bringup_dir, model_rel)
            .map(|(p, _inputs)| p)
            .map_err(ModelDoor::Unresolved),
    }
}

fn image_locations(
    nano_ros_root: Option<&std::path::Path>,
    project: &std::path::Path,
) -> Vec<crate::resolve::Location> {
    let Some(nr) = nano_ros_root else {
        return Vec::new();
    };
    let Ok(index) =
        crate::orchestration::sdk_index::SdkIndex::load(&nr.join("nros-sdk-index.toml"))
    else {
        return Vec::new();
    };
    index
        .source
        .keys()
        .filter_map(|name| {
            crate::cmd::locate::locate_answer(&index, nr, name, Some(project))
                .ok()
                .map(|a| crate::resolve::Location {
                    name: name.clone(),
                    answer: Ok((nros_build_paths::canonical(&a.path), a.rung.label())),
                })
        })
        .collect()
}

// Eight declarations of one image, each read where it already lives; a struct
// built only to carry them across this one call would be a second home for them.
#[allow(clippy::too_many_arguments)]
fn resolve_image(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    bringup: &str,
    bringup_dir: &std::path::Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    platform: &str,
    board: &str,
    nano_ros_root: Option<&std::path::Path>,
    rx_cost: Option<crate::entity_inventory::RxFrameCost>,
    compose_registered: Option<RegisteredScope>,
    stale: StaleModel,
    policy: crate::orchestration::metadata_refresh::ProbeFailurePolicy,
) -> Result<Option<ResolvedImage>> {
    use crate::{
        entity_inventory::EntityInventory,
        resolve::{ImageIdent, write as write_resolved},
    };

    let ident = ImageIdent {
        bringup: bringup.to_string(),
        entry: image_id.to_string(),
        board: board.to_string(),
        platform: platform.to_string(),
        rmw: image.rmw.clone().unwrap_or_default(),
    };
    let dir = root.join("build").join(ident.dir_name());

    // (launch, args) → the resolved model, exactly as `generate_entry` reaches
    // it. `ensure_model` resolves from `system.toml` + the launch file when no
    // build has produced one, so this needs no build system to have run.
    // The model rides beside the inventory for issue 1594's observation join.
    // The model is `None` only for an image whose bringup states its program
    // registers no entity (`[system] entities = []`): it has no model, and
    // its statement is the inventory.
    type Composed = (
        EntityInventory,
        Option<nros_orchestration_ir::overlay::LoadedModel>,
    );
    let mut store_infra = None;
    // phase-439 W7 -- set exactly when the composition below ran over the
    // registered population, which is what lets the configure read it.
    let mut entity_inputs: Option<crate::resolve::EntityInputs> = None;
    // Issue 2520 -- the reason is TYPED where it is decided: nothing declared
    // (the designed default) or declared and not derivable (a defect).
    // `?` on a bare reason is a failure; only the arm below that knows
    // nothing was declared builds `NothingDeclared`.
    use crate::resolve::NotDerived;
    if let Some(why) = &image.no_inventory
        && why.trim().is_empty()
    {
        eyre::bail!(
            "`{image_id}` states `no_inventory` with no reason. Write why the image declares \
             nothing to derive its sizes from, e.g. `no_inventory = \"a condvar contract \
             test: it opens no session\"` under `[image.{image_id}]`, or remove the line."
        );
    }
    // Issue 2735 -- a standalone leaf sized by its census has no model by
    // construction, and its counts come from the leaf road, so this resolve
    // composes nothing for it. Asked BEFORE the model road, so a launch an
    // earlier `[[component]]` row left under `build/` is never read.
    let leaf_road =
        crate::cmd::entity_census::leaf_sized_without_model(root, bringup_dir, image_id, image)
            .is_some();
    // Issue 2862 -- an OWNED C/C++ entry with no model, on a cross board, is
    // sized by the census of its program (issue 2433): its configure records
    // it, on the cmake road from the generated root and on the west road from
    // the module hook. Nothing here composes it, and nothing failed.
    // User ruling 2026-12-02 -- and on the host when the bringup states
    // `[system] entities = "census"` (`owned_entry_census_applies_to`).
    let owned_census_road =
        crate::cmd::entity_census::owned_entry_without_model(bringup_dir, image)
            && matches!(
                owned_entry_dir(root, base_paths, image_id, image),
                Ok(Some(pkg)) if crate::cmd::entity_census::owned_entry_census_applies_to(
                    bringup_dir,
                    &pkg,
                    platform == "posix",
                )
            );
    // The opt-in has one reading: an owned entry, on the host, in a bringup
    // with no `[[component]]`. Anywhere else on the host it would size
    // nothing, so it is refused rather than ignored.
    if platform == "posix"
        && crate::cmd::entity_census::bringup_asks_census(bringup_dir)
        && !owned_census_road
    {
        eyre::bail!(
            "`{image_id}`: `[system] entities = \"census\"` sizes a host image by the census of \
             its OWNED entry, and this image is not one: it needs `entry = \"<package>\"` naming \
             a C/C++ package that builds a program, in a bringup that declares no \
             `[[component]]` and authors no launch. A generated entry is sized from its \
             components' declarations and the metadata probe. Remove the line from `[system]`, \
             or give the image an owned entry."
        );
    }
    // Issue 2871 -- `runs_nano_ros = false` states an owned entry's census
    // empty; any other image runs nano-ros, so the statement is false.
    if image.runs_nano_ros == Some(false) && !owned_census_road {
        eyre::bail!(
            "`{image_id}` states `runs_nano_ros = false`, but it is not sized by the census of \
             an owned entry: only a hand-written entry on a cross board, in a bringup that \
             declares no `[[component]]`, may state that its program never initialises \
             nano-ros. Remove the line from `[image.{image_id}]`."
        );
    }
    // GitHub #7847 -- `[system] entities = []`: the bringup states that its
    // owned entry's program registers no ROS entity. That is a statement
    // about a program the bringup does not describe, so it is refused
    // anywhere else, as the census word is.
    let states_no_entities = crate::cmd::entity_census::bringup_states_no_entities(bringup_dir);
    if states_no_entities
        && !crate::cmd::entity_census::owned_entry_without_model(bringup_dir, image)
    {
        eyre::bail!(
            "`{image_id}`: `[system] entities = []` states that the image's program registers \
             no ROS entity, and this image's program is not the bringup's own: it needs \
             `entry = \"<package>\"` naming a package with its own `main`, in a bringup that \
             declares no `[[component]]` and authors no launch. A component that creates \
             nothing writes `entities = []` on its own row. Remove the line from `[system]`, \
             or give the image an owned entry."
        );
    }
    let inventory: Result<Composed, NotDerived> = (|| {
        // GitHub #7847 -- the statement IS the inventory: empty, with every
        // count zero. The runtime's node interfaces (parameter services,
        // `/rosout`, `/clock`) are a node's, and the program has no node, so
        // no family is priced either.
        if states_no_entities {
            let infra = crate::entity_inventory::InfraServices::default();
            let mut inv =
                EntityInventory::new(bringup_dir.join("system.toml").display().to_string());
            inv.set_stated_empty();
            inv.set_infra(infra);
            // No entity, so no contract monitor watches one.
            inv.set_monitor_rows(0, 0);
            store_infra = Some(infra);
            return Ok((inv, None));
        }
        if leaf_road {
            return Err(NotDerived::LeafRoad(
                "this standalone leaf writes no `[[component]]`, so it has no SystemModel; its \
                 configure sizes it from its census (`take --leaf`)"
                    .to_string(),
            ));
        }
        if owned_census_road {
            return Err(NotDerived::LeafRoad(
                "this image's owned entry has no SystemModel; its configure sizes it from the \
                 census of the entry's program (`entity-census take --image`)"
                    .to_string(),
            ));
        }
        let model_rel = crate::cmd::ws::image_model_rel(bringup_dir, image)
            .map_err(|e| format!("cannot resolve the launch for this image: {e}"))?;
        // phase-460 W1 follow-up -- the gated door. This phase cannot fail a
        // build, so a refused or stale model is its refusal reason: no number
        // is read from it.
        let model_path = open_model(bringup_dir, &model_rel, stale).map_err(|e| match e {
            ModelDoor::Refused(r) => r.to_string(),
            ModelDoor::Unresolved(e) => format!("cannot resolve the SystemModel: {e}"),
        })?;
        let raw = std::fs::read_to_string(&model_path)
            .map_err(|e| format!("reading {}: {e}", model_path.display()))?;
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
            .map_err(|e| format!("parsing {}: {e}", model_path.display()))?;
        // phase-486 W3 -- the switches THIS image builds with: the overlay's
        // system list plus its own `[image.<id>] features` (W2).
        // Issue 2700 -- loaded FOR this image, so the composed inventory's
        // service families (and every other switch reader downstream) are this
        // image's, not the system list's.
        let model = nros_orchestration_ir::overlay::LoadedModel::with_overlay_beside(
            model,
            &model_path,
            Some(image_id),
        )?;
        store_infra = Some(crate::entity_inventory::InfraServices::from_model(&model));
        // phase-454 W3 -- a QoS value this build cannot read refuses the SEED
        // too. `from_model` parses `reliability:` / `durability:` / `history:`
        // and an unreadable spelling parses to `None`, which is the spelling
        // for NOBODY SAID -- so without this the seed would compose an image
        // whose declaration had been silently dropped. The verb fatals on the
        // same model a moment later; here it is a refusal reason, because a
        // seed that cannot answer is a normal state and a seed that answers
        // WRONGLY is not.
        crate::cmd::entity_inventory::reject_unknown_qos_values(&model)
            .map_err(|e| format!("{e}"))?;
        // phase-454 W7 (RFC-0100 D8) -- and a `qos_overrides.*` parameter that
        // disagrees with the contract refuses the seed, for the same reason:
        // the seed would otherwise compose an image sized from the contract
        // while the bake ran the parameter's QoS. A refusal reason and not a
        // process failure, exactly as above -- `nros ws entity-inventory`
        // fatals on the same model at configure time.
        crate::cmd::entity_inventory::reject_qos_override_divergence(&model)
            .map_err(|e| format!("{e}"))?;
        // `None` is "no wiring described", which is a DECLARATION GAP and not
        // an error: 5 of the tree's 114 resolvable models describe wiring, and
        // they are exactly the 5 with a contract sidecar (issue 0973).
        //
        // phase-446 W4 -- the contract's `params:` ride along, exactly as the
        // configure-time producer attaches them, so the two fragments agree
        // byte for byte (issue 1228).
        //
        // Issue 1436 -- composed BEFORE the entity inventory, and independently
        // of it. The cmake road states the rule in its own words ("a model with
        // no topics can still declare parameters"); this road nested the
        // parameter half inside the entity half's `Some` arm, so a
        // parameter-only contract lost every parameter fact AND failed the
        // resolve with a message about wiring.
        //
        // Nesting the attach is safe now, and ONLY because `from_model`'s
        // predicate covers `node_params` too: `None` here implies the contract
        // declared no parameters either. The `debug_assert!` pins that
        // implication, so narrowing the predicate again fails loudly here
        // instead of silently dropping the facts a second time.
        let params = crate::entity_inventory::ParamDeclarations::from_model(&model);

        // phase-439 W7 (issue 1228) -- a C/C++ west image is composed the way
        // its configure composes it: the population its packages REGISTER,
        // with the contract folded in, by `nros ws entity-inventory`'s own
        // function. The registered rows are the refusal guard the model alone
        // lacks -- a registered component no contract describes is an absent
        // row, and the derivation refuses here exactly as it would there. The
        // verb's refusals become this phase's (it cannot fail a build), so a
        // model the configure would reject leaves no projection to read.
        if let Some(scope) = compose_registered
            && EntityInventory::from_model("", &model).is_some()
        {
            match registered_population(
                root,
                base_paths,
                bringup_dir,
                &model_path,
                image.board.clone(),
                scope,
            ) {
                Ok(registered) => {
                    crate::cmd::entity_inventory::check_model(&model)
                        .map_err(|e| format!("{e:#}"))?;
                    let inputs =
                        crate::resolve::EntityInputs::new(&registered, &model_path, root, rx_cost);
                    let inv = crate::cmd::entity_inventory::compose_image(
                        registered,
                        &model_path.display().to_string(),
                        &model,
                        Some(root),
                        rx_cost,
                        "nros build:  ",
                    )
                    .map_err(|e| format!("{e:#}"))?;
                    entity_inputs = Some(inputs);
                    return Ok((inv, Some(model.clone())));
                }
                Err(why) => eprintln!(
                    "nros build:   entity inventory composed from the model alone ({why}); \
                     the configure will recompose it"
                ),
            }
        }
        //
        // Issue 1694 -- a contract states what it names, and a count is never
        // smaller than what the launched nodes' code creates: floored by the
        // workspace's probe sidecars, the same composition the cmake road's
        // configure performs. A contract describing only the talker used to
        // size this image from the talker's publisher alone (`MAX_CBS = 0`,
        // `ExecutorFull` at boot).
        crate::orchestration::metadata_refresh::contract_inventory(
            model_path.display().to_string(),
            &model,
            Some(root),
            "nros build:  ",
        )
        // Issue 2734 -- a stale launched sidecar is a failure, not "nothing
        // declared".
        .map_err(NotDerived::Failed)?
        .map(|mut inv| {
            // Issue 2768 -- floored by the code's declarations the probe
            // recorded, which this composition carries.
            // Issue 2964 -- and an image watched whole that declares
            // nothing declares zero.
            inv.set_param_declarations(inv.observed_param_declarations(&model));
            // phase-462 W6c -- the board's per-frame receive cost, so the
            // read-task budget `resolved.toml` publishes and the descriptor the
            // cargo road writes from this composition derive with the same
            // `c`. Not CHECKED here (this phase cannot fail a build): the
            // descriptor producer checks, and refuses.
            inv.set_board_rx_cost(rx_cost);
            (inv, Some(model.clone()))
        })
        .ok_or_else(|| {
            // issue 1436.
            debug_assert!(
                matches!(params, crate::entity_inventory::ParamDeclarations::Absent),
                "no entity inventory, but the contract declares parameters \
                     (`{}`) -- `EntityInventory::from_model` no longer covers `node_params` \
                     and this road is discarding them again",
                params.tag()
            );
            NotDerived::NothingDeclared(format!(
                "the launch tree resolved, and it declares neither wiring nor \
                 parameters. Nothing here can derive a count. State what each node \
                 creates -- or what parameters it declares -- in the contract sidecar \
                 beside the launch file ({}/launch/<stem>.contract.yaml); until then this \
                 image keeps its configured pool knobs.",
                bringup_dir.display()
            ))
        })
    })();
    // Issue 2482's shape -- an OWNED entry with no launch has no model to
    // resolve, and states its sizes nowhere else: nothing is declared.
    let inventory = inventory.map_err(|nd| {
        crate::cmd::entity_census::owned_entry_declares_nothing(bringup_dir, image, nd)
    });
    if inventory.is_ok() && image.no_inventory.is_some() {
        eyre::bail!(
            "`{image_id}` states `no_inventory`, but its declarations DO derive an entity \
             inventory, so the statement is false. Remove `no_inventory` from \
             `[image.{image_id}]`."
        );
    }
    let not_derived = inventory.as_ref().err().cloned();

    // Issue 2482 -- an image that boots an OWNED entry with no launch has no
    // model, so the closure above refused and stated nothing -- yet its
    // `system.toml` states the runtime's service families, and with no
    // descriptor no sizing build script saw them: a two-node parameter image
    // sized its zenoh liveliness pool at the flat undeclared 16 against the 17
    // tokens it declares, and its XRCE service slots at the header's 4. The
    // families are what that file states; the node count it cannot state, so
    // the descriptor refuses it and every consumer prices that term in the
    // large direction (`infra::per_node_term_is_unknown`).
    let mut nodes_unknown = false;
    if store_infra.is_none()
        && inventory.is_err()
        && crate::cmd::entity_census::owned_entry_without_model(bringup_dir, image)
    {
        match nros_orchestration_ir::leaf_system::read_image(bringup_dir, image_id) {
            Ok(Some(sys)) => {
                // phase-556 W13 / issue 2700 -- `read_image` already composed
                // the image's own `features` with the system list, through the
                // switch that applies to the image.
                store_infra = Some(crate::entity_inventory::InfraServices::from_features(
                    &sys.features,
                    0,
                ));
                nodes_unknown = true;
            }
            Ok(None) => {}
            Err(e) => eprintln!(
                "nros build:   `{image_id}`'s service families were not read ({e}); every \
                 consumer keeps its own defaults"
            ),
        }
    }

    // Cloned BEFORE `write_resolved` consumes the reference, so the second
    // descriptor producer (phase-454 W14) reads the SAME composition this
    // resolve published rather than re-parsing the model into a second one --
    // which is the drift `nros_derive_entity_inventory_knobs`'s own header warns
    // about one artifact over ("a second count in cmake is how two green tools
    // come to disagree").
    let composed = inventory.as_ref().ok().cloned();
    let locations = image_locations(nano_ros_root, root);
    let written = match inventory {
        Ok((inv, _)) => write_resolved(&dir, ident, &inv, locations).and_then(|w| {
            crate::resolve::write_entity_inputs(&w, &dir, entity_inputs.as_ref(), &inv)?;
            Ok(w)
        }),
        Err(nd) => write_unresolved(
            &dir,
            ident,
            bringup_dir.join("launch").display().to_string(),
            nd.reason().to_string(),
            locations,
        ),
    };

    match written {
        Err(e) => {
            eprintln!("nros build: warning: stage 3.5 could not write `{image_id}`'s resolve: {e}");
            Ok(None)
        }
        Ok(w) => {
            match w.resolved.knobs() {
                Some(k) => eprintln!(
                    "nros build:   resolved → {} (max_cbs {}, nodes {}, digest {})",
                    w.toml_path.display(),
                    k.max_cbs,
                    k.max_nodes,
                    w.resolved.digest()
                ),
                // Says WHY, once, at the same volume as the success line. A
                // refusal that only lives in a file nobody opens is the silent
                // shape RFC-0094 exists to remove.
                None => {
                    if matches!(not_derived, Some(NotDerived::LeafRoad(_))) {
                        eprintln!(
                            "nros build:   resolved → {} (entity counts from the leaf's census)",
                            w.toml_path.display()
                        );
                    } else {
                        eprintln!(
                            "nros build:   resolved → {} (entity counts not derived; configured \
                             defaults kept)",
                            w.toml_path.display()
                        );
                    }
                    match (&not_derived, &image.no_inventory) {
                        // Stated: the reason replaces the note.
                        (Some(NotDerived::NothingDeclared(_)), Some(why)) => {
                            eprintln!("nros build:   `{image_id}`: no_inventory: {why}")
                        }
                        (Some(NotDerived::NothingDeclared(why)), None) => eprintln!(
                            "nros build:   `{image_id}`: nothing declared to derive sizes from \
                             ({why}). To record why, add `no_inventory = \"<reason>\"` under \
                             `[image.{image_id}]`."
                        ),
                        (Some(nd @ NotDerived::LeafRoad(_)), _) => {
                            crate::resolve::report_not_derived_under(
                                policy,
                                "entity counts not composed",
                                image_id,
                                nd,
                            )?
                        }
                        (Some(nd @ NotDerived::Failed(_)), _) => {
                            crate::resolve::report_not_derived_under(
                                policy,
                                "entity counts not derived; configured defaults kept",
                                image_id,
                                nd,
                            )?
                        }
                        (None, _) => {}
                    }
                }
            }
            Ok(Some(ResolvedImage {
                dir,
                resolved: w.resolved,
                waivers: crate::cmd::entity_census::census_waivers(Some(
                    &bringup_dir.join("system.toml"),
                ))?,
                model: composed.as_ref().and_then(|(_, m)| m.clone()),
                inventory: composed.map(|(i, _)| i),
                store_infra,
                nodes_unknown,
            }))
        }
    }
}

/// An image's sizing descriptor, composed from its stage-3.5 resolve: over the
/// contract's wiring (plus the workspace's bound tables and the probe sidecars'
/// registration observation), or -- a model with no wiring -- over the
/// bringup's parameter-store facts alone (issue 1706). `None` when the resolve
/// states nothing (no file), or when the write failed, which is reported and
/// never fatal: every consumer then keeps its own defaults, the argument stage
/// 3.5 makes for itself.
///
/// The cargo road names the file to cargo through its settings; the Zephyr
/// west road's Rust lane through the resolve directory's decision file
/// (phase-530 W3, [`RESOLVED_SIZING_DECISION_NAME`]). The `bool` is whether
/// it was composed over wiring (the Cyclone facts ride only that one).
///
/// `Err` only for the contract join's verdict: the probe was read and the
/// endpoints the code creates do not match the contract. That one is fatal on
/// every road, the leaf road's [`crate::contract_join::Joined::check`] rule.
fn write_image_descriptor(
    root: &Path,
    resolved: Option<&ResolvedImage>,
    image_id: &str,
    target: &DescriptorTarget<'_>,
    nano_ros_path: Option<PathBuf>,
    // Issue 2732 -- the stacks the image's entry spawns, when this road
    // resolved its table.
    task_stacks: Option<crate::sizing_descriptor::SpawnedSchedTaskStacks>,
) -> Result<Option<(crate::sizing_descriptor::WrittenDescriptor, bool)>> {
    let mut join_verdict = Ok(());
    let written = compose_image_descriptor(
        root,
        resolved,
        image_id,
        target,
        nano_ros_path,
        task_stacks,
        &mut join_verdict,
    );
    join_verdict?;
    Ok(written)
}

fn compose_image_descriptor(
    root: &Path,
    resolved: Option<&ResolvedImage>,
    image_id: &str,
    target: &DescriptorTarget<'_>,
    nano_ros_path: Option<PathBuf>,
    task_stacks: Option<crate::sizing_descriptor::SpawnedSchedTaskStacks>,
    join_verdict: &mut Result<()>,
) -> Option<(crate::sizing_descriptor::WrittenDescriptor, bool)> {
    let image_for = |wiring| crate::sizing_descriptor::ModelImage {
        build_dir: target.build_dir,
        entry: image_id,
        wiring,
        target_triple: target.target_triple.clone(),
        host_build: target.host_build,
        heap_budget_bytes: target.heap_budget_bytes,
        rmw: target.rmw.clone(),
        bound_inventories: &[],
        horizon: match target.closure_wire_bound_refused {
            Some(why) => crate::sizing_descriptor::ModelHorizon::new(target.road)
                .refusing_closure_wire_bound(why),
            None => crate::sizing_descriptor::ModelHorizon::new(target.road),
        },
    };
    // GitHub #7847 -- an inventory with no model is one the bringup STATED
    // empty (`[system] entities = []`): no probe sidecar or contract can
    // describe a program the bringup does not, so there is nothing to join,
    // and the descriptor states the inventory's zeros.
    if let Some(inv) = resolved.and_then(|r| r.model.is_none().then_some(r.inventory.as_ref())?) {
        let bound_tables = crate::leaf_payload_classes::generated_bound_tables(root);
        return match crate::sizing_descriptor::write_for_model_with_task_stacks(
            &crate::sizing_descriptor::ModelImage {
                bound_inventories: &bound_tables,
                ..image_for(crate::sizing_descriptor::Wiring::Composed(inv))
            },
            task_stacks,
        ) {
            Ok(Some(written)) => {
                crate::build_notes::detail(format!(
                    "nros build:   sizing descriptor (no entity, stated) → {}",
                    written.path.display()
                ));
                Some((written, true))
            }
            Ok(None) => None,
            Err(e) => {
                eprintln!(
                    "nros build: warning: `{image_id}`'s sizing descriptor was not written \
                     ({e}); every consumer keeps its own defaults"
                );
                None
            }
        };
    }
    if let Some((inv, model)) = resolved.and_then(|r| r.inventory.as_ref().zip(r.model.as_ref())) {
        // issue 1594 -- the probe sidecars' per-subscription registration
        // observation, joined by the contract join's own rule. Not fatal: an
        // unreadable workspace leaves every row unobserved, which refuses
        // `registration_path` (the over-size, never the under-size).
        let waivers = resolved.map(|r| r.waivers.clone()).unwrap_or_default();
        let observed = match crate::contract_join::observe_workspace_registrations(
            inv,
            model,
            root,
            nano_ros_path,
            &waivers,
        ) {
            Ok(o) => {
                // A skipped sidecar names its remedy, so it always prints; the
                // closing tally (always last, see
                // `observe_workspace_registrations`) is detail.
                if let Some((tally, skipped)) = o.notes.split_last() {
                    for n in skipped {
                        eprintln!("nros build:   {n}");
                    }
                    crate::build_notes::detail(format!("nros build:   {tally}"));
                }
                // The probe WAS read, so a mismatch with the contract is a
                // verdict, not a missing observation: fatal, as on the leaf
                // road, and nothing is written for an image it refuses.
                if let Err(e) = o.check() {
                    *join_verdict = Err(e);
                    return None;
                }
                o.inventory
            }
            Err(e) => {
                eprintln!(
                    "nros build: warning: no registration observation joined ({e}); every \
                     subscription keeps its receive region"
                );
                let mut inv = inv.clone();
                inv.waive_declared_inventory(&waivers);
                inv
            }
        };
        // phase-457-payload W2 — the workspace's own `generated/` tables, found
        // by the discovery a single-package leaf uses and read by the reader
        // every road shares. The cmake producers take the tables their
        // configure registered instead.
        let bound_tables = crate::leaf_payload_classes::generated_bound_tables(root);
        return match crate::sizing_descriptor::write_for_model_with_task_stacks(
            &crate::sizing_descriptor::ModelImage {
                bound_inventories: &bound_tables,
                ..image_for(crate::sizing_descriptor::Wiring::Composed(&observed))
            },
            task_stacks,
        ) {
            Ok(Some(written)) => {
                crate::build_notes::detail(format!(
                    "nros build:   sizing descriptor → {}",
                    written.path.display()
                ));
                Some((written, true))
            }
            Ok(None) => None,
            // NOT fatal, and the same argument stage 3.5 makes: making the
            // descriptor a new way for a build to stop would be a regression
            // paid by every image for the benefit of the few that derive.
            Err(e) => {
                eprintln!(
                    "nros build: warning: `{image_id}`'s sizing descriptor was not written \
                     ({e}); every consumer keeps its own defaults"
                );
                None
            }
        };
    }
    // Issue 1706 -- no wiring, so no full descriptor; but a bringup that
    // implies a parameter store still says so. A model with no wiring declares
    // no `params:` either (issue 1436's predicate), so the declarations are
    // `Absent`.
    let infra = resolved.and_then(|r| r.store_infra)?;
    let nodes_unknown = resolved.is_some_and(|r| r.nodes_unknown);
    let params = crate::entity_inventory::ParamDeclarations::Absent;
    match crate::sizing_descriptor::write_for_model_with_task_stacks(
        &image_for(crate::sizing_descriptor::Wiring::Unwired {
            params: &params,
            infra,
            // Issue 2482 -- an owned entry's node count is its program's.
            model_nodes: (!nodes_unknown).then_some(infra.model_nodes),
            roots: &[root],
            census_refused: None,
        }),
        task_stacks,
    ) {
        Ok(Some(written)) => {
            eprintln!(
                // issue 1706, phase-486 W9.
                "nros build:   sizing descriptor (no wiring: the bringup's facts only) → {}",
                written.path.display()
            );
            Some((written, false))
        }
        Ok(None) => None,
        Err(e) => {
            eprintln!(
                "nros build: warning: `{image_id}`'s parameter-store descriptor was not written \
                 ({e}); the store keeps the heap path"
            );
            None
        }
    }
}

/// The node packages an image's launch names, through its resolved model:
/// the closure the generated entry adds and the message-bound seed is
/// composed over. `Err` says why there is none.
fn image_launch_node_dirs(
    root: &Path,
    base_paths: &[PathBuf],
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
    stale: StaleModel,
) -> Result<Vec<PathBuf>, String> {
    let rel = crate::cmd::ws::image_model_rel(bringup_dir, image)
        .map_err(|e| format!("cannot resolve the launch: {e}"))?;
    let model = open_model(bringup_dir, &rel, stale).map_err(|e| match e {
        ModelDoor::Refused(r) => r.to_string(),
        ModelDoor::Unresolved(e) => format!("cannot resolve the SystemModel: {e}"),
    })?;
    // The launch closure only: which packages, never a switch. It bakes no
    // image, so it leaves a release derived later to the road that does
    // (GitHub #6812).
    let plan = crate::codegen::entry::plan_from_model_for(
        &model,
        image.board.clone(),
        None,
        nros_orchestration_ir::callback_record::FixedPointFollows::Yes,
    )
    .map_err(|e| format!("cannot plan the launch: {e}"))?;
    Ok(launch_closure(root, base_paths, &plan)?
        .into_iter()
        .map(|(_, d)| d)
        .collect())
}

/// Issue 2405 -- the message-bound seed for a hand-written C/C++ west
/// application (`[image.<id>] entry = "<pkg>"`).
///
/// A generated C/C++ west application gets its seed in [`generate_entry`],
/// over the launch closure and the metadata probe's bound tables. A
/// hand-written one never reached that code, so its configure's bound readers
/// ran unseeded while its `nros_find_interfaces()` calls composed a derived
/// answer, and the promise check (`cmake/NanoRosPromise.cmake`) refused every
/// configure of it. The seed here is the same one, composed over the launch
/// closure plus the entry package itself, whose `package.xml` names the
/// interface packages its own `CMakeLists.txt` adds. Never fatal, like the
/// rest of stage 3.5: what cannot be composed is said once.
/// Issue 2520 -- `<bringup>:<image>` for an image of the bringup at
/// `bringup_dir`, the name a seed's verdict is reported (and its known gaps
/// keyed) under.
fn qualified_in(bringup_dir: &Path, image_id: &str) -> String {
    let bringup = bringup_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    plan::qualified(&bringup, image_id)
}

#[allow(clippy::too_many_arguments)]
fn seed_hand_written_west_bounds(
    root: &Path,
    base_paths: &[PathBuf],
    resolved_dir: &Path,
    bringup_dir: &Path,
    image_id: &str,
    app: &Path,
    image: &crate::orchestration::image::ImageBlock,
    stale: StaleModel,
) -> Result<()> {
    // Issue 2862 -- an owned entry with no model (no launch, no
    // `[[component]]` row) is its own program: its closure is the entry
    // package and the workspace packages it `<depend>`s on, the closure a
    // generated app's seed reads over its launched packages.
    let without_model = crate::cmd::entity_census::owned_entry_without_model(bringup_dir, image);
    // And when the census sizes it, its entities are the census's (the
    // fragment the module hook records, the same inventory's `to_cmake`) and
    // its bound tables are its own package's: it registers no component, so
    // the metadata probe priced none of its types.
    if without_model && crate::cmd::entity_census::owned_entry_census_applies(bringup_dir, app) {
        let seeded = (|| {
            let decl = crate::cmd::sizing_descriptor::owned_declaration(
                bringup_dir,
                image_id,
                app,
                Some(root),
            )
            .map_err(|e| crate::resolve::NotDerived::Failed(format!("{e:#}")))?;
            let inv = decl.inventory.ok_or_else(|| {
                crate::resolve::NotDerived::NothingDeclared(
                    "the owned entry's census was not taken".to_string(),
                )
            })?;
            let mut dirs = owned_entry_closure_dirs(root, base_paths, app)
                .map_err(crate::resolve::NotDerived::Failed)?;
            dirs.push(app.to_path_buf());
            crate::message_bound_knobs::write_owned_west_seed(
                resolved_dir,
                app,
                &dirs,
                &inv.to_cmake(),
                decl.system.ros_edition.as_deref(),
                crate::cmd::configure::interface_search_path_for(root, base_paths).as_deref(),
            )
        })();
        match seeded {
            Ok(p) => eprintln!("nros build:   message bounds seeded -> {}", p.display()),
            Err(nd) => crate::resolve::report_not_derived(
                "message bounds not seeded",
                &qualified_in(bringup_dir, image_id),
                &nd,
            )?,
        }
        return Ok(());
    }
    let node_dirs = if without_model {
        owned_entry_closure_dirs(root, base_paths, app).map_err(crate::resolve::NotDerived::Failed)
    } else {
        image_launch_node_dirs(root, base_paths, bringup_dir, image, stale)
            .map_err(crate::resolve::NotDerived::from)
    };
    let seeded = node_dirs.and_then(|mut dirs| {
        if !dirs.iter().any(|d| d == app) {
            dirs.push(app.to_path_buf());
        }
        // The probe generates per language, and a table prices a TYPE, so
        // either language's table is the same bound. A hand-written entry's
        // language is its own (`nano_ros_add_executable(... TYPED)` is C++
        // whatever its nodes are written in), so C++ first, then C, per
        // package (issue 2924: one closure can span both).
        let probe_codegen = probe_bound_tables(root, nros_lang::Language::Cpp);
        crate::message_bound_knobs::write_west_seed(
            resolved_dir,
            &probe_codegen,
            &dirs,
            crate::cmd::configure::interface_search_path_for(root, base_paths).as_deref(),
            crate::message_bound_knobs::SeedBasis::ClosureAllowed,
        )
    });
    match seeded.map_err(|nd| {
        crate::cmd::entity_census::owned_entry_declares_nothing(bringup_dir, image, nd)
    }) {
        Ok(p) => eprintln!("nros build:   message bounds seeded → {}", p.display()),
        Err(nd) => crate::resolve::report_not_derived(
            "message bounds not seeded",
            &qualified_in(bringup_dir, image_id),
            &nd,
        )?,
    }
    Ok(())
}

/// Issue 2436 -- the image statement for a hand-written west entry: the three
/// facts a generated application states before `find_package(Zephyr)`
/// (`west_app::image_statement_cmake`), as configure options. The language is
/// the entry package's own, by the one rule the API row uses
/// (`leaf_kconfig::package_language`: a `Cargo.toml` entry is Rust, a
/// `CMakeLists.txt` one is the TYPED carrier, C++); a package with neither
/// states no language, and the hook then states no API row.
/// `-DNROS_DECLARED_PLATFORM=<platform>`: the platform the image's board
/// declares, which the configure checks against the platform it resolves
/// (`cmake/NanoRosDeclaredPlatform.cmake`, #6351). Every road that builds
/// an image passes it; the census probe, a host build on purpose, does not.
fn declared_platform_arg(platform: crate::orchestration::board_descriptor::PlatformKind) -> String {
    format!("-DNROS_DECLARED_PLATFORM={}", platform.kebab())
}

/// #6000 -- a sysbuild build of an owned entry's several programs:
/// `-DNROS_ZEPHYR_PROGRAMS=<a;b;...>` and `-DNROS_SYSBUILD_CARRIERS=<names>`,
/// the nano-ros variables among `opts` (the `-D`s this run passes), which the
/// module hands each image and imports there
/// (`cmake/NanoRosZephyrPrograms.cmake`).
fn sysbuild_program_args(programs: &[String], opts: &[String]) -> Vec<String> {
    let mut carriers: Vec<&str> = opts
        .iter()
        .filter_map(|o| o.strip_prefix("-D"))
        .filter_map(|o| o.split_once('=').map(|(n, _)| n))
        .map(|n| n.split_once(':').map_or(n, |(n, _)| n))
        .filter(|n| {
            (n.starts_with("NROS_") || n.starts_with("nano_ros_") || n.starts_with("_NANO_ROS_"))
                && *n != "NROS_ZEPHYR_PROGRAMS"
                && *n != "NROS_SYSBUILD_CARRIERS"
        })
        .collect();
    carriers.sort_unstable();
    carriers.dedup();
    vec![
        // owned-define: NROS_ZEPHYR_PROGRAMS
        format!("-DNROS_ZEPHYR_PROGRAMS={}", programs.join(";")),
        // owned-define: NROS_SYSBUILD_CARRIERS
        format!("-DNROS_SYSBUILD_CARRIERS={}", carriers.join(";")),
    ]
}

fn hand_written_image_args(app: &Path, bringup_dir: &Path, image_id: &str) -> Vec<String> {
    let mut args = vec![
        format!("-DNROS_IMAGE_SYSTEM_DIR={}", bringup_dir.display()),
        format!("-DNROS_IMAGE={image_id}"),
    ];
    if let Some(lang) = crate::cmd::leaf_kconfig::package_language(app) {
        args.push(format!("-DNROS_IMAGE_LANGUAGE={}", lang.as_str()));
    }
    args
}

/// Stage 3.5's second half for a Zephyr west RUST image -- phase-530 W3,
/// issue 2233, RFC-0120 D6 case 2.
///
/// A Rust west application (`rust_cargo_application()`) calls neither
/// `nros_find_interfaces()` nor `nano_ros_entry()`, so its configure has no
/// producer for two answers a C/C++ west image's configure composes:
///
/// * the MESSAGE BOUNDS. The module's reader found a placeholder, so every
///   message-bound knob (`NROS_SUBSCRIBER_BUFFER_BYTES`,
///   `NROS_SUBSCRIBED_TYPE_BOUNDS`, ...) fell to its crate default. The seed
///   [`crate::message_bound_knobs::write_west_seed`] writes for a C/C++ image
///   is composed here too, over the workspace's `generated/` bound tables (the
///   ones this image's cargo build compiles); the module seeds the fragment
///   from it, and the derived knobs ride the Rust lane's env (issue 1796).
/// * the SIZING DESCRIPTOR. The module defaulted to "named" for any build
///   `nros build` started and waited for an entry to write the file; none ever
///   did, so the deferred backstop took the decision back and re-ran cmake.
///   The descriptor is composed here, from this resolve, by the cargo road's
///   writer ([`write_image_descriptor`]), and the decision is written beside
///   it ([`RESOLVED_SIZING_DECISION_NAME`]).
///
/// Never fatal, like the rest of stage 3.5: what cannot be composed is said
/// once, and the module then keeps the crate defaults it had before.
#[allow(clippy::too_many_arguments)]
fn resolve_rust_west_image(
    root: &Path,
    base_paths: &[PathBuf],
    resolved_dir: &Path,
    bringup_dir: &Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&Path>,
    resolved: Option<&ResolvedImage>,
    stale: StaleModel,
) -> Result<()> {
    // ---- the message-bound seed -------------------------------------------
    let node_dirs = image_launch_node_dirs(root, base_paths, bringup_dir, image, stale);
    match node_dirs
        .map_err(crate::resolve::NotDerived::from)
        .and_then(|dirs| {
            crate::message_bound_knobs::write_west_seed(
                resolved_dir,
                &[root.join("generated")],
                &dirs,
                crate::cmd::configure::interface_search_path_for(root, base_paths).as_deref(),
                crate::message_bound_knobs::SeedBasis::SubscribedOnly,
            )
        })
        .map_err(|nd| {
            crate::cmd::entity_census::owned_entry_declares_nothing(bringup_dir, image, nd)
        }) {
        Ok(p) => eprintln!("nros build:   message bounds seeded → {}", p.display()),
        Err(nd) => crate::resolve::report_not_derived(
            "message bounds not seeded",
            &qualified_in(bringup_dir, image_id),
            &nd,
        )?,
    }

    // ---- the sizing-descriptor decision ------------------------------------
    let heap = board_heap_budget(descriptor, board, nano_ros_root);
    let triple = descriptor
        .zephyr
        .as_ref()
        .and_then(|z| z.rust_target_for_host());
    let target = DescriptorTarget {
        build_dir: resolved_dir,
        // The triple zephyr-lang-rust compiles the image for, as the board
        // states it; the module checks the two agree (issue 2204).
        target_triple: triple,
        host_build: false,
        heap_budget_bytes: heap,
        rmw: image.rmw.clone(),
        road: "a Zephyr west Rust image",
        closure_wire_bound_refused: Some(RUST_WEST_CLOSURE_REFUSAL),
    };
    let written = write_image_descriptor(
        root,
        resolved,
        image_id,
        &target,
        nano_ros_root.map(Path::to_path_buf),
        // The Zephyr west road: its Rust lane runs no ThreadX pool.
        None,
    )?;
    if let Err(e) = write_sizing_decision(
        resolved_dir,
        written.as_ref().map(|(w, _)| w.path.as_path()),
    ) {
        eprintln!(
            "nros build: warning: `{image_id}`'s sizing-descriptor decision was not written \
             ({e}); the module decides for itself"
        );
    }
    Ok(())
}

/// Where [`write_image_descriptor`] writes, and the facts of the target it
/// sizes for: every [`crate::sizing_descriptor::ModelImage`] field but the
/// wiring and the bound tables, which it composes itself.
struct DescriptorTarget<'a> {
    /// The descriptor lands at `<build_dir>/nros/sizing/<entry>.toml`.
    build_dir: &'a Path,
    target_triple: Option<String>,
    host_build: bool,
    heap_budget_bytes: Option<usize>,
    rmw: Option<String>,
    /// The road, for the descriptor's refusal prose.
    road: &'static str,
    /// Why this road may not state `[types] max_wire_bound_bytes`, when it may
    /// not: a road whose take buffer is sized from the subscribed set only.
    closure_wire_bound_refused: Option<&'static str>,
}

/// Why the Zephyr west Rust image states no `[types] max_wire_bound_bytes`.
/// The seed refuses the closure basis for the same reason; the descriptor
/// holding the closure maximum would size `RX_BUF` from it anyway.
pub(crate) const RUST_WEST_CLOSURE_REFUSAL: &str = "a Zephyr west Rust image sizes its take \
     buffer from the subscribed set only: the closure this road can see is the workspace's \
     `generated/` tree, which is not every interface the image links, so the take buffer keeps \
     its crate default";

/// phase-530 W3 (issue 2233) -- the file in a Zephyr west Rust image's resolve
/// directory that carries C5's sizing-descriptor decision to the module
/// (`_nros_load_west_sizing_descriptor`): `NROS_RESOLVED_SIZING_DESCRIPTOR`, the
/// descriptor's path, or empty for none. A Rust west application calls no
/// `nano_ros_entry()`, so nothing in its configure decides; without this the
/// module's "named" default waited for a writer that never came, and the
/// deferred backstop re-ran cmake to take it back.
pub(crate) const RESOLVED_SIZING_DECISION_NAME: &str = "resolved-sizing.cmake";

/// Write -- or, for an image whose configure decides for itself, remove -- the
/// decision [`RESOLVED_SIZING_DECISION_NAME`] names. Write-if-changed: the
/// module registers it as a configure dependency.
// The generated file names no phase id: it is read by people debugging a
// configure (phase-530 W3, issue 2233).
fn write_sizing_decision(dir: &Path, descriptor: Option<&Path>) -> std::io::Result<()> {
    let path = dir.join(RESOLVED_SIZING_DECISION_NAME);
    // A path cmake cannot quote is decided as NONE, explicitly: removing the
    // file would leave an earlier named decision's copy and fragment standing.
    let quotable =
        descriptor.and_then(|d| d.to_str().filter(|s| !s.contains(['"', '\\', '$', ';'])));
    let body = match quotable {
        None => "# Generated by `nros build` -- this image names no sizing descriptor to cargo.\n\
                 set(NROS_RESOLVED_SIZING_DESCRIPTOR \"\")\n"
            .to_string(),
        Some(shown) => format!(
            "# Generated by `nros build` -- the sizing descriptor this image names to \
             cargo.\nset(NROS_RESOLVED_SIZING_DESCRIPTOR \"{shown}\")\n"
        ),
    };
    // `atomic_write` is write-if-changed: the module registers this file as a
    // configure dependency, so a rewrite of the same bytes would re-run the
    // configure on every build.
    crate::atomic_file::atomic_write(&path, &body).map_err(|e| std::io::Error::other(e.to_string()))
}

/// Write a refusal into `dir`: `resolved.toml` saying why, and no projection
/// or entity record a configure could read (one written by an earlier answer
/// is removed). Shared by the per-image resolve and the per-coordinate union.
fn write_unresolved(
    dir: &std::path::Path,
    ident: crate::resolve::ImageIdent,
    source: String,
    reason: String,
    locations: Vec<crate::resolve::Location>,
) -> std::io::Result<crate::resolve::Written> {
    let r = crate::resolve::Resolved::unresolvable(ident, source, reason).with_locations(locations);
    std::fs::create_dir_all(dir)?;
    // phase-439 W7 -- and the record a configure would read it by: no
    // projection, nothing to take.
    for name in [
        crate::resolve::RESOLVED_CMAKE_NAME,
        crate::resolve::RESOLVED_ENTITY_INPUTS_NAME,
        crate::resolve::RESOLVED_ENTITY_JSON_NAME,
    ] {
        let stale = dir.join(name);
        if stale.exists() {
            std::fs::remove_file(&stale)?;
        }
    }
    let p = dir.join(crate::resolve::RESOLVED_TOML_NAME);
    crate::atomic_file::atomic_write(&p, &r.to_toml())
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(crate::resolve::Written {
        resolved: r,
        toml_path: p,
        cmake_path: None,
    })
}

/// One parameter-store bound a declared type needs: how the build reads it,
/// where the image states it, and the crate's own size when nothing is
/// declared (`nros-params`' `build.rs`).
struct ParamBound {
    /// One spelling of the knob, canonical or retired, as the registry
    /// (`knobs.toml`) knows it. Everything else -- the environment name read,
    /// the `[image.<id>.knobs.<group>] <name>` line printed -- is the
    /// registry row's, so a knob renamed there (its old name kept as a retired
    /// spelling) is still found, under its new name.
    knob: &'static str,
    /// The crate's size when nothing is declared, the floor's lower bound.
    default: usize,
    comment: &'static str,
}

impl ParamBound {
    fn row(&self) -> &'static nros_zephyr_build::KnobRow {
        nros_zephyr_build::knob_row(self.knob)
            .unwrap_or_else(|| panic!("`{}` is no knob in the registry", self.knob))
    }
    /// The canonical environment name, the one a rung states it under.
    fn env(&self) -> &'static str {
        self.row().env
    }
    /// `(group, name)` of `[image.<id>.knobs.<group>] <name>`.
    fn image_key(&self) -> (&'static str, &'static str) {
        self.row().image_group_name()
    }
}

const STRING_VALUE_BOUND: ParamBound = ParamBound {
    knob: "NROS_PARAMS_MAX_STRING_VALUE_BYTES",
    default: 256,
    comment: "the longest string value, in bytes",
};
const ARRAY_BOUND: ParamBound = ParamBound {
    knob: "NROS_PARAMS_MAX_ARRAY_LEN",
    default: 32,
    comment: "the longest bool, integer or double array",
};
const STRING_ARRAY_BOUND: ParamBound = ParamBound {
    knob: "NROS_PARAMS_MAX_STRING_ARRAY_LEN",
    default: 32,
    comment: "the longest string array",
};
const BYTE_ARRAY_BOUND: ParamBound = ParamBound {
    knob: "NROS_PARAMS_MAX_BYTE_ARRAY_BYTES",
    default: 256,
    comment: "the longest byte array, in bytes",
};
const PARAM_INBOX_BOUND: ParamBound = ParamBound {
    knob: "NROS_PARAMS_SERVICE_INBOX_BYTES",
    default: 0,
    comment: "the largest parameter request at the bounds above",
};

/// Issue 2702 (phase-446's rule, ruled 2026-11-22) -- the parameter-store
/// bounds an image's declared parameters need and nothing states, refused
/// HERE, before any build script, as one list of the lines to add.
///
/// phase-446: a string or array capacity is a fact about the image, never
/// derived, so the build refuses when no rung states one. `nros-params` and
/// `nros-rmw-zenoh` already refuse from their build scripts, but one knob at a
/// time, inside cargo's output, naming the knob by its environment spelling and
/// the image as `<id>`. This states every missing line at once, for the image
/// by name, with a suggested value: the larger of the crate's own size and the
/// longest seed the launch gives it, marked as a floor, because a seed is an
/// initial value and a later `set_parameters` may write a longer one.
///
/// The inbox line is PRICED, not guessed: the largest request the image's
/// nodes (`shapes`, the contract's `ParamServiceShape` rows) can produce at
/// the bounds it will build with -- stated where stated, the suggested floor
/// otherwise -- by `nros_params::request_size`, the formula nros-node checks a
/// stated slot against. So the lines, pasted as printed, build.
///
/// `stated` is the value any rung states under a spelling (the image's rows,
/// its board's, or the process environment); `-1` is "derive", not a size.
fn unstated_param_bounds(
    sizing: &crate::entity_inventory::ParamStoreSizing,
    shapes: &[[usize; 9]],
    seeds: &[(String, String)],
    zenoh: bool,
    stated: impl Fn(&str) -> Option<usize>,
) -> Vec<(&'static ParamBound, Option<usize>)> {
    use crate::entity_inventory::ParamCapacity;
    let needed = |c: &ParamCapacity| matches!(c, ParamCapacity::NeededBy(_));
    let (mut longest, mut array, mut string_array) = (0usize, 0usize, 0usize);
    for (_, text) in seeds {
        let Ok(ty) = nros_params::launch_text_type(text) else {
            continue;
        };
        let Ok((n, l)) = nros_params::launch_text_extent(text) else {
            continue;
        };
        match ty {
            // Only a string's length sizes the string bound; a number's
            // spelling does not.
            nros_params::LaunchTextType::String => longest = longest.max(l),
            nros_params::LaunchTextType::StringArray => {
                longest = longest.max(l);
                string_array = string_array.max(n);
            }
            nros_params::LaunchTextType::BoolArray
            | nros_params::LaunchTextType::IntegerArray
            | nros_params::LaunchTextType::DoubleArray => array = array.max(n),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let stated_of = |b: &ParamBound| stated(b.env());
    // The bound the image builds with: stated, else (when needed) the floor
    // this refusal suggests, else the crate's own size.
    let mut bound = |b: &'static ParamBound, cap: &ParamCapacity, seed: usize| -> usize {
        if let Some(v) = stated_of(b) {
            return v;
        }
        let floor = b.default.max(seed);
        if needed(cap) {
            out.push((b, Some(floor)));
        }
        floor
    };
    let caps = nros_params::request_size::RequestCaps::clamped(
        bound(&STRING_VALUE_BOUND, &sizing.string_value_len, longest),
        bound(&ARRAY_BOUND, &sizing.array_len, array),
        bound(&STRING_ARRAY_BOUND, &sizing.string_array_len, string_array),
        bound(&BYTE_ARRAY_BOUND, &sizing.byte_array_len, 0),
    );
    // `nros-rmw-zenoh` cannot price the slot a string or array request lands
    // in (only nros-params resolves the store's caps), so it refuses unless the
    // size is stated.
    if zenoh
        && [
            &sizing.string_value_len,
            &sizing.array_len,
            &sizing.string_array_len,
            &sizing.byte_array_len,
        ]
        .into_iter()
        .any(needed)
        && stated_of(&PARAM_INBOX_BOUND).is_none()
    {
        // No shapes (the image's nodes state no parameter-service rows) is
        // no price: `worst_request_slot` of nothing is 0, and a 0-byte slot
        // builds and then drops every request. Name the line without a value.
        let slot = nros_params::request_size::worst_request_slot(shapes, caps);
        out.push((&PARAM_INBOX_BOUND, (slot > 0).then_some(slot)));
    }
    out
}

/// The refusal text for [`unstated_param_bounds`]: the image, and a TOML block
/// to paste into its bringup's `system.toml`.
fn param_bounds_refusal(
    qual: &str,
    image_id: &str,
    missing: &[(&ParamBound, Option<usize>)],
) -> String {
    let mut text = format!(
        "image `{qual}` declares string or array parameters, and its system.toml does not \
         say how long they may be. Add these lines to the image (each value is a suggested \
         floor; raise it to the longest value the image will ever be set to):\n"
    );
    // One header per table, whatever order the lines came in: a table named
    // twice is invalid TOML.
    let mut tables: Vec<&str> = Vec::new();
    for (b, _) in missing {
        let (table, _) = b.image_key();
        if !tables.contains(&table) {
            tables.push(table);
        }
    }
    for table in tables {
        text.push_str(&format!("\n    [image.{image_id}.knobs.{table}]\n"));
        for (b, v) in missing.iter().filter(|(b, _)| b.image_key().0 == table) {
            let key = b.image_key().1;
            match v {
                Some(v) => text.push_str(&format!("    {key} = {v}   # {}\n", b.comment)),
                None => text.push_str(&format!(
                    "    # {key} = <bytes>   # {}: not priced here, because the image's \
                     nodes state no parameter-service shapes; state the largest \
                     set_parameters request it takes\n",
                    b.comment
                )),
            }
        }
    }
    let (inbox_table, inbox_key) = PARAM_INBOX_BOUND.image_key();
    let (bound_table, _) = STRING_VALUE_BOUND.image_key();
    let board_tables = if inbox_table == bound_table {
        format!("[knobs.{bound_table}] table states")
    } else {
        format!("[knobs.{bound_table}] / [knobs.{inbox_table}] tables state")
    };
    text.push_str(&format!(
        "\nRaising a `{bound_table}` value raises the `{inbox_key}` it needs; the build \
         names the new value. The board's own {board_tables} them for every image instead."
    ));
    text
}

/// One image of a shared cmake configure: `(bringup, bringup dir, id, image)`,
/// the shape `plan::all_images` yields.
pub(crate) type CoordinateMember = (
    String,
    PathBuf,
    String,
    crate::orchestration::image::ImageBlock,
);

/// A shared cmake configure's identity: its bringup AND its host-configure
/// coordinate. The coordinate alone is not one -- two bringups may land images
/// on the same coordinate, and each composes its own union (Ruling R28). Two
/// fields rather than a joined string, so no caller can hold one half.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SharedConfigure {
    pub(crate) bringup: String,
    pub(crate) coord: String,
}

impl SharedConfigure {
    pub(crate) fn new(bringup: impl Into<String>, coord: impl Into<String>) -> Self {
        Self {
            bringup: bringup.into(),
            coord: coord.into(),
        }
    }

    /// `<bringup>:<coord>` -- the spelling the configure stamp and
    /// `coordinate.toml` record.
    pub(crate) fn id(&self) -> String {
        format!("{}:{}", self.bringup, self.coord)
    }

    /// The inverse of [`Self::id`]; `None` for anything else, so a malformed
    /// key never names some other configure's directory.
    pub(crate) fn parse(id: &str) -> Option<Self> {
        let (bringup, coord) = id.split_once(':')?;
        (!bringup.is_empty() && !coord.is_empty() && !coord.contains(':'))
            .then(|| Self::new(bringup, coord))
    }
}

/// Every image of `bringup` on the shared configure `coord`, out of EVERY
/// image the workspace declares -- the selection of this build never enters,
/// so the union an image is built against does not depend on which of its
/// siblings were asked for. `coord_of` is an image's cmake coordinate, `None`
/// for an image no cmake configure builds.
pub(crate) fn members_on_coordinate(
    images: Vec<CoordinateMember>,
    bringup: &str,
    coord: &str,
    coord_of: impl Fn(&CoordinateMember) -> Option<String>,
) -> Vec<CoordinateMember> {
    images
        .into_iter()
        .filter(|m| m.0 == bringup && coord_of(m).as_deref() == Some(coord))
        .collect()
}

/// The unions one plan composed, by shared configure: each is composed once
/// however many of its images the plan builds.
#[derive(Default)]
pub(crate) struct CoordinateUnions(std::collections::BTreeMap<SharedConfigure, Option<PathBuf>>);

impl CoordinateUnions {
    pub(crate) fn get_or_compose(
        &mut self,
        shared: &SharedConfigure,
        compose: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<PathBuf> {
        self.0.entry(shared.clone()).or_insert_with(compose).clone()
    }
}

/// Where stage 3.5 writes a shared cmake configure's resolve:
/// `build/<coord>/resolved/<bringup>_union/`, beside the root the configure is
/// generated from (phase-530 W3, RFC-0120 D6 case 3). One per
/// [`SharedConfigure`], whichever of its images is being built.
pub(crate) fn coordinate_resolve_dir(root: &Path, shared: &SharedConfigure) -> PathBuf {
    root.join("build")
        .join(&shared.coord)
        .join("resolved")
        .join(crate::resolve::dir_name_for(&shared.bringup, "union"))
}

/// The file in [`coordinate_resolve_dir`] naming the coordinate and the
/// images its union covers; `nros configure` records the coordinate's stamp
/// from it.
pub(crate) const COORDINATE_MEMBERS_NAME: &str = "coordinate.toml";

/// The coordinate and images [`resolve_coordinate`] last composed over.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CoordinateMembers {
    /// The [`SharedConfigure::id`].
    pub(crate) coordinate: String,
    /// Qualified `<bringup>:<id>`, sorted.
    pub(crate) images: Vec<String>,
}

/// Read [`COORDINATE_MEMBERS_NAME`] from `dir`, or `None`.
pub(crate) fn read_coordinate_members(dir: &Path) -> Option<CoordinateMembers> {
    let raw = std::fs::read_to_string(dir.join(COORDINATE_MEMBERS_NAME)).ok()?;
    toml::from_str(&raw).ok()
}

// GitHub #6760.
/// Each zenoh topic whose publishing image batches faster than a subscribing
/// image's ring keeps ([`crate::batch_burst::findings`]), as warning lines,
/// for the pairs that involve an image in `wanted` (bringup, image id). It
/// reads every image of those bringups, built or not, since the other side is
/// often another image. A topic is seen through the contract that wires it
/// (`topics.<t>.pub` / `sub`), which also states its rate. An image whose
/// model or knobs do not resolve is left out: building it reports that on its
/// own terms, and this check never stops a build.
fn batch_burst_warnings(
    root: &Path,
    bringups: &[(String, PathBuf, plan::ImageSet)],
    wanted: &BTreeSet<(String, String)>,
    stale: StaleModel,
) -> Vec<String> {
    use crate::{
        batch_burst::{ImageSide, findings},
        cmd::image_knobs::{KnobValue, resolve_image_knobs},
    };
    let mut out = Vec::new();
    for (bringup, bringup_dir, _) in bringups
        .iter()
        .filter(|(b, ..)| wanted.iter().any(|(w, _)| w == b))
    {
        let built = |id: &str| wanted.contains(&(bringup.clone(), id.to_string()));
        let system_path = bringup_dir.join("system.toml");
        let Ok(raw) = nros_system_include::read_to_string(&system_path) else {
            continue;
        };
        let Ok(sys) =
            toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
        else {
            continue;
        };
        let mut sides = Vec::new();
        for (b, bd, id, img) in plan::all_images(bringups) {
            if &b != bringup || img.rmw.as_deref().or(sys.system.stated_rmw()) != Some("zenoh") {
                continue;
            }
            let Ok((_, loaded)) = coordinate_member_model(&bd, &id, &img, stale) else {
                continue;
            };
            let Ok(knobs) =
                resolve_image_knobs(root, &system_path, &sys, &id, |n| std::env::var(n).ok())
            else {
                continue;
            };
            let int = |key: &str| match knobs.values.get(key).map(|k| &k.value) {
                Some(KnobValue::Int(v)) => u64::try_from(*v).ok(),
                _ => None,
            };
            let model = &loaded.model;
            let mut side = ImageSide {
                id: id.clone(),
                tx_batch: match knobs.values.get("zenoh.tx_batch").map(|k| &k.value) {
                    Some(KnobValue::Bool(v)) => Some(*v),
                    Some(KnobValue::Int(v)) => Some(*v != 0),
                    _ => None,
                },
                flush_ms: int("zenoh.tx_batch_flush_ms"),
                ring_depth: int("zenoh.subscriber_ring_depth"),
                ..Default::default()
            };
            for (topic, wiring) in &model.structure.topics {
                if !wiring.publishers.is_empty() {
                    side.publishes.insert(topic.clone());
                }
                if !wiring.subscribers.is_empty() {
                    side.subscribes.insert(topic.clone());
                }
                if let Some(r) = crate::entity_inventory::topic_publish_rate(model, topic, wiring) {
                    side.rates.insert(topic.clone(), r);
                }
            }
            sides.push(side);
        }
        let together = |a: &str, b: &str| {
            !sys.image_alternatives
                .values()
                .any(|g| g.iter().any(|m| m == a) && g.iter().any(|m| m == b))
        };
        out.extend(
            findings(&sides, together)
                .iter()
                .filter(|f| built(&f.publisher) || built(&f.subscriber))
                .map(|f| format!("`{bringup}`: {}", f.message())),
        );
    }
    out
}

/// One member's resolved model, through the door every resolve uses, and held
/// to the refusals `nros dev image entity-inventory` applies at its own door
/// (`check_model`): a model the configure would refuse composes nothing here.
fn coordinate_member_model(
    bringup_dir: &Path,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    stale: StaleModel,
) -> Result<(PathBuf, nros_orchestration_ir::overlay::LoadedModel), String> {
    let model_rel = crate::cmd::ws::image_model_rel(bringup_dir, image)
        .map_err(|e| format!("cannot resolve the launch: {e}"))?;
    let path = open_model(bringup_dir, &model_rel, stale).map_err(|e| match e {
        ModelDoor::Refused(r) => r.to_string(),
        ModelDoor::Unresolved(e) => format!("cannot resolve the SystemModel: {e}"),
    })?;
    let raw =
        std::fs::read_to_string(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
        .map_err(|e| format!("parsing {}: {e}", path.display()))?;
    crate::cmd::entity_inventory::check_model(&model)
        .map_err(|e| format!("model {}: {e:#}", path.display()))?;
    // Issue 2700 -- this precomposition is what the configure TAKES in place of
    // its own, so it reads what the configure's producers read. Issue 2702 --
    // the configure is the image's alone and builds with its own axes
    // (`-DNROS_FEATURE_IMAGE`), so the model is read for it.
    let model = nros_orchestration_ir::overlay::LoadedModel::with_overlay_beside(
        model,
        &path,
        Some(image_id),
    )?;
    Ok((path, model))
}

/// Stage 3.5 for a SHARED cmake configure -- phase-530 W3, RFC-0120 D6 case 3.
///
/// A cmake coordinate builds every image on it in one configure and links ONE
/// runtime into all of them, so the configure's entity producer composes the
/// union over every member's model (issue 1600's list). The per-image resolve
/// answers for one model, so the configure's first reader saw a different
/// answer from the one the producer then wrote, and the fixed point bought a
/// second pass. This composes the union the producer composes -- the same
/// registered population (the probe's rows for the packages the generated root
/// `add_subdirectory()`s), the same models, the same function
/// (`compose_image` for one, `fold_models_for_shared_runtime` for several, as
/// `nros dev image entity-inventory` chooses) -- and records its inputs, so the
/// producer takes it instead of recomposing (`nros_resolved_entity_take`).
///
/// Like [`resolve_image`] it never fails a build: anything it cannot compose is
/// a `resolved.toml` saying why, no projection, and the configure composes as
/// it did before. `None` only when the filesystem refused.
#[allow(clippy::too_many_arguments)]
fn resolve_coordinate(
    root: &Path,
    base_paths: &[PathBuf],
    shared: &SharedConfigure,
    members: &[CoordinateMember],
    registered_packages: &std::collections::BTreeMap<String, PathBuf>,
    lang: nros_lang::Language,
    ident: crate::resolve::ImageIdent,
    nano_ros_root: Option<&Path>,
    rx_cost: Option<crate::entity_inventory::RxFrameCost>,
    stale: StaleModel,
) -> Result<Option<PathBuf>> {
    let dir = coordinate_resolve_dir(root, shared);
    let coord = shared.id();
    let mut images: Vec<String> = members
        .iter()
        .map(|(b, _, id, _)| plan::qualified(b, id))
        .collect();
    images.sort();
    let composed = (|| -> Result<_, String> {
        let mut models = Vec::with_capacity(members.len());
        for (b, bd, id, img) in members {
            let (path, model) = coordinate_member_model(bd, id, img, stale)
                .map_err(|e| format!("`{}`: {e}", plan::qualified(b, id)))?;
            models.push((path, model));
        }
        let probe = metadata_probe_build_dir(root).join("nros-metadata.json");
        if !probe.is_file() {
            return Err(format!(
                "no metadata probe at {} (run `nros configure`)",
                probe.display()
            ));
        }
        let names: std::collections::BTreeSet<String> =
            registered_packages.keys().cloned().collect();
        // One bringup per shared configure: its members are that bringup's
        // images.
        let bringup_dir = members.first().map(|(_, bd, _, _)| bd.as_path());
        let registered = crate::cmd::entity_inventory::registered_from_probe(
            &probe,
            &names,
            Some((root, bringup_dir)),
        )
        .map_err(|e| format!("{e:#}"))?;
        let paths: Vec<PathBuf> = models.iter().map(|(p, _)| p.clone()).collect();
        let inputs = crate::resolve::EntityInputs::union(&registered, &paths, root, rx_cost);
        let inv = match models.as_slice() {
            [(path, model)] => crate::cmd::entity_inventory::compose_image(
                registered,
                &path.display().to_string(),
                model,
                Some(root),
                rx_cost,
                "nros build:  ",
            )
            .map_err(|e| format!("{e:#}"))?,
            _ => {
                let named: Vec<(String, nros_orchestration_ir::overlay::LoadedModel)> = models
                    .into_iter()
                    .map(|(p, m)| (p.display().to_string(), m))
                    .collect();
                let mut inv = crate::cmd::entity_inventory::fold_models_for_shared_runtime(
                    &registered,
                    &named,
                    Some(root),
                )
                .map_err(|e| format!("{e:#}"))?;
                if rx_cost.is_some() {
                    inv.set_board_rx_cost(rx_cost);
                }
                crate::sizing_descriptor::report_rx_arrival(&inv, "nros build:  ")
                    .map_err(|e| format!("{e:#}"))?;
                inv
            }
        };
        Ok((inv, inputs))
    })();
    let locations = image_locations(nano_ros_root, root);
    let written = match composed {
        Ok((inv, inputs)) => crate::resolve::write(&dir, ident, &inv, locations).and_then(|w| {
            crate::resolve::write_entity_inputs(&w, &dir, Some(&inputs), &inv)?;
            Ok(w)
        }),
        Err(reason) => write_unresolved(
            &dir,
            ident,
            format!("the {} image(s) on {coord}", members.len()),
            reason,
            locations,
        ),
    }
    .and_then(|w| {
        let body = toml::to_string(&CoordinateMembers {
            coordinate: coord.to_string(),
            images: images.clone(),
        })
        .map_err(std::io::Error::other)?;
        crate::atomic_file::atomic_write(&dir.join(COORDINATE_MEMBERS_NAME), &body)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(w)
    });
    match written {
        Err(e) => {
            eprintln!("nros build: warning: stage 3.5 could not write `{coord}`'s union: {e}");
            Ok(None)
        }
        Ok(w) => {
            // The message-bound seed, over the bound tables the metadata probe
            // generated for the configure's language and the interface closure
            // of every package the root adds -- the closure the configure's
            // `nros_find_interfaces()` calls register (phase-439 W6's seed, on
            // this road). Composed over the union's entity answer just written.
            let probe_codegen = probe_bound_tables(root, lang);
            let dirs: Vec<PathBuf> = registered_packages.values().cloned().collect();
            match crate::message_bound_knobs::write_west_seed(
                &dir,
                &probe_codegen,
                &dirs,
                crate::cmd::configure::interface_search_path_for(root, base_paths).as_deref(),
                crate::message_bound_knobs::SeedBasis::ClosureAllowed,
            ) {
                Ok(p) => eprintln!("nros build:   message bounds seeded → {}", p.display()),
                Err(nd) => {
                    crate::resolve::report_not_derived("message bounds not seeded", &coord, &nd)?
                }
            }
            match w.resolved.knobs() {
                Some(k) => eprintln!(
                    "nros build:   resolved {coord} (union of {} image(s)) → {} (max_cbs {}, \
                     nodes {}, digest {})",
                    images.len(),
                    w.toml_path.display(),
                    k.max_cbs,
                    k.max_nodes,
                    w.resolved.digest()
                ),
                None => eprintln!(
                    "nros build:   resolved {coord} (union of {} image(s)) → {} (entity counts \
                     not derived; the configure composes them)",
                    images.len(),
                    w.toml_path.display()
                ),
            }
            Ok(Some(dir))
        }
    }
}

/// The build-tree coordinate for an image — RFC-0070 R2's vocabulary
/// (platform, rmw), never a new ad-hoc suffix.
///
/// Used by the cmake root (W4). The cargo root cannot use it: cargo pins its
/// workspace manifest to the workspace root, so there is no per-coordinate
/// cargo root to name.
fn coordinate(platform: &str, image: &crate::orchestration::image::ImageBlock) -> String {
    match image.rmw.as_deref() {
        Some(rmw) => format!("{platform}-{rmw}"),
        None => platform.to_string(),
    }
}

/// The coordinate for a CMAKE root, which must also separate BOARDS.
///
/// A CMake workspace is one board per configure — CMake pins the compiler at
/// the first configure and will not swap it on reconfigure, which is issue
/// 0391's whole subject. `examples/workspaces/c` declares `freertos`
/// (mps2-an385-freertos, cross arm-none-eabi) and `freertos_posix`
/// (freertos-posix, host cc) on the SAME platform token, so a platform-only
/// coordinate put two toolchains in one `build/freertos-zenoh/` and whichever
/// configured first would poison the cache for the other.
///
/// Cargo needs no such split: it separates by `--target` inside one dir, and
/// widening its coordinate would rename every generated entry directory for no
/// gain. So this is the cmake driver's own rule, not a change to
/// [`coordinate`].
///
/// phase-481 W4 (RFC-0098 D12) — and CONFIGURATIONS. The configure builds
/// `nros-c` / `nros-cpp` once for every image on it, so an image whose
/// `[image.<id>] env` differs cannot share it: its knobs are compiled into
/// those builds. An image that states configuration gets a `-cfg<hash>` suffix
/// over [`image_config_digest`]; images whose resolved configuration is
/// identical — including the ones that state none, which keep exactly the
/// path they had — still share one configure.
///
/// phase-441 W6 — the bringup's own RMW config (`rmw/<backend>.<ext>`,
/// phase-206 W2) is such a fact too: `nros_bake_rmw_user_config` writes it
/// ONCE per configure and it compiles into the shared `nros_rmw_<backend>`,
/// so two bringups with different configs on one configure each got whichever
/// was baked last. `bringup_dir` is the image's bringup.
///
/// This is the configure's CONFIGURATION key. The build dir also names the
/// bringup: [`cmake_coordinate`].
fn cmake_configuration_key(
    platform: &str,
    image: &crate::orchestration::image::ImageBlock,
    bringup_dir: &Path,
) -> String {
    let base = coordinate(platform, image);
    let base = match image.board.as_deref() {
        Some(b) if b != platform => format!("{base}-{}", b.replace(['/', '.'], "-")),
        _ => base,
    };
    match image_config_digest(image, bringup_dir) {
        Some(d) => format!("{base}-cfg{d}"),
        None => base,
    }
}

/// The coordinate of a workspace image's cmake build dir: its
/// [`cmake_configuration_key`], then its BRINGUP (issue 2287).
///
/// The generated root a configure reads is per bringup: it carries
/// `nano_ros_workspace(SYSTEM <bringup>)`, which picks the capability axes the
/// C/C++ libraries build with, and only that bringup's entries, so the shared
/// runtime's sizing descriptor (RFC-0100 D12) covers that bringup's images. Two
/// bringups on one board used to take turns rewriting one dir, and every switch
/// recompiled the whole Rust runtime (22–32 s measured on
/// `examples/workspaces/c`). Each bringup now has its own dir and runtime. The
/// cost is one runtime build per bringup instead of one per configuration; a
/// user who keeps two bringups for one board (two launch files, two settings)
/// stops paying a rebuild on every switch. Ruled 2026-11-07: option 2.
///
/// The bringup is a ROS package name (`[a-z0-9_]`), so it needs no escaping
/// and cannot be mistaken for a coordinate's `-` separated parts.
fn cmake_coordinate(
    platform: &str,
    image: &crate::orchestration::image::ImageBlock,
    bringup: &str,
    image_id: &str,
    bringup_dir: &Path,
) -> String {
    format!(
        "{}-{bringup}-{image_id}",
        cmake_configuration_key(platform, image, bringup_dir)
    )
}

/// Issue 2343 — remove the cmake root a configuration had BEFORE issue 2287,
/// `build/<key>/`, once its bringup-keyed successor `current` is written.
///
/// A tree that outlives the rename (a CI runner's persistent fixture tree, a
/// developer's checkout) keeps the old root beside the new one, each holding
/// the entry's binary, and every reader that searches the roots finds two
/// (the entity census refused: "names a binary in 2 image roots"). Before
/// 2287 every bringup on one configuration shared the root, so whichever of
/// them builds first retires it.
///
/// Deletes only what it can positively identify, and never outside `build`:
///
/// - `key` is one plain path component, and `build/<key>` is a real directory
///   (not a symlink) other than `current`;
/// - its `CMakeLists.txt` is a regular file that opens with
///   a generated root's header
///   ([`is_generated_header`](crate::builder::cmake_root::is_generated_header),
///   this nros's or an older one's) and
///   names a bringup (`SYSTEM <b>`), which every workspace-image root carries
///   and a package-mode root (`build/<pkg>/`, no bringup) does not;
/// - the dir is not a CURRENT root: one whose single `IMAGES` id `<i>` and
///   bringup make its name end in `-<b>-<i>` (issue 2702). Both older layouts,
///   `<key>` and `<key>-<b>`, are retired.
///
/// What it removes is the root's own files: `cmake/`, the image-env file and
/// the `CMakeLists.txt` (last, so an interrupted retire is retried). The
/// directory itself goes only if that left it empty: a west build dir can sit
/// under the same name ([`west_build_dir`] uses the cargo [`coordinate`]).
/// Failures warn and the build goes on; the reader that sees two roots says so.
fn retire_legacy_cmake_root(build: &Path, key: &str, current: &Path) -> Option<PathBuf> {
    retire_cmake_root(build, key, current, None)
}

/// The image ids a bringup declares now (`[image.<id>]` in its `system.toml`),
/// or `None` when that cannot be read -- in which case nothing is retired as
/// an orphan, since an unread list cannot prove a root is one.
fn current_image_ids(bringup_dir: &Path) -> Option<Vec<String>> {
    let text = nros_system_include::read_to_string(bringup_dir.join("system.toml")).ok()?;
    let table: toml::Table = text.parse().ok()?;
    Some(table.get("image")?.as_table()?.keys().cloned().collect())
}

/// Issue 2702 -- retire every per-image root of `bringup` whose image the
/// bringup no longer declares (renamed or removed from its `system.toml`):
/// nothing else ever names it, and each holds a configure (~1.3 GB). Read
/// from the roots themselves (`SYSTEM`, the one `IMAGES` id), under the same
/// guards as [`retire_legacy_cmake_root`]; a root of another bringup, or of an
/// image still declared, stays.
fn retire_orphaned_image_roots(build: &Path, bringup: &str, bringup_dir: &Path, current: &Path) {
    let Some(ids) = current_image_ids(bringup_dir) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(build) else {
        return;
    };
    let marker = format!("-{bringup}-");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.contains(&marker) {
            retire_cmake_root(build, name, current, Some((bringup, &ids)));
        }
    }
}

/// [`retire_legacy_cmake_root`], and with `orphans_of = Some((bringup, ids))`
/// also a CURRENT-shaped root of `bringup` whose one image is not in `ids`.
fn retire_cmake_root(
    build: &Path,
    key: &str,
    current: &Path,
    orphans_of: Option<(&str, &[String])>,
) -> Option<PathBuf> {
    use std::path::Component;
    let mut parts = Path::new(key).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return None;
    }
    let legacy = build.join(key);
    if legacy == current
        || !std::fs::symlink_metadata(&legacy).is_ok_and(|m| m.file_type().is_dir())
    {
        return None;
    }
    let root_file = legacy.join("CMakeLists.txt");
    if !std::fs::symlink_metadata(&root_file).is_ok_and(|m| m.file_type().is_file()) {
        return None;
    }
    let body = std::fs::read_to_string(&root_file).ok()?;
    if !body
        .lines()
        .next()
        .is_some_and(crate::builder::cmake_root::is_generated_header)
    {
        return None;
    }
    let system = body.lines().find_map(|l| {
        let rest = l.trim_start().strip_prefix("SYSTEM")?;
        rest.starts_with([' ', '\t'])
            .then(|| rest.trim())
            .filter(|s| !s.is_empty())
    })?;
    // A CURRENT root names its bringup and its one image (issue 2702:
    // `<key>-<bringup>-<image>`), so a root whose name says so is some other
    // image's and stays. Every older layout goes: the configuration's
    // (`<key>`, before issue 2287) and the bringup's (`<key>-<bringup>`,
    // before issue 2702), each of which held a copy of every image's binary.
    let images: Vec<&str> = body
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("IMAGES"))
        .map(|r| r.split_whitespace().collect())
        .unwrap_or_default();
    if let [only] = images.as_slice()
        && key.ends_with(&format!("-{system}-{only}"))
    {
        // A root of an image its bringup no longer declares is an orphan, and
        // goes when the caller asked for its bringup's orphans.
        let orphan =
            orphans_of.is_some_and(|(b, ids)| b == system && !ids.iter().any(|i| i == only));
        if !orphan {
            return None;
        }
    } else if orphans_of.is_some() {
        // The orphan sweep retires per-image roots only; an older layout is
        // the per-image build's own retire to make.
        return None;
    }

    let remove = |p: &Path| -> std::io::Result<()> {
        match std::fs::symlink_metadata(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(m) if m.file_type().is_dir() => std::fs::remove_dir_all(p),
            Ok(_) => std::fs::remove_file(p),
        }
    };
    let shown = |p: &Path| {
        p.strip_prefix(build.parent().unwrap_or(build))
            .unwrap_or(p)
            .display()
            .to_string()
    };
    for p in [
        legacy.join("cmake"),
        legacy.join(crate::builder::cmake_root::IMAGE_ENV_FILE),
        root_file,
    ] {
        if let Err(e) = remove(&p) {
            eprintln!(
                "nros build: warning: cannot remove the stale old-layout build dir's `{}`: {e}",
                shown(&p)
            );
            return None;
        }
    }
    // Issue 2928 -- nros11 also wrote its shared configure's resolve INSIDE
    // the root (`resolved/<bringup>__union/`, `coordinate_resolve_dir`), so the
    // root was never empty and stayed. That resolve is the root's own when it
    // names the root's `SYSTEM`; anything else there is not, and keeps the dir.
    let resolved = legacy.join("resolved");
    if holds_only_own_union_resolve(&resolved, system)
        && let Err(e) = remove(&resolved)
    {
        eprintln!(
            "nros build: warning: cannot remove the stale old-layout build dir's `{}`: {e}",
            shown(&resolved)
        );
    }
    // Only if empty: anything else under this name is not the root's.
    let _ = std::fs::remove_dir(&legacy);
    eprintln!(
        "nros build: removed the stale old-layout build dir {}/ (cmake roots are per \
         image now, at {}/; the old one held a second copy of each entry's binary)",
        shown(&legacy),
        shown(current)
    );
    Some(legacy)
}

/// Issue 2928 -- does `resolved` (a retired root's `resolved/`) hold nothing
/// but the root's own shared-configure resolve? True only for a real directory
/// whose every entry is a real directory named `<system>__union`
/// ([`crate::resolve::dir_name_for`], as [`coordinate_resolve_dir`] spells it)
/// holding regular files alone. Anything else (another bringup's resolve, a
/// symlink, a nested dir, an unreadable entry) is not provably the root's.
fn holds_only_own_union_resolve(resolved: &Path, system: &str) -> bool {
    if !std::fs::symlink_metadata(resolved).is_ok_and(|m| m.file_type().is_dir()) {
        return false;
    }
    let own = crate::resolve::dir_name_for(system, "union");
    let Ok(entries) = std::fs::read_dir(resolved) else {
        return false;
    };
    entries.into_iter().all(|e| {
        let Ok(e) = e else {
            return false;
        };
        if e.file_name().to_str() != Some(own.as_str()) || !e.file_type().is_ok_and(|t| t.is_dir())
        {
            return false;
        }
        std::fs::read_dir(e.path()).is_ok_and(|files| {
            files
                .into_iter()
                .all(|f| f.is_ok_and(|f| f.file_type().is_ok_and(|t| t.is_file())))
        })
    })
}

/// [`ResolvedBuild::cmake_build_dir`] for a workspace image: its cmake binary
/// dir when the driver is cmake, else `None`.
fn cmake_build_dir_for(
    driver: Driver,
    platform: &str,
    image: &crate::orchestration::image::ImageBlock,
    bringup: &str,
    image_id: &str,
    bringup_dir: &Path,
) -> Option<String> {
    matches!(driver, Driver::CMake).then(|| {
        format!(
            "build/{}/cmake",
            cmake_coordinate(platform, image, bringup, image_id, bringup_dir)
        )
    })
}

/// The rows a workspace cmake configure hands every cargo command it spawns
/// (the issue-1712 carrier, `NanoRosImageEnv.cmake`): the image's
/// [`crate::cmd::leaf_settings::image_block_layers_over`] over its board's
/// knob rung (issue 2194; the board-only keys, a typed one rides
/// `NROS_BOARD_TOML` as on the leaf road), plus the zenoh-pico links the
/// bringup's RMW file dials (issue 2096), which this road bakes through
/// `--rmw-config` rather than the settings text the cargo road carries.
fn cmake_image_rows(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    nano_ros_root: Option<&Path>,
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    bringup_dir: &Path,
    pkg: Option<&crate::knob_catalog::Catalog>,
) -> Result<std::collections::BTreeMap<String, String>> {
    let board = image.board.as_deref().unwrap_or_default();
    let linked = crate::knob_catalog::linked_owners(
        image.rmw.as_deref(),
        Some(board),
        Some(descriptor.platform.kebab()),
        nano_ros_root,
    );
    let board_rung = crate::cmd::leaf_settings::board_rung_of(
        descriptor,
        nano_ros_root,
        board,
        crate::cmd::leaf_settings::BoardRungCarries::BoardOnly,
        crate::cmd::leaf_settings::BoardPackages {
            catalog: pkg,
            linked: &linked,
        },
    )?;
    crate::cmd::leaf_settings::refuse_off_platform_knobs(
        image_id,
        image.knobs.0.keys(),
        descriptor.platform.kebab(),
    )?;
    let mut rows = crate::cmd::leaf_settings::image_block_layers_over(
        Some(image_id),
        image,
        &board_rung,
        pkg,
    )?;
    crate::cmd::leaf_settings::session_link_build_implications(
        crate::orchestration::rmw_config::session_text(bringup_dir, image_id)
            .map_err(|e| eyre::eyre!("{e}"))?
            .as_deref(),
        &mut rows,
    )?;
    Ok(rows)
}

/// A short, stable digest of an image's resolved configuration
/// ([`crate::cmd::leaf_settings::image_block_layers`]), or `None` when it
/// states none. Keyed on the ROWS, never on their spelling in `system.toml`,
/// so reordering or re-quoting a table does not move the build directory.
/// Deploy keys (`ip`, `locator`, `domain_id`) are deliberately NOT in it: they
/// reach each image's own generated entry, never the shared runtime builds.
///
/// The bringup's RMW config file, when it ships one for the image's backend,
/// is one more row, keyed on its CONTENT: two bringups with the same bytes
/// still share a configure, and editing the file moves the directory the same
/// way editing a knob does.
fn image_config_digest(
    image: &crate::orchestration::image::ImageBlock,
    bringup_dir: &Path,
) -> Option<String> {
    use sha2::{Digest as _, Sha256};
    // A retired `[image] env` key is refused where the rows are WRITTEN (the
    // cmake road's image-env file); the coordinate only needs a stable name.
    // phase-581 W3 -- an out-of-tree package's knob is in the catalog the
    // workspace's configure wrote, read for this bringup's workspace.
    let pkg = crate::knob_catalog::load_written_for(bringup_dir);
    let mut rows = crate::cmd::leaf_settings::image_block_layers(None, image, pkg.as_ref()).ok()?;
    // GitHub #3899 (issue 2593) -- the profile picks the build type every
    // library in this configure compiles with, so two profiles of one image
    // must not share a configure.
    if let Some(p) = image.profile.as_deref() {
        rows.insert("profile".to_string(), p.to_string());
    }
    if let Some(cfg) = rmw_user_config_file(bringup_dir, image.rmw.as_deref())
        && let Ok(body) = std::fs::read_to_string(&cfg)
    {
        rows.insert("rmw-user-config".to_string(), body);
    }
    if rows.is_empty() {
        return None;
    }
    let mut h = Sha256::new();
    for (k, v) in &rows {
        h.update(k.as_bytes());
        h.update([0u8]);
        h.update(v.as_bytes());
        h.update([0xffu8]);
    }
    Some(format!("{:x}", h.finalize())[..10].to_string())
}

/// The bringup's own RMW config for `rmw` — the file its backend's descriptor
/// names (`[rmw.config] file`, RFC-0109 D8) — when that file exists.
fn rmw_user_config_file(bringup_dir: &Path, rmw: Option<&str>) -> Option<PathBuf> {
    crate::orchestration::rmw_config::find(bringup_dir, rmw)
}

/// Where `nros build` GENERATES an image's entry package:
/// `build/<coordinate>/<image_id>_entry`.
///
/// ONE spelling (issue 1582). Three sites computed it inline — the cargo
/// root's manifest dir, the dependency-path base and the write — and none of
/// them carries the BRINGUP. That is deliberate and is not the defect: the
/// path is user-facing (`build/posix-zenoh/linux_entry/target/debug/…` is in
/// the book) and an image id is what a user names. The defect was that
/// nothing stopped two bringups from both generating `[image.zephyr]` into it:
/// see [`generated_output_collisions`].
/// phase-569 W3 — what [`sizing_descriptor_at`] needs to name an image's
/// descriptor.
struct SizingAt<'a> {
    driver: Driver,
    root: &'a Path,
    platform: &'a str,
    image: &'a crate::orchestration::image::ImageBlock,
    bringup: &'a str,
    bringup_dir: &'a Path,
    image_id: &'a str,
    /// The entry package (`nano_ros_entry()`'s target name).
    entry: &'a str,
    /// A Zephyr image with only Rust components (the zephyr-lang-rust lane).
    rust_only: bool,
    /// The resolve dir stage 3.5 wrote, when it ran.
    resolved_dir: Option<&'a Path>,
    /// The planned output, when the plan got that far.
    output: Option<&'a crate::cmd::build_next::BuildOutput>,
}

/// phase-569 W3 — where an image's sizing descriptor lands, from the directory
/// each road's writer is handed: the generated entry dir (cargo,
/// [`write_image_descriptor`]), the resolve dir (a Zephyr Rust image), or the
/// CMake binary dir with the entry target's name (cmake and Zephyr C/C++,
/// `nano_ros_entry()`). A query has written neither the resolve dir nor an
/// output, so those come from the rules that spell them.
fn sizing_descriptor_at(a: &SizingAt<'_>) -> Option<PathBuf> {
    let (dir, entry) = match a.driver {
        Driver::Cargo => (
            generated_entry_dir(a.root, a.platform, a.image, a.image_id),
            a.image_id,
        ),
        Driver::West if a.rust_only => (
            a.resolved_dir.map_or_else(
                || {
                    a.root
                        .join("build")
                        .join(crate::resolve::dir_name_for(a.bringup, a.image_id))
                },
                Path::to_path_buf,
            ),
            a.image_id,
        ),
        Driver::West => (
            match a.output {
                Some(crate::cmd::build_next::BuildOutput::West { build_dir, .. }) => {
                    build_dir.clone()?
                }
                _ => west_build_dir(a.root, a.platform, a.image, a.bringup, a.image_id),
            },
            a.entry,
        ),
        Driver::CMake => (
            a.root.join(cmake_build_dir_for(
                a.driver,
                a.platform,
                a.image,
                a.bringup,
                a.image_id,
                a.bringup_dir,
            )?),
            a.entry,
        ),
    };
    Some(nros_sizing_descriptor::descriptor_path(&dir, entry))
}

fn generated_entry_dir(
    root: &Path,
    platform: &str,
    image: &crate::orchestration::image::ImageBlock,
    image_id: &str,
) -> PathBuf {
    root.join("build")
        .join(coordinate(platform, image))
        .join(crate::builder::entry::package_name(image_id))
}

/// Issue 1669 -- where `nros build` points `west build -d` for an image:
/// `build/<coordinate>/<bringup>__<image_id>_west`, beside the generated
/// application. Keyed on the BRINGUP as well as the id, because two bringups
/// may declare one image id over one hand-written application (`realtime-c`,
/// legal -- [`generated_outputs`] claims nothing for it): the application is
/// shared, the build tree must not be. The `<bringup>__<image>` spelling is
/// the one `build/<bringup>__<image>/resolved.toml` already uses. So no two
/// images share a Zephyr build tree and none lands in `build/` itself. ONE
/// spelling.
pub(crate) fn west_build_dir(
    root: &Path,
    platform: &str,
    image: &crate::orchestration::image::ImageBlock,
    bringup: &str,
    image_id: &str,
) -> PathBuf {
    root.join("build")
        .join(coordinate(platform, image))
        .join(format!("{bringup}__{image_id}_west"))
}

/// Issue 2916 -- whether the user's west options already ask for a pristine
/// build (`-p`, `-p always`, `-palways`, `--pristine[=always]`), which rebuilds
/// the dir and so clears another tree's cache by itself. `auto` and `never`
/// do not: west's `auto` looks at the application source, not at Zephyr.
pub(crate) fn west_extra_pristine_always(west_extra: &[String]) -> bool {
    let mut it = west_extra.iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-p" | "--pristine" => match it.peek().map(|v| v.as_str()) {
                Some("auto") | Some("never") => {}
                _ => return true,
            },
            "-palways" | "--pristine=always" => return true,
            _ => {}
        }
    }
    false
}

/// Issue 2916 -- the Zephyr tree `build_dir` was configured against, when it
/// is NOT `zephyr_base`. Read from the cache's `ZEPHYR_BASE:PATH=` line and
/// compared by canonical path, so two spellings of one tree agree. No cache,
/// no such line, or an unresolvable path answers `None`: a dir nothing
/// configured has no other tree to keep.
/// Issue 3050 -- the application a west build dir was configured for, when it
/// is not `app` (its cached `APPLICATION_SOURCE_DIR`); `None` for a dir with
/// no cache, or one configured for `app`.
pub(crate) fn west_cache_other_application(
    build_dir: &std::path::Path,
    app: &std::path::Path,
) -> Option<PathBuf> {
    let cache = std::fs::read_to_string(build_dir.join("CMakeCache.txt")).ok()?;
    let entry = |name: &str| {
        cache.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.split_once(':').map_or(k, |(n, _)| n) == name).then(|| v.trim())
        })
    };
    // #6000 -- a sysbuild build dir's own cache names sysbuild's template as
    // its `APPLICATION_SOURCE_DIR`; the application is its `APP_DIR`. Reading
    // the former made every sysbuild build look configured for another
    // application, so each `nros run` rebuilt it from scratch.
    let cached = entry("APP_DIR").or_else(|| entry("APPLICATION_SOURCE_DIR"))?;
    if cached.is_empty() {
        return None;
    }
    let cached = PathBuf::from(cached);
    let same = match (cached.canonicalize(), app.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => cached == app,
    };
    (!same).then_some(cached)
}

pub(crate) fn west_cache_other_zephyr_base(
    build_dir: &std::path::Path,
    zephyr_base: &std::path::Path,
) -> Option<PathBuf> {
    let cache = std::fs::read_to_string(build_dir.join("CMakeCache.txt")).ok()?;
    let cached = cache.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.split_once(':').map_or(k, |(n, _)| n) == "ZEPHYR_BASE").then(|| v.trim())
    })?;
    if cached.is_empty() {
        return None;
    }
    let cached = PathBuf::from(cached);
    let same = match (cached.canonicalize(), zephyr_base.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => cached == zephyr_base,
    };
    (!same).then_some(cached)
}

/// GitHub #6837 -- whether a build dir's cached Zephyr tree `cached` is the
/// same Zephyr LINE as `current` (both `zephyr/VERSION` files name the same
/// major.minor), or is gone. Such a dir is rebuilt for `current` rather than
/// refused: it is a private copy of the shared workspace, or the shared one,
/// and only a different line is the mix issue 2916 refuses.
pub(crate) fn same_zephyr_line_or_gone(
    cached: &std::path::Path,
    current: &std::path::Path,
) -> bool {
    fn line(z: &std::path::Path) -> Option<(String, String)> {
        let text = std::fs::read_to_string(z.join("VERSION")).ok()?;
        let field = |k: &str| {
            text.lines().find_map(|l| {
                let (n, v) = l.split_once('=')?;
                (n.trim() == k).then(|| v.trim().to_string())
            })
        };
        Some((field("VERSION_MAJOR")?, field("VERSION_MINOR")?))
    }
    if !cached.exists() {
        return true;
    }
    match (line(cached), line(current)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Whether a west application's own `CMakeLists.txt` layers its board package
/// itself (`nano_ros_use_board(<board>)`), in which case `nros build` must not
/// pass the same files again (issue 2177). A comment naming the function does
/// not count; an unreadable file reads as "does not call it".
fn calls_nano_ros_use_board(app: &std::path::Path) -> bool {
    std::fs::read_to_string(app.join("CMakeLists.txt"))
        .map(|text| {
            text.lines().any(|line| {
                let code = line.split('#').next().unwrap_or("");
                code.contains("nano_ros_use_board(")
            })
        })
        .unwrap_or(false)
}

/// Does the passthrough already name west's build dir (`-d <dir>`,
/// `--build-dir <dir>`, `-d<dir>`, `--build-dir=<dir>`)? Then it wins.
fn names_west_build_dir(west_extra: &[String]) -> bool {
    west_extra.iter().any(|a| {
        a == "-d"
            || a == "--build-dir"
            || a.starts_with("--build-dir=")
            || (a.starts_with("-d") && a.len() > 2 && !a.starts_with("--"))
    })
}

/// RFC-0071 D19 — the OWNED entry an image builds, if it has one: the package
/// `[image.<id>] entry` names (by package name or directory, as the west road
/// has always read it), or else a hand-written `src/<id>_entry`. Either
/// suppresses generation. ONE resolver, so the roads cannot disagree about
/// which package an image builds.
///
/// A named entry that is no package under `src/` is an error naming the image:
/// falling back to a generated entry would build a different program than the
/// one the image names.
/// phase-583 W2/W3 (RFC-0071 D20) -- the `(pkg, exec)` of every node the
/// bringup's launch file starts for `image`, read from its resolved
/// SystemModel. `None` when there is no resolved model to read.
pub(crate) fn launched_nodes(
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
) -> Option<Vec<(Option<String>, Option<String>)>> {
    use crate::orchestration::model_location;
    let rel = crate::cmd::ws::image_model_rel(bringup_dir, image).ok()?;
    let raw =
        std::fs::read_to_string(model_location::resolve_model_path(bringup_dir, &rel)).ok()?;
    let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw).ok()?;
    Some(
        model
            .structure
            .nodes
            .values()
            .map(|n| (n.pkg.clone(), n.exec.clone()))
            .collect(),
    )
}

/// phase-583 W2 (RFC-0071 D20) -- the program the bringup's launch file names
/// for the owned entry `entry`: the `exec` of its nodes whose `pkg` is the
/// entry, when they agree on one. `None` with no resolved model, no such node,
/// or nodes naming different programs (then the run must say which).
pub(crate) fn launch_exec_for(
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
    entry: &str,
) -> Option<String> {
    let nodes = launched_nodes(bringup_dir, image)?;
    let execs: std::collections::BTreeSet<&str> = nodes
        .iter()
        .filter(|(pkg, _)| pkg.as_deref() == Some(entry))
        .filter_map(|(_, exec)| exec.as_deref())
        .collect();
    match execs.len() {
        1 => execs.into_iter().next().map(str::to_string),
        _ => None,
    }
}

/// phase-583 W3 (RFC-0071 D20) -- a bringup whose images all build OWNED
/// entries may carry a launch file, but only to choose which of an entry's
/// programs runs. `Ok(true)` when it has one and every node it starts is an
/// owned entry's program (so the configure has nothing to plan); `Ok(false)`
/// when there is no resolved launch to read. A node from any other package is
/// refused: nothing in such a configure would build or start it.
fn launch_only_chooses_programs(
    bringup: &str,
    bringup_dir: &Path,
    image: &crate::orchestration::image::ImageBlock,
    owned_entries: &std::collections::BTreeSet<String>,
) -> Result<bool> {
    let Some(nodes) = launched_nodes(bringup_dir, image) else {
        return Ok(false);
    };
    let foreign: std::collections::BTreeSet<String> = nodes
        .iter()
        .filter_map(|(pkg, _)| pkg.clone())
        .filter(|p| !owned_entries.contains(p))
        .collect();
    if !foreign.is_empty() {
        eyre::bail!(
            "bringup `{bringup}`: its images all run an owned entry ({}), so its launch file \
             can only choose which of their programs runs, but it starts nodes from {}. Name \
             only {} in its `<node pkg=…>`, or give those nodes an image of their own whose \
             entry is generated.",
            owned_entries
                .iter()
                .map(|e| format!("`{e}`"))
                .collect::<Vec<_>>()
                .join(", "),
            foreign
                .iter()
                .map(|e| format!("`{e}`"))
                .collect::<Vec<_>>()
                .join(", "),
            if owned_entries.len() == 1 {
                "that package"
            } else {
                "those packages"
            },
        );
    }
    Ok(true)
}

/// The owned entry package of `image`: the package its `entry` names, else a
/// hand-written `<image_id>_entry`, looked up under the workspace's package
/// roots ([`crate::cmd::ws::package_roots`]: `<root>/src` and `package_paths`,
/// or exactly the `--base-paths` roots). `None` when the image names no entry
/// and has no hand-written one.
pub(crate) fn owned_entry_dir(
    root: &Path,
    base_paths: &[PathBuf],
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
) -> Result<Option<PathBuf>> {
    let has_build_file =
        |d: &Path| d.join("Cargo.toml").is_file() || d.join("CMakeLists.txt").is_file();
    let roots = crate::cmd::ws::package_root_dirs(root, base_paths, &root.join("src"))?; // source-root: resolver-home
    if let Some(name) = image.entry.as_deref() {
        for r in &roots {
            let direct = r.join(name);
            if has_build_file(&direct) {
                return Ok(Some(direct));
            }
            if let Some(d) = find_package_named(r, name, 4) {
                return Ok(Some(d));
            }
        }
        let under = if roots.is_empty() {
            root.join("src").display().to_string() // source-root: message
        } else {
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        eyre::bail!(
            "[image.{image_id}] names entry `{name}`, which is no package under {under} \
             (looked for a directory or a `Cargo.toml` / `package.xml` name of that \
             spelling)",
        );
    }
    hand_written_entry_dir(root, base_paths, image_id)
}

/// The hand-written `<image_id>_entry` package (RFC-0065 D13): the first
/// workspace package root ([`crate::cmd::ws::package_root_dirs`], `<root>/src`
/// without `--base-paths`) whose `<image_id>_entry` carries a `Cargo.toml` or a
/// `CMakeLists.txt`. One lookup for every "a hand-written entry suppresses
/// generation" reader (issue 3121), never `root.join("src")` by hand.
pub(crate) fn hand_written_entry_dir(
    root: &Path,
    base_paths: &[PathBuf],
    image_id: &str,
) -> Result<Option<PathBuf>> {
    let entry = crate::builder::entry::package_name(image_id);
    Ok(
        crate::cmd::ws::package_root_dirs(root, base_paths, &root.join("src"))? // source-root: resolver-home
            .into_iter()
            .map(|r| r.join(&entry))
            .find(|d| d.join("Cargo.toml").is_file() || d.join("CMakeLists.txt").is_file()),
    )
}

/// A directory under `dir` (at most `depth` levels down, skipping build
/// output) that is a package named `name`: by its directory name, its
/// `Cargo.toml` `[package] name` or its `package.xml` `<name>`.
fn find_package_named(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| {
            // Build output by the one predicate (Cargo-walk form: an entry
            // may be a crate named `metadata`), plus colcon's install trees.
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                !(n.starts_with('.')
                    || matches!(n, "install" | "log")
                    || crate::build_output::is_cargo_walk_output_dir(n))
            })
        })
        .collect();
    subdirs.sort();
    for d in &subdirs {
        let cargo_name = std::fs::read_to_string(d.join("Cargo.toml"))
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| {
                t.get("package")
                    .and_then(|p| p.get("name"))
                    .and_then(|n| n.as_str())
                    .map(str::to_string)
            });
        let is_build_pkg = d.join("Cargo.toml").is_file() || d.join("CMakeLists.txt").is_file();
        let xml_names = std::fs::read_to_string(d.join("package.xml"))
            .is_ok_and(|x| x.contains(&format!("<name>{name}</name>")));
        if is_build_pkg
            && (d.file_name().and_then(|n| n.to_str()) == Some(name)
                || cargo_name.as_deref() == Some(name)
                || xml_names)
        {
            return Some(d.clone());
        }
    }
    if depth == 0 {
        return None;
    }
    subdirs
        .iter()
        .find_map(|d| find_package_named(d, name, depth - 1))
}

/// Every path an image's build GENERATES that is keyed on its image id,
/// workspace-relative — or nothing, when a hand-written application suppresses
/// generation.
///
/// Issue 1582. Each of these is keyed on the image ID and not on the bringup,
/// so the id is a WORKSPACE-wide name for them even though RFC-0065 F7 lets
/// several bringups declare it (`plan::pick_one` rightly refuses to CHOOSE
/// between them). Two bringups generating the same one write one directory,
/// last writer wins: `realtime-rust`'s `demo_bringup` and `derived_bringup`
/// both declared `[image.zephyr]`, both west leaves configured
/// `APPLICATION_SOURCE_DIR = …/build/zephyr-zenoh/zephyr_entry`, and the
/// authored-sched-task image booted `derived-telem_node`.
///
/// The predicate is the build's own, per road:
///
/// * a hand-written `<id>_entry` under a package root (`src/`, or the
///   `--base-paths` roots; [`hand_written_entry_dir`]) with either build
///   file suppresses generation on every road (`generate_entry`, and the cmake root's
///   "contributes nothing");
/// * on the west road an `[image.<id>] entry` names the application, and
///   `generate_entry` is never called;
/// * cargo and west write the entry package (it has no selection package
///   since RFC-0071 D13);
///   cmake emits a target of that name into the root at `build/<cmake-coord>/`.
#[allow(clippy::too_many_arguments)]
fn generated_outputs(
    root: &Path,
    base_paths: &[PathBuf],
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    platform: &str,
    driver: Driver,
    bringup: &str,
    bringup_dir: &Path,
) -> Vec<PathBuf> {
    let pkg = crate::builder::entry::package_name(image_id);
    // The build's own lookup (issue 3121): a hand-written `<id>_entry` under
    // any package root. A root set that cannot be read finds none here; the
    // build refuses that workspace in its own words.
    if matches!(
        hand_written_entry_dir(root, base_paths, image_id),
        Ok(Some(_))
    ) {
        return Vec::new();
    }
    let rel = |p: PathBuf| p.strip_prefix(root).map(Path::to_path_buf).unwrap_or(p);
    match driver {
        Driver::West if image.entry.is_some() => Vec::new(),
        // RFC-0071 D19 — on the cargo and CMake roads a named owned entry
        // that resolves suppresses generation too; one that does not resolve
        // fails the image's own build, and claims the generated path
        // meanwhile.
        Driver::Cargo | Driver::CMake
            if matches!(
                owned_entry_dir(root, base_paths, image_id, image),
                Ok(Some(_))
            ) =>
        {
            Vec::new()
        }
        Driver::Cargo | Driver::West => {
            vec![rel(generated_entry_dir(root, platform, image, image_id))]
        }
        Driver::CMake => vec![
            PathBuf::from("build")
                .join(cmake_coordinate(
                    platform,
                    image,
                    bringup,
                    image_id,
                    bringup_dir,
                ))
                .join(format!("<target {pkg}>")),
        ],
    }
}

/// Group `(qualified image, its generated outputs)` by output, keeping only
/// the outputs more than one image claims. Ordered, so the refusal is stable.
fn generated_output_collisions(claims: &[(String, Vec<PathBuf>)]) -> Vec<(PathBuf, Vec<String>)> {
    let mut by_path: std::collections::BTreeMap<PathBuf, Vec<String>> =
        std::collections::BTreeMap::new();
    for (qual, outs) in claims {
        for o in outs {
            let v = by_path.entry(o.clone()).or_default();
            if !v.contains(qual) {
                v.push(qual.clone());
            }
        }
    }
    by_path
        .into_iter()
        .filter(|(_, q)| q.len() > 1)
        .map(|(p, mut q)| {
            q.sort();
            (p, q)
        })
        .collect()
}

/// The refusal text for [`generated_output_collisions`], or `None`.
fn generated_output_collision_message(collisions: &[(PathBuf, Vec<String>)]) -> Option<String> {
    if collisions.is_empty() {
        return None;
    }
    let lines: Vec<String> = collisions
        .iter()
        .map(|(p, q)| format!("  {}  <-  {}", p.display(), q.join(", ")))
        .collect();
    Some(format!(
        // See issue 1582.
        "two images in this workspace would GENERATE the same output:\n\n{}\n\n  \
         A generated entry, its selection facade and its cmake target are keyed on the \
         image ID, not the bringup, so the second build overwrites the first and each \
         image then carries whichever was written last. Give one of them a distinct id \
         (`[image.<id>]` in its bringup's system.toml), or a hand-written application.",
        lines.join("\n")
    ))
}

/// The west APPLICATION for an image — the entry package, not the bringup.
///
/// issue 0892. The bringup is `launch/ package.xml system.toml`; it has no
/// `CMakeLists.txt`, so `west build <bringup>` cannot work. The application is
/// the framework entry package for this image's board — the one thing in the
/// workspace that IS a Zephyr app, with `find_package(Zephyr)`, `prj.conf` and
/// its RMW overlays.
///
/// Matched by BOARD, through the same `[package.metadata.nros.entry] deploy`
/// resolution `framework_entry_dirs` uses, so a workspace with several zephyr
/// entries (`zephyr_entry`, `zephyr_entry_robot1`) picks the one whose deploy
/// resolves to the board the image asked for.
///
/// `None` when no entry claims the board: the caller then keeps its previous
/// target, and the failure is west's own "not an application", which names the
/// directory. Inventing an application here would be worse — RFC-0065 D5 is
/// explicit that a framework entry's authored Kconfig is not derivable.
/// The workspace package that IS the framework application for `image_id`.
///
/// Two ways a package says it serves a deploy target, and BOTH are load-bearing
/// because the two languages declare it in different files:
///
/// * Rust — the bringup image that claims the entry (`entry = "<pkg>"`, or the
///   `<id>_entry` name) — `leaf_system::for_entry`, phase-445 W5; before that,
///   `[package.metadata.nros.entry] deploy = "zephyr"` in `Cargo.toml`
/// * C/C++ — `nano_ros_add_executable(... DEPLOY zephyr)` in `CMakeLists.txt`
///
/// Reading only the Rust one was a silent Rust-only restriction: the C, C++,
/// mixed, realtime-c and realtime-cpp workspaces all have a `zephyr_entry`
/// declaring `DEPLOY zephyr`, none of them has a `Cargo.toml` for it, so all
/// five fell through to the bringup directory. That fallback is a real
/// directory, so nothing errored — west was simply pointed at the wrong place,
/// and the first thing to notice was a conf fragment "not found" in two paths
/// that were the same path twice.
///
/// Ambiguity is an ERROR, not a first match: whichever one a scan returns
/// first is right half the time and silently wrong the other half, so this
/// refuses until the image names its application (`entry = "..."`).
///
/// Two packages collide here whenever they declare the same `DEPLOY` token,
/// because a token resolves to a BOARD and that is all this compares. Note
/// what that means for a Zephyr entry, measured under issue 1517: `DEPLOY`
/// names the PLATFORM (`zephyr`) — `NanoRosEntry.cmake`'s link gate compares
/// it against `NROS_PLATFORM` — while the board the application really
/// targets is chosen by `nano_ros_use_board(<board>)` inside its own
/// CMakeLists, which this does not read. So for a Zephyr image on any board
/// but the `zephyr` descriptor's own, the derivation finds ZERO candidates
/// rather than too many, and the image must still name its entry.
/// `realtime-cpp`'s `[image.fvp]` was that case (and before that the
/// ambiguity case, its `board` misread as `native_sim/native/64` making
/// `fvp_entry` and `zephyr_entry` both match) until issue 1288 deleted its
/// hand-written application.
/// RFC-0065 D5 amendment — `before_boot` is a `nros::main!` argument, so it
/// has a home only in a Rust entry. A C/C++ generated entry is a
/// `nano_ros_entry(...)` TU with no such hook yet; refusing names the image
/// rather than dropping the step silently.
/// Issue 2409 — the refusal for a workspace image whose ROS edition is not
/// the one the workspace generated its messages for, or `None` when they agree
/// (or either is unknown: no sync yet, or an edition the build refuses on its
/// own terms).
///
/// A workspace generates its message crates once, for one edition
/// (`ws::resolve_sync_edition`), and every image path-depends on them. A leaf
/// regenerated per image; a workspace cannot, so an image of another edition
/// belongs in a workspace of its own.
fn workspace_edition_mismatch(
    qual: &str,
    image_edition: Option<&str>,
    generated: Option<rosidl_codegen::RosEdition>,
) -> Option<String> {
    let want = image_edition.and_then(rosidl_codegen::RosEdition::parse)?;
    let have = generated?;
    (want != have).then(|| {
        // Issue 2409 (this refusal); issue 2260 (the silent no-delivery it prevents).
        format!(
            "`{qual}` builds for ROS {want}, and this workspace's messages were generated for \
             ROS {have}.\n  A workspace generates its messages for one edition, so an image of \
             another edition would advertise {want}'s keyexpr over {have}'s type hashes, which \
             a peer drops without an error. Move the image into a workspace whose \
             `[system] ros_edition` is {want}.",
            want = want.as_str(),
            have = have.as_str(),
        )
    })
}

/// RFC-0121 D9 — a C/C++ entry has no cargo dependency line to carry a
/// node feature on, so the key is refused by name rather than dropped.
fn features_not_on_c_road(image_id: &str) -> eyre::Report {
    eyre::eyre!(
        "`[image.{image_id}] node_features` turns on cargo features of the image's Rust node \
         packages, and this image's entry is C/C++ (its package graph holds a C/C++ \
         package), which has no cargo dependency line to carry them. Select the \
         configuration through the image's `env` or a CMake option instead."
    )
}

/// RFC-0121 D9 — `[image.<id>] node_features` per node package, from each node's
/// own `Cargo.toml` `[features]` table.
fn image_node_features(
    image_id: &str,
    features: &[String],
    nodes: &[(String, PathBuf)],
) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
    if features.is_empty() {
        return Ok(Default::default());
    }
    let declared: Vec<(String, Vec<String>)> = nodes
        .iter()
        .map(|(name, dir)| {
            let feats = std::fs::read_to_string(dir.join("Cargo.toml"))
                .ok()
                .and_then(|t| t.parse::<toml::Table>().ok())
                .and_then(|t| t.get("features").and_then(|f| f.as_table()).cloned())
                .map(|f| f.keys().cloned().collect())
                .unwrap_or_default();
            (name.clone(), feats)
        })
        .collect();
    let per = crate::orchestration::image::resolve_image_features(image_id, features, &declared)
        .map_err(|e| eyre::eyre!("{e}"))?;
    Ok(nodes
        .iter()
        .map(|(n, _)| n.clone())
        .zip(per)
        .filter(|(_, f)| !f.is_empty())
        .collect())
}

fn before_boot_not_on_c_road(image_id: &str) -> eyre::Report {
    eyre::eyre!(
        "`[image.{image_id}] before_boot` applies to a Rust entry, and this image's entry is \
         C/C++ (its package graph holds a C/C++ package). Run the step from a node's \
         `register`, or materialise the entry (`nros materialize {image_id}`)."
    )
}

/// phase-530 W4 (RFC-0120 D5) -- what `nros configure` writes for a
/// standalone Zephyr C/C++ leaf before any host configure: its census, when it
/// is sized from one (C4 -- the module hook took it before), and its
/// message-bound seed (C5), composed over the tables the host configure's
/// `nros_find_interfaces()` will generate (the same codegen, the same
/// `nros-codegen.toml` chain, generated here into the resolve dir) and over the
/// entity fragment `nros dev image west-leaf-sizing` will write before every
/// reader. Never fatal: no seed is the old behaviour, and the reason is said.
fn configure_zephyr_leaf(
    leaf: &std::path::Path,
    image_id: &str,
    platform: crate::orchestration::board_descriptor::PlatformKind,
    resolved_dir: Option<&std::path::Path>,
) -> Result<()> {
    let decl = match nros_orchestration_ir::leaf_system::read_image(leaf, image_id) {
        Ok(Some(d)) => d,
        Ok(None) => return Ok(()),
        Err(e) => {
            eprintln!("nros build:   {}: {e}", leaf.display());
            return Ok(());
        }
    };
    if crate::leaf_census::entity_source(leaf, &decl).is_census() && census_take_is_ours(platform) {
        crate::cmd::entity_census::take_leaf_for_build(leaf, image_id);
    }
    let Some(dir) = resolved_dir else {
        return Ok(());
    };
    match crate::message_bound_knobs::write_leaf_west_seed(
        dir,
        leaf,
        image_id,
        decl.ros_edition.as_deref(),
    ) {
        Ok(p) => eprintln!("nros build:   message bounds seeded → {}", p.display()),
        Err(nd) => crate::resolve::report_not_derived("message bounds not seeded", image_id, &nd)?,
    }
    Ok(())
}

/// The leaf directory, when it is a Zephyr application in its own right.
///
/// A standalone leaf keeps `system.toml` beside a `CMakeLists.txt` that calls
/// `find_package(Zephyr)` — every `examples/zephyr/<lang>/<example>/` does, with
/// its `prj.conf` and `boards/` next to it. That file is what makes a directory
/// a west application, so it is the predicate; a workspace bringup's
/// `CMakeLists.txt` (an ament package) never names Zephyr, and a workspace root
/// has no build file at all (RFC-0098 D9).
fn zephyr_leaf_application(
    root: &std::path::Path,
    bringup_dir: &std::path::Path,
) -> Option<PathBuf> {
    if root != bringup_dir {
        return None;
    }
    crate::builder::west_app::cmakelists_finds_zephyr(bringup_dir)
        .then(|| bringup_dir.to_path_buf())
}

fn west_application_dir(
    image_id: &str,
    image: &crate::orchestration::image::ImageBlock,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    found: &crate::builder::discover::Discovered,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    bringup_dirs: &[PathBuf],
) -> eyre::Result<Option<PathBuf>> {
    use crate::orchestration::board_descriptor::DeployResolution;

    // An explicit `entry` wins outright — it is the answer to the ambiguity
    // below, so it must not be re-derived or second-guessed.
    if let Some(name) = &image.entry {
        let hit = found.packages.iter().find(|p| {
            p.name.as_str() == name.as_str()
                || p.dir.file_name().and_then(|n| n.to_str()) == Some(name.as_str())
        });
        return match hit {
            Some(p) => Ok(Some(p.dir.clone())),
            None => Err(eyre::eyre!(
                "[image.{image_id}] names entry `{name}`, which is not a package in this \
                 workspace.\n  Known packages: {}",
                found
                    .packages
                    .iter()
                    .map(|p| p.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        };
    }

    let mut hits: Vec<PathBuf> = Vec::new();
    for pkg in &found.packages {
        // A Rust entry claimed by an image says WHICH image, not just which
        // board — so it is this image's application exactly when it is this
        // image's entry, and never a candidate for a sibling image on the same
        // board (the ambiguity below is a C/C++ question).
        if let Some(l) = rust_entry_system(&pkg.dir, bringup_dirs) {
            if l.image.as_deref() == Some(image_id) && pkg.dir.join("CMakeLists.txt").is_file() {
                hits.push(pkg.dir.clone());
            }
            continue;
        }
        let Some(deploy) = package_deploy_token(&pkg.dir) else {
            continue;
        };
        if let DeployResolution::Board(d) = catalog.resolve_deploy(&deploy)
            // Identity is the NAME SET: a descriptor has several spellings
            // (`native_sim/native/64`, `zephyr`, …) and two descriptors are the
            // same board when their name lists are.
            && d.names == descriptor.names
            && pkg.dir.join("CMakeLists.txt").is_file()
        {
            hits.push(pkg.dir.clone());
        }
    }

    match hits.len() {
        0 => Ok(None),
        1 => Ok(Some(hits.remove(0))),
        _ => Err(eyre::eyre!(
            "[image.{image_id}] matches {} entry packages, so the application cannot be \
             derived:\n{}\n  Name the one this image builds:\n\n    [image.{image_id}]\n    \
             entry = \"{}\"",
            hits.len(),
            hits.iter()
                .map(|h| format!("  {}", h.display()))
                .collect::<Vec<_>>()
                .join("\n"),
            hits[0]
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("<pkg>")
        )),
    }
}

/// Issue 2248 -- whether `west build -d <build_dir>` can be handed no cmake
/// options: the dir's `CMakeCache.txt` holds every one of `args` AND its
/// generator wrote the build system (ruling R51).
///
/// The second half is what a FAILED first configure lacks: cmake writes the
/// cache, `CMAKE_PROJECT_NAME` and every `-D` included, but no `build.ninja`.
/// `west build` re-runs cmake only when given options, when there is no cache,
/// or when the cache has no `CMAKE_PROJECT_NAME`, so skipping the options there
/// sends it straight to `cmake --build`, which fails on the missing
/// `build.ninja` instead of configuring again. A generator whose build file is
/// not known here answers `false`, so the options are passed.
pub(crate) fn west_build_dir_already_configured(
    build_dir: &std::path::Path,
    args: &[String],
) -> bool {
    let Ok(cache) = std::fs::read_to_string(build_dir.join("CMakeCache.txt")) else {
        return false;
    };
    let generator = cache.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.split_once(':').map_or(k, |(n, _)| n) == "CMAKE_GENERATOR").then_some(v)
    });
    let build_file = match generator {
        Some(g) if g.starts_with("Ninja") => "build.ninja",
        Some(g) if g.ends_with("Makefiles") => "Makefile",
        _ => return false,
    };
    build_dir.join(build_file).is_file() && cmake_args_already_cached(&cache, args, build_dir)
}

/// Issue 2248 -- whether a configured build dir's `CMakeCache.txt` already
/// holds every one of `args`, so passing them again would only re-run CMake.
///
/// Only `-D<NAME>[:<TYPE>]=<VALUE>` is understood, compared by exact value
/// against the cache's `<NAME>:<TYPE>=<VALUE>`; any other argument, or a value
/// spelled differently, answers `false` and the arguments are passed.
///
/// `EXTRA_CONF_FILE` is the one value the configure itself rewrites: the
/// module hook adds the image's own fragments (`NROS_IMAGE_CONF_FILES`) and
/// its rendering under `<build_dir>/nros/`, and strips both again on every
/// configure (`zephyr/cmake/nros_image_kconfig.cmake`). Those entries are
/// dropped from the cached list before the comparison.
pub(crate) fn cmake_args_already_cached(
    cache: &str,
    args: &[String],
    build_dir: &std::path::Path,
) -> bool {
    let entries: std::collections::BTreeMap<&str, &str> = cache
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("//"))
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let name = k.split_once(':').map_or(k, |(n, _)| n);
            Some((name, v))
        })
        .collect();
    let ours_dir = build_dir.join("nros");
    let image_confs: Vec<&str> = entries
        .get("NROS_IMAGE_CONF_FILES")
        .map(|v| v.split(';').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    args.iter().all(|a| {
        let Some(def) = a.strip_prefix("-D") else {
            return false;
        };
        let Some((k, v)) = def.split_once('=') else {
            return false;
        };
        let name = k.split_once(':').map_or(k, |(n, _)| n);
        let Some(have) = entries.get(name) else {
            return false;
        };
        if name == "EXTRA_CONF_FILE" {
            let user: Vec<&str> = have
                .split(';')
                .filter(|f| !f.is_empty())
                .filter(|f| !std::path::Path::new(f).starts_with(&ours_dir))
                .filter(|f| !image_confs.contains(f))
                .collect();
            return user.join(";") == v;
        }
        *have == v
    })
}

/// The deploy token a package declares, from whichever file its language uses.
///
/// The CMake side is matched textually rather than by evaluating cmake: the
/// call is authored by hand in a fixed shape (`nano_ros_add_executable(` …
/// `DEPLOY <token>`), and the alternative — configuring the project to ask it —
/// costs a cmake run per candidate package during a plan that is supposed to be
/// cheap enough for `--dry-run`.
///
/// C/C++ only since phase-445 W5: a Rust entry states no token of its own, and
/// its board is read through [`rust_entry_system`] by the callers.
fn package_deploy_token(dir: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("CMakeLists.txt")).ok()?;
    cmake_deploy_token(&text)
}

/// `DEPLOY <token>` out of a `nano_ros_add_executable`/`nano_ros_entry` call.
///
/// Scoped to the call, not to the file: `DEPLOY` also appears in comments
/// ("`nano_ros_node_register` has no DEPLOY → component-only") and a
/// file-wide regex would read those as declarations.
fn cmake_deploy_token(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(i) = rest
        .find("nano_ros_add_executable(")
        .or_else(|| rest.find("nano_ros_entry("))
    {
        let open = rest[i..].find('(')? + i;
        let close = rest[open..].find(')')? + open;
        let call = &rest[open + 1..close];
        let mut it = call.split_whitespace();
        while let Some(tok) = it.next() {
            if tok == "DEPLOY" {
                if let Some(v) = it.next() {
                    return Some(v.trim_matches('"').to_string());
                }
            }
        }
        rest = &rest[close + 1..];
    }
    None
}

/// `ZEPHYR_BASE` for a west build — the thing that actually makes `west build`
/// runnable.
///
/// **Not a `.west/` search.** Measured: with `ZEPHYR_BASE` exported, `west
/// build --help` works from any directory; without it, west says
/// `unknown command "build"; do you need to run this inside a workspace?` even
/// standing in the repo. So the requirement is a Zephyr, not a workspace —
/// which is also why Zephyr's FREESTANDING application works, and why every
/// zephyr fixture in this tree builds from the repo root rather than from
/// `zephyr-workspace/`.
///
/// Below the two rungs only this command has (`--zephyr-workspace`, an
/// exported `ZEPHYR_BASE`), the ladder is `scripts/lib/zephyr-workspace.sh`'s
/// (RFC-0095 D4) — the ONE workspace ladder `just` and the fixture builds use —
/// with one more rung of this command's own, the project's west workspace
/// (issue 2877, [`project_west_zephyr`]), between the env var and the store:
/// `$NROS_ZEPHYR_WORKSPACE` (wins outright), the store's
/// `$NROS_HOME/workspaces/zephyr/<line>`, then the checkout-relative trees of
/// the selected line (`$NROS_ZEPHYR_VERSION`, default `3.7`). This copy had no
/// store rung and searched both lines at once while claiming to be verbatim,
/// so a host provisioned the way `just zephyr setup` provisions today could
/// not `nros build` a west image (issue 1767 item 7). `NROS_ZEPHYR_WORKSPACE`
/// is the established spelling — an earlier version of this invented
/// NROS_WEST_WORKSPACE, which would have been one more name for one thing.
/// [`crate::builder::zephyr::resolve_toolchain`] over this process: the
/// caller's env, the store root of every `[tool.zephyr-sdk*]` the index pins,
/// the checkout and `$HOME`'s CMake registry (issue 2147).
fn west_toolchain(
    board: &str,
    zephyr_base: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Result<crate::builder::zephyr::ZephyrToolchain, String> {
    let env_variant = std::env::var("ZEPHYR_TOOLCHAIN_VARIANT").ok();
    let env_sdk = std::env::var_os("ZEPHYR_SDK_INSTALL_DIR").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let store = nano_ros_root
        .and_then(|nr| {
            crate::orchestration::sdk_index::SdkIndex::load(&nr.join("nros-sdk-index.toml")).ok()
        })
        .map(|index| {
            index
                .tool
                .keys()
                .filter(|k| k.starts_with("zephyr-sdk"))
                .filter_map(|k| crate::orchestration::sdk_store::tool_dir_usable(&index, k))
                .collect()
        })
        .unwrap_or_default();
    crate::builder::zephyr::resolve_toolchain(
        board,
        zephyr_base,
        &crate::builder::zephyr::ToolchainInputs {
            env_variant: env_variant.as_deref(),
            env_sdk: env_sdk.as_deref(),
            store,
            nano_ros_root,
            home: home.as_deref(),
        },
    )
}

fn zephyr_base(
    root: &std::path::Path,
    flag: Option<&std::path::Path>,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> Option<PathBuf> {
    // A line the board does not list was refused at planning
    // ([`board_zephyr_line`]); falling back to the env's here only keeps a
    // caller that skipped that check answering as before.
    let env = std::env::var("NROS_ZEPHYR_VERSION").ok();
    let line = board_zephyr_line(env.clone(), descriptor).unwrap_or_else(|_| zephyr_line(env));
    let store = zephyr_store_workspace(&crate::orchestration::store::root(), &line);
    let (base, rung) = zephyr_base_rung_with(
        flag,
        std::env::var_os("ZEPHYR_BASE"),
        std::env::var_os("NROS_ZEPHYR_WORKSPACE"),
        Some(store.clone()),
        &line,
        root,
    )?;
    if let ZephyrRung::Project { topdir } = &rung {
        // Issue 2877 -- the rung a user did not type decided the tree, so say
        // which one, once per process (the build asks more than once).
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| eprintln!("{}", project_rung_line(&base, topdir, &store)));
    }
    Some(base)
}

/// Which rung of [`zephyr_base_with`]'s ladder decided the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ZephyrRung {
    /// `--zephyr-workspace`, `$ZEPHYR_BASE` or `$NROS_ZEPHYR_WORKSPACE`: a
    /// tree the user named.
    Named,
    /// Issue 2877 -- the west workspace the project being built sits in,
    /// whose top directory is `topdir`.
    Project { topdir: PathBuf },
    /// The store's workspace or a checkout-relative one.
    Fallback,
}

/// Issue 2877 -- the one line `nros build` prints when the project's own west
/// workspace decided the Zephyr tree, naming the store tree it passed over
/// when there is one.
fn project_rung_line(
    base: &std::path::Path,
    topdir: &std::path::Path,
    store: &std::path::Path,
) -> String {
    let store_zephyr = store.join("zephyr");
    let over = if store.join(".west").is_dir() && store_zephyr.is_dir() {
        format!(", not the store's {}", store_zephyr.display())
    } else {
        String::new()
    };
    format!(
        "nros build: Zephyr tree {} (the west workspace {} this project is in{over}; \
         --zephyr-workspace or ZEPHYR_BASE names another)",
        base.display(),
        topdir.display()
    )
}

/// Issue 2877 -- the Zephyr tree of the west workspace the project at `root`
/// sits in, with that workspace's top directory, or `None`.
///
/// West's own rule finds the workspace: the NEAREST directory at or above
/// `root` holding `.west/` is the top directory, and a `.west/` further up is
/// never consulted (west would not either). That workspace counts only when
/// its manifest names Zephyr: `.west/config`'s `[manifest] path` and `file`
/// (default `west.yml`) name the manifest, and either one of its `projects`
/// is named `zephyr` (its `path:`, else `zephyr`, under the top directory) or
/// the manifest repository is itself a Zephyr tree. The directory found must
/// be a Zephyr tree (`Kconfig.zephyr`): a workspace not yet `west update`d is
/// skipped, never handed to west half-made. Anything unreadable is a skip,
/// and the ladder goes on to the store as before.
fn project_west_zephyr(root: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    let abs = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let topdir = abs.ancestors().find(|d| d.join(".west").is_dir())?;
    let config = std::fs::read_to_string(topdir.join(".west/config")).ok()?;
    let manifest_path = west_config_value(&config, "manifest", "path")?;
    let manifest_file =
        west_config_value(&config, "manifest", "file").unwrap_or_else(|| "west.yml".to_string());
    let manifest_repo = topdir.join(&manifest_path);
    let zephyr = if is_zephyr_tree(&manifest_repo) {
        manifest_repo
    } else {
        let text = std::fs::read_to_string(manifest_repo.join(&manifest_file)).ok()?;
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).ok()?;
        let project = doc
            .get("manifest")?
            .get("projects")?
            .as_sequence()?
            .iter()
            .find(|p| p.get("name").and_then(|n| n.as_str()) == Some("zephyr"))?;
        let rel = project
            .get("path")
            .and_then(|p| p.as_str())
            .unwrap_or("zephyr");
        topdir.join(rel)
    };
    is_zephyr_tree(&zephyr).then(|| (zephyr, topdir.to_path_buf()))
}

/// One `key = value` of one `[section]` of a west config file (INI).
pub(crate) fn west_config_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = name.trim() == section;
            continue;
        }
        if in_section
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// Issue 2312 — the `nros setup board` line that provisions a Zephyr board's
/// runtime nightly, naming the west workspace when one was found (the parent
/// of `ZEPHYR_BASE`).
fn zephyr_runtime_remedy(
    board: &crate::orchestration::board_descriptor::BoardDescriptor,
    zephyr_base: Option<&std::path::Path>,
) -> String {
    // With no tree found, name the store's workspace for the board's own
    // line: that is where `nros setup board` installs it.
    let ws = zephyr_base
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
        .or_else(|| {
            board_zephyr_line(std::env::var("NROS_ZEPHYR_VERSION").ok(), board)
                .ok()
                .map(|line| zephyr_store_workspace(&crate::orchestration::store::root(), &line))
        })
        .map_or_else(
            || "<west workspace>".to_string(),
            |p| p.display().to_string(),
        );
    format!(
        "nros setup board {} --zephyr-workspace {ws}",
        board.canonical_name()
    )
}

/// The selected Zephyr line — `nros_zephyr_ws_version` in
/// `scripts/lib/zephyr-workspace.sh`: `$NROS_ZEPHYR_VERSION`, else `3.7`.
fn zephyr_line(env: Option<String>) -> String {
    env.filter(|v| !v.is_empty())
        .unwrap_or_else(|| "3.7".to_string())
}

/// The Zephyr line a build for `descriptor` resolves its workspace on.
///
/// The board's `[board.zephyr] lines` decide: `$NROS_ZEPHYR_VERSION` picks
/// among them, and with it unset the default line (`3.7`) is taken when the
/// board lists it, else the first line the board lists. A board that builds
/// only on 4.4 therefore finds the 4.4 workspace with nothing exported, where
/// the env-only rule sent it to 3.7's. An env naming a line the board does
/// not list is refused, naming both: building on would configure the board
/// against a tree it does not build on. A board that lists no lines keeps the
/// env-only rule.
fn board_zephyr_line(
    env: Option<String>,
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
) -> Result<String, String> {
    let lines: &[String] = descriptor.zephyr.as_ref().map_or(&[], |z| &z.lines);
    board_zephyr_line_with(env, descriptor.canonical_name(), lines)
}

/// [`board_zephyr_line`] over the board's name and lines, for tests.
fn board_zephyr_line_with(
    env: Option<String>,
    board: &str,
    lines: &[String],
) -> Result<String, String> {
    let env = env.filter(|v| !v.is_empty());
    if lines.is_empty() {
        return Ok(zephyr_line(env));
    }
    match env {
        Some(v) if lines.contains(&v) => Ok(v),
        Some(v) => Err(format!(
            "NROS_ZEPHYR_VERSION={v} asks for Zephyr {v}, but board `{board}` builds only \
             on {} (its `[board.zephyr] lines`). Unset NROS_ZEPHYR_VERSION to take the \
             board's line, or set it to one the board lists.",
            lines.join(", ")
        )),
        None => {
            let default = zephyr_line(None);
            Ok(if lines.contains(&default) {
                default
            } else {
                lines[0].clone()
            })
        }
    }
}

/// `<store>/workspaces/zephyr/<line>` — `nros_zephyr_ws_store_dir`'s answer
/// (RFC-0095 D2/D4: where `just zephyr setup` installs since phase-440 W4).
/// Issue 3090 -- when the Zephyr tree `zephyr_base` resolved is the store's
/// own workspace for a line (`<store>/workspaces/zephyr/<line>/zephyr`), make
/// that workspace carry the patch set `nano_ros_root` ships, once per process.
/// GitHub #6837 -- and the same for a PRIVATE copy `just zephyr
/// private-workspace` made (it carries [`PRIVATE_WORKSPACE_MARKER`]): a branch
/// whose patch set differs from main's builds there, and its set has to reach
/// the tree the run actually uses, not the shared one. Any other tree (a
/// user's own west workspace) is left alone.
fn ensure_store_zephyr_patchset(
    nano_ros_root: &std::path::Path,
    zephyr_base: Option<&std::path::Path>,
) -> Result<()> {
    static DONE: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let Some(ws) = zephyr_base.and_then(std::path::Path::parent) else {
        return Ok(());
    };
    let Some(line) = store_workspace_line(&crate::orchestration::store::root(), ws)
        .or_else(|| private_workspace_line(ws))
    else {
        return Ok(());
    };
    let mut done = DONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if done.iter().any(|d| d == ws) {
        return Ok(());
    }
    let ensured = crate::orchestration::zephyr_patchset::ensure(
        nano_ros_root,
        ws,
        &line,
        &crate::cmd::version::release_version(),
    )?;
    if let Some(line) = ensured.report(ws) {
        eprintln!("{line}");
    }
    done.push(ws.to_path_buf());
    Ok(())
}

/// GitHub #6837 -- the file `just zephyr private-workspace` leaves at the top of
/// a private full copy of a store workspace.
const PRIVATE_WORKSPACE_MARKER: &str = ".nros-private-workspace";

/// The line of a private copy `just zephyr private-workspace` made (its
/// marker names it), or `None` for any other tree.
fn private_workspace_line(ws: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(ws.join(PRIVATE_WORKSPACE_MARKER)).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("line="))
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
}

/// The line `ws` is the store's workspace for, or `None` for any other tree.
fn store_workspace_line(store_root: &std::path::Path, ws: &std::path::Path) -> Option<String> {
    let lines = zephyr_store_workspace(store_root, "_")
        .parent()?
        .to_path_buf();
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let ws = canon(ws);
    (ws.parent()? == canon(&lines))
        .then(|| ws.file_name().map(|n| n.to_string_lossy().into_owned()))?
}

fn zephyr_store_workspace(store_root: &std::path::Path, line: &str) -> PathBuf {
    store_root.join("workspaces").join("zephyr").join(line)
}

/// Is this directory a Zephyr tree rather than the workspace above one?
///
/// `Kconfig.zephyr` is the file Zephyr's own `find_package` machinery keys on,
/// so it is the marker rather than a name match — a workspace is free to check
/// Zephyr out under any directory name.
fn is_zephyr_tree(p: &std::path::Path) -> bool {
    p.join("Kconfig.zephyr").is_file()
}

/// [`zephyr_base`] with the flag and the two env reads passed IN, so the resolution is
/// testable without touching process-global state.
#[cfg(test)]
fn zephyr_base_with(
    flag: Option<&std::path::Path>,
    base: Option<std::ffi::OsString>,
    workspace: Option<std::ffi::OsString>,
    store_workspace: Option<PathBuf>,
    line: &str,
    root: &std::path::Path,
) -> Option<PathBuf> {
    zephyr_base_rung_with(flag, base, workspace, store_workspace, line, root).map(|(p, _)| p)
}

/// [`zephyr_base_with`], with the rung that decided.
///
/// The ladder: `--zephyr-workspace`, `$ZEPHYR_BASE`, `$NROS_ZEPHYR_WORKSPACE`,
/// then the project's own west workspace ([`project_west_zephyr`], issue
/// 2877), then the store's workspace and the checkout-relative trees. The
/// project rung sits BELOW the env var on purpose: it adds a rung without
/// moving any existing one, so a build that set `$NROS_ZEPHYR_WORKSPACE`
/// keeps the tree it had, and the only builds that change are those that fell
/// to the store while standing in a west workspace of their own.
pub(crate) fn zephyr_base_rung_with(
    flag: Option<&std::path::Path>,
    base: Option<std::ffi::OsString>,
    workspace: Option<std::ffi::OsString>,
    store_workspace: Option<PathBuf>,
    line: &str,
    root: &std::path::Path,
) -> Option<(PathBuf, ZephyrRung)> {
    // `--zephyr-workspace` first: it is the only rung the user states in the
    // command itself, so an env left over from another project must not win
    // over what this invocation says.
    //
    // It names a WORKSPACE, like `$NROS_ZEPHYR_WORKSPACE` — but a user who
    // passes the `zephyr/` directory has named the same place by its other
    // name, and refusing that would be pedantry over a distinction only this
    // code cares about. So both resolve.
    if let Some(f) = flag {
        let nested = f.join("zephyr");
        if nested.is_dir() {
            return Some((nested, ZephyrRung::Named));
        }
        if is_zephyr_tree(f) {
            return Some((f.to_path_buf(), ZephyrRung::Named));
        }
    }
    if let Some(b) = base {
        let p = PathBuf::from(b);
        if p.is_dir() {
            return Some((p, ZephyrRung::Named));
        }
    }
    // From here on, `nros_zephyr_ws_candidates` rung for rung.
    let mut candidates: Vec<PathBuf> = Vec::new();
    let workspace = workspace.filter(|w| !w.is_empty());
    let workspace_set = workspace.is_some();
    match workspace {
        // The override wins outright and ENDS the ladder — it is also the
        // install target, and a tree it names that is not there yet must not
        // be silently replaced by another one.
        Some(w) => candidates.push(PathBuf::from(w)),
        None => {
            // Issue 2877 -- the west workspace the project itself sits in,
            // above the store's: that tree carries the project's own pins and
            // patches, the store's only nano-ros's.
            if let Some((zephyr, topdir)) = project_west_zephyr(root) {
                return Some((zephyr, ZephyrRung::Project { topdir }));
            }
            candidates.extend(store_workspace);
            // The checkout-relative trees of THIS line only: a workspace of
            // the other line is a west-manifest mismatch, not a fallback.
            if line == "4.4" {
                if let Some(parent) = root.parent() {
                    candidates.push(parent.join("nano-ros-workspace-4.4"));
                }
            } else {
                candidates.push(root.join("zephyr-workspace"));
                if let Some(parent) = root.parent() {
                    candidates.push(parent.join("nano-ros-workspace"));
                }
            }
        }
    }
    // Issue 2308 -- a LADDER rung is a west workspace (`.west/` beside
    // `zephyr/`), as in `nros_zephyr_ws_resolve`: CI's sparse header clone at
    // `zephyr-workspace/zephyr` is a source tree no build can use. The
    // override is the user's own choice and is taken on `zephyr/` alone.
    let rung = if workspace_set {
        ZephyrRung::Named
    } else {
        ZephyrRung::Fallback
    };
    candidates
        .into_iter()
        .filter(|ws| workspace_set || ws.join(".west").is_dir())
        .map(|ws| ws.join("zephyr"))
        .find(|z| z.is_dir())
        .map(|z| (z, rung))
}

/// Package directories a cargo root must NOT list as members.
///
/// A west or ESP-IDF entry is built by its own framework; listing it makes a
/// host `cargo build` try to compile a Zephyr staticlib.
/// `examples/workspaces/rust` excludes exactly these by hand today.
fn framework_entry_dirs(
    found: &crate::builder::discover::Discovered,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    bringup_dirs: &[PathBuf],
) -> std::collections::BTreeSet<PathBuf> {
    entry_dirs_where(found, catalog, bringup_dirs, |d| !d.needs_generated_root())
}

/// Rust entry package directories whose resolved driver satisfies `want`.
fn entry_dirs_where(
    found: &crate::builder::discover::Discovered,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
    bringup_dirs: &[PathBuf],
    want: impl Fn(Driver) -> bool,
) -> std::collections::BTreeSet<PathBuf> {
    use crate::orchestration::board_descriptor::DeployResolution;
    let mut out = std::collections::BTreeSet::new();
    for pkg in &found.packages {
        let Some(deploy) = rust_entry_system(&pkg.dir, bringup_dirs).and_then(|l| l.board) else {
            continue;
        };
        // A board with no road is not a framework entry — it is a board that
        // cannot be built at all, and `plan_builds` says so with the reason.
        // Silently excluding it here would strip that message one stage early.
        if let DeployResolution::Board(d) = catalog.resolve_deploy(&deploy)
            && plan::driver_for_board(
                d.platform.kebab(),
                d.entry_kind,
                d.cmake_links_image(),
                false,
            )
            .is_ok_and(&want)
        {
            out.insert(pkg.dir.clone());
        }
    }
    out
}

/// `(bringup name, bringup dir, its images)` per bringup — the shape every
/// stage after DISCOVER passes around.
pub(crate) type Bringups = Vec<(String, PathBuf, plan::ImageSet)>;

/// Stages 1-2 alone: every image a workspace's bringups declare, qualified
/// (`<bringup>:<id>`), in [`plan::all_images`] order. No preflight, nothing
/// written. `nros configure` enumerates with it (phase-530 W1, Ruling R3), then
/// plans each image on its own so one refusal cannot hide the others.
pub(crate) fn workspace_images(root: &std::path::Path) -> Result<Vec<String>> {
    let members = discover::cargo_members_or_walk(root);
    let found = discover::discover(root, &members).map_err(|e| eyre::eyre!("{e}"))?;
    let bringups = collect_images(&found.packages)?;
    Ok(plan::all_images(&bringups)
        .into_iter()
        .map(|(b, _, id, _)| plan::qualified(&b, &id))
        .collect())
}

/// The packages each bringup's `[[component]]` rows name, keyed by bringup
/// (RFC-0121 D5's node rung reads it). A row with no `pkg` is skipped.
pub(crate) fn bringup_components(
    bringups: &Bringups,
) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
    let mut out = std::collections::BTreeMap::new();
    for (name, dir, _) in bringups {
        let path = dir.join("system.toml");
        let text = nros_system_include::read_to_string(&path)
            .wrap_err_with(|| format!("reading {}", path.display()))?;
        let doc: toml::Table =
            toml::from_str(&text).wrap_err_with(|| format!("parsing {}", path.display()))?;
        let mut pkgs: Vec<String> = doc
            .get("component")
            .and_then(|c| c.as_array())
            .into_iter()
            .flatten()
            .filter_map(|row| row.get("pkg").and_then(|p| p.as_str()).map(str::to_string))
            .collect();
        pkgs.sort();
        pkgs.dedup();
        out.insert(name.clone(), pkgs);
    }
    Ok(out)
}

/// RFC-0121 D5 — the `<bringup>:<image>` the target word names in the
/// workspace at `root`, and the rung that named it ([`plan::name_target`]).
pub(crate) fn name_workspace_target(
    root: &std::path::Path,
    word: Option<&str>,
) -> Result<std::result::Result<(Option<String>, plan::TargetRung), String>> {
    let members = discover::cargo_members_or_walk(root);
    let found = discover::discover(root, &members).map_err(|e| eyre::eyre!("{e}"))?;
    let bringups = collect_images(&found.packages)?;
    let components = bringup_components(&bringups)?;
    Ok(plan::name_target(&bringups, &components, word))
}

/// phase-530 W1 — the resolved model a workspace image `key`
/// (`<bringup>:<id>`) plans from, when configure should have written it and
/// it is absent. The model is looked for where `generate_entry` reads it
/// ([`model_location::model_search_paths`]) and, when `model_dir` is given
/// (`nros configure --model-dir`), where configure wrote it.
///
/// `None` when the image is unknown, its launch file is not one the bringup
/// carries (configure resolves no model for it, so none is missing), or the
/// model is there.
///
/// [`model_location::model_search_paths`]: nros_orchestration_ir::model_location::model_search_paths
/// #7592 -- the bringup directory of workspace image `key`
/// (`<bringup>:<id>`) and the model it plans from, relative to that
/// directory, as [`workspace_model_missing`] looks for it. `None` when the
/// image is unknown or its launch file is not one the bringup carries.
pub(crate) fn workspace_image_model(
    root: &std::path::Path,
    key: &str,
) -> Result<Option<(std::path::PathBuf, String)>> {
    use nros_orchestration_ir::model_location;
    let members = discover::cargo_members_or_walk(root);
    let found = discover::discover(root, &members).map_err(|e| eyre::eyre!("{e}"))?;
    let bringups = collect_images(&found.packages)?;
    let Some((_, dir, _, image)) = plan::all_images(&bringups)
        .into_iter()
        .find(|(b, _, id, _)| plan::qualified(b, id) == key)
    else {
        return Ok(None);
    };
    let launch = match &image.launch {
        Some(l) => l.clone(),
        None => match model_location::default_launch(&dir) {
            Ok(l) => l,
            Err(_) => return Ok(None),
        },
    };
    if !model_location::launch_dir(&dir).join(&launch).is_file() {
        return Ok(None);
    }
    let args: Vec<(String, String)> = image
        .args
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let Ok(rel) = model_location::launch_to_model_rel(&dir, Some(&launch), &args) else {
        return Ok(None);
    };
    Ok(Some((dir, rel)))
}

pub(crate) fn workspace_model_missing(
    root: &std::path::Path,
    key: &str,
    model_dir: Option<&std::path::Path>,
) -> Result<Option<String>> {
    use nros_orchestration_ir::model_location;
    let Some((dir, rel)) = workspace_image_model(root, key)? else {
        return Ok(None);
    };
    let mut candidates = model_location::model_search_paths(&dir, &rel);
    if let (Some(md), Some(bringup), Some(name)) = (
        model_dir,
        dir.file_name(),
        std::path::Path::new(&rel).file_name(),
    ) {
        candidates.push(md.join(bringup).join(name));
    }
    if let Some(model) = candidates.iter().find(|c| c.is_file()) {
        // Issue 2598 -- a model that exists can still be stale. The stamp's
        // own digest walks a fixed set of file names, so an input only the
        // MODEL records (a `<param from=...>` file under `config/`) changes
        // without moving it, and configure answered "up to date" while every
        // consumer refused the model as stale: only deleting `build/` got
        // out. Ask the consumers' own predicate, so the two cannot disagree.
        if let Err(crate::model_gate::Refusal::Stale { reason, .. }) =
            crate::model_gate::verify(model, Some(&dir))
        {
            return Ok(Some(format!(
                "the resolved model `{rel}` of `{key}` is stale: {reason}"
            )));
        }
        return Ok(None);
    }
    Ok(Some(format!(
        "the resolved model `{rel}` of `{key}` (looked in {})",
        candidates
            .iter()
            .map(|c| c.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

/// Read every bringup's `[image.*]`.
///
/// Bringups are derived from the packages stage 1 ALREADY found — a bringup is
/// simply a package carrying a `system.toml`. Deliberately not
/// `cmd::bringup::discover_bringups`, which walks one level of the workspace
/// root and so cannot see the canonical `<root>/src/<name>_bringup/` layout;
/// and deliberately not a second walk of our own, which would be a third
/// opinion about what a package is (issue 0809's class).
pub(crate) fn collect_images(
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
) -> Result<Bringups> {
    let mut out = Vec::new();
    // GitHub #6895 -- the board catalog a `[board_config]` key is matched
    // through, loaded once, and only for a bringup that has the table.
    let mut catalog: Option<Option<crate::orchestration::board_descriptor::BoardCatalog>> = None;
    for pkg in packages {
        let system_toml = pkg.dir.join("system.toml");
        if !system_toml.is_file() {
            continue;
        }
        let text = nros_system_include::read_to_string(&system_toml)
            .wrap_err_with(|| format!("reading {}", system_toml.display()))?;
        // A retired table (`[deploy.*]`, `[param_services]`) is refused here
        // by the schema itself, naming its replacement (phase-486 W8). The
        // W1.f deprecation lint that used to read `[deploy.*]` build fields at
        // this point went with the table.
        let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
            toml::from_str(&text).wrap_err_with(|| format!("parsing {}", system_toml.display()))?;
        let mut set = image_set(&sys);
        if !sys.board_config.is_empty() {
            let catalog = catalog.get_or_insert_with(|| {
                crate::orchestration::nano_ros_root::resolve(None, &pkg.dir)
                    .and_then(|root| crate::cmd::board::catalog_for_dir(&root, &pkg.dir).ok())
            });
            fold_site_knobs(
                &sys,
                &mut set,
                catalog.as_ref(),
                &system_toml.display().to_string(),
            )?;
        }
        out.push((pkg.name.clone(), pkg.dir.clone(), set));
    }
    Ok(out)
}

// GitHub #6895.
/// Each image's knobs from its board's `[board_config]` block
/// ([`crate::cmd::board_facts::site_image_knobs`]), folded UNDER what the
/// image and `[image_defaults]` state, so every reader of the image set --
/// the cargo road's env rows, the cmake road's image-env file and the
/// configure digest that names its build directory -- reads one answer.
pub(crate) fn fold_site_knobs(
    sys: &crate::orchestration::cargo_metadata_schema::SystemToml,
    set: &mut plan::ImageSet,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
    origin: &str,
) -> Result<()> {
    let defaults = set.defaults.clone().unwrap_or_default();
    for (id, img) in &mut set.images {
        let board = img.board.clone().or_else(|| defaults.board.clone());
        // The RMW over its whole ladder (image, `[image_defaults]`,
        // `[system]`), never the image's own key alone: a zenoh row on an
        // xrce image is read by nothing and moves its configure digest.
        let rmw = sys.resolved_rmw(Some(id), None);
        let site = crate::cmd::board_facts::site_image_knobs(
            &sys.board_config,
            catalog,
            board.as_deref(),
            Some(&rmw),
            origin,
        )
        .wrap_err_with(|| format!("[image.{id}]"))?;
        for (k, v) in site {
            if !defaults.knobs.0.contains_key(&k) {
                img.knobs.0.entry(k).or_insert(v);
            }
        }
    }
    Ok(())
}

/// The `[image.*]` half of one parsed `system.toml`: every image with its RMW
/// resolved ([`effective_images`]), and `[image_defaults]` beside them for
/// [`plan::all_images`] to fold in. `nros build` reads a bringup's images
/// through this, and so does `nros setup --workspace`, so the two cannot
/// disagree about which board an image builds for (issue 3154: setup read
/// `[image.<id>] board` alone and planned nothing for an image whose board
/// is `[image_defaults]`'s).
pub(crate) fn image_set(
    sys: &crate::orchestration::cargo_metadata_schema::SystemToml,
) -> plan::ImageSet {
    plan::ImageSet {
        images: effective_images(sys),
        defaults: sys.image_defaults.clone(),
        default_images: sys.system.default_images.clone(),
    }
}

/// phase-398 W3 — resolve every `<depend>` a workspace declares, or fail.
///
/// The ladder is RFC-0062's, amended 2026-08-29: workspace package → generated
/// message → `[prereq.*]` key → ROS package (ament index) → error.
///
/// Fails by default. The alternative is what shipped for years: a name matching
/// nothing was dropped in silence, and the first run of this check over the
/// tree found three `<exec_depend>` entries naming packages that do not exist,
/// stale since a rename, in workspaces that build green.
///
/// `NROS_ALLOW_UNRESOLVED_DEPS=1` downgrades it to a warning. That is an escape
/// hatch for a tree mid-migration, not a mode — it names itself in the output
/// so a build that used it cannot be mistaken for one that passed.
pub(crate) fn check_declared_depends(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
    nano_ros_root: Option<&std::path::Path>,
) -> Result<()> {
    let DependsReport {
        unresolved,
        unresolved_test_only,
        wrong_role,
        from_snapshot,
        snapshot_ref,
        ..
    } = declared_depends_report(root, base_paths, packages, nano_ros_root)?;
    if let Some(m) = test_only_note(&unresolved_test_only) {
        eprintln!("nros build: {m}");
    }
    let vendored = vendored_trees_note(root, &unresolved);
    report_declared_depends(
        unresolved,
        wrong_role,
        from_snapshot,
        snapshot_ref,
        vendored,
    )
}

// GitHub #7653.
/// The note for unresolved names declared from inside a nested git checkout
/// under `root` (a vendored submodule), or `None` when no declarer sits in
/// one. Package discovery searches the whole workspace, as colcon does, so a
/// vendored tree's `package.xml` files are workspace packages and their
/// `<depend>`s are checked like any other. The note names each
/// such tree and how to leave it out. A checkout is the OUTERMOST directory
/// below `root` with a `.git` entry (either shape: a submodule's is a file).
pub fn vendored_trees_note(
    root: &std::path::Path,
    unresolved: &[crate::orchestration::prereq_resolve::Unresolved],
) -> Option<String> {
    let mut trees: std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for u in unresolved {
        for file in &u.declared_by {
            let file = root.join(file);
            let Ok(rel) = file.strip_prefix(root) else {
                continue;
            };
            let mut dir = root.to_path_buf();
            for part in rel.parent().into_iter().flat_map(|p| p.components()) {
                dir.push(part);
                if dir.join(".git").exists() {
                    trees.entry(dir.clone()).or_default().insert(u.name.clone());
                    break;
                }
            }
        }
    }
    if trees.is_empty() {
        return None;
    }
    let mut m = String::from(
        "\nSome of these are declared by packages inside a nested git checkout \
         (a vendored tree). Package discovery searches the whole workspace, as colcon \
         does, so its packages are workspace packages and their <depend>s are checked:\n",
    );
    for (tree, names) in &trees {
        let shown = tree.strip_prefix(root).unwrap_or(tree);
        m.push_str(&format!(
            "  {}/ — {}\n",
            shown.display(),
            names.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    m.push_str(
        "If no image uses a tree's packages, put an empty `COLCON_IGNORE` file at its \
         root, or pass `--base-paths` with the directories that hold your own packages.\n",
    );
    Some(m)
}

/// The note for names declared only as `<test_depend>` that resolve to
/// nothing, or `None` when there are none. Reported, never refused: nothing
/// of a test dependency is built for an image (GitHub #6941).
fn test_only_note(names: &[crate::orchestration::prereq_resolve::Unresolved]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let mut m = format!(
        "{} <test_depend> name(s) resolve to nothing; nothing of a test \
         dependency is built for an image, so they are not looked up:\n",
        names.len()
    );
    for u in names {
        m.push_str(&format!(
            "  {} — declared by {}\n",
            u.name,
            u.declared_by.join(", ")
        ));
    }
    Some(m)
}

/// What [`declared_depends_report`] found — the ladder's verdict on every
/// `<depend>` a workspace declares, before anything decides what to do with it.
#[derive(Debug, Default)]
pub struct DependsReport {
    /// Names no rung resolved.
    pub unresolved: Vec<crate::orchestration::prereq_resolve::Unresolved>,
    /// Names no rung resolved that every declaring `package.xml` names only
    /// as a `<test_depend>`. Reported, not refused: nothing of a test
    /// dependency is built for an image.
    pub unresolved_test_only: Vec<crate::orchestration::prereq_resolve::Unresolved>,
    /// Names that resolved to a `[prereq.*]` key whose role is not `package`.
    pub wrong_role: Vec<(
        crate::orchestration::prereq_resolve::Unresolved,
        &'static str,
    )>,
    /// Names only the pinned rosdep snapshot resolved.
    pub from_snapshot: Vec<String>,
    /// The snapshot's short ref, when it was consulted.
    pub snapshot_ref: Option<String>,
    /// Whether the `ros` rung had an ament index to read. Without one the
    /// ladder cannot tell a real ROS package from an unknown name, so an
    /// `unresolved` list from such a host is NOT VERIFIED rather than a verdict
    /// (issue 1509 rule 2, issue 1043's third outcome).
    pub ros_indexed: bool,
}

/// phase-398 W3's ladder over one workspace, as data — the half of
/// [`check_declared_depends`] that decides nothing. Issue 1509 rule 2 asks the
/// same question of every example workspace from the CLI's own tests, and a
/// second spelling of this ladder is what that issue rules out.
pub fn declared_depends_report(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
    nano_ros_root: Option<&std::path::Path>,
) -> Result<DependsReport> {
    declared_depends_report_with_ament(
        root,
        base_paths,
        packages,
        nano_ros_root,
        crate::orchestration::prereq_resolve::ros_packages(),
    )
}

/// [`declared_depends_report`] with the ament rung SUPPLIED rather than read
/// from `AMENT_PREFIX_PATH` — issue 1592.
///
/// An empty set is the ROS-less host, which is what the tier-2 runner is by
/// design. Asking that host's question from a host that HAS ROS is the only
/// way to catch an in-tree `<depend>` that resolves through ament alone: there
/// the ament rung answers it, and on a ROS-less host the report is NOT
/// VERIFIED, so neither reading ever failed on `custom_msgs`'
/// `rosidl_default_generators`. Same ladder, one input lifted to the boundary
/// (issue 1313's shape), never an environment write.
pub fn declared_depends_report_with_ament(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    packages: &[cargo_nano_ros::provider_scan::WorkspacePackage],
    nano_ros_root: Option<&std::path::Path>,
    ros: std::collections::BTreeSet<String>,
) -> Result<DependsReport> {
    use crate::orchestration::prereq_resolve as pr;

    // The workspace's package roots: the whole workspace and `package_paths`,
    // or exactly the `--base-paths` roots (issue 3121).
    let roots = crate::cmd::ws::package_root_dirs(root, base_paths, root)?;
    let declared = pr::declared_depends(&roots);
    if declared.is_empty() {
        return Ok(DependsReport::default());
    }
    let test_only = pr::test_only_depends(&roots);

    let ws: std::collections::BTreeSet<String> = packages.iter().map(|p| p.name.clone()).collect();

    // Generated message crates: whatever `nros sync` has already written, plus
    // the core pre-generated set. A message package that has not been generated
    // YET must not read as unresolved — that is a `nros sync` away, not a
    // missing declaration.
    let mut generated: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for dir in [root.join("generated"), root.join("build/nros/generated")] {
        if let Ok(rd) = std::fs::read_dir(dir) {
            generated.extend(
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned()),
            );
        }
    }
    if let Some(nr) = nano_ros_root {
        // The committed `nros-`prefixed msg crates are reached by their ROS
        // name in a `package.xml`, so undo BOTH halves of the rename: the
        // prefix, and the `-` a crate name uses where an ament name uses `_`.
        //
        // phase-465 W5 — this used to read `packages/interfaces` itself, whose
        // immediate children were the four hyphenated DRIVER packages
        // (`rcl-interfaces`, …) plus `README.md`, and it stripped a prefix none
        // of them carried. So it contributed `rcl-interfaces` where a
        // `<depend>` says `rcl_interfaces`, and this rung resolved nothing, for
        // as long as it existed. The crates live one level down and always did;
        // the collapse to one tree is what makes the path expressible at all.
        for edition in std::fs::read_dir(nr.join("packages/interfaces/generated"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Ok(rd) = std::fs::read_dir(edition.path()) {
                generated.extend(rd.flatten().map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.strip_prefix("nros-").unwrap_or(&n).replace('-', "_")
                }));
            }
        }
    }

    // Issue 1304 — the msg packages the toolchain BUNDLES (`std_msgs`,
    // `builtin_interfaces`, …), which codegen generates from the definitions at
    // `packages/cli/interfaces/` with no ROS install in the picture. This rung
    // was missing, and the C++ workspace `nros new` scaffolds declares
    // `<depend>std_msgs</depend>`: on a host WITH ROS the `ros` rung below
    // answered, so the preflight only ever refused where nobody looked — a
    // pristine installed host, which is `just probe installed`.
    generated.extend(cargo_nano_ros::bundled_interface_packages());

    let prereq_map: std::collections::BTreeMap<String, crate::orchestration::sdk_index::PrereqDep> =
        nano_ros_root
            .map(|nr| nr.join("nros-sdk-index.toml"))
            .filter(|p| p.is_file())
            .and_then(|p| crate::orchestration::sdk_index::SdkIndex::load(&p).ok())
            .map(|i| i.prereqs())
            .unwrap_or_default();
    let prereq_keys: std::collections::BTreeSet<String> = prereq_map.keys().cloned().collect();

    // Off-ROS safety: a package's own buildtool is satisfied by the builder that
    // is building it. Without this, adding the `<buildtool_depend>` that rosdep
    // expects would hard-fail every host with no `AMENT_PREFIX_PATH`.
    let mut self_buildtools = pr::self_satisfied_buildtools(&roots);
    // ...and so is a ROS package nano-ros's own compat layer supplies
    // (`rclcpp`, `rclcpp_components`, `ament_cmake_auto`, …). A workspace's
    // C++ includes `<rclcpp/rclcpp.hpp>` and gets nano-ros's (phase-417), so
    // its `<depend>rclcpp</depend>` is satisfied by this builder exactly as
    // `ament_cmake` is — and asking an ambient ROS refused it on the ROS-less
    // tier-2 runner (the `shadowing` compile-check fixture).
    self_buildtools.extend(pr::nano_ros_provided_packages(nano_ros_root));

    let mut unresolved: Vec<pr::Unresolved> = Vec::new();
    let mut unresolved_test_only: Vec<pr::Unresolved> = Vec::new();
    // phase-422 W8 — a dep that RESOLVES but names infrastructure. `role` says
    // who may name a key; `infra` (emulators, cross toolchains, debug probes)
    // comes from WHERE you deploy, not from what your code needs, so
    // `<depend>qemu-system-arm</depend>` is a category error rather than a
    // missing package. Refused separately because the remedy is different:
    // nothing to install, the declaration itself is wrong.
    //
    // Scoped to `infra` DELIBERATELY. `workspace` and `vendor` are not
    // obviously category errors from a user's side — a package that builds
    // against a vendored source tree naming it is arguable — so refusing them
    // would risk more than it buys. Measured before landing: ZERO packages in
    // this tree name a non-`package` key, so this breaks nothing here and the
    // blast radius is entirely out-of-tree.
    let mut wrong_role: Vec<(pr::Unresolved, &'static str)> = Vec::new();

    // phase-447 D3 — the pinned rosdep snapshot, consulted ONLY for names the
    // ladder above left unresolved, and only if there are any. RFC-0099 D8.
    let snapshot = pr::rosdep_fallback(
        &declared,
        &ws,
        &generated,
        &prereq_keys,
        &ros,
        &self_buildtools,
        nano_ros_root,
    )?;
    let rosdep_keys = snapshot
        .as_ref()
        .map(crate::orchestration::rosdep_snapshot::RosdepSnapshot::keys)
        .unwrap_or_default();
    let mut from_snapshot: Vec<String> = Vec::new();

    for (name, files) in &declared {
        let res = pr::classify(
            name,
            &ws,
            &generated,
            &prereq_keys,
            &ros,
            &self_buildtools,
            &rosdep_keys,
        );
        if res == pr::Resolution::RosdepSnapshot {
            from_snapshot.push(name.clone());
        }
        if res == pr::Resolution::Unknown {
            let u = pr::Unresolved {
                name: name.clone(),
                declared_by: files.clone(),
            };
            if test_only.contains(name) {
                unresolved_test_only.push(u);
            } else {
                unresolved.push(u);
            }
        } else if res == pr::Resolution::Prereq
            && let Some(dep) = prereq_map.get(name)
            && dep.role == crate::orchestration::sdk_index::PrereqRole::Infra
        {
            wrong_role.push((
                pr::Unresolved {
                    name: name.clone(),
                    declared_by: files.clone(),
                },
                "infra",
            ));
        }
    }

    Ok(DependsReport {
        unresolved,
        unresolved_test_only,
        wrong_role,
        from_snapshot,
        snapshot_ref: snapshot.as_ref().map(|s| s.short_ref()),
        ros_indexed: !ros.is_empty(),
    })
}

/// The deciding half of [`check_declared_depends`]: refuse, warn, or pass.
fn report_declared_depends(
    unresolved: Vec<crate::orchestration::prereq_resolve::Unresolved>,
    wrong_role: Vec<(
        crate::orchestration::prereq_resolve::Unresolved,
        &'static str,
    )>,
    from_snapshot: Vec<String>,
    snapshot_ref: Option<String>,
    vendored: Option<String>,
) -> Result<()> {
    if !wrong_role.is_empty() {
        let mut m = format!(
            "{} <depend> name(s) declare INFRASTRUCTURE, not a dependency:\n",
            wrong_role.len()
        );
        for (u, role) in &wrong_role {
            m.push_str(&format!(
                "  {} (role = {role}) — declared by {}\n",
                u.name,
                u.declared_by.join(", ")
            ));
        }
        m.push_str(
            // See RFC-0098 D3.
            "\nA package.xml declares what the package's CONTENT needs. An emulator, \
             cross toolchain or debug probe comes from WHERE the package deploys — \
             declare that instead, in the `system.toml` that names the image:\n\
             \n  [image.<id>]\n  board = \"<board>\"\n\
             \nand provision it with `nros setup` run in the workspace, which installs \
             every image's board (`nros setup --check` only reports).\n\
             \n  NROS_ALLOW_INFRA_DEPS=1  to continue with a warning.",
        );
        if std::env::var_os("NROS_ALLOW_INFRA_DEPS").is_some() {
            eprintln!("nros build: WARNING (NROS_ALLOW_INFRA_DEPS=1): {m}");
        } else {
            eyre::bail!("{m}")
        }
    }

    // phase-447 D3 — a snapshot resolution is REPORTED, never silent.
    //
    // These names resolved, so the build proceeds; but the snapshot carries no
    // `check`, so nothing here has asked whether the package is installed. That
    // is the one RFC-0062 objection a vendored snapshot does not answer, and an
    // unanswered objection that leaves no trace in the output is
    // indistinguishable from one nobody had. Naming the pin makes the answer
    // reproducible: two hosts reading the same ref got the same list.
    if let (false, Some(snap_ref)) = (from_snapshot.is_empty(), snapshot_ref.as_ref()) {
        eprintln!(
            "nros build: {} <depend> name(s) resolved from the pinned rosdep \
             snapshot (rosdistro {}), {}:\n  {}\n  \
             Declare a `[prereq.*]` key with a `check` probe to make presence \
             diagnosable instead.",
            from_snapshot.len(),
            snap_ref,
            crate::orchestration::rosdep_snapshot::RosdepSnapshot::PROVENANCE_NOTE,
            from_snapshot.join("\n  "),
        );
    }

    if unresolved.is_empty() {
        return Ok(());
    }

    let mut msg = format!(
        "{} <depend> name(s) resolve to nothing:\n",
        unresolved.len()
    );
    for u in &unresolved {
        msg.push_str(&format!(
            "  {} — declared by {}\n",
            u.name,
            u.declared_by.join(", ")
        ));
    }
    if let Some(v) = &vendored {
        msg.push_str(v);
    }
    msg.push_str(
        "\nEach must be one of: a package in this workspace, a message package \
         `nros configure` generates, a `[prereq.*]` key in nros-sdk-index.toml whose \
         `role` is `package`, a package the ambient ROS install provides \
         (source its setup.bash so AMENT_PREFIX_PATH is set), or a key in the \
         pinned rosdep snapshot `nros-rosdep-snapshot.toml`.\n\
         \nNOTE the role: a key for an emulator, cross toolchain or vendored \
         source tree is NOT declarable here — that comes from the board the \
         image names in `system.toml` (`[image.<id>] board`). Adding a \
         `[prereq.*]` entry to make this resolve is the wrong fix if the thing \
         is infrastructure.\n\
         \n  NROS_ALLOW_UNRESOLVED_DEPS=1  to continue with a warning.",
    );

    if std::env::var_os("NROS_ALLOW_UNRESOLVED_DEPS").is_some() {
        eprintln!("nros build: WARNING (NROS_ALLOW_UNRESOLVED_DEPS=1): {msg}");
        return Ok(());
    }
    eyre::bail!("{msg}")
}

/// Every `[image.*]` with its RMW RESOLVED, at the parse boundary.
///
/// Issue 1304 (and issue 0938, which believed this was already true). The
/// ladder is `SystemToml::resolved_rmw`: `[image.<id>].rmw` folded over
/// `[image_defaults]`, then `[system].rmw`, then `"zenoh"`. The builder read
/// only the first rung and then defaulted straight to zenoh, so the rest were
/// unreachable from
/// `nros build` — while 0938's own doc said "`nros build` has resolved an
/// image's RMW from `[image.*]` since RFC-0065" and removed the duality for
/// `nros plan` and `nros codegen-system` only.
///
/// What that cost: `nros new --workspace --rmw cyclonedds` writes the choice to
/// `[system] rmw` and NOWHERE else (its `[image.linux]` names a board), so the
/// scaffolded workspace the quick start builds selected the ZENOH backend —
/// `BACKEND zenoh` in the generated cmake root, `rmw = ""` in `resolved.toml`.
/// On a checkout that still compiles, because zenoh-pico is a submodule sitting
/// there; on an installed toolchain the build dies in `zpico-sys` with "zenoh-pico
/// source not provisioned", which is how `just probe installed` surfaced it.
///
/// Resolved HERE so there is one call and every reader downstream — the cmake
/// spec's `BACKEND`, `ResolvedBuild::rmw`, the `ImageIdent` that names the build
/// directory — sees the same answer.
pub(crate) fn effective_images(
    sys: &crate::orchestration::cargo_metadata_schema::SystemToml,
) -> std::collections::BTreeMap<String, crate::orchestration::image::ImageBlock> {
    sys.image
        .iter()
        .map(|(id, img)| {
            let mut img = img.clone();
            img.rmw = Some(sys.resolved_rmw(Some(id), None));
            // Issue 2260 — the edition the image builds, through the one
            // resolver (`[image]` > `[image_defaults]` > `[system]`), so
            // `nros run` can compare it with the sourced ROS 2. An invalid
            // value is refused where the build reads it; here it stays unset.
            img.ros_edition = sys
                .image_ros_edition(Some(id))
                .ok()
                .map(|e| e.as_str().to_string());
            (id.clone(), img)
        })
        .collect()
}

/// Issue 2137 — whether `nros build` takes the census of this image itself.
///
/// A HOST image is the census producer and is never asked for one. A run
/// under the fixture pre-pass (`NROS_CENSUS_PREPASS=done`,
/// `scripts/build/census-prepass.sh`) has already taken every census, and its
/// platform stages run in PARALLEL, so a take from inside one of them would be
/// a second build of the native tree racing the native stage's own; there, a
/// census that is still missing is a refusal for the check to report.
pub(crate) fn census_take_is_ours(
    platform: crate::orchestration::board_descriptor::PlatformKind,
) -> bool {
    census_take_is_ours_given(platform, std::env::var_os(CENSUS_PREPASS_ENV).as_deref())
}

/// [`census_take_is_ours`] with the pre-pass variable passed in, so the rule
/// is testable without mutating the process environment.
fn census_take_is_ours_given(
    platform: crate::orchestration::board_descriptor::PlatformKind,
    prepass: Option<&std::ffi::OsStr>,
) -> bool {
    platform != crate::orchestration::board_descriptor::PlatformKind::Posix
        && prepass.is_none_or(|v| v != "done")
}

/// The variable the fixture pre-pass exports once it has taken every census.
const CENSUS_PREPASS_ENV: &str = "NROS_CENSUS_PREPASS";

/// phase-439 W7, phase-530 W5 -- whether stage 3.5 composes `driver`'s image
/// over the population its packages REGISTER (the configure-time composer's
/// own input), rather than over the model alone: wherever the host configure
/// runs `nano_ros_node_register()` and composes, i.e. a C/C++ image on the
/// west or the cmake road. A seed composed over fewer or more inputs than its
/// configure's producer is refused by the promise check.
///
/// The SCOPE of that population is the host configure's own: a generated west
/// application adds the packages the image's launch closure names; a cmake
/// workspace root adds the packages `cmake_root::is_subdir` admits
/// (`root_packages`, asked only on that road), and a registered component the
/// image does not launch claims no slot and still a node.
pub(crate) fn resolve_composes_registered(
    driver: Driver,
    has_non_rust: bool,
    root_packages: impl FnOnce() -> std::collections::BTreeSet<String>,
) -> Option<RegisteredScope> {
    match driver {
        _ if !has_non_rust => None,
        Driver::West => Some(RegisteredScope::LaunchClosure),
        Driver::CMake => Some(RegisteredScope::RootPackages(root_packages())),
        Driver::Cargo => None,
    }
}

/// Which registered components stage 3.5 composes an image over
/// ([`resolve_composes_registered`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RegisteredScope {
    /// The packages the image's launch plan names (the generated west app).
    LaunchClosure,
    /// The packages the generated cmake root adds (`cmake_root::root_subdir_names`).
    RootPackages(std::collections::BTreeSet<String>),
}

/// Issue 1419 -- does `nros build` stage 4 check this image's census?
///
/// Exactly the images no CONFIGURE checks: a CROSS image whose road calls no
/// `nano_ros_entry()`. That is every cargo-driver image (a cargo image never
/// configures) and a west image whose node graph is all Rust
/// (`rust_cargo_application()`). A C/C++ west or cmake image is checked by its
/// own configure (`cmake/NanoRosEntry.cmake`), so checking it here too would
/// be a second reader of one verdict; a HOST image is the census PRODUCER.
pub(crate) fn stage4_checks_census(
    driver: Driver,
    platform: crate::orchestration::board_descriptor::PlatformKind,
    has_non_rust: bool,
) -> bool {
    if platform == crate::orchestration::board_descriptor::PlatformKind::Posix {
        return false;
    }
    match driver {
        Driver::Cargo => true,
        Driver::West => !has_non_rust,
        Driver::CMake => false,
    }
}

/// Issue 2149 — the NuttX kernel step for a cargo-built image on `descriptor`:
/// `scripts/nuttx/build-nuttx.sh` from the SDK root, which configures the
/// kernel from the board's own defconfig and exports it (idempotent: it
/// self-guards on the kernel HEAD and the defconfig hash, so a current export
/// is a fast no-op). The same script the in-tree fixture build runs, fed from
/// the board's facts rather than a recipe:
///
/// * the defconfig is `[board.net] kernel_config`, the file the board crate
///   already reads its network from (issue 2064), so the kernel and the crate
///   cannot disagree about which configuration they are;
/// * the per-arch inputs (`NUTTX_CROSS`, `NUTTX_BOARD_MAKEDEFS`, …) are the
///   `NUTTX_*` rows of the board's `cargo_config` `[env]`, the ones cargo
///   hands its build scripts;
/// * the trees are `nros locate`'s answer for `nuttx-kernel` / `nuttx-apps`.
///
/// `None` for any other platform.
fn nuttx_kernel_step(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    nros_root: &Path,
) -> Result<Option<Handoff>> {
    use crate::orchestration::board_descriptor::PlatformKind;
    if descriptor.platform != PlatformKind::Nuttx {
        return Ok(None);
    }
    let board = &descriptor.names[0];
    let Some(src) = descriptor.source.as_deref() else {
        return Ok(None);
    };
    let desc_path = nros_root.join(src);
    let net = crate::orchestration::image_net::board_net(&desc_path, board)
        .map_err(|e| eyre::eyre!("NuttX board `{board}`: {e}"))?;
    let Some(rel) = net.kernel_config else {
        eyre::bail!(
            "NuttX board `{board}` states no `[board.net] kernel_config` in {}, so \
             `nros build` has no defconfig to configure its kernel from",
            desc_path.display()
        );
    };
    let defconfig = desc_path
        .parent()
        .map_or_else(|| PathBuf::from(&rel), |d| d.join(&rel));
    let script = nros_root.join("scripts/nuttx/build-nuttx.sh");
    if !script.is_file() {
        // An SDK root that predates issue 2149 lacks the script.
        eyre::bail!(
            "NuttX board `{board}`: {} is missing, so the kernel cannot be \
             configured. The SDK root is older than this nros: update it with \
             `nros setup {board}`.",
            script.display()
        );
    }
    let cpu_config = nuttx_cpu_config_path(nros_root, &defconfig);
    let mut h = Handoff::new("bash", [script.into_os_string()])
        .with_env("NUTTX_DEFCONFIG", defconfig.into_os_string());
    for (k, v) in nuttx_env_rows(descriptor.cargo_config.as_deref()) {
        h = h.with_env(k, v);
    }
    if let Some((nuttx_dir, apps_dir)) = nuttx_trees(nros_root) {
        h = h.with_env("NUTTX_DIR", nuttx_dir.into_os_string());
        if let Some(apps) = apps_dir {
            h = h.with_env("NUTTX_APPS_DIR", apps.into_os_string());
        }
    }
    // Read back by [`run_kernel_step`], which refuses the build when the step
    // left no CPU config behind.
    h = h.with_env(NUTTX_CPU_CONFIG_ENV, cpu_config.into_os_string());
    Ok(Some(h))
}

/// phase-550 W3b — the env key carrying [`nuttx_cpu_config_path`] on the
/// kernel step, for [`run_kernel_step`]'s check.
const NUTTX_CPU_CONFIG_ENV: &str = "NROS_NUTTX_CARGO_CPU_CONFIG";

/// `nros locate`'s NuttX kernel and apps trees, when the index answers.
fn nuttx_trees(nros_root: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let index =
        crate::orchestration::sdk_index::SdkIndex::load(&nros_root.join("nros-sdk-index.toml"))
            .ok()?;
    let kernel = crate::cmd::locate::locate_source(&index, nros_root, "nuttx-kernel").ok()?;
    let apps = crate::cmd::locate::locate_source(&index, nros_root, "nuttx-apps").ok();
    Some((kernel, apps))
}

/// phase-550 W3b — the cargo config the kernel step writes beside the export:
/// `<nuttx>.nros-build/nros-nuttx-export-<config id>/nros-cargo.toml`, NuttX's CPU flags
/// (`ARCHCPUFLAGS`) as rustflags and cc-rs flags. The config id is the
/// defconfig's directory name, as `build-nuttx.sh` derives it. Every cargo run
/// for a NuttX image passes it with `--config`, so no CPU flag is restated.
/// Known at plan time; it exists once the kernel step has run.
fn nuttx_cpu_config_path(nros_root: &Path, defconfig: &Path) -> PathBuf {
    let nuttx_dir = nros_build_paths::env_path("NUTTX_EXPORT_DIR")
        .map(|export| (export, true))
        .or_else(|| nuttx_trees(nros_root).map(|(k, _)| (k, false)))
        .unwrap_or_else(|| (nros_root.join("third-party/nuttx/nuttx"), false));
    let export = match nuttx_dir {
        (export, true) => export,
        (tree, false) => {
            let id = defconfig
                .parent()
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            nros_build_paths::nuttx_export_snapshot(&tree, &id)
        }
    };
    export.join("nros-cargo.toml")
}

/// [`nuttx_cpu_config_path`] for a NuttX board, or `None` for any other
/// board (or one with no `[board.net] kernel_config`, which the kernel step
/// refuses on its own).
fn nuttx_cpu_config_for(
    descriptor: &crate::orchestration::board_descriptor::BoardDescriptor,
    nros_root: &Path,
) -> Option<PathBuf> {
    use crate::orchestration::board_descriptor::PlatformKind;
    if descriptor.platform != PlatformKind::Nuttx {
        return None;
    }
    let src = nros_root.join(descriptor.source.as_deref()?);
    let rel = crate::orchestration::image_net::board_net(&src, &descriptor.names[0])
        .ok()?
        .kernel_config?;
    let defconfig = src
        .parent()
        .map_or_else(|| PathBuf::from(&rel), |d| d.join(&rel));
    Some(nuttx_cpu_config_path(nros_root, &defconfig))
}

/// The `NUTTX_*` string rows of a board `cargo_config`'s `[env]`.
fn nuttx_env_rows(cargo_config: Option<&str>) -> Vec<(String, String)> {
    let Some(table) = cargo_config
        .and_then(|c| c.parse::<toml::Table>().ok())
        .and_then(|t| t.get("env").and_then(|e| e.as_table()).cloned())
    else {
        return Vec::new();
    };
    table
        .iter()
        .filter(|(k, _)| k.starts_with("NUTTX_"))
        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
        .collect()
}

/// Run [`nuttx_kernel_step`]'s handoff, naming the step when it fails.
/// Issue 2167 — clean the entry package when its cargo root changed, then
/// record the root this build uses.
fn run_entry_root_check(er: &crate::builder::materialize::EntryRoot) -> Result<()> {
    if er.changed() {
        eprintln!(
            // See issue 2167.
            "nros build: the entry now builds from {}; cleaning its previous \
             root's units",
            er.manifest_dir.display()
        );
        er.tag_target_dir().map_err(|e| eyre::eyre!("{e}"))?;
        let status = er
            .clean
            .command()
            .status()
            .wrap_err_with(|| format!("spawn {}", er.clean.display()))?;
        if !status.success() {
            eyre::bail!(
                "cleaning the entry failed ({status}): {}",
                er.clean.display()
            );
        }
    }
    er.record().map_err(|e| eyre::eyre!("{e}"))
}

/// `[package] name` of the manifest in `manifest_dir`.
/// Whether `manifest_dir`'s `Cargo.lock` is one the build should leave alone:
/// it exists and is not an unpruned pin seed. Cargo writes every workspace
/// member into the lock it resolves, so a lock that lists packages but not
/// its own root is a seed from the pin set no resolve has touched (issue
/// 2451). A lock listing no package at all, or one cargo cannot parse, is
/// left alone as the user's.
/// Issue 2512 — is `dir`'s `Cargo.lock` seeded BUILD OUTPUT rather than a
/// promise? It is when `nano_ros_root` is a checkout, `dir` is inside it, and
/// no `[rust] locked_roots` row of the index names `dir` (a lock is tracked
/// exactly when its directory is a locked root, RFC-0104 D3). Such a lock was
/// seeded from the pin set by an earlier build, so re-resolving it breaks no
/// promise; `--frozen` still guards every lock somebody committed, and every
/// lock outside a checkout.
fn lock_is_seeded_output(dir: &Path, nano_ros_root: &Path) -> bool {
    if !crate::orchestration::nano_ros_root::is_checkout(nano_ros_root)
        || !dir.join("Cargo.lock").is_file()
    {
        return false;
    }
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (dir, root) = (canon(dir), canon(nano_ros_root));
    let Ok(rel) = dir.strip_prefix(&root) else {
        return false;
    };
    let Ok(index) =
        crate::orchestration::sdk_index::SdkIndex::load(&root.join("nros-sdk-index.toml"))
    else {
        return false;
    };
    !is_locked_root(rel, &index.rust.locked_roots)
}

/// Is `rel` (relative to the index) one of the index's `[rust] locked_roots`?
fn is_locked_root(rel: &Path, locked_roots: &[String]) -> bool {
    locked_roots
        .iter()
        .any(|r| Path::new(r.trim_end_matches('/')) == rel)
}

/// Issue 2512 — after a `--frozen` cargo build failed: is it because the lock
/// no longer matches its manifests? Asked once, after the failure, with the
/// build's own manifest, settings and environment (`cargo metadata --locked
/// --offline` resolves without building). `Some(refusal)` names the lock and
/// the remedies; cargo's own text only suggests dropping a flag the user did
/// not pass.
fn stale_lock_refusal(hand: &Handoff) -> Option<String> {
    let is_cargo_build = Path::new(&hand.program).file_name()? == "cargo"
        && hand.args.first().is_some_and(|a| a == "build")
        && hand.args.iter().any(|a| a == "--frozen");
    if !is_cargo_build {
        return None;
    }
    let mut check = vec![
        std::ffi::OsString::from("metadata"),
        "--format-version".into(),
        "1".into(),
        "--locked".into(),
        "--offline".into(),
    ];
    let mut manifest = None;
    let mut it = hand.args.iter();
    while let Some(a) = it.next() {
        if a == "--manifest-path" || a == "--config" {
            let v = it.next()?;
            if a == "--manifest-path" {
                manifest = Some(PathBuf::from(v));
            }
            check.push(a.clone());
            check.push(v.clone());
        }
    }
    let manifest = manifest?;
    let mut probe = Handoff::new(hand.program.clone(), check);
    probe.cwd = hand.cwd.clone();
    probe.env = hand.env.clone();
    let out = probe
        .command()
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .ok()?;
    let err = String::from_utf8_lossy(&out.stderr);
    if out.status.success() || !err.contains("cannot update the lock file") {
        return None;
    }
    let lock = hand
        .cwd
        .as_deref()
        .map_or_else(|| manifest.clone(), |d| d.join(&manifest))
        .with_file_name("Cargo.lock");
    Some(format!(
        "nros build: {} no longer matches its manifests: a dependency it names moved \
         (a git tag, a version requirement or a pin-set bump), and an offline build \
         (`--frozen`) never moves a lock. If you keep this lock, move it on purpose with \
         `nros update` (or `cargo update --workspace` beside it). If you never meant to \
         keep it, delete it; the next `nros build` seeds a fresh one from the pin set.",
        lock.display()
    ))
}

/// Has `dir`'s `Cargo.lock` been RESOLVED for this build, so a `--frozen`
/// build may use it as it is? Planning writes a lock as a seed from the pin
/// set (issue 1716), and the fixture builder plans every row before it builds
/// it, so "a lock file exists" is not the question. The answer is yes when
/// the lock names `dir`'s own package (issue 2451) and is not seeded build
/// output in a checkout (issue 2512). The package and host-tool roads ask
/// this, as the generated entry does. A single-package leaf asks only the
/// first half, because `nros configure` resolves its lock (Ruling R10).
pub(crate) fn lock_is_resolved(dir: &Path, nano_ros_root: Option<&Path>) -> bool {
    lock_names_package(dir) && !nano_ros_root.is_some_and(|r| lock_is_seeded_output(dir, r))
}

fn lock_names_package(manifest_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(manifest_dir.join("Cargo.lock")) else {
        return false;
    };
    let Some(name) = cargo_package_name(manifest_dir) else {
        return true;
    };
    let Ok(doc) = text.parse::<toml::Table>() else {
        return true;
    };
    let Some(pkgs) = doc.get("package").and_then(|p| p.as_array()) else {
        return true;
    };
    pkgs.is_empty()
        || pkgs
            .iter()
            .any(|p| p.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
}

fn cargo_package_name(manifest_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest_dir.join("Cargo.toml")).ok()?;
    let doc = text.parse::<toml::Table>().ok()?;
    doc.get("package")?
        .get("name")?
        .as_str()
        .map(str::to_string)
}

fn run_kernel_step(h: &Handoff) -> Result<()> {
    let status = h
        .command()
        .status()
        .wrap_err_with(|| format!("spawn {}", h.display()))?;
    if !status.success() {
        eyre::bail!(
            "NuttX kernel configure/export failed ({status}): {}",
            h.display()
        );
    }
    // phase-550 W3b — the export's CPU config is how cargo learns NuttX's CPU
    // flags; there is no fallback flag, so its absence stops the build here
    // rather than as cargo's unrelated "dotted key expression" error.
    if let Some((_, cfg)) = h.env.iter().find(|(k, _)| k == NUTTX_CPU_CONFIG_ENV) {
        let cfg = Path::new(cfg);
        if !cfg.is_file() {
            eyre::bail!(
                "the NuttX kernel step left no {}: that file carries the CPU flags NuttX \
                 built the kernel with (its export's ARCHCPUFLAGS), and nothing else \
                 states them. Rebuild the kernel: {}",
                cfg.display(),
                h.display()
            );
        }
    }
    Ok(())
}

/// Issue 2149 — run a cargo handoff on the board's Rust channel when it has
/// one (`RUSTUP_TOOLCHAIN`, the pinned nightly of a `toolchain = "nightly"`
/// board). Without it the `[unstable] build-std` the board's settings carry is
/// ignored by a stable cargo, and a tier-3 target fails at `core`.
fn with_rust_channel(h: Handoff, channel: Option<&str>) -> Handoff {
    match channel {
        Some(c) => h.with_env("RUSTUP_TOOLCHAIN", c),
        None => h,
    }
}
#[cfg(test)]
mod owned_defines_cross_check {
    use super::*;

    /// phase-568 W1: the private argument helpers pass only OWNED names.
    #[test]
    fn the_build_argument_helpers_pass_only_owned_names() {
        let mut args = Vec::new();
        args.extend(board_build_type_arg("freertos"));
        args.extend(image_build_type_args("freertos", "img", Some("release")).unwrap());
        args.extend(image_build_type_args("posix", "img", Some("dev")).unwrap());
        args.extend(hand_written_image_args(
            Path::new("/no/such/app"),
            Path::new("/b"),
            "img",
        ));
        args.push(declared_platform_arg(
            crate::orchestration::board_descriptor::PlatformKind::Zephyr,
        ));
        args.extend(sysbuild_program_args(
            &["a".to_string(), "b".to_string()],
            &["-DNROS_IMAGE=x".to_string()],
        ));
        assert!(args.len() >= 7, "{args:?}");
        crate::builder::owned_defines::assert_all_owned(&args);
    }

    /// #6351: every platform a board can declare reaches the configure
    /// in the spelling `cmake/NanoRosDeclaredPlatform.cmake` folds into a
    /// family the root `CMakeLists.txt` accepts as an `NROS_PLATFORM`.
    #[test]
    fn every_declared_platform_names_a_configurable_family() {
        use crate::orchestration::board_descriptor::PlatformKind as P;
        for (p, family) in [
            (P::Posix, "posix"),
            (P::Freertos, "freertos"),
            (P::BareMetal, "baremetal"),
            (P::Nuttx, "nuttx"),
            (P::Zephyr, "zephyr"),
            (P::ThreadxLinux, "threadx"),
            (P::ThreadxRiscv64, "threadx"),
            (P::Stm32, "baremetal"),
        ] {
            let arg = declared_platform_arg(p);
            let value = arg.strip_prefix("-DNROS_DECLARED_PLATFORM=").expect(&arg);
            // The cmake fold: `bare-metal`/`stm32` -> `baremetal`, then the
            // part before the first `-` or `_`.
            let folded = match value {
                "bare-metal" | "stm32" => "baremetal",
                v => v.split(['-', '_']).next().unwrap(),
            };
            assert_eq!(folded, family, "{arg}");
        }
    }

    /// #6000: the carriers handed to every sysbuild image are exactly the
    /// nano-ros `-D`s this run passes, sorted, without the list's own names.
    #[test]
    fn a_sysbuild_build_lists_its_programs_and_this_runs_carriers() {
        let opts = [
            "-DNROS_IMAGE=img",
            "-DNROS_IMAGE_SYSTEM_DIR:PATH=/b",
            "-Dnano_ros_ROOT=/n",
            "-D_NANO_ROS_CODEGEN_TOOL=/t",
            "-DEXTRA_CONF_FILE=a.conf",
            "-DNROS_ZEPHYR_PROGRAMS=stale",
            "-DNROS_IMAGE=img",
            "--not-a-define",
        ]
        .map(String::from);
        let args = sysbuild_program_args(&["small".into(), "large".into()], &opts);
        assert_eq!(
            args,
            [
                "-DNROS_ZEPHYR_PROGRAMS=small;large",
                "-DNROS_SYSBUILD_CARRIERS=NROS_IMAGE;NROS_IMAGE_SYSTEM_DIR;_NANO_ROS_CODEGEN_TOOL;nano_ros_ROOT",
            ]
        );
    }

    /// #6000: a sysbuild build dir's own cache names sysbuild's template as
    /// its application; the application is `APP_DIR`. Reading the template
    /// made every sysbuild build look configured for another application.
    #[test]
    fn a_sysbuild_build_dir_is_for_its_app_dir() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            t.path().join("CMakeCache.txt"),
            format!(
                "APPLICATION_SOURCE_DIR:PATH=/zephyr/share/sysbuild/template\nAPP_DIR:PATH={}\n",
                app.display()
            ),
        )
        .unwrap();
        assert_eq!(west_cache_other_application(t.path(), &app), None);
        let other = t.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(west_cache_other_application(t.path(), &other), Some(app));
    }
}

#[cfg(test)]
mod probe_bound_tables_tests {
    use super::{metadata_probe_build_dir, probe_bound_tables};
    use nros_lang::Language;

    /// Issue 2644 -- a C + Rust image gets the C++ entry while its only probe
    /// is the C component's, so its tables are under `nano_ros_c`.
    #[test]
    fn the_other_languages_tables_are_taken_when_the_entrys_are_absent() {
        let td = tempfile::tempdir().unwrap();
        let codegen = metadata_probe_build_dir(td.path()).join("nros-codegen");
        // Issue 2924 -- both roots, the asked language's first, whatever
        // exists: the seed looks each package up in order, so a closure
        // that spans both (a C node's `std_msgs` beside the workspace's own
        // C++ interfaces) finds every table.
        let (c, cpp) = (codegen.join("nano_ros_c"), codegen.join("nano_ros_cpp"));
        assert_eq!(
            probe_bound_tables(td.path(), Language::Cpp),
            vec![cpp.clone(), c.clone()]
        );
        assert_eq!(
            probe_bound_tables(td.path(), Language::C),
            vec![c.clone(), cpp.clone()]
        );
        std::fs::create_dir_all(&c).unwrap();
        std::fs::create_dir_all(&cpp).unwrap();
        assert_eq!(probe_bound_tables(td.path(), Language::Cpp), vec![cpp, c]);
    }
}

#[cfg(test)]
mod lock_names_package_tests {
    use super::{is_locked_root, lock_is_seeded_output, lock_names_package};
    use std::path::Path;

    /// Issue 2512 — a tracked lock (a `[rust] locked_roots` row) is a promise;
    /// any other lock in a checkout is seeded build output.
    #[test]
    fn only_a_locked_root_is_a_promise() {
        let roots = vec!["packages/cli".to_string(), "packages/core/x/".to_string()];
        assert!(is_locked_root(Path::new("packages/cli"), &roots));
        assert!(is_locked_root(Path::new("packages/core/x"), &roots));
        assert!(!is_locked_root(
            Path::new("packages/testing/nros-tests/bins/a/src/a"),
            &roots
        ));
        assert!(!is_locked_root(Path::new("packages"), &roots));
    }

    /// A lock outside a checkout is the user's, whatever it holds; so is a
    /// directory with no lock at all (nothing to re-resolve).
    #[test]
    fn outside_a_checkout_no_lock_is_build_output() {
        let root = tempfile::tempdir().unwrap();
        let leaf = root.path().join("leaf");
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(leaf.join("Cargo.lock"), "version = 4\n").unwrap();
        assert!(
            !lock_is_seeded_output(&leaf, root.path()),
            "no .git: not a checkout"
        );
        let here = nros_build_paths::repo_root();
        assert!(
            !lock_is_seeded_output(&here.join("packages/cli/no-such-dir"), &here),
            "no lock"
        );
    }

    /// A seed from the pin set names only registry crates; the lock cargo
    /// resolves names the root too. Only the second is a resolved lock the
    /// build may leave alone.
    #[test]
    fn a_pin_seed_is_not_a_resolved_lock() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("Cargo.toml"),
            "[package]\nname = \"entry\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        assert!(!lock_names_package(d.path()), "no lock");
        let seed = "version = 4\n\n[[package]]\nname = \"libc\"\nversion = \"0.2.186\"\n\
                    source = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
        std::fs::write(d.path().join("Cargo.lock"), seed).unwrap();
        assert!(!lock_names_package(d.path()), "a raw seed");
        std::fs::write(
            d.path().join("Cargo.lock"),
            format!("{seed}\n[[package]]\nname = \"entry\"\nversion = \"0.1.0\"\n"),
        )
        .unwrap();
        assert!(lock_names_package(d.path()), "a resolved lock");
        std::fs::write(d.path().join("Cargo.lock"), "version = 4\n").unwrap();
        assert!(
            lock_names_package(d.path()),
            "a package-less lock is the user's"
        );
    }
}

#[cfg(test)]
mod effective_images_tests {
    use super::{effective_images, fold_site_knobs, image_set, plan};
    use std::path::PathBuf;

    /// `[system]` requires `name`, `rmw` and `domain_id`, so a fixture cannot
    /// omit `rmw` to mean "undeclared" — it carries the EMPTY string, which is
    /// what `resolved_rmw` reads as undeclared and what a workspace that never
    /// chose one actually holds.
    fn sys(
        header_rmw: &str,
        image_extra: &str,
    ) -> crate::orchestration::cargo_metadata_schema::SystemToml {
        let text = format!(
            "[system]\nname = \"demo\"\nrmw = \"{header_rmw}\"\ndomain_id = 0\n\n\
             [image.linux]\nboard = \"linux\"\n{image_extra}"
        );
        toml::from_str(&text).unwrap_or_else(|e| panic!("parse: {e}\n{text}"))
    }

    /// The shape `nros new --workspace --rmw cyclonedds` writes: the choice
    /// lives in `[system]`, the image names only a board. This is the case that
    /// built the wrong backend — `BACKEND zenoh` for a cyclonedds workspace.
    #[test]
    fn an_image_with_no_rmw_inherits_the_system_header() {
        let got = effective_images(&sys("cyclonedds", ""));
        assert_eq!(got["linux"].rmw.as_deref(), Some("cyclonedds"));
    }

    /// An image's own `rmw` still wins over the header.
    #[test]
    fn an_images_own_rmw_beats_the_header() {
        let got = effective_images(&sys("cyclonedds", "rmw = \"xrce\"\n"));
        assert_eq!(got["linux"].rmw.as_deref(), Some("xrce"));
    }

    /// Nothing declared anywhere resolves to the tree's default, not to an
    /// empty string — `resolved.toml` carried `rmw = ""` before this.
    #[test]
    fn nothing_declared_resolves_to_the_default() {
        let got = effective_images(&sys("", ""));
        assert_eq!(got["linux"].rmw.as_deref(), Some("zenoh"));
    }

    /// The env rows `nros build` writes for image `id` of `text`: its image
    /// set with the `[board_config]` knobs folded in, then the image's layers.
    fn site_rows(text: &str, id: &str) -> eyre::Result<std::collections::BTreeMap<String, String>> {
        let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
            toml::from_str(text).unwrap_or_else(|e| panic!("parse: {e}\n{text}"));
        let mut set = image_set(&sys);
        fold_site_knobs(&sys, &mut set, None, "system.toml")?;
        let images = plan::all_images(&[(String::new(), PathBuf::new(), set)]);
        let (_, _, _, img) = images
            .iter()
            .find(|(_, _, i, _)| i == id)
            .expect("the image");
        crate::cmd::leaf_settings::image_block_layers(Some(id), img, None)
    }

    const SLIRP: &str = "[system]\nname = \"demo\"\nrmw = \"\"\ndomain_id = 0\n\n\
        [image.qemu]\nboard = \"mps2-an385-freertos\"\nlocator = \"tcp/10.0.2.2:7447\"\n\n\
        [board_config.\"mps2-an385-freertos\"]\nconnect_timeout_ms = 10000\n";

    /// A board's `[board_config]` budget reaches the env rows of an image
    /// that builds for it, by the registry's env spelling.
    #[test]
    fn a_board_config_connect_budget_reaches_the_image_rows() {
        let rows = site_rows(SLIRP, "qemu").unwrap();
        assert_eq!(
            rows.get("NROS_ZENOH_CONNECT_TIMEOUT_MS")
                .map(String::as_str),
            Some("10000")
        );
    }

    /// The image's own knob, and `[image_defaults]`'s, win over the board's.
    #[test]
    fn an_images_own_connect_budget_wins_over_its_board_config() {
        let own = format!("{SLIRP}\n[image.qemu.knobs.zenoh]\nconnect_timeout_ms = 3000\n");
        let rows = site_rows(&own, "qemu").unwrap();
        assert_eq!(
            rows.get("NROS_ZENOH_CONNECT_TIMEOUT_MS")
                .map(String::as_str),
            Some("3000")
        );
        let defaults =
            format!("{SLIRP}\n[image_defaults.knobs.zenoh]\nconnect_timeout_ms = 2000\n");
        let rows = site_rows(&defaults, "qemu").unwrap();
        assert_eq!(
            rows.get("NROS_ZENOH_CONNECT_TIMEOUT_MS")
                .map(String::as_str),
            Some("2000")
        );
    }

    /// An image whose RMW is not zenoh gets no row and no refusal, and an
    /// image on another board is untouched.
    #[test]
    fn a_board_config_connect_budget_skips_other_rmws_and_boards() {
        let text = format!(
            "{SLIRP}\n[image.qemu_xrce]\nboard = \"mps2-an385-freertos\"\nrmw = \"xrce\"\n\n\
             [image.linux]\nboard = \"linux\"\n"
        );
        for id in ["qemu_xrce", "linux"] {
            let rows = site_rows(&text, id).unwrap();
            assert!(
                !rows.contains_key("NROS_ZENOH_CONNECT_TIMEOUT_MS"),
                "{id}: {rows:?}"
            );
        }
    }

    /// An image that states no RMW takes `[system]`'s, so an xrce system's
    /// image gets no zenoh row.
    #[test]
    fn a_board_config_connect_budget_follows_the_rmw_ladder() {
        let text = SLIRP.replace("rmw = \"\"", "rmw = \"xrce\"");
        let rows = site_rows(&text, "qemu").unwrap();
        assert!(
            !rows.contains_key("NROS_ZENOH_CONNECT_TIMEOUT_MS"),
            "{rows:?}"
        );
        let text = format!("{SLIRP}\n[image_defaults]\nrmw = \"xrce\"\n");
        let rows = site_rows(&text, "qemu").unwrap();
        assert!(
            !rows.contains_key("NROS_ZENOH_CONNECT_TIMEOUT_MS"),
            "{rows:?}"
        );
    }

    /// The block is still read with its schema: an unknown key is refused,
    /// and a value the registry row does not admit is refused naming the key.
    #[test]
    fn a_board_config_block_is_still_checked() {
        let typo = SLIRP.replace("connect_timeout_ms", "connect_timeout");
        let e = format!("{:#}", site_rows(&typo, "qemu").unwrap_err());
        assert!(e.contains("connect_timeout"), "{e}");
        let bad = SLIRP.replace("10000", "\"ten\"");
        assert!(site_rows(&bad, "qemu").is_err());
    }
}

#[cfg(test)]
mod facade_absence_tests {
    use super::*;

    fn bringup_with(system_toml: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::write(d.path().join("system.toml"), system_toml).expect("write system.toml");
        d
    }

    /// Every REQUIRED field of `[system]`. `domain_id` is one of them, and the
    /// first draft of these tests omitted it: `SystemToml` then failed to parse,
    /// `declared_capabilities` returned empty for both spellings, and the tests
    /// looked like they had caught a production bug. They had caught a bad
    /// fixture. Keep this complete.
    const BASE: &str = r#"
[system]
name = "t"
rmw = "zenoh"
domain_id = 0
"#;

    /// The form that produced the `host-tests` red: capabilities declared with
    /// the phase-261 `[system].features` list and no typed block in sight.
    /// Reading only the typed blocks would return empty here and re-open the bug.
    #[test]
    fn phase_261_features_list_is_seen() {
        let d = bringup_with(&format!(
            "{BASE}features = [\"param_services\", \"lifecycle\"]\n"
        ));
        let mut got = declared_capabilities_for(d.path(), None);
        got.sort_unstable();
        // phase-556 W13 -- plus the stock `rosout` and (W11) `sim_time` every
        // image gets.
        assert_eq!(
            got,
            vec!["lifecycle", "param_services", "rosout", "sim_time"]
        );
    }

    /// The deprecated typed `[safety]` block still counts — both spellings
    /// flip the axis. (`[param_services]` was the other typed block; it is
    /// refused since phase-486 W8, so it cannot reach this predicate.)
    #[test]
    fn typed_block_is_seen() {
        let d = bringup_with(&format!(
            "{BASE}node_interfaces = \"none\"\n\n[safety]\nenabled = true\n"
        ));
        assert_eq!(declared_capabilities_for(d.path(), None), vec!["safety"]);
    }

    /// A system that declares nothing keeps the WARNING path: a missing facade
    /// there costs the RMW and the ROS edition, both of which have defaults, and
    /// escalating it would fail builds that are documented to tolerate it.
    #[test]
    fn no_capabilities_is_not_fatal() {
        let d = bringup_with(&format!("{BASE}node_interfaces = \"none\"\n"));
        assert!(declared_capabilities_for(d.path(), None).is_empty());
    }

    /// phase-556 W13 -- `node_interfaces`: (a) absent is the stock set (the
    /// default), (b) `stock` adds the parameter services, `/rosout` and
    /// `use_sim_time`, (c) `none`
    /// removes them, (d) the image's table over `[image_defaults]` over
    /// `[system]`.
    #[test]
    fn the_node_interface_switch_decides_the_stock_axes() {
        let caps = |extra: &str, image: Option<&str>| {
            let d = bringup_with(&format!("{BASE}{extra}"));
            let mut got = declared_capabilities_for(d.path(), image);
            got.sort_unstable();
            got
        };
        assert_eq!(caps("", None), vec!["param_services", "rosout", "sim_time"]);
        assert_eq!(
            caps("node_interfaces = \"stock\"\n", None),
            vec!["param_services", "rosout", "sim_time"]
        );
        assert_eq!(
            caps(
                "features = [\"param_services\", \"lifecycle\"]\nnode_interfaces = \"none\"\n",
                None
            ),
            vec!["lifecycle"]
        );
        let layered = "node_interfaces = \"none\"\n\
                       [image_defaults]\nnode_interfaces = \"stock\"\n\
                       [image.a]\nboard = \"linux\"\n\
                       [image.b]\nboard = \"linux\"\nnode_interfaces = \"none\"\n";
        assert!(caps(layered, None).is_empty(), "system alone");
        assert_eq!(
            caps(layered, Some("a")),
            vec!["param_services", "rosout", "sim_time"],
            "defaults over system"
        );
        assert!(caps(layered, Some("b")).is_empty(), "image over defaults");
    }

    /// Absent or unparseable input must NOT read as "capabilities declared".
    /// This predicate only escalates an existing warning, so silence is the
    /// safe answer; the malformed file is someone else's error to report.
    #[test]
    fn unreadable_system_is_empty_not_fatal() {
        let empty = tempfile::tempdir().expect("tempdir");
        assert!(declared_capabilities_for(empty.path(), None).is_empty());

        let junk = bringup_with("this is not toml {{{");
        assert!(declared_capabilities_for(junk.path(), None).is_empty());
    }
}

#[cfg(test)]
mod retired_table_tests {
    use super::*;

    fn pkg(dir: &std::path::Path) -> Vec<cargo_nano_ros::provider_scan::WorkspacePackage> {
        vec![cargo_nano_ros::provider_scan::WorkspacePackage {
            name: "demo_bringup".to_string(),
            dir: dir.to_path_buf(),
            build_type: None,
            depends: Default::default(),
            build_depends: Default::default(),
        }]
    }

    /// phase-486 W8 — the build path REFUSES a retired table, naming the file
    /// and the replacement. (It used to warn about `[deploy.*]` build fields
    /// here, W1.f's lint; a warning was right while the table still worked.)
    #[test]
    fn the_build_path_refuses_a_retired_table_naming_the_replacement() {
        for (body, names) in [
            (
                "[deploy.legacy]\nkind = \"embedded\"\nboard = \"mps2-an385-freertos\"\n",
                "[image.<id>]",
            ),
            ("[param_services]\n", "features = [\"param_services\"]"),
        ] {
            let d = tempfile::tempdir().expect("tempdir");
            std::fs::write(
                d.path().join("system.toml"),
                format!("[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n{body}"),
            )
            .expect("write");
            let e = format!("{:#}", collect_images(&pkg(d.path())).expect_err("refused"));
            assert!(e.contains("is retired") && e.contains(names), "{e}");
            assert!(e.contains("system.toml"), "names the file: {e}");
        }
    }
}

#[cfg(test)]
mod zephyr_base_tests {
    use super::*;

    /// A west workspace: `zephyr/` and `.west/` (issue 2308).
    fn zdir(base: &std::path::Path, name: &str) -> PathBuf {
        let ws = base.join(name);
        std::fs::create_dir_all(ws.join("zephyr")).expect("mkdir");
        std::fs::create_dir_all(ws.join(".west")).expect("mkdir");
        ws
    }

    /// Issue 2308 -- a Zephyr SOURCE tree with no `.west/` beside it (CI's
    /// sparse header clone) is not a ladder rung, so a build reports "no
    /// workspace" rather than running west against it. The explicit override
    /// still takes one: that is the user's choice, as in the shell resolver.
    #[test]
    fn a_source_tree_without_dot_west_is_not_a_ladder_rung() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("nano-ros");
        std::fs::create_dir_all(root.join("zephyr-workspace/zephyr")).unwrap();
        assert_eq!(
            zephyr_base_with(None, None, None, None, "3.7", &root),
            None,
            "a sparse source tree is not a west workspace"
        );
        let store = tmp.path().join("store");
        std::fs::create_dir_all(store.join("zephyr")).unwrap();
        assert_eq!(
            zephyr_base_with(None, None, None, Some(store.clone()), "3.7", &root),
            None,
            "nor is a store directory without .west/"
        );
        let chosen = tmp.path().join("chosen");
        std::fs::create_dir_all(chosen.join("zephyr")).unwrap();
        assert_eq!(
            zephyr_base_with(
                None,
                None,
                Some(chosen.clone().into_os_string()),
                None,
                "3.7",
                &root
            ),
            Some(chosen.join("zephyr")),
            "the override is taken as stated"
        );
        // Positive control: the same in-repo tree once it is a workspace.
        std::fs::create_dir_all(root.join("zephyr-workspace/.west")).unwrap();
        assert_eq!(
            zephyr_base_with(None, None, None, None, "3.7", &root),
            Some(root.join("zephyr-workspace/zephyr"))
        );
    }

    /// Issue 2877 -- a project that is its own west workspace: `.west/config`
    /// naming `<manifest_dir>/west.yml`, whose `projects` is `projects_yaml`,
    /// and (when `zephyr_at` is given) a Zephyr tree there.
    fn project_ws(
        top: &std::path::Path,
        manifest_dir: &str,
        projects_yaml: &str,
        zephyr_at: Option<&str>,
    ) -> PathBuf {
        std::fs::create_dir_all(top.join(".west")).unwrap();
        std::fs::write(
            top.join(".west/config"),
            format!(
                "[manifest]\npath = {manifest_dir}\nfile = west.yml\n\n[zephyr]\nbase = zephyr\n"
            ),
        )
        .unwrap();
        std::fs::create_dir_all(top.join(manifest_dir)).unwrap();
        std::fs::write(
            top.join(manifest_dir).join("west.yml"),
            format!("manifest:\n  projects:\n{projects_yaml}"),
        )
        .unwrap();
        if let Some(z) = zephyr_at {
            std::fs::create_dir_all(top.join(z)).unwrap();
            std::fs::write(top.join(z).join("Kconfig.zephyr"), "").unwrap();
        }
        std::fs::canonicalize(top).unwrap()
    }

    /// A store workspace that exists (`.west/` beside `zephyr/`).
    fn present_store(base: &std::path::Path) -> PathBuf {
        let store = base.join("store");
        std::fs::create_dir_all(store.join("zephyr")).unwrap();
        std::fs::create_dir_all(store.join(".west")).unwrap();
        store
    }

    const ZEPHYR_PROJECT: &str = "    - name: cmsis\n      path: modules/hal/cmsis\n    - name: zephyr\n      revision: v3.7.0\n";

    /// Issue 2877 -- a nano-ros workspace nested in a west workspace whose
    /// manifest names Zephyr resolves to that workspace's `zephyr/`, ahead of
    /// a store tree that is present, and says it was the project rung.
    #[test]
    fn the_project_s_own_west_workspace_wins_over_the_store() {
        let tmp = tempfile::tempdir().unwrap();
        let top = project_ws(
            &tmp.path().join("island"),
            "actuation_module",
            ZEPHYR_PROJECT,
            Some("zephyr"),
        );
        let root = top.join("actuation_module");
        let store = present_store(tmp.path());
        assert_eq!(
            zephyr_base_rung_with(None, None, None, Some(store.clone()), "3.7", &root),
            Some((
                top.join("zephyr"),
                ZephyrRung::Project {
                    topdir: top.clone()
                }
            ))
        );
        // A workspace deeper under the manifest dir walks up to the same top.
        let deep = root.join("src/controller_bringup");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(
            zephyr_base_with(None, None, None, Some(store.clone()), "3.7", &deep),
            Some(top.join("zephyr"))
        );
        // The line names the tree, the workspace and the store tree passed over.
        let said = project_rung_line(&top.join("zephyr"), &top, &store);
        for want in [
            top.join("zephyr").display().to_string(),
            top.display().to_string(),
            format!("not the store's {}", store.join("zephyr").display()),
            "--zephyr-workspace".to_string(),
        ] {
            assert!(said.contains(&want), "{want}: {said}");
        }
    }

    /// Issue 2877 -- what a user names still wins over the project rung: the
    /// flag, `$ZEPHYR_BASE`, and `$NROS_ZEPHYR_WORKSPACE` (the project rung
    /// sits below the env var, so a build that set it keeps its tree).
    #[test]
    fn a_named_tree_still_wins_over_the_project_west_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let top = project_ws(
            &tmp.path().join("island"),
            "actuation_module",
            ZEPHYR_PROJECT,
            Some("zephyr"),
        );
        let root = top.join("actuation_module");
        let store = present_store(tmp.path());
        let other = zdir(tmp.path(), "other");
        assert_eq!(
            zephyr_base_rung_with(Some(&other), None, None, Some(store.clone()), "3.7", &root),
            Some((other.join("zephyr"), ZephyrRung::Named)),
            "--zephyr-workspace"
        );
        assert_eq!(
            zephyr_base_rung_with(
                None,
                Some(other.join("zephyr").into_os_string()),
                None,
                Some(store.clone()),
                "3.7",
                &root
            ),
            Some((other.join("zephyr"), ZephyrRung::Named)),
            "$ZEPHYR_BASE"
        );
        assert_eq!(
            zephyr_base_rung_with(
                None,
                None,
                Some(other.clone().into_os_string()),
                Some(store),
                "3.7",
                &root
            ),
            Some((other.join("zephyr"), ZephyrRung::Named)),
            "$NROS_ZEPHYR_WORKSPACE"
        );
    }

    /// Issue 2877, the controls -- the store still wins when there is no
    /// project rung: no `.west/` above the workspace; a `.west/` whose
    /// manifest names no `zephyr` project; one that names it before `west
    /// update` made the tree; and a nearer `.west/` without Zephyr in front of
    /// a farther one with it (west's nearest-`.west/` rule: the farther one is
    /// not this project's workspace).
    #[test]
    fn without_a_zephyr_west_workspace_above_the_store_still_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let store = present_store(tmp.path());
        let fallback = Some((store.join("zephyr"), ZephyrRung::Fallback));

        let plain = tmp.path().join("plain/ws");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(
            zephyr_base_rung_with(None, None, None, Some(store.clone()), "3.7", &plain),
            fallback,
            "no .west/ above"
        );

        let no_zephyr = project_ws(
            &tmp.path().join("no_zephyr"),
            "app",
            "    - name: cmsis\n      path: modules/hal/cmsis\n",
            Some("zephyr"),
        );
        assert_eq!(
            zephyr_base_rung_with(
                None,
                None,
                None,
                Some(store.clone()),
                "3.7",
                &no_zephyr.join("app")
            ),
            fallback,
            "a manifest with no zephyr project, even beside a zephyr/ directory"
        );

        let not_updated = project_ws(&tmp.path().join("not_updated"), "app", ZEPHYR_PROJECT, None);
        assert_eq!(
            zephyr_base_rung_with(
                None,
                None,
                None,
                Some(store.clone()),
                "3.7",
                &not_updated.join("app")
            ),
            fallback,
            "zephyr named but not checked out"
        );

        let outer = project_ws(
            &tmp.path().join("outer"),
            "app",
            ZEPHYR_PROJECT,
            Some("zephyr"),
        );
        let inner = project_ws(&outer.join("app/inner"), "m", "    - name: cmsis\n", None);
        assert_eq!(
            zephyr_base_rung_with(None, None, None, Some(store), "3.7", &inner.join("m")),
            fallback,
            "the nearest .west/ decides"
        );
    }

    /// Issue 2877 -- the Zephyr project's own `path:`, and a manifest
    /// repository that is itself Zephyr (`west init` of a Zephyr clone).
    #[test]
    fn the_project_rung_follows_the_manifest_s_zephyr_path() {
        let tmp = tempfile::tempdir().unwrap();
        let moved = project_ws(
            &tmp.path().join("moved"),
            "app",
            "    - name: zephyr\n      path: deps/zephyr\n",
            Some("deps/zephyr"),
        );
        assert_eq!(
            zephyr_base_with(None, None, None, None, "3.7", &moved.join("app")),
            Some(moved.join("deps/zephyr"))
        );

        let selfz = project_ws(
            &tmp.path().join("selfz"),
            "zephyr",
            "    []\n",
            Some("zephyr"),
        );
        std::fs::create_dir_all(selfz.join("zephyr/samples")).unwrap();
        assert_eq!(
            zephyr_base_with(None, None, None, None, "3.7", &selfz.join("zephyr/samples")),
            Some(selfz.join("zephyr"))
        );
    }

    /// The config reader takes a key from its own section only.
    #[test]
    fn a_west_config_value_is_read_from_its_section() {
        let text = "[zephyr]\nbase = zephyr\n# path = no\n[manifest]\npath = actuation_module\nfile=west.yml\n";
        assert_eq!(
            west_config_value(text, "manifest", "path").as_deref(),
            Some("actuation_module")
        );
        assert_eq!(
            west_config_value(text, "manifest", "file").as_deref(),
            Some("west.yml")
        );
        assert_eq!(west_config_value(text, "zephyr", "path"), None);
        assert_eq!(west_config_value(text, "build", "path"), None);
    }

    /// The ladder is `west-fixtures.sh`'s, and what it produces is a
    /// ZEPHYR_BASE — not a `.west/` directory. Measured: with `ZEPHYR_BASE`
    /// exported, `west build` runs from anywhere; without it, west refuses even
    /// inside the repo. That is also why a FREESTANDING application works
    /// (issue 0892 / RFC-0085).
    #[test]
    fn the_ladder_resolves_a_zephyr_not_a_workspace_marker() {
        let base = std::env::temp_dir().join(format!("nros-zb-{}-{}", std::process::id(), line!()));
        let root = base.join("nano-ros");
        std::fs::create_dir_all(&root).expect("mkdir");

        // Nothing anywhere.
        assert_eq!(zephyr_base_with(None, None, None, None, "3.7", &root), None);

        // In-repo `zephyr-workspace/` — the common contributor layout.
        let inrepo = zdir(&root, "zephyr-workspace");
        assert_eq!(
            zephyr_base_with(None, None, None, None, "3.7", &root),
            Some(inrepo.join("zephyr"))
        );

        // `NROS_ZEPHYR_WORKSPACE` — the ESTABLISHED spelling (60 references in
        // the tree), not a new one — outranks the in-repo default.
        let explicit = zdir(&base, "elsewhere");
        assert_eq!(
            zephyr_base_with(
                None,
                None,
                Some(explicit.clone().into_os_string()),
                None,
                "3.7",
                &root
            ),
            Some(explicit.join("zephyr")),
        );

        // An already-exported ZEPHYR_BASE wins outright: the user has chosen.
        let direct = base.join("chosen");
        std::fs::create_dir_all(&direct).expect("mkdir");
        assert_eq!(
            zephyr_base_with(
                None,
                Some(direct.clone().into_os_string()),
                Some(explicit.into_os_string()),
                None,
                "3.7",
                &root
            ),
            Some(direct),
        );

        std::fs::remove_dir_all(&base).ok();
    }

    /// A pointer at something that is not a Zephyr must not be honoured — it is
    /// a typo, and taking it moves the failure into west with a worse message.
    #[test]
    fn a_pointer_without_a_zephyr_dir_is_not_honoured() {
        let base = std::env::temp_dir().join(format!("nros-zb-{}-{}", std::process::id(), line!()));
        let root = base.join("nano-ros");
        let empty = base.join("not-a-workspace");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&empty).expect("mkdir");

        assert_eq!(
            zephyr_base_with(
                None,
                None,
                Some(empty.clone().into_os_string()),
                None,
                "3.7",
                &root
            ),
            None,
            "a workspace with no zephyr/ is not a workspace",
        );
        assert_eq!(
            zephyr_base_with(
                None,
                Some(empty.join("nope").into_os_string()),
                None,
                None,
                "3.7",
                &root
            ),
            None,
            "a ZEPHYR_BASE that does not exist is not a Zephyr",
        );
        std::fs::remove_dir_all(&base).ok();
    }

    /// Issue 3090 -- only the store's own per-line workspace is one `nros build`
    /// keeps patched; a workspace the user owns, or one nested deeper, is not.
    #[test]
    fn only_the_stores_line_workspace_is_kept_patched() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("home");
        let ws44 = zephyr_store_workspace(&store, "4.4");
        std::fs::create_dir_all(&ws44).unwrap();
        assert_eq!(store_workspace_line(&store, &ws44).as_deref(), Some("4.4"));
        let mine = tmp.path().join("my_zephyr_ws");
        std::fs::create_dir_all(&mine).unwrap();
        assert_eq!(store_workspace_line(&store, &mine), None);
        let deeper = ws44.join("modules");
        std::fs::create_dir_all(&deeper).unwrap();
        assert_eq!(store_workspace_line(&store, &deeper), None);
    }

    /// GitHub #6837 -- a private copy `just zephyr private-workspace` made is
    /// kept patched like the store's (a branch's set reaches the tree the run
    /// uses); a user's own workspace, unmarked, still is not.
    #[test]
    fn a_marked_private_copy_is_kept_patched_and_an_unmarked_tree_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let copy = tmp.path().join("zephyr-private").join("3.7");
        std::fs::create_dir_all(&copy).unwrap();
        assert_eq!(private_workspace_line(&copy), None, "unmarked");
        std::fs::write(
            copy.join(PRIVATE_WORKSPACE_MARKER),
            "line=3.7\nsource=/somewhere\n",
        )
        .unwrap();
        assert_eq!(private_workspace_line(&copy).as_deref(), Some("3.7"));
        std::fs::write(copy.join(PRIVATE_WORKSPACE_MARKER), "source=/x\n").unwrap();
        assert_eq!(
            private_workspace_line(&copy),
            None,
            "a marker naming no line"
        );
    }

    /// Issue 1767 item 7 — the rungs below the command's own are
    /// `scripts/lib/zephyr-workspace.sh`'s: the store outranks the checkout
    /// trees, only the selected line's checkout trees are candidates, and a
    /// set `NROS_ZEPHYR_WORKSPACE` ends the ladder.
    #[test]
    fn the_workspace_ladder_is_the_shell_ladder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("nano-ros");
        std::fs::create_dir_all(&root).unwrap();
        let store = tmp.path().join("home");
        let store_37 = zephyr_store_workspace(&store, "3.7");
        assert_eq!(store_37, store.join("workspaces/zephyr/3.7"));

        // A sibling 4.4 tree is NOT a 3.7 answer (a west-manifest mismatch).
        let sib_44 = zdir(tmp.path(), "nano-ros-workspace-4.4");
        assert_eq!(
            zephyr_base_with(None, None, None, Some(store_37.clone()), "3.7", &root),
            None
        );
        assert_eq!(
            zephyr_base_with(None, None, None, None, "4.4", &root),
            Some(sib_44.join("zephyr"))
        );

        // The store outranks the in-repo tree.
        let inrepo = zdir(&root, "zephyr-workspace");
        assert_eq!(
            zephyr_base_with(None, None, None, Some(store_37.clone()), "3.7", &root),
            Some(inrepo.join("zephyr")),
            "an unpopulated store contributes nothing"
        );
        std::fs::create_dir_all(store_37.join("zephyr")).unwrap();
        std::fs::create_dir_all(store_37.join(".west")).unwrap();
        assert_eq!(
            zephyr_base_with(None, None, None, Some(store_37.clone()), "3.7", &root),
            Some(store_37.join("zephyr"))
        );

        // A set override ends the ladder, even over a populated store.
        let missing = tmp.path().join("not-yet-installed");
        assert_eq!(
            zephyr_base_with(
                None,
                None,
                Some(missing.into_os_string()),
                Some(store_37),
                "3.7",
                &root
            ),
            None
        );

        assert_eq!(zephyr_line(None), "3.7");
        assert_eq!(zephyr_line(Some(String::new())), "3.7");
        assert_eq!(zephyr_line(Some("4.4".into())), "4.4");
    }

    /// The board's `[board.zephyr] lines` pick the Zephyr line: the env
    /// chooses among them, the default line wins when listed, else the first
    /// listed; an env line the board does not list is refused; a board that
    /// lists none keeps the env-only rule.
    #[test]
    fn the_board_lines_decide_the_zephyr_line() {
        let only_44 = ["4.4".to_string()];
        let both = ["3.7".to_string(), "4.4".to_string()];
        assert_eq!(board_zephyr_line_with(None, "b", &only_44).unwrap(), "4.4");
        assert_eq!(
            board_zephyr_line_with(Some(String::new()), "b", &only_44).unwrap(),
            "4.4"
        );
        assert_eq!(
            board_zephyr_line_with(Some("4.4".into()), "b", &only_44).unwrap(),
            "4.4"
        );
        let err = board_zephyr_line_with(Some("3.7".into()), "b", &only_44).unwrap_err();
        assert!(
            err.contains("NROS_ZEPHYR_VERSION=3.7") && err.contains("`b`") && err.contains("4.4"),
            "{err}"
        );
        assert_eq!(board_zephyr_line_with(None, "b", &both).unwrap(), "3.7");
        assert_eq!(
            board_zephyr_line_with(Some("4.4".into()), "b", &both).unwrap(),
            "4.4"
        );
        assert_eq!(board_zephyr_line_with(None, "b", &[]).unwrap(), "3.7");
        assert_eq!(
            board_zephyr_line_with(Some("4.4".into()), "b", &[]).unwrap(),
            "4.4"
        );
    }

    /// An out-of-tree board that declares only Zephyr 4.4 resolves the
    /// store's 4.4 workspace with nothing exported, though the 3.7 one is
    /// installed too, and its runtime remedy names that workspace.
    #[test]
    fn an_out_of_tree_4_4_board_resolves_the_4_4_workspace() {
        let t = tempfile::tempdir().unwrap();
        let boards = t.path().join("boards");
        let dir = boards.join("nros-board-xiao-zephyr");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("nros-board.toml"),
            r#"[[board]]
names = ["xiao-zephyr"]
platform = "zephyr"
toolchain = "stable"
entry_kind = "zephyr-staticlib"
supported_netstacks = []
[board.zephyr]
west_board = "xiao_rp2350/rp2350a/m33"
lines = ["4.4"]
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("package.xml"),
            r#"<package format="3"><name>nros_board_xiao_zephyr</name><export><nano_ros_provides kind="board" name="xiao-zephyr"/></export></package>"#,
        )
        .unwrap();
        let nros = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cat =
            crate::orchestration::board_descriptor::BoardCatalog::load_with_extra(&nros, &[boards])
                .unwrap();
        let d = cat
            .descriptors()
            .iter()
            .find(|d| d.answers_to("xiao-zephyr"))
            .expect("the out-of-tree board");

        let line = board_zephyr_line(None, d).unwrap();
        assert_eq!(line, "4.4");
        assert!(board_zephyr_line(Some("3.7".into()), d).is_err());

        let store = t.path().join("store");
        for l in ["3.7", "4.4"] {
            let ws = zephyr_store_workspace(&store, l);
            std::fs::create_dir_all(ws.join("zephyr")).unwrap();
            std::fs::create_dir_all(ws.join(".west")).unwrap();
        }
        let project = t.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let ws44 = zephyr_store_workspace(&store, "4.4");
        let base = zephyr_base_with(
            None,
            None,
            None,
            Some(zephyr_store_workspace(&store, &line)),
            &line,
            &project,
        );
        assert_eq!(base, Some(ws44.join("zephyr")));
        let remedy = zephyr_runtime_remedy(d, base.as_deref());
        assert!(
            remedy.ends_with(&format!("--zephyr-workspace {}", ws44.display())),
            "{remedy}"
        );
    }

    /// GitHub #6837 -- a private-copy run followed by a shared run (and the
    /// reverse) must not refuse: the same line is rebuilt, a different line is
    /// still refused, and a cached tree that is gone is rebuilt.
    #[test]
    fn a_private_copy_then_the_shared_tree_rebuilds_and_another_line_refuses() {
        let td = tempfile::tempdir().unwrap();
        let ver = |p: &std::path::Path, minor: u32| {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(
                p.join("VERSION"),
                format!("VERSION_MAJOR = 3\nVERSION_MINOR = {minor}\nPATCHLEVEL = 2\n"),
            )
            .unwrap();
        };
        let shared = td.path().join("home/workspaces/zephyr/3.7/zephyr");
        let private = td.path().join("build/zephyr-private/3.7/zephyr");
        let other = td.path().join("home/workspaces/zephyr/4.4/zephyr");
        ver(&shared, 7);
        ver(&private, 7);
        ver(&other, 4);
        assert!(
            same_zephyr_line_or_gone(&private, &shared),
            "private then shared"
        );
        assert!(
            same_zephyr_line_or_gone(&shared, &private),
            "shared then private"
        );
        assert!(
            !same_zephyr_line_or_gone(&other, &shared),
            "another line still refuses"
        );
        let gone = td.path().join("gone/zephyr");
        assert!(
            same_zephyr_line_or_gone(&gone, &shared),
            "a removed copy is rebuilt"
        );
        let unreadable = td.path().join("noversion/zephyr");
        std::fs::create_dir_all(&unreadable).unwrap();
        assert!(
            !same_zephyr_line_or_gone(&unreadable, &shared),
            "an unreadable line refuses"
        );
    }

    /// Issue 2916 -- a build dir configured against another Zephyr tree is
    /// reported; the same tree (by another spelling), no cache, and a cache
    /// without the entry are not.
    #[test]
    fn west_cache_reports_only_another_zephyr_tree() {
        let td = tempfile::tempdir().unwrap();
        let z37 = td.path().join("3.7/zephyr");
        let z44 = td.path().join("4.4/zephyr");
        std::fs::create_dir_all(&z37).unwrap();
        std::fs::create_dir_all(&z44).unwrap();
        let dir = td.path().join("b__fvp_west");
        std::fs::create_dir_all(&dir).unwrap();

        assert_eq!(west_cache_other_zephyr_base(&dir, &z37), None, "no cache");
        std::fs::write(
            dir.join("CMakeCache.txt"),
            "CMAKE_GENERATOR:INTERNAL=Ninja\n",
        )
        .unwrap();
        assert_eq!(west_cache_other_zephyr_base(&dir, &z37), None, "no entry");

        std::fs::write(
            dir.join("CMakeCache.txt"),
            format!("ZEPHYR_BASE:PATH={}\n", z44.display()),
        )
        .unwrap();
        assert_eq!(west_cache_other_zephyr_base(&dir, &z37), Some(z44.clone()));
        assert_eq!(west_cache_other_zephyr_base(&dir, &z44), None);
        let dotted = td.path().join("4.4/./zephyr");
        assert_eq!(
            west_cache_other_zephyr_base(&dir, &dotted),
            None,
            "same tree"
        );
    }

    #[test]
    fn a_boards_zephyr_modules_resolve_in_the_west_workspace_or_are_refused() {
        let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&repo).expect("catalog");
        let crate::orchestration::board_descriptor::DeployResolution::Board(d) =
            catalog.resolve_deploy("zephyr")
        else {
            panic!("the `zephyr` board resolves");
        };
        let mut d = d.clone();
        d.zephyr.as_mut().unwrap().modules = vec![
            crate::orchestration::board_descriptor::BoardZephyrModule::Workspace(
                "modules/hal/nxp".to_string(),
            ),
        ];
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("zephyr");
        std::fs::create_dir_all(&base).unwrap();
        // No Zephyr found: nothing to resolve against, nothing passed.
        assert!(board_zephyr_modules(&d, "x", None).unwrap().is_empty());
        // Stated and absent: refused, naming the module.
        let err = board_zephyr_modules(&d, "x", Some(&base)).unwrap_err();
        assert!(err.contains("modules/hal/nxp"), "{err}");
        // Stated and present: resolved under the workspace topdir.
        let m = tmp.path().join("modules/hal/nxp/zephyr");
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(m.join("module.yml"), "name: hal_nxp\n").unwrap();
        assert_eq!(
            board_zephyr_modules(&d, "x", Some(&base)).unwrap(),
            vec![tmp.path().join("modules/hal/nxp")]
        );
        // Issue 3089 -- a module by path, outside the workspace: refused while
        // it has no `zephyr/module.yml`, then passed as the absolute path, after
        // the workspace's modules, in the order the board states them.
        let outside = tmp.path().join("elsewhere/hal_rpi_pico");
        d.zephyr.as_mut().unwrap().modules.push(
            crate::orchestration::board_descriptor::BoardZephyrModule::Path(
                crate::orchestration::board_descriptor::BoardZephyrModulePath {
                    path: outside.display().to_string(),
                },
            ),
        );
        let err = board_zephyr_modules(&d, "x", Some(&base)).unwrap_err();
        assert!(err.contains("elsewhere/hal_rpi_pico"), "{err}");
        std::fs::create_dir_all(outside.join("zephyr")).unwrap();
        std::fs::write(outside.join("zephyr/module.yml"), "name: hal_rpi_pico\n").unwrap();
        assert_eq!(
            board_zephyr_modules(&d, "x", Some(&base)).unwrap(),
            vec![tmp.path().join("modules/hal/nxp"), outside]
        );
    }

    /// Issue 3090 (D3) -- a zephyr-lang-rust copy, either spelling, goes last;
    /// everything else keeps its order.
    #[test]
    fn a_projects_zephyr_lang_rust_goes_last() {
        let mut m = vec![
            PathBuf::from("/p/zephyr-lang-rust"),
            PathBuf::from("/ws/modules/hal/nxp"),
            PathBuf::from("/p/vendor/modules/lang/rust"),
            PathBuf::from("/p/hal_rpi_pico"),
        ];
        lang_rust_last(&mut m);
        assert_eq!(
            m,
            vec![
                PathBuf::from("/ws/modules/hal/nxp"),
                PathBuf::from("/p/hal_rpi_pico"),
                PathBuf::from("/p/zephyr-lang-rust"),
                PathBuf::from("/p/vendor/modules/lang/rust"),
            ]
        );
    }

    #[test]
    fn a_west_build_dir_configured_for_another_application_is_noticed() {
        let tmp = tempfile::tempdir().unwrap();
        let (gen_app, owned_app) = (
            tmp.path().join("build/z/zephyr_entry"),
            tmp.path().join("src/zephyr_entry"),
        );
        std::fs::create_dir_all(&gen_app).unwrap();
        std::fs::create_dir_all(&owned_app).unwrap();
        let dir = tmp.path().join("build/z/b");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            west_cache_other_application(&dir, &owned_app),
            None,
            "no cache"
        );
        std::fs::write(
            dir.join("CMakeCache.txt"),
            format!("APPLICATION_SOURCE_DIR:PATH={}\n", gen_app.display()),
        )
        .unwrap();
        assert_eq!(
            west_cache_other_application(&dir, &gen_app),
            None,
            "same application"
        );
        assert_eq!(
            west_cache_other_application(&dir, &owned_app),
            Some(gen_app)
        );
    }

    #[test]
    fn west_pristine_always_is_only_the_rebuilding_spellings() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for yes in [
            &["-p"][..],
            &["-p", "always"],
            &["-palways"],
            &["--pristine"],
            &["--pristine=always"],
            &["-t", "run", "-p"],
        ] {
            assert!(west_extra_pristine_always(&v(yes)), "{yes:?}");
        }
        for no in [&[][..], &["-p", "auto"], &["-p", "never"], &["-t", "run"]] {
            assert!(!west_extra_pristine_always(&v(no)), "{no:?}");
        }
    }
}

#[cfg(test)]
mod west_application_tests {
    use super::*;

    /// The CMake half of the deploy declaration must be READ, not just the
    /// Cargo half.
    ///
    /// Reading only `Cargo.toml` made the west application resolver silently
    /// Rust-only: five workspaces (`c`, `cpp`, `mixed`, `realtime-c`,
    /// `realtime-cpp`) declare their entry with
    /// `nano_ros_add_executable(... DEPLOY zephyr)` and have no `Cargo.toml`
    /// for it, so every one of them fell through to the bringup directory —
    /// a real directory, so nothing errored and west was simply pointed at the
    /// wrong tree.
    #[test]
    fn a_cmake_entry_declares_its_deploy_token() {
        let text = r#"
cmake_minimum_required(VERSION 3.20.0)
find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
nano_ros_add_executable(zephyr_entry
    BOARD   zephyr
    LANG    c
    DEPLOY  zephyr)
"#;
        assert_eq!(cmake_deploy_token(text).as_deref(), Some("zephyr"));
    }

    /// `DEPLOY` in prose is not a declaration.
    ///
    /// `examples/workspaces/cpp/src/zephyr_entry/CMakeLists.txt` carried the
    /// comment "nano_ros_node_register has no DEPLOY → component-only", one
    /// line above the real call. (phase-470 W5.b3 deleted that package — the
    /// application is generated now, and the generated file carries the same
    /// comment, so the hazard is unchanged and the case is kept.) A file-wide
    /// regex reads the comment as the answer;
    /// scoping to the call arguments is what makes the difference, so it is
    /// what gets tested.
    #[test]
    fn deploy_in_a_comment_is_not_a_declaration() {
        let text = r#"
# nano_ros_node_register has no DEPLOY -> component-only; the sidecar links them.
nano_ros_add_executable(entry
    BOARD zephyr
    DEPLOY zephyr)
"#;
        assert_eq!(cmake_deploy_token(text).as_deref(), Some("zephyr"));

        // …and a file with ONLY the comment declares nothing.
        let comment_only = "# has no DEPLOY zephyr, component-only\n";
        assert_eq!(cmake_deploy_token(comment_only), None);
    }

    /// A file with no entry call at all resolves to nothing rather than
    /// panicking on the `?` chain.
    #[test]
    fn a_plain_cmakelists_declares_nothing() {
        assert_eq!(
            cmake_deploy_token("project(foo)\nadd_executable(a a.c)\n"),
            None
        );
    }

    /// A quoted token is the same token.
    #[test]
    fn a_quoted_deploy_token_is_unquoted() {
        let text = "nano_ros_entry(e\n    DEPLOY \"zephyr\")\n";
        assert_eq!(cmake_deploy_token(text).as_deref(), Some("zephyr"));
    }
}

#[cfg(test)]
mod zephyr_workspace_flag_tests {
    use super::*;

    /// `--zephyr-workspace` outranks both environment variables.
    ///
    /// An env is ambient: it survives a shell, it is not visible in the command
    /// that ran, and one left over from another project would otherwise decide
    /// this build. What the invocation says has to win over what the shell
    /// remembers.
    #[test]
    fn the_flag_outranks_both_env_vars() {
        let tmp = tempfile::tempdir().unwrap();
        let flagged = tmp.path().join("flagged");
        let env_ws = tmp.path().join("from-env");
        std::fs::create_dir_all(flagged.join("zephyr")).unwrap();
        std::fs::create_dir_all(env_ws.join("zephyr")).unwrap();
        let stale_base = tmp.path().join("stale");
        std::fs::create_dir_all(&stale_base).unwrap();

        assert_eq!(
            zephyr_base_with(
                Some(&flagged),
                Some(stale_base.into_os_string()),
                Some(env_ws.into_os_string()),
                None,
                "3.7",
                tmp.path(),
            ),
            Some(flagged.join("zephyr")),
        );
    }

    /// Passing the `zephyr/` directory itself resolves too.
    ///
    /// The flag names a WORKSPACE, but "the directory containing zephyr" and
    /// "the Zephyr directory" are one place under two descriptions, and
    /// confusing them is the commonest way to get this wrong. Refusing would
    /// be pedantry about a distinction only the resolver cares about.
    #[test]
    fn the_flag_also_accepts_the_zephyr_tree_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let zephyr = tmp.path().join("ws").join("zephyr");
        std::fs::create_dir_all(&zephyr).unwrap();
        // `Kconfig.zephyr` is the marker, not the directory NAME — a workspace
        // may check Zephyr out anywhere.
        std::fs::write(zephyr.join("Kconfig.zephyr"), "").unwrap();

        assert_eq!(
            zephyr_base_with(Some(&zephyr), None, None, None, "3.7", tmp.path()),
            Some(zephyr),
        );
    }

    /// A directory that is neither a workspace nor a Zephyr resolves to
    /// nothing, so the caller reports the miss instead of running west against
    /// a path that cannot work.
    #[test]
    fn a_flag_naming_neither_resolves_to_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            zephyr_base_with(Some(&empty), None, None, None, "3.7", tmp.path()),
            None
        );
    }
}

/// phase-420 W7 — the selection verbs, asserted where they are WIRED.
///
/// `builder::discover` unit-tests the filter itself. These assert the two
/// things a unit test of a pure function cannot: that clap spells the flags the
/// way colcon does, and that `plan_builds` actually applies them. This crate
/// has shipped a lint with four passing unit tests and no production caller
/// before (`selection_wiring_tests`, below), which is why the wiring gets its
/// own assertions rather than being assumed.
#[cfg(test)]
mod selection_wiring_tests {
    use super::*;
    use clap::Parser;

    fn args_for(root: &std::path::Path, select: &[&str], up_to: &[&str]) -> Args {
        Args {
            images: Vec::new(),
            workspace: Some(root.to_path_buf()),
            nano_ros_path: None,
            zephyr_workspace: None,
            board: None,
            all: false,
            emit: None,
            dry_run: true,
            verbose: false,
            explain_sizing: false,
            offline: true,
            selection: crate::cmd::build::SelectionArgs {
                packages_select: select.iter().map(|s| (*s).to_string()).collect(),
                packages_up_to: up_to.iter().map(|s| (*s).to_string()).collect(),
                ..Default::default()
            },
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

    fn pkg(root: &std::path::Path, name: &str, depends: &[&str]) {
        let dir = root.join("src").join(name);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let deps: String = depends
            .iter()
            .map(|d| format!("  <depend>{d}</depend>\n"))
            .collect();
        std::fs::write(
            dir.join("package.xml"),
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  \
                 <name>{name}</name>\n  <version>0.0.0</version>\n  \
                 <description>t</description>\n  \
                 <maintainer email=\"a@b.c\">m</maintainer>\n  \
                 <license>Apache-2.0</license>\n{deps}</package>\n"
            ),
        )
        .expect("write package.xml");
    }

    /// colcon's spelling, and both flags taking several names.
    #[test]
    fn the_flags_parse_with_colcons_spelling() {
        let a = Args::try_parse_from([
            "build",
            "--packages-select",
            "talker_pkg",
            "msgs_pkg",
            "--packages-up-to",
            "entry",
        ])
        .expect("parses");
        assert_eq!(a.selection.packages_select, vec!["talker_pkg", "msgs_pkg"]);
        assert_eq!(a.selection.packages_up_to, vec!["entry"]);
        assert!(a.images.is_empty(), "no image was named: {:?}", a.images);
    }

    /// RFC-0117 D7: `--cmake-args=` needs its `=`, one value may hold many
    /// arguments (POSIX-split), the flag repeats, and `--` still hands the
    /// rest to the native tool.
    #[test]
    fn cmake_args_take_equals_values_split_and_repeat() {
        let a = Args::try_parse_from([
            "build",
            "--cmake-args=-DA=1 '-DB=x y'",
            "--packages-skip",
            "other",
            "--cmake-args=-UC",
            "--",
            "-j4",
        ])
        .expect("parses")
        .resolve_cmake_args()
        .expect("resolves");
        assert_eq!(a.cmake_args, vec!["-DA=1", "-DB=x y", "-UC"]);
        assert_eq!(a.native_args, vec!["-j4"]);
        assert_eq!(a.selection.packages_skip, vec!["other"]);
    }

    /// Every `--cmake-args` value goes through the one allowlist.
    #[test]
    fn cmake_args_are_validated() {
        for v in [
            "--cmake-args=-G Ninja",
            "--cmake-args=-DCONFIG_FOO=y",
            "--cmake-args=-DNROS_IMAGE=x",
            "--cmake-args=-DA='unbalanced",
        ] {
            let r = Args::try_parse_from(["build", v])
                .expect("parses")
                .resolve_cmake_args();
            assert!(r.is_err(), "{v} was accepted");
        }
    }

    /// RFC-0117 D7: `--profile=` is the built-in choice `[image.<id>] profile`
    /// takes, for one build; it wins over the image's, and needs its `=`.
    #[test]
    fn profile_flag_overrides_the_images_and_needs_equals() {
        let a = Args::try_parse_from(["build", "--profile=release"]).expect("parses");
        assert_eq!(a.profile_for(Some("dev")), Some("release"));
        let b = Args::try_parse_from(["build"]).expect("parses");
        assert_eq!(b.profile_for(Some("dev")), Some("dev"));
        assert!(Args::try_parse_from(["build", "--profile", "release"]).is_err());
    }

    /// `--cargo-args=` splits and repeats like `--cmake-args=`, and refuses
    /// what D9 refuses before any image is planned.
    #[test]
    fn cargo_args_split_repeat_and_refuse() {
        let a = Args::try_parse_from([
            "build",
            "--cargo-args=--timings -v",
            "--cargo-args=--locked",
        ])
        .expect("parses")
        .resolve_cmake_args()
        .expect("resolves");
        assert_eq!(a.cargo_args, vec!["--timings", "--verbose", "--locked"]);
        for v in [
            "--cargo-args=--target x",
            "--cargo-args=-Zbuild-std",
            "--cargo-args=--release",
        ] {
            let r = Args::try_parse_from(["build", v])
                .expect("parses")
                .resolve_cmake_args();
            assert!(r.is_err(), "{v} was accepted");
        }
    }

    /// Per image: a derived feature and any `rmw-*` feature are refused, and
    /// a bare feature where the root has many packages.
    #[test]
    fn image_cargo_args_refuse_derived_and_unqualified_features() {
        let args = |v: &str| {
            Args::try_parse_from(["build", v])
                .unwrap()
                .resolve_cmake_args()
                .unwrap()
        };
        let derived = || vec!["board-qemu".to_string(), "platform-posix".to_string()];
        assert!(
            image_cargo_args(
                &args("--cargo-args=--features=app/fast"),
                "i",
                derived(),
                true
            )
            .is_ok()
        );
        for (v, multi) in [
            ("--cargo-args=--features=fast", true),
            ("--cargo-args=--features=app/board-qemu", true),
            ("--cargo-args=--features=platform-posix", false),
            ("--cargo-args=--features=rmw-xrce", false),
            ("--cargo-args=--features=app/rmw-zenoh", true),
        ] {
            assert!(
                image_cargo_args(&args(v), "i", derived(), multi).is_err(),
                "{v} was accepted"
            );
        }
        assert!(
            image_cargo_args(&args("--cargo-args=--features=fast"), "i", derived(), false).is_ok()
        );
    }

    /// `--cmake-args=@file`: one argument per line, `#` comments, no nesting.
    #[test]
    fn cmake_args_read_an_args_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.args"), "# comment\n-DA=1\n\n'-DB=x y'\n").unwrap();
        std::fs::write(dir.path().join("n.args"), "@a.args\n").unwrap();
        let got = expand_cmake_args(&["@a.args".into(), "-DC=3".into()], dir.path()).unwrap();
        assert_eq!(got, vec!["-DA=1", "-DB=x y", "-DC=3"]);
        let e = expand_cmake_args(&["@n.args".into()], dir.path())
            .unwrap_err()
            .to_string();
        assert!(e.contains("cannot name another"), "{e}");
    }

    /// colcon's space form is refused with the user's own arguments rewritten,
    /// and the `=` form is not refused.
    #[test]
    fn the_space_separated_form_is_refused_with_the_rewrite() {
        let argv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let msg = refuse_space_separated_args(&argv(&[
            "build",
            "linux",
            "--cmake-args",
            "-DA=1",
            "-DB=x y",
            "--packages-skip",
            "p",
        ]))
        .expect("refused");
        assert!(msg.contains(r#"--cmake-args="-DA=1 '-DB=x y'""#), "{msg}");
        assert!(refuse_space_separated_args(&argv(&["build", "--cmake-args=-DA=1"])).is_none());
        assert!(refuse_space_separated_args(&argv(&["build", "--", "--cmake-args"])).is_none());
    }

    /// `-j 0` is refused by the parser: zero jobs build nothing. `-j N`,
    /// `-jN` and `--jobs N` are one flag.
    #[test]
    fn jobs_must_be_at_least_one() {
        assert!(Args::try_parse_from(["build", "-j", "0"]).is_err());
        for argv in [
            &["build", "-j", "4"][..],
            &["build", "-j4"],
            &["build", "--jobs", "4"],
        ] {
            let a = Args::try_parse_from(argv).expect("parses");
            assert_eq!(a.jobs, Some(4), "{argv:?}");
        }
    }

    /// colcon's `--parallel-workers` is refused by name, before anything
    /// runs, and the refusal names `-j` with the same number.
    #[test]
    fn parallel_workers_is_refused_naming_jobs() {
        let e = Args::try_parse_from(["build", "--parallel-workers", "4"]).unwrap_err();
        let text = e.to_string();
        assert!(text.contains("nros build -j 4"), "{text}");
        let help = <Args as clap::CommandFactory>::command()
            .render_long_help()
            .to_string();
        assert!(!help.contains("--parallel-workers"), "{help}");
        assert!(help.contains("--jobs"), "{help}");
    }

    /// A selection composes with the flags the verb already has — here the
    /// positional image, which must not be swallowed by the multi-valued flag.
    #[test]
    fn an_image_argument_survives_beside_a_selection() {
        let a = Args::try_parse_from(["build", "--packages-up-to", "entry", "--", "-j4"])
            .expect("parses");
        assert_eq!(a.selection.packages_up_to, vec!["entry"]);
        assert_eq!(a.native_args, vec!["-j4"]);

        let b = Args::try_parse_from(["build", "linux", "--packages-select", "talker_pkg"])
            .expect("parses");
        assert_eq!(b.images, vec!["linux"]);
        assert_eq!(b.selection.packages_select, vec!["talker_pkg"]);
    }

    /// `--check` takes its tool only with `=`, so a bare `--check` never
    /// swallows the image name after it.
    #[test]
    fn check_parses_bare_and_with_a_tool() {
        let a = Args::try_parse_from(["build", "--check", "linux"]).expect("parses");
        assert_eq!(a.check, Some(CheckTool::Check));
        assert_eq!(a.images, vec!["linux"]);

        let b = Args::try_parse_from([
            "build",
            "linux",
            "--check=clippy",
            "--",
            "--",
            "-D",
            "warnings",
        ])
        .expect("parses");
        assert_eq!(b.check, Some(CheckTool::Clippy));
        assert_eq!(b.native_args, vec!["--", "-D", "warnings"]);

        let c = Args::try_parse_from(["build", "linux"]).expect("parses");
        assert_eq!(c.check, None);
    }

    /// The wiring: an unknown name must be refused by `plan_builds` itself.
    ///
    /// It is also refused EARLY — before the board catalog, which needs a
    /// nano-ros checkout this temp workspace does not have. If the selection
    /// ran later, this test would see "no nano-ros checkout found" instead, so
    /// the assertion doubles as the ordering check.
    #[test]
    fn plan_builds_refuses_an_unknown_selected_package() {
        let tmp = tempfile::tempdir().expect("tempdir");
        pkg(tmp.path(), "talker_pkg", &[]);
        pkg(tmp.path(), "msgs_pkg", &[]);

        let e = plan_builds(&args_for(tmp.path(), &["talkr_pkg"], &[]))
            .expect_err("an unknown package must not be warned past");
        let msg = format!("{e:#}");
        assert!(msg.contains("no such package"), "{msg}");
        assert!(msg.contains("talker_pkg"), "lists what exists: {msg}");
    }

    /// The other wiring direction: an incomplete `--packages-select` is refused
    /// by `plan_builds`, not left to fail later as a missing artifact.
    #[test]
    fn plan_builds_refuses_a_selection_that_drops_a_dependency() {
        let tmp = tempfile::tempdir().expect("tempdir");
        pkg(tmp.path(), "entry", &["talker_pkg"]);
        pkg(tmp.path(), "talker_pkg", &[]);

        let e = plan_builds(&args_for(tmp.path(), &["entry"], &[]))
            .expect_err("an open selection must not build");
        let msg = format!("{e:#}");
        assert!(msg.contains("entry needs talker_pkg"), "{msg}");
        assert!(msg.contains("--packages-up-to entry"), "{msg}");
    }

    /// And a well-formed selection is NOT refused here — it passes stage 1b and
    /// fails later, which is a different message. Without this, the two tests
    /// above would pass on a `select` that refused everything.
    ///
    /// "Later" is package mode (RFC-0065 D1, phase-445 W5): this workspace has
    /// no bringup, so `nros build` builds each package with its own build file
    /// — and these fixture packages carry only a `package.xml`, so that is the
    /// refusal. It used to be "declares no [image.*]", from the time a
    /// bringup-less workspace was an error rather than colcon's shape.
    #[test]
    fn a_closed_selection_passes_stage_1b() {
        let tmp = tempfile::tempdir().expect("tempdir");
        pkg(tmp.path(), "entry", &["talker_pkg"]);
        pkg(tmp.path(), "talker_pkg", &[]);

        let e = plan_builds(&args_for(tmp.path(), &[], &["entry"]))
            .expect_err("these packages carry no build file");
        let msg = format!("{e:#}");
        assert!(
            !msg.contains("no such package") && !msg.contains("needs talker_pkg"),
            "the selection is closed and must not be the complaint: {msg}"
        );
        assert!(msg.contains("no buildable package"), "{msg}");
    }
}

/// Issue 1206 — the driver loop, which had no test at all.
///
/// `Args { all: false, … }` was the only construction in this file's tests, so
/// every multi-plan path was reached exclusively through `--dry-run`, which
/// `continue`s past the handover and therefore cannot see this class. These
/// assert the non-dry-run path.
#[cfg(test)]
mod multi_image_drive_tests {
    use super::*;
    use crate::builder::handoff::Handoff;

    fn plan(id: &str, hand: Handoff) -> ResolvedBuild {
        ResolvedBuild {
            qualified: format!("demo:{id}"),
            board: "linux".to_string(),
            platform: "posix".to_string(),
            driver: Driver::Cargo,
            handoff: Some(hand),
            rmw: None,
            entry_package: None,
            launch_exec: None,
            target: None,
            profile: None,
            cmake_build_dir: None,
            capabilities: Vec::new(),
            stack_floor_image: None,
            link: None,
            sysroot: None,
            stack_floor: None,
            stack_floor_raise: false,
            kernel: None,
            configure: None,
            entry_root: None,
            record: Default::default(),
            output: None,
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: None,
            package_depends: None,
        }
    }

    fn nullary(program: &str) -> Handoff {
        Handoff::new(program, Vec::<String>::new())
    }

    /// The bug, stated as the invariant it violated: EVERY plan reaches a
    /// handover.
    ///
    /// Before issue 1206's fix this recorded ONE entry — the loop called
    /// `handoff::exec` on every iteration, and the first one never returned,
    /// so plans 2..N were unreachable by construction. Since phase-485 W3 no
    /// plan execs (the project lock is recorded after the build), so this
    /// holds for the last plan too.
    #[test]
    fn every_plan_reaches_a_handover() {
        let plans = vec![
            plan("one", nullary("true")),
            plan("two", nullary("true")),
            plan("three", nullary("true")),
        ];
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        drive(&plans, false, Schedule::default(), &|h| {
            seen.lock().unwrap().push(h.display());
            Ok(())
        })
        .expect("three plans, three handovers");
        let seen = seen.into_inner().unwrap();
        assert_eq!(
            seen.len(),
            3,
            "one handover per plan, not one per invocation: {seen:?}"
        );
    }

    /// `--dry-run` prints and hands over to nothing — the property that keeps
    /// it a print of the real plan rather than a second code path.
    #[test]
    fn a_dry_run_performs_no_handover() {
        let plans = vec![plan("one", nullary("true")), plan("two", nullary("true"))];
        let count = std::sync::atomic::AtomicUsize::new(0);
        drive(&plans, true, Schedule::default(), &|_| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .expect("dry run");
        assert_eq!(count.into_inner(), 0, "a dry run must not run anything");
    }

    fn pkg_plan(name: &str, deps: &[&str]) -> ResolvedBuild {
        let mut p = plan(name, Handoff::new("build", vec![name.to_string()]));
        p.qualified = name.to_string();
        p.package_depends = Some(deps.iter().map(|d| (*d).to_string()).collect());
        p
    }

    /// `--continue-on-error`: the other packages still build, a dependent of
    /// the failed one is skipped, and the run still fails.
    #[test]
    fn continue_on_error_skips_only_the_dependents_of_a_failure() {
        let plans = vec![
            pkg_plan("msgs", &[]),
            pkg_plan("talker", &["msgs"]),
            pkg_plan("other", &[]),
        ];
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let sched = Schedule {
            workers: 1,
            continue_on_error: true,
            jobs: None,
        };
        let e = drive(&plans, false, sched, &|h| {
            let name = h.args[0].to_string_lossy().into_owned();
            seen.lock().unwrap().push(name.clone());
            if name == "msgs" {
                eyre::bail!("boom")
            }
            Ok(())
        })
        .expect_err("one package failed");
        assert_eq!(seen.into_inner().unwrap(), ["msgs", "other"]);
        let msg = format!("{e:#}");
        assert!(msg.contains("1 of 3 failed (msgs)"), "{msg}");
        assert!(msg.contains("not built: talker"), "{msg}");
    }

    /// Without it the first failure still stops everything after it.
    #[test]
    fn without_continue_on_error_a_package_failure_stops_the_run() {
        let plans = vec![pkg_plan("msgs", &[]), pkg_plan("other", &[])];
        let seen = std::sync::atomic::AtomicUsize::new(0);
        let e = drive(&plans, false, Schedule::default(), &|_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            eyre::bail!("boom")
        })
        .expect_err("failed");
        assert_eq!(seen.into_inner(), 1);
        assert!(format!("{e:#}").contains("package 1 of 2"), "{e:#}");
    }

    /// `-j`: independent packages overlap, and a package never starts before
    /// what it depends on has finished.
    #[test]
    fn jobs_overlap_independent_packages_and_respect_edges() {
        use std::sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let plans = vec![
            pkg_plan("left", &[]),
            pkg_plan("right", &[]),
            pkg_plan("joined", &["left", "right"]),
        ];
        let running = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let finished = Mutex::new(Vec::<String>::new());
        let started_c_after = Mutex::new(Vec::<String>::new());
        let sched = Schedule {
            workers: 2,
            continue_on_error: false,
            jobs: None,
        };
        drive(&plans, false, sched, &|h| {
            let name = h.args[0].to_string_lossy().into_owned();
            if name == "joined" {
                *started_c_after.lock().unwrap() = finished.lock().unwrap().clone();
            }
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            // The two independent jobs wait for EACH OTHER rather than sleep
            // a fixed 100 ms: on a loaded host the second job could start
            // after the first had slept out, so a correct scheduler read as
            // serial. A scheduler that never overlaps them still fails, after
            // the deadline, with peak 1.
            if name != "joined" {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while peak.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            running.fetch_sub(1, Ordering::SeqCst);
            finished.lock().unwrap().push(name);
            Ok(())
        })
        .expect("builds");
        assert_eq!(peak.into_inner(), 2, "left and right ran at once");
        let mut before_c = started_c_after.into_inner().unwrap();
        before_c.sort();
        assert_eq!(
            before_c,
            ["left", "right"],
            "joined started only after both deps"
        );
    }

    /// Unset, `-j` is one job per CPU, as cargo and colcon default.
    #[test]
    fn jobs_default_to_the_cpu_count() {
        let cpus = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1);
        assert_eq!(default_jobs(None), cpus);
        assert_eq!(default_jobs(Some(3)), 3);
        let a = Args::try_parse_from(["build"]).expect("parses");
        assert_eq!(Schedule::of(&a, None).workers, cpus);
    }

    /// Every command a plan runs carries the jobserver, built ones included:
    /// asserted on the constructed `Command`, not on a build.
    #[test]
    fn every_step_of_a_plan_gets_the_jobserver() {
        let js =
            crate::builder::jobserver::Jobserver::create(2, crate::builder::jobserver::Style::Fifo)
                .expect("pool");
        let flags = js.makeflags().expect("owned");
        let mut p = plan("one", nullary("cargo"));
        p.configure = Some(nullary("cmake"));
        p.kernel = Some(nullary("make"));
        let mut plans = vec![p];
        share_jobserver(&mut plans, &js.child_env());
        let p = &plans[0];
        for h in [&p.handoff, &p.configure, &p.kernel] {
            let cmd = h.as_ref().unwrap().command();
            let env: Vec<_> = cmd.get_envs().collect();
            for k in ["MAKEFLAGS", "CARGO_MAKEFLAGS"] {
                assert!(
                    env.contains(&(std::ffi::OsStr::new(k), Some(std::ffi::OsStr::new(&flags)))),
                    "{k} on `{}`: {env:?}",
                    h.as_ref().unwrap().display()
                );
            }
            assert!(env.contains(&(std::ffi::OsStr::new("CMAKE_BUILD_PARALLEL_LEVEL"), None)));
        }
    }

    /// With a pool of two tokens, four workers over four independent packages
    /// never run more than two at once: the plans draw from the same pool as
    /// their tools.
    #[test]
    fn the_jobserver_bounds_concurrent_plans() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let js =
            crate::builder::jobserver::Jobserver::create(2, crate::builder::jobserver::Style::Fifo)
                .expect("pool");
        let plans: Vec<_> = ["a", "b", "c", "d"]
            .iter()
            .map(|n| pkg_plan(n, &[]))
            .collect();
        let running = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let sched = Schedule {
            workers: 4,
            continue_on_error: false,
            jobs: Some(&js),
        };
        drive(&plans, false, sched, &|_| {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            // GitHub #7898 -- the plans wait for a second one to be inside
            // rather than sleep a fixed 80 ms: on a loaded host (47
            // runnable) the second plan started after the first had slept
            // out, and a correct bound read as a peak of 1. A pool that lets
            // only one plan in still fails, after the deadline, with peak 1.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while peak.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            // Inside the pair, a window for a THIRD plan to show itself if
            // the pool did not bound them. A wait can only lengthen it, so it
            // cannot fail a correct pool.
            std::thread::sleep(std::time::Duration::from_millis(50));
            running.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        })
        .expect("builds");
        assert_eq!(peak.into_inner(), 2, "two tokens, two plans at once");
        assert_eq!(js.available().unwrap(), 1, "every token came back");
    }

    /// Images never overlap, whatever the worker count: they share a
    /// generated root.
    #[test]
    fn images_build_one_at_a_time_under_any_worker_count() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let plans = vec![plan("one", nullary("true")), plan("two", nullary("true"))];
        let running = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let sched = Schedule {
            workers: 4,
            continue_on_error: false,
            jobs: None,
        };
        drive(&plans, false, sched, &|_| {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(50));
            running.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        })
        .expect("builds");
        assert_eq!(peak.into_inner(), 1);
    }

    /// A failing non-final image stops the run and names itself.
    ///
    /// The exit code used to be image 1's verdict whatever happened later,
    /// because nothing later ever happened.
    #[test]
    fn a_failing_earlier_image_stops_the_run_and_is_named() {
        let plans = vec![plan("one", nullary("true")), plan("two", nullary("true"))];
        let seen = std::sync::atomic::AtomicUsize::new(0);
        let e = drive(&plans, false, Schedule::default(), &|_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            eyre::bail!("boom")
        })
        .expect_err("the first handover failed");
        assert_eq!(
            seen.into_inner(),
            1,
            "nothing after the failure is attempted"
        );
        let msg = format!("{e:#}");
        assert!(msg.contains("demo:one"), "{msg}");
        assert!(msg.contains("image 1 of 2"), "{msg}");
    }

    /// The `Wait` handover really runs the command — no compiler, and the
    /// artifact asserted rather than the intention.
    ///
    /// This is as close as a unit test gets to "assert both artifacts exist":
    /// the project bans compiling inside a test, so the end-to-end form of
    /// that assertion lives in issue 1206's reproduction rather than here.
    /// What is checkable here is that a non-final plan's command executes and
    /// has effects — exactly what did not happen before.
    #[test]
    fn a_waited_handover_actually_runs_the_command() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let marker = tmp.path().join("built");
        perform(&Handoff::new("touch", [marker.clone().into_os_string()])).expect("touch runs");
        assert!(marker.is_file(), "the command ran and had its effect");
    }

    /// And a non-zero exit is a failure, not a silent success — and it carries
    /// the CHILD's status, which `nros build` exits with (what `exec` used to
    /// give for free).
    #[test]
    fn a_waited_handover_fails_with_the_childs_exit_code() {
        let e = perform(&Handoff::new("sh", ["-c", "exit 7"])).expect_err("exits 7");
        let c = e.downcast_ref::<ChildExit>().expect("carries a ChildExit");
        assert_eq!(c.code, 7, "{e:#}");
        assert!(format!("{e:#}").contains("exited 7"), "{e:#}");
    }

    /// phase-588: a proxied build step keeps its output in its log, and a
    /// failure carries that log, so the explanation can read it.
    #[test]
    fn a_proxied_failure_carries_its_log() {
        let _serial = crate::builder::handoff::proxy_test_lock();
        let tmp = tempfile::tempdir().expect("tempdir");
        let log = tmp.path().join("cmake.log");
        let mut h = Handoff::new(
            "sh",
            [
                "-c",
                "echo \"region \\`RAM' overflowed by 64 bytes\"; exit 1",
            ],
        );
        h.log = Some(log.clone());
        let e = perform(&h).expect_err("exits 1");
        let c = e.downcast_ref::<ChildExit>().expect("carries a ChildExit");
        assert_eq!(c.code, 1);
        assert_eq!(c.log.as_deref(), Some(log.as_path()));
        let kept = std::fs::read_to_string(&log).expect("the log is written");
        assert!(kept.contains("overflowed by 64 bytes"), "{kept}");
    }

    /// The explanation prints AFTER the exit line, not above the tool's long
    /// command line, so it is the last thing on the screen.
    #[test]
    fn the_explanation_is_rendered_after_the_exit_line() {
        let c = ChildExit {
            code: 1,
            shown: "west build -d build/x".into(),
            log: None,
            explained: Some("nros build: image `a:b` does not fit its memory\n".into()),
        };
        let s = c.to_string();
        let exit = s.find("exited 1").expect("the exit line");
        let why = s.find("does not fit").expect("the explanation");
        assert!(exit < why, "{s}");
        assert!(s.ends_with("does not fit its memory"), "{s}");
    }
}

/// RFC-0097 D11's BUILD half — phase-443 W4.
///
/// `toolchain_pin_dispatch.rs` covers the decision (which outcome each session
/// produces). This covers what `nros build` DOES with it, which is a separate
/// claim and the one that carries the acceptance: a refusal that reaches the
/// user as a printed warning is not a refusal, and every test one crate over
/// would still pass.
#[cfg(test)]
mod pin_report_tests {
    use super::report_pin_outcome;
    use crate::orchestration::pin::{Pin, PinOutcome};
    use std::path::PathBuf;

    /// The refusal STOPS the build, and the error the user sees is the full
    /// diagnostic — the variable that decided, the file to write, the escape
    /// hatch — not a summary that sends them looking for it.
    #[test]
    fn a_ci_refusal_becomes_an_error_carrying_the_whole_diagnostic() {
        let outcome = PinOutcome::RefusedInCi {
            version: "0.5.0-nros1".to_string(),
            dir: PathBuf::from("/w/my-robot"),
            var: "CI",
        };
        let err = report_pin_outcome(&outcome).expect_err("a refusal must fail the build");
        let text = format!("{err:#}");
        assert!(
            text.contains("$CI"),
            "name the variable that decided:\n{text}"
        );
        assert!(
            text.contains("version = \"0.5.0-nros1\""),
            "print the pin to write:\n{text}"
        );
        assert!(
            text.contains("NROS_ALLOW_PIN_WRITE_IN_CI"),
            "name the escape hatch:\n{text}"
        );
    }

    /// The negative control, and the reason the refusal is a single arm rather
    /// than "is this CI?" asked here: every other outcome is advisory. A
    /// `report_pin_outcome` that failed on all of them would pass the test
    /// above and break every build in this repository's own CI, which builds
    /// inside a checkout.
    #[test]
    fn every_other_outcome_lets_the_build_proceed() {
        let wrote = PinOutcome::Wrote {
            path: PathBuf::from("/w/my-robot/nros-toolchain.toml"),
            version: "0.5.0-nros1".to_string(),
        };
        assert!(
            report_pin_outcome(&wrote)
                .expect("writing a pin is not a failure")
                .is_some_and(|l| l.contains("0.5.0-nros1")),
            "a written pin is reported"
        );

        let already = PinOutcome::Already(Pin::release(
            PathBuf::from("/w/my-robot/nros-toolchain.toml"),
            "0.5.0-nros1",
        ));
        assert!(
            report_pin_outcome(&already)
                .expect("a pinned project builds")
                .is_some()
        );

        // A contributor is told nothing at all — their nano-ros is the clone
        // they are standing in.
        assert_eq!(
            report_pin_outcome(&PinOutcome::InCheckout(PathBuf::from("/src/nano-ros")))
                .expect("a checkout builds"),
            None
        );

        assert!(
            report_pin_outcome(&PinOutcome::NoRunningVersion)
                .expect("an unpinnable binary still builds")
                .is_some(),
            "the user is warned that the project is still unpinned"
        );
    }
}

/// phase-445 W4b — a single-package example is a workspace of one.
#[cfg(test)]
mod single_package_tests {
    use super::*;

    /// The nano-ros checkout this crate is built from — its board catalog is
    /// what resolves `board = "linux"`.
    fn nros_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap()
    }

    /// A leaf with no `[[component]]`: no model is expected, so the plan needs
    /// no prior `nros sync` and the test needs no resolver.
    fn leaf(parent: &std::path::Path) -> PathBuf {
        let leaf = parent.join("talker");
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        std::fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"demo_talker\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [dependencies]\nnros-board-linux = { version = \"*\" }\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(leaf.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        leaf
    }

    fn args(leaf: &std::path::Path, images: &[&str]) -> Args {
        Args {
            images: images.iter().map(|s| (*s).to_string()).collect(),
            workspace: Some(leaf.to_path_buf()),
            nano_ros_path: Some(nros_root()),
            zephyr_workspace: None,
            board: None,
            all: false,
            emit: None,
            dry_run: true,
            verbose: false,
            explain_sizing: false,
            offline: false,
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

    #[test]
    fn the_leafs_own_manifest_is_built_with_its_generated_settings_from_above() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = leaf(tmp.path());
        let plans = plan_builds(&args(&leaf, &[])).expect("a single-package leaf plans");
        assert_eq!(plans.len(), 1);
        let p = &plans[0];
        assert_eq!(p.driver, Driver::Cargo);
        assert_eq!(p.qualified, "demo_talker:linux");
        let shown = p.handoff.as_ref().unwrap().display();
        assert!(
            shown.contains(
                "cargo build --manifest-path talker/Cargo.toml --config \
                 talker/build/linux/nros-cargo.toml"
            ),
            "{shown}"
        );
        // The leaf's `[workspace]` marker is its own root, not a root build
        // file to retire (RFC-0098 D9 is about workspaces).
        assert!(leaf.join("Cargo.toml").is_file());

        let settings = leaf.join("build/linux/nros-cargo.toml");
        let v: toml::Value = std::fs::read_to_string(&settings)
            .unwrap()
            .parse()
            .expect("the settings file is TOML");
        assert_eq!(v["build"]["target-dir"].as_str(), Some("linux/target"));
        assert_eq!(v["env"]["NROS_BOARD"].as_str(), Some("linux"));
        assert!(
            v["profile"].get("nros-minsizerel").is_some(),
            "the presets travel with the file"
        );
    }

    /// RFC-0135 D8's acceptance: switch a working image to a board that
    /// cannot take it, and every reason is printed at once, before anything
    /// is generated. Here the image keeps its Cyclone RMW, which needs
    /// threads, and its `framework = "zephyr"`, and moves to the bare-metal
    /// board, which has no threads and boots no Zephyr.
    #[test]
    fn switching_to_an_incompatible_board_reports_every_reason_before_building() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = leaf(tmp.path());
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"demo\"\nrmw = \"cyclonedds\"\ndomain_id = 0\n\n\
             [image.linux]\nboard = \"mps2-an385-baremetal\"\n\
             framework = \"zephyr\"\n",
        )
        .unwrap();
        let e = preflight_query(&args(&leaf, &[])).expect_err("incompatible");
        let text = format!("{e}");
        assert!(
            text.starts_with(
                "error[NROS-0015]: image `linux` cannot build for board `mps2-an385-baremetal` \
                 (2 problems)\n  board: "
            ),
            "{text}"
        );
        assert!(
            text.contains("nros-board-mps2-an385/nros-board.toml"),
            "{text}"
        );
        assert!(text.contains("error[NROS-0014]: image `linux`"), "{text}");
        assert!(
            text.contains("error[NROS-0017]: rmw `cyclonedds` needs threads"),
            "{text}"
        );
        assert!(
            !leaf.join("build").exists(),
            "nothing is generated before the check"
        );
    }

    #[test]
    fn an_image_the_leaf_does_not_declare_is_refused_naming_the_one_it_does() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = leaf(tmp.path());
        let e = plan_builds(&args(&leaf, &["esp32"]))
            .expect_err("wrong image")
            .to_string();
        assert!(e.contains("`linux`"), "{e}");
    }

    #[test]
    fn a_leaf_left_unsynced_after_configure_is_an_internal_error() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = leaf(tmp.path());
        let mut sys = std::fs::read_to_string(leaf.join("system.toml")).unwrap();
        sys.push_str("\n[[component]]\npkg = \"demo_talker\"\nname = \"talker\"\n");
        std::fs::write(leaf.join("system.toml"), sys).unwrap();
        // A real build: it configured first, so an unsynced leaf is a bug.
        let mut real = args(&leaf, &[]);
        real.dry_run = false;
        let e = plan_builds(&real).expect_err("no model yet").to_string();
        assert!(
            e.contains("configure ran and left") && e.contains("unsynced — a bug"),
            "{e}"
        );
        // Ruling R43 — a dry run never configured, so it says so and names
        // the step, rather than calling its own design a bug.
        let e = plan_builds(&args(&leaf, &[]))
            .expect_err("no model yet")
            .to_string();
        assert!(
            e.contains("a dry run never configures") && e.contains("nros configure"),
            "{e}"
        );
    }

    /// Issues 1296/1308 — the C/C++ shape of a single-package leaf, with the
    /// `[[component]]` row the converted examples carry. It used to take the
    /// workspace road, which generated a root for a workspace of one and asked
    /// `nros plan` for `<[system] name>/launch/system.launch.xml`, a path
    /// nothing writes ("no SystemModel for `native_c_talker/launch/…`").
    fn c_leaf(parent: &std::path::Path) -> PathBuf {
        let leaf = parent.join("c_talker");
        std::fs::create_dir_all(leaf.join("src")).unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.22)\nproject(native_c_talker C)\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("package.xml"),
            "<package format=\"3\"><name>native_c_talker</name></package>\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"native_c_talker\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [[component]]\npkg = \"native_c_talker\"\nname = \"talker\"\n\n\
             [image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        leaf
    }

    #[test]
    fn a_cmake_leaf_configures_its_own_cmakelists_for_its_image() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = c_leaf(tmp.path());
        let plans = plan_builds(&args(&leaf, &[])).expect("a single-package C leaf plans");
        assert_eq!(plans.len(), 1);
        let p = &plans[0];
        assert_eq!(p.driver, Driver::CMake);
        assert_eq!(p.qualified, "native_c_talker:linux");
        assert_eq!(p.cmake_build_dir.as_deref(), Some("build/linux/cmake"));
        let cfg = p.configure.as_ref().expect("a configure").display();
        assert!(
            cfg.contains("cmake -S . -B build/linux/cmake -DNROS_IMAGE=linux"),
            "the leaf's OWN CMakeLists, for the image it declares: {cfg}"
        );
        assert!(
            !cfg.contains("CMAKE_TOOLCHAIN_FILE"),
            "a host board needs none: {cfg}"
        );
        let build = p.handoff.as_ref().unwrap().display();
        assert!(build.contains("cmake --build build/linux/cmake"), "{build}");
        // Nothing generated a workspace root beside the leaf.
        assert!(!leaf.join("build/posix-zenoh-linux").exists());
    }

    #[test]
    fn a_cmake_leaf_refuses_an_image_it_does_not_declare() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = c_leaf(tmp.path());
        let e = plan_builds(&args(&leaf, &["esp32"]))
            .expect_err("wrong image")
            .to_string();
        assert!(e.contains("[image.esp32]") && e.contains("linux"), "{e}");
    }

    /// `--check` keeps every stage a build runs and changes only cargo's
    /// verb: the same manifest, the same generated settings, the same cwd.
    #[test]
    fn check_swaps_only_the_cargo_verb_of_a_leaf_build() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = leaf(tmp.path());
        let built = plan_builds(&args(&leaf, &[])).expect("plans");
        let built = built[0].handoff.as_ref().unwrap().clone();
        for (tool, verb) in [(CheckTool::Check, "check"), (CheckTool::Clippy, "clippy")] {
            let mut plans = plan_builds(&args(&leaf, &[])).expect("plans");
            retarget_to_check(&mut plans, tool).expect("a cargo image checks");
            let h = plans[0].handoff.as_ref().unwrap();
            assert_eq!(h.args[0], verb);
            assert_eq!(h.args[1..], built.args[1..], "only the verb moves");
            assert_eq!(h.cwd, built.cwd);
            assert!(
                h.display().contains(&format!(
                    "cargo {verb} --manifest-path talker/Cargo.toml --config \
                     talker/build/linux/nros-cargo.toml"
                )),
                "{}",
                h.display()
            );
        }
    }

    #[test]
    fn check_refuses_an_image_cargo_does_not_drive() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = c_leaf(tmp.path());
        let mut plans = plan_builds(&args(&leaf, &[])).expect("plans");
        let e = retarget_to_check(&mut plans, CheckTool::Check)
            .expect_err("cmake has no check")
            .to_string();
        assert!(
            e.contains("native_c_talker:linux") && e.contains("cmake"),
            "names the image and its driver: {e}"
        );
    }
}

#[cfg(test)]
mod owned_entry_tests {
    //! RFC-0071 D19 — which package an image builds when it does not generate
    //! one.
    use super::*;
    use crate::orchestration::image::ImageBlock;

    /// A package deploying to the platform's FAMILY (`DEPLOY threadx`, the
    /// RTOS typed carrier's spelling) belongs to a `threadx-riscv64` image;
    /// one naming another board does not.
    #[test]
    fn a_deploy_token_naming_the_platform_family_is_this_targets() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(deploy_names_target(
            &t(&["threadx"]),
            "rv-virt-threadx",
            "threadx-riscv64"
        ));
        assert!(deploy_names_target(
            &t(&["nuttx"]),
            "qemu-armv7a-nuttx",
            "nuttx"
        ));
        assert!(deploy_names_target(
            &t(&["rv-virt-threadx"]),
            "rv-virt-threadx",
            "threadx-riscv64"
        ));
        assert!(!deploy_names_target(
            &t(&["nuttx"]),
            "rv-virt-threadx",
            "threadx-riscv64"
        ));
        assert!(!deploy_names_target(
            &t(&["mps2-an385-freertos"]),
            "freertos-posix",
            "freertos"
        ));
    }

    #[test]
    fn a_named_entry_resolves_by_directory_or_package_name_and_suppresses_generation() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let pkg = root.join("src/tools/observer");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("Cargo.toml"),
            "[package]\nname = \"message-info-observer\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let named = |e: &str| ImageBlock {
            entry: Some(e.to_string()),
            board: Some("linux".to_string()),
            ..Default::default()
        };
        // By package name, one level down.
        assert_eq!(
            owned_entry_dir(root, &[], "linux", &named("message-info-observer")).unwrap(),
            Some(pkg.clone())
        );
        // By directory name.
        assert_eq!(
            owned_entry_dir(root, &[], "linux", &named("observer")).unwrap(),
            Some(pkg.clone())
        );
        // Two images, one entry: both resolve it and neither generates.
        for id in ["linux", "linux_zero_copy"] {
            assert!(
                generated_outputs(
                    root,
                    &[],
                    id,
                    &named("message-info-observer"),
                    "posix",
                    Driver::Cargo,
                    "b",
                    root
                )
                .is_empty()
            );
        }
        // A name nothing answers is an error naming the image.
        let e = owned_entry_dir(root, &[], "linux", &named("absent")).unwrap_err();
        assert!(e.to_string().contains("[image.linux]"), "{e}");
        // No name and no `src/<id>_entry`: generated.
        let bare = ImageBlock {
            board: Some("linux".to_string()),
            ..Default::default()
        };
        assert_eq!(owned_entry_dir(root, &[], "linux", &bare).unwrap(), None);
    }
}

#[cfg(test)]
mod generated_output_collision_tests {
    //! Issue 1582 — two images that GENERATE into one path.
    use super::*;
    use crate::orchestration::image::ImageBlock;

    fn img(board: &str) -> ImageBlock {
        ImageBlock {
            board: Some(board.to_string()),
            rmw: Some("zenoh".to_string()),
            ..Default::default()
        }
    }

    fn claim(
        root: &Path,
        qual: &str,
        image: &ImageBlock,
        platform: &str,
        driver: Driver,
    ) -> (String, Vec<PathBuf>) {
        let (bringup, id) = qual.split_once(':').expect("qualified");
        (
            qual.to_string(),
            generated_outputs(root, &[], id, image, platform, driver, bringup, root),
        )
    }

    /// The reported shape: `realtime-rust`'s `demo_bringup` and
    /// `derived_bringup` both declared `[image.zephyr]` with no hand-written
    /// application, so both west leaves were configured on ONE generated
    /// directory, and the authored-sched-task image booted `derived-telem_node`.
    #[test]
    fn two_bringups_generating_one_id_collide_on_the_entry() {
        let t = tempfile::tempdir().unwrap();
        let z = img("zephyr");
        let claims = vec![
            claim(t.path(), "demo_bringup:zephyr", &z, "zephyr", Driver::West),
            claim(
                t.path(),
                "derived_bringup:zephyr",
                &z,
                "zephyr",
                Driver::West,
            ),
        ];
        let got = generated_output_collisions(&claims);
        let paths: Vec<String> = got.iter().map(|(p, _)| p.display().to_string()).collect();
        assert_eq!(
            paths,
            vec!["build/zephyr-zenoh/zephyr_entry".to_string()],
            "{got:?}"
        );
        for (_, q) in &got {
            assert_eq!(q, &["demo_bringup:zephyr", "derived_bringup:zephyr"]);
        }
        let msg = generated_output_collision_message(&got).expect("a refusal");
        assert!(msg.contains("GENERATE the same output"), "{msg}");
        assert!(msg.contains("derived_bringup:zephyr"), "{msg}");
    }

    /// The fix: a distinct id is a distinct directory.
    #[test]
    fn distinct_ids_do_not_collide() {
        let t = tempfile::tempdir().unwrap();
        let z = img("zephyr");
        let claims = vec![
            claim(t.path(), "demo_bringup:zephyr", &z, "zephyr", Driver::West),
            claim(
                t.path(),
                "derived_bringup:zephyr_derived",
                &z,
                "zephyr",
                Driver::West,
            ),
        ];
        assert!(generated_output_collisions(&claims).is_empty());
    }

    /// Issue 3121 -- a hand-written entry in a `--base-paths` root suppresses
    /// generation as one under `src/` does: the build's own lookup decides,
    /// so the generated paths an image claims cannot disagree with it.
    #[test]
    fn a_base_paths_hand_written_entry_claims_no_generated_path() {
        let t = tempfile::tempdir().unwrap();
        let entry = t.path().join("peers/zephyr_entry");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("CMakeLists.txt"), "").unwrap();
        let z = img("zephyr");
        let outs = |base: &[PathBuf]| {
            generated_outputs(
                t.path(),
                base,
                "zephyr",
                &z,
                "zephyr",
                Driver::West,
                "b",
                t.path(),
            )
        };
        assert!(outs(&[PathBuf::from("peers")]).is_empty());
        assert!(!outs(&[]).is_empty());
    }

    /// The claimed entry dir is the one the build WRITES, not a parallel
    /// spelling of it: both come from `generated_entry_dir`.
    #[test]
    fn the_claimed_entry_dir_is_the_generated_one() {
        let t = tempfile::tempdir().unwrap();
        let z = img("zephyr");
        let outs = generated_outputs(
            t.path(),
            &[],
            "zephyr",
            &z,
            "zephyr",
            Driver::West,
            "b",
            t.path(),
        );
        assert_eq!(
            t.path().join(&outs[0]),
            generated_entry_dir(t.path(), "zephyr", &z, "zephyr")
        );
    }

    /// Issue 2436 -- a hand-written west entry is named as the image, with the
    /// language its own package states: a `CMakeLists.txt` entry is the TYPED
    /// carrier (C++), a `Cargo.toml` one Rust, and neither states none.
    #[test]
    fn a_hand_written_west_entry_is_stated_as_its_image() {
        let t = tempfile::tempdir().unwrap();
        let bringup = t.path().join("src/demo_bringup");
        let app = t.path().join("src/zephyr_entry");
        std::fs::create_dir_all(&app).unwrap();
        let stated = |app: &Path| hand_written_image_args(app, &bringup, "zephyr");
        let base = [
            format!("-DNROS_IMAGE_SYSTEM_DIR={}", bringup.display()),
            "-DNROS_IMAGE=zephyr".to_string(),
        ];
        assert_eq!(
            stated(&app),
            base.to_vec(),
            "no build file states no language"
        );
        std::fs::write(app.join("CMakeLists.txt"), "").unwrap();
        let mut cpp = base.to_vec();
        cpp.push("-DNROS_IMAGE_LANGUAGE=cpp".to_string());
        assert_eq!(
            stated(&app),
            cpp,
            "a C entry is still the TYPED C++ carrier"
        );
        std::fs::write(app.join("Cargo.toml"), "").unwrap();
        let mut rust = base.to_vec();
        rust.push("-DNROS_IMAGE_LANGUAGE=rust".to_string());
        assert_eq!(stated(&app), rust);
    }

    /// `realtime-c`'s shape, which is legal: ONE hand-written application
    /// serving two bringups. It generates nothing, so it claims nothing — each
    /// leaf has its own west build dir and the app picks the bringup itself.
    #[test]
    fn a_hand_written_application_claims_nothing() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("src/zephyr_entry")).unwrap();
        std::fs::write(t.path().join("src/zephyr_entry/CMakeLists.txt"), "").unwrap();
        let z = img("zephyr");
        for d in [Driver::West, Driver::Cargo, Driver::CMake] {
            assert!(
                generated_outputs(t.path(), &[], "zephyr", &z, "zephyr", d, "b", t.path())
                    .is_empty(),
                "{d:?}"
            );
        }
    }

    /// Issue 1288 — the EXPLICIT-ENTRY rung outranks the `<id>_entry` rung.
    ///
    /// `[image.zephyr_robot1] entry = "zephyr_entry_robot1"` was the only
    /// evidence for this precedence, and it was a whole hand-written package.
    /// Here both candidates exist side by side — a package named exactly
    /// `<id>_entry` AND a differently named application the image names — and
    /// the named one must win on both halves of the rule: it is the west
    /// application, and generation (which would otherwise produce or find
    /// `<id>_entry`) does not run.
    #[test]
    fn an_explicit_entry_outranks_the_id_entry_package() {
        let t = tempfile::tempdir().unwrap();
        for name in ["zephyr_robot1_entry", "robot1_app"] {
            let dir = t.path().join("src").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("package.xml"),
                format!(
                    "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                     <version>0.0.0</version>\n  <description>t</description>\n  \
                     <maintainer email=\"a@b.c\">m</maintainer>\n  \
                     <license>Apache-2.0</license>\n</package>\n"
                ),
            )
            .unwrap();
            std::fs::write(dir.join("CMakeLists.txt"), "").unwrap();
        }
        let found = crate::builder::discover::discover(t.path(), &[]).expect("discover");
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&repo).expect("catalog");
        let crate::orchestration::board_descriptor::DeployResolution::Board(descriptor) =
            catalog.resolve_deploy("zephyr")
        else {
            panic!("the `zephyr` board resolves");
        };

        let mut image = img("zephyr");
        image.entry = Some("robot1_app".to_string());
        let app = west_application_dir("zephyr_robot1", &image, descriptor, &found, &catalog, &[])
            .expect("resolves");
        assert_eq!(
            app.as_deref(),
            Some(t.path().join("src/robot1_app").as_path()),
            "the named entry is the application, not `zephyr_robot1_entry`"
        );
        assert!(
            generated_outputs(
                t.path(),
                &[],
                "zephyr",
                &image,
                "zephyr_robot1",
                Driver::West,
                "b",
                t.path()
            )
            .is_empty(),
            "a named entry suppresses generation, so `<id>_entry` cannot win that way either"
        );

        // And the rung is not vacuous: without `entry`, the image is a
        // generation candidate again.
        image.entry = None;
        assert!(
            !generated_outputs(
                t.path(),
                &[],
                "zephyr",
                &image,
                "zephyr_robot1",
                Driver::Cargo,
                "b",
                t.path()
            )
            .is_empty()
        );
    }

    /// On the west road `[image.<id>] entry` names the application and
    /// generation never runs. On the cargo road a named entry that RESOLVES is
    /// built in place of a generated one (RFC-0071 D19, see
    /// `owned_entry_tests`); one that does not resolve fails that image's own
    /// build, so here it still claims the generated path.
    #[test]
    fn a_named_entry_suppresses_generation_on_the_west_road_only() {
        let t = tempfile::tempdir().unwrap();
        let mut z = img("zephyr");
        z.entry = Some("app".to_string());
        assert!(
            generated_outputs(
                t.path(),
                &[],
                "zephyr",
                &z,
                "zephyr",
                Driver::West,
                "b",
                t.path()
            )
            .is_empty()
        );
        assert!(
            !generated_outputs(
                t.path(),
                &[],
                "zephyr",
                &z,
                "zephyr",
                Driver::Cargo,
                "b",
                t.path()
            )
            .is_empty()
        );
    }

    /// cmake: one id is one target in one root. Since issue 2287 a root is per
    /// BRINGUP as well as per board, so the pair `realtime-c`'s `smp_bringup`
    /// used to repeat (one id, one board, two bringups) lands in two roots and
    /// is fine, as the same id on two different boards always was. One
    /// bringup cannot declare one id twice, so a cmake id never collides.
    #[test]
    fn a_cmake_id_never_collides_across_bringups() {
        let t = tempfile::tempdir().unwrap();
        let native = img("native");
        let same = vec![
            claim(
                t.path(),
                "demo_bringup:linux",
                &native,
                "posix",
                Driver::CMake,
            ),
            claim(
                t.path(),
                "smp_bringup:linux",
                &native,
                "posix",
                Driver::CMake,
            ),
        ];
        assert!(generated_output_collisions(&same).is_empty());

        let other = img("mps2-an385-freertos");
        let apart = vec![
            claim(t.path(), "a:x", &native, "posix", Driver::CMake),
            claim(t.path(), "b:x", &other, "freertos", Driver::CMake),
        ];
        assert!(generated_output_collisions(&apart).is_empty());
    }
}

#[cfg(test)]
mod board_heap_tests {
    use super::*;

    /// A nano-ros root holding one board that states `heap_bytes`, loaded the
    /// way `plan_builds` loads it -- so `source` is ROOT-relative.
    fn root_with_board(heap: Option<usize>) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("packages/boards/nros-board-heapy");
        std::fs::create_dir_all(&dir).unwrap();
        let mut text = String::from(
            "[[board]]\nnames = [\"heapy\"]\nplatform = \"freertos\"\ntoolchain = \"stable\"\n\
             entry_kind = \"hosted-main\"\nsupported_netstacks = []\n",
        );
        if let Some(h) = heap {
            text.push_str(&format!("[knobs.memory]\nheap_bytes = {h}\n"));
        }
        std::fs::write(dir.join("nros-board.toml"), text).unwrap();
        std::fs::write(
            dir.join("package.xml"),
            "<package format=\"3\"><name>nros_board_heapy</name><export>\
             <nano_ros_provides kind=\"board\" name=\"heapy\"/></export></package>\n",
        )
        .unwrap();
        t
    }

    fn descriptor(
        root: &std::path::Path,
    ) -> crate::orchestration::board_descriptor::BoardDescriptor {
        let cat = crate::orchestration::board_descriptor::BoardCatalog::load_with_extra(root, &[])
            .unwrap();
        let d = cat
            .descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == "heapy"))
            .expect("the test board")
            .clone();
        assert!(
            !std::path::Path::new(d.source.as_deref().unwrap()).is_absolute(),
            "the premise: an in-tree source is root-relative"
        );
        d
    }

    /// phase-530 W3 (issue 2233) -- the decision a Rust west image's resolve
    /// hands the module: the descriptor's path, or empty for none, and no file
    /// at all for a path cmake cannot quote (the module then decides itself).
    /// An unchanged decision keeps its mtime: the module registers the file as
    /// a configure dependency.
    #[test]
    fn the_sizing_decision_names_one_or_none() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join(RESOLVED_SIZING_DECISION_NAME);
        let d = t.path().join("nros/sizing/zephyr.toml");
        write_sizing_decision(t.path(), Some(&d)).unwrap();
        let named = std::fs::read_to_string(&file).unwrap();
        assert!(
            named.contains(&format!(
                "set(NROS_RESOLVED_SIZING_DESCRIPTOR \"{}\")",
                d.display()
            )),
            "{named}"
        );
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_sizing_decision(t.path(), Some(&d)).unwrap();
        assert_eq!(
            before,
            std::fs::metadata(&file).unwrap().modified().unwrap()
        );
        write_sizing_decision(t.path(), None).unwrap();
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("set(NROS_RESOLVED_SIZING_DESCRIPTOR \"\")")
        );
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_sizing_decision(t.path(), None).unwrap();
        assert_eq!(
            before,
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            "an unchanged \"none\" moved the file a configure depends on"
        );
        // An earlier NAMED decision must not survive a path cmake cannot quote:
        // the decision becomes an explicit none.
        write_sizing_decision(t.path(), Some(&d)).unwrap();
        write_sizing_decision(t.path(), Some(Path::new("/a;b/x.toml"))).unwrap();
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("set(NROS_RESOLVED_SIZING_DESCRIPTOR \"\")"),
            "an unquotable path left the earlier named decision in place"
        );
    }

    /// Issue 1653 -- the heap reaches the configure line from ANY cwd. The
    /// relative `source` used to be opened against the cwd, so from anywhere
    /// but the checkout root the board's heap read as unstated. The test's cwd
    /// is the crate dir, never the temp root, so the old reader fails here.
    #[test]
    fn the_board_heap_resolves_against_the_nano_ros_root_not_the_cwd() {
        let t = root_with_board(Some(65536));
        let d = descriptor(t.path());
        assert_eq!(
            board_heap_configure_arg(&d, "heapy", Some(t.path())),
            "-DNROS_BOARD_HEAP_BUDGET_BYTES=65536"
        );
        assert_eq!(board_heap_budget(&d, "heapy", Some(t.path())), Some(65536));
    }

    /// Negative control: a board that states no heap hands the configure an
    /// EMPTY value -- "nobody said" stays refused (RFC-0100 D6), never a
    /// default -- and an empty value rather than no argument, because a `-D`
    /// is a cache entry and its absence would keep the last build's heap. With
    /// no root to resolve a relative source against, empty too: never a read
    /// relative to whatever the cwd happens to be.
    #[test]
    fn a_board_with_no_heap_clears_the_configure_value() {
        let t = root_with_board(None);
        let d = descriptor(t.path());
        assert_eq!(
            board_heap_configure_arg(&d, "heapy", Some(t.path())),
            "-DNROS_BOARD_HEAP_BUDGET_BYTES="
        );
        let t2 = root_with_board(Some(4096));
        let d2 = descriptor(t2.path());
        assert_eq!(
            board_heap_configure_arg(&d2, "heapy", None),
            "-DNROS_BOARD_HEAP_BUDGET_BYTES="
        );
    }

    /// RFC-0135 D2 -- a board package that ships
    /// `cmake/nano-ros-board-<board>.cmake` beside its board definition gets it
    /// named on the configure line, by absolute path; one that ships none (every
    /// in-tree board) clears the value, because a `-D` is a cache entry.
    #[test]
    fn a_board_packages_own_cmake_module_reaches_the_configure_line() {
        let t = root_with_board(None);
        let d = descriptor(t.path());
        assert_eq!(
            board_module_configure_arg(&d, "heapy", Some(t.path())),
            "-DNROS_BOARD_MODULE=",
            "no module shipped: empty"
        );
        let module = t
            .path()
            .join("packages/boards/nros-board-heapy/cmake/nano-ros-board-heapy.cmake");
        std::fs::create_dir_all(module.parent().unwrap()).unwrap();
        std::fs::write(&module, "# the board's module\n").unwrap();
        assert_eq!(
            board_module_configure_arg(&d, "heapy", Some(t.path())),
            format!("-DNROS_BOARD_MODULE={}", module.display())
        );
        assert_eq!(
            board_module_configure_arg(&d, "heapy", None),
            "-DNROS_BOARD_MODULE=",
            "a relative source with no root to resolve it: never a cwd-relative read"
        );
        // A second definition sharing the package's module names it by
        // `cmake_module`, not by its own key (phase-575 W3).
        let mut shared = d.clone();
        shared.cmake_module = Some("heapy".into());
        assert_eq!(
            board_module_configure_arg(&shared, "heapy-other-compiler", Some(t.path())),
            format!("-DNROS_BOARD_MODULE={}", module.display())
        );
    }

    /// phase-462 W6c -- the board's `[board.rx]` reaches the configure line as
    /// two `-D`s; a board that states none clears BOTH (a `-D` is a cache
    /// entry, so an omitted one keeps the last build's cost).
    #[test]
    fn the_board_rx_cost_reaches_the_configure_line_and_clears_when_unstated() {
        let t = root_with_board(None);
        let mut d = descriptor(t.path());
        assert_eq!(
            board_rx_configure_args(&d),
            [
                "-DNROS_BOARD_RX_FRAME_COST_US=".to_string(),
                "-DNROS_BOARD_RX_FLOOR_US=".to_string(),
            ]
        );
        d.rx = Some(crate::entity_inventory::RxFrameCost {
            frame_cost_us: 940,
            floor_us: None,
        });
        assert_eq!(
            board_rx_configure_args(&d),
            [
                "-DNROS_BOARD_RX_FRAME_COST_US=940".to_string(),
                "-DNROS_BOARD_RX_FLOOR_US=".to_string(),
            ]
        );
        d.rx = Some(crate::entity_inventory::RxFrameCost {
            frame_cost_us: 940,
            floor_us: Some(11_000),
        });
        assert_eq!(
            board_rx_configure_args(&d)[1],
            "-DNROS_BOARD_RX_FLOOR_US=11000"
        );
    }

    /// Issue 2072 -- a board image is configured `Release`, as every fixture
    /// is; a posix image is a host process and keeps cmake's default.
    #[test]
    fn a_board_image_configures_release_and_a_host_one_does_not() {
        for platform in ["freertos", "zephyr", "threadx", "nuttx"] {
            assert_eq!(
                board_build_type_arg(platform).as_deref(),
                Some("-DCMAKE_BUILD_TYPE=Release"),
                "{platform}"
            );
        }
        assert_eq!(board_build_type_arg("posix"), None);
    }

    /// Issue 2623 -- a cargo board image that states no profile builds
    /// `release`, as its cmake twin builds `Release`; a host image keeps
    /// cargo's `dev`, and a profile named after `--` replaces the default or
    /// a stated profile rather than doubling `--profile`.
    #[test]
    fn a_cargo_board_image_defaults_to_release() {
        let none: Vec<String> = Vec::new();
        assert_eq!(cargo_profile_arg(None, "freertos", &none), Some("release"));
        assert_eq!(
            cargo_profile_arg(None, "bare-metal", &none),
            Some("release")
        );
        assert_eq!(cargo_profile_arg(None, "posix", &none), None);
        assert_eq!(
            cargo_profile_arg(Some("dev"), "freertos", &none),
            Some("dev")
        );
        for named in [
            &["--profile", "dev"][..],
            &["--profile=dev"],
            &["--release"],
            &["-r"],
        ] {
            let named: Vec<String> = named.iter().map(|a| a.to_string()).collect();
            assert_eq!(
                cargo_profile_arg(None, "freertos", &named),
                None,
                "{named:?}"
            );
            // A stated profile is replaced too: cargo refuses `--profile` twice.
            assert_eq!(
                cargo_profile_arg(Some("dev"), "freertos", &named),
                None,
                "{named:?}"
            );
        }
        // After `--` an argument is the program's, not cargo's.
        let after: Vec<String> = ["--", "--profile", "dev"]
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(cargo_profile_arg(None, "freertos", &after), Some("release"));
    }

    // GitHub #3899 (issue 2593).
    /// An image's `profile` picks the CMake build type and the runtime crates'
    /// cargo profile together, in either vocabulary. With none, the board
    /// default stands.
    #[test]
    fn an_image_profile_reaches_the_cmake_configure() {
        assert_eq!(
            image_build_type_args("freertos", "an536", Some("nros-relwithdebinfo")).unwrap(),
            [
                "-DCMAKE_BUILD_TYPE=RelWithDebInfo",
                "-DNROS_CARGO_PROFILE=nros-relwithdebinfo"
            ]
        );
        assert_eq!(
            image_build_type_args("posix", "linux", Some("Debug")).unwrap(),
            ["-DCMAKE_BUILD_TYPE=Debug", "-DNROS_CARGO_PROFILE=dev"]
        );
        assert_eq!(
            image_build_type_args("freertos", "an536", None).unwrap(),
            ["-DCMAKE_BUILD_TYPE=Release"]
        );
        assert!(
            image_build_type_args("posix", "linux", None)
                .unwrap()
                .is_empty()
        );
    }

    /// A profile with no C/C++ meaning is refused, naming the CMake spelling,
    /// rather than dropped.
    #[test]
    fn a_profile_a_cmake_build_cannot_apply_is_refused() {
        let e = image_build_type_args("freertos", "an536", Some("my-fast"))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("`my-fast`")
                && e.contains("drop `profile`")
                && e.contains("-DCMAKE_BUILD_TYPE=<type>"),
            "{e}"
        );
    }

    /// Two profiles of one image do not share a configure: the profile is
    /// part of the configuration key, and an image that states none keeps
    /// its coordinate.
    #[test]
    fn the_profile_is_part_of_the_configuration_key() {
        let none = Path::new("/nonexistent");
        let mut a = crate::orchestration::image::ImageBlock {
            board: Some("native".to_string()),
            rmw: Some("zenoh".to_string()),
            ..Default::default()
        };
        let plain = cmake_configuration_key("native", &a, none);
        a.profile = Some("release".to_string());
        let release = cmake_configuration_key("native", &a, none);
        a.profile = Some("dev".to_string());
        let dev = cmake_configuration_key("native", &a, none);
        assert_eq!(plain, "native-zenoh");
        assert!(release.starts_with("native-zenoh-cfg"), "{release}");
        assert_ne!(release, dev);
    }
}

#[cfg(test)]
mod resolve_registered_tests {
    use super::{Driver, RegisteredScope, resolve_composes_registered};

    /// phase-530 W5 (RFC-0120 D5) -- the resolve composes an image over the
    /// population its packages REGISTER exactly where a host configure does:
    /// every C/C++ image whose configure runs `nano_ros_node_register()` and
    /// the entity composer -- the west road (phase-439 W7) AND the cmake road.
    /// Measured before: the cmake workspace `examples/workspaces/cpp`
    /// `linux_xrce` was seeded with the model-only answer (2 nodes) while its
    /// configure composed the 7 registered components (`NodeTableFull` is
    /// what 2 would have been), and the promise check refused the configure:
    /// its root registers every workspace package, the launch closure two.
    #[test]
    fn the_resolve_composes_registered_where_a_configure_does() {
        let root = || std::collections::BTreeSet::from(["talker_pkg".to_string()]);
        assert_eq!(
            resolve_composes_registered(Driver::West, true, root),
            Some(RegisteredScope::LaunchClosure)
        );
        // The cmake root `add_subdirectory()`s the packages its predicate
        // admits, so its configure registers exactly those.
        assert_eq!(
            resolve_composes_registered(Driver::CMake, true, root),
            Some(RegisteredScope::RootPackages(root()))
        );
        // An all-Rust image registers nothing a configure composes.
        assert_eq!(resolve_composes_registered(Driver::West, false, root), None);
        assert_eq!(
            resolve_composes_registered(Driver::CMake, false, root),
            None
        );
        assert_eq!(
            resolve_composes_registered(Driver::Cargo, false, root),
            None
        );
        assert_eq!(resolve_composes_registered(Driver::Cargo, true, root), None);
    }
}

#[cfg(test)]
mod stage4_census_tests {
    use super::{Driver, stage4_checks_census};
    use crate::orchestration::board_descriptor::PlatformKind;

    /// Issue 1419 -- stage 4 checks the census of exactly the cross images no
    /// configure checks: every cargo image, and a west image whose graph is all
    /// Rust (`rust_cargo_application()` calls no `nano_ros_entry()`). Before,
    /// the west road checked nothing, so `realtime-rust`'s `zephyr_derived` --
    /// the one contracted Rust Zephyr image -- was never compared with its code.
    #[test]
    fn stage4_checks_the_census_no_configure_checks() {
        // The Rust Zephyr image: checked here (was: never).
        assert!(stage4_checks_census(
            Driver::West,
            PlatformKind::Zephyr,
            false
        ));
        // A C/C++ Zephyr image: its configure (`nano_ros_entry`) checks it.
        assert!(!stage4_checks_census(
            Driver::West,
            PlatformKind::Zephyr,
            true
        ));
        // Every cross cargo image, as before.
        assert!(stage4_checks_census(
            Driver::Cargo,
            PlatformKind::ThreadxLinux,
            false
        ));
        // cmake images are their configure's; host images are the producer.
        assert!(!stage4_checks_census(
            Driver::CMake,
            PlatformKind::Freertos,
            true
        ));
        assert!(!stage4_checks_census(
            Driver::Cargo,
            PlatformKind::Posix,
            false
        ));
    }

    /// Issue 2137 -- `nros build` takes the census of every CROSS image
    /// itself, on every driver, because the check that follows (stage 4, or
    /// the cmake configure) only reads one. Before, nothing on the user's
    /// `nros sync && nros build` road produced it, so `features`'
    /// `zephyr_rust_qos` refused `census missing` even right after
    /// `--all` had built its host sibling `linux_rust_qos`.
    #[test]
    fn nros_build_takes_the_census_of_every_cross_image() {
        use super::census_take_is_ours_given;
        use std::ffi::OsStr;
        for cross in [
            PlatformKind::Zephyr,
            PlatformKind::ThreadxLinux,
            PlatformKind::Freertos,
        ] {
            assert!(census_take_is_ours_given(cross, None), "{cross:?}");
            assert!(
                census_take_is_ours_given(cross, Some(OsStr::new(""))),
                "{cross:?}: only `done` hands the take to the pre-pass"
            );
        }
        // The host image is the producer: it is never asked for a census.
        assert!(!census_take_is_ours_given(PlatformKind::Posix, None));
        // Under the fixture pre-pass every census is already taken, and the
        // stages run in parallel: a take there would race the native stage.
        assert!(!census_take_is_ours_given(
            PlatformKind::Zephyr,
            Some(OsStr::new("done"))
        ));
    }
}

/// phase-481 W4 (RFC-0098 D12) — per-image cmake configures.
#[cfg(test)]
mod per_image_configure_tests {
    use super::*;
    use crate::orchestration::image::ImageBlock;

    fn image(env: &[(&str, &str)], locator: Option<&str>) -> ImageBlock {
        ImageBlock {
            board: Some("native".to_string()),
            rmw: Some("zenoh".to_string()),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            locator: locator.map(str::to_string),
            ..Default::default()
        }
    }

    /// An image that states nothing gets no `-cfg` suffix, so its key is the
    /// RFC-0070 R2 coordinate alone.
    #[test]
    fn an_image_stating_nothing_keeps_its_coordinate() {
        assert_eq!(
            cmake_configuration_key("native", &image(&[], None), Path::new("/nonexistent")),
            "native-zenoh"
        );
    }

    /// Issue 2287 — the build dir names the bringup after the configuration
    /// key, so two bringups on one board never share a configure. Issue 2702
    /// (ruled 2026-11-22) — and then the image, so every image has a configure
    /// of its own, even beside an image with the same configuration.
    #[test]
    fn the_build_dir_names_the_bringup_and_the_image() {
        let none = Path::new("/nonexistent");
        let plain = image(&[], None);
        assert_eq!(
            cmake_coordinate("native", &plain, "demo_bringup", "linux", none),
            "native-zenoh-demo_bringup-linux"
        );
        assert_ne!(
            cmake_coordinate("native", &plain, "demo_bringup", "linux", none),
            cmake_coordinate("native", &plain, "pubsub_bringup", "linux", none)
        );
        assert_ne!(
            cmake_coordinate("native", &plain, "demo_bringup", "linux", none),
            cmake_coordinate("native", &plain, "demo_bringup", "linux_b", none),
            "two images of one configuration still get a configure each"
        );
        let warn = image(&[("APP_LOG_LEVEL", "warn")], None);
        let keyed = cmake_coordinate("native", &warn, "demo_bringup", "linux", none);
        assert_eq!(
            keyed,
            format!(
                "{}-demo_bringup-linux",
                cmake_configuration_key("native", &warn, none)
            )
        );
        assert_eq!(
            cmake_build_dir_for(
                Driver::CMake,
                "native",
                &plain,
                "demo_bringup",
                "linux",
                none
            )
            .as_deref(),
            Some("build/native-zenoh-demo_bringup-linux/cmake")
        );
    }

    /// Issue 2702 -- the parameter bounds a declaration needs and nothing
    /// states are listed together, each with its floor (the crate's own size,
    /// or the longest seed when that is larger), and a stated one is not.
    #[test]
    fn every_unstated_parameter_bound_is_listed_with_its_floor() {
        use crate::entity_inventory::{DeclaredParam, ParamCapacity, ParamStoreSizing};
        use ros_launch_manifest_model::ParamType;
        let need = |ty| {
            ParamCapacity::NeededBy(DeclaredParam {
                node: "/param_talker".to_string(),
                name: "names".to_string(),
                ty,
            })
        };
        let sizing = ParamStoreSizing {
            declared: 2,
            max_parameters: 3,
            max_param_name_len: 5,
            string_value_len: need(ParamType::StringArray),
            array_len: need(ParamType::DoubleArray),
            string_array_len: need(ParamType::StringArray),
            byte_array_len: ParamCapacity::Unused,
        };
        let long = "x".repeat(300);
        let seeds = vec![
            ("names".to_string(), format!("[left, '{long}']")),
            ("gains".to_string(), format!("[{}]", ["1.0"; 40].join(", "))),
        ];
        let keys = |m: &[(&ParamBound, Option<usize>)]| {
            m.iter()
                .map(|(b, v)| (b.image_key().1, *v))
                .collect::<Vec<_>>()
        };
        // One node: `names` (string array) and `gains` (double array), plus
        // `use_sim_time`.
        let shapes = [[3, 5 + 5 + 12, 0, 0, 0, 0, 1, 1, 1]];
        let missing = unstated_param_bounds(&sizing, &shapes, &seeds, true, |_| None);
        // The inbox is priced at the bounds suggested above, by the formula
        // nros-node checks a stated slot against.
        let priced = nros_params::request_size::worst_request_slot(
            &shapes,
            nros_params::request_size::RequestCaps::clamped(300, 40, 32, 256),
        );
        assert_eq!(
            keys(&missing),
            vec![
                ("max_string_value_bytes", Some(300)),
                ("max_array_len", Some(40)),
                ("max_string_array_len", Some(32)),
                ("service_inbox_bytes", Some(priced)),
            ]
        );
        // A stated bound is not listed, and the price uses its value.
        // Stated under the registry's canonical spelling, whatever it is now.
        let stated = unstated_param_bounds(&sizing, &shapes, &seeds, true, |e| {
            if e == ARRAY_BOUND.env() {
                Some(4)
            } else if e == STRING_VALUE_BOUND.env() {
                Some(16)
            } else {
                None
            }
        });
        let priced_stated = nros_params::request_size::worst_request_slot(
            &shapes,
            nros_params::request_size::RequestCaps::clamped(16, 4, 32, 256),
        );
        assert_eq!(
            keys(&stated),
            vec![
                ("max_string_array_len", Some(32)),
                ("service_inbox_bytes", Some(priced_stated))
            ]
        );
        assert!(priced_stated < priced);

        let header = |b: &ParamBound| format!("[image.mcu.knobs.{}]\n", b.image_key().0);
        let text = param_bounds_refusal("demo_bringup:mcu", "mcu", &missing);
        for want in [
            "image `demo_bringup:mcu`".to_string(),
            header(&STRING_VALUE_BOUND),
            "max_string_value_bytes = 300".to_string(),
            header(&PARAM_INBOX_BOUND),
            "service_inbox_bytes = ".to_string(),
            "suggested floor".to_string(),
        ] {
            assert!(text.contains(&want), "{want:?} missing from:\n{text}");
        }
        assert!(!text.contains("<id>") && !text.contains("NROS_"), "{text}");
        // Each table header once, even when the lines interleave tables.
        let interleaved = [missing[3], missing[0], (&BYTE_ARRAY_BOUND, Some(256))];
        let text = param_bounds_refusal("demo_bringup:mcu", "mcu", &interleaved);
        for h in [header(&STRING_VALUE_BOUND), header(&PARAM_INBOX_BOUND)] {
            assert_eq!(text.matches(h.as_str()).count(), 1, "{h} in:\n{text}");
        }

        // No service shapes is no price: the inbox line is named, commented
        // out and without a value -- never `= 0`, which builds a slot that
        // drops every request.
        let unpriced = unstated_param_bounds(&sizing, &[], &seeds, true, |_| None);
        assert_eq!(unpriced.last().map(|(_, v)| *v), Some(None));
        let text = param_bounds_refusal("demo_bringup:mcu", "mcu", &unpriced);
        assert!(text.contains("# service_inbox_bytes = <bytes>"), "{text}");
        assert!(!text.contains("service_inbox_bytes = 0"), "{text}");

        // A number's spelling does not size the string bound: a long double
        // array alone leaves the string floor at the crate default.
        let numeric = vec![(
            "gains".to_string(),
            format!("[{}]", ["1.000000000000001"; 4].join(", ")),
        )];
        let only_numbers = unstated_param_bounds(&sizing, &shapes, &numeric, true, |_| None);
        assert_eq!(
            (only_numbers[0].0.knob, only_numbers[0].1),
            (STRING_VALUE_BOUND.knob, Some(256))
        );
    }

    /// Every bound names a knob the registry holds, so a rename there moves
    /// the env read and the line printed together.
    #[test]
    fn every_parameter_bound_is_a_registry_knob() {
        for b in [
            &STRING_VALUE_BOUND,
            &ARRAY_BOUND,
            &STRING_ARRAY_BOUND,
            &BYTE_ARRAY_BOUND,
            &PARAM_INBOX_BOUND,
        ] {
            let (group, name) = b.image_key();
            assert!(!group.is_empty() && !name.is_empty(), "{}", b.knob);
            assert!(b.env().starts_with("NROS_"), "{}", b.env());
        }
    }

    /// Issue 2702 -- a tree that outlived the per-bringup layout keeps
    /// `<key>-<bringup>`, holding every image's binary. Building one image
    /// retires it; another image's CURRENT root (`<key>-<bringup>-<image>`,
    /// naming that one image) is left alone.
    #[test]
    fn the_per_bringup_root_is_retired_and_a_per_image_root_kept() {
        let t = tempfile::tempdir().expect("tempdir");
        let build = t.path().join("build");
        let root = |name: &str, images: &str| {
            let d = build.join(name);
            std::fs::create_dir_all(d.join("cmake")).unwrap();
            std::fs::write(
                d.join("CMakeLists.txt"),
                format!(
                    "{}nano_ros_workspace(\n    SYSTEM   demo_bringup\n    IMAGES {images}\n)\n",
                    crate::builder::cmake_root::GENERATED_HEADER
                ),
            )
            .unwrap();
            d
        };
        let old = root("posix-zenoh-linux-demo_bringup", "a b");
        let other = root("posix-zenoh-linux-demo_bringup-b", "b");
        let current = build.join("posix-zenoh-linux-demo_bringup-a");
        std::fs::create_dir_all(&current).unwrap();

        assert_eq!(
            retire_legacy_cmake_root(&build, "posix-zenoh-linux-demo_bringup", &current),
            Some(old.clone())
        );
        assert!(!old.join("CMakeLists.txt").exists() && !old.join("cmake").exists());
        assert_eq!(
            retire_legacy_cmake_root(&build, "posix-zenoh-linux-demo_bringup-b", &current),
            None
        );
        assert!(
            other.join("CMakeLists.txt").is_file(),
            "another image's root stays"
        );
    }

    /// Issue 2928 -- an nros11 per-bringup root also held its shared
    /// configure's resolve (`resolved/<bringup>__union/`), so the retire left
    /// an almost-empty directory. That resolve goes with the root and so does
    /// the directory; a root holding anything else under `resolved/` keeps it
    /// (and the directory), and so does one with a stray file of its own.
    #[test]
    fn an_nros11_root_goes_with_its_own_union_resolve() {
        let t = tempfile::tempdir().expect("tempdir");
        let build = t.path().join("build");
        let current = build.join("posix-zenoh-linux-demo_bringup-a");
        std::fs::create_dir_all(&current).unwrap();
        let nros11 = |name: &str| {
            let d = build.join(name);
            std::fs::create_dir_all(d.join("cmake")).unwrap();
            std::fs::write(
                d.join("CMakeLists.txt"),
                format!(
                    "{}nano_ros_workspace(\n    SYSTEM   demo_bringup\n    IMAGES a\n)\n",
                    crate::builder::cmake_root::GENERATED_HEADER
                ),
            )
            .unwrap();
            let union = d.join("resolved").join("demo_bringup__union");
            std::fs::create_dir_all(&union).unwrap();
            std::fs::write(union.join("resolved.toml"), "").unwrap();
            std::fs::write(union.join("coordinate.toml"), "").unwrap();
            d
        };

        // The measured nros11 shape: header, SYSTEM, cmake/, resolved/<b>__union/.
        let plain = nros11("posix-zenoh-linux-demo_bringup");
        assert_eq!(
            retire_legacy_cmake_root(&build, "posix-zenoh-linux-demo_bringup", &current),
            Some(plain.clone())
        );
        assert!(!plain.exists(), "the whole nros11 root goes");

        // Another bringup's resolve under it is not this root's: it stays.
        let foreign = nros11("posix-zenoh-linux-demo_bringup-x");
        let theirs = foreign.join("resolved").join("other_bringup__union");
        std::fs::create_dir_all(&theirs).unwrap();
        retire_legacy_cmake_root(&build, "posix-zenoh-linux-demo_bringup-x", &current);
        assert!(theirs.is_dir(), "another bringup's resolve stays");
        assert!(
            foreign
                .join("resolved/demo_bringup__union/resolved.toml")
                .is_file(),
            "a mixed resolved/ is kept whole"
        );
        assert!(
            !foreign.join("CMakeLists.txt").exists(),
            "the root itself still retires"
        );

        // A file of its own beside the root keeps the directory.
        let stray = nros11("posix-zenoh-linux-demo_bringup-y");
        std::fs::write(stray.join("notes.txt"), "mine").unwrap();
        retire_legacy_cmake_root(&build, "posix-zenoh-linux-demo_bringup-y", &current);
        assert!(stray.join("notes.txt").is_file() && !stray.join("resolved").exists());
    }

    /// An image renamed or removed from its bringup leaves a per-image root
    /// nothing names again; the next build of that bringup retires it. A
    /// root of an image still declared, another bringup's root, and an older
    /// layout's (the per-image build's own retire) stay.
    #[test]
    fn a_removed_images_root_is_retired_by_its_bringups_next_build() {
        let t = tempfile::tempdir().expect("tempdir");
        let build = t.path().join("build");
        let bringup_dir = t.path().join("src/demo_bringup");
        std::fs::create_dir_all(&bringup_dir).unwrap();
        std::fs::write(
            bringup_dir.join("system.toml"),
            "[image.a]\nboard = \"linux\"\n[image.b]\nboard = \"linux\"\n",
        )
        .unwrap();
        let root = |name: &str, system: &str, images: &str| {
            let d = build.join(name);
            std::fs::create_dir_all(d.join("cmake")).unwrap();
            std::fs::write(
                d.join("CMakeLists.txt"),
                format!(
                    "{}nano_ros_workspace(\n    SYSTEM   {system}\n    IMAGES {images}\n)\n",
                    crate::builder::cmake_root::GENERATED_HEADER
                ),
            )
            .unwrap();
            d
        };
        let current = root("posix-zenoh-linux-demo_bringup-a", "demo_bringup", "a");
        let kept = root("posix-zenoh-linux-demo_bringup-b", "demo_bringup", "b");
        let gone = root("posix-zenoh-linux-demo_bringup-old", "demo_bringup", "old");
        let other = root(
            "posix-zenoh-linux-x-demo_bringup-old",
            "x-demo_bringup",
            "old",
        );
        let layout = root("posix-zenoh-linux-demo_bringup-c", "demo_bringup", "c d");

        retire_orphaned_image_roots(&build, "demo_bringup", &bringup_dir, &current);

        assert!(
            !gone.join("CMakeLists.txt").exists(),
            "a removed image's root goes"
        );
        for d in [&current, &kept, &other, &layout] {
            assert!(d.join("CMakeLists.txt").is_file(), "{} stays", d.display());
        }
    }

    /// Two images whose resolved configuration differs cannot share a
    /// configure; two whose configuration is identical do — however the rows
    /// were spelled in `system.toml` (a `BTreeMap` has no insertion order).
    #[test]
    fn configuration_decides_which_configure_an_image_shares() {
        let warn = cmake_configuration_key(
            "native",
            &image(&[("APP_LOG_LEVEL", "warn")], None),
            Path::new("/nonexistent"),
        );
        let debug = cmake_configuration_key(
            "native",
            &image(&[("APP_LOG_LEVEL", "debug")], None),
            Path::new("/nonexistent"),
        );
        assert!(warn.starts_with("native-zenoh-cfg"), "{warn}");
        assert_ne!(warn, debug);
        let ab = cmake_configuration_key(
            "native",
            &image(&[("A", "1"), ("B", "2")], None),
            Path::new("/nonexistent"),
        );
        let ba = cmake_configuration_key(
            "native",
            &image(&[("B", "2"), ("A", "1")], None),
            Path::new("/nonexistent"),
        );
        assert_eq!(ab, ba);
    }

    /// phase-441 W6 — a bringup's own RMW config is baked once per configure
    /// into the shared backend build, so two bringups whose files differ must
    /// not share one; two with the same bytes still do, and a bringup with no
    /// file (or a file for a backend this image does not use) keeps its path.
    #[test]
    fn a_bringups_rmw_config_is_configuration() {
        let t = tempfile::tempdir().expect("tempdir");
        let bringup = |name: &str, body: Option<&str>| {
            let d = t.path().join(name);
            std::fs::create_dir_all(d.join("rmw")).unwrap();
            if let Some(b) = body {
                std::fs::write(d.join("rmw").join("cyclonedds.xml"), b).unwrap();
            }
            d
        };
        let cyclone = |extra: &[(&str, &str)]| {
            let mut i = image(extra, None);
            i.rmw = Some("cyclonedds".to_string());
            i
        };
        let plain = bringup("plain", None);
        let a = bringup("a", Some("<CycloneDDS>a</CycloneDDS>"));
        let a2 = bringup("a2", Some("<CycloneDDS>a</CycloneDDS>"));
        let b = bringup("b", Some("<CycloneDDS>b</CycloneDDS>"));
        let img = cyclone(&[]);
        let base = cmake_configuration_key("freertos", &img, Path::new("/nonexistent"));
        assert!(!base.contains("-cfg"), "{base}");
        assert_eq!(cmake_configuration_key("freertos", &img, &plain), base);
        let ca = cmake_configuration_key("freertos", &img, &a);
        assert!(ca.starts_with(&format!("{base}-cfg")), "{ca}");
        assert_eq!(ca, cmake_configuration_key("freertos", &img, &a2));
        assert_ne!(ca, cmake_configuration_key("freertos", &img, &b));
        // A zenoh image ignores a bringup's Cyclone file.
        assert_eq!(
            cmake_configuration_key("freertos", &image(&[], None), &a),
            cmake_configuration_key("freertos", &image(&[], None), Path::new("/nonexistent"))
        );
    }

    /// A declared transport's IMPLICATION is configuration too: a serial image
    /// turns smoltcp off in the runtime builds, so it cannot share them with an
    /// IP image — and it reads the same rule the cargo road does.
    #[test]
    fn a_transport_implication_is_configuration() {
        let serial = cmake_configuration_key(
            "native",
            &image(&[], Some("serial/UART_0")),
            Path::new("/nonexistent"),
        );
        assert_ne!(
            serial,
            cmake_configuration_key("native", &image(&[], None), Path::new("/nonexistent"))
        );
        assert_eq!(
            crate::cmd::leaf_settings::image_block_layers(
                None,
                &image(&[], Some("serial/UART_0")),
                None
            )
            .unwrap()
            .get("NROS_ZENOH_NO_SMOLTCP")
            .map(String::as_str),
            Some("1")
        );
    }

    /// The cmake build dir `nros build` uses for one image of a fixture row's
    /// workspace, or `None` when the image is not on a cmake road (or its board
    /// does not resolve). With no `image_id`, the workspace must hold exactly
    /// one image -- a template row names none -- and anything else is an
    /// error naming the row, so a second image cannot make the check vacuous.
    fn fixture_row_cmake_build_dir(
        repo: &std::path::Path,
        catalog: &crate::orchestration::board_descriptor::BoardCatalog,
        dir: &str,
        bringup: Option<&str>,
        image_id: Option<&str>,
        non_rust: bool,
    ) -> Result<Option<String>, String> {
        let ws = repo.join(dir);
        let found = discover::discover(&ws, &[]).expect("discover");
        let bringups = collect_images(&found.packages).expect("images");
        let bringup_name = bringup.map(|b| {
            std::path::Path::new(b)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap()
                .to_string()
        });
        let mut images: Vec<_> = plan::all_images(&bringups)
            .into_iter()
            .filter(|(b, _, id, _)| {
                bringup_name.as_deref().is_none_or(|n| b == n) && image_id.is_none_or(|i| id == i)
            })
            .collect();
        if images.len() != 1 {
            return Err(format!(
                "{dir} {}:{}: {} matching image(s); the row must name exactly one",
                bringup_name.as_deref().unwrap_or("<any bringup>"),
                image_id.unwrap_or("<any image>"),
                images.len()
            ));
        }
        let (b, bd, id, img) = images.remove(0);
        let Ok(d) = crate::orchestration::image::resolve_image_board(catalog, &id, &img) else {
            return Ok(None);
        };
        let platform = d.platform.kebab();
        let driver =
            plan::driver_for_board(platform, d.entry_kind, d.cmake_links_image(), non_rust);
        Ok(driver
            .ok()
            .and_then(|dr| cmake_build_dir_for(dr, platform, &img, &b, &id, &bd)))
    }

    fn fixtures_manifest(repo: &std::path::Path) -> toml::Value {
        toml::from_str(&std::fs::read_to_string(repo.join("examples/fixtures.toml")).unwrap())
            .unwrap()
    }

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap()
    }

    /// The query the fixture manifest asks for a generated cmake image's build
    /// dir (`nros dev image facts --all --json`, read by
    /// `scripts/lib/cmake_build_dirs.py`) is the planner's own
    /// `cmake_build_dir_for`, never a second spelling of it: for every
    /// generated cmake workspace row, the `cmake_build_dir` the query prints
    /// equals what [`fixture_row_cmake_build_dir`] derives. The manifest names
    /// no build dir, so this is what holds the derived value to `nros build`.
    #[test]
    fn the_build_dir_query_is_the_planners_derivation() {
        let repo = repo_root();
        let manifest = fixtures_manifest(&repo);
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&repo).expect("catalog");
        let mut facts: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
        let mut checked = 0usize;
        let mut wrong = Vec::new();
        for row in manifest
            .get("workspace_fixture")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
        {
            let (Some(dir), Some(bringup), Some(image_id)) = (
                row.get("dir").and_then(|v| v.as_str()),
                row.get("bringup").and_then(|v| v.as_str()),
                row.get("image").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            // The row's own language answers "does the image link non-Rust
            // code" — the planner's `image_has_non_rust` closure is local to it.
            // A row's `lang` is also `mixed`, which is no single `Language` and
            // does link non-Rust code — so "non-Rust unless it parses as Rust".
            let non_rust = !matches!(
                row.get("lang")
                    .and_then(|v| v.as_str())
                    .map(nros_lang::Language::parse),
                Some(Ok(nros_lang::Language::Rust))
            );
            let want = match fixture_row_cmake_build_dir(
                &repo,
                &catalog,
                dir,
                Some(bringup),
                Some(image_id),
                non_rust,
            ) {
                Err(e) => {
                    wrong.push(e);
                    continue;
                }
                Ok(None) => continue,
                Ok(Some(want)) => want,
            };
            let rows = facts.entry(dir.to_string()).or_insert_with(|| {
                crate::cmd::image_facts::all_facts(&repo.join(dir), None).expect("image facts")
            });
            let qualified = format!(
                "{}:{image_id}",
                std::path::Path::new(bringup)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap()
            );
            let got = rows
                .iter()
                .find(|f| f["qualified"] == qualified.as_str())
                .and_then(|f| f["cmake_build_dir"].as_str());
            checked += 1;
            if got != Some(want.as_str()) {
                wrong.push(format!(
                    "{dir} {qualified}: the query prints {got:?}, nros build uses {want:?}"
                ));
            }
        }
        assert!(
            checked > 0,
            "no generated cmake workspace row was checked — the walk is vacuous"
        );
        assert!(
            wrong.is_empty(),
            "`nros dev image facts --all --json` disagrees with `cmake_coordinate`:\n  {}",
            wrong.join("\n  ")
        );
    }

    /// Issue 2702 -- a `[[compile_check_fixture]]` row whose `output` sits in a
    /// cmake build dir (a workspace template `nros build` builds) states that
    /// dir too, and nothing checked it: when the coordinate gained the image,
    /// four template rows kept the old dir and their tests read "not built".
    /// The row names no image, so its workspace must hold exactly one.
    #[test]
    fn every_compile_check_row_output_is_under_its_cmake_build_dir() {
        let repo = repo_root();
        let manifest = fixtures_manifest(&repo);
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&repo).expect("catalog");
        let mut checked = 0usize;
        let mut wrong = Vec::new();
        for row in manifest
            .get("compile_check_fixture")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
        {
            let (Some(id), Some(dir), Some(output)) = (
                row.get("id").and_then(|v| v.as_str()),
                row.get("dir").and_then(|v| v.as_str()),
                row.get("output").and_then(|v| v.as_str()),
            ) else {
                continue;
            };
            // Only an output inside a `nros build` coordinate dir, which starts
            // with a platform family (the families `check-cmake-build-dir-literals`
            // reads); a per-package configure (`build/<pkg>/cmake`) and the cargo
            // road (`build/<coord>/<entry>/target/...`) are not one.
            let Some((subdir, _)) = output.split_once("/cmake/") else {
                continue;
            };
            let Some(coord) = subdir.strip_prefix("build/") else {
                continue;
            };
            const FAMILIES: [&str; 6] = [
                "posix-",
                "threadx-",
                "freertos-",
                "nuttx-",
                "bare-metal-",
                "native-",
            ];
            if coord.contains('/') || !FAMILIES.iter().any(|f| coord.starts_with(f)) {
                continue;
            }
            // GitHub #7208 -- a template with several default images names the
            // one its `output` is in.
            let image = row.get("image").and_then(|v| v.as_str());
            match fixture_row_cmake_build_dir(&repo, &catalog, dir, None, image, true) {
                Err(e) => wrong.push(format!("{id}: {e}")),
                Ok(None) => wrong.push(format!(
                    "{id}: output {output:?} is in a cmake build dir, but `nros build` \
                     takes no cmake road for {dir}"
                )),
                Ok(Some(want)) => {
                    checked += 1;
                    if !output.starts_with(&format!("{want}/")) {
                        wrong.push(format!(
                            "{id}: output = {output:?}, nros build uses {want:?}"
                        ));
                    }
                }
            }
        }
        assert!(
            checked > 0,
            "no compile-check row in a cmake build dir was checked — the walk is vacuous"
        );
        assert!(
            wrong.is_empty(),
            "examples/fixtures.toml compile-check `output` disagrees with `cmake_coordinate`:\n  {}",
            wrong.join("\n  ")
        );
    }
}

#[cfg(all(test, unix))]
mod registry_patch_spelling_tests {
    use super::*;

    /// Issue 0849 — a nano-ros root reached through a symlink still spells
    /// every patch row by the checkout's realpath, the spelling the central
    /// `nros-patch.toml` uses. Two spellings in one resolution are two copies
    /// of every core crate, which cargo refuses on `links`.
    #[test]
    fn a_symlinked_nano_ros_root_patches_by_the_real_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let board = real.join("nr/packages/boards/nros-board-x");
        std::fs::create_dir_all(&board).unwrap();
        std::fs::write(
            board.join("Cargo.toml"),
            "[package]\nname = \"nros-board-x\"\n",
        )
        .unwrap();
        let link = tmp.path().join("via-link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let leaf = tmp.path().join("leaf");
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"leaf\"\n\n[dependencies]\nnros-board-x = \"*\"\n",
        )
        .unwrap();
        let rows = registry_patches(&leaf, &link.join("nr"), &leaf);
        assert_eq!(
            rows.get("nros-board-x"),
            Some(&board.canonicalize().unwrap()),
            "{rows:?}"
        );
    }
}

#[cfg(test)]
mod zephyr_leaf_application_tests {
    use super::zephyr_leaf_application;

    /// Issue 2248 -- a second `nros build` of a west image passes no cmake
    /// options when the cache already holds them all, so west re-runs no
    /// CMake.
    #[test]
    fn cmake_args_already_cached_only_when_every_value_matches() {
        let cache = "# comment\n//help\nNROS_IMAGE:STRING=zephyr\nnano_ros_ROOT:PATH=/r\n\
                     EMPTY:STRING=\n\
                     EXTRA_CONF_FILE:STRING=/i/os.conf;/app/prj.conf;/b/nros/zephyr.conf\n\
                     NROS_IMAGE_CONF_FILES:INTERNAL=/i/os.conf\n";
        let b = std::path::Path::new("/b");
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cached = |v: &[&str]| super::cmake_args_already_cached(cache, &a(v), b);
        assert!(cached(&[
            "-DNROS_IMAGE=zephyr",
            "-Dnano_ros_ROOT:PATH=/r",
            "-DEMPTY="
        ]));
        assert!(!cached(&["-DNROS_IMAGE=other"]));
        assert!(!cached(&["-DMISSING=1"]));
        assert!(!cached(&["--trace"]));
        assert!(cached(&[]));
        // The hook's own entries in EXTRA_CONF_FILE are not the caller's.
        assert!(cached(&["-DEXTRA_CONF_FILE=/app/prj.conf"]));
        assert!(!cached(&["-DEXTRA_CONF_FILE=/app/other.conf"]));
    }

    /// Ruling R51 -- a failed first configure leaves `CMakeCache.txt` holding
    /// every `-D` but no `build.ninja`; that dir is NOT configured, so the
    /// options are passed and west configures again.
    #[test]
    fn a_cache_without_its_build_file_is_not_configured() {
        let td = tempfile::tempdir().unwrap();
        let d = td.path();
        let args = vec!["-DNROS_IMAGE=zephyr".to_string()];
        assert!(
            !super::west_build_dir_already_configured(d, &args),
            "no cache"
        );
        std::fs::write(
            d.join("CMakeCache.txt"),
            "CMAKE_GENERATOR:INTERNAL=Ninja\nCMAKE_PROJECT_NAME:STATIC=app\n\
             NROS_IMAGE:STRING=zephyr\n",
        )
        .unwrap();
        assert!(
            !super::west_build_dir_already_configured(d, &args),
            "cache present, build.ninja absent: a failed first configure"
        );
        std::fs::write(d.join("build.ninja"), "").unwrap();
        assert!(super::west_build_dir_already_configured(d, &args));
        assert!(!super::west_build_dir_already_configured(
            d,
            &["-DNROS_IMAGE=other".to_string()]
        ));
        // Makefiles: its own file; an unknown generator: never configured.
        std::fs::write(
            d.join("CMakeCache.txt"),
            "CMAKE_GENERATOR:INTERNAL=Unix Makefiles\nNROS_IMAGE:STRING=zephyr\n",
        )
        .unwrap();
        assert!(!super::west_build_dir_already_configured(d, &args));
        std::fs::write(d.join("Makefile"), "").unwrap();
        assert!(super::west_build_dir_already_configured(d, &args));
        std::fs::write(
            d.join("CMakeCache.txt"),
            "CMAKE_GENERATOR:INTERNAL=Xcode\nNROS_IMAGE:STRING=zephyr\n",
        )
        .unwrap();
        assert!(!super::west_build_dir_already_configured(d, &args));
    }

    /// A standalone Zephyr leaf is its own west application; a workspace
    /// bringup with an ament `CMakeLists.txt`, or one that only mentions
    /// Zephyr in a comment, is not.
    #[test]
    fn only_a_leaf_whose_cmakelists_finds_zephyr_is_its_own_application() {
        let td = tempfile::tempdir().unwrap();
        let leaf = td.path();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.20)\nfind_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})\n",
        )
        .unwrap();
        assert_eq!(zephyr_leaf_application(leaf, leaf).as_deref(), Some(leaf));
        // A bringup INSIDE a workspace never answers for the workspace.
        assert_eq!(
            zephyr_leaf_application(leaf, &leaf.join("src/bringup")),
            None
        );

        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "# not find_package(Zephyr) here\nfind_package(ament_cmake REQUIRED)\n",
        )
        .unwrap();
        assert_eq!(zephyr_leaf_application(leaf, leaf), None);

        std::fs::remove_file(leaf.join("CMakeLists.txt")).unwrap();
        assert_eq!(zephyr_leaf_application(leaf, leaf), None);
    }
}

#[cfg(test)]
mod board_net_file_tests {
    /// RFC-0109 D4 (phase-514 W2) — the workspace road reads an image's
    /// interfaces from the board network file its `os_config` names. The Rust
    /// workspace's multihost pair sits on the `br` network those files define,
    /// each at its own address.
    #[test]
    fn the_workspace_road_resolves_interfaces_from_board_net_files() {
        use nros_board_facts::image_net::Address;
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&repo).expect("catalog");
        let bringup = repo.join("examples/workspaces/rust/src/demo_bringup");
        for (image, host) in [("freertos_br_robot1", 10), ("freertos_br_robot2", 11)] {
            let net = super::workspace_image_net(&catalog, &bringup, image, Some(&repo))
                .expect("resolves")
                .unwrap_or_else(|| panic!("{image} has a network"));
            let eth0 = &net.interfaces[0];
            assert_eq!(eth0.name, "eth0");
            assert_eq!(eth0.network, "br");
            assert_eq!(eth0.address, Address::Static([192, 0, 3, host]), "{image}");
            // RFC-0109 D6 (phase-514 W6) — how the launcher attaches it is the
            // image's `[image.<id>.run] nic`, and a bridge is shared.
            assert_eq!(
                eth0.attach,
                crate::orchestration::image_net::NetAttach::Bridge("qemu-br".into()),
                "{image}"
            );
            assert!(!eth0.per_image, "{image}");
        }
    }

    /// RFC-0109 D9 check 6 (phase-514 W4) — every tracked image names only
    /// layer-1 files its board's network owner reads: Zephyr fragments on a
    /// Zephyr board, board network files on a reference board. The sweep is
    /// the tree's own `system.toml`s, so a migration that put a file on the
    /// wrong board fails here rather than at that image's build.
    #[test]
    fn every_tracked_image_names_layer_1_files_its_board_reads() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&repo).expect("catalog");
        let out = crate::source_stamp::nros_git_command("git")
            .args(["ls-files", "*system.toml"])
            .current_dir(&repo)
            .output()
            .expect("git ls-files");
        let (mut checked, mut problems) = (0, Vec::new());
        for rel in String::from_utf8_lossy(&out.stdout).lines() {
            let path = repo.join(rel);
            let Ok(sys) = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(
                &std::fs::read_to_string(&path).unwrap(),
            ) else {
                continue;
            };
            for (id, img) in sys.resolved_images() {
                let files = img.os_config_files();
                if files.is_empty() {
                    continue;
                }
                let Ok(d) = crate::orchestration::image::resolve_image_board(&catalog, &id, &img)
                else {
                    continue;
                };
                let board = img.board.clone().unwrap_or_default();
                let net = super::descriptor_board_net(d, &board, Some(&repo)).unwrap();
                checked += 1;
                if let Err(e) = net.check_os_config(&files) {
                    problems.push(format!("{rel} [image.{id}]: {e}"));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert!(checked > 50, "the sweep reached only {checked} images");
    }
}

/// phase-460 W1 follow-up -- `nros build` opens a resolved model through the
/// gated door. A refused `nros sync` leaves a marker and no model; the
/// stage-4 entry generator and the single-package road both read that as a
/// refusal (the build stops), never as "nothing to read" or as a cue to
/// resolve one locally.
#[cfg(test)]
mod model_door_tests {
    use super::*;

    fn bringup_with_marker() -> (tempfile::TempDir, std::path::PathBuf, String) {
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src").join("demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        let rel = nros_orchestration_ir::model_location::launch_to_model_rel(&bringup, None, &[])
            .unwrap();
        // The sync rung, holding the marker and no model: what a refused
        // resolve leaves behind (`model_gate::quarantine`).
        let rung = ws
            .path()
            .join("build/nros/models/demo_bringup")
            .join("system_model.yaml");
        std::fs::create_dir_all(rung.parent().unwrap()).unwrap();
        std::fs::write(
            crate::model_gate::marker_path(&rung),
            "check: contract-check\ninput: system.toml\n",
        )
        .unwrap();
        (ws, bringup, rel)
    }

    #[test]
    fn a_refused_model_stops_the_entry_generator() {
        let (_ws, bringup, rel) = bringup_with_marker();
        match open_model(&bringup, &rel, StaleModel::Refuse) {
            Err(ModelDoor::Refused(r)) => {
                assert!(r.to_string().contains("contract-check"), "{r}")
            }
            Err(ModelDoor::Unresolved(e)) => panic!("read as unresolvable: {e}"),
            Ok(p) => panic!("opened {}", p.display()),
        }
    }

    #[test]
    fn a_refused_leaf_model_is_a_refusal_not_an_absence() {
        let (_ws, bringup, _rel) = bringup_with_marker();
        assert!(crate::leaf_entity_env::leaf_model_path(&bringup).is_err());
        assert!(crate::leaf_entity_env::leaf_model(&bringup, None).is_none());
    }
}

#[cfg(test)]
mod nuttx_kernel_step_tests {
    use super::*;

    fn catalog_board(name: &str) -> crate::orchestration::board_descriptor::BoardDescriptor {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .unwrap()
            .descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == name))
            .unwrap_or_else(|| panic!("no `{name}` descriptor"))
            .clone()
    }

    fn env_of(h: &Handoff, key: &str) -> Option<String> {
        h.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.to_string_lossy().into_owned())
    }

    /// Issue 2149 — a cargo-built NuttX image configures its kernel from the
    /// board's own defconfig and per-arch rows, and nothing else gets the step.
    #[test]
    fn a_nuttx_board_configures_its_kernel_from_its_own_facts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");

        let arm = nuttx_kernel_step(&catalog_board("qemu-armv7a-nuttx"), &root)
            .unwrap()
            .expect("a NuttX board has a kernel step");
        assert!(
            arm.display().contains("scripts/nuttx/build-nuttx.sh"),
            "{}",
            arm.display()
        );
        let defconfig = env_of(&arm, "NUTTX_DEFCONFIG").unwrap();
        assert!(
            defconfig.ends_with("nuttx-config/arm/defconfig"),
            "{defconfig}"
        );
        assert!(Path::new(&defconfig).is_file(), "{defconfig}");

        let riscv = nuttx_kernel_step(&catalog_board("rv-virt-nuttx"), &root)
            .unwrap()
            .expect("a NuttX board has a kernel step");
        assert!(
            env_of(&riscv, "NUTTX_DEFCONFIG")
                .unwrap()
                .ends_with("nuttx-config/riscv/defconfig")
        );
        assert_eq!(
            env_of(&riscv, "NUTTX_CROSS").as_deref(),
            Some("riscv-none-elf-gcc")
        );
        assert_eq!(
            env_of(&riscv, "NUTTX_BOARD_MAKEDEFS").as_deref(),
            Some("boards/risc-v/qemu-rv/rv-virt/scripts/Make.defs")
        );

        assert!(
            nuttx_kernel_step(&catalog_board("linux"), &root)
                .unwrap()
                .is_none()
        );
    }
}

/// Issue 2194 -- the workspace cmake road's image rows carry the board rung.
#[cfg(test)]
mod toolchain_change_tests {
    use super::*;

    /// The marker the toolchain file writes makes the dir configurable again
    /// (cache and CMakeFiles gone, outputs kept) and names both compilers;
    /// with no marker the failure is left alone.
    #[test]
    fn a_toolchain_change_marker_clears_the_configure_state_and_only_that() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path();
        assert!(
            reconfigure_after_toolchain_change(b).unwrap().is_none(),
            "no marker, no action"
        );

        std::fs::write(b.join("CMakeCache.txt"), "x").unwrap();
        std::fs::create_dir_all(b.join("CMakeFiles/3.28.0")).unwrap();
        std::fs::write(b.join("CMakeFiles/3.28.0/CMakeCCompiler.cmake"), "x").unwrap();
        std::fs::write(b.join("app.elf"), "built").unwrap();
        std::fs::write(
            b.join(TOOLCHAIN_CHANGED_MARKER),
            "lang=C\nhave=/usr/bin/arm-none-eabi-gcc\nwant=/store/bin/arm-none-eabi-gcc\norigin=SDK store\n",
        )
        .unwrap();
        let msg = reconfigure_after_toolchain_change(b)
            .unwrap()
            .expect("a marker is acted on");
        assert!(
            msg.contains("/usr/bin/arm-none-eabi-gcc")
                && msg.contains("/store/bin/arm-none-eabi-gcc"),
            "{msg}"
        );
        assert!(!b.join("CMakeCache.txt").exists());
        assert!(!b.join("CMakeFiles").exists());
        assert!(!b.join(TOOLCHAIN_CHANGED_MARKER).exists());
        assert!(b.join("app.elf").exists(), "a build output was removed");
        assert!(
            reconfigure_after_toolchain_change(b).unwrap().is_none(),
            "acted on twice"
        );
    }
}

#[cfg(test)]
mod board_knob_rung_tests {
    use super::*;
    use crate::cmd::leaf_settings::{BoardRungCarries, board_rung_tests};

    #[test]
    fn the_workspace_cmake_road_carries_the_board_knobs() {
        let root = board_rung_tests::repo();
        let catalog =
            crate::orchestration::board_descriptor::BoardCatalog::load(&root).expect("catalog");
        let descriptor = crate::cmd::board_facts::resolve_board(&catalog, board_rung_tests::BOARD)
            .expect("the board resolves");
        let image: crate::orchestration::image::ImageBlock = toml::from_str(&format!(
            "board = \"{}\"\nrmw = \"zenoh\"\n",
            board_rung_tests::BOARD
        ))
        .unwrap();
        let bringup = tempfile::tempdir().unwrap();
        let rows = cmake_image_rows(descriptor, Some(&root), "t", &image, bringup.path(), None)
            .expect("rows");
        for (k, v) in board_rung_tests::expected(BoardRungCarries::BoardOnly) {
            assert_eq!(rows.get(&k), Some(&v), "{k}: {rows:?}");
        }
    }
}

/// phase-530 W3 (RFC-0120 D6 case 3) -- a shared cmake configure's union.
#[cfg(test)]
mod coordinate_union_tests {
    use super::*;

    /// A one-component probe, and the listener's wiring over `n` topics.
    fn model(n: usize) -> String {
        let mut s = String::from("meta: { version: 1 }\nstructure:\n  topics:\n");
        for i in 0..n {
            s.push_str(&format!(
                "    /t{i}:\n      type: std_msgs/msg/Int32\n      sub: [/listener/t{i}]\n"
            ));
        }
        s
    }

    fn image(launch: Option<&str>) -> crate::orchestration::image::ImageBlock {
        crate::orchestration::image::ImageBlock {
            launch: launch.map(str::to_string),
            ..Default::default()
        }
    }

    fn max_cbs(dir: &Path) -> String {
        let toml = std::fs::read_to_string(dir.join(crate::resolve::RESOLVED_TOML_NAME)).unwrap();
        toml.lines()
            .find(|l| l.starts_with("max_cbs = "))
            .unwrap_or_else(|| panic!("no derived max_cbs:\n{toml}"))
            .to_string()
    }

    /// Two images on one coordinate whose models disagree: the union states
    /// the LARGER need whichever member is listed last, and `coordinate.toml`
    /// names both.
    #[test]
    fn the_union_takes_the_larger_member_and_names_every_image() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let bringup = root.join("src").join("demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        let models = root.join("build/nros/models/demo_bringup");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("system_model.yaml"), model(3)).unwrap();
        std::fs::write(models.join("small_model.yaml"), model(1)).unwrap();
        let probe = metadata_probe_build_dir(root).join("nros-metadata.json");
        std::fs::create_dir_all(probe.parent().unwrap()).unwrap();
        std::fs::write(
            &probe,
            r#"{"components": [{"name": "listener", "pkg": "demo", "class": "demo::Listener"}]}"#,
        )
        .unwrap();
        let registered: std::collections::BTreeMap<String, PathBuf> =
            [("demo".to_string(), root.join("src/demo"))].into();

        let shared = SharedConfigure::new("demo_bringup", "posix-zenoh-linux");
        let compose = |members: &[CoordinateMember]| {
            resolve_coordinate(
                root,
                &[],
                &shared,
                members,
                &registered,
                nros_lang::Language::C,
                crate::resolve::ImageIdent {
                    bringup: "demo_bringup".into(),
                    entry: "@posix-zenoh-linux".into(),
                    board: "linux".into(),
                    platform: "posix".into(),
                    rmw: "zenoh".into(),
                },
                None,
                None,
                StaleModel::Refuse,
            )
            .expect("the union composes without a refusal")
            .expect("the union is written")
        };
        let member = |id: &str, launch| -> CoordinateMember {
            (
                "demo_bringup".into(),
                bringup.clone(),
                id.into(),
                image(launch),
            )
        };
        let big = member("big", None);
        let small = member("small", Some("small.launch.xml"));

        // Each order: the larger member wins, never the last one composed.
        for members in [
            vec![big.clone(), small.clone()],
            vec![small.clone(), big.clone()],
        ] {
            let dir = compose(&members);
            assert_eq!(dir, coordinate_resolve_dir(root, &shared));
            // The larger member's callbacks plus the stock `/clock` time source
            // (phase-556 W11's `sim_time`, on by default since W13).
            assert_eq!(max_cbs(&dir), "max_cbs = 4");
            let m = read_coordinate_members(&dir).expect("coordinate.toml");
            assert_eq!(m.coordinate, shared.id());
            assert_eq!(
                m.images,
                vec!["demo_bringup:big", "demo_bringup:small"],
                "every image on the coordinate, sorted"
            );
        }
        // The control: each member alone states its own need (each plus the
        // stock `/clock` callback).
        assert_eq!(max_cbs(&compose(&[small])), "max_cbs = 2");
        assert_eq!(max_cbs(&compose(&[big])), "max_cbs = 4");
    }

    /// The members are every image on the coordinate, the ones this build did
    /// not ask for included; another bringup or coordinate is never one.
    #[test]
    fn the_members_are_every_image_on_the_coordinate() {
        let m = |b: &str, id: &str, launch: &str| -> CoordinateMember {
            (b.into(), PathBuf::from(b), id.into(), image(Some(launch)))
        };
        let all = vec![
            m("demo", "asked", "here"),
            m("demo", "not_asked", "here"),
            m("demo", "elsewhere", "there"),
            m("other", "same_coord", "here"),
            m("demo", "no_cmake", "none"),
        ];
        let got = members_on_coordinate(all, "demo", "here", |(_, _, _, img)| {
            match img.launch.as_deref() {
                Some("none") => None,
                l => l.map(str::to_string),
            }
        });
        let ids: Vec<&str> = got.iter().map(|m| m.2.as_str()).collect();
        assert_eq!(ids, ["asked", "not_asked"]);
    }

    /// One plan composes a shared configure's union once, however many of its
    /// images it builds; a second configure is composed on its own.
    #[test]
    fn a_union_is_composed_once_per_plan() {
        let mut unions = CoordinateUnions::default();
        let mut composed = 0;
        let a = SharedConfigure::new("demo", "posix-zenoh-linux");
        let b = SharedConfigure::new("other", "posix-zenoh-linux");
        for shared in [&a, &a, &b, &a] {
            let dir = unions.get_or_compose(shared, || {
                composed += 1;
                Some(PathBuf::from(shared.id()))
            });
            assert_eq!(dir, Some(PathBuf::from(shared.id())));
        }
        assert_eq!(composed, 2);
    }
}

#[cfg(test)]
mod workspace_edition_tests {
    use super::workspace_edition_mismatch;
    use rosidl_codegen::RosEdition;

    #[test]
    fn an_image_of_another_edition_is_refused_naming_both() {
        let msg = workspace_edition_mismatch(
            "talker_bringup:linux_jazzy",
            Some("jazzy"),
            Some(RosEdition::Humble),
        )
        .expect("refused");
        assert!(msg.contains("talker_bringup:linux_jazzy"), "{msg}");
        assert!(
            msg.contains("ROS jazzy") && msg.contains("ROS humble"),
            "{msg}"
        );
        assert!(msg.contains("`[system] ros_edition` is jazzy"), "{msg}");
    }

    #[test]
    fn the_workspace_edition_and_the_unknown_cases_pass() {
        assert_eq!(
            workspace_edition_mismatch("b:linux", Some("humble"), Some(RosEdition::Humble)),
            None
        );
        // No sync yet: nothing to compare against.
        assert_eq!(
            workspace_edition_mismatch("b:linux", Some("jazzy"), None),
            None
        );
        // An edition the build refuses on its own terms.
        assert_eq!(
            workspace_edition_mismatch("b:linux", Some("rolling"), Some(RosEdition::Humble)),
            None
        );
        assert_eq!(
            workspace_edition_mismatch("b:linux", None, Some(RosEdition::Jazzy)),
            None
        );
    }
}

#[cfg(test)]
mod package_closure_tests {
    use super::{
        CoordinateMember, StaleModel, bringup_closure_dirs, cmake_root_excluded,
        owned_entry_zephyr_modules, package_closure,
    };
    use crate::orchestration::image::ImageBlock;
    use std::path::{Path, PathBuf};

    fn pkg(root: &Path, name: &str, depends: &[&str], files: &[(&str, &str)]) {
        let dir = root.join("src").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let deps: String = depends
            .iter()
            .map(|d| format!("  <depend>{d}</depend>\n"))
            .collect();
        std::fs::write(
            dir.join("package.xml"),
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
                 <version>0.0.0</version>\n  <description>d</description>\n  \
                 <maintainer email=\"m@example.com\">m</maintainer>\n  \
                 <license>Apache-2.0</license>\n{deps}  <export><build_type>ament_cmake</build_type></export>\n</package>\n"
            ),
        )
        .unwrap();
        for (rel, body) in files {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }

    /// Issue 3121 -- `--base-paths` reaches the closure: a launch package's
    /// `<depend>` on a package in a peer root joins it, and without the flag
    /// that root is not searched.
    #[test]
    fn the_closure_walks_the_base_paths_roots() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("ws");
        let peers = td.path().join("peers");
        let cmake = [("CMakeLists.txt", "")];
        pkg(&root, "talker_pkg", &["support_pkg"], &cmake);
        pkg(&peers, "support_pkg", &[], &cmake);
        let base = [root.join("src"), peers.join("src")];

        let names = |got: Vec<(String, PathBuf)>| -> Vec<String> {
            got.into_iter().map(|(n, _)| n).collect()
        };
        assert_eq!(
            names(package_closure(&root, &base, ["talker_pkg"]).expect("closure")),
            ["support_pkg", "talker_pkg"]
        );
        assert_eq!(
            names(package_closure(&root, &[], ["talker_pkg"]).expect("closure")),
            ["talker_pkg"]
        );
    }

    /// Issue 3121 -- a hand-written `<id>_entry` is looked for under every
    /// package root, so one in a `--base-paths` root suppresses generation.
    #[test]
    fn a_hand_written_entry_is_found_under_the_base_paths_roots() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("ws");
        let peers = td.path().join("peers");
        std::fs::create_dir_all(root.join("src")).unwrap();
        pkg(&peers, "zephyr_entry", &[], &[("CMakeLists.txt", "")]);
        let base = [peers.join("src")];
        assert_eq!(
            super::hand_written_entry_dir(&root, &base, "zephyr").unwrap(),
            Some(peers.join("src/zephyr_entry"))
        );
        assert_eq!(
            super::hand_written_entry_dir(&root, &[], "zephyr").unwrap(),
            None
        );
    }

    /// Issue 2594 (phase-478 I10/I11) -- an image is built from its launch
    /// packages AND the workspace packages they depend on, transitively. A CMake
    /// support package and a Kconfig-only Zephyr module join; an interface
    /// package, an external name and an unrelated package do not.
    #[test]
    fn the_closure_follows_depends_to_cmake_packages_and_zephyr_modules() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path();
        let cmake = [("CMakeLists.txt", "")];
        pkg(
            root,
            "talker_pkg",
            &["support_pkg", "std_msgs", "my_msgs"],
            &cmake,
        );
        pkg(root, "support_pkg", &["deep_pkg", "kconfig_pkg"], &cmake);
        pkg(root, "deep_pkg", &[], &cmake);
        pkg(
            root,
            "kconfig_pkg",
            &[],
            &[("zephyr/module.yml", "build:\n  kconfig: Kconfig\n")],
        );
        pkg(
            root,
            "my_msgs",
            &[],
            &[("CMakeLists.txt", ""), ("msg/Foo.msg", "int32 a\n")],
        );
        pkg(root, "unrelated_pkg", &[], &cmake);

        let got = package_closure(root, &[], ["talker_pkg", "talker_pkg"]).expect("closure");
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        // Build order: each package after what it depends on, ties by name.
        assert_eq!(
            names,
            ["deep_pkg", "kconfig_pkg", "support_pkg", "talker_pkg"]
        );
        for (n, d) in &got {
            assert_eq!(d, &root.join("src").join(n));
        }
    }

    /// Issue 2861 -- ONE module set, two carriers. For the same package set,
    /// the module list a GENERATED west app appends from its CMakeLists
    /// (`west_app::resolve_cmake`, relative to the app) and the
    /// `-DZEPHYR_EXTRA_MODULES` an OWNED entry gets on the west line name the
    /// same directories. On main the owned line named nano-ros alone.
    #[test]
    fn an_owned_west_entry_gets_the_module_set_a_generated_app_gets() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path();
        let cmake = [("CMakeLists.txt", "")];
        let module = |name: &str| format!("name: {name}\nbuild:\n  kconfig: zephyr/Kconfig\n");
        // The owned entry depends on the node package the generated app would
        // launch; the closure below it is the same either way.
        pkg(root, "zephyr_entry", &["talker_pkg"], &cmake);
        pkg(root, "talker_pkg", &["support_pkg", "std_msgs"], &cmake);
        pkg(
            root,
            "support_pkg",
            &["kconfig_pkg"],
            &[
                ("CMakeLists.txt", ""),
                ("zephyr/module.yml", &module("support_pkg")),
            ],
        );
        pkg(
            root,
            "kconfig_pkg",
            &[],
            &[("zephyr/module.yml", &module("kconfig_pkg"))],
        );
        pkg(
            root,
            "unrelated_mod",
            &[],
            &[("zephyr/module.yml", &module("unrelated_mod"))],
        );

        let phys = |p: &Path| std::fs::canonicalize(p).unwrap();
        // The generated app's block.
        let nodes = package_closure(root, &[], ["talker_pkg"]).expect("closure");
        let entry_dir = root.join("build/zephyr-zenoh/demo__zephyr_entry");
        std::fs::create_dir_all(&entry_dir).unwrap();
        let app = crate::builder::west_app::resolve_cmake(
            root,
            &[],
            &entry_dir,
            &root.join("src/demo_bringup"),
            "zephyr",
            None,
            &std::collections::BTreeMap::new(),
            None,
            "zephyr",
            &nodes,
        )
        .expect("resolves");
        let mut generated: Vec<PathBuf> = app
            .cmake
            .as_ref()
            .unwrap()
            .zephyr_modules
            .iter()
            .map(|rel| phys(&entry_dir.join(rel)))
            .collect();
        generated.sort();

        // The owned entry's west line.
        let nr = root.join("nano-ros");
        std::fs::create_dir_all(&nr).unwrap();
        let owned = owned_entry_zephyr_modules(root, &[], &root.join("src/zephyr_entry")).unwrap();
        let arg = crate::builder::zephyr::image_module_arg(&nr, &owned);
        let value = arg.strip_prefix("-DZEPHYR_EXTRA_MODULES=").expect("the -D");
        let mut on_line: Vec<PathBuf> = value.split(';').map(PathBuf::from).collect();
        assert_eq!(on_line.remove(0), phys(&nr), "nano-ros first: {arg}");
        on_line.sort();

        assert_eq!(
            generated,
            [
                phys(&root.join("src/kconfig_pkg")),
                phys(&root.join("src/support_pkg"))
            ]
        );
        assert_eq!(on_line, generated, "one module set for both carriers");
    }

    /// Issue 2876 -- ONE interface search path, two carriers. The generated
    /// west app puts the workspace's `src/` first on
    /// `NROS_INTERFACE_SEARCH_PATH` (`west_app` `interface_src`, issue 2610),
    /// and the `-DNROS_INTERFACE_SEARCH_PATH` an OWNED entry gets on the west
    /// line names the same directory first, then the caller's exported value,
    /// the generated app's order. On main the owned line carried none.
    #[test]
    fn an_owned_west_entry_gets_the_interface_search_path_a_generated_app_gets() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path();
        let cmake = [("CMakeLists.txt", "")];
        pkg(root, "zephyr_entry", &["talker_pkg", "demo_msgs"], &cmake);
        pkg(root, "talker_pkg", &["std_msgs"], &cmake);
        pkg(
            root,
            "demo_msgs",
            &[],
            &[("CMakeLists.txt", ""), ("msg/Ping.msg", "int32 a\n")],
        );

        let phys = |p: &Path| std::fs::canonicalize(p).unwrap();
        let nodes = package_closure(root, &[], ["talker_pkg"]).expect("closure");
        let entry_dir = root.join("build/zephyr-zenoh/demo__zephyr_entry");
        std::fs::create_dir_all(&entry_dir).unwrap();
        let app = crate::builder::west_app::resolve_cmake(
            root,
            &[],
            &entry_dir,
            &root.join("src/demo_bringup"),
            "zephyr",
            None,
            &std::collections::BTreeMap::new(),
            None,
            "zephyr",
            &nodes,
        )
        .expect("resolves");
        let generated = phys(&entry_dir.join(&app.cmake.as_ref().unwrap().interface_src[0]));

        let arg = crate::cmd::configure::owned_interface_search_arg(root, &[]).expect("an arg");
        let value = arg
            .strip_prefix("-DNROS_INTERFACE_SEARCH_PATH=")
            .expect("the -D");
        let mut roots = value.split(';');
        assert_eq!(
            roots.next().map(PathBuf::from),
            Some(generated.clone()),
            "the workspace's src/ first, as the generated app: {arg}"
        );
        assert_eq!(generated, phys(&root.join("src")));
        let rest: Vec<&str> = roots.collect();
        // Then the exported value's entries not already listed (issue 3146).
        let src_s = generated.display().to_string();
        let want: Vec<String> = crate::cmd::configure::merge_search_entries(
            std::slice::from_ref(&src_s),
            crate::cmd::configure::user_interface_search_path().map(|u| u.as_os_str()),
        )
        .into_iter()
        .skip(1)
        .collect();
        assert_eq!(rest, want, "then the exported value: {arg}");
    }

    /// Issue 2876, the control -- a directory with no interface root (no
    /// `src/<pkg>/package.xml`, no `package.xml`) gets no `-D`, rather than a
    /// path that does not exist.
    #[test]
    fn a_directory_with_no_interface_root_gets_no_search_path_arg() {
        let td = tempfile::tempdir().unwrap();
        assert_eq!(
            crate::cmd::configure::owned_interface_search_arg(td.path(), &[]),
            None
        );
    }

    /// Issue 2756 -- the closure is in BUILD order, not name order: a launched
    /// package sorting BEFORE its dependency by name still comes after it, and
    /// so does one reached through an interface package that is not emitted.
    /// Name order (`app_pkg`, `mid_pkg`, `zeta_lib`) is the wrong answer here
    /// on purpose: it is what the west application emitted before.
    #[test]
    fn the_closure_is_in_dependency_order_not_name_order() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path();
        let cmake = [("CMakeLists.txt", "")];
        pkg(root, "app_pkg", &["mid_pkg", "iface_msgs"], &cmake);
        pkg(root, "mid_pkg", &["zeta_lib"], &cmake);
        pkg(
            root,
            "iface_msgs",
            &["zeta_lib"],
            &[("CMakeLists.txt", ""), ("msg/Foo.msg", "int32 a\n")],
        );
        pkg(root, "zeta_lib", &[], &cmake);

        let got = package_closure(root, &[], ["app_pkg"]).expect("closure");
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["zeta_lib", "mid_pkg", "app_pkg"]);
    }

    /// A `<depend>` cycle inside the closure is refused, naming its packages,
    /// rather than emitted in an order that cannot configure. The refusal is
    /// `discover`'s: it orders the whole workspace before the closure is
    /// taken, so a cycle among the closure's packages never reaches it.
    #[test]
    fn a_dependency_cycle_in_the_closure_is_refused() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path();
        let cmake = [("CMakeLists.txt", "")];
        pkg(root, "a_pkg", &["b_pkg"], &cmake);
        pkg(root, "b_pkg", &["a_pkg"], &cmake);
        let err = package_closure(root, &[], ["a_pkg"]).expect_err("a cycle");
        assert!(err.contains("a_pkg") && err.contains("b_pkg"), "{err}");
    }

    /// Issue 2754 -- the shape it was measured on: two bringups, each with an
    /// owned-entry image and no launch. A root for one bringup's images keeps
    /// that bringup, its entry and what the entry `<depend>`s on, and leaves
    /// out the other bringup, its entry and that entry's own support package.
    /// A package both entries depend on stays.
    #[test]
    fn a_bringups_root_keeps_its_own_closure_and_leaves_the_other_bringups_out() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path();
        let cmake = [("CMakeLists.txt", "")];
        pkg(root, "test_bringup", &[], &[("system.toml", "")]);
        pkg(root, "ctrl_bringup", &[], &[("system.toml", "")]);
        pkg(root, "unit_test", &["shared_lib"], &cmake);
        pkg(root, "controller", &["shared_lib", "ctrl_support"], &cmake);
        pkg(root, "shared_lib", &[], &cmake);
        pkg(root, "ctrl_support", &[], &cmake);
        let found = crate::builder::discover::discover(root, &[]).expect("discover");
        let bringup = root.join("src/test_bringup");
        let members: Vec<CoordinateMember> = vec![(
            "test_bringup".into(),
            bringup.clone(),
            "posix".into(),
            ImageBlock {
                entry: Some("unit_test".into()),
                board: Some("freertos-posix".into()),
                ..Default::default()
            },
        )];
        let kept = bringup_closure_dirs(root, &[], &found, &bringup, &members, StaleModel::Refuse)
            .expect("closure");
        let mut names: Vec<String> = kept
            .iter()
            .map(|d| d.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["shared_lib", "test_bringup", "unit_test"]);

        // The exclusion the root and the seed read leaves the rest out.
        let excluded = cmake_root_excluded(
            &found,
            &Default::default(),
            "freertos-posix",
            "freertos",
            &[bringup.clone(), root.join("src/ctrl_bringup")],
            Some(&kept),
        );
        for other in ["ctrl_bringup", "controller", "ctrl_support"] {
            assert!(
                excluded.contains(&root.join("src").join(other)),
                "{other} is left out: {excluded:?}"
            );
        }
        // No closure (a workspace with no bringup) leaves nothing out.
        assert!(
            cmake_root_excluded(&found, &Default::default(), "linux", "posix", &[], None)
                .is_empty()
        );
    }
}

#[cfg(test)]
mod workspace_model_staleness_tests {
    use super::workspace_model_missing;
    use sha2::Digest as _;
    use std::path::Path;

    fn sha(path: &Path) -> String {
        format!("{:x}", sha2::Sha256::digest(std::fs::read(path).unwrap()))
    }

    /// A workspace with one bringup, one image and a resolved model recording
    /// `config/talker.param.yaml` with `param_sha`. Returns the model dir.
    fn workspace(root: &Path, param_sha: Option<&str>) -> std::path::PathBuf {
        let b = root.join("src/demo_bringup");
        std::fs::create_dir_all(b.join("launch")).unwrap();
        std::fs::create_dir_all(b.join("config")).unwrap();
        std::fs::write(
            b.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>demo_bringup</name>\
             <version>0.0.0</version><description>d</description>\
             <maintainer email=\"m@example.com\">m</maintainer><license>Apache-2.0</license>\
             <export><build_type>ament_cmake</build_type></export></package>\n",
        )
        .unwrap();
        std::fs::write(
            b.join("system.toml"),
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\ndefault_launch = \"system.launch.xml\"\n\n\
             [image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        std::fs::write(b.join("launch/system.launch.xml"), "<launch/>\n").unwrap();
        std::fs::write(
            b.join("config/talker.param.yaml"),
            "/**:\n  ros__parameters:\n    period_ms: 200\n",
        )
        .unwrap();
        let mut inputs = vec![
            (
                "launch/system.launch.xml".to_string(),
                sha(&b.join("launch/system.launch.xml")),
            ),
            ("system.toml".to_string(), sha(&b.join("system.toml"))),
        ];
        inputs.push((
            "config/talker.param.yaml".to_string(),
            param_sha.map_or_else(|| sha(&b.join("config/talker.param.yaml")), str::to_string),
        ));
        let mut m = ros_launch_manifest_model::SystemModel::default();
        m.meta.version = ros_launch_manifest_model::SCHEMA_VERSION;
        m.meta.inputs = inputs
            .into_iter()
            .map(|(path, sha256)| ros_launch_manifest_model::InputHash { path, sha256 })
            .collect();
        m.meta.resolver = Some(ros_launch_manifest_model::ResolverInfo {
            tool: "nros-launch-resolve".into(),
            version: env!("NROS_PLAY_LAUNCH_SHA").into(),
        });
        let models = root.join("build/nros/models");
        std::fs::create_dir_all(models.join("demo_bringup")).unwrap();
        std::fs::write(
            models.join("demo_bringup/system_model.yaml"),
            serde_yaml_ng::to_string(&m).unwrap(),
        )
        .unwrap();
        models
    }

    /// Issue 2598 -- configure's currency check asks the model gate, so a
    /// model whose recorded parameter file changed is re-resolved instead of
    /// reported up to date while every consumer refuses it as stale.
    #[test]
    fn a_model_whose_param_file_changed_is_not_current() {
        let td = tempfile::tempdir().unwrap();
        let models = workspace(td.path(), Some("0000"));
        let why = workspace_model_missing(td.path(), "demo_bringup:linux", Some(&models))
            .unwrap()
            .expect("a stale model is not current");
        assert!(
            why.contains("is stale") && why.contains("config/talker.param.yaml"),
            "{why}"
        );
    }

    #[test]
    fn a_model_whose_inputs_are_unchanged_is_current() {
        let td = tempfile::tempdir().unwrap();
        let models = workspace(td.path(), None);
        assert_eq!(
            workspace_model_missing(td.path(), "demo_bringup:linux", Some(&models)).unwrap(),
            None
        );
    }
}

/// Issue 2520 -- what `resolve_image` does with an image whose entity counts
/// it cannot derive: the REASON decides, not the outcome.
#[cfg(test)]
mod not_derived_verdict_tests {
    use super::*;
    use crate::orchestration::{image::ImageBlock, metadata_refresh::ProbeFailurePolicy};

    fn resolve(
        root: &Path,
        bringup_dir: &Path,
        image: &ImageBlock,
        policy: ProbeFailurePolicy,
    ) -> Result<Option<ResolvedImage>> {
        resolve_image(
            root,
            &[],
            "demo_bringup",
            bringup_dir,
            "img",
            image,
            "posix",
            "linux",
            None,
            None,
            None,
            StaleModel::Refuse,
            policy,
        )
    }

    fn refusal(r: Result<Option<ResolvedImage>>) -> String {
        match r {
            Ok(_) => panic!("expected a refusal, got a resolve"),
            Err(e) => format!("{e:#}"),
        }
    }

    fn built(r: &Result<Option<ResolvedImage>>) -> bool {
        match r {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(e) => panic!("expected a resolve, got: {e:#}"),
        }
    }

    /// An owned entry with no launch and no components: nothing is declared,
    /// so the defaults are the design and even `refuse` keeps building.
    fn nothing_declared() -> (tempfile::TempDir, PathBuf, ImageBlock) {
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(bringup.join("system.toml"), "[system]\n").unwrap();
        let image = ImageBlock {
            entry: Some("demo_entry".into()),
            ..Default::default()
        };
        (ws, bringup, image)
    }

    // GitHub #7847.
    /// The sizing descriptor `nros build` writes for the image `resolve`
    /// returned, read back.
    fn descriptor_of(
        ws: &Path,
        resolved: Option<&ResolvedImage>,
    ) -> Option<nros_sizing_descriptor::SizingDescriptor> {
        let build_dir = ws.join("build/img");
        let target = DescriptorTarget {
            build_dir: &build_dir,
            target_triple: None,
            host_build: true,
            heap_budget_bytes: None,
            rmw: Some("local".into()),
            road: "test",
            closure_wire_bound_refused: None,
        };
        write_image_descriptor(ws, resolved, "img", &target, None, None)
            .unwrap()
            .map(|(w, _)| w.desc)
    }

    /// An owned entry in a bringup that states `[system] entities = []` (its
    /// program registers no ROS entity): every count the local backend reads
    /// is stated zero, and its endpoint rows are none.
    #[test]
    fn an_owned_entry_stating_no_entity_states_every_count_zero() {
        use nros_sizing_descriptor::Fact;
        let (ws, bringup, image) = nothing_declared();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"x\"\nrmw = \"local\"\ndomain_id = 0\nentities = []\n\n\
             [image.img]\nentry = \"demo_entry\"\nboard = \"linux\"\n",
        )
        .unwrap();
        let r = resolve(ws.path(), &bringup, &image, ProbeFailurePolicy::Refuse).unwrap();
        let d = descriptor_of(ws.path(), r.as_ref()).expect("a descriptor is written");
        let i = &d.image;
        for (field, f) in [
            ("publisher_count", i.publisher_count()),
            ("subscriber_count", i.subscriber_count()),
            ("service_server_queryables", i.service_server_queryables()),
            ("service_client_entities", i.service_client_entities()),
            ("action_client_entities", i.action_client_entities()),
            ("action_server_entities", i.action_server_entities()),
            ("node_count", i.node_count()),
            ("monitor_rows", i.monitor_rows()),
        ] {
            assert_eq!(f, Fact::Stated(0), "{field}");
        }
        assert!(d.endpoints.is_empty());
        // No node, so no node interface is priced.
        assert_eq!(
            i.infra_families(),
            Fact::Stated(nros_sizing_descriptor::InfraFamilies::None)
        );
        // Zero nodes reads as absent, the answer every consumer floors at
        // one, and it is not refused: the count is known.
        assert_eq!(i.model_nodes(), Fact::Absent);
    }

    /// The negative control: the same image without the statement states
    /// none of those counts, as before.
    #[test]
    fn an_owned_entry_stating_nothing_states_no_count() {
        let (ws, bringup, image) = nothing_declared();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"x\"\nrmw = \"local\"\ndomain_id = 0\n\n\
             [image.img]\nentry = \"demo_entry\"\nboard = \"linux\"\n\
             features = [\"param_services\"]\n",
        )
        .unwrap();
        let r = resolve(ws.path(), &bringup, &image, ProbeFailurePolicy::Refuse).unwrap();
        let d = descriptor_of(ws.path(), r.as_ref()).expect("the families are stated");
        assert!(!d.image.publisher_count().is_stated());
        assert!(!d.image.subscriber_count().is_stated());
        assert!(d.image.model_nodes().refusal().is_some());
    }

    /// The statement is about the owned entry's program, so an image whose
    /// program the bringup describes refuses it.
    #[test]
    fn stating_no_entity_without_an_owned_entry_is_refused() {
        let (ws, bringup, _) = nothing_declared();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"x\"\nrmw = \"local\"\ndomain_id = 0\nentities = []\n",
        )
        .unwrap();
        let err = refusal(resolve(
            ws.path(),
            &bringup,
            &ImageBlock::default(),
            ProbeFailurePolicy::Refuse,
        ));
        assert!(err.contains("entities = []"), "{err}");
    }

    /// A launch that names a model nothing produced: declared, and not
    /// derivable.
    fn declared_but_failing() -> (tempfile::TempDir, PathBuf, ImageBlock) {
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src/demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), "[system]\n").unwrap();
        let image = ImageBlock {
            launch: Some("missing.launch.xml".into()),
            ..Default::default()
        };
        (ws, bringup, image)
    }

    /// A model that describes wiring: the image derives.
    fn deriving() -> (tempfile::TempDir, PathBuf, ImageBlock) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let bringup = root.join("src/demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        let models = root.join("build/nros/models/demo_bringup");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(
            models.join("system_model.yaml"),
            "meta: { version: 1 }\nstructure:\n  topics:\n    /t:\n      type: std_msgs/msg/Int32\n      sub: [/listener/t]\n",
        )
        .unwrap();
        (ws, bringup, ImageBlock::default())
    }

    #[test]
    fn nothing_declared_keeps_building_under_refuse() {
        let (ws, bringup, image) = nothing_declared();
        assert!(built(&resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Refuse
        )));
    }

    #[test]
    fn declared_but_not_derivable_refuses_under_refuse_and_warns_under_warn() {
        let (ws, bringup, image) = declared_but_failing();
        let err = refusal(resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Refuse,
        ));
        assert!(
            err.contains("could not be derived") && err.contains("Fix the declaration"),
            "{err}"
        );
        let (ws, bringup, image) = declared_but_failing();
        assert!(built(&resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Warn
        )));
    }

    /// A `no_inventory` statement cannot excuse a failure: it says nothing is
    /// declared, and here something is.
    #[test]
    fn a_statement_does_not_excuse_a_failure() {
        let (ws, bringup, mut image) = declared_but_failing();
        image.no_inventory = Some("a test image".into());
        refusal(resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Refuse,
        ));
    }

    /// Condition 1: a bare flag is refused, under either policy.
    #[test]
    fn an_empty_reason_is_refused() {
        let (ws, bringup, mut image) = nothing_declared();
        image.no_inventory = Some("  ".into());
        let err = refusal(resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Warn,
        ));
        assert!(
            err.contains("no reason") && err.contains("no_inventory = "),
            "{err}"
        );
    }

    /// Condition 3: stated on an image that DOES derive, the statement is
    /// false and refused, so it can never mute a derivation.
    #[test]
    fn a_statement_on_a_deriving_image_is_refused() {
        let (ws, bringup, mut image) = deriving();
        assert!(
            matches!(resolve(ws.path(), &bringup, &image, ProbeFailurePolicy::Refuse), Ok(Some(ref r)) if r.inventory.is_some()),
            "control: the fixture derives"
        );
        image.no_inventory = Some("a test image".into());
        let err = refusal(resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Warn,
        ));
        assert!(err.contains("DO derive"), "{err}");
    }

    /// Issue 2871 -- `runs_nano_ros = false` on an image that is not sized
    /// by an owned entry's census (here a generated entry with a model) is
    /// false, and refused.
    #[test]
    fn runs_no_nano_ros_on_an_image_without_an_owned_census_is_refused() {
        let (ws, bringup, mut image) = deriving();
        image.runs_nano_ros = Some(false);
        let err = refusal(resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Warn,
        ));
        assert!(err.contains("runs_nano_ros = false"), "{err}");
    }

    /// A stated reason on a nothing-declared image is accepted.
    #[test]
    fn a_stated_reason_on_a_nothing_declared_image_is_accepted() {
        let (ws, bringup, mut image) = nothing_declared();
        image.no_inventory = Some("a condvar contract test: it opens no session".into());
        assert!(built(&resolve(
            ws.path(),
            &bringup,
            &image,
            ProbeFailurePolicy::Refuse
        )));
    }
}

/// phase-583 W3 (RFC-0071 D20) -- an owned-entry bringup's launch file only
/// chooses which program runs.
#[cfg(test)]
mod owned_entry_launch_tests {
    use super::*;

    /// A bringup at `<root>/src/demo_bringup` whose resolved model starts the
    /// given `(pkg, exec)` nodes.
    fn bringup_with(root: &Path, nodes: &[(&str, &str)]) -> PathBuf {
        let bringup = root.join("src").join("demo_bringup");
        std::fs::create_dir_all(bringup.join("launch")).unwrap();
        std::fs::write(bringup.join("system.toml"), "").unwrap();
        let mut m = String::from("meta: { version: 1 }\nstructure:\n  nodes:\n");
        for (i, (pkg, exec)) in nodes.iter().enumerate() {
            m.push_str(&format!(
                "    /n{i}:\n      scope: root\n      pkg: {pkg}\n      exec: {exec}\n"
            ));
        }
        let models = root.join("build/nros/models/demo_bringup");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("system_model.yaml"), m).unwrap();
        bringup
    }

    fn owned(names: &[&str]) -> std::collections::BTreeSet<String> {
        names.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_launch_naming_only_owned_entries_chooses_and_plans_nothing() {
        let t = tempfile::tempdir().unwrap();
        let b = bringup_with(t.path(), &[("two_programs", "prog_b")]);
        let img = crate::orchestration::image::ImageBlock::default();
        assert!(
            launch_only_chooses_programs("demo_bringup", &b, &img, &owned(&["two_programs"]))
                .unwrap()
        );
        assert_eq!(
            launch_exec_for(&b, &img, "two_programs").as_deref(),
            Some("prog_b")
        );
    }

    #[test]
    fn a_launch_naming_a_foreign_package_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let b = bringup_with(
            t.path(),
            &[("two_programs", "prog_a"), ("talker_pkg", "talker")],
        );
        let img = crate::orchestration::image::ImageBlock::default();
        let e = launch_only_chooses_programs("demo_bringup", &b, &img, &owned(&["two_programs"]))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("`talker_pkg`") && e.contains("`two_programs`") && e.contains("choose"),
            "{e}"
        );
    }

    #[test]
    fn no_resolved_model_reads_as_no_launch() {
        let t = tempfile::tempdir().unwrap();
        let img = crate::orchestration::image::ImageBlock::default();
        assert!(
            !launch_only_chooses_programs("demo_bringup", t.path(), &img, &owned(&["x"])).unwrap()
        );
        assert_eq!(launch_exec_for(t.path(), &img, "x"), None);
    }

    /// Two nodes of the entry naming different programs leave the choice to
    /// the run (`--exec`), which lists them.
    #[test]
    fn two_launch_programs_leave_the_choice_to_the_run() {
        let t = tempfile::tempdir().unwrap();
        let b = bringup_with(
            t.path(),
            &[("two_programs", "prog_a"), ("two_programs", "prog_b")],
        );
        let img = crate::orchestration::image::ImageBlock::default();
        assert_eq!(launch_exec_for(&b, &img, "two_programs"), None);
    }
}

#[cfg(test)]
mod path_map_arm_tests {
    use super::{Driver, ResolvedBuild, arm_path_maps};
    use crate::{builder::handoff::Handoff, cmd::build_next::BuildOutput};

    fn plan(driver: Driver, handoff: Option<Handoff>, configure: Option<Handoff>) -> ResolvedBuild {
        ResolvedBuild {
            launch_exec: None,
            qualified: "demo:b".into(),
            board: "b".into(),
            platform: "freertos".into(),
            driver,
            handoff,
            rmw: None,
            entry_package: None,
            target: Some("thumbv7m-none-eabi".into()),
            profile: None,
            cmake_build_dir: None,
            capabilities: Vec::new(),
            stack_floor_image: None,
            stack_floor: None,
            link: None,
            sysroot: None,
            stack_floor_raise: false,
            kernel: None,
            entry_root: None,
            configure,
            record: Default::default(),
            output: Some(BuildOutput::Cargo {
                target_dir: "/t".into(),
                triple: Some("thumbv7m-none-eabi".into()),
                profile_dir: "release".into(),
                bin: Some("e".into()),
            }),
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: None,
            package_depends: None,
        }
    }

    fn args(h: &Handoff) -> Vec<String> {
        h.args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    /// GitHub #7713 -- a cmake configure gets the maps as one `-D`; a cargo
    /// command gets the C maps in its cc-rs row, and the stack walk armed
    /// after it adds its flags AFTER the maps instead of replacing them.
    #[test]
    fn each_carrier_gets_the_maps_and_the_walk_keeps_them() {
        let root = crate::test_support::scratch_dir("path-map-arm");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("scripts/nros-stack-floor.py"), "").unwrap();
        std::fs::write(root.join("config/stack-floors.json"), "{}").unwrap();
        let ws = root.join("examples/ws");
        let mut plans = vec![
            plan(Driver::Cargo, Some(Handoff::new("cargo", ["build"])), None),
            plan(
                Driver::CMake,
                Some(Handoff::new("cmake", ["--build", "b"])),
                Some(Handoff::new("cmake", ["-S", "s", "-B", "b"])),
            ),
        ];
        arm_path_maps(&mut plans, Some(&root), &ws, &|_| None);
        crate::cmd::stack_floor::arm(&mut plans[..1], Some(&root), Some(&ws), &|_| None);

        let tree = format!("-fmacro-prefix-map={}=/nano-ros", root.display());
        let ws_map = format!("-fmacro-prefix-map={}=.", ws.display());
        let cargo = args(plans[0].handoff.as_ref().unwrap());
        let key = "env.CFLAGS_thumbv7m_none_eabi.value=";
        let rows: Vec<&String> = cargo.iter().filter(|a| a.starts_with(key)).collect();
        let last = rows.last().expect("the cc-rs row is restated");
        let (t, w, s) = (
            last.find(&tree).expect("the tree's map"),
            last.find(&ws_map).expect("the workspace's map"),
            last.find("-fstack-usage").expect("the walk's flags"),
        );
        assert!(t < w && w < s, "{last}");
        assert!(cargo.contains(&"env.CFLAGS_thumbv7m_none_eabi.force=true".to_string()));
        assert!(cargo.contains(&"env.CXXFLAGS_thumbv7m_none_eabi.force=true".to_string()));

        let configure = args(plans[1].configure.as_ref().unwrap());
        let def = configure
            .iter()
            .find(|a| a.starts_with("-DNROS_PATH_MAPS="))
            .expect("the configure names the maps");
        let tree_pair = format!("{}=/nano-ros", root.display());
        let ws_pair = format!("{}=.", ws.display());
        assert!(
            def.find(&tree_pair).unwrap() < def.find(&ws_pair).unwrap(),
            "{def}"
        );
        // The build step of a cmake image is not a configure: nothing added.
        assert_eq!(args(plans[1].handoff.as_ref().unwrap()), ["--build", "b"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A kernel step (NuttX) writes the config that states the image's cc-rs
    /// flags only when it runs, so its cargo command gets no C row that could
    /// shadow them.
    #[test]
    fn a_cargo_command_behind_a_kernel_step_gets_no_cc_row() {
        let mut p = plan(Driver::Cargo, Some(Handoff::new("cargo", ["build"])), None);
        p.kernel = Some(Handoff::new("bash", ["build-nuttx.sh"]));
        let root = std::path::Path::new("/no/such/nano-ros");
        arm_path_maps(std::slice::from_mut(&mut p), Some(root), root, &|_| None);
        assert_eq!(args(p.handoff.as_ref().unwrap()), ["build"]);
    }
}
