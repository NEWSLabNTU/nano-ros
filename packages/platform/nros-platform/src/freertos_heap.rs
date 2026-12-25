// GitHub #7706.
//! The FreeRTOS rlsf arena behind the kernel's heap API.
//!
//! FreeRTOS images used heap_4: first-fit over an address-ordered free list,
//! so an allocation costs O(free blocks) and runs with the scheduler suspended
//! for that long. Zephyr and the bare-metal ports already allocate from an
//! rlsf (TLSF) arena; this is the same arena for FreeRTOS.
//!
//! The kernel's heap API (`pvPortMalloc`, `vPortFree`, ...) is C, in
//! `nros-platform-freertos/src/heap_tlsf.c`, which takes the place of heap_4.c
//! wherever nano-ros builds the kernel. That file owns `ucHeap`, does the
//! locking and calls the hooks; these exports are only the arena. Implementing
//! the kernel API rather than only `nros_platform_alloc` covers every caller:
//! the kernel's own task, queue and timer creation, lwIP, the board and the
//! funnel.
//!
//! # Concurrency
//!
//! `FreeListHeap` is single-threaded by contract. Every call reaches these
//! exports with the scheduler suspended (`vTaskSuspendAll`, as heap_4 did), and
//! because rlsf is O(1) that section is now short and bounded. These exports
//! MUST NOT be called from any other path.
//!
//! # Sizing
//!
//! The arena is `ucHeap`, sized by `configTOTAL_HEAP_SIZE` exactly as before,
//! so the image's RAM does not move: the C file hands the array over on the
//! first allocation (`use_region`), and this module's own static is the
//! zero-byte form.

use zpico_alloc::FreeListHeap;

static HEAP: FreeListHeap<0> = FreeListHeap::new();

/// Hand the arena `ucHeap`, `[base, base + len)`. Returns the bytes taken, 0
/// when the region was refused (misaligned, too small, or already given).
///
/// # Safety
/// `base..base + len` is RAM nothing else uses, aligned to
/// [`zpico_alloc::ALIGN`], and no allocation has run. The caller holds the
/// scheduler suspended.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_freertos_heap_init(base: *mut u8, len: usize) -> usize {
    // SAFETY: the caller's contract is `use_region`'s.
    unsafe { HEAP.use_region(base, len) }
}

/// Allocate `size` bytes, aligned to [`zpico_alloc::ALIGN`]. Null on failure.
/// The caller holds the scheduler suspended.
#[unsafe(no_mangle)]
pub extern "C" fn nros_freertos_heap_alloc(size: usize) -> *mut core::ffi::c_void {
    HEAP.alloc(size)
}

/// Resize the block at `ptr`, keeping its contents. Null on failure, and then
/// the block at `ptr` is untouched. The caller holds the scheduler suspended.
#[unsafe(no_mangle)]
pub extern "C" fn nros_freertos_heap_realloc(
    ptr: *mut core::ffi::c_void,
    size: usize,
) -> *mut core::ffi::c_void {
    HEAP.realloc(ptr, size)
}

/// Free the block at `ptr` (null is a no-op). The caller holds the scheduler
/// suspended.
#[unsafe(no_mangle)]
pub extern "C" fn nros_freertos_heap_free(ptr: *mut core::ffi::c_void) {
    HEAP.free(ptr)
}

/// Bytes the arena manages: 0 until `ucHeap` is handed over.
#[unsafe(no_mangle)]
pub extern "C" fn nros_freertos_heap_capacity() -> usize {
    HEAP.capacity()
}

/// Bytes currently handed out.
#[unsafe(no_mangle)]
pub extern "C" fn nros_freertos_heap_used() -> usize {
    HEAP.used()
}

/// The most ever handed out at once. `configTOTAL_HEAP_SIZE` is sized from
/// this, plus headroom.
#[unsafe(no_mangle)]
pub extern "C" fn nros_freertos_heap_peak() -> usize {
    HEAP.peak()
}

/// The shape of the free memory, for the exhaustion report and
/// `vPortGetHeapStats`: writes the largest free block and the total free
/// payload, and returns 1 when a refused request of `size` bytes is
/// fragmentation (the bytes are free, no single block holds them) and 0 when
/// the arena is too small. O(blocks), so for the failure path and statistics
/// only. The caller holds the scheduler suspended.
///
/// # Safety
/// `largest` and `total` must each be valid for one `usize` write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_freertos_heap_free_shape(
    size: usize,
    largest: *mut usize,
    total: *mut usize,
) -> i32 {
    let shape = HEAP.free_shape();
    // SAFETY: the caller's contract.
    unsafe {
        *largest = shape.largest_free;
        *total = shape.free_total;
    }
    match zpico_alloc::Exhaustion::classify(size, shape) {
        zpico_alloc::Exhaustion::Fragmented => 1,
        zpico_alloc::Exhaustion::TooSmall => 0,
    }
}
