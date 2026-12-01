//! Free-list allocator for zenoh-pico `z_malloc`/`z_free` on bare-metal.
//!
//! Provides a generic [`FreeListHeap`] that platform crates instantiate as a
//! static with their desired heap size. The allocator uses first-fit search
//! with address-ordered free list and two-pass coalescing on free.
//!
//! ## Slab fast-path
//!
//! Allocations ≤ `SLAB_SLOT_SIZE` (64) bytes are served from a small slab cache
//! (8 slots × 64 bytes = 512 bytes) with O(1) bitmap-based alloc/free. This
//! targets zenoh-pico's per-message string field allocations (short-lived
//! `z_malloc` + `z_free` pairs during CDR parsing). Larger allocations fall
//! through to the free-list.
//!
//! # Usage
//!
//! ```rust,ignore
//! use zpico_alloc::FreeListHeap;
//!
//! static HEAP: FreeListHeap<{64 * 1024}> = FreeListHeap::new();
//!
//! #[unsafe(no_mangle)]
//! pub extern "C" fn z_malloc(size: usize) -> *mut core::ffi::c_void {
//!     HEAP.alloc(size)
//! }
//! #[unsafe(no_mangle)]
//! pub extern "C" fn z_free(ptr: *mut core::ffi::c_void) {
//!     HEAP.free(ptr)
//! }
//! #[unsafe(no_mangle)]
//! pub extern "C" fn z_realloc(ptr: *mut core::ffi::c_void, size: usize) -> *mut core::ffi::c_void {
//!     HEAP.realloc(ptr, size)
//! }
//! ```
//!
//! ## Unified heap — this crate is the ARENA, not the allocator
//!
//! A bare-metal board uses the *same* free-list heap for zenoh-pico's
//! `z_malloc` and for Rust's `alloc` (`Box`/`Vec`/`String`) — one heap, not
//! two. The Rust half reaches it through the platform's `PlatformAlloc` impl,
//! and `nros-platform` installs the single `#[global_allocator]` in the tree.
//!
//! [`FreeListHeap`] no longer implements
//! [`core::alloc::GlobalAlloc`] itself. Doing so made this crate a second
//! allocator provider whose users bypassed `nros_platform_alloc`, the sole
//! allocation funnel of the platform layer split. The C side still allocates from the arena
//! directly (the `z_malloc` shim above); the Rust side arrives via
//! `PlatformAlloc for <YourPlatform>`, which reaches the same static.
//!
//! Every allocation is aligned to [`ALIGN`] = `2 * size_of::<usize>()`: 8 on a
//! 32-bit target, 16 on a 64-bit one. That is what a C `malloc` owes on the
//! 64-bit targets the arena serves (`alignof(max_align_t)` is 16 on AArch64
//! and x86_64), and a real crash is what happened when it was a flat 8: Cyclone's
//! lock-free LIFO, a `{pointer, aba}` pair updated by a 128-bit CAS, landed in
//! an 8-aligned slab slot on the FVP image and AArch64 `caspal` faulted. It is
//! also rlsf's own payload alignment (`GRANULARITY / 2`), so the TLSF path pays
//! no padding for it on either width; only the storage alignment changed.
//! On a 32-bit target 8 matches ARM's `max_align_t`; riscv32's is 16, and no
//! type the arena serves there needs more than 8. The Rust side gets larger
//! alignments from `nros-platform`'s over-align path.

#![no_std]

use core::{alloc::Layout, cell::UnsafeCell, ptr, ptr::NonNull};
// `portable_atomic`, not `core::sync::atomic`: the counters use `fetch_add`,
// and a target without atomic RMW (esp32-c3 is `riscv32imc`) has no such method
// on the core types. See the note in Cargo.toml.
use portable_atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use rlsf::Tlsf;

/// phase-391 W2 — the second-level list length. 16 bounds internal
/// fragmentation at 1/SLLEN = 6.25%.
const SLLEN: usize = 16;

/// rlsf's `GRANULARITY.trailing_zeros()`: `GRANULARITY = size_of::<usize>() * 4`,
/// so 4 on a 32-bit target and 5 on 64-bit. Used only by the compile-time pool
/// bound below; rlsf computes its own internally.
const GRANULARITY_LOG2: u32 = (core::mem::size_of::<usize>() * 4).trailing_zeros();

/// First-level bitmap. Fixed at `u32` rather than tracked to `FLLEN`: it must
/// hold at least `FLLEN` bits, and letting the two drift is a foot-gun that
/// costs 2 bytes to remove. `u32` covers every `FLLEN` up to 32.
type FlBitmap = u32;

/// The alignment of every block this heap returns — see the crate doc.
/// Equal to rlsf's payload alignment (`GRANULARITY / 2`), so asking
/// rlsf for it never adds padding.
pub const ALIGN: usize = rlsf::GRANULARITY / 2;
const _: () = assert!(ALIGN == 2 * core::mem::size_of::<usize>());
// The storage must be at least as aligned as the blocks carved from it: the
// slab hands out `base + k * SLAB_SLOT_SIZE` with no rounding at all.
const _: () = assert!(core::mem::align_of::<Aligned<1>>() >= ALIGN);
const _: () = assert!(SLAB_SLOT_SIZE.is_multiple_of(ALIGN));
const HEADER_SIZE: usize = core::mem::size_of::<BlockHeader>();

/// Slab slot size in bytes. Allocations ≤ this size use the O(1) slab cache.
///
/// 64 bytes covers zenoh-pico's common string field allocations (topic names,
/// key expressions, type hashes) which are typically 20–50 bytes.
const SLAB_SLOT_SIZE: usize = 64;

/// Number of slab slots. 8 slots = 512 bytes total slab region.
///
/// zenoh-pico parses at most a few string fields per message, so 8 slots
/// provides ample headroom for concurrent short-lived allocations.
const SLAB_SLOT_COUNT: usize = 8;

/// Total slab region size in bytes.
const SLAB_REGION_SIZE: usize = SLAB_SLOT_SIZE * SLAB_SLOT_COUNT;

/// 16-byte-aligned byte-array wrapper for the heap / slab backing storage.
///
/// A bare `[u8; N]` has alignment 1, so the free-list base could land on an
/// odd address. The slab carves its slots straight off this base, so its
/// alignment IS the slab's alignment guarantee: at `align(8)` a 64-bit image
/// got slots at 8 mod 16 whenever the linker placed the static there (issue
/// 2003). 16 covers [`ALIGN`] on every width; on a 32-bit target it costs at
/// most 8 bytes of padding in the static, once.
#[repr(C, align(16))]
struct Aligned<const M: usize>([u8; M]);

/// Block header stored immediately before each allocation.
#[repr(C)]
struct BlockHeader {
    /// Usable region size (excludes this header).
    size: usize,
    /// Next free block (null when allocated or last in free list).
    next_free: *mut BlockHeader,
}

/// First-fit free-list allocator backed by a static `[u8; N]` heap,
/// with an O(1) slab fast-path for small allocations.
///
/// Single-threaded bare-metal only — uses `Relaxed` atomics for the free-list
/// head pointer and initialization flag. Not safe for multi-threaded use.
pub struct FreeListHeap<const N: usize, const FLLEN: usize = 18> {
    heap: UnsafeCell<Aligned<N>>,
    /// phase-391 W2 — the O(1) allocator. Was an `AtomicUsize` head of an
    /// address-ordered first-fit free list, whose walk had no worst-case bound.
    tlsf: UnsafeCell<Tlsf<'static, FlBitmap, u16, FLLEN, SLLEN>>,
    initialized: AtomicBool,
    /// Issue 1370 — the pool length rlsf ACCEPTED at init (the return of
    /// `insert_free_block_ptr`), which is what `iter_blocks` must be handed:
    /// walking `N` instead reads past the pool's sentinel into garbage.
    pool_len: AtomicUsize,
    /// Slab region: 8 slots × 64 bytes, separate from the main heap.
    slab: UnsafeCell<Aligned<SLAB_REGION_SIZE>>,
    /// Bitmap of USED slab slots (bit set = occupied). Starts 0 (all free).
    ///
    /// phase-391 W3 — the sense is inverted deliberately: with "set = free"
    /// this initialised to 0xFF, and ONE nonzero byte in an otherwise-zero
    /// struct places the ENTIRE static — arena included — in `.data` instead
    /// of `.bss`, costing the arena's full size in FLASH (measured: 67 KB on
    /// the Zephyr image, and every bare-metal port paid its arena size too).
    /// All-zero init keeps the static in `.bss`, where a heap belongs.
    slab_used_bitmap: AtomicU8,
    /// #190 — count of foreign-pointer `free`/`realloc` calls refused.
    foreign_frees: AtomicUsize,
    /// phase-593 W1 (RFC-0034 D9) — an arena handed over at run time
    /// ([`FreeListHeap::use_region`]), used INSTEAD of the `[u8; N]` field.
    /// Zero means "none": the static stays all-zero, so it stays in `.bss`.
    region_base: AtomicUsize,
    region_len: AtomicUsize,
    #[cfg(feature = "stats")]
    used_bytes: AtomicUsize,
    #[cfg(feature = "stats")]
    peak_bytes: AtomicUsize,
    /// Issue 1370 — smallest / largest request the TLSF path served
    /// ([`FreeListHeap::request_spread`]). The minimum is stored INVERTED
    /// (`!min`, maximised): its natural "nothing yet" value is `usize::MAX`,
    /// and one nonzero initialiser would move the whole static — arena
    /// included — from `.bss` to `.data` (see `slab_used_bitmap`).
    #[cfg(feature = "stats")]
    min_request: AtomicUsize,
    #[cfg(feature = "stats")]
    max_request: AtomicUsize,
}

// Safety: bare-metal single-threaded. The AtomicUsize/AtomicBool provide
// interior mutability without `static mut`.
unsafe impl<const N: usize, const FLLEN: usize> Sync for FreeListHeap<N, FLLEN> {}

impl<const N: usize, const FLLEN: usize> Default for FreeListHeap<N, FLLEN> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, const FLLEN: usize> FreeListHeap<N, FLLEN> {
    /// Create a new heap. Use in a `static`:
    /// ```rust,ignore
    /// static HEAP: FreeListHeap<{64 * 1024}> = FreeListHeap::new();
    /// ```
    ///
    /// # The static must start ZEROED
    ///
    /// Every field of the heap, its bookkeeping included, is all-zero bytes
    /// at construction, and "all zero" is what means "not yet initialised":
    /// the first allocation sets the heap up only if `initialized` reads
    /// `false`. That holds in `.bss`, which startup code zeroes. It does NOT
    /// hold in a `NOLOAD` section (a CCM region placed with
    /// `#[link_section]`, for example): cortex-m-rt zeroes `.bss` only, so
    /// such a heap starts with whatever the RAM held at reset. Zero the whole
    /// static before the first allocation, or keep it in a section startup
    /// zeroes.
    /// The largest pool rlsf can hold at this `FLLEN`:
    /// `MAX_POOL_SIZE = 1 << (GRANULARITY_LOG2 + FLLEN)` (rlsf `tlsf.rs`).
    pub const MAX_POOL: usize = 1usize << (GRANULARITY_LOG2 + FLLEN as u32);

    pub const fn new() -> Self {
        // phase-391 W2 — a compile-time bound, not a comment. An arena larger
        // than rlsf's max pool would otherwise fail at the first insert, at
        // runtime, on the target. Raise FLLEN (each +1 doubles the bound and
        // costs ~66 B of .bss at SLLEN=16): 12 -> 64 KiB, 14 -> 256 KiB,
        // 18 -> 4 MiB.
        assert!(
            N <= Self::MAX_POOL,
            "zpico-alloc: heap size exceeds rlsf MAX_POOL_SIZE for this FLLEN — raise FLLEN"
        );
        Self {
            heap: UnsafeCell::new(Aligned([0u8; N])),
            tlsf: UnsafeCell::new(Tlsf::new()),
            initialized: AtomicBool::new(false),
            pool_len: AtomicUsize::new(0),
            slab: UnsafeCell::new(Aligned([0u8; SLAB_REGION_SIZE])),
            slab_used_bitmap: AtomicU8::new(0), // all 8 slots free (set = used)
            foreign_frees: AtomicUsize::new(0),
            region_base: AtomicUsize::new(0),
            region_len: AtomicUsize::new(0),
            #[cfg(feature = "stats")]
            used_bytes: AtomicUsize::new(0),
            #[cfg(feature = "stats")]
            peak_bytes: AtomicUsize::new(0),
            #[cfg(feature = "stats")]
            min_request: AtomicUsize::new(0),
            #[cfg(feature = "stats")]
            max_request: AtomicUsize::new(0),
        }
    }

    /// Lazily initialize the free list with one block spanning the whole heap.
    #[inline]
    unsafe fn ensure_init(&self) {
        if !self.initialized.load(Ordering::Relaxed) {
            // phase-391 W2 — hand the whole arena to rlsf as one pool. The
            // arena itself is unchanged: same `Aligned<N>` storage, same
            // 8-byte alignment guarantee. Only who manages it changed.
            //
            // `insert_free_block_ptr` wants a `NonNull<[u8]>` over memory this
            // heap owns for `'static`; the arena is a field of a `static`, so
            // that holds. It returns the usable size, or `None` if the region
            // was too small to hold even one block — which `N` cannot be,
            // given the constructor's `MAX_POOL` bound and rlsf's own
            // granularity minimum.
            let (base, len) = self.arena();
            let region = ptr::slice_from_raw_parts_mut(base, len);
            unsafe {
                let tlsf = &mut *self.tlsf.get();
                let accepted = tlsf
                    .insert_free_block_ptr(NonNull::new_unchecked(region))
                    .map_or(0, |n| n.get());
                self.pool_len.store(accepted, Ordering::Relaxed);
            }
            self.initialized.store(true, Ordering::Relaxed);
        }
    }

    /// The main arena: the region handed over by [`use_region`](Self::use_region),
    /// or the `[u8; N]` field when none was.
    #[inline]
    fn arena(&self) -> (*mut u8, usize) {
        let len = self.region_len.load(Ordering::Relaxed);
        if len != 0 {
            (self.region_base.load(Ordering::Relaxed) as *mut u8, len)
        } else {
            (self.heap.get() as *mut u8, N)
        }
    }

    // phase-593 W1, RFC-0034 D9.
    /// Hand the heap a region of RAM to manage instead of its own `[u8; N]`
    /// field (on Zephyr, the RAM the link left free). Declare the static with
    /// `N = 0` so the field costs nothing.
    ///
    /// Returns the bytes the heap will manage: `len` clamped to
    /// [`MAX_POOL`](Self::MAX_POOL), or 0 when refused. It is refused once
    /// the heap is initialised (any allocation initialises it), and for a
    /// null or misaligned `base`.
    ///
    /// # Safety
    ///
    /// `base..base + len` must be RAM that nothing else uses for the rest of
    /// the program, aligned to [`ALIGN`]. Call it before the first allocation
    /// and before any other thread can allocate.
    pub unsafe fn use_region(&self, base: *mut u8, len: usize) -> usize {
        if self.initialized.load(Ordering::Relaxed)
            || base.is_null()
            || !(base as usize).is_multiple_of(ALIGN)
        {
            return 0;
        }
        let len = len.min(Self::MAX_POOL);
        self.region_base.store(base as usize, Ordering::Relaxed);
        self.region_len.store(len, Ordering::Relaxed);
        len
    }

    // ── Slab fast-path ─────────────────────────────────────────────────

    /// Base pointer of the slab region.
    #[inline]
    fn slab_base(&self) -> *mut u8 {
        self.slab.get() as *mut u8
    }

    /// Check if `ptr` points into the slab region.
    #[inline]
    fn is_in_slab(&self, ptr: *mut u8) -> bool {
        let base = self.slab_base() as usize;
        let addr = ptr as usize;
        addr >= base && addr < base + SLAB_REGION_SIZE
    }

    /// Check if `ptr` points into the main heap region (#190 guard).
    #[inline]
    fn is_in_heap(&self, ptr: *mut u8) -> bool {
        let (base, len) = self.arena();
        let base = base as usize;
        let addr = ptr as usize;
        addr >= base + HEADER_SIZE && addr < base + len
    }

    /// Count of `free`/`realloc` calls that handed us a pointer
    /// OUTSIDE this heap's arena (a cross-allocator free). Diagnostic.
    pub fn foreign_free_count(&self) -> usize {
        self.foreign_frees.load(Ordering::Relaxed)
    }

    /// Try to allocate from the slab. Returns null if no free slot or size too large.
    #[inline]
    fn slab_alloc(&self, size: usize) -> *mut core::ffi::c_void {
        if size > SLAB_SLOT_SIZE {
            return ptr::null_mut();
        }

        let bitmap = self.slab_used_bitmap.load(Ordering::Relaxed);
        if bitmap == 0xFF {
            return ptr::null_mut(); // all slots occupied
        }

        // Find first CLEAR bit (first free slot) — O(1)
        let slot = (!bitmap).trailing_zeros() as usize;

        // Set the bit (mark as occupied)
        self.slab_used_bitmap
            .store(bitmap | (1 << slot), Ordering::Relaxed);

        #[cfg(feature = "stats")]
        {
            let used =
                self.used_bytes.fetch_add(SLAB_SLOT_SIZE, Ordering::Relaxed) + SLAB_SLOT_SIZE;
            let _ = self.peak_bytes.fetch_max(used, Ordering::Relaxed);
        }

        unsafe { self.slab_base().add(slot * SLAB_SLOT_SIZE) as *mut core::ffi::c_void }
    }

    /// Return a slab slot. Caller must verify `is_in_slab(ptr)` first.
    #[inline]
    fn slab_free(&self, ptr: *mut u8) {
        let offset = ptr as usize - self.slab_base() as usize;
        let slot = offset / SLAB_SLOT_SIZE;

        // Clear the bit (mark as free)
        let bitmap = self.slab_used_bitmap.load(Ordering::Relaxed);
        self.slab_used_bitmap
            .store(bitmap & !(1 << slot), Ordering::Relaxed);

        #[cfg(feature = "stats")]
        self.used_bytes.fetch_sub(SLAB_SLOT_SIZE, Ordering::Relaxed);
    }

    // ── Public API ─────────────────────────────────────────────────────

    /// Allocate `size` bytes ([`ALIGN`]-aligned). Returns null on failure.
    ///
    /// Allocations ≤ 64 bytes try the slab cache first (O(1)). Larger
    /// allocations use first-fit free-list search. Splits blocks when the
    /// remainder is large enough for another header + minimum allocation.
    pub fn alloc(&self, size: usize) -> *mut core::ffi::c_void {
        if size == 0 {
            return ptr::null_mut();
        }

        // Slab fast-path for small allocations. Kept: it is already O(1), so
        // it is not what phase-391 W2 set out to replace, and keeping it means
        // `capacity()`/`used()` keep their existing basis.
        if size <= SLAB_SLOT_SIZE {
            let ptr = self.slab_alloc(size);
            if !ptr.is_null() {
                return ptr;
            }
            // Slab full — fall through to the general allocator.
        }

        // phase-391 W2 — was a first-fit walk of an address-ordered free list,
        // O(n) in the number of free blocks and therefore unbounded in the
        // worst case. rlsf is O(1) for allocate and free regardless of heap
        // state (two-level segregated fit + bitmaps + a CLZ).
        unsafe {
            self.ensure_init();
            let layout = match Layout::from_size_align(size, ALIGN) {
                Ok(l) => l,
                Err(_) => return ptr::null_mut(),
            };
            let tlsf = &mut *self.tlsf.get();
            match tlsf.allocate(layout) {
                Some(p) => {
                    #[cfg(feature = "stats")]
                    {
                        // phase-412 -- charge the USABLE size, not the requested
                        // one. `free` has only the pointer, so the only size it
                        // can credit is what rlsf reports for the block; if alloc
                        // charged `size` and free credited the usable size (>= it,
                        // rounded to GRANULARITY) the counter would drift toward
                        // zero and stick there.
                        //
                        // Usable is also the honest figure: it is what the block
                        // costs the arena, which is what a heap-size knob covers.
                        let charged =
                            Tlsf::<'static, FlBitmap, u16, FLLEN, SLLEN>::allocation_usable_size(p);
                        let used = self.used_bytes.fetch_add(charged, Ordering::Relaxed) + charged;
                        let _ = self.peak_bytes.fetch_max(used, Ordering::Relaxed);
                        // Issue 1370 — `!size` so the max of the inverted
                        // value is the min of the real one, and zero (the
                        // `.bss` initial state) means "nothing yet".
                        let _ = self.min_request.fetch_max(!size, Ordering::Relaxed);
                        let _ = self.max_request.fetch_max(size, Ordering::Relaxed);
                    }
                    p.as_ptr() as *mut core::ffi::c_void
                }
                None => ptr::null_mut(),
            }
        }
    }

    /// Reallocate: alloc new block, copy old data, free old block.
    pub fn realloc(&self, old_ptr: *mut core::ffi::c_void, size: usize) -> *mut core::ffi::c_void {
        if old_ptr.is_null() {
            return self.alloc(size);
        }
        if size == 0 {
            self.free(old_ptr);
            return ptr::null_mut();
        }

        // #190 — foreign old pointer (not from this heap): there is no header
        // to read a size from, and `free` would corrupt live memory.
        //
        // Issue 1719 — so it is REFUSED: NULL, the foreign block untouched and
        // still the caller's, exactly as a failed `realloc` leaves it. This
        // used to copy `size` bytes out of it on the theory that its "true
        // length is unknown but ≥ what the caller is reallocating around" —
        // which is backwards on a GROW, the one case realloc exists for: the
        // copy read past the foreign block's end. The copy length must come
        // from the allocator that owns the block, and this one does not.
        if !self.is_in_slab(old_ptr as *mut u8) && !self.is_in_heap(old_ptr as *mut u8) {
            let n = self.foreign_frees.load(Ordering::Relaxed);
            self.foreign_frees.store(n + 1, Ordering::Relaxed);
            return ptr::null_mut();
        }

        let new_ptr = self.alloc(size);
        if new_ptr.is_null() {
            return ptr::null_mut();
        }

        // phase-391 W2 follow-up — the heap branch used to read the OLD
        // free-list `BlockHeader` at `old_ptr - 8` for the size. Heap pointers
        // now come from rlsf, whose used-block header at that offset packs
        // size WITH flag bits in a different layout, so that read returned a
        // corrupted size and the copy ran out of bounds. Slab pointers are
        // still fixed-size and safe; heap pointers now go through rlsf's own
        // `reallocate`, which knows its own headers.
        if self.is_in_slab(old_ptr as *mut u8) {
            unsafe {
                let copy_size = if SLAB_SLOT_SIZE < size {
                    SLAB_SLOT_SIZE
                } else {
                    size
                };
                ptr::copy_nonoverlapping(old_ptr as *const u8, new_ptr as *mut u8, copy_size);
            }
            self.free(old_ptr);
            return new_ptr;
        }
        // Heap pointer: undo the speculative alloc above and let rlsf move the
        // block itself (it preserves the old block on failure).
        self.free(new_ptr);
        unsafe {
            self.ensure_init();
            let layout = match Layout::from_size_align(size, ALIGN) {
                Ok(l) => l,
                Err(_) => return ptr::null_mut(),
            };
            let tlsf = &mut *self.tlsf.get();
            let Some(nn) = core::ptr::NonNull::new(old_ptr as *mut u8) else {
                return ptr::null_mut();
            };
            match tlsf.reallocate(nn, layout) {
                Some(p) => p.as_ptr() as *mut core::ffi::c_void,
                None => ptr::null_mut(),
            }
        }
    }

    /// Return a block to the allocator.
    ///
    /// Slab pointers are returned to the slab bitmap (O(1)). Free-list
    /// pointers are inserted in address order with coalescing.
    pub fn free(&self, ptr: *mut core::ffi::c_void) {
        if ptr.is_null() {
            return;
        }

        // Slab fast-path (unchanged).
        if self.is_in_slab(ptr as *mut u8) {
            self.slab_free(ptr as *mut u8);
            return;
        }

        // #190 hardening, preserved verbatim in intent: refuse pointers
        // outside this heap's arena. A cross-allocator free (a Rust-global-heap
        // or static pointer handed to `z_free`) must never reach the allocator
        // — under the old free list it would have been spliced in as if
        // `ptr - 8` were a block header; under rlsf it would corrupt a block
        // header just the same. Dropping a foreign pointer leaks at worst.
        if !self.is_in_heap(ptr as *mut u8) {
            // issue 0851 — load+store, not `fetch_add`. This counter is
            // DIAGNOSTIC (`foreign_frees()` at line 233 is its only reader), and
            // the ESP32-C3 fixture target `riscv32imc-unknown-none-elf` has no
            // atomic CAS, so `fetch_add` does not exist there. The sibling
            // increment in `realloc` already uses exactly this idiom; this site
            // was the one that did not, and it broke the whole esp32 fixture
            // lane. A lost increment under contention costs an inaccurate
            // diagnostic, which is the right trade for a counter nothing
            // allocates against.
            let n = self.foreign_frees.load(Ordering::Relaxed);
            self.foreign_frees.store(n + 1, Ordering::Relaxed);
            return;
        }

        // phase-391 W2 — O(1) free. `deallocate` needs the alignment the block
        // was allocated with; this heap allocates everything at ALIGN.
        unsafe {
            self.ensure_init();
            let tlsf = &mut *self.tlsf.get();
            if let Some(nn) = NonNull::new(ptr as *mut u8) {
                // phase-412 -- BEFORE `deallocate`, which invalidates the block
                // header the size is read from. Until this existed the rlsf path
                // credited nothing, so `used()` was cumulative-allocated rather
                // than live and `peak()` merely tracked it: the island reported
                // 395,132 used against a 94,720-byte arena.
                #[cfg(feature = "stats")]
                {
                    let freed =
                        Tlsf::<'static, FlBitmap, u16, FLLEN, SLLEN>::allocation_usable_size(nn);
                    // Saturating, not `fetch_sub`: an unmatched free would wrap,
                    // and a counter stuck at zero is wrong in a way a reader can
                    // see, where an enormous one looks like a measurement.
                    let _ =
                        self.used_bytes
                            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |u| {
                                Some(u.saturating_sub(freed))
                            });
                }
                tlsf.deallocate(nn, ALIGN);
            }
        }
    }

    /// Total managed heap capacity in bytes (main free-list region +
    /// slab region). The denominator that pairs with `used()` for a
    /// "used / total" footprint figure — same basis as `free_bytes()`.
    /// Always available (no atomics). Those two are not links because
    /// both are `#[cfg(feature = "stats")]`, which a default doc pass
    /// does not enable.
    pub fn capacity(&self) -> usize {
        self.arena().1 + SLAB_REGION_SIZE
    }

    /// Current heap usage in bytes (slab + free-list, including headers).
    ///
    /// Only available with the `stats` feature.
    #[cfg(feature = "stats")]
    pub fn used(&self) -> usize {
        self.used_bytes.load(Ordering::Relaxed)
    }

    /// Peak heap usage in bytes since boot.
    ///
    /// Only available with the `stats` feature.
    #[cfg(feature = "stats")]
    pub fn peak(&self) -> usize {
        self.peak_bytes.load(Ordering::Relaxed)
    }

    /// Free bytes remaining (approximate — does not account for fragmentation).
    ///
    /// Only available with the `stats` feature. For the SHAPE of the free
    /// memory — which is what decides whether a request fits — use
    /// [`free_shape`](Self::free_shape).
    #[cfg(feature = "stats")]
    pub fn free_bytes(&self) -> usize {
        self.capacity()
            .saturating_sub(self.used_bytes.load(Ordering::Relaxed))
    }

    /// The shape of the main arena's free memory, by WALKING
    /// rlsf's block list, not by subtraction.
    ///
    /// `free_bytes` (with the `stats` feature) answers "how many bytes are free" and
    /// cannot answer "does a request of N bytes fit", because an arena can hold
    /// the bytes in holes none of which is large enough. The quantity an
    /// external-fragmentation statement is made against is the LARGEST
    /// CONTIGUOUS free block, and this is the one place that can read it.
    ///
    /// O(blocks) — a DIAGNOSTIC path (the exhaustion report, a sizing probe),
    /// never the allocation path, which stays O(1). The slab is excluded: its
    /// slots are fixed 64-byte cells that serve only requests of at most that
    /// size, so they can neither cause nor relieve a large request's failure.
    ///
    /// Callers hold whatever lock serialises the allocator (the Zephyr funnel's
    /// spinlock); like every other method here it is single-threaded by
    /// contract.
    pub fn free_shape(&self) -> FreeShape {
        let mut shape = FreeShape::default();
        unsafe {
            self.ensure_init();
            let tlsf = &*self.tlsf.get();
            let base = self.arena().0;
            let len = self.pool_len.load(Ordering::Relaxed);
            if len == 0 {
                return shape;
            }
            let pool = NonNull::new_unchecked(ptr::slice_from_raw_parts_mut(base, len));
            for block in tlsf.iter_blocks(pool) {
                if block.is_occupied() {
                    continue;
                }
                let payload = block.max_payload_size();
                shape.free_total += payload;
                shape.free_blocks += 1;
                if payload > shape.largest_free {
                    shape.largest_free = payload;
                }
            }
        }
        shape
    }

    /// WHICH exhaustion a refused request of `size` bytes is.
    ///
    /// The `HEAP EXHAUSTED` line used to print the request and the capacity,
    /// which cannot tell "the arena is too small" from "the arena has the bytes
    /// in the wrong shape" — and the remedy differs: the first wants a bigger
    /// `NROS_MEMORY_HEAP_BYTES`, the second wants an allocation pattern (or a
    /// pool) that does not fragment, and a bigger arena only postpones it.
    pub fn classify_refusal(&self, size: usize) -> Exhaustion {
        Exhaustion::classify(size, self.free_shape())
    }

    /// The smallest and largest request the general (TLSF) path
    /// has SERVED since boot, `(0, 0)` before the first one.
    ///
    /// The ratio of the two is the input Robson's bound takes; it is what turns
    /// the "narrow spread" claim from an adjective into a number. Slab-served
    /// requests (≤ 64 B) are not counted here — they never reach the TLSF pools
    /// whose fragmentation is the question.
    #[cfg(feature = "stats")]
    pub fn request_spread(&self) -> (usize, usize) {
        let min = !self.min_request.load(Ordering::Relaxed);
        let max = self.max_request.load(Ordering::Relaxed);
        if max == 0 { (0, 0) } else { (min, max) }
    }
}

/// The shape of an arena's free memory. See
/// [`FreeListHeap::free_shape`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FreeShape {
    /// The PAYLOAD of the largest free block. NOT "the largest request the
    /// arena could serve": rlsf's O(1) search only looks in size classes every
    /// block of which is large enough, so a request is served from this block
    /// only when it is at least [`Exhaustion::reachable_payload`] of the
    /// request (measured: a 65,535-byte request refused with a
    /// 65,712-byte hole free).
    pub largest_free: usize,
    /// Sum of every free block's payload.
    pub free_total: usize,
    /// How many free blocks that sum is split across.
    pub free_blocks: usize,
}

/// The two exhaustions a refused allocation can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exhaustion {
    /// The free bytes, all together, are fewer than the request: the arena is
    /// too small for what is live, and raising it is the remedy.
    TooSmall,
    /// The free bytes would hold the request but no hole the allocator can
    /// REACH does: the failure is EXTERNAL FRAGMENTATION, and raising the arena
    /// only postpones it.
    Fragmented,
}

impl Exhaustion {
    /// The rule, separated from the walk so it is testable on any shape.
    ///
    /// "No hole holds it" is measured against [`Self::reachable_payload`], not
    /// against `size`: TLSF is a GOOD fit, not a best fit. It rounds the search
    /// up to the first size class whose EVERY block is large enough and never
    /// looks inside the request's own class, so a free block a little larger
    /// than the request can sit in the arena unused while the request is
    /// refused. Comparing against `size` called exactly that case TOO SMALL —
    /// the remedy for a full arena — on an arena with twice the request free
    /// (found by replaying a native talker's recorded traffic:
    /// 65,535 B refused, 128,704 B free in 2 holes, the larger 65,712 B).
    pub const fn classify(size: usize, shape: FreeShape) -> Self {
        if shape.free_total >= size && shape.largest_free < Self::reachable_payload(size) {
            Exhaustion::Fragmented
        } else {
            Exhaustion::TooSmall
        }
    }

    /// The smallest free-block PAYLOAD from which rlsf is GUARANTEED to serve
    /// a `size`-byte request at this crate's alignment and `SLLEN`.
    ///
    /// rlsf 0.2.3's `allocate`: the search size is `size` plus the used-block
    /// header (`GRANULARITY / 2`; [`ALIGN`] adds no padding because it IS
    /// `GRANULARITY / 2`), rounded up to `GRANULARITY`; `map_ceil` then
    /// rounds that up to the floor of the first second-level list above it,
    /// i.e. to a multiple of `2^(floor(log2(search)) - log2(SLLEN))`. A free
    /// block is at least that large exactly when its payload
    /// (`size - GRANULARITY / 2`, rlsf's `max_payload_size`) is at least the
    /// value returned here. Checked against the allocator itself by
    /// `reachable_payload_is_the_allocators_own_threshold`.
    pub const fn reachable_payload(size: usize) -> usize {
        let g = rlsf::GRANULARITY;
        let search = match size.checked_add(g / 2 + g - 1) {
            Some(v) => v & !(g - 1),
            None => return usize::MAX,
        };
        let log2 = usize::BITS - 1 - search.leading_zeros();
        let sli = SLLEN.trailing_zeros();
        let list_min = if log2 <= sli {
            search
        } else {
            let unit = 1usize << (log2 - sli);
            match search.checked_add(unit - 1) {
                Some(v) => v & !(unit - 1),
                None => return usize::MAX,
            }
        };
        list_min - g / 2
    }

    /// The word the exhaustion report prints.
    pub const fn as_str(self) -> &'static str {
        match self {
            Exhaustion::TooSmall => "TOO SMALL",
            Exhaustion::Fragmented => "FRAGMENTED",
        }
    }
}

// ============================================================================
// No `GlobalAlloc` impl here — phase-361 W8.c / issue 0594
// ============================================================================
//
// `FreeListHeap` used to implement `GlobalAlloc` behind a `global-alloc`
// feature so a bare-metal board could install it as the Rust
// `#[global_allocator]` directly. That made this crate a second allocator
// provider, and its one consumer reached the heap without passing through
// `nros_platform_alloc` — the sole allocation funnel RFC-0034 D6 defines.
//
// The heap is still the board's ARENA. The Rust side reaches it through the
// platform's `PlatformAlloc` impl, and `nros-platform` owns the single
// `#[global_allocator]` in the tree. The alignment contract that lived on the
// deleted impl now lives there: this arena's blocks are [`ALIGN`]-aligned, and
// a larger request is served by its over-align path rather than handed
// misaligned memory.

// ============================================================================
// Reusable heap-usage counter (stats feature)
// ============================================================================

/// Lightweight `used`/`peak` byte counter for instrumenting an allocator.
///
/// Mirrors the `used_bytes`/`peak_bytes` tracking [`FreeListHeap`] keeps under
/// the `stats` feature, but as a standalone unit so the RTOS allocator
/// wrappers (FreeRTOS `pvPortMalloc`, ThreadX `tx_byte_allocate`, Zephyr
/// `k_malloc`) in `nros-c` / `nros-cpp` can expose the same visibility into the
/// Rust global allocator's footprint.
///
/// Single-threaded bare-metal / RTOS use: `Relaxed` atomics. `AtomicUsize` is
/// already `Sync`, so this can live in a `static`.
#[cfg(feature = "stats")]
pub struct HeapStats {
    used_bytes: AtomicUsize,
    peak_bytes: AtomicUsize,
}

#[cfg(feature = "stats")]
impl Default for HeapStats {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "stats")]
impl HeapStats {
    /// Create a zeroed counter. `const` so it can be a `static`.
    pub const fn new() -> Self {
        Self {
            used_bytes: AtomicUsize::new(0),
            peak_bytes: AtomicUsize::new(0),
        }
    }

    /// Record a successful allocation of `size` bytes and update the peak.
    #[inline]
    pub fn on_alloc(&self, size: usize) {
        let used = self.used_bytes.fetch_add(size, Ordering::Relaxed) + size;
        let _ = self.peak_bytes.fetch_max(used, Ordering::Relaxed);
    }

    /// Record a deallocation of `size` bytes.
    #[inline]
    pub fn on_dealloc(&self, size: usize) {
        self.used_bytes.fetch_sub(size, Ordering::Relaxed);
    }

    /// Bytes currently outstanding.
    #[inline]
    pub fn used(&self) -> usize {
        self.used_bytes.load(Ordering::Relaxed)
    }

    /// Peak outstanding bytes since boot.
    #[inline]
    pub fn peak(&self) -> usize {
        self.peak_bytes.load(Ordering::Relaxed)
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// phase-593 W1 -- a heap declared `N = 0` manages the region it is
    /// handed: allocations land inside it, its capacity is the region's, and
    /// a region offered after the first allocation is refused.
    #[test]
    fn a_heap_manages_the_region_it_is_handed() {
        #[repr(C, align(16))]
        struct Ram([u8; 8192]);
        let mut ram = Ram([0; 8192]);
        let base = ram.0.as_mut_ptr();
        let heap: FreeListHeap<0> = FreeListHeap::new();
        assert_eq!(unsafe { heap.use_region(base, 8192) }, 8192);
        assert_eq!(heap.capacity(), 8192 + SLAB_REGION_SIZE);
        let p = heap.alloc(1024) as usize;
        assert!(
            p >= base as usize && p + 1024 <= base as usize + 8192,
            "{p:#x}"
        );
        heap.free(p as *mut core::ffi::c_void);
        assert_eq!(
            heap.foreign_free_count(),
            0,
            "a region pointer is not foreign"
        );
        assert_eq!(
            unsafe { heap.use_region(base, 4096) },
            0,
            "refused once initialised"
        );
    }

    #[test]
    fn a_misaligned_region_is_refused() {
        let mut ram = [0u8; 256];
        let heap: FreeListHeap<0> = FreeListHeap::new();
        let odd = unsafe { ram.as_mut_ptr().add(1) };
        let odd = if (odd as usize).is_multiple_of(ALIGN) {
            unsafe { odd.add(1) }
        } else {
            odd
        };
        assert_eq!(unsafe { heap.use_region(odd, 128) }, 0);
    }

    #[test]
    fn slab_alloc_and_free() {
        let heap: FreeListHeap<1024> = FreeListHeap::new();

        // Allocate a small buffer — should hit slab
        let p1 = heap.alloc(32);
        assert!(!p1.is_null());
        assert!(heap.is_in_slab(p1 as *mut u8));

        // Free and reallocate — should reuse same slot
        heap.free(p1);
        let p2 = heap.alloc(32);
        assert!(!p2.is_null());
        assert!(heap.is_in_slab(p2 as *mut u8));
        assert_eq!(p1, p2); // same slot reused (first free bit)
        heap.free(p2);
    }

    #[test]
    fn slab_exhaustion_falls_through() {
        let heap: FreeListHeap<4096> = FreeListHeap::new();

        // Fill all 8 slab slots
        let mut ptrs = [ptr::null_mut(); SLAB_SLOT_COUNT];
        for p in &mut ptrs {
            *p = heap.alloc(16);
            assert!(!p.is_null());
            assert!(heap.is_in_slab(*p as *mut u8));
        }

        // 9th small alloc falls through to free-list
        let overflow = heap.alloc(16);
        assert!(!overflow.is_null());
        assert!(!heap.is_in_slab(overflow as *mut u8));

        // Free all
        for p in &ptrs {
            heap.free(*p);
        }
        heap.free(overflow);
    }

    #[test]
    fn large_alloc_skips_slab() {
        let heap: FreeListHeap<4096> = FreeListHeap::new();

        // > SLAB_SLOT_SIZE goes directly to free-list
        let p = heap.alloc(128);
        assert!(!p.is_null());
        assert!(!heap.is_in_slab(p as *mut u8));
        heap.free(p);
    }

    #[test]
    fn realloc_slab_to_freelist() {
        let heap: FreeListHeap<4096> = FreeListHeap::new();

        // Small alloc → slab
        let p1 = heap.alloc(32);
        assert!(heap.is_in_slab(p1 as *mut u8));

        // Write data
        unsafe {
            ptr::write_bytes(p1 as *mut u8, 0xAB, 32);
        }

        // Realloc to larger → moves to free-list, copies data
        let p2 = heap.realloc(p1, 128);
        assert!(!p2.is_null());
        assert!(!heap.is_in_slab(p2 as *mut u8));

        // Verify data was copied
        unsafe {
            let slice = core::slice::from_raw_parts(p2 as *const u8, 32);
            assert!(slice.iter().all(|&b| b == 0xAB));
        }

        heap.free(p2);
    }

    #[test]
    fn zero_size_returns_null() {
        let heap: FreeListHeap<1024> = FreeListHeap::new();
        assert!(heap.alloc(0).is_null());
    }

    #[test]
    fn free_null_is_noop() {
        let heap: FreeListHeap<1024> = FreeListHeap::new();
        heap.free(ptr::null_mut()); // should not panic
    }

    #[test]
    fn freelist_coalescing() {
        let heap: FreeListHeap<4096> = FreeListHeap::new();

        // Allocate three adjacent blocks (> SLAB_SLOT_SIZE to skip slab)
        let p1 = heap.alloc(128);
        let p2 = heap.alloc(128);
        let p3 = heap.alloc(128);
        assert!(!p1.is_null());
        assert!(!p2.is_null());
        assert!(!p3.is_null());

        // Free middle, then neighbours — should coalesce
        heap.free(p2);
        heap.free(p1);
        heap.free(p3);

        // Should be able to allocate a large block from coalesced region
        let big = heap.alloc(384);
        assert!(!big.is_null());
        heap.free(big);
    }

    /// Issue 1370 — a fresh arena is one hole, and the walk says so.
    #[test]
    fn a_fresh_arena_is_one_free_block() {
        let heap: FreeListHeap<4096> = FreeListHeap::new();
        let s = heap.free_shape();
        assert_eq!(s.free_blocks, 1, "{s:?}");
        assert_eq!(s.largest_free, s.free_total, "{s:?}");
        assert!(s.free_total > 4096 - 128, "{s:?}");
        assert_eq!(heap.classify_refusal(8192), Exhaustion::TooSmall);
    }

    /// Issue 1370 — the case the old `HEAP EXHAUSTED` line could not name: the
    /// arena HOLDS the bytes and no hole is big enough. Checkerboard the arena
    /// with 256-byte blocks and free every other one; a 1 KiB request then
    /// fails with more than 1 KiB free.
    #[test]
    fn a_checkerboarded_arena_is_classified_as_fragmented() {
        let heap: FreeListHeap<8192> = FreeListHeap::new();
        let mut held = [ptr::null_mut(); 64];
        let mut n = 0;
        while n < held.len() {
            let p = heap.alloc(256);
            if p.is_null() {
                break;
            }
            held[n] = p;
            n += 1;
        }
        assert!(n >= 16, "precondition: the arena filled with {n} blocks");
        for p in held[..n].iter().step_by(2) {
            heap.free(*p);
        }
        let s = heap.free_shape();
        assert!(s.free_total >= 1024, "half the arena is free: {s:?}");
        assert!(s.largest_free < 1024, "and no hole holds 1 KiB: {s:?}");
        assert!(
            heap.alloc(1024).is_null(),
            "so the request really is refused"
        );
        assert_eq!(heap.classify_refusal(1024), Exhaustion::Fragmented);
        // The same arena refusing a request bigger than everything free is the
        // OTHER exhaustion, and must say so.
        assert_eq!(
            heap.classify_refusal(s.free_total + 1),
            Exhaustion::TooSmall
        );
        // And coalescing really does undo it: free the rest, one hole again.
        for p in held[..n].iter().skip(1).step_by(2) {
            heap.free(*p);
        }
        let s = heap.free_shape();
        assert_eq!(s.free_blocks, 1, "every block freed coalesces: {s:?}");
        assert!(!heap.alloc(1024).is_null());
    }

    #[test]
    fn the_classification_rule_is_exactly_bytes_versus_holes() {
        let shape = |largest_free, free_total| FreeShape {
            largest_free,
            free_total,
            free_blocks: 2,
        };
        assert_eq!(
            Exhaustion::classify(100, shape(50, 99)),
            Exhaustion::TooSmall
        );
        assert_eq!(
            Exhaustion::classify(100, shape(50, 100)),
            Exhaustion::Fragmented
        );
        // A hole the allocator can reach is not an exhaustion at all; classify
        // says TooSmall (not Fragmented) because fragmentation did not refuse
        // it.
        let reach = Exhaustion::reachable_payload(100);
        assert_eq!(
            Exhaustion::classify(100, shape(reach, 2 * reach)),
            Exhaustion::TooSmall
        );
        // A hole that holds the bytes but sits in a class the O(1) search
        // skips IS the fragmentation verdict — the case issue 1370's replay
        // found misreported as TooSmall.
        assert!(reach > 100);
        assert_eq!(
            Exhaustion::classify(100, shape(reach - 1, 2 * reach)),
            Exhaustion::Fragmented
        );
    }

    /// Issue 1370 — `reachable_payload` restates rlsf's search rounding, so it
    /// is checked against the allocator rather than trusted: for a spread of
    /// request sizes, an arena whose one usable free block has exactly the
    /// reachable payload serves the request, and one granule less refuses it.
    /// The hole is cut by allocating it, pinning the rest of the arena behind
    /// it, and freeing it.
    #[test]
    fn reachable_payload_is_the_allocators_own_threshold() {
        let g = rlsf::GRANULARITY;
        let mut skipped_holes_that_fit = 0;
        for &size in &[65usize, 100, 200, 333, 1000, 2048, 4000, 9000, 20000] {
            let reach = Exhaustion::reachable_payload(size);
            assert!(reach >= size, "{size}: {reach}");
            for (payload, expect_ok) in [(reach, true), (reach - g, false)] {
                let heap: FreeListHeap<65536> = FreeListHeap::new();
                // Occupy the slab, so a sub-64-byte hole is cut from (and a
                // sub-64-byte request served by) TLSF — the slab-overflow path
                // every image takes once its eight cells are in use.
                for _ in 0..SLAB_SLOT_COUNT {
                    assert!(!heap.alloc(SLAB_SLOT_SIZE).is_null());
                }
                let hole = heap.alloc(payload);
                assert!(!hole.is_null());
                // Pin everything behind the hole so it cannot coalesce with
                // it and no tail block competes with it: keep taking the
                // largest block the allocator will still hand out (which is
                // itself below `largest_free`, by the very rounding under
                // test) until what is left is smaller than one granule.
                loop {
                    let mut pin = heap.free_shape().largest_free;
                    while pin >= g && heap.alloc(pin).is_null() {
                        pin -= g;
                    }
                    if pin < g {
                        break;
                    }
                }
                heap.free(hole);
                let s = heap.free_shape();
                assert_eq!(
                    s.largest_free, payload,
                    "{size}: precondition — the hole is the largest free block: {s:?}"
                );
                let got = heap.alloc(size);
                assert_eq!(
                    !got.is_null(),
                    expect_ok,
                    "{size} from a {payload}-byte hole (reach {reach}): {s:?}"
                );
                if !expect_ok {
                    // A hole that HOLDS the request and is still refused is
                    // the case the old `largest_free < size` rule called
                    // TOO SMALL; it is fragmentation, and must say so.
                    let want = if payload >= size {
                        skipped_holes_that_fit += 1;
                        Exhaustion::Fragmented
                    } else {
                        Exhaustion::TooSmall
                    };
                    assert_eq!(heap.classify_refusal(size), want, "{size}: {s:?}");
                }
            }
        }
        assert!(
            skipped_holes_that_fit >= 3,
            "the spread must include requests whose refusing hole still held them: \
             {skipped_holes_that_fit}"
        );
    }

    /// Issue 1370 — the spread Robson's bound takes, recorded from the TLSF
    /// path only.
    #[cfg(feature = "stats")]
    #[test]
    fn the_request_spread_records_the_tlsf_extremes() {
        let heap: FreeListHeap<8192> = FreeListHeap::new();
        assert_eq!(heap.request_spread(), (0, 0), "nothing served yet");
        let small = heap.alloc(16); // slab: not counted
        let a = heap.alloc(100);
        let b = heap.alloc(1500);
        let c = heap.alloc(300);
        assert_eq!(heap.request_spread(), (100, 1500));
        for p in [small, a, b, c] {
            heap.free(p);
        }
        assert_eq!(heap.request_spread(), (100, 1500), "sticky across frees");
    }

    /// Issue 2003 — every block, from BOTH paths, is `ALIGN`-aligned (16 on a
    /// 64-bit host) wherever the heap itself is placed. The heap is put behind
    /// a `u64` and not, so one of the two placements starts 8 mod 16 if the
    /// heap's own alignment is only 8: that is the linker placement that made
    /// the FVP image's slab hand Cyclone an 8-aligned LIFO. Checking a single
    /// placement passed by luck before the fix.
    #[test]
    fn every_block_is_align_aligned_wherever_the_heap_sits() {
        extern crate std;
        use std::boxed::Box;

        #[repr(C)]
        struct Behind {
            _pad: u64,
            heap: FreeListHeap<4096>,
        }
        let behind = Box::new(Behind {
            _pad: 0,
            heap: FreeListHeap::new(),
        });
        let bare: Box<FreeListHeap<4096>> = Box::default();

        for heap in [&behind.heap, &*bare] {
            // All eight slab slots, then the TLSF path at a few sizes.
            let mut ptrs = std::vec::Vec::new();
            for _ in 0..SLAB_SLOT_COUNT {
                let p = heap.alloc(16);
                assert!(heap.is_in_slab(p as *mut u8));
                ptrs.push(p);
            }
            for size in [8usize, 65, 200, 1000] {
                ptrs.push(heap.alloc(size));
            }
            for &p in &ptrs {
                assert!(!p.is_null());
                assert_eq!(p as usize % ALIGN, 0, "block {p:p} is not {ALIGN}-aligned");
            }
            for p in ptrs {
                heap.free(p);
            }
        }
        assert_eq!(ALIGN, 2 * core::mem::size_of::<usize>());
    }

    #[cfg(feature = "stats")]
    #[test]
    fn heap_stats_counter() {
        let stats = HeapStats::new();
        assert_eq!(stats.used(), 0);
        assert_eq!(stats.peak(), 0);

        stats.on_alloc(100);
        stats.on_alloc(50);
        assert_eq!(stats.used(), 150);
        assert_eq!(stats.peak(), 150);

        stats.on_dealloc(100);
        assert_eq!(stats.used(), 50);
        assert_eq!(stats.peak(), 150); // peak is sticky

        stats.on_alloc(200);
        assert_eq!(stats.used(), 250);
        assert_eq!(stats.peak(), 250);
    }

    #[cfg(feature = "stats")]
    #[test]
    fn stats_track_slab_and_freelist() {
        let heap: FreeListHeap<4096> = FreeListHeap::new();

        assert_eq!(heap.used(), 0);

        // Slab alloc
        let p1 = heap.alloc(32);
        assert_eq!(heap.used(), SLAB_SLOT_SIZE); // slab charges full slot

        // Free-list alloc
        let p2 = heap.alloc(128);
        let used_after_both = heap.used();
        assert!(used_after_both > SLAB_SLOT_SIZE);

        // Free both
        heap.free(p1);
        heap.free(p2);
        assert_eq!(heap.used(), 0);

        // Peak should reflect the maximum
        assert!(heap.peak() >= used_after_both);
    }

    // phase-391 W2 follow-up — realloc used to read the retired free-list
    // BlockHeader under rlsf-owned pointers (an OOB read; not deterministically
    // assertable without miri, so these pin the REPLACEMENT's contract).
    #[test]
    fn heap_realloc_grow_preserves_content() {
        static H: FreeListHeap<{ 32 * 1024 }> = FreeListHeap::new();
        let p = H.alloc(200) as *mut u8; // > SLAB_SLOT_SIZE -> heap
        assert!(!p.is_null());
        for i in 0..200u32 {
            unsafe { *p.add(i as usize) = (i % 251) as u8 };
        }
        let q = H.realloc(p as *mut core::ffi::c_void, 1000) as *mut u8;
        assert!(!q.is_null());
        for i in 0..200u32 {
            assert_eq!(unsafe { *q.add(i as usize) }, (i % 251) as u8, "byte {i}");
        }
        H.free(q as *mut core::ffi::c_void);
    }

    #[test]
    fn heap_realloc_shrink_then_reuse() {
        static H: FreeListHeap<{ 32 * 1024 }> = FreeListHeap::new();
        let p = H.alloc(1000);
        assert!(!p.is_null());
        let q = H.realloc(p, 100);
        assert!(!q.is_null());
        // The allocator must still be coherent afterwards: a fresh large
        // alloc succeeds and does not alias the live block.
        let r = H.alloc(2000);
        assert!(!r.is_null());
        assert_ne!(q, r);
        H.free(q);
        H.free(r);
    }

    /// Issue 1719 — a foreign pointer has no header this heap can size, so a
    /// realloc of it must REFUSE rather than copy the requested size out of
    /// it. The foreign block is 16 bytes followed by a guard pattern; the old
    /// branch copied 256 bytes, guard included, into the new block.
    #[test]
    fn foreign_realloc_is_refused_and_never_reads_past_the_block() {
        static H: FreeListHeap<{ 32 * 1024 }> = FreeListHeap::new();
        let mut outside = [0xA5u8; 256];
        outside[..16].fill(0x11);
        let before = H.foreign_free_count();
        let q = H.realloc(outside.as_mut_ptr() as *mut core::ffi::c_void, 256);
        if !q.is_null() {
            let tail = unsafe { core::slice::from_raw_parts(q as *const u8, 256) };
            let copied_guard = tail[16..].iter().filter(|b| **b == 0xA5).count();
            panic!(
                "a foreign realloc returned a block ({copied_guard} guard bytes copied from past \
                 the foreign block's end)"
            );
        }
        assert_eq!(H.foreign_free_count(), before + 1, "the refusal is counted");
        assert!(
            outside[..16].iter().all(|b| *b == 0x11),
            "the foreign block is untouched"
        );
    }

    #[test]
    fn slab_realloc_promotes_to_heap_with_content() {
        static H: FreeListHeap<{ 32 * 1024 }> = FreeListHeap::new();
        let p = H.alloc(32) as *mut u8; // slab
        for i in 0..32u8 {
            unsafe { *p.add(i as usize) = i };
        }
        let q = H.realloc(p as *mut core::ffi::c_void, 500) as *mut u8; // heap
        assert!(!q.is_null());
        for i in 0..32u8 {
            assert_eq!(unsafe { *q.add(i as usize) }, i);
        }
        H.free(q as *mut core::ffi::c_void);
    }
}

#[cfg(all(test, feature = "stats"))]
mod stats_accounting_tests {
    use super::*;

    /// phase-412 -- `used()` must come back DOWN.
    ///
    /// The rlsf free path credited nothing, so `used()` was
    /// cumulative-allocated: the island reported 395,132 used against a
    /// 94,720-byte arena, and `peak()` merely tracked it. A counter that only
    /// grows cannot size a heap knob, which is the whole reason it exists.
    #[test]
    fn freeing_returns_the_bytes_to_the_counter() {
        static H: FreeListHeap<8192> = FreeListHeap::new();
        let base = H.used();

        // Larger than SLAB_SLOT_SIZE, so this is the rlsf path rather than the
        // slab fast-path, which was already symmetric.
        let p = H.alloc(1024);
        assert!(!p.is_null());
        let after_alloc = H.used();
        assert!(
            after_alloc >= base + 1024,
            "alloc charged {} for a 1024-byte request",
            after_alloc - base
        );

        H.free(p);
        assert_eq!(H.used(), base, "free did not credit what alloc charged");
    }

    /// Churn must not drift the counter in either direction.
    #[test]
    fn repeated_churn_does_not_drift() {
        static H: FreeListHeap<8192> = FreeListHeap::new();
        let base = H.used();
        for _ in 0..64 {
            let p = H.alloc(512);
            assert!(!p.is_null());
            H.free(p);
        }
        assert_eq!(H.used(), base, "64 alloc/free pairs drifted the counter");
    }

    /// Sizes that are not multiples of GRANULARITY are where an asymmetric
    /// charge/credit shows up fastest.
    #[test]
    fn odd_sizes_round_trip() {
        static H: FreeListHeap<16384> = FreeListHeap::new();
        let base = H.used();
        let mut ps = [core::ptr::null_mut(); 8];
        for (i, p) in ps.iter_mut().enumerate() {
            *p = H.alloc(65 + i * 37);
            assert!(!p.is_null());
        }
        for p in ps {
            H.free(p);
        }
        assert_eq!(H.used(), base, "odd-sized blocks drifted the counter");
    }
}
