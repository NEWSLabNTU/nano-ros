// GitHub #5980 -- the FFI under C++'s owned `nros_slot::Slot` (`<nros/slot.hpp>`).
//! The C++ owned slot's FFI: claim, release, and the slot's bytes, by class
//! and index. `nros_slot::Slot` in `<nros/slot.hpp>` is the move-only owner built
//! on these; nothing else should call them.

use core::ffi::c_void;

use nros_node::slot_pool::{self, ClaimRefused, SlotClass, SlotId};

use crate::{
    NROS_CPP_RET_INVALID_ARGUMENT, NROS_CPP_RET_OK, NROS_CPP_RET_SLOT_CONTENDED,
    NROS_CPP_RET_SLOT_EXHAUSTED, nros_cpp_ret_t,
};

fn class_of(cls: u32) -> Option<SlotClass> {
    match cls {
        0 => Some(SlotClass::Small),
        1 => Some(SlotClass::Large),
        _ => None,
    }
}

/// Claim a slot of class `cls` (0 small, 1 large); its index goes to
/// `*out_index`. From thread context only.
///
/// # Safety
/// `out_index` must be null or point to writable storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_slot_claim(cls: u32, out_index: *mut u32) -> nros_cpp_ret_t {
    if out_index.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    match class_of(cls).map(slot_pool::claim) {
        None => NROS_CPP_RET_INVALID_ARGUMENT,
        Some(Ok(id)) => {
            // SAFETY: non-null, and the caller vouches it is writable.
            unsafe { out_index.write(id.index as u32) };
            NROS_CPP_RET_OK
        }
        Some(Err(ClaimRefused::Exhausted)) => NROS_CPP_RET_SLOT_EXHAUSTED,
        Some(Err(ClaimRefused::Contended)) => NROS_CPP_RET_SLOT_CONTENDED,
    }
}

/// Release slot `index` of class `cls`. Safe from an interrupt handler. A
/// slot that is not claimed is counted as a misuse (and asserts in a debug
/// build).
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_release(cls: u32, index: u32) {
    match class_of(cls) {
        Some(class) => {
            let _ = slot_pool::release(SlotId {
                class,
                index: index as usize,
            });
        }
        None => slot_pool::released_empty(),
    }
}

/// Count a release through an empty `nros_slot::Slot` (a use after move).
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_released_empty() {
    slot_pool::released_empty();
}

/// The bytes of slot `index` of class `cls`; null for an unknown class.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_data(cls: u32, index: u32) -> *mut c_void {
    class_of(cls).map_or(core::ptr::null_mut(), |class| {
        slot_pool::store(class).slot_ptr_at(index as usize).cast()
    })
}

/// The slot size of class `cls`; 0 for an unknown class.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_size(cls: u32) -> usize {
    class_of(cls).map_or(0, |class| slot_pool::store(class).bytes_per_slot())
}

/// Claims of `cls` refused because it had no free slot.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_refusals(cls: u32) -> u32 {
    class_of(cls).map_or(0, nros::slot::refusals)
}

/// Claims of `cls` refused because every attempt lost a race.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_contended(cls: u32) -> u32 {
    class_of(cls).map_or(0, nros::slot::contended)
}

/// Releases of something not held, over both classes.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_slot_misuses() -> u32 {
    slot_pool::misuses()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_from_an_empty_class_is_refused_as_exhausted() {
        let mut index = 99u32;
        // SAFETY: `index` is a valid local.
        let ret = unsafe { nros_cpp_slot_claim(0, &mut index) };
        assert_eq!(ret, NROS_CPP_RET_SLOT_EXHAUSTED);
        assert_eq!(index, 99, "a refused claim writes no index");
        // SAFETY: as above; null is allowed.
        unsafe {
            assert_eq!(
                nros_cpp_slot_claim(7, &mut index),
                NROS_CPP_RET_INVALID_ARGUMENT
            );
            assert_eq!(
                nros_cpp_slot_claim(0, core::ptr::null_mut()),
                NROS_CPP_RET_INVALID_ARGUMENT
            );
        }
    }

    #[test]
    fn a_release_through_an_empty_handle_is_counted() {
        let before = nros_cpp_slot_misuses();
        nros_cpp_slot_released_empty();
        assert!(nros_cpp_slot_misuses() > before);
    }
}
