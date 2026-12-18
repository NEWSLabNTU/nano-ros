//! # nros-board-facts
//!
//! Board facts that a board's runtime and a build script must agree on, in
//! one place below core (GitHub #6842):
//!
//! - [`image_net`]: the image's resolved network as one text, its decoder
//!   (`no_std`, allocation-free) and, with `std`, its encoder;
//! - [`can_image`]: the board's half of the CAN frame device's delivery;
//! - [`freertos_config`]: the FreeRTOS family's scheduling defaults;
//! - [`threadx_pool`]: the ThreadX byte pool's derived size;
//! - the netmask conversions and the NuttX sched-task stack default.
//!
//! `nros-board-common` re-exports all of it, so a board crate's paths are
//! unchanged.

#![forbid(unsafe_code)]
#![cfg_attr(not(feature = "std"), no_std)]

pub mod can_image;
pub mod freertos_config;
pub mod image_net;
pub mod threadx_pool;

pub use freertos_config::FreertosScheduling;

/// The service-family counts and per-node remainders, which the `std` tests
/// read through the cmake road's cache values.
#[cfg(feature = "std")]
pub use nros_sizing_descriptor::service_heap;

/// A dotted-quad netmask as a CIDR prefix length.
///
/// Counts leading ones and stops at the first zero, so a discontiguous mask
/// reports the length of its leading run rather than a popcount —
/// `255.0.255.0` is a misconfiguration, and `/8` says so more usefully than
/// `/16` would.
///
/// Free function as well as `nros_board_common::BaseConfig::prefix`, because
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
