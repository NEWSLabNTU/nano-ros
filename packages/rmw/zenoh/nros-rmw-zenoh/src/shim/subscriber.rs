//! ZenohSubscriber and ZenohZeroCopySubscriber implementations

use core::marker::PhantomData;

use portable_atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use nros_rmw::{Subscription, TransportError};

use super::{
    KEYEXPR_BUFFER_SIZE, KEYEXPR_STRING_SIZE, MAX_LARGE_SUBSCRIBERS, MessageInfo,
    RMW_ATTACHMENT_SIZE, SUBSCRIBER_ATTACHMENT_BUF_SIZE, SUBSCRIBER_BUFFER_SIZE,
    SUBSCRIBER_LARGE_SIZE, SUBSCRIBER_RING_DEPTH, SUBSCRIBER_SIZE_THRESHOLD,
};
use crate::{
    keyexpr::TopicKeyExpr,
    zpico::{Context, ZPICO_MAX_SUBSCRIBERS, zpico_ring_desc_t},
};

// ============================================================================
// SubscriberBuffer
// ============================================================================

/// [`SubscriberBuffer::ring_drops_at_start`] after the first loss was logged.
const RING_LOSS_REPORTED: usize = usize::MAX;

/// Shared buffer for subscriber callbacks.
///
/// Phase 124.D.3.c — SPSC ring. The C shim is the sole producer
/// (writes payload + attachment + lengths into the slot at
/// `ring_tail % SUBSCRIBER_RING_DEPTH`, then Release-stores
/// `ring_tail + 1`). The Rust shim is the sole consumer (reads the
/// slot at `ring_head % SUBSCRIBER_RING_DEPTH`). Ring empty when
/// `head == tail`, full when `tail - head == SUBSCRIBER_RING_DEPTH`.
///
/// Issue 1979 — a full ring keeps the NEWEST samples (KEEP_LAST), so the
/// producer may advance `ring_head` too, evicting the oldest. It never
/// evicts or writes a slot the consumer has CLAIMED: the consumer claims
/// the head slot before reading it ([`peek_head_slot`](Self::peek_head_slot))
/// and consumes it after ([`consume_head`](Self::consume_head)), both in C
/// under the session's slot lock. The policy is in `zpico.c`
/// (`_zpico_ring_reserve`).
///
/// Replaces the previous single-slot + `locked` flag design — a
/// burst of up to `SUBSCRIBER_RING_DEPTH` messages arriving between
/// two `take` calls is now buffered instead of dropped, and
/// `take_sequence` can drain the whole ring in one call. No
/// lock is needed: the SPSC discipline + the Release/Acquire fence
/// on `ring_tail` / `ring_head` covers the cross-FFI handoff.
pub(super) struct SubscriberBuffer {
    /// Ring of attachment slots, parallel to the (externally-stored) payload
    /// ring. Phase 231 (RFC-0038): the payload storage lives in a size-class
    /// array (`SMALL_PAYLOADS` / `LARGE_PAYLOADS`); this metadata struct is
    /// size-independent and reaches the payload through `ring_desc.payload_base`.
    pub(super) ring_att: [[u8; SUBSCRIBER_ATTACHMENT_BUF_SIZE]; SUBSCRIBER_RING_DEPTH],
    /// Per-slot payload byte length. Written by the C shim before
    /// its Release-store to `ring_tail`; read by the Rust shim
    /// after its Acquire-load.
    pub(super) ring_len: [usize; SUBSCRIBER_RING_DEPTH],
    /// Per-slot attachment byte length.
    pub(super) ring_att_len: [usize; SUBSCRIBER_RING_DEPTH],
    /// Issue 2135 — per-slot receive time (wall-clock ns, 0 = not stamped),
    /// written by the C producer beside the attachment.
    pub(super) ring_recv_ns: [i64; SUBSCRIBER_RING_DEPTH],
    /// Consumer counter — advanced only by the Rust shim.
    pub(super) ring_head: AtomicUsize,
    /// Producer counter — advanced only by the C shim.
    pub(super) ring_tail: AtomicUsize,
    /// Issue 1979 — the consumer's claim (0, or claimed head + 1). Written
    /// only by the C claim / consume functions.
    pub(super) ring_claimed: AtomicUsize,
    /// Issue 1979 — samples this ring evicted, replaced or dropped because
    /// it was full. Written only by the C producer.
    pub(super) ring_full_drops: AtomicUsize,
    /// Whether this subscription has reported a sample too large for its
    /// slot. The first such drop is logged, once per subscription, so a
    /// mis-sized receive buffer is visible rather than silent (#6589).
    pub(super) size_refusal_reported: AtomicBool,
    /// `ring_full_drops` when this subscription started, or
    /// [`RING_LOSS_REPORTED`] once its first eviction was logged.
    pub(super) ring_drops_at_start: AtomicUsize,
    /// Descriptor handed to the C shim at subscribe time. The raw
    /// pointers reference this same `SubscriberBuffer` (a
    /// `static mut` element — its address is stable for the
    /// program's lifetime). Filled in `ZenohSubscriber::new`.
    pub(super) ring_desc: zpico_ring_desc_t,
    /// Async waker — registered by `Future::poll()`, woken from the
    /// notify callback when data arrives. Enables event-driven
    /// async without busy-polling.
    pub(super) waker: super::WakeCell,
    /// Pool index of the session this subscriber was declared on, so its
    /// arrivals wake that session's executor and no other (issue 1929).
    /// Stored before the C subscribe, so the first arrival already sees it.
    pub(super) session_index: portable_atomic::AtomicI32,
}

/// Issue 3097 (GitHub #5790) — whether a ring slot keeps the first
/// `SUBSCRIBER_ATTACHMENT_BUF_SIZE` bytes of a longer attachment (the C
/// producer's `att_keep_prefix`). Without `safety-e2e` the slot is the 33-byte
/// RMW header, and a safety publisher's 38-byte attachment is that header plus
/// the safety tail (a CRC and its version): keeping the prefix is what lets this receiver read the sequence
/// number and source timestamp of a safety frame. With `safety-e2e` a longer
/// attachment carries a tail this build does not know, and must read as
/// unchecked rather than have its first four tail bytes parsed as the CRC.
const ATT_KEEP_PREFIX: bool = !cfg!(feature = "safety-e2e");

impl SubscriberBuffer {
    pub(super) const fn new() -> Self {
        Self {
            ring_att: [[0u8; SUBSCRIBER_ATTACHMENT_BUF_SIZE]; SUBSCRIBER_RING_DEPTH],
            ring_len: [0usize; SUBSCRIBER_RING_DEPTH],
            ring_att_len: [0usize; SUBSCRIBER_RING_DEPTH],
            ring_recv_ns: [0i64; SUBSCRIBER_RING_DEPTH],
            ring_head: AtomicUsize::new(0),
            ring_tail: AtomicUsize::new(0),
            ring_claimed: AtomicUsize::new(0),
            ring_full_drops: AtomicUsize::new(0),
            size_refusal_reported: AtomicBool::new(false),
            ring_drops_at_start: AtomicUsize::new(0),
            ring_desc: zpico_ring_desc_t {
                payload_base: core::ptr::null_mut(),
                payload_stride: 0,
                att_base: core::ptr::null_mut(),
                att_stride: 0,
                slot_count: 0,
                payload_len: core::ptr::null_mut(),
                att_len: core::ptr::null_mut(),
                head: core::ptr::null_mut(),
                tail: core::ptr::null_mut(),
                claimed: core::ptr::null_mut(),
                full_drops: core::ptr::null_mut(),
                lock_session: core::ptr::null_mut(),
                recv_ns: core::ptr::null_mut(),
                att_keep_prefix: ATT_KEEP_PREFIX,
            },
            waker: super::WakeCell::new(),
            session_index: portable_atomic::AtomicI32::new(-1),
        }
    }

    /// True when the ring holds at least one un-consumed message.
    pub(super) fn has_data(&self) -> bool {
        self.ring_head.load(Ordering::Acquire) != self.ring_tail.load(Ordering::Acquire)
    }

    /// Index of the head slot if the ring is non-empty, CLAIMED for reading.
    /// Does NOT advance `ring_head` — the caller reads the slot, then calls
    /// [`consume_head`](Self::consume_head). Until then no producer writes
    /// the slot or evicts it (issue 1979), so it may be read in place.
    /// Claiming the same head again, as the attachment helpers do, is a
    /// no-op. The claim's acquire of `ring_tail` (and the slot lock) make
    /// the producer's payload / attachment / length writes visible here.
    pub(super) fn peek_head_slot(&self) -> Option<usize> {
        // An empty ring needs no claim, and an empty poll is the common case.
        if self.ring_head.load(Ordering::Acquire) == self.ring_tail.load(Ordering::Acquire) {
            return None;
        }
        self.report_first_ring_loss();
        let desc = (&raw const self.ring_desc).cast_mut();
        // Safety: `ring_desc` points into this buffer's own fields (or is
        // all-null, which the C side refuses).
        let slot = unsafe { zpico_sys::zpico_ring_claim_head(desc) };
        usize::try_from(slot).ok()
    }

    /// This buffer's slot, which is its subscription's creation order.
    fn slot_index(&self) -> usize {
        let base = (&raw const SUBSCRIBER_BUFFERS) as usize;
        ((&raw const *self) as usize - base) / core::mem::size_of::<Self>()
    }

    /// Log what a full ring has evicted the first time it is seen, once per
    /// subscription; later losses only count. Called by the consumer, so the
    /// log never runs on the transport's read task.
    // GitHub #6760.
    fn report_first_ring_loss(&self) {
        let start = self.ring_drops_at_start.load(Ordering::Relaxed);
        if start == RING_LOSS_REPORTED {
            return;
        }
        let lost = self
            .ring_full_drops
            .load(Ordering::Relaxed)
            .wrapping_sub(start);
        if lost == 0 {
            return;
        }
        self.ring_drops_at_start
            .store(RING_LOSS_REPORTED, Ordering::Relaxed);
        nros_log::log_warn!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "subscription {} (in creation order, from 0) lost {} sample(s): its receive ring of \
             {} filled. Fine if only the latest value matters; else raise \
             NROS_ZENOH_SUBSCRIBER_RING_DEPTH or turn off the publisher's zenoh.tx_batch",
            self.slot_index(),
            lost,
            SUBSCRIBER_RING_DEPTH
        );
    }

    /// Consume the slot returned by the most recent
    /// [`peek_head_slot`](Self::peek_head_slot) and drop the claim.
    pub(super) fn consume_head(&self) {
        let desc = (&raw const self.ring_desc).cast_mut();
        // Safety: as in `peek_head_slot`.
        unsafe { zpico_sys::zpico_ring_consume_head(desc) };
    }

    /// Populate `ring_desc` so the C shim can produce into this buffer. Must be
    /// called once, after the buffer's static address is known and a payload
    /// block has been allocated (i.e. from `ZenohSubscriber::new`). Phase 231
    /// (RFC-0038): the payload storage is external (a size-class array), so its
    /// base + stride are passed in; the att/len/head/tail still reference this
    /// metadata struct.
    pub(super) fn init_ring_desc(&mut self, payload_base: *mut u8, payload_stride: usize) {
        self.size_refusal_reported.store(false, Ordering::Relaxed);
        self.ring_drops_at_start.store(
            self.ring_full_drops.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.ring_desc = zpico_ring_desc_t {
            payload_base,
            payload_stride,
            att_base: self.ring_att.as_mut_ptr() as *mut u8,
            att_stride: SUBSCRIBER_ATTACHMENT_BUF_SIZE,
            slot_count: SUBSCRIBER_RING_DEPTH,
            payload_len: self.ring_len.as_mut_ptr(),
            att_len: self.ring_att_len.as_mut_ptr(),
            head: self.ring_head.as_ptr(),
            tail: self.ring_tail.as_ptr(),
            claimed: self.ring_claimed.as_ptr(),
            full_drops: self.ring_full_drops.as_ptr(),
            // Set by `zpico_declare_subscriber_ring` for a ring a session
            // produces into.
            lock_session: core::ptr::null_mut(),
            recv_ns: self.ring_recv_ns.as_mut_ptr(),
            att_keep_prefix: ATT_KEEP_PREFIX,
        };
    }

    /// Borrow the payload bytes of ring slot `slot` (`len` bytes). Phase 231
    /// (RFC-0038): reads through `ring_desc.payload_base` (the external
    /// size-class storage) + `payload_stride`, so the consumer is agnostic to
    /// which size class backs this subscriber.
    pub(super) fn payload_slot(&self, slot: usize, len: usize) -> &'static [u8] {
        // Safety: `ring_desc` was populated in `init_ring_desc` with a stable
        // 'static payload base; `slot < slot_count` and `len <= payload_stride`
        // hold by the SPSC producer contract.
        unsafe {
            core::slice::from_raw_parts(
                self.ring_desc
                    .payload_base
                    .add(slot * self.ring_desc.payload_stride),
                len,
            )
        }
    }

    /// Payload slot capacity (the size-class stride) for this subscriber.
    pub(super) fn payload_stride(&self) -> usize {
        self.ring_desc.payload_stride
    }

    /// Issue 2135 — the metadata of ring slot `slot`: its attachment's
    /// fields and the time the producer received it. `None` when the slot
    /// carries no parseable attachment, as before.
    pub(super) fn slot_info(&self, slot: usize) -> Option<MessageInfo> {
        let attachment_len = self.ring_att_len[slot];
        if attachment_len == 0 {
            return None;
        }
        MessageInfo::from_attachment(&self.ring_att[slot][..attachment_len]).map(|mut info| {
            info.received_timestamp_ns = self.ring_recv_ns[slot];
            info
        })
    }
}

/// Phase 231 (RFC-0038) — size-class payload storage, external to the
/// (size-independent) `SubscriberBuffer` metadata. A subscription allocates one
/// payload block from the class its `rx_buffer_hint` selects; the block's
/// address + stride are baked into the subscriber's `ring_desc`. RAM is
/// `MAX_SUBS×DEPTH×SMALL + MAX_LARGE×DEPTH×LARGE` instead of
/// `MAX_SUBS×DEPTH×LARGE` — only the few `large` blocks are big.
type SmallPayloadBlock = [[u8; SUBSCRIBER_BUFFER_SIZE]; SUBSCRIBER_RING_DEPTH];
type LargePayloadBlock = [[u8; SUBSCRIBER_LARGE_SIZE]; SUBSCRIBER_RING_DEPTH];

// issue 0739 — declare the arithmetic so the pool inventory can price it.
// These two are the pools issue 0271 measured: `LARGE_PAYLOADS` at its
// defaults is 131,072 bytes, which is what a correctly-rightsized 256 KB image
// silently inherited because nobody knew the three knobs existed.
// nros-pool: SMALL_PAYLOADS = NROS_ZENOH_MAX_SUBSCRIBERS * NROS_ZENOH_SUBSCRIBER_RING_DEPTH * NROS_SUBSCRIBER_BUFFER_BYTES
// nros-pool: LARGE_PAYLOADS = NROS_ZENOH_MAX_LARGE_SUBSCRIBERS * NROS_ZENOH_SUBSCRIBER_RING_DEPTH * NROS_ZENOH_SUBSCRIBER_LARGE_BYTES
static mut SMALL_PAYLOADS: [SmallPayloadBlock; ZPICO_MAX_SUBSCRIBERS] =
    [[[0u8; SUBSCRIBER_BUFFER_SIZE]; SUBSCRIBER_RING_DEPTH]; ZPICO_MAX_SUBSCRIBERS];
static mut LARGE_PAYLOADS: [LargePayloadBlock; MAX_LARGE_SUBSCRIBERS] =
    [[[0u8; SUBSCRIBER_LARGE_SIZE]; SUBSCRIBER_RING_DEPTH]; MAX_LARGE_SUBSCRIBERS];

/// Issue 0841 — the largest hint the small class can actually serve.
///
/// `SUBSCRIBER_SIZE_THRESHOLD` and `SUBSCRIBER_BUFFER_SIZE` are independent
/// knobs and disagree at their shipped defaults (2048 vs 1024), so routing on
/// the threshold alone sent every hint in 1025..=2048 to a block half its size.
/// The effective ceiling is whichever is SMALLER: the block must hold what was
/// routed into it, and a threshold set below the block size is a legitimate way
/// to push borderline topics large early.
///
/// A `const fn` rather than `Ord::min`, which is not const-callable on stable.
const SMALL_CLASS_CEILING: usize = if SUBSCRIBER_SIZE_THRESHOLD < SUBSCRIBER_BUFFER_SIZE {
    SUBSCRIBER_SIZE_THRESHOLD
} else {
    SUBSCRIBER_BUFFER_SIZE
};

/// Phase 403 W4 — the largest sample any subscription in this image can be
/// handed, whatever class it routes to.
///
/// This is the top end of issue 0841, which the fix for that issue left open.
/// 0841 closed the SMALL/LARGE boundary: a hint the small block could not hold
/// was small-classed and every sample dropped at the transport. The identical
/// defect one class up was never closed — a hint above `SUBSCRIBER_LARGE_SIZE`
/// still routed to the large class, got a block too small for it, and dropped
/// every sample the same way, with no build assertion and no runtime error at
/// create time.
///
/// The large class only exists when the image declares slots for it, so with
/// `MAX_LARGE_SUBSCRIBERS == 0` the ceiling is the small block. That is the
/// case W4 makes expressible: an image whose types all fit the small class
/// declares no large slots and stops paying for a class it never routes into.
const LARGEST_PAYLOAD_CLASS: usize =
    if MAX_LARGE_SUBSCRIBERS > 0 && SUBSCRIBER_LARGE_SIZE > SUBSCRIBER_BUFFER_SIZE {
        SUBSCRIBER_LARGE_SIZE
    } else {
        SUBSCRIBER_BUFFER_SIZE
    };

/// A RAM record of what the payload-class allocator decided.
///
/// # Why this is its own record and not a field of `boot_report`
///
/// `nros-node` owns the boot report, and `nros-node` DEPENDS on this crate --
/// the edge runs the other way, so calling into it from here would be a cycle.
/// The alternative, plumbing the refusal up through `TransportError`, cannot
/// carry the numbers either: the variant that surfaces is
/// `SubscriberCreationFailed`, which is one variant for three distinct exits.
///
/// So the crate that HAS the facts keeps them, and the reader takes two
/// symbols instead of one. That is the honest shape here.
///
/// # What it answers
///
/// `alloc_payload_block` refuses on three conditions and the caller cannot tell
/// them apart. On the mr-canhubk344 island the refusal cost a subscription and
/// stopped boot, and reasoning from the source narrowed it to "one of three"
/// twice without settling it -- the ceilings are compile-time and readable from
/// the build, but WHICH exit fired and WITH WHAT HINT are runtime facts that
/// nothing recorded.
///
/// Written unconditionally: it is 48 bytes of `.bss` and a few relaxed stores
/// on a path that runs once per subscription at registration. Unlike the boot
/// report this is not opt-in, because a refusal here is always a build
/// misconfiguration worth explaining and there is no spin-path cost to weigh
/// against it.
#[repr(C)]
pub struct SubscriberAllocReport {
    magic: AtomicU32,
    version: AtomicU32,
    struct_size: AtomicU32,
    /// 0 = no refusal, 1 = hint above every class, 2 = large class full,
    /// 3 = small class full. The three exits of `alloc_payload_block`.
    refusal: AtomicU32,
    /// The hint that was refused, or the last one accepted.
    rx_hint: AtomicU32,
    /// Compile-time ceilings, so a dump says what the image was built with
    /// rather than what the reader assumes it was built with.
    largest_payload_class: AtomicU32,
    small_class_ceiling: AtomicU32,
    max_large_subscribers: AtomicU32,
    subscriber_large_size: AtomicU32,
    subscriber_buffer_size: AtomicU32,
    /// How many blocks each class has handed out. The small counter reaching
    /// `ZPICO_MAX_SUBSCRIBERS` is exit 3, and its value ABOVE the number of
    /// subscriptions the image declares is the tell that something other than
    /// the application is taking blocks.
    small_taken: AtomicU32,
    large_taken: AtomicU32,
    /// Bytes in the data keyexpr of the last subscription attempted.
    ///
    /// `to_key_wildcard` builds it into a `heapless::String<KEYEXPR_STRING_SIZE>`
    /// and the writer DISCARDS the overflow, so a keyexpr too long for the buffer
    /// is silently TRUNCATED rather than refused. A length exactly equal to
    /// [`Self::keyexpr_cap`] is that truncation; the explicit
    /// `bytes.len() >= keyexpr_buf.len()` guard below cannot see it, because a
    /// truncated string is by construction short enough to pass.
    keyexpr_len: AtomicU32,
    /// `KEYEXPR_STRING_SIZE`, so a reader can spot the equality above without
    /// knowing how the image was configured.
    keyexpr_cap: AtomicU32,
    /// Which `ZpicoError` the declare returned, or 0 if it succeeded.
    ///
    /// The variant, not the mapped error: crossing the C ABI turns
    /// `Generic` and `Session` BOTH into `ConnectionFailed` (issue 0870) and
    /// then into an indistinguishable `Backend("rmw_ret error")` on the way
    /// back. Issue 0465 records what that collapse cost the last time -- an
    /// exhausted pool "spent two months looking like a router problem". This
    /// keeps the identity on the near side of the ABI.
    zpico_err: AtomicU32,
    /// How many METADATA slots have been handed out (`NEXT_BUFFER_INDEX`).
    ///
    /// A THIRD counter, and the one that guards first: its bound check runs
    /// BEFORE `alloc_payload_block`, so an image that exhausts it never reaches
    /// the payload classes and the refusal field stays 0. That is exactly how
    /// this record read on the island before the counter was added -- ten
    /// blocks taken, no refusal, and an error anyway.
    buffer_taken: AtomicU32,
    /// Which exit the C shim's declare took: 1 session-not-open, 2 bad
    /// descriptor, 3 table full, 4 keyexpr rejected, 5 the declare itself
    /// failed, 6 success. 0 means it stamped nothing, which contradicts the
    /// caller having seen an error from it.
    zpico_exit: AtomicU32,
    /// Raw `z_declare_subscriber` return, meaningful when the exit is 5.
    zpico_ret: AtomicU32,
    /// The platform rlsf arena: bytes out now, the most ever out at once, and
    /// its capacity.
    ///
    /// phase-412 -- `NROS_MEMORY_HEAP_BYTES` is hand-picked, and until the
    /// port's stats were repointed at this arena nothing could say what it
    /// used. `heap_peak` is the figure the knob wants; `heap_used` sampled here
    /// is whatever is live at the last subscription. 0 means the image was
    /// built without `nros-platform/heap-stats`.
    heap_used: AtomicU32,
    heap_peak: AtomicU32,
    heap_capacity: AtomicU32,
}

/// `"SUBA"` -- subscriber alloc.
///
/// Written LAST by this module's private `record_alloc`, so a reader that finds
/// the magic is looking at a fully populated record. Not a doc LINK: the writer
/// is private, and rustdoc rejects a public item linking to one (which is how
/// this line's previous target, a ~~`record_alloc_ceilings`~~ that no longer
/// exists, went unnoticed -- a rustdoc failure).
pub const SUBSCRIBER_ALLOC_MAGIC: u32 = 0x53554241;
/// Layout version for [`SubscriberAllocReport`].
pub const SUBSCRIBER_ALLOC_VERSION: u32 = 7;

/// The record, findable by symbol from a debugger.
#[unsafe(no_mangle)]
#[used]
pub static NROS_SUBSCRIBER_ALLOC_REPORT: SubscriberAllocReport = SubscriberAllocReport {
    magic: AtomicU32::new(0),
    version: AtomicU32::new(0),
    struct_size: AtomicU32::new(0),
    refusal: AtomicU32::new(0),
    rx_hint: AtomicU32::new(0),
    largest_payload_class: AtomicU32::new(0),
    small_class_ceiling: AtomicU32::new(0),
    max_large_subscribers: AtomicU32::new(0),
    subscriber_large_size: AtomicU32::new(0),
    subscriber_buffer_size: AtomicU32::new(0),
    small_taken: AtomicU32::new(0),
    large_taken: AtomicU32::new(0),
    keyexpr_len: AtomicU32::new(0),
    keyexpr_cap: AtomicU32::new(0),
    zpico_err: AtomicU32::new(0),
    buffer_taken: AtomicU32::new(0),
    zpico_exit: AtomicU32::new(0),
    zpico_ret: AtomicU32::new(0),
    heap_used: AtomicU32::new(0),
    heap_peak: AtomicU32::new(0),
    heap_capacity: AtomicU32::new(0),
};

/// Sample the platform arena into the record.
///
/// Zephyr only: `nros_zephyr_heap_*` are that port's symbols. They exist
/// whenever `nros-platform/platform-zephyr` is on and return 0 without
/// `heap-stats`, so no second guard is needed.
#[cfg(feature = "platform-zephyr")]
fn record_heap(r: &SubscriberAllocReport, sat: &dyn Fn(usize) -> u32) {
    unsafe extern "C" {
        fn nros_zephyr_heap_used() -> usize;
        fn nros_zephyr_heap_peak() -> usize;
        fn nros_zephyr_heap_capacity() -> usize;
    }
    // SAFETY: three argument-free getters over atomics in the platform crate.
    unsafe {
        r.heap_used
            .store(sat(nros_zephyr_heap_used()), Ordering::Relaxed);
        r.heap_peak
            .store(sat(nros_zephyr_heap_peak()), Ordering::Relaxed);
        r.heap_capacity
            .store(sat(nros_zephyr_heap_capacity()), Ordering::Relaxed);
    }
}

/// Every other port: this arena is not theirs to measure.
#[cfg(not(feature = "platform-zephyr"))]
fn record_heap(_r: &SubscriberAllocReport, _sat: &dyn Fn(usize) -> u32) {}

/// Record the metadata-slot index that was refused.
///
/// The INDEX, not the counter: the refusing path rolls the counter back, so
/// reading it afterwards reports the pool as it looks once everyone has
/// retreated rather than at the moment of refusal. `fetch_max` so a rollback
/// can never make the record claim less than what actually refused.
pub(super) fn record_buffer_index(idx: usize) {
    NROS_SUBSCRIBER_ALLOC_REPORT
        .buffer_taken
        .fetch_max(u32::try_from(idx).unwrap_or(u32::MAX), Ordering::Relaxed);
}

/// Record the keyexpr the declare is about to use.
///
/// Separate from [`record_alloc`] because it is known LATER: the payload block
/// is reserved before the key is built.
pub(super) fn record_keyexpr(len: usize, cap: usize) {
    let r = &NROS_SUBSCRIBER_ALLOC_REPORT;
    let sat = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    r.keyexpr_len.store(sat(len), Ordering::Relaxed);
    r.keyexpr_cap.store(sat(cap), Ordering::Relaxed);
}

/// Stable code per `ZpicoError` variant, for the report.
///
/// EXHAUSTIVE and no wildcard arm, the rule issue 0586 states for the ret
/// mappers: rustc must refuse a new variant until someone numbers it.
pub(super) fn zpico_err_class(e: &crate::zpico::ZpicoError) -> u32 {
    use crate::zpico::ZpicoError as Z;
    match e {
        Z::Generic => 1,
        Z::Config => 2,
        Z::Session => 3,
        Z::Task => 4,
        Z::KeyExpr => 5,
        Z::Full => 6,
        Z::Invalid => 7,
        Z::Publish => 8,
        Z::NotOpen => 9,
        Z::Timeout => 10,
    }
}

/// Record the C shim's exit marker and raw declare code. FIRST wins.
pub(super) fn record_zpico_declare(exit: i32, ret: i32) {
    let r = &NROS_SUBSCRIBER_ALLOC_REPORT;
    // The exit marker is written on EVERY call, so it is only meaningful
    // paired with the failure that prompted the read -- hence first-wins,
    // matching `record_zpico_err` beside it.
    if r.zpico_exit
        .compare_exchange(0, exit as u32, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        r.zpico_ret.store(ret as u32, Ordering::Relaxed);
    }
}

/// Record which `ZpicoError` the subscriber declare returned. FIRST wins.
pub(super) fn record_zpico_err(code: u32) {
    let r = &NROS_SUBSCRIBER_ALLOC_REPORT;
    let _ = r
        .zpico_err
        .compare_exchange(0, code, Ordering::Relaxed, Ordering::Relaxed);
    r.magic.store(SUBSCRIBER_ALLOC_MAGIC, Ordering::Relaxed);
}

/// Stamp the compile-time ceilings and the running counters.
///
/// Called on EVERY `alloc_payload_block`, success or refusal, so a healthy
/// image still reports what its classes are -- the ceilings are half the
/// answer even when nothing refused, and an image that never fails is exactly
/// the one nobody would think to dump.
fn record_alloc(hint: usize, refusal: u32) {
    let r = &NROS_SUBSCRIBER_ALLOC_REPORT;
    let sat = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    r.version.store(SUBSCRIBER_ALLOC_VERSION, Ordering::Relaxed);
    r.struct_size.store(
        core::mem::size_of::<SubscriberAllocReport>() as u32,
        Ordering::Relaxed,
    );
    r.rx_hint.store(sat(hint), Ordering::Relaxed);
    r.largest_payload_class
        .store(sat(LARGEST_PAYLOAD_CLASS), Ordering::Relaxed);
    r.small_class_ceiling
        .store(sat(SMALL_CLASS_CEILING), Ordering::Relaxed);
    r.max_large_subscribers
        .store(sat(MAX_LARGE_SUBSCRIBERS), Ordering::Relaxed);
    r.subscriber_large_size
        .store(sat(SUBSCRIBER_LARGE_SIZE), Ordering::Relaxed);
    r.subscriber_buffer_size
        .store(sat(SUBSCRIBER_BUFFER_SIZE), Ordering::Relaxed);
    r.small_taken
        .store(sat(NEXT_SMALL_PAYLOAD.live()), Ordering::Relaxed);
    r.large_taken
        .store(sat(NEXT_LARGE_PAYLOAD.live()), Ordering::Relaxed);
    r.keyexpr_cap
        .store(sat(KEYEXPR_STRING_SIZE), Ordering::Relaxed);
    r.buffer_taken
        .fetch_max(sat(NEXT_BUFFER_INDEX.live()), Ordering::Relaxed);
    record_heap(r, &sat);
    // FIRST refusal wins: the one that stopped the boot is the one that
    // explains it, and a later refusal is a consequence.
    if refusal != 0 {
        let _ = r
            .refusal
            .compare_exchange(0, refusal, Ordering::Relaxed, Ordering::Relaxed);
    }
    r.magic.store(SUBSCRIBER_ALLOC_MAGIC, Ordering::Relaxed);
}

/// GitHub #7500 -- which payload blocks of each class are in use. A block is
/// released with its subscriber ([`release_subscriber_slot`]).
pub(super) static NEXT_SMALL_PAYLOAD: super::bump::ShimSlots<ZPICO_MAX_SUBSCRIBERS> =
    super::bump::ShimSlots::new();
pub(super) static NEXT_LARGE_PAYLOAD: super::bump::ShimSlots<MAX_LARGE_SUBSCRIBERS> =
    super::bump::ShimSlots::new();

// Phase 231 Wave 3 (RFC-0038) — RAM-scaling proof (compile-time). The whole
// point of size classes: the big `large` slots are bounded by
// `MAX_LARGE_SUBSCRIBERS`, NOT by `ZPICO_MAX_SUBSCRIBERS`, so raising
// `SUBSCRIBER_LARGE_SIZE` (e.g. to 64 KB for images) does not multiply across
// every subscriber. Total receive payload RAM is
// `MAX_SUBS×DEPTH×SMALL + MAX_LARGE×DEPTH×LARGE`, and the `small` array uses the
// small slot size — never the large one.
const _: () = {
    assert!(
        core::mem::size_of::<[LargePayloadBlock; MAX_LARGE_SUBSCRIBERS]>()
            == MAX_LARGE_SUBSCRIBERS * SUBSCRIBER_RING_DEPTH * SUBSCRIBER_LARGE_SIZE,
        "large-class storage must be bounded by MAX_LARGE_SUBSCRIBERS, not MAX_SUBSCRIBERS"
    );
    assert!(
        core::mem::size_of::<[SmallPayloadBlock; ZPICO_MAX_SUBSCRIBERS]>()
            == ZPICO_MAX_SUBSCRIBERS * SUBSCRIBER_RING_DEPTH * SUBSCRIBER_BUFFER_SIZE,
        "small-class storage must use the small slot size"
    );
};

// GitHub #7310 -- the routing rule lives in `payload_route.rs`, which the
// crate's build script also compiles (`#[path]`), so the build refuses a
// configuration the runtime would refuse by the same rule.
use super::payload_route::{PayloadRoute, route_payload_class};

/// Reserve a payload block for a subscription whose receive-buffer hint is
/// `rx_buffer_hint` bytes. Returns `(payload_base, payload_stride)` for
/// `init_ring_desc`, or `None` if that size class is exhausted.
pub(super) fn alloc_payload_block(rx_buffer_hint: usize) -> Option<(*mut u8, usize)> {
    // Issue 0841 — route on whether the hint FITS THE SMALL BLOCK, not on the
    // threshold alone. The two knobs are independent and disagree at their
    // shipped defaults (threshold 2048, small block 1024), so `hint > threshold`
    // sent every hint in 1025..=2048 to a block that could not hold it. That
    // window is reachable by following `create_subscription`'s own build error,
    // which says to raise `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES` — at 2048 the hint is
    // not > 2048, so it lands small and the sample is dropped at the transport:
    // the exact failure the assertion exists to prevent.
    //
    // `min`, not a replacement: setting the threshold BELOW the block size is a
    // legitimate way to push borderline topics into the large class early, and
    // that keeps working. What must not happen is small-routing a hint the small
    // block cannot hold.
    //
    // Phase 403 W4 — the same rule at the TOP end, which 0841 left open. A hint
    // above the largest class was routed large anyway, into a block that could
    // not hold it, and every sample was dropped at the transport exactly as in
    // the case 0841 fixed. Refuse instead: `ZenohSubscriber::new` surfaces
    // `SubscriberCreationFailed`, so the image fails where the person who set
    // the knobs is standing rather than receiving nothing and reporting nothing.
    // This is also what makes `MAX_LARGE_SUBSCRIBERS == 0` safe to declare: the
    // large class does not exist, so a hint past the small block has nowhere
    // legal to go and is refused rather than silently under-served.
    let route = route_payload_class(
        rx_buffer_hint,
        SMALL_CLASS_CEILING,
        SUBSCRIBER_BUFFER_SIZE,
        SUBSCRIBER_LARGE_SIZE,
        MAX_LARGE_SUBSCRIBERS,
    );
    if route == PayloadRoute::Refuse {
        record_alloc(rx_buffer_hint, 1);
        return None;
    }
    if route == PayloadRoute::Large {
        let Some(idx) = NEXT_LARGE_PAYLOAD.claim() else {
            record_alloc(rx_buffer_hint, 2);
            return None;
        };
        // Safety: idx is in-bounds; LARGE_PAYLOADS is a static with a stable address.
        let base = unsafe { (&raw mut LARGE_PAYLOADS[idx]) as *mut u8 };
        record_alloc(rx_buffer_hint, 0);
        Some((base, SUBSCRIBER_LARGE_SIZE))
    } else {
        let Some(idx) = NEXT_SMALL_PAYLOAD.claim() else {
            record_alloc(rx_buffer_hint, 3);
            return None;
        };
        // Safety: idx is in-bounds; SMALL_PAYLOADS is a static with a stable address.
        let base = unsafe { (&raw mut SMALL_PAYLOADS[idx]) as *mut u8 };
        record_alloc(rx_buffer_hint, 0);
        Some((base, SUBSCRIBER_BUFFER_SIZE))
    }
}

/// Static buffers for subscribers.
///
/// Count matches `ZPICO_MAX_SUBSCRIBERS` from zpico-sys (the C shim
/// allocates the same number of subscriber entries). We use static buffers
/// because the shim callback mechanism requires a static context pointer.
static mut SUBSCRIBER_BUFFERS: [SubscriberBuffer; ZPICO_MAX_SUBSCRIBERS] =
    [const { SubscriberBuffer::new() }; ZPICO_MAX_SUBSCRIBERS];

/// Which subscriber slots are in use (GitHub #7500: released by the
/// subscriber's `Drop`, through [`release_subscriber_slot`]).
pub(super) static NEXT_BUFFER_INDEX: super::bump::ShimSlots<ZPICO_MAX_SUBSCRIBERS> =
    super::bump::ShimSlots::new();

/// Ring-full drops of subscribers whose slot has since been released, so
/// [`ring_full_drops_total`] stays a process total when a slot is reused.
static RETIRED_RING_FULL_DROPS: AtomicUsize = AtomicUsize::new(0);

/// Give back the payload block a ring descriptor points into, found by its
/// address: the class and index follow from which static holds it.
fn release_payload_block(base: *mut u8) {
    if base.is_null() {
        return;
    }
    let addr = base as usize;
    // Safety: only the statics' addresses and sizes are read.
    let (small, large) = (
        (&raw const SMALL_PAYLOADS) as usize,
        (&raw const LARGE_PAYLOADS) as usize,
    );
    let small_block = core::mem::size_of::<SmallPayloadBlock>();
    let large_block = core::mem::size_of::<LargePayloadBlock>();
    if small_block > 0 && addr >= small && addr < small + small_block * ZPICO_MAX_SUBSCRIBERS {
        NEXT_SMALL_PAYLOAD.release((addr - small) / small_block);
    } else if large_block > 0 && addr >= large && addr < large + large_block * MAX_LARGE_SUBSCRIBERS
    {
        NEXT_LARGE_PAYLOAD.release((addr - large) / large_block);
    }
}

/// GitHub #7500 -- hand subscriber slot `index` and its payload block back,
/// leaving the slot as a fresh one: an empty ring and no descriptor. The
/// caller has made sure nothing writes the slot any more (the zenoh
/// undeclare returned, so no sample handler for it is running).
pub(super) fn release_subscriber_slot(index: usize) {
    if index >= ZPICO_MAX_SUBSCRIBERS {
        return;
    }
    let mut buf_ref = SubscriberBufferRef::new(index);
    let buffer = buf_ref.get_mut();
    let payload = buffer.ring_desc.payload_base;
    RETIRED_RING_FULL_DROPS.fetch_add(
        buffer.ring_full_drops.swap(0, Ordering::AcqRel),
        Ordering::Relaxed,
    );
    buffer.ring_head.store(0, Ordering::Release);
    buffer.ring_tail.store(0, Ordering::Release);
    buffer.ring_claimed.store(0, Ordering::Release);
    buffer.size_refusal_reported.store(false, Ordering::Relaxed);
    buffer.ring_drops_at_start.store(0, Ordering::Relaxed);
    buffer.ring_desc = SubscriberBuffer::new().ring_desc;
    buffer.session_index.store(-1, Ordering::Release);
    release_payload_block(payload);
    NEXT_BUFFER_INDEX.release(index);
}

/// The bytes this image RESERVES for subscriber payloads — the denominator
/// amendment B's aggregate peak is measured against.
///
/// `size_of` the two statics rather than the knob product: the pools ARE the
/// arrays, so this cannot drift from what the linker placed the way a
/// restated `MAX x DEPTH x SIZE` can (that restatement is what the
/// `// nros-pool:` annotations above exist to keep honest, and this is the
/// runtime side of the same claim).
///
/// Public and NOT feature-gated: it is a build fact an image wants whether or
/// not it is instrumented, and `reserved_payload_bytes_matches_the_knobs`
/// below asserts it against the annotated formula on every ordinary test run.
/// Gating it would have put that assertion behind a feature no lane enables,
/// which is coverage that reads as coverage and never runs.
pub const fn reserved_payload_bytes() -> usize {
    core::mem::size_of::<[SmallPayloadBlock; ZPICO_MAX_SUBSCRIBERS]>()
        + core::mem::size_of::<[LargePayloadBlock; MAX_LARGE_SUBSCRIBERS]>()
}

/// What the subscriber payload pools hold RIGHT NOW, across every live
/// subscriber. The instantaneous half of the pool-occupancy question;
/// [`super::occupancy`] is the high-water half that samples it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LivePayload {
    /// Subscribers that have taken a metadata slot (`NEXT_BUFFER_INDEX`).
    pub subscribers: usize,
    /// Ring slots holding an unconsumed message, summed over all of them.
    pub slots: usize,
    /// Those slots priced at their subscriber's CLASS STRIDE — what a
    /// slot-granular arena would have to be holding.
    pub slot_bytes: usize,
    /// Those slots priced at the MESSAGE bytes actually in them — the floor
    /// of any sharing scheme, and unreachable today because the C ring
    /// producer writes into a pre-described stride.
    pub exact_bytes: usize,
    /// The deepest any single ring is. `SUBSCRIBER_RING_DEPTH` means at least
    /// one ring is at the drop edge.
    pub deepest_ring: usize,
    /// How many rings are full.
    pub full_rings: usize,
}

/// One ring's live occupancy: `(occupied_slots, bytes_in_those_slots)`.
///
/// Split out of [`live_payload`] so the arithmetic that is easy to get wrong —
/// the counter wrap, the clamp to the depth, and pricing a length at no more
/// than the stride it was written into — is testable without a session, a
/// static or a `NEXT_BUFFER_INDEX` that the other tests in this file share.
fn ring_occupancy(
    head: usize,
    tail: usize,
    stride: usize,
    lens: &[usize; SUBSCRIBER_RING_DEPTH],
) -> (usize, usize) {
    // `wrapping_sub`: both counters are free-running and the producer's may
    // have wrapped past the consumer's. Clamped because a producer that has
    // advanced past `head + depth` is a torn read of two independent atomics,
    // not a ring holding more than it has slots.
    let occupied = tail.wrapping_sub(head).min(SUBSCRIBER_RING_DEPTH);
    let mut bytes = 0usize;
    for k in 0..occupied {
        let slot = head.wrapping_add(k) % SUBSCRIBER_RING_DEPTH;
        // `min(stride)`: a length above the stride never reached the slot —
        // the C producer refuses that write and reports it through `notify`
        // instead — so crediting it would inflate the peak with bytes the
        // pool never held.
        bytes += lens[slot].min(stride);
    }
    (occupied, bytes)
}

/// Sample every live subscriber's ring.
///
/// # Why this reads only `[head, tail)`
///
/// The SPSC contract makes exactly those slots stable: the C producer owns
/// `[tail, head + depth)` and may be writing into them right now, while the
/// Rust consumer owns `[head, tail)` and nothing else touches them until
/// `consume_head` advances. Reading a slot outside that window would be
/// reading a buffer mid-write. Same discipline as `payload_slot`, which is
/// why this lives here beside it rather than in the caller.
///
/// A subscriber whose `ring_desc` is still zeroed (it took a metadata slot but
/// has not declared yet) reports a stride of 0 and contributes nothing, which
/// is correct: it holds no payload bytes.
///
/// Cost is `O(live_subscribers x SUBSCRIBER_RING_DEPTH)`, so a caller on the
/// RX path is making a choice — see [`super::occupancy`], which is behind a
/// feature for exactly that reason.
pub fn live_payload() -> LivePayload {
    // GitHub #7500 -- slots are reused, so the live ones are not a prefix:
    // walk the whole table. A free slot has an empty ring and no stride, so it
    // adds nothing.
    let live = ZPICO_MAX_SUBSCRIBERS;
    let mut out = LivePayload {
        subscribers: NEXT_BUFFER_INDEX.live(),
        ..LivePayload::default()
    };
    // Safety: `live <= ZPICO_MAX_SUBSCRIBERS` (clamped above);
    // `SUBSCRIBER_BUFFERS` is a module-level static with a fixed address, and
    // every field read below is either an atomic or a slot the SPSC contract
    // says the consumer owns.
    let buffers: &'static [SubscriberBuffer] = unsafe { &SUBSCRIBER_BUFFERS[..live] };
    for buffer in buffers {
        let head = buffer.ring_head.load(Ordering::Acquire);
        let tail = buffer.ring_tail.load(Ordering::Acquire);
        let stride = buffer.payload_stride();
        let (occupied, exact) = ring_occupancy(head, tail, stride, &buffer.ring_len);
        out.slots += occupied;
        out.slot_bytes += occupied * stride;
        out.exact_bytes += exact;
        if occupied > out.deepest_ring {
            out.deepest_ring = occupied;
        }
        if occupied >= SUBSCRIBER_RING_DEPTH {
            out.full_rings += 1;
        }
    }
    out
}

// ============================================================================
// SubscriberBufferRef — safe accessor wrapper
// ============================================================================

/// Safe accessor for a statically-allocated subscriber buffer.
///
/// Encapsulates the `unsafe` access to `SUBSCRIBER_BUFFERS` by validating
/// the index once at construction time. Subsequent accesses via [`get()`]
/// are safe because the index is guaranteed in-bounds.
///
/// # Safety invariant
///
/// `SUBSCRIBER_BUFFERS` is a module-level `static mut` with a fixed address
/// and element count equal to `ZPICO_MAX_SUBSCRIBERS`. The index is validated
/// at construction and never changes, so every `get()` / `get_mut()` call
/// dereferences a valid, in-bounds element.
pub(super) struct SubscriberBufferRef {
    index: usize,
}

impl SubscriberBufferRef {
    /// Create a new buffer reference with bounds validation.
    ///
    /// # Panics
    ///
    /// Panics if `index >= ZPICO_MAX_SUBSCRIBERS`.
    pub(super) fn new(index: usize) -> Self {
        assert!(
            index < ZPICO_MAX_SUBSCRIBERS,
            "subscriber buffer index out of bounds: {index} >= {ZPICO_MAX_SUBSCRIBERS}"
        );
        Self { index }
    }

    /// Get an immutable reference to the subscriber buffer.
    ///
    /// Returns a `'static` reference — `SUBSCRIBER_BUFFERS` is a
    /// module-level `static mut` whose elements live for the
    /// program's lifetime, so the borrow is genuinely `'static` and
    /// callers don't have to keep the `SubscriberBufferRef` alive.
    ///
    /// Safety is guaranteed by the bounds check at construction time.
    /// All shared fields use atomic types, preventing data races.
    pub(super) fn get(&self) -> &'static SubscriberBuffer {
        // Safety: index was validated at construction time.
        // SUBSCRIBER_BUFFERS is a module-level static with fixed address.
        unsafe { &SUBSCRIBER_BUFFERS[self.index] }
    }

    /// Get a mutable reference to the subscriber buffer.
    ///
    /// Only called from callbacks, which are invoked synchronously
    /// (single-threaded) by zenoh-pico — no concurrent mutable access.
    pub(super) fn get_mut(&mut self) -> &mut SubscriberBuffer {
        // Safety: index was validated at construction time.
        // Mutable access is only used by callbacks invoked synchronously
        // by zenoh-pico, so there are no concurrent mutable accesses.
        unsafe { &mut SUBSCRIBER_BUFFERS[self.index] }
    }
}

/// Notify callback invoked by the C shim once per message arrival.
///
/// Phase 124.D.3.c — in ring mode the C shim has already written the
/// payload, attachment, and per-slot lengths into the next free ring
/// slot and Release-stored `ring_tail` before calling this. So the
/// callback only has to fire the async waker / executor wake — there
/// is nothing left for it to copy. The `len` / `attachment` args are
/// unused (the consumer reads them from the ring slot). On a
/// full-ring or oversized-payload drop the C shim still calls us so
/// the waker observes the arrival attempt.
extern "C" fn subscriber_notify_callback(
    len: usize,
    _attachment: *const u8,
    _attachment_len: usize,
    ctx: *mut core::ffi::c_void,
) {
    let buffer_index = ctx as usize;
    if buffer_index >= ZPICO_MAX_SUBSCRIBERS {
        return;
    }

    // Phase 160.L.2 — C shim signals an oversized-payload drop by
    // calling notify with `len > SUBSCRIBER_BUFFER_SIZE` and a NULL
    // payload (see `zpico.c:595-599`). Bump a per-subscriber counter
    // so user code can observe drops that would otherwise be silent
    // — the test harness asserts on this in
    // `test_zenoh_overflow_detection`, and it doubles as a
    // user-visible signal that the subscriber's QoS / buffer sizing
    // is wrong for the producer's payload size.
    let buf_ref = SubscriberBufferRef {
        index: buffer_index,
    };
    let buffer = buf_ref.get();

    // Phase 231 (RFC-0038) — the oversize threshold is now the subscriber's own
    // size-class slot stride, not the global small size, so a large-class
    // subscriber isn't falsely counted as overflowing.
    if len > buffer.payload_stride() {
        OVERFLOW_DROPS.fetch_add(1, Ordering::Relaxed);
        // #6589: the first refusal per subscription is reported, so a receive
        // buffer sized below the producer's payload is not a silent loss.
        if !buffer.size_refusal_reported.swap(true, Ordering::Relaxed) {
            nros_log::log_warn!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "a {}-byte sample was dropped: this subscription's receive slot holds {} \
                 bytes. Give the subscription a receive buffer that holds the message \
                 (its type's maximum serialized size), or raise \
                 NROS_SUBSCRIBER_BUFFER_BYTES; later drops count in the overflow counter",
                len,
                buffer.payload_stride()
            );
        }
    }

    // phase-392 amendment B — sample the payload pools' live occupancy HERE,
    // and nowhere else. The C shim Release-stored `ring_tail` immediately
    // before calling us, so this is the instant occupancy is at its highest
    // for this arrival; a sampler on the spin loop reports whatever happened
    // to be live when the executor next looked, which is a different number.
    // A no-op (and no code) without `pool-occupancy`.
    super::occupancy::sample();

    // Wake whoever is waiting on THIS subscriber: its entity waker when one is
    // held (phase-397 W2 — the owning executor, by slot, and no other), else
    // the session's runtime wake.
    //
    // Issue #0317 — either way the wake happens HERE, at the real arrival
    // instant (→ wake-latency probe `on_wake` T0 + executor cv-signal). On the
    // multi-threaded backend this callback runs on the zenoh-pico read task, so
    // it is the only place the transport-arrival wake can be timestamped
    // (`drive_io`'s poll path returns 0 and never fires it). no_std-safe.
    buffer
        .waker
        .wake_or_session(buffer.session_index.load(Ordering::Acquire));
}

/// Cumulative count of incoming samples that exceeded
/// `SUBSCRIBER_BUFFER_SIZE` and were therefore dropped by the C shim
/// before they could land in any subscriber ring. Bumped by
/// [`subscriber_notify_callback`] when the C side signals an
/// oversized-payload drop. Process-wide counter — every subscriber
/// shares the same atomic, which mirrors how the C shim drops are
/// reported (the notify callback doesn't carry a subscriber-specific
/// slot index past the `ctx` we already use for waker dispatch).
static OVERFLOW_DROPS: portable_atomic::AtomicU32 = portable_atomic::AtomicU32::new(0);

/// Read the cumulative overflow-drop count. Useful for tests that
/// want to assert on the silent-drop path; production code should
/// size the subscriber buffer up-front.
pub fn overflow_drops_total() -> u32 {
    OVERFLOW_DROPS.load(Ordering::Relaxed)
}

/// Cumulative count, over every live subscriber, of samples a
/// FULL ring evicted, replaced or dropped. A full ring keeps the newest
/// samples, so each one counted here is an older sample this process will
/// never dispatch. A nonzero count means a consumer is slower than its
/// publisher's bursts at the configured ring depth
/// (`SUBSCRIBER_RING_DEPTH`). Separate from [`overflow_drops_total`], which
/// counts samples too large for a slot.
pub fn ring_full_drops_total() -> usize {
    let live = ZPICO_MAX_SUBSCRIBERS;
    // Safety: as in `live_payload` — a fixed-address static, the whole table,
    // read through atomics only.
    let buffers: &'static [SubscriberBuffer] = unsafe { &SUBSCRIBER_BUFFERS[..live] };
    buffers
        .iter()
        .map(|b| b.ring_full_drops.load(Ordering::Relaxed))
        .fold(
            RETIRED_RING_FULL_DROPS.load(Ordering::Relaxed),
            usize::wrapping_add,
        )
}

// ============================================================================
// Transient-local, the subscriber half (phase-473 W2)
// ============================================================================

/// How long the history query stays open. It closes sooner in the normal case
/// (the router sends the final reply once every matching cache answered); this
/// bounds the case where a cache never does. It also bounds the window in which
/// the shim deduplicates live samples against cached ones, so it is not made
/// longer than a join needs.
pub(super) const TL_HISTORY_QUERY_TIMEOUT_MS: u32 = 5_000;

/// Issue the history query of a transient-local subscription.
///
/// The key is `<subscription keyexpr>/@adv/**`: the GLOBAL query
/// `rmw_zenoh_cpp` 0.1.9's `ze_advanced_subscriber` sends at creation, which
/// intersects every advanced publisher's cache queryable at
/// `<topic keyexpr>/@adv/pub/<zid>/<eid>/_` (measured from a router's debug
/// log, issue 1341). A stock latched publisher (default_adapi's
/// `/api/operation_mode/state`) answers with its last sample, attachment
/// included, and so does a nano-ros one (`shim/publisher.rs`).
///
/// Not fatal when it cannot be sent: the subscription still receives every
/// live sample, which is what it would have had as VOLATILE. It is said at
/// ERROR, because a latched topic that never changes again is then never read,
/// and a late joiner that sees nothing is exactly the silence this exists to
/// remove.
///
/// Issue 2366 -- the query is not sent once only. The C side also watches the
/// publishers' `@adv` liveliness tokens under `<key>/@adv/pub/`, as a stock
/// advanced subscriber does, and sends the query again on the next spin after
/// one appears: a publisher that comes up after this subscription (whose first
/// live sample its own write filter can drop before the route is known), and,
/// because the watch is declared with history, every publisher again after a
/// session re-open. What the subscription already read is dropped by the
/// per-publisher dedup, so a re-read cache delivers nothing twice.
fn query_history(context: &Context, handle: i32, key: &str, topic: &str) {
    let mut buf = [0u8; KEYEXPR_BUFFER_SIZE];
    let suffix = b"/@adv/**";
    let bytes = key.as_bytes();
    if bytes.len() + suffix.len() >= buf.len() {
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "transient-local '{}': the history keyexpr does not fit {} bytes, so \
             no history query was sent -- this subscription reads live samples only.",
            topic,
            buf.len()
        );
        return;
    }
    buf[..bytes.len()].copy_from_slice(bytes);
    buf[bytes.len()..bytes.len() + suffix.len()].copy_from_slice(suffix);
    let rc = crate::zpico::ffi_guard(|| unsafe {
        zpico_sys::zpico_subscriber_history_query(
            context.handle(),
            handle,
            buf.as_ptr().cast(),
            TL_HISTORY_QUERY_TIMEOUT_MS,
        )
    });
    if rc < 0 {
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "transient-local '{}': the history query was not sent ({}) -- this \
             subscription reads live samples only, so a latched value published \
             before it joined is not seen until the publisher changes it.",
            topic,
            rc
        );
    }
}

// ============================================================================
// ZenohSubscriber
// ============================================================================

/// Zenoh subscriber wrapping nros-rmw-zenoh ZenohSubscriber
/// The one spelling of "the head sample does not fit the caller's buffer".
///
/// Drops it — a sample nobody can take would wedge the ring — and records how
/// big it was, which is what [`Subscription::refused_sample_len`] reports
/// (issue 1612). Every refusal site goes through here, so none of them can
/// drop a sample and forget its size.
pub(super) fn refuse_oversized_head(
    buffer: &SubscriberBuffer,
    len: usize,
    refused: &core::cell::Cell<Option<usize>>,
) {
    buffer.consume_head();
    refused.set(Some(len));
}

/// GitHub #7325, #7719 -- one companion subscription's receive side: the
/// shared receiver (verify, judge, report, withhold), plus this backend's log
/// of what it reports.
#[cfg(feature = "safety-e2e")]
pub(super) struct CompanionState {
    receiver: nros_rmw::companion::CompanionReceiver,
}

#[cfg(feature = "safety-e2e")]
impl CompanionState {
    fn new(topic: &nros_rmw::TopicInfo<'_>, data_id: u16) -> Self {
        Self {
            receiver: nros_rmw::companion::CompanionReceiver::new(
                data_id,
                topic.name,
                topic.companion_max_latency_ms,
                topic.companion_plain,
            ),
        }
    }

    /// Log the report the receiver just made, when it is due (the first, then
    /// every 64th); the hook has already seen it.
    fn log_report(&self, what: &dyn core::fmt::Debug) {
        if self.receiver.log_due() {
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "E2E companion frame on '{}' not valid ({:?}); {} reported so far, {} refused",
                self.receiver.topic(),
                what,
                self.receiver.reported(),
                self.receiver.refused()
            );
        }
    }
}

pub struct ZenohSubscriber {
    /// The subscriber handle (kept alive to maintain subscription)
    _subscriber: Option<crate::zpico::Subscriber<'static>>,
    /// issue 1437 — the profile `qos::admit` GRANTED for this entity, which is
    /// what [`nros_rmw::Subscription::actual_qos`] answers. See
    /// `ZenohPublisher::granted_qos`: the depth here is the SUBSCRIBER RING,
    /// which is the queue a depth actually meets on this backend.
    granted_qos: nros_rmw::QoSProfile,

    /// Safe accessor for the static subscriber buffer
    buf: SubscriberBufferRef,
    /// Liveliness token for ROS 2 graph discovery (kept alive for subscriber lifetime)
    _liveliness: Option<super::LivelinessToken>,
    /// E2E safety validator (tracks sequence numbers, validates CRC)
    #[cfg(feature = "safety-e2e")]
    safety_validator: nros_rmw::SafetyValidator,
    /// The E2E Data ID this subscription checks each safety tail's CRC
    /// against (`TopicInfo::data_id`); `0` when the endpoint states none.
    // GitHub #6038.
    #[cfg(feature = "safety-e2e")]
    data_id: u16,
    /// GitHub #7325 -- `Some` when this subscription receives its topic as
    /// E2E companion frames from a stock ROS 2 publisher: every take unwraps
    /// and verifies a frame and hands back the original message's CDR.
    #[cfg(feature = "safety-e2e")]
    companion: Option<CompanionState>,
    /// Phase 108.C.zenoh.5 — next expected sequence number, used to
    /// detect publisher gaps in the attachment-encoded seq stream and
    /// fire `MessageLost` events. Initialised to `0` (= "no message
    /// observed yet"); first `take_serialized` synchronises to the
    /// publisher's seq w/o reporting a gap.
    next_expected_seq: core::cell::Cell<i64>,
    /// Cumulative count of messages dropped between this subscriber's
    /// observed seq stream and the publisher's seq stream. Used as
    /// `CountStatus::total_count` per the nros event contract.
    msg_lost_total: core::cell::Cell<u32>,
    /// Phase 108.A — registered `MessageLost` callback slot.
    msg_lost_cb: core::cell::Cell<Option<EventReg>>,
    /// Issue 0971 — a `take_sequence` that stopped because a message did
    /// not fit parks the reason here, and the NEXT take reports it.
    ///
    /// A batch drain cannot both deliver its count and return an error, so the
    /// answer arrives one call later: the caller gets every message it was
    /// handed, then the reason the drain stopped. `Cell` rather than a plain
    /// field because every take path here works through `&self`.
    ///
    /// Before this the batch path dropped the oversized message and kept
    /// draining, which is the option 0971 rejects outright — "delivers more,
    /// still destroys the message with no signal". The SINGLE take
    /// (`take_serialized`) has always done consume-then-refuse, so the two entry
    /// points contradicted each other on the same subscriber.
    pending_too_small: core::cell::Cell<bool>,
    /// Issue 1612 — the ring length of the sample the last refusal dropped,
    /// for [`Subscription::refused_sample_len`]. The ring stores every
    /// sample's exact length before any take sees it, so this backend always
    /// knows; a refusal parked by `take_sequence` records it at park time,
    /// and the take that later reports the park leaves it alone.
    refused_len: core::cell::Cell<Option<usize>>,
    /// Phase 108.C.zenoh.3 — sample lifespan in ms (`0` = infinite).
    /// Captured from QoS at create time; samples whose attachment
    /// timestamp is older than `now - lifespan_ms` are dropped in
    /// `take_serialized` (return `Ok(None)` as if no data was present).
    lifespan_ms: u32,
    /// Phase 108.C.zenoh.2 — deadline period in ms (`0` = infinite).
    /// Captured from QoS at create time; if `now - last_msg_at_ms`
    /// exceeds it, fire `RequestedDeadlineMissed`.
    deadline_ms: u32,
    /// Last successful receive timestamp in ms (platform clock).
    /// Initialised at creation time to suppress an immediate "missed"
    /// at sub-create.
    last_msg_at_ms: core::cell::Cell<u64>,
    /// Last `RequestedDeadlineMissed` fire-time so we don't spam
    /// callbacks for a continually-late publisher; we fire at most
    /// once per deadline period.
    last_deadline_fire_ms: core::cell::Cell<u64>,
    /// Cumulative `RequestedDeadlineMissed` count, used as
    /// `CountStatus::total_count`.
    deadline_total: core::cell::Cell<u32>,
    /// Cumulative dropped-by-lifespan count (folded into
    /// `MessageLost` events — lifespan-expired samples count as lost).
    deadline_cb: core::cell::Cell<Option<EventReg>>,
    /// Phase 108.C.zenoh.4 — registered `LivelinessChanged` callback.
    /// Fired from `has_data` / `take_serialized` after a periodic
    /// `liveliness_get_*` poll detects an alive-state transition for
    /// any publisher matching the subscriber's wildcard liveliness
    /// keyexpr.
    #[cfg(not(feature = "platform-bare-metal"))]
    liveliness_cb: core::cell::Cell<Option<EventReg>>,
    /// Wildcard liveliness keyexpr matching any publisher on this
    /// subscriber's (topic, type). Populated at create.
    #[cfg(not(feature = "platform-bare-metal"))]
    liveliness_keyexpr: heapless::String<256>,
    /// Liveliness-poll context — handle of an in-flight
    /// `liveliness_get_start` query (None = idle), the timestamp of
    /// the most recent poll start, and the previously observed alive
    /// state.
    #[cfg(not(feature = "platform-bare-metal"))]
    liveliness_poll: core::cell::Cell<LivelinessPoll>,
    /// Raw pointer to the owning session's `Context`. Used by the
    /// LIVELINESS poll loop to issue `liveliness_get_*` queries.
    /// SAFETY: the Context is owned by `ZenohSession`, which outlives
    /// every entity it spawns (entities are created via Session and
    /// dropped before Session::close).
    #[cfg(not(feature = "platform-bare-metal"))]
    context: *const Context,
    /// Issue 1972 — `SubscriptionMatched` / `SubscriptionIncompatibleType`,
    /// derived from the session's graph cache. Inert until registered.
    matched: super::matched::MatchWatch,
    /// Phantom to indicate we don't own the buffer
    _phantom: PhantomData<()>,
}

/// GitHub #7485 -- no wake through this subscriber's cell may still be running
/// when its host entry is freed: the read task may have taken the waker just
/// before the drop. The zenoh subscriber is undeclared after this, as the
/// fields drop.
impl Drop for ZenohSubscriber {
    fn drop(&mut self) {
        // GitHub #7500 -- undeclare FIRST. zenoh-pico's undeclare waits for a
        // sample handler already running for this subscriber
        // (`_callback_drop_sync_group`), so once it returns nothing writes
        // the ring, and the slot can be handed to the next subscriber.
        drop(self._subscriber.take());
        self.buf.get().waker.disarm();
        release_subscriber_slot(self.buf.index);
    }
}

/// Phase 108.C.zenoh.4 — liveliness-poll state. Owned by the
/// subscriber via `Cell` since the subscriber is `!Sync`.
#[derive(Clone, Copy)]
#[cfg(not(feature = "platform-bare-metal"))]
struct LivelinessPoll {
    /// Slot handle of an in-flight `liveliness_get_start` query, or
    /// `-1` when idle.
    handle: i32,
    /// Wall-clock ms when the most recent poll was started.
    started_at_ms: u64,
    /// Last observed alive-state (any matching publisher visible).
    /// Initialised to `false`; the first transition to `true` fires
    /// `alive_count_change = +1`.
    last_alive: bool,
    /// Cumulative running count for `LivelinessChangedStatus.alive_count`.
    alive_count: u16,
}

#[cfg(not(feature = "platform-bare-metal"))]
impl LivelinessPoll {
    const IDLE: Self = Self {
        handle: -1,
        started_at_ms: 0,
        last_alive: false,
        alive_count: 0,
    };
}

/// Liveliness-poll cadence. We don't expose a knob because polling
/// faster than ~1 Hz spams the network without benefit; coarser than
/// ~5 s loses transitions. Sub side honors `liveliness_lease_ms` from
/// QoS by clamping the poll window to half the lease (so we observe
/// at least two probes per lease period).
#[cfg(not(feature = "platform-bare-metal"))]
const LIVELINESS_POLL_DEFAULT_MS: u64 = 1_000;
#[cfg(not(feature = "platform-bare-metal"))]
const LIVELINESS_POLL_TIMEOUT_MS: u32 = 100;

/// Phase 108.A — single-slot event registration. The cb is
/// `unsafe extern "C" fn` (always Send); user_ctx outlives the
/// subscriber per Phase 108.A.7's per-entity event registry.
#[derive(Clone, Copy)]
struct EventReg {
    cb: nros_rmw::EventCallback,
    user_ctx: *mut core::ffi::c_void,
}

/// Phase 108.C.zenoh — read the platform clock in ms.
///
/// Phase 129.C.3.a — call the canonical `nros_platform_*` C
/// symbol directly instead of routing through `ConcretePlatform`.
///
/// The MONOTONIC clock: every reader here measures a duration (deadline QoS,
/// publish and match timing). Issue 2760: it read the wall clock, which is 0
/// on a port without one and steps when the host's clock is set.
fn now_ms() -> u64 {
    unsafe extern "C" {
        fn nros_platform_clock_ns() -> u64;
    }
    // The ABI is nanoseconds; this caller wants ms.
    unsafe { nros_platform_clock_ns() / 1_000_000 }
}

impl ZenohSubscriber {
    /// Create a new subscriber for the given topic
    pub fn new(
        context: &Context,
        topic: &nros_rmw::TopicInfo,
        liveliness: Option<super::LivelinessToken>,
        qos: &nros_rmw::QoSProfile,
    ) -> Result<Self, TransportError> {
        // Phase 108.C.zenoh.4 — wildcard liveliness keyexpr matching
        // any publisher on this (topic, type). Built once and stored
        // for reuse on each LIVELINESS poll on hosted targets.
        #[cfg(not(feature = "platform-bare-metal"))]
        let liveliness_keyexpr: heapless::String<256> =
            super::Ros2Liveliness::publisher_keyexpr_wildcard(topic.domain_id, topic);
        // Allocate a buffer index
        // Issue 1956 -- `bump::claim`, not `fetch_add` + a `fetch_sub` undo: the
        // undo could move the cursor below a slot another sched task had just
        // claimed, and the next create then got that LIVE ring a second time.
        let Some(buffer_index) = NEXT_BUFFER_INDEX.claim() else {
            // The INDEX this create would have taken, not a counter read that
            // could be 0 for a pool of 10 -- the wrong-number-that-looks-like-
            // a-number this record exists to stop producing. A refused claim
            // leaves the cursor at the table's size, which is that index.
            record_buffer_index(ZPICO_MAX_SUBSCRIBERS);
            // phase-412 -- refusal 4. This guard runs BEFORE the payload classes,
            // so without recording here the report shows every block allocated
            // and no refusal, and the failure looks like it came from somewhere
            // else entirely. `SubscriberCreationFailed` then crosses the C ABI
            // through `ret_from_error`'s `_ => NROS_RMW_RET_ERROR` fallback and
            // comes back as `Backend("rmw_ret error")`, losing the last of its
            // identity.
            record_alloc(topic.rx_buffer_hint, 4);
            return Err(TransportError::SubscriberCreationFailed);
        };

        // Phase 231 (RFC-0038) — reserve a size-class payload block (small vs
        // large by the topic's rx_buffer_hint). Roll back the metadata index if
        // the class is exhausted.
        let Some((payload_base, payload_stride)) = alloc_payload_block(topic.rx_buffer_hint) else {
            release_subscriber_slot(buffer_index);
            return Err(TransportError::SubscriberCreationFailed);
        };

        let mut buf = SubscriberBufferRef::new(buffer_index);
        buf.get().session_index.store(
            super::session_wake_index(context.handle()),
            Ordering::Release,
        );

        // Generate the topic key with wildcard for type hash
        let key: heapless::String<KEYEXPR_STRING_SIZE> = topic.to_key_wildcard();

        #[cfg(feature = "std")]
        log::debug!("Subscriber data keyexpr: {}", key.as_str());

        // Create null-terminated keyexpr
        let mut keyexpr_buf = [0u8; KEYEXPR_BUFFER_SIZE];
        let bytes = key.as_bytes();
        record_keyexpr(bytes.len(), KEYEXPR_STRING_SIZE);
        if bytes.len() >= keyexpr_buf.len() {
            release_subscriber_slot(buffer_index);
            return Err(TransportError::TopicNameInvalid);
        }
        keyexpr_buf[..bytes.len()].copy_from_slice(bytes);
        keyexpr_buf[bytes.len()] = 0;

        // Phase 124.D.3.c — create subscriber with the SPSC ring.
        // The C shim reads each payload directly into the next free
        // ring slot of SUBSCRIBER_BUFFERS[buffer_index] via
        // `z_bytes_reader_read()`, advances `ring_tail`, and fires
        // the notify callback. A burst is buffered up to
        // SUBSCRIBER_RING_DEPTH deep instead of overwriting a single
        // slot. `init_ring_desc` populates the descriptor's raw
        // pointers from the buffer's (stable) static address.
        let subscriber = unsafe {
            let buffer = buf.get_mut();
            buffer.init_ring_desc(payload_base, payload_stride);
            let desc_ptr: *mut zpico_ring_desc_t = &mut buffer.ring_desc;
            let sub_result = context.declare_subscriber_ring_raw(
                &keyexpr_buf,
                desc_ptr,
                subscriber_notify_callback,
                buffer_index as *mut core::ffi::c_void,
            );
            match sub_result {
                Ok(s) => core::mem::transmute::<
                    crate::zpico::Subscriber<'_>,
                    crate::zpico::Subscriber<'static>,
                >(s),
                Err(e) => {
                    release_subscriber_slot(buffer_index);
                    // phase-412 -- read the C shim's exit marker and raw code
                    // BEFORE anything else can call the function again. The
                    // mapped ZpicoError cannot say which of five exits ran, and
                    // `Generic` in particular discards the zenoh-pico code.
                    record_zpico_declare(
                        zpico_sys::zpico_last_sub_declare_exit,
                        zpico_sys::zpico_last_sub_declare_ret,
                    );
                    record_zpico_err(zpico_err_class(&e));
                    return Err(TransportError::from(e));
                }
            }
        };

        // phase-473 W2 -- the SUBSCRIBER half of transient-local: the history
        // query, now, on the key a stock advanced subscriber queries, and
        // again whenever a publisher's `@adv` token appears (issue 2366). Issued
        // AFTER the subscriber is declared, so nothing published in between is
        // missed: a sample that arrives both ways is deduplicated by the shim.
        if qos.durability == nros_rmw::QoSDurabilityPolicy::TransientLocal {
            query_history(context, subscriber.handle(), key.as_str(), topic.name);
        }

        let now = now_ms();
        Ok(Self {
            _subscriber: Some(subscriber),
            buf,
            _liveliness: liveliness,
            #[cfg(feature = "safety-e2e")]
            safety_validator: nros_rmw::SafetyValidator::new(),
            #[cfg(feature = "safety-e2e")]
            data_id: topic.data_id,
            #[cfg(feature = "safety-e2e")]
            companion: topic
                .companion_data_id
                .map(|id| CompanionState::new(topic, id)),
            next_expected_seq: core::cell::Cell::new(0),
            msg_lost_total: core::cell::Cell::new(0),
            msg_lost_cb: core::cell::Cell::new(None),
            pending_too_small: core::cell::Cell::new(false),
            refused_len: core::cell::Cell::new(None),
            // nros-qos-honours: LIFESPAN — `take_serialized` drops a sample
            // whose attachment timestamp is older than `now - lifespan_ms`
            // instead of delivering it.
            lifespan_ms: qos.lifespan_ms,
            // nros-qos-honours: DEADLINE — `check_deadline_and_fire` fires
            // `RequestedDeadlineMissed` when no sample arrives in the window.
            deadline_ms: qos.deadline_ms,
            last_msg_at_ms: core::cell::Cell::new(now),
            last_deadline_fire_ms: core::cell::Cell::new(now),
            deadline_total: core::cell::Cell::new(0),
            deadline_cb: core::cell::Cell::new(None),
            #[cfg(not(feature = "platform-bare-metal"))]
            liveliness_cb: core::cell::Cell::new(None),
            #[cfg(not(feature = "platform-bare-metal"))]
            liveliness_keyexpr,
            #[cfg(not(feature = "platform-bare-metal"))]
            liveliness_poll: core::cell::Cell::new(LivelinessPoll::IDLE),
            #[cfg(not(feature = "platform-bare-metal"))]
            context: context as *const Context,
            matched: super::matched::MatchWatch::new(context.handle(), topic, false),
            _phantom: PhantomData,
            granted_qos: *qos,
        })
    }

    pub(super) fn set_liveliness(&mut self, liveliness: Option<super::LivelinessToken>) {
        self._liveliness = liveliness;
    }

    /// Phase 108.C.zenoh.4 — liveliness poll loop. Polls `zpico`'s
    /// one-shot `liveliness_get_*` API on a coarse cadence (default
    /// 1s, halved when QoS sets `liveliness_lease_ms`) and fires
    /// `LivelinessChanged` on alive-state transitions. Single-slot
    /// alive (any matching publisher) — DDS's per-publisher
    /// alive_count is approximated to {0, 1}; ROS 2 apps that only
    /// care about "any publisher present" get correct semantics, apps
    /// counting individual publishers see one entry. Exact per-pub
    /// counting needs a long-lived `z_liveliness_declare_subscriber`
    /// shim, which is the next sub-phase if requested.
    fn check_liveliness_and_fire(&self) {
        // Bare metal polls no liveliness: the function body is empty there.
        #[cfg(not(feature = "platform-bare-metal"))]
        {
            if self.liveliness_cb.get().is_none() {
                return; // No callback registered → don't burn cycles polling.
            }
            // SAFETY: see `context` field doc.
            let context: &Context = unsafe { &*self.context };
            let now = now_ms();
            let mut state = self.liveliness_poll.get();

            // 1. If a query is in flight, poll it; on completion record
            //    the new alive state and clear the handle.
            //
            // Phase 108.C.zenoh.4-followup — read `liveliness_get_count`
            // BEFORE `liveliness_get_check` because the latter releases the
            // slot on terminal result.
            if state.handle >= 0 {
                let count = context.liveliness_get_count(state.handle).unwrap_or(0);
                match context.liveliness_get_check(state.handle) {
                    Ok(true) => {
                        // At least one matching token responded; `count` is
                        // the exact reply count.
                        self.handle_count_transition(count.max(1) as u16, &mut state);
                    }
                    Ok(false) => {
                        // Still waiting; keep handle for next poll.
                    }
                    Err(_) => {
                        // Timeout (no matching publisher) or error → 0 alive.
                        self.handle_count_transition(0, &mut state);
                    }
                }
            }

            // 2. If idle and the cadence has elapsed, start a fresh query.
            if state.handle < 0 {
                let interval = self.liveliness_poll_interval_ms();
                if now >= state.started_at_ms.saturating_add(interval) {
                    // Liveliness keyexpr must be null-terminated for the
                    // C bridge.
                    let mut nul = heapless::Vec::<u8, 257>::new();
                    let _ = nul.extend_from_slice(self.liveliness_keyexpr.as_bytes());
                    let _ = nul.push(0);
                    if let Ok(handle) =
                        context.liveliness_get_start(nul.as_slice(), LIVELINESS_POLL_TIMEOUT_MS)
                    {
                        state.handle = handle;
                        state.started_at_ms = now;
                    }
                }
            }

            self.liveliness_poll.set(state);
        }
    }

    /// Phase 108.C.zenoh.4-followup — fire `LivelinessChanged` with
    /// the actual delta between the previous and new alive count.
    /// `new_count` is the number of unique publishers that responded
    /// to the most recent wildcard liveliness query.
    #[cfg(not(feature = "platform-bare-metal"))]
    fn handle_count_transition(&self, new_count: u16, state: &mut LivelinessPoll) {
        // Always clear the handle on terminal result.
        state.handle = -1;
        let prev = state.alive_count;
        if new_count == prev {
            // No transition — also keep last_alive in sync for any
            // legacy field dependents.
            state.last_alive = new_count > 0;
            return;
        }
        let (alive_count_change, not_alive_count_change) = if new_count > prev {
            ((new_count - prev) as i16, 0i16)
        } else {
            (-((prev - new_count) as i16), (prev - new_count) as i16)
        };
        state.alive_count = new_count;
        state.last_alive = new_count > 0;
        if let Some(reg) = self.liveliness_cb.get() {
            let status = nros_rmw::LivelinessChangedStatus {
                alive_count: new_count,
                not_alive_count: 0,
                alive_count_change,
                not_alive_count_change,
            };
            // SAFETY: cb is `unsafe extern "C" fn`; user_ctx outlives
            // entity per Phase 108.A.7.
            unsafe {
                (reg.cb)(
                    nros_rmw::EventKind::LivelinessChanged,
                    &status as *const _ as *const core::ffi::c_void,
                    reg.user_ctx,
                );
            }
        }
    }

    #[cfg(not(feature = "platform-bare-metal"))]
    fn liveliness_poll_interval_ms(&self) -> u64 {
        // Half the lease so we observe ≥ 2 probes per lease window.
        // 0 (no lease set) → default 1s.
        // Any backend that fires this code path also has a working
        // platform clock so non-zero `now` is guaranteed.
        // We don't propagate the QoS field through to here yet (would
        // need another `Cell<u32>` field); use the default for now.
        LIVELINESS_POLL_DEFAULT_MS
    }

    /// Phase 108.C.zenoh.3 — read the publisher-supplied timestamp
    /// out of the most recent attachment. Returns `0` if no attachment
    /// is present. Called from `take_serialized` to enforce LIFESPAN.
    fn attachment_timestamp_ms(&self) -> u64 {
        let buffer = self.buf.get();
        // Inspect the head ring slot — the message `take_serialized` is
        // about to deliver. Empty ring → no timestamp.
        let Some(slot) = buffer.peek_head_slot() else {
            return 0;
        };
        let attachment_len = buffer.ring_att_len[slot];
        if attachment_len < RMW_ATTACHMENT_SIZE {
            return 0;
        }
        let att = &buffer.ring_att[slot];
        // Bytes 8..16 are the i64 timestamp (LE) per
        // ZenohPublisher::serialize_attachment. Convert ns → ms.
        let ts_ns = i64::from_le_bytes([
            att[8], att[9], att[10], att[11], att[12], att[13], att[14], att[15],
        ]);
        if ts_ns <= 0 {
            0
        } else {
            (ts_ns as u64) / 1_000_000
        }
    }

    /// Phase 108.C.zenoh.2 — fire the registered `RequestedDeadlineMissed`
    /// callback when the gap since the last successful receive exceeds
    /// `deadline_ms`. Called from `has_data` / `take_serialized` so deadline
    /// is checked on every spin cycle that touches this subscriber.
    /// Rate-limited: at most one fire per deadline period.
    /// Issue 2060 — every status event this subscription POLLS, in one
    /// place, so each poll point (`has_data`, `take_serialized`) drives the
    /// same set. Each check is inert (an early return) without a registered
    /// callback and rate-limits itself, so calling this on every pass is a
    /// few clock reads.
    ///
    /// - DEADLINE (phase 108.C.zenoh.2): one clock read and a compare.
    /// - LIVELINESS (phase 108.C.zenoh.4): its own time-gated query loop.
    /// - MATCHED / INCOMPATIBLE TYPE (issue 1972): a graph walk at most every
    ///   `MATCH_POLL_INTERVAL_MS`.
    ///
    /// `MessageLost` is not here on purpose: it is a property of a sample
    /// (a sequence gap), so it fires from the take that copies one.
    fn poll_status_events(&self) {
        self.check_deadline_and_fire();
        self.check_liveliness_and_fire();
        self.matched.poll(now_ms());
    }

    fn check_deadline_and_fire(&self) {
        if self.deadline_ms == 0 {
            return;
        }
        let now = now_ms();
        let last = self.last_msg_at_ms.get();
        if now < last.saturating_add(self.deadline_ms as u64) {
            return; // Within deadline.
        }
        let last_fire = self.last_deadline_fire_ms.get();
        if now < last_fire.saturating_add(self.deadline_ms as u64) {
            return; // Already fired this deadline period.
        }
        self.last_deadline_fire_ms.set(now);
        let total = self.deadline_total.get().saturating_add(1);
        self.deadline_total.set(total);
        if let Some(reg) = self.deadline_cb.get() {
            let status = nros_rmw::CountStatus {
                total_count: total,
                total_count_change: 1,
            };
            // SAFETY: cb is `unsafe extern "C" fn`; user_ctx outlives
            // entity per Phase 108.A.7's per-entity event registry.
            unsafe {
                (reg.cb)(
                    nros_rmw::EventKind::RequestedDeadlineMissed,
                    &status as *const _ as *const core::ffi::c_void,
                    reg.user_ctx,
                );
            }
        }
    }

    /// Phase 108.C.zenoh.5 — peek the just-received attachment for a
    /// sequence number, detect gaps against `next_expected_seq`, and
    /// fire the registered `MessageLost` callback if any are dropped.
    /// Called from `take_serialized` AFTER the payload is copied so the
    /// status-event delivery is observable to the user as a side-
    /// effect of receive (matching dust-DDS sample-lost semantics).
    fn check_msg_lost_and_fire(&self) {
        let buffer = self.buf.get();
        // Inspect the head ring slot — the message just copied out by
        // `take_serialized`, not yet consumed.
        let Some(slot) = buffer.peek_head_slot() else {
            return;
        };
        let attachment_len = buffer.ring_att_len[slot];
        if attachment_len < RMW_ATTACHMENT_SIZE {
            return; // No attachment, no seq → can't detect gaps.
        }
        let att = &buffer.ring_att[slot];
        let seq = i64::from_le_bytes([
            att[0], att[1], att[2], att[3], att[4], att[5], att[6], att[7],
        ]);
        let expected = self.next_expected_seq.get();
        // First message: synchronise w/o reporting; expected stays 0
        // until we see a real seq, then we set expected = seq + 1.
        let gap = if expected == 0 {
            0
        } else if seq > expected {
            (seq - expected) as u64
        } else {
            // Out-of-order or duplicate — treat as zero loss.
            0
        };
        self.next_expected_seq.set(seq.saturating_add(1));
        if gap == 0 {
            return;
        }
        let delta = u32::try_from(gap).unwrap_or(u32::MAX);
        let total = self.msg_lost_total.get().saturating_add(delta);
        self.msg_lost_total.set(total);
        if let Some(reg) = self.msg_lost_cb.get() {
            let status = nros_rmw::CountStatus {
                total_count: total,
                total_count_change: delta,
            };
            // SAFETY: cb is `unsafe extern "C" fn` matching
            // EventCallback; user_ctx outlives this call (entity owns
            // the Box backing it; freed in nros-node's per-entity
            // event-registry on Drop).
            unsafe {
                (reg.cb)(
                    nros_rmw::EventKind::MessageLost,
                    &status as *const _ as *const core::ffi::c_void,
                    reg.user_ctx,
                );
            }
        }
    }
}

impl ZenohSubscriber {
    /// GitHub #7325 -- take the next companion frame that carries a message
    /// to hand on: its payload (the original message's CDR) moved to the
    /// front of `buf`, its length, its integrity status and its message info.
    /// A frame with no message, or one withheld from a plain subscription, is
    /// reported (GitHub #7719) and the next one is taken, so reports come in
    /// arrival order, each before the messages that arrived after it.
    /// `Ok(None)` when the ring is empty.
    #[cfg(feature = "safety-e2e")]
    fn take_companion(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, nros_rmw::IntegrityStatus, Option<MessageInfo>)>, TransportError>
    {
        loop {
            match self.take_companion_event(buf)? {
                None => return Ok(None),
                Some((nros_rmw::ValidatedTake::Message { len, status }, info)) => {
                    return Ok(Some((len, status, info)));
                }
                Some((nros_rmw::ValidatedTake::Refused(_), _)) => {}
            }
        }
    }

    /// GitHub #7383 -- take the next companion frame, whether or not it
    /// carries a message. A frame with a message to hand on is returned as
    /// [`ValidatedTake::Message`](nros_rmw::ValidatedTake::Message), its
    /// payload moved to the front of `buf`; a refused one as
    /// [`ValidatedTake::Refused`](nros_rmw::ValidatedTake::Refused). Every
    /// frame that is not valid has been reported by then (GitHub #7719). A
    /// message withheld from a plain subscription is skipped, as a plain
    /// subscription is never handed this event. `Ok(None)` when the ring is
    /// empty.
    #[cfg(feature = "safety-e2e")]
    fn take_companion_event(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(nros_rmw::ValidatedTake, Option<MessageInfo>)>, TransportError> {
        use nros_rmw::companion::Received;
        loop {
            let Some((len, info)) = self.take_with_info(buf)? else {
                return Ok(None);
            };
            let Some(state) = self.companion.as_mut() else {
                return Err(TransportError::DeserializationError);
            };
            let frame = match nros_rmw::companion::frame_in(&buf[..len]) {
                Ok(r) => r,
                Err(fault) => {
                    state.receiver.refuse(fault);
                    state.log_report(&fault);
                    return Ok(Some((nros_rmw::ValidatedTake::Refused(fault), info)));
                }
            };
            let source = info
                .as_ref()
                .map(|i| nros_rmw::pad_publisher_gid(&i.publisher_gid));
            let (off, n, status) =
                match state
                    .receiver
                    .receive(&buf[frame.clone()], source, super::wall_clock_ns())
                {
                    Received::Message(payload, status) => {
                        let off = payload.as_ptr() as usize - buf.as_ptr() as usize;
                        (off, payload.len(), status)
                    }
                    Received::Withheld(status) => {
                        state.log_report(&status);
                        continue;
                    }
                    Received::Refused(fault) => {
                        state.log_report(&fault);
                        return Ok(Some((nros_rmw::ValidatedTake::Refused(fault), info)));
                    }
                };
            if !status.is_valid() || status.publisher_changed {
                state.log_report(&status);
            }
            buf.copy_within(off..off + n, 0);
            return Ok(Some((
                nros_rmw::ValidatedTake::Message { len: n, status },
                info,
            )));
        }
    }

    // GitHub #7383.
    /// [`take_validated`](Self::take_validated), with a
    /// refused companion frame returned in arrival order rather than skipped.
    /// A subscription that is not a companion one refuses no frame.
    #[cfg(feature = "safety-e2e")]
    pub fn take_validated_event(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<nros_rmw::ValidatedTake>, TransportError> {
        if self.companion.is_some() {
            return self.take_companion_event(buf).map(|r| r.map(|(t, _)| t));
        }
        self.take_validated(buf)
            .map(|r| r.map(|(len, status)| nros_rmw::ValidatedTake::Message { len, status }))
    }

    /// Try to receive a validated message with E2E integrity status.
    ///
    /// Checks CRC-32 integrity and sequence continuity. Returns
    /// `(payload_len, IntegrityStatus)` so the caller can decide whether
    /// to trust the data.
    ///
    /// The payload bytes are written to `buf[..len]`.
    #[cfg(feature = "safety-e2e")]
    pub fn take_validated(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, nros_rmw::IntegrityStatus)>, TransportError> {
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            return self.take_companion(buf).map(|r| r.map(|(n, s, _)| (n, s)));
        }
        let buffer = self.buf.get();

        let Some(slot) = buffer.peek_head_slot() else {
            return Ok(None);
        };

        let len = buffer.ring_len[slot];
        if len > buf.len() {
            // Oversized for the caller's buffer — drop the slot so the
            // subscription isn't permanently stuck.
            refuse_oversized_head(buffer, len, &self.refused_len);
            return Err(TransportError::BufferTooSmall);
        }

        // Copy payload out of the ring slot. SPSC: the C producer
        // never touches this slot while head points at it.
        buf[..len].copy_from_slice(buffer.payload_slot(slot, len));

        let attachment_len = buffer.ring_att_len[slot];
        let att = &buffer.ring_att[slot];
        let status = validate_attachment(
            &buf[..len],
            &att[..attachment_len.min(att.len())],
            &mut self.safety_validator,
            super::wall_clock_ns(),
            self.data_id,
        );
        buffer.consume_head();

        Ok(Some((len, status)))
    }

    /// Try to receive raw data along with message info from attachment
    ///
    /// Returns `Ok(Some((len, info)))` if data is available, where:
    /// - `len` is the number of bytes written to the buffer
    /// - `info` is the parsed message info (if attachment was present)
    ///
    /// Returns `Ok(None)` if no data is available.
    pub fn take_with_info(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, Option<MessageInfo>)>, TransportError> {
        let buffer = self.buf.get();

        let Some(slot) = buffer.peek_head_slot() else {
            return Ok(None);
        };

        let len = buffer.ring_len[slot];
        if len > buf.len() {
            // Oversized for the caller's buffer — drop the slot; the
            // subscription recovers on the next message.
            refuse_oversized_head(buffer, len, &self.refused_len);
            return Err(TransportError::BufferTooSmall);
        }

        buf[..len].copy_from_slice(buffer.payload_slot(slot, len));

        let message_info = buffer.slot_info(slot);

        buffer.consume_head();

        Ok(Some((len, message_info)))
    }
}

impl Subscription for ZenohSubscriber {
    type Error = TransportError;

    fn register_waker(&self, waker: &core::task::Waker) -> bool {
        self.buf.get().waker.register(waker);
        true
    }

    fn take_serialized(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            // GitHub #7325 -- the companion frame's payload; the integrity
            // status has no carrier on this path (a frame with no message is
            // still refused and reported).
            return self.take_companion(buf).map(|r| r.map(|(n, _, _)| n));
        }
        // Issue 0971 — report a drain that stopped on an oversized message
        // before taking anything. Cyclone clears its flag in BOTH take entry
        // points (`subscriber.cpp:226` and `:296`) for the same reason: the
        // caller that next asks this subscriber for data is the one owed the
        // explanation, and it may well ask through the single take rather than
        // another batch.
        if self.pending_too_small.replace(false) {
            return Err(TransportError::BufferTooSmall);
        }
        let buffer = self.buf.get();

        // Phase 108.C.zenoh.2 — check deadline expiry on every poll
        // (whether or not data is ready). Rate-limited internally.
        // Issue 2060 — and every other status event this subscription polls:
        // a caller that only takes (a poll-road subscription) is owed its
        // matched and liveliness changes as much as its deadline.
        self.poll_status_events();

        let Some(slot) = buffer.peek_head_slot() else {
            return Ok(None);
        };

        let len = buffer.ring_len[slot];
        if len > buf.len() {
            // Oversized for the caller's buffer — drop the slot; the
            // subscription recovers on the next message.
            refuse_oversized_head(buffer, len, &self.refused_len);
            return Err(TransportError::BufferTooSmall);
        }

        // Phase 108.C.zenoh.3 — LIFESPAN check. If the sample's
        // attachment timestamp is older than `now - lifespan_ms`, drop
        // it. The dropped sample counts as a missed delivery from the
        // subscriber's POV, but we don't fire MessageLost here —
        // lifespan-expired samples aren't "lost in transit", they
        // arrived but were filtered.
        if self.lifespan_ms != 0 {
            let ts = self.attachment_timestamp_ms();
            if ts != 0 {
                let now = now_ms();
                if now > ts.saturating_add(self.lifespan_ms as u64) {
                    buffer.consume_head();
                    return Ok(None);
                }
            }
        }

        // Copy data out of the ring slot. SPSC: the C producer never
        // touches this slot while head points at it.
        buf[..len].copy_from_slice(buffer.payload_slot(slot, len));

        // Phase 108.C.zenoh.5 — detect publisher seq gap before
        // advancing head so the attachment is still valid.
        self.check_msg_lost_and_fire();
        // Phase 108.C.zenoh.2 — successful receive resets deadline.
        self.last_msg_at_ms.set(now_ms());

        buffer.consume_head();

        Ok(Some(len))
    }

    fn refused_sample_len(&self) -> Option<usize> {
        self.refused_len.get()
    }

    fn has_data(&self) -> bool {
        // The executor's readiness scan is this backend's status-event poll
        // point. Issue 2060 — for an attributed subscription it asks only
        // after an arrival UNLESS a status callback is registered, in which
        // case it asks every pass (`Executor::entity_status_polled`); that is
        // what lets an event about nothing arriving be observed at all.
        self.poll_status_events();
        self.buf.get().has_data()
    }

    fn supports_event(&self, kind: nros_rmw::EventKind) -> bool {
        // Phase 108.C.zenoh — MessageLost via attachment seq gap (.5),
        // RequestedDeadlineMissed via clock-based poll (.2),
        // LivelinessChanged surface only (.4) — global liveliness-
        // subscriber bridge fires it from a session-side
        // z_liveliness_declare_subscriber callback. LIFESPAN is a
        // filter, not an event, so no event kind for it.
        //
        // Issue 1978 — the kind list lives in `shim::events`, shared with the
        // backend-level `event_type_is_supported`.
        super::events::subscription_event_supported(kind)
    }

    unsafe fn register_event_callback(
        &mut self,
        kind: nros_rmw::EventKind,
        deadline_ms: u32,
        cb: nros_rmw::EventCallback,
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), TransportError> {
        match kind {
            nros_rmw::EventKind::MessageLost => {
                self.msg_lost_cb.set(Some(EventReg { cb, user_ctx }));
                Ok(())
            }
            nros_rmw::EventKind::RequestedDeadlineMissed => {
                // The Phase 108 doc says deadline_ms is consulted only
                // for this event kind; if QoS already declared a
                // non-zero deadline_ms at create time, prefer that.
                // Otherwise allow the registration to set/upgrade it.
                if self.deadline_ms == 0 && deadline_ms != 0 {
                    // SAFETY: lifespan_ms / deadline_ms are inherent
                    // u32 fields; we set via an interior write. No
                    // aliasing concern because Subscriber is owned by
                    // a single thread (`!Sync`).
                    let p = self as *const Self as *mut Self;
                    unsafe { (*p).deadline_ms = deadline_ms };
                }
                self.deadline_cb.set(Some(EventReg { cb, user_ctx }));
                Ok(())
            }
            nros_rmw::EventKind::LivelinessChanged => {
                #[cfg(feature = "platform-bare-metal")]
                {
                    Err(TransportError::Unsupported)
                }
                #[cfg(not(feature = "platform-bare-metal"))]
                {
                    // Slot landed; the session-side liveliness shim that
                    // routes z_liveliness_declare_subscriber callbacks to
                    // these slots is part of 108.C.zenoh.4 follow-up; for
                    // now the slot accepts registrations but never fires.
                    self.liveliness_cb.set(Some(EventReg { cb, user_ctx }));
                    Ok(())
                }
            }
            nros_rmw::EventKind::SubscriptionMatched
            | nros_rmw::EventKind::SubscriptionIncompatibleType => {
                self.matched.register(kind, cb, user_ctx)
            }
            _ => Err(TransportError::Unsupported),
        }
    }

    fn supports_process_in_place(&self) -> bool {
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            // A companion frame is unwrapped into the caller's buffer.
            return false;
        }
        true
    }

    fn process_raw_in_place(&mut self, f: impl FnOnce(&[u8])) -> Result<bool, Self::Error> {
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            let _ = f;
            return Err(TransportError::DeserializationError);
        }
        let buffer = self.buf.get();

        let Some(slot) = buffer.peek_head_slot() else {
            return Ok(false);
        };

        let len = buffer.ring_len[slot];
        // Process in-place out of the ring slot, then advance head.
        f(buffer.payload_slot(slot, len));
        buffer.consume_head();

        Ok(true)
    }

    // Phase 231 Wave 0.1 — in-place dispatch with the co-located attachment.
    // Borrows the ring slot's payload + parses its attachment into the canonical
    // `nros_core::MessageInfo` (same conversion as `take_serialized_with_info`) for
    // `f`, then advances head. Promoted from the former inherent method.
    fn process_raw_in_place_with_info(
        &mut self,
        f: impl FnOnce(&[u8], Option<nros_core::MessageInfo>),
    ) -> Result<bool, Self::Error> {
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            let _ = f;
            return Err(TransportError::DeserializationError);
        }
        let buffer = self.buf.get();

        let Some(slot) = buffer.peek_head_slot() else {
            return Ok(false);
        };

        let len = buffer.ring_len[slot];

        // Parse attachment (small: 33-38 bytes) into the core MessageInfo.
        let core_info = buffer.slot_info(slot).map(MessageInfo::to_core);

        f(buffer.payload_slot(slot, len), core_info);

        buffer.consume_head();

        Ok(true)
    }

    // Phase 124.D.3.c — native batch take. Drains up to `max_msgs`
    // queued messages out of the SPSC ring in one call, each into a
    // `per_msg_cap`-strided slot of `buf`. Returns the count actually
    // delivered.
    //
    // Issue 0971 — an oversized message (payload > per_msg_cap) STOPS the
    // drain: it is consumed, the reason is parked, and the next take on this
    // subscriber returns `BufferTooSmall`. The count already drained is still
    // returned, so the caller keeps every message it was handed and then learns
    // why the drain ended.
    //
    // This comment used to say oversized messages "are dropped individually
    // rather than erroring the whole batch — the burst-drain caller wants
    // forward progress", and the code did exactly that. Forward progress was
    // the right instinct and silence was the wrong price: the caller could not
    // distinguish "the burst ended" from "a message was destroyed". 0971
    // rejects that option by name. Parking keeps the progress and adds the
    // signal, one call later.
    fn take_sequence(
        &mut self,
        buf: &mut [u8],
        per_msg_cap: usize,
        max_msgs: usize,
        out_lens: &mut [usize],
    ) -> Result<usize, Self::Error> {
        // Issue 0971 — a previous drain stopped on a message that did not fit.
        // Report it now, before taking anything: the caller already has the
        // messages that drain delivered, and this is the call that tells it why
        // the drain ended. Cleared as it is reported, so the next call proceeds
        // normally.
        if self.pending_too_small.replace(false) {
            return Err(TransportError::BufferTooSmall);
        }
        if per_msg_cap == 0 || max_msgs == 0 {
            return Ok(0);
        }
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            let limit = max_msgs.min(out_lens.len()).min(buf.len() / per_msg_cap);
            let mut taken = 0;
            while taken < limit {
                let slot = &mut buf[taken * per_msg_cap..(taken + 1) * per_msg_cap];
                match self.take_companion(slot)? {
                    Some((n, _, _)) => {
                        out_lens[taken] = n;
                        taken += 1;
                    }
                    None => break,
                }
            }
            return Ok(taken);
        }
        let buffer = self.buf.get();
        let limit = max_msgs.min(out_lens.len());
        let need = limit
            .checked_mul(per_msg_cap)
            .ok_or(TransportError::BufferTooSmall)?;
        if buf.len() < need {
            return Err(TransportError::BufferTooSmall);
        }

        let mut count = 0;
        while count < limit {
            let Some(slot) = buffer.peek_head_slot() else {
                break;
            };
            let len = buffer.ring_len[slot];
            if len > per_msg_cap {
                // Issue 0971 — the message does not fit the caller's per-slot
                // cap. Consume it (leaving it would wedge the subscription on a
                // message nobody can ever take), PARK the reason, and STOP.
                //
                // It used to `continue`: drop it and keep draining. That is the
                // option 0971 rejects — the caller gets more messages and never
                // learns one was destroyed. Stopping matches Cyclone's batch
                // (`subscriber.cpp:341`) so the two backends now agree on the
                // count as well as the status; continuing would have made zenoh
                // deliver a different number of messages for the same burst.
                refuse_oversized_head(buffer, len, &self.refused_len);
                self.pending_too_small.set(true);
                break;
            }
            let off = count * per_msg_cap;
            buf[off..off + len].copy_from_slice(buffer.payload_slot(slot, len));
            out_lens[count] = len;
            buffer.consume_head();
            count += 1;
        }
        // A successful drain resets the deadline like a single recv.
        if count > 0 {
            self.last_msg_at_ms.set(now_ms());
        }
        Ok(count)
    }

    fn take_serialized_with_info(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, Option<nros_core::MessageInfo>)>, Self::Error> {
        #[cfg(feature = "safety-e2e")]
        if self.companion.is_some() {
            return self
                .take_companion(buf)
                .map(|r| r.map(|(n, _, info)| (n, info.map(MessageInfo::to_core))));
        }
        // Delegate to the inherent method which parses the zenoh attachment
        match self.take_with_info(buf)? {
            Some((len, zenoh_info)) => {
                let core_info = zenoh_info.map(MessageInfo::to_core);
                Ok(Some((len, core_info)))
            }
            None => Ok(None),
        }
    }

    #[cfg(feature = "safety-e2e")]
    fn take_validated(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<(usize, nros_rmw::IntegrityStatus)>, Self::Error> {
        // Delegate to the inherent safety validation method
        ZenohSubscriber::take_validated(self, buf)
    }

    #[cfg(feature = "safety-e2e")]
    fn take_validated_event(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<nros_rmw::ValidatedTake>, Self::Error> {
        ZenohSubscriber::take_validated_event(self, buf)
    }

    fn deserialization_error(&self) -> Self::Error {
        TransportError::DeserializationError
    }

    /// What this backend GRANTED — see `ZenohPublisher::actual_qos`. The depth
    /// here is the subscriber ring, which is the clamp a caller is most likely
    /// to be surprised by.
    fn actual_qos(&self) -> nros_rmw::QoSProfile {
        self.granted_qos
    }
}

// ============================================================================
// Phase 99.F — ZenohSubscriber SlotBorrowing (zero-copy receive)
// ============================================================================

#[cfg(feature = "lending")]
mod borrowing {
    use super::*;

    /// Backend-lent read-only view into the subscriber's static receive
    /// buffer. Borrows the head ring slot's payload
    /// for the lifetime of the view. The SPSC discipline guarantees
    /// the C producer never writes the slot `ring_head` points at, so
    /// no explicit lock is needed; `Drop` advances `ring_head`
    /// (consume-on-borrow semantics, matching `take_serialized`).
    pub struct ZenohView<'a> {
        bytes: &'a [u8],
        buffer: &'a SubscriberBuffer,
    }

    impl<'a> AsRef<[u8]> for ZenohView<'a> {
        fn as_ref(&self) -> &[u8] {
            self.bytes
        }
    }

    impl<'a> Drop for ZenohView<'a> {
        fn drop(&mut self) {
            // Advance the consumer counter so the borrowed slot is
            // released back to the C producer.
            self.buffer.consume_head();
        }
    }

    impl nros_rmw::SlotBorrowing for ZenohSubscriber {
        type View<'a>
            = ZenohView<'a>
        where
            Self: 'a;

        fn try_borrow(&mut self) -> Result<Option<Self::View<'_>>, TransportError> {
            // SubscriberBufferRef::get() returns a &SubscriberBuffer whose
            // backing storage is 'static (lives in SUBSCRIBER_BUFFERS).
            // Re-tie that 'static reference to the lifetime of `&mut self`
            // by wrapping it in ZenohView (whose `'_` is implicit on
            // `Self::View<'_>` and bound by `Self: 'a` in the trait def).
            let buffer = self.buf.get();

            let Some(slot) = buffer.peek_head_slot() else {
                return Ok(None);
            };
            let len = buffer.ring_len[slot];

            // SAFETY: SPSC — the C producer never writes the head slot
            // while `ring_head` points at it (its full-check stops it
            // from lapping the consumer). The borrow is valid until
            // ZenohView::drop advances `ring_head`.
            let bytes = buffer.payload_slot(slot, len);

            Ok(Some(ZenohView { bytes, buffer }))
        }
    }
}

#[cfg(feature = "lending")]
pub use borrowing::ZenohView;

/// Judge one received sample from its RMW attachment: the sequence number
/// and source timestamp (bytes 0..16), the publisher GID (17..33, when byte
/// 16 says 16), and the CRC-32 that follows the 33 RMW bytes when the
/// sender has `safety-e2e`. `now_ns` is the receiver's wall clock (0 when it
/// has none), which the source timestamp is aged against.
///
/// The one parser for both `take_validated` and the unit tests, so the tests
/// exercise the code that runs.
#[cfg(feature = "safety-e2e")]
pub(super) fn validate_attachment(
    payload: &[u8],
    attachment: &[u8],
    validator: &mut nros_rmw::SafetyValidator,
    now_ns: i64,
    data_id: u16,
) -> nros_rmw::IntegrityStatus {
    use super::{RMW_ATTACHMENT_SIZE, RMW_GID_SIZE};

    if attachment.len() < RMW_ATTACHMENT_SIZE {
        return validator.validate_frame(None, 0, None, None);
    }
    let le8 = |at: usize| {
        let mut b = [0u8; 8];
        b.copy_from_slice(&attachment[at..at + 8]);
        i64::from_le_bytes(b)
    };
    let message_seq = le8(0);
    let stamp_ns = le8(8);
    // The sender's GID, so a restarted publisher (a new GID whose sequence
    // starts again) re-baselines instead of reading as a duplicate forever.
    let publisher = (usize::from(attachment[16]) == RMW_GID_SIZE).then(|| {
        let mut gid = [0u8; RMW_GID_SIZE];
        gid.copy_from_slice(&attachment[17..17 + RMW_GID_SIZE]);
        nros_rmw::pad_publisher_gid(&gid)
    });
    let crc_valid = super::safety_tail_verdict(attachment, payload, data_id);
    validator.validate_stamped(publisher.as_ref(), message_seq, crc_valid, stamp_ns, now_ns)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
pub(super) mod tests {
    extern crate alloc;
    // The slot test locks (`reset_subscriber_buffer`); a host test binary
    // always has libstd.
    extern crate std;
    use super::*;
    use nros_rmw::TransportError;

    // --- Subscription buffer helpers ---

    /// Phase 124.D.3.c — produce into a ring as the C shim does. Since
    /// issue 1979 this IS the C producer (`zpico_ring_push_bytes`), full-ring
    /// policy included, rather than a Rust copy of it. An empty or oversized
    /// payload is dropped, as the C `sample_handler` ring branch drops it.
    pub(in crate::shim) fn simulate_subscription_callback(slot: usize, payload: &[u8]) {
        let mut buf_ref = SubscriberBufferRef::new(slot);
        let buffer = buf_ref.get_mut();

        // Phase 231 (RFC-0038) — these test buffers don't go through
        // `ZenohSubscriber::new`, so wire a small-class payload block (same
        // index) into the descriptor the first time, mirroring `init_ring_desc`.
        if buffer.ring_desc.payload_base.is_null() {
            let base = unsafe { (&raw mut SMALL_PAYLOADS[slot]) as *mut u8 };
            buffer.init_ring_desc(base, SUBSCRIBER_BUFFER_SIZE);
        }

        let desc: *mut zpico_ring_desc_t = &mut buffer.ring_desc;
        // Safety: `desc` was initialised above and points into this buffer;
        // the C side rejects an empty or oversized payload without writing.
        let _ = unsafe { zpico_sys::zpico_ring_push_bytes(desc, payload.as_ptr(), payload.len()) };
    }

    /// `simulate_subscription_callback` with an attachment, through the C
    /// producer's attachment rule (`zpico_ring_push_sample_bytes`).
    pub(in crate::shim) fn simulate_subscription_with_attachment(
        slot: usize,
        payload: &[u8],
        attachment: &[u8],
    ) {
        let mut buf_ref = SubscriberBufferRef::new(slot);
        let buffer = buf_ref.get_mut();
        if buffer.ring_desc.payload_base.is_null() {
            let base = unsafe { (&raw mut SMALL_PAYLOADS[slot]) as *mut u8 };
            buffer.init_ring_desc(base, SUBSCRIBER_BUFFER_SIZE);
        }
        let desc: *mut zpico_ring_desc_t = &mut buffer.ring_desc;
        // Safety: as in `simulate_subscription_callback`; the attachment is
        // read for `attachment.len()` bytes and never written.
        let _ = unsafe {
            zpico_sys::zpico_ring_push_sample_bytes(
                desc,
                payload.as_ptr(),
                payload.len(),
                attachment.as_ptr(),
                attachment.len(),
            )
        };
    }

    /// Reset a subscriber ring to the empty state.
    ///
    /// Returns the slot's TEST LOCK, which the caller holds for the rest of
    /// the test (`let _slot = reset_subscriber_buffer(slot);`). The tests
    /// address the process-wide ring slots by number and several share one,
    /// so two of them in parallel threads (plain `cargo test`) cleared and
    /// filled each other's ring. nextest runs each test in its own process,
    /// which is why the gates never saw it.
    pub(in crate::shim) fn reset_subscriber_buffer(
        slot: usize,
    ) -> crate::shim::test_slots::SlotGuard {
        static SLOT_LOCKS: crate::shim::test_slots::SlotLocks<ZPICO_MAX_SUBSCRIBERS> =
            crate::shim::test_slots::SlotLocks::new("subscriber");
        let guard = SLOT_LOCKS.hold(slot);
        clear_subscriber_ring(slot);
        guard
    }

    /// Empty a slot's ring without taking its lock: for a test that already
    /// holds the slot and needs it empty again.
    pub(in crate::shim) fn clear_subscriber_ring(slot: usize) {
        let mut buf_ref = SubscriberBufferRef::new(slot);
        let buffer = buf_ref.get_mut();
        buffer.ring_head.store(0, Ordering::Release);
        buffer.ring_tail.store(0, Ordering::Release);
        buffer.ring_claimed.store(0, Ordering::Release);
        buffer.ring_full_drops.store(0, Ordering::Release);
        buffer.size_refusal_reported.store(false, Ordering::Relaxed);
        buffer.ring_drops_at_start.store(0, Ordering::Relaxed);
    }

    /// Try to receive one message from a subscriber ring slot.
    /// Replicates `take_serialized` logic for testing without a zenoh session.
    pub(in crate::shim) fn take_subscription(
        slot: usize,
        recv_buf: &mut [u8],
    ) -> Result<Option<usize>, TransportError> {
        take_subscription_recording(slot, recv_buf, &core::cell::Cell::new(None))
    }

    /// `take_subscription`, with the refused-size cell a `ZenohSubscriber`
    /// carries, so a test can read what the refusal recorded.
    pub(in crate::shim) fn take_subscription_recording(
        slot: usize,
        recv_buf: &mut [u8],
        refused: &core::cell::Cell<Option<usize>>,
    ) -> Result<Option<usize>, TransportError> {
        let buf_ref = SubscriberBufferRef::new(slot);
        let buffer = buf_ref.get();

        let Some(s) = buffer.peek_head_slot() else {
            return Ok(None);
        };
        let len = buffer.ring_len[s];
        if len > recv_buf.len() {
            refuse_oversized_head(buffer, len, refused);
            return Err(TransportError::BufferTooSmall);
        }
        recv_buf[..len].copy_from_slice(buffer.payload_slot(s, len));
        buffer.consume_head();
        Ok(Some(len))
    }

    /// Process subscription data in-place (mirrors `process_raw_in_place` logic).
    fn process_in_place_subscription(
        slot: usize,
    ) -> Result<Option<alloc::vec::Vec<u8>>, TransportError> {
        let buf_ref = SubscriberBufferRef::new(slot);
        let buffer = buf_ref.get();

        let Some(s) = buffer.peek_head_slot() else {
            return Ok(None);
        };
        let len = buffer.ring_len[s];
        let data = buffer.payload_slot(s, len).to_vec();
        buffer.consume_head();
        Ok(Some(data))
    }

    // ========================================================================
    // 37.1a: Subscription buffer state machine tests
    // ========================================================================

    #[test]
    fn sub_buf_idle_poll() {
        let slot = 0;
        let _slot = reset_subscriber_buffer(slot);

        let mut buf = [0u8; 1024];
        let result = take_subscription(slot, &mut buf);
        assert!(matches!(result, Ok(None)));

        // Ring empty.
        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(!buffer.has_data());
    }

    #[test]
    fn sub_buf_normal_delivery() {
        let slot = 1;
        let _slot = reset_subscriber_buffer(slot);

        let payload = [0x42u8; 100];
        simulate_subscription_callback(slot, &payload);

        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(buffer.has_data());

        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(100))));
        assert_eq!(&recv_buf[..100], &payload);

        assert!(!buffer.has_data());
    }

    /// Issue 0841 — every block handed out must be able to hold the hint that
    /// was routed into it.
    ///
    /// The pre-existing routing test probes `SUBSCRIBER_SIZE_THRESHOLD + 1`,
    /// one byte ABOVE the threshold, so it never visits the window where the
    /// two independent knobs disagree — at the shipped defaults, hints of
    /// 1025..=2048 took a 1024-byte block. This asserts the property directly
    /// instead of the threshold's arithmetic, so it stays meaningful whatever a
    /// consumer sets the knobs to.
    #[test]
    fn a_routed_block_always_fits_its_hint() {
        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();

        // One byte past what the small block can hold — inside the old gap
        // whenever the threshold exceeds the block size.
        //
        // Phase 403 W4 — the property is "a block that is handed out fits its
        // hint", and REFUSING is the other way to satisfy it. That is not a
        // weakening: it is the same rule, and it is the only answer available
        // once `MAX_LARGE_SUBSCRIBERS = 0` makes an image with no large class
        // legal. Demanding a block here would have made this test assert the
        // arithmetic it was written to stop asserting.
        let hint = SUBSCRIBER_BUFFER_SIZE + 1;
        if let Some((_b, stride)) = alloc_payload_block(hint) {
            assert!(
                stride >= hint,
                "hint {hint} was routed to a {stride}-byte block: the sample cannot \
                 fit, and the drop happens at the transport where no build assertion \
                 can see it"
            );
        } else {
            assert!(
                hint > LARGEST_PAYLOAD_CLASS,
                "hint {hint} was refused while a {LARGEST_PAYLOAD_CLASS}-byte class \
                 could have held it: refusal is only correct when no class fits"
            );
        }

        // And the boundary itself still takes the cheap class.
        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();
        let (_b, stride) = alloc_payload_block(SMALL_CLASS_CEILING).expect("small alloc");
        assert_eq!(
            stride, SUBSCRIBER_BUFFER_SIZE,
            "a hint exactly at the ceiling must stay in the small class — \
             rounding it up would double every subscriber's cost"
        );
    }

    /// GitHub #6990 -- the large-message probe's geometry: the small block
    /// raised far past the large one (4195328 B against 16384 B, threshold
    /// 2048). A hint between the two must go to the small block that holds it,
    /// not to the 16 KiB large block, which lost every sample with no error.
    #[test]
    fn a_hint_between_a_small_large_block_and_a_smaller_large_one_routes_small() {
        let (ceiling, small, large, count) = (2048, 4_195_328, 16_384, 2);
        let route = |hint| route_payload_class(hint, ceiling, small, large, count);
        assert_eq!(route(1024), PayloadRoute::Small, "within the ceiling");
        assert_eq!(route(16_384), PayloadRoute::Large, "fits the large block");
        assert_eq!(route(20 << 10), PayloadRoute::Small, "probe 16k case");
        assert_eq!(route(68 << 10), PayloadRoute::Small, "probe 64k case");
        assert_eq!(
            route((1 << 20) + 4096),
            PayloadRoute::Small,
            "probe 1m case"
        );
        assert_eq!(route(small), PayloadRoute::Small, "exactly the small block");
        assert_eq!(route(small + 1), PayloadRoute::Refuse, "no block holds it");
    }

    /// The usual geometry (large block bigger than small) routes as before:
    /// small up to the ceiling, large up to its block, refused above it, and
    /// refused past the ceiling when the image declares no large blocks.
    #[test]
    fn the_usual_geometry_routes_as_it_did() {
        let route = |hint, count| route_payload_class(hint, 1024, 1024, 16_384, count);
        assert_eq!(route(1024, 2), PayloadRoute::Small);
        assert_eq!(route(1025, 2), PayloadRoute::Large);
        assert_eq!(route(16_384, 2), PayloadRoute::Large);
        assert_eq!(route(16_385, 2), PayloadRoute::Refuse);
        assert_eq!(
            route(1025, 0),
            PayloadRoute::Refuse,
            "no large class declared"
        );
    }

    /// The property behind both: a routed hint always fits its block, and a
    /// refusal happens only when no block holds it. Checked over both
    /// geometries and every hint around each boundary.
    #[test]
    fn a_route_always_names_a_block_that_holds_the_hint_or_refuses_only_when_none_does() {
        let shapes: [(usize, usize, usize, usize); 4] = [
            (2048, 4_195_328, 16_384, 2),
            (2048, 1024, 16_384, 2),
            (1024, 8192, 4096, 1),
            (2048, 4096, 16_384, 0),
        ];
        for (ceiling, small, large, count) in shapes {
            let marks = [ceiling, small, large, 1];
            for m in marks {
                for hint in m.saturating_sub(2)..=m + 2 {
                    let fits_small = hint <= small;
                    let fits_large = count > 0 && hint <= large;
                    match route_payload_class(hint, ceiling, small, large, count) {
                        PayloadRoute::Small => assert!(
                            fits_small,
                            "{hint} routed to a {small}-byte small block ({ceiling}/{small}/{large}/{count})"
                        ),
                        PayloadRoute::Large => assert!(
                            fits_large,
                            "{hint} routed to a {large}-byte large block ({ceiling}/{small}/{large}/{count})"
                        ),
                        PayloadRoute::Refuse => assert!(
                            !fits_small && !fits_large,
                            "{hint} refused though a block holds it ({ceiling}/{small}/{large}/{count})"
                        ),
                    }
                }
            }
        }
    }

    /// Phase 403 W4 — a hint no size class in this image can hold is REFUSED,
    /// not routed to the biggest class and quietly under-served.
    ///
    /// This is the top end of issue 0841. That issue's fix stopped a hint the
    /// SMALL block could not hold from being small-classed; the same hint one
    /// class up — larger than `SUBSCRIBER_LARGE_SIZE` — still got a large block
    /// too small for it, and the drop happened at the transport where nothing
    /// could see it. Asserted as the property (`stride >= hint` for every block
    /// handed out) rather than as the arithmetic, so it survives any knob
    /// setting, including `MAX_LARGE_SUBSCRIBERS = 0`.
    #[test]
    fn a_hint_no_class_can_hold_is_refused() {
        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();

        assert!(
            alloc_payload_block(LARGEST_PAYLOAD_CLASS + 1).is_none(),
            "a hint of {} bytes exceeds every class ({LARGEST_PAYLOAD_CLASS} is the \
             largest) and must fail create_subscription, not be served a block \
             that cannot hold it",
            LARGEST_PAYLOAD_CLASS + 1
        );

        // The boundary itself is still served, and by a block that fits it.
        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();
        let (_b, stride) = alloc_payload_block(LARGEST_PAYLOAD_CLASS)
            .expect("the largest class serves its own size");
        assert!(stride >= LARGEST_PAYLOAD_CLASS);

        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();
    }

    // Phase 231 Wave 3 (RFC-0038) — size-class routing + exhaustion.
    #[test]
    fn wave3_size_class_routing_and_exhaustion() {
        // The allocators are process-global statics; reset so the assertions are
        // deterministic (no real ZenohSubscriber is created in lib tests).
        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();

        // A small hint routes to the small class (small slot stride).
        let (_b, stride) = alloc_payload_block(64).expect("small alloc");
        assert_eq!(
            stride, SUBSCRIBER_BUFFER_SIZE,
            "hint <= threshold routes to the small class"
        );

        // A hint above the threshold routes to the large class. Phase 403 W4 —
        // guarded, because `MAX_LARGE_SUBSCRIBERS = 0` is now a legal thing for
        // an image to declare, and there the large class does not exist at all.
        // The refusal that replaces it is `a_hint_no_class_can_hold_is_refused`.
        if MAX_LARGE_SUBSCRIBERS > 0 {
            let (_b, stride) =
                alloc_payload_block(SUBSCRIBER_SIZE_THRESHOLD + 1).expect("large alloc");
            assert_eq!(
                stride, SUBSCRIBER_LARGE_SIZE,
                "hint > threshold routes to the large class"
            );
        }

        // The large class exhausts at MAX_LARGE_SUBSCRIBERS, then returns None
        // (the caller surfaces SubscriberCreationFailed rather than over-allocate).
        NEXT_LARGE_PAYLOAD.reset_all();
        for _ in 0..MAX_LARGE_SUBSCRIBERS {
            assert!(alloc_payload_block(SUBSCRIBER_LARGE_SIZE).is_some());
        }
        assert!(
            alloc_payload_block(SUBSCRIBER_LARGE_SIZE).is_none(),
            "large class is bounded by MAX_LARGE_SUBSCRIBERS"
        );
        // Leave the allocators reset for any sibling test.
        NEXT_SMALL_PAYLOAD.reset_all();
        NEXT_LARGE_PAYLOAD.reset_all();
    }

    // Phase 231 Wave 3 — per-subscriber isolation: each subscriber owns its ring
    // (separate meta + payload block), so one subscriber's traffic never touches
    // another's buffer (stronger than the shared-pool depth budget).
    #[test]
    fn wave3_per_sub_isolation() {
        let (a, b) = (5, 6);
        // Ascending slot order, as every test that takes two locks does.
        let _slot_a = reset_subscriber_buffer(a);
        let _slot_b = reset_subscriber_buffer(b);

        simulate_subscription_callback(a, &[0xAAu8; 50]);

        assert!(
            SubscriberBufferRef::new(a).get().has_data(),
            "the pushed-to subscriber has data"
        );
        assert!(
            !SubscriberBufferRef::new(b).get().has_data(),
            "a sibling subscriber is unaffected by the other's traffic"
        );
    }

    #[test]
    fn sub_buf_max_payload() {
        let slot = 2;
        let _slot = reset_subscriber_buffer(slot);

        // Exactly SUBSCRIBER_BUFFER_SIZE = max slot capacity.
        let payload = [0xFFu8; SUBSCRIBER_BUFFER_SIZE];
        simulate_subscription_callback(slot, &payload);

        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(buffer.has_data());

        let mut recv_buf = [0u8; SUBSCRIBER_BUFFER_SIZE];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(n)) if n == SUBSCRIBER_BUFFER_SIZE));
        assert_eq!(&recv_buf, &payload);
    }

    /// #6589: the first sample too large for a subscription's slot is
    /// reported once per subscription, so the drop is not silent; later
    /// drops only count. Re-initialising the slot re-arms the report.
    #[test]
    fn sub_buf_first_size_refusal_is_reported_once() {
        let slot = 5;
        let _slot = reset_subscriber_buffer(slot);
        // Wire the slot's descriptor, as a real subscription does.
        simulate_subscription_callback(slot, b"ok");
        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(!buffer.size_refusal_reported.load(Ordering::Relaxed));
        let before = overflow_drops_total();
        let too_big = SUBSCRIBER_BUFFER_SIZE + 1;
        subscriber_notify_callback(too_big, core::ptr::null(), 0, slot as *mut _);
        assert!(buffer.size_refusal_reported.load(Ordering::Relaxed));
        subscriber_notify_callback(too_big, core::ptr::null(), 0, slot as *mut _);
        assert!(
            overflow_drops_total() >= before + 2,
            "both drops are counted"
        );
        // A sample that fits reports nothing.
        clear_subscriber_ring(slot);
        assert!(!buffer.size_refusal_reported.load(Ordering::Relaxed));
        subscriber_notify_callback(2, core::ptr::null(), 0, slot as *mut _);
        assert!(!buffer.size_refusal_reported.load(Ordering::Relaxed));
    }

    #[test]
    fn sub_buf_oversized_dropped_by_producer() {
        let slot = 3;
        let _slot = reset_subscriber_buffer(slot);

        // Payload larger than a ring slot — the C producer (here the
        // simulate helper) drops it silently without advancing tail.
        let payload = [0xAAu8; SUBSCRIBER_BUFFER_SIZE + 1];
        simulate_subscription_callback(slot, &payload);

        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(!buffer.has_data(), "oversized message must be dropped");

        let mut recv_buf = [0u8; SUBSCRIBER_BUFFER_SIZE];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(None)));

        // Recovery: next normal callback is accepted.
        simulate_subscription_callback(slot, b"recovered");
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(9))));
        assert_eq!(&recv_buf[..9], b"recovered");
    }

    #[test]
    fn sub_buf_caller_too_small() {
        let slot = 4;
        let _slot = reset_subscriber_buffer(slot);

        // Store 512 bytes, try to receive into a 256-byte buffer.
        let payload = [0xBBu8; 512];
        simulate_subscription_callback(slot, &payload);

        let mut small_buf = [0u8; 256];
        let refused = core::cell::Cell::new(None);
        let result = take_subscription_recording(slot, &mut small_buf, &refused);
        assert!(matches!(result, Err(TransportError::BufferTooSmall)));
        // Issue 1612 — the refusal names the sample's size, not only that it
        // did not fit: this is what reaches the drop log beside the 256.
        assert_eq!(refused.get(), Some(512));

        // Slot consumed (the message that didn't fit is dropped).
        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(!buffer.has_data());

        // Recovery: next callback accepted.
        simulate_subscription_callback(slot, b"small");
        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(5))));
        assert_eq!(&recv_buf[..5], b"small");
    }

    #[test]
    fn sub_buf_ring_buffers_burst() {
        // Phase 124.D.3.c — two callbacks without an intervening recv
        // are BOTH buffered (ring), not last-message-wins.
        let slot = 5;
        let _slot = reset_subscriber_buffer(slot);

        simulate_subscription_callback(slot, b"first_msg");
        simulate_subscription_callback(slot, b"second_msg");

        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(9))));
        assert_eq!(&recv_buf[..9], b"first_msg");

        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(10))));
        assert_eq!(&recv_buf[..10], b"second_msg");

        // Ring drained.
        assert!(matches!(take_subscription(slot, &mut recv_buf), Ok(None)));
    }

    #[test]
    fn sub_buf_full_ring_keeps_the_newest() {
        // Issue 1979 — KEEP_LAST: a sample arriving at a full ring evicts the
        // OLDEST, so the newest DEPTH samples drain in order and the incoming
        // one is the last of them. It used to be the one dropped.
        let slot = 6;
        let _slot = reset_subscriber_buffer(slot);

        for i in 0..SUBSCRIBER_RING_DEPTH {
            simulate_subscription_callback(slot, &[i as u8; 4]);
        }
        simulate_subscription_callback(slot, &[0xFFu8; 4]);

        let mut recv_buf = [0u8; 16];
        for i in 1..SUBSCRIBER_RING_DEPTH {
            assert!(matches!(
                take_subscription(slot, &mut recv_buf),
                Ok(Some(4))
            ));
            assert_eq!(&recv_buf[..4], &[i as u8; 4]);
        }
        assert!(matches!(
            take_subscription(slot, &mut recv_buf),
            Ok(Some(4))
        ));
        assert_eq!(
            &recv_buf[..4],
            &[0xFFu8; 4],
            "the newest sample was not kept"
        );
        assert!(matches!(take_subscription(slot, &mut recv_buf), Ok(None)));

        // And the eviction is counted, not silent.
        let buffer_ref = SubscriberBufferRef::new(slot);
        assert_eq!(buffer_ref.get().ring_full_drops.load(Ordering::Relaxed), 1);
    }

    // GitHub #6760.
    /// A full ring's first eviction is reported once per
    /// subscription, when it next takes a sample.
    #[test]
    fn sub_buf_first_ring_loss_is_reported_once() {
        let slot = 6;
        let _slot = reset_subscriber_buffer(slot);
        let mut recv_buf = [0u8; 16];
        let reported = || {
            let buffer_ref = SubscriberBufferRef::new(slot);
            buffer_ref.get().ring_drops_at_start.load(Ordering::Relaxed) == RING_LOSS_REPORTED
        };

        // A ring that is exactly full lost nothing.
        for _ in 0..SUBSCRIBER_RING_DEPTH {
            simulate_subscription_callback(slot, b"a");
        }
        assert!(matches!(
            take_subscription(slot, &mut recv_buf),
            Ok(Some(1))
        ));
        assert!(!reported());

        // The producer only counts; the consumer's next take reports.
        simulate_subscription_callback(slot, b"b");
        simulate_subscription_callback(slot, b"c");
        assert!(!reported());
        assert!(matches!(
            take_subscription(slot, &mut recv_buf),
            Ok(Some(1))
        ));
        assert!(reported());

        // The line names the subscription by its slot.
        assert_eq!(SubscriberBufferRef::new(slot).get().slot_index(), slot);

        // A later subscription on this slot starts from the count it finds.
        let mut buffer_ref = SubscriberBufferRef::new(slot);
        buffer_ref
            .get_mut()
            .init_ring_desc(core::ptr::null_mut(), SUBSCRIBER_BUFFER_SIZE);
        assert!(!reported());
        assert_eq!(
            buffer_ref.get().ring_drops_at_start.load(Ordering::Relaxed),
            buffer_ref.get().ring_full_drops.load(Ordering::Relaxed)
        );
    }

    #[test]
    fn sub_buf_full_ring_never_writes_the_claimed_slot() {
        // Issue 1979 — the consumer may read its head slot in place, so a full
        // ring whose head is CLAIMED keeps that slot intact and replaces the
        // newest queued sample instead. The incoming sample still arrives.
        let slot = 6;
        let _slot = reset_subscriber_buffer(slot);

        for i in 0..SUBSCRIBER_RING_DEPTH {
            simulate_subscription_callback(slot, &[i as u8; 4]);
        }
        let buffer_ref = SubscriberBufferRef::new(slot);
        let buffer = buffer_ref.get();
        let head = buffer.peek_head_slot().expect("a full ring has a head");

        simulate_subscription_callback(slot, &[0xFFu8; 4]);
        simulate_subscription_callback(slot, &[0xFEu8; 4]);

        // The claimed slot was neither overwritten nor evicted.
        assert_eq!(buffer.payload_slot(head, 4), &[0u8; 4]);
        assert_eq!(buffer.peek_head_slot(), Some(head));
        buffer.consume_head();

        let mut recv_buf = [0u8; 16];
        for i in 1..SUBSCRIBER_RING_DEPTH - 1 {
            assert!(matches!(
                take_subscription(slot, &mut recv_buf),
                Ok(Some(4))
            ));
            assert_eq!(&recv_buf[..4], &[i as u8; 4]);
        }
        assert!(matches!(
            take_subscription(slot, &mut recv_buf),
            Ok(Some(4))
        ));
        assert_eq!(
            &recv_buf[..4],
            &[0xFEu8; 4],
            "the newest sample was not kept"
        );
        assert!(matches!(take_subscription(slot, &mut recv_buf), Ok(None)));
        assert_eq!(buffer.ring_full_drops.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn sub_buf_double_consume() {
        let slot = 6;
        let _slot = reset_subscriber_buffer(slot);

        simulate_subscription_callback(slot, b"data");

        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(4))));

        // Second recv returns None — ring drained.
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn sub_buf_oversized_then_normal() {
        let slot = 7;
        let _slot = reset_subscriber_buffer(slot);

        // Oversized → dropped by producer → normal → delivered.
        simulate_subscription_callback(slot, &[0u8; SUBSCRIBER_BUFFER_SIZE + 1]);
        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(None)));

        simulate_subscription_callback(slot, b"after_oversized");
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(15))));
        assert_eq!(&recv_buf[..15], b"after_oversized");
    }

    #[test]
    fn sub_buf_zero_length_payload_dropped() {
        // Empty probes are dropped by the producer — they never
        // occupy a ring slot.
        let slot = 0;
        let _slot = reset_subscriber_buffer(slot);

        simulate_subscription_callback(slot, b"");

        let buffer = SubscriberBufferRef::new(slot).get();
        assert!(!buffer.has_data());

        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn sub_buf_all_slots_independent() {
        let slot_a = 0;
        let slot_b = 7;
        // Ascending slot order, as every test that takes two locks does.
        let _slot_a = reset_subscriber_buffer(slot_a);
        let _slot_b = reset_subscriber_buffer(slot_b);

        simulate_subscription_callback(slot_a, b"slot_zero");
        simulate_subscription_callback(slot_b, b"slot_seven");

        // Consume slot_b first.
        let mut recv_buf = [0u8; 1024];
        let result = take_subscription(slot_b, &mut recv_buf);
        assert!(matches!(result, Ok(Some(10))));
        assert_eq!(&recv_buf[..10], b"slot_seven");

        // slot_a still has data.
        let buffer_a = SubscriberBufferRef::new(slot_a).get();
        assert!(buffer_a.has_data());

        let result = take_subscription(slot_a, &mut recv_buf);
        assert!(matches!(result, Ok(Some(9))));
        assert_eq!(&recv_buf[..9], b"slot_zero");
    }

    // ========================================================================
    // Phase 124.D.3.c — in-place processing over the ring
    // ========================================================================

    #[test]
    fn sub_buf_in_place_matches_copy() {
        let slot = 0;
        let _slot = reset_subscriber_buffer(slot);

        // Write 100-byte payload, take (copy path) → capture bytes.
        let payload = [0x42u8; 100];
        simulate_subscription_callback(slot, &payload);

        let mut recv_buf = [0u8; 1024];
        let copy_result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(copy_result, Ok(Some(100))));
        let copy_bytes = recv_buf[..100].to_vec();

        // Empty the ring again (the slot is still held), write the same
        // payload, process_in_place → capture bytes.
        clear_subscriber_ring(slot);
        simulate_subscription_callback(slot, &payload);

        let in_place_result = process_in_place_subscription(slot);
        assert!(matches!(in_place_result, Ok(Some(_))));
        let in_place_bytes = in_place_result.unwrap().unwrap();

        // Both paths must produce identical data.
        assert_eq!(copy_bytes, in_place_bytes);
    }

    #[test]
    fn sub_buf_in_place_idle() {
        let slot = 1;
        let _slot = reset_subscriber_buffer(slot);

        // Empty ring → process_in_place returns Ok(None).
        let result = process_in_place_subscription(slot);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn sub_buf_in_place_drains_ring_in_order() {
        // Successive in-place reads drain the ring head-first.
        let slot = 2;
        let _slot = reset_subscriber_buffer(slot);

        simulate_subscription_callback(slot, b"aaa");
        simulate_subscription_callback(slot, b"bbbb");

        let first = process_in_place_subscription(slot).unwrap().unwrap();
        assert_eq!(&first, b"aaa");
        let second = process_in_place_subscription(slot).unwrap().unwrap();
        assert_eq!(&second, b"bbbb");
        assert!(matches!(process_in_place_subscription(slot), Ok(None)));
    }

    #[test]
    fn sub_buf_consume_advances_head() {
        // Consuming N messages advances ring_head by exactly N.
        let slot = 3;
        let _slot = reset_subscriber_buffer(slot);

        simulate_subscription_callback(slot, b"one");
        simulate_subscription_callback(slot, b"two");

        let buffer = SubscriberBufferRef::new(slot).get();
        let head_before = buffer.ring_head.load(Ordering::Acquire);
        assert_eq!(head_before, 0);

        let mut recv_buf = [0u8; 16];
        let _ = take_subscription(slot, &mut recv_buf);
        let _ = take_subscription(slot, &mut recv_buf);

        let head_after = buffer.ring_head.load(Ordering::Acquire);
        assert_eq!(head_after, 2);
        assert_eq!(
            buffer.ring_tail.load(Ordering::Acquire),
            head_after,
            "ring drained → head == tail"
        );
    }

    // ---- phase-392 amendment B ----------------------------------------

    /// The denominator the amendment's aggregate peak is measured against
    /// must be the pools the linker placed, not a restatement of the knobs.
    #[test]
    fn reserved_payload_bytes_matches_the_knobs() {
        let expected = ZPICO_MAX_SUBSCRIBERS * SUBSCRIBER_RING_DEPTH * SUBSCRIBER_BUFFER_SIZE
            + MAX_LARGE_SUBSCRIBERS * SUBSCRIBER_RING_DEPTH * SUBSCRIBER_LARGE_SIZE;
        assert_eq!(
            reserved_payload_bytes(),
            expected,
            "the runtime denominator and the `// nros-pool:` formulas disagree — \
             one of them is lying about what this image reserves"
        );
    }

    #[test]
    fn ring_occupancy_counts_only_the_consumer_window() {
        let lens = [10usize, 20, 30, 40];
        // Empty.
        assert_eq!(super::ring_occupancy(7, 7, 1024, &lens), (0, 0));
        // Two in flight, starting at slot 1.
        assert_eq!(super::ring_occupancy(1, 3, 1024, &lens), (2, 20 + 30));
        // Wrapped: head at slot 3, two live → slots 3 and 0.
        assert_eq!(super::ring_occupancy(3, 5, 1024, &lens), (2, 40 + 10));
    }

    #[test]
    fn ring_occupancy_clamps_and_prices_at_the_stride() {
        let lens = [10usize, 20, 30, 40];
        // A torn read of two free-running counters cannot mean a ring holds
        // more than its depth.
        let (occupied, _) = super::ring_occupancy(0, 99, 1024, &lens);
        assert_eq!(occupied, SUBSCRIBER_RING_DEPTH);
        // A length above the stride never reached the slot, so it is credited
        // at the stride rather than at the number the producer reported.
        assert_eq!(super::ring_occupancy(0, 1, 8, &lens), (1, 8));
        // Counter wrap at the top of the address space is still one message.
        assert_eq!(super::ring_occupancy(usize::MAX, 0, 1024, &lens), (1, 40));
    }

    // ========================================================================
    // Issue 3097 (GitHub #5790): an attachment longer than the ring's slot
    // ========================================================================

    /// The attachment a SAFETY publisher sends: the 33-byte RMW header
    /// (`seq`, `ts`, the GID) followed by `tail` (a CRC-32, four bytes, today).
    fn safety_frame_attachment(seq: i64, ts: i64, tail: &[u8]) -> alloc::vec::Vec<u8> {
        let mut header = [0u8; RMW_ATTACHMENT_SIZE];
        super::super::RmwAttachment {
            sequence_number: seq,
            timestamp: ts,
            rmw_gid: [0xA5; super::super::RMW_GID_SIZE],
        }
        .serialize(&mut header);
        let mut att = header.to_vec();
        att.extend_from_slice(tail);
        att
    }

    /// A receiver built WITHOUT safety keeps the 33-byte header of a safety
    /// publisher's 38-byte attachment, so the frame's sequence number and
    /// source timestamp reach its message info. Before the fix the slot
    /// recorded length 0 and both were lost, with no error.
    #[cfg(not(feature = "safety-e2e"))]
    #[test]
    fn receiver_without_safety_keeps_the_header_of_a_safety_frame() {
        let slot = 2;
        let _slot = reset_subscriber_buffer(slot);
        let ts = 1_765_000_000_123_456_789;
        let att = safety_frame_attachment(42, ts, &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(att.len(), RMW_ATTACHMENT_SIZE + 4);

        simulate_subscription_with_attachment(slot, &[0x00, 0x01, 0x00, 0x00, 7], &att);

        let buffer = SubscriberBufferRef::new(slot).get();
        let s = buffer.peek_head_slot().expect("the sample was pushed");
        assert_eq!(
            buffer.ring_att_len[s], RMW_ATTACHMENT_SIZE,
            "the slot keeps exactly the 33-byte header"
        );
        let info = buffer
            .slot_info(s)
            .expect("a safety frame's header reaches a receiver without safety");
        assert_eq!(info.sequence_number, 42);
        assert_eq!(info.timestamp_ns, ts);
        assert_eq!(info.publisher_gid, [0xA5; super::super::RMW_GID_SIZE]);
        buffer.consume_head();
    }

    /// An attachment that fits is kept whole, as before (a plain publisher's
    /// 33 bytes into a 33-byte slot).
    #[cfg(not(feature = "safety-e2e"))]
    #[test]
    fn receiver_without_safety_keeps_a_fitting_attachment_whole() {
        let slot = 2;
        let _slot = reset_subscriber_buffer(slot);
        let att = safety_frame_attachment(7, 99, &[]);
        simulate_subscription_with_attachment(slot, &[0x00, 0x01, 0x00, 0x00, 7], &att);
        let buffer = SubscriberBufferRef::new(slot).get();
        let s = buffer.peek_head_slot().expect("the sample was pushed");
        assert_eq!(buffer.ring_att_len[s], RMW_ATTACHMENT_SIZE);
        assert_eq!(buffer.slot_info(s).map(|i| i.sequence_number), Some(7));
        buffer.consume_head();
    }

    /// A SAFETY receiver keeps the drop: an attachment one byte longer than
    /// its 38-byte slot (a tail it does not know) reads as none, so validation
    /// reports the frame unchecked instead of parsing the unknown tail as the
    /// CRC it knows. A 38-byte one is still kept whole.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn safety_receiver_drops_an_attachment_longer_than_its_slot() {
        use super::super::SAFETY_TAIL_SIZE;
        let slot = 2;
        let _slot = reset_subscriber_buffer(slot);
        let payload = [0x00, 0x01, 0x00, 0x00, 7];

        let longer = safety_frame_attachment(5, 6, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(longer.len(), RMW_ATTACHMENT_SIZE + SAFETY_TAIL_SIZE + 1);
        simulate_subscription_with_attachment(slot, &payload, &longer);
        let buffer = SubscriberBufferRef::new(slot).get();
        let s = buffer.peek_head_slot().expect("the sample was pushed");
        assert_eq!(
            buffer.ring_att_len[s], 0,
            "an unknown tail reads as no attachment"
        );
        assert!(buffer.slot_info(s).is_none());
        buffer.consume_head();

        let known = safety_frame_attachment(5, 6, &[1, 2, 3, 4, 2]);
        simulate_subscription_with_attachment(slot, &payload, &known);
        let s = buffer.peek_head_slot().expect("the sample was pushed");
        assert_eq!(
            buffer.ring_att_len[s],
            RMW_ATTACHMENT_SIZE + SAFETY_TAIL_SIZE
        );
        buffer.consume_head();
    }
}
