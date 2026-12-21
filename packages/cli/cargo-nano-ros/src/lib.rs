//! cargo-nano-ros library
//!
//! This library provides functionality for generating nros message bindings
//! from package.xml dependencies.
//!
//! # Public API
//!
//! This library exposes a high-level API for:
//! - Generating Rust bindings from package.xml dependencies
//! - Generating bindings for individual ROS 2 interface packages
//! - Cleaning generated bindings
//!
//! # Example
//!
//! ```no_run
//! use cargo_nano_ros::{GenerateConfig, generate_from_package_xml};
//! use std::path::PathBuf;
//!
//! let config = GenerateConfig {
//!     manifest_path: PathBuf::from("package.xml"),
//!     output_dir: PathBuf::from("generated"),
//!     generate_config: true,
//!     nano_ros_path: None,
//!     nano_ros_git: false,
//!     force: false,
//!     verbose: false,
//!     ros_edition: "humble".to_string(),
//!     renames: std::collections::HashMap::new(),
//!     codegen_config: None,
//!     interface_search_path: None,
//! };
//!
//! generate_from_package_xml(config).expect("Failed to generate bindings");
//! ```

pub mod ament_installer;
pub mod atomic_file;
pub mod cache;
pub mod capability_resolver;
pub mod config_patcher;
pub mod interface_paths;
// Phase 212.K.7.1 — ~~`cyclonedds_emit`~~ (msg-crate-side cyclonedds
// feature + descriptor build.rs) is retired. Generated msg crates are
// RMW-agnostic; cyclonedds type registration happens at runtime
// inside `nros-rmw-cyclonedds` via the `nros-serdes` schema API
// (K.7.3) + descriptor builder (K.7.4). The standalone
// `nros codegen cyclonedds-descriptors` verb (K.4) still emits
// host-side descriptor C and lives in `nros-cli-core`.
pub mod dependency_parser;
// RFC-0087 D4 / phase-420 W5 — the convention half of a provider descriptor
// (names from the announcement, cargo feature, cmake value, C define token,
// cffi feature). `build.rs` shares this exact file via `#[path]`, so the
// generator and the library cannot be two spellings of one rule.
pub mod derived_descriptor;
// phase-527 W1 / RFC-0119 D2 — the `runner` and `command` descriptors, read
// only for the provider a resolution selects.
pub mod cycle;
pub mod extension_descriptor;
pub mod node_role;
pub mod package_discovery;
pub mod package_xml;
pub mod provider_overrides;
pub mod provider_scan;
/// The `nros-rmw.toml` descriptor (phase-439 W4, RFC-0094 D5). `build.rs`
/// shares this exact file via `include!`, so the compile-time table and the
/// selection-time read of an out-of-tree provider cannot be two spellings of
/// one format.
pub mod rmw_descriptor;
pub mod rmw_resolver;
pub mod scaffold;
/// The `nros-serdes.toml` descriptor and the derivations that make it almost
/// empty (phase-421 W4, RFC-0088 D6 / RFC-0087 D4).
///
/// `include!`d by `build.rs` as well as compiled here, so that the table in
/// `OUT_DIR` and the out-of-repo selection path share ONE parser. Its own file
/// header carries the rest of the rationale — as plain `//` comments rather
/// than `//!`, because an inner doc comment cannot appear mid-file in the
/// build script that includes it.
pub mod serdes_descriptor;
pub mod serdes_resolver;
pub mod single_package;
pub mod transport_profile;
pub mod unreadable;
pub mod workflow;
pub mod workspace_scaffold;

use eyre::{Result, WrapErr, eyre};
use rosidl_bindgen::ament::{AmentIndex, Package};
use rosidl_codegen::RosEdition;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

/// Idempotent file write — skip the write (and the mtime bump) if the file
/// already contains exactly the same bytes. Codegen reruns under cmake
/// otherwise pump fresh mtimes into hundreds of generated files every build,
/// causing cargo to recompile every downstream FFI crate even when nothing
/// actually changed.
fn write_if_changed<P: AsRef<Path>, C: AsRef<[u8]>>(path: P, contents: C) -> std::io::Result<()> {
    let path = path.as_ref();
    let new = contents.as_ref();
    if std::fs::read(path).is_ok_and(|existing| existing == new) {
        return Ok(());
    }
    std::fs::write(path, new)
}

/// Path to bundled interface files relative to the cargo-nano-ros crate root.
/// These are shipped with nros so codegen works without a ROS 2 environment.
const BUNDLED_INTERFACES_DIR: &str = "interfaces";

/// The interface index for `search_path`, loaded once per path per process.
///
/// Every C/C++ generation entry point needs it (phase-403 W6 resolves nested
/// types through it), and each one is invoked per PACKAGE, so a per-call scan
/// would be paid once per interface package in the closure.
///
/// `None` is the codegen subprocess's form: `load_index_with_fallback` reads
/// `NROS_INTERFACE_SEARCH_PATH` from the environment, which there IS the
/// merged path CMake forwards. `Some` is a caller that knows its workspace
/// (`nros-cli-core`'s message-bound seed, in process): its path, never the
/// environment's (#5793). Before this the cache held ONE index per process,
/// built from the environment, so the seed's nested-type lookup missed the
/// workspace's own message packages whatever path it handed in.
fn interface_index_for(search_path: Option<&str>) -> Option<&'static AmentIndex> {
    static FROM_ENV: std::sync::OnceLock<Option<AmentIndex>> = std::sync::OnceLock::new();
    static BY_PATH: std::sync::Mutex<
        std::collections::BTreeMap<String, Option<&'static AmentIndex>>,
    > = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let Some(path) = search_path else {
        return FROM_ENV
            .get_or_init(|| load_index_with_fallback(false).ok())
            .as_ref();
    };
    let mut cache = BY_PATH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cache.entry(path.to_string()).or_insert_with(|| {
        // Leaked once per distinct path: a process sees a handful.
        load_index_with_search_path(Some(path), false)
            .ok()
            .map(|i| &*Box::leak(Box::new(i)))
    })
}

/// phase-403 W6 — the ONE nested-type lookup the C and C++ generation paths use.
///
/// A message's size bound cannot be derived without reaching every nested type.
/// Before this existed the C path resolved SAME-PACKAGE nested types only, so
/// any type carrying a `std_msgs/Header` — which is most of the interesting ones
/// — reported `Unresolved` and got no bound at all, and the C++ path resolved
/// nothing and used an ESTIMATE instead. `Unresolved` is a SEARCH-PATH problem,
/// not a property of the message (issue 0896), and this is the search path.
///
/// Resolution order mirrors what the rest of codegen already does: the
/// package's own interface directories first (a workspace package is the
/// authority on its own types), then the shared interface index.
///
/// A type this cannot reach still reports `Unresolved` and still gets NO number.
/// Widening the search never invents a bound; it only stops discarding one.
fn nested_msg_lookup(
    package_name: &str,
    local_dirs: Vec<PathBuf>,
    search_path: Option<&str>,
) -> impl Fn(&str) -> Option<rosidl_parser::Message> + use<> {
    let package_name = package_name.to_string();
    let search_path = search_path.map(str::to_string);
    move |fqn: &str| -> Option<rosidl_parser::Message> {
        let mut parts = fqn.split('/');
        let first = parts.next()?;
        let name = parts.next_back().unwrap_or(first);
        // A bare name (`Header`) or an explicit same-package reference is a
        // sibling of the files we were handed.
        if first == name || first == package_name {
            for dir in &local_dirs {
                // The native file first, then a hand-written `.idl` (RFC-0152).
                for ext in ["msg", "idl"] {
                    if let Ok(m) =
                        rosidl_parser::load_message_file(&dir.join(format!("{name}.{ext}")))
                    {
                        return Some(m);
                    }
                }
            }
            if first == name {
                // A bare name names THIS package by ROS rules; do not go
                // looking for a same-named type in some other package.
                return None;
            }
        }
        let idx = interface_index_for(search_path.as_deref())?;
        let package = idx.packages().get(first)?;
        package.load_message(name).ok()
    }
}

/// Issue 1909 — the REP-2011 type hash of one MESSAGE for the C/C++ emitters.
///
/// These used `RosEdition::type_hash()`, the phase-304 placeholder
/// (`RIHS01_0000…`), for every type, while `rosidl-bindgen` (Rust) and
/// `nros generate-px4-msgs` computed the real hash. So every C and C++ image
/// generated for iron/jazzy advertised and keyed a hash no ROS 2 peer computes.
/// Same computation as the Rust generator (`ResolvedMessage`); an unresolvable
/// nested type is a HARD error, never a plausible wrong hash. Humble keeps its
/// `TypeHashNotSupported` sentinel.
fn c_message_type_hash(
    edition: RosEdition,
    package: &str,
    name: &str,
    msg: &rosidl_parser::Message,
    resolve: &dyn Fn(&str) -> Option<rosidl_parser::Message>,
) -> Result<String> {
    if !edition.uses_type_hash() {
        return Ok(edition.type_hash().to_string());
    }
    let fqn = format!("{package}/msg/{name}");
    rosidl_codegen::ResolvedMessage::resolve(fqn.as_str(), msg, |f| resolve(f))
        .map(|r| r.type_hash)
        .map_err(|e| eyre!("RIHS01 type-hash computation failed for {fqn} ({edition:?}): {e}"))
}

/// Issue 1909 — the SERVICE's own REP-2011 hash, the one a service is keyed
/// on (`rmw_zenoh` and nano-ros's `ServiceInfo` both). The C type support's
/// `.type_hash` and the C++ `Svc::Request::TYPE_HASH` — which is what
/// `nros::Node::create_service`/`create_client` hand the runtime — carry it.
fn c_service_type_hash(
    edition: RosEdition,
    package: &str,
    name: &str,
    srv: &rosidl_parser::Service,
    resolve: &dyn Fn(&str) -> Option<rosidl_parser::Message>,
) -> Result<String> {
    if !edition.uses_type_hash() {
        return Ok(edition.type_hash().to_string());
    }
    rosidl_codegen::ResolvedService::resolve(package, name, srv, |f| resolve(f))
        .map(|r| r.type_hash)
        .map_err(|e| eyre!("RIHS01 {package}/srv/{name} ({edition:?}): {e}"))
}

/// Issue 1913 — every hash an ACTION carries: the action's own, each part's, and
/// the one each of its five endpoints is keyed on (`ResolvedAction`, the Rust
/// generator's computation). Humble gets the sentinel everywhere.
fn c_action_type_hashes(
    edition: RosEdition,
    package: &str,
    name: &str,
    action: &rosidl_parser::Action,
    resolve: &dyn Fn(&str) -> Option<rosidl_parser::Message>,
) -> Result<rosidl_codegen::rihs::ActionTypeHashes> {
    if !edition.uses_type_hash() {
        return Ok(rosidl_codegen::rihs::ActionTypeHashes::uniform(
            edition.type_hash(),
        ));
    }
    rosidl_codegen::ResolvedAction::resolve(package, name, action, |f| resolve(f))
        .map(|r| r.hashes)
        .map_err(|e| eyre!("RIHS01 {package}/action/{name} ({edition:?}): {e}"))
}

/// phase-403 W6 — write the derived-bound inventory beside the generated code.
///
/// Two files, one model (`rosidl_codegen::bounds`): the JSON is the artifact,
/// the `.cmake` is its projection for the CMake/Kconfig lane — the same shape
/// `nros codegen resolve-deps --output-cmake` already hands CMake.
///
/// Written UNCONDITIONALLY, even for a package with no message types, because
/// `nros_generate_interfaces()` lists both paths as `add_custom_command` outputs
/// and ninja fails a build whose declared output was not created.
fn write_bound_inventory(
    output_dir: &Path,
    inventory: &rosidl_codegen::BoundInventory,
) -> Result<()> {
    // phase-403 W7b (issue 0961) -- a stated `max_serialized` budget is checked
    // once per package, here, because this is the one point every driver reaches
    // after recording every type. Checking per message would report one
    // violation per build and make fixing a config a rebuild loop; this names
    // every type that blew its budget, with the nesting chain that did it.
    // No type states a budget by default, so this is inert for every existing
    // config.
    inventory.check_budgets().map_err(|e| eyre!("{e}"))?;
    write_if_changed(
        output_dir.join(rosidl_codegen::INVENTORY_JSON_NAME),
        inventory.to_json(),
    )?;
    write_if_changed(
        output_dir.join(rosidl_codegen::INVENTORY_CMAKE_NAME),
        inventory.to_cmake(),
    )?;
    Ok(())
}

/// Parse `--rename old=new` argument.
pub fn parse_rename(s: &str) -> Result<(String, String), String> {
    let parts: Vec<&str> = s.splitn(2, '=').collect();
    if parts.len() != 2 {
        return Err(format!("expected format: old_pkg=new_crate_name, got: {s}"));
    }
    Ok((parts[0].to_string(), parts[1].to_string()))
}

/// Configuration for generating bindings from package.xml
#[derive(Debug, Clone)]
pub struct GenerateConfig {
    /// Path to package.xml
    pub manifest_path: PathBuf,
    /// Output directory for generated bindings
    pub output_dir: PathBuf,
    /// Generate .cargo/config.toml with [patch.crates-io] entries
    pub generate_config: bool,
    /// Path to nros crates directory (for config patches)
    pub nano_ros_path: Option<PathBuf>,
    /// Use nros git repository for config patches
    pub nano_ros_git: bool,
    /// Overwrite existing bindings
    pub force: bool,
    /// Enable verbose output
    pub verbose: bool,
    /// ROS 2 edition for type hash format ("humble" or "iron")
    pub ros_edition: String,
    /// Package name remap: old_pkg_name → new_crate_name.
    ///
    /// Renames the generated crate, its directory, cross-package `use` references,
    /// and Cargo.toml dependency names. Used by nano-ros to generate
    /// `nros-rcl-interfaces` instead of `rcl_interfaces`.
    pub renames: std::collections::HashMap<String, String>,
    /// Explicit `nros-codegen.toml` path (RFC-0033). When `None`, the config is
    /// discovered by walking up from the manifest directory. The explicit file,
    /// if any, wins over discovered ones.
    pub codegen_config: Option<PathBuf>,
    /// The interface search path dependencies resolve through, as
    /// [`GenerateCStandaloneConfig::interface_search_path`]: the workspace's
    /// list, which `nros generate` derives from the manifest's workspace.
    /// `None` reads `NROS_INTERFACE_SEARCH_PATH`.
    pub interface_search_path: Option<String>,
}

/// Configuration for binding generation (single package)
#[derive(Debug, Clone)]
pub struct BindgenConfig {
    /// ROS package name (e.g., "std_msgs")
    pub package_name: String,
    /// Optional direct path to package share directory (bypasses ament index)
    pub package_path: Option<PathBuf>,
    /// Output directory for generated bindings
    pub output_dir: PathBuf,
    /// Enable verbose output
    pub verbose: bool,
}

/// Configuration for ament installation (used by colcon integration)
#[derive(Debug, Clone)]
pub struct InstallConfig {
    /// Project root directory (where Cargo.toml is located)
    pub project_root: PathBuf,
    /// Install base directory (install/<package>/)
    pub install_base: PathBuf,
    /// Workspace build directory (where ros2_cargo_config.toml is located)
    pub build_base: PathBuf,
    /// Build profile: "debug" or "release"
    pub profile: String,
    /// Enable verbose output
    pub verbose: bool,
}

/// Configuration for C code generation (from JSON args file, for CMake)
#[derive(Debug, Clone)]
pub struct GenerateCConfig {
    /// Path to JSON arguments file
    pub args_file: PathBuf,
    /// Enable verbose output
    pub verbose: bool,
}

/// Configuration for C code generation from package.xml (standalone mode)
#[derive(Debug, Clone)]
pub struct GenerateCStandaloneConfig {
    /// Path to package.xml
    pub manifest_path: PathBuf,
    /// Output directory for generated C bindings
    pub output_dir: PathBuf,
    /// Overwrite existing bindings
    pub force: bool,
    /// Enable verbose output
    pub verbose: bool,
    /// ROS 2 edition for type hash format ("humble" or "iron")
    pub ros_edition: String,
    /// Explicit `nros-codegen.toml` path (RFC-0033); discovered from the
    /// manifest dir when `None`.
    pub codegen_config: Option<PathBuf>,
    /// The interface search path (`NROS_INTERFACE_SEARCH_PATH`'s spelling),
    /// for a caller that knows its workspace; `None` reads the environment.
    pub interface_search_path: Option<String>,
}

/// Configuration for C++ code generation
#[derive(Debug, Clone)]
pub struct GenerateCppConfig {
    /// Path to JSON arguments file
    pub args_file: PathBuf,
    /// Enable verbose output
    pub verbose: bool,
}

/// Parse a ROS edition string into a `RosEdition` enum value. Routes through the
/// single `RosEdition::parse` SSoT (humble | iron | jazzy — rolling is
/// unsupported) so a new edition is added in one place, not here.
fn parse_ros_edition(s: &str) -> Result<RosEdition> {
    RosEdition::parse(s)
        .ok_or_else(|| eyre!("Unknown ROS edition '{s}'. Expected 'humble' | 'iron' | 'jazzy'."))
}

/// Generate bindings from package.xml dependencies.
///
/// This is the main entry point for standalone usage. It:
/// 1. Parses package.xml to find dependencies
/// 2. Resolves transitive dependencies via ament index
/// 3. Filters to interface packages (those with msg/srv/action)
/// 4. Generates nros bindings for each
/// 5. Optionally generates .cargo/config.toml
pub fn generate_from_package_xml(config: GenerateConfig) -> Result<()> {
    use package_xml::PackageXml;

    let edition = parse_ros_edition(&config.ros_edition)?;

    // Parse package.xml
    let pkg_xml = PackageXml::parse(&config.manifest_path)?;

    // Per-field capacity config (RFC-0033): discover `nros-codegen.toml` by
    // walking up from the manifest directory; an explicit --codegen-config wins.
    let manifest_dir = config
        .manifest_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let resolver = rosidl_codegen::CapacityResolver::resolve_for(
        config.codegen_config.as_deref(),
        manifest_dir,
        None,
    )?;

    if config.verbose {
        println!("Package: {} v{}", pkg_xml.name, pkg_xml.version);
        println!(
            "Dependencies from package.xml: {:?}",
            pkg_xml.all_dependencies()
        );
    }

    // Load ament index (with bundled interface fallback), over the
    // workspace's search list when the caller derived one (#6454).
    let index = match &config.interface_search_path {
        Some(p) => load_index_with_search_path(Some(p), config.verbose)?,
        None => load_index_with_fallback(config.verbose)?,
    };

    // Resolve all dependencies (including transitive); report what resolves
    // nowhere (#6454).
    let resolved = resolve_dependencies(
        &index,
        pkg_xml.all_dependencies(),
        &config.manifest_path,
        config.verbose,
    );
    let all_deps = resolved.all;

    if config.verbose {
        println!("Resolved {} total dependencies", all_deps.len());
    }

    // Filter to interface packages only
    let interface_packages = filter_interface_packages(&index, &all_deps, config.verbose)?;
    check_unresolved(
        &index,
        &interface_packages,
        &resolved.unresolved,
        config.interface_search_path.as_deref(),
    )?;
    check_cycles(&interface_packages, config.interface_search_path.as_deref())?;

    if interface_packages.is_empty() {
        println!("No interface packages found in dependencies");
        return Ok(());
    }

    println!(
        "Generating bindings for {} interface packages...",
        interface_packages.len()
    );

    // Create output directory
    std::fs::create_dir_all(&config.output_dir)?;

    // Generate bindings for each interface package
    let mut generated_packages = Vec::new();
    for (pkg_name, package) in &interface_packages {
        let pkg_output = config.output_dir.join(pkg_name);

        if config.verbose {
            if pkg_output.exists() && !config.force {
                println!("  Refreshing {} (reuses unchanged files)", pkg_name);
            } else {
                println!("  Generating {}...", pkg_name);
            }
        }

        // Cross-package `.msg` resolver for the REP-2011 type hash (Iron+);
        // same-package nested types resolve inside generate_package.
        let msg_resolve = |fqn: &str| -> Option<rosidl_parser::Message> {
            let mut parts = fqn.split('/');
            let pkg = parts.next()?;
            let name = parts.next_back()?;
            index.packages().get(pkg)?.load_message(name).ok()
        };
        let result = rosidl_bindgen::generator::generate_package(
            package,
            &config.output_dir,
            edition,
            &resolver,
            &msg_resolve,
        )
        .map_err(|e| unreadable::explain(pkg_name, e))?;

        println!(
            "  ✓ {} ({} messages, {} services, {} actions)",
            pkg_name, result.message_count, result.service_count, result.action_count
        );

        // Phase 212.K.7.1 — msg crates are RMW-agnostic. The K.4
        // per-msg-crate cyclonedds descriptor emit (+ Cargo `cyclonedds`
        // feature + build.rs) was removed; cyclonedds type registration
        // now happens at runtime inside `nros-rmw-cyclonedds` via the
        // `nros-serdes` schema API (K.7.3) + descriptor builder
        // (K.7.4). The standalone `nros codegen cyclonedds-descriptors`
        // verb still emits host-side descriptor C for app-side use.

        generated_packages.push(pkg_name.clone());
    }

    // Apply package renames (e.g., rcl_interfaces → nros-rcl-interfaces)
    if !config.renames.is_empty() {
        apply_package_renames(&config.output_dir, &config.renames, config.verbose)?;
    }

    // Generate .cargo/config.toml if requested
    if config.generate_config {
        generate_cargo_config(
            &config.output_dir,
            &generated_packages,
            config.nano_ros_path.as_deref(),
            config.nano_ros_git,
            config.verbose,
        )?;
    }

    println!(
        "✓ Generated bindings for {} packages in {}",
        generated_packages.len(),
        config.output_dir.display()
    );

    Ok(())
}

/// Apply package renames to generated output.
///
/// For each `old_name → new_name` mapping:
/// 1. Rename the output directory (`old_name/` → `new_name/`)
/// 2. Update `[package] name` in Cargo.toml
/// 3. Update cross-package dependency names in Cargo.toml
/// 4. Update `use old_name::` references in Rust source files
/// 5. Update `std` feature propagation in Cargo.toml
/// 6. Recompute `links` from the crate name that actually ships
///
/// # Why `links` is rewritten HERE and not at the emitter (issue 1455)
///
/// `links` is the THIRD identity axis a `path` dep resolves on (RFC-0067 §D4),
/// beside the name and the version, and it is global to the dependency graph.
/// The emitter writes `links_key(<ament package>)` under the assumption that a
/// generated crate is named after its ament package — true until a rename, and
/// the committed core set is ALL renames. So
/// `nros-builtin-interfaces-clock` shipped with the ament value
/// `nros_msgs_builtin_interfaces`, and a consumer's own unrenamed
/// `builtin_interfaces` carries it too: cargo refuses the graph at RESOLVE
/// time, which takes every cargo command in that leaf.
///
/// This function is the ONE place that knows what a generated crate is finally
/// called — it owns the directory name, the `[package] name`, every sibling dep
/// key and every `use` path. Teaching the emitter the rename map instead would
/// put "what does this crate ship as" in two places, which is the shape
/// CLAUDE.md warns about; the FORMULA stays in one place either way, because
/// the value is recomputed with the emitter's own
/// [`rosidl_codegen::BoundInventory::links_key`] rather than text-substituted.
fn apply_package_renames(
    output_dir: &Path,
    renames: &std::collections::HashMap<String, String>,
    verbose: bool,
) -> Result<()> {
    use std::fs;

    // Build reverse lookup: old_crate_ident → new_crate_ident (for `use` statements)
    let ident_renames: std::collections::HashMap<String, String> = renames
        .iter()
        .map(|(old, new)| (old.replace('-', "_"), new.replace('-', "_")))
        .collect();

    // Phase 1: Rename directories
    for (old_name, new_name) in renames {
        let old_dir = output_dir.join(old_name);
        let new_dir = output_dir.join(new_name);
        if old_dir.exists() && old_dir != new_dir {
            if new_dir.exists() {
                fs::remove_dir_all(&new_dir)?;
            }
            fs::rename(&old_dir, &new_dir)?;
            if verbose {
                println!("  Renamed {} → {}", old_name, new_name);
            }
        }
    }

    // Phase 2: Fix Cargo.toml files and Rust source in all renamed packages
    for new_name in renames.values() {
        let pkg_dir = output_dir.join(new_name);
        if !pkg_dir.exists() {
            continue;
        }

        // Fix Cargo.toml
        let cargo_path = pkg_dir.join("Cargo.toml");
        if cargo_path.exists() {
            let mut content = fs::read_to_string(&cargo_path)?;

            // Replace package name
            for (old_name, new_name) in renames {
                // [package] name
                content = content.replace(
                    &format!("name = \"{}\"", old_name),
                    &format!("name = \"{}\"", new_name),
                );
                // [dependencies] and [features] references
                content = content.replace(
                    &format!("{} = {{ path", old_name),
                    &format!("{} = {{ path", new_name),
                );
                content = content.replace(
                    &format!("\"../{}\",", old_name),
                    &format!("\"../{}\",", new_name),
                );
                content = content.replace(
                    &format!("\"../{}\"", old_name),
                    &format!("\"../{}\"", new_name),
                );
                // std feature propagation
                content =
                    content.replace(&format!("{}/std", old_name), &format!("{}/std", new_name));
            }

            // Issue 1455 — `links` follows the crate NAME, not the ament
            // package. Recomputed, never substituted: `links_key` normalises
            // `-`/`.`/`/` to `_`, so a textual old→new swap misses every rename
            // whose old name is not spelled the same way in the key.
            content = rewrite_package_links(
                &content,
                &rosidl_codegen::BoundInventory::links_key(new_name),
            );

            write_if_changed(&cargo_path, content)?;
        }

        // Fix Rust source files: replace `old_ident::` with `new_ident::`
        let src_dir = pkg_dir.join("src"); // source-root: package-src
        if src_dir.exists() {
            fix_rust_idents_recursive(&src_dir, &ident_renames)?;
        }
    }

    Ok(())
}

/// Replace the `[package] links` VALUE in a generated manifest, if it has one.
///
/// A no-op on a manifest with no `links` key: this rewrites, it never adds. The
/// emitter is the only producer of that line, and a pre-phase-403 generated
/// tree that predates it has no bounds `build.rs` for the channel to carry
/// anything from — giving it a `links` here would claim a channel that emits
/// nothing while still consuming the graph-global name.
///
/// Scoped to the `[package]` table. `links` is meaningless anywhere else in a
/// manifest, but a `[dependencies]` key could legitimately be named `links`,
/// and a whole-file line scan would rewrite it into nonsense.
fn rewrite_package_links(content: &str, links: &str) -> String {
    let mut out = String::with_capacity(content.len() + links.len());
    // The emitter writes `[package]` first, so the implicit table before any
    // header is not `[package]` — but treat a manifest with no header at all as
    // out of scope rather than guessing.
    let mut in_package = false;
    for line in content.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            out.push_str(line);
            continue;
        }
        if in_package {
            if let Some(rest) = trimmed.strip_prefix("links") {
                if rest.trim_start().starts_with('=') {
                    out.push_str(&format!("links = \"{links}\""));
                    if line.ends_with('\n') {
                        out.push('\n');
                    }
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    out
}

/// Recursively fix Rust identifier references in .rs files.
///
/// Only replaces occurrences outside of string literals, so that
/// `RosMessage::TYPE_NAME` / `RosService::SERVICE_NAME` constants — which
/// must use the original ROS package name for DDS wire compatibility — are
/// left untouched when the Rust crate is renamed (e.g. `rcl_interfaces` →
/// `nros_rcl_interfaces`).
fn fix_rust_idents_recursive(
    dir: &Path,
    ident_renames: &std::collections::HashMap<String, String>,
) -> Result<()> {
    use std::fs;

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            fix_rust_idents_recursive(&path, ident_renames)?;
        } else if matches!(
            // "Is this a Rust source?" is `of_source`'s question — the one
            // extension table (phase-469), not a local `== Some("rs")`.
            nros_lang::Language::of_source(&path.to_string_lossy()),
            Ok(nros_lang::SourceVerdict::Decides(nros_lang::Language::Rust))
        ) {
            let mut content = fs::read_to_string(&path)?;
            let mut changed = false;

            for (old_ident, new_ident) in ident_renames {
                let old_ref = format!("{}::", old_ident);
                let new_ref = format!("{}::", new_ident);
                if content.contains(&old_ref) {
                    content = replace_outside_strings(&content, &old_ref, &new_ref);
                    changed = true;
                }
            }

            if changed {
                write_if_changed(&path, content)?;
            }
        }
    }
    Ok(())
}

/// Replace all occurrences of `old` with `new` in `src`, skipping content
/// inside double-quoted string literals.
///
/// This ensures that DDS `TYPE_NAME` / `SERVICE_NAME` string constants are not
/// affected by crate renames while Rust `use` paths and identifiers are.
///
/// # Copy whole CHARACTERS, never `bytes[i] as char`
///
/// The scan is byte-indexed (the literal-tracking sentinels are all ASCII), but
/// the copy must not be: `bytes[i] as char` is a latin-1 DECODE of one byte, and
/// pushing it back into a `String` re-encodes it as UTF-8. Every non-ASCII byte
/// therefore grows into two, once per pass: an em dash `—` (`e2 80 94`) came out
/// as `c3 a2 c2 80 c2 94`, and a file matching two renames got two passes and
/// came out as `c3 83 c2 a2 c3 82 c2 80 c3 82 c2 94`. Since every `--rename` run
/// funnels the generated sources through here, that mangled the comment banners
/// of every committed interface tree. (The mojibake is spelled in hex on purpose
/// — writing it out would make this file a hit in the sweep that finds it.)
/// Slicing the source instead keeps the bytes intact.
fn replace_outside_strings(src: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let old_bytes = old.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    let mut in_char = false;

    // Copy the whole UTF-8 character that starts at `at`, and report how many
    // bytes it took. `at` is always on a char boundary: every advance below
    // moves by a full character, or by a run of ASCII bytes.
    fn copy_char(src: &str, at: usize, out: &mut String) -> usize {
        let ch = src[at..]
            .chars()
            .next()
            .expect("byte index is on a char boundary");
        out.push(ch);
        ch.len_utf8()
    }

    while i < bytes.len() {
        // Handle escape sequences inside strings/chars
        if (in_string || in_char) && bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += copy_char(src, i, &mut out);
            i += copy_char(src, i, &mut out);
            continue;
        }
        // Toggle string literal tracking
        if !in_char && bytes[i] == b'"' {
            in_string = !in_string;
            out.push('"');
            i += 1;
            continue;
        }
        // Toggle char literal tracking
        if !in_string && bytes[i] == b'\'' {
            in_char = !in_char;
            out.push('\'');
            i += 1;
            continue;
        }
        // Only substitute outside of string/char literals
        if !in_string && !in_char && bytes[i..].starts_with(old_bytes) {
            out.push_str(new);
            i += old_bytes.len();
        } else {
            i += copy_char(src, i, &mut out);
        }
    }
    out
}

/// Get the path to bundled interface files.
///
/// Searches for the `interfaces/` directory relative to the cargo-nano-ros
/// crate manifest, then falls back to checking relative to the binary location.
fn bundled_interfaces_dir() -> Option<PathBuf> {
    // Try relative to CARGO_MANIFEST_DIR (works during cargo build).
    // cargo-nano-ros lives at packages/cli/cargo-nano-ros; the bundled share
    // dirs at packages/cli/interfaces/. Gate on std_msgs so a sibling
    // `interfaces/` dir of some other layout can't shadow it.
    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let dir = PathBuf::from(manifest_dir)
            .parent()
            .map(|p| p.join(BUNDLED_INTERFACES_DIR));
        if let Some(ref d) = dir
            && d.join("std_msgs").is_dir()
        {
            return dir;
        }
    }

    // Try relative to the running binary
    if let Ok(exe) = std::env::current_exe() {
        // Walk up from binary to find the interfaces directory. The nros
        // binary lives at packages/cli/target/{release,debug}/nros; the
        // bundled share dirs live at packages/cli/interfaces/ (post
        // codegen-submodule retirement). Require the std_msgs share dir so
        // a stray `interfaces/` dir elsewhere on the walk can't match.
        let mut path = exe.as_path();
        for _ in 0..6 {
            if let Some(parent) = path.parent() {
                let candidate = parent.join(BUNDLED_INTERFACES_DIR);
                if candidate.join("std_msgs").is_dir() {
                    return Some(candidate);
                }
                // Retired layout: packages/codegen/interfaces/
                let candidate = parent.join("packages/codegen").join(BUNDLED_INTERFACES_DIR);
                if candidate.exists() {
                    return Some(candidate);
                }
                // Legacy layout: colcon-nano-ros/interfaces/
                let candidate = parent.join("colcon-nano-ros").join(BUNDLED_INTERFACES_DIR);
                if candidate.exists() {
                    return Some(candidate);
                }
                path = parent;
            }
        }
    }

    // phase-447 A1/A2 — and LAST, this toolchain's own shipped SDK root.
    //
    // The walk above starts at the binary and expects it to sit inside a
    // checkout (`packages/cli/target/{release,debug}/nros`). An INSTALLED
    // binary is at `<prefix>/bin/nros`, so every ancestor it visits is a store
    // directory and the walk answers `None` — which means a scaffolded project
    // depending on `std_msgs`, as the shipped C++ workspace template does,
    // could not resolve it on a machine with no checkout.
    //
    // Same rung, same reason and same LAST placement as
    // `orchestration::nano_ros_root`: reached only when the checkout arms found
    // nothing, so a contributor's resolution is untouched.
    let dir = nros_launcher::checkout::shipped_sdk_root()?
        .join("packages/cli")
        .join(BUNDLED_INTERFACES_DIR);
    dir.join("std_msgs").is_dir().then_some(dir)
}

/// The bundled msg packages this toolchain ships, by the name a `package.xml`
/// declares (`std_msgs`, `builtin_interfaces`, …).
///
/// Issue 1304 — `nros build`'s `<depend>` preflight needs the same answer
/// `load_index_with_fallback` gives codegen, without loading 150 KB of
/// interface files to get it. It asks THIS rather than re-deriving the
/// directory: the locator below is where the checkout arms and the shipped
/// SDK-root arm live, and a second walk is how the sizes-header mirror got
/// fixed five times.
///
/// Empty when no rung answers, which reads as "not a bundled package" — never
/// as an error, because a workspace that names none is the common case.
#[must_use]
pub fn bundled_interface_packages() -> std::collections::BTreeSet<String> {
    let Some(dir) = bundled_interfaces_dir() else {
        return std::collections::BTreeSet::new();
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return std::collections::BTreeSet::new();
    };
    rd.flatten()
        .filter(|e| e.path().is_dir() && e.path().join("package.xml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Load the ament index, merging bundled interfaces as fallback.
///
/// If a ROS 2 environment is sourced, the ament index takes precedence.
/// Bundled interfaces (std_msgs, builtin_interfaces) fill in any gaps.
/// Public: `nros sync` (nros-cli-core) resolves external msg deps through
/// this too, so a host without ROS 2 still generates std_msgs (#204).
pub fn load_index_with_fallback(verbose: bool) -> Result<AmentIndex> {
    // search-path-edge: the codegen subprocess's form; its environment is the
    // merged path CMake forwards. A caller that knows its workspace passes the
    // path ([`load_index_with_search_path`]).
    let search_path = std::env::var("NROS_INTERFACE_SEARCH_PATH").ok();
    load_index_with_search_path(search_path.as_deref(), verbose)
}

/// [`load_index_with_fallback`] with the interface search path an ARGUMENT
/// (phase-530 W1, Ruling R45): `nros configure` derives it per project and
/// hands it here, so a process configuring two projects never reads the
/// other's path from the environment. `None` is no workspace layer.
pub fn load_index_with_search_path(search_path: Option<&str>, verbose: bool) -> Result<AmentIndex> {
    use interface_paths::{Origin, interface_paths_of};
    // The one list, in its order; the first entry that has a package decides
    // (`AmentIndex::merge` keeps what is already there).
    let mut index = AmentIndex::from_path_string("")?;
    for entry in interface_paths_of(search_path) {
        let one = match entry.origin {
            Origin::Ament => match entry.dir.parent().and_then(Path::to_str) {
                Some(prefix) => AmentIndex::from_path_string(prefix),
                None => continue,
            },
            _ => AmentIndex::from_directory(&entry.dir),
        };
        match one {
            Ok(one) => {
                if verbose && one.package_count() > 0 {
                    println!(
                        "Loaded {} interface package(s) from {} ({})",
                        one.package_count(),
                        entry.dir.display(),
                        entry.origin.reason()
                    );
                }
                index.merge(one);
            }
            Err(e) => {
                if verbose {
                    eprintln!("Warning: failed to scan {}: {e}", entry.dir.display());
                }
            }
        }
    }
    Ok(index)
}

/// A ROS build-tool or client-library package: `ament_*`, `rcl*` (`rclcpp`,
/// `rclc`), `rcutils`, `rcpputils`, `rmw_*`, `rosidl_*`, `launch*`, `catkin`. Never an interface
/// package, and on a host without ROS never on the search path, so a lookup
/// that misses one says nothing about the user's workspace. The one rule
/// (`nros sync`'s managed dependencies and `nros generate`'s unresolved report
/// both ask it).
pub fn is_ros_meta_pkg(name: &str) -> bool {
    name.starts_with("rosidl")
        || name.starts_with("ament")
        || name == "rclcpp"
        || name == "rclpy"
        || name.starts_with("rcl")
        || name == "rcutils"
        || name == "rcpputils"
        || name.starts_with("rmw")
        || name.starts_with("launch")
        || name == "catkin"
}

/// Resolve transitive dependencies
fn resolve_transitive_dependencies(
    index: &AmentIndex,
    initial: &HashSet<String>,
    verbose: bool,
) -> Result<HashSet<String>> {
    Ok(resolve_dependencies(index, initial, Path::new("package.xml"), verbose).all)
}

/// What [`resolve_dependencies`] found.
struct ResolvedDeps {
    /// Every package reached, resolved or not.
    all: HashSet<String>,
    /// Each dependency the index has no package for, with the `package.xml`
    /// that declares it (the first one reached).
    unresolved: std::collections::BTreeMap<String, PathBuf>,
}

/// The transitive closure of `initial` (declared by `manifest`) over `index`,
/// and the dependencies that resolve nowhere.
fn resolve_dependencies(
    index: &AmentIndex,
    initial: &HashSet<String>,
    manifest: &Path,
    verbose: bool,
) -> ResolvedDeps {
    let mut all_deps = HashSet::new();
    let mut unresolved = std::collections::BTreeMap::new();
    let mut queue: Vec<(String, PathBuf)> = initial
        .iter()
        .map(|d| (d.clone(), manifest.to_path_buf()))
        .collect();
    queue.sort();
    let mut visited = HashSet::new();

    while let Some((pkg_name, declarer)) = queue.pop() {
        if visited.contains(&pkg_name) {
            continue;
        }
        visited.insert(pkg_name.clone());
        all_deps.insert(pkg_name.clone());

        // Try to find package in ament index
        if let Some(package) = index.find_package(&pkg_name) {
            // Get dependencies from package.xml in share directory
            let pkg_xml_path = package.share_dir.join("package.xml");
            if pkg_xml_path.exists()
                && let Ok(pkg_xml) = package_xml::PackageXml::parse(&pkg_xml_path)
            {
                let mut deps: Vec<&String> = pkg_xml.all_dependencies().iter().collect();
                deps.sort();
                for dep in deps {
                    if !visited.contains(dep) {
                        queue.push((dep.clone(), pkg_xml_path.clone()));
                    }
                }
            }
        } else {
            if verbose {
                eprintln!("  Warning: {} not found in ament index", pkg_name);
            }
            unresolved.insert(pkg_name, declarer);
        }
    }

    ResolvedDeps {
        all: all_deps,
        unresolved,
    }
}

/// Every field of the packages to generate whose type lives in a package that
/// resolved nowhere: `"<pkg>/<kind>/<Name>.<field>: <dep>/<Type>"`, sorted.
/// Such a binding cannot be generated (#6454): the nested type is what is
/// missing, so the caller refuses rather than emitting code that names it.
fn fields_of_unresolved_types(
    interface_packages: &[(String, Package)],
    unresolved: &std::collections::BTreeMap<String, PathBuf>,
) -> Vec<String> {
    use rosidl_parser::FieldType;
    fn package_of(ft: &FieldType) -> Option<(&str, &str)> {
        match ft {
            FieldType::NamespacedType {
                package: Some(p),
                name,
            } => Some((p.as_str(), name.as_str())),
            FieldType::Array { element_type, .. }
            | FieldType::Sequence { element_type }
            | FieldType::BoundedSequence { element_type, .. } => package_of(element_type),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut check = |pkg: &str, what: String, msg: &rosidl_parser::Message| {
        for f in &msg.fields {
            if let Some((dep, ty)) = package_of(&f.field_type)
                && dep != pkg
                && unresolved.contains_key(dep)
            {
                out.push(format!("{what}.{}: {dep}/{ty}", f.name));
            }
        }
    };
    for (pkg, package) in interface_packages {
        for name in package.message_names() {
            if let Ok(m) = package.load_message(&name) {
                check(pkg, format!("{pkg}/msg/{name}"), &m);
            }
        }
        for name in package.service_names() {
            if let Ok(s) = package.load_service(&name) {
                check(pkg, format!("{pkg}/srv/{name}_Request"), &s.request);
                check(pkg, format!("{pkg}/srv/{name}_Response"), &s.response);
            }
        }
        for name in package.action_names() {
            if let Ok(a) = package.load_action(&name) {
                check(pkg, format!("{pkg}/action/{name}_Goal"), &a.spec.goal);
                check(pkg, format!("{pkg}/action/{name}_Result"), &a.spec.result);
                check(
                    pkg,
                    format!("{pkg}/action/{name}_Feedback"),
                    &a.spec.feedback,
                );
            }
        }
    }
    out.sort();
    out
}

/// [`unresolved_report`] for the dependencies no type to generate uses, and,
/// when a type to generate nests a type from a package that resolved nowhere,
/// the refusal: `NROS-0044` for each such package (RFC-0152 D6, GitHub
/// #6336), then the fields that use it.
///
/// A dependency the index found and did not index is not "not found": it
/// lists no interfaces (an ordinary dependency, silent unless a type uses it),
/// or its interface list could not be read (warned, and refused when used).
fn check_unresolved(
    index: &AmentIndex,
    interface_packages: &[(String, Package)],
    unresolved: &std::collections::BTreeMap<String, PathBuf>,
    search_path: Option<&str>,
) -> Result<()> {
    let fields = fields_of_unresolved_types(interface_packages, unresolved);
    let used: std::collections::BTreeSet<&str> = fields
        .iter()
        .filter_map(|f| f.rsplit_once(": ").and_then(|(_, t)| t.split('/').next()))
        .collect();
    let (needed, unused): (
        std::collections::BTreeMap<_, _>,
        std::collections::BTreeMap<_, _>,
    ) = unresolved
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .partition(|(name, _)| used.contains(name.as_str()));
    let (skipped_unused, unused): (std::collections::BTreeMap<_, _>, _) = unused
        .into_iter()
        .partition(|(name, _)| index.skipped(name).is_some());
    if let Some(r) = unresolved_report(&unused, search_path) {
        eprint!("{r}");
    }
    for (name, declarer) in &skipped_unused {
        if let Some(rosidl_bindgen::ament::Skipped::Unreadable(dir, said)) = index.skipped(name) {
            eprintln!(
                "warning: the interface list of `{name}` (wanted by {}) could not be read, so no \
                 bindings were generated for it: {}\n  {}",
                declarer.display(),
                dir.display(),
                said.lines().next().unwrap_or_default()
            );
        }
    }
    if needed.is_empty() {
        return Ok(());
    }
    let searched = searched_list(search_path);
    let refusals: Vec<String> = needed
        .iter()
        .map(|(name, declarer)| {
            unreadable::Unreadable {
                package: name.clone(),
                wanted_by: Some((unreadable::wanting_package(declarer), declarer.clone())),
                reason: index
                    .skipped(name)
                    .map_or(unreadable::Reason::NotFound, unreadable::Reason::of_skipped),
                searched: searched.clone(),
            }
            .render()
        })
        .collect();
    Err(eyre!(
        "{}\n{} field(s) use a type from a package that resolved nowhere, so their bindings \
         cannot be generated:\n  {}",
        refusals.join("\n"),
        fields.len(),
        fields.join("\n  "),
    ))
}

/// The search list a generation used: `search_path`, else the exported one
/// (what the index read with no list passed, `load_index_with_fallback`).
fn searched_list(search_path: Option<&str>) -> Vec<interface_paths::InterfacePath> {
    // search-path-edge: the same variable the index read.
    let exported = std::env::var("NROS_INTERFACE_SEARCH_PATH").ok();
    interface_paths::interface_paths_of(search_path.or(exported.as_deref()))
}

// GitHub #6336 -- RFC-0152 D6 reason 6.
/// Refuse a cycle among the packages to generate: NROS-0044 naming the field
/// of each package that names the next.
fn check_cycles(interface_packages: &[(String, Package)], search_path: Option<&str>) -> Result<()> {
    let by_name: std::collections::BTreeMap<&str, &Package> = interface_packages
        .iter()
        .map(|(n, p)| (n.as_str(), p))
        .collect();
    let roots: Vec<String> = by_name.keys().map(|n| (*n).to_owned()).collect();
    let found = cycle::find(&roots, |p| {
        by_name
            .get(p)
            .map(|pkg| cycle::uses(p, &cycle::package_messages(p, pkg)))
    });
    match found {
        Some(steps) => Err(unreadable::cycle(
            steps,
            |p| by_name.get(p).map(|pkg| pkg.share_dir.join("package.xml")),
            searched_list(search_path),
        )),
        None => Ok(()),
    }
}

// GitHub #6336 -- RFC-0152 D6 reason 6, on the CMake and west roads.
/// Refuse a cycle through the package an args file generates: its own files,
/// then each package they name, over the search list.
fn check_args_cycle(args: &GenerateCArgs, search_path: Option<&str>) -> Result<()> {
    let own = args.package_name.as_str();
    let mut own_messages = Vec::new();
    for file in &args.interface_files {
        if let Ok((name, interface)) = rosidl_parser::load_interface_file(file) {
            own_messages.extend(cycle::interface_messages(own, &name, interface));
        }
    }
    let index = interface_index_for(search_path);
    let found = cycle::find(&[own.to_owned()], |p| {
        if p == own {
            return Some(cycle::uses(own, &own_messages));
        }
        let pkg = index?.find_package(p)?;
        Some(cycle::uses(p, &cycle::package_messages(p, pkg)))
    });
    match found {
        Some(steps) => Err(unreadable::cycle(
            steps,
            |p| {
                if p == own {
                    args.interface_files
                        .first()
                        .and_then(|f| cycle::package_xml_above(f))
                } else {
                    index?
                        .find_package(p)
                        .map(|pkg| pkg.share_dir.join("package.xml"))
                }
            },
            searched_list(search_path),
        )),
        None => Ok(()),
    }
}

/// The report a direct `nros generate` prints for dependencies that resolve
/// nowhere (#6454): each by name, with the `package.xml` that declares it,
/// then the search list and the remedy. ROS build-tool and client-library
/// packages ([`is_ros_meta_pkg`]) are counted in one line, not listed: on a
/// host without ROS they miss on every run and carry no interfaces. `None`
/// when nothing is missing.
fn unresolved_report(
    unresolved: &std::collections::BTreeMap<String, PathBuf>,
    search_path: Option<&str>,
) -> Option<String> {
    let (meta, named): (Vec<_>, Vec<_>) = unresolved
        .iter()
        .partition(|(name, _)| is_ros_meta_pkg(name));
    if named.is_empty() && meta.is_empty() {
        return None;
    }
    let mut out = String::new();
    if !named.is_empty() {
        let width = named.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
        out.push_str(&format!(
            "warning: {} dependenc{} resolved nowhere, so no bindings were generated for {}:\n",
            named.len(),
            if named.len() == 1 { "y" } else { "ies" },
            if named.len() == 1 { "it" } else { "them" },
        ));
        for (name, declarer) in &named {
            out.push_str(&format!(
                "  {name:<width$}  declared by {}\n",
                declarer.display()
            ));
        }
        out.push_str("  searched:\n");
        match search_path {
            Some(list) => {
                for root in list.split([':', ';']).filter(|s| !s.is_empty()) {
                    out.push_str(&format!("    {root}\n"));
                }
            }
            // With no list passed, the index read the exported one (its
            // edge, `load_index_with_fallback`); name it rather than read it.
            None => out.push_str("    the exported NROS_INTERFACE_SEARCH_PATH, if any\n"),
        }
        out.push_str(
            "    the ament environment (AMENT_PREFIX_PATH)\n    \
             nano-ros's bundled interface packages\n",
        );
        out.push_str(
            "  If one is a message package: source the underlay that provides it, or add \
             the directory holding it to `package_paths` in the workspace's nros.toml.\n",
        );
    }
    if !meta.is_empty() {
        let names: Vec<&str> = meta.iter().map(|(n, _)| n.as_str()).collect();
        out.push_str(&format!(
            "{}{} ROS build/runtime package{} not on the search path, which hold{} no interfaces ({})\n",
            if named.is_empty() { "" } else { "and " },
            meta.len(),
            if meta.len() == 1 { "" } else { "s" },
            if meta.len() == 1 { "s" } else { "" },
            names.join(", "),
        ));
    }
    Some(out)
}

/// Filter to only interface packages (those with msg/srv/action directories)
fn filter_interface_packages(
    index: &AmentIndex,
    packages: &HashSet<String>,
    verbose: bool,
) -> Result<Vec<(String, Package)>> {
    let mut interface_packages = Vec::new();

    for pkg_name in packages {
        index.refuse_ambiguous(pkg_name)?;
        if let Some(package) = index.find_package(pkg_name) {
            // #6218 — counted from the files the package really holds, at
            // whatever depth it groups them, not from three fixed folders.
            let i = &package.interfaces;
            let has_msg = !i.messages.is_empty() || !i.idl_messages.is_empty();
            let has_srv = !i.services.is_empty() || !i.idl_services.is_empty();
            let has_action = !i.actions.is_empty() || !i.idl_actions.is_empty();

            if has_msg || has_srv || has_action {
                interface_packages.push((pkg_name.clone(), package.clone()));
                if verbose {
                    println!(
                        "  Found interface package: {} (msg={}, srv={}, action={})",
                        pkg_name, has_msg, has_srv, has_action
                    );
                }
            }
        }
    }

    // Sort for deterministic output
    interface_packages.sort_by(|a, b| a.0.cmp(&b.0));

    Ok(interface_packages)
}

/// Generate .cargo/config.toml with patch entries using ConfigPatcher (TOML-aware, idempotent)
fn generate_cargo_config(
    output_dir: &Path,
    packages: &[String],
    nano_ros_path: Option<&Path>,
    nano_ros_git: bool,
    verbose: bool,
) -> Result<()> {
    let project_root = Path::new(".");
    let mut patcher = config_patcher::ConfigPatcher::new(project_root)?;

    // Add nros crate patches
    if let Some(crates_path) = nano_ros_path {
        // Path-based patches (for local development)
        patcher.add_patch("nros-core", &crates_path.join("nros-core"));
        patcher.add_patch("nros-serdes", &crates_path.join("nros-serdes"));
    } else if nano_ros_git {
        // Git-based patches (for external users)
        let git_url = "https://github.com/jerry73204/nano-ros";
        patcher.add_git_patch("nros-core", git_url);
        patcher.add_git_patch("nros-serdes", git_url);
    }

    // Add message package patches
    for pkg in packages {
        patcher.add_patch(pkg, &output_dir.join(pkg));
    }

    patcher.save()?;

    if verbose {
        let nano_count = if nano_ros_path.is_some() || nano_ros_git {
            2
        } else {
            0
        };
        println!(
            "Generated .cargo/config.toml with {} patch entries",
            packages.len() + nano_count
        );
    }

    Ok(())
}

/// Generate Rust bindings for a single ROS 2 interface package
pub fn generate_bindings(config: BindgenConfig) -> Result<()> {
    use rosidl_bindgen::generator;

    if config.verbose {
        eprintln!("Generating bindings for {}...", config.package_name);
    }

    // Get package either from path or ament index (with bundled fallback)
    let package = if let Some(share_path) = config.package_path {
        Package::from_share_dir(share_path)?
    } else {
        let index = load_index_with_fallback(config.verbose)?;
        index.refuse_ambiguous(&config.package_name)?;
        index
            .find_package(&config.package_name)
            .ok_or_else(|| {
                eyre!(
                    "Package '{}' not found in ament index or bundled interfaces",
                    config.package_name
                )
            })?
            .clone()
    };

    // Generate bindings using rosidl-bindgen library (default to Humble).
    // Single-package path (colcon convenience): discover nros-codegen.toml from
    // the output directory upward (RFC-0033). The workspace path
    // (`generate_from_package_xml`) discovers from the manifest directory.
    // `?`, not `unwrap_or_default()`: a config the resolver REFUSES (a retired
    // or unknown `mode`, a misplaced key) must stop generation, not be replaced
    // by built-in defaults that silently ignore every capacity the user wrote.
    let resolver = rosidl_codegen::CapacityResolver::discover(&config.output_dir, None)?;
    let result = generator::generate_package(
        &package,
        &config.output_dir,
        RosEdition::Humble,
        &resolver,
        &generator::no_cross_pkg_resolver,
    )
    .map_err(|e| unreadable::explain(&config.package_name, e))?;

    if config.verbose {
        eprintln!(
            "✓ Generated {} messages, {} services, {} actions for {}",
            result.message_count, result.service_count, result.action_count, config.package_name
        );
    }

    Ok(())
}

/// RFC-0104 D5 / issue 1780 — the [`Stamp`](rosidl_codegen::ament_stamp::Stamp)
/// an args-file generation is generated from NOW.
///
/// The package root is the directory holding the interface files' `msg/` /
/// `srv/` / `action/` — the share dir for an ament package, the source dir for a
/// workspace one. Its dependencies resolve through the same interface index
/// codegen resolves nested types through, so the closure fingerprinted is the
/// closure generated from. `None` for a package with no interface files.
fn args_ament_stamp(args: &GenerateCArgs) -> Result<Option<rosidl_codegen::ament_stamp::Stamp>> {
    args_ament_stamp_with(args, &caps_files_for_args(args), None)
}

/// [`args_ament_stamp`] for a generation whose capacity config and interface
/// search path are not the args file's own: the `package.xml` C++ road hands
/// [`generate_cpp_with`] the manifest dir's chain and the caller's search
/// path, and its record must name those, not the CMake road's.
fn args_ament_stamp_with(
    args: &GenerateCArgs,
    config_files: &[PathBuf],
    search_path: Option<&str>,
) -> Result<Option<rosidl_codegen::ament_stamp::Stamp>> {
    let Some(root) = args
        .interface_files
        .iter()
        .find_map(|f| f.parent()?.parent().map(std::path::Path::to_path_buf))
    else {
        return Ok(None);
    };
    package_ament_stamp(&args.package_name, &root, config_files, search_path).map(Some)
}

/// The stamp for package `name` rooted at `root`, its dependency closure
/// resolved through the shared interface index. Every C/C++ front door comes
/// through here, so the args-file road and the `package.xml` road record the
/// same thing for the same package.
fn package_ament_stamp(
    name: &str,
    root: &std::path::Path,
    config_files: &[PathBuf],
    search_path: Option<&str>,
) -> Result<rosidl_codegen::ament_stamp::Stamp> {
    let index = interface_index_for(search_path);
    let (own, own_root) = (name.to_string(), root.to_path_buf());
    let lookup = move |n: &str| {
        if n == own {
            Some(own_root.clone())
        } else {
            index
                .and_then(|i| i.find_package(n))
                .map(|p| p.share_dir.clone())
        }
    };
    rosidl_codegen::ament_stamp::Stamp::current(name, root, config_files, &lookup)
        .wrap_err_with(|| format!("fingerprint the ament inputs of {name}"))
}

/// Write `stamp` beside a generated package's output (RFC-0104 D5).
fn write_ament_record(
    stamp: &rosidl_codegen::ament_stamp::Stamp,
    output_dir: &std::path::Path,
) -> Result<()> {
    let path = rosidl_codegen::ament_stamp::Stamp::path_in(output_dir);
    stamp
        .write(&path)
        .wrap_err_with(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Record what this generation came from, beside its output (RFC-0104 D5).
fn record_ament_stamp(args: &GenerateCArgs) -> Result<()> {
    if let Some(stamp) = args_ament_stamp(args)? {
        write_ament_record(&stamp, &args.output_dir)?;
    }
    Ok(())
}

/// `nros codegen --args-file <f> --ament-witness <w>` — RFC-0104 D5, issue 1780.
///
/// Writes the CURRENT ament stamp of the args file's package to `witness`, only
/// when it changed. That turns a content comparison into the one thing a cmake
/// freshness predicate can read — an mtime — without trusting the inputs' own
/// mtimes, which `dpkg` sets to the `.deb`'s build time and an overlay that
/// starts to shadow a package does not move at all. Both cmake generators list
/// the witness as a codegen input, so a moved fingerprint is a newer input and
/// the package regenerates.
///
/// Returns a line naming what moved when the output's RECORD disagrees with the
/// inputs, for the configure log; `None` when it agrees, or when nothing was
/// generated yet.
pub fn write_ament_witness(
    args_file: &std::path::Path,
    witness: &std::path::Path,
) -> Result<Option<String>> {
    let args_content = std::fs::read_to_string(args_file)
        .wrap_err_with(|| format!("Failed to read args file: {}", args_file.display()))?;
    let args: GenerateCArgs = serde_json::from_str(&args_content)
        .wrap_err_with(|| format!("Failed to parse args file: {}", args_file.display()))?;
    let Some(stamp) = args_ament_stamp(&args)? else {
        return Ok(None);
    };
    stamp
        .write(witness)
        .wrap_err_with(|| format!("write {}", witness.display()))?;
    let record = rosidl_codegen::ament_stamp::Stamp::path_in(&args.output_dir);
    let f = stamp.freshness_against(&record);
    Ok(
        matches!(f, rosidl_codegen::ament_stamp::Freshness::Moved { .. })
            .then(|| format!("regenerating: {}", stamp.moved_reason(&f))),
    )
}

/// Arguments structure for C code generation (parsed from JSON)
#[derive(Debug, serde::Deserialize)]
struct GenerateCArgs {
    package_name: String,
    output_dir: PathBuf,
    interface_files: Vec<PathBuf>,
    #[serde(default)]
    dependencies: Vec<String>,
    /// ROS 2 edition for type hash format (defaults to "humble")
    #[serde(default = "default_ros_edition")]
    ros_edition: String,
    /// Explicit `nros-codegen.toml` path (CMake `CODEGEN_CONFIG`, RFC-0033).
    /// When absent, discovered by walking up from the output directory.
    #[serde(default)]
    codegen_config: Option<PathBuf>,
    /// The `nros-codegen.toml` files CMake discovered by walking up from the
    /// SOURCE directory of the package driving this generation, root-most
    /// first (issue 1470, `_nros_codegen_config_chain`).
    ///
    /// The Rust lane has always discovered from the source tree
    /// ([`generate_from_package_xml`]); the CMake lane could only walk up from
    /// `output_dir`, which is in the BUILD tree, so RFC-0033's WORKSPACE scope
    /// was unreachable from CMake however the build was driven. This carries
    /// the same answer across.
    #[serde(default)]
    codegen_config_chain: Vec<PathBuf>,
}

/// RFC-0033 resolution for the CMake lane, in precedence order: whatever walking
/// up from the output dir finds (unchanged — a Zephyr output dir can be nested
/// in the consumer's tree), then the SOURCE-side chain ancestor → descendant,
/// then the explicit `CODEGEN_CONFIG`. Later merges win, so the app file beats
/// the workspace file and an explicit path beats both.
fn resolve_caps_for_args(args: &GenerateCArgs) -> Result<rosidl_codegen::CapacityResolver> {
    Ok(rosidl_codegen::CapacityResolver::from_files(
        &caps_files_for_args(args),
    )?)
}

/// The files [`resolve_caps_for_args`] merges, in order. The package's record
/// hashes this same list (#6220), so the witness moves when one is edited.
fn caps_files_for_args(args: &GenerateCArgs) -> Vec<PathBuf> {
    let mut files = rosidl_codegen::CapacityResolver::discover_files(&args.output_dir, None);
    files.extend(args.codegen_config_chain.iter().cloned());
    files.extend(args.codegen_config.iter().cloned());
    files
}

fn default_ros_edition() -> String {
    "humble".to_string()
}

/// Generate C bindings from an arguments file
///
/// This is called by the CMake `nano_ros_generate_interfaces()` function.
/// It reads a JSON arguments file and generates C code for each interface.
pub fn generate_c_from_args_file(config: GenerateCConfig) -> Result<()> {
    // Read and parse arguments file
    let args_content = std::fs::read_to_string(&config.args_file)
        .wrap_err_with(|| format!("Failed to read args file: {}", config.args_file.display()))?;

    let args: GenerateCArgs = serde_json::from_str(&args_content)
        .wrap_err_with(|| format!("Failed to parse args file: {}", config.args_file.display()))?;

    let edition = parse_ros_edition(&args.ros_edition)?;
    check_args_cycle(&args, None)?;

    // Per-field capacity config (RFC-0033) — one spelling for both languages.
    let resolver = resolve_caps_for_args(&args)?;

    if config.verbose {
        println!("Generating C bindings for package: {}", args.package_name);
        println!("Output directory: {}", args.output_dir.display());
        println!("Interface files: {:?}", args.interface_files);
        println!("Dependencies: {:?}", args.dependencies);
        println!("ROS edition: {:?}", edition);
    }

    // Create output directories
    let msg_dir = args.output_dir.join("msg");
    let srv_dir = args.output_dir.join("srv");
    let action_dir = args.output_dir.join("action");
    std::fs::create_dir_all(&msg_dir)?;
    std::fs::create_dir_all(&srv_dir)?;
    std::fs::create_dir_all(&action_dir)?;

    // Track generated files for umbrella header
    let mut msg_headers = Vec::new();
    let mut srv_headers = Vec::new();
    let mut action_headers = Vec::new();

    // issue 0896 — nested-type resolver for the size bound.
    //
    // phase-403 W6: this used to be SAME-PACKAGE only, with a comment saying a
    // cross-package `std_msgs/Header` "needs the ament index, which this
    // args-file path does not carry". It carries one now (`nested_msg_lookup`),
    // and it must: a type whose bound is discarded because the search path was
    // narrow reports `Unresolved`, which is a search-path problem and not a
    // property of the message. That was most of the real types — every one
    // stamped with a `std_msgs/Header` — so an inventory built on the old lookup
    // would have been almost entirely empty.
    //
    // What it is NOT: a wider search never invents a number. A nested type that
    // is still unreachable still reports `Unresolved` and still emits no
    // constant.
    let msg_dirs: Vec<PathBuf> = args
        .interface_files
        .iter()
        .filter_map(|p| p.parent().map(PathBuf::from))
        .collect();
    let nested_lookup = nested_msg_lookup(&args.package_name, msg_dirs, None);
    // phase-403 W6 — the inventory is built from the SAME lookup and the SAME
    // rule as the header constants above it, so the exported fact and the
    // emitted `#define` can never disagree.
    let mut inventory = rosidl_codegen::BoundInventory::new(&args.package_name);

    // Process each interface file
    for file_path in &args.interface_files {
        let extension = rosidl_parser::interface_kind(file_path).unwrap_or("");

        let file_name = file_path
            .file_stem()
            .and_then(|n| n.to_str())
            .ok_or_else(|| eyre!("Invalid interface file name: {}", file_path.display()))?;

        match extension {
            "msg" => {
                let parsed = rosidl_parser::load_message_file(file_path)
                    .map_err(|e| unreadable::bad_file(&args.package_name, &e))?;

                let generated = rosidl_codegen::generate_c_message_package_with_lookup(
                    &args.package_name,
                    file_name,
                    &parsed,
                    &c_message_type_hash(
                        edition,
                        &args.package_name,
                        file_name,
                        &parsed,
                        &nested_lookup,
                    )?,
                    &resolver,
                    &nested_lookup,
                )
                .wrap_err_with(|| {
                    format!("Failed to generate C code for message: {}", file_name)
                })?;

                // Write header and source
                let header_path = msg_dir.join(&generated.header_name);
                let source_path = msg_dir.join(&generated.source_name);
                write_if_changed(&header_path, &generated.header)?;
                write_if_changed(&source_path, &generated.source)?;

                msg_headers.push(generated.header_name);
                inventory.record_message(
                    &format!("{}/msg/{}", args.package_name, file_name),
                    &parsed,
                    &resolver,
                    &nested_lookup,
                );

                if config.verbose {
                    println!("  Generated message: {}", file_name);
                }
            }
            "srv" => {
                let parsed = rosidl_parser::load_service_file(file_path)
                    .map_err(|e| unreadable::bad_file(&args.package_name, &e))?;

                let generated = rosidl_codegen::generate_c_service_package(
                    &args.package_name,
                    file_name,
                    &parsed,
                    &c_service_type_hash(
                        edition,
                        &args.package_name,
                        file_name,
                        &parsed,
                        &nested_lookup,
                    )?,
                    &resolver,
                )
                .wrap_err_with(|| {
                    format!("Failed to generate C code for service: {}", file_name)
                })?;

                // Write header and source
                let header_path = srv_dir.join(&generated.header_name);
                let source_path = srv_dir.join(&generated.source_name);
                write_if_changed(&header_path, &generated.header)?;
                write_if_changed(&source_path, &generated.source)?;

                srv_headers.push(generated.header_name);
                // phase-461 W3 -- the request and reply types, priced on the
                // same walk and with the same resolver and lookup the headers
                // above got. Before this a `pkg/srv/Name` row had no bound to
                // join against and every service inbox consumer refused.
                inventory.record_service(
                    &format!("{}/srv/{}", args.package_name, file_name),
                    &parsed,
                    &resolver,
                    &nested_lookup,
                );

                if config.verbose {
                    println!("  Generated service: {}", file_name);
                }
            }
            "action" => {
                let parsed = rosidl_parser::load_action_file(file_path)
                    .map_err(|e| unreadable::bad_file(&args.package_name, &e))?;

                let generated = rosidl_codegen::generate_c_action_package(
                    &args.package_name,
                    file_name,
                    &parsed,
                    &c_action_type_hashes(
                        edition,
                        &args.package_name,
                        file_name,
                        &parsed,
                        &nested_lookup,
                    )?,
                    &resolver,
                )
                .wrap_err_with(|| format!("Failed to generate C code for action: {}", file_name))?;

                // Write header and source
                let header_path = action_dir.join(&generated.header_name);
                let source_path = action_dir.join(&generated.source_name);
                write_if_changed(&header_path, &generated.header)?;
                write_if_changed(&source_path, &generated.source)?;

                action_headers.push(generated.header_name);
                // phase-461 W3 -- the five action ENVELOPES. An action server
                // is three queryables and none of them receives the bare goal
                // struct, so the envelopes are what an inbox slot must hold.
                inventory.record_action(
                    &format!("{}/action/{}", args.package_name, file_name),
                    &parsed,
                    &resolver,
                    &nested_lookup,
                );

                if config.verbose {
                    println!("  Generated action: {}", file_name);
                }
            }
            _ => {
                return Err(eyre!(
                    "Unknown interface file type: {} (expected .msg, .srv, or .action)",
                    file_path.display()
                ));
            }
        }
    }

    // Generate umbrella header
    let umbrella_header = generate_umbrella_header(
        &args.package_name,
        &msg_headers,
        &srv_headers,
        &action_headers,
        &args.dependencies,
    );
    let umbrella_path = args.output_dir.join(format!("{}.h", args.package_name));
    write_if_changed(&umbrella_path, umbrella_header)?;

    if config.verbose {
        println!("  Generated umbrella header: {}.h", args.package_name);
    }

    // phase-403 W6 — the derived bounds leave codegen here.
    write_bound_inventory(&args.output_dir, &inventory)?;
    // RFC-0104 D5 — and what they were generated FROM.
    record_ament_stamp(&args)?;
    if config.verbose {
        println!(
            "  Generated bound inventory: {} ({} types)",
            rosidl_codegen::INVENTORY_JSON_NAME,
            inventory.len()
        );
    }

    println!(
        "✓ Generated {} messages, {} services, {} actions for {}",
        msg_headers.len(),
        srv_headers.len(),
        action_headers.len(),
        args.package_name
    );

    Ok(())
}

/// Generate C bindings from package.xml dependencies (standalone mode).
///
/// This provides the same UX as `generate_from_package_xml()` (Rust) but
/// generates C code instead. It:
/// 1. Parses package.xml to find interface dependencies
/// 2. Resolves transitive dependencies via ament index / bundled interfaces
/// 3. Collects .msg/.srv/.action files for each interface package
/// 4. Generates C code (headers + sources) in the output directory
pub fn generate_c_from_package_xml(config: GenerateCStandaloneConfig) -> Result<()> {
    let edition = parse_ros_edition(&config.ros_edition)?;

    let resolver = standalone_capacity_resolver(&config)?;
    let interface_packages = standalone_interface_packages(&config)?;

    if interface_packages.is_empty() {
        println!("No interface packages found in dependencies");
        return Ok(());
    }

    println!(
        "Generating C bindings for {} interface packages...",
        interface_packages.len()
    );

    // Create output directory
    std::fs::create_dir_all(&config.output_dir)?;

    for (pkg_name, package) in &interface_packages {
        let pkg_output = config.output_dir.join(pkg_name);

        // Skip if exists and not forcing
        if pkg_output.exists() && !config.force {
            if config.verbose {
                println!("  Skipping {} (already exists)", pkg_name);
            }
            continue;
        }

        // Collect interface files from the package's share directory — the
        // one collector, so a grouped source package (#6218) and the derived
        // `srv/*_Request.msg` siblings read the same on both C paths.
        let interface_files = collect_interface_files(&package.share_dir)?;

        if interface_files.is_empty() {
            continue;
        }

        if config.verbose {
            println!("  Generating C bindings for {}...", pkg_name);
        }

        // Create output directories
        let msg_dir = pkg_output.join("msg");
        let srv_dir = pkg_output.join("srv");
        let action_dir = pkg_output.join("action");
        std::fs::create_dir_all(&msg_dir)?;
        std::fs::create_dir_all(&srv_dir)?;
        std::fs::create_dir_all(&action_dir)?;

        // Track generated files for umbrella header
        let mut msg_headers = Vec::new();
        let mut srv_headers = Vec::new();
        let mut action_headers = Vec::new();

        // Collect dependency names for umbrella header
        let pkg_deps = standalone_package_deps(package, &interface_packages);

        // phase-403 W6 — same lookup and same rule as the args-file path, so a
        // package generated through `package.xml` and one generated through
        // CMake carry the same bounds. `generate_c_message_package` (no
        // `_with_lookup`) resolved NO nested type at all here, which is why the
        // headers this path emits carry a poison token for most real types; the
        // lookup below is what the inventory needs and what the header wanted.
        let msg_dirs: Vec<PathBuf> = interface_files
            .iter()
            .filter_map(|p| p.parent().map(PathBuf::from))
            .collect();
        let nested_lookup =
            nested_msg_lookup(pkg_name, msg_dirs, config.interface_search_path.as_deref());
        let mut inventory = rosidl_codegen::BoundInventory::new(pkg_name);

        for file_path in &interface_files {
            let extension = rosidl_parser::interface_kind(file_path).unwrap_or("");
            let file_name = file_path
                .file_stem()
                .and_then(|n| n.to_str())
                .ok_or_else(|| eyre!("Invalid interface file name: {}", file_path.display()))?;

            match extension {
                "msg" => {
                    let parsed = rosidl_parser::load_message_file(file_path)
                        .map_err(|e| unreadable::bad_file(pkg_name, &e))?;
                    let generated = rosidl_codegen::generate_c_message_package_with_lookup(
                        pkg_name,
                        file_name,
                        &parsed,
                        &c_message_type_hash(
                            edition,
                            pkg_name,
                            file_name,
                            &parsed,
                            &nested_lookup,
                        )?,
                        &resolver,
                        &nested_lookup,
                    )?;
                    write_if_changed(msg_dir.join(&generated.header_name), &generated.header)?;
                    write_if_changed(msg_dir.join(&generated.source_name), &generated.source)?;
                    msg_headers.push(generated.header_name);
                    inventory.record_message(
                        &format!("{pkg_name}/msg/{file_name}"),
                        &parsed,
                        &resolver,
                        &nested_lookup,
                    );
                }
                "srv" => {
                    let parsed = rosidl_parser::load_service_file(file_path)
                        .map_err(|e| unreadable::bad_file(pkg_name, &e))?;
                    let generated = rosidl_codegen::generate_c_service_package(
                        pkg_name,
                        file_name,
                        &parsed,
                        &c_service_type_hash(
                            edition,
                            pkg_name,
                            file_name,
                            &parsed,
                            &nested_lookup,
                        )?,
                        &resolver,
                    )?;
                    write_if_changed(srv_dir.join(&generated.header_name), &generated.header)?;
                    write_if_changed(srv_dir.join(&generated.source_name), &generated.source)?;
                    srv_headers.push(generated.header_name);
                    // phase-461 W3 -- the request and reply types, priced on the
                    // same walk and with the same resolver and lookup the headers
                    // above got. Before this a `pkg/srv/Name` row had no bound to
                    // join against and every service inbox consumer refused.
                    inventory.record_service(
                        &format!("{}/srv/{}", pkg_name, file_name),
                        &parsed,
                        &resolver,
                        &nested_lookup,
                    );
                }
                "action" => {
                    let parsed = rosidl_parser::load_action_file(file_path)
                        .map_err(|e| unreadable::bad_file(pkg_name, &e))?;
                    let generated = rosidl_codegen::generate_c_action_package(
                        pkg_name,
                        file_name,
                        &parsed,
                        &c_action_type_hashes(
                            edition,
                            pkg_name,
                            file_name,
                            &parsed,
                            &nested_lookup,
                        )?,
                        &resolver,
                    )?;
                    write_if_changed(action_dir.join(&generated.header_name), &generated.header)?;
                    write_if_changed(action_dir.join(&generated.source_name), &generated.source)?;
                    action_headers.push(generated.header_name);
                    // phase-461 W3 -- the five action ENVELOPES. An action server
                    // is three queryables and none of them receives the bare goal
                    // struct, so the envelopes are what an inbox slot must hold.
                    inventory.record_action(
                        &format!("{}/action/{}", pkg_name, file_name),
                        &parsed,
                        &resolver,
                        &nested_lookup,
                    );
                }
                _ => {}
            }
        }

        // Generate umbrella header
        let umbrella = generate_umbrella_header(
            pkg_name,
            &msg_headers,
            &srv_headers,
            &action_headers,
            &pkg_deps,
        );
        write_if_changed(pkg_output.join(format!("{}.h", pkg_name)), umbrella)?;

        // phase-403 W6 — the derived bounds leave codegen here.
        write_bound_inventory(&pkg_output, &inventory)?;
        // RFC-0104 D5 — and what they came from, as the args-file road records.
        write_ament_record(
            &package_ament_stamp(
                pkg_name,
                &package.share_dir,
                &standalone_caps_files(&config),
                config.interface_search_path.as_deref(),
            )?,
            &pkg_output,
        )?;

        println!(
            "  ✓ {} ({} messages, {} services, {} actions)",
            pkg_name,
            msg_headers.len(),
            srv_headers.len(),
            action_headers.len()
        );
    }

    println!("✓ Generated C bindings in {}", config.output_dir.display());

    Ok(())
}

/// Per-field capacity config (RFC-0033) for a STANDALONE (`package.xml`)
/// generation, discovered from the manifest dir — shared by the C and C++
/// standalone front doors so the two languages size one package one way.
fn standalone_capacity_resolver(
    config: &GenerateCStandaloneConfig,
) -> Result<rosidl_codegen::CapacityResolver> {
    Ok(rosidl_codegen::CapacityResolver::from_files(
        &standalone_caps_files(config),
    )?)
}

/// The files [`standalone_capacity_resolver`] merges, in order; the record
/// hashes the same list (#6220).
fn standalone_caps_files(config: &GenerateCStandaloneConfig) -> Vec<PathBuf> {
    let manifest_dir = config
        .manifest_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    rosidl_codegen::CapacityResolver::resolve_for_files(
        config.codegen_config.as_deref(),
        manifest_dir,
        None,
    )
}

/// The interface packages a `package.xml` reaches, transitively, resolved
/// through the ament index with the bundled-interface fallback. One spelling
/// for the C and C++ standalone front doors (issue 1512 added the second).
fn standalone_interface_packages(
    config: &GenerateCStandaloneConfig,
) -> Result<Vec<(String, Package)>> {
    let pkg_xml = package_xml::PackageXml::parse(&config.manifest_path)?;
    if config.verbose {
        println!("Package: {} v{}", pkg_xml.name, pkg_xml.version);
        println!(
            "Dependencies from package.xml: {:?}",
            pkg_xml.all_dependencies()
        );
    }
    let index = match &config.interface_search_path {
        Some(p) => load_index_with_search_path(Some(p), config.verbose)?,
        None => load_index_with_fallback(config.verbose)?,
    };
    let resolved = resolve_dependencies(
        &index,
        pkg_xml.all_dependencies(),
        &config.manifest_path,
        config.verbose,
    );
    let packages = filter_interface_packages(&index, &resolved.all, config.verbose)?;
    check_unresolved(
        &index,
        &packages,
        &resolved.unresolved,
        config.interface_search_path.as_deref(),
    )?;
    check_cycles(&packages, config.interface_search_path.as_deref())?;
    Ok(packages)
}

/// The interface packages `package` itself depends on, among the resolved set —
/// what its umbrella header includes.
fn standalone_package_deps(
    package: &Package,
    interface_packages: &[(String, Package)],
) -> Vec<String> {
    let pkg_xml_path = package.share_dir.join("package.xml");
    if !pkg_xml_path.exists() {
        return vec![];
    }
    let Ok(dep_xml) = package_xml::PackageXml::parse(&pkg_xml_path) else {
        return vec![];
    };
    dep_xml
        .all_dependencies()
        .iter()
        .filter(|d| interface_packages.iter().any(|(n, _)| n == *d))
        .cloned()
        .collect()
}

/// Generate C++ bindings from `package.xml` dependencies (standalone mode).
///
/// The C++ twin of [`generate_c_from_package_xml`], and the front door a
/// cargo-rooted C++ image needs (issue 1512: on a board with no RTOS the link
/// root is a cargo package whose `build.rs` compiles the application, so there
/// is no CMake `nano_ros_generate_interfaces(LANGUAGE CPP)` to call).
///
/// It is a FRONT DOOR, not a second emitter: each resolved package is handed to
/// [`generate_cpp_with`], the body the CMake args-file path runs, so a header
/// and its Rust FFI glue are byte-identical whichever road produced them. Per
/// package it writes `<output>/<pkg>/{msg,srv,action}/*.hpp` + the `*_types.rs`
/// / `*_exports.rs` FFI glue + `<pkg>.hpp` + `mod.rs`, exactly the CMake
/// layout. Compiling the glue is the consumer's job, as it is on the CMake road
/// (which wraps it in a per-package staticlib): the glue needs `nros_serdes` in
/// scope and an `extern "C" nros_cpp_publish_raw`, the two things
/// `cmake/ffi_lib_rs.in` supplies.
///
/// Interface files are collected by [`collect_interface_files`] — the CMake
/// road's own collector, which drops the derived `srv/<Srv>_Request.msg`
/// siblings an ament install carries.
pub fn generate_cpp_from_package_xml(config: GenerateCStandaloneConfig) -> Result<()> {
    // Validate the edition before resolving anything, as the C front door does.
    parse_ros_edition(&config.ros_edition)?;
    let caps_files = standalone_caps_files(&config);
    let resolver = rosidl_codegen::CapacityResolver::from_files(&caps_files)?;
    let interface_packages = standalone_interface_packages(&config)?;

    if interface_packages.is_empty() {
        println!("No interface packages found in dependencies");
        return Ok(());
    }

    println!(
        "Generating C++ bindings for {} interface packages...",
        interface_packages.len()
    );
    std::fs::create_dir_all(&config.output_dir)?;

    for (pkg_name, package) in &interface_packages {
        let pkg_output = config.output_dir.join(pkg_name);
        if pkg_output.exists() && !config.force {
            if config.verbose {
                println!("  Skipping {} (already exists)", pkg_name);
            }
            continue;
        }
        let interface_files = collect_interface_files(&package.share_dir)?;
        if interface_files.is_empty() {
            continue;
        }
        let args = GenerateCArgs {
            package_name: pkg_name.clone(),
            output_dir: pkg_output,
            interface_files,
            dependencies: standalone_package_deps(package, &interface_packages),
            ros_edition: config.ros_edition.clone(),
            codegen_config: config.codegen_config.clone(),
            codegen_config_chain: Vec::new(),
        };
        generate_cpp_with(
            &args,
            &resolver,
            &caps_files,
            config.interface_search_path.as_deref(),
            config.verbose,
        )?;
    }

    println!(
        "✓ Generated C++ bindings in {}",
        config.output_dir.display()
    );
    Ok(())
}

/// Configuration for resolving dependencies from package.xml
#[derive(Debug, Clone)]
pub struct ResolveDepsConfig {
    /// Path to package.xml
    pub package_xml: PathBuf,
    /// Path to output .cmake file
    pub output_cmake: PathBuf,
    /// Enable verbose output
    pub verbose: bool,
}

/// A resolved interface package with its files and direct dependencies
#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    /// Package name
    pub name: String,
    /// Absolute paths to interface files (.msg/.srv/.action)
    pub files: Vec<PathBuf>,
    /// Direct interface-package dependencies
    pub deps: Vec<String>,
}

/// The interface files code generation reads for the package at `share_dir`:
/// [`rosidl_codegen::interface_files::generation_files`], the one list every
/// road generates from (RFC-0152 D1), as paths.
pub fn collect_interface_files(share_dir: &Path) -> Result<Vec<PathBuf>> {
    let (_, files) = rosidl_codegen::interface_files::generation_files(share_dir)?;
    Ok(files.into_iter().map(|f| f.path).collect())
}

/// The interface packages `resolve-deps` resolves for one `package.xml`, by
/// name, with no CMake script written.
///
/// phase-439 W6 — `nros build` asks this BEFORE the configure, for every node
/// package a generated west application `add_subdirectory`s, so it can compose
/// the image's message-bound fragment from the same closure the configure's
/// `nros_find_interfaces()` will reach. Same index, same transitive walk, same
/// filter as [`resolve_deps_from_package_xml`]; only the output differs.
pub fn resolve_interface_package_names(package_xml: &Path) -> Result<Vec<String>> {
    // search-path-edge: the environment form; a caller with a workspace uses
    // [`resolve_interface_package_names_in`].
    let search_path = std::env::var("NROS_INTERFACE_SEARCH_PATH").ok();
    resolve_interface_package_names_in(package_xml, search_path.as_deref())
}

/// [`resolve_interface_package_names`] with the interface search path an
/// ARGUMENT (phase-530 W1, Ruling R45), so a caller configuring a project
/// sees that project's workspace interface packages without reading them from
/// the environment (issue 2404). `None` is no workspace layer.
pub fn resolve_interface_package_names_in(
    package_xml: &Path,
    search_path: Option<&str>,
) -> Result<Vec<String>> {
    use package_xml::PackageXml;

    let pkg_xml = PackageXml::parse(package_xml)?;
    let index = load_index_with_search_path(search_path, false)?;
    let all_deps = resolve_transitive_dependencies(&index, pkg_xml.all_dependencies(), false)?;
    let mut names: Vec<String> = filter_interface_packages(&index, &all_deps, false)?
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    names.sort();
    Ok(names)
}

/// Write every package the search list resolves as a CMake script: the names,
/// and for each `_NROS_INTERFACE_PACKAGE_DIR_<name>` and
/// `_NROS_INTERFACE_PACKAGE_ORIGIN_<name>`, and for a name in two places
/// `_NROS_INTERFACE_PACKAGE_REFUSED_<name>`, why. `_NROS_INTERFACE_WATCH` is what a
/// configure must re-run for: each directory searched in the workspace and its
/// underlays, and the `package.xml` of each package found there.
pub fn write_interface_packages(output: &Path) -> Result<()> {
    use interface_paths::{Origin, interface_paths_of, packages};
    // search-path-edge: the codegen subprocess's form, as `resolve-deps`.
    let search_path = std::env::var("NROS_INTERFACE_SEARCH_PATH").ok();
    let paths = interface_paths_of(search_path.as_deref());
    let found = packages(&paths);
    let origin = |o: Origin| match o {
        Origin::Ament => "ament",
        Origin::Bundled => "bundled",
        _ => "workspace",
    };
    // Every directory the search looked in: one gaining a package changes its
    // mtime. Never a package's own directory, which a build writes into.
    let mut watch: std::collections::BTreeSet<PathBuf> = paths
        .iter()
        .filter(|p| origin(p.origin) == "workspace" && p.dir.is_dir())
        .flat_map(|p| nros_pkg_index::package_dirs(&p.dir).walked)
        .collect();
    let mut body = String::from("# Written by nros; do not edit.\n");
    let names: Vec<&str> = found.keys().map(String::as_str).collect();
    body.push_str(&format!(
        "set(_NROS_INTERFACE_PACKAGES \"{}\")\n",
        names.join(";")
    ));
    for (name, at) in &found {
        let kind = origin(at.origin);
        if kind == "workspace" {
            watch.insert(at.dir.join("package.xml"));
        }
        body.push_str(&format!(
            "set(_NROS_INTERFACE_PACKAGE_DIR_{name} \"{}\")\n\
             set(_NROS_INTERFACE_PACKAGE_ORIGIN_{name} \"{kind}\")\n",
            at.dir.display()
        ));
        if !at.copies.is_empty() {
            let why = nros_pkg_index::in_two_places(name, &at.copies);
            body.push_str(&format!(
                "set(_NROS_INTERFACE_PACKAGE_REFUSED_{name} [==[{why}]==])\n"
            ));
        }
    }
    let watch: Vec<String> = watch.iter().map(|p| p.display().to_string()).collect();
    body.push_str(&format!(
        "set(_NROS_INTERFACE_WATCH \"{}\")\n",
        watch.join(";")
    ));
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_if_changed(output, body)?;
    Ok(())
}

/// Write the interface files the package at `pkg_dir` generates from, and
/// where the list came from, as a CMake script (RFC-0152 D1): the one list,
/// [`rosidl_codegen::interface_files::generation_files`], so the CMake and
/// Zephyr generators read no folder themselves. It sets:
///
/// - `_NROS_INTERFACE_FILES`: the files, `.idl` included, sorted by kind;
/// - `_NROS_INTERFACE_FILES_SOURCE`: `declared`, `installed` or `inferred`;
/// - `_NROS_INTERFACE_FILES_WATCH`: what, changed, can change the list.
///
/// A list that cannot be read is the one `NROS-0044` text, and an error.
// GitHub #6332 (W1 part 2) / #6335.
pub fn write_interface_files(pkg_dir: &Path, output: &Path) -> Result<()> {
    use rosidl_codegen::interface_files::{ListSource, generation_files};
    let (source, files) = generation_files(pkg_dir).map_err(|e| {
        let name = package_xml::PackageXml::parse(&pkg_dir.join("package.xml"))
            .map(|x| x.name)
            .unwrap_or_else(|_| {
                pkg_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        eyre!(
            "{}",
            unreadable::unreadable_here(
                &name,
                None,
                unreadable::Reason::ListUnreadable(pkg_dir.to_path_buf(), e.to_string()),
            )
        )
    })?;
    // What can change the answer, never a file a build writes: the package's
    // manifest and CMake for a declared list, the resource for an installed
    // one, and for a walk the package and every folder a file was found in
    // (a folder gaining a file changes its mtime).
    let mut watch: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    match source {
        ListSource::Installed => {
            if let (Some(name), Some(share)) = (pkg_dir.file_name(), pkg_dir.parent()) {
                watch.insert(
                    share
                        .join("ament_index/resource_index/rosidl_interfaces")
                        .join(name),
                );
            }
        }
        ListSource::Declared => {
            watch.insert(pkg_dir.join("package.xml"));
            watch.insert(pkg_dir.join("CMakeLists.txt"));
        }
        ListSource::Inferred => {
            watch.insert(pkg_dir.to_path_buf());
            watch.extend(
                files
                    .iter()
                    .filter_map(|f| f.path.parent().map(Path::to_path_buf)),
            );
        }
    }
    let join = |paths: &mut dyn Iterator<Item = &Path>| {
        paths
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(";")
    };
    let body = format!(
        "# Written by nros; do not edit.\n\
         set(_NROS_INTERFACE_FILES [==[{}]==])\n\
         set(_NROS_INTERFACE_FILES_SOURCE \"{}\")\n\
         set(_NROS_INTERFACE_FILES_WATCH [==[{}]==])\n",
        join(&mut files.iter().map(|f| f.path.as_path())),
        source.as_str(),
        join(&mut watch.iter().map(PathBuf::as_path)),
    );
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_if_changed(output, body)?;
    Ok(())
}

/// Resolve interface dependencies from package.xml and output a CMake script.
///
/// Parses `package.xml`, resolves transitive deps via ament index (with bundled
/// fallback), filters to interface packages, topologically sorts them, and
/// writes a `.cmake` script that sets `_NROS_RESOLVED_PACKAGES` plus per-package
/// `_FILES` and `_DEPS` variables.
pub fn resolve_deps_from_package_xml(config: ResolveDepsConfig) -> Result<()> {
    use package_xml::PackageXml;

    let pkg_xml = PackageXml::parse(&config.package_xml)?;

    if config.verbose {
        eprintln!(
            "resolve-deps: {} deps from package.xml: {:?}",
            pkg_xml.name,
            pkg_xml.all_dependencies()
        );
    }

    let index = load_index_with_fallback(config.verbose)?;

    let all_deps =
        resolve_transitive_dependencies(&index, pkg_xml.all_dependencies(), config.verbose)?;

    let interface_packages = filter_interface_packages(&index, &all_deps, config.verbose)?;

    if interface_packages.is_empty() {
        // Write an empty resolved list
        write_if_changed(
            &config.output_cmake,
            "# Auto-generated by nros-codegen resolve-deps\nset(_NROS_RESOLVED_PACKAGES \"\")\n",
        )?;
        return Ok(());
    }

    // Build per-package info: files and direct deps (filtered to interface packages)
    let iface_names: HashSet<&str> = interface_packages.iter().map(|(n, _)| n.as_str()).collect();

    let mut pkg_map: HashMap<&str, ResolvedPackage> = HashMap::new();
    for (pkg_name, package) in &interface_packages {
        // Collect interface files
        let files = collect_interface_files(&package.share_dir)?;

        // Get direct deps that are also interface packages
        let pkg_xml_path = package.share_dir.join("package.xml");
        let direct_deps: Vec<String> = if pkg_xml_path.exists() {
            if let Ok(dep_xml) = PackageXml::parse(&pkg_xml_path) {
                dep_xml
                    .all_dependencies()
                    .iter()
                    .filter(|d| iface_names.contains(d.as_str()))
                    .cloned()
                    .collect()
            } else {
                vec![]
            }
        } else {
            vec![]
        };

        pkg_map.insert(
            pkg_name.as_str(),
            ResolvedPackage {
                name: pkg_name.clone(),
                files,
                deps: direct_deps,
            },
        );
    }

    // Topological sort (Kahn's algorithm) — dependencies first
    let mut in_degree: HashMap<&str, usize> = HashMap::new();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, pkg) in &pkg_map {
        in_degree.entry(name).or_insert(0);
        for dep in &pkg.deps {
            if let Some(dep_str) = iface_names.get(dep.as_str()) {
                *in_degree.entry(name).or_insert(0) += 1;
                dependents.entry(dep_str).or_default().push(name);
            }
        }
    }

    let mut queue: Vec<&str> = Vec::new();
    for (name, deg) in &in_degree {
        if *deg == 0 {
            queue.push(name);
        }
    }
    queue.sort(); // deterministic
    let mut topo_order = Vec::new();

    while let Some(name) = queue.pop() {
        topo_order.push(name);
        if let Some(deps) = dependents.get(name) {
            for dep in deps {
                if let Some(deg) = in_degree.get_mut(dep) {
                    *deg -= 1;
                    if *deg == 0 {
                        // Insert in sorted position for determinism
                        let pos = queue.partition_point(|x| *x > *dep);
                        queue.insert(pos, dep);
                    }
                }
            }
        }
    }

    // Generate CMake script
    let mut cmake = String::new();
    cmake.push_str("# Auto-generated by nros-codegen resolve-deps\n");

    let pkg_list: Vec<&str> = topo_order.to_vec();
    cmake.push_str(&format!(
        "set(_NROS_RESOLVED_PACKAGES \"{}\")\n",
        pkg_list.join(";")
    ));

    for &name in &topo_order {
        let pkg = &pkg_map[name];
        let files: Vec<String> = pkg.files.iter().map(|p| p.display().to_string()).collect();
        cmake.push_str(&format!(
            "set(_NROS_RESOLVED_{}_FILES \"{}\")\n",
            name,
            files.join(";")
        ));
        cmake.push_str(&format!(
            "set(_NROS_RESOLVED_{}_DEPS \"{}\")\n",
            name,
            pkg.deps.join(";")
        ));
    }

    if let Some(parent) = config.output_cmake.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_if_changed(&config.output_cmake, cmake)?;

    if config.verbose {
        eprintln!(
            "resolve-deps: wrote {} packages to {}",
            topo_order.len(),
            config.output_cmake.display()
        );
    }

    Ok(())
}

/// Generate C++ bindings from an arguments file
///
/// This is called by the CMake `nano_ros_generate_interfaces(LANGUAGE CPP)` function.
/// It reads a JSON arguments file and generates C++ headers + Rust FFI glue.
pub fn generate_cpp_from_args_file(config: GenerateCppConfig) -> Result<()> {
    // Read and parse arguments file (same format as C)
    let args_content = std::fs::read_to_string(&config.args_file)
        .wrap_err_with(|| format!("Failed to read args file: {}", config.args_file.display()))?;

    let args: GenerateCArgs = serde_json::from_str(&args_content)
        .wrap_err_with(|| format!("Failed to parse args file: {}", config.args_file.display()))?;

    // Per-field capacity config (RFC-0033) — one spelling for both languages.
    let caps_files = caps_files_for_args(&args);
    let resolver = rosidl_codegen::CapacityResolver::from_files(&caps_files)?;
    // The codegen subprocess: its environment is the merged search path.
    generate_cpp_with(&args, &resolver, &caps_files, None, config.verbose)
}

/// The C++ emitter for ONE interface package: headers, split FFI glue, the
/// umbrella `.hpp`, `mod.rs` and the bound inventory. Both front doors reach it —
/// the CMake args file ([`generate_cpp_from_args_file`]) and `package.xml`
/// ([`generate_cpp_from_package_xml`]) — and each supplies the capacity
/// resolver its own discovery rule produces, the config files it was built
/// from, and the interface search path; the package's record hashes those same
/// files and resolves its closure on that same path.
fn generate_cpp_with(
    args: &GenerateCArgs,
    resolver: &rosidl_codegen::CapacityResolver,
    caps_files: &[PathBuf],
    search_path: Option<&str>,
    verbose: bool,
) -> Result<()> {
    let edition = parse_ros_edition(&args.ros_edition)?;
    check_args_cycle(args, search_path)?;

    if verbose {
        println!("Generating C++ bindings for package: {}", args.package_name);
        println!("Output directory: {}", args.output_dir.display());
        println!("Interface files: {:?}", args.interface_files);
        println!("ROS edition: {:?}", edition);
    }

    // Create output directories
    let msg_dir = args.output_dir.join("msg");
    let srv_dir = args.output_dir.join("srv");
    let action_dir = args.output_dir.join("action");
    std::fs::create_dir_all(&msg_dir)?;
    std::fs::create_dir_all(&srv_dir)?;
    std::fs::create_dir_all(&action_dir)?;

    // Track generated files
    let mut msg_headers = Vec::new();
    let mut srv_headers = Vec::new();
    let mut action_headers = Vec::new();
    let mut ffi_rs_files = Vec::new();

    // phase-403 W6 — the derived bound leaves codegen on this path too, and it
    // is the path that matters most: the embedded C++ component images
    // (RFC-0043) are what a human was reading `Control 2052` / `Odometry 1804`
    // out of by eye.
    //
    // The number here is DERIVED (`nros_serdes::size::max_serialized_size`). It
    // is deliberately NOT the C++ header's own `SERIALIZED_SIZE_MAX`, which
    // `rosidl_codegen::types::compute_serialized_size_max` ESTIMATES — flat 512
    // per nested message, flat default capacity per string, and never able to
    // say "unbounded". For a nested type larger than 512 that estimate is
    // SMALLER than the real bound, so exporting it would publish a number that
    // under-sizes a receive buffer. See `rosidl_codegen::bounds`.
    let msg_dirs: Vec<PathBuf> = args
        .interface_files
        .iter()
        .filter_map(|p| p.parent().map(PathBuf::from))
        .collect();
    let nested_lookup = nested_msg_lookup(&args.package_name, msg_dirs, search_path);
    let mut inventory = rosidl_codegen::BoundInventory::new(&args.package_name);

    // Process each interface file
    for file_path in &args.interface_files {
        let extension = rosidl_parser::interface_kind(file_path).unwrap_or("");

        let file_name = file_path
            .file_stem()
            .and_then(|n| n.to_str())
            .ok_or_else(|| eyre!("Invalid interface file name: {}", file_path.display()))?;

        match extension {
            "msg" => {
                let parsed = rosidl_parser::load_message_file(file_path)
                    .map_err(|e| unreadable::bad_file(&args.package_name, &e))?;

                // phase-408 W1 — the SAME `nested_lookup` the inventory below
                // uses, so the header's `RX_MAX_SERIALIZED_SIZE` and the
                // exported bound resolve the same nested types. Without it a
                // cross-package nested field reads `Unresolved` and the header
                // states no bound at all.
                let generated = rosidl_codegen::generate_cpp_message_package_with_lookup(
                    &args.package_name,
                    file_name,
                    &parsed,
                    &c_message_type_hash(
                        edition,
                        &args.package_name,
                        file_name,
                        &parsed,
                        &nested_lookup,
                    )?,
                    resolver,
                    &nested_lookup,
                )
                .wrap_err_with(|| {
                    format!("Failed to generate C++ code for message: {}", file_name)
                })?;

                // Write header and split FFI Rust glue (phase-306 W1: types +
                // exports pair per stem)
                write_if_changed(msg_dir.join(&generated.header_name), &generated.header)?;
                write_if_changed(
                    msg_dir.join(&generated.ffi.types_rs_name),
                    &generated.ffi.types_rs,
                )?;
                write_if_changed(
                    msg_dir.join(&generated.ffi.exports_rs_name),
                    &generated.ffi.exports_rs,
                )?;

                // Phase 123.B.8 — emit ROS-style alias header
                // `msg/<snake_name>.hpp` that #includes the canonical
                // prefixed `<package>_msg_<snake_name>.hpp`. Lets
                // users write `#include <std_msgs/msg/int32.hpp>`
                // instead of the prefixed flat form.
                write_ros_alias_headers(&msg_dir, file_name, &generated.header_name)?;

                msg_headers.push(generated.header_name);
                ffi_rs_files.push(format!("msg/{}", generated.ffi.types_rs_name));
                ffi_rs_files.push(format!("msg/{}", generated.ffi.exports_rs_name));
                inventory.record_message(
                    &format!("{}/msg/{}", args.package_name, file_name),
                    &parsed,
                    resolver,
                    &nested_lookup,
                );

                if verbose {
                    println!("  Generated message: {}", file_name);
                }
            }
            "srv" => {
                let parsed = rosidl_parser::load_service_file(file_path)
                    .map_err(|e| unreadable::bad_file(&args.package_name, &e))?;

                let generated = rosidl_codegen::generate_cpp_service_package(
                    &args.package_name,
                    file_name,
                    &parsed,
                    &c_service_type_hash(
                        edition,
                        &args.package_name,
                        file_name,
                        &parsed,
                        &nested_lookup,
                    )?,
                    resolver,
                )
                .wrap_err_with(|| {
                    format!("Failed to generate C++ code for service: {}", file_name)
                })?;

                // Write header and split FFI Rust glue (types + exports pairs)
                write_if_changed(srv_dir.join(&generated.header_name), &generated.header)?;
                for part in [&generated.request_ffi, &generated.response_ffi] {
                    write_if_changed(srv_dir.join(&part.types_rs_name), &part.types_rs)?;
                    write_if_changed(srv_dir.join(&part.exports_rs_name), &part.exports_rs)?;
                }

                // Phase 123.B.8 — ROS-style alias header.
                write_ros_alias_headers(&srv_dir, file_name, &generated.header_name)?;

                srv_headers.push(generated.header_name);
                for part in [&generated.request_ffi, &generated.response_ffi] {
                    ffi_rs_files.push(format!("srv/{}", part.types_rs_name));
                    ffi_rs_files.push(format!("srv/{}", part.exports_rs_name));
                }
                // phase-461 W3 -- the request and reply types, priced on the
                // same walk and with the same resolver and lookup the headers
                // above got. Before this a `pkg/srv/Name` row had no bound to
                // join against and every service inbox consumer refused.
                inventory.record_service(
                    &format!("{}/srv/{}", args.package_name, file_name),
                    &parsed,
                    resolver,
                    &nested_lookup,
                );

                if verbose {
                    println!("  Generated service: {}", file_name);
                }
            }
            "action" => {
                let parsed = rosidl_parser::load_action_file(file_path)
                    .map_err(|e| unreadable::bad_file(&args.package_name, &e))?;

                let generated = rosidl_codegen::generate_cpp_action_package(
                    &args.package_name,
                    file_name,
                    &parsed,
                    &c_action_type_hashes(
                        edition,
                        &args.package_name,
                        file_name,
                        &parsed,
                        &nested_lookup,
                    )?,
                    resolver,
                )
                .wrap_err_with(|| {
                    format!("Failed to generate C++ code for action: {}", file_name)
                })?;

                // Write header and split FFI Rust glue (types + exports pairs)
                write_if_changed(action_dir.join(&generated.header_name), &generated.header)?;
                for part in [
                    &generated.goal_ffi,
                    &generated.result_ffi,
                    &generated.feedback_ffi,
                ] {
                    write_if_changed(action_dir.join(&part.types_rs_name), &part.types_rs)?;
                    write_if_changed(action_dir.join(&part.exports_rs_name), &part.exports_rs)?;
                }

                // Phase 123.B.8 — ROS-style alias header.
                write_ros_alias_headers(&action_dir, file_name, &generated.header_name)?;

                action_headers.push(generated.header_name);
                for part in [
                    &generated.goal_ffi,
                    &generated.result_ffi,
                    &generated.feedback_ffi,
                ] {
                    ffi_rs_files.push(format!("action/{}", part.types_rs_name));
                    ffi_rs_files.push(format!("action/{}", part.exports_rs_name));
                }
                // phase-461 W3 -- the five action ENVELOPES. An action server
                // is three queryables and none of them receives the bare goal
                // struct, so the envelopes are what an inbox slot must hold.
                inventory.record_action(
                    &format!("{}/action/{}", args.package_name, file_name),
                    &parsed,
                    resolver,
                    &nested_lookup,
                );

                if verbose {
                    println!("  Generated action: {}", file_name);
                }
            }
            _ => {
                return Err(eyre!(
                    "Unknown interface file type: {} (expected .msg, .srv, or .action)",
                    file_path.display()
                ));
            }
        }
    }

    // Generate C++ umbrella header
    let umbrella_hpp = generate_cpp_umbrella_header(
        &args.package_name,
        &msg_headers,
        &srv_headers,
        &action_headers,
        &args.dependencies,
    );
    let umbrella_path = args.output_dir.join(format!("{}.hpp", args.package_name));
    write_if_changed(&umbrella_path, umbrella_hpp)?;

    // Generate Rust FFI mod.rs
    let mod_rs = generate_ffi_mod_rs(&ffi_rs_files);
    let mod_rs_path = args.output_dir.join("mod.rs");
    write_if_changed(&mod_rs_path, mod_rs)?;

    // phase-403 W6 — the derived bounds leave codegen here.
    write_bound_inventory(&args.output_dir, &inventory)?;
    // RFC-0104 D5 — and what they were generated FROM. Here, in the emitter
    // both C++ front doors share, so the two roads write the same file set,
    // each from the inputs its own generation read.
    if let Some(stamp) = args_ament_stamp_with(args, caps_files, search_path)? {
        write_ament_record(&stamp, &args.output_dir)?;
    }

    if verbose {
        println!("  Generated umbrella header: {}.hpp", args.package_name);
        println!("  Generated FFI mod.rs ({} modules)", ffi_rs_files.len());
        println!(
            "  Generated bound inventory: {} ({} types)",
            rosidl_codegen::INVENTORY_JSON_NAME,
            inventory.len()
        );
    }

    println!(
        "✓ Generated {} messages, {} services, {} actions for {}",
        msg_headers.len(),
        srv_headers.len(),
        action_headers.len(),
        args.package_name
    );

    Ok(())
}

/// Phase 123.B.8 — emit a thin ROS-2-conventional alias header
/// that forwards to the canonical prefixed header in the same
/// directory. Example: `msg/int32.hpp` containing
/// `#include "std_msgs_msg_int32.hpp"`.
///
/// Lets users write `#include <std_msgs/msg/int32.hpp>` —
/// matches rclcpp's include style — without the codegen having
/// to abandon the unique-prefix naming scheme (which avoids
/// collisions when two packages declare a `Header.msg`).
/// The ROS-style alias headers of one type, all forwarding to its canonical
/// prefixed header in `kind_dir`: `<snake>.hpp` (Phase 123.B.8) and, since
/// GitHub #7081, rosidl's `detail/<snake>__struct.hpp` and
/// `detail/<snake>__builder.hpp`, which ported code also includes.
fn write_ros_alias_headers(
    kind_dir: &Path,
    type_name: &str,
    canonical_filename: &str,
) -> Result<()> {
    write_b8_alias_header(
        &kind_dir.join(rosidl_codegen::generator::naming::ros_alias_header(
            type_name,
        )),
        canonical_filename,
    )?;
    let canonical_from_detail = format!("../{canonical_filename}");
    for detail in rosidl_codegen::generator::naming::ros_detail_alias_headers(type_name) {
        let path = kind_dir.join(detail);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_b8_alias_header(&path, &canonical_from_detail)?;
    }
    Ok(())
}

fn write_b8_alias_header(alias_path: &Path, canonical_filename: &str) -> Result<()> {
    // GitHub #7081: the guard names the CANONICAL header too. The alias stem
    // alone (`point`) is the same in every package that has a `Point`, so the
    // second package's alias was skipped as already included.
    let canonical_stem = Path::new(canonical_filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("nros");
    let alias_stem = alias_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("nros_alias");
    let guard: String = format!("{canonical_stem}__{alias_stem}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    // Phase 123.B.8.
    let content = format!(
        "#ifndef NROS_ALIAS_{guard}_HPP_\n\
         #define NROS_ALIAS_{guard}_HPP_\n\
         // Auto-generated ROS-style alias header.\n\
         // Forwards to the canonical prefixed header.\n\
         #include \"{canonical_filename}\"\n\
         #endif // NROS_ALIAS_{guard}_HPP_\n"
    );
    write_if_changed(alias_path, content)?;
    Ok(())
}

/// Issue 1821 — a list in emission order: sorted, duplicates dropped.
fn sorted_unique(items: &[String]) -> Vec<String> {
    let mut v = items.to_vec();
    v.sort();
    v.dedup();
    v
}

/// Generate C++ umbrella header
fn generate_cpp_umbrella_header(
    package_name: &str,
    msg_headers: &[String],
    srv_headers: &[String],
    action_headers: &[String],
    dependencies: &[String],
) -> String {
    // Issue 1821 — the emitted order is a function of the input SET, never of
    // the order a caller happened to collect it in (a hash set, a directory
    // walk). A reordered header is a changed file to `write_if_changed`, which
    // re-runs every build edge downstream of it.
    let (msg_headers, srv_headers, action_headers, dependencies) = (
        &sorted_unique(msg_headers),
        &sorted_unique(srv_headers),
        &sorted_unique(action_headers),
        &sorted_unique(dependencies),
    );
    let guard_name = format!("{}_HPP", package_name.to_uppercase().replace('-', "_"));

    let mut content = String::new();
    content.push_str(&format!("#ifndef {}\n", guard_name));
    content.push_str(&format!("#define {}\n\n", guard_name));

    content.push_str("#include \"rclcpp/fixed_string.hpp\"\n");
    content.push_str("#include \"rclcpp/fixed_sequence.hpp\"\n\n");

    if !dependencies.is_empty() {
        content.push_str("// Dependencies\n");
        for dep in dependencies {
            content.push_str(&format!("#include <{}/{}.hpp>\n", dep, dep));
        }
        content.push('\n');
    }

    if !msg_headers.is_empty() {
        content.push_str("// Messages\n");
        for header in msg_headers {
            content.push_str(&format!("#include \"msg/{}\"\n", header));
        }
        content.push('\n');
    }

    if !srv_headers.is_empty() {
        content.push_str("// Services\n");
        for header in srv_headers {
            content.push_str(&format!("#include \"srv/{}\"\n", header));
        }
        content.push('\n');
    }

    if !action_headers.is_empty() {
        content.push_str("// Actions\n");
        for header in action_headers {
            content.push_str(&format!("#include \"action/{}\"\n", header));
        }
        content.push('\n');
    }

    content.push_str(&format!("#endif  // {}\n", guard_name));
    content
}

/// Generate Rust FFI mod.rs that includes all FFI modules
fn generate_ffi_mod_rs(ffi_files: &[String]) -> String {
    let mut content = String::new();
    content.push_str("// Auto-generated — do not edit\n");
    content.push_str("// Includes all C++ FFI glue modules\n\n");

    for file in ffi_files {
        // Convert "msg/std_msgs_msg_string_types.rs" → include path
        content.push_str(&format!("#[path = \"{}\"]\n", file));
        // Module name: strip path and .rs extension
        let mod_name = file
            .rsplit('/')
            .next()
            .unwrap_or(file)
            .trim_end_matches(".rs");
        content.push_str(&format!("mod {};\n\n", mod_name));
    }

    content
}

/// Generate umbrella header that includes all generated headers
fn generate_umbrella_header(
    package_name: &str,
    msg_headers: &[String],
    srv_headers: &[String],
    action_headers: &[String],
    dependencies: &[String],
) -> String {
    // Issue 1821 — the emitted order is a function of the input SET, never of
    // the order a caller happened to collect it in (a hash set, a directory
    // walk). A reordered header is a changed file to `write_if_changed`, which
    // re-runs every build edge downstream of it.
    let (msg_headers, srv_headers, action_headers, dependencies) = (
        &sorted_unique(msg_headers),
        &sorted_unique(srv_headers),
        &sorted_unique(action_headers),
        &sorted_unique(dependencies),
    );
    let guard_name = format!("{}_H", package_name.to_uppercase().replace('-', "_"));

    let mut content = String::new();

    // Header guard
    content.push_str(&format!("#ifndef {}\n", guard_name));
    content.push_str(&format!("#define {}\n\n", guard_name));

    // Include nros core types (modular header)
    content.push_str("#include <rclc/types.h>\n\n");

    // Include dependency headers. Each dependency's umbrella header lives at
    // `<pkg>/<pkg>.h` (sibling directory to this one), so emit the full
    // relative path rather than `<pkg.h>` alone — the latter would only
    // work if the build system put every package directory directly on
    // the include path, which it doesn't.
    if !dependencies.is_empty() {
        content.push_str("// Dependencies\n");
        for dep in dependencies {
            content.push_str(&format!("#include <{}/{}.h>\n", dep, dep));
        }
        content.push('\n');
    }

    // Include message headers
    if !msg_headers.is_empty() {
        content.push_str("// Messages\n");
        for header in msg_headers {
            content.push_str(&format!("#include \"msg/{}\"\n", header));
        }
        content.push('\n');
    }

    // Include service headers
    if !srv_headers.is_empty() {
        content.push_str("// Services\n");
        for header in srv_headers {
            content.push_str(&format!("#include \"srv/{}\"\n", header));
        }
        content.push('\n');
    }

    // Include action headers
    if !action_headers.is_empty() {
        content.push_str("// Actions\n");
        for header in action_headers {
            content.push_str(&format!("#include \"action/{}\"\n", header));
        }
        content.push('\n');
    }

    // End header guard
    content.push_str(&format!("#endif  // {}\n", guard_name));

    content
}

/// Clean generated bindings
pub fn clean_generated(output_dir: &Path, clean_config: bool, verbose: bool) -> Result<()> {
    // Remove output directory
    if output_dir.exists() {
        std::fs::remove_dir_all(output_dir)
            .wrap_err_with(|| format!("Failed to remove {}", output_dir.display()))?;
        if verbose {
            println!("Removed {}", output_dir.display());
        }
    }

    // Remove .cargo/config.toml if requested
    if clean_config {
        let config_path = Path::new(".cargo").join("config.toml");
        if config_path.exists() {
            std::fs::remove_file(&config_path)
                .wrap_err_with(|| format!("Failed to remove {}", config_path.display()))?;
            if verbose {
                println!("Removed {}", config_path.display());
            }
        }
    }

    Ok(())
}

/// Clean bindings in a project directory (for colcon integration)
///
/// This removes the target/ros2_bindings directory and related cache.
pub fn clean_bindings(project_root: &Path, verbose: bool) -> Result<()> {
    let bindings_dir = project_root.join("target").join("ros2_bindings");
    if bindings_dir.exists() {
        std::fs::remove_dir_all(&bindings_dir)
            .wrap_err_with(|| format!("Failed to remove {}", bindings_dir.display()))?;
        if verbose {
            println!("Removed {}", bindings_dir.display());
        }
    }
    Ok(())
}

/// Install package binaries and libraries to ament layout (for colcon integration)
pub fn install_to_ament(config: InstallConfig) -> Result<()> {
    use crate::ament_installer::{AmentInstaller, is_library_package};
    use cargo_metadata::MetadataCommand;
    use std::env;

    if config.verbose {
        eprintln!("Installing package to ament layout...");
    }

    // Save current directory and change to project root
    let original_dir = env::current_dir()?;
    env::set_current_dir(&config.project_root)?;

    // Read package metadata
    let mut metadata_cmd = MetadataCommand::new();

    // Use build_base provided by colcon to locate config file
    let config_file = config.build_base.join("ros2_cargo_config.toml");

    if config.verbose {
        eprintln!("Using config file: {}", config_file.display());
    }

    if config_file.exists() {
        metadata_cmd.other_options(vec![
            "--config".to_string(),
            config_file.display().to_string(),
        ]);
    }

    let metadata = metadata_cmd
        .exec()
        .wrap_err("Failed to read Cargo metadata")?;

    let root_package = metadata
        .root_package()
        .ok_or_else(|| eyre!("No root package found in Cargo.toml"))?;

    let package_name = root_package.name.clone();
    let target_dir = metadata.target_directory.clone().into_std_path_buf();
    let is_lib_only = is_library_package(&config.project_root)?;

    let installer = AmentInstaller::new(
        config.install_base.clone(),
        package_name,
        config.project_root.clone(),
        target_dir,
        config.verbose,
        config.profile.clone(),
    );

    let result = installer.install(is_lib_only);

    env::set_current_dir(original_dir)?;

    result
}

#[cfg(test)]
mod tests {
    use super::{
        collect_interface_files, generate_cpp_umbrella_header, generate_umbrella_header,
        replace_outside_strings, rewrite_package_links,
    };
    use std::fs;

    /// Issue 2404 -- a workspace interface package is in a node's interface
    /// closure when the caller hands over the project's search path, with no
    /// `NROS_INTERFACE_SEARCH_PATH` in the environment.
    #[test]
    fn the_search_path_argument_finds_a_workspace_interface_package() {
        let td = tempfile::tempdir().unwrap();
        let src = td.path().join("src");
        let msgs = src.join("ws_msgs");
        fs::create_dir_all(msgs.join("msg")).unwrap();
        fs::write(msgs.join("msg/Reading.msg"), "int32 value\n").unwrap();
        fs::write(
            msgs.join("package.xml"),
            "<package format=\"3\"><name>ws_msgs</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"a@b\">a</maintainer>\
             <license>MIT</license><member_of_group>rosidl_interface_packages</member_of_group>\
             <export><build_type>ament_cmake</build_type></export></package>\n",
        )
        .unwrap();
        let node = src.join("node_pkg");
        fs::create_dir_all(&node).unwrap();
        fs::write(
            node.join("package.xml"),
            "<package format=\"3\"><name>node_pkg</name><version>0.1.0</version>\
             <description>t</description><maintainer email=\"a@b\">a</maintainer>\
             <license>MIT</license><depend>ws_msgs</depend></package>\n",
        )
        .unwrap();
        let xml = node.join("package.xml");
        let with =
            super::resolve_interface_package_names_in(&xml, Some(src.to_str().unwrap())).unwrap();
        assert!(with.contains(&"ws_msgs".to_string()), "{with:?}");
        let without = super::resolve_interface_package_names_in(&xml, None).unwrap();
        assert!(!without.contains(&"ws_msgs".to_string()), "{without:?}");
    }

    /// Issue 1909 — the C/C++ emitters' hashes are the ones Jazzy SHIPS
    /// (`/opt/ros/jazzy/share/<pkg>/<kind>/<Name>.json`, `type_hashes[0]`), not
    /// the phase-304 placeholder. `Header` reaches `builtin_interfaces/Time`
    /// through the resolver, so the cross-package path is exercised too.
    #[test]
    fn c_cpp_type_hashes_match_what_jazzy_ships() {
        use super::{c_message_type_hash, c_service_type_hash};
        use rosidl_codegen::RosEdition;
        let parse = |t: &str| rosidl_parser::parse_message(t).unwrap();
        let time = parse("int32 sec\nuint32 nanosec\n");
        let resolve = move |fqn: &str| (fqn == "builtin_interfaces/msg/Time").then(|| time.clone());
        let none = |_: &str| None;

        let string = parse("string data\n");
        assert_eq!(
            c_message_type_hash(RosEdition::Jazzy, "std_msgs", "String", &string, &none).unwrap(),
            "RIHS01_df668c740482bbd48fb39d76a70dfd4bd59db1288021743503259e948f6b1a18"
        );
        let header = parse("builtin_interfaces/Time stamp\nstring frame_id\n");
        assert_eq!(
            c_message_type_hash(RosEdition::Jazzy, "std_msgs", "Header", &header, &resolve)
                .unwrap(),
            "RIHS01_f49fb3ae2cf070f793645ff749683ac6b06203e41c891e17701b1cb597ce6a01"
        );
        // An unresolvable nested type is an ERROR, never a plausible hash.
        assert!(
            c_message_type_hash(RosEdition::Jazzy, "std_msgs", "Header", &header, &none).is_err()
        );
        let add = rosidl_parser::parse_service("int64 a\nint64 b\n---\nint64 sum\n").unwrap();
        assert_eq!(
            c_service_type_hash(
                RosEdition::Jazzy,
                "example_interfaces",
                "AddTwoInts",
                &add,
                &resolve
            )
            .unwrap(),
            "RIHS01_e118de6bf5eeb66a2491b5bda11202e7b68f198d6f67922cf30364858239c81a"
        );
        // Humble keeps its sentinel.
        assert_eq!(
            c_message_type_hash(RosEdition::Humble, "std_msgs", "String", &string, &none).unwrap(),
            "TypeHashNotSupported"
        );
    }

    /// Issue 1821 — an umbrella header is a function of its input SETS. Callers
    /// collected the dependency list from a hash set, so two runs of one binary
    /// emitted `#include`s in different orders and `write_if_changed` saw a
    /// changed file every time.
    #[test]
    fn umbrella_headers_do_not_depend_on_input_order() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let none: Vec<String> = Vec::new();
        let (m1, m2) = (s(&["b.h", "a.h"]), s(&["a.h", "b.h", "a.h"]));
        let (v1, v2) = (s(&["y.h", "x.h"]), s(&["x.h", "y.h"]));
        let (d1, d2) = (
            s(&["geometry_msgs", "builtin_interfaces"]),
            s(&["builtin_interfaces", "geometry_msgs"]),
        );
        assert_eq!(
            generate_umbrella_header("p", &m1, &v1, &none, &d1),
            generate_umbrella_header("p", &m2, &v2, &none, &d2)
        );
        assert_eq!(
            generate_cpp_umbrella_header("p", &m1, &v1, &none, &d1),
            generate_cpp_umbrella_header("p", &m2, &v2, &none, &d2)
        );
        let c = generate_umbrella_header("p", &m1, &none, &none, &d1);
        assert!(
            c.find("builtin_interfaces/").unwrap() < c.find("geometry_msgs/").unwrap(),
            "{c}"
        );
    }

    /// Issue 1455 — `links` is the third identity axis, and a rename must move
    /// it. The shipped `nros-builtin-interfaces-clock` carried the ament value,
    /// so a consumer's own `builtin_interfaces` collided with it at resolve
    /// time.
    #[test]
    fn rewrite_package_links_follows_the_shipped_crate_name() {
        let manifest = concat!(
            "[package]\n",
            "name = \"nros-builtin-interfaces-clock\"\n",
            "version = \"0.0.0\"\n",
            "edition = \"2021\"\n",
            "links = \"nros_msgs_builtin_interfaces\"\n",
            "\n",
            "[dependencies]\n",
            "heapless = \"0.8\"\n",
        );
        let out = rewrite_package_links(
            manifest,
            &rosidl_codegen::BoundInventory::links_key("nros-builtin-interfaces-clock"),
        );
        assert!(
            out.contains("links = \"nros_msgs_nros_builtin_interfaces_clock\"\n"),
            "links did not follow the crate name: {out}"
        );
        assert!(!out.contains("links = \"nros_msgs_builtin_interfaces\""));
        // Everything else is untouched.
        assert!(out.contains("name = \"nros-builtin-interfaces-clock\"\n"));
        assert!(out.contains("heapless = \"0.8\"\n"));
    }

    /// A pre-phase-403 generated tree has no bounds `build.rs`, so there is no
    /// channel for a `links` key to carry. The rewrite must not invent one — a
    /// crate claiming a graph-global name while emitting nothing is strictly
    /// worse than not claiming it.
    #[test]
    fn rewrite_package_links_never_adds_a_missing_key() {
        let manifest = "[package]\nname = \"nros-lifecycle-msgs\"\nversion = \"0.0.0\"\n";
        assert_eq!(rewrite_package_links(manifest, "nros_msgs_x"), manifest);
    }

    /// `links` means something only in `[package]`. A dependency that happens to
    /// be named `links` must survive.
    #[test]
    fn rewrite_package_links_is_scoped_to_the_package_table() {
        let manifest = concat!(
            "[package]\n",
            "name = \"a\"\n",
            "links = \"nros_msgs_a\"\n",
            "\n",
            "[dependencies]\n",
            "links = { version = \"0.1\" }\n",
        );
        let out = rewrite_package_links(manifest, "nros_msgs_nros_a");
        assert!(out.contains("links = \"nros_msgs_nros_a\"\n"));
        assert!(
            out.contains("links = { version = \"0.1\" }\n"),
            "a dependency named `links` was rewritten: {out}"
        );
    }

    /// The whole point: two crates generated from ONE ament package still
    /// collide when they ship under the SAME name, and stop colliding only when
    /// the names differ. The key is a function of the final name and nothing
    /// else.
    #[test]
    fn links_key_separates_renamed_copies_and_still_joins_identical_ones() {
        let links_key = rosidl_codegen::BoundInventory::links_key;
        assert_ne!(
            links_key("nros-builtin-interfaces-clock"),
            links_key("builtin_interfaces"),
        );
        assert_ne!(
            links_key("nros-builtin-interfaces-clock"),
            links_key("nros-builtin-interfaces-diag"),
        );
        // Same final name, two output trees — a REAL collision, still reported.
        assert_eq!(
            links_key("nros-builtin-interfaces"),
            links_key("nros-builtin-interfaces"),
        );
    }

    /// The `--rename` pass rewrites every generated `.rs` through
    /// [`replace_outside_strings`], so anything it mangles lands in the
    /// COMMITTED interface trees. It used to copy byte-by-byte via
    /// `bytes[i] as char` — a latin-1 decode — which turned the em dash and
    /// box-drawing rules in the codegen banners into mojibake, once per pass.
    #[test]
    fn replace_outside_strings_preserves_non_ascii() {
        let src = "// phase-303 — DHEADER ─── banner …\nuse rcl_interfaces::msg::X;\n";
        let out = replace_outside_strings(src, "rcl_interfaces::", "nros_rcl_interfaces::");
        assert_eq!(
            out,
            "// phase-303 — DHEADER ─── banner …\nuse nros_rcl_interfaces::msg::X;\n"
        );
    }

    /// Idempotence across passes is the half that produced the DOUBLE-encoded
    /// files: `fix_rust_idents_recursive` calls this once per matching rename,
    /// so a file naming two renamed packages went through twice.
    #[test]
    fn replace_outside_strings_is_stable_over_repeated_passes() {
        let src = "// — ─\nuse std_msgs::msg::Header;\nuse builtin_interfaces::msg::Time;\n";
        let once = replace_outside_strings(src, "std_msgs::", "nros_std_msgs::");
        let twice =
            replace_outside_strings(&once, "builtin_interfaces::", "nros_builtin_interfaces::");
        assert!(
            twice.starts_with("// — ─\n"),
            "non-ASCII drifted: {twice:?}"
        );
        assert!(twice.contains("use nros_std_msgs::msg::Header;"));
        assert!(twice.contains("use nros_builtin_interfaces::msg::Time;"));
    }

    /// The literal-skipping behaviour this function exists for: a DDS
    /// `TYPE_NAME` keeps the ROS package name even when the crate is renamed.
    #[test]
    fn replace_outside_strings_skips_string_literals() {
        let src = "const T: &str = \"rcl_interfaces::msg::X\";\nuse rcl_interfaces::msg::X;\n";
        let out = replace_outside_strings(src, "rcl_interfaces::", "nros_rcl_interfaces::");
        assert!(out.contains("\"rcl_interfaces::msg::X\""));
        assert!(out.contains("use nros_rcl_interfaces::msg::X;"));
    }

    /// phase-306 W2 (issue 0258): the resolve-deps file collector must skip
    /// rosidl-derived `srv/<Srv>_{Request,Response,Event}.msg` siblings (as
    /// shipped by installed AMENT packages, e.g. Humble's nav_msgs) while
    /// keeping every genuine source interface.
    #[test]
    fn collect_interface_files_filters_derived_srv_siblings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let share = dir.path();
        fs::create_dir_all(share.join("msg")).unwrap();
        fs::create_dir_all(share.join("srv")).unwrap();

        // Genuine source interfaces.
        fs::write(share.join("msg/Odometry.msg"), "int32 x\n").unwrap();
        fs::write(share.join("srv/GetMap.srv"), "---\nint32 y\n").unwrap();
        // rosidl-derived siblings of GetMap.srv (Humble ships
        // Request/Response; later editions add Event).
        fs::write(share.join("srv/GetMap_Request.msg"), "\n").unwrap();
        fs::write(share.join("srv/GetMap_Response.msg"), "int32 y\n").unwrap();
        fs::write(share.join("srv/GetMap_Event.msg"), "\n").unwrap();
        // Suffix-shaped stem WITHOUT a matching .srv — must be kept.
        fs::write(share.join("msg/Lone_Request.msg"), "int32 z\n").unwrap();
        // The `.idl` rosidl_adapter generates beside the `.srv`: no definition.
        fs::write(
            share.join("srv/GetMap.idl"),
            "// generated from rosidl_adapter/resource/srv.idl.em\n",
        )
        .unwrap();

        let files = collect_interface_files(share).expect("collect");
        let names: Vec<&str> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();

        assert_eq!(names, ["Lone_Request.msg", "Odometry.msg", "GetMap.srv"]);
    }

    /// RFC-0152 -- a type a package ships ONLY as a hand-written `.idl` is
    /// collected; an `.idl` beside its native file, or one `rosidl_adapter`
    /// generated, is not (the native file is the definition).
    #[test]
    fn collect_interface_files_keeps_an_idl_only_type() {
        let dir = tempfile::tempdir().expect("tempdir");
        let share = dir.path();
        fs::create_dir_all(share.join("msg")).unwrap();
        fs::create_dir_all(share.join("srv")).unwrap();
        fs::write(share.join("msg/Native.msg"), "int32 x\n").unwrap();
        fs::write(
            share.join("msg/Native.idl"),
            "// generated from rosidl_adapter/resource/msg.idl.em\nmodule p { };\n",
        )
        .unwrap();
        fs::write(
            share.join("msg/Generated.idl"),
            "// generated from rosidl_adapter/resource/msg.idl.em\nmodule p { };\n",
        )
        .unwrap();
        fs::write(share.join("msg/OnlyIdl.idl"), "module p { };\n").unwrap();
        fs::write(share.join("srv/OnlyIdlSrv.idl"), "module p { };\n").unwrap();
        // A `.msg` a same-package `.idl`-only service derives is still dropped.
        fs::write(share.join("srv/OnlyIdlSrv_Request.msg"), "\n").unwrap();

        let files = collect_interface_files(share).expect("collect");
        let names: Vec<String> = files
            .iter()
            .map(|p| {
                let rel = p.strip_prefix(share).unwrap();
                rel.to_string_lossy().into_owned()
            })
            .collect();
        assert_eq!(
            names,
            ["msg/Native.msg", "msg/OnlyIdl.idl", "srv/OnlyIdlSrv.idl"],
            "{names:?}"
        );
    }
}

#[cfg(test)]
mod bundled_interface_packages_tests {
    /// Issue 1304 — the names the `<depend>` preflight resolves through. Asserts
    /// the two the shipped C++ template needs, and the SHAPE (a ROS name, no
    /// `nros-` crate prefix): `packages/interfaces/` carries the other spelling,
    /// and mixing them is how `std_msgs` read as unresolved.
    #[test]
    fn the_bundled_set_names_std_msgs_by_its_ros_name() {
        let got = super::bundled_interface_packages();
        assert!(
            got.contains("std_msgs"),
            "bundled set must name std_msgs; got {got:?}"
        );
        assert!(
            got.contains("builtin_interfaces"),
            "bundled set must name builtin_interfaces; got {got:?}"
        );
        assert!(
            !got.iter().any(|n| n.starts_with("nros-")),
            "bundled names are ROS names, not crate names; got {got:?}"
        );
    }
}

/// RFC-0104 D5 / issue 1780 — the cmake and west roads' half: the witness the
/// configure compares against the generated output's record.
#[cfg(test)]
mod ament_witness_tests {
    use super::*;
    use rosidl_codegen::ament_stamp::Stamp;
    use std::fs;

    /// An args file for a package whose interface files live in `share/` and
    /// whose generated output (and record) goes to `out/`.
    fn args_for(root: &std::path::Path) -> std::path::PathBuf {
        let share = root.join("share/zz_issue1780_msgs");
        fs::create_dir_all(share.join("msg")).unwrap();
        fs::write(
            share.join("package.xml"),
            "<package><name>zz_issue1780_msgs</name><version>1.0.0</version></package>\n",
        )
        .unwrap();
        fs::write(share.join("msg/Foo.msg"), "int32 a\n").unwrap();
        let args = root.join("args.json");
        fs::write(
            &args,
            serde_json::json!({
                "package_name": "zz_issue1780_msgs",
                "output_dir": root.join("out"),
                "interface_files": [share.join("msg/Foo.msg")],
            })
            .to_string(),
        )
        .unwrap();
        args
    }

    fn parse(args: &std::path::Path) -> GenerateCArgs {
        serde_json::from_str(&fs::read_to_string(args).unwrap()).unwrap()
    }

    #[test]
    fn witness_matches_the_record_until_the_inputs_move() {
        let t = tempfile::tempdir().unwrap();
        let args = args_for(t.path());
        let witness = t.path().join("args.ament.toml");

        // Nothing generated yet: the witness is written, nothing is "moved".
        assert_eq!(write_ament_witness(&args, &witness).unwrap(), None);
        // What generation records is byte-identical to the witness — the cmake
        // predicate compares the two files' CONTENT.
        record_ament_stamp(&parse(&args)).unwrap();
        let record = Stamp::path_in(&t.path().join("out"));
        assert_eq!(fs::read(&witness).unwrap(), fs::read(&record).unwrap());

        // Negative control: unchanged inputs, no line, no rewrite.
        let before = fs::metadata(&witness).unwrap().modified().unwrap();
        assert_eq!(write_ament_witness(&args, &witness).unwrap(), None);
        assert_eq!(fs::metadata(&witness).unwrap().modified().unwrap(), before);

        // The issue-1780 move: a field added. The witness now disagrees with
        // the record and the configure log names the package.
        fs::write(
            t.path().join("share/zz_issue1780_msgs/msg/Foo.msg"),
            "int32 a\nint32 m2_extra\n",
        )
        .unwrap();
        let line = write_ament_witness(&args, &witness)
            .unwrap()
            .expect("a moved line");
        assert!(
            line.contains("zz_issue1780_msgs") && line.contains("moved"),
            "{line}"
        );
        assert_ne!(fs::read(&witness).unwrap(), fs::read(&record).unwrap());

        // Regenerating writes the new record, and the two agree again.
        record_ament_stamp(&parse(&args)).unwrap();
        assert_eq!(fs::read(&witness).unwrap(), fs::read(&record).unwrap());
    }

    /// Issue 1825 on the cmake road: output recorded by ANOTHER emitter at the
    /// same codegen version (a pin bump between two releases) makes the
    /// configure regenerate, with the inputs untouched. The witness is stamped
    /// by whichever binary runs it, which through the front is the pinned one.
    #[test]
    fn output_from_another_emitter_regenerates_at_configure() {
        let t = tempfile::tempdir().unwrap();
        let args = args_for(t.path());
        let witness = t.path().join("args.ament.toml");
        record_ament_stamp(&parse(&args)).unwrap();
        let record = Stamp::path_in(&t.path().join("out"));
        let ours = Stamp::read(&record).unwrap();
        Stamp {
            emitter: "0".repeat(64),
            ..ours
        }
        .write(&record)
        .unwrap();

        let line = write_ament_witness(&args, &witness)
            .unwrap()
            .expect("output from another emitter must regenerate");
        assert!(line.contains("different emitter"), "{line}");
        assert_ne!(fs::read(&witness).unwrap(), fs::read(&record).unwrap());
    }
}

#[cfg(test)]
mod unresolved_dependency_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn unresolved(names: &[&str]) -> BTreeMap<String, PathBuf> {
        names
            .iter()
            .map(|n| (n.to_string(), PathBuf::from("/ws/src/node/package.xml")))
            .collect()
    }

    /// #6454 -- on a host without ROS the client libraries and build tools
    /// miss on every run; they are counted in one line, never listed.
    #[test]
    fn ros_build_and_runtime_packages_are_only_counted() {
        let r = unresolved_report(&unresolved(&["ament_cmake", "rclcpp", "rcutils"]), None)
            .expect("something is unresolved");
        assert_eq!(
            r,
            "3 ROS build/runtime packages not on the search path, which hold no interfaces \
             (ament_cmake, rclcpp, rcutils)\n"
        );
    }

    /// Anything else is named, with its declarer, the list searched and the
    /// remedy.
    #[test]
    fn any_other_unresolved_dependency_is_named_with_its_declarer() {
        let r = unresolved_report(
            &unresolved(&["eigen", "foo_msgs", "rclcpp"]),
            Some("/ws/src;/ws/external"),
        )
        .unwrap();
        for want in [
            "2 dependencies resolved nowhere",
            "eigen     declared by /ws/src/node/package.xml",
            "foo_msgs  declared by /ws/src/node/package.xml",
            "    /ws/src\n    /ws/external\n",
            "package_paths",
            "and 1 ROS build/runtime package not on the search path",
        ] {
            assert!(r.contains(want), "missing {want:?} in:\n{r}");
        }
        assert!(unresolved_report(&BTreeMap::new(), None).is_none());
    }

    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn pkg(name: &str, deps: &[&str], interface: bool) -> String {
        let deps: String = deps
            .iter()
            .map(|d| format!("<depend>{d}</depend>"))
            .collect();
        let group = if interface {
            "<member_of_group>rosidl_interface_packages</member_of_group>"
        } else {
            ""
        };
        format!(
            "<?xml version=\"1.0\"?><package format=\"3\"><name>{name}</name>\
             <version>0.0.0</version><description>t</description>\
             <maintainer email=\"t@t\">t</maintainer><license>MIT</license>{deps}{group}\
             </package>"
        )
    }

    /// A type to generate that nests a type from a package that resolved
    /// nowhere is refused, naming the field; an unresolved system dependency
    /// alone is not.
    #[test]
    fn a_field_of_an_unresolved_package_refuses_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        write(
            &ws.join("w6454a_msgs/package.xml"),
            &pkg("w6454a_msgs", &["w6454_missing_msgs"], true),
        );
        write(
            &ws.join("w6454a_msgs/msg/A.msg"),
            "w6454_missing_msgs/Foo f\nint32 x\n",
        );
        write(
            &ws.join("w6454b_msgs/package.xml"),
            &pkg("w6454b_msgs", &[], true),
        );
        write(&ws.join("w6454b_msgs/msg/B.msg"), "int32 y\n");
        let run = |dep: &str| {
            let leaf = tmp.path().join(format!("leaf-{dep}"));
            write(
                &leaf.join("package.xml"),
                &pkg("leaf", &[dep, "eigen", "rclcpp"], false),
            );
            generate_cpp_from_package_xml(GenerateCStandaloneConfig {
                manifest_path: leaf.join("package.xml"),
                output_dir: tmp.path().join(format!("out-{dep}")),
                force: true,
                verbose: false,
                ros_edition: "humble".to_string(),
                codegen_config: None,
                interface_search_path: Some(ws.display().to_string()),
            })
        };
        let err = run("w6454a_msgs").expect_err("A nests a type nothing provides");
        let text = format!("{err:#}");
        assert!(
            text.contains("w6454a_msgs/msg/A.f: w6454_missing_msgs/Foo")
                && text.contains(
                    "error[NROS-0044]: interface package `w6454_missing_msgs` cannot be read"
                )
                && text.contains("wanted by: w6454a_msgs")
                && text.contains("(NROS_INTERFACE_SEARCH_PATH)"),
            "{text}"
        );
        run("w6454b_msgs").expect("an unresolved `eigen` alone is reported, not refused");
        assert!(tmp.path().join("out-w6454b_msgs/w6454b_msgs").is_dir());
    }

    /// Generate the C++ bindings of a leaf depending on `user`, over `ws`.
    fn generate_leaf(tmp: &Path, ws: &Path, user: &str) -> Result<()> {
        let leaf = tmp.join("leaf");
        write(&leaf.join("package.xml"), &pkg("leaf", &[user], false));
        generate_cpp_from_package_xml(GenerateCStandaloneConfig {
            manifest_path: leaf.join("package.xml"),
            output_dir: tmp.join("out"),
            force: true,
            verbose: false,
            ros_edition: "humble".to_string(),
            codegen_config: None,
            interface_search_path: Some(ws.display().to_string()),
        })
    }

    // GitHub #6336 -- RFC-0152 D6 reason 4, on the Rust generator.
    /// A file that does not parse stops the Rust bindings with NROS-0044,
    /// naming the file and its line.
    #[test]
    fn a_file_that_does_not_parse_is_said_on_the_rust_road() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        write(
            &ws.join("w6336p_msgs/package.xml"),
            &pkg("w6336p_msgs", &[], true),
        );
        write(&ws.join("w6336p_msgs/msg/P.msg"), "int32 x\nint32[q] y\n");
        let leaf = tmp.path().join("leaf");
        write(
            &leaf.join("package.xml"),
            &pkg("leaf", &["w6336p_msgs"], false),
        );
        let err = generate_from_package_xml(GenerateConfig {
            manifest_path: leaf.join("package.xml"),
            output_dir: tmp.path().join("out"),
            generate_config: false,
            nano_ros_path: None,
            nano_ros_git: false,
            force: true,
            verbose: false,
            ros_edition: "humble".to_string(),
            renames: Default::default(),
            codegen_config: None,
            interface_search_path: Some(ws.display().to_string()),
        })
        .expect_err("P.msg does not parse");
        let text = format!("{err:#}");
        let file = ws.join("w6336p_msgs/msg/P.msg");
        assert!(
            text.contains(&format!(
                "error[NROS-0044]: interface package `w6336p_msgs` cannot be read: {}:2 does not \
                 parse",
                file.display()
            )),
            "{text}"
        );
    }

    // GitHub #6336 -- RFC-0152 D6 reason 2.
    /// A type nesting one from a package that is on the list but declares no
    /// interfaces is refused with that reason, not as "not found".
    #[test]
    fn a_field_of_a_package_with_no_interfaces_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        write(
            &ws.join("w6336u_msgs/package.xml"),
            &pkg("w6336u_msgs", &["w6336_empty"], true),
        );
        write(&ws.join("w6336u_msgs/msg/U.msg"), "w6336_empty/Foo f\n");
        write(
            &ws.join("w6336_empty/package.xml"),
            &pkg("w6336_empty", &[], false),
        );
        let text = format!(
            "{:#}",
            generate_leaf(tmp.path(), &ws, "w6336u_msgs").expect_err("Foo is nowhere")
        );
        let dir = ws.join("w6336_empty");
        assert!(
            text.contains(&format!(
                "error[NROS-0044]: interface package `w6336_empty` cannot be read: it is at {}, \
                 and declares no interfaces",
                dir.display()
            )) && text.contains("rosidl_generate_interfaces")
                && text.contains("wanted by: w6336u_msgs"),
            "{text}"
        );
        assert!(!text.contains("not on the search list"), "{text}");
    }

    // GitHub #6336 -- RFC-0152 D6 reason 3.
    /// A type nesting one from a package whose own CMake fails in the
    /// recording configure is refused with CMake's message, not as "not found".
    #[test]
    fn a_field_of_a_package_whose_cmake_fails_quotes_cmake() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        write(
            &ws.join("w6336v_msgs/package.xml"),
            &pkg("w6336v_msgs", &["w6336_broken_msgs"], true),
        );
        write(
            &ws.join("w6336v_msgs/msg/V.msg"),
            "w6336_broken_msgs/Bar b\n",
        );
        write(
            &ws.join("w6336_broken_msgs/package.xml"),
            &pkg("w6336_broken_msgs", &[], true),
        );
        write(&ws.join("w6336_broken_msgs/msg/Bar.msg"), "int32 x\n");
        write(
            &ws.join("w6336_broken_msgs/CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.16)\nproject(w6336_broken_msgs NONE)\n\
             message(FATAL_ERROR \"w6336-recording-says-no\")\n",
        );
        let text = format!(
            "{:#}",
            generate_leaf(tmp.path(), &ws, "w6336v_msgs").expect_err("its list is unknown")
        );
        assert!(
            text.contains(
                "error[NROS-0044]: interface package `w6336_broken_msgs` cannot be read: it is at"
            ) && text.contains("its interface list could not be read")
                && text.contains("w6336-recording-says-no")
                && text.contains("wanted by: w6336v_msgs"),
            "{text}"
        );
        assert!(!text.contains("not on the search list"), "{text}");
    }
}
