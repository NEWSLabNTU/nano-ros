// RFC-0125 D2 (phase-563 W2).
//! The gids of this image's own publishers, so a received sample can say
//! whether it came from one (`rmw_message_info_t::from_intra_process`).
//!
//! zenoh-pico knows whether it pushed a sample locally (its subscription
//! trigger sees a NULL peer) and drops that before the sample callback, and a
//! gid is a hash of the sender's liveliness keyexpr, so the session's zid
//! cannot be read back out of it. What a receiver CAN do is compare the
//! attachment's gid against the gids this image handed out. A gid names one
//! entity of one session (the keyexpr carries the zid and a fresh entity id),
//! so a match is exact: a remote publisher never collides with a local one.
//!
//! The table is process-wide, because "intra-process" is about the image and
//! not about one session: a multi-session image publishing on one session and
//! subscribing on another is still intra-process, as it is for `rclcpp`.
//!
//! Lock-free and fixed-size: each slot is a state word plus the gid as four
//! `u32` words (no 64-bit atomics, which thumbv6m/v7m lack). A full table is
//! not an error: the publisher is simply not registered, and its samples read
//! as `from_intra_process = false`, the answer every backend gave before.

use portable_atomic::{AtomicU8, AtomicU32, Ordering};

use super::RMW_GID_SIZE;

/// One slot per publisher the shim can hold, in every session.
const SLOTS: usize = crate::zpico::ZPICO_MAX_PUBLISHERS * crate::zpico::ZPICO_MAX_SESSIONS;

const FREE: u8 = 0;
const WRITING: u8 = 1;
const LIVE: u8 = 2;

const WORDS: usize = RMW_GID_SIZE / 4;
const _: () = assert!(
    RMW_GID_SIZE.is_multiple_of(4),
    "a gid is stored as whole u32 words"
);

struct Slot {
    state: AtomicU8,
    words: [AtomicU32; WORDS],
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: Slot = Slot {
    state: AtomicU8::new(FREE),
    words: [const { AtomicU32::new(0) }; WORDS],
};

static TABLE: [Slot; SLOTS] = [EMPTY; SLOTS];

fn words_of(gid: &[u8; RMW_GID_SIZE]) -> [u32; WORDS] {
    core::array::from_fn(|i| {
        u32::from_le_bytes([gid[4 * i], gid[4 * i + 1], gid[4 * i + 2], gid[4 * i + 3]])
    })
}

/// A registered gid; dropping it frees the slot.
#[derive(Debug)]
pub(crate) struct LocalGid {
    slot: usize,
}

impl Drop for LocalGid {
    fn drop(&mut self) {
        TABLE[self.slot].state.store(FREE, Ordering::Release);
    }
}

/// Register one of this image's publisher gids. `None` when the table is
/// full (see the module doc) or the gid is all zero (no identity to match).
pub(crate) fn register(gid: &[u8; RMW_GID_SIZE]) -> Option<LocalGid> {
    if gid.iter().all(|b| *b == 0) {
        return None;
    }
    let words = words_of(gid);
    for (i, slot) in TABLE.iter().enumerate() {
        if slot
            .state
            .compare_exchange(FREE, WRITING, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            for (w, v) in slot.words.iter().zip(words) {
                w.store(v, Ordering::Relaxed);
            }
            slot.state.store(LIVE, Ordering::Release);
            return Some(LocalGid { slot: i });
        }
    }
    None
}

/// Whether `gid` is one of this image's registered publishers.
pub(crate) fn is_local(gid: &[u8; RMW_GID_SIZE]) -> bool {
    if gid.iter().all(|b| *b == 0) {
        return false;
    }
    let words = words_of(gid);
    TABLE.iter().any(|slot| {
        slot.state.load(Ordering::Acquire) == LIVE
            && slot
                .words
                .iter()
                .zip(words)
                .all(|(w, v)| w.load(Ordering::Relaxed) == v)
            // A slot freed and re-claimed while we compared is not a match.
            && slot.state.load(Ordering::Acquire) == LIVE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gid(seed: u8) -> [u8; RMW_GID_SIZE] {
        core::array::from_fn(|i| seed.wrapping_add(i as u8) | 1)
    }

    #[test]
    fn a_registered_gid_is_local_until_dropped() {
        let g = gid(0x40);
        assert!(!is_local(&g));
        let reg = register(&g).expect("a free slot");
        assert!(is_local(&g));
        assert!(!is_local(&gid(0x41)), "a different gid is not local");
        drop(reg);
        assert!(!is_local(&g), "dropping the registration frees it");
    }

    #[test]
    fn the_zero_gid_is_never_local() {
        let zero = [0u8; RMW_GID_SIZE];
        assert!(register(&zero).is_none());
        assert!(!is_local(&zero));
    }
}
