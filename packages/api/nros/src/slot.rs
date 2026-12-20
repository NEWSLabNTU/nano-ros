// GitHub #5980 -- the owned slot handle over the core slot pool.
//! Owned slots: a fixed-size buffer from the core slot pool, held by one owner
//! at a time and released when that owner drops it.
//!
//! A device job takes its input in a slot and gives it back when the job is
//! done, which may be on another thread than the one that claimed it. A
//! [`Slot`](crate::slot::Slot) is that ownership: it is not `Clone` or `Copy`, so handing it to a
//! job moves it, and the compiler refuses a use after the move. The slot goes
//! back to the pool when the last owner drops it, wherever that is.
//!
//! Size each class with the image's `[image.<id>.knobs.slot]` knobs
//! (`small_count` / `small_slot_bytes`, `large_count` / `large_slot_bytes`). A
//! class whose count is 0, the default, has no slot to claim.
//!
//! Claim from thread context. A drop (the release) is also safe in an
//! interrupt handler.

use core::{
    fmt,
    ops::{Deref, DerefMut},
};

use nros_node::slot_pool::{self, LARGE, SMALL, SlotStore};
pub use nros_node::slot_pool::{ClaimRefused, SlotClass, SlotId};

/// One claimed slot, owned. Released when dropped.
pub struct Slot {
    store: &'static dyn SlotStore,
    id: SlotId,
}

impl Slot {
    /// Claim a slot of `class`.
    ///
    /// Never blocks and never allocates. A refusal says why:
    /// [`ClaimRefused::Exhausted`] when the class has no free slot (the image
    /// is sized too small for this load), [`ClaimRefused::Contended`] when
    /// one was free but every attempt lost a race, which a caller may retry.
    ///
    /// # Errors
    ///
    /// The refusal, as above.
    pub fn claim(class: SlotClass) -> Result<Self, ClaimRefused> {
        slot_pool::claim(class).map(|id| Self {
            store: slot_pool::store(class),
            id,
        })
    }

    /// Claim from a pool of the test's own, labelled `Small`.
    #[cfg(test)]
    fn claim_in<const B: usize, const N: usize, const W: usize>(
        pool: &'static slot_pool::SlotPool<B, N, W>,
    ) -> Result<Self, ClaimRefused> {
        pool.claim().map(|index| Self {
            store: pool,
            id: SlotId {
                class: SlotClass::Small,
                index,
            },
        })
    }

    /// The class this slot was claimed from.
    #[must_use]
    pub fn class(&self) -> SlotClass {
        self.id.class
    }

    /// The slot's size in bytes: its class's slot size.
    #[must_use]
    pub fn len(&self) -> usize {
        self.store.bytes_per_slot()
    }

    /// Whether the slot holds no bytes (a class whose slot size is 0).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Give up ownership without releasing: the returned id names a claimed
    /// slot that no `Slot` owns. Hand it to C, or back to [`Self::from_raw`].
    #[must_use]
    pub fn into_raw(self) -> SlotId {
        let id = self.id;
        core::mem::forget(self);
        id
    }

    /// Take ownership of a claimed slot back: the inverse of
    /// [`Self::into_raw`]. The returned `Slot` releases it when dropped.
    ///
    /// # Safety
    ///
    /// `id` must name a slot that is claimed and that nothing else owns:
    /// one from [`Self::into_raw`] (or from C's `nros_slot_t`), taken back
    /// once. Taking it twice releases it twice.
    #[must_use]
    pub unsafe fn from_raw(id: SlotId) -> Self {
        Self {
            store: slot_pool::store(id.class),
            id,
        }
    }
}

impl Deref for Slot {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        let (ptr, len) = (self.store.slot_ptr_at(self.id.index), self.len());
        // SAFETY: this `Slot` owns the claimed slot, so its bytes are ours
        // alone from the claim to the release in `drop`; the pool keeps them
        // for the program's life. Bytes never written read as whatever the
        // last holder left (or zero, in `.bss`), never uninitialised memory
        // that was not reserved.
        unsafe { core::slice::from_raw_parts(ptr, len) }
    }
}

impl DerefMut for Slot {
    fn deref_mut(&mut self) -> &mut [u8] {
        let (ptr, len) = (self.store.slot_ptr_at(self.id.index), self.len());
        // SAFETY: as in `deref`, and `&mut self` makes this the only borrow.
        unsafe { core::slice::from_raw_parts_mut(ptr, len) }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self.store.release_slot(self.id.index);
    }
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot")
            .field("class", &self.id.class)
            .field("index", &self.id.index)
            .finish()
    }
}

/// How many claims of `class` were refused because it had no free slot: the
/// sizing signal.
#[must_use]
pub fn refusals(class: SlotClass) -> u32 {
    match class {
        SlotClass::Small => SMALL.refusals(),
        SlotClass::Large => LARGE.refusals(),
    }
}

/// How many claims of `class` were refused because every attempt lost a race.
#[must_use]
pub fn contended(class: SlotClass) -> u32 {
    match class {
        SlotClass::Small => SMALL.contended(),
        SlotClass::Large => LARGE.contended(),
    }
}

/// How many releases of `class` named something not held: a double release,
/// or a release through an empty handle. Each is a bug.
#[must_use]
pub fn misuses(class: SlotClass) -> u32 {
    match class {
        SlotClass::Small => SMALL.misuses(),
        SlotClass::Large => LARGE.misuses(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_node::slot_pool::SlotPool;
    use std::{sync::mpsc, thread};

    #[test]
    fn a_slot_is_released_when_its_owner_drops_it() {
        static POOL: SlotPool<16, 2, 1> = SlotPool::new();
        let a = Slot::claim_in(&POOL).unwrap();
        let b = Slot::claim_in(&POOL).unwrap();
        assert_eq!(Slot::claim_in(&POOL).unwrap_err(), ClaimRefused::Exhausted);
        drop(a);
        assert_eq!(POOL.in_use(), 1);
        let c = Slot::claim_in(&POOL).unwrap();
        drop((b, c));
        assert_eq!(POOL.in_use(), 0);
        assert_eq!(POOL.misuses(), 0);
    }

    // #5980's acceptance: a slot moved into a job and released by it
    // returns to the pool. The job is another thread; the claimer writes,
    // the job reads what was written and drops the slot.
    #[test]
    fn a_slot_moved_into_a_job_and_released_by_it_returns_to_the_pool() {
        static POOL: SlotPool<16, 1, 1> = SlotPool::new();
        let mut slot = Slot::claim_in(&POOL).unwrap();
        slot[..4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(slot.len(), 16);
        let (tx, rx) = mpsc::channel();
        let job = thread::spawn(move || {
            tx.send(slot[..4].to_vec()).unwrap();
            // `slot` is dropped here, on the job's thread.
        });
        assert_eq!(rx.recv().unwrap(), [1, 2, 3, 4]);
        job.join().unwrap();
        assert_eq!(POOL.in_use(), 0, "the job's drop released the slot");
        assert!(Slot::claim_in(&POOL).is_ok(), "and it can be claimed again");
    }

    #[test]
    fn into_raw_keeps_the_slot_claimed_until_from_raw_takes_it_back() {
        static POOL: SlotPool<8, 1, 1> = SlotPool::new();
        let slot = Slot::claim_in(&POOL).unwrap();
        let store = slot.store;
        let id = slot.into_raw();
        assert_eq!(POOL.in_use(), 1, "into_raw does not release");
        // `from_raw` maps a class to its static; this pool is the test's own,
        // so the handle is rebuilt with its store, as `from_raw` would.
        drop(Slot { store, id });
        assert_eq!(POOL.in_use(), 0);
    }
}
