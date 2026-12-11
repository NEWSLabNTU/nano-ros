//! Who created an endpoint, carried across the vtable without a field for it.
//!
//! [`nros_rmw::TopicInfo::runtime_created`] and
//! [`nros_rmw::ServiceInfo::runtime_created`] say the runtime made an endpoint
//! for its own use (parameter services, `/rosout`, the lifecycle services, an
//! action's internal endpoints). Only the metadata recorder reads it, and the
//! recorder is a Rust backend reached THROUGH the C vtable: [`crate::CffiSession`]
//! flattens the info into C arguments and [`crate::rust_adapter`] rebuilds it on
//! the far side. The C ABI has no slot for the fact and gains none, because no
//! transport needs it.
//!
//! So the two halves of this crate carry it between them. The session marks the
//! C name pointer it is about to hand the vtable; the adapter, rebuilding the
//! info, asks whether the name pointer it received is the marked one. Keyed on
//! the POINTER of this one call, never on the name's text: an application
//! endpoint that shares a runtime endpoint's name is a different call with a
//! different buffer, and stays unmarked.
//!
//! A C backend never asks, so it is unaffected. Two runtime creations racing on
//! two threads can lose the mark (the second finds the slot taken and records
//! nothing), which reads as "the application made it" -- the default, and never
//! the other way round. The recorder this exists for runs single-threaded.

use core::ffi::c_char;
use portable_atomic::{AtomicPtr, Ordering};

/// The C name pointer of the runtime-owned creation in flight, or null.
static MARKED: AtomicPtr<c_char> = AtomicPtr::new(core::ptr::null_mut());

/// Holds the mark for the duration of one vtable call; clears it on drop.
pub(crate) struct Mark(*mut c_char);

impl Drop for Mark {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // Only our own mark: a failed claim left someone else's in place.
            let _ = MARKED.compare_exchange(
                self.0,
                core::ptr::null_mut(),
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
        }
    }
}

/// Mark `name` (the pointer about to be passed as the entity's name) as a
/// runtime-owned creation when `runtime_created`, until the returned guard
/// drops.
pub(crate) fn mark(runtime_created: bool, name: *const c_char) -> Mark {
    let name = name.cast_mut();
    if !runtime_created || name.is_null() {
        return Mark(core::ptr::null_mut());
    }
    match MARKED.compare_exchange(
        core::ptr::null_mut(),
        name,
        Ordering::AcqRel,
        Ordering::Relaxed,
    ) {
        Ok(_) => Mark(name),
        Err(_) => Mark(core::ptr::null_mut()),
    }
}

/// Is `name` the pointer a runtime-owned creation marked? Asked only by the
/// adapter, which is built with `alloc`.
#[cfg_attr(not(feature = "alloc"), allow(dead_code))]
pub(crate) fn is_marked(name: *const c_char) -> bool {
    !name.is_null() && MARKED.load(Ordering::Acquire) == name.cast_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_names_one_pointer_and_clears_on_drop() {
        // Two buffers with the same text: two calls, two pointers.
        let first = *b"/n/get_parameters\0";
        let second = *b"/n/get_parameters\0";
        let a = first.as_ptr().cast::<c_char>();
        let b = second.as_ptr().cast::<c_char>();
        {
            let _m = mark(true, a);
            assert!(is_marked(a));
            assert!(!is_marked(b), "same text, different call");
        }
        assert!(!is_marked(a), "cleared on drop");
        let _m = mark(false, a);
        assert!(!is_marked(a), "an application creation marks nothing");
    }
}
