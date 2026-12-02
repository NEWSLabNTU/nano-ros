//! Free-list heap allocator for bare-metal MPS2-AN385.
//!
//! Heap size (the `HEAP` static lands in RAM — `.bss`/`.data`):
//!   - 128 KB default (zenoh-pico / xrce-dds builds; the per-entry executor
//!     backing is a single ~75 KB alloc)
//!   - 128 KB with `link-tls` (mbedTLS context + certs + crypto)
//!   - 2 MB with `dds-heap` (DDS DcpsDomainParticipant builtin
//!     entities; same budget as the
//!     FreeRTOS / ThreadX-RV64 slices)
//!
//! `NROS_MEMORY_HEAP_BYTES` (decimal bytes: the `memory.heap_bytes` knob, in
//! the image's build environment; `build.rs` reads it through the registry)
//! overrides the default. The defaults are
//! generous; a zenoh-pico `tcp/` client's working set is ~12–16 KB and
//! XRCE's ~3 KB, so a size-critical node can shrink the static heap a lot
//! (e.g. `NROS_MEMORY_HEAP_BYTES = "16384"`). The default is unchanged when the
//! var is unset — no regression for examples that don't set it.

use zpico_alloc::FreeListHeap;

#[cfg(feature = "dds-heap")]
const DEFAULT_HEAP_SIZE: usize = 2 * 1024 * 1024;
#[cfg(all(feature = "link-tls", not(feature = "dds-heap")))]
const DEFAULT_HEAP_SIZE: usize = 128 * 1024;
// #176 — the per-entry executor backing is a single ~74888 B allocation
// (grew past the historical zenoh-pico ~12–16 KB working set with the
// `Executor<'s>` per-entry storage rework), so 64 KB OOMs the RTIC boot path.
// 128 KB clears it with headroom; MPS2-AN385 has 16 MB RAM and `HEAP` is
// `.bss` (zero-init → no flash cost). `NROS_MEMORY_HEAP_BYTES` still shrinks it for
// size-critical nodes.
#[cfg(not(any(feature = "link-tls", feature = "dds-heap")))]
const DEFAULT_HEAP_SIZE: usize = 128 * 1024;

/// `NROS_MEMORY_HEAP_BYTES` (compile-time env, decimal bytes) or [`DEFAULT_HEAP_SIZE`].
const HEAP_SIZE: usize = match option_env!("NROS_MEMORY_HEAP_BYTES") {
    Some(s) => parse_usize(s),
    None => DEFAULT_HEAP_SIZE,
};

/// `const`-evaluable decimal parse — `NROS_MEMORY_HEAP_BYTES` is a build-config
/// literal, so a bad value fails the build rather than at runtime.
const fn parse_usize(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut n: usize = 0;
    while i < bytes.len() {
        let b = bytes[i];
        assert!(
            b >= b'0' && b <= b'9',
            "NROS_MEMORY_HEAP_BYTES must be decimal bytes"
        );
        n = n * 10 + (b - b'0') as usize;
        i += 1;
    }
    assert!(n > 0, "NROS_MEMORY_HEAP_BYTES must be > 0");
    n
}

// Issue 0006 — the unified heap. This `FreeListHeap` is the board's ARENA: it
// backs `z_malloc` on the C side and, through `Mps2An385Platform`'s
// `PlatformAlloc` impl below, the Rust `#[global_allocator]` too. One arena,
// both languages.
//
// phase-361 W8.c / issue 0594 — it no longer installs the lang item itself.
// The `global-alloc` feature used to put `#[global_allocator]` on this static
// while `nros-platform/global-allocator` put one on its own adapter over
// `PlatformAlloc`; a board enabling both got two, which is a hard error, and
// enabling only this one bypassed the platform ABI that RFC-0034 D6 makes the
// sole funnel. `nros-platform` owns the lang item for every platform now, and
// it reaches exactly this arena.
static HEAP: FreeListHeap<HEAP_SIZE> = FreeListHeap::new();

// Issue 1640 — a refusal is REPORTED (verdict, boot record, fatal hook) through
// the one bare-metal path, `nros_baremetal_common::heap`, in the Zephyr
// report's vocabulary. It used to return the arena's NULL and nothing else.
pub fn alloc(size: usize) -> *mut core::ffi::c_void {
    nros_baremetal_common::heap::alloc_or_report::<crate::Mps2An385Platform, HEAP_SIZE>(
        &HEAP,
        size,
        "NROS_MEMORY_HEAP_BYTES",
    )
}

pub fn realloc(ptr: *mut core::ffi::c_void, size: usize) -> *mut core::ffi::c_void {
    nros_baremetal_common::heap::realloc_or_report::<crate::Mps2An385Platform, HEAP_SIZE>(
        &HEAP,
        ptr,
        size,
        "NROS_MEMORY_HEAP_BYTES",
    )
}

pub fn dealloc(ptr: *mut core::ffi::c_void) {
    HEAP.free(ptr)
}

/// Bytes currently allocated from the heap (backs
/// `nros_platform_heap_used_bytes`). Tracked by `FreeListHeap`'s
/// `stats` feature.
pub fn used() -> usize {
    HEAP.used()
}

/// Total managed heap capacity in bytes (used + free).
pub fn total() -> usize {
    HEAP.capacity()
}
