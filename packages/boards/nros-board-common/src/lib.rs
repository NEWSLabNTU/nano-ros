//! # nros-board-common
//!
//! **Shared runtime code for nano-ros board crates**, `no_std` and
//! dependency-light:
//!
//! - [`ThreadxConfig`], the ThreadX boards' configuration trait;
//! - the board facts every board's runtime reads (the network core
//!   [`BaseConfig`] and its overlay merge, the image network decoder, the CAN
//!   row, the FreeRTOS scheduling defaults, the ThreadX pool size),
//!   re-exported from `nros-board-facts`;
//! - the C sources the boards' glue compiles (`c/`).
//!
//! The per-board init contract is `nros_platform::BoardInit`. Build scripts
//! use `nros-board-build`, not this crate.
//!
//! ```toml
//! [dependencies]
//! nros-board-common = { path = "..." }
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
