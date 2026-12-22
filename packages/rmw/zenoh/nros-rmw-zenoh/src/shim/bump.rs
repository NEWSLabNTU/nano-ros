//! The shim's slot tables: ONE spelling of "take a free slot of a static
//! table" and "give it back".
//!
//! Every table here (subscriber metadata, the two payload classes, service
//! headers, the service inbox rings) is a fixed array whose slots an entity
//! holds for as long as it lives, and gives back when it is dropped.
//!
//! Each slot carries its own in-use flag:
//! - [`ShimSlots::claim`] takes the lowest free slot, or `None` when every
//!   slot is in use. Two claims can never get the same slot: the flag is
//!   taken by compare-and-swap.
//! - [`ShimSlots::release`] gives a slot back, from a failed creation or from
//!   the owner's `Drop`. The owner must first make sure nothing still writes
//!   the slot: for a subscriber or a server that is the zenoh undeclare, which
//!   waits for any callback already running for it.

// History: these were bump cursors that never freed a slot (issue 1956 made
// the undo safe, at the cost of capacity), so a process could create only as
// many subscribers or servers as the table held in its whole life (GitHub
// #7500). The compare-and-swap claim keeps issue 1956's "never handed out
// twice". zenoh-pico's undeclare waits through `_callback_drop_sync_group`.

use portable_atomic::{AtomicBool, AtomicUsize, Ordering};

/// The in-use flags of one `N`-slot table, plus how many are in use.
pub(super) struct ShimSlots<const N: usize> {
    used: [AtomicBool; N],
    live: AtomicUsize,
}

impl<const N: usize> ShimSlots<N> {
    pub(super) const fn new() -> Self {
        Self {
            used: [const { AtomicBool::new(false) }; N],
            live: AtomicUsize::new(0),
        }
    }

    /// Take the lowest free slot, or `None` when the table is full.
    pub(super) fn claim(&self) -> Option<usize> {
        for (index, used) in self.used.iter().enumerate() {
            if used
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.live.fetch_add(1, Ordering::SeqCst);
                return Some(index);
            }
        }
        None
    }

    /// Give `index` back. Releasing a slot that is not in use does nothing, so
    /// a second release cannot free a slot somebody else has since claimed
    /// twice over the count.
    pub(super) fn release(&self, index: usize) {
        if let Some(used) = self.used.get(index)
            && used.swap(false, Ordering::AcqRel)
        {
            self.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// How many slots are in use now.
    pub(super) fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }

    /// Free every slot (tests that reuse the process-wide tables).
    #[cfg(test)]
    pub(super) fn reset_all(&self) {
        for used in &self.used {
            used.store(false, Ordering::SeqCst);
        }
        self.live.store(0, Ordering::SeqCst);
    }

    /// Whether `index` is in use.
    #[cfg(test)]
    pub(super) fn is_used(&self, index: usize) -> bool {
        self.used
            .get(index)
            .is_some_and(|used| used.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_stops_at_the_table() {
        let pool = ShimSlots::<2>::new();
        assert_eq!(pool.claim(), Some(0));
        assert_eq!(pool.claim(), Some(1));
        assert_eq!(pool.claim(), None);
        assert_eq!(pool.claim(), None);
        assert_eq!(pool.live(), 2);
    }

    /// GitHub #7500 -- a released slot is claimable again, any number of
    /// times: a table of 2 serves far more than 2 creations over a lifetime.
    #[test]
    fn a_released_slot_is_reused_past_the_table_size() {
        let pool = ShimSlots::<2>::new();
        for _ in 0..100 {
            let a = pool.claim().expect("a free slot");
            let b = pool.claim().expect("a second free slot");
            assert_ne!(a, b);
            assert_eq!(pool.claim(), None);
            pool.release(a);
            pool.release(b);
            assert_eq!(pool.live(), 0);
        }
    }

    /// Issue 1956's interleaving: A claims, B claims, A releases. The next
    /// claim may take A's slot back, and never B's.
    #[test]
    fn releasing_an_earlier_slot_never_hands_a_live_one_out_twice() {
        let pool = ShimSlots::<4>::new();
        let a = pool.claim().unwrap();
        let b = pool.claim().unwrap();
        pool.release(a);
        let c = pool.claim().unwrap();
        assert_ne!(c, b, "slot {b} is live and was handed out again");
        assert!(pool.is_used(b));
    }

    #[test]
    fn a_double_release_does_not_free_a_reclaimed_slot() {
        let pool = ShimSlots::<2>::new();
        let a = pool.claim().unwrap();
        pool.release(a);
        let again = pool.claim().unwrap();
        assert_eq!(again, a);
        pool.release(a);
        pool.release(a);
        assert_eq!(pool.live(), 0);
        assert!(!pool.is_used(a));
    }

    #[test]
    fn concurrent_claims_and_releases_never_duplicate_a_live_slot() {
        extern crate std;
        use std::{
            sync::{Arc, Mutex},
            vec::Vec,
        };

        const CAP: usize = 16;
        static POOL: ShimSlots<CAP> = ShimSlots::new();
        let held: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let held = held.clone();
                std::thread::spawn(move || {
                    for i in 0..2000 {
                        let Some(idx) = POOL.claim() else {
                            continue;
                        };
                        {
                            let mut h = held.lock().unwrap();
                            assert!(!h.contains(&idx), "slot {idx} handed out twice");
                            h.push(idx);
                        }
                        if (t + i) % 2 == 0 {
                            std::thread::yield_now();
                        }
                        held.lock().unwrap().retain(|&x| x != idx);
                        POOL.release(idx);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(POOL.live(), 0);
    }
}
