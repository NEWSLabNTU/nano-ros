//! `nros check` - validate a generated nros-plan.json, a bringup
//! `system.toml` (RFC-0004 §4), (Phase 212.F) a `<bringup>` pkg directory
//! for pure-declarative shape, or (issue 2294) a runner, command or board
//! package by name.
//!
//! The positional argument is a path unless it is a bare name with nothing
//! of that name on disk ([`package_name_of`]); a bare name is a package, and
//! its kind picks the check (RFC-0117 D2 and RFC-0119 D10, amended
//! 2026-11-07).

use crate::{
    cmd::{
        bringup::lint_bringup,
        check_workspace::check_workspace,
        emit_package_xml::{DriftStatus, check_drift},
    },
    orchestration::{
        cargo_metadata_schema::SystemToml,
        params::{last_block_source, load_sourced_toml_values},
        planner::check_plan_file,
    },
};
use clap::Args as ClapArgs;
use eyre::{Result, WrapErr};
use std::path::{Path, PathBuf};

/// Phase 256 Wave 7 — the per-package `nros.toml` overlay is RETIRED (W9): the
/// planner no longer reads ANY of these blocks (RFC-0004 §3.1). `nros check`
/// warns + names the file so a still-present block — now silently ignored — is
/// caught and removed, with the typed `system.toml` home pointed at.
const LEGACY_OVERLAY_BLOCKS: &[&str] = &[
    "build",
    "lifecycle",
    "param_services",
    "safety",
    "scheduling",
];

/// Scan the `nros.toml` sitting next to `system_toml_path` (the bringup overlay)
/// for any still-declared legacy block. Returns one warning per present block,
/// naming the file. Empty when there is no overlay or it carries none.
fn legacy_overlay_warnings(system_toml_path: &Path) -> Result<Vec<String>> {
    let Some(overlay) = system_toml_path
        .parent()
        .map(|dir| dir.join("nros.toml"))
        .filter(|p| p.is_file())
    else {
        return Ok(Vec::new());
    };
    let sourced = load_sourced_toml_values(std::slice::from_ref(&overlay))?;
    let mut warnings = Vec::new();
    for block in LEGACY_OVERLAY_BLOCKS {
        if last_block_source(&sourced, block).is_some() {
            warnings.push(format!(
                // See RFC-0004 §3.1.
                "[{block}] in {} is UNSUPPORTED and ignored — the nros.toml overlay is retired; \
                 declare it in the bringup system.toml and delete this file",
                overlay.display()
            ));
        }
    }
    Ok(warnings)
}

#[derive(Debug, Default, ClapArgs)]
pub struct Args {
    /// Path to nros-plan.json, a bringup `system.toml` (or a directory
    /// containing one), or a `<bringup>` pkg directory when `--bringup` is
    /// set. Or the name of a runner, command or board package.
    ///
    /// A bare name (letters, digits, `_` and `-`) with no file or directory
    /// of that name here is a package: the check that package's kind needs
    /// runs. A runner or command is built, located and asked whether it
    /// speaks this nros's protocol; a board's descriptor is resolved through
    /// the board catalog, its announcement compared and its network and
    /// Zephyr projection resolved.
    // The `--bringup` form is Phase 212.F; the package form is issue 2294.
    #[arg(default_value = "build/nros/nros-plan.json")]
    pub plan: PathBuf,

    /// Also check a package directory for generated `package.xml` drift (a
    /// generator-marked file edited by hand).
    ///
    /// May be passed multiple times.
    // Phase 212.G.2.
    #[arg(long = "package-xml-drift")]
    pub package_xml_drift: Vec<PathBuf>,

    /// Lint the `plan` argument as a `<bringup>` package directory.
    ///
    /// Rejects `Cargo.toml`, `CMakeLists.txt`, `src/`, or any nested
    /// `add_executable(`. The bringup package must be pure declarative.
    // Phase 212.F. The pure-declarative rule is
    // docs/design/0024-multi-node-workspace-layout.md §4.
    #[arg(long)]
    pub bringup: bool,

    /// Walk a workspace root and run the workspace layout checks.
    ///
    /// Checks `<pkg>::<Class>` enforcement on every `[[component]]` row, a
    /// stray `system.toml` next to a component pkg, and a per-pkg
    /// `.cargo/config.toml` carrying `[patch.crates-io]` (warn-only). When
    /// the flag is passed with no value the workspace defaults to the
    /// current directory.
    // Phase 212.L — the three checks are L.4 / L.8 / L.11.
    #[arg(long, num_args = 0..=1, default_missing_value = ".", value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// Package form: the image whose run plan a runner check resolves.
    /// Omitted: the workspace's one image, if it has one.
    #[arg(long)]
    pub image: Option<String>,

    /// Package form: approve an override of a nano-ros runner or command by
    /// this name.
    #[arg(long, value_name = "NAME")]
    pub allow_overriding: Vec<String>,

    /// Package form: check what is already built; do not run `nros build`.
    #[arg(long)]
    pub no_build: bool,

    /// Package form: nano-ros checkout (auto-detected if omitted).
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// Print these levels of the real-time compiler, as the last build wrote
    /// them under `--build-dir`, as text: a comma-separated list of `tir`,
    /// `dir`, `rir` and `report`. Builds nothing and checks nothing else.
    // RFC-0151 D7.
    #[arg(long, value_name = "LIST")]
    pub emit: Option<String>,

    /// With `--emit`: the build directory the levels are read from.
    #[arg(long, value_name = "DIR", default_value = "build", requires = "emit")]
    pub build_dir: PathBuf,

    /// Check, without building, whether the image whose `board` is this
    /// board can build for it: its framework, its RMW's needs, its links and
    /// network, its toolchain and the board's vendor SDK. Every reason is
    /// printed at once. The image is chosen as `nros build --board` chooses
    /// it.
    // RFC-0135 D8, phase-577 W6.
    #[arg(long, value_name = "BOARD", add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::boards))]
    pub board: Option<String>,
}

/// The package a positional argument names, or `None` for a path.
///
/// A path keeps every form it had: anything on disk, and anything with a
/// character no package name holds (`/`, `.`), is a path. What is left is a
/// bare name with nothing of that name here, which no path form could have
/// read, so taking it as a package changes no command that worked before.
// Issue 2294. Package names are ROS names (`[a-z0-9_]`); board keys add `-`.
pub(crate) fn package_name_of(arg: &Path) -> Option<&str> {
    let s = arg.to_str()?;
    let bare = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (bare && !arg.exists()).then_some(s)
}

pub fn run(args: Args) -> Result<()> {
    // RFC-0151 D7 -- the levels the last build wrote, rendered.
    if let Some(list) = &args.emit {
        let what = crate::cmd::rt_levels::parse(list)?;
        print!("{}", crate::cmd::rt_levels::render(&args.build_dir, &what)?);
        return Ok(());
    }
    // RFC-0135 D8 -- the pre-build compatibility check on its own: stages 1
    // to 3 of `nros build`, which write nothing.
    if let Some(board) = &args.board {
        let project = std::env::current_dir()?;
        let mut build =
            crate::cmd::configure::build_args(&project, "", &args.nano_ros_path, false, false);
        build.images.clear();
        build.board = Some(board.clone());
        crate::cmd::build::preflight_query(&build)?;
        eprintln!("nros check: ok (the image for board `{board}` can build for it)");
        return Ok(());
    }
    // Phase 212.L — `--workspace [<dir>]` runs the workspace-walk lint.
    if let Some(ws_root) = args.workspace.as_deref() {
        let report = check_workspace(ws_root)?;
        for w in &report.warnings {
            eprintln!("nros check: warning: {w}");
        }
        eprintln!(
            "nros check: ok (workspace {}, {} pkg(s), {} warning(s))",
            ws_root.display(),
            report.pkgs_visited,
            report.warnings.len()
        );
        return Ok(());
    }

    // Issue 2294 — a bare name that is no path is a package; check it by
    // its kind.
    if !args.bringup
        && let Some(name) = package_name_of(&args.plan)
    {
        return crate::cmd::extension_check::package_check(
            crate::cmd::extension_check::CheckArgs {
                name: name.to_string(),
                workspace: None,
                nano_ros_path: args.nano_ros_path.clone(),
                image: args.image.clone(),
                allow_overriding: args.allow_overriding.clone(),
                no_build: args.no_build,
            },
        );
    }

    // Phase 212.F — `--bringup` switches the `plan` argument into a directory
    // path and runs the pure-declarative lint.
    if args.bringup {
        lint_bringup(&args.plan)?;
        for w in &legacy_overlay_warnings(&args.plan.join("system.toml"))? {
            eprintln!("nros check: warning: {w}");
        }
        eprintln!(
            "nros check: ok (bringup pkg {} is pure declarative)",
            args.plan.display()
        );
        return Ok(());
    }

    // Phase 212.F.2 — cwd-bringup auto-detection. When the user runs a bare
    // `nros check` from inside a bringup pkg (default `plan` arg, no
    // `--bringup` flag) AND the cwd carries `package.xml + system.toml`,
    // auto-route into the bringup lint so the manual smoke-test from the
    // F.2 task brief — `cd demo_bringup && nros check` — exits 0 / 1
    // without the user spelling out `--bringup .`.
    let plan_arg_is_default = args.plan == *"build/nros/nros-plan.json";
    if plan_arg_is_default
        && !args.plan.exists()
        && let Ok(cwd) = std::env::current_dir()
        && cwd.join("package.xml").is_file()
        && cwd.join("system.toml").is_file()
    {
        lint_bringup(&cwd)?;
        for w in &legacy_overlay_warnings(&cwd.join("system.toml"))? {
            eprintln!("nros check: warning: {w}");
        }
        eprintln!(
            "nros check: ok (bringup pkg {} is pure declarative)",
            cwd.display()
        );
        return Ok(());
    }

    // Phase 212.G.2 — drift sweep over any explicitly named pkg dirs runs
    // first so warnings surface even when the plan check exits early.
    for pkg_dir in &args.package_xml_drift {
        match check_drift(pkg_dir)? {
            DriftStatus::Drift { on_disk_path } => {
                eprintln!(
                    "nros check: warning: {} carries the generated marker but \
                     differs from a fresh `nros emit package-xml` — \
                     re-run the emit to discard local edits",
                    on_disk_path.display()
                );
            }
            DriftStatus::Absent | DriftStatus::Clean | DriftStatus::HandWritten => {}
        }
    }

    // A `system.toml` (or a directory carrying one) is the RFC-0004 §4 system
    // spec; anything else is a generated plan. Parsing as `SystemToml`
    // (strict `deny_unknown_fields`) validates the shape.
    let system_toml = if args.plan.is_dir() {
        let candidate = args.plan.join("system.toml");
        candidate.is_file().then_some(candidate)
    } else if args.plan.extension().is_some_and(|e| e == "toml") {
        Some(args.plan.clone())
    } else {
        None
    };
    if let Some(path) = system_toml {
        let raw = nros_system_include::read_to_string(&path)
            .wrap_err_with(|| format!("read {}", path.display()))?;
        let sys: SystemToml =
            toml::from_str(&raw).wrap_err_with(|| format!("parse {}", path.display()))?;
        // Phase 256 Wave 7 — audit the sibling `nros.toml` for deprecated overlay
        // blocks (the action-at-a-distance guard). Non-fatal: warn + name the file.
        let overlay_warnings = legacy_overlay_warnings(&path)?;
        for w in &overlay_warnings {
            eprintln!("nros check: warning: {w}");
        }
        eprintln!(
            // Images and hosts: what is built and where it runs (`[deploy.*]`,
            // which held both, retired in phase-486 W8).
            "nros check: ok (system '{}', {} component(s), {} image(s), {} host(s), \
             {} overlay warning(s), {})",
            sys.system.name,
            sys.components.len(),
            sys.image.len(),
            sys.host.len(),
            overlay_warnings.len(),
            path.display()
        );
        return Ok(());
    }

    let report = check_plan_file(&args.plan)?;
    if report.errors == 0 {
        for message in &report.messages {
            eprintln!("nros check: warning: {message}");
        }
        eprintln!(
            "nros check: ok ({} warning(s), {})",
            report.warnings,
            args.plan.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        crate::test_support::scratch_dir(tag)
    }

    const SYSTEM_TOML: &str = "\
[system]
name = \"demo\"
rmw = \"zenoh\"
domain_id = 0

[image.linux]
board = \"linux\"
";

    /// Issue 2294 — a bare name with nothing of that name on disk is a
    /// package; every path form stays a path, the default included.
    #[test]
    fn a_bare_name_not_on_disk_is_a_package_and_every_path_stays_a_path() {
        let dir = scratch("nros-check-package-name");
        let on_disk = dir.join("my_runner");
        std::fs::create_dir_all(&on_disk).unwrap();
        let file = dir.join("plan");
        std::fs::write(&file, "{}").unwrap();

        for name in ["my_runner", "acme_flash", "my-board", "fvp-aemv8r-smp"] {
            assert_eq!(package_name_of(Path::new(name)), Some(name), "{name}");
        }
        for path in [
            Path::new("build/nros/nros-plan.json"),
            Path::new("nros-plan.json"),
            Path::new("system.toml"),
            Path::new("."),
            Path::new("./my_runner"),
            Path::new(""),
            on_disk.as_path(),
            file.as_path(),
        ] {
            assert_eq!(package_name_of(path), None, "{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The default positional and `--workspace` still parse into the forms
    /// they always did, and the package flags parse beside a name.
    #[test]
    fn the_workspace_form_and_the_package_form_parse() {
        use clap::Parser;
        #[derive(Debug, Parser)]
        struct Cli {
            #[command(flatten)]
            a: Args,
        }
        let ws = Cli::try_parse_from(["check", "--workspace"]).unwrap().a;
        assert_eq!(ws.workspace.as_deref(), Some(Path::new(".")));
        assert_eq!(ws.plan, Path::new("build/nros/nros-plan.json"));
        let pkg = Cli::try_parse_from([
            "check",
            "acme_flash",
            "--no-build",
            "--image",
            "linux",
            "--allow-overriding",
            "qemu",
        ])
        .unwrap()
        .a;
        assert_eq!(package_name_of(&pkg.plan), Some("acme_flash"));
        assert!(pkg.no_build && pkg.workspace.is_none());
        assert_eq!(pkg.image.as_deref(), Some("linux"));
        assert_eq!(pkg.allow_overriding, ["qemu"]);
    }

    #[test]
    fn checks_a_system_toml_file() {
        let dir = scratch("nros-check-systoml");
        let path = dir.join("system.toml");
        std::fs::write(&path, SYSTEM_TOML).unwrap();
        run(Args {
            plan: path,
            ..Default::default()
        })
        .expect("valid system.toml passes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Phase 256 Wave 7 — the overlay audit names every deprecated block a
    /// sibling `nros.toml` still carries; no overlay ⇒ no warnings.
    #[test]
    fn legacy_overlay_audit_names_deprecated_blocks() {
        let dir = scratch("nros-check-legacy-overlay");
        let system_toml = dir.join("system.toml");
        std::fs::write(&system_toml, SYSTEM_TOML).unwrap();

        // No sibling nros.toml → clean.
        assert!(legacy_overlay_warnings(&system_toml).unwrap().is_empty());

        // Sibling overlay with two deprecated blocks → one warning each, named.
        std::fs::write(
            dir.join("nros.toml"),
            "[build]\nprofile=\"release\"\n[lifecycle]\nautostart=\"active\"\n",
        )
        .unwrap();
        let warns = legacy_overlay_warnings(&system_toml).unwrap();
        assert_eq!(warns.len(), 2, "{warns:?}");
        assert!(warns.iter().any(|w| w.contains("[build]")), "{warns:?}");
        assert!(warns.iter().any(|w| w.contains("[lifecycle]")), "{warns:?}");
        assert!(
            warns
                .iter()
                .all(|w| w.contains("nros.toml") && w.contains("system.toml")),
            "each warning names the file + the SSoT rule: {warns:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_a_bringup_dir_containing_system_toml() {
        let dir = scratch("nros-check-systoml-dir");
        std::fs::write(dir.join("system.toml"), SYSTEM_TOML).unwrap();
        run(Args {
            plan: dir.clone(),
            ..Default::default()
        })
        .expect("dir with system.toml passes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_an_invalid_system_toml() {
        let dir = scratch("nros-check-systoml-bad");
        let path = dir.join("system.toml");
        // Unknown field → strict `deny_unknown_fields` rejects.
        std::fs::write(
            &path,
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nbogus_field=1\n",
        )
        .unwrap();
        assert!(
            run(Args {
                plan: path,
                ..Default::default()
            })
            .is_err(),
            "invalid system.toml must fail the check"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// Phase 172 — `[[bridge]]` per-node routing is now emitted by the generator
// (`register_bridges`: a bridge node per endpoint session + the generic-sub →
// generic-pub relay with bridge_origin echo suppression), so the former
// "routing not yet emitted" warning is gone. `[[domain]]` routing landed in
// Phase 172.K.5.
