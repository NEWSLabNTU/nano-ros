//! Shared publisher blocks: what C++'s copyable `Publisher<M>::SharedPtr`
//! points at.
//!
//! A block is a reference count plus room for ONE C++ `rclcpp::Publisher<M>`
//! object, whose size does not depend on `M`. C++ copies a handle by
//! [`nros_cpp_publisher_block_retain`] and drops one by
//! [`nros_cpp_publisher_block_release`]; the call that drops the count to zero
//! tells C++ to run the publisher's destructor, after which C++ returns the
//! block with [`nros_cpp_publisher_block_free`]. Freeing is a separate step so
//! that a block whose count reached zero cannot be handed out again while the
//! object in it is still being destroyed.
//!
//! WHERE A BLOCK LIVES. On the native host (`platform-posix` with `alloc`) a
//! block is a heap allocation, as upstream's `std::shared_ptr` is. Everywhere
//! else it is a slot of [`PUBLISHER_BLOCKS`], a named `.bss` static sized from
//! the image's declared publisher count, so the memory is visible to
//! `mem-report` and creating one publisher more than the image declared fails
//! cleanly instead of reaching for a heap. The `publisher-block-pool` feature
//! selects the static pool on the host too, for tests.
//!
//! THE COUNT IS ATOMIC. `portable_atomic`, never `core::sync::atomic`: a
//! target without compare-and-swap gets the backend its image chooses, and one
//! that chooses none is refused at build time.

use core::{ffi::c_void, mem::size_of};
use portable_atomic::{AtomicBool, AtomicU32, Ordering};

/// Bytes a block reserves beyond the publisher storage
/// (`NROS_CPP_PUBLISHER_STORAGE_SIZE`): the 256-byte topic-name cache and the
/// C++ object's other members, with headroom. C++ checks
/// `sizeof(Publisher<M>)` against the same sum at compile time.
pub const NROS_CPP_PUBLISHER_BLOCK_EXTRA: usize = 384;

/// The payload one block holds, in bytes: the C++ `Publisher<M>` object.
/// Mirrors `NROS_CPP_PUBLISHER_STORAGE_SIZE + NROS_CPP_PUBLISHER_BLOCK_EXTRA`.
const PAYLOAD_BYTES: usize = size_of::<nros::internals::RmwPublisher>()
    + 3 * size_of::<usize>()
    + NROS_CPP_PUBLISHER_BLOCK_EXTRA;

/// The payload's alignment. C++'s publisher storage is `alignas(8)`.
const PAYLOAD_ALIGN: usize = 8;

/// One block. `#[repr(C)]` so the payload's offset is fixed.
#[repr(C)]
pub(crate) struct Block {
    /// Handles alive. Zero once the last one is released.
    refs: AtomicU32,
    /// Held from acquire until free, independently of `refs`.
    in_use: AtomicBool,
    payload: [u64; PAYLOAD_BYTES.div_ceil(8)],
}

impl Block {
    const fn new() -> Self {
        Self {
            refs: AtomicU32::new(0),
            in_use: AtomicBool::new(false),
            payload: [0; PAYLOAD_BYTES.div_ceil(8)],
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/publisher_blocks.rs"));

/// Heap blocks on the native host, unless a test asks for the pool.
const HEAP_BLOCKS: bool = cfg!(all(
    feature = "alloc",
    feature = "platform-posix",
    not(feature = "publisher-block-pool")
));

/// The image's publisher blocks, sized from its declared publisher count
/// (`[image.<id>.knobs.entity] max_publishers`, or the count the build derives
/// from the declarations), never fewer than one. Empty on the native host,
/// where blocks come from the heap.
#[allow(clippy::declare_interior_mutable_const)]
const EMPTY_BLOCK: Block = Block::new();
static PUBLISHER_BLOCKS: [Block; if HEAP_BLOCKS {
    0
} else {
    PUBLISHER_BLOCK_COUNT
}] = [EMPTY_BLOCK; if HEAP_BLOCKS {
    0
} else {
    PUBLISHER_BLOCK_COUNT
}];

/// Whether the static pool has warned that it is full, so it says so once.
static FULL_REPORTED: AtomicBool = AtomicBool::new(false);

fn claim_from_pool() -> *mut Block {
    for b in PUBLISHER_BLOCKS.iter() {
        if b.in_use
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            b.refs.store(1, Ordering::Relaxed);
            return core::ptr::from_ref(b).cast_mut();
        }
    }
    if !FULL_REPORTED.swap(true, Ordering::Relaxed) {
        nros_log::log_error!(
            nros_log::get_logger("nros-cpp"),
            "create_publisher: all {} publisher blocks are in use; the image declares \
             fewer publishers than it creates. Raise [image.<id>.knobs.entity] \
             max_publishers.",
            PUBLISHER_BLOCKS.len()
        );
    }
    core::ptr::null_mut()
}

#[cfg(feature = "alloc")]
fn claim_from_heap() -> *mut Block {
    let b = alloc::boxed::Box::new(Block::new());
    b.in_use.store(true, Ordering::Relaxed);
    b.refs.store(1, Ordering::Relaxed);
    alloc::boxed::Box::into_raw(b)
}

/// Acquire a block holding one handle, for a C++ object of `size` bytes and
/// `align` alignment. Writes the payload address to `out_payload`.
///
/// Returns null, and leaves `out_payload` untouched, when the object does not
/// fit a block (a build mismatch, never a configuration) or when every block
/// of the static pool is in use; the second is reported once, naming the knob.
///
/// # Safety
/// `out_payload` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_block_acquire(
    size: usize,
    align: usize,
    out_payload: *mut *mut c_void,
) -> *mut c_void {
    if out_payload.is_null() || size > PAYLOAD_BYTES || align > PAYLOAD_ALIGN {
        return core::ptr::null_mut();
    }
    #[cfg(feature = "alloc")]
    let block = if HEAP_BLOCKS {
        claim_from_heap()
    } else {
        claim_from_pool()
    };
    #[cfg(not(feature = "alloc"))]
    let block = claim_from_pool();
    if block.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: `block` is a live block this call just claimed, and the caller
    // guarantees `out_payload` is writable.
    unsafe {
        *out_payload = core::ptr::addr_of_mut!((*block).payload).cast::<c_void>();
    }
    block.cast::<c_void>()
}

/// Add one handle to a block. Returns the count after the increment.
///
/// # Safety
/// `block` must be a block from [`nros_cpp_publisher_block_acquire`] that
/// still has at least one handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_block_retain(block: *mut c_void) -> u32 {
    // SAFETY: the caller guarantees a live block.
    let b = unsafe { &*block.cast::<Block>() };
    b.refs.fetch_add(1, Ordering::Relaxed) + 1
}

/// Drop one handle from a block. Returns the count after the decrement: zero
/// means the caller held the last handle and must destroy the object, then
/// call [`nros_cpp_publisher_block_free`].
///
/// # Safety
/// `block` must be a block from [`nros_cpp_publisher_block_acquire`] on which
/// the caller holds a handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_block_release(block: *mut c_void) -> u32 {
    // SAFETY: the caller guarantees a live block.
    let b = unsafe { &*block.cast::<Block>() };
    // AcqRel: every handle's writes to the object happen before the last
    // release, which then destroys it.
    b.refs.fetch_sub(1, Ordering::AcqRel) - 1
}

/// The number of handles on a block (upstream's `use_count()`). A snapshot:
/// another thread may copy or drop a handle right after.
///
/// # Safety
/// `block` must be a live block.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_block_use_count(block: *const c_void) -> u32 {
    // SAFETY: the caller guarantees a live block.
    let b = unsafe { &*block.cast::<Block>() };
    b.refs.load(Ordering::Acquire)
}

/// Return a block whose count is zero and whose object has been destroyed.
///
/// # Safety
/// `block` must be a block from [`nros_cpp_publisher_block_acquire`] whose
/// last handle was released, and nothing may use it afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_block_free(block: *mut c_void) {
    let b = block.cast::<Block>();
    #[cfg(feature = "alloc")]
    if HEAP_BLOCKS {
        // SAFETY: on the heap path every block came from `Box::into_raw`, and
        // the caller guarantees nothing uses it any more.
        drop(unsafe { alloc::boxed::Box::from_raw(b) });
        return;
    }
    // SAFETY: the caller guarantees a pool block that nothing uses any more.
    unsafe { &*b }.in_use.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    extern crate std;

    // The tests share the one pool, so they run one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn acquire() -> *mut c_void {
        let mut payload = core::ptr::null_mut();
        // SAFETY: `payload` is writable.
        unsafe { nros_cpp_publisher_block_acquire(64, 8, &mut payload) }
    }

    #[test]
    fn an_object_that_does_not_fit_is_refused() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut payload = core::ptr::null_mut();
        // SAFETY: `payload` is writable.
        let b = unsafe { nros_cpp_publisher_block_acquire(PAYLOAD_BYTES + 1, 8, &mut payload) };
        assert!(b.is_null());
        assert!(payload.is_null());
        // SAFETY: as above.
        let b = unsafe { nros_cpp_publisher_block_acquire(8, 16, &mut payload) };
        assert!(b.is_null());
    }

    #[test]
    fn the_last_release_reports_zero_and_free_makes_the_block_reusable() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let b = acquire();
        assert!(!b.is_null());
        // SAFETY: `b` is live and holds one handle.
        unsafe {
            assert_eq!(nros_cpp_publisher_block_use_count(b), 1);
            assert_eq!(nros_cpp_publisher_block_retain(b), 2);
            assert_eq!(nros_cpp_publisher_block_release(b), 1);
            assert_eq!(nros_cpp_publisher_block_release(b), 0);
            nros_cpp_publisher_block_free(b);
        }
    }

    // The static pool: exactly `PUBLISHER_BLOCK_COUNT` blocks, the next one is
    // refused, and a freed block is handed out again -- but not before it is
    // freed, even though its count is already zero.
    #[cfg(feature = "publisher-block-pool")]
    #[test]
    fn the_pool_holds_its_declared_count_and_reuses_only_freed_blocks() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let blocks: alloc::vec::Vec<_> = (0..PUBLISHER_BLOCK_COUNT).map(|_| acquire()).collect();
        assert!(blocks.iter().all(|b| !b.is_null()));
        assert!(acquire().is_null(), "one block more than the pool holds");
        // SAFETY: `blocks[0]` holds one handle.
        assert_eq!(unsafe { nros_cpp_publisher_block_release(blocks[0]) }, 0);
        assert!(acquire().is_null(), "released but not freed: still in use");
        // SAFETY: released, and its object (none here) is gone.
        unsafe { nros_cpp_publisher_block_free(blocks[0]) };
        let again = acquire();
        assert_eq!(again, blocks[0]);
        for b in blocks.iter().skip(1).chain(core::iter::once(&again)) {
            // SAFETY: each holds one handle.
            unsafe {
                assert_eq!(nros_cpp_publisher_block_release(*b), 0);
                nros_cpp_publisher_block_free(*b);
            }
        }
    }
}
