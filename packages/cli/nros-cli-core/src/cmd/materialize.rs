//! `nros materialize <image>` — take ownership of a generated entry
//! (phase-383 W7.b, RFC-0065 D5).
//!
//! The last resort, and it says so. Known escapes — `panic`, `profile`,
//! `before_boot` — are declarations on the image and never leave generation;
//! this is for what nobody foresaw.
//!
//! **One way, deliberately.** Expo shipped `eject`, found it *"a one-way door
//! for most projects"*, and replaced it with always-generate plus declarative
//! plugins. We keep the door because the alternative is worse — a user with a
//! genuine need and no way to meet it — but we mark it, stamp it, and warn when
//! the shape it was cut for moves.

use std::path::PathBuf;

use clap::Parser;
use eyre::{Result, WrapErr};

#[derive(Parser, Debug)]
pub struct Args {
    /// Image whose entry to materialise — `linux`, or `<bringup>:linux`.
    pub image: String,

    /// Workspace root. Defaults to the current directory.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// nano-ros checkout holding `packages/boards`.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// Overwrite an entry that was already materialised.
    ///
    /// Off by default: the whole point is that the builder stops touching it,
    /// and so should this verb. A second `materialize` without `--force` would
    /// otherwise silently discard the edits the first one existed to enable.
    #[arg(long)]
    pub force: bool,

    /// `--base-paths`, as `nros configure` takes it (issue 3121).
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,
}

pub fn run(args: Args) -> Result<()> {
    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };

    // Reuse the builder's own resolution: an image that `nros build` cannot
    // resolve is one this verb must not guess at either.
    let build_args = super::build::Args {
        images: vec![args.image.clone()],
        workspace: Some(root.clone()),
        nano_ros_path: args.nano_ros_path.clone(),
        // Materialize resolves an image; it never runs west, so no Zephyr is
        // needed and none is looked for.
        zephyr_workspace: None,
        board: None,
        all: false,
        emit: None,
        dry_run: true,
        verbose: false,
        explain_sizing: false,
        offline: true,
        // phase-420 W7 — a QUERY resolves the whole workspace. Narrowing it
        // would answer a question nobody asked.
        selection: super::build::SelectionArgs {
            sources: args.sources.clone(),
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
    };
    let plans = super::build::plan_builds(&build_args)?;
    let Some(plan) = plans.first() else {
        eyre::bail!("no image `{}` in this workspace", args.image);
    };

    let image_id = plan
        .qualified
        .rsplit(':')
        .next()
        .unwrap_or(&args.image)
        .to_string();
    let pkg = crate::builder::entry::package_name(&image_id);
    let dest = root.join("src").join(&pkg); // source-root: writes
    refuse_hidden_destination(&root, &args.sources.base_paths, &dest)?;

    if dest.exists() && !args.force {
        if crate::builder::materialize::is_materialized(&dest) {
            eyre::bail!(
                "{} is already materialised — it is yours, and `nros build` \
                 does not touch it.\n\
                 To regenerate and lose your edits: --force.",
                dest.display()
            );
        }
        eyre::bail!(
            "{} already exists and is not a generated entry. Refusing to \
             overwrite a package this verb did not write.",
            dest.display()
        );
    }

    // Find whatever the last build generated. Materialising is a COPY of a real
    // generated entry rather than a second emitter, so the two can never drift.
    let src = find_generated(&root, &pkg).ok_or_else(|| {
        eyre::eyre!(
            "no generated entry for `{image_id}` — run `nros build {image_id}` \
             first, so there is something to take ownership of.\n\
             (looked under {})",
            root.join("build").display()
        )
    })?;

    copy_tree(&src, &dest).wrap_err_with(|| format!("copying {}", src.display()))?;

    // Issue 2175 — the manifest's path deps were written relative to where it
    // was GENERATED, and `src/<entry>/` sits at a different depth. Issue 3050
    // -- a C/C++ west entry has no manifest at all (its CMakeLists is the
    // whole entry), so this half is the Rust entry's only.
    let manifest = dest.join("Cargo.toml");
    if manifest.is_file() {
        let text = std::fs::read_to_string(&manifest)
            .wrap_err_with(|| format!("reading {}", manifest.display()))?;
        let rebased = crate::builder::materialize::rebase_manifest_paths(&text, &src, &dest)
            .map_err(|e| eyre::eyre!("{}: {e}", manifest.display()))?;
        // RFC-0071 D13 / RFC-0065 D5 — the derived features and the registration
        // move to the owned entry's adapter crate, which `nros configure`
        // regenerates, so the derivation stays live. `dest` is `<ws>/src/<entry>`.
        let adapter_rel = format!(
            "../../generated/{}/{pkg}",
            nros_orchestration_ir::entry_names::ADAPTER_DIR
        );
        let rebased = crate::builder::materialize::owned_manifest(&rebased, &pkg, &adapter_rel);
        for name in ["main.rs", "lib.rs"] {
            let path = dest.join("src").join(name); // source-root: writes
            if let Ok(text) = std::fs::read_to_string(&path) {
                std::fs::write(&path, crate::builder::materialize::owned_source(&text))
                    .wrap_err_with(|| format!("writing {}", path.display()))?;
            }
        }
        std::fs::write(&manifest, rebased)
            .wrap_err_with(|| format!("writing {}", manifest.display()))?;
    }
    // Issue 3050 -- a west entry's CMakeLists carries paths of the same kind.
    let cmakelists = dest.join("CMakeLists.txt");
    if let Ok(text) = std::fs::read_to_string(&cmakelists) {
        let rebased = crate::builder::materialize::rebase_cmake_paths(&text, &src, &dest)
            .map_err(|e| eyre::eyre!("{}: {e}", cmakelists.display()))?;
        std::fs::write(&cmakelists, rebased)
            .wrap_err_with(|| format!("writing {}", cmakelists.display()))?;
    }
    // Write the adapter now, so the manifest resolves before the next build
    // (an editor's cargo loads it at once). `nros build` rewrites it each time.
    if manifest.is_file() {
        write_adapter_now(
            &root,
            &args.sources.base_paths,
            &plan.qualified,
            &pkg,
            &dest,
            args.nano_ros_path.as_deref(),
        );
    }

    crate::builder::materialize::Stamp::current(
        &image_id,
        &plan.board,
        &plan.platform,
        entry_kind_token(plan.driver),
    )
    .write(&dest)
    .map_err(|e| eyre::eyre!("{e}"))?;

    println!("wrote {}", dest.display());
    // A C/C++ west entry has no `nros::main!` and no crate: what the user now
    // owns is its CMakeLists.txt and prj.conf, so the notice says that.
    if manifest.is_file() {
        println!(
            "\nThis entry is YOURS now — `nros build` will not regenerate it.\n\
             Its derivation stays live: `nros::main!` still reads the launch file at\n\
             compile time, so adding a node needs no change here. What is frozen is\n\
             the SHELL — the panic policy, the board boilerplate, the crate type.\n\
             `nros build` warns if the shape this was cut for moves."
        );
    } else {
        println!(
            "\nThis entry is YOURS now — `nros build` will not regenerate it.\n\
             What you own is the application's CMakeLists.txt and prj.conf: edit\n\
             them as any Zephyr application's. `nros build` still configures the\n\
             image from system.toml and warns if the shape this was cut for moves."
        );
    }
    Ok(())
}

/// Issue 3121 -- refuse to materialise where a later build cannot see the
/// entry. The entry is written to `<ws>/src/<id>_entry`, and a build finds a
/// hand-written entry one level below a package root
/// ([`crate::cmd::build::hand_written_entry_dir`]). Without `--base-paths`,
/// `src/` is that root; with it, only the roots named are, so a set that
/// leaves `src` out would write an entry the next `nros build` ignores (and
/// generates over), silently.
fn refuse_hidden_destination(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    dest: &std::path::Path,
) -> Result<()> {
    if base_paths.is_empty() {
        return Ok(());
    }
    let Some(home) = dest.parent() else {
        return Ok(());
    };
    let same = |a: &std::path::Path, b: &std::path::Path| match (
        std::fs::canonicalize(a),
        std::fs::canonicalize(b),
    ) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    };
    let roots = crate::cmd::ws::package_roots(root, base_paths, home)?;
    if roots.roots.iter().any(|r| same(&r.path, home)) {
        return Ok(());
    }
    let named = base_paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(" ");
    eyre::bail!(
        "nros materialize: the entry would be written to {}, but `--base-paths {named}` \
         does not include `src`, so a build with the same `--base-paths` would not find \
         it and would generate the entry instead.\n  \
         Add `src` to the roots: --base-paths src {named}",
        dest.display()
    )
}

/// RFC-0071 D13 — write the owned entry's adapter crate
/// (`generated/nros-derived/<pkg>`) from its bringup's `system.toml`.
///
/// The ONE call that writes an adapter outside `nros build`: `nros
/// materialize` uses it after taking ownership of an entry, and `nros dev
/// image adapter` for a tree that is compiled without a configure. The
/// bringup is the package named before the `:` of the qualified image, found
/// among `src/*` by directory or `package.xml` name. It reads no model.
pub(crate) fn write_adapter(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    qualified: &str,
    pkg: &str,
    dest: &std::path::Path,
    sdk_root: Option<&std::path::Path>,
) -> std::result::Result<Option<crate::orchestration::facade::Facade>, String> {
    let (dir, sys) = bringup_system(root, base_paths, qualified)?;
    crate::orchestration::facade::write_facade(
        root,
        base_paths,
        pkg,
        dest,
        &dest.join("Cargo.toml"),
        &dir,
        &sys,
        &root.join("generated"),
        sdk_root,
        qualified.split(':').nth(1),
    )
    .map_err(|e| format!("{e:#}"))
}

/// The bringup a qualified image names (`<bringup>:<image>`), found among the
/// workspace's bringups ([`crate::cmd::ws::bringup_dirs`], `src/*`) by
/// directory or `package.xml` name, and its parsed `system.toml`.
fn bringup_system(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    qualified: &str,
) -> std::result::Result<
    (
        std::path::PathBuf,
        crate::orchestration::cargo_metadata_schema::SystemToml,
    ),
    String,
> {
    let bringup = qualified.split(':').next().unwrap_or_default();
    let dir = crate::cmd::ws::bringup_dirs(root, base_paths)
        .map_err(|e| format!("{e:#}"))?
        .into_iter()
        .find(|d| {
            d.file_name().is_some_and(|n| n == bringup)
                || std::fs::read_to_string(d.join("package.xml"))
                    .is_ok_and(|x| x.contains(&format!("<name>{bringup}</name>")))
        })
        .ok_or_else(|| format!("no bringup `{bringup}` under src/"))?;
    let raw =
        nros_system_include::read_to_string(dir.join("system.toml")).map_err(|e| e.to_string())?;
    let sys = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
        .map_err(|e| e.to_string())?;
    Ok((dir, sys))
}

/// `nros dev image adapter`.
#[derive(Debug, clap::Args)]
pub struct AdapterArgs {
    /// The image whose owned entry gets its adapter: `<bringup>:<image>`.
    pub image: String,

    /// Workspace root. Defaults to the current directory.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// nano-ros checkout holding `packages/boards`.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// `--base-paths`, as `nros configure` takes it (issue 3121).
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,
}

/// Write an owned entry's adapter crate and nothing else: no configure, no
/// model, no build. For a tree that is compiled with plain cargo and must not
/// be configured (a macro verdict fixture), whose entry still depends on its
/// adapter to load at all.
pub fn run_adapter(args: AdapterArgs) -> Result<()> {
    let root = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("resolving cwd as the workspace root")?,
    };
    let Some((_, image_id)) = args.image.split_once(':') else {
        eyre::bail!(
            "`{}` names no bringup: write `<bringup>:<image>`",
            args.image
        );
    };
    let base_paths = &args.sources.base_paths;
    let (bringup_dir, sys) =
        bringup_system(&root, base_paths, &args.image).map_err(|e| eyre::eyre!(e))?;
    let image = sys.image.get(image_id).ok_or_else(|| {
        eyre::eyre!(
            "the bringup of `{}` declares no `[image.{image_id}]`",
            args.image
        )
    })?;
    // A leaf inside a workspace is its own bringup: the package whose
    // `system.toml` declares the image is the entry, with no `entry =`.
    let owned = if image.entry.is_none() && bringup_dir.join("Cargo.toml").is_file() {
        Some(bringup_dir.clone())
    } else {
        crate::cmd::build::owned_entry_dir(&root, base_paths, image_id, image)?
    };
    let Some(dest) = owned else {
        eyre::bail!(
            "`{}` has no owned entry (no `entry =` and no `src/{}`): its entry is generated, \
             and `nros build` writes it",
            args.image,
            crate::builder::entry::package_name(image_id)
        );
    };
    let pkg = std::fs::read_to_string(dest.join("Cargo.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| {
            t.get("package")
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
                .map(str::to_string)
        })
        .ok_or_else(|| {
            eyre::eyre!(
                "{} has no `[package] name`: only a cargo entry has an adapter crate",
                dest.join("Cargo.toml").display()
            )
        })?;
    match write_adapter(
        &root,
        base_paths,
        &args.image,
        &pkg,
        &dest,
        args.nano_ros_path.as_deref(),
    ) {
        Ok(Some(f)) => {
            println!("wrote {}", f.dir.display());
            Ok(())
        }
        Ok(None) => eyre::bail!("no adapter was written for `{}`", args.image),
        Err(why) => eyre::bail!("writing the adapter of `{}`: {why}", args.image),
    }
}

/// Write the adapter straight away after materialising.
///
/// Best effort, and only a note when it cannot: `nros build` writes the same
/// adapter before its cargo step, so a miss here costs an editor's first load,
/// never a build.
fn write_adapter_now(
    root: &std::path::Path,
    base_paths: &[PathBuf],
    qualified: &str,
    pkg: &str,
    dest: &std::path::Path,
    sdk_root: Option<&std::path::Path>,
) {
    let result = write_adapter(root, base_paths, qualified, pkg, dest, sdk_root);
    match result {
        Ok(Some(f)) => println!("wrote {}", f.dir.display()),
        Ok(None) => {}
        Err(why) => {
            println!("note: the adapter crate was not written here ({why}); `nros build` writes it")
        }
    }
}

/// The `entry_kind` token recorded in the stamp.
///
/// Derived from the driver rather than re-resolving the board: the driver was
/// already chosen from the board's platform, so this cannot disagree with it.
fn entry_kind_token(driver: crate::builder::plan::Driver) -> &'static str {
    use crate::builder::plan::Driver;
    match driver {
        Driver::West => "zephyr-staticlib",
        Driver::Cargo | Driver::CMake => "hosted-main",
    }
}

/// Locate a generated entry named `pkg` under any build coordinate.
///
/// Searched rather than computed, because the coordinate depends on the RMW and
/// a user may have built with a different one than they are materialising from.
/// Deterministic: coordinates are walked in sorted order.
fn find_generated(root: &std::path::Path, pkg: &str) -> Option<PathBuf> {
    let mut coords: Vec<PathBuf> = std::fs::read_dir(root.join("build"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    coords.sort();
    coords
        .into_iter()
        .map(|c| c.join(pkg))
        // Issue 3050 -- a Rust entry has a manifest; a C/C++ west entry has
        // only its CMakeLists (and `prj.conf`), and is just as generated.
        .find(|d| d.join("Cargo.toml").is_file() || d.join("CMakeLists.txt").is_file())
}

/// What the generated entry dir holds that is BUILD STATE, not the entry: the
/// image's cargo target dir and its per-image settings file, both of which
/// `nros build` keeps writing under `build/` (issue 2175 — copying them put a
/// whole target dir into the user's source tree).
// Issue 3050 — `_ws` ([`crate::builder::paths::WS_LINK`]) is the generated
// entry's link to its workspace, and only means anything at the generated
// depth (`<ws>/build/<coord>/<entry>`). The materialised entry at
// `<ws>/src/<entry>` reaches the workspace directly: its manifest's `_ws/…`
// paths are rebased through the link (`paths::rebase_relative`), so the link
// itself is not copied. Copying it failed: it is a link to a DIRECTORY.
const NOT_THE_ENTRY: [&str; 3] = [
    "target",
    crate::builder::cargo_config::FILE_NAME,
    crate::builder::paths::WS_LINK,
];

fn copy_tree(src: &std::path::Path, dest: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        if NOT_THE_ENTRY.iter().any(|n| e.file_name() == *n) {
            continue;
        }
        let to = dest.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod base_paths_tests {
    use super::{AdapterArgs, Args, bringup_system};
    use clap::Parser;
    use std::path::PathBuf;

    #[derive(Parser)]
    struct Adapter {
        #[command(flatten)]
        args: AdapterArgs,
    }

    /// Issue 3121 -- `nros materialize` and `nros dev image adapter` take
    /// configure's `--base-paths`, after the image (the flag takes several
    /// values, so a positional after it would be read as a root).
    #[test]
    fn both_verbs_take_the_base_paths_flag() {
        let a = Args::try_parse_from(["materialize", "linux", "--base-paths", "a", "b"]).unwrap();
        assert_eq!(a.image, "linux");
        assert_eq!(
            a.sources.base_paths,
            [PathBuf::from("a"), PathBuf::from("b")]
        );
        let a = Adapter::try_parse_from(["adapter", "demo:linux", "--base-paths", ".."]).unwrap();
        assert_eq!(a.args.image, "demo:linux");
        assert_eq!(a.args.sources.base_paths, [PathBuf::from("..")]);
    }

    /// Issue 3121 -- with `--base-paths`, materialize refuses a destination
    /// no named root reaches (`<ws>/src` left out), naming the fix; with
    /// `src` among the roots, or no flag, it proceeds.
    #[test]
    fn a_base_paths_set_without_src_is_refused() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::create_dir_all(d.path().join("peers")).unwrap();
        let dest = d.path().join("src/linux_entry");
        let e = super::refuse_hidden_destination(d.path(), &[PathBuf::from("peers")], &dest)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("linux_entry") && e.contains("--base-paths src peers"),
            "{e}"
        );
        super::refuse_hidden_destination(
            d.path(),
            &[PathBuf::from("src"), PathBuf::from("peers")],
            &dest,
        )
        .unwrap();
        super::refuse_hidden_destination(d.path(), &[], &dest).unwrap();
    }

    /// Issue 3121 -- the bringup a qualified image names is looked for under
    /// the `--base-paths` roots, not `src/` alone.
    #[test]
    fn the_bringup_is_found_under_the_base_paths_roots() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("peers/demo_bringup");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            b.join("system.toml"),
            "[system]\nname = \"demo_bringup\"\nrmw = \"zenoh\"\ndomain_id = 0\n",
        )
        .unwrap();
        let (dir, _) =
            bringup_system(d.path(), &[PathBuf::from("peers")], "demo_bringup:linux").unwrap();
        assert_eq!(dir, b);
        assert!(bringup_system(d.path(), &[], "demo_bringup:linux").is_err());
    }
}
