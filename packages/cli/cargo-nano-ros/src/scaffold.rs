//! Project scaffolder — promoted out of `main.rs` so `nros-cli` and any
//! other front-end can share it.
//!
//! Emits a colcon-compatible package per `<lang> × <platform>`, whose node is
//! the `--template` role ([`Role`], phase-517 W12): the in-tree role example
//! for that language and shape, under the package's names.

use nros_lang::Language;

pub use crate::node_role::Role;
use crate::node_role::{Names, render};

use eyre::{Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
};

// Issue 1659 — the CLI's one spelling of a `git` spawn (shared with
// `nros-cli-core`, which this crate does not depend on, by `include!`).
include!("../../../tooling/nros-build-paths/src/git_env.rs");

/// What a scaffold writes into `package.xml` beyond its name — the
/// `ros2 pkg create` flags `nros new` takes (phase-517 W12): `--description`,
/// `--license`, `--maintainer-name`, `--maintainer-email` and
/// `--dependencies`.
#[derive(Debug, Clone, Default)]
pub struct PackageMeta {
    /// `<description>`; `None` writes the scaffold's own one-liner.
    pub description: Option<String>,
    /// `<license>`; `None` is `Apache-2.0`.
    pub license: Option<String>,
    /// `<maintainer>`; `None` asks `git config` (issue 0249).
    pub maintainer_name: Option<String>,
    pub maintainer_email: Option<String>,
    /// Extra `<depend>` rows, after the role's own interface package.
    pub dependencies: Vec<String>,
}

/// The scaffold's `package.xml` (format 3): `depends` first (the role's
/// interface package), then `meta.dependencies`, each once.
fn package_xml(
    name: &str,
    default_description: &str,
    meta: &PackageMeta,
    depends: &[&str],
    build_type: &str,
) -> String {
    let mut deps: Vec<&str> = Vec::new();
    for d in depends
        .iter()
        .copied()
        .chain(meta.dependencies.iter().map(String::as_str))
    {
        if !deps.contains(&d) {
            deps.push(d);
        }
    }
    let depend_rows: String = deps
        .iter()
        .map(|d| format!("  <depend>{d}</depend>\n"))
        .collect();
    format!(
        r#"<?xml version="1.0"?>
<package format="3">
  <name>{name}</name>
  <version>0.1.0</version>
  <description>{description}</description>
  {maintainer}
  <license>{license}</license>
{depend_rows}  <export>
    <build_type>{build_type}</build_type>
  </export>
</package>
"#,
        description = meta.description.as_deref().unwrap_or(default_description),
        maintainer = maintainer_xml(meta),
        license = meta.license.as_deref().unwrap_or("Apache-2.0"),
    )
}

/// Issue 0249 — maintainer line for generated `package.xml`. Taken from
/// `--maintainer-name` / `--maintainer-email` when given, else from
/// `git config user.name`/`user.email` so scaffolded packages carry the real
/// author; falls back to an instructional placeholder (never `TODO@todo.com`,
/// which shipped verbatim through colcon/bloom surfaces).
fn maintainer_xml(meta: &PackageMeta) -> String {
    fn git_config(key: &str) -> Option<String> {
        let out = nros_git_command("git")
            .args(["config", key])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let v = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!v.is_empty()).then_some(v)
    }
    let name = meta
        .maintainer_name
        .clone()
        .or_else(|| git_config("user.name"));
    let email = meta
        .maintainer_email
        .clone()
        .or_else(|| git_config("user.email"));
    match (name, email) {
        (Some(n), Some(e)) => format!(r#"<maintainer email="{e}">{n}</maintainer>"#),
        (Some(n), None) => format!(r#"<maintainer email="you@example.com">{n}</maintainer>"#),
        _ => r#"<maintainer email="you@example.com">Your Name</maintainer>"#.to_string(),
    }
}

/// The node's ROS name: `--node-name` (validated) or the package name with
/// `-` spelled `_`.
fn node_name_for(package: &str, given: Option<&str>) -> Result<String> {
    let node = given.map_or_else(|| package.replace('-', "_"), str::to_string);
    crate::node_role::validate_node_name(&node)
        .map_err(|e| eyre::eyre!("nros new --node-name: {e}"))?;
    Ok(node)
}

/// A component's node name: `--node-name`, else the role's demo node name.
fn component_node_name(cfg: &ComponentScaffoldConfig) -> Result<String> {
    node_name_for(cfg.template.demo_node_name(), cfg.node_name.as_deref())
}

#[derive(Debug, Clone)]
pub struct ComponentScaffoldConfig {
    pub name: String,
    /// The node role (`--template`).
    pub template: Role,
    /// The node's ROS name (`--node-name`); `None` is the package name with
    /// `-` spelled `_`.
    pub node_name: Option<String>,
    pub meta: PackageMeta,
    /// Source language. `rust` lands the planned-mode `nros::Component` shape;
    /// `c` / `cpp` land the typed component shape (RFC-0043) in the RFC-0048
    /// ament spelling: `find_package(nano_ros REQUIRED)` +
    /// `nano_ros_add_node(...)` + a `configure(::rclcpp::Node&)` (C++) /
    /// `RCLC_C_COMPONENT` (C) seam.
    ///
    /// phase-469 — an enum, not a string, so a typo is a parse error.
    pub lang: Language,
    pub force: bool,
    /// phase-531 W4 (RFC-0121 D4) — the package is written into a workspace's
    /// `src/` by `nros new`, whose builder generates the cargo root: no empty
    /// `[workspace]` table (it would make the package a root of its own), no
    /// folded `nros.toml`, and no standalone "Next steps" (the caller prints
    /// the workspace's).
    pub workspace_member: bool,
}

/// Scaffold a **planned-mode component** — a reusable nano-ros node compiled as
/// a *library* and linked into a system plan. It produces an `nros::Component`
/// impl plus a *folded*
/// `[component]` table in `nros.toml`. The platform + RMW are chosen later, at
/// Entry-package build time — not baked here.
///
/// The manifest is intentionally minimal: `[linkage]` is omitted (derived —
/// executable ← component short name, `exported_symbol` ← `nros_component_<n>`,
/// `crate_name` ← package) and `[overrides]` defaults to empty (Phase 172 W.3).
pub fn scaffold_component(cfg: &ComponentScaffoldConfig) -> Result<()> {
    scaffold_component_at(&PathBuf::from(&cfg.name), cfg)
}

/// [`scaffold_component`] into `dir` (the package is still named `cfg.name`).
pub fn scaffold_component_at(dir: &Path, cfg: &ComponentScaffoldConfig) -> Result<()> {
    match cfg.lang {
        Language::Rust => scaffold_component_rust(dir, cfg),
        Language::Cpp => scaffold_component_cpp(dir, cfg),
        Language::C => scaffold_component_c(dir, cfg),
    }
}

fn scaffold_component_rust(dir: &Path, cfg: &ComponentScaffoldConfig) -> Result<()> {
    let dir = dir.to_path_buf();
    if dir.exists() {
        if !cfg.force {
            bail!(
                "Directory '{}' already exists (use --force to overwrite)",
                cfg.name
            );
        }
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(dir.join("src"))?; // source-root: writes

    let crate_name = cfg.name.replace('-', "_");
    // The node's ROS name, which is also the component id's module segment.
    let module = &component_node_name(cfg)?;
    // The node TYPE. `nros::node!()` and `[package.metadata.nros.node] class`
    // both name it — the role's type (phase-517 W12). Not `Component`: that is
    // the trait it implements (phase-483 W2).
    let class_name = cfg.template.class();

    fs::write(
        dir.join("package.xml"),
        package_xml(
            &cfg.name,
            &format!("{} — nano-ros reusable component.", cfg.name),
            &cfg.meta,
            &[cfg.template.interface_package()],
            "nros_cargo",
        ),
    )?;

    let cargo_toml = format!(
        // See RFC-0040, RFC-0098, phase-517 W8.
        // source-root: writes
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

{workspace_table}# Node pkg shape — a library, with no binary target. `nros::node!()` exports the
# register / init / dispatch trampolines; an Entry pkg brings up the executor and
# spin loop via `nros::main!()`.
[lib]
path = "src/lib.rs"

# Platform/RMW-AGNOSTIC. The concrete backend is linked by the board crate the
# sibling Entry pkg deps, never named here; `rmw-cffi` is the vtable seam only.
[package.metadata.nros.node]
class = "{crate_name}::{class_name}"
name = "{module}"

# A reusable component is a library (rlib); the deployed system links it.
# nano-ros crates are not published to crates.io — `version = "*"` is
# only the patched left-hand side. Run `nros configure` to write the nros-managed
# [patch.crates-io] block redirecting `nros` to your nano-ros SDK, then
# `cargo build`. `nros` finds the SDK itself; `--nano-ros-path` names one.
[dependencies]
nros = {{ version = "*", default-features = false, features = [
    "alloc",
    "rmw-cffi",
    "macros",
] }}
nros-log = {{ version = "*", default-features = false }}
# Message crates come from package.xml: each <depend> on a message package
# becomes a `# nros-managed` path row below when you run `nros configure` (or
# `nros build`). Edit package.xml, not this table.
"#,
        name = cfg.name,
        workspace_table = if cfg.workspace_member {
            ""
        } else {
            "# Standalone-buildable: an empty [workspace] makes this its own Cargo root even\n\
             # when dropped under a colcon workspace's src/.\n[workspace]\n\n"
        },
    );
    fs::write(dir.join("Cargo.toml"), cargo_toml)?;

    // The role's node (phase-517 W12) — the same template every Rust scaffold
    // writes, so a component and a package of one role are one program.
    fs::write(dir.join("src/lib.rs"), rust_node_lib(cfg.template, module))?; // source-root: writes
    if cfg.workspace_member {
        return Ok(());
    }

    // Folded `[component]` manifest (Phase 172 W.1). Minimal — no `[linkage]`
    // (derived) and no `[overrides]` (defaults to empty). The `crate::module`
    // component id is required by `nros metadata --build`. The type path is
    // phase-307 W1 / issue 1412.
    let nros_toml = format!(
        r#"# nano-ros component manifest (planned mode). A reusable node linked into a
# system by `nros plan` and Entry codegen. See
# docs/design/0004-configuration-and-transports.md.

[component]
version = 1
package = "{name}"
component = "{crate_name}::{module}"
# The registered type's fully qualified path.
# Without it the metadata harness falls back to guessing
# `<crate>::<module>::Component`, which the shipping `nros::node!(Class)` shape
# (`impl Component for Class` at the crate root, no `Component`, no module segment)
# never matches — and the harness then fails to compile.
class = "{crate_name}::{class_name}"
language = "rust"

[component.metadata]
source_metadata = "metadata/{module}.json"
"#,
        name = cfg.name,
    );
    fs::write(dir.join("nros.toml"), nros_toml)?;

    println!("✓ Created nano-ros component '{}'", cfg.name);
    println!("  Component : {crate_name}::{module}");
    println!("  Kind      : planned-mode (library, linked by an Entry pkg)");
    println!();
    println!("Next steps:");
    println!("  cd {}", cfg.name);
    println!("  # add this package to a workspace's [system].components, then:");
    // Issue 2394: `nros build` runs `nros configure`, whose first phase
    // refreshes every missing or stale source-metadata sidecar
    // (`metadata_refresh::refresh_stale_sidecars`); that needs no native image.
    println!("  nros build   # builds it and records its source metadata");

    Ok(())
}

/// The `DEPLOY` a C/C++ node package's `nano_ros_add_node` names, with the
/// comment that explains it.
///
/// A standalone component also builds a single-node Linux ELF through the
/// typed carrier. A WORKSPACE member names no deploy target at all (RFC-0121
/// D4: a node package names no board): the bringup's image is the deployment,
/// and `nros build` reads a `DEPLOY` token as the board the package belongs
/// to, so a member saying `DEPLOY linux` was left out of every non-Linux
/// cmake root ("no cmake packages in this workspace").
fn node_deploy(cfg: &ComponentScaffoldConfig) -> (&'static str, &'static str) {
    if cfg.workspace_member {
        ("", "")
    } else {
        (
            " `DEPLOY linux` also builds a\n# standalone runnable single-node ELF via the typed carrier.",
            "\n    DEPLOY  linux",
        )
    }
}

/// Scaffold a **C++ Node pkg** — typed component (RFC-0043). Emits the
/// RFC-0048 ament surface (`find_package(nano_ros)` + `nano_ros_add_node`) and a
/// `<UserClass>::configure(::rclcpp::Node&)` real-callback body in the
/// `<pkg>::` namespace per §212.L.4 (class prefix must equal `PROJECT_NAME`).
/// `configure` creates a `Publisher` + binds a member timer callback by
/// identity (no string descriptor, no interpreter) — the typed Entry
/// constructs the object + calls `configure(node)` on the real executor.
fn scaffold_component_cpp(dir: &Path, cfg: &ComponentScaffoldConfig) -> Result<()> {
    let dir = dir.to_path_buf();
    if dir.exists() {
        if !cfg.force {
            bail!(
                "Directory '{}' already exists (use --force to overwrite)",
                cfg.name
            );
        }
        fs::remove_dir_all(&dir)?;
    }
    // Header lives at `include/<pkg>/<Class>.hpp` so the typed Entry can
    // `#include "<pkg>/<Class>.hpp"` (nano_ros_node_register adds `include/`).
    fs::create_dir_all(dir.join("src"))?; // source-root: writes
    fs::create_dir_all(dir.join("include").join(cfg.name.replace('-', "_")))?;

    // Pkg name → namespace + class. `my-talker` → ns `my_talker`, class
    // the role's class. §212.L.4 class prefix must equal
    // PROJECT_NAME (sanitised), so the namespace = the sanitised pkg name.
    let pkg_sym = cfg.name.replace('-', "_");
    let class_name = cfg.template.class();
    let node_name = &component_node_name(cfg)?;
    let iface = cfg.template.interface_package();
    let (deploy_note, deploy_arg) = node_deploy(cfg);

    fs::write(
        dir.join("package.xml"),
        package_xml(
            &cfg.name,
            &format!("{} — nano-ros C++ Node pkg.", cfg.name),
            &cfg.meta,
            &[iface],
            "nros_cmake",
        ),
    )?;

    let cmake = format!(
        // See RFC-0043.
        r#"cmake_minimum_required(VERSION 3.22)
# §212.L.4 — class prefix must equal PROJECT_NAME.
project({pkg_sym} VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package({iface} REQUIRED)

# Typed component. No add_executable, no `main()`; the linked
# Entry pkg's typed runtime constructs this class + calls `configure(node)`
# on the real executor.{deploy_note}
nano_ros_add_node({node_name} CLASS {pkg_sym}::{class_name}
    SOURCES src/{class_name}.cpp{deploy_arg})

# The verb generated the package.xml `<depend>` closure as INTERFACE libs
# (`{iface}__nano_ros_cpp` etc.) carrying the generated headers' include
# dirs + FFI-glue link. The typed component's messages need them.
target_link_libraries({pkg_sym}_{node_name}_component
    PUBLIC {iface}__nano_ros_cpp)
"#,
    );
    fs::write(dir.join("CMakeLists.txt"), cmake)?;

    // The role's typed component (phase-517 W12). The header lives at
    // `include/<pkg>/<Class>.hpp` so the typed Entry can
    // `#include "<pkg>/<Class>.hpp"` (nano_ros_node_register adds `include/`).
    write_typed_component(
        Language::Cpp,
        cfg.template,
        &pkg_sym,
        node_name,
        &dir.join("src"), // source-root: writes
        &dir.join("include").join(&pkg_sym),
        &format!("{pkg_sym}/{class_name}.hpp"),
    )?;
    write_codegen_caps(&dir, cfg.template)?;

    if cfg.workspace_member {
        return Ok(());
    }
    println!("✓ Created nano-ros C++ Node pkg '{}'", cfg.name);
    println!("  Class     : {pkg_sym}::{class_name}");
    println!("  Node      : {node_name}");
    // See RFC-0043.
    println!("  Kind      : typed component");
    println!();
    println!("Next steps:");
    println!("  cd {}", cfg.name);
    println!("  # Solo build:");
    println!("  cmake -S . -B build");
    println!("  #   (the `nros` on PATH finds its own SDK; to name one explicitly");
    println!("  #    add -DNROS_REPO_DIR=<path-to-nano-ros>)");
    println!("  cmake --build build");
    println!();
    println!("  # Or add it as a SUBDIR in a workspace root that calls");
    println!("  # nano_ros_workspace(...), then build the workspace.");

    Ok(())
}

/// Scaffold a **C Node pkg** — typed component (RFC-0043). Emits a
/// `RCLC_C_COMPONENT(<state>, <configure>)` factory/configure seam: a raw
/// `/chatter` publisher + 1 Hz timer that publishes a CDR-encoded Int32. The
/// typed Entry's `__nros_c_component_<pkg>_{create,configure}` calls run it on
/// the real executor — no declarative descriptor, no interpreter.
fn scaffold_component_c(dir: &Path, cfg: &ComponentScaffoldConfig) -> Result<()> {
    let dir = dir.to_path_buf();
    if dir.exists() {
        if !cfg.force {
            bail!(
                "Directory '{}' already exists (use --force to overwrite)",
                cfg.name
            );
        }
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(dir.join("src"))?; // source-root: writes

    let pkg_sym = cfg.name.replace('-', "_");
    let class_name = cfg.template.class();
    let node_name = &component_node_name(cfg)?;
    let iface = cfg.template.interface_package();
    let (deploy_note, deploy_arg) = node_deploy(cfg);

    fs::write(
        dir.join("package.xml"),
        package_xml(
            &cfg.name,
            &format!("{} — nano-ros C Node pkg.", cfg.name),
            &cfg.meta,
            &[iface],
            "nros_cmake",
        ),
    )?;

    let cmake = format!(
        // See RFC-0043.
        r#"cmake_minimum_required(VERSION 3.22)
# §212.L.4 — class prefix must equal PROJECT_NAME.
project({pkg_sym} VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package({iface} REQUIRED)

# Typed C component, written against the C API with the generated
# `{iface}` bindings (declared in package.xml).{deploy_note}
nano_ros_add_node({node_name} CLASS {pkg_sym}::{class_name} TYPED
    SOURCES src/{class_name}.c{deploy_arg})
"#,
    );
    fs::write(dir.join("CMakeLists.txt"), cmake)?;

    // The role's typed component (phase-517 W12).
    let src_dir = dir.join("src"); // source-root: writes
    write_typed_component(
        Language::C,
        cfg.template,
        &pkg_sym,
        node_name,
        &src_dir,
        &src_dir,
        "",
    )?;
    write_codegen_caps(&dir, cfg.template)?;

    if cfg.workspace_member {
        return Ok(());
    }
    println!("✓ Created nano-ros C Node pkg '{}'", cfg.name);
    println!("  Class     : {pkg_sym}::{class_name}");
    println!("  Node      : {node_name}");
    // See RFC-0043.
    println!("  Kind      : typed component");
    println!();
    println!("Next steps:");
    println!("  cd {}", cfg.name);
    println!("  # Solo build:");
    println!("  cmake -S . -B build");
    println!("  #   (the `nros` on PATH finds its own SDK; to name one explicitly");
    println!("  #    add -DNROS_REPO_DIR=<path-to-nano-ros>)");
    println!("  cmake --build build");
    println!();
    println!("  # Or add it as a SUBDIR in a C++ or Rust Entry workspace.");

    Ok(())
}

/// The `lib.rs` node for every Rust scaffold — the role's template
/// ([`Role::rust_node`], copied from `examples/linux/rust/<role>`), which is
/// RMW/platform-agnostic: the same node compiles under every board, hosted
/// included (issue 2079).
fn rust_node_lib(role: Role, node: &str) -> String {
    render(
        role.rust_node(),
        &Names {
            node,
            ns: "",
            header: "",
        },
    )
}

/// The RFC-0033 capacity a C/C++ talker or listener needs for the stock
/// `std_msgs/String` it carries, beside `package.xml` — where the in-tree
/// examples state it (`examples/linux/cpp/listener/nros-codegen.toml`). The
/// type states no serialized-size bound, so a subscription cannot be sized
/// from it until the consumer says how big it may be (issue 0964); the C++
/// listener refuses to compile without one.
fn write_codegen_caps(dir: &Path, role: Role) -> Result<()> {
    if role.interface_package() != "std_msgs" {
        return Ok(());
    }
    fs::write(
        dir.join("nros-codegen.toml"),
        // See RFC-0033.
        "# The capacity of the stock `std_msgs/String` this node carries.\n\
         # The type states no serialized-size bound, so the consumer states one here,\n\
         # beside package.xml. 256 is generous for the demo's one-line payloads.\n\
         [fields]\n\"std_msgs/String.data\" = 256\n",
    )?;
    Ok(())
}

/// Write a role's typed component sources into `src_dir` (and, for C++, its
/// header into `header_dir`): `<Class>.c`, or `<Class>.hpp` + `<Class>.cpp`.
/// `header_include` is how the source includes the header. Returns the
/// source file's name.
fn write_typed_component(
    lang: Language,
    role: Role,
    ns: &str,
    node: &str,
    src_dir: &Path,
    header_dir: &Path,
    header_include: &str,
) -> Result<String> {
    let class = role.class();
    let names = Names {
        node,
        ns,
        header: header_include,
    };
    match lang {
        Language::C => {
            let file = format!("{class}.c");
            fs::write(src_dir.join(&file), render(role.c_component(), &names))?;
            Ok(file)
        }
        _ => {
            let (hpp, cpp) = role.cpp_component();
            fs::write(header_dir.join(format!("{class}.hpp")), render(hpp, &names))?;
            let file = format!("{class}.cpp");
            fs::write(src_dir.join(&file), render(cpp, &names))?;
            Ok(file)
        }
    }
}
