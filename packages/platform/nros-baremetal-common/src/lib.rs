//! Shared bare-metal helpers for nros-platform-* crates.
//!
//! The 4 bare-metal platform crates (MPS2-AN385, STM32F4, ESP32,
//! ESP32-QEMU) used to each carry byte-identical copies of:
//!
//! - `random.rs` (70 lines × 4 = 280) — xorshift32 PRNG
//! - `sleep.rs`  (44 lines × 4 = 176) — busy-wait with poll callback
//! - `libc_stubs.rs` (247 lines × 2 = 494) — strlen/memcpy/memset/...
//!   for bare-metal targets without a C runtime
//!
//! This crate consolidates them into one place. Platform crates re-
//! export or delegate to these modules. `heap` is the arena refusal
//! report three of them used to skip.

#![no_std]

pub mod c_format;
pub mod heap;
pub mod random;
pub mod sleep;

// `c-libc` wins over `libc-stubs`: a C-rooted image (CMake owns the final
// link) brings newlib, which must be the only definition of these symbols,
// and cargo features are additive, so the opt-out has to be its own feature.
// Phase-553 W1. Issue 2932 -- and only on bare metal: on a host build these
// `no_mangle` names (`memcpy`, `strlen`, `strtol`, ...) would replace glibc's
// for the whole process, which is what happened to `malloc` one crate over.
#[cfg(all(feature = "libc-stubs", not(feature = "c-libc"), target_os = "none"))]
pub mod libc_stubs;
