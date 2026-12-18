// GitHub #7073, RFC-0142 D7.
//! The portable trace recorder: an overwrite-oldest RAM ring of timestamped
//! callback-trace events.
//!
//! [`callback_trace`](super::callback_trace) emits `(marker_id, arg)` pairs
//! through one installed sink and leaves where they go to the platform. Zephyr
//! has a recorder (its CTF stream, and the `nros_trace_ring` CTF backend), and
//! the MPS2-AN385 FreeRTOS board has Tonbandgeraet for kernel events. Every
//! other board had none: an image built with `trace-callbacks` paid for the
//! events and recorded nothing. This is the recorder for those boards, written
//! once, in core, so it is the same on each of them.
//!
//! ## The timestamp: the recorder stamps, on entry
//!
//! The sink ABI stays `unsafe extern "C" fn(u32, u32)`. A timestamp is added
//! by the RECORDER, at the moment the sink is entered, from the platform's
//! monotonic clock (`nros_platform_clock_ns`, through
//! `nros_core::clock::Clock::steady`), in nanoseconds since boot. That is the
//! rule the other recorders already follow (Zephyr's CTF
//! stamps an `app_marker` when it is written; Tonbandgeraet stamps a value
//! marker with its cycle counter), so it is one rule on every board and no
//! sink an application or a C shim already installed changes signature.
//!
//! The alternative, a third `u64` argument carrying a timestamp the executor
//! read, was rejected: it would break every installed sink, and Zephyr's CTF
//! event stamps on its own clock anyway, so the field would be a second,
//! disagreeing clock in that stream.
//!
//! The clock is the one the executor judges deadlines and timer periods on,
//! so release, completion and a marker the application places at egress are
//! directly comparable. It is boot-relative and meaningless to a peer.
//!
//! ## The record
//!
//! 16 bytes, four `u32` words:
//!
//! | word | content                                            |
//! |------|----------------------------------------------------|
//! | 0    | `marker_id << 24 \| sequence (low 24 bits)`         |
//! | 1    | `arg`                                              |
//! | 2    | timestamp, low 32 bits (ns, platform monotonic)    |
//! | 3    | timestamp, high 32 bits                            |
//!
//! Every marker id is below 255 (the frozen table in
//! `data/trace-markers.json`), so word 0 can carry it beside the sequence, and
//! `0xff` in the id byte is reserved to mean "being written".
//!
//! ## Concurrency
//!
//! Any thread that dispatches a callback calls the sink, including a sched
//! task's worker and, for a violation detected in a timer context, an
//! interrupt. So the writer takes no lock: it reserves a slot with one
//! `fetch_add` on the write counter, marks the slot busy, writes the payload
//! and publishes word 0 last. A reader checks word 0 before and after reading
//! the payload and skips a slot whose word 0 changed, is busy, or carries a
//! sequence other than the one it expected (a writer lapped it). A skipped
//! slot is counted, never guessed at.
//!
//! The capacity is a power of two so the slot index stays continuous when the
//! 32-bit write counter wraps.
//!
//! ## Size and default install
//!
//! The ring is `trace.ring_bytes` (`NROS_TRACE_RING_BYTES`) rounded down to a
//! power of two records of 16 bytes. The executor installs it as the DEFAULT
//! sink when it is assembled, with `set_trace_sink_if_unset`, so a sink the
//! application installed before opening its executor is kept.

#![cfg(feature = "trace-ring")]

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};

/// Bytes one record takes.
pub const RECORD_BYTES: usize = 16;

/// Word 0's id byte while a slot is being written.
const BUSY_ID: u32 = 0xff;

/// The largest power of two that is at most `n` (`0` for `0`).
const fn floor_pow2(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        1 << (usize::BITS - 1 - n.leading_zeros())
    }
}

/// Records the image's ring holds.
pub const CAPACITY: usize = floor_pow2(crate::config::TRACE_RING_BYTES / RECORD_BYTES);

const _: () = assert!(
    CAPACITY >= 2,
    "trace.ring_bytes (NROS_TRACE_RING_BYTES) is below two 16-byte records; \
     the trace ring needs at least 32 bytes"
);

/// One recorded event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceRecord {
    /// The marker id, as `callback_trace` and `data/trace-markers.json` name it.
    pub marker_id: u32,
    /// The event's argument.
    pub arg: u32,
    /// When the sink was entered: nanoseconds on the platform monotonic clock.
    pub t_ns: u64,
}

/// What a [`Ring::snapshot`] saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingStats {
    /// Records the ring holds.
    pub capacity: u32,
    /// Events written since the ring was last cleared (modulo 2^32).
    pub written: u32,
    /// Events no longer in the ring because newer ones replaced them (modulo
    /// 2^32).
    pub overwritten: u32,
    /// Slots skipped during this snapshot because a writer was in them.
    pub skipped: u32,
}

#[repr(C)]
struct Slot {
    head: AtomicU32,
    arg: AtomicU32,
    t_lo: AtomicU32,
    t_hi: AtomicU32,
}

impl Slot {
    // Only an array initializer (`[Slot::EMPTY; N]`): each element is a fresh
    // copy, which is what is wanted.
    #[allow(clippy::declare_interior_mutable_const)]
    const EMPTY: Slot = Slot {
        head: AtomicU32::new(0),
        arg: AtomicU32::new(0),
        t_lo: AtomicU32::new(0),
        t_hi: AtomicU32::new(0),
    };
}

/// An overwrite-oldest ring of `N` records; `N` is a power of two.
pub struct Ring<const N: usize> {
    next: AtomicU32,
    /// Set once every slot has been written: after the 32-bit counter wraps,
    /// it alone cannot say the ring is full.
    full: AtomicBool,
    slots: [Slot; N],
}

impl<const N: usize> Default for Ring<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Ring<N> {
    const POW2: () = assert!(
        N.is_power_of_two(),
        "a trace ring holds a power of two records"
    );

    /// An empty ring.
    pub const fn new() -> Self {
        #[allow(clippy::let_unit_value)]
        let () = Self::POW2;
        Self {
            next: AtomicU32::new(0),
            full: AtomicBool::new(false),
            slots: [Slot::EMPTY; N],
        }
    }

    /// Record one event. Lock-free; safe from any thread and from an interrupt.
    pub fn push(&self, marker_id: u32, arg: u32, t_ns: u64) {
        let seq = self.next.fetch_add(1, Ordering::Relaxed);
        if seq as usize == N - 1 {
            self.full.store(true, Ordering::Relaxed);
        }
        let slot = &self.slots[(seq as usize) & (N - 1)];
        slot.head
            .store((BUSY_ID << 24) | (seq & 0x00ff_ffff), Ordering::Relaxed);
        fence(Ordering::Release);
        slot.arg.store(arg, Ordering::Relaxed);
        slot.t_lo.store(t_ns as u32, Ordering::Relaxed);
        slot.t_hi.store((t_ns >> 32) as u32, Ordering::Relaxed);
        slot.head.store(
            ((marker_id & 0xff) << 24) | (seq & 0x00ff_ffff),
            Ordering::Release,
        );
    }

    /// Visit the records the ring holds, oldest first, and say what was lost.
    pub fn snapshot(&self, mut f: impl FnMut(TraceRecord)) -> RingStats {
        let end = self.next.load(Ordering::Acquire);
        let held = if self.full.load(Ordering::Relaxed) {
            N as u32
        } else {
            (end as usize).min(N) as u32
        };
        let start = end.wrapping_sub(held);
        let mut skipped = 0u32;
        let mut seq = start;
        while seq != end {
            match self.read(seq) {
                Some(r) => f(r),
                None => skipped += 1,
            }
            seq = seq.wrapping_add(1);
        }
        RingStats {
            capacity: N as u32,
            written: end,
            overwritten: end.wrapping_sub(held),
            skipped,
        }
    }

    fn read(&self, seq: u32) -> Option<TraceRecord> {
        let slot = &self.slots[(seq as usize) & (N - 1)];
        let before = slot.head.load(Ordering::Acquire);
        let id = before >> 24;
        if id == BUSY_ID || (before & 0x00ff_ffff) != (seq & 0x00ff_ffff) {
            return None;
        }
        let arg = slot.arg.load(Ordering::Relaxed);
        let lo = slot.t_lo.load(Ordering::Relaxed);
        let hi = slot.t_hi.load(Ordering::Relaxed);
        fence(Ordering::Acquire);
        if slot.head.load(Ordering::Relaxed) != before {
            return None;
        }
        Some(TraceRecord {
            marker_id: id,
            arg,
            t_ns: (u64::from(hi) << 32) | u64::from(lo),
        })
    }

    /// Forget every record (a capture that starts now).
    pub fn clear(&self) {
        for slot in &self.slots {
            slot.head.store(BUSY_ID << 24, Ordering::Relaxed);
        }
        self.full.store(false, Ordering::Relaxed);
        self.next.store(0, Ordering::Release);
    }
}

/// The image's ring.
pub static RING: Ring<CAPACITY> = Ring::new();

/// The recorder's sink: stamps the event with the platform monotonic clock and
/// records it in [`RING`]. Installed by default (see the module docs); an
/// application may also install it itself (`set_trace_sink`, C
/// `rclc_set_trace_sink(nros_trace_ring_sink)`).
///
/// # Safety
/// None beyond [`TraceSink`](super::callback_trace::TraceSink)'s: re-entrant,
/// never unwinds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_trace_ring_sink(marker_id: u32, arg: u32) {
    let now = nros_core::clock::Clock::steady().now().to_nanos();
    RING.push(marker_id, arg, now.max(0) as u64);
}

/// Install the ring as the trace sink unless a sink is already installed.
/// The executor calls this once per assembly.
pub fn install_default() -> bool {
    super::callback_trace::set_trace_sink_if_unset(nros_trace_ring_sink)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn records<const N: usize>(ring: &Ring<N>) -> (Vec<TraceRecord>, RingStats) {
        let mut out = Vec::new();
        let stats = ring.snapshot(|r| out.push(r));
        (out, stats)
    }

    #[test]
    fn an_empty_ring_holds_nothing() {
        let ring: Ring<8> = Ring::new();
        let (recs, stats) = records(&ring);
        assert!(recs.is_empty());
        assert_eq!(
            stats,
            RingStats {
                capacity: 8,
                written: 0,
                overwritten: 0,
                skipped: 0
            }
        );
    }

    #[test]
    fn records_come_back_in_order_with_their_timestamps() {
        let ring: Ring<8> = Ring::new();
        ring.push(18, 3, 1_000);
        ring.push(19, 3, 1_500);
        ring.push(1, 0xdead_beef, 0x1_0000_0002);
        let (recs, stats) = records(&ring);
        assert_eq!(
            recs,
            [
                TraceRecord {
                    marker_id: 18,
                    arg: 3,
                    t_ns: 1_000
                },
                TraceRecord {
                    marker_id: 19,
                    arg: 3,
                    t_ns: 1_500
                },
                TraceRecord {
                    marker_id: 1,
                    arg: 0xdead_beef,
                    t_ns: 0x1_0000_0002
                },
            ]
        );
        assert_eq!(stats.written, 3);
        assert_eq!(stats.overwritten, 0);
    }

    #[test]
    fn a_full_ring_keeps_the_newest_records() {
        let ring: Ring<4> = Ring::new();
        for i in 0..10u32 {
            ring.push(18, i, u64::from(i) * 10);
        }
        let (recs, stats) = records(&ring);
        let args: Vec<u32> = recs.iter().map(|r| r.arg).collect();
        assert_eq!(args, [6, 7, 8, 9]);
        assert_eq!(
            stats,
            RingStats {
                capacity: 4,
                written: 10,
                overwritten: 6,
                skipped: 0
            }
        );
    }

    #[test]
    fn the_slot_index_stays_continuous_across_counter_wrap() {
        let ring: Ring<4> = Ring::new();
        // 2^32 - 2 events in: long past the first lap.
        ring.next.store(u32::MAX - 1, Ordering::Relaxed);
        ring.full.store(true, Ordering::Relaxed);
        for i in 0..4u32 {
            ring.push(19, i, u64::from(i));
        }
        let (recs, stats) = records(&ring);
        let args: Vec<u32> = recs.iter().map(|r| r.arg).collect();
        assert_eq!(args, [0, 1, 2, 3]);
        assert_eq!(stats.skipped, 0);
    }

    #[test]
    fn a_slot_being_written_is_skipped_not_guessed() {
        let ring: Ring<4> = Ring::new();
        ring.push(18, 1, 10);
        ring.push(19, 1, 20);
        // A writer that reserved slot 1 again and has not published yet.
        ring.slots[1]
            .head
            .store((BUSY_ID << 24) | 5, Ordering::Relaxed);
        let (recs, stats) = records(&ring);
        assert_eq!(
            recs,
            [TraceRecord {
                marker_id: 18,
                arg: 1,
                t_ns: 10
            }]
        );
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn clear_starts_a_new_capture() {
        let ring: Ring<4> = Ring::new();
        ring.push(18, 1, 10);
        ring.clear();
        ring.push(19, 2, 20);
        let (recs, _) = records(&ring);
        assert_eq!(
            recs,
            [TraceRecord {
                marker_id: 19,
                arg: 2,
                t_ns: 20
            }]
        );
    }

    #[test]
    fn concurrent_writers_lose_nothing_the_ring_can_hold() {
        static R: Ring<1024> = Ring::new();
        let threads: Vec<_> = (0..4u32)
            .map(|t| {
                std::thread::spawn(move || {
                    for i in 0..200u32 {
                        R.push(1 + t, i, u64::from(t * 1000 + i));
                    }
                })
            })
            .collect();
        for h in threads {
            h.join().unwrap();
        }
        let (recs, stats) = records(&R);
        assert_eq!(recs.len(), 800);
        assert_eq!(stats.skipped, 0);
        for t in 0..4u32 {
            let args: Vec<u32> = recs
                .iter()
                .filter(|r| r.marker_id == 1 + t)
                .map(|r| r.arg)
                .collect();
            assert_eq!(
                args,
                (0..200).collect::<Vec<_>>(),
                "writer {t} lost or reordered events"
            );
        }
    }

    #[test]
    fn the_default_install_records_the_trace_and_keeps_a_sink_already_set() {
        // This test's thread installs the ring (a test's sink is its own
        // thread's); no other test writes `RING`.
        crate::executor::callback_trace::set_trace_sink(None);
        assert!(
            install_default(),
            "no sink was set, so the ring is installed"
        );
        assert!(
            !install_default(),
            "a second install keeps the sink that is set"
        );
        RING.clear();
        crate::executor::callback_trace::app_marker(3, 42);
        crate::executor::callback_trace::app_marker(4, 43);
        let mut got = Vec::new();
        RING.snapshot(|r| got.push(r));
        crate::executor::callback_trace::set_trace_sink(None);
        let ids: Vec<(u32, u32)> = got.iter().map(|r| (r.marker_id, r.arg)).collect();
        assert_eq!(ids, [(3, 42), (4, 43)]);
        assert!(
            got[0].t_ns <= got[1].t_ns,
            "timestamps follow the order of recording"
        );
    }

    #[test]
    fn capacity_rounds_down_to_a_power_of_two() {
        assert_eq!(floor_pow2(0), 0);
        assert_eq!(floor_pow2(1), 1);
        assert_eq!(floor_pow2(511), 256);
        assert_eq!(floor_pow2(512), 512);
        assert!(CAPACITY.is_power_of_two());
    }
}
