// GitHub #5980 -- the owned slot handle for C, over the core slot pool.
//! Owned slots for C: `<nros/slot.h>`.
//!
//! This is the extension surface for board code and the device companion
//! package, not the ROS user API: it is declared in `<nros/slot.h>`, never
//! under `rclc/`, and is left out of the generated `rclc` header. Its two
//! return codes are in the one table every C return code is in
//! (`RCLC_RET_SLOT_EXHAUSTED`, `RCLC_RET_SLOT_CONTENDED`).
//!
//! A C handle is two words by value. It owns its slot until it is released
//! or moved; both leave it empty. A use of an empty handle (a use after move)
//! asserts in a debug build, and a release through one is counted in every
//! build ([`nros_slot_misuses`]), since that bug costs a slot elsewhere.

use core::ffi::c_void;

use nros_node::slot_pool::{self, ClaimRefused, SlotClass, SlotId};

use crate::error::*;

/// `nros_slot_class_t`: the size class a slot is claimed from.
pub type nros_slot_class_t = u32;
/// The `small` class.
pub const NROS_SLOT_CLASS_SMALL: nros_slot_class_t = 0;
/// The `large` class.
pub const NROS_SLOT_CLASS_LARGE: nros_slot_class_t = 1;

/// `nros_slot_t`: an owned slot, by value. Both fields `u32::MAX` is the empty
/// handle (`NROS_SLOT_NONE`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct nros_slot_t {
    pub _class: u32,
    pub _index: u32,
}

/// The empty handle.
pub const NROS_SLOT_NONE: nros_slot_t = nros_slot_t {
    _class: u32::MAX,
    _index: u32::MAX,
};

const _: () =
    assert!(core::mem::size_of::<nros_slot_t>() == 8 && core::mem::align_of::<nros_slot_t>() == 4);

fn class_of(cls: nros_slot_class_t) -> Option<SlotClass> {
    match cls {
        NROS_SLOT_CLASS_SMALL => Some(SlotClass::Small),
        NROS_SLOT_CLASS_LARGE => Some(SlotClass::Large),
        _ => None,
    }
}

/// The slot a handle owns; `None` for the empty handle, or a handle whose
/// fields name no class (never one this API wrote).
fn held(slot: &nros_slot_t) -> Option<SlotId> {
    if *slot == NROS_SLOT_NONE {
        return None;
    }
    Some(SlotId {
        class: class_of(slot._class)?,
        index: slot._index as usize,
    })
}

/// A handle that must own a slot: the debug build's use-after-move check.
fn expect_held(slot: &nros_slot_t, what: &str) -> Option<SlotId> {
    let id = held(slot);
    debug_assert!(
        id.is_some(),
        "{what} of an empty slot handle (used after move or release)"
    );
    id
}

/// Claim a slot of `cls` into `*out`. From thread context only.
///
/// Returns `RCL_RET_OK`; `RCLC_RET_SLOT_EXHAUSTED` when the class has no free
/// slot, or `RCLC_RET_SLOT_CONTENDED` when one was free and every attempt lost
/// a race (each counted; it never blocks, waits or allocates);
/// `RCL_RET_INVALID_ARGUMENT` for a null `out` or an unknown class. On any
/// error `*out` is the empty handle.
///
/// # Safety
/// `out` must be null or point to writable `nros_slot_t` storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_slot_claim(
    cls: nros_slot_class_t,
    out: *mut nros_slot_t,
) -> rcl_ret_t {
    if out.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let (value, ret) = match class_of(cls).map(slot_pool::claim) {
        None => (NROS_SLOT_NONE, RCL_RET_INVALID_ARGUMENT),
        Some(Ok(id)) => (
            nros_slot_t {
                _class: cls,
                _index: id.index as u32,
            },
            RCL_RET_OK,
        ),
        Some(Err(ClaimRefused::Exhausted)) => (NROS_SLOT_NONE, RCLC_RET_SLOT_EXHAUSTED),
        Some(Err(ClaimRefused::Contended)) => (NROS_SLOT_NONE, RCLC_RET_SLOT_CONTENDED),
    };
    // SAFETY: `out` is non-null and the caller vouches it is writable.
    unsafe { out.write(value) };
    ret
}

/// Release the slot `*slot` owns and empty the handle. Safe from an
/// interrupt handler. A release through an empty handle changes nothing; it
/// asserts in a debug build and is counted in [`nros_slot_misuses`].
///
/// # Safety
/// `slot` must be null or point to a valid `nros_slot_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_slot_release(slot: *mut nros_slot_t) {
    // SAFETY: null-checked; the caller vouches for the pointee.
    let Some(slot) = (unsafe { slot.as_mut() }) else {
        return;
    };
    match held(slot) {
        // The pool counts a slot that is not claimed (a double release
        // through a copied handle) and asserts on it in a debug build.
        Some(id) => {
            let _ = slot_pool::release(id);
        }
        None => {
            slot_pool::released_empty();
            debug_assert!(
                false,
                "release of an empty slot handle (used after move or release)"
            );
        }
    }
    *slot = NROS_SLOT_NONE;
}

/// Hand on the slot `*from` owns: returns the handle and empties `*from`. A
/// debug build asserts when `*from` is already empty.
///
/// # Safety
/// `from` must point to a valid `nros_slot_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_slot_move(from: *mut nros_slot_t) -> nros_slot_t {
    // SAFETY: null-checked; the caller vouches for the pointee.
    let Some(from) = (unsafe { from.as_mut() }) else {
        return NROS_SLOT_NONE;
    };
    let _ = expect_held(from, "move");
    core::mem::replace(from, NROS_SLOT_NONE)
}

/// Whether `*slot` is empty (moved from, released, or never claimed). A null
/// pointer reads as empty.
///
/// # Safety
/// `slot` must be null or point to a valid `nros_slot_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_slot_is_none(slot: *const nros_slot_t) -> bool {
    // SAFETY: null-checked; the caller vouches for the pointee.
    unsafe { slot.as_ref() }.is_none_or(|s| held(s).is_none())
}

/// The slot's bytes; null for an empty handle (which asserts in a debug
/// build). Valid until the slot is released.
///
/// # Safety
/// `slot` must be null or point to a valid `nros_slot_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_slot_data(slot: *const nros_slot_t) -> *mut c_void {
    // SAFETY: null-checked; the caller vouches for the pointee.
    let Some(slot) = (unsafe { slot.as_ref() }) else {
        return core::ptr::null_mut();
    };
    match expect_held(slot, "data") {
        Some(id) => slot_pool::store(id.class).slot_ptr_at(id.index).cast(),
        None => core::ptr::null_mut(),
    }
}

/// The slot's size in bytes (its class's slot size); 0 for an empty handle.
///
/// # Safety
/// `slot` must be null or point to a valid `nros_slot_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_slot_size(slot: *const nros_slot_t) -> usize {
    // SAFETY: null-checked; the caller vouches for the pointee.
    unsafe { slot.as_ref() }
        .and_then(held)
        .map_or(0, |id| slot_pool::store(id.class).bytes_per_slot())
}

/// How many claims of `cls` were refused because it had no free slot: the
/// sizing signal. 0 for an unknown class.
#[unsafe(no_mangle)]
pub extern "C" fn nros_slot_refusals(cls: nros_slot_class_t) -> u32 {
    class_of(cls).map_or(0, nros::slot::refusals)
}

/// How many claims of `cls` were refused because every attempt lost a race.
/// 0 for an unknown class.
#[unsafe(no_mangle)]
pub extern "C" fn nros_slot_contended(cls: nros_slot_class_t) -> u32 {
    class_of(cls).map_or(0, nros::slot::contended)
}

/// How many releases named something not held, over both classes: a double
/// release, or a release through an empty handle. Each is a bug.
#[unsafe(no_mangle)]
pub extern "C" fn nros_slot_misuses() -> u32 {
    slot_pool::misuses()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The image's classes have no slots in a unit test (the counts default
    // to 0), so these exercise everything a handle does short of owning one.
    #[test]
    fn a_claim_from_an_empty_class_refuses_and_leaves_the_handle_empty() {
        let mut out = nros_slot_t {
            _class: 0,
            _index: 7,
        };
        let before = nros_slot_refusals(NROS_SLOT_CLASS_SMALL);
        // SAFETY: `out` is a valid local.
        let ret = unsafe { nros_slot_claim(NROS_SLOT_CLASS_SMALL, &mut out) };
        assert_eq!(ret, RCLC_RET_SLOT_EXHAUSTED);
        assert_eq!(out, NROS_SLOT_NONE);
        assert_eq!(nros_slot_refusals(NROS_SLOT_CLASS_SMALL), before + 1);
        // SAFETY: as above.
        assert!(unsafe { nros_slot_is_none(&out) });
        assert_eq!(unsafe { nros_slot_size(&out) }, 0);
    }

    #[test]
    fn an_unknown_class_or_a_null_out_is_an_invalid_argument() {
        let mut out = NROS_SLOT_NONE;
        // SAFETY: `out` is a valid local; null is allowed.
        unsafe {
            assert_eq!(nros_slot_claim(9, &mut out), RCL_RET_INVALID_ARGUMENT);
            assert_eq!(
                nros_slot_claim(NROS_SLOT_CLASS_SMALL, core::ptr::null_mut()),
                RCL_RET_INVALID_ARGUMENT
            );
        }
        assert_eq!(out, NROS_SLOT_NONE);
    }

    // #5980's acceptance: a slot used after `move` asserts in a debug build.
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "used after move"))]
    fn a_handle_used_after_move_asserts_in_a_debug_build() {
        let mut from = nros_slot_t {
            _class: NROS_SLOT_CLASS_SMALL,
            _index: 0,
        };
        let moved = core::mem::replace(&mut from, NROS_SLOT_NONE);
        assert_ne!(moved, NROS_SLOT_NONE);
        // `from` is empty now: using it is the bug.
        let _ = expect_held(&from, "data");
    }

    #[test]
    fn a_handle_names_no_slot_once_empty() {
        assert_eq!(held(&NROS_SLOT_NONE), None);
        let bad = nros_slot_t {
            _class: 5,
            _index: 0,
        };
        assert_eq!(held(&bad), None, "a class this API never wrote");
    }
}
