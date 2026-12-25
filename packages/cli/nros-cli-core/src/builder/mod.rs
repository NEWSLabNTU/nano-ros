//! `nros build` — the colcon-like builder (RFC-0065, phase-383).
//!
//! Five stages, and the last one is a process replacement:
//!
//! ```text
//!   1. DISCOVER   walk package.xml ∪ cargo members → topological order
//!   2. RESOLVE    the image: argument > [system] default_images > list+fail
//!   3. PREFLIGHT  toolchains / SDKs / sources present?
//!   4. GENERATE   msg bindings + system model + the ROOT BUILD FILE
//!   5. EXEC       cmake --build / cargo build / west build — stderr untouched
//! ```
//!
//! Stage 4 emits a root build file ONLY where one would otherwise be
//! hand-written (RFC-0065 D3): west and ESP-IDF apps already have complete
//! drivers, and a copy-out leaf ships its own root by contract (RFC-0026).
//! Those targets go 1→2→3→5 with no generation at all.
//!
//! Everything stage 4 writes lives under `build/` (RFC-0098 D1/D9): the cmake
//! root at `build/<coord>/CMakeLists.txt`, and for cargo the entry package
//! `build/<coord>/<entry>/` — its own cargo root — with its settings file
//! beside it ([`cargo_config`]). A workspace has no root build file.

pub mod build_args;
pub mod cargo_config;
pub mod cargo_node;
pub mod cargo_root;
pub mod cmake_configure;
pub mod cmake_file_api;
pub mod cmake_root;
pub mod configure_report;
pub mod discover;
pub mod dist;
pub mod entry;
pub mod handoff;
pub mod host_tool;
pub mod jobserver;
pub mod knob_roads;
pub mod link_explain;
pub mod materialize;
pub mod owned_defines;
pub mod path_maps;
pub mod paths;
pub mod plan;
pub mod preflight;
pub mod shared_target;
pub mod west_app;
pub mod zephyr;

/// The configure argument that tells a generated project's
/// `find_package(nano_ros)` which root to import (issue 1304).
///
/// `nano_rosConfig.cmake` sits at the SDK root, and since RFC-0103 D6 nothing
/// exports `nano_ros_ROOT`, so every road that configures a project naming
/// `find_package(nano_ros)` passes this. One spelling, because the west road
/// was the one that did not (issue 1998).
///
/// GitHub #6168 -- and `nano_ros_DIR` with it, always. `find_package` caches
/// `nano_ros_DIR` on a build dir's FIRST configure and consults `<pkg>_ROOT`
/// only while that entry is unset, so after `nros pin` moved a project to a
/// newer SDK the cached build dir kept loading the OLD SDK's
/// `nano_rosConfig.cmake` -- whose cache re-root (`NanoRosCheckoutRoot.cmake`)
/// then saw the new `nano_ros_ROOT` as "another nano-ros root" and moved it
/// back onto the old one. The image built and ran the previous nightly's
/// runtime while `nros build` named the new toolchain. Passing both overwrites
/// the cached entry in place: a reconfigure, never a wipe (the metadata probe's
/// issue 1593 fix, on every road).
#[must_use]
pub fn nano_ros_root_args(nano_ros_root: &std::path::Path) -> [String; 2] {
    [
        format!("-Dnano_ros_ROOT={}", nano_ros_root.display()),
        // `nano_rosConfig.cmake` sits at the SDK root.
        format!("-Dnano_ros_DIR={}", nano_ros_root.display()),
    ]
}

/// The configure argument that names THIS `nros` as the build's codegen tool
/// (phase-478 I24).
///
/// A build dir caches `_NANO_ROS_CODEGEN_TOOL` on its first configure, and the
/// cmake modules honor a cached value. So a dir first configured by one CLI
/// (an in-tree build) kept running that binary after a different one (a
/// release) ran `nros build` into it, and failed "in-tree nros CLI is STALE"
/// from the RMW dispatch query. The invoking binary is the truth: every road
/// that configures CMake (the cmake image and package roads, west after its
/// `--`) passes this. `None` only when the running binary cannot be located.
#[must_use]
pub fn codegen_tool_arg() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    Some(codegen_tool_arg_for(&exe))
}

/// [`codegen_tool_arg`] for a given binary, so its spelling is testable.
#[must_use]
pub fn codegen_tool_arg_for(exe: &std::path::Path) -> String {
    format!("-D_NANO_ROS_CODEGEN_TOOL={}", exe.display())
}

/// The configure argument that names the WORKSPACE to a west-built Rust
/// entry's `nros::main!` (issue 2314).
///
/// The cargo roads hand cargo `NROS_WORKSPACE_ROOT` in their settings file
/// ([`cargo_config`]); the west road cannot, because zephyr-lang-rust owns that
/// cargo command line. So it rides the configure line instead, and the Zephyr
/// module appends it to the Rust lane's env — the one carrier that lane has
/// (`_nros_rust_lane_env`, issue 1662). It is a `-D`, so it is CACHED: a later
/// bare `west build` of the same build dir keeps it. Absolute, and it lives
/// only in the build dir, so nothing `nros materialize` copies carries it.
#[must_use]
pub fn workspace_root_arg(workspace_root: &std::path::Path) -> String {
    format!("-DNROS_WORKSPACE_ROOT={}", workspace_root.display())
}

/// The configure argument that names the merged configuration catalog `nros
/// configure` wrote for `workspace_root` (phase-581 W3, RFC-0140 D5), so the
/// cmake road's knob readers (`registry.cmake` beside it) and the Rust lane's
/// knob ladder see an out-of-tree package's rows. `None` when configure wrote
/// none. The cargo roads carry the same path as a `relative = true` `[env]`
/// row ([`cargo_config`]).
#[must_use]
pub fn knob_catalog_arg(workspace_root: &std::path::Path) -> Option<String> {
    let catalog = crate::knob_catalog::catalog_path(workspace_root);
    catalog
        .is_file()
        .then(|| format!("-DNROS_KNOB_CATALOG={}", catalog.display()))
}

#[cfg(test)]
mod tests {
    /// GitHub #6168 -- the root and the config dir travel together, so a
    /// cached `nano_ros_DIR` from an earlier SDK can never pick which
    /// `nano_rosConfig.cmake` a reconfigure loads.
    #[test]
    fn the_root_argument_also_pins_the_package_config_dir() {
        let root = std::path::Path::new("/sdk/nros/nightly-2026-12-10/share/nano-ros");
        let args = super::nano_ros_root_args(root);
        assert!(args.contains(&format!("-Dnano_ros_ROOT={}", root.display())));
        assert!(args.contains(&format!("-Dnano_ros_DIR={}", root.display())));
    }
}
