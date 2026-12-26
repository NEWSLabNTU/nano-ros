//! The ChibiOS/RT port's sources, for a board's build script.
//!
//! A ChibiOS board compiles the kernel, the HAL and this port in ONE `cc`
//! build, with the board's configuration directory (`chconf.h`, `halconf.h`,
//! `mcuconf.h`) on the include path: the port compiles against exactly the
//! kernel configuration the image links, and refuses at compile time one it
//! cannot run on. So the port has no build script of its own; the board calls
//! this, after adding the kernel's and the configuration's include
//! directories to `build`.
//!
//! ```ignore
//! let mut build = cc::Build::new();
//! // ... the kernel's include dirs, the board's config dir, the CPU flags ...
//! nros_board_build::chibios_sources::add_nros_platform_chibios_build(&mut build);
//! nros_cc_flags::compile_commands::compile(&mut build, "chibios");
//! ```

/// The port's C files. The one list of them: a board never names them.
pub const NROS_PLATFORM_CHIBIOS_SOURCES: [&str; 2] = ["platform.c", "timer.c"];

/// Add the port's sources and the canonical platform ABI headers to `build`.
/// The port's own directory goes on the include path too, for a board that
/// installs an allocator through `chibios_context.h`.
pub fn add_nros_platform_chibios_build(build: &mut cc::Build) {
    let src_dir = nros_build_paths::nros_platform_chibios_src();
    build.include(nros_build_paths::nros_platform_cffi_include());
    build.include(&src_dir);
    for f in NROS_PLATFORM_CHIBIOS_SOURCES {
        build.file(src_dir.join(f));
    }
    // The sources and every header they open are declared by the compiler's
    // own depfiles, as for the ThreadX port: the caller compiles `build` and
    // calls `nros_cc_flags::header_deps::emit_header_deps`.
    nros_cc_flags::header_deps::track_header_deps(build);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every listed source exists, and every C file in the port is listed, so
    // a file added to the port cannot be left out of a board's build.
    #[test]
    fn the_source_list_is_the_ports_c_files() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../platform/nros-platform-chibios/src");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".c"))
            .collect();
        on_disk.sort();
        let mut listed: Vec<String> = NROS_PLATFORM_CHIBIOS_SOURCES
            .iter()
            .map(|s| s.to_string())
            .collect();
        listed.sort();
        assert_eq!(listed, on_disk);
    }
}
