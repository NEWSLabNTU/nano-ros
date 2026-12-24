//! `nros image-facts <bringup>:<image>` — the resolved image, as data.
//!
//! THE DUPLICATION THIS EXISTS TO REMOVE
//!
//! `zephyr/cmake/nros_cargo_build.cmake` hand-assembles a cargo invocation:
//! package, manifest, target dir, features, profile, target triple, a rustup
//! toolchain override and `-Z build-std`. Every one of those is a fact
//! `nros build` already computes from `[image.*]`. So one thing has two
//! derivations, and only one of them knows about images — which is RFC-0085
//! D2's complaint in one sentence: *"a Zephyr build and an `nros build` of the
//! same image are two different derivations of the same thing"*.
//!
//! WHY A QUERY AND NOT A BUILD VERB
//!
//! D2 sketched a "supplier" that west's configure would invoke, and worried it
//! must not be `nros build` or west would loop: `nros build` runs `west build`,
//! which would run `nros build`. **A query cannot loop.** This runs stages 1–4
//! — discover, resolve, preflight — and stops before generation, which is
//! `plan_query`: the same stages `plan_builds` runs for `nros build`, ended
//! before stage 4 so the query writes nothing (issue 1716).
//!
//! It also follows an idiom this repository already has four of — `nros
//! profile`, `nros model-path`, `nros sdk-path`, `nros codegen resolve-deps` —
//! described in `NanoRosCargoProfile.cmake` as *"the bridge cmake/bash use so
//! the derivations are not re-spelled per language"*. This is the fifth, and
//! the one that makes an IMAGE reach a west build.
//!
//! WHAT IT DELIBERATELY DOES NOT DO
//!
//! It produces no artifacts, and it writes nothing at all. That second half
//! was false until issue 1716: the query planned through `plan_builds`, whose
//! stage 4 regenerates every image's entries — including the west application
//! the Zephyr configure that RUNS this query had just read (issue 1707). It
//! now plans through `plan_query`, which stops after stage 3; everything it
//! prints is fixed by then. Pinned by `build_verb_pipeline.rs`'s
//! `image_facts_writes_nothing`.
//!
//! Generated message crates and the resolved
//! SystemModel already have a producer (`nros sync`); the entry staticlib and
//! the per-build sizes headers already have one (cargo, driven by cmake). What
//! was missing was never a builder — it was the ANSWERS those builders were
//! guessing at.
//!
//! AND IT MUST DEGRADE, NOT FAIL
//!
//! A plain Zephyr application using nano-ros as a module — the book's original
//! flow — is not in a nano-ros workspace at all. For it there is no image and
//! no facts, and that is not an error: `--if-present` exits 0 having printed
//! nothing, so cmake keeps its existing Kconfig derivation. Any other behaviour
//! would break the promise that `west build -b <board> <app>` just works.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use eyre::{Result, bail};

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Image to resolve — `zephyr`, or `<bringup>:<image>` when two bringups
    /// declare the same id.
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::images))]
    pub image: Option<String>,

    /// Workspace root. Defaults to the current directory.
    ///
    /// cmake passes the APPLICATION directory, which is a package inside the
    /// workspace rather than its root, so the root is walked up to from here.
    /// The Zephyr module hook passes the BRINGUP directory: the root is then
    /// the one `model_location::workspace_root` places it in, and a bare image
    /// id is that bringup's.
    #[arg(long)]
    pub workspace: Option<PathBuf>,

    /// nano-ros SDK root. Defaults to a walk-up from the workspace, then this
    /// `nros` binary's own SDK root.
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,

    /// Emit `set(NROS_IMAGE_* …)` lines for `include()`/`cmake -P`.
    #[arg(long)]
    pub cmake: bool,

    /// Select the image whose ENTRY is this package, instead of naming an
    /// image id.
    ///
    /// The question a west build actually has. cmake knows the application
    /// directory it was pointed at and nothing else — not which `[image.*]`
    /// named it — so asking by image id would mean cmake deriving the image,
    /// which is the derivation this verb exists to remove.
    #[arg(long, value_name = "PKG")]
    pub for_entry: Option<String>,

    /// Print nothing and exit 0 when this directory is not in a nano-ros
    /// workspace, or declares no such image.
    ///
    /// For the caller that must work BOTH ways — a west build of an app that
    /// may or may not belong to a workspace.
    #[arg(long)]
    pub if_present: bool,

    /// Resolve EVERY image the workspace declares and print them all, as a
    /// JSON array (needs `--json`).
    ///
    /// The fixture manifest's question: where does each cmake image build?
    /// The answer is the planner's own `cmake_build_dir`, so a reader never
    /// restates the layout.
    #[arg(long, requires = "json", conflicts_with_all = ["image", "for_entry", "cmake"])]
    pub all: bool,

    /// Print JSON instead of `key=value` lines.
    #[arg(long, conflicts_with = "cmake")]
    pub json: bool,
}

/// Walk up to the workspace root from anywhere inside it.
///
/// A nano-ros workspace is recognised by holding a bringup — a package
/// carrying `system.toml`. That is the definition `nros build` already uses
/// (an image is declared in a bringup), so this cannot disagree with it.
///
/// Not `Cargo.toml`: a C or C++ workspace has none, and an entry package HAS
/// one, so walking to the nearest manifest finds the package rather than the
/// workspace.
pub fn workspace_root_from(start: &std::path::Path) -> Option<PathBuf> {
    // Absolute first. `Path::new(".").parent()` is `Some("")` and then `None`,
    // so a relative start ends the walk after one step — and `.` is exactly
    // what a caller passes when it means "here", which cmake does.
    let abs = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    // GitHub #6831 -- one command asks this thousands of times (the RMW index
    // and the knob catalog ask it per lookup), from a handful of directories.
    // Every directory a walk passes on its way to a workspace is remembered
    // with the answer, so a later walk stops at the first one it meets. Only
    // a found workspace is remembered: `nros new` and `configure --migrate`
    // make a workspace while they run, so a remembered "none" could go stale.
    let known = known_workspaces();
    let mut passed: Vec<&std::path::Path> = Vec::new();
    let mut cur = Some(abs.as_path());
    while let Some(dir) = cur {
        if let Some(ws) = known.lock().ok().and_then(|m| m.get(dir).cloned()) {
            remember(known, &passed, &ws);
            return Some(ws);
        }
        WORKSPACE_WALK_STEPS.with(|n| n.set(n.get() + 1));
        let src = dir.join("src"); // source-root: workspace-recognition
        if nros_pkg_index::is_workspace_src(&src, &|d| d.join("system.toml").is_file()) {
            let ws = dir.to_path_buf();
            passed.push(dir);
            remember(known, &passed, &ws);
            return Some(ws);
        }
        passed.push(dir);
        cur = dir.parent();
    }
    None
}

/// Directory to the workspace it is in, for every directory a walk of
/// [`workspace_root_from`] passed on its way to one.
fn known_workspaces() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>> {
    static KNOWN: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>>,
    > = std::sync::OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

fn remember(
    known: &std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>>,
    passed: &[&std::path::Path],
    ws: &std::path::Path,
) {
    if let Ok(mut m) = known.lock() {
        for d in passed {
            m.insert(d.to_path_buf(), ws.to_path_buf());
        }
    }
}

thread_local! {
    /// How many directories [`workspace_root_from`] has examined on this
    /// thread (one `src/` read each), for a test that holds the walk's cost.
    ///
    /// Per THREAD, not per process: `cargo test` runs a crate's tests as
    /// threads of one process, so a process-wide count also counted every
    /// other test's walks inside the window a test measured (measured:
    /// 13 read where 3 were, under a full `--lib` run on 32 threads). The
    /// remembered answers stay process-wide; only the count is the caller's.
    static WORKSPACE_WALK_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The workspace `dir` is in: the nearest ancestor whose `src/` holds a
/// bringup; else `dir` itself when it holds a `system.toml` (a single-package
/// leaf) or is a colcon workspace (its `src/` holds a package -- a `package.xml`, `Cargo.toml`
/// or platform descriptor -- such as a porter's platform package with no
/// bringup yet). `None` when `dir` is in
/// no workspace.
///
/// Issue 3002 -- a verb whose `--workspace` defaults to "here" asks this
/// rather than taking the current directory as a workspace: from `/tmp` or
/// `$HOME` that walked every package left there.
pub fn enclosing_workspace(dir: &std::path::Path) -> Option<PathBuf> {
    if let Some(ws) = workspace_root_from(dir) {
        return Some(ws);
    }
    let leaf = dir.join("system.toml").is_file();
    // A package by any of the manifests a workspace package has: `nros new
    // platform` scaffolds no `package.xml`.
    let is_package = |d: &std::path::Path| {
        ["package.xml", "Cargo.toml", "nros-platform.toml"]
            .iter()
            .any(|m| d.join(m).is_file())
    };
    let src = dir.join("src"); // source-root: workspace-recognition
    let colcon = nros_pkg_index::is_workspace_src(&src, &is_package);
    (leaf || colcon).then(|| dir.to_path_buf())
}

/// The workspace a facts query answers for, from where it was asked.
///
/// Issue 2862 -- the root is `model_location::workspace_root`, the one rule
/// the model readers and `nros build`'s generated files place a bringup by
/// (the nearest `.colcon_workspace` whose `src/` holds `start`, else the
/// nearest of a `src/` outside a package and a `.colcon_workspace` above it).
/// A BRINGUP that rule places nowhere is
/// refused with its reason: nothing else may guess a root for it. A start
/// that is not under its nearest workspace's `src/` -- the workspace root
/// itself, or a build directory below it -- is that workspace, found by
/// [`workspace_root_from`] FIRST, whatever `src/` sits above it.
pub fn facts_root(start: &std::path::Path) -> Result<PathBuf, String> {
    use nros_orchestration_ir::{leaf_system, model_location};
    let abs = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    // GitHub #6616 -- a start that is NOT under its nearest workspace's `src/`
    // (the workspace root itself, or a build directory below it) is not a
    // bringup, so the bringup rule does not apply to it: that rule's "nearest
    // ancestor named `src`" walked past the workspace to whatever `src/` sat
    // above it -- `<home>/src/nano-ros/...` answered `<home>`, and
    // the package walk scanned `$HOME` and the SDK store.
    // source-root: workspace-recognition
    let under_src = |ws: &std::path::Path| abs.starts_with(ws.join("src"));
    if let Some(ws) = workspace_root_from(&abs)
        && !under_src(&ws)
    {
        return Ok(ws);
    }
    match model_location::workspace_root(&abs) {
        Ok(ws) => Ok(ws),
        Err(why) if is_bringup(&abs) && !leaf_system::is_package_dir(&abs) => Err(why),
        Err(_) => workspace_root_from(&abs).ok_or_else(|| {
            format!(
                "{} is not inside a nano-ros workspace (no package carrying \
                 `system.toml` above it)",
                start.display()
            )
        }),
    }
}

fn is_bringup(dir: &std::path::Path) -> bool {
    dir.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
        .is_file()
}

/// The image the query names: a bare id asked from a bringup is THAT
/// bringup's (`<bringup>:<id>`), since two bringups of one workspace may name
/// the same id.
fn qualified_image(image: Option<&str>, start: &std::path::Path) -> Option<String> {
    let image = image?;
    let abs = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    if image.contains(':') || !is_bringup(&abs) {
        return Some(image.to_string());
    }
    Some(format!(
        "{}:{image}",
        crate::cmd::entity_census::bringup_key(&abs)
    ))
}

pub fn run(args: Args) -> Result<()> {
    let start = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir()?,
    };

    let root = match facts_root(&start) {
        Ok(r) => r,
        Err(why) => {
            if args.if_present {
                // A bringup placed nowhere is a reason worth showing; a plain
                // Zephyr application outside any workspace is the common,
                // silent case.
                if is_bringup(&start) && !nros_orchestration_ir::leaf_system::is_package_dir(&start)
                {
                    eprintln!("{why}");
                }
                return Ok(());
            }
            bail!(
                "{why}.\n  A plain Zephyr application need not be in one -- pass \
                 --if-present to make that a no-op rather than an error."
            );
        }
    };

    if args.all {
        let rows = all_facts(&root, args.nano_ros_path.clone())?;
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }

    let build_args = query_args(
        qualified_image(args.image.as_deref(), &start),
        &root,
        args.nano_ros_path.clone(),
        args.for_entry.is_some(),
    );

    // `plan_query`, never `plan_builds`: issue 1716.
    let plans = match crate::cmd::build::plan_query(&build_args) {
        Ok(p) => p,
        Err(e) if args.if_present => {
            // Still "no facts", so still exit 0 -- a workspace that declares no
            // `[image.*]` lands here too, and that is an answer, not a failure.
            // But the reason goes to stderr: discarding it made issue 2180 an
            // empty answer with no cause, on the one host where it happened.
            // The cmake caller prints stderr beside an empty answer.
            eprintln!("{} has no image facts: {e:#}", root.display());
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let selected = match &args.for_entry {
        Some(pkg) => plans
            .iter()
            .find(|p| p.entry_package.as_deref() == Some(pkg.as_str())),
        None => plans.first(),
    };
    let Some(plan) = selected else {
        if args.if_present {
            return Ok(());
        }
        match &args.for_entry {
            Some(pkg) => bail!(
                "no image in {} has entry `{pkg}`.\n  Images: {}",
                root.display(),
                plans
                    .iter()
                    .map(|p| p.qualified.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => bail!("no image resolved in {}", root.display()),
        }
    };

    // Issue 2372 -- what the image's backend is built over on Zephyr (its
    // descriptor's `[rmw.zephyr] module_backend`), which is what Kconfig's
    // `CONFIG_NROS_RMW_*` choice must agree with. For an in-tree backend it is
    // the backend's own name; for an out-of-tree one built over zenoh it is
    // `zenoh`. Unresolvable or unstated: not emitted, and the check compares
    // the name as before (the Kconfig render has already refused such an
    // image on the west road).
    // phase-581 W8 -- the member the image selects (`zephyr_member_of`): a
    // backend that is its own Zephyr module is its own member.
    let module_backend = plan.rmw.as_deref().and_then(|r| {
        crate::orchestration::rmw_index::for_workspace(&root)
            .ok()?
            .zephyr_member_of(r)
            .ok()
            .map(|m| m.name)
    });
    if args.json {
        println!("{}", serde_json::to_string_pretty(&as_json(plan, &root))?);
    } else if args.cmake {
        print!("{}", as_cmake(plan, &root, module_backend.as_deref()));
    } else {
        print!("{}", as_plain(plan, &root));
    }
    Ok(())
}

/// The build args a QUERY plans with: one image, or every image (`all`).
fn query_args(
    image: Option<String>,
    root: &std::path::Path,
    nano_ros_path: Option<PathBuf>,
    all: bool,
) -> crate::cmd::build::Args {
    crate::cmd::build::Args {
        images: image.into_iter().collect(),
        workspace: Some(root.to_path_buf()),
        nano_ros_path,
        // A query resolves; it never runs west, so no Zephyr is looked for.
        zephyr_workspace: None,
        // Selecting BY ENTRY means every image has to be resolved before one
        // can be chosen.
        board: None,
        all,
        emit: None,
        dry_run: true,
        verbose: false,
        explain_sizing: false,
        offline: true,
        // phase-420 W7 — a QUERY resolves the whole workspace. Narrowing it
        // would answer a question nobody asked.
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

/// Every image of the workspace at `root`, as the JSON objects
/// `nros dev image facts --all --json` prints.
pub(crate) fn all_facts(
    root: &std::path::Path,
    nano_ros_path: Option<PathBuf>,
) -> Result<Vec<serde_json::Value>> {
    let plans = crate::cmd::build::plan_query(&query_args(None, root, nano_ros_path, true))?;
    Ok(plans.iter().map(|p| as_json(p, root)).collect())
}

/// `set()` lines, quoted so a path with a space survives.
fn as_cmake(
    plan: &crate::cmd::build::ResolvedBuild,
    root: &std::path::Path,
    zephyr_module_backend: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("# generated by `nros dev image facts --cmake` — do not edit\n");
    let mut put = |k: &str, v: &str| {
        out.push_str(&format!("set(NROS_IMAGE_{k} \"{v}\")\n"));
    };
    put("QUALIFIED", &plan.qualified);
    put("BOARD", &plan.board);
    put("PLATFORM", &plan.platform);
    put("WORKSPACE", &root.display().to_string());
    put("DRIVER", &format!("{:?}", plan.driver).to_lowercase());
    // The four a west build currently re-derives. RMW is the one that can
    // actually disagree — cmake reads `CONFIG_NROS_RMW_*`, the image says
    // `rmw`, and nothing made them agree.
    if let Some(v) = &plan.rmw {
        put("RMW", v);
    }
    if let Some(v) = zephyr_module_backend {
        put("ZEPHYR_MODULE_BACKEND", v);
    }
    if let Some(v) = &plan.entry_package {
        put("ENTRY_PACKAGE", v);
    }
    if let Some(v) = &plan.target {
        put("TARGET", v);
    }
    if let Some(v) = &plan.profile {
        put("PROFILE", v);
    }
    // phase-481 W4 — a cmake image's binary dir, which an image's own
    // configuration can move (`-cfg<hash>`); readers ask rather than restate.
    if let Some(v) = &plan.cmake_build_dir {
        put("CMAKE_BUILD_DIR", v);
    }
    // Issue 1261 — the capability axes, as a cmake list, ALWAYS emitted: an
    // empty value is the answer "this image declares none", which the Zephyr
    // module must be able to tell from "no image answered".
    put("FEATURES", &plan.capabilities.join(";"));
    // Issue 2400 — the key the image's stack allowance is filed under, when
    // its `[image.*]` states one (`nros new` does). Absent: the build's own
    // `<bringup>@<board>`.
    if let Some(v) = &plan.stack_floor_image {
        put("STACK_FLOOR_IMAGE", v);
    }
    // Issue 2400 W2b — `stack_floor = "raise"`: the post-build walk records a
    // raise instead of failing, and `nros build` rebuilds once with it. Only
    // the opt-in is emitted; absent is the default, check.
    if plan.stack_floor_raise {
        put("STACK_FLOOR_MODE", "raise");
    }
    out
}

/// The facts as one JSON object: the plain keys, with `cmake_build_dir`
/// relative to the workspace root (or `null` off the cmake road).
fn as_json(plan: &crate::cmd::build::ResolvedBuild, root: &std::path::Path) -> serde_json::Value {
    serde_json::json!({
        "qualified": plan.qualified,
        "board": plan.board,
        "platform": plan.platform,
        "workspace": root.display().to_string(),
        "driver": format!("{:?}", plan.driver).to_lowercase(),
        "rmw": plan.rmw,
        "entry_package": plan.entry_package,
        "target": plan.target,
        "profile": plan.profile,
        "cmake_build_dir": plan.cmake_build_dir,
        "features": plan.capabilities,
    })
}

fn as_plain(plan: &crate::cmd::build::ResolvedBuild, root: &std::path::Path) -> String {
    let mut out = format!(
        "qualified={}\nboard={}\nplatform={}\nworkspace={}\ndriver={}\n",
        plan.qualified,
        plan.board,
        plan.platform,
        root.display(),
        format!("{:?}", plan.driver).to_lowercase(),
    );
    for (k, v) in [
        ("rmw", &plan.rmw),
        ("entry_package", &plan.entry_package),
        ("target", &plan.target),
        ("profile", &plan.profile),
        ("cmake_build_dir", &plan.cmake_build_dir),
    ] {
        if let Some(v) = v {
            out.push_str(&format!("{k}={v}\n"));
        }
    }
    out.push_str(&format!("features={}\n", plan.capabilities.join(",")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_with(capabilities: &[&str]) -> crate::cmd::build::ResolvedBuild {
        crate::cmd::build::ResolvedBuild {
            launch_exec: None,
            qualified: "demo_bringup:zephyr".to_string(),
            board: "zephyr".to_string(),
            platform: "zephyr".to_string(),
            driver: crate::builder::plan::Driver::West,
            handoff: None,
            rmw: Some("zenoh".to_string()),
            entry_package: Some("zephyr_entry".to_string()),
            target: None,
            profile: None,
            cmake_build_dir: None,
            capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
            stack_floor_image: None,
            stack_floor: None,
            link: None,
            sysroot: None,
            stack_floor_raise: false,
            kernel: None,
            entry_root: None,
            configure: None,
            record: Default::default(),
            output: None,
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: None,
            package_depends: None,
        }
    }

    /// Issue 1261 — the Zephyr module defaults `NROS_FEATURES` from this
    /// line, so it is a cmake LIST, and it is present even when empty: "this
    /// image declares none" must read differently from "no image answered".
    #[test]
    fn the_cmake_facts_carry_a_stated_stack_floor_key_only() {
        let root = std::path::Path::new("/w");
        let mut plan = plan_with(&[]);
        assert!(!as_cmake(&plan, root, None).contains("STACK_FLOOR_IMAGE"));
        plan.stack_floor_image = Some("talker/rust/zenoh@nucleo-f767zi-zephyr".into());
        let facts = as_cmake(&plan, root, None);
        assert!(
            facts.contains(
                "set(NROS_IMAGE_STACK_FLOOR_IMAGE \"talker/rust/zenoh@nucleo-f767zi-zephyr\")\n"
            ),
            "{facts}"
        );
        assert!(!facts.contains("STACK_FLOOR_MODE"), "{facts}");
        plan.stack_floor_raise = true;
        assert!(
            as_cmake(&plan, root, None).contains("set(NROS_IMAGE_STACK_FLOOR_MODE \"raise\")\n")
        );
    }

    #[test]
    fn the_cmake_facts_carry_the_declared_capability_axes() {
        let root = std::path::Path::new("/ws");
        let two = as_cmake(&plan_with(&["param_services", "lifecycle"]), root, None);
        assert!(
            two.contains("set(NROS_IMAGE_FEATURES \"param_services;lifecycle\")\n"),
            "{two}"
        );
        let none = as_cmake(&plan_with(&[]), root, None);
        assert!(none.contains("set(NROS_IMAGE_FEATURES \"\")\n"), "{none}");
    }

    /// Issue 2372 -- the Zephyr module backend rides beside the RMW name, so
    /// the module's agreement check can compare Kconfig against what the
    /// backend is built over rather than against its name.
    #[test]
    fn the_cmake_facts_carry_the_zephyr_module_backend_when_known() {
        let root = std::path::Path::new("/ws");
        let mut p = plan_with(&[]);
        p.rmw = Some("acme".to_string());
        let with = as_cmake(&p, root, Some("zenoh"));
        assert!(with.contains("set(NROS_IMAGE_RMW \"acme\")\n"), "{with}");
        assert!(
            with.contains("set(NROS_IMAGE_ZEPHYR_MODULE_BACKEND \"zenoh\")\n"),
            "{with}"
        );
        let without = as_cmake(&p, root, None);
        assert!(!without.contains("ZEPHYR_MODULE_BACKEND"), "{without}");
    }

    /// GitHub #6616 -- a workspace that sits below some unrelated `src/` (a
    /// runner's checkout is `<home>/src/nano-ros`) is its own facts
    /// root, from the root and from a build dir below it; the root is never
    /// the directory above that `src/`, so the package walk never sees two
    /// same-named trees there (the SDK store's `0.2.src` pair).
    #[test]
    fn a_workspace_below_an_unrelated_src_is_its_own_root() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        // Two same-named cargo packages OUTSIDE the workspace.
        for tool in ["cargo-show-asm", "rustfilt"] {
            let d = home.join(".nros/sdk").join(tool).join("0.2.src");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("Cargo.toml"),
                "[package]\nname = \"x\"\nversion = \"0.2.0\"\n",
            )
            .unwrap();
        }
        // In a nano-ros checkout cloned under `src/`, and in a plain one.
        let clone = home.join("src/nano-ros");
        std::fs::create_dir_all(clone.join("packages/core/nros-core")).unwrap();
        std::fs::write(clone.join(nros_build_paths::CHECKOUT_MARKER), "").unwrap();
        for ws in [
            clone.join("examples/linux/c/custom-msg"),
            home.join("src/my_ws"),
        ] {
            std::fs::create_dir_all(ws.join("src/demo_bringup")).unwrap();
            std::fs::write(ws.join("src/demo_bringup/system.toml"), "[system]\n").unwrap();
            std::fs::create_dir_all(ws.join("build/x")).unwrap();
            assert_eq!(facts_root(&ws), Ok(ws.clone()), "{}", ws.display());
            assert_eq!(facts_root(&ws.join("build/x")), Ok(ws.clone()));
            let members = crate::builder::discover::cargo_members_or_walk(&ws);
            let found = crate::builder::discover::discover(&ws, &members)
                .unwrap_or_else(|e| panic!("{}: {e}", ws.display()));
            assert!(
                found.packages.iter().all(|p| p.dir.starts_with(&ws)),
                "{:?}",
                found.packages
            );
        }
        // Negative control: the scan from the directory above `src/` DOES
        // meet the pair, so the test above would have caught the escape.
        let members = crate::builder::discover::cargo_members_or_walk(&home);
        let e = crate::builder::discover::discover(&home, &members).unwrap_err();
        assert!(e.contains("is in two places"), "{e}");
    }

    /// The walk finds the workspace from a package inside it — which is the
    /// only thing cmake can pass, since a west application knows its own
    /// directory and nothing above it.
    #[test]
    fn the_workspace_is_found_from_a_package_inside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("my_robot");
        std::fs::create_dir_all(ws.join("src/demo_bringup")).unwrap();
        std::fs::write(ws.join("src/demo_bringup/system.toml"), "[system]\n").unwrap();
        let entry = ws.join("src/zephyr_entry");
        std::fs::create_dir_all(&entry).unwrap();

        assert_eq!(workspace_root_from(&entry).as_deref(), Some(ws.as_path()));
    }

    /// Issue 2862 -- the facts' workspace is `model_location::workspace_root`:
    /// a bringup nested below `src/` is placed at the workspace that holds
    /// `src/`, a bare image id asked from it is that bringup's, and a bringup
    /// in no workspace is refused with the rule's reason rather than placed by
    /// a walk.
    #[test]
    fn the_facts_root_of_a_bringup_is_the_one_workspace_rule() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let nested = ws.join("src/test_bringup/unit_bringup");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("system.toml"), "[system]\n").unwrap();
        std::fs::write(
            nested.join("package.xml"),
            "<package><name>unit_test_bringup</name></package>",
        )
        .unwrap();
        let ws = ws.canonicalize().unwrap();
        assert_eq!(facts_root(&nested), Ok(ws.clone()));
        // The walk agrees: a grouped bringup makes `src/` a workspace's (#6333).
        assert_eq!(workspace_root_from(&nested), Some(ws.clone()));
        assert_eq!(
            qualified_image(Some("fvp"), &nested).as_deref(),
            Some("unit_test_bringup:fvp")
        );
        assert_eq!(
            qualified_image(Some("b:fvp"), &nested).as_deref(),
            Some("b:fvp")
        );
        // From the root itself (no `src/` above it) the walk still answers.
        std::fs::create_dir_all(ws.join("src/flat_bringup")).unwrap();
        std::fs::write(ws.join("src/flat_bringup/system.toml"), "[system]\n").unwrap();
        assert_eq!(facts_root(&ws), Ok(ws.clone()));

        let flat = tmp.path().join("flat/my_bringup");
        std::fs::create_dir_all(&flat).unwrap();
        std::fs::write(flat.join("system.toml"), "[system]\n").unwrap();
        let why = facts_root(&flat).unwrap_err();
        assert!(why.contains("is in no workspace"), "{why}");
    }

    /// A bringup is what makes a directory a workspace — NOT a `Cargo.toml`.
    ///
    /// An entry package has a `Cargo.toml`, so a walk to the nearest manifest
    /// would stop at the package and call it the workspace. And a C or C++
    /// workspace has no manifest at all, so it would never terminate anywhere
    /// right.
    #[test]
    fn a_cargo_manifest_alone_is_not_a_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("just_a_crate");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();

        assert_eq!(workspace_root_from(&pkg), None);
    }

    // GitHub #6831.
    /// Asked again and again from directories of one workspace, the walk reads
    /// each directory's `src/` once: the cost does not grow with the number of
    /// questions. And a "no" is never remembered, so a workspace made after it
    /// is found.
    #[test]
    fn the_walk_to_a_workspace_is_paid_once_per_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let bringup = ws.join("src/demo_bringup");
        let deep = ws.join("src/pkg_a/src/deep");
        let other = ws.join("src/pkg_b/include");
        for d in [&bringup, &deep, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(bringup.join("system.toml"), "[system]\nname = \"demo\"\n").unwrap();
        let ws = ws.canonicalize().unwrap();

        assert_eq!(workspace_root_from(&deep), Some(ws.clone()));
        let after_first = WORKSPACE_WALK_STEPS.with(|n| n.get());
        for _ in 0..100 {
            for d in [&deep, &other, &bringup] {
                assert_eq!(workspace_root_from(d), Some(ws.clone()));
            }
        }
        // Only the three directories the first walk did not pass are read
        // (`pkg_b/include`, `pkg_b`, `demo_bringup`); `src/` above them is
        // remembered, and every later question is answered from memory.
        let more = WORKSPACE_WALK_STEPS.with(|n| n.get()) - after_first;
        assert_eq!(more, 3, "directories read for 300 questions");

        let later = tmp.path().join("later");
        std::fs::create_dir_all(later.join("src")).unwrap();
        assert_eq!(workspace_root_from(&later), None);
        std::fs::create_dir_all(later.join("src/b_bringup")).unwrap();
        std::fs::write(later.join("src/b_bringup/system.toml"), "").unwrap();
        assert_eq!(
            workspace_root_from(&later),
            Some(later.canonicalize().unwrap())
        );
    }

    /// Outside any workspace the answer is None, so `--if-present` can turn it
    /// into a clean no-op for the plain-Zephyr-app case.
    #[test]
    fn nothing_above_a_bare_directory() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(workspace_root_from(tmp.path()), None);
    }

    /// A RELATIVE start walks too.
    ///
    /// `Path::new(".").parent()` is `Some("")` and then `None`, so the walk
    /// ended after one step — and `.` is exactly what a caller passes when it
    /// means "here". Measured: `nros image-facts --workspace .` from an entry
    /// package printed nothing at all.
    #[test]
    fn a_relative_start_still_finds_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("my_robot");
        std::fs::create_dir_all(ws.join("src/demo_bringup")).unwrap();
        std::fs::write(ws.join("src/demo_bringup/system.toml"), "[system]\n").unwrap();
        let entry = ws.join("src/zephyr_entry");
        std::fs::create_dir_all(&entry).unwrap();

        let prev = std::env::current_dir().unwrap();
        // `set_current_dir` is process-global; this test is the only one that
        // uses it and restores it immediately.
        std::env::set_current_dir(&entry).unwrap();
        let got = workspace_root_from(std::path::Path::new("."));
        std::env::set_current_dir(prev).unwrap();

        assert_eq!(
            got.map(|p| p.canonicalize().unwrap()),
            Some(ws.canonicalize().unwrap())
        );
    }

    /// Issue 3002 -- a directory holding only leftovers is no workspace; a
    /// leaf, a colcon workspace and a bringup workspace are.
    #[test]
    fn enclosing_workspace_is_none_for_a_directory_of_leftovers() {
        let junk = tempfile::tempdir().unwrap();
        let deep = junk.path().join("a/nros-platform-x");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("nros-platform.toml"), "").unwrap();
        assert_eq!(enclosing_workspace(junk.path()), None);

        let leaf = tempfile::tempdir().unwrap();
        std::fs::write(leaf.path().join("system.toml"), "").unwrap();
        assert_eq!(
            enclosing_workspace(leaf.path()).as_deref(),
            Some(leaf.path())
        );

        let colcon = tempfile::tempdir().unwrap();
        let p = colcon.path().join("src/nros-platform-acmeos");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("package.xml"), "<package/>").unwrap();
        assert_eq!(
            enclosing_workspace(colcon.path()).as_deref(),
            Some(colcon.path())
        );
    }
}
