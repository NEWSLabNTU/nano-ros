//! # nros-board-build
//!
//! The host-only helpers board crates' build scripts share: the link-feature
//! policy, the per-family source and flag builders (FreeRTOS, NuttX, ThreadX),
//! the board network resolver, the CAN defaults and the stated-stack record.
//! It sits below core in the layer map, so an RMW or core
//! build script can use it without depending on the boards layer. The board
//! facts it shares with board runtimes are `nros-board-facts`'.
//!
//! Build scripts only: it reads `std::env` and prints `cargo:` lines.

#![forbid(unsafe_code)]

// GitHub #6842 -- moved here from nros-board-common, below core.

// The facts these helpers read, at the paths the helpers name them by.
pub(crate) use nros_board_facts::{
    BaseConfig, NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES, freertos_config, image_net,
    prefix_from_netmask, threadx_pool,
};

pub mod arch_flags;
/// Re-export, so a board build script reaches the ONE path-input helper
/// (`env_or_repo_path` / `watch_path`) through this crate.
pub use nros_build_paths;
// Issue 2812 -- the service families' per-node heap term, for the board
// build scripts (FreeRTOS heap, ThreadX byte pool).
pub use nros_sizing_descriptor::service_heap;
/// Shared `build.rs` helpers for the FreeRTOS + lwIP family.
pub mod freertos_build;
/// The libc and unwinder a `no_std` image on a Linux host links.
pub mod hosted_runtime;
/// The manifest parser, re-exported from `nros-platform-config`.
///
/// It lives in a leaf crate so a driver build script can read the ladder.
pub use nros_platform_config::manifest;
/// The per-arch export snapshot a NuttX consumer links against.
pub mod nuttx_export;
pub mod nuttx_ffi_build;
pub mod nuttx_image_link;
pub mod nuttx_platform_build;
/// The NuttX cross compiler: the store pin, with a C++ GCC floor.
pub mod nuttx_toolchain;
/// Per-package platform/board knob configuration.
///
/// Re-exported from `nros-platform-config`; see `manifest` above.
pub use nros_platform_config::platform_config;
pub mod board_net;
/// The one SocketCAN CAN-frame backend source, for every Linux-process board.
pub mod can_socketcan;
// RFC-0132 D3, issue 2788.
/// The CAN frame driver's weak fail-loud defaults, for a board with no CAN
/// backend.
pub mod can_unsupported;
/// One `nros_platform_*` provider per linked graph.
pub mod platform_port;
pub mod policy;
/// The stack a board's build states, for `nros build`'s check.
pub mod stack_stated;

pub mod chibios_sources;
pub mod threadx_qemu_riscv64_build;
pub mod threadx_sources;

/// Host-tooling detection for board build scripts.
///
/// Gated with the other `build.rs` helpers: this crate is `no_std` for its
/// runtime surface (the `BoardInit` trait), and the guard needs `std::env` and
/// `println!`.
pub mod host_probe {
    /// Is this build HOST TOOLING rather than a firmware build?
    ///
    /// Board build scripts cross-compile C and assembly for their target. Run for a
    /// host triple they hand target flags to the host compiler and die before rustc
    /// starts:
    ///
    /// ```text
    /// cc: error: unrecognized command-line option '-mthumb'
    /// tx_trace_object_register.c:292: Error: no such instruction: `csrrci …'
    /// ```
    ///
    /// which makes every package depping such a board un-host-buildable. That is
    /// not academic: the source-metadata probe host-compiles a component to record
    /// its callback slots, and a standalone example deps its board crate directly,
    /// so those packages never got exact executor sizing.
    ///
    /// `needs` lists the `TARGET` prefixes this build is FOR (`["thumb", "arm"]`).
    /// Returns `true` — after emitting a warning — when the target matches none of
    /// them, and the caller should return early.
    ///
    /// Deliberately keyed on `TARGET` and not on the SDK env vars several of these
    /// scripts already test. Those say where the sources ARE, which is equally true
    /// during host tooling; only the target says what we are building for. The
    /// `FREERTOS_DIR`-style guards missed exactly this case, because an example's
    /// `[env]` block sets them for both kinds of build.
    ///
    /// Callers whose board legitimately targets a host triple (`threadx-linux`)
    /// must NOT use this: discriminate on their port instead, or they will skip a
    /// build that has to happen.
    pub fn skip_cross_build(crate_name: &str, needs: &[&str]) -> bool {
        let target = std::env::var("TARGET").unwrap_or_default();
        if needs.iter().any(|p| target.starts_with(p)) {
            return false;
        }
        // issue 0288: the Rust shell lets host tooling build dependents.
        println!(
            "cargo:warning={crate_name}: TARGET={target} is not one of {needs:?}; skipping the \
             cross-compile. The crate still compiles as a Rust shell so host tooling can build \
             packages that dep it."
        );
        true
    }
}
