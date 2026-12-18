//! # nros-board-facts
//!
//! Board facts that a board's runtime and a build script must agree on, in
//! one place below core:
//!
//! - [`image_net`]: the image's resolved network as one text, its decoder
//!   (`no_std`, allocation-free) and, with `std`, its encoder;
//! - [`can_image`]: the board's half of the CAN frame device's delivery;
//! - [`freertos_config`]: the FreeRTOS family's scheduling defaults;
//! - [`threadx_pool`]: the ThreadX byte pool's derived size;
//! - [`base_config`]: the network and locator core every board's `Config`
//!   shares, and the direct-mode `nros.toml` parser;
//! - the netmask conversions and the NuttX sched-task stack default.
//!
//! `nros-board-common` re-exports all of it, so a board crate's paths are
//! unchanged.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), no_std)]

// GitHub #6842 -- the encoders need `alloc` and nothing else: a `std` here
// would reach every no_std dependent through feature unification.
#[cfg(feature = "alloc")]
extern crate alloc;

// GitHub #6842 -- moved here from nros-board-common, below core.

pub mod base_config;
pub mod can_image;
pub mod freertos_config;
pub mod image_net;
pub mod threadx_pool;

pub use base_config::{
    BaseConfig, DirectConfig, OverlayFields, is_interface_section, parse_direct_toml,
};
pub use freertos_config::FreertosScheduling;

/// The platform-default network, before any board states one: the
/// QEMU-bridge scheme (`192.0.3.0/24` on `br-qemu`) the emulated boards
/// share. `nros_board_common::BaseConfig::default` and the build scripts'
/// resolver (`nros_board_build::board_net`) both read it, so the two cannot
/// drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformNet {
    /// Locally administered, unicast.
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    pub netmask: [u8; 4],
    pub gateway: [u8; 4],
    pub zenoh_locator: &'static str,
}

impl PlatformNet {
    /// The platform default.
    pub const DEFAULT: Self = Self {
        mac: [0x02, 0x00, 0x00, 0x00, 0x00, 0x00],
        ip: [192, 0, 3, 10],
        netmask: [255, 255, 255, 0],
        gateway: [192, 0, 3, 1],
        zenoh_locator: "tcp/192.0.3.1:7447",
    };
}

// The service-family counts and per-node remainders, which the tests read
// through the cmake road's cache values.
#[cfg(test)]
use nros_sizing_descriptor::service_heap;

/// A dotted-quad netmask as a CIDR prefix length.
///
/// Counts leading ones and stops at the first zero, so a discontiguous mask
/// reports the length of its leading run rather than a popcount —
/// `255.0.255.0` is a misconfiguration, and `/8` says so more usefully than
/// `/16` would.
///
/// Free function as well as [`BaseConfig::prefix`], because
/// the boards that think in CIDR need the conversion where they have a bare `[u8; 4]` and no
/// `BaseConfig` — `nros-board-mps2-an385`'s deploy-overlay merge, for one.
/// Both MPS2 crates had grown their own popcount ~~`mask_to_prefix`~~;
/// this is the one spelling they now share.
pub const fn prefix_from_netmask(netmask: [u8; 4]) -> u8 {
    let bits = u32::from_be_bytes(netmask);
    let mut n = 0u8;
    while n < 32 {
        if bits & (0x8000_0000 >> n) == 0 {
            break;
        }
        n += 1;
    }
    n
}

/// A CIDR prefix length as a dotted-quad netmask. Saturates at `/32`.
pub const fn netmask_from_prefix(prefix: u8) -> [u8; 4] {
    let p = if prefix > 32 { 32 } else { prefix };
    // `u32 << 32` is UB-adjacent in Rust (it panics in debug, wraps in
    // release), so /0 is spelled out rather than shifted.
    let bits: u32 = if p == 0 { 0 } else { u32::MAX << (32 - p) };
    bits.to_be_bytes()
}

// Issues 0246 (the default) and 2784 (stated to the stack-floor check).
/// Default pthread stack of a spawned Rust sched task on NuttX, sized at
/// NuttX's own `CONFIG_PTHREAD_STACK_DEFAULT` (64 KiB): the executor arena
/// lives on the heap, so this only carries the zenoh-pico/executor call
/// frames. A task's `stack_bytes` (when non-zero) overrides it. ONE spelling:
/// `nros-board-nuttx`'s runner spawns with it and the board's build states it
/// to the stack-floor check.
pub const NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES: usize = 65536;
