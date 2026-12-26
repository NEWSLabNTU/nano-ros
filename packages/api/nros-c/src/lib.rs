//! # nros-c
//!
//! C API for nros, providing an rclc-compatible interface for embedded systems.
//!
//! This crate exposes the nros functionality through a C-compatible FFI interface,
//! allowing C applications to use nros with familiar ROS 2 patterns.
//!
//! # Safety
//!
//! All unsafe functions in this crate follow C FFI conventions. Callers must:
//! - Ensure all pointers are valid and properly aligned
//! - Follow the initialization/finalization order documented for each type
//! - Not use objects after they have been finalized

#![no_std]
#![allow(non_camel_case_types)]
// FFI crate - many functions are unsafe extern "C" by necessity
#![allow(clippy::missing_safety_doc)]
// Dead code warnings for internal helpers that may be used later
#![allow(dead_code)]
// Edition 2024: This crate is a pure C FFI wrapper with 420+ unsafe operations in
// unsafe extern "C" functions. Adding explicit unsafe blocks would add significant
// verbosity without meaningful safety improvement, since all callers already need
// to provide the necessary safety guarantees.
#![allow(unsafe_op_in_unsafe_fn)]
// Executor spin loops depend on external state changes (e.g., from another thread calling stop)
#![allow(clippy::while_immutable_condition)]

// ── Crate-level imports ─────────────────────────────────────────────────

// phase-359 W10 stage C — TEST builds only (see `test-harness` in Cargo.toml).
// A test binary's root is libstd, and this crate's own `staticlib`/`cdylib`
// are final artifacts even in a test build, so they take libstd's panic
// handler, personality and allocator too, instead of this crate's.
#[cfg(feature = "test-harness")]
extern crate std;

// Not under a test harness: its root is libstd, whose handler a second one
// would duplicate (E0152). An unreferenced dependency is never linked.
#[cfg(all(feature = "panic-halt", not(feature = "test-harness")))]
use panic_halt as _;

// issue 0619 — the `posix-c-port` dev-dependency supplies the platform symbols
// this crate's lib TEST would otherwise leave undefined, but rustc drops a
// dev-dep that nothing REFERENCES, taking its build script's `-l` with it. The
// `-L …/nros-platform-cffi-*/out` still lands on the link line, so the wiring
// looks present while the archive is absent. Hence the explicit reference, the
// same one `nros-cpp` carries. Verified by removing it: 2 undefined references
// come straight back.
#[cfg(test)]
use nros_platform_cffi as _;

#[cfg(feature = "alloc")]
extern crate alloc;

// Opt-in RTOS heap-usage tracking (issue 0006). A single shared `HeapStats`
// counter instruments whichever RTOS global allocator is active (exactly one
// platform feature is on at a time). `STATS` sees the Rust global allocator's
// footprint only — zenoh-pico's direct C-side z_malloc/pvPortMalloc traffic is
// not counted, so it under-reports true heap pressure.
//
// Phase 230 1b.3 / RFC-0034 D7 — the platform ABI exposes the TRUE *unified*
// heap figures (`nros_platform_heap_used_bytes` / `_total_bytes`), where the
// platform owns one kernel heap shared by the C side and the Rust
// `#[global_allocator]`. Design: keep `rclc_heap_used_bytes()` /
// `rclc_heap_peak_bytes()` as the Rust-footprint view (unchanged semantics, so
// callers tracking only the Rust allocator keep their meaning) and add
// `rclc_heap_platform_used_bytes()` + `rclc_heap_total_bytes()` that forward to
// the platform query for the unified figure. Both return `0` on ports that
// don't instrument their heap.
//
// phase-361 W8.c — the counter itself moved to `nros-platform` with the
// allocator it instruments (there is only one allocator now). What stays here
// is the C surface: these `#[no_mangle]` names are part of the C/C++ API and
// must keep coming from this crate.
#[cfg(feature = "alloc-stats")]
mod heap_stats {
    // Canonical platform heap query (RFC-0034 D7). Resolved at the final
    // C-binary link step from the linked `nros-platform-<rtos>` cffi shim.
    unsafe extern "C" {
        fn nros_platform_heap_used_bytes() -> usize;
        fn nros_platform_heap_total_bytes() -> usize;
    }

    /// Bytes currently outstanding through the Rust global allocator.
    #[unsafe(no_mangle)]
    pub extern "C" fn rclc_heap_used_bytes() -> usize {
        nros_platform::heap_stats::used()
    }

    /// Peak outstanding bytes through the Rust global allocator since boot.
    #[unsafe(no_mangle)]
    pub extern "C" fn rclc_heap_peak_bytes() -> usize {
        nros_platform::heap_stats::peak()
    }

    /// Bytes currently outstanding from the platform's *unified* heap — the
    /// true figure spanning both the Rust global allocator and the C side
    /// (zenoh-pico etc.), where the port owns one shared kernel heap. `0` if
    /// the port does not instrument heap usage.
    #[unsafe(no_mangle)]
    pub extern "C" fn rclc_heap_platform_used_bytes() -> usize {
        unsafe { nros_platform_heap_used_bytes() }
    }

    /// Total managed heap size in bytes (used + free) reported by the
    /// platform, or `0` if unknown.
    #[unsafe(no_mangle)]
    pub extern "C" fn rclc_heap_total_bytes() -> usize {
        unsafe { nros_platform_heap_total_bytes() }
    }
}

// Global allocator: NOT defined here. RFC-0034 D6 still holds — Rust
// `Box`/`Vec` route through the platform vtable (`nros_platform_alloc` → the
// port's kernel allocator: FreeRTOS `pvPortMalloc`, Zephyr `k_malloc`,
// ThreadX `tx_byte_allocate`, …) so the C/C++ API Rust heap and zenoh-pico's
// C-side `z_malloc` share one funnel and one arena. What changed in phase-361
// W8.c is WHO installs the lang item.
//
// This crate used to define its own `#[global_allocator]` under the gate
// `all(global-allocator, not(std))` — the SAME gate `nros-platform` uses for
// its own, reaching the same heap by a different route (a direct `extern "C"`
// rather than `<ConcretePlatform as PlatformAlloc>`). `nros-c` deps
// `nros-platform` non-optionally, so an image enabling both features got a
// duplicate lang item, and nothing but a manifest comment stood in the way.
// `global-allocator` now forwards to `nros-platform/global-allocator`, which
// makes two impossible instead of merely discouraged.
//
// The `extern crate` is load-bearing, not decorative. A `#[global_allocator]`
// only reaches the image if the crate DEFINING it is actually linked, and a
// dependency this crate never names in code is dropped before that — the same
// DCE class as the backend `FORCE_LINK` statics. Without this line,
// `nros-c --features platform-threadx,alloc` fails with "no global memory
// allocator found" while `cargo tree` happily shows
// `nros-platform feature "global-allocator"` enabled. `alloc-stats` masked it
// by giving the crate an unrelated reason to be referenced.
#[cfg(feature = "global-allocator")]
extern crate nros_platform;

// Panic handler for the no_std C/C++ API staticlib when no other panic strategy
// is linked (no `panic-halt`, and not a Rust test harness — `test-harness`).
//
// phase-359 W10 stage C — this no longer stands down for `std`, because no
// image root links libstd any more: a posix C/C++ image is `#![no_std]` like
// threadx-linux and freertos-posix, and its panic reaches `nros_platform_panic`
// (which on posix prints and aborts). The one Rust artifact that still has a
// libstd root is a TEST binary, and it says so (`test-harness`).
//
// phase-366 W4 — this FORWARDS to `nros_platform_panic` instead of deciding
// anything. The old body was `loop { spin_loop() }`, and its own comment
// conceded the problem: "a halt+reboot would be ideal but needs port-specific
// config … looping is the safest no_std-compatible default". That is a library
// choosing a policy it cannot know. The port knows — `k_panic()` on Zephyr,
// `esp_system_abort()` on ESP-IDF, `exit(1)` on a hosted ThreadX — and now
// there is an ABI to ask it through, so C, C++ and Rust reach one ending
// (RFC-0077).
//
// Formatting goes into a fixed stack buffer, never the heap: this runs when the
// allocator may be exactly what failed. A message too long for the buffer is
// truncated rather than dropped — a truncated panic line is still a diagnosis,
// a missing one is not.
//
// phase-361 W8.b / issue 0594 established that asking for a panic handler is not
// asking for a heap; phase-366 R1 finished the thought by deleting `panic-spin`,
// the platform-selected gate, so the ENTRY is the only thing that can ask.
// W5 moves ownership out of this library entirely, to the entry.
#[cfg(all(
    feature = "panic-platform",
    not(feature = "test-harness"),
    not(feature = "panic-halt")
))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    use core::fmt::Write as _;

    /// Bounded sink so `write!` cannot allocate. 192 bytes holds a file:line
    /// plus a short message, which is what a panic line is in practice.
    struct Buf {
        bytes: [u8; 192],
        used: usize,
    }
    impl core::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let room = self.bytes.len() - self.used;
            let n = s.len().min(room);
            self.bytes[self.used..self.used + n].copy_from_slice(&s.as_bytes()[..n]);
            self.used += n;
            // Truncation is not an error: the diagnostic is best-effort and the
            // caller is about to terminate either way.
            Ok(())
        }
    }

    let mut buf = Buf {
        bytes: [0u8; 192],
        used: 0,
    };
    let _ = write!(buf, "{info}");

    unsafe extern "C" {
        fn nros_platform_panic(msg: *const u8, len: usize) -> !;
    }
    // SAFETY: `buf.bytes[..used]` is initialised and lives until the call
    // diverges; the ABI takes a length-delimited diagnostic, not a C string.
    unsafe { nros_platform_panic(buf.bytes.as_ptr(), buf.used) }
}

// phase-359 W10 stage C — `rust_eh_personality` for a `#![no_std]` image on a
// HOSTED target (Linux, incl. Zephyr native_sim): the prebuilt `core`/`alloc`
// are compiled `panic = "unwind"`, so their landing pads reference the symbol
// through `DW.ref.rust_eh_personality` even when this image is built
// `panic = "abort"` (measured: an undefined reference at the C link). libstd
// defines it; a no_std image has no libstd, so the crate that supplies the
// image's panic runtime supplies this half of it too, strongly, and only when
// it IS that crate (a `panic-*` provider, never under a test harness — that
// root is libstd, which defines its own). It is never called: nothing in a
// no_std image starts an unwind, the panic handler diverges into the platform.
//
// The host-sim RTOS ports carry a WEAK definition for their Rust-only images
// (issue 1763); a strong one here wins over it in a C/C++ image without a
// duplicate.
#[cfg(all(
    target_os = "linux",
    any(feature = "panic-platform", feature = "panic-halt"),
    not(feature = "test-harness")
))]
/// Runtime plumbing for the linker, not C API: never in a header.
///
/// cbindgen:ignore
#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() {}

// critical-section impl backed by the platform vtable
// (`nros_platform_critical_section_{acquire,release}`). Phase 248 —
// platform-agnostic: the concrete IRQ-mask logic lives in the platform
// shim behind the vtable, not here. Kept outside the allocator module so
// `std` builds (e.g. Zephyr native_sim) also provide the backend for Rust
// dependencies (DDS + portable-atomic require a registered impl).
#[cfg(feature = "critical-section")]
mod platform_critical_section {
    unsafe extern "C" {
        fn nros_platform_critical_section_acquire() -> u32;
        fn nros_platform_critical_section_release(token: u32);
    }

    #[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
    unsafe fn acquire_key() -> critical_section::RawRestoreState {
        unsafe { nros_platform_critical_section_acquire() }
    }

    #[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
    unsafe fn release_key(token: critical_section::RawRestoreState) {
        unsafe { nros_platform_critical_section_release(token) }
    }

    // issue 2355 — everywhere else `RawRestoreState` is not a `u32` (`()` on
    // bare metal, `bool` where `critical-section/std` arrives), so the port's
    // token cannot ride in it. It is kept here instead, one per nesting level,
    // and handed back to the port on the matching release. The token is the
    // port's PRIOR posture and only the port knows what a number means: a
    // literal 0 is `TX_INT_DISABLE` on ThreadX riscv64, so releasing with it
    // left interrupts masked for good after the first section.
    #[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
    static SAVED: super::saved_cs_tokens::TokenStack = super::saved_cs_tokens::TokenStack::new();

    #[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
    unsafe fn acquire_key() -> critical_section::RawRestoreState {
        let token = unsafe { nros_platform_critical_section_acquire() };
        // SAFETY: the port's acquire just returned, so this is inside the section.
        if unsafe { SAVED.push(token) }.is_err() {
            unsafe { nros_platform_critical_section_release(token) };
            panic!(
                "critical sections nested deeper than {}",
                super::saved_cs_tokens::MAX_NESTING
            );
        }
        Default::default()
    }

    #[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
    unsafe fn release_key(_token: critical_section::RawRestoreState) {
        // SAFETY: still inside the section the matching acquire entered.
        let token = unsafe { SAVED.pop() };
        unsafe { nros_platform_critical_section_release(token) }
    }

    struct PlatformCs;
    critical_section::set_impl!(PlatformCs);

    unsafe impl critical_section::Impl for PlatformCs {
        unsafe fn acquire() -> critical_section::RawRestoreState {
            unsafe { acquire_key() }
        }

        unsafe fn release(token: critical_section::RawRestoreState) {
            unsafe { release_key(token) }
        }
    }
}

/// issue 2355 — the port tokens of the open critical sections, innermost last,
/// for targets whose `critical_section::RawRestoreState` cannot carry a `u32`.
/// Only ever touched between a port acquire and its release, so the section
/// itself is the lock: on an interrupt-mask port nothing preempts it, on a
/// recursive-mutex port (POSIX, NuttX) no other thread holds it.
#[cfg(any(test, feature = "critical-section"))]
mod saved_cs_tokens {
    use core::cell::UnsafeCell;

    /// Deeper than any nesting the crate graph produces; past it, a release
    /// could not be paired with its acquire, so `push` refuses.
    pub(crate) const MAX_NESTING: usize = 16;

    pub(crate) struct TokenStack {
        tokens: UnsafeCell<[u32; MAX_NESTING]>,
        level: UnsafeCell<usize>,
    }

    // SAFETY: every access happens inside the critical section (see above).
    unsafe impl Sync for TokenStack {}

    impl TokenStack {
        pub(crate) const fn new() -> Self {
            Self {
                tokens: UnsafeCell::new([0; MAX_NESTING]),
                level: UnsafeCell::new(0),
            }
        }

        /// Save the token the port's acquire just returned.
        ///
        /// # Safety
        /// Called inside the section that acquire entered.
        pub(crate) unsafe fn push(&self, token: u32) -> Result<(), u32> {
            unsafe {
                let level = &mut *self.level.get();
                if *level >= MAX_NESTING {
                    return Err(token);
                }
                (*self.tokens.get())[*level] = token;
                *level += 1;
            }
            Ok(())
        }

        /// The token of the innermost open section, for the port's release.
        ///
        /// # Safety
        /// Called inside a section whose token was pushed, before its release.
        pub(crate) unsafe fn pop(&self) -> u32 {
            unsafe {
                let level = &mut *self.level.get();
                debug_assert!(*level > 0, "critical-section release without acquire");
                *level -= 1;
                (*self.tokens.get())[*level]
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use core::cell::Cell;

        // ThreadX riscv64: `tx_interrupt_control(new)` returns the old posture;
        // TX_INT_DISABLE is 0, TX_INT_ENABLE is MIE (0x8).
        const TX_INT_DISABLE: u32 = 0;
        const TX_INT_ENABLE: u32 = 0x8;

        struct MaskPort {
            posture: Cell<u32>,
        }
        impl MaskPort {
            fn acquire(&self) -> u32 {
                self.posture.replace(TX_INT_DISABLE)
            }
            fn release(&self, token: u32) {
                self.posture.set(token);
            }
        }

        fn enter(stack: &TokenStack, port: &MaskPort) {
            let t = port.acquire();
            unsafe { stack.push(t) }.expect("nesting");
        }
        fn exit(stack: &TokenStack, port: &MaskPort) {
            port.release(unsafe { stack.pop() });
        }

        #[test]
        fn nested_sections_on_a_mask_port_end_with_interrupts_as_they_were() {
            let stack = TokenStack::new();
            let port = MaskPort {
                posture: Cell::new(TX_INT_ENABLE),
            };
            enter(&stack, &port);
            enter(&stack, &port);
            enter(&stack, &port);
            exit(&stack, &port);
            assert_eq!(
                port.posture.get(),
                TX_INT_DISABLE,
                "inner release unmasked early"
            );
            exit(&stack, &port);
            assert_eq!(
                port.posture.get(),
                TX_INT_DISABLE,
                "inner release unmasked early"
            );
            exit(&stack, &port);
            assert_eq!(
                port.posture.get(),
                TX_INT_ENABLE,
                "outermost release must unmask"
            );

            // A section entered with interrupts already masked leaves them masked.
            port.posture.set(TX_INT_DISABLE);
            enter(&stack, &port);
            exit(&stack, &port);
            assert_eq!(port.posture.get(), TX_INT_DISABLE);
        }

        #[test]
        fn each_release_gets_the_token_of_its_own_acquire() {
            let stack = TokenStack::new();
            for t in 1..=MAX_NESTING as u32 {
                unsafe { stack.push(t * 7) }.expect("within MAX_NESTING");
            }
            assert_eq!(unsafe { stack.push(99) }, Err(99), "past MAX_NESTING");
            for t in (1..=MAX_NESTING as u32).rev() {
                assert_eq!(unsafe { stack.pop() }, t * 7);
            }
        }
    }
}

// ── Modules ─────────────────────────────────────────────────────────────

// Validation macros (must precede all other modules)
#[macro_use]
mod macros;

// Build-time configurable constants (generated by build.rs from NROS_* env vars)
#[cfg(all(not(cbindgen), feature = "rmw-cffi"))]
pub(crate) mod config;

// Issue 1556 item 2 — the C census switch. Its calls are unconditional; its
// bodies are empty off Linux (see the module).
#[cfg(feature = "rmw-cffi")]
mod census;

// Issue 1556 — `metadata-mode` writes a census FILE named by an environment
// variable. phase-359 W10 stage C: both go through the C library (`nros::env`),
// so the requirement is a hosted Linux process, not `std`.
#[cfg(all(feature = "metadata-mode", not(target_os = "linux")))]
compile_error!(
    "`nros-c/metadata-mode` records a census and writes it to the file `$NROS_CENSUS_OUT` \
     names, through the C library: it exists only on a hosted Linux target"
);

// Backend-independent modules (always available)
// phase-492 W1.b — rcl's allocator argument; accepted, never allocates.
mod allocator;
// GitHub #7731 -- the C creating call's `__FILE__` / `__LINE__`.
mod call_site;
mod cdr;
mod clock;
mod constants;
mod error;
// phase-515 C5 — rcl's error state (`rcl_get_error_string`); filled by the
// `validate_*!` macros, so every build carries it.
mod error_handling;
mod log;
mod opaque_sizes;
mod parameter;
mod platform;
mod qos;
// phase-8 — `rclc_set_trace_sink`. Deliberately UNGATED so the symbol exists
// in every build (the body is what the feature gates), which is also what puts
// it in the generated `c_surface_anchor` and keeps DCE from dropping it when
// `nros-c` is bundled as an rlib by the `nros-cpp` umbrella.
mod trace;
// GitHub #7830 -- `rclc_set_timing_cycle_reader`, ungated like `trace`.
mod timing_probe;
mod transport;
mod util;

// Phase 241.D3-rev — an anchor over this crate's `#[no_mangle]` C surface, so the entry
// points survive DCE when `nros-c` is bundled as an rlib by the `nros-cpp` umbrella (a
// C++ binary may call a C-API fn the C++ FFI never references). The staticlib root
// references it from an exported function; it is not `#[used]` (issue 2623). Generated
// by build.rs (ungated entry points only). See `generate_c_surface_anchor`.
include!(concat!(env!("OUT_DIR"), "/c_surface_anchor.rs"));

// Issue 0360 — the archive half of the variant stamp. Defines
// `nros_config_variant_<feature_slug>`, which the generated
// `nros_config_generated.h` declares and anchors, so compiling against one
// feature set and linking another fails at LINK instead of overflowing
// consumer buffers at runtime.
include!(concat!(env!("OUT_DIR"), "/variant_symbol.rs"));

pub use cdr::*;
// issue 1551 — reached by nros-cpp's init entry points, which bundle this crate.
pub use allocator::*;
pub use clock::*;
pub use constants::*;
pub use error::*;
// GitHub #5980 -- owned slots, declared in `<nros/slot.h>` and left out of
// the generated `rclc` header, as the device hook is.
#[cfg(not(cbindgen))]
mod slot;
pub use error_handling::*;
#[doc(hidden)]
pub use log::ensure_default_sinks as __ensure_default_log_sinks;
#[cfg(all(feature = "param-services", feature = "rmw-cffi"))]
pub use parameter::*;
pub use qos::*;
#[cfg(not(cbindgen))]
pub use slot::*;
pub use transport::*;

// Backend-dependent modules (require an RMW backend)
// These reference support/node types which depend on the active backend.
// Features pass through to `nros`, which provides the concrete types via
// `nros::internals::Rmw*` type aliases.

// For cbindgen: unconditional module declarations so cbindgen can find
// all #[repr(C)] types. cbindgen sets cfg(cbindgen)=true automatically.
#[cfg(cbindgen)]
mod action;
#[cfg(cbindgen)]
mod config;
#[cfg(cbindgen)]
mod e2e_companion;
#[cfg(cbindgen)]
mod event;
#[cfg(cbindgen)]
mod executor;
#[cfg(cbindgen)]
mod guard_condition;
#[cfg(cbindgen)]
mod lifecycle;
#[cfg(cbindgen)]
mod node;
#[cfg(cbindgen)]
mod publisher;
#[cfg(cbindgen)]
mod rosout;
#[cfg(cbindgen)]
mod service;
#[cfg(cbindgen)]
mod subscription;
#[cfg(cbindgen)]
mod support;
#[cfg(cbindgen)]
mod timer;

// For actual compilation: feature-gated modules
#[cfg(not(cbindgen))]
macro_rules! rmw_modules {
    ($(mod $mod:ident;)*) => {
        $(
            #[cfg(feature = "rmw-cffi")]
            mod $mod;
            #[cfg(feature = "rmw-cffi")]
            pub use $mod::*;
        )*
    };
}

// Phase 579 W4 -- the device acceptance matrix's Rust halves (test-only).
// cbindgen ignores `cfg`s it has no mapping for (`[defines]` maps none), so
// the gate alone kept nothing out of the shipped header: the marker does.
#[cfg(feature = "device-acceptance")]
/// The device acceptance matrix's test hooks: never in a header.
///
/// cbindgen:ignore
mod device_acceptance;

#[cfg(not(cbindgen))]
rmw_modules! {
    mod action;
    mod device;
    // GitHub #7352 -- topics received as E2E companion frames, and their faults.
    mod e2e_companion;
    mod event;
    mod executor;
    mod guard_condition;
    mod lifecycle;
    mod node;
    mod publisher;
    mod rosout;
    mod service;
    mod subscription;
    mod support;
    mod timer;
}

// ---------------------------------------------------------------------------
// phase-361 W8.e / issue 0594 — capabilities REQUIRE the heap / the standard
// library, they do not enable it. Turning `alloc` or `std` on for the user
// silently changes what their firmware image is; naming the feature they must
// add does not.
// ---------------------------------------------------------------------------
// `param-services` needs no heap since issue 1812 (phase-491 W7): the
// parameter services are carved from the executor backing, and the C
// parameter server is a handle over them.
#[cfg(all(feature = "lifecycle-services", not(feature = "alloc")))]
compile_error!("`lifecycle-services` allocates: add \"alloc\" to this crate's features");
