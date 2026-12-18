//! # nros-board-common
//!
//! **Shared helpers for nano-ros board crates.**
//!
//! Two distinct surfaces under one crate name:
//!
//! - the kernel-agnostic per-board init contract. The
//!   `BoardInit` trait itself has MOVED and this crate no longer
//!   declares one: it is `nros_platform::BoardInit` as of phase
//!   212.N.1. (Not a link, because this crate's `nros-platform` dep is
//!   optional, behind `deploy-overlay`.) What survives here is the
//!   dependency-free half a bare-metal firmware crate can pull under
//!   `default-features = false`.
//! - `build-helpers` (default-on feature) — manifest parser +
//!   link-feature policy + ThreadX source helpers. Used from
//!   `build.rs` files; pulls `serde` + `toml` + `cc` transitively.
//!   Disable when only the trait is needed.
//!
//! ## Use
//!
//! Trait-only consumer (overlay's runtime `lib.rs`):
//!
//! ```toml
//! [dependencies]
//! nros-board-common = { path = "...", default-features = false }
//! ```
//!
//! Build-helper consumer (`build.rs`):
//!
//! ```toml
//! [build-dependencies]
//! nros-board-common = { path = "..." }  # default features include build-helpers
//! ```

#![forbid(unsafe_code)]
#![no_std]

// Phase 313 W6 (#0243) — the ~~`board_init`~~ module (the legacy `Board` / `BoardInit`
// / `BoardPrint` / `BoardExit` / `BoardEntry` / ~~`DirectExec`~~ traits + the generic
// direct-exec `run`) is DELETED. The canonical board entry API is now
// `nros_platform::board` (Rust, session/sizing/sched-tasks-aware) + the `<nros/board.h>`
// C ABI (`nros-board-cffi`). `ThreadxConfig` (a config trait, never part of
// ~~`board_init`~~) stays.
pub mod threadx_config;
pub use threadx_config::ThreadxConfig;
// Issue 2624 — the ThreadX byte pool's derived size.
pub use nros_board_facts::threadx_pool;

// phase-337 W1.b — the `{mac, ip, netmask, gateway, locator, domain_id}` core
// twelve board `Config` structs re-declare. ADDITIVE: no board adopts it yet;
// each board wave migrates its own `Config` as that wave's first step.
pub use nros_board_facts::{
    BaseConfig, DirectConfig, base_config, is_interface_section, netmask_from_prefix,
    parse_direct_toml, prefix_from_netmask,
};

/// A board's deploy overlay, merged into its [`BaseConfig`] (phase-337 W1.b).
///
/// The merge itself is [`BaseConfig::apply_deploy`]; this takes the overlay
/// whole, so a board writes `config.base.apply_overlay(deploy)`.
#[cfg(feature = "deploy-overlay")]
pub trait ApplyOverlay {
    /// Apply `overlay` field by field: `Some` replaces, `None` keeps the
    /// board default.
    fn apply_overlay(&mut self, overlay: &nros_platform::DeployOverlay);
}

#[cfg(feature = "deploy-overlay")]
impl ApplyOverlay for BaseConfig {
    fn apply_overlay(&mut self, overlay: &nros_platform::DeployOverlay) {
        self.apply_deploy(overlay.locator, overlay.net, overlay.domain_id);
    }
}

// phase-497 W2 (RFC-0103 D10f) — an image's resolved network as the one text
// every carrier reads (`NROS_IMAGE_NET`). The decoder is `no_std` and
// dep-free, because a board decodes at boot.
pub use nros_board_facts::image_net;

// RFC-0132 D4 (phase-560 W9.e) -- the board's half of the CAN frame device's
// delivery: decode the `can` row of the image's network at boot and hand the
// device to the backend's `open(NULL)` (`c/nros_board_can_image.c`).
pub use nros_board_facts::can_image;

// phase-337 W5.d — the FreeRTOS family's scheduling defaults, shared by the
// runtime `Config` and the `build.rs` `NROS_APP_CONFIG` emitter so the two
// cannot drift (they had, by 128 KiB of app stack). `no_std`, dep-free.
pub use nros_board_facts::{FreertosScheduling, freertos_config};

pub use nros_board_facts::NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES;

/// The build-script helpers, now `nros-board-build` (GitHub #6842),
/// re-exported at their old paths until every caller names that crate.
#[cfg(feature = "build-helpers")]
pub use nros_board_build::{
    arch_flags, board_net, can_socketcan, can_unsupported, freertos_build, host_probe,
    hosted_runtime, manifest, nros_build_paths, nuttx_export, nuttx_ffi_build, nuttx_image_link,
    nuttx_platform_build, nuttx_toolchain, platform_config, platform_port, policy, service_heap,
    stack_stated, threadx_qemu_riscv64_build, threadx_sources,
};
