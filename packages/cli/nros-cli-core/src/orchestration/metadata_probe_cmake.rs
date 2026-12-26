//! phase-308 W1 — the C/C++ metadata probe driver.
//!
//! The Rust producer generates a harness *crate* and `cargo run`s it
//! ([`super::metadata_build`]). A C/C++ component cannot be driven that way:
//! its sources are built by its own `CMakeLists.txt`, through
//! `find_package(nano_ros)` and the `nano_ros_*` verbs. So the probe is a
//! generated **CMake project** that adds the component package as a
//! subdirectory, links it into a one-node probe executable, and runs it.
//!
//! The probe TU itself is NOT written here — it comes from
//! `codegen::entry::emit::emit_typed_probe`, the same emitter that
//! produces real entries. This module owns only the project scaffolding and
//! the configure/build/run invocation.
//!
//! # Why `NROS_RMW=metadata`
//!
//! The probe links a real `libnros_cpp.a`, which force-links whatever backend
//! the component's build selected. Selecting the recording backend by NAME —
//! rather than making it the default — is what keeps that unambiguous: with two
//! registered backends and no selector the executor refuses to open at all.
//!
//! # What this cannot do
//!
//! A component package whose `CMakeLists.txt` pulls board configuration cannot
//! be configured for the host, exactly as a board-coupled Rust crate cannot
//! (issue 0286). Such packages must be reported as un-probeable rather than
//! attempted; the caller degrades them to the sidecar-less path.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use core::fmt::Write as _;

use eyre::{Result, WrapErr, bail};

use crate::codegen::entry::{
    Plan, PlanNode,
    emit::{ProbeExport, emit_typed_probe},
};

/// Everything the driver needs to probe one C/C++ component.
#[derive(Debug, Clone)]
pub struct CmakeProbeOptions {
    /// ROS package name (the sidecar's `package`).
    pub package: String,
    /// Component instance name (the sidecar's `component`).
    pub component: String,
    /// Executable name — the `(package, executable)` key consumers match on.
    pub executable: String,
    /// Fully-qualified class, e.g. `talker_pkg::Talker`.
    pub class: String,
    /// Header to `#include`, e.g. `talker_pkg/Talker.hpp`. Empty when
    /// [`Self::factory`] is set: such a class is never included.
    pub header: String,
    /// GitHub #7189 -- construct the class through the factory its own
    /// translation unit defines (`RCLCPP_COMPONENTS_REGISTER_NODE`), as the
    /// image's entry does for a registration that names no header.
    pub factory: bool,
    /// The component's language. Only C and C++ are probed here — a Rust
    /// component has the cargo harness — and [`probe_language`] is the one
    /// statement of that, asked by the producer and again by the emitter.
    pub language: nros_lang::Language,
    /// `"configure"` or `"rclcpp"`.
    pub shape: String,
    /// The CMake library target the component builds into. The probe LINKS it —
    /// that is what carries the target's PUBLIC include dirs (its own header,
    /// and any generated message headers it depends on).
    pub library_target: String,
    /// The component package directory (holds its `CMakeLists.txt`).
    pub package_dir: PathBuf,
    /// nano-ros checkout, for `find_package(nano_ros)`.
    pub nano_ros_workspace: PathBuf,
    /// Where the probe writes the sidecar.
    pub output_path: PathBuf,
    /// Scratch directory for the generated probe project.
    pub probe_dir: PathBuf,
    /// Issue 2680 -- the workspace packages this component's package needs
    /// configured before it ([`super::probe_deps`]), in dependency order.
    pub deps: Vec<super::probe_deps::ProbeDep>,
    /// Issue 2640 -- the launch values the probe seeds the node with before
    /// it constructs it, as baked text (`probe_seeds`, phase-566 D3). Empty
    /// when no launch instance names the component, or its instances disagree.
    pub seeds: Vec<(String, String)>,
    /// GitHub #7683 -- the launch variant this probe is of, when the
    /// component has two or more (`probe_seeds::Variant::id`): each is its
    /// own harness target writing its own sidecar, over the one library the
    /// package builds. `None` for a component with one variant, or none.
    pub variant: Option<String>,
}

/// The workspace's single probe project (phase-313).
///
/// One project, one `add_subdirectory` per component package, one probe
/// executable per component. The runtime — and the ~1.2 GB of nested
/// `sizes-probe` cargo builds inside `nros-c` and `nros-cpp`'s build scripts —
/// is then built ONCE for the whole workspace instead of once per component.
///
/// Each package is still built by its OWN `CMakeLists.txt`: same verbs, same
/// interface libraries, same generated message headers. That is what makes "it
/// compiled in the probe" mean "it compiles in an entry", and it is why the
/// recorded entity count can be trusted.
pub fn render_probe_cmakelists(comps: &[CmakeProbeOptions]) -> String {
    // Source ids for the generated comments below (kept out of the
    // generated file): probe design phase-313; shared codegen dir issue 1469
    // via the Phase 123.A.7 cache dir; declared capabilities issue 0543; the
    // single lowering is what phase-314 consolidated.
    let mut out = String::from(concat!(
        "# Generated by `nros` — metadata probes for this workspace.\n",
        "# DO NOT EDIT. Each component is built by its own CMakeLists via\n",
        "# add_subdirectory; only the probe executables are synthesized here.\n",
        "cmake_minimum_required(VERSION 3.22)\n",
        "project(nros_metadata_probes LANGUAGES C CXX)\n\n",
        "set(CMAKE_CXX_STANDARD 17)\n",
        "set(CMAKE_CXX_STANDARD_REQUIRED ON)\n\n",
        "# The recording RMW backend rides in on nros-cpp's `metadata-mode` cargo\n",
        "# feature, appended to the umbrella's feature list. Host build only —\n",
        "# never reachable from a firmware one. NOTE: this must be the variable\n",
        "# NanoRosRuntimeCrate reads; a plain cache var is inert.\n",
        "set(NROS_EXTRA_CPP_FEATURES \"metadata-mode\")\n\n",
        "# ONE generation site per message type for the whole probe.\n",
        "#\n",
        "# Without this each package emits the interface closure its own\n",
        "# package.xml resolves into its OWN binary dir, so a type two node\n",
        "# packages share exists under whichever of them the configure reached\n",
        "# first. That site is not stable: this project is re-configured with a\n",
        "# DIFFERENT set of packages by the drop-and-retry loop below and by a\n",
        "# sync whose unprobeable markers cleared, while\n",
        "# `_NROS_PKG_<pkg>_GENERATED_RS_FILES` is a CACHE entry that outlives the\n",
        "# configure. The aggregating FFI crate then `include!`s one dep's closure\n",
        "# from this pass and another's from the last, naming two different copies\n",
        "# of the same type -- and `include!` is textual, so rustc refuses with\n",
        "# E0428 and every component in the workspace goes unprobeable.\n",
        "#\n",
        "# The real board build has no such ambiguity: a shared type is generated\n",
        "# ONCE, under an interface package every node depends on. This is that\n",
        "# same shape, expressed with the mechanism the tree already has for it\n",
        "# (NROS_GEN_CACHE_DIR): all packages emit into one dir keyed by (language,\n",
        "# package), so a type has exactly one path no matter which package\n",
        "# reaches it, and a stale cache entry names the same file a fresh one\n",
        "# does. Inside the probe's own build dir, so it is removed with it.\n",
        "set(NROS_GEN_CACHE_DIR \"${CMAKE_BINARY_DIR}/nros-codegen\")\n\n",
        "# The bringup's DECLARED capabilities, lowered by the same\n",
        "# `nros config show --format cmake` a real build includes (see\n",
        "# NanoRosWorkspace.cmake). The probe compiles the USER'S sources, so it\n",
        "# must compile them with the user's configuration: `safety` lowers to\n",
        "# `NROS_SAFETY_E2E`, which gates\n",
        "# `Node::create_subscription_with_safety` in nros-cpp's header — without\n",
        "# it the probe reported correct code as \"no member named …\".\n",
        "#\n",
        "# The file is WRITTEN by the generator from the CLI's own output, never\n",
        "# re-derived here: a second copy of the feature->define lowering is what\n",
        "# the CLI removed on purpose. OPTIONAL because a workspace with\n",
        "# no bringup legitimately has none.\n",
        "include(\"${CMAKE_CURRENT_LIST_DIR}/nros_capabilities.cmake\" OPTIONAL)\n\n",
        "# This is the metadata probe: a node's device-only libraries are read\n",
        "# from its sysroot and stood in for by host stubs\n",
        "# (nano_ros_device_link_libraries). The sysroots the workspace's images\n",
        "# locate are written beside this file; none when no image links a\n",
        "# device's libraries.\n",
        "set(NROS_METADATA_PROBE ON)\n",
        "include(\"${CMAKE_CURRENT_LIST_DIR}/nros_device_sysroots.cmake\" OPTIONAL)\n\n",
    ));

    // issue 0662 — let the components find their WORKSPACE-LOCAL interface
    // packages, the same way the real workspace build does.
    //
    // `features`' components do `find_package(custom_msgs REQUIRED)` for a
    // sibling under `<ws>/src`. The probe configured with `CMAKE_PREFIX_PATH`
    // = the nano-ros checkout only, so that always failed and all 16 C/C++
    // components in the workspace went unprobed.
    //
    // It reads like a circular dependency and is not: `custom_msgs` is a
    // VERBATIM upstream msg package depending only on `ament_cmake` and
    // `rosidl_default_generators`, both from the ROS install. Nothing it needs
    // comes from `nros sync`. The workspace's own CMakeLists says how it
    // resolves without building or installing anything:
    //
    //     set(NROS_INTERFACE_SEARCH_PATH "${CMAKE_CURRENT_SOURCE_DIR}/src")
    //     # the compat layer auto-emits its Find-stub for packages under this
    //     # search path (Phase 210.A.2). MUST precede `find_package(nano_ros)`.
    //
    // So the probe was missing a search path, not blocked by an ordering cycle.
    //
    // The ORDER is load-bearing and is the workspace's, not a guess: the `set`
    // precedes `find_package(nano_ros)` (the compat layer reads it while the
    // package is being found — `NanoRosCodegenCore.cmake`), and
    // `nros_workspace_interfaces()` follows it, because nano_ros is what
    // defines that function. Emitting the pair together AFTER the
    // `find_package` was tried first and still failed.
    //
    // Derived, not passed: the search root is the component's `<ws>/src`, at
    // any depth below it (`probe_deps::workspace_src`, the same rule the
    // probe's dependency scan uses), and `probe_dir_for_workspace` keys the
    // project on one workspace, so that workspace's roots are the whole
    // answer: `<ws>/src`, then its other interface roots (issue 3141).
    let search_root = comps
        .first()
        .map(|c| super::probe_deps::workspace_interface_roots(&c.package_dir))
        .filter(|roots| !roots.is_empty())
        .map(|roots| {
            let entries: Vec<String> = roots
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            crate::cmd::ws::join_search_path_cmake(&entries)
        });
    if let Some(root) = &search_root {
        // issue 0662; Find-stub emitter from Phase 210.A.2.
        let _ = write!(
            out,
            "# Workspace-local interface packages, via the compat layer's\n\
             # Find-stub emitter. MUST precede\n\
             # find_package(nano_ros).\n\
             set(NROS_INTERFACE_SEARCH_PATH \"{root}\")\n\n"
        );
    }
    out.push_str("find_package(nano_ros REQUIRED)\n\n");
    if search_root.is_some() {
        out.push_str("# Emits the Find-stubs for the packages under the search path above.\n");
        match probe_interface_packages(comps) {
            Some(names) => {
                out.push_str(
                    "# Builds only the workspace interface packages the workspace's\n\
                     # code reaches through package.xml, not every one found.\n\
                     nros_workspace_interfaces(PACKAGES",
                );
                for n in &names {
                    let _ = write!(out, "\n  {n}");
                }
                out.push_str(")\n\n");
            }
            None => out.push_str("nros_workspace_interfaces()\n\n"),
        }
    }

    // Each package added once even when it declares several components, or is
    // a member and another member's dependency too (issue 2680).
    for (name, dir) in add_order(comps) {
        // GitHub #7864 -- each package announces itself before CMake enters
        // it, so an error is attributed to the package being configured when
        // it was raised, whatever path it printed. On stderr (NOTICE), the
        // stream CMake's errors are on, so the two stay in order.
        let _ = writeln!(out, "message(NOTICE \"{PROBE_PACKAGE_MARKER}{name}\")");
        let _ = writeln!(out, "add_subdirectory({} {name})", dir.to_string_lossy());
    }
    // An error after this line (the interface tables, the generate step) is
    // raised in no package.
    let _ = writeln!(out, "message(NOTICE \"{PROBE_PACKAGES_DONE}\")");
    out.push('\n');
    let tables = probe_table_packages(comps);
    if !tables.is_empty() {
        out.push_str(
            "# Every interface package an image of these components reaches, at\n\
             # run time included: the sizing seed reads the bound table that\n\
             # generating each one writes. After the components, whose own CMake\n\
             # settles the language of what it uses. Here find_package() must\n\
             # generate; it only validates by default.\n\
             set(NROS_FIND_PACKAGE_VALIDATE_ONLY OFF)\n\
             foreach(_pkg IN ITEMS",
        );
        for pkg in &tables {
            let _ = write!(out, "\n  {pkg}");
        }
        out.push_str(
            ")\n  if(NOT TARGET ${_pkg}__nano_ros_c AND NOT TARGET ${_pkg}__nano_ros_cpp)\n\
             \x20   find_package(${_pkg} QUIET)\n  endif()\nendforeach()\n",
        );
        out.push('\n');
    }
    for c in comps {
        let _ = writeln!(
            out,
            concat!(
                "add_executable({t} {t}.cpp)\n",
                "# Link the component library, not just build it: linking is what\n",
                "# propagates its PUBLIC include dirs.\n",
                "target_link_libraries({t} PRIVATE {lib})\n",
                "target_link_libraries({t} PRIVATE NanoRos::NanoRosCpp)\n",
                "nano_ros_link_rmw({t})\n",
                // Issue 2787 (RFC-0132 D6), kept out of the generated file.
                "# The census's CAN mock: a node that calls the platform CAN\n",
                "# driver links and opens it here as it does in the census. An\n",
                "# archive, so a node that never calls it links none.\n",
                "nros_link_can_census_mock({t})\n",
                // Issue 3030, kept out of the generated file.
                "# The device libraries the probe reaches, and why it cannot\n",
                "# run, if it cannot: read by the probe runner.\n",
                "_nros_device_libs_report({t})\n",
            ),
            t = c.probe_target(),
            lib = c.library_target,
        );
    }
    out
}

/// The interface packages the sizing seed reads a bound table for, over the
/// probed components: [`tables_needed`], or none when it cannot be resolved
/// (the seed then reports the same reason).
fn probe_table_packages(comps: &[CmakeProbeOptions]) -> Vec<String> {
    let Some(first) = comps.first() else {
        return Vec::new();
    };
    let Ok(ws) = nros_orchestration_ir::model_location::workspace_root(&first.package_dir) else {
        return Vec::new();
    };
    let members: Vec<(&str, &Path)> = comps
        .iter()
        .map(|c| (c.package.as_str(), c.package_dir.as_path()))
        .collect();
    tables_needed(&ws, &members).unwrap_or_default()
}

/// The packages the workspace's bringups name that no probed component stands
/// for, and the workspace packages each reaches: the hand-written C/C++ entry
/// of an image (`[image.<id>] entry`), which registers no component, and a
/// `[[component]]` row whose package the probe found no registration in. The
/// seed reads tables for them like any package a configure adds. One that cannot
/// be found is left out: its own build reports it. #7086.
fn bringup_named_packages(ws: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for bringup in crate::cmd::ws::bringup_dirs(ws, &[]).unwrap_or_default() {
        let Some(sys) = nros_system_include::read_to_string(bringup.join("system.toml"))
            .ok()
            .and_then(|raw| {
                toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw).ok()
            })
        else {
            continue;
        };
        let rows = sys.components.iter().map(|c| c.pkg.as_str());
        if let Ok(reached) = crate::cmd::build::package_closure(ws, &[], rows) {
            out.extend(reached.into_iter().map(|(_, d)| d));
        }
        for (id, image) in sys.resolved_images() {
            let Ok(Some(entry)) = crate::cmd::build::owned_entry_dir(ws, &[], &id, &image) else {
                continue;
            };
            if !entry.join("CMakeLists.txt").is_file() || out.contains(&entry) {
                continue;
            }
            out.extend(
                crate::cmd::build::owned_entry_closure_dirs(ws, &[], &entry).unwrap_or_default(),
            );
            out.push(entry);
        }
    }
    out
}

/// #7086 -- the interface packages an image launching `members` (package name
/// and directory) needs a bound table for, by the seed's own two rules: the
/// workspace packages those and the ones the bringups name reach
/// (`build::package_closure`, run-time dependencies included), and the interface
/// packages each of them reaches
/// (`message_bound_knobs::interface_closure`). The probe generates this set and
/// its completeness check asks for it, so neither can fall short of the seed.
/// `None` when it cannot be resolved.
pub(crate) fn tables_needed(ws: &Path, members: &[(&str, &Path)]) -> Option<Vec<String>> {
    let mut dirs: Vec<PathBuf> = members.iter().map(|(_, d)| d.to_path_buf()).collect();
    let reached =
        crate::cmd::build::package_closure(ws, &[], members.iter().map(|(name, _)| *name)).ok()?;
    dirs.extend(reached.into_iter().map(|(_, d)| d));
    dirs.extend(bringup_named_packages(ws));
    dirs.sort();
    dirs.dedup();
    // No `--base-paths`: the members come from the flagless root set.
    let search = crate::cmd::configure::interface_search_path_for(ws, &[]);
    crate::message_bound_knobs::interface_closure(&dirs, search.as_deref().and_then(|s| s.to_str()))
        .ok()
}

/// The workspace interface packages the probe builds: the set
/// `nros configure` generates for the workspace (`ws::workspace_codegen_set`).
/// `None` when that cannot be answered (no workspace, or a scan that fails);
/// the probe then builds every interface package it finds, as before.
fn probe_interface_packages(comps: &[CmakeProbeOptions]) -> Option<Vec<String>> {
    let first = comps.first()?;
    let ws = nros_orchestration_ir::model_location::workspace_root(&first.package_dir).ok()?;
    crate::cmd::ws::workspace_codegen_set(&ws)
}

/// Issue 2680 -- the packages the probe project adds, each once, every one
/// after the packages it needs.
///
/// The members and their workspace dependencies ([`super::probe_deps`]), in
/// first-seen order (each member's dependencies, then the member), sorted on
/// TRUE edges only: a member after each of its dependencies, a dependency
/// after each it `needs`. Ties keep first-seen order, so a workspace whose
/// members have no workspace dependencies renders exactly as before. Keyed on
/// the package name, which is also the binary dir: two components of one
/// package are one entry.
fn add_order(comps: &[CmakeProbeOptions]) -> Vec<(String, PathBuf)> {
    let mut nodes: Vec<(String, PathBuf)> = Vec::new();
    let mut needs: Vec<Vec<String>> = Vec::new();
    let mut seen = |name: &str, dir: &Path, wants: &[String]| match nodes
        .iter()
        .position(|(n, _)| n == name)
    {
        Some(i) => needs[i].extend(wants.iter().cloned()),
        None => {
            nodes.push((name.to_string(), dir.to_path_buf()));
            needs.push(wants.to_vec());
        }
    };
    for c in comps {
        for d in &c.deps {
            seen(&d.name, &d.dir, &d.needs);
        }
        let wants: Vec<String> = c.deps.iter().map(|d| d.name.clone()).collect();
        seen(&c.package, &c.package_dir, &wants);
    }
    let mut done: Vec<bool> = vec![false; nodes.len()];
    let mut out = Vec::with_capacity(nodes.len());
    while out.len() < nodes.len() {
        // The first not-yet-added node whose needs are all added (or are not
        // nodes here). None means an unsatisfiable remainder, which
        // `probe_deps` refuses before this; added in first-seen order rather
        // than lost.
        let ready = (0..nodes.len()).find(|&i| {
            !done[i]
                && needs[i].iter().all(|n| {
                    nodes
                        .iter()
                        .position(|(m, _)| m == n)
                        .is_none_or(|j| done[j] || j == i)
                })
        });
        let i = ready.unwrap_or_else(|| (0..nodes.len()).find(|&i| !done[i]).unwrap_or(0));
        done[i] = true;
        out.push(nodes[i].clone());
    }
    out
}

impl CmakeProbeOptions {
    /// CMake target name for this component's probe. Package + component, so a
    /// workspace with several components per package stays unambiguous.
    /// GitHub #7683 -- and the launch variant, when there are several.
    pub fn probe_target(&self) -> String {
        let base = format!("probe_{}__{}", self.package, self.component);
        match &self.variant {
            Some(v) => format!("{base}__v{v}"),
            None => base,
        }
        .replace(['-', '.', '/'], "_")
    }

    /// `<package>::<component>`, and ` (launch variant <id>)` when it is one.
    pub fn who(&self) -> String {
        match &self.variant {
            Some(v) => format!("{}::{} (launch variant {v})", self.package, self.component),
            None => format!("{}::{}", self.package, self.component),
        }
    }
}

/// Which languages this probe can serve — the ONE statement of it.
///
/// An exhaustive match, deliberately: the probe is a CMake project linking the
/// C/C++ runtime, so C and C++ are served and Rust is REFUSED with where a Rust
/// component is produced instead (the cargo harness, `metadata_build`). A
/// fourth `Language` variant is a compile error here rather than a silent C++
/// probe — the `_ => "cpp"` wildcard issue 1528 removed from
/// `metadata_refresh`. Both the producer of [`CmakeProbeOptions`] and
/// [`render_probe_main`] ask this, so the refusal has one spelling.
pub fn probe_language(language: nros_lang::Language) -> Result<nros_lang::Language, String> {
    match language {
        nros_lang::Language::C | nros_lang::Language::Cpp => Ok(language),
        nros_lang::Language::Rust => Err(
            "a Rust component is produced by the cargo metadata harness, not by the \
             cmake C/C++ probe"
                .to_string(),
        ),
    }
}

/// The probe TU, from the SAME emitter that produces real entries.
pub fn render_probe_main(o: &CmakeProbeOptions) -> Result<String> {
    // phase-469 — the field is typed now that issue 1528 closed the producer's
    // wildcard; what is left at this edge is the serve-or-refuse question,
    // asked through the same function the producer asks.
    let language = probe_language(o.language)
        .map_err(|why| eyre::eyre!("metadata probe for `{}`: {why}", o.package))?;
    let plan = probe_plan(o, language);
    let export = ProbeExport {
        package: o.package.clone(),
        component: o.component.clone(),
        executable: o.executable.clone(),
        language,
        out_path: o.output_path.display().to_string(),
    };
    emit_typed_probe(&plan, &export)
        .map_err(|e| eyre::eyre!("emit metadata probe for `{}`: {e}", o.package))
}

/// A one-node plan describing just this component.
///
/// `board = "linux"` because the probe is a HOST binary — the same reason one
/// probe covers every deploy target.
fn probe_plan(o: &CmakeProbeOptions, language: nros_lang::Language) -> Plan {
    Plan {
        board: "linux".into(),
        bringup: format!("{}_metadata_probe", o.package),
        launch_file: o.package_dir.join("metadata-probe.launch.xml"),
        nodes: vec![PlanNode {
            pkg: o.package.clone(),
            exec: o.executable.clone(),
            // GitHub #7209 -- a class registered by name alone (upstream's
            // `rclcpp_components_register_node`) names its own node,
            // `Node("stop_mode_operator")`, and its registration's
            // `EXECUTABLE` is a program name, not a node name. Handing the
            // probe's handle the component name (= that EXECUTABLE) renamed
            // the node to `stop_mode_operator_node`, so the probe recorded a
            // node, and every `~/` topic under it, that no image creates. With
            // no name the class's own stands, as it does under upstream's
            // generated `main`.
            name: (!o.factory).then(|| o.component.clone()),
            namespace: None,
            class_name: Some(o.class.clone()),
            class_header: (!o.factory).then(|| o.header.clone()),
            class_factory: o.factory,
            lang: Some(language),
            shape: Some(o.shape.clone()),
            qos_overrides: Vec::new(),
            // Issue 2640 -- the launch values, seeded through the same
            // `declare_calls` an image's entry seeds them with.
            params: o.seeds.clone(),
            remaps: Vec::new(),
            callback_groups: Vec::new(),
            sched_context: None,
            group_tasks: std::collections::BTreeMap::new(),
            stack_bytes: None,
        }],
        depfile_paths: Vec::new(),
        managed_nodes: Vec::new(),
        param_services: false,
        safety: None,
        sched_tasks: Default::default(),
        node_overrides: Vec::new(),
        resolved_sched_tasks: None,
        // The probe is a host binary that opens no session, so it bakes no
        // session rung (issue 0794).
        session: Default::default(),
    }
}

/// Outcome of one component's probe within a batched run.
pub struct ProbeOutcome {
    pub package: String,
    pub component: String,
    /// GitHub #7683 -- the launch variant probed ([`CmakeProbeOptions::variant`]).
    pub variant: Option<String>,
    /// `Ok(())` = the sidecar was written; `Err` = this component only. An
    /// [`Unprobeable`] error is a component the host probe cannot serve by
    /// design (issue 3030), never a failure of the probe.
    pub result: Result<()>,
    /// Issue 3030 -- the device libraries the probe stood a host stub in for
    /// (`nano_ros_device_link_libraries`), so the census was taken without
    /// them.
    pub without: Vec<String>,
}

/// Issue 3030 -- a component the host probe cannot serve: it needs a device
/// library at construction (a vendor function trapped), or a device library
/// cannot be stood in for. Recorded like a failed probe (the marker), but
/// reported as a degrade, since no fix to the probe would change it.
#[derive(Debug)]
pub struct Unprobeable(pub String);

/// The marker reason's prefix that says [`Unprobeable`], so a later sync that
/// skips the component on its marker reports it the same way.
pub const UNPROBEABLE_PREFIX: &str = "un-probeable on the host: ";

impl std::fmt::Display for Unprobeable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{UNPROBEABLE_PREFIX}{}", self.0)
    }
}

impl std::error::Error for Unprobeable {}

/// Issue 3030 -- what the probe project's configure recorded about a probe's
/// device libraries (`_nros_device_libs_report`): the libraries it stubs, and
/// why it cannot run, if it cannot.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DeviceLibs {
    pub without: Vec<String>,
    pub unprobeable: Vec<String>,
}

pub fn read_device_libs(build_dir: &Path, target: &str) -> DeviceLibs {
    let mut out = DeviceLibs::default();
    let path = build_dir
        .join("nros-device-libs")
        .join(format!("{target}.txt"));
    let Ok(text) = std::fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        if let Some(l) = line.strip_prefix("without ") {
            out.without.push(l.to_string());
        } else if let Some(w) = line.strip_prefix("unprobeable ") {
            out.unprobeable.push(w.to_string());
        }
    }
    out
}

/// Issue 3030 -- state the sysroots the workspace's images locate to the
/// probe project (`NROS_PROBE_SYSROOTS`), or remove the file when there are
/// none. Write-if-changed, like every file of the project.
pub fn write_device_sysroots(probe_dir: &Path, sysroots: &[PathBuf]) -> Result<()> {
    let path = probe_dir.join("nros_device_sysroots.cmake");
    if sysroots.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let list: Vec<String> = sysroots
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    crate::atomic_file::atomic_write(
        &path,
        &format!(
            "# Generated by `nros`: the device sysroots of this workspace's images.\n\
             set(NROS_PROBE_SYSROOTS \"{}\")\n",
            list.join(";")
        ),
    )
}

/// Generate + configure ONE project for the whole workspace, then build and run
/// each component's probe individually (phase-313).
///
/// Configure is shared — that is where the saving is — but the BUILD is
/// per-target, so a component whose sources do not compile costs only its own
/// sidecar. Batching the build would make one bad component lose every
/// component's metadata, which is a robustness regression against the
/// per-component projects this replaces.
/// `rmw` is the backend the probe project compiles beside the recording one —
/// see [`probe_rmw`]; the probe never talks through it.
///
/// Issue 2238 (Ruling R46) -- `members` is every C/C++ component the workspace
/// probes (the caller's MEMBERSHIP decision), `stale` the ones to re-probe
/// now. The project ADDS every member, because its configure is the ONE
/// writer of the aggregate `nros-metadata.json` (each package's own
/// `nano_ros_node_register` rows): a project of the stale components alone
/// wrote an aggregate of those alone, and every reader of it -- the resolve
/// that composes an image over the registered population -- lost the rest.
/// Only the stale components are BUILT and RUN, so the cost of a re-probe is
/// unchanged; the members' rows come out of the same unchanged CMakeLists
/// they always did, and the re-probed one's from its edited sources.
pub fn run_probes(
    probe_dir: &Path,
    members: &[CmakeProbeOptions],
    stale: &[CmakeProbeOptions],
    rmw: &str,
    sysroots: &[PathBuf],
) -> Result<Vec<ProbeOutcome>> {
    if stale.is_empty() {
        return Ok(Vec::new());
    }
    let project = probe_project_members(members, stale);
    let comps: &[CmakeProbeOptions] = &project;
    std::fs::create_dir_all(probe_dir)
        .wrap_err_with(|| format!("create {}", probe_dir.display()))?;
    // issue 0562 — write-if-changed: this directory is a cmake project, so a
    // restamped CMakeLists.txt costs a full probe reconfigure per sync.
    crate::atomic_file::atomic_write(
        &probe_dir.join("CMakeLists.txt"),
        &render_probe_cmakelists(comps),
    )?;
    write_capabilities(probe_dir)?;
    write_device_sysroots(probe_dir, sysroots)?;
    for c in comps {
        crate::atomic_file::atomic_write(
            &probe_dir.join(format!("{}.cpp", c.probe_target())),
            &render_probe_main(c)?,
        )?;
        if let Some(parent) = c.output_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let build_dir = probe_dir.join("build");
    let nano_ros = &comps[0].nano_ros_workspace;

    // phase-367 W4 — a configure failure is NOT necessarily the whole project.
    //
    // This used to say "A configure failure IS fatal: it means the project
    // itself is malformed, not that one component is unprobeable", and the
    // measurement says otherwise. `examples/workspaces/features`: six
    // components call `find_package(custom_msgs)` for a WORKSPACE-LOCAL message
    // package, and the probe's `CMAKE_PREFIX_PATH` is the nano-ros checkout
    // only — so those six can never configure here. They took the other
    // ELEVEN down with them, and all seventeen fell back to the SystemModel
    // bound silently.
    //
    // That also contradicted this driver's own contract, stated a few lines
    // below for the BUILD step: "ONE unprobeable component degrades to the
    // sidecar-less path by NAME rather than taking the whole workspace with
    // it". It held for builds and not for configures.
    //
    // So: configure, and on failure drop the components CMake named and retry
    // with the rest. CMake reports `CMake Error at <dir>/CMakeLists.txt:N`,
    // and `<dir>` is a component's own `package_dir` — its own report, not a
    // guess about which component is at fault. Bounded: each retry drops at
    // least one component, so it terminates, and the negative marker from
    // issue 0641 means a workspace pays this once per source change rather
    // than every sync.
    let mut live: Vec<&CmakeProbeOptions> = comps.iter().collect();
    let mut rejected: Vec<(CmakeProbeOptions, String)> = Vec::new();
    let configure = loop {
        match configure_project(probe_dir, &build_dir, nano_ros, rmw) {
            Ok(()) => break Ok(()),
            Err(why) => {
                let text = format!("{why:#}");
                let mut blamed = components_named_in(&text, &live);
                if blamed.is_empty() {
                    blamed = components_last_announced(&text, &live);
                }
                if blamed.is_empty() {
                    // Nothing attributable — the project really is malformed.
                    break Err(why);
                }
                for (c, via) in &blamed {
                    rejected.push((
                        (*c).clone(),
                        blame_reason(via.as_deref(), &format!("{why:#}")),
                    ));
                }
                live.retain(|c| !blamed.iter().any(|(b, _)| same_component(b, c)));
                if live.is_empty() {
                    break Err(why);
                }
                // Re-render without the rejected components and try again.
                let kept: Vec<CmakeProbeOptions> = live.iter().map(|c| (*c).clone()).collect();
                crate::atomic_file::atomic_write(
                    &probe_dir.join("CMakeLists.txt"),
                    &render_probe_cmakelists(&kept),
                )?;
            }
        }
    };
    if configure.is_err() {
        // GitHub #7864 -- `_nros_metadata_emit` rewrites the aggregate after
        // every registration, so a configure that stopped part-way leaves one
        // holding only the packages added before the error. Read later as
        // the workspace's population, it dropped every component after that
        // point, unrelated ones included. Nothing partial stays behind.
        let _ = std::fs::remove_file(build_dir.join("nros-metadata.json"));
    }
    configure?;
    // Build and run only the STALE members that configured (issue 2238).
    let comps: Vec<CmakeProbeOptions> = live
        .iter()
        .filter(|c| stale.iter().any(|s| same_component(s, c)))
        .map(|c| (*c).clone())
        .collect();
    let comps: &[CmakeProbeOptions] = &comps;

    // Issue 3030 -- a probe the configure recorded as un-probeable (a device
    // library with no stub) is neither built nor run: its link would fail on
    // the very symbol it names.
    let mut out = Vec::new();
    let mut runnable = Vec::new();
    for c in comps {
        let libs = read_device_libs(&build_dir, &c.probe_target());
        if libs.unprobeable.is_empty() {
            runnable.push(c.clone());
        } else {
            out.push(ProbeOutcome {
                package: c.package.clone(),
                component: c.component.clone(),
                variant: c.variant.clone(),
                result: Err(Unprobeable(libs.unprobeable.join("; ")).into()),
                without: libs.without,
            });
        }
    }
    let comps: &[CmakeProbeOptions] = &runnable;

    // Build EVERY probe in one parallel invocation. One `cmake --build` per
    // component was serial by construction, and each one links a real
    // `libnros_cpp.a` — on a workspace with seven C/C++ components that is
    // seven sequential link steps inside a single `nros sync`, which is what
    // made sync look like it was hanging for minutes.
    //
    // On failure we fall back to the per-target loop: a batched build reports
    // one anonymous non-zero exit, and this driver's contract is that ONE
    // unprobeable component degrades to the sidecar-less path by NAME rather
    // than taking the whole workspace with it.
    let targets: Vec<String> = comps.iter().map(|c| c.probe_target()).collect();
    let batched = if targets.is_empty() {
        Ok(())
    } else {
        build_all(&build_dir, &targets, nano_ros)
    };

    for c in comps {
        let target = c.probe_target();
        let result = if batched.is_ok() {
            run_one(&build_dir, c, &target)
        } else {
            build_and_run_one(&build_dir, c, &target)
        };
        out.push(ProbeOutcome {
            package: c.package.clone(),
            component: c.component.clone(),
            variant: c.variant.clone(),
            result,
            without: read_device_libs(&build_dir, &target).without,
        });
    }
    // phase-367 W4 — the components dropped to let the rest configure are
    // reported BY NAME as failures, not omitted. A component that silently
    // vanishes from the outcome list is a sidecar nobody knows is missing,
    // which is the failure mode this wave exists to end: seventeen of them
    // fell back to the SystemModel bound with no line of output.
    for (c, why) in rejected {
        // A fresh member that could not configure keeps its sidecar; it is
        // not this run's outcome to report.
        if !stale.iter().any(|s| same_component(s, &c)) {
            continue;
        }
        out.push(ProbeOutcome {
            package: c.package.clone(),
            component: c.component.clone(),
            variant: c.variant.clone(),
            result: Err(eyre::eyre!("{why}")),
            without: Vec::new(),
        });
    }
    discard_cache_if_asked(&build_dir, &out);
    Ok(out)
}

/// Issue 2238 -- the components the probe project adds: every member, the
/// re-probed (`stale`) entry in place of its member's, and a stale component
/// the members do not name added too (a caller passing no membership).
/// Membership is the caller's: a member that left is simply not given.
pub fn probe_project_members(
    members: &[CmakeProbeOptions],
    stale: &[CmakeProbeOptions],
) -> Vec<CmakeProbeOptions> {
    let mut out: Vec<CmakeProbeOptions> = members
        .iter()
        .map(|m| {
            stale
                .iter()
                .find(|s| same_component(s, m))
                .unwrap_or(m)
                .clone()
        })
        .collect();
    for s in stale {
        if !out.iter().any(|o| same_component(o, s)) {
            out.push(s.clone());
        }
    }
    out
}

/// One probe target: the component, and its launch variant (GitHub #7683).
fn same_component(a: &CmakeProbeOptions, b: &CmakeProbeOptions) -> bool {
    a.package == b.package && a.component == b.component && a.variant == b.variant
}

/// Drop the probe's cmake build tree when the caller says it is not worth
/// keeping — issue 0522.
///
/// Measured on `examples/workspaces/c` (sidecars deleted before each run):
///
/// ```text
/// WARM — build tree kept (4.8 GiB)    6.0 s
/// COLD — build tree deleted          23.2 s
/// ```
///
/// So the cache buys ~17 s per re-probe for 4.8 GiB — roughly 3.5 GiB per second
/// saved — and it is only consulted when a sidecar is MISSING, which no lane
/// causes. That makes it a good deal for a developer iterating on a component's
/// metadata and a bad one for a build lane, which pays the disk on every
/// workspace (14 of them, 50.26 GiB measured) to save time it never spends.
///
/// So it is a knob, defaulting to KEEP: `NROS_METADATA_PROBE_CACHE=0` discards.
/// The lanes set it; a developer never sees it.
///
/// **Only on full success.** A failed probe's tree is the evidence — its
/// `CMakeFiles/*.log`, its half-linked targets — and this whole issue was
/// diagnosed by reading exactly that. Deleting it on failure would trade 4.8 GiB
/// for the ability to explain what went wrong.
///
/// Issue 2890 -- the discard drops the CACHE, never the OUTPUTS. The build dir
/// also holds what later steps read: the probe aggregate, the bound table of
/// every interface package (the message-bound seeds, `nros locate`), and the
/// two files `metadata_refresh`'s completeness check asks for. Removing the
/// whole dir made every lane configure refuse a C/C++ Zephyr image ("the
/// metadata probe generated no bound table") and call every C/C++ sidecar
/// stale on the next pass. [`probe_output_kept`] is that set; the rest goes.
fn discard_cache_if_asked(build_dir: &Path, outcomes: &[ProbeOutcome]) {
    let keep = std::env::var("NROS_METADATA_PROBE_CACHE")
        .map(|v| v != "0")
        .unwrap_or(true);
    if keep || outcomes.iter().any(|o| o.result.is_err()) {
        return;
    }
    prune_to_outputs(build_dir);
}

/// Issue 2890 -- whether a path under the probe build dir (relative to it) is
/// an OUTPUT a later step reads, so the cache discard keeps it:
/// - `nros-metadata.json`, the probe aggregate;
/// - `nros-codegen/nano_ros_<lang>/<pkg>/nros_message_bounds.{json,cmake}`;
/// - `CMakeCache.txt` and the used-arguments record, which the completeness
///   check (`metadata_refresh::probe_build_present`) reads.
fn probe_output_kept(rel: &Path) -> bool {
    let parts: Vec<&str> = rel.iter().filter_map(|c| c.to_str()).collect();
    match parts.as_slice() {
        ["nros-metadata.json"] | ["CMakeCache.txt"] => true,
        [one] => *one == PROBE_ARGS_USED,
        ["nros-codegen", lang, _pkg, file] => {
            lang.starts_with("nano_ros_")
                && (*file == rosidl_codegen::INVENTORY_JSON_NAME
                    || *file == rosidl_codegen::INVENTORY_CMAKE_NAME)
        }
        _ => false,
    }
}

/// Remove everything under `build_dir` that [`probe_output_kept`] does not
/// keep, then the directories left empty. Best effort, like the whole-tree
/// removal it replaces: a file that will not go costs disk, never the build.
fn prune_to_outputs(build_dir: &Path) {
    fn walk(root: &Path, dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        let mut kept_any = false;
        for e in entries.flatten() {
            let path = e.path();
            let Ok(ft) = e.file_type() else {
                kept_any = true;
                continue;
            };
            if ft.is_dir() {
                if walk(root, &path) {
                    kept_any = true;
                } else {
                    let _ = std::fs::remove_dir(&path);
                }
            } else {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                if probe_output_kept(rel) {
                    kept_any = true;
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        kept_any
    }
    walk(build_dir, build_dir);
}

#[cfg(test)]
mod discard_tests {
    use super::*;

    /// Issue 2890 -- the discard keeps every output a later step reads and
    /// drops the cache around it.
    #[test]
    fn the_cache_discard_keeps_the_probe_outputs() {
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path();
        let kept = [
            "nros-metadata.json".to_string(),
            "CMakeCache.txt".to_string(),
            PROBE_ARGS_USED.to_string(),
            format!(
                "nros-codegen/nano_ros_cpp/builtin_interfaces/{}",
                rosidl_codegen::INVENTORY_JSON_NAME
            ),
            format!(
                "nros-codegen/nano_ros_c/std_msgs/{}",
                rosidl_codegen::INVENTORY_CMAKE_NAME
            ),
        ];
        let dropped = [
            "CMakeFiles/CMakeOutput.log",
            "nros-codegen/nano_ros_cpp/builtin_interfaces/builtin_interfaces.hpp",
            "nros-codegen/nano_ros_cpp/builtin_interfaces/msg/time.hpp",
            "probe_pkg__comp",
            "cargo/release/libfoo.a",
        ];
        for f in kept.iter().map(String::as_str).chain(dropped) {
            let p = b.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        prune_to_outputs(b);
        for f in &kept {
            assert!(b.join(f).is_file(), "kept output {f} was removed");
        }
        for f in dropped {
            assert!(!b.join(f).exists(), "cache file {f} survived");
        }
        assert!(!b.join("CMakeFiles").exists(), "an emptied dir survived");
        assert!(!b.join("cargo").exists(), "an emptied dir survived");
    }
}

/// Build every probe target in ONE parallel `cmake --build`.
fn build_all(build_dir: &Path, targets: &[String], nano_ros: &Path) -> Result<()> {
    let mut cmd = crate::builder::handoff::build_tool_command("cmake");
    cmd.arg("--build").arg(build_dir).arg("--parallel");
    pin_probe_env(&mut cmd, nano_ros);
    // Multiple `--target` arguments in one invocation: CMake >= 3.15, and this
    // project pins 3.22.
    cmd.arg("--target");
    for t in targets {
        cmd.arg(t);
    }
    run_step(&mut cmd, "build", "all probes")?;
    super::shared_build_dir::check(build_dir)
}

fn build_and_run_one(build_dir: &Path, c: &CmakeProbeOptions, target: &str) -> Result<()> {
    let mut cmd = crate::builder::handoff::build_tool_command("cmake");
    cmd.arg("--build")
        .arg(build_dir)
        .arg("--target")
        .arg(target);
    pin_probe_env(&mut cmd, &c.nano_ros_workspace);
    run_step(&mut cmd, "build", &c.who())?;
    super::shared_build_dir::check(build_dir)?;
    run_one(build_dir, c, target)
}

/// Run a probe that is already built, and check it wrote its sidecar.
fn run_one(build_dir: &Path, c: &CmakeProbeOptions, target: &str) -> Result<()> {
    let staged = crate::orchestration::metadata_refresh::probe_staging_path(&c.output_path);
    let who = c.who();
    // Selecting by NAME is why the backend registers that way: the probe
    // also links the component's real backend, and with two registered and
    // no selector the executor refuses to open.
    // Issue 2827 -- and writes this process's staging file, never the
    // sidecar; the stamp moves it into place.
    let out = Command::new(build_dir.join(target))
        .env("NROS_RMW", "metadata")
        .env("NROS_METADATA_OUT", &staged)
        .output()
        .wrap_err_with(|| format!("spawn metadata probe run for `{who}`"))?;
    check_run(&who, &out)?;
    if !staged.is_file() {
        bail!(
            "metadata probe for `{who}` exited 0 but wrote no sidecar at {}",
            staged.display()
        );
    }
    Ok(())
}

/// Issue 1969 - the probe executor's callback slots: the ceiling of the
/// executor's `u64` ready-set (`ExecutorSizing::cbs` must be <= 64).
pub const PROBE_EXECUTOR_MAX_CBS: usize = 64;

/// Issue 2640 -- the probe's parameter-store slots (`params.max_parameters`,
/// `NROS_PARAMS_MAX_PARAMETERS`).
///
/// The probe runs a component's constructor to see what it declares, so the
/// store must not be what stops it. At the build default (32) a component
/// declaring more -- the Autoware Safety Island's controller declares 149 --
/// found the store full: before issue 2634 every later declaration silently
/// returned its compiled default, so the constructor ran on values the image
/// never has; since 2634 the declaration stops the run and the component goes
/// unprobed. Nothing derives the number for the probe: it is what produces the
/// declaration count. 1,024 slots is ~9 MiB of host BSS, more than any
/// component declares, and it never reaches a firmware build (the probe's
/// cargo directory is keyed on it, `nros_knob_key_fields`).
pub const PROBE_MAX_PARAMETERS: usize = 1024;

/// The parameter-name bytes a store slot holds (`NROS_PARAMS_MAX_NAME_BYTES`,
/// build default 64), for the same reason: a longer declared name is refused
/// with `NameTooLong`, which stops the constructor. ROS 2 sets no limit; 256
/// bytes over the 1,024 slots above is 192 KiB more host BSS.
pub const PROBE_MAX_PARAM_NAME_BYTES: usize = 256;

/// Instances of one component class the per-class store holds
/// (`NROS_RUNTIME_MAX_CLASS_INSTANCES`, build default 2). A census host image
/// starts every node its launch tree names, so a bringup launching a class
/// three times found the store full at the third.
pub const PROBE_MAX_CLASS_INSTANCES: usize = 16;

/// Entity-registry slots per component cell, per kind
/// (`NROS_RUNTIME_MAX_CELL_ENTITIES`, build default 8): a cell registering a
/// ninth subscription is refused. Set to the executor's callback ceiling,
/// [`PROBE_EXECUTOR_MAX_CBS`], since no cell can register more than the
/// executor can hold.
pub const PROBE_MAX_CELL_ENTITIES: usize = PROBE_EXECUTOR_MAX_CBS;

/// The capacities a HOST build that runs a component's constructor to see
/// what it creates must never be stopped by, at the floors above: each is a
/// table whose overflow REFUSES a registration, so a constructor that the
/// image accepts would fail here. A pool that only sizes a buffer and never
/// refuses is not listed: it cannot stop a constructor. Both the metadata
/// probe ([`pin_probe_env`]) and the entity census's host build state them,
/// so neither can refuse a component that the image it describes accepts.
///
/// The census host build names no sizing descriptor to cargo (it shares one
/// runtime between leaves, keyed on its cargo inputs), so without this its
/// runtime took the crate defaults: a 32-slot parameter store, and a
/// component declaring 150 parameters could not construct. The values are
/// constants, so every census host build keeps one key and still shares.
pub fn construction_capacity_env() -> [(&'static str, String); 5] {
    [
        ("NROS_EXECUTOR_MAX_CBS", PROBE_EXECUTOR_MAX_CBS.to_string()),
        (
            "NROS_PARAMS_MAX_PARAMETERS",
            PROBE_MAX_PARAMETERS.to_string(),
        ),
        (
            "NROS_PARAMS_MAX_NAME_BYTES",
            PROBE_MAX_PARAM_NAME_BYTES.to_string(),
        ),
        (
            "NROS_RUNTIME_MAX_CLASS_INSTANCES",
            PROBE_MAX_CLASS_INSTANCES.to_string(),
        ),
        (
            "NROS_RUNTIME_MAX_CELL_ENTITIES",
            PROBE_MAX_CELL_ENTITIES.to_string(),
        ),
    ]
}

/// The log format every host probe builds with, whatever the image states.
///
/// A probe runs on the host to see what a component declares, and nothing it
/// records depends on how log records are encoded. A compact image's
/// `NROS_LOG_FORMAT=compact`, inherited, made the probe's own nros-log refuse
/// to build (the host has no `.nros_log` placement), and the component went
/// unprobed. Not part of [`probe_knob_key`] for the same reason: no sidecar
/// differs by it.
pub const PROBE_LOG_FORMAT: (&str, &str) = ("NROS_LOG_FORMAT", "text");

/// The knobs [`pin_probe_env`] states, as `NAME=value` pairs: part of
/// `probe_inputs_key`, so a sidecar produced under other values reads stale
/// and is probed again rather than trusted.
pub fn probe_knob_key() -> String {
    construction_capacity_env()
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// The variables that would make the host probe compile for another target
/// (see [`pin_probe_env`]).
///
/// The compiler half is what CMake itself exports to a configure's children:
/// one variable per enabled language, `CMAKE_<LANG>_COMPILER_ENV_VAR`.
/// Measured on CMake 3.22 with `project(p C CXX ASM)` under a cross toolchain,
/// a child saw exactly `CC`, `CXX` and `ASM` set to the cross compilers; the
/// other languages' names are listed because a project enabling them exports
/// them the same way. The flag half and `CMAKE_TOOLCHAIN_FILE` are what CMake
/// READS from the environment on a first configure, so a caller exporting
/// them would cross-compile the probe just as surely.
const INHERITED_TOOLCHAIN_ENV: [&str; 22] = [
    // compilers, one per CMake language
    "CC",
    "CXX",
    "ASM",
    "ASM_NASM",
    "ASM_MASM",
    "OBJC",
    "OBJCXX",
    "FC",
    "CUDACXX",
    "HIPCXX",
    "ISPC",
    // flags CMake seeds its first configure from
    "CFLAGS",
    "CXXFLAGS",
    "ASMFLAGS",
    "OBJCFLAGS",
    "OBJCXXFLAGS",
    "FFLAGS",
    "CUDAFLAGS",
    "HIPFLAGS",
    "CPPFLAGS",
    "LDFLAGS",
    // the toolchain itself (CMake >= 3.21 reads it from the environment)
    "CMAKE_TOOLCHAIN_FILE",
];

/// Does `compiler` build for this host? Asks the compiler (`-dumpmachine`),
/// never its name: a host compiler is anything whose target's architecture is
/// this process's. `None` when it cannot be asked.
fn compiler_targets_host(compiler: &Path) -> Option<bool> {
    let out = Command::new(compiler).arg("-dumpmachine").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let machine = String::from_utf8_lossy(&out.stdout);
    let arch = machine.trim().split('-').next()?.to_string();
    let host = std::env::consts::ARCH;
    Some(arch == host || (host == "aarch64" && arch == "arm64"))
}

/// A probe cache that records a compiler which does not build for this host was
/// configured from another target's environment, and CMake never swaps a
/// cached compiler in place. Set its cache aside (renamed, kept as the
/// evidence) so this configure detects the host compiler afresh, and say so.
fn set_aside_cross_cache(build_dir: &Path) -> Result<()> {
    let cache = build_dir.join("CMakeCache.txt");
    let Ok(text) = std::fs::read_to_string(&cache) else {
        return Ok(());
    };
    let Some(compiler) = text
        .lines()
        .find_map(|l| l.strip_prefix("CMAKE_C_COMPILER:"))
        .and_then(|l| l.split_once('=').map(|(_, v)| PathBuf::from(v.trim())))
    else {
        return Ok(());
    };
    if compiler_targets_host(&compiler) != Some(false) {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for name in ["CMakeCache.txt", "CMakeFiles"] {
        let from = build_dir.join(name);
        if from.exists() {
            std::fs::rename(&from, build_dir.join(format!("{name}.cross-{stamp}")))
                .wrap_err_with(|| format!("set aside {}", from.display()))?;
        }
    }
    eprintln!(
        "nros: metadata probe cache {} recorded the compiler {}, which does not build \
         for this host; the probe is a host build, so its cache was set aside \
         (`CMakeCache.txt.cross-{stamp}`) and it is configured afresh",
        build_dir.display(),
        compiler.display()
    );
    Ok(())
}

/// One configure of the probe project.
///
/// Issue 1593 — the configure is PINNED to `nano_ros` on every probe. The build
/// dir persists across syncs, and `find_package` caches `nano_ros_DIR` (and the
/// CLI resolver caches its answer) on the FIRST configure; `CMAKE_PREFIX_PATH`
/// is only consulted while `nano_ros_DIR` is unset, so a later configure with a
/// different prefix kept compiling whichever checkout configured it first,
/// while the sidecar/marker key described `nano_ros`. Passing both values as
/// `-D` overwrites the cached entries in place — a reconfigure, never a wipe —
/// and the cache is then READ BACK ([`check_probe_root`]) so a value some
/// other rung re-derived cannot slip past.
fn configure_project(probe_dir: &Path, build_dir: &Path, nano_ros: &Path, rmw: &str) -> Result<()> {
    set_aside_cross_cache(build_dir)?;
    let probe_args = read_args(&probe_dir.join(PROBE_ARGS_WANTED));
    let dropped = crate::builder::build_args::dropped_defines(
        &read_args(&build_dir.join(PROBE_ARGS_USED)),
        &probe_args,
    );
    let mut cmd = crate::builder::handoff::build_tool_command("cmake");
    cmd.arg("-S")
        .arg(probe_dir)
        .arg("-B")
        .arg(build_dir)
        .arg(format!("-DCMAKE_PREFIX_PATH={}", nano_ros.display()))
        // `nano_rosConfig.cmake` sits at the checkout root.
        .arg(format!("-Dnano_ros_DIR={}", nano_ros.display()))
        // Always passed, so a cache from an earlier answer never decides it.
        .arg(format!("-DNROS_RMW={rmw}"))
        // Issue 2318 — the probe's own profile: no debuginfo, since nothing
        // reads it. Always passed, like NROS_RMW, so a cache keeps no other.
        .arg(format!(
            "-DNROS_CARGO_PROFILE={}",
            nros_cargo_profile::PROBE.name
        ));
    // phase-489 W4 — the C/C++ half of issue 0522. Every workspace's probe
    // project compiled its OWN copy of the runtime staticlib (`nros-cpp` with
    // `metadata-mode`, plus the nested sizes-probe builds): ~60-120 s and
    // ~1.6 GB per C/C++ workspace, fifteen times over in one
    // `just generate-bindings`. The configuration is the same in every one, so
    // the Corrosion cargo dir is shared through issue 0805's KEYED mechanism —
    // `nros_shared_cargo_dir` appends a hash of the full cargo input set, so
    // two projects share only when their cargo inputs are equal. Measured on
    // the 4-core box: `workspaces/cpp`'s cold probe build 76 s alone, 23 s
    // after `workspaces/c` populated the shared dir (`realtime-c`: 10 s).
    // A build dir from before this keeps its real `cargo/` dir and does not
    // share (the module's documented degrade), so nothing is wiped.
    if let Some(shared) =
        super::metadata_build::shared_probe_dir(nano_ros, "corrosion-cargo/metadata-probe")
    {
        cmd.arg(format!("-DNROS_SHARED_CARGO_ROOT={}", shared.display()));
    }
    // phase-559 W10 — one cargo build-dir per key for the generated image
    // roots is built, gated and measured (safe; −68 % probe disk; +40 % probe
    // wall time), and the user ruled on 2026-11-15 that it goes nowhere yet. So
    // the probe passes OFF explicitly: a cached ON from a hand configure cannot
    // survive. The post-build check stays, and is a no-op without the roots'
    // records. Turning it on is a one-line change here, plus the ruling.
    cmd.arg("-DNROS_SHARED_CARGO_BUILD_DIR=OFF");
    // Issue 2676 — one generated image root per CONTENT, so the probes of
    // equal workspaces share one compiled runtime instead of one per build
    // dir (`NanoRosImageCrate.cmake`). Measured on a cold gate: the probe's
    // store 26.2 G -> 3.8 G and `workspace-probes` 1034 s -> 722 s, every probe
    // sidecar byte-identical; the user ruled it ON on 2026-11-18.
    // `NROS_PROBE_SHARED_IMAGE_ROOT=0` turns it off. Always passed, so a cached
    // value from an earlier configure cannot decide it.
    let shared_image_root = std::env::var_os("NROS_PROBE_SHARED_IMAGE_ROOT")
        .is_none_or(|v| v != "0")
        .then(|| super::metadata_build::shared_probe_dir(nano_ros, "image-crates/metadata-probe"))
        .flatten();
    cmd.arg(format!(
        "-DNROS_SHARED_IMAGE_CRATE_ROOT={}",
        shared_image_root
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    ));
    pin_probe_env(&mut cmd, nano_ros);
    // The documented caller pre-set of the codegen tool (NanoRosBootstrapCodegen
    // rung 1): THIS process is the CLI whose stamp the key carries.
    if let Ok(exe) = std::env::current_exe() {
        cmd.arg(format!("-D_NANO_ROS_CODEGEN_TOOL={}", exe.display()));
    }
    // The workspace's own `[image_defaults.build] cmake_args`, last, already
    // validated by the same allowlist as `--cmake-args=`.
    // A variable an earlier configure was given and this one is not stays in
    // CMakeCache.txt, so it is `-U`'d: removing a line from system.toml must
    // remove its effect, not leave the old value deciding.
    cmd.args(dropped.iter().map(|n| format!("-U{n}")));
    cmd.args(&probe_args);
    run_step(&mut cmd, "configure", "workspace").map_err(|e| {
        if probe_args.is_empty() {
            e
        } else {
            e.wrap_err(format!(
                "with [image_defaults.build] cmake_args {probe_args:?}"
            ))
        }
    })?;
    check_probe_root(build_dir, nano_ros)?;
    crate::atomic_file::atomic_write(&build_dir.join(PROBE_ARGS_USED), &args_text(&probe_args))
}

/// The network backend the probe project compiles, chosen from what the
/// workspace's own images select.
///
/// The probe talks only through the recording backend (`NROS_RMW=metadata` at
/// run time), but the runtime it links is built with one network backend too,
/// and nano-ros's cmake defaults that to zenoh. A workspace whose images all
/// use Cyclone therefore compiled `zpico-sys` for its probe — which an
/// installed SDK cannot do until zenoh-pico is provisioned, so the documented
/// first project panicked in a build script for a backend it never uses
/// (phase-517 W5). Compiling what the images compile instead needs nothing
/// `nros setup` did not already provide for them.
///
/// `rmws` is every image's resolved RMW. Only host-buildable backends are
/// candidates (uORB's runtime is a PX4 module), in a fixed order so the answer
/// does not depend on discovery order; with none, the cmake default stands.
pub fn probe_rmw<'a>(rmws: impl IntoIterator<Item = &'a str>) -> &'static str {
    const HOST_BUILDABLE: [&str; 3] = ["zenoh", "cyclonedds", "xrce"];
    let seen: Vec<&str> = rmws.into_iter().collect();
    HOST_BUILDABLE
        .into_iter()
        .find(|r| seen.contains(r))
        .unwrap_or(HOST_BUILDABLE[0])
}

/// The environment every probe cmake invocation carries — configure AND build,
/// because a build can re-run cmake on its own (`RERUN_CMAKE`) and must resolve
/// the same tree and CLI the configure did.
///
/// Issue 1969 - and the probe's executor CAPACITY. The probe is the census: it
/// runs a component's constructor to count what it registers, so its executor
/// must not be the thing that stops it. Left to the build default
/// (`NROS_EXECUTOR_MAX_CBS` 4: the probe has no inventory to derive from - it is
/// what produces one), every component with more than four callback entities
/// failed its constructor with `NodeError::ExecutorFull` and went unprobed (the
/// Autoware safety island's `mrm_handler`: six subscriptions, two service
/// clients and a timer, refused at its fifth subscription).
/// The cap is the executor's ready-set ceiling, so no component that can run
/// at all is refused here. Set for the probe's own build only, and it is part
/// of the shared cargo dir's knob key (`nros_knob_key_fields`, road 2), so it
/// never reaches a firmware build's directory.
fn pin_probe_env(cmd: &mut Command, nano_ros: &Path) {
    // The probe is a HOST build: it runs what it builds. CMake exports the
    // compiler it configured as `CC` / `CXX` to every child of a configure, so
    // a probe reached from a CROSS configure (a NuttX image's configure hook
    // runs `nros configure`, which runs this) inherited
    // `CC=arm-none-eabi-gcc`, and the probe's first configure recorded the
    // cross compiler in its cache for good. Measured: every C/C++ workspace
    // with a NuttX CMake image had a probe cache naming `arm-none-eabi-gcc`
    // under a `Linux` CMakeSystem, and every probe there failed CMake's
    // compiler check. The leak is CMake's, not NuttX's, so it reaches the
    // probe from every cross cmake road (FreeRTOS, ThreadX, Zephyr, bare
    // metal). So the compiler and its flags are never inherited.
    for var in INHERITED_TOOLCHAIN_ENV {
        cmd.env_remove(var);
    }
    cmd.env("NROS_WORKSPACE", nano_ros);
    // Issue 2640 -- and the parameter store's slots, for the same reason.
    cmd.envs(construction_capacity_env());
    cmd.env(PROBE_LOG_FORMAT.0, PROBE_LOG_FORMAT.1);
    if let Ok(exe) = std::env::current_exe() {
        cmd.env("NROS_CLI", exe);
    }
}

/// Issue 1593 — the probe's build dir compiled a different nano-ros tree than
/// the one its result would be keyed on. Never recorded as "unprobeable": the
/// failure (if any) is about the cache, not the component.
#[derive(Debug)]
pub struct ProbeRootMismatch {
    pub wanted: PathBuf,
    pub cached: PathBuf,
    pub build_dir: PathBuf,
}

impl std::fmt::Display for ProbeRootMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            // issue 1593.
            "metadata probe build dir {} compiles nano-ros at {} but this sync's nano-ros is {} \
; no marker written — reconfigure it with \
             `cmake {} -Dnano_ros_DIR={}`",
            self.build_dir.display(),
            self.cached.display(),
            self.wanted.display(),
            self.build_dir.display(),
            self.wanted.display()
        )
    }
}

impl std::error::Error for ProbeRootMismatch {}

/// The nano-ros root a probe build dir's CMakeCache says it compiles —
/// `nano_ros_DIR`, where `find_package(nano_ros)` found `nano_rosConfig.cmake`.
pub fn cached_probe_root(build_dir: &Path) -> Option<PathBuf> {
    let cache = std::fs::read_to_string(build_dir.join("CMakeCache.txt")).ok()?;
    cache.lines().find_map(|l| {
        let (key, value) = l.split_once('=')?;
        let name = key.split(':').next()?;
        (name == "nano_ros_DIR" && !value.is_empty() && !value.ends_with("-NOTFOUND"))
            .then(|| PathBuf::from(value))
    })
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Refuse a probe build dir whose cache names another tree.
fn check_probe_root(build_dir: &Path, nano_ros: &Path) -> Result<()> {
    match cached_probe_root(build_dir) {
        Some(cached) if !same_dir(&cached, nano_ros) => Err(eyre::Report::new(ProbeRootMismatch {
            wanted: nano_ros.to_path_buf(),
            cached,
            build_dir: build_dir.to_path_buf(),
        })),
        _ => Ok(()),
    }
}

/// Components CMake blamed in a configure failure — phase-367 W4.
///
/// CMake reports `CMake Error at <path>/CMakeLists.txt:N (…)`, and for a probe
/// project the only `CMakeLists.txt` outside the generated one belong to the
/// component packages added with `add_subdirectory`. Matching on
/// `package_dir` is therefore CMake's own attribution rather than a guess.
///
/// Returns an empty list when nothing matches, which the caller reads as "the
/// project itself is malformed" and keeps the old fatal behaviour for.
///
/// Issue 2680 -- a dependency package the probe added for a component is
/// blamed through it: an error in `<dep>/CMakeLists.txt` drops every
/// component that needs `<dep>`, and the second field names the dependency.
/// The retry re-renders from the remaining components, so a dependency no
/// one left needs goes with them.
/// GitHub #7864 -- the line the probe project prints before it adds each
/// package (`render_probe_cmakelists`), followed by the package's name.
pub const PROBE_PACKAGE_MARKER: &str = "nros-probe: configuring package ";

/// GitHub #7864 -- the line the probe project prints after its last package.
pub const PROBE_PACKAGES_DONE: &str = "nros-probe: every package added";

/// GitHub #7864 -- the components a failed configure is attributed to when
/// no path in its output names one ([`components_named_in`]): those of the
/// package announced last BEFORE the first `CMake Error`. The announcements
/// and the errors share stderr, so that is the package CMake was configuring
/// when it raised the error. Not simply the last announcement: a
/// `SEND_ERROR` (or one of CMake's own non-fatal errors) lets the configure
/// go on into later packages. An error after the project's last package
/// ([`PROBE_PACKAGES_DONE`], e.g. the generate step's NOTFOUND variables)
/// blames nothing. The path match fails when the error's paths spell the
/// package's directory another way, and before this the whole batch then
/// failed, leaving every unrelated component without its inventory.
fn components_last_announced<'a>(
    output: &str,
    comps: &[&'a CmakeProbeOptions],
) -> Vec<(&'a CmakeProbeOptions, Option<String>)> {
    let mut current: Option<&str> = None;
    for line in output.lines() {
        if line.trim_start().starts_with("CMake Error") {
            break;
        }
        if line.contains(PROBE_PACKAGES_DONE) {
            current = None;
        } else if let Some((_, p)) = line.split_once(PROBE_PACKAGE_MARKER) {
            current = Some(p.trim());
        }
    }
    let Some(pkg) = current else {
        return Vec::new();
    };
    let mut out: Vec<(&CmakeProbeOptions, Option<String>)> = Vec::new();
    for c in comps {
        let via = if c.package == pkg {
            None
        } else if c.deps.iter().any(|d| d.name == pkg) {
            Some(pkg.to_string())
        } else {
            continue;
        };
        if !out.iter().any(|(o, _)| same_component(o, c)) {
            out.push((c, via));
        }
    }
    out
}

fn components_named_in<'a>(
    stderr: &str,
    comps: &[&'a CmakeProbeOptions],
) -> Vec<(&'a CmakeProbeOptions, Option<String>)> {
    let named = |dir: &Path| {
        let dir = dir.to_string_lossy();
        !dir.is_empty() && stderr.contains(&format!("{dir}/CMakeLists.txt"))
    };
    let mut out: Vec<(&CmakeProbeOptions, Option<String>)> = Vec::new();
    for c in comps {
        let via = if named(&c.package_dir) {
            None
        } else if let Some(d) = c.deps.iter().find(|d| named(&d.dir)) {
            Some(d.name.clone())
        } else {
            continue;
        };
        if !out.iter().any(|(o, _)| same_component(o, c)) {
            out.push((c, via));
        }
    }
    out
}

/// Why a component was dropped from the probe project's configure: its own
/// CMakeLists, or (issue 2680) a workspace dependency's, named. The caller
/// reports it as a probe failure, whose summary closes with the probe-args
/// note (`RefreshReport::check_failures`).
///
/// A failure's summary keeps one error line, so the dependency's case leads
/// with a line naming the dependency AND CMake's own error; the full text
/// follows for the marker.
pub fn blame_reason(via: Option<&str>, why: &str) -> String {
    match via {
        None => format!("cannot configure in the probe project: {why}"),
        Some(dep) => {
            let cmake = why
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with("CMake Error"))
                .unwrap_or("its CMakeLists.txt failed");
            format!(
                "error: workspace dependency `{dep}`, which the probe adds before this \
                 component, cannot configure: {cmake}\n{why}"
            )
        }
    }
}

/// A probe run's status. Issue 3030: a host stub's trap (a vendor function
/// called during the probe) is [`Unprobeable`], naming the function.
fn check_run(who: &str, out: &std::process::Output) -> Result<()> {
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(super::device_stub::TRAP_EXIT)
        && let Some(f) = super::device_stub::trapped_function(&stderr)
    {
        return Err(Unprobeable(format!(
            "it calls the device library function `{f}` while it is constructed, and the \
             host probe stands a stub in for the device libraries"
        ))
        .into());
    }
    bail!(
        "metadata probe run failed for `{who}` (exit {}):\n{}\n{}",
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout),
        stderr,
    );
}

fn run_step(cmd: &mut Command, step: &str, who: &str) -> Result<()> {
    let out = cmd
        .output()
        .wrap_err_with(|| format!("spawn metadata probe {step} for `{who}`"))?;
    if !out.status.success() {
        // The component's own build errors are the useful part; surface them
        // rather than just the exit code.
        bail!(
            "metadata probe {step} failed for `{who}` (exit {}):\n{}\n{}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }
    Ok(())
}

/// Lower the workspace's declared capabilities into the probe project — issue
/// 0543.
///
/// `nano_ros_workspace()` runs `nros config show --system <s> --format cmake`
/// and `include()`s the result; this writes the SAME command's output beside the
/// generated `CMakeLists.txt`, which includes it. One lowering, two consumers.
///
/// Best-effort by design: no bringup, or a CLI that cannot answer, leaves the
/// file absent and the probe behaves exactly as before. Nothing here invents a
/// default — a probe that silently enabled everything would hide the real
/// configuration errors it exists to surface.
fn write_capabilities(probe_dir: &Path) -> Result<()> {
    // `<ws>/build/nros-metadata/metadata-probe-cmake` -> `<ws>`.
    let Some(ws_root) = probe_dir.ancestors().nth(3) else {
        return Ok(());
    };
    // The bringups under the workspace's package roots (issue 3121). An
    // unreadable `nros.toml` is the same "no bringup" as before: best-effort.
    let mut systems: Vec<String> = crate::cmd::ws::bringup_dirs(ws_root, &[])
        .unwrap_or_default()
        .iter()
        .filter_map(|d| d.file_name()?.to_str().map(str::to_string))
        .collect();
    systems.sort();
    // Capabilities are per SYSTEM; the probe project is per WORKSPACE
    // (phase-313). With one bringup — every workspace in this tree — that is the
    // same scope. With several there is no single right answer, so skip and say
    // so: a wrong capability set is worse than none.
    let [system] = systems.as_slice() else {
        if systems.len() > 1 {
            eprintln!(
                "sync: metadata — {} bringups in {}; capabilities not lowered into the \
                 probe (the probe is per workspace, capabilities are per system)",
                systems.len(),
                ws_root.display()
            );
        }
        return Ok(());
    };
    // This process IS the CLI, so `config show` is one exec away — no PATH
    // lookup and no stale sibling binary (the shape issue 0363 guards).
    let Ok(nros) = std::env::current_exe() else {
        return Ok(());
    };
    let Ok(out) = Command::new(&nros)
        .args(["config", "show", "--workspace"])
        .arg(ws_root)
        .arg("--system")
        .arg(system)
        .args(["--format", "cmake"])
        .output()
    else {
        return Ok(());
    };
    if !out.status.success() {
        return Ok(());
    }
    crate::atomic_file::atomic_write_bytes(&probe_dir.join("nros_capabilities.cmake"), &out.stdout)
        .wrap_err_with(|| format!("write {}/nros_capabilities.cmake", probe_dir.display()))?;
    Ok(())
}

/// Path helper: the ONE probe project dir for a workspace (phase-313).
///
/// Was per component, which is what made every probe rebuild the runtime.
pub fn probe_dir_for_workspace(root: &Path) -> PathBuf {
    root.join("metadata-probe-cmake")
}

/// RFC-0117 D8's documented exception: the probe is ONE project for the whole
/// workspace, built by `sync` (which `nros configure` runs
/// too, with no command line of `nros build`'s), so it takes no
/// `--cmake-args=` and no per-image `cmake_args`. It reads only the
/// workspace-wide `[image_defaults.build] cmake_args`, which the caller
/// records here with [`set_probe_cmake_args`] before any freshness check.
const PROBE_ARGS_WANTED: &str = "cmake-args.wanted";
/// What the probe's last successful configure was given, in its build dir.
const PROBE_ARGS_USED: &str = "cmake-args.used";

/// Said wherever the probe's arguments matter: on a failure, and in
/// `--dry-run`.
pub const PROBE_ARGS_RULE: &str = "the source probe runs once for the whole workspace and reads \
     only `[image_defaults.build] cmake_args`; put a path the probe needs there";

/// Record the arguments the probe is to be configured with (write-if-changed).
pub fn set_probe_cmake_args(probe_dir: &Path, args: &[String]) -> Result<()> {
    std::fs::create_dir_all(probe_dir)
        .wrap_err_with(|| format!("create {}", probe_dir.display()))?;
    crate::atomic_file::atomic_write(&probe_dir.join(PROBE_ARGS_WANTED), &args_text(args))
}

fn args_text(args: &[String]) -> String {
    args.iter().map(|a| format!("{a}\n")).collect()
}

fn read_args(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|t| t.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Whether the probe build was configured with the arguments now wanted. A
/// change re-probes every C/C++ component, as a missing build does.
pub fn probe_args_current(probe_dir: &Path) -> bool {
    read_args(&probe_dir.join(PROBE_ARGS_WANTED))
        == read_args(&probe_dir.join("build").join(PROBE_ARGS_USED))
}

#[cfg(test)]
mod probe_args_tests {
    use super::*;

    /// A change to the wanted arguments makes the probe build not current,
    /// so every C/C++ component is probed again; the same list is current.
    #[test]
    fn a_changed_argument_list_reprobes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        assert!(probe_args_current(dir), "none wanted, none used");
        set_probe_cmake_args(dir, &["-DA=1".into()]).unwrap();
        assert!(
            !probe_args_current(dir),
            "wanted but not yet configured with"
        );
        std::fs::write(
            dir.join("build").join(PROBE_ARGS_USED),
            args_text(&["-DA=1".into()]),
        )
        .unwrap();
        assert!(probe_args_current(dir));
        set_probe_cmake_args(dir, &["-DA=2".into()]).unwrap();
        assert!(!probe_args_current(dir));
        assert!(PROBE_ARGS_RULE.contains("[image_defaults.build] cmake_args"));
    }

    /// A `-D` dropped from the list is `-U`'d, so the cache cannot keep it.
    #[test]
    fn a_dropped_define_is_undefined() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            crate::builder::build_args::dropped_defines(
                &v(&["-DA=1", "-DB:BOOL=ON", "-Wno-dev"]),
                &v(&["-DA=2"])
            ),
            vec!["B"]
        );
        assert!(crate::builder::build_args::dropped_defines(&v(&[]), &v(&["-DA=1"])).is_empty());
    }
}

#[cfg(test)]
mod w4_configure_attribution_tests {
    use super::*;

    fn opts(dir: &str, pkg: &str) -> CmakeProbeOptions {
        CmakeProbeOptions {
            package: pkg.into(),
            component: "c".into(),
            executable: "e".into(),
            class: "k".into(),
            header: "h".into(),
            factory: false,
            language: nros_lang::Language::Cpp,
            shape: "configure".into(),
            library_target: "t".into(),
            package_dir: PathBuf::from(dir),
            nano_ros_workspace: PathBuf::from("/nano"),
            output_path: PathBuf::from("/out.json"),
            probe_dir: PathBuf::from("/probe"),
            deps: Vec::new(),
            seeds: Vec::new(),
            variant: None,
        }
    }

    /// phase-367 W4 — CMake's own attribution, on its real message shape.
    #[test]
    fn a_blamed_component_is_identified_and_bystanders_are_not() {
        let a = opts("/ws/src/reading_talker_pkg", "reading_talker_pkg");
        let b = opts("/ws/src/qos_talker_pkg", "qos_talker_pkg");
        let all = vec![&a, &b];
        let err = "metadata probe configure failed for `workspace` (exit 1):\n\
                   CMake Error at /ws/src/reading_talker_pkg/CMakeLists.txt:8 (find_package):\n\
                     Could not find a package configuration file provided by \"custom_msgs\"";
        let blamed = components_named_in(err, &all);
        assert_eq!(blamed.len(), 1, "exactly the named component");
        assert_eq!(blamed[0].0.package, "reading_talker_pkg");
        assert_eq!(blamed[0].1, None, "its own CMakeLists, no dependency named");
    }

    /// GitHub #7864 -- an error printed from outside every package (an
    /// installed SDK's find module, its call stack under another spelling of
    /// the package path) is attributed to the last package the project
    /// announced, not to the whole batch; an earlier, healthy package and a
    /// later bystander are not blamed.
    #[test]
    fn an_unattributed_error_blames_the_last_announced_package() {
        let ok = opts("/ws/src/healthy_pkg", "healthy_pkg");
        let bad = opts("/ws/src/traj_pkg", "traj_pkg");
        let later = opts("/ws/src/later_pkg", "later_pkg");
        let all = vec![&ok, &bad, &later];
        let err = format!(
            "metadata probe configure failed for `workspace` (exit 1):\n\
             {m}healthy_pkg\n\
             {m}traj_pkg\n\
             CMake Error at /opt/nano-ros/share/nano-ros/cmake/find/FindEigen3.cmake:74 (message):\n\
               nano-ros: Eigen3 is not available\n\
             Call Stack (most recent call first):\n\
               src/traj_pkg/CMakeLists.txt:9 (find_package)",
            m = PROBE_PACKAGE_MARKER
        );
        assert!(
            components_named_in(&err, &all).is_empty(),
            "no path names a package"
        );
        let blamed = components_last_announced(&err, &all);
        let named: Vec<&str> = blamed.iter().map(|(o, _)| o.package.as_str()).collect();
        assert_eq!(named, ["traj_pkg"]);
        assert_eq!(blamed[0].1, None);
    }

    /// GitHub #7864 -- the last announced package is a dependency: its
    /// dependents are blamed through it; with no announcement nothing is.
    #[test]
    fn a_last_announced_dependency_blames_its_dependents() {
        let dep = super::super::probe_deps::ProbeDep {
            name: "geom_libs".into(),
            dir: PathBuf::from("/ws/src/geom_libs"),
            needs: Vec::new(),
        };
        let mut a = opts("/ws/src/traj_pkg", "traj_pkg");
        a.deps = vec![dep];
        let b = opts("/ws/src/bystander_pkg", "bystander_pkg");
        let all = vec![&a, &b];
        let err = format!(
            "{}geom_libs\nCMake Error at /x/FindEigen3.cmake:1",
            PROBE_PACKAGE_MARKER
        );
        let blamed = components_last_announced(&err, &all);
        assert_eq!(blamed.len(), 1);
        assert_eq!(blamed[0].0.package, "traj_pkg");
        assert_eq!(blamed[0].1.as_deref(), Some("geom_libs"));
        assert!(components_last_announced("CMake Error: generator not found", &all).is_empty());
    }

    /// GitHub #7864 -- the rendered project announces each package right
    /// before adding it, which the attribution above reads.
    #[test]
    fn the_probe_project_announces_each_package_before_adding_it() {
        let a = opts("/ws/src/healthy_pkg", "healthy_pkg");
        let text = render_probe_cmakelists(&[a]);
        let announce = text
            .find(&format!(
                "message(NOTICE \"{PROBE_PACKAGE_MARKER}healthy_pkg\")"
            ))
            .expect("announced");
        let add = text
            .find("add_subdirectory(/ws/src/healthy_pkg healthy_pkg)")
            .expect("added");
        assert!(announce < add, "announced before it is added:\n{text}");
        let done = text
            .find(&format!("message(NOTICE \"{PROBE_PACKAGES_DONE}\")"))
            .expect("the end is announced");
        assert!(add < done, "after the last package:\n{text}");
    }

    /// GitHub #7864 -- a `SEND_ERROR` lets the configure go on into later
    /// packages: the package blamed is the one announced before the FIRST
    /// error, not the last one announced. An error after the last package
    /// (the generate step) blames none.
    #[test]
    fn the_package_before_the_first_error_is_blamed_and_none_after_the_last() {
        let bad = opts("/ws/src/traj_pkg", "traj_pkg");
        let later = opts("/ws/src/later_pkg", "later_pkg");
        let all = vec![&bad, &later];
        let m = PROBE_PACKAGE_MARKER;
        let send = format!(
            "{m}traj_pkg\n\
             CMake Error at /opt/sdk/FindThing.cmake:3 (message):\n  Thing not found\n\
             {m}later_pkg\n\
             {PROBE_PACKAGES_DONE}\n"
        );
        let blamed = components_last_announced(&send, &all);
        let named: Vec<&str> = blamed.iter().map(|(o, _)| o.package.as_str()).collect();
        assert_eq!(named, ["traj_pkg"]);
        let generate = format!(
            "{m}traj_pkg\n{m}later_pkg\n{PROBE_PACKAGES_DONE}\n\
             CMake Error: The following variables are used in this project, but they are set \
             to NOTFOUND.\n"
        );
        assert!(
            components_last_announced(&generate, &all).is_empty(),
            "an error after the last package is no package's"
        );
    }

    /// Issue 2680 -- an error in a dependency package the probe added blames
    /// every component that needs it, naming the dependency, and nobody else.
    #[test]
    fn a_dependency_error_blames_its_dependents_naming_it() {
        let dep = super::super::probe_deps::ProbeDep {
            name: "autoware_controller_libs".into(),
            dir: PathBuf::from("/ws/src/autoware"),
            needs: Vec::new(),
        };
        let mut a = opts("/ws/src/controller_pkg", "controller_pkg");
        a.deps = vec![dep.clone()];
        let mut b = opts("/ws/src/other_pkg", "other_pkg");
        b.deps = vec![dep];
        let c = opts("/ws/src/bystander_pkg", "bystander_pkg");
        let all = vec![&a, &b, &c];
        let err = "metadata probe configure failed for `workspace` (exit 1):\n\
                   CMake Error at /ws/src/autoware/CMakeLists.txt:3 (find_package):\n\
                     Could not find a package configuration file provided by \"Eigen3\"";
        let blamed = components_named_in(err, &all);
        let named: Vec<(&str, Option<&str>)> = blamed
            .iter()
            .map(|(o, via)| (o.package.as_str(), via.as_deref()))
            .collect();
        assert_eq!(
            named,
            [
                ("controller_pkg", Some("autoware_controller_libs")),
                ("other_pkg", Some("autoware_controller_libs")),
            ]
        );
        let why = blame_reason(blamed[0].1.as_deref(), err);
        assert!(
            why.contains("workspace dependency `autoware_controller_libs`"),
            "{why}"
        );
        assert!(
            why.lines()
                .next()
                .unwrap()
                .contains("CMake Error at /ws/src/autoware"),
            "{why}"
        );
    }

    /// An error naming nothing keeps the old fatal behaviour — the project
    /// really can be malformed, and guessing a victim would be worse.
    #[test]
    fn an_unattributable_error_blames_nobody() {
        let a = opts("/ws/src/talker_pkg", "talker_pkg");
        let all = vec![&a];
        assert!(components_named_in("CMake Error: generator not found", &all).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 1969 - every probe cmake invocation (configure and build) sizes
    /// the probe's executor at the ready-set ceiling, so a component with more
    /// than the build default's four callback entities is counted, not
    /// refused with `ExecutorFull`.
    #[test]
    fn the_probe_executor_is_sized_at_the_ready_set_ceiling() {
        let mut cmd = crate::builder::handoff::build_tool_command("cmake");
        pin_probe_env(&mut cmd, Path::new("/nano-ros"));
        let cbs = cmd
            .get_envs()
            .find(|(k, _)| *k == "NROS_EXECUTOR_MAX_CBS")
            .and_then(|(_, v)| v)
            .and_then(|v| v.to_str())
            .map(str::to_owned);
        assert_eq!(cbs.as_deref(), Some("64"));
        assert_eq!(PROBE_EXECUTOR_MAX_CBS, 64);
    }

    /// Issue 2640 -- the probe's parameter store holds more declarations than
    /// any component makes. At the build default (32) the island's 149-parameter
    /// controller filled it: each later declaration returned its compiled
    /// default (since issue 2634, the run stops instead), so the component was
    /// probed on values the image never has, or not at all.
    #[test]
    fn the_probe_parameter_store_never_fills() {
        let mut cmd = crate::builder::handoff::build_tool_command("cmake");
        // The caller's environment does not shrink it.
        cmd.env("NROS_PARAMS_MAX_PARAMETERS", "32");
        pin_probe_env(&mut cmd, Path::new("/nano-ros"));
        let slots = cmd
            .get_envs()
            .find(|(k, _)| *k == "NROS_PARAMS_MAX_PARAMETERS")
            .and_then(|(_, v)| v)
            .and_then(|v| v.to_str())
            .and_then(|v| v.parse::<usize>().ok());
        assert_eq!(slots, Some(PROBE_MAX_PARAMETERS));
        // The island's controller: 149 declarations, plus `use_sim_time` and
        // its launch seeds, with room for a component several times its size.
        const { assert!(PROBE_MAX_PARAMETERS >= 4 * 164) };
        assert!(probe_knob_key().contains(&format!(
            "NROS_PARAMS_MAX_PARAMETERS={PROBE_MAX_PARAMETERS}"
        )));
    }

    /// A compact image's log format does not reach the host probe, whose
    /// nros-log would refuse it.
    #[test]
    fn the_probe_logs_in_text_whatever_the_image_states() {
        let mut cmd = crate::builder::handoff::build_tool_command("cmake");
        cmd.env("NROS_LOG_FORMAT", "compact");
        pin_probe_env(&mut cmd, Path::new("/nano-ros"));
        let format = cmd
            .get_envs()
            .find(|(k, _)| *k == "NROS_LOG_FORMAT")
            .and_then(|(_, v)| v)
            .and_then(|v| v.to_str());
        assert_eq!(format, Some("text"));
    }

    fn opts() -> CmakeProbeOptions {
        CmakeProbeOptions {
            package: "talker_pkg".into(),
            component: "talker".into(),
            executable: "talker".into(),
            class: "talker_pkg::Talker".into(),
            header: "talker_pkg/Talker.hpp".into(),
            factory: false,
            language: nros_lang::Language::Cpp,
            shape: "configure".into(),
            library_target: "talker_lib".into(),
            package_dir: PathBuf::from("/ws/src/talker_pkg"),
            nano_ros_workspace: PathBuf::from("/nano-ros"),
            output_path: PathBuf::from("/ws/src/talker_pkg/metadata/talker.json"),
            probe_dir: PathBuf::from("/scratch/probe"),
            deps: Vec::new(),
            seeds: Vec::new(),
            variant: None,
        }
    }

    /// Issue 3030 -- the probe project says it is the probe, reads the
    /// workspace's device sysroots, and has each probe report the device
    /// libraries it reaches, after its links.
    #[test]
    fn the_probe_states_itself_and_reports_its_device_libraries() {
        let txt = render_probe_cmakelists(std::slice::from_ref(&opts()));
        let probe = txt.find("set(NROS_METADATA_PROBE ON)").expect(&txt);
        let sysroots = txt
            .find("nros_device_sysroots.cmake\" OPTIONAL)")
            .expect(&txt);
        let found = txt.find("find_package(nano_ros REQUIRED)").unwrap();
        assert!(probe < found && sysroots < found, "{txt}");
        let link = txt
            .find("nros_link_can_census_mock(probe_talker_pkg__talker)")
            .unwrap();
        let report = txt
            .find("_nros_device_libs_report(probe_talker_pkg__talker)")
            .expect(&txt);
        assert!(link < report, "{txt}");
    }

    #[test]
    fn the_device_libraries_report_reads_back_and_the_sysroots_file_follows_the_list() {
        let dir = std::env::temp_dir().join(format!("nros-devlibs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nros-device-libs")).unwrap();
        assert_eq!(read_device_libs(&dir, "probe_x"), DeviceLibs::default());
        std::fs::write(
            dir.join("nros-device-libs/probe_x.txt"),
            "without vendor\nwithout npu\nunprobeable it has no sysroot\n",
        )
        .unwrap();
        assert_eq!(
            read_device_libs(&dir, "probe_x"),
            DeviceLibs {
                without: vec!["vendor".into(), "npu".into()],
                unprobeable: vec!["it has no sysroot".into()],
            }
        );
        let file = dir.join("nros_device_sysroots.cmake");
        write_device_sysroots(&dir, &[PathBuf::from("/a"), PathBuf::from("/b c")]).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("set(NROS_PROBE_SYSROOTS \"/a;/b c\")"),
            "{text}"
        );
        write_device_sysroots(&dir, &[]).unwrap();
        assert!(!file.exists(), "no sysroot, no file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue 3030 -- a trap's exit is un-probeable, naming the function; any
    /// other failure, the same status included, stays a failure.
    #[test]
    fn a_trapped_probe_is_unprobeable_and_other_failures_are_not() {
        use std::os::unix::process::ExitStatusExt;
        let run = |code: i32, stderr: &str| std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        };
        let trap = super::super::device_stub::TRAP_EXIT;
        let line = format!(
            "{}vendor_media_open{}\n",
            super::super::device_stub::TRAP_PREFIX,
            super::super::device_stub::TRAP_SUFFIX
        );
        let err = check_run("p::c", &run(trap, &line)).unwrap_err();
        let u = err.downcast_ref::<Unprobeable>().expect("un-probeable");
        assert!(u.0.contains("`vendor_media_open`"), "{u}");
        assert!(format!("{u}").starts_with(UNPROBEABLE_PREFIX));
        let err = check_run("p::c", &run(trap, "segfault\n")).unwrap_err();
        assert!(err.downcast_ref::<Unprobeable>().is_none());
        let err = check_run("p::c", &run(1, &line)).unwrap_err();
        assert!(err.downcast_ref::<Unprobeable>().is_none());
        assert!(check_run("p::c", &run(0, "")).is_ok());
    }

    /// The component is built by its OWN CMakeLists, not a reimplementation of
    /// it — that is what makes "it compiled here" mean "it compiles in an
    /// entry".
    #[test]
    fn cmakelists_adds_the_component_package_and_enables_metadata_mode() {
        let txt = render_probe_cmakelists(std::slice::from_ref(&opts()));
        assert!(
            txt.contains("add_subdirectory(/ws/src/talker_pkg talker_pkg)"),
            "{txt}"
        );
        assert!(txt.contains("find_package(nano_ros REQUIRED)"), "{txt}");
        assert!(
            txt.contains("set(NROS_EXTRA_CPP_FEATURES \"metadata-mode\")"),
            "the recording backend rides in on this feature:\n{txt}"
        );
        assert!(
            txt.contains("nano_ros_link_rmw(probe_talker_pkg__talker)"),
            "{txt}"
        );
        // NanoRosCpp, not NanoRos: only the Cpp target carries the `nros/*.hpp`
        // include dirs, and the probe TU is C++ even for a C component.
        assert!(
            txt.contains("NanoRos::NanoRosCpp"),
            "probe needs the C++ include dirs:\n{txt}"
        );
        // Linking the component lib is what brings its own header's include dir.
        assert!(txt.contains("PRIVATE talker_lib"), "{txt}");
    }

    /// Issue 3011 -- a component nested below `src/` (ASI's FreeRTOS test
    /// entry at `src/asi_tests/asi_unit_test`) points the probe's interface
    /// search path at the workspace's `src/`, where its dependency
    /// `src/asi_common` lives, not at its parent `src/asi_tests`.
    #[test]
    fn a_nested_component_searches_the_whole_workspace_src_for_interfaces() {
        let nested = CmakeProbeOptions {
            package: "asi_unit_test".into(),
            package_dir: PathBuf::from("/ws/src/asi_tests/asi_unit_test"),
            ..opts()
        };
        let txt = render_probe_cmakelists(&[nested]);
        assert!(
            txt.contains("set(NROS_INTERFACE_SEARCH_PATH \"/ws/src\")"),
            "{txt}"
        );
        assert!(!txt.contains("/ws/src/asi_tests\")"), "{txt}");
    }

    /// The probe builds the interface packages the workspace's code reaches
    /// and no others: a workspace vendoring two message repositories through
    /// `package_paths`, probed for one C node that uses one control package,
    /// names that package and its own message dependency, plus the package
    /// the image's entry uses (the configure reads a bound table for it), and
    /// nothing else.
    #[test]
    fn the_probe_builds_only_the_interface_packages_the_workspace_code_reaches() {
        use std::fs;
        fn pkg(dir: &Path, name: &str, deps: &[&str], interface: bool) {
            let deps: String = deps
                .iter()
                .map(|d| format!("<depend>{d}</depend>"))
                .collect();
            let group = if interface {
                "<member_of_group>rosidl_interface_packages</member_of_group>"
            } else {
                ""
            };
            fs::create_dir_all(dir).unwrap();
            fs::write(
                dir.join("package.xml"),
                format!(
                    "<package format=\"3\"><name>{name}</name><version>1.0.0</version>\
                     {deps}{group}</package>\n"
                ),
            )
            .unwrap();
            if interface {
                fs::create_dir_all(dir.join("msg")).unwrap();
                fs::write(dir.join("msg/Report.msg"), "int32 value\n").unwrap();
            } else {
                // source-root: package-src -- the node's own sources.
                fs::create_dir_all(dir.join("src")).unwrap();
                fs::write(dir.join("CMakeLists.txt"), "project(x C)\n").unwrap();
                fs::write(dir.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
            }
        }
        let t = tempfile::tempdir().unwrap();
        let ws = t.path();
        fs::write(
            ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"external\"]\n",
        )
        .unwrap();
        let aw = ws.join("external/autoware_msgs");
        pkg(
            &aw.join("autoware_common_msgs"),
            "autoware_common_msgs",
            &["std_msgs"],
            true,
        );
        pkg(
            &aw.join("autoware_control_msgs"),
            "autoware_control_msgs",
            &["autoware_common_msgs", "builtin_interfaces"],
            true,
        );
        pkg(
            &aw.join("autoware_perception_msgs"),
            "autoware_perception_msgs",
            &["autoware_common_msgs"],
            true,
        );
        pkg(
            &aw.join("autoware_planning_msgs"),
            "autoware_planning_msgs",
            &["autoware_perception_msgs"],
            true,
        );
        let t4 = ws.join("external/tier4_autoware_msgs");
        pkg(
            &t4.join("tier4_perception_msgs"),
            "tier4_perception_msgs",
            &["autoware_perception_msgs"],
            true,
        );
        pkg(&t4.join("tier4_debug_msgs"), "tier4_debug_msgs", &[], true);
        let node = ws.join("src/controller");
        pkg(&node, "controller", &["autoware_control_msgs"], false);
        // An image entry: it carries code but declares no component, so the
        // probe is never asked about it, and it uses a package the node does
        // not.
        pkg(
            &ws.join("src/entry"),
            "entry",
            &["controller", "tier4_debug_msgs"],
            false,
        );
        let comp = CmakeProbeOptions {
            package: "controller".into(),
            package_dir: node,
            ..opts()
        };
        let txt = render_probe_cmakelists(&[comp]);
        assert!(
            txt.contains(
                "nros_workspace_interfaces(PACKAGES\n  autoware_common_msgs\n  \
                 autoware_control_msgs\n  tier4_debug_msgs)\n"
            ),
            "{txt}"
        );
        assert_eq!(
            txt.matches("nros_workspace_interfaces(").count(),
            1,
            "{txt}"
        );
    }

    /// #7086 -- the probe generates every interface package the sizing seed
    /// reads a bound table for, not only those a component's own CMake finds. A
    /// stock ament package finds its build dependencies and leaves an
    /// `<exec_depend>` out, while the Zephyr application reaches it, so the seed
    /// asked for a table nothing had written.
    #[test]
    fn the_probe_finds_the_interface_packages_a_run_time_dependency_reaches() {
        use std::fs;
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".colcon_workspace"), "").unwrap();
        // The node reaches the messages through a library it needs at run time
        // only, as a stock package can.
        let pkg = |name: &str, dep: &str| {
            let d = t.path().join("src").join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(
                d.join("package.xml"),
                format!(
                    "<package format=\"3\"><name>{name}</name><version>1.0.0</version>\
                     <description>d</description>{dep}</package>\n"
                ),
            )
            .unwrap();
            fs::write(d.join("CMakeLists.txt"), format!("project({name} CXX)\n")).unwrap();
            d
        };
        let node = pkg("controller", "<exec_depend>logutils</exec_depend>");
        pkg("logutils", "<depend>std_msgs</depend>");
        let comp = CmakeProbeOptions {
            package: "controller".into(),
            package_dir: node.clone(),
            ..opts()
        };
        let txt = render_probe_cmakelists(std::slice::from_ref(&comp));

        let needed = tables_needed(t.path(), &[("controller", node.as_path())]).unwrap();
        assert!(needed.contains(&"std_msgs".to_string()), "{needed:?}");
        let list = format!("foreach(_pkg IN ITEMS\n  {})", needed.join("\n  "));
        let at = txt
            .find(&list)
            .unwrap_or_else(|| panic!("no table for {needed:?}:\n{txt}"));
        assert!(
            txt.find("add_subdirectory(").expect("the component") < at,
            "the component settles the language of what it uses first:\n{txt}"
        );
        // Without it find_package() stops at "the package exists".
        assert!(
            txt[..at].contains("set(NROS_FIND_PACKAGE_VALIDATE_ONLY OFF)"),
            "{txt}"
        );
    }

    /// #7086 -- a hand-written entry registers no component, and a
    /// `[[component]]` row may name a package the probe finds no registration
    /// in. The seed reads tables for the message packages both reach.
    #[test]
    fn the_packages_a_bringup_names_get_tables() {
        use std::fs;
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(".colcon_workspace"), "").unwrap();
        let pkg = |name: &str, dep: &str| {
            let d = t.path().join("src").join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(
                d.join("package.xml"),
                format!(
                    "<package format=\"3\"><name>{name}</name><version>1.0.0</version>\
                     <description>d</description>{dep}</package>\n"
                ),
            )
            .unwrap();
            fs::write(d.join("CMakeLists.txt"), format!("project({name} CXX)\n")).unwrap();
            d
        };
        let node = pkg("controller", "");
        pkg("logutils", "<depend>std_msgs</depend>");
        pkg("host_test", "<depend>logutils</depend>");
        let members = [("controller", node.as_path())];
        assert_eq!(
            tables_needed(t.path(), &members).unwrap(),
            Vec::<String>::new(),
            "no image names the entry yet"
        );

        let bringup = t.path().join("src/demo_bringup");
        fs::create_dir_all(&bringup).unwrap();
        fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image.linux]\nboard = \"linux\"\n\n\
             [image.host_test]\nboard = \"linux\"\nentry = \"host_test\"\n",
        )
        .unwrap();
        let needed = tables_needed(t.path(), &members).unwrap();
        assert!(needed.contains(&"std_msgs".to_string()), "{needed:?}");

        // The same package as a row, with no entry naming it.
        fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [[component]]\npkg = \"host_test\"\nclass = \"host_test::T\"\nname = \"t\"\n",
        )
        .unwrap();
        let needed = tables_needed(t.path(), &members).unwrap();
        assert!(needed.contains(&"std_msgs".to_string()), "row: {needed:?}");
    }

    /// Issue 2787 -- every probe executable links the census's CAN mock, so a
    /// node that calls `nros_platform_can_*` links and is constructed here as
    /// it is in the census, instead of failing on `undefined reference to
    /// nros_platform_can_close`. Every probe, after find_package (the function
    /// is nano-ros's).
    #[test]
    fn every_probe_links_the_can_census_mock() {
        let mut b = opts();
        b.component = "listener".into();
        let txt = render_probe_cmakelists(&[opts(), b]);
        let find = txt
            .find("find_package(nano_ros REQUIRED)")
            .expect("find_package(nano_ros)");
        for t in ["probe_talker_pkg__talker", "probe_talker_pkg__listener"] {
            let at = txt
                .find(&format!("nros_link_can_census_mock({t})"))
                .unwrap_or_else(|| panic!("{t} must link the CAN mock:\n{txt}"));
            assert!(at > find, "after find_package(nano_ros):\n{txt}");
        }
    }

    /// issue 1469 - every package in the probe emits into ONE codegen dir, so a
    /// message type two node packages share has exactly one generation site and
    /// the aggregating FFI crate cannot `include!` two copies of it (E0428).
    ///
    /// The ORDER is load-bearing: the generators read `NROS_GEN_CACHE_DIR`
    /// while `find_package(nano_ros)` is being resolved, so a `set` after it
    /// would be inert.
    #[test]
    fn the_probe_generates_each_message_type_at_one_site() {
        let txt = render_probe_cmakelists(std::slice::from_ref(&opts()));
        let set = txt
            .find("set(NROS_GEN_CACHE_DIR")
            .unwrap_or_else(|| panic!("probe must pin one codegen dir:\n{txt}"));
        let find = txt
            .find("find_package(nano_ros REQUIRED)")
            .expect("find_package(nano_ros)");
        assert!(
            set < find,
            "the codegen dir must be set BEFORE find_package(nano_ros):\n{txt}"
        );
        assert!(
            txt.contains("set(NROS_GEN_CACHE_DIR \"${CMAKE_BINARY_DIR}/nros-codegen\")"),
            "inside the probe's own build dir, so it is removed with it:\n{txt}"
        );
    }

    // GitHub #3861 (issue 2569).
    /// Each shape gets its own construction, the one the entry makes for it: a
    /// `configure` class is default-constructed and configured, and never
    /// handed the `NodeHandle` it has no constructor for; an `rclcpp` class is
    /// constructed with the handle and is not configured.
    #[test]
    fn the_probe_constructs_each_shape_as_the_entry_does() {
        let configure = render_probe_main(&opts()).expect("emit");
        assert!(configure.contains(".configure("), "{configure}");
        assert!(
            !configure.contains("construct_component< ::talker_pkg::Talker>("),
            "a configure-shape class has no NodeHandle constructor:\n{configure}"
        );
        let mut o = opts();
        o.shape = "rclcpp".into();
        let rclcpp = render_probe_main(&o).expect("emit");
        assert!(rclcpp.contains("::rclcpp::NodeHandle __h("), "{rclcpp}");
        // The entry's one constructor, which takes either the NodeHandle
        // shape or upstream's NodeOptions one.
        assert!(
            rclcpp.contains("construct_component< ::talker_pkg::Talker>(__nros_comp_buf_0, __h)"),
            "{rclcpp}"
        );
        assert!(!rclcpp.contains(".configure("), "{rclcpp}");
    }

    /// GitHub #7189 -- a class registered by name alone (upstream's
    /// `rclcpp_components_register_node`) has no header to include, so the
    /// probe constructs it through the factory its translation unit defines,
    /// as the image's entry does, and includes nothing for it.
    #[test]
    fn a_factory_component_is_probed_through_its_factory() {
        let mut o = opts();
        o.class = "repro::Node".into();
        o.header = String::new();
        o.factory = true;
        o.shape = "rclcpp".into();
        let src = render_probe_main(&o).expect("emit");
        assert!(
            src.contains("namespace repro { class Node; }"),
            "the class is forward-declared:\n{src}"
        );
        assert!(
            src.contains("construct_static< ::repro::Node>("),
            "constructed through its factory:\n{src}"
        );
        assert!(!src.contains("#include \"\""), "{src}");
        assert!(!src.contains("sizeof(::repro::Node)"), "{src}");
        // GitHub #7209 -- and its handle names no node, so the class's own
        // `Node("...")` name stands, not the registration's EXECUTABLE (the
        // component name, `talker` here).
        assert!(
            src.contains("::rclcpp::NodeHandle __h(::rclcpp::global_handle(), nullptr,"),
            "the probe renamed a factory component's node:\n{src}"
        );
        assert!(!src.contains("global_handle(), \"talker\""), "{src}");
    }

    /// The probe TU comes from the entry emitter, so the construction and
    /// `configure` call are the ones a real entry would make.
    #[test]
    fn probe_main_is_the_entry_setup_body_with_a_dump_tail() {
        let src = render_probe_main(&opts()).expect("emit");
        assert!(src.contains("#include \"talker_pkg/Talker.hpp\""), "{src}");
        assert!(src.contains(".configure("), "{src}");
        assert!(
            src.contains("nros_cpp_metadata_dump(\"talker_pkg\", \"talker\", \"talker\", \"cpp\""),
            "{src}"
        );
        assert!(
            src.contains("/ws/src/talker_pkg/metadata/talker.json"),
            "{src}"
        );
        // A component that declares nothing is refused in its own words,
        // not as a bare exit status.
        assert!(
            src.contains("if (dump == -2)")
                && src.contains("declares no publisher, subscription, timer, service, \"\n")
                && src.contains("must declare at least one."),
            "{src}"
        );
        assert!(
            !src.contains("::run_components("),
            "a probe never spins:\n{src}"
        );
    }

    // Issue 2640 -- the launch values are seeded through the same
    // `nros_cpp_declare_node_param` calls an entry makes, BEFORE the node is
    // constructed, so a declaration without a default reads them.
    #[test]
    fn the_probe_seeds_its_launch_values_before_it_constructs_the_node() {
        let unseeded = render_probe_main(&opts()).expect("emit");
        assert!(
            !unseeded.contains("nros_cpp_declare_node_param"),
            "{unseeded}"
        );
        let mut o = opts();
        o.seeds = vec![("ctrl_period_ms".into(), "20".into())];
        let src = render_probe_main(&o).expect("emit");
        let seed = src
            .find("nros_cpp_declare_node_param(::rclcpp::global_handle(), \"talker\", \"ctrl_period_ms\", \"20\")")
            .unwrap_or_else(|| panic!("no seed call:\n{src}"));
        let construct = src.find(".configure(").expect("construction");
        assert!(
            seed < construct,
            "the seed must precede construction:\n{src}"
        );
    }

    /// A C component takes the C-ABI factory seam, not a C++ class construct —
    /// routed by `lang`, by the same emitter branch a real entry uses.
    #[test]
    fn c_components_route_through_the_c_abi_seam() {
        let mut o = opts();
        o.language = nros_lang::Language::C;
        o.package = "c_talker_pkg".into();
        o.class = "c_talker_pkg::Talker".into();
        let src = render_probe_main(&o).expect("emit");
        assert!(
            src.contains("__nros_c_component_c_talker_pkg_configure"),
            "{src}"
        );
    }

    /// phase-469 — the typed field still reaches the emitter only through the
    /// serve-or-refuse question: a Rust component is REFUSED with where it is
    /// produced instead, never rendered as a C++ probe.
    #[test]
    fn a_rust_component_is_refused_rather_than_probed_as_cpp() {
        let mut o = opts();
        o.language = nros_lang::Language::Rust;
        let err = render_probe_main(&o)
            .expect_err("the cmake probe cannot serve a Rust component")
            .to_string();
        assert!(err.contains("cargo metadata harness"), "{err}");
        assert!(err.contains("talker_pkg"), "names the package: {err}");
    }

    /// phase-313 — ONE project for the workspace. Per-component dirs are what
    /// made every probe rebuild the runtime and the nested sizes probes.
    #[test]
    fn the_probe_compiles_the_backend_the_images_select() {
        assert_eq!(probe_rmw(["cyclonedds"]), "cyclonedds");
        assert_eq!(probe_rmw(["xrce", "cyclonedds"]), "cyclonedds");
        assert_eq!(probe_rmw(["cyclonedds", "zenoh"]), "zenoh");
        // Nothing host-buildable, or no images: the cmake default.
        assert_eq!(probe_rmw(["uorb"]), "zenoh");
        assert_eq!(probe_rmw([]), "zenoh");
    }

    #[test]
    fn the_probe_project_is_per_workspace() {
        assert_eq!(
            probe_dir_for_workspace(Path::new("/b")),
            Path::new("/b/metadata-probe-cmake")
        );
    }

    /// GitHub #7683 (design D3) -- a component with two launch variants is
    /// two probe targets, each seeded with its own values and writing its own
    /// sidecar, over the ONE package the project adds (its library builds
    /// once). A component with one variant keeps today's target name.
    #[test]
    fn each_launch_variant_is_its_own_probe_target_over_one_package() {
        let plain = opts();
        assert_eq!(plain.probe_target(), "probe_talker_pkg__talker");
        let variant = |id: &str, v: &str| {
            let mut o = opts();
            o.variant = Some(id.into());
            o.seeds = vec![("ctrl_period".into(), v.into())];
            o.output_path = PathBuf::from(format!(
                "/ws/src/talker_pkg/metadata/talker.variants/{id}.json"
            ));
            o
        };
        let (a, b) = (
            variant("0123456789ab", "0.03"),
            variant("ba9876543210", "0.25"),
        );
        let txt = render_probe_cmakelists(&[a.clone(), b.clone()]);
        assert_eq!(
            txt.matches("add_subdirectory(/ws/src/talker_pkg").count(),
            1,
            "{txt}"
        );
        for (o, v) in [(&a, "0.03"), (&b, "0.25")] {
            let t = o.probe_target();
            assert!(t.ends_with(o.variant.as_deref().unwrap()), "{t}");
            assert!(
                txt.contains(&format!("add_executable({t} {t}.cpp)")),
                "{t}\n{txt}"
            );
            let main = render_probe_main(o).unwrap();
            assert!(
                main.contains(&format!("\"ctrl_period\", \"{v}\"")),
                "{main}"
            );
        }
        assert_ne!(a.probe_target(), b.probe_target());
        assert!(!same_component(&a, &b), "two variants are two probes");
        assert_eq!(
            probe_project_members(std::slice::from_ref(&a), std::slice::from_ref(&b)).len(),
            2
        );
    }

    /// Several components share one project: one `add_subdirectory` per
    /// PACKAGE (deduped), one executable per COMPONENT.
    #[test]
    fn a_batch_adds_each_package_once_and_one_target_per_component() {
        let mut a = opts();
        let mut b = opts();
        b.component = "second".into();
        b.class = "talker_pkg::Second".into();
        b.header = "talker_pkg/Second.hpp".into();
        let mut c = opts();
        c.package = "listener_pkg".into();
        c.component = "listener".into();
        c.package_dir = PathBuf::from("/ws/src/listener_pkg");
        c.library_target = "listener_lib".into();
        a.component = "talker".into();

        let txt = render_probe_cmakelists(&[a, b, c]);
        assert_eq!(
            txt.matches("add_subdirectory(/ws/src/talker_pkg").count(),
            1,
            "one package, added once even with two components:\n{txt}"
        );
        assert!(
            txt.contains("add_subdirectory(/ws/src/listener_pkg"),
            "{txt}"
        );
        for t in [
            "probe_talker_pkg__talker",
            "probe_talker_pkg__second",
            "probe_listener_pkg__listener",
        ] {
            assert!(
                txt.contains(&format!("add_executable({t} {t}.cpp)")),
                "{t}\n{txt}"
            );
        }
    }
}

#[cfg(test)]
mod workspace_dep_render_tests {
    //! Issue 2680 -- the probe adds a member's workspace dependency packages.
    use super::*;
    use crate::orchestration::probe_deps::ProbeDep;

    fn member(pkg: &str, deps: Vec<ProbeDep>) -> CmakeProbeOptions {
        CmakeProbeOptions {
            package: pkg.into(),
            component: pkg.trim_end_matches("_pkg").into(),
            executable: "e".into(),
            class: format!("{pkg}::K"),
            header: "h.hpp".into(),
            factory: false,
            language: nros_lang::Language::Cpp,
            shape: "configure".into(),
            library_target: format!("{pkg}_lib"),
            package_dir: PathBuf::from(format!("/ws/src/{pkg}")),
            nano_ros_workspace: PathBuf::from("/nano"),
            output_path: PathBuf::from(format!("/ws/src/{pkg}/metadata/x.json")),
            probe_dir: PathBuf::from("/probe"),
            deps,
            seeds: Vec::new(),
            variant: None,
        }
    }

    fn dep(name: &str, dir: &str, needs: &[&str]) -> ProbeDep {
        ProbeDep {
            name: name.into(),
            dir: PathBuf::from(format!("/ws/src/{dir}")),
            needs: needs.iter().map(|n| n.to_string()).collect(),
        }
    }

    fn adds(txt: &str) -> Vec<&str> {
        txt.lines()
            .filter(|l| l.starts_with("add_subdirectory("))
            .collect()
    }

    /// The ASI shape: the dependencies come before the member, in their own
    /// order, each under its package name though the directory differs.
    #[test]
    fn dependencies_are_added_before_the_member_that_needs_them() {
        let m = member(
            "controller_pkg",
            vec![
                dep("asi_common", "asi_common", &[]),
                dep("autoware_controller_libs", "autoware", &["asi_common"]),
            ],
        );
        let txt = render_probe_cmakelists(&[m]);
        assert_eq!(
            adds(&txt),
            [
                "add_subdirectory(/ws/src/asi_common asi_common)",
                "add_subdirectory(/ws/src/autoware autoware_controller_libs)",
                "add_subdirectory(/ws/src/controller_pkg controller_pkg)",
            ]
        );
    }

    /// A package that is a member AND another member's dependency is added
    /// exactly once, before the member that needs it, whatever the member
    /// order.
    #[test]
    fn a_member_that_is_also_a_dependency_is_added_once() {
        let lib = member("lib_pkg", Vec::new());
        let node = member("node_pkg", vec![dep("lib_pkg", "lib_pkg", &[])]);
        for comps in [vec![node.clone(), lib.clone()], vec![lib, node]] {
            let txt = render_probe_cmakelists(&comps);
            assert_eq!(
                txt.matches("add_subdirectory(/ws/src/lib_pkg ").count(),
                1,
                "{txt}"
            );
            assert_eq!(
                adds(&txt),
                [
                    "add_subdirectory(/ws/src/lib_pkg lib_pkg)",
                    "add_subdirectory(/ws/src/node_pkg node_pkg)",
                ]
            );
        }
    }

    /// A dependency two members share is added once; a member with no
    /// dependency keeps its place.
    #[test]
    fn a_shared_dependency_is_added_once() {
        let shared = dep("common_lib", "common_lib", &[]);
        let comps = [
            member("plain_pkg", Vec::new()),
            member("a_pkg", vec![shared.clone()]),
            member("b_pkg", vec![shared]),
        ];
        let txt = render_probe_cmakelists(&comps);
        assert_eq!(
            adds(&txt),
            [
                "add_subdirectory(/ws/src/plain_pkg plain_pkg)",
                "add_subdirectory(/ws/src/common_lib common_lib)",
                "add_subdirectory(/ws/src/a_pkg a_pkg)",
                "add_subdirectory(/ws/src/b_pkg b_pkg)",
            ]
        );
    }

    /// Members with no workspace dependencies render as before: member order,
    /// nothing else added.
    #[test]
    fn a_workspace_without_dependencies_renders_in_member_order() {
        let comps = [
            member("talker_pkg", Vec::new()),
            member("listener_pkg", Vec::new()),
        ];
        let txt = render_probe_cmakelists(&comps);
        assert_eq!(
            adds(&txt),
            [
                "add_subdirectory(/ws/src/talker_pkg talker_pkg)",
                "add_subdirectory(/ws/src/listener_pkg listener_pkg)",
            ]
        );
    }
}

#[cfg(test)]
mod incremental_membership_tests {
    use super::*;

    fn member(pkg: &str, class: &str) -> CmakeProbeOptions {
        CmakeProbeOptions {
            package: pkg.into(),
            component: pkg.trim_end_matches("_pkg").into(),
            executable: "e".into(),
            class: class.into(),
            header: "h.hpp".into(),
            factory: false,
            language: nros_lang::Language::Cpp,
            shape: "configure".into(),
            library_target: format!("{pkg}_lib"),
            package_dir: PathBuf::from(format!("/ws/src/{pkg}")),
            nano_ros_workspace: PathBuf::from("/nano"),
            output_path: PathBuf::from(format!("/ws/src/{pkg}/metadata/x.json")),
            probe_dir: PathBuf::from("/probe"),
            deps: Vec::new(),
            seeds: Vec::new(),
            variant: None,
        }
    }

    /// Issue 2238 (phase-530 W6, Ruling R46) -- the probe project's
    /// `nros-metadata.json` is the configure's registration over the packages
    /// the project ADDS, so a re-probe of ONE component of a seven-component
    /// workspace must still add all seven: the aggregate keeps every row and
    /// the re-probed component's row is the updated one. It added only the
    /// stale component, and the aggregate shrank to it.
    #[test]
    fn a_re_probe_of_one_component_keeps_every_member_in_the_aggregate() {
        let pkgs = [
            "talker_pkg",
            "listener_pkg",
            "bulk_listener_pkg",
            "action_client_pkg",
            "action_server_pkg",
            "service_client_pkg",
            "service_server_pkg",
        ];
        let members: Vec<CmakeProbeOptions> = pkgs
            .iter()
            .map(|p| member(p, &format!("{p}::Old")))
            .collect();
        let edited = member("talker_pkg", "talker_pkg::Edited");
        let project = probe_project_members(&members, std::slice::from_ref(&edited));
        assert_eq!(
            project.len(),
            7,
            "{:?}",
            project.iter().map(|c| &c.package).collect::<Vec<_>>()
        );
        let talker: Vec<&CmakeProbeOptions> = project
            .iter()
            .filter(|c| c.package == "talker_pkg")
            .collect();
        assert_eq!(talker.len(), 1);
        assert_eq!(
            talker[0].class, "talker_pkg::Edited",
            "the re-probed row is the updated one"
        );
        let txt = render_probe_cmakelists(&project);
        for p in pkgs {
            assert!(
                txt.contains(&format!("add_subdirectory(/ws/src/{p}")),
                "{p}\n{txt}"
            );
        }
    }

    /// A component the membership no longer names is not added: the probe
    /// keeps the members it is GIVEN, it decides no membership itself.
    #[test]
    fn a_member_that_left_drops_out() {
        let members = vec![member("talker_pkg", "talker_pkg::T")];
        let stale = vec![member("talker_pkg", "talker_pkg::T")];
        assert_eq!(probe_project_members(&members, &stale).len(), 1);
    }
}

#[cfg(test)]
mod probe_root_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::test_support::scratch_dir(&format!("probe-root-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Issue 1593 — the probe build dir's cached `nano_ros_DIR` is read back,
    /// and a dir caching ANOTHER tree is refused, naming both, with a typed
    /// error the caller recognises as "write no marker".
    #[test]
    fn a_build_dir_caching_another_tree_is_refused_naming_both() {
        let dir = scratch("mismatch");
        let (a, b, build) = (dir.join("a"), dir.join("b"), dir.join("build"));
        for d in [&a, &b, &build] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert_eq!(cached_probe_root(&build), None, "no cache yet");
        assert!(
            check_probe_root(&build, &a).is_ok(),
            "no cache is not a mismatch"
        );

        std::fs::write(
            build.join("CMakeCache.txt"),
            format!(
                "# comment\nCMAKE_PREFIX_PATH:UNINITIALIZED={a}\nnano_ros_DIR:PATH={b}\n",
                a = a.display(),
                b = b.display()
            ),
        )
        .unwrap();
        assert_eq!(cached_probe_root(&build), Some(b.clone()));
        let err = check_probe_root(&build, &a).expect_err("B cached, A wanted");
        let mm = err
            .downcast_ref::<ProbeRootMismatch>()
            .expect("typed refusal");
        assert_eq!(
            (mm.wanted.as_path(), mm.cached.as_path()),
            (a.as_path(), b.as_path())
        );
        let text = format!("{err}");
        assert!(
            text.contains(&a.display().to_string()) && text.contains(&b.display().to_string()),
            "the refusal names both roots: {text}"
        );
        assert!(
            check_probe_root(&build, &b).is_ok(),
            "the matching tree passes"
        );

        // A NOTFOUND entry is not a root.
        std::fs::write(
            build.join("CMakeCache.txt"),
            "nano_ros_DIR:PATH=nano_ros_DIR-NOTFOUND\n",
        )
        .unwrap();
        assert_eq!(cached_probe_root(&build), None);
    }
}

#[cfg(test)]
mod host_intent_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::test_support::scratch_dir(&format!("probe-host-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A probe reached from a cross configure inherits that configure's
    /// `CC`/`CXX`; the probe removes every one of them, so its first configure
    /// detects the host compiler whoever started it.
    #[test]
    fn the_probe_inherits_no_compiler_from_its_caller() {
        let mut cmd = crate::builder::handoff::build_tool_command("cmake");
        pin_probe_env(&mut cmd, Path::new("/nano-ros"));
        for var in INHERITED_TOOLCHAIN_ENV {
            let entry = cmd.get_envs().find(|(k, _)| *k == var);
            assert_eq!(
                entry,
                Some((std::ffi::OsStr::new(var), None)),
                "{var} is not removed"
            );
        }
    }

    fn cache_naming(dir: &Path, compiler: &Path) {
        std::fs::write(
            dir.join("CMakeCache.txt"),
            format!("CMAKE_C_COMPILER:FILEPATH={}\n", compiler.display()),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("CMakeFiles")).unwrap();
    }

    fn fake_compiler(dir: &Path, machine: &str) -> PathBuf {
        let cc = dir.join("fake-gcc");
        crate::test_support::write_executable_stub(&cc, &format!("#!/bin/sh\necho {machine}\n"));
        cc
    }

    /// A cache already holding a cross compiler is set aside, kept, and the
    /// live names are free for a fresh host configure.
    #[test]
    fn a_cache_recording_a_cross_compiler_is_set_aside() {
        let dir = scratch("cross");
        let cc = fake_compiler(&dir, "arm-none-eabi");
        cache_naming(&dir, &cc);
        set_aside_cross_cache(&dir).unwrap();
        assert!(!dir.join("CMakeCache.txt").exists());
        assert!(!dir.join("CMakeFiles").exists());
        let kept: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.contains(".cross-"))
            .collect();
        assert_eq!(
            kept.len(),
            2,
            "the evidence is renamed, not deleted: {kept:?}"
        );
    }

    /// A host compiler's cache, and one whose compiler cannot be asked, are
    /// left alone.
    #[test]
    fn a_host_or_unaskable_cache_is_kept() {
        let dir = scratch("host");
        let host = format!("{}-pc-linux-gnu", std::env::consts::ARCH);
        let cc = fake_compiler(&dir, &host);
        cache_naming(&dir, &cc);
        set_aside_cross_cache(&dir).unwrap();
        assert!(dir.join("CMakeCache.txt").exists());

        let gone = scratch("unaskable");
        cache_naming(&gone, &gone.join("no-such-cc"));
        set_aside_cross_cache(&gone).unwrap();
        assert!(gone.join("CMakeCache.txt").exists());
    }
}
