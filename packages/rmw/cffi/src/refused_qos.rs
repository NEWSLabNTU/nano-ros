//! The QoS policies a Rust backend refused an entity for, carried across the C
//! ABI.
//!
//! A refusal crosses the vtable as one code, `NROS_RMW_RET_INCOMPATIBLE_QOS`,
//! which has no room for the policy mask. Without this the caller read back
//! `IncompatibleQos(QoSPolicyMask(0))`, which names no policy.
//!
//! The adapter's create trampoline knows the mask, and so does the cffi
//! create call on the other side of the same synchronous call, so the two
//! meet on the `out` struct's address: the trampoline [`store`]s the mask
//! keyed by it before returning the code, and the caller [`take`]s it with
//! the address it passed. Two creates in flight on different threads pass
//! different `out` structs, so neither can read the other's mask.
//!
//! A C backend never stores one: its refusal still reads as an empty mask,
//! which says "the backend did not say", not "no policy".

// GitHub #7833.

use portable_atomic::{AtomicU32, AtomicUsize, Ordering};

/// Refusals in flight at once: one per thread creating an entity. A refusal
/// that finds every slot taken is not recorded, and reads as an empty mask.
const SLOTS: usize = 4;

static KEYS: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
static MASKS: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];

/// Record that the create writing to the `out` struct at `key` was refused
/// for `mask`. A zero key or an empty mask records nothing. Only the Rust
/// backend adapter (an `alloc` build) records.
#[cfg(feature = "alloc")]
pub(crate) fn store(key: usize, mask: u32) {
    if key == 0 || mask == 0 {
        return;
    }
    for (k, m) in KEYS.iter().zip(MASKS.iter()) {
        if k.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            m.store(mask, Ordering::Release);
            return;
        }
    }
}

/// The mask recorded for `key`, cleared; `0` when none was.
pub(crate) fn take(key: usize) -> u32 {
    if key == 0 {
        return 0;
    }
    for (k, m) in KEYS.iter().zip(MASKS.iter()) {
        if k.load(Ordering::Acquire) == key {
            let mask = m.swap(0, Ordering::AcqRel);
            k.store(0, Ordering::Release);
            return mask;
        }
    }
    0
}

/// The error a create call returns for `ret`: [`crate::error_from_ret`],
/// with the refused policies restored when a Rust backend recorded them for
/// the `out` struct at `key`.
pub(crate) fn create_error(ret: crate::NrosRmwRet, key: usize) -> nros_rmw::TransportError {
    // Taken whatever the code, so a slot never outlives its call.
    let mask = take(key);
    match crate::error_from_ret(ret) {
        nros_rmw::TransportError::IncompatibleQos(_) if mask != 0 => {
            nros_rmw::TransportError::IncompatibleQos(nros_rmw::QoSPolicyMask(mask))
        }
        e => e,
    }
}

#[cfg(all(test, feature = "alloc"))]
mod tests {
    use super::*;

    #[test]
    fn a_stored_mask_is_taken_once_by_its_own_key() {
        store(0x1000, 0b100);
        assert_eq!(take(0x2000), 0, "another create's key reads nothing");
        assert_eq!(take(0x1000), 0b100);
        assert_eq!(take(0x1000), 0, "a mask is taken once");
    }

    #[test]
    fn an_empty_mask_or_key_records_nothing() {
        store(0x3000, 0);
        store(0, 0b1);
        assert_eq!(take(0x3000), 0);
        assert_eq!(take(0), 0);
    }
}
