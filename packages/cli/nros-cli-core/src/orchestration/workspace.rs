//! Workspace and package discovery for host planning.

use cargo_nano_ros::package_xml::PackageXml;
use eyre::{Result, WrapErr};
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use super::{
    cargo_metadata_schema::{ComponentMetadata, PackageMetadataNros},
    config::{ComponentConfig, ComponentLinkage, ComponentMetadataConfig, ComponentOverrides},
    source_metadata::ComponentLanguage,
};

/// Permissive envelope for extracting a `[component]` table out of a package's
/// `nros.toml` (Phase 172 W.1 fold) while ignoring sibling tables
/// (`[workspace]` / `[system]` / `[deploy]` / `[node]` / `[[transport]]`).
/// Unknown keys are ignored on purpose — only `[component]` is read here.
#[derive(Debug, Deserialize)]
struct ComponentEnvelope {
    #[serde(default)]
    component: Option<ComponentConfig>,
}

/// Load a component declaration from a manifest path. Handles two forms:
///
/// - **Folded** (Phase 172 W.1): a `[component]` table inside a package's
///   `nros.toml`. Returns `Ok(None)` when that file carries no `[component]`
///   (it is a workspace-root / direct-mode manifest, not a component).
/// - **Legacy**: the standalone whole-file form (`component_nros.toml` or
///   `nros/components/*.toml`), which is deprecated and warns once per file.
pub fn load_component_config(path: &Path) -> Result<Option<ComponentConfig>> {
    let raw = fs::read_to_string(path)
        .wrap_err_with(|| format!("failed to read component manifest {}", path.display()))?;
    let is_nros_toml = path.file_name().and_then(|name| name.to_str()) == Some("nros.toml");
    if is_nros_toml {
        let envelope: ComponentEnvelope =
            toml::from_str(&raw).wrap_err_with(|| format!("failed to parse {}", path.display()))?;
        Ok(envelope.component)
    } else {
        warn_legacy_component_manifest(path);
        let config: ComponentConfig = toml::from_str(&raw)
            .wrap_err_with(|| format!("failed to parse component manifest {}", path.display()))?;
        Ok(Some(config))
    }
}

/// Emit the `component_nros.toml` deprecation notice at most once per file path
/// for the life of the process (Phase 172 W.1 deprecation window).
fn warn_legacy_component_manifest(path: &Path) {
    static WARNED: LazyLock<Mutex<BTreeSet<PathBuf>>> =
        LazyLock::new(|| Mutex::new(BTreeSet::new()));
    if WARNED.lock().unwrap().insert(path.to_path_buf()) {
        // Phase 172 W.1.
        eprintln!(
            "warning: `{}` is a deprecated standalone component manifest; fold it into the \
             package's `nros.toml` as a `[component]` table. The standalone form still \
             works during the deprecation window.",
            path.display()
        );
    }
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
    pub packages: Vec<Package>,
}

#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub root: PathBuf,
    pub package_xml: PathBuf,
    /// Phase 254 — the package's `system.toml` (bringup pkg), the typed
    /// capability/topology SSoT (RFC-0004). `None` for non-bringup packages.
    pub system_toml: Option<PathBuf>,
    pub launch_files: Vec<PathBuf>,
    pub manifest_files: Vec<PathBuf>,
    pub metadata_files: Vec<PathBuf>,
    /// Component-declaration candidates that tie a package to a
    /// `nros::component!` export + its source-metadata path (Phase 126.B.7).
    /// In preference order: the package's folded `nros.toml` `[component]`
    /// table (W.1), the legacy standalone `component_nros.toml`, then any
    /// `nros/components/*.toml`. An `nros.toml` without a `[component]` table
    /// is filtered out at parse time (`load_component_config`).
    pub component_config_files: Vec<PathBuf>,
    /// Phase 212.M-F.17 — summaries derived from the package's
    /// `[package.metadata.nros.{component,components,node,nodes}]` tables
    /// in `Cargo.toml`. Populated at discovery time; one entry per
    /// declared component. Empty when the package has no `Cargo.toml`
    /// or no nros component metadata table.
    pub cargo_component_metadata: Vec<CargoComponentSummary>,
    /// Phase 219.L — summaries derived from `nano_ros_node_register(...)`
    /// calls in the package's `CMakeLists.txt`. Populated at discovery
    /// time; one entry per static call. Empty when the package has no
    /// `CMakeLists.txt` or no `nano_ros_node_register` call. Lets
    /// `nros metadata` / `nros plan` discover pure-C/C++ Node pkgs that
    /// carry only `package.xml` + `CMakeLists.txt` (no `nros.toml`, no
    /// `Cargo.toml`) — closes Phase 219 workflow-review Gap 6.
    pub cmake_component_metadata: Vec<CmakeNodeSummary>,
}

/// Phase 212.M-F.17 — α-bridge between the in-tree
/// `[package.metadata.nros.component]` / `…components.<Name>` Cargo
/// metadata and the planner's source-metadata pipeline.
///
/// The planner's `find_source_metadata` walk currently keys off the
/// `(package, executable)` pair recorded in a `metadata/*.json` sidecar
/// file. The Phase 212 in-tree fixtures dropped those sidecars in favor
/// of `[package.metadata.nros.component]`, leaving `find_source_metadata`
/// blind. `CargoComponentSummary` carries just enough information to
/// synthesise a minimal `JsonArtifact` for the planner's `(package,
/// executable)` match — full entity / param / remap synthesis is
/// intentionally out of scope (runtime `Component::register(ctx)`
/// carries those in the redesign).
/// Phase 219.L — summary derived from a single `nano_ros_node_register(...)`
/// call statically parsed from a package's `CMakeLists.txt`. Carries the
/// minimum information needed for `nros metadata --build` and `nros plan`
/// to dedup + identify C/C++ Node pkgs that don't ship `nros.toml` or
/// `Cargo.toml` component metadata.
///
/// Mirrors [`CargoComponentSummary`] field-for-field where the semantics
/// match (`package` / `component` / `executable` / `class`), so downstream
/// consumers can treat both summary kinds uniformly when the cmake-first
/// path is sufficient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmakeNodeSummary {
    /// `package.xml` `<name>` — matches the planner's `(package, executable)`
    /// key shape.
    pub package: String,
    /// `nano_ros_node_register(NAME …)` value. Same as ROS 2 composable
    /// node's "instance name".
    pub component: String,
    /// Defaults to the value of `NAME`. Phase 212.L's `<pkg>_<NAME>_component`
    /// static lib target is what the linked Entry pkg references; the
    /// executable shape here keeps parity with [`CargoComponentSummary`].
    pub executable: String,
    /// `nano_ros_node_register(CLASS <pkg_sym>::<UserClass>)` value.
    pub class: Option<String>,
    /// `nano_ros_node_register(LANGUAGE C|CPP)` value, or a conservative
    /// inference from the class shape for pre-223 callers.
    pub language: ComponentLanguage,
    /// `nano_ros_node_register(DEPLOY <target>[ <target>...])` values.
    pub deploy_targets: Vec<String>,
    /// phase-308 W1 — `HEADER <hdr>` when the verb declares one. The metadata
    /// probe must `#include` the class's header to construct it; with no
    /// explicit value the convention `<pkg>/<Class>.hpp` applies (derived at
    /// the point of use, never guessed past an explicit declaration).
    pub header: Option<String>,
    /// GitHub #7189 -- the class is constructed through the factory its own
    /// translation unit defines (`RCLCPP_COMPONENTS_REGISTER_NODE`), not by
    /// including a header: what upstream's `rclcpp_components_register_node`
    /// states, and `nros_components_register_node(... FACTORY)`. Never set
    /// together with `header`.
    pub factory: bool,
    /// phase-308 W1 — `SHAPE rclcpp|configure`. Decides how the probe drives
    /// the declaration: call `configure(node)` directly, or go through the
    /// rclcpp-compat factory. Always stated: the call's own, else its verb's
    /// default ([`stated_shape`], issue 2339).
    pub shape: Option<String>,
    /// phase-308 W1 — the CMake library target the component's sources build
    /// into (`nros_components_register_node(<lib> …)`, or the node name for
    /// the `nano_ros_add_node` spelling).
    ///
    /// The metadata probe must LINK it, not merely `add_subdirectory` the
    /// package: linking is what carries the target's PUBLIC include dirs, so
    /// without it the probe cannot even `#include` the component's own header.
    pub library_target: Option<String>,
    /// Absolute path to the `CMakeLists.txt` the summary was derived from.
    pub manifest_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoComponentSummary {
    /// Cargo `[package].name` the component belongs to. Used by the
    /// planner's `find_source_metadata` package match.
    pub package: String,
    /// Cargo `[package].name` — the CRATE name, which routinely diverges from
    /// `package` (the `package.xml` `<name>`). phase-307 W1 needs the real
    /// crate name: the metadata harness declares the component as a cargo path
    /// dependency and must `use` it under its rustc-visible name.
    pub crate_name: String,
    /// Short component instance name. Derived per Phase 212.M-F.17:
    /// `metadata.name` when present, else the multi-shape table key,
    /// else the class basename (`talker_pkg::Talker` → `Talker`),
    /// else the package name.
    pub component: String,
    /// Executable name. Defaults to the package name; overridden when a
    /// `[[bin]] name = …` row matches the component name.
    pub executable: String,
    /// `metadata.class` when present (`<pkg-dir>::<UserClass>`). Threaded
    /// through to the synthetic JSON so downstream readers that care
    /// about the class can still find it.
    pub class: Option<String>,
    /// `metadata.default_namespace` when present.
    pub default_namespace: Option<String>,
    /// Absolute path to the `Cargo.toml` the summary was derived from.
    /// Recorded so synthetic JSON artifacts can name a real on-disk path
    /// for diagnostics (matches the file-artifact `path` field shape).
    pub manifest_path: PathBuf,
    /// phase-308 — the package is ALSO an entry (an image claims it — issue
    /// 1289, `leaf_system::claiming_image`), i.e. it is a self-contained
    /// standalone example (issue 0100) rather than the canonical
    /// platform-agnostic Node pkg.
    ///
    /// Such a package deps its board crate directly, so it cannot be compiled
    /// for the host and cannot be metadata-probed. Recorded here rather than
    /// discovered by the producer, so the producer can report the exclusion
    /// instead of failing the build on ARM inline asm.
    pub deploy_bound: bool,
    /// phase-267 W1c/C3 — topics the node declares it PUBLISHES, carried from
    /// `[package.metadata.nros.node].publishes` into the synthetic metadata so
    /// the planner resolves a `[[bridge]]`'s topic names to types pre-build.
    pub publishes: Vec<super::cargo_metadata_schema::TopicDecl>,
    /// phase-267 W1c/C3 — topics the node declares it SUBSCRIBES to.
    pub subscribes: Vec<super::cargo_metadata_schema::TopicDecl>,
}

impl Workspace {
    pub fn discover(root: &Path) -> Result<Self> {
        let mut packages = Vec::new();
        let root = root.to_path_buf();
        if root.join("package.xml").is_file() {
            packages.push(discover_package(&root)?);
            // Issue 1603 -- a single-package leaf whose node lives in a package
            // of its own, reached by a cargo PATH dependency (the Zephyr leaves:
            // the node host-builds, the leaf is the west image half). `nros
            // sync`'s scan already follows that edge for message generation
            // (`scan_one_pkg_dir`); discovery has to as well, or the node's
            // `[package.metadata.nros.node]` is a component nothing enumerates.
            for dep in root_path_dep_packages(&root) {
                let mut pkg = discover_package(&dep)?;
                // The node is declared where the LEAF declares everything: its
                // `system.toml`, as a `[[component]]` row naming this package
                // (RFC-0098 D3 -- a leaf's tree carries no manifest-table
                // spelling, `check-leaf-deployment-spelling`).
                if pkg.cargo_component_metadata.is_empty() {
                    pkg.cargo_component_metadata = declared_node_summaries(&root, &dep, &pkg.name)?;
                }
                packages.push(pkg);
            }
        }
        // The packages under each package root, at any depth: `src/` and
        // `package_paths` (issue 3121's one root set, never `src/` by hand).
        // source-root: resolver-home
        for src in crate::cmd::ws::package_root_dirs(&root, &[], &root.join("src"))? {
            for path in nros_pkg_index::package_dirs(&src).dirs {
                if !packages.iter().any(|p: &Package| p.root == path) {
                    packages.push(discover_package(&path)?);
                }
            }
        }
        packages.sort_by(|a, b| a.name.cmp(&b.name));
        bringup_declared_node_summaries(&mut packages)?;
        mark_claimed_packages_deploy_bound(&mut packages)?;
        Ok(Self { root, packages })
    }

    /// Phase 212.M-F.17 — synthesise `(manifest_path, json_value)` tuples
    /// from every package's `[package.metadata.nros.{component,components,
    /// node,nodes}]` table. The planner appends these to its `JsonArtifact`
    /// list AFTER the sidecar file artifacts so sidecars win the dedup pass
    /// in `schema_components` (back-compat: a package shipping both an
    /// authoritative metadata JSON and a stub component table keeps the
    /// file's richer data on the plan).
    ///
    /// The synthetic JSON carries the minimum keys the planner's
    /// `find_source_metadata` `(package, executable)` walk needs plus
    /// the downstream `schema_components` dedup id (`package` +
    /// `component` + `language`). `class` / `default_namespace` flow
    /// through when present.
    ///
    /// Each tuple's first element is the source `Cargo.toml`; downstream
    /// callers that mint a `JsonArtifact` use it as the artifact `path`
    /// so diagnostics name a real on-disk file.
    pub fn synthetic_metadata_artifacts(&self) -> Vec<(PathBuf, JsonValue)> {
        let mut out = Vec::new();
        for pkg in &self.packages {
            for summary in &pkg.cargo_component_metadata {
                out.push((
                    summary.manifest_path.clone(),
                    summary_to_synthetic_json(summary),
                ));
            }
            for summary in &pkg.cmake_component_metadata {
                out.push((
                    summary.manifest_path.clone(),
                    cmake_summary_to_synthetic_json(summary),
                ));
            }
        }
        out
    }

    pub fn source_metadata_files(&self) -> Vec<PathBuf> {
        unique_paths(
            self.packages
                .iter()
                .flat_map(|pkg| pkg.metadata_files.iter().cloned()),
        )
    }

    pub fn manifest_files(&self) -> Vec<PathBuf> {
        unique_paths(
            self.packages
                .iter()
                .flat_map(|pkg| pkg.manifest_files.iter().cloned()),
        )
    }

    /// Phase 254 — the package's `system.toml` path (the bringup pkg's typed
    /// capability/topology SSoT). `None` if the package has none.
    pub fn package_system_toml(&self, package: &str) -> Option<PathBuf> {
        self.packages
            .iter()
            .find(|pkg| pkg.name == package)
            .and_then(|pkg| pkg.system_toml.clone())
    }

    /// Iterate every component declaration in the workspace — folded
    /// `nros.toml` `[component]` tables (W.1) and legacy standalone
    /// `component_nros.toml` / `nros/components/*.toml` files — as
    /// `(package_root, manifest_path, parsed_config)` tuples, deduped by
    /// `(package, component)`. Used by the metadata command to detect packages
    /// that
    /// declared themselves nros components but lack the
    /// `nros::component!` export (their `[metadata].source_metadata`
    /// path doesn't exist on disk — see Phase 126.B.7 acceptance
    /// criterion).
    /// RFC-0117 D8: the CMake arguments the source probe is configured with,
    /// the workspace-wide `[image_defaults.build] cmake_args`, validated by the
    /// `--cmake-args=` allowlist. The probe is one project for the whole
    /// workspace, so per-image `cmake_args` never reach it. Two bringups that
    /// state different lists are refused, naming both, since one probe cannot
    /// take two.
    pub fn probe_cmake_args(&self) -> Result<Vec<String>> {
        use crate::orchestration::cargo_metadata_schema::SystemToml;
        let mut found: Option<(PathBuf, Vec<String>)> = None;
        for path in self.packages.iter().filter_map(|p| p.system_toml.as_ref()) {
            let Ok(raw) = nros_system_include::read_to_string(path) else {
                continue;
            };
            // A file that does not parse is reported where the build reads it,
            // as for the probe's RMW, unless it states `[image_defaults…]`:
            // skipping that one would run the probe without the arguments it
            // states, and the probe could find another copy of a package.
            let sys: SystemToml = match toml::from_str(&raw) {
                Ok(sys) => sys,
                Err(e) if raw.contains("image_defaults") => {
                    return Err(e).wrap_err_with(|| format!("parsing {}", path.display()));
                }
                Err(_) => continue,
            };
            let Some(defaults) = sys.image_defaults.as_ref() else {
                continue;
            };
            if defaults.build.cmake_args.is_empty() {
                continue;
            }
            let args = defaults.build.cmake_argv("<image_defaults>")?;
            match &found {
                Some((first, prev)) if *prev != args => eyre::bail!(
                    "{} and {} state different `[image_defaults.build] cmake_args`; the \
                     source probe runs once for the whole workspace, so it can take only one \
                     list. State it in one of them.",
                    first.display(),
                    path.display()
                ),
                Some(_) => {}
                None => found = Some((path.clone(), args)),
            }
        }
        Ok(found.map(|(_, a)| a).unwrap_or_default())
    }

    pub fn component_declarations(&self) -> Result<Vec<ComponentDeclaration>> {
        let mut out = Vec::new();
        for pkg in &self.packages {
            // Dedup by `(package, component)` within a package, first-wins. The
            // folded `nros.toml` sorts ahead of a legacy `component_nros.toml`,
            // so when both declare the same component the folded form wins and
            // the legacy file is ignored (it still warns once on read).
            // Phase 219.L appends cmake-derived declarations LAST in the same
            // dedup pass, so any `nano_ros_node_register(NAME …)` whose
            // `(package, NAME)` matches an explicit `[component]` table is
            // silently superseded — the explicit metadata wins.
            let mut seen = BTreeSet::new();
            for manifest_path in &pkg.component_config_files {
                // A package `nros.toml` is a candidate only if it actually
                // carries a `[component]` table (W.1 fold); skip it otherwise.
                let Some(config) = load_component_config(manifest_path)? else {
                    continue;
                };
                if !seen.insert((config.package.clone(), config.component.clone())) {
                    continue;
                }
                out.push(ComponentDeclaration {
                    package_root: pkg.root.clone(),
                    manifest_path: manifest_path.clone(),
                    // phase-330 / issue 0392 B — honour the manifest's `class`
                    // instead of always discarding it. This was `None`, which
                    // forced the harness to guess the type from the component
                    // id and made any legacy manifest with a bare instance name
                    // unsyncable.
                    class: config.class.clone(),
                    crate_name: Some(config.linkage.resolved_crate_name(&config.package)),
                    deploy_bound: false,
                    header: None,
                    factory: false,
                    shape: None,
                    library_target: None,
                    config,
                });
            }
            // Phase 219.L — synthesise declarations for `nano_ros_node_register`
            // calls statically parsed from `CMakeLists.txt` (pure-C/C++ Node
            // pkgs that ship no `nros.toml` / `Cargo.toml` component
            // metadata). Closes Phase 219 workflow-review Gap 6.
            for summary in &pkg.cmake_component_metadata {
                if !seen.insert((summary.package.clone(), summary.component.clone())) {
                    continue;
                }
                out.push(ComponentDeclaration {
                    package_root: pkg.root.clone(),
                    manifest_path: summary.manifest_path.clone(),
                    class: summary.class.clone(),
                    crate_name: None,
                    deploy_bound: false,
                    header: summary.header.clone(),
                    factory: summary.factory,
                    shape: summary.shape.clone(),
                    library_target: summary.library_target.clone(),
                    config: cmake_summary_to_component_config(summary),
                });
            }
            // phase-307 W1 — the canonical shipping Rust shape is a lib-only
            // Node pkg declaring `[package.metadata.nros.node]`, which
            // `discover_cargo_component_metadata` has always PARSED but which
            // never became a declaration. Without this loop `nros metadata
            // --build` has no candidates in any real workspace, which is why
            // no `source-metadata.json` exists anywhere in the tree outside the
            // hand-written test fixtures. Appended last in the same dedup pass
            // as the cmake loop: an explicit `[component]` table still wins.
            for summary in &pkg.cargo_component_metadata {
                if !seen.insert((summary.package.clone(), summary.component.clone())) {
                    continue;
                }
                out.push(ComponentDeclaration {
                    package_root: pkg.root.clone(),
                    manifest_path: summary.manifest_path.clone(),
                    class: summary.class.clone(),
                    crate_name: Some(summary.crate_name.clone()),
                    deploy_bound: summary.deploy_bound,
                    header: None,
                    factory: false,
                    shape: None,
                    library_target: None,
                    config: cargo_summary_to_component_config(summary),
                });
            }
        }
        Ok(out)
    }

    /// Issue 2425 — the class guard. Every bringup `[[component]] pkg = "<p>"`
    /// row naming a package OF THIS WORKSPACE must reach a component
    /// declaration, or the metadata probe has no candidate for it: no sidecar,
    /// no observed registration, and every in-place row priced as buffered —
    /// silently, since a refused row is a safe answer. Returned as
    /// `(bringup system.toml, pkg)` pairs; empty when every row is declared.
    /// A row naming a package outside the workspace (an installed one) is out
    /// of scope: discovery cannot see its sources either way.
    pub fn undeclared_component_rows(&self) -> Result<Vec<(PathBuf, String)>> {
        let declared: BTreeSet<String> = self
            .component_declarations()?
            .into_iter()
            .map(|d| d.config.package)
            .collect();
        let mut out = Vec::new();
        for bringup in self.packages.iter().filter(|p| p.system_toml.is_some()) {
            let Some(system) = declaring_system(&bringup.root)? else {
                continue;
            };
            for row in &system.components {
                let Some(pkg) = row.pkg.as_deref() else {
                    continue;
                };
                if pkg == bringup.name
                    || declared.contains(pkg)
                    || !self.packages.iter().any(|p| p.name == pkg)
                {
                    continue;
                }
                let entry = (bringup.root.join("system.toml"), pkg.to_string());
                if !out.contains(&entry) {
                    out.push(entry);
                }
            }
        }
        Ok(out)
    }
}

impl Workspace {
    /// The runtime service families a bringup's component packages COMPILE but
    /// the bringup does not declare: `(bringup system.toml, pkg, family)`.
    ///
    /// A node package that turns on `nros/param-services` (or
    /// `lifecycle-services`) puts those servers in every image that links it --
    /// cargo unifies the feature into the entry's build. The leaf road sizes
    /// them from the manifest (`leaf_entity_env::manifest_infra`); the
    /// workspace road reads the bringup's `[system] features` or typed block
    /// alone, so an undeclared family is compiled with no queryable or publisher
    /// slot for it, and the image fails `NodeRegister` at boot.
    pub fn undeclared_service_families(&self) -> Result<Vec<(PathBuf, String, &'static str)>> {
        let mut out = Vec::new();
        for bringup in self.packages.iter().filter(|p| p.system_toml.is_some()) {
            if nros_orchestration_ir::leaf_system::is_package_dir(&bringup.root) {
                continue;
            }
            let path = bringup.root.join("system.toml");
            let doc: toml::Table = nros_system_include::read_to_string(&path)
                .wrap_err_with(|| format!("failed to read {}", path.display()))?
                .parse()
                .wrap_err_with(|| format!("failed to parse {}", path.display()))?;
            // phase-556 W13 -- the declared list through the node-interface
            // switch: a family the switch adds is declared.
            let declared: Vec<&str> = doc
                .get("system")
                .and_then(|s| s.get("features"))
                .and_then(|f| f.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            let switch =
                nros_orchestration_ir::node_interfaces::from_table(doc.get("system"), "[system]")
                    .map_err(|e| eyre::eyre!("{}: {e}", path.display()))?;
            let effective =
                nros_orchestration_ir::node_interfaces::effective_features(&declared, switch);
            let listed =
                |name: &str| doc.get(name).is_some() || effective.iter().any(|f| f == name);
            let Some(system) = declaring_system(&bringup.root)? else {
                continue;
            };
            let mut seen = BTreeSet::new();
            for pkg in system.components.iter().filter_map(|c| c.pkg.as_deref()) {
                let Some(node) = self.packages.iter().find(|p| p.name == pkg) else {
                    continue;
                };
                if !seen.insert(pkg) {
                    continue;
                }
                let (param, lifecycle) = crate::leaf_entity_env::manifest_infra(&node.root);
                for (on, family) in [(param, "param_services"), (lifecycle, "lifecycle")] {
                    if on && !listed(family) {
                        out.push((path.clone(), pkg.to_string(), family));
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Phase 219.L — synthesise a [`ComponentConfig`] from a CMake-derived
/// [`CmakeNodeSummary`]. Mirrors the shape `discover_cargo_component_metadata`
/// produces for the Cargo path: minimum keys to identify the component
/// `(package, component, language)` plus an optional class threaded through
/// for downstream consumers.
fn cmake_summary_to_component_config(summary: &CmakeNodeSummary) -> ComponentConfig {
    ComponentConfig {
        version: 1,
        package: summary.package.clone(),
        component: summary.component.clone(),
        class: None,
        language: summary.language,
        linkage: ComponentLinkage::default(),
        metadata: ComponentMetadataConfig {
            source_metadata: format!("metadata/{}.json", summary.component),
            generated_by: Some("nano_ros_node_register".to_string()),
        },
        overrides: ComponentOverrides::default(),
    }
}

/// phase-307 W1 — synthesise a [`ComponentConfig`] from a Cargo-derived
/// [`CargoComponentSummary`], mirroring [`cmake_summary_to_component_config`].
///
/// The sidecar path deliberately matches the cmake lowering's
/// `metadata/<component>.json`: `Package::metadata_files` already collects
/// `metadata/*.json`, so a produced sidecar is discovered by
/// `source_metadata_files()` on the next run with no further wiring.
fn cargo_summary_to_component_config(summary: &CargoComponentSummary) -> ComponentConfig {
    ComponentConfig {
        version: 1,
        package: summary.package.clone(),
        component: summary.component.clone(),
        class: None,
        language: ComponentLanguage::Rust,
        linkage: ComponentLinkage {
            crate_name: Some(summary.crate_name.clone()),
            ..ComponentLinkage::default()
        },
        metadata: ComponentMetadataConfig {
            source_metadata: format!("metadata/{}.json", summary.component),
            generated_by: Some("package.metadata.nros.node".to_string()),
        },
        overrides: ComponentOverrides {
            default_namespace: summary.default_namespace.clone(),
            ..ComponentOverrides::default()
        },
    }
}

/// Phase 219.L / 223 — Best-effort language inference for CMake Node pkgs.
/// `LANGUAGE` is authoritative when present. Older CMakeLists omitted it, so
/// fall back to the historical class-shape heuristic.
///
/// # `rust` belongs here, and leaving it out was not free (issue 0641)
///
/// The doc line above says `LANGUAGE` is authoritative, and for `RUST` it was
/// not: the match knew `c`/`cpp`/`cxx`, so `LANGUAGE RUST` fell through to the
/// `_` arm, met a class containing `::`, and came back **Cpp**. A Rust node
/// package was then handed to the C/C++ metadata probe, which emits a C++ TU
/// that `#include`s a header the package does not have.
///
/// The cost was not a wrong answer but a repeated one. That probe configures
/// and builds a whole CMake project (Corrosion included), fails at
/// `fatal error: rust_heartbeat_pkg/Heartbeat.hpp: No such file`, and the
/// failure is not remembered for a non-`deploy_bound` component — so EVERY
/// `nros sync` of `examples/workspaces/mixed` re-ran it. Measured: 1.2 s warm
/// against ~0.25 s for its sibling workspaces, and 12.5 s whenever the probe
/// tree needed real work.
///
/// An unrecognised value now falls back LOUDLY rather than silently, because a
/// silent fallback is exactly what hid this: the declaration said one thing,
/// the inference did another, and nothing printed.
///
/// # What is inference and what is not (phase-469)
///
/// The TOKEN → language step is not inference at all — it is reading the
/// keyword `cmake/NanoRosNodeRegister.cmake` validates, so it belongs to the
/// one enumeration ([`nros_lang::Language::parse_cmake_keyword`]) rather than
/// to a match here. What stays is the POLICY: which fallback an absent or
/// unrecognised keyword earns, and how loudly. That is a statement about
/// CMakeLists written before the keyword existed, not about the language
/// table, so it is the half that is genuinely local.
fn infer_cmake_language(language: Option<&str>, class: Option<&str>) -> ComponentLanguage {
    match language {
        Some(lang) => match ComponentLanguage::parse_cmake_keyword(lang) {
            Some(known) => known,
            None => {
                eprintln!(
                    // issue 0641.
                    "nros: `LANGUAGE {lang}` is not one of c/cpp/cxx/rust/rs — guessing from \
                     the class shape instead. Fix the declaration; a wrong guess here routes \
                     the component to the wrong metadata probe."
                );
                infer_language_from_class(class).unwrap_or(ComponentLanguage::Cpp)
            }
        },
        None => infer_language_from_class(class).unwrap_or(ComponentLanguage::Cpp),
    }
}

fn infer_language_from_class(class: Option<&str>) -> Option<ComponentLanguage> {
    let class = class?;
    if class.contains("::") {
        Some(ComponentLanguage::Cpp)
    } else {
        Some(ComponentLanguage::C)
    }
}

/// Parsed component manifest paired with its on-disk location.
#[derive(Debug, Clone)]
pub struct ComponentDeclaration {
    /// Package root the manifest belongs to. `source_metadata` paths
    /// in the manifest resolve relative to this directory.
    pub package_root: PathBuf,
    /// Absolute path to the manifest the declaration came from — a package's
    /// folded `nros.toml` (W.1) or a legacy standalone `component_nros.toml` /
    /// `nros/components/*.toml`.
    pub manifest_path: PathBuf,
    pub config: ComponentConfig,
    /// phase-307 W1 — the registered type's FULLY QUALIFIED path
    /// (`talker_pkg::Talker`), verbatim from the declaring manifest's `class`.
    ///
    /// The metadata harness used to GUESS this as `<crate>::<module>::Component`
    /// from the component id, which the shipping `nros::node!(Class)` shape
    /// (`impl Component for Class`, no `Component` alias, no module segment) never
    /// matches. Carrying the declared class removes the guess. `None` for the
    /// legacy `crate::module` manifests, where the guess IS the convention.
    pub class: Option<String>,
    /// phase-307 W1 — rustc-visible crate name for the harness's path dep.
    /// `None` falls back to the component id's first `::` segment.
    pub crate_name: Option<String>,
    /// phase-308 — the declaring package is bound to a deploy target (it also
    /// declares an Entry, so it deps a board crate) and cannot be compiled for
    /// the host. The metadata producer reports these instead of probing them.
    pub deploy_bound: bool,
    /// phase-308 W1 — header the C/C++ probe must `#include` to construct the
    /// class. `None` for Rust declarations and for CMake ones that declare no
    /// explicit `HEADER`; the convention fallback is derived at the point of
    /// use ([`ComponentDeclaration::probe_header`]).
    pub header: Option<String>,
    /// GitHub #7189 -- construct the class through its own factory rather
    /// than a header ([`CmakeNodeSummary::factory`]). `false` for Rust.
    pub factory: bool,
    /// phase-308 W1 — `rclcpp` | `configure`: how the probe drives the
    /// declaration path. `None` for Rust.
    pub shape: Option<String>,
    /// phase-308 W1 — the CMake library target the probe links. `None` for Rust.
    pub library_target: Option<String>,
}

impl ComponentDeclaration {
    /// phase-308 W1 — the header the probe TU must `#include`.
    ///
    /// An explicit `HEADER <hdr>` on the cmake verb wins. With none, the header
    /// is derived from the declared class exactly as `nano_ros_node_register`
    /// derives the one the image's entry includes: every `::` becomes `/` and
    /// `.hpp` is appended (`talker_pkg::Talker` → `talker_pkg/Talker.hpp`,
    /// `autoware::foo::Bar` → `autoware/foo/Bar.hpp`). The probe must include
    /// what the entry includes, or a class the image builds fails only in the
    /// probe. `None` when the class is not namespace-qualified: there is
    /// nothing to derive from, and the caller says so rather than guess.
    pub fn probe_header(&self) -> Option<String> {
        if let Some(h) = self.header.as_deref().filter(|h| !h.is_empty()) {
            return Some(h.to_string());
        }
        let class = self.class.as_deref()?;
        class
            .contains("::")
            .then(|| format!("{}.hpp", class.replace("::", "/")))
    }

    /// phase-308 W1 — how the probe drives the declaration path.
    ///
    /// The cmake scanners always state it, with the VERB's own default when
    /// the call names none ([`stated_shape`]), because the two verbs disagree:
    /// a single fallback here was `rclcpp` for every verb and routed each
    /// `nano_ros_add_node` component — the shape `nros new` scaffolds — through
    /// the construct-with-handle arm its class does not have (issue 2339). The
    /// fallback below is reached only by a declaration no cmake verb produced.
    pub fn probe_shape(&self) -> &str {
        self.shape.as_deref().unwrap_or(NODE_REGISTER_DEFAULT_SHAPE)
    }

    /// Absolute path to the `[metadata].source_metadata` file the
    /// component is expected to emit. Relative paths resolve against
    /// `package_root`.
    pub fn source_metadata_path(&self) -> PathBuf {
        let raw = Path::new(&self.config.metadata.source_metadata);
        if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            self.package_root.join(raw)
        }
    }
}

/// Issue 1603 -- the ROS packages a single-package root reaches by a cargo
/// `path` dependency: a dependency directory INSIDE the root that carries its
/// own `package.xml`. Inside the root only, so a leaf's path deps into the
/// nano-ros checkout (`../../../packages/...`) are never mistaken for its own
/// packages; the root itself is excluded. Sorted, so discovery is stable.
pub(crate) fn root_path_dep_packages(root: &Path) -> Vec<PathBuf> {
    let Ok(body) = fs::read_to_string(root.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(manifest) = body.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Ok(canon_root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
        let Some(deps) = manifest.get(table).and_then(|t| t.as_table()) else {
            continue;
        };
        for spec in deps.values() {
            let Some(path) = spec.get("path").and_then(|p| p.as_str()) else {
                continue;
            };
            let Ok(dir) = fs::canonicalize(root.join(path)) else {
                continue;
            };
            if dir != canon_root
                && dir.starts_with(&canon_root)
                && dir.join("package.xml").is_file()
                && !out.contains(&dir)
            {
                out.push(dir);
            }
        }
    }
    out.sort();
    out
}

fn discover_package(root: &Path) -> Result<Package> {
    let package_xml = root.join("package.xml");
    let parsed = PackageXml::parse(&package_xml)
        .wrap_err_with(|| format!("failed to parse {}", package_xml.display()))?;
    // Phase 212.M-F.17 fix: the synth artifact's `package` field must match
    // what `<node pkg="…"/>` in the launch XML references. ROS convention
    // makes `package.xml` `<name>` the canonical pkg key; Cargo.toml
    // `[package].name` is often a *crate* name that diverges (e.g.
    // `talker_pkg` vs talker_pkg_component). Drive synthesis from the
    // package.xml name so `find_source_metadata` matches.
    let cargo_component_metadata = discover_cargo_component_metadata(root, &parsed.name)?;
    let cmake_component_metadata = discover_cmake_node_metadata(root, &parsed.name)?;
    Ok(Package {
        name: parsed.name,
        root: root.to_path_buf(),
        package_xml,
        // Phase 254 — the bringup package's `system.toml` (the capability/topology
        // SSoT both codegen paths read).
        system_toml: root
            .join("system.toml")
            .is_file()
            .then(|| root.join("system.toml")),
        launch_files: collect_files(
            root,
            &["launch"],
            &["launch.py", "launch.xml", "launch.yaml", "launch.yml"],
        )?,
        manifest_files: collect_files(
            root,
            &["manifest", "manifests"],
            &["launch.yaml", "launch.yml"],
        )?,
        metadata_files: collect_files(root, &["metadata", "nros", "target/nros"], &["json"])?,
        component_config_files: discover_component_configs(root)?,
        cargo_component_metadata,
        cmake_component_metadata,
    })
}

/// Phase 219.L — statically parse the package's `CMakeLists.txt` for
/// `nano_ros_node_register(NAME … CLASS … SOURCES … DEPLOY …)` calls and
/// synthesise one [`CmakeNodeSummary`] per call. Returns an empty vec
/// when the package has no `CMakeLists.txt` or no
/// `nano_ros_node_register` calls (e.g. an Entry pkg using
/// `nano_ros_entry(...)`, an interface-only pkg, a Bringup pkg, …).
///
/// **Why static parse, not cmake-configure-first.** Phase 219 review
/// Gap 6 noted two options: (a) extend the walker, (b) require a prior
/// `cmake configure` whose `${CMAKE_BINARY_DIR}/nros-metadata.json` the
/// CLI then reads. (a) wins because:
/// - the user's first `nros metadata` / `nros plan` call needs to work
///   without an explicit configure step ("solo planner mode");
/// - the cmake fn args are single-line + keyword form, so the regex
///   walker is small + bounded.
///
/// Parse policy is conservative: parser failures (malformed argument
/// list, missing required keyword) skip the offending call rather than
/// failing the whole discovery — partial information beats none for
/// `nros metadata --build`. A future hardening pass can promote
/// skipped-call diagnostics to warnings.
/// The SHAPE `nano_ros_node_register` gives a call that names none, and so
/// `nano_ros_add_node`, which forwards SHAPE only when given
/// (`cmake/NanoRosNodeRegister.cmake`: `set(_nrc_shape "configure")`).
pub(crate) const NODE_REGISTER_DEFAULT_SHAPE: &str = "configure";

/// The SHAPE `nros_components_register_node` gives a call that names none
/// (`cmake/NanoRosVerbs.cmake`: `set(_NCR_SHAPE rclcpp)`) — the IS-A-node shape
/// upstream rclcpp components have.
pub(crate) const REGISTER_NODE_DEFAULT_SHAPE: &str = "rclcpp";

/// A scanned call's shape: the call's own value, lowercased as cmake lowercases
/// it (`string(TOLOWER)`), else the verb's default. Issue 2339 — the probe must
/// take the arm the image's entry takes, and the entry takes cmake's.
fn stated_shape(explicit: Option<String>, verb_default: &str) -> Option<String> {
    Some(explicit.map_or_else(|| verb_default.to_string(), |s| s.to_ascii_lowercase()))
}

/// `nano_ros_node_register(NAME … CLASS …)`: the all-keyword registration.
const VERB_NODE_REGISTER: &str = "nano_ros_node_register";
/// `nano_ros_add_node(<name> CLASS … <sources…>)`: the ament-shape spelling.
const VERB_ADD_NODE: &str = "nano_ros_add_node";
/// `nros_components_register_node(<lib> PLUGIN … EXECUTABLE …)`: the split
/// spelling, beside a `nano_ros_auto_add_library(<lib> …)` that builds `<lib>`.
const VERB_REGISTER_NODE: &str = "nros_components_register_node";
/// `rclcpp_components_register_node(<lib> PLUGIN … EXECUTABLE …)`: upstream's
/// spelling, which nano-ros's ament surface defines
/// (`cmake/NanoRosAmentSurface.cmake`) and records as a FACTORY component.
const VERB_RCLCPP_REGISTER_NODE: &str = "rclcpp_components_register_node";
/// `autoware_agnocast_wrapper_register_node(<lib> PLUGIN … EXECUTABLE …)`:
/// Autoware's wrapper, whose nano-ros shim
/// (`cmake/find/Findautoware_agnocast_wrapper.cmake`) forwards to
/// [`VERB_RCLCPP_REGISTER_NODE`].
const VERB_AGNOCAST_REGISTER_NODE: &str = "autoware_agnocast_wrapper_register_node";

/// Every CMake call [`discover_cmake_node_metadata`] reads as declaring a node,
/// and so the one list a reader that asks "does this CMakeLists declare a
/// node?" uses. The discovery below reads exactly these verbs, so the two
/// cannot disagree on which spellings count.
// Issue 2552 -- a second, hand-kept list missed the split spelling in 83
// example packages.
// GitHub #7189 -- and a third time: upstream's `rclcpp_components_register_node`
// (and Autoware's wrapper over it) built and registered the node, but the
// scanner knew only the nano-ros spellings, so `nros sync` reported "no
// producer" and every image whose configure seeds from the scan refused with
// "entity inventory differs".
pub const CMAKE_NODE_VERBS: [&str; 5] = [
    VERB_NODE_REGISTER,
    VERB_ADD_NODE,
    VERB_REGISTER_NODE,
    VERB_RCLCPP_REGISTER_NODE,
    VERB_AGNOCAST_REGISTER_NODE,
];

fn discover_cmake_node_metadata(root: &Path, package_name: &str) -> Result<Vec<CmakeNodeSummary>> {
    let cmakelists = root.join("CMakeLists.txt");
    if !cmakelists.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&cmakelists)
        .wrap_err_with(|| format!("read {}", cmakelists.display()))?;
    let stripped = strip_cmake_comments(&text);
    // A target the package names as `${PROJECT_NAME}` (the ament idiom) is that
    // name only inside the package's own project. Copied verbatim into the probe,
    // it named the PROBE's project instead (#5498).
    let project = cmake_project_name(&stripped).unwrap_or_else(|| package_name.to_string());
    let mut out = Vec::new();
    for call in extract_cmake_calls(&stripped, VERB_NODE_REGISTER) {
        let Some(args) = parse_cmake_kwargs(&call) else {
            continue;
        };
        let Some(name) = args.single("NAME") else {
            continue;
        };
        let class = args.single("CLASS");
        let language_kw = args.single("LANGUAGE").or_else(|| args.single("LANG"));
        let language = infer_cmake_language(language_kw.as_deref(), class.as_deref());
        out.push(CmakeNodeSummary {
            package: package_name.to_string(),
            component: name.clone(),
            class,
            language,
            deploy_targets: args.multi("DEPLOY"),
            header: args.single("HEADER"),
            factory: args.has("FACTORY"),
            shape: stated_shape(args.single("SHAPE"), NODE_REGISTER_DEFAULT_SHAPE),
            // The library `nano_ros_node_register` builds is
            // `<PROJECT_NAME>_<NAME>_component` (NanoRosNodeRegister.cmake), NOT the
            // bare node name — and it exists under that name even in EXISTING_TARGET
            // mode, where the verb adds an INTERFACE library aliasing the caller's
            // target. So it is the one spelling that is always linkable. Issue 0939.
            library_target: args
                .single("TARGET")
                .map(|t| expand_project_name(&t, &project))
                .or_else(|| Some(component_library_target(package_name, &name))),
            executable: name,
            manifest_path: cmakelists.clone(),
        });
    }
    // RFC-0048 (phase-287 W6) — the ament-shape spelling of a workspace component:
    // `nano_ros_add_node(<name> CLASS <ns::Class> [TYPED] <sources…> [DEPLOY <t>…])`.
    // Positional name + sources (unlike node_register's all-keyword form), so it needs
    // a dedicated parse. Language is inferred from the source extensions.
    for call in extract_cmake_calls(&stripped, VERB_ADD_NODE) {
        let Some(summary) = parse_add_node_call(&call, package_name, &cmakelists) else {
            continue;
        };
        out.push(summary);
    }
    // RFC-0057 (phase-305) — the split spelling:
    //   nano_ros_auto_add_library(<lib> [STATIC] <sources…>)
    //   nros_components_register_node(<lib> PLUGIN <ns::Class> EXECUTABLE <name> …)
    // The register call carries no sources; recover them from the matching
    // auto_add_library call in the same file for language inference.
    let mut lib_sources: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    // GitHub #7189 -- an upstream package builds its component library with
    // `ament_auto_add_library` (or a plain `add_library`), not the nano-ros
    // verb, and its sources decide the language just the same.
    for verb in [
        "nano_ros_auto_add_library",
        "ament_auto_add_library",
        "add_library",
    ] {
        for (at, call) in extract_cmake_calls_at(&stripped, verb) {
            let vars = cmake_variables(&stripped, &project, at);
            let toks = tokenize_cmake_body(&call);
            let mut it = toks.into_iter().filter(|t| {
                !matches!(
                    t.as_str(),
                    "STATIC"
                        | "SHARED"
                        | "MODULE"
                        | "OBJECT"
                        | "INTERFACE"
                        | "IMPORTED"
                        | "ALIAS"
                        | "GLOBAL"
                        | "EXCLUDE_FROM_ALL"
                        | "NO_TARGET_LINK_LIBRARIES"
                )
            });
            if let Some(lib) = it.next() {
                let mut sources = Vec::new();
                while let Some(tok) = it.next() {
                    // GitHub #7084 -- `DIRECTORY <dir>`: every C and C++ source
                    // under it, as `ament_auto_add_library` globs them.
                    if tok == "DIRECTORY" && verb == "ament_auto_add_library" {
                        let Some(dir) = it.next() else { break };
                        let dir = root.join(expand_cmake_vars(&dir, &vars).unwrap_or(dir));
                        if dir.is_dir() {
                            let mut found = Vec::new();
                            collect_matching(&dir, &[".c", ".cc", ".cpp", ".cxx"], &mut found)?;
                            sources.extend(found.iter().map(|f| f.display().to_string()));
                        }
                    } else {
                        sources.push(tok);
                    }
                }
                lib_sources
                    .entry(expand_cmake_vars(&lib, &vars).unwrap_or(lib))
                    .or_insert(sources);
            }
        }
    }
    for verb in [
        VERB_REGISTER_NODE,
        VERB_RCLCPP_REGISTER_NODE,
        VERB_AGNOCAST_REGISTER_NODE,
    ] {
        for (at, call) in extract_cmake_calls_at(&stripped, verb) {
            let Some(summary) = parse_register_node_call(
                &call,
                verb,
                package_name,
                &cmake_variables(&stripped, &project, at),
                &cmakelists,
                &lib_sources,
            ) else {
                continue;
            };
            out.push(summary);
        }
    }
    Ok(out)
}

/// Parse a `nros_components_register_node(<lib> PLUGIN <ns::Class>
/// EXECUTABLE <name> [HEADER <h>] [SHAPE <s>] [TYPED] [DEPLOY <t>…]
/// [CALLBACK_GROUPS <g>…])` call body (RFC-0057). Sources come from the
/// sibling `nano_ros_auto_add_library` call via `lib_sources`.
fn parse_register_node_call(
    body: &str,
    verb: &str,
    package_name: &str,
    vars: &std::collections::HashMap<String, Option<String>>,
    cmakelists: &Path,
    lib_sources: &std::collections::HashMap<String, Vec<String>>,
) -> Option<CmakeNodeSummary> {
    const KEYWORDS: &[&str] = &[
        "PLUGIN",
        "EXECUTABLE",
        "TYPED",
        "FACTORY",
        "DEPLOY",
        "HEADER",
        "SHAPE",
        "CALLBACK_GROUPS",
        // GitHub #7189 -- the one-value keywords of upstream's
        // `rclcpp_components_register_node` and Autoware's wrapper. Read and
        // dropped: none changes what is built or how it is constructed.
        "RESOURCE_INDEX",
        "ROS2_EXECUTOR",
        "AGNOCAST_EXECUTOR",
    ];
    // The stock verbs name the class and nothing else, so nano-ros's ament
    // surface constructs it through the factory its translation unit defines.
    let stock = verb != VERB_REGISTER_NODE;
    let mut factory = stock;
    let tokens = tokenize_cmake_body(body);
    let mut target: Option<String> = None;
    let mut plugin: Option<String> = None;
    let mut executable: Option<String> = None;
    let mut deploy: Vec<String> = Vec::new();
    // phase-308 W1 — captured, not skipped: the probe needs the header to
    // `#include` and the shape to know how to drive the declaration.
    let mut header: Option<String> = None;
    let mut shape: Option<String> = None;
    let mut current: Option<&str> = None;
    for tok in tokens {
        if KEYWORDS.contains(&tok.as_str()) {
            current = match tok.as_str() {
                "PLUGIN" => Some("PLUGIN"),
                "EXECUTABLE" => Some("EXECUTABLE"),
                "DEPLOY" => Some("DEPLOY"),
                "HEADER" => Some("HEADER"),
                "SHAPE" => Some("SHAPE"),
                "CALLBACK_GROUPS" => Some("SKIPN"),
                "RESOURCE_INDEX" | "ROS2_EXECUTOR" | "AGNOCAST_EXECUTOR" => Some("SKIP1"),
                "FACTORY" => {
                    factory = true;
                    None
                }
                _ => None, // TYPED — bare flag
            };
            continue;
        }
        match current {
            Some("PLUGIN") => {
                plugin = Some(tok);
                current = None;
            }
            Some("EXECUTABLE") => {
                executable = Some(tok);
                current = None;
            }
            Some("HEADER") => {
                header = Some(tok);
                current = None;
            }
            Some("SHAPE") => {
                shape = Some(tok);
                current = None;
            }
            Some("SKIPN") => {}
            Some("SKIP1") => current = None,
            Some("DEPLOY") => deploy.push(tok),
            _ => {
                if target.is_none() {
                    target = Some(tok);
                }
            }
        }
    }
    // GitHub #7084 -- a name written with a variable (`${PROJECT_NAME}_node`,
    // the Autoware idiom) is the name CMake sees, not the text. One the
    // scanner cannot read names no component, so say which call it was.
    let expand = |what: &str, value: Option<String>| match value {
        None => Ok(None),
        Some(v) => expand_cmake_vars(&v, vars).map(Some).map_err(|unread| {
            eprintln!(
                "nros: {}: {verb}({what} {v}): cannot read `{unread}` without running CMake, so \
                 this node is not found. Write the name out, or `set()` the variable once, to \
                 one value, above the call.",
                cmakelists.display()
            );
        }),
    };
    let target = expand("<target>", target).ok()?;
    let plugin = expand("PLUGIN", plugin).ok()?;
    let executable = expand("EXECUTABLE", executable).ok()??;
    let empty: Vec<String> = Vec::new();
    let sources = target
        .as_ref()
        .and_then(|t| lib_sources.get(t))
        .unwrap_or(&empty);
    let language = language_from_sources_or_class(
        sources,
        plugin.as_deref(),
        &format!("{package_name}: {verb}(EXECUTABLE {executable})"),
    );
    // A stock verb's HEADER or SHAPE is not upstream's keyword, and the ament
    // surface ignores both, so the scanner must too.
    if stock {
        header = None;
        shape = None;
    }
    Some(CmakeNodeSummary {
        package: package_name.to_string(),
        component: executable.clone(),
        executable,
        class: plugin,
        language,
        deploy_targets: deploy,
        // A FACTORY registration includes no header, however one was spelled.
        header: if factory { None } else { header },
        factory,
        shape: stated_shape(shape, REGISTER_NODE_DEFAULT_SHAPE),
        library_target: target,
        manifest_path: cmakelists.to_path_buf(),
    })
}

/// Parse a `nano_ros_add_node(<name> CLASS <ns::Class> [TYPED] <src…> [DEPLOY <t>…])`
/// call body. The first non-keyword token is the node name; `CLASS` takes one
/// value; `TYPED` is a bare flag; `DEPLOY` takes values; every other bare token is
/// a source. Language is inferred from source extensions, else the CLASS.
/// The name in a CMakeLists' first `project(<name> …)` call.
fn cmake_project_name(stripped: &str) -> Option<String> {
    let call = extract_cmake_calls(stripped, "project")
        .into_iter()
        .next()?;
    tokenize_cmake_body(&call).into_iter().next()
}

/// `${PROJECT_NAME}` in a token, replaced by the package's project name. The
/// metadata probe is a CMake project of its own, so a target written with the
/// variable must be resolved before it is copied there.
fn expand_project_name(token: &str, project: &str) -> String {
    token.replace("${PROJECT_NAME}", project)
}

/// The variables a CMakeLists `set()`s before byte `end`, each with the one
/// value this scanner can read, or `None` when it cannot: a list, or a second
/// `set` to something else (which is usually the other arm of an `if`, and the
/// scanner evaluates no condition).
fn cmake_variables(
    stripped: &str,
    project: &str,
    end: usize,
) -> std::collections::HashMap<String, Option<String>> {
    let mut vars = std::collections::HashMap::new();
    vars.insert("PROJECT_NAME".to_string(), Some(project.to_string()));
    for (_, body) in extract_cmake_calls_at(stripped, "set")
        .into_iter()
        .take_while(|(at, _)| *at < end)
    {
        let mut toks = tokenize_cmake_body(&body).into_iter();
        let Some(name) = toks.next() else { continue };
        let value = match (toks.next(), toks.next().as_deref()) {
            (Some(v), None | Some("CACHE" | "PARENT_SCOPE")) => expand_cmake_vars(&v, &vars).ok(),
            _ => None,
        };
        let known = match vars.get(&name) {
            Some(prev) if *prev != value => None,
            _ => value,
        };
        vars.insert(name, known);
    }
    vars
}

/// `token` with every `${VAR}` replaced, or the first reference `vars` cannot
/// answer.
fn expand_cmake_vars(
    token: &str,
    vars: &std::collections::HashMap<String, Option<String>>,
) -> std::result::Result<String, String> {
    let mut out = String::new();
    let mut rest = token;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let Some(len) = rest[at..].find('}') else {
            return Err(rest[at..].to_string());
        };
        let reference = &rest[at..at + len + 1];
        match vars.get(&reference[2..reference.len() - 1]) {
            Some(Some(value)) => out.push_str(value),
            _ => return Err(reference.to_string()),
        }
        rest = &rest[at + len + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The CMake library a registered component builds into.
///
/// `NanoRosNodeRegister.cmake` names it `${PROJECT_NAME}_${NAME}_component`, and
/// guarantees a target by that name in both modes: it either builds the library
/// itself, or — under `EXISTING_TARGET` — adds an INTERFACE library of that name
/// linking the caller's target. The bare node name is NOT a target, so a probe
/// that links it fails at `-l<name>`.
///
/// Issue 0939: the probe did link the bare name, so `nros sync` reported "no
/// producer for <pkg>::<node>" for every C/C++ component and then cached that as
/// "probe failed at this source last sync; unchanged" — which is why the
/// underlying linker error stayed invisible across runs.
fn component_library_target(package: &str, name: &str) -> String {
    format!("{package}_{name}_component")
}

fn parse_add_node_call(
    body: &str,
    package_name: &str,
    cmakelists: &Path,
) -> Option<CmakeNodeSummary> {
    // HEADER / SHAPE (one value) + CALLBACK_GROUPS (multi) ride through the
    // verb to `nano_ros_node_register` (287-W6 workspace slice 2) — the parser
    // must consume their VALUES so they are not misread as positional sources.
    const KEYWORDS: &[&str] = &[
        "CLASS",
        "TYPED",
        "DEPLOY",
        "HEADER",
        "SHAPE",
        "CALLBACK_GROUPS",
        "SOURCES",
        "LANGUAGE",
    ];
    let tokens = tokenize_cmake_body(body);
    let mut name: Option<String> = None;
    let mut class: Option<String> = None;
    let mut deploy: Vec<String> = Vec::new();
    let mut sources: Vec<String> = Vec::new();
    let mut header: Option<String> = None;
    let mut shape: Option<String> = None;
    let mut language_kw: Option<String> = None;
    let mut current: Option<&str> = None;
    for tok in tokens {
        if KEYWORDS.contains(&tok.as_str()) {
            current = match tok.as_str() {
                "CLASS" => Some("CLASS"),
                "DEPLOY" => Some("DEPLOY"),
                "HEADER" => Some("HEADER"),
                "SHAPE" => Some("SHAPE"),
                "CALLBACK_GROUPS" => Some("CALLBACK_GROUPS"),
                "SOURCES" => Some("SOURCES"),
                "LANGUAGE" => Some("LANGUAGE"),
                _ => None, // TYPED — bare flag, no value
            };
            continue;
        }
        match current {
            Some("CLASS") => {
                class = Some(tok);
                current = None;
            }
            Some("LANGUAGE") => {
                language_kw = Some(tok);
                current = None;
            }
            Some("HEADER") => {
                header = Some(tok);
                current = None;
            }
            Some("SHAPE") => {
                shape = Some(tok);
                current = None;
            }
            Some("CALLBACK_GROUPS") => {
                // multi-value; swallow until the next keyword
            }
            Some("DEPLOY") => deploy.push(tok),
            Some("SOURCES") => sources.push(tok),
            _ => {
                // A bare token: the first is the node name, the rest are sources.
                if name.is_none() {
                    name = Some(tok);
                } else {
                    sources.push(tok);
                }
            }
        }
    }
    let name = name?;
    // An explicit LANGUAGE is the whole point of the keyword — it is the only
    // thing this scanner and cmake are guaranteed to read the same way.
    //
    // Without one, infer from the source extension and NOT the class: a C node's
    // class still uses `::` (e.g. `c_talker_pkg::Talker`), so class-shape
    // inference mislabels it Cpp. The class is the LAST resort, taken out loud,
    // for sources this scanner cannot read at all (issue 1062).
    let language = match language_kw.as_deref() {
        Some(kw) => infer_cmake_language(Some(kw), class.as_deref()),
        None => language_from_sources_or_class(
            &sources,
            class.as_deref(),
            &format!("{package_name}: nano_ros_add_node({name})"),
        ),
    };
    Some(CmakeNodeSummary {
        package: package_name.to_string(),
        component: name.clone(),
        class,
        language,
        deploy_targets: deploy,
        header,
        factory: false,
        shape: stated_shape(shape, NODE_REGISTER_DEFAULT_SHAPE),
        // `nano_ros_add_node(<name> …)` builds a target of that name.
        // Same naming as node_register: this verb forwards to it. Issue 0939.
        library_target: Some(component_library_target(package_name, &name)),
        executable: name,
        manifest_path: cmakelists.to_path_buf(),
    })
}

/// C++ if any source carries a C++ extension, C if any carries `.c` — and
/// `None` when the list settles nothing.
///
/// # Why `None` exists (issue 1062)
///
/// This used to end in a bare `else C`, which made one answer serve two
/// unrelated questions: "every source is a C file" and "this list told me
/// nothing". The second is common, because the scanner reads `CMakeLists.txt`
/// as TEXT — `SOURCES ${_controller_sources}` is one token that expands to
/// nothing here, though cmake expands it fine at configure time. A C++
/// component then read as C, was probed against the C ABI seam, and the probe
/// failed to link against symbols `RCLC_C_COMPONENT` never emitted.
///
/// Returning `None` hands the decision back to the caller, which has the class
/// shape to fall back on and can say out loud that it is guessing.
///
/// # One extension table, not a second one (phase-469)
///
/// This carried its own `ends_with(".cpp") || …` table — the fourth and last
/// copy of extension→language after S3 collapsed the three cmake ones into
/// [`nros_lang::Language::of_sources`]. S3 measured those copies DISAGREEING,
/// and this one disagreed too: it ignored `.c++` (a C++ TU to the table cmake
/// asks) and `.rs`, so a scanner and the configure that follows it could name
/// one source list two languages — issue 1062's shape. It now asks the same
/// producer cmake asks.
///
/// What stays local is one filter: a token the table cannot READ is dropped
/// rather than refused, because this scanner reads `CMakeLists.txt` as TEXT and
/// `${_controller_sources}` is a legitimate token cmake expands at configure
/// time. The authoritative refusal of a real unknown spelling is cmake's own
/// `nros codegen source-language` call, at configure, over EXPANDED paths.
fn language_from_sources(
    sources: &[String],
) -> Result<Option<ComponentLanguage>, nros_lang::SourceLanguageError> {
    let readable = sources
        .iter()
        .map(String::as_str)
        .filter(|s| ComponentLanguage::of_source(s).is_ok());
    ComponentLanguage::of_sources(readable)
}

/// Source extensions decide; when they cannot, the class shape decides and says
/// so. `decl` names the declaration in the warning so the message points at the
/// line to edit.
///
/// The class fallback is a guess and stays one — a C component whose class
/// carries `::` (`c_talker_pkg::Talker`) guesses Cpp. That is why it prints:
/// the remedy, `LANGUAGE`, travels with the guess. Silence is what let the
/// wrong answer through before (issues 1062, 0641).
fn language_from_sources_or_class(
    sources: &[String],
    class: Option<&str>,
    decl: &str,
) -> ComponentLanguage {
    let unreadable = match language_from_sources(sources) {
        Ok(Some(lang)) => return lang,
        Ok(None) => None,
        // Rust beside C-family sources: cmake refuses the list at configure,
        // so the scanner guesses as it would for an unreadable one — and says
        // the real reason rather than "no C/C++ extension".
        Err(e) => Some(e),
    };
    // ONE derivation of the guess, named once and both RETURNED and REPORTED.
    // The message used to re-derive it through a match ending `_ => "cpp"`,
    // which the 2026-09-27 codegen audit measured as a fail-open (its S2 item):
    // a fourth language would have been ANNOUNCED as C++ while the return value
    // said otherwise, and no compiler could see the disagreement. There is no
    // per-variant decision left to make here — the language's own canonical
    // spelling is what the message wants, so `as_str()` is the whole answer.
    let guess = infer_language_from_class(class).unwrap_or(ComponentLanguage::Cpp);
    // No sources at all is not a mystery to report — there is nothing the
    // author could have written differently. An unreadable list is.
    if let Some(why) = unreadable {
        eprintln!(
            // issue 1062.
            "nros: {decl}: {why}. Guessing `{}` from the class shape; pass \
             `LANGUAGE C` or `LANGUAGE CPP` to state it.",
            guess.as_str(),
        );
    } else if !sources.is_empty() {
        eprintln!(
            // issue 1062.
            "nros: {decl}: no source in `{}` carries a C/C++ extension — a cmake \
             variable or generator expression expands at configure time but not \
             for this scanner. Guessing `{}` from the class shape; pass \
             `LANGUAGE C` or `LANGUAGE CPP` to state it.",
            sources.join(" "),
            guess.as_str(),
        );
    }
    guess
}

/// Strip `#` line comments from a CMake source while preserving line
/// offsets (each comment span replaced by spaces) — keeps any byte-offset
/// based downstream parser stable.
fn strip_cmake_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut in_comment = false;
    for ch in src.chars() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
                out.push(ch);
            } else {
                out.push(' ');
            }
        } else if ch == '#' {
            in_comment = true;
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Return every `<fn_name>(...)` call body found in `src`. Handles
/// balanced parentheses inside the body (none of the cmake fns 219.L
/// cares about use nested parens, but the walker stays generic).
fn extract_cmake_calls(src: &str, fn_name: &str) -> Vec<String> {
    extract_cmake_calls_at(src, fn_name)
        .into_iter()
        .map(|(_, body)| body)
        .collect()
}

/// [`extract_cmake_calls`], each with the byte offset its call starts at.
fn extract_cmake_calls_at(src: &str, fn_name: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let needle = format!("{fn_name}(");
    let bytes = src.as_bytes();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if !src.is_char_boundary(i) || !src[i..].starts_with(&needle) {
            i += 1;
            continue;
        }
        // Confirm boundary before the call (start of file OR non-identifier).
        // CMake identifiers include `_`, so `my_nano_ros_node_register(`
        // must NOT match the `nano_ros_node_register` needle.
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if prev_is_ident {
            i += 1;
            continue;
        }
        let body_start = i + needle.len();
        let mut depth = 1usize;
        let mut j = body_start;
        while j < bytes.len() && depth > 0 {
            match bytes[j] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            j += 1;
        }
        if depth == 0 {
            out.push((i, src[body_start..j].to_string()));
            i = j + 1;
        } else {
            // Unterminated call — give up on this match.
            break;
        }
    }
    out
}

/// Minimal CMake keyword-argument parser. Tokenises on whitespace,
/// strips `"`-delimited strings, then collects each known keyword's
/// values until the next keyword. Returns `None` only when the input
/// is empty.
fn parse_cmake_kwargs(body: &str) -> Option<CmakeKwargs> {
    // The valid keyword set for the cmake fns 219.L parses. Conservatively
    // wide to avoid eating later keywords as values.
    const KEYWORDS: &[&str] = &[
        "NAME",
        "CLASS",
        "LANGUAGE",
        "SOURCES",
        "DEPLOY",
        "BOARD",
        "LAUNCH",
        "ARGS",
        "LANG",
        "RMW",
        "DOMAIN_ID",
        "LOCATOR",
        "TARGET",
        "FACTORY",
    ];
    let tokens = tokenize_cmake_body(body);
    if tokens.is_empty() {
        return None;
    }
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for tok in tokens {
        if KEYWORDS.contains(&tok.as_str()) {
            current = Some(tok.clone());
            map.entry(tok).or_default();
        } else if let Some(key) = current.as_ref() {
            map.entry(key.clone()).or_default().push(tok);
        }
        // Tokens before the first keyword are dropped (CMake fns 219.L
        // cares about don't use positional args).
    }
    Some(CmakeKwargs { map })
}

fn tokenize_cmake_body(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = body.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut buf = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(esc) = chars.next() {
                        buf.push(esc);
                    }
                } else if c == '"' {
                    break;
                } else {
                    buf.push(c);
                }
            }
            out.push(buf);
            continue;
        }
        let mut buf = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                break;
            }
            buf.push(c);
            chars.next();
        }
        if !buf.is_empty() {
            out.push(buf);
        }
    }
    out
}

#[derive(Debug, Default)]
struct CmakeKwargs {
    map: BTreeMap<String, Vec<String>>,
}

impl CmakeKwargs {
    fn single(&self, key: &str) -> Option<String> {
        self.map.get(key).and_then(|v| v.first().cloned())
    }
    fn multi(&self, key: &str) -> Vec<String> {
        self.map.get(key).cloned().unwrap_or_default()
    }
    /// A bare flag (`FACTORY`): present or not.
    fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }
}

/// Phase 212.M-F.17 — read `<root>/Cargo.toml` and synthesise one
/// [`CargoComponentSummary`] per `[package.metadata.nros.{component,
/// components.<Name>}]` (and the post-N.12 `node` / `nodes` aliases)
/// entry. Returns an empty vec when:
///
/// * the package has no `Cargo.toml` (every embedded / CMake-only
///   package in the in-tree examples / fixtures), OR
/// * the `Cargo.toml` has no `[package.metadata.nros]` table, OR
/// * the table is present but declares only `application` / `entry` /
///   `deploy` (not a component package).
///
/// Parse errors are propagated so a malformed `Cargo.toml` surfaces at
/// discovery time rather than silently dropping the package.
fn discover_cargo_component_metadata(
    root: &Path,
    pkg_xml_name: &str,
) -> Result<Vec<CargoComponentSummary>> {
    let cargo_toml = root.join("Cargo.toml");
    if !cargo_toml.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&cargo_toml)
        .wrap_err_with(|| format!("failed to read {}", cargo_toml.display()))?;
    let envelope: CargoManifestEnvelope = toml::from_str(&raw).wrap_err_with(|| {
        format!(
            "failed to parse {} for nros dev metadata",
            cargo_toml.display()
        )
    })?;
    let Some(package) = envelope.package else {
        return Ok(Vec::new());
    };
    // M-F.17 fix: `pkg_name` drives the synthetic artifact's `package`
    // field which must match what `<node pkg="…"/>` references — that's
    // the package.xml `<name>`, NOT the Cargo.toml `[package].name`
    // (which is the crate name, often suffixed `_component` / `_pkg`).
    let pkg_name = pkg_xml_name.to_string();
    // phase-307 W1: the crate name is NOT diagnostics-only any more — the
    // metadata harness path-depends on this crate and names its type through
    // it, so a `talker_pkg` / `talker-pkg-component` divergence is load-bearing.
    let crate_name = package.name.replace('-', "_");
    let bins: Vec<String> = envelope
        .bin
        .iter()
        .flat_map(|b| b.iter())
        .filter_map(|b| b.name.clone())
        .collect();
    let Some(nros) = package.metadata.and_then(|m| m.nros) else {
        // phase-445 W3 — no manifest tables at all: a converted single-package
        // leaf declares its node in the `system.toml` beside the manifest.
        return leaf_system_summaries(root, &pkg_name, &crate_name, &bins, &cargo_toml);
    };
    // Mirrors `nros_config::normalise_node_alias`: `node` is the post-N.12
    // canonical spelling, `component` is the deprecated alias. We accept
    // both at discovery time without warning (warnings live in
    // `parse_package_metadata_nros`).
    // phase-308: a package that is an ENTRY as well as a node is the
    // self-contained standalone shape (issue 0100) — deploy-bound by
    // definition, so not host-probeable. Issue 1289: "is an entry" is "an
    // image claims it", which this one manifest cannot answer — the workspace's
    // bringups can. So the node-table rows start NOT deploy-bound and
    // `Workspace::discover` settles it for every row
    // ([`mark_claimed_packages_deploy_bound`]). It used to be the presence of
    // `[package.metadata.nros.entry]` or `[package.metadata.nros.deploy.*]`
    // (issues 0318, 0358), both retired spellings now.
    let deploy_bound = false;
    let single = nros.node.as_ref().or(nros.component.as_ref());
    if single.is_none() && nros.nodes.is_empty() && nros.components.is_empty() {
        // Tables, but none declaring a node (an `[entry]` table carrying only
        // `max_callbacks`, say): the node may still be in `system.toml`.
        return leaf_system_summaries(root, &pkg_name, &crate_name, &bins, &cargo_toml);
    }
    let multi: Vec<(String, &ComponentMetadata)> = if !nros.nodes.is_empty() {
        nros.nodes.iter().map(|(k, v)| (k.clone(), v)).collect()
    } else {
        nros.components
            .iter()
            .map(|(k, v)| (k.clone(), v))
            .collect()
    };

    let mut out = Vec::new();
    if let Some(component) = single {
        out.push(synthesise_summary(
            &pkg_name,
            &crate_name,
            deploy_bound,
            None,
            component,
            &bins,
            &cargo_toml,
        ));
    }
    for (key, component) in multi {
        out.push(synthesise_summary(
            &pkg_name,
            &crate_name,
            deploy_bound,
            Some(&key),
            component,
            &bins,
            &cargo_toml,
        ));
    }
    Ok(out)
}

/// Issue 2425 — a workspace node package whose manifest declares no node table
/// is declared by a BRINGUP instead: a `[[component]] pkg = "<that pkg>"` row in
/// the bringup's `system.toml`, which is the shape `nros dev migrate-bringup`
/// produces. Without this the package is a component nothing enumerates, so the
/// metadata probe never writes its sidecar and every in-place subscription it
/// registers is priced as buffered (measured: 20,160 -> 44,736 B of executor
/// backing for `bins/in-place-subscriptions`).
///
/// The same reader as issue 1603's leaf-to-node edge
/// ([`declared_node_summaries`]); a package that already has manifest-declared
/// nodes keeps them, and a component two bringups both name is listed once.
fn bringup_declared_node_summaries(packages: &mut [Package]) -> Result<()> {
    let bringups: Vec<PathBuf> = packages
        .iter()
        .filter(|p| p.system_toml.is_some())
        .map(|p| p.root.clone())
        .collect();
    for pkg in packages.iter_mut() {
        if !pkg.cargo_component_metadata.is_empty() || pkg.system_toml.is_some() {
            continue;
        }
        let mut seen = BTreeSet::new();
        for bringup in &bringups {
            for summary in declared_node_summaries(bringup, &pkg.root, &pkg.name)? {
                if seen.insert(summary.component.clone()) {
                    pkg.cargo_component_metadata.push(summary);
                }
            }
        }
    }
    Ok(())
}

/// Issue 1289 — a package is deploy-bound (not host-probeable) when an image
/// CLAIMS it: its own `system.toml` (a single-package leaf), or a workspace
/// bringup's `[image.<id>]` naming it (`entry = "<pkg>"`, or the `<id>_entry`
/// name a generated entry gets). One predicate, `leaf_system::claiming_image`,
/// the same the selection facade and `nros check` ask.
///
/// Settled here, over the discovered packages, rather than per manifest: the
/// bringups are the other packages, so no single `Cargo.toml` can answer it.
fn mark_claimed_packages_deploy_bound(packages: &mut [Package]) -> Result<()> {
    let bringups: Vec<PathBuf> = packages
        .iter()
        .filter(|p| p.system_toml.is_some())
        .map(|p| p.root.clone())
        .collect();
    for pkg in packages.iter_mut() {
        if pkg.cargo_component_metadata.is_empty() {
            continue;
        }
        let claimed = nros_orchestration_ir::leaf_system::claiming_image_any(
            &pkg.root,
            &pkg.name,
            bringups.iter().map(PathBuf::as_path),
        )
        .map_err(|e| eyre::eyre!(e))?
        .is_some();
        for summary in &mut pkg.cargo_component_metadata {
            summary.deploy_bound = claimed;
        }
    }
    Ok(())
}

/// phase-445 W3 (RFC-0098 D3/D8) — a single-package leaf declares its node in
/// the `system.toml` beside its manifest, as `[[component]]` rows, instead of
/// `[package.metadata.nros.node]`. Such a leaf is deploy-bound by definition
/// (its `[image.<id>]` names the board it is built for), exactly like the
/// `[entry]`-carrying manifest it replaces. Rows whose `pkg` names another
/// package are not this package's declaration and are skipped.
///
/// Read through `nros_orchestration_ir::leaf_system`, the one reader; its
/// manifest fallback is ignored here because serde already read those tables
/// above, and a leaf carrying both spellings is refused by the reader.
fn leaf_system_summaries(
    root: &Path,
    pkg_name: &str,
    crate_name: &str,
    bins: &[String],
    cargo_toml: &Path,
) -> Result<Vec<CargoComponentSummary>> {
    let Some(decl) = nros_orchestration_ir::leaf_system::read(root).map_err(|e| eyre::eyre!(e))?
    else {
        return Ok(Vec::new());
    };
    let rows: Vec<_> = decl
        .components
        .iter()
        .filter(|c| c.pkg.as_deref().is_none_or(|p| p == pkg_name))
        .collect();
    let keyed = rows.len() > 1;
    Ok(rows
        .into_iter()
        .map(|c| {
            let component = ComponentMetadata {
                class: c.class.clone(),
                name: c.name.clone(),
                dispatch: c.dispatch.clone(),
                ..ComponentMetadata::default()
            };
            let key = if keyed { c.name.as_deref() } else { None };
            synthesise_summary(
                pkg_name, crate_name, true, key, &component, bins, cargo_toml,
            )
        })
        .collect())
}

/// Issue 1603 -- the components a single-package leaf's `system.toml` declares
/// for a NODE package it path-depends on (`[[component]] pkg = "<that pkg>"`).
///
/// [`leaf_system_summaries`] skips such rows for the leaf's own package ("not
/// this package's declaration"); this is where they land instead. NOT
/// deploy-bound: the node package names no board and depends on nothing the
/// board needs, which is the whole reason it was split out -- the host probe
/// builds it as an ordinary package.
fn declared_node_summaries(
    leaf_root: &Path,
    node_root: &Path,
    pkg_name: &str,
) -> Result<Vec<CargoComponentSummary>> {
    let cargo_toml = node_root.join("Cargo.toml");
    let Ok(raw) = fs::read_to_string(&cargo_toml) else {
        return Ok(Vec::new());
    };
    let envelope: CargoManifestEnvelope = toml::from_str(&raw)
        .wrap_err_with(|| format!("failed to parse {}", cargo_toml.display()))?;
    let Some(package) = envelope.package else {
        return Ok(Vec::new());
    };
    let crate_name = package.name.replace('-', "_");
    let bins: Vec<String> = envelope
        .bin
        .iter()
        .flat_map(|b| b.iter())
        .filter_map(|b| b.name.clone())
        .collect();
    let Some(decl) = declaring_system(leaf_root)? else {
        return Ok(Vec::new());
    };
    let rows: Vec<_> = decl
        .components
        .iter()
        .filter(|c| c.pkg.as_deref() == Some(pkg_name))
        .collect();
    let keyed = rows.len() > 1;
    Ok(rows
        .into_iter()
        .map(|c| {
            let component = ComponentMetadata {
                class: c.class.clone(),
                name: c.name.clone(),
                dispatch: c.dispatch.clone(),
                ..ComponentMetadata::default()
            };
            let key = if keyed { c.name.as_deref() } else { None };
            synthesise_summary(
                pkg_name,
                &crate_name,
                false,
                key,
                &component,
                &bins,
                &cargo_toml,
            )
        })
        .collect())
}

/// The `system.toml` at `dir` that declares components: a single-package
/// leaf's (beside its manifest, [`leaf_system::read`]) or, issue 2425, a
/// workspace bringup's, which has no manifest and so is not a leaf. A
/// bringup's `[[component]]` rows are the same for every image, so it is read
/// through its first `[image.<id>]`; a bringup declaring no image declares no
/// deployment, and its rows reach no build.
///
/// [`leaf_system::read`]: nros_orchestration_ir::leaf_system::read
fn declaring_system(dir: &Path) -> Result<Option<nros_orchestration_ir::leaf_system::LeafSystem>> {
    use nros_orchestration_ir::leaf_system;
    if let Some(decl) = leaf_system::read(dir).map_err(|e| eyre::eyre!(e))? {
        return Ok(Some(decl));
    }
    let path = dir.join("system.toml");
    if leaf_system::is_package_dir(dir) || !path.is_file() {
        return Ok(None);
    }
    let raw = nros_system_include::read_to_string(&path)
        .wrap_err_with(|| format!("failed to read {}", path.display()))?;
    let doc: toml::Table =
        toml::from_str(&raw).wrap_err_with(|| format!("failed to parse {}", path.display()))?;
    let Some(image) = doc
        .get("image")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.keys().next().cloned())
    else {
        return Ok(None);
    };
    leaf_system::read_image(dir, &image).map_err(|e| {
        if e.contains(leaf_system::NAMES_NO_BOARD) {
            use crate::diag::{Diag, DiagExt};
            let detail = e.split("; every image").next().unwrap_or(&e);
            Diag::ImageNoBoard.err(format_args!("{detail}"))
        } else {
            eyre::eyre!(e)
        }
    })
}

/// Build a [`CargoComponentSummary`] for one `[component]` / `[node]`
/// (single) or `[components.<Name>]` / `[nodes.<Name>]` (multi) entry.
///
/// Per the Phase 212.M-F.17 task spec:
///
/// * `metadata.name` wins as the component name when present.
/// * Otherwise the multi-shape key wins (`components.Talker` → `Talker`).
/// * Otherwise the class basename wins (`talker_pkg::Talker` → `Talker`).
/// * Otherwise the package name is used as a last-resort fallback.
///
/// `executable` defaults to the package name; if a `[[bin]] name = …`
/// matches the chosen component name, that bin name wins instead.
fn synthesise_summary(
    pkg_name: &str,
    crate_name: &str,
    deploy_bound: bool,
    multi_key: Option<&str>,
    component: &ComponentMetadata,
    bins: &[String],
    manifest_path: &Path,
) -> CargoComponentSummary {
    let component_name = component
        .name
        .clone()
        .or_else(|| multi_key.map(ToString::to_string))
        .or_else(|| {
            component
                .class
                .as_deref()
                .and_then(class_basename)
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| pkg_name.to_string());

    // `[[bin]] name = …` override: when one of the workspace member
    // `[[bin]]` rows happens to share the component name, prefer it
    // (the planner expects `executable` to point at the actual binary
    // a build tree drops on disk).
    // M-F.17 fix: launch XML `<node exec="…"/>` references the component
    // name (e.g. `talker`), not the cargo pkg / crate name (e.g.
    // talker_pkg_component). When a `[[bin]] name = component_name`
    // exists, that's the executable — clean Application-pkg case. For a
    // staticlib Component pkg (no `[[bin]]`), the executable IS the
    // component name (it's the symbolic identity the launcher resolves;
    // the actual binary is the Entry pkg that links the component in).
    let executable = if bins.iter().any(|n| n == &component_name) || bins.is_empty() {
        // `[[bin]] name = component_name` (clean Application pkg) OR a
        // staticlib Component pkg with no `[[bin]]` — both cases the
        // executable IS the component name.
        component_name.clone()
    } else {
        pkg_name.to_string()
    };

    CargoComponentSummary {
        package: pkg_name.to_string(),
        crate_name: crate_name.to_string(),
        deploy_bound,
        component: component_name,
        executable,
        class: component.class.clone(),
        default_namespace: component.default_namespace.clone(),
        manifest_path: manifest_path.to_path_buf(),
        publishes: component.publishes.clone(),
        subscribes: component.subscribes.clone(),
    }
}

/// `talker_pkg::Talker` → `Some("Talker")`. Returns `None` when the class
/// string carries no `::` separator (a malformed value the lint catches
/// elsewhere).
fn class_basename(class: &str) -> Option<&str> {
    class.rsplit_once("::").map(|(_, tail)| tail)
}

/// Permissive `Cargo.toml` envelope — only the keys M-F.17 cares about
/// are typed; every sibling table (`[dependencies]`, `[lib]`, …) is
/// ignored. Strictness on the nros tables themselves comes from
/// [`PackageMetadataNros`]'s `deny_unknown_fields`.
#[derive(Debug, Deserialize)]
struct CargoManifestEnvelope {
    #[serde(default)]
    package: Option<CargoPackageEnvelope>,
    #[serde(default)]
    bin: Option<Vec<CargoBinEnvelope>>,
}

#[derive(Debug, Deserialize)]
struct CargoPackageEnvelope {
    name: String,
    #[serde(default)]
    metadata: Option<CargoPackageMetadataEnvelope>,
}

#[derive(Debug, Deserialize)]
struct CargoPackageMetadataEnvelope {
    #[serde(default)]
    nros: Option<PackageMetadataNros>,
}

#[derive(Debug, Deserialize)]
struct CargoBinEnvelope {
    #[serde(default)]
    name: Option<String>,
}

/// Build the synthetic JSON object the planner consumes for one
/// summary. Mirrors the keys [`super::planner::schema_components`]
/// + [`super::planner::find_source_metadata`] read:
///
/// * `package` / `component` / `executable` — `(package, executable)`
///   match + `package::component` dedup id.
/// * `language` — every Cargo-resident component is Rust today; the
///   field is required — `schema_components` refuses an artifact that
///   omits it (phase-469; it used to default to Rust in silence).
/// * `synthetic` / `synthetic_source` — provenance markers; downstream
///   `nros check` lints distinguish synthesised entries from
///   authoritative metadata.
fn summary_to_synthetic_json(summary: &CargoComponentSummary) -> JsonValue {
    let mut obj = json!({
        "version": 1,
        "package": summary.package,
        "component": summary.component,
        "executable": summary.executable,
        "language": ComponentLanguage::Rust,
        "synthetic": true,
        "synthetic_source": "cargo_metadata",
    });
    let map = obj.as_object_mut().expect("synthetic JSON is an object");
    if let Some(class) = &summary.class {
        map.insert("class".to_string(), JsonValue::String(class.clone()));
    }
    if let Some(namespace) = &summary.default_namespace {
        map.insert(
            "default_namespace".to_string(),
            JsonValue::String(namespace.clone()),
        );
    }
    // phase-267 W1c/C3 — emit the declared topic endpoints as the flat
    // `publishers` / `subscribers` arrays the planner's `collect_entity_array`
    // reads (same shape as a post-build sidecar). A `[[bridge]]`'s topic NAMES
    // then resolve to types via `resolve_topic_interface` with NO build.
    let topic_entities =
        |decls: &[super::cargo_metadata_schema::TopicDecl], prefix: &str| -> JsonValue {
            let arr: Vec<JsonValue> = decls
                .iter()
                .map(|d| {
                    // ROS type `"pkg/msg/Name"` (or `"pkg/Name"`) → {package, name}:
                    // package = first segment, name = LAST segment (drop the
                    // `msg`/`srv`/`action` namespace middle). `split_once` alone
                    // left `name = "msg/Name"` for the 3-part form → mis-resolve.
                    let segs: Vec<&str> = d.type_name.split('/').collect();
                    let (package, name) = match segs.as_slice() {
                        [pkg, .., n] => (*pkg, *n),
                        [n] => ("", *n),
                        _ => ("", d.type_name.as_str()),
                    };
                    let id = format!(
                        "{prefix}_{}",
                        d.topic.trim_start_matches('/').replace('/', "_")
                    );
                    json!({
                        "id": id,
                        "topic": d.topic,
                        "type": { "package": package, "name": name, "kind": "message" },
                    })
                })
                .collect();
            JsonValue::Array(arr)
        };
    if !summary.publishes.is_empty() {
        map.insert(
            "publishers".to_string(),
            topic_entities(&summary.publishes, "pub"),
        );
    }
    if !summary.subscribes.is_empty() {
        map.insert(
            "subscribers".to_string(),
            topic_entities(&summary.subscribes, "sub"),
        );
    }
    obj
}

fn cmake_summary_to_synthetic_json(summary: &CmakeNodeSummary) -> JsonValue {
    // phase-469 — `as_str()`, not a second copy of its table. This match spelled
    // the same three strings `nros_lang::Language::as_str` does, so the sidecar's
    // `language` field had two producers that happened to agree; the serde repr
    // pins those strings as the on-disk contract, and this one was pinned by
    // nothing. (`entry::pack` keeps ITS match: it names a PACK directory, and its
    // first arm routes `C` with no C runner to the `cpp` pack, so the two tables
    // coincide rather than being the same fact.)
    let language = summary.language.as_str();
    let mut obj = json!({
        "version": 1,
        "package": summary.package,
        "component": summary.component,
        "executable": summary.executable,
        "language": language,
        "synthetic": true,
        "synthetic_source": "cmake_node_register",
    });
    if let Some(class) = &summary.class {
        obj.as_object_mut()
            .expect("synthetic JSON is an object")
            .insert("class".to_string(), JsonValue::String(class.clone()));
    }
    obj
}

/// Locate component declaration candidates. Preference order (W.1 fold):
/// the package's `nros.toml` (read for a `[component]` table — the canonical
/// folded form), then the deprecated standalone `component_nros.toml` at the
/// package root, then any `nros/components/*.toml`. Whether a candidate is
/// actually a component is decided at parse time (`load_component_config`
/// returns `None` for an `nros.toml` with no `[component]`).
fn discover_component_configs(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    // W.1 fold: a package `nros.toml` may carry a `[component]` table.
    let folded = root.join("nros.toml");
    if folded.is_file() {
        out.push(folded);
    }
    let primary = root.join("component_nros.toml");
    if primary.is_file() {
        out.push(primary);
    }
    // The multi-component glob is order-independent — sort it for determinism,
    // but keep it *after* the root candidates so the folded `nros.toml` and the
    // legacy `component_nros.toml` retain their preference order.
    let components_dir = root.join("nros").join("components");
    if components_dir.is_dir() {
        let mut globbed = Vec::new();
        for entry in fs::read_dir(&components_dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "toml") {
                globbed.push(path);
            }
        }
        globbed.sort();
        out.extend(globbed);
    }
    Ok(out)
}

fn collect_files(root: &Path, dirs: &[&str], suffixes: &[&str]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for dir in dirs {
        let path = root.join(dir);
        if path.is_dir() {
            collect_matching(&path, suffixes, &mut out)?;
        }
    }
    out.sort();
    Ok(out)
}

/// GitHub #7683 -- a `<component>.variants/` directory holds the launch
/// variant sidecars of the `<component>.json` beside it. This walk RECURSES,
/// so without the skip every variant would be listed as if it were a second
/// component; a per-image reader reaches a variant through
/// `source_metadata::sidecar_for_instance`, never through a listing.
fn collect_matching(dir: &Path, suffixes: &[&str], out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".variants"))
            {
                continue;
            }
            collect_matching(&path, suffixes, out)?;
        } else if suffixes.iter().any(|suffix| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(suffix))
        }) {
            out.push(path);
        }
    }
    Ok(())
}

pub fn unique_paths<I>(paths: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = PathBuf>,
{
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

#[cfg(test)]
mod probe_target_tests {
    //! phase-308 W1 — what the C/C++ metadata probe needs off a declaration.
    use super::*;

    fn decl(
        class: Option<&str>,
        header: Option<&str>,
        shape: Option<&str>,
    ) -> ComponentDeclaration {
        ComponentDeclaration {
            package_root: PathBuf::from("/ws/src/talker_pkg"),
            manifest_path: PathBuf::from("/ws/src/talker_pkg/CMakeLists.txt"),
            class: class.map(ToString::to_string),
            crate_name: None,
            deploy_bound: false,
            header: header.map(ToString::to_string),
            factory: false,
            shape: shape.map(ToString::to_string),
            library_target: None,
            config: ComponentConfig {
                version: 1,
                package: "talker_pkg".into(),
                component: "talker".into(),
                class: None,
                language: ComponentLanguage::Cpp,
                linkage: ComponentLinkage::default(),
                metadata: ComponentMetadataConfig {
                    source_metadata: "metadata/talker.json".into(),
                    generated_by: None,
                },
                overrides: ComponentOverrides::default(),
            },
        }
    }

    /// The in-tree convention every C/C++ example ships.
    #[test]
    fn header_derives_from_the_class_when_undeclared() {
        assert_eq!(
            decl(Some("talker_pkg::Talker"), None, None).probe_header(),
            Some("talker_pkg/Talker.hpp".to_string())
        );
    }

    /// An explicit `HEADER` on the cmake verb always wins — the whole reason
    /// the parser captures it instead of skipping it.
    #[test]
    fn declared_header_wins_over_the_convention() {
        assert_eq!(
            decl(Some("talker_pkg::Talker"), Some("custom/Path.hpp"), None).probe_header(),
            Some("custom/Path.hpp".to_string())
        );
    }

    // GitHub #3861 (issue 2569).
    /// A nested namespace maps to nested directories, as
    /// `nano_ros_node_register` maps it for the entry (`::` to `/`, then
    /// `.hpp`). This used to keep only the outermost segment, so an
    /// Autoware-style `autoware::foo::Bar` probed `autoware/Bar.hpp` while the
    /// image included `autoware/foo/Bar.hpp`.
    #[test]
    fn nested_namespaces_map_to_nested_directories_as_the_entry_does() {
        assert_eq!(
            decl(Some("my_pkg::inner::Node"), None, None).probe_header(),
            Some("my_pkg/inner/Node.hpp".to_string())
        );
    }

    /// No class ⇒ no derivable header. The caller must report that it cannot
    /// generate a probe, NOT guess a path that fails to compile.
    #[test]
    fn no_class_yields_no_header() {
        assert_eq!(decl(None, None, None).probe_header(), None);
    }

    /// A declared shape is what the probe drives.
    #[test]
    fn a_declared_shape_is_the_probes() {
        assert_eq!(
            decl(Some("p::C"), None, Some("configure")).probe_shape(),
            "configure"
        );
        assert_eq!(
            decl(Some("p::C"), None, Some("rclcpp")).probe_shape(),
            "rclcpp"
        );
    }

    fn scanned_shape(body: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CMakeLists.txt"), body).unwrap();
        let found = discover_cmake_node_metadata(dir.path(), "p").unwrap();
        assert_eq!(found.len(), 1, "one declaration in: {body}");
        found[0].shape.clone()
    }

    /// Issue 2339 — a call that names no SHAPE takes ITS VERB's default, the
    /// one cmake gives the image's entry. One fallback (`rclcpp`) for every
    /// verb sent each `nano_ros_add_node` component — what `nros new`
    /// scaffolds — down the construct-with-handle arm, and the probe failed
    /// on `no matching function for call to 'Talker::Talker(rclcpp::NodeHandle&)'`
    /// and `'class Talker' has no member named 'ok'`.
    #[test]
    fn an_unstated_shape_is_the_verbs_own_default() {
        assert_eq!(
            scanned_shape("nano_ros_add_node(n CLASS p::C SOURCES src/C.cpp)\n").as_deref(),
            Some("configure")
        );
        assert_eq!(
            scanned_shape(
                "nano_ros_node_register(NAME n CLASS p::C LANGUAGE CPP SOURCES src/C.cpp)\n"
            )
            .as_deref(),
            Some("configure")
        );
        assert_eq!(
            scanned_shape(
                "nano_ros_auto_add_library(lib src/C.cpp)\n\
                 nros_components_register_node(lib PLUGIN p::C EXECUTABLE e)\n"
            )
            .as_deref(),
            Some("rclcpp")
        );
        // cmake lowercases the value (`string(TOLOWER)`), so the scanner does.
        assert_eq!(
            scanned_shape("nano_ros_add_node(n CLASS p::C SHAPE RCLCPP SOURCES src/C.cpp)\n")
                .as_deref(),
            Some("rclcpp")
        );
    }

    // GitHub #3861 (issue 2569).
    /// The island's call, verbatim: `nano_ros_add_node` with a literal HEADER
    /// and no SHAPE. The probe takes the stated header and the verb's
    /// `configure` default, which is what the entry builds; a release from
    /// before issue 2339 probed it with the handle constructor and failed.
    #[test]
    fn a_ported_add_node_call_is_probed_with_its_header_and_the_configure_shape() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("CMakeLists.txt"),
            "nano_ros_add_node(si_placeholder_cpp\n  \
               CLASS autoware_si_placeholder_cpp::Placeholder\n  \
               HEADER autoware/si_placeholder_cpp/placeholder.hpp\n  \
               SOURCES src/placeholder.cpp)\n",
        )
        .unwrap();
        let found = discover_cmake_node_metadata(dir.path(), "p").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].header.as_deref(),
            Some("autoware/si_placeholder_cpp/placeholder.hpp")
        );
        assert_eq!(found[0].shape.as_deref(), Some("configure"));
    }

    fn scanned(body: &str) -> Vec<CmakeNodeSummary> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CMakeLists.txt"), body).unwrap();
        discover_cmake_node_metadata(dir.path(), "repro_pkg").unwrap()
    }

    /// GitHub #7189 -- upstream's registration, as an Autoware package writes
    /// it: an `ament_auto_add_library(${PROJECT_NAME} …)` target, no HEADER,
    /// a `_node` executable. It is a node the scanner must find, constructed
    /// through the factory its source defines, linked as the library the
    /// call names, and C++ from that library's sources.
    #[test]
    fn upstream_rclcpp_components_register_node_declares_a_factory_node() {
        let found = scanned(
            "cmake_minimum_required(VERSION 3.8)\n\
             project(repro_rclcpp_components)\n\
             find_package(autoware_cmake REQUIRED)\n\
             autoware_package()\n\
             ament_auto_add_library(${PROJECT_NAME} SHARED src/node.cpp)\n\
             rclcpp_components_register_node(${PROJECT_NAME}\n  \
               PLUGIN \"repro::Node\"\n  \
               EXECUTABLE repro_rclcpp_node\n\
             )\n\
             ament_auto_package()\n",
        );
        assert_eq!(found.len(), 1, "{found:?}");
        let n = &found[0];
        assert_eq!(n.component, "repro_rclcpp_node");
        assert_eq!(n.executable, "repro_rclcpp_node");
        assert_eq!(n.class.as_deref(), Some("repro::Node"));
        assert!(
            n.factory,
            "constructed through RCLCPP_COMPONENTS_REGISTER_NODE"
        );
        assert_eq!(n.header, None);
        assert_eq!(n.shape.as_deref(), Some("rclcpp"));
        assert_eq!(n.library_target.as_deref(), Some("repro_rclcpp_components"));
        assert_eq!(n.language, ComponentLanguage::Cpp);
    }

    /// GitHub #7189 -- Autoware's agnocast wrapper, verbatim from the I3 port:
    /// its executor keywords take a value that must not be read as the
    /// target, the class or the executable.
    #[test]
    fn autoware_agnocast_wrapper_register_node_declares_a_factory_node() {
        let found = scanned(
            "project(repro_agnocast_wrapper)\n\
             ament_auto_add_library(${PROJECT_NAME} SHARED src/node.cpp)\n\
             autoware_agnocast_wrapper_register_node(${PROJECT_NAME}\n  \
               PLUGIN \"repro::Node\"\n  \
               EXECUTABLE \"repro_agnocast_node\"\n  \
               AGNOCAST_EXECUTOR CallbackIsolatedAgnocastExecutor\n  \
               ROS2_EXECUTOR MultiThreadedExecutor\n\
             )\n",
        );
        assert_eq!(found.len(), 1, "{found:?}");
        let n = &found[0];
        assert_eq!(n.executable, "repro_agnocast_node");
        assert_eq!(n.class.as_deref(), Some("repro::Node"));
        assert!(n.factory);
        assert_eq!(n.library_target.as_deref(), Some("repro_agnocast_wrapper"));
        assert_eq!(n.language, ComponentLanguage::Cpp);
    }

    /// GitHub #7084 -- the names an Autoware package writes with variables,
    /// and a library given as `DIRECTORY`, whose sources decide the language.
    #[test]
    fn a_register_call_written_with_variables_names_what_cmake_sees() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/deep")).unwrap();
        std::fs::write(dir.path().join("src/deep/node.c"), "").unwrap();
        std::fs::write(
            dir.path().join("CMakeLists.txt"),
            "project(shift_decider)\n\
             set(NODE_LIB ${PROJECT_NAME}_component)\n\
             ament_auto_add_library(${NODE_LIB} SHARED DIRECTORY src)\n\
             autoware_agnocast_wrapper_register_node(${NODE_LIB}\n  \
               PLUGIN \"ns::Decider\"\n  \
               EXECUTABLE ${PROJECT_NAME}_node)\n\
             set(NODE_LIB later)\n",
        )
        .unwrap();
        let found = discover_cmake_node_metadata(dir.path(), "p").unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        let n = &found[0];
        assert_eq!(n.executable, "shift_decider_node");
        assert_eq!(n.component, "shift_decider_node");
        assert_eq!(n.class.as_deref(), Some("ns::Decider"));
        assert_eq!(
            n.library_target.as_deref(),
            Some("shift_decider_component"),
            "a `set` below the call is not its value"
        );
        // A C source, so the answer can only have come from the directory: the
        // guess without one is C++.
        assert_eq!(n.language, ComponentLanguage::C);
    }

    /// GitHub #7084 -- a name the scanner cannot read is no node, rather than a
    /// node called `${EXE}`: unset, a list, or two values (the arms of an `if`).
    #[test]
    fn a_register_call_whose_variable_is_unreadable_declares_no_node() {
        for set in ["", "set(EXE a b)", "set(EXE a)\nset(EXE b)"] {
            let body = format!(
                "project(p)\n{set}\n\
                 rclcpp_components_register_node(lib PLUGIN ns::N EXECUTABLE ${{EXE}})\n"
            );
            assert!(scanned(&body).is_empty(), "{set:?}");
        }
        let same_twice = "project(p)\nset(EXE a)\nset(EXE a)\n\
             rclcpp_components_register_node(lib PLUGIN ns::N EXECUTABLE ${EXE})\n";
        assert_eq!(scanned(same_twice)[0].executable, "a");
    }

    /// GitHub #7189 -- the nano-ros spelling keeps its HEADER, and states
    /// FACTORY only when it says so.
    #[test]
    fn nros_components_register_node_is_factory_only_when_it_says_so() {
        let with_header = scanned(
            "ament_auto_add_library(lib SHARED src/node.cpp)\n\
             nros_components_register_node(lib PLUGIN repro::Node EXECUTABLE e HEADER node.hpp)\n",
        );
        assert!(!with_header[0].factory);
        assert_eq!(with_header[0].header.as_deref(), Some("node.hpp"));
        let factory =
            scanned("nros_components_register_node(lib PLUGIN repro::Node EXECUTABLE e FACTORY)\n");
        assert!(factory[0].factory);
        assert_eq!(factory[0].header, None);
        assert_eq!(factory[0].executable, "e");
    }

    /// GitHub #7189 -- every verb the scanner reads is in the one list a
    /// "does this CMakeLists declare a node?" reader asks.
    #[test]
    fn the_stock_register_verbs_are_node_verbs() {
        for verb in [VERB_RCLCPP_REGISTER_NODE, VERB_AGNOCAST_REGISTER_NODE] {
            assert!(CMAKE_NODE_VERBS.contains(&verb), "{verb}");
        }
    }

    /// The two defaults above are cmake's, read from the cmake source, so a
    /// verb whose default moves fails here instead of in a user's probe.
    #[test]
    fn the_scanner_defaults_are_the_cmake_verbs_defaults() {
        let cmake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../cmake");
        let register = std::fs::read_to_string(cmake.join("NanoRosNodeRegister.cmake")).unwrap();
        assert!(
            register.contains(&format!(
                "set(_nrc_shape \"{NODE_REGISTER_DEFAULT_SHAPE}\")"
            )),
            "nano_ros_node_register's default is no longer `{NODE_REGISTER_DEFAULT_SHAPE}`"
        );
        let verbs = std::fs::read_to_string(cmake.join("NanoRosVerbs.cmake")).unwrap();
        assert!(
            verbs.contains(&format!("set(_NCR_SHAPE {REGISTER_NODE_DEFAULT_SHAPE})")),
            "nros_components_register_node's default is no longer `{REGISTER_NODE_DEFAULT_SHAPE}`"
        );
        // nano_ros_add_node forwards SHAPE only when the call gives one, so it
        // inherits nano_ros_node_register's default.
        assert!(
            verbs.contains("if(_NRN_SHAPE)\n        list(APPEND _extra_args SHAPE ${_NRN_SHAPE})"),
            "nano_ros_add_node no longer forwards SHAPE only when given"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub #7683 -- the sidecar listing every glob reader takes
    /// (`source_metadata_files`, through this walk) sees `<component>.json`
    /// and none of the launch variant sidecars beside it, though the walk
    /// recurses.
    #[test]
    fn the_sidecar_listing_sees_no_launch_variant() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("metadata");
        std::fs::create_dir_all(md.join("controller.variants")).unwrap();
        std::fs::create_dir_all(md.join("nested")).unwrap();
        for f in [
            "controller.json",
            "controller.variants/0123456789ab.json",
            "controller.variants/ba9876543210.json",
            "nested/other.json",
        ] {
            std::fs::write(md.join(f), "{}").unwrap();
        }
        let found = collect_files(dir.path(), &["metadata"], &["json"]).unwrap();
        assert_eq!(
            found,
            vec![md.join("controller.json"), md.join("nested/other.json")],
            "a variant is listed as if it were a component"
        );
    }

    /// issue 0318 — `[deploy.<target>]` marks a package deploy-bound just as
    /// `[entry]` does. Keying only on `entry` let 27 standalone examples
    /// (freertos / nuttx / threadx-linux / zephyr) reach the host metadata
    /// probe, which cannot compile them: they dep a board crate directly, or
    /// on zephyr the `zephyr` crate whose build script needs `DOTCONFIG` from
    /// a cmake configure that has not run yet.
    fn summary_for(manifest: &str) -> Vec<CargoComponentSummary> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();
        discover_cargo_component_metadata(dir.path(), "demo_pkg").unwrap()
    }

    const NODE_TABLE: &str = r#"
[package]
name = "demo_pkg"
version = "0.1.0"

[package.metadata.nros.node]
class = "demo_pkg::Demo"
name = "demo"
"#;

    /// Issue 1603 -- a single-package leaf whose node lives in a package of its
    /// own (the Zephyr leaves' shape) discovers that package through its cargo
    /// path dependency, so the node's `[package.metadata.nros.node]` is a
    /// component the probe enumerates. Only a dependency INSIDE the leaf that
    /// carries a `package.xml` counts: not one into the checkout, not a
    /// generated message crate. Red before (measured): `packages` held the leaf
    /// alone and the node was never probed.
    #[test]
    fn a_leaf_discovers_the_node_package_it_path_depends_on() {
        let tmp = tempfile::tempdir().unwrap();
        let leaf = tmp.path().join("leaf");
        let outside = tmp.path().join("outside");
        for d in [
            leaf.join("node/src"),
            leaf.join("generated/std_msgs"),
            outside.clone(),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let pkg = |name: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>{name}</name>\
                 <version>0.1.0</version><description>d</description>\
                 <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license></package>\n"
            )
        };
        std::fs::write(leaf.join("package.xml"), pkg("leaf_pkg")).unwrap();
        std::fs::write(leaf.join("node/package.xml"), pkg("leaf_pkg_node")).unwrap();
        std::fs::write(outside.join("package.xml"), pkg("outside_pkg")).unwrap();
        std::fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             leaf_pkg_node = { path = \"node\" }\n\
             std_msgs = { path = \"generated/std_msgs\" }\n\
             outside_pkg = { path = \"../outside\" }\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("node/Cargo.toml"),
            "[package]\nname = \"leaf_pkg_node\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        // The leaf declares the node, in its own `system.toml`, by package.
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"leaf\"\nrmw = \"zenoh\"\n\n[[component]]\n\
             pkg = \"leaf_pkg_node\"\nclass = \"leaf_pkg_node::Node\"\nname = \"n\"\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n",
        )
        .unwrap();

        let ws = Workspace::discover(&leaf).unwrap();
        let names: Vec<&str> = ws.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["leaf_pkg", "leaf_pkg_node"], "{names:?}");
        let comps = ws.component_declarations().unwrap();
        let node = comps
            .iter()
            .find(|c| c.config.package == "leaf_pkg_node")
            .expect("the node package is a probe candidate");
        assert!(node.package_root.ends_with("node"), "rooted at its own dir");
        assert!(
            !node.deploy_bound,
            "the node names no board: host-probeable"
        );
        assert!(
            comps.iter().all(|c| c.config.package != "leaf_pkg"),
            "the leaf's own (deploy-bound) package declares no component of its own"
        );
    }

    /// Issue 2425 -- the shape `nros dev migrate-bringup` writes: a node
    /// package whose manifest has no node table, declared by the bringup's
    /// `[[component]] pkg = "<node pkg>"` row. The node is a probe candidate,
    /// rooted at its own dir and host-probeable (the image's entry is the
    /// GENERATED `<image>_entry`, so nothing claims the node). Red before: no
    /// declaration, so no sidecar and every in-place row priced as buffered.
    /// RFC-0117 D8: the probe reads only `[image_defaults.build] cmake_args`,
    /// validated; a per-image list never reaches it, and two bringups that
    /// disagree are refused.
    #[test]
    fn the_probe_reads_only_the_workspace_wide_cmake_args() {
        let tmp = tempfile::tempdir().unwrap();
        let ws_root = tmp.path();
        let pkg = |name: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>{name}</name>\
                 <version>0.1.0</version><description>d</description>\
                 <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license></package>\n"
            )
        };
        let bringup = |name: &str, toml: &str| {
            let d = ws_root.join("src").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("package.xml"), pkg(name)).unwrap();
            std::fs::write(
                d.join("system.toml"),
                format!("[system]\nname = \"{name}\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n{toml}"),
            )
            .unwrap();
        };
        bringup(
            "a_bringup",
            "[image_defaults.build]\ncmake_args = [\"-DEigen3_DIR=/p\"]\n\n\
             [image.linux]\nboard = \"linux\"\n[image.linux.build]\ncmake_args = [\"-DPER_IMAGE=1\"]\n",
        );
        let ws = Workspace::discover(ws_root).unwrap();
        assert_eq!(ws.probe_cmake_args().unwrap(), vec!["-DEigen3_DIR=/p"]);

        bringup(
            "b_bringup",
            "[image_defaults.build]\ncmake_args = [\"-DEigen3_DIR=/q\"]\n",
        );
        let ws = Workspace::discover(ws_root).unwrap();
        let e = ws.probe_cmake_args().unwrap_err().to_string();
        assert!(
            e.contains("different `[image_defaults.build] cmake_args`"),
            "{e}"
        );

        bringup(
            "b_bringup",
            "[image_defaults.build]\ncmake_args = [\"-DNROS_IMAGE=x\"]\n",
        );
        let ws = Workspace::discover(ws_root).unwrap();
        assert!(ws.probe_cmake_args().is_err(), "the allowlist applies");
    }

    /// Issue 3121 -- discovery reads the one root set: a package one level
    /// below an `nros.toml` `package_paths` root is the workspace's too.
    #[test]
    fn a_package_paths_package_is_discovered() {
        let tmp = tempfile::tempdir().unwrap();
        let ws_root = tmp.path();
        for (dir, name) in [("src/app_pkg", "app_pkg"), ("vendor/lib_pkg", "lib_pkg")] {
            let d = ws_root.join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("package.xml"),
                format!(
                    "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>{name}</name>\
                     <version>0.1.0</version><description>d</description>\
                     <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license></package>\n"
                ),
            )
            .unwrap();
        }
        std::fs::write(
            ws_root.join("nros.toml"),
            "[workspace]\npackage_paths = [\"vendor\"]\n",
        )
        .unwrap();
        let ws = Workspace::discover(ws_root).unwrap();
        let names: Vec<&str> = ws.packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["app_pkg", "lib_pkg"]);
    }

    #[test]
    fn a_bringup_component_row_declares_its_workspace_node_package() {
        let tmp = tempfile::tempdir().unwrap();
        let ws_root = tmp.path();
        let node = ws_root.join("src/demo");
        let bringup = ws_root.join("src/demo_bringup");
        for d in [node.join("src"), bringup.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let pkg = |name: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>{name}</name>\
                 <version>0.1.0</version><description>d</description>\
                 <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license></package>\n"
            )
        };
        std::fs::write(node.join("package.xml"), pkg("demo")).unwrap();
        std::fs::write(bringup.join("package.xml"), pkg("demo_bringup")).unwrap();
        std::fs::write(
            node.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [lib]\nname = \"demo\"\npath = \"src/lib.rs\"\n",
        )
        .unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\n\n[[component]]\n\
             pkg = \"demo\"\nclass = \"demo::Eight\"\nname = \"eight\"\n\n\
             [image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();

        let ws = Workspace::discover(ws_root).unwrap();
        let comps = ws.component_declarations().unwrap();
        let decl = comps
            .iter()
            .find(|c| c.config.package == "demo")
            .unwrap_or_else(|| panic!("the node package is a probe candidate: {comps:?}"));
        assert!(
            decl.package_root.ends_with("src/demo"),
            "rooted at its own dir"
        );
        assert_eq!(decl.config.component, "eight");
        assert_eq!(decl.class.as_deref(), Some("demo::Eight"));
        assert!(
            !decl.deploy_bound,
            "a generated entry claims no node package"
        );
        assert!(
            comps.iter().all(|c| c.config.package != "demo_bringup"),
            "the bringup declares no component of its own"
        );
        assert_eq!(ws.undeclared_component_rows().unwrap(), vec![]);

        // The guard: a row naming a workspace package discovery cannot declare
        // (a CMake package with no `nano_ros_node_register`) is REPORTED.
        let cmake = ws_root.join("src/plain");
        std::fs::create_dir_all(&cmake).unwrap();
        std::fs::write(cmake.join("package.xml"), pkg("plain")).unwrap();
        std::fs::write(
            cmake.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.22)\nproject(plain C)\n",
        )
        .unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\n\n[[component]]\n\
             pkg = \"demo\"\nclass = \"demo::Eight\"\nname = \"eight\"\n\n\
             [[component]]\npkg = \"plain\"\nclass = \"plain::P\"\nname = \"p\"\n\n\
             [image.linux]\nboard = \"linux\"\n",
        )
        .unwrap();
        let ws = Workspace::discover(ws_root).unwrap();
        let rows = ws.undeclared_component_rows().unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].1, "plain");
    }

    /// The service-family guard: a bringup whose node package turns on
    /// `nros/param-services` must declare `param_services`, or the image
    /// compiles the servers with no slot for them (found migrating
    /// `bins/param-store-threadx-riscv64`).
    #[test]
    fn a_node_compiling_param_services_needs_the_bringup_to_declare_them() {
        let tmp = tempfile::tempdir().unwrap();
        let ws_root = tmp.path();
        let node = ws_root.join("src/demo");
        let bringup = ws_root.join("src/demo_bringup");
        for d in [node.join("src"), bringup.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let pkg = |name: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>{name}</name>\
                 <version>0.1.0</version><description>d</description>\
                 <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license></package>\n"
            )
        };
        std::fs::write(node.join("package.xml"), pkg("demo")).unwrap();
        std::fs::write(bringup.join("package.xml"), pkg("demo_bringup")).unwrap();
        std::fs::write(
            node.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             nros = { version = \"*\", features = [\"param-services\"] }\n",
        )
        .unwrap();
        let system = |features: &str| {
            format!(
                "[system]\nname = \"demo\"\nrmw = \"zenoh\"\n{features}\n[[component]]\n\
                 pkg = \"demo\"\nclass = \"demo::D\"\nname = \"d\"\n\n\
                 [image.linux]\nboard = \"linux\"\n"
            )
        };
        // phase-556 W13 -- only an image that opts out of the stock node
        // interfaces can lack the declaration.
        std::fs::write(
            bringup.join("system.toml"),
            system("node_interfaces = \"none\"\n"),
        )
        .unwrap();
        let ws = Workspace::discover(ws_root).unwrap();
        let missing = ws.undeclared_service_families().unwrap();
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert_eq!(
            (missing[0].1.as_str(), missing[0].2),
            ("demo", "param_services")
        );

        for declared in ["features = [\"param_services\"]\n", ""] {
            std::fs::write(bringup.join("system.toml"), system(declared)).unwrap();
            let ws = Workspace::discover(ws_root).unwrap();
            assert_eq!(
                ws.undeclared_service_families().unwrap(),
                vec![],
                "{declared:?}"
            );
        }
    }

    /// The same guard over every tracked workspace.
    #[test]
    fn every_tracked_bringup_declares_the_service_families_its_nodes_compile() {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let out = crate::source_stamp::nros_git_command("git")
            .args(["ls-files", "-z", "--", "*system.toml"])
            .current_dir(&repo)
            .output()
            .expect("git ls-files");
        let mut roots = BTreeSet::new();
        for rel in String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
        {
            let dir = repo.join(rel).parent().unwrap().to_path_buf();
            if nros_orchestration_ir::leaf_system::is_package_dir(&dir) {
                continue;
            }
            let Some(src) = dir.parent() else { continue };
            if src.file_name().is_some_and(|n| n == "src") {
                roots.insert(src.parent().unwrap().to_path_buf());
            }
        }
        let mut missing = Vec::new();
        for root in &roots {
            let ws =
                Workspace::discover(root).unwrap_or_else(|e| panic!("{}: {e:?}", root.display()));
            for (system_toml, pkg, family) in ws.undeclared_service_families().unwrap() {
                missing.push(format!(
                    "{}: {pkg} compiles {family}",
                    system_toml.display()
                ));
            }
        }
        assert!(
            missing.is_empty(),
            "bringups whose node packages compile a service family the bringup does \
             not declare (add it to `[system] features`; the image has no slot for \
             those servers otherwise):\n  {}",
            missing.join("\n  ")
        );
    }

    /// Issue 2425 -- the class guard over the tree: no tracked workspace has a
    /// bringup `[[component]]` row naming one of its own packages that no
    /// component declaration covers. Before the fix this listed
    /// `examples/zephyr/rust/talker`'s `zephyr_talker_node`, whose sidecar
    /// stopped being written when it became a workspace and nothing said so.
    #[test]
    fn every_tracked_bringup_component_row_reaches_a_declaration() {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let out = crate::source_stamp::nros_git_command("git")
            .args(["ls-files", "-z", "--", "*system.toml"])
            .current_dir(&repo)
            .output()
            .expect("git ls-files");
        let mut roots = BTreeSet::new();
        for rel in String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
        {
            let dir = repo.join(rel).parent().unwrap().to_path_buf();
            if nros_orchestration_ir::leaf_system::is_package_dir(&dir) {
                continue;
            }
            // A bringup is `<ws>/src/<bringup>`.
            let Some(src) = dir.parent() else { continue };
            if src.file_name().is_some_and(|n| n == "src") {
                roots.insert(src.parent().unwrap().to_path_buf());
            }
        }
        assert!(!roots.is_empty(), "no tracked workspace found");
        let mut missing = Vec::new();
        for root in &roots {
            let ws =
                Workspace::discover(root).unwrap_or_else(|e| panic!("{}: {e:?}", root.display()));
            for (system_toml, pkg) in ws.undeclared_component_rows().unwrap() {
                missing.push(format!("{}: {pkg}", system_toml.display()));
            }
        }
        assert!(
            missing.is_empty(),
            "bringup rows naming a workspace package no declaration covers \
             (no metadata sidecar will be written for them, issue 2425):\n  {}",
            missing.join("\n  ")
        );
    }

    /// The over-trigger guard. A colcon-workspace Node pkg declares a node and
    /// NO deploy target (deploy lives on the Entry pkg), so it stays probeable
    /// — losing that would silently drop exact executor sizing, which is the
    /// regression issue 0288 warns about.
    #[test]
    fn a_plain_node_package_stays_probeable() {
        let got = summary_for(NODE_TABLE);
        assert_eq!(got.len(), 1, "expected one component summary");
        assert!(
            !got[0].deploy_bound,
            "a node pkg with no deploy target must remain host-probeable"
        );
    }

    /// Issue 1289 — deploy-bound is "an image claims this package", settled by
    /// `Workspace::discover` over the bringups. An empty
    /// `[package.metadata.nros.entry]` marker no image backs is NOT a claim
    /// (it was the predicate before), and the claim alone, with no table, is.
    #[test]
    fn deploy_bound_is_the_image_claim_not_an_entry_table() {
        let ws = crate::test_support::scratch_dir("ws-1289-claim");
        let pkg = ws.join("src/talker_pkg");
        let bringup = ws.join("src/demo_bringup");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::create_dir_all(&bringup).unwrap();
        let xml = |n: &str| {
            format!(
                "<?xml version=\"1.0\"?><package format=\"3\"><name>{n}</name>\
                 <version>0.1.0</version></package>"
            )
        };
        std::fs::write(pkg.join("package.xml"), xml("talker_pkg")).unwrap();
        std::fs::write(bringup.join("package.xml"), xml("demo_bringup")).unwrap();
        std::fs::write(
            pkg.join("Cargo.toml"),
            format!("{NODE_TABLE}\n[package.metadata.nros.entry]\n"),
        )
        .unwrap();
        let system = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
                      [image.linux]\nboard = \"linux\"\n";
        std::fs::write(bringup.join("system.toml"), system).unwrap();
        let bound = |ws: &Path| -> bool {
            let w = Workspace::discover(ws).unwrap();
            let p = w.packages.iter().find(|p| p.name == "talker_pkg").unwrap();
            assert_eq!(p.cargo_component_metadata.len(), 1);
            p.cargo_component_metadata[0].deploy_bound
        };
        assert!(!bound(&ws), "a marker no image backs is not an entry");
        // The claim, and only the claim: drop the marker, name the package.
        std::fs::write(pkg.join("Cargo.toml"), NODE_TABLE).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            format!("{system}entry = \"talker_pkg\"\n"),
        )
        .unwrap();
        assert!(bound(&ws), "an image claims it: deploy-bound");
    }

    /// phase-267 W1c/C3 — a node's declared `publishes` lower into the SYNTHETIC
    /// metadata as a flat `publishers` array in the exact shape the planner's
    /// `collect_entity_array` reads (`{ id, topic, type: {package, name, kind} }`),
    /// so a bridge's topic name resolves to its type with NO build.
    #[test]
    fn synthetic_json_emits_declared_topic_entities() {
        use super::super::cargo_metadata_schema::TopicDecl;
        let summary = CargoComponentSummary {
            package: "talker_pkg".into(),
            crate_name: "talker_pkg".into(),
            deploy_bound: false,
            component: "talker".into(),
            executable: "talker".into(),
            class: Some("talker_pkg::Talker".into()),
            default_namespace: None,
            manifest_path: PathBuf::from("/ws/talker_pkg/Cargo.toml"),
            publishes: vec![TopicDecl {
                topic: "/chatter".into(),
                type_name: "std_msgs/msg/Int32".into(),
            }],
            subscribes: vec![],
        };
        let json = summary_to_synthetic_json(&summary);
        let pubs = json
            .get("publishers")
            .and_then(JsonValue::as_array)
            .expect("publishers array");
        assert_eq!(pubs.len(), 1);
        assert_eq!(pubs[0]["topic"], "/chatter");
        assert_eq!(pubs[0]["type"]["package"], "std_msgs");
        // Issue 0099 — 3-part `pkg/msg/Name` drops the `msg` namespace middle
        // (was wrongly `"msg/Int32"`, which mis-resolved bridge topic types).
        assert_eq!(pubs[0]["type"]["name"], "Int32");
        assert_eq!(pubs[0]["type"]["kind"], "message");
        // No subscribers declared → key omitted (keeps non-declaring nodes
        // byte-identical to pre-C3 synthetic JSON).
        assert!(json.get("subscribers").is_none());
    }

    /// RAII scratch directory under the system temp dir (no `tempfile` dep).
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = crate::test_support::scratch_dir(&format!("nros-ws-test-{tag}"));
            Scratch(dir)
        }
        fn write(&self, rel: &str, body: &str) {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const PKG_XML: &str = r#"<?xml version="1.0"?>
<package format="3"><name>demo_pkg</name><version>0.0.0</version>
<description>t</description><maintainer email="a@b.c">a</maintainer><license>MIT</license>
</package>"#;

    const COMPONENT_TABLE: &str = r#"
        [component]
        version = 1
        package = "demo_pkg"
        component = "talker"
        language = "rust"
        [component.linkage]
        crate_name = "demo_pkg"
        executable = "talker"
        [component.metadata]
        source_metadata = "target/nros/metadata/talker.json"
    "#;

    // The same declaration in the legacy standalone (whole-file) shape.
    const LEGACY_WHOLE_FILE: &str = r#"
        version = 1
        package = "demo_pkg"
        component = "talker"
        language = "rust"
        [linkage]
        crate_name = "demo_pkg"
        executable = "talker"
        [metadata]
        source_metadata = "target/nros/metadata/talker.json"
    "#;

    #[test]
    fn folds_component_table_in_package_nros_toml() {
        let s = Scratch::new("fold");
        s.write("src/demo_pkg/package.xml", PKG_XML);
        // A package nros.toml carrying [workspace]-unrelated sibling tables plus
        // the folded [component] — sibling tables must be ignored.
        s.write(
            "src/demo_pkg/nros.toml",
            &format!("[[transport]]\nid = \"t\"\nkind = \"udp\"\n{COMPONENT_TABLE}"),
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let decls = ws.component_declarations().unwrap();
        assert_eq!(decls.len(), 1, "folded [component] is discovered");
        assert_eq!(decls[0].config.package, "demo_pkg");
        assert_eq!(decls[0].config.component, "talker");
        assert!(decls[0].manifest_path.ends_with("nros.toml"));
    }

    #[test]
    fn legacy_component_nros_toml_still_discovered() {
        let s = Scratch::new("legacy");
        s.write("src/demo_pkg/package.xml", PKG_XML);
        s.write("src/demo_pkg/component_nros.toml", LEGACY_WHOLE_FILE);

        let decls = Workspace::discover(&s.0)
            .unwrap()
            .component_declarations()
            .unwrap();
        assert_eq!(decls.len(), 1);
        assert_eq!(decls[0].config.component, "talker");
        assert!(decls[0].manifest_path.ends_with("component_nros.toml"));
    }

    #[test]
    fn folded_nros_toml_wins_over_legacy_for_same_component() {
        let s = Scratch::new("both");
        s.write("src/demo_pkg/package.xml", PKG_XML);
        s.write("src/demo_pkg/nros.toml", COMPONENT_TABLE);
        s.write("src/demo_pkg/component_nros.toml", LEGACY_WHOLE_FILE);

        let decls = Workspace::discover(&s.0)
            .unwrap()
            .component_declarations()
            .unwrap();
        assert_eq!(decls.len(), 1, "duplicate (package, component) deduped");
        assert!(
            decls[0].manifest_path.ends_with("nros.toml")
                && !decls[0].manifest_path.ends_with("component_nros.toml"),
            "folded form wins: {}",
            decls[0].manifest_path.display()
        );
    }

    // -----------------------------------------------------------------
    // Phase 212.M-F.17 — synthetic metadata from Cargo.toml
    // -----------------------------------------------------------------

    /// `[package.metadata.nros.component]` single-shape → one summary.
    /// Component name defaults to class basename when `metadata.name`
    /// is absent; executable defaults to package name.
    #[test]
    fn synthetic_metadata_from_single_component_table() {
        let s = Scratch::new("mf17-single");
        s.write(
            "src/talker_pkg/package.xml",
            PKG_XML.replace("demo_pkg", "talker_pkg").as_str(),
        );
        s.write(
            "src/talker_pkg/Cargo.toml",
            r#"
[package]
name = "talker_pkg"
version = "0.1.0"
edition = "2021"

[package.metadata.nros.component]
class = "talker_pkg::Talker"
default_namespace = "/demo"
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let pkg = ws
            .packages
            .iter()
            .find(|p| p.name == "talker_pkg")
            .expect("pkg");
        assert_eq!(pkg.cargo_component_metadata.len(), 1, "one summary");
        let summary = &pkg.cargo_component_metadata[0];
        assert_eq!(summary.package, "talker_pkg");
        // `metadata.name` absent → class basename wins.
        assert_eq!(summary.component, "Talker");
        // No `[[bin]]` row → executable is the component name (the
        // symbolic identity the launch XML `<node exec="…"/>` references).
        // M-F.17 fix-up: previously fell back to pkg_name which broke
        // staticlib Component pkgs whose crate name != component name.
        assert_eq!(summary.executable, "Talker");
        assert_eq!(summary.class.as_deref(), Some("talker_pkg::Talker"));
        assert_eq!(summary.default_namespace.as_deref(), Some("/demo"));
        assert!(summary.manifest_path.ends_with("Cargo.toml"));

        let synth = ws.synthetic_metadata_artifacts();
        assert_eq!(synth.len(), 1);
        let (path, value) = &synth[0];
        assert!(path.ends_with("Cargo.toml"));
        assert_eq!(value["version"], 1);
        assert_eq!(value["package"], "talker_pkg");
        assert_eq!(value["component"], "Talker");
        assert_eq!(value["executable"], "Talker");
        assert_eq!(value["language"], "rust");
        assert_eq!(value["class"], "talker_pkg::Talker");
        assert_eq!(value["default_namespace"], "/demo");
        assert_eq!(value["synthetic"], true);
        assert_eq!(value["synthetic_source"], "cargo_metadata");
    }

    /// `metadata.name` wins over class basename when both are present;
    /// a `[[bin]] name = …` row matching the component name overrides
    /// the package-name executable default.
    #[test]
    fn synthetic_metadata_name_and_bin_override() {
        let s = Scratch::new("mf17-name-bin");
        s.write(
            "src/talker_pkg/package.xml",
            PKG_XML.replace("demo_pkg", "talker_pkg").as_str(),
        );
        s.write(
            "src/talker_pkg/Cargo.toml",
            r#"
[package]
name = "talker_pkg"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "talker"
path = "src/bin/talker.rs"

[package.metadata.nros.component]
class = "talker_pkg::Talker"
name = "talker"
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let pkg = ws
            .packages
            .iter()
            .find(|p| p.name == "talker_pkg")
            .expect("pkg");
        let summary = &pkg.cargo_component_metadata[0];
        // `metadata.name = "talker"` wins.
        assert_eq!(summary.component, "talker");
        // `[[bin]] name = "talker"` matches the component name → wins.
        assert_eq!(summary.executable, "talker");
    }

    /// `[package.metadata.nros.components.<Name>]` multi-shape →
    /// one summary per entry; the table key wins as the component
    /// name when `metadata.name` is absent on the entry.
    #[test]
    fn synthetic_metadata_from_multi_components_table() {
        let s = Scratch::new("mf17-multi");
        s.write(
            "src/multi_pkg/package.xml",
            PKG_XML.replace("demo_pkg", "multi_pkg").as_str(),
        );
        s.write(
            "src/multi_pkg/Cargo.toml",
            r#"
[package]
name = "multi_pkg"
version = "0.1.0"
edition = "2021"

[package.metadata.nros.components.Talker]
class = "multi_pkg::Talker"

[package.metadata.nros.components.Listener]
class = "multi_pkg::Listener"
default_namespace = "/multi"
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let pkg = ws
            .packages
            .iter()
            .find(|p| p.name == "multi_pkg")
            .expect("pkg");
        assert_eq!(pkg.cargo_component_metadata.len(), 2);
        // BTreeMap iteration order is key-sorted: Listener < Talker.
        let listener = &pkg.cargo_component_metadata[0];
        assert_eq!(listener.component, "Listener");
        assert_eq!(listener.default_namespace.as_deref(), Some("/multi"));
        let talker = &pkg.cargo_component_metadata[1];
        assert_eq!(talker.component, "Talker");
        assert!(talker.default_namespace.is_none());

        let synth = ws.synthetic_metadata_artifacts();
        assert_eq!(synth.len(), 2);
    }

    /// Package with no `Cargo.toml` (e.g. a CMake / Zephyr-only
    /// component) → empty summary list, no error.
    #[test]
    fn synthetic_metadata_no_cargo_toml() {
        let s = Scratch::new("mf17-no-cargo");
        s.write(
            "src/cmake_pkg/package.xml",
            PKG_XML.replace("demo_pkg", "cmake_pkg").as_str(),
        );
        // No Cargo.toml.

        let ws = Workspace::discover(&s.0).unwrap();
        let pkg = ws
            .packages
            .iter()
            .find(|p| p.name == "cmake_pkg")
            .expect("pkg");
        assert!(pkg.cargo_component_metadata.is_empty());
        assert!(ws.synthetic_metadata_artifacts().is_empty());
    }

    /// Cargo.toml present but with no `[package.metadata.nros]` table →
    /// empty summary list (e.g. a regular Rust library that happens to
    /// sit next to a `package.xml`).
    #[test]
    fn synthetic_metadata_no_nros_table() {
        let s = Scratch::new("mf17-no-nros");
        s.write(
            "src/plain_pkg/package.xml",
            PKG_XML.replace("demo_pkg", "plain_pkg").as_str(),
        );
        s.write(
            "src/plain_pkg/Cargo.toml",
            r#"
[package]
name = "plain_pkg"
version = "0.1.0"
edition = "2021"

[dependencies]
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let pkg = ws
            .packages
            .iter()
            .find(|p| p.name == "plain_pkg")
            .expect("pkg");
        assert!(pkg.cargo_component_metadata.is_empty());
        assert!(ws.synthetic_metadata_artifacts().is_empty());
    }

    /// `node` (post-N.12 canonical key) is treated the same as
    /// `component` (deprecated alias). The discovery path is
    /// warning-free (the warning lives in `nros_config`).
    #[test]
    fn synthetic_metadata_accepts_node_alias() {
        let s = Scratch::new("mf17-node");
        s.write(
            "src/node_pkg/package.xml",
            PKG_XML.replace("demo_pkg", "node_pkg").as_str(),
        );
        s.write(
            "src/node_pkg/Cargo.toml",
            r#"
[package]
name = "node_pkg"
version = "0.1.0"
edition = "2021"

[package.metadata.nros.node]
class = "node_pkg::Node"
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let pkg = ws
            .packages
            .iter()
            .find(|p| p.name == "node_pkg")
            .expect("pkg");
        assert_eq!(pkg.cargo_component_metadata.len(), 1);
        assert_eq!(pkg.cargo_component_metadata[0].component, "Node");
    }

    #[test]
    fn root_only_nros_toml_is_not_a_component() {
        let s = Scratch::new("rootonly");
        s.write("src/demo_pkg/package.xml", PKG_XML);
        // A workspace-root / direct-mode nros.toml with no [component] table.
        s.write(
            "src/demo_pkg/nros.toml",
            "[workspace]\ndefault = \"x\"\n[node]\nname = \"n\"\n",
        );

        let decls = Workspace::discover(&s.0)
            .unwrap()
            .component_declarations()
            .unwrap();
        assert!(decls.is_empty(), "no [component] table → not a component");
    }

    // -----------------------------------------------------------------
    // Phase 219.L — `nano_ros_node_register` discovery from CMakeLists.
    // -----------------------------------------------------------------

    #[test]
    fn strip_cmake_comments_preserves_lines() {
        let src = "foo # bar\nbaz\n";
        let out = strip_cmake_comments(src);
        assert_eq!(out, "foo      \nbaz\n");
    }

    #[test]
    fn extract_call_finds_register_body() {
        let src = "project(p)\nnano_ros_node_register(\n    NAME talker\n    CLASS p::T)\n";
        let calls = extract_cmake_calls(src, "nano_ros_node_register");
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("NAME talker"));
        assert!(calls[0].contains("CLASS p::T"));
    }

    #[test]
    fn extract_call_skips_identifier_prefix() {
        // `my_nano_ros_node_register` must NOT match.
        let src = "my_nano_ros_node_register(...)\nnano_ros_node_register(NAME real)\n";
        let calls = extract_cmake_calls(src, "nano_ros_node_register");
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("NAME real"));
    }

    #[test]
    fn parse_kwargs_extracts_name_class_deploy() {
        let body = r#"
    NAME    talker
    CLASS   talker_pkg::Talker
    SOURCES src/Talker.cpp src/Helper.cpp
    DEPLOY  linux freertos
"#;
        let kw = parse_cmake_kwargs(body).unwrap();
        assert_eq!(kw.single("NAME").as_deref(), Some("talker"));
        assert_eq!(kw.single("CLASS").as_deref(), Some("talker_pkg::Talker"));
        assert_eq!(kw.multi("DEPLOY"), vec!["linux", "freertos"]);
        assert_eq!(
            kw.multi("SOURCES"),
            vec!["src/Talker.cpp", "src/Helper.cpp"]
        );
    }

    #[test]
    fn parse_kwargs_strips_quoted_strings() {
        let body = r#" NAME "my talker" CLASS "ns::Class" "#;
        let kw = parse_cmake_kwargs(body).unwrap();
        assert_eq!(kw.single("NAME").as_deref(), Some("my talker"));
        assert_eq!(kw.single("CLASS").as_deref(), Some("ns::Class"));
    }

    #[test]
    fn cmake_only_node_pkg_yields_component_declaration() {
        let s = Scratch::new("219l");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/CMakeLists.txt",
            r#"project(talker_pkg)
nano_ros_node_register(
    NAME    talker
    CLASS   talker_pkg::Talker
    SOURCES src/Talker.cpp
    DEPLOY  linux)
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        assert_eq!(ws.packages.len(), 1);
        assert_eq!(ws.packages[0].cmake_component_metadata.len(), 1);
        let summary = &ws.packages[0].cmake_component_metadata[0];
        assert_eq!(summary.package, "talker_pkg");
        assert_eq!(summary.component, "talker");
        assert_eq!(summary.class.as_deref(), Some("talker_pkg::Talker"));
        assert_eq!(summary.language, ComponentLanguage::Cpp);
        assert_eq!(summary.deploy_targets, vec!["linux"]);

        let synth = ws.synthetic_metadata_artifacts();
        assert_eq!(synth.len(), 1);
        assert_eq!(synth[0].1["package"], "talker_pkg");
        assert_eq!(synth[0].1["component"], "talker");
        assert_eq!(synth[0].1["executable"], "talker");
        assert_eq!(synth[0].1["language"], "cpp");
        assert_eq!(synth[0].1["synthetic_source"], "cmake_node_register");

        let decls = ws.component_declarations().unwrap();
        assert_eq!(decls.len(), 1);
        let cfg = &decls[0].config;
        assert_eq!(cfg.package, "talker_pkg");
        assert_eq!(cfg.component, "talker");
        assert_eq!(cfg.language, ComponentLanguage::Cpp);
    }

    /// Verifies CMake declarations are skipped when nros.toml declares the same pair.
    #[test]
    fn cmake_decls_skip_duplicate_pair() {
        // Explicit `nros.toml` `[component]` table wins over cmake parse.
        let s = Scratch::new("219l");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/nros.toml",
            r#"[component]
version = 1
package = "talker_pkg"
component = "talker"
language = "cpp"
[component.metadata]
source_metadata = "metadata/talker.json"
"#,
        );
        s.write(
            "src/talker_pkg/CMakeLists.txt",
            r#"nano_ros_node_register(NAME talker CLASS talker_pkg::Talker DEPLOY linux)
"#,
        );
        let ws = Workspace::discover(&s.0).unwrap();
        let decls = ws.component_declarations().unwrap();
        assert_eq!(decls.len(), 1, "explicit nros.toml wins");
        assert_eq!(decls[0].manifest_path.file_name().unwrap(), "nros.toml");
    }

    #[test]
    fn cmake_decl_language_default_is_cpp_for_pkg_class_qualname() {
        let s = Scratch::new("219l");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/CMakeLists.txt",
            "nano_ros_node_register(NAME t CLASS p::C DEPLOY linux)\n",
        );
        let decls = Workspace::discover(&s.0)
            .unwrap()
            .component_declarations()
            .unwrap();
        assert_eq!(decls[0].config.language, ComponentLanguage::Cpp);
    }

    #[test]
    fn cmake_decl_language_c_when_class_has_no_qualname() {
        let s = Scratch::new("219l");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/CMakeLists.txt",
            "nano_ros_node_register(NAME t CLASS register_t DEPLOY linux)\n",
        );
        let decls = Workspace::discover(&s.0)
            .unwrap()
            .component_declarations()
            .unwrap();
        assert_eq!(decls[0].config.language, ComponentLanguage::C);
    }

    #[test]
    fn cmake_decl_language_c_when_language_keyword_is_c() {
        let s = Scratch::new("223c");
        s.write(
            "src/c_talker_pkg/package.xml",
            "<package format=\"3\"><name>c_talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/c_talker_pkg/CMakeLists.txt",
            r#"nano_ros_node_register(
    NAME talker
    CLASS c_talker_pkg::Talker
    LANGUAGE C
    SOURCES src/Talker.c
    DEPLOY linux)
"#,
        );
        let ws = Workspace::discover(&s.0).unwrap();
        let summary = &ws.packages[0].cmake_component_metadata[0];
        assert_eq!(summary.language, ComponentLanguage::C);

        let synth = ws.synthetic_metadata_artifacts();
        assert_eq!(synth.len(), 1);
        assert_eq!(synth[0].1["package"], "c_talker_pkg");
        assert_eq!(synth[0].1["component"], "talker");
        assert_eq!(synth[0].1["executable"], "talker");
        assert_eq!(synth[0].1["language"], "c");
        assert_eq!(synth[0].1["class"], "c_talker_pkg::Talker");
    }

    /// Issue 0099 — a node's declared `publishes` (Cargo `[[package.metadata.
    /// nros.node.publishes]]`) becomes a synthetic `publishers` entity, and a
    /// 3-part ROS type `pkg/msg/Name` splits to `{package: pkg, name: Name}`
    /// (NOT `name: "msg/Name"` — the bug that mis-resolved bridge topics).
    #[test]
    fn synthetic_publisher_type_drops_msg_namespace() {
        let s = Scratch::new("0099pub");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/Cargo.toml",
            r#"[package]
name = "talker_pkg"
version = "0.1.0"
edition = "2024"

[lib]

[package.metadata.nros.node]
class = "talker_pkg::Talker"
name = "talker"

[[package.metadata.nros.node.publishes]]
topic = "/chatter"
type = "std_msgs/msg/Int32"
"#,
        );

        let ws = Workspace::discover(&s.0).unwrap();
        let synth = ws.synthetic_metadata_artifacts();
        assert_eq!(synth.len(), 1);
        let pubs = synth[0].1["publishers"]
            .as_array()
            .expect("publishers array");
        assert_eq!(pubs.len(), 1);
        assert_eq!(pubs[0]["topic"], "/chatter");
        assert_eq!(pubs[0]["type"]["package"], "std_msgs");
        assert_eq!(pubs[0]["type"]["name"], "Int32");
        assert_eq!(pubs[0]["type"]["kind"], "message");
    }

    #[test]
    fn cmake_decl_skipped_when_name_missing() {
        let s = Scratch::new("219l");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/CMakeLists.txt",
            "nano_ros_node_register(CLASS p::T DEPLOY linux)\n",
        );
        let ws = Workspace::discover(&s.0).unwrap();
        assert!(ws.packages[0].cmake_component_metadata.is_empty());
    }

    // -----------------------------------------------------------------
    // RFC-0048 (phase-287 W6) — `nano_ros_add_node` (positional) discovery.
    // -----------------------------------------------------------------

    #[test]
    fn parse_add_node_positional_name_class_sources() {
        let body = "talker CLASS c_talker_pkg::Talker TYPED src/Talker.c";
        let s = parse_add_node_call(body, "c_talker_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(s.component, "talker");
        assert_eq!(s.executable, "talker");
        assert_eq!(s.class.as_deref(), Some("c_talker_pkg::Talker"));
        // Language from the `.c` source, NOT the `::`-bearing class.
        assert_eq!(s.language, ComponentLanguage::C);
    }

    #[test]
    fn parse_add_node_cpp_source_and_deploy() {
        let body = "listener CLASS ws::Listener src/Listener.cpp DEPLOY linux";
        let s = parse_add_node_call(body, "cpp_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(s.component, "listener");
        assert_eq!(s.language, ComponentLanguage::Cpp);
        assert_eq!(s.deploy_targets, vec!["linux".to_string()]);
    }

    #[test]
    fn add_node_unexpandable_sources_fall_back_to_the_class_not_to_c() {
        // Issue 1062, and the exact ASI declaration that found it. cmake expands
        // `${_controller_sources}` to `.cpp` paths before inferring; this scanner
        // reads CMakeLists as text and sees one token with no extension. The old
        // `else C` called that C, and the C++ component was then probed against
        // `__nros_c_component_*` — symbols `NROS_COMPONENT` never emits.
        let body = "controller CLASS controller_pkg::Controller SHAPE rclcpp \
                    SOURCES ${_controller_sources}";
        let s = parse_add_node_call(body, "controller_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(
            s.language,
            ComponentLanguage::Cpp,
            "an unreadable source list is not evidence of C"
        );
    }

    #[test]
    fn add_node_language_keyword_beats_the_source_extensions() {
        // The keyword exists because it is the one thing cmake and this scanner
        // are guaranteed to read identically. It therefore has to win even when
        // the extensions disagree — otherwise it cannot fix the case it is for.
        let body = "shim CLASS shim_pkg::Shim LANGUAGE C SOURCES src/shim.cpp";
        let s = parse_add_node_call(body, "shim_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(s.language, ComponentLanguage::C);
    }

    #[test]
    fn add_node_language_keyword_is_not_swallowed_as_a_source() {
        // Before the keyword existed, `LANGUAGE CPP` was two positional tokens:
        // cmake put them in UNPARSED_ARGUMENTS and appended both to SOURCES.
        // The parser has to consume the value, not file it under sources.
        let body = "listener CLASS ws::Listener LANGUAGE CPP src/Listener.cpp DEPLOY linux";
        let s = parse_add_node_call(body, "cpp_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(s.language, ComponentLanguage::Cpp);
        assert_eq!(s.component, "listener");
        assert_eq!(s.deploy_targets, vec!["linux".to_string()]);
    }

    #[test]
    fn add_node_literal_c_sources_still_read_as_c() {
        // The fallback must not swallow the case it replaced: a real `.c` list
        // is evidence, and the `::`-bearing class must not override it.
        let body = "talker CLASS c_talker_pkg::Talker TYPED SOURCES src/Talker.c src/util.c";
        let s = parse_add_node_call(body, "c_talker_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(s.language, ComponentLanguage::C);
    }

    /// phase-469 — the scanner asks the SAME extension table cmake's
    /// `source-language` query asks. Its own copy omitted `.c++`, so a C++
    /// component spelled that way read as the class-shape guess here while
    /// cmake configured it as C++ — two readers, two answers.
    #[test]
    fn add_node_sources_are_read_by_the_one_extension_table() {
        let body = "shim CLASS shim SOURCES src/shim.c++ ${extra_sources}";
        let s = parse_add_node_call(body, "shim_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(
            s.language,
            ComponentLanguage::Cpp,
            "`.c++` decides C++ (and the unexpandable `${{…}}` token is skipped, not refused)"
        );
        assert_eq!(
            language_from_sources(&["src/a.c".into(), "src/b.cc".into()]),
            Ok(Some(ComponentLanguage::Cpp)),
            "C++ wins over C, by the linker's rule"
        );
        assert!(
            matches!(
                language_from_sources(&["src/a.rs".into(), "src/b.c".into()]),
                Err(nros_lang::SourceLanguageError::Mixed(_))
            ),
            "Rust beside C is two link roots — the table refuses it, and so does the scanner"
        );
    }

    #[test]
    fn add_node_library_target_is_the_component_lib_not_the_node_name() {
        // Issue 0939. NanoRosNodeRegister.cmake builds
        // `${PROJECT_NAME}_${NAME}_component`; the bare node name is not a
        // target. Getting this wrong is not a build error here — it surfaces
        // one directory away, as the metadata probe failing to link
        // `-l<name>`, which `nros sync` then reports as "no producer for
        // <pkg>::<node>" and caches as "probe failed last sync".
        let body = "controller CLASS controller_pkg::Controller TYPED src/controller.cpp";
        let s = parse_add_node_call(body, "controller_pkg", Path::new("CMakeLists.txt")).unwrap();
        assert_eq!(
            s.library_target.as_deref(),
            Some("controller_pkg_controller_component"),
            "the probe links this name; the bare node name does not exist as a target"
        );
    }

    #[test]
    fn node_register_library_target_defaults_to_the_component_lib() {
        // Same rule on the all-keyword verb. `TARGET` still wins when given,
        // but nothing in-tree passes it, so the default is what always applies.
        let body = "NAME listener CLASS ws::Listener LANGUAGE cpp SOURCES src/Listener.cpp";
        let calls = parse_cmake_kwargs(body).unwrap();
        let name = calls.single("NAME").unwrap();
        assert_eq!(
            component_library_target("cpp_pkg", &name),
            "cpp_pkg_listener_component"
        );
    }

    #[test]
    fn discover_finds_add_node_from_cmakelists() {
        let s = Scratch::new("addnode");
        s.write(
            "src/talker_pkg/package.xml",
            "<package format=\"3\"><name>talker_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/talker_pkg/CMakeLists.txt",
            "find_package(nano_ros REQUIRED)\n\
             nano_ros_add_node(talker CLASS talker_pkg::Talker TYPED src/Talker.c)\n",
        );
        let ws = Workspace::discover(&s.0).unwrap();
        let meta = &ws.packages[0].cmake_component_metadata;
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].component, "talker");
        assert_eq!(meta[0].class.as_deref(), Some("talker_pkg::Talker"));
    }

    #[test]
    fn discover_finds_rfc0057_split_spelling() {
        // RFC-0057 (phase-305): nano_ros_auto_add_library +
        // nros_components_register_node with a NESTED upstream namespace —
        // the planner must see the component (language from the lib sources).
        let s = Scratch::new("rfc0057");
        s.write(
            "src/autoware_mrm_handler/package.xml",
            "<package format=\"3\"><name>autoware_mrm_handler</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/autoware_mrm_handler/CMakeLists.txt",
            "find_package(nano_ros REQUIRED)\n\
             nano_ros_auto_add_library(mrm_handler_lib STATIC src/mrm_handler_core.cpp)\n\
             nros_components_register_node(mrm_handler_lib\n\
                 PLUGIN autoware::mrm_handler::MrmHandler\n\
                 EXECUTABLE mrm_handler\n\
                 HEADER autoware/mrm_handler/mrm_handler_core.hpp)\n",
        );
        let ws = Workspace::discover(&s.0).unwrap();
        let meta = &ws.packages[0].cmake_component_metadata;
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].component, "mrm_handler");
        assert_eq!(
            meta[0].class.as_deref(),
            Some("autoware::mrm_handler::MrmHandler")
        );
        assert!(matches!(meta[0].language, ComponentLanguage::Cpp));
    }

    #[test]
    fn a_project_name_target_is_resolved_before_the_probe_links_it() {
        // #5498: the ament idiom names the library `${PROJECT_NAME}`. The
        // metadata probe is a project of its own, so a target copied verbatim
        // linked the probe to itself. It is resolved to the package's project.
        let s = Scratch::new("i5498");
        s.write(
            "src/x_pkg/package.xml",
            "<package format=\"3\"><name>x_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"x@x\">x</maintainer>\
             <license>Apache-2.0</license></package>",
        );
        s.write(
            "src/x_pkg/CMakeLists.txt",
            "cmake_minimum_required(VERSION 3.22)\n\
             project(x_pkg CXX)\n\
             nano_ros_auto_add_library(${PROJECT_NAME} SHARED src/x.cpp)\n\
             nros_components_register_node(${PROJECT_NAME}\n\
                 PLUGIN ns::X EXECUTABLE x HEADER ns/x.hpp)\n\
             nano_ros_node_register(NAME y CLASS ns::Y TARGET ${PROJECT_NAME}_y)\n",
        );
        let ws = Workspace::discover(&s.0).unwrap();
        let meta = &ws.packages[0].cmake_component_metadata;
        let target = |c: &str| {
            meta.iter()
                .find(|m| m.component == c)
                .and_then(|m| m.library_target.clone())
        };
        assert_eq!(target("x").as_deref(), Some("x_pkg"));
        assert_eq!(target("y").as_deref(), Some("x_pkg_y"));
        // The library's sources were found under the resolved name too.
        let x = meta.iter().find(|m| m.component == "x").unwrap();
        assert!(matches!(x.language, ComponentLanguage::Cpp));
    }
}
