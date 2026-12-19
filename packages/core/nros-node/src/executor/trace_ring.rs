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
//! ## The write count, 64 bits wide on a 32-bit target
//!
//! A reader outside the image (the host reading guest memory) must say how many events were lost, and that is the write
//! count less what it recovered: a number that outgrows 32 bits on a long run.
//! `thumbv7m` has no 64-bit atomic, so the count is two words, never one
//! `u64`. `next` is the 32-bit counter every writer reserves its slot with;
//! `epoch` counts the HALF-LAPS of `next` that writers have acknowledged: the
//! writer that reserves sequence `2^31`, and the one that reserves `0` once the
//! ring has been full, each add one. Half-laps rather than laps make the pair
//! unambiguous to a reader that catches the acknowledging writer late: `next`'s
//! top bit says which half the counter is in, so an `epoch` whose parity
//! disagrees is one behind, and [`written_total`] adds it. This holds while
//! that writer is less than 2^31 events late, which no preempted writer is.
//!
//! ## Read from outside the image
//!
//! [`RING`] is exported as `nros_trace_ring`, `#[repr(C)]`, and
//! [`LAYOUT`] as `nros_trace_ring_layout`: the offsets and sizes a reader
//! needs, so the host reads the ring from a memory image without compiling
//! this file's layout into itself.
//!
//! ## Size and default install
//!
//! The ring is `trace.ring_bytes` (`NROS_TRACE_RING_BYTES`) rounded down to a
//! power of two records of 16 bytes. The executor installs it as the DEFAULT
//! sink when it is assembled, with `set_trace_sink_if_unset`, so a sink the
//! application installed before opening its executor is kept.

#![cfg(feature = "trace-ring")]

use core::sync::atomic::{AtomicU32, Ordering, fence};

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
///
/// `#[repr(C)]`: a reader outside the image reads it from memory, at the
/// offsets [`LAYOUT`] states.
// GitHub #7073.
#[repr(C)]
pub struct Ring<const N: usize> {
    next: AtomicU32,
    /// Half-laps of `next` acknowledged by writers; see the module docs.
    epoch: AtomicU32,
    /// 1 once every slot has been written: after the 32-bit counter wraps,
    /// it alone cannot say the ring is full. A word, not a bool, so the layout
    /// a reader outside the image sees has no padding to guess.
    full: AtomicU32,
    slots: [Slot; N],
}

/// The 64-bit write count from the ring's two words: `next` (the 32-bit
/// counter) and `epoch` (its half-laps, as writers acknowledged them; see the
/// module docs). An `epoch` whose parity disagrees with `next`'s top bit is
/// one half-lap behind and is corrected. The one spelling of this rule in the
/// image; the host's reader mirrors it.
// RFC-0142 D7.
#[must_use]
pub const fn written_total(next: u32, epoch: u32) -> u64 {
    let half = next >> 31;
    let acknowledged = if (epoch & 1) == half {
        epoch as u64
    } else {
        epoch as u64 + 1
    };
    ((acknowledged >> 1) << 32) | next as u64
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
            epoch: AtomicU32::new(0),
            full: AtomicU32::new(0),
            slots: [Slot::EMPTY; N],
        }
    }

    /// Record one event. Lock-free; safe from any thread and from an interrupt.
    pub fn push(&self, marker_id: u32, arg: u32, t_ns: u64) {
        let seq = self.next.fetch_add(1, Ordering::Relaxed);
        if seq as usize == N - 1 {
            self.full.store(1, Ordering::Relaxed);
        }
        // A half-lap boundary: `2^31`, or `0` once the counter has wrapped
        // (the ring is full long before either, since N <= 2^31).
        if seq & 0x7fff_ffff == 0 && self.full.load(Ordering::Relaxed) != 0 {
            self.epoch.fetch_add(1, Ordering::Relaxed);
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
        let held = if self.full.load(Ordering::Relaxed) != 0 {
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

    /// Events written since the ring was last cleared, all 64 bits of it.
    pub fn written_total(&self) -> u64 {
        // `epoch` before `next`: a half-lap acknowledged in between makes
        // the parity agree early, never late, and the correction covers late.
        let epoch = self.epoch.load(Ordering::Acquire);
        written_total(self.next.load(Ordering::Acquire), epoch)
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

    /// Hand `f` the records from sequence `*next` up to the newest, oldest
    /// first, and advance `*next` past them. Records a writer has already
    /// replaced (the reader fell more than a ring behind, or a slot was
    /// overwritten while it was being read) are not guessed at: `lost(n)` is
    /// called with how many, in their place. Returns the records handed over.
    pub fn drain_from(
        &self,
        next: &mut u32,
        mut f: impl FnMut(TraceRecord),
        mut lost: impl FnMut(u32),
    ) -> u32 {
        let end = self.next.load(Ordering::Acquire);
        let behind = end.wrapping_sub(*next);
        if behind > N as u32 {
            lost(behind - N as u32);
            *next = end.wrapping_sub(N as u32);
        }
        let mut handed = 0u32;
        let mut gap = 0u32;
        while *next != end {
            match self.read(*next) {
                Some(r) => {
                    if gap > 0 {
                        lost(gap);
                        gap = 0;
                    }
                    f(r);
                    handed += 1;
                }
                None => gap += 1,
            }
            *next = next.wrapping_add(1);
        }
        if gap > 0 {
            lost(gap);
        }
        handed
    }

    /// Forget every record (a capture that starts now).
    pub fn clear(&self) {
        for slot in &self.slots {
            slot.head.store(BUSY_ID << 24, Ordering::Relaxed);
        }
        self.full.store(0, Ordering::Relaxed);
        self.epoch.store(0, Ordering::Relaxed);
        self.next.store(0, Ordering::Release);
    }
}

/// The image's ring, exported as `nros_trace_ring` for a reader outside the
/// image.
// GitHub #7073.
#[unsafe(export_name = "nros_trace_ring")]
pub static RING: Ring<CAPACITY> = Ring::new();

/// What a reader outside the image needs to read [`RING`] from memory: its
/// shape, the field offsets, and the clock. Exported as
/// `nros_trace_ring_layout`; every field is a little-endian `u32`. The
/// resolution is written once, at install, because the platform answers it
/// at run time; `0` there means not stated.
// GitHub #7073; the table is in RFC-0142 D7.
#[repr(C)]
pub struct Layout {
    magic: [u8; 4],
    version: u32,
    capacity: u32,
    record_bytes: u32,
    next_offset: u32,
    epoch_offset: u32,
    full_offset: u32,
    slots_offset: u32,
    clock_id: u32,
    resolution_ns_lo: AtomicU32,
    resolution_ns_hi: AtomicU32,
}

/// The layout descriptor's magic, `NRTL`.
pub const LAYOUT_MAGIC: [u8; 4] = *b"NRTL";
/// The layout descriptor's version.
pub const LAYOUT_VERSION: u32 = 1;

/// The image's layout descriptor (see [`Layout`]).
#[unsafe(export_name = "nros_trace_ring_layout")]
pub static LAYOUT: Layout = Layout {
    magic: LAYOUT_MAGIC,
    version: LAYOUT_VERSION,
    capacity: CAPACITY as u32,
    record_bytes: RECORD_BYTES as u32,
    next_offset: core::mem::offset_of!(Ring<CAPACITY>, next) as u32,
    epoch_offset: core::mem::offset_of!(Ring<CAPACITY>, epoch) as u32,
    full_offset: core::mem::offset_of!(Ring<CAPACITY>, full) as u32,
    slots_offset: core::mem::offset_of!(Ring<CAPACITY>, slots) as u32,
    clock_id: CLOCK_PLATFORM_MONOTONIC_NS,
    resolution_ns_lo: AtomicU32::new(0),
    resolution_ns_hi: AtomicU32::new(0),
};

const _: () = assert!(core::mem::size_of::<Slot>() == RECORD_BYTES);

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
    RING.push(marker_id, arg, now_ns());
}

/// The trace clock: the platform monotonic clock, in nanoseconds.
fn now_ns() -> u64 {
    nros_core::clock::Clock::steady().now().to_nanos().max(0) as u64
}

/// Install the ring as the trace sink unless a sink is already installed.
/// The executor calls this once per assembly.
pub fn install_default() -> bool {
    let resolution = nros_core::clock::steady_resolution_ns().unwrap_or(0);
    LAYOUT
        .resolution_ns_lo
        .store(resolution as u32, Ordering::Relaxed);
    LAYOUT
        .resolution_ns_hi
        .store((resolution >> 32) as u32, Ordering::Relaxed);
    super::callback_trace::set_trace_sink_if_unset(nros_trace_ring_sink)
}

// ---------------------------------------------------------------------------
// The capture file (GitHub #7073, step 2).
// ---------------------------------------------------------------------------

/// The capture file's magic, `NRTR`.
pub const DUMP_MAGIC: [u8; 4] = *b"NRTR";
/// The capture file's format version.
pub const DUMP_VERSION: u16 = 1;
/// Bytes of the capture file's header.
pub const DUMP_HEADER_BYTES: usize = 48;
/// The header's clock id for the platform monotonic clock, in nanoseconds.
pub const CLOCK_PLATFORM_MONOTONIC_NS: u32 = 1;

/// Write `RING` as a capture file, through `write`, in pieces.
///
/// The format, little-endian throughout, is a 48-byte header and then one
/// 16-byte entry per record, oldest first:
///
/// | bytes  | header field                                          |
/// |--------|-------------------------------------------------------|
/// | 0..4   | magic `NRTR`                                          |
/// | 4..6   | format version (1)                                    |
/// | 6..8   | entry bytes (16)                                      |
/// | 8..12  | clock id (1 = platform monotonic, nanoseconds)        |
/// | 12..16 | ring capacity, records                                |
/// | 16..20 | events written since the ring was cleared (mod 2^32)  |
/// | 20..24 | events overwritten (mod 2^32)                         |
/// | 24..28 | slots skipped because a writer was in them            |
/// | 28..32 | entries that follow                                   |
/// | 32..40 | clock resolution, nanoseconds (0 = not stated)        |
/// | 40..48 | reserved, zero                                        |
///
/// | bytes  | entry field                  |
/// |--------|------------------------------|
/// | 0..4   | marker id                    |
/// | 4..8   | arg                          |
/// | 8..16  | timestamp, nanoseconds       |
///
/// The entry count is only known after the snapshot, so the header is
/// written LAST, as its own piece: `write` gets `(offset, bytes)` and a file
/// writer seeks, while a stream writer (a UART frame) buffers the header or
/// uses [`dump_records`] with a header of its own.
pub fn dump(mut write: impl FnMut(usize, &[u8])) -> RingStats {
    let mut n: u32 = 0;
    let stats = RING.snapshot(|r| {
        write(
            DUMP_HEADER_BYTES + n as usize * RECORD_BYTES,
            &encode_record(&r),
        );
        n += 1;
    });
    write(0, &encode_header(&stats, n));
    stats
}

/// The header of a capture holding `entries` records with `stats`.
#[must_use]
pub fn encode_header(stats: &RingStats, entries: u32) -> [u8; DUMP_HEADER_BYTES] {
    let mut h = [0u8; DUMP_HEADER_BYTES];
    h[0..4].copy_from_slice(&DUMP_MAGIC);
    h[4..6].copy_from_slice(&DUMP_VERSION.to_le_bytes());
    h[6..8].copy_from_slice(&(RECORD_BYTES as u16).to_le_bytes());
    h[8..12].copy_from_slice(&CLOCK_PLATFORM_MONOTONIC_NS.to_le_bytes());
    h[12..16].copy_from_slice(&stats.capacity.to_le_bytes());
    h[16..20].copy_from_slice(&stats.written.to_le_bytes());
    h[20..24].copy_from_slice(&stats.overwritten.to_le_bytes());
    h[24..28].copy_from_slice(&stats.skipped.to_le_bytes());
    h[28..32].copy_from_slice(&entries.to_le_bytes());
    let resolution = nros_core::clock::steady_resolution_ns().unwrap_or(0);
    h[32..40].copy_from_slice(&resolution.to_le_bytes());
    h
}

/// One record as a capture-file entry.
#[must_use]
pub fn encode_record(r: &TraceRecord) -> [u8; RECORD_BYTES] {
    let mut e = [0u8; RECORD_BYTES];
    e[0..4].copy_from_slice(&r.marker_id.to_le_bytes());
    e[4..8].copy_from_slice(&r.arg.to_le_bytes());
    e[8..16].copy_from_slice(&r.t_ns.to_le_bytes());
    e
}

/// The records of `RING` as capture-file entries, oldest first, for a
/// stream writer that frames them itself.
pub fn dump_records(mut write: impl FnMut(&[u8; RECORD_BYTES])) -> RingStats {
    RING.snapshot(|r| write(&encode_record(&r)))
}

/// The header's entry count for a STREAMED capture: entries follow until
/// the end of the file.
pub const DUMP_ENTRIES_TO_EOF: u32 = u32::MAX;
/// A streamed capture's gap entry: `arg` records were lost here (the drain
/// fell a ring behind). Never a marker id: those are below 255.
pub const GAP_ENTRY_ID: u32 = u32::MAX;

/// A streamed capture's drain entry, written at the end of each flush so a
/// reader sees what capturing cost: `t_ns` is when the flush began (on the
/// trace clock) and `arg` how long it took, in nanoseconds (saturating).
/// Never a marker id.
pub const DRAIN_ENTRY_ID: u32 = u32::MAX - 1;

/// A streamed capture of `RING`: the header once, then every record as it is
/// drained, so a run that is killed keeps everything up to its last drain.
pub struct Stream {
    next: u32,
    started: bool,
}

impl Default for Stream {
    fn default() -> Self {
        Self::new()
    }
}

impl Stream {
    /// A stream that starts at the oldest record the ring still holds.
    pub const fn new() -> Self {
        Self {
            next: 0,
            started: false,
        }
    }

    /// Write what is new since the last call through `write`, the header
    /// first on the first call. Returns the entries written (gap entries
    /// included, the header not).
    pub fn drain(&mut self, write: impl FnMut(&[u8])) -> u32 {
        self.drain_ring(&RING, write)
    }

    /// [`Self::drain`] over any ring (the image's is [`RING`]).
    pub fn drain_ring<const N: usize>(
        &mut self,
        ring: &Ring<N>,
        mut write: impl FnMut(&[u8]),
    ) -> u32 {
        let began = now_ns();
        let n = self.drain_untimed(ring, &mut write);
        let took = now_ns().saturating_sub(began);
        let cost = TraceRecord {
            marker_id: DRAIN_ENTRY_ID,
            arg: u32::try_from(took).unwrap_or(u32::MAX),
            t_ns: began,
        };
        write(&encode_record(&cost));
        n
    }

    fn drain_untimed<const N: usize>(
        &mut self,
        ring: &Ring<N>,
        mut write: impl FnMut(&[u8]),
    ) -> u32 {
        if !self.started {
            self.started = true;
            let stats = ring.snapshot(|_| {});
            self.next = stats
                .written
                .wrapping_sub(stats.written.min(stats.capacity));
            write(&encode_header(&stats, DUMP_ENTRIES_TO_EOF));
        }
        let mut n = 0u32;
        // Both closures write the same sink, so it is shared through a cell.
        let write = core::cell::RefCell::new(&mut write);
        ring.drain_from(
            &mut self.next,
            |r| {
                (write.borrow_mut())(&encode_record(&r));
                n += 1;
            },
            |lost| {
                let gap = TraceRecord {
                    marker_id: GAP_ENTRY_ID,
                    arg: lost,
                    t_ns: 0,
                };
                (write.borrow_mut())(&encode_record(&gap));
            },
        );
        n
    }
}

/// The image's one streamed capture, shared by every drain caller (a board's
/// drain task, its exit hook). A try-lock: a caller that finds it taken
/// skips this flush rather than waiting, so an exit hook never blocks on a
/// drain task it interrupted.
struct SharedStream {
    busy: core::sync::atomic::AtomicBool,
    stream: core::cell::UnsafeCell<Stream>,
}

// SAFETY: `stream` is only reached while `busy` is held (see `stream_drain`).
unsafe impl Sync for SharedStream {}

static STREAM: SharedStream = SharedStream {
    busy: core::sync::atomic::AtomicBool::new(false),
    stream: core::cell::UnsafeCell::new(Stream::new()),
};

/// Drain the image's streamed capture of [`RING`] through `write` (see
/// [`Stream::drain`]). Returns the records written, or `None` when another
/// caller is draining right now.
pub fn stream_drain(write: impl FnMut(&[u8])) -> Option<u32> {
    if STREAM
        .busy
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return None;
    }
    // SAFETY: `busy` is held, so this is the only reference to the stream.
    let n = unsafe { (*STREAM.stream.get()).drain(write) };
    STREAM.busy.store(false, Ordering::Release);
    Some(n)
}

/// C ABI of [`stream_drain`]: `write(ctx, data, len)` gets each piece.
/// Returns the records written, or `u32::MAX` when another caller is
/// draining right now.
///
/// # Safety
/// `write` must be a valid function pointer, safe to call with `ctx` and a
/// pointer to `len` readable bytes, and must not unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_trace_ring_stream_drain(
    write: unsafe extern "C" fn(ctx: *mut core::ffi::c_void, data: *const u8, len: u32),
    ctx: *mut core::ffi::c_void,
) -> u32 {
    stream_drain(|bytes| {
        // SAFETY: forwarded from this function's contract.
        unsafe { write(ctx, bytes.as_ptr(), bytes.len() as u32) }
    })
    .unwrap_or(u32::MAX)
}

/// C ABI: write the capture file through `write(ctx, offset, data, len)`
/// (see [`dump`]); returns the number of entries written.
///
/// # Safety
/// `write` must be a valid function pointer, safe to call with `ctx` and a
/// pointer to `len` readable bytes, and must not unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_trace_ring_dump(
    write: unsafe extern "C" fn(
        ctx: *mut core::ffi::c_void,
        offset: u32,
        data: *const u8,
        len: u32,
    ),
    ctx: *mut core::ffi::c_void,
) -> u32 {
    let mut entries = 0u32;
    dump(|off, bytes| {
        if off >= DUMP_HEADER_BYTES {
            entries += 1;
        }
        // SAFETY: forwarded from this function's contract; `bytes` is live
        // for the call.
        unsafe { write(ctx, off as u32, bytes.as_ptr(), bytes.len() as u32) }
    });
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::{vec, vec::Vec};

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
        ring.full.store(1, Ordering::Relaxed);
        for i in 0..4u32 {
            ring.push(19, i, u64::from(i));
        }
        let (recs, stats) = records(&ring);
        let args: Vec<u32> = recs.iter().map(|r| r.arg).collect();
        assert_eq!(args, [0, 1, 2, 3]);
        assert_eq!(stats.skipped, 0);
    }

    /// GitHub #7073 -- the write count stays exact past 2^32 with no 64-bit
    /// atomic: both half-lap boundaries are acknowledged, and a pair read
    /// before the acknowledging writer got there is corrected by parity.
    #[test]
    fn the_write_count_is_exact_across_the_32_bit_wrap() {
        let ring: Ring<4> = Ring::new();
        for _ in 0..3 {
            ring.push(19, 0, 0);
        }
        assert_eq!(ring.written_total(), 3);
        // Just short of the first half-lap boundary.
        ring.next.store((1 << 31) - 1, Ordering::Relaxed);
        ring.full.store(1, Ordering::Relaxed);
        ring.push(19, 0, 0);
        assert_eq!(ring.written_total(), 1 << 31);
        ring.push(19, 0, 0); // reserves 2^31: one half-lap
        assert_eq!(ring.epoch.load(Ordering::Relaxed), 1);
        assert_eq!(ring.written_total(), (1 << 31) + 1);
        // Through the wrap: reserving 0 again is the second half-lap.
        ring.next.store(u32::MAX, Ordering::Relaxed);
        ring.push(19, 0, 0);
        ring.push(19, 0, 0);
        assert_eq!(ring.epoch.load(Ordering::Relaxed), 2);
        assert_eq!(ring.written_total(), (1 << 32) + 1);
        // Two more full laps.
        ring.next.store(u32::MAX, Ordering::Relaxed);
        ring.epoch.store(5, Ordering::Relaxed);
        ring.push(19, 0, 0);
        assert_eq!(ring.written_total(), 3 << 32);
    }

    /// GitHub #7073 -- a reader that sees `next` past a boundary before the
    /// writer that reserved it has acknowledged the half-lap.
    #[test]
    fn an_unacknowledged_half_lap_is_counted() {
        // Past 2^31, nothing acknowledged yet.
        assert_eq!(written_total((1 << 31) + 5, 0), (1 << 31) + 5);
        assert_eq!(written_total((1 << 31) + 5, 1), (1 << 31) + 5);
        // Wrapped, the wrap not yet acknowledged.
        assert_eq!(written_total(7, 1), (1 << 32) + 7);
        assert_eq!(written_total(7, 2), (1 << 32) + 7);
        // The first event of all: no boundary.
        assert_eq!(written_total(0, 0), 0);
        // The very first reservation never bumps the epoch: the ring is not
        // full, so sequence 0 is the start, not a wrap.
        let ring: Ring<4> = Ring::new();
        ring.push(19, 0, 0);
        assert_eq!(ring.epoch.load(Ordering::Relaxed), 0);
    }

    /// GitHub #7073 -- the descriptor states the offsets the host reads at.
    #[test]
    fn the_layout_descriptor_matches_the_ring() {
        assert_eq!(LAYOUT.magic, *b"NRTL");
        assert_eq!(LAYOUT.capacity as usize, CAPACITY);
        assert_eq!(LAYOUT.record_bytes as usize, RECORD_BYTES);
        assert_eq!(
            (
                LAYOUT.next_offset,
                LAYOUT.epoch_offset,
                LAYOUT.full_offset,
                LAYOUT.slots_offset
            ),
            (0, 4, 8, 12)
        );
        assert_eq!(
            core::mem::size_of::<Ring<CAPACITY>>(),
            12 + CAPACITY * RECORD_BYTES
        );
        assert_eq!(core::mem::size_of::<Layout>(), 44);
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
    fn a_capture_file_has_its_header_then_the_records_oldest_first() {
        let stats = RingStats {
            capacity: 4,
            written: 6,
            overwritten: 2,
            skipped: 1,
        };
        let h = encode_header(&stats, 3);
        assert_eq!(&h[0..4], b"NRTR");
        assert_eq!(u16::from_le_bytes([h[4], h[5]]), DUMP_VERSION);
        assert_eq!(u16::from_le_bytes([h[6], h[7]]), 16);
        let word = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        assert_eq!(
            [word(8), word(12), word(16), word(20), word(24), word(28)],
            [CLOCK_PLATFORM_MONOTONIC_NS, 4, 6, 2, 1, 3]
        );
        assert_eq!(h.len(), 48);
        assert_eq!(&h[40..48], &[0u8; 8], "reserved");
        let e = encode_record(&TraceRecord {
            marker_id: 19,
            arg: 7,
            t_ns: 0x0102_0304_0506_0708,
        });
        assert_eq!(e, [19, 0, 0, 0, 7, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1]);
    }

    fn drain<const N: usize>(ring: &Ring<N>, next: &mut u32) -> (Vec<u32>, Vec<u32>) {
        let mut got = Vec::new();
        let mut lost = Vec::new();
        ring.drain_from(next, |r| got.push(r.arg), |n| lost.push(n));
        (got, lost)
    }

    #[test]
    fn a_drain_hands_over_each_record_once() {
        let ring: Ring<8> = Ring::new();
        let mut next = 0;
        ring.push(18, 1, 10);
        ring.push(19, 2, 20);
        assert_eq!(drain(&ring, &mut next), (vec![1, 2], vec![]));
        assert_eq!(drain(&ring, &mut next), (vec![], vec![]));
        ring.push(18, 3, 30);
        assert_eq!(drain(&ring, &mut next), (vec![3], vec![]));
    }

    #[test]
    fn a_drain_that_falls_a_ring_behind_reports_the_gap() {
        let ring: Ring<4> = Ring::new();
        let mut next = 0;
        for i in 0..10u32 {
            ring.push(18, i, u64::from(i));
        }
        assert_eq!(drain(&ring, &mut next), (vec![6, 7, 8, 9], vec![6]));
    }

    #[test]
    fn a_slot_overwritten_during_a_drain_is_a_gap_not_a_record() {
        let ring: Ring<4> = Ring::new();
        let mut next = 0;
        ring.push(18, 1, 10);
        ring.push(18, 2, 20);
        ring.push(18, 3, 30);
        ring.slots[1]
            .head
            .store((BUSY_ID << 24) | 9, Ordering::Relaxed);
        assert_eq!(drain(&ring, &mut next), (vec![1, 3], vec![1]));
    }

    #[test]
    fn a_stream_writes_the_header_once_then_records_gaps_and_its_cost() {
        let ring: Ring<4> = Ring::new();
        let mut stream = Stream::new();
        let mut out: Vec<u8> = Vec::new();
        ring.push(18, 1, 10);
        assert_eq!(stream.drain_ring(&ring, |b| out.extend_from_slice(b)), 1);
        for i in 2..8u32 {
            ring.push(19, i, u64::from(i));
        }
        assert_eq!(stream.drain_ring(&ring, |b| out.extend_from_slice(b)), 4);
        assert_eq!(&out[0..4], b"NRTR");
        assert_eq!(
            u32::from_le_bytes(out[28..32].try_into().unwrap()),
            DUMP_ENTRIES_TO_EOF
        );
        let ids: Vec<(u32, u32)> = out[DUMP_HEADER_BYTES..]
            .chunks(RECORD_BYTES)
            .map(|e| {
                (
                    u32::from_le_bytes(e[0..4].try_into().unwrap()),
                    u32::from_le_bytes(e[4..8].try_into().unwrap()),
                )
            })
            .map(|(id, arg)| {
                if id == DRAIN_ENTRY_ID {
                    (id, 0)
                } else {
                    (id, arg)
                }
            })
            .collect();
        assert_eq!(
            ids,
            [
                (18, 1),
                (DRAIN_ENTRY_ID, 0),
                (GAP_ENTRY_ID, 2),
                (19, 4),
                (19, 5),
                (19, 6),
                (19, 7),
                (DRAIN_ENTRY_ID, 0),
            ]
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
