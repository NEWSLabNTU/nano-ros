//! ZenohServiceServer and ZenohServiceClient implementations

use core::{cell::UnsafeCell, marker::PhantomData};

use portable_atomic::{AtomicBool, AtomicUsize, Ordering};

use nros_rmw::{ClientTrait, ServiceInfo, ServiceRequest, ServiceTrait, TransportError};

use super::{
    AtomicSeqCounter, Context, KEYEXPR_BUFFER_SIZE, KEYEXPR_STRING_SIZE, RMW_ATTACHMENT_SIZE,
    RMW_GID_SIZE, SeqScalar,
};
use crate::{
    config::{
        ACTION_INBOX_BYTES, ACTION_INBOX_DEPTH, ACTION_INBOX_QUERYABLES, BUILTIN_INBOX_BYTES,
        BUILTIN_INBOX_DEPTH, DECLARED_APP_QUERYABLES, SERVICE_INBOX_BYTES, SERVICE_INBOX_DEPTH,
    },
    keyexpr::ServiceKeyExpr,
    zpico::{
        self, Queryable, ZPICO_LIFECYCLE_ATTACHED_SERVERS, ZPICO_MAX_QUERYABLES,
        ZPICO_MAX_SESSIONS, ZPICO_QUERYABLE_TABLE_DECLARED,
    },
};

// ============================================================================
// ServiceBuffer
// ============================================================================

/// The user-service family's ring depth -- the number `shim/qos.rs` grants a
/// service's KEEP_LAST depth against.
///
/// Phase 237 follow-up chose 4 for "a burst of queries delivered in one
/// read-task batch -- concurrent goals under load", and every family paid it
/// (issue 1352). phase-461 W1 makes it a knob, `NROS_SERVICE_INBOX_DEPTH`
/// (default 4), beside a separate one for the action family, and a builtin
/// family brings its own through [`InboxSpec::Caller`].
pub(super) const SERVICE_REQUEST_RING_DEPTH: usize = SERVICE_INBOX_DEPTH;

/// One ring entry's bookkeeping: the request's length in its slot, the
/// reply-correlation token, the overflow flag and the receive time. 20 bytes
/// on a 32-bit target, and it stays PER ENTRY whatever storage the ring is
/// over.
pub struct InboxEntry {
    /// Length of valid data in the slot.
    pub(super) len: AtomicUsize,
    /// Reply-correlation token (the C shim's reply-slot index).
    pub(super) seq: AtomicSeqCounter,
    /// Set when the incoming request exceeded the slot.
    pub(super) overflow: AtomicBool,
    /// Issue 2135 — when the queryable callback received the request,
    /// wall-clock ns since the Unix epoch (0 = no wall clock), upstream
    /// `rmw_service_info_t::received_timestamp`. Two 32-bit halves: a
    /// 32-bit target has no 64-bit atomic, and the ring's `tail` Release /
    /// Acquire is what publishes them, as it publishes `seq`.
    recv_ns_lo: portable_atomic::AtomicU32,
    recv_ns_hi: portable_atomic::AtomicU32,
}

impl InboxEntry {
    pub const fn new() -> Self {
        Self {
            len: AtomicUsize::new(0),
            seq: AtomicSeqCounter::new(0),
            overflow: AtomicBool::new(false),
            recv_ns_lo: portable_atomic::AtomicU32::new(0),
            recv_ns_hi: portable_atomic::AtomicU32::new(0),
        }
    }

    /// Issue 2135 — record the receive time (producer, before `tail`).
    pub(super) fn set_recv_ns(&self, ns: i64) {
        let v = ns as u64;
        self.recv_ns_lo.store(v as u32, Ordering::Relaxed);
        self.recv_ns_hi.store((v >> 32) as u32, Ordering::Relaxed);
    }

    /// Issue 2135 — the receive time (consumer, after `tail`).
    pub(super) fn recv_ns(&self) -> i64 {
        let lo = u64::from(self.recv_ns_lo.load(Ordering::Acquire));
        let hi = u64::from(self.recv_ns_hi.load(Ordering::Acquire));
        ((hi << 32) | lo) as i64
    }
}

impl Default for InboxEntry {
    fn default() -> Self {
        Self::new()
    }
}

/// Backing storage for one queryable's request ring: `DEPTH` entries of
/// `SLOT_BYTES` bytes each, plus the per-entry bookkeeping.
///
/// The ring is a HEADER ([`InboxRing`]) over storage the owner
/// supplies, so a family that knows its own bound brings its own. The zenoh
/// shim's three tables below (`USER_SERVICE_INBOX`, `ACTION_INBOX` and
/// the builtin `BUILTIN_INBOX`) are instances of this type, and so is what
/// a caller registers through [`InboxSpec::Caller`].
///
/// `Sync` because the ring over it is SPSC: the zenoh read task writes a slot
/// the executor is not reading, and the `head` / `tail` cursors in the
/// per-queryable header carry the Release / Acquire pair -- the contract the
/// inline `[ServiceRequestSlot; 4]` array had, unchanged.
#[repr(C)]
pub struct InboxStorage<const SLOT_BYTES: usize, const DEPTH: usize> {
    entries: [InboxEntry; DEPTH],
    data: UnsafeCell<[[u8; SLOT_BYTES]; DEPTH]>,
}

// SAFETY: see the type's doc -- one producer, one consumer, on different
// slots, ordered by the header's cursors.
unsafe impl<const S: usize, const D: usize> Sync for InboxStorage<S, D> {}

impl<const S: usize, const D: usize> InboxStorage<S, D> {
    /// What one queryable's ring costs at this geometry, in bytes: the slots
    /// plus their entries. The per-queryable header (`ServiceBuffer`) is not
    /// in it; that is paid once per queryable whatever the ring is.
    pub const BYTES: usize = D * (S + core::mem::size_of::<InboxEntry>());

    pub const fn new() -> Self {
        Self {
            entries: [const { InboxEntry::new() }; D],
            data: UnsafeCell::new([[0u8; S]; D]),
        }
    }

    pub const fn slot_bytes(&self) -> usize {
        S
    }

    pub const fn depth(&self) -> usize {
        D
    }
}

impl<const S: usize, const D: usize> Default for InboxStorage<S, D> {
    fn default() -> Self {
        Self::new()
    }
}

/// The ring header: its geometry and where its bytes are.
///
/// `queryable_callback` and `take_request` index by `slot_bytes` and `depth`
/// rather than by two crate-wide consts, which is what lets one queryable's
/// ring differ from the next. A header is `Copy`: the per-queryable
/// `ServiceBuffer` holds one by value, bound at registration and never
/// rebound, and a caller's `static` ring is copied into it.
#[derive(Clone, Copy)]
pub struct InboxRing {
    slot_bytes: usize,
    depth: usize,
    entries: *const InboxEntry,
    data: *mut u8,
}

// SAFETY: the pointers address a `'static` `InboxStorage`, whose own `Sync`
// argument covers every access made through them.
unsafe impl Sync for InboxRing {}
unsafe impl Send for InboxRing {}

impl InboxRing {
    /// A ring over storage the caller owns for the life of the program.
    ///
    /// `const`, so a builtin family can write
    /// `static RING: InboxRing = InboxRing::over(&STORAGE);` and hand the
    /// reference to [`InboxSpec::Caller`].
    pub const fn over<const S: usize, const D: usize>(
        storage: &'static InboxStorage<S, D>,
    ) -> Self {
        Self {
            slot_bytes: S,
            depth: D,
            entries: storage.entries.as_ptr(),
            data: storage.data.get().cast::<u8>(),
        }
    }

    /// A header with no storage: what a `ServiceBuffer` holds before
    /// registration binds one. The callback refuses to write through it.
    pub(super) const fn unbound() -> Self {
        Self {
            slot_bytes: 0,
            depth: 0,
            entries: core::ptr::null(),
            data: core::ptr::null_mut(),
        }
    }

    pub const fn slot_bytes(&self) -> usize {
        self.slot_bytes
    }

    pub const fn depth(&self) -> usize {
        self.depth
    }

    pub const fn is_bound(&self) -> bool {
        self.depth != 0
    }

    /// Bytes this ring's storage occupies (entries and slots).
    pub const fn storage_bytes(&self) -> usize {
        self.depth * (self.slot_bytes + core::mem::size_of::<InboxEntry>())
    }

    /// Does this header sit over `storage`? For tests, which need to say
    /// "the bytes landed in the caller's static" rather than infer it.
    pub fn is_over<const S: usize, const D: usize>(
        &self,
        storage: &'static InboxStorage<S, D>,
    ) -> bool {
        core::ptr::eq(self.entries, storage.entries.as_ptr())
    }

    /// Entry `i` of the ring; `i < depth()` and the ring is bound.
    pub(super) fn entry(&self, i: usize) -> &InboxEntry {
        debug_assert!(i < self.depth, "inbox ring entry {i} out of {}", self.depth);
        // SAFETY: a bound ring points at `depth` entries of a `'static`
        // storage, and the index is in range by the caller's contract.
        unsafe { &*self.entries.add(i) }
    }

    /// The first byte of slot `i`; `i < depth()` and the ring is bound.
    pub(super) fn slot_ptr(&self, i: usize) -> *mut u8 {
        debug_assert!(i < self.depth, "inbox ring slot {i} out of {}", self.depth);
        // SAFETY: a bound ring's `data` is `depth * slot_bytes` bytes of a
        // `'static` storage; the offset stays inside it.
        unsafe { self.data.add(i * self.slot_bytes) }
    }
}

/// Which inbox a service server receives through.
#[derive(Clone, Copy)]
pub enum InboxSpec {
    /// The shim's user-service table, `NROS_SERVICE_INBOX_BYTES` x
    /// `NROS_SERVICE_INBOX_DEPTH` per queryable.
    UserService,
    /// The shim's action table (`send_goal`, `cancel_goal`, `get_result`),
    /// `NROS_ACTION_INBOX_BYTES` x `NROS_ACTION_INBOX_DEPTH` per queryable.
    Action,
    /// The shim's builtin table -- the six ROS parameter services of a node
    /// and the five REP-2002 lifecycle ones -- `NROS_PARAMS_SERVICE_INBOX_BYTES`
    /// x `NROS_PARAMS_SERVICE_INBOX_DEPTH` per queryable (phase-461 W2b).
    Builtin,
    /// The caller's own ring, over storage it sized for its family.
    Caller(&'static InboxRing),
}

impl InboxSpec {
    /// phase-461 W4 -- the knobs that size this family's ring, (depth, slot
    /// bytes), named by the drop log line.
    fn knobs(&self) -> (&'static str, &'static str) {
        match self {
            InboxSpec::UserService => ("NROS_SERVICE_INBOX_DEPTH", "NROS_SERVICE_INBOX_BYTES"),
            InboxSpec::Action => ("NROS_ACTION_INBOX_DEPTH", "NROS_ACTION_INBOX_BYTES"),
            InboxSpec::Builtin => (
                "NROS_PARAMS_SERVICE_INBOX_DEPTH",
                "NROS_PARAMS_SERVICE_INBOX_BYTES",
            ),
            InboxSpec::Caller(_) => (
                "the depth of the caller's own ring",
                "the slot size of the caller's own ring",
            ),
        }
    }
}

/// Shared buffer for service server callbacks -- a single-producer (the queryable
/// callback on the zenoh read task) single-consumer (`take_request` on the
/// executor) ring. `head`/`tail` are monotonic wrapping counters; the slot index
/// is `counter % depth`. `tail - head` is the queued count; full -> the callback
/// drops the newest (preserving in-order delivery).
///
/// phase-461 W1 -- this is the per-queryable HEADER: the ring's bytes are no
/// longer inline. What stays here is paid once per queryable whatever the ring
/// is: the reply keyexpr, the cursors, the waker, the session, and now the
/// ring header itself.
pub(super) struct ServiceBuffer {
    /// The ring this queryable receives through, bound at registration by an
    /// [`InboxSpec`] and read by the callback. Unbound until then.
    pub(super) ring: InboxRing,
    /// Consumer cursor (written only by `take_request`).
    pub(super) head: AtomicUsize,
    /// Producer cursor (written only by the callback).
    pub(super) tail: AtomicUsize,
    /// Phase 122.3.c.6.e -- waker registered by event-driven service
    /// servers. Woken by `queryable_callback` after a request lands.
    pub(super) waker: super::WakeCell,
    /// phase-328 (issue 0348) -- the owning zpico session pool slot, recorded
    /// at server-registration time. `queryable_callback` reads it back so
    /// `zpico_queryable_take_reply_seq(session, ...)` addresses the correct
    /// session's reply-slot table (this buffer array is process-global, so the
    /// handle cannot be recovered from the buffer index alone).
    pub(super) session: core::sync::atomic::AtomicPtr<zpico_sys::zpico_session_t>,
    /// phase-554 W4 -- the C shim's handle of the queryable this header is
    /// SERVED by, which the reply-slot table is keyed on. A header is its own
    /// queryable's, except a node's lifecycle services, which share the node's
    /// one queryable (see [`LifecycleGroup`]); so the header index is not the
    /// queryable handle. Stored as `handle + 1`, 0 until the queryable is
    /// declared, so an unused header is all zeroes and `SERVICE_BUFFERS` can
    /// sit in `.bss`; read and written through [`ServiceBuffer::queryable`]
    /// and [`ServiceBuffer::set_queryable`].
    queryable_plus_one: core::sync::atomic::AtomicI32,
    /// phase-461 W4 -- what this queryable's inbox dropped, counted by the
    /// producer. See [`InboxDrops`].
    pub(super) drops: InboxDrops,
}

impl ServiceBuffer {
    pub(super) const fn new() -> Self {
        Self {
            ring: InboxRing::unbound(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            waker: super::WakeCell::new(),
            session: core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
            queryable_plus_one: core::sync::atomic::AtomicI32::new(0),
            drops: InboxDrops::new(),
        }
    }

    /// The serving queryable's handle; negative until it is declared.
    pub(super) fn queryable(&self, order: Ordering) -> i32 {
        self.queryable_plus_one.load(order) - 1
    }

    /// Store the serving queryable's handle; a negative one stores none.
    pub(super) fn set_queryable(&self, handle: i32, order: Ordering) {
        self.queryable_plus_one
            .store(handle.max(-1).saturating_add(1), order);
    }
}

/// phase-461 W4 -- a queryable's two inbox drops, counted, and each said ONCE
/// per transition into it.
///
/// Both were silent: a request arriving at a FULL ring is dropped on arrival
/// (the producer keeps the buffered requests in order), and one LARGER than a
/// slot is flagged and dropped at the take. The client of either sees only a
/// timeout. These are per queryable, like phase-455 W1's reply-slot stats,
/// and Rust-side because the ring is Rust.
///
/// **Single writer.** Only the producer (`queryable_callback`, or the test
/// simulator through the same two functions) writes, so a count is a load and
/// a store, never a read-modify-write. That is not a micro-optimisation: a
/// `fetch_add` does not exist on a target without atomic RMW (riscv32imc, the
/// ESP32-C3), and this crate reaches one.
///
/// **Once per transition** (phase-444 W6's rule, which phase-455 W1 also
/// follows): an EPISODE starts at the first drop after a request was stored
/// (for the ring) or after a request that fit (for the overflow), and the
/// consumer announces each episode once ([`DropAnnouncer`]). A ring that stays
/// full costs one log line, not one per spin.
pub(super) struct InboxDrops {
    ring_full: AtomicUsize,
    overflow: AtomicUsize,
    ring_full_episodes: AtomicUsize,
    overflow_episodes: AtomicUsize,
    in_ring_full: AtomicBool,
    in_overflow: AtomicBool,
    /// The request length of the most recent overflow, for the log line.
    last_overflow_len: AtomicUsize,
}

/// What a queryable's inbox dropped since it was bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InboxDropStats {
    /// Requests dropped on arrival because the ring was full.
    pub ring_full: usize,
    /// Requests dropped because they were larger than a slot.
    pub overflow: usize,
}

impl InboxDrops {
    pub(super) const fn new() -> Self {
        Self {
            ring_full: AtomicUsize::new(0),
            overflow: AtomicUsize::new(0),
            ring_full_episodes: AtomicUsize::new(0),
            overflow_episodes: AtomicUsize::new(0),
            in_ring_full: AtomicBool::new(false),
            in_overflow: AtomicBool::new(false),
            last_overflow_len: AtomicUsize::new(0),
        }
    }

    /// Producer only. Single writer, so load + store (see the type's docs).
    fn bump(c: &AtomicUsize) {
        c.store(c.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);
    }

    fn on_ring_full(&self) {
        Self::bump(&self.ring_full);
        if !self.in_ring_full.load(Ordering::Relaxed) {
            self.in_ring_full.store(true, Ordering::Relaxed);
            Self::bump(&self.ring_full_episodes);
        }
    }

    fn on_stored(&self, overflow_len: Option<usize>) {
        self.in_ring_full.store(false, Ordering::Relaxed);
        match overflow_len {
            Some(len) => {
                self.last_overflow_len.store(len, Ordering::Relaxed);
                Self::bump(&self.overflow);
                if !self.in_overflow.load(Ordering::Relaxed) {
                    self.in_overflow.store(true, Ordering::Relaxed);
                    Self::bump(&self.overflow_episodes);
                }
            }
            None => self.in_overflow.store(false, Ordering::Relaxed),
        }
    }

    pub(super) fn stats(&self) -> InboxDropStats {
        InboxDropStats {
            ring_full: self.ring_full.load(Ordering::Acquire),
            overflow: self.overflow.load(Ordering::Acquire),
        }
    }

    /// Back to zero, when a header is (re)bound to a ring.
    fn reset(&self) {
        for c in [
            &self.ring_full,
            &self.overflow,
            &self.ring_full_episodes,
            &self.overflow_episodes,
            &self.last_overflow_len,
        ] {
            c.store(0, Ordering::Release);
        }
        self.in_ring_full.store(false, Ordering::Release);
        self.in_overflow.store(false, Ordering::Release);
    }
}

/// The consumer's half of [`InboxDrops`]' once-per-transition rule: which
/// episodes it has already said. Owned by the server, so it needs no atomics.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct DropAnnouncer {
    ring_full_seen: usize,
    overflow_seen: usize,
}

/// A drop the consumer should log now: one per new episode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DropAnnouncement {
    RingFull { dropped: usize },
    Overflow { dropped: usize, request_len: usize },
}

impl DropAnnouncer {
    /// The episodes that started since the last call, at most one of each
    /// kind (several episodes between two reads are still one line: the
    /// count says how many requests went).
    pub(super) fn take(&mut self, drops: &InboxDrops) -> [Option<DropAnnouncement>; 2] {
        let mut out = [None, None];
        let ring = drops.ring_full_episodes.load(Ordering::Acquire);
        if ring != self.ring_full_seen {
            self.ring_full_seen = ring;
            out[0] = Some(DropAnnouncement::RingFull {
                dropped: drops.ring_full.load(Ordering::Acquire),
            });
        }
        let over = drops.overflow_episodes.load(Ordering::Acquire);
        if over != self.overflow_seen {
            self.overflow_seen = over;
            out[1] = Some(DropAnnouncement::Overflow {
                dropped: drops.overflow.load(Ordering::Acquire),
                request_len: drops.last_overflow_len.load(Ordering::Relaxed),
            });
        }
        out
    }
}

/// phase-461 W4 -- the producer's first step, ONE spelling for the callback
/// and the test simulator: the tail to write at, or `None` when the ring is
/// full, which drops the request (counted) and keeps the buffered ones in
/// order.
fn admit(buffer: &ServiceBuffer) -> Option<usize> {
    let ring = buffer.ring;
    let head = buffer.head.load(Ordering::Acquire);
    let tail = buffer.tail.load(Ordering::Relaxed);
    if tail.wrapping_sub(head) >= ring.depth() {
        buffer.drops.on_ring_full();
        return None;
    }
    Some(tail)
}

/// The producer's second step: write `payload` at `tail` under `seq`, or flag
/// it as an overflow when it is larger than a slot (counted, and its LENGTH
/// kept so the take can name it), then publish.
fn store(buffer: &ServiceBuffer, tail: usize, payload: &[u8], seq: SeqScalar) {
    let payload_len = payload.len();
    let ring = buffer.ring;
    let index = tail % ring.depth();
    let slot = ring.entry(index);
    slot.seq.store(seq, Ordering::Relaxed);
    // Issue 2135 — stamped in the callback, as `rmw_zenoh_cpp` stamps a
    // query's receive time; published by the Release below like `seq`.
    slot.set_recv_ns(super::wall_clock_ns());
    if payload_len > ring.slot_bytes() {
        // Request exceeds the slot - flag overflow, skip payload. The length
        // is kept: the take reports it (`refused_request_len`).
        slot.overflow.store(true, Ordering::Relaxed);
        slot.len.store(payload_len, Ordering::Relaxed);
        buffer.drops.on_stored(Some(payload_len));
    } else {
        slot.overflow.store(false, Ordering::Relaxed);
        // Safety: `payload` is a live slice of `payload_len` bytes; the slot
        // is `slot_bytes` long and no reader holds it (SPSC).
        unsafe {
            core::ptr::copy_nonoverlapping(payload.as_ptr(), ring.slot_ptr(index), payload_len);
        }
        slot.len.store(payload_len, Ordering::Relaxed);
        buffer.drops.on_stored(None);
    }
    // Publish the slot: the Release pairs with the consumer's Acquire load of
    // `tail`, so the data/len/seq writes above are visible before the request.
    buffer.tail.store(tail.wrapping_add(1), Ordering::Release);
}

/// Static headers for service servers, one per queryable.
///
/// phase-328 / issue 0376 -- sized `ZPICO_MAX_SESSIONS * ZPICO_MAX_QUERYABLES`
/// and indexed by `session_index * SERVICE_HEADERS_PER_SESSION + local`, so two zenoh
/// sessions in one process get disjoint buffer ranges (the C shim's queryable
/// tables are already per-session). At the default `ZPICO_MAX_SESSIONS == 1`
/// this is `[ServiceBuffer; ZPICO_MAX_QUERYABLES]` with `session_index == 0`.
///
/// The index handed to the C shim as the callback context is the index into
/// THIS table, and `queryable_callback` also passes it to
/// `zpico_queryable_take_reply_seq` as the queryable handle. So the header
/// index space is one per session, allocated in the order the C shim allocates
/// its queryable slots; phase-461 W1 partitions the RING storage by family
/// (below) and leaves this space alone.
///
/// # Why there is no `// nros-pool:` annotation
///
/// phase-454 W6.a. Before phase-461 W1 this table held the rings inline and
/// was the largest single consumer of static RAM in a native zenoh image --
/// **144,128 bytes on a native talker**, a node with no service server at all
/// -- so its absence from `book/src/reference/static-pool-inventory.md` is
/// exactly the enumeration failure issue 0271 cost ~145 KB to. It is absent on
/// purpose, and this is the purpose, stated rather than left to be
/// re-discovered:
///
/// `scripts/gen-pool-inventory.py` evaluates a pool as a PRODUCT of knobs at
/// their literal defaults. Two independent things make that impossible here,
/// and `scripts/nros-mem-report.py`'s own header already names the first:
///
/// * the element is a STRUCT, not a byte. `sizeof(ServiceBuffer)` is a
///   `[u8; 256]` reply keyexpr, two cursors, an `AtomicWaker`, a session
///   pointer and a ring header -- a SUM with target-dependent terms, where the
///   grammar has only products. A measured figure is right for one build and
///   wrong for the next appended field, which is the drift class
///   `check-ffi-struct-mirrors` exists for one layer down;
/// * `ZPICO_MAX_QUERYABLES` has a COMPUTED default, so there is no integer to
///   put in the comment even for the count.
///
/// The same holds of the three ring tables below, whose element is an
/// `InboxStorage` whose size is `DEPTH x (SLOT_BYTES + an entry)`: a product
/// with a struct-sized term. So all three follow the documented deliberate
/// non-annotations -- `shim/publisher.rs`'s `LendArena`, `nros_rmw_cffi`'s
/// `MESSAGE_INFO_TABLE`, and `nros_node::executor::backing` -- and their
/// shared principle: **the size is known to the compiler, so read it from the
/// compiler's output.** `just mem-report <elf>` prices each symbol from the
/// ELF, exactly, with no formula to drift. The knobs that size them are still
/// enumerated in the inventory with their defaults, which is what issue 0739
/// asked for -- the table says "no byte figure", which is true, rather than
/// implying they are free.
/// phase-554 W4 -- request headers per session: one per queryable, plus one per
/// lifecycle service that shares its node's queryable (`LifecycleGroup`) and so
/// has a header and a ring but no queryable of its own.
const SERVICE_HEADERS_PER_SESSION: usize = ZPICO_MAX_QUERYABLES + ZPICO_LIFECYCLE_ATTACHED_SERVERS;
const SERVICE_BUFFER_COUNT: usize = ZPICO_MAX_SESSIONS * SERVICE_HEADERS_PER_SESSION;
static mut SERVICE_BUFFERS: [ServiceBuffer; SERVICE_BUFFER_COUNT] =
    [const { ServiceBuffer::new() }; SERVICE_BUFFER_COUNT];

/// Next available LOCAL service-buffer index, per session pool slot. The global
/// index handed to the callback is `session_index * SERVICE_HEADERS_PER_SESSION + local`.
static NEXT_SERVICE_BUFFER_INDEX: [super::bump::ShimSlots<SERVICE_HEADERS_PER_SESSION>;
    ZPICO_MAX_SESSIONS] = [const { super::bump::ShimSlots::new() }; ZPICO_MAX_SESSIONS];

const fn const_min(a: usize, b: usize) -> usize {
    if a < b { a } else { b }
}

/// The action family's share of one session's queryables: three per declared
/// action server (`send_goal`, `cancel_goal`, `get_result`; the `/status`
/// cache queryable is a transient-local publisher's and takes no inbox),
/// which `build.rs` reads from the sizing descriptor. ZERO on an image that
/// declares nothing -- the action table is then empty and an action queryable
/// draws a user ring, which is the single-table behaviour this phase splits,
/// byte for byte, until W3 prices the two families apart.
const ACTION_INBOX_PER_SESSION: usize = const_min(ACTION_INBOX_QUERYABLES, ZPICO_MAX_QUERYABLES);

/// phase-461 W2b -- the BUILTIN family's share of one session's queryables:
/// the slots this image's own declaration did NOT attribute to the
/// application.
///
/// Derived by SUBTRACTION and never by counting the two families, because a
/// service server IS a queryable and `ZPICO_MAX_QUERYABLES` is already
/// `app + infra + transient-local` on an image that declared
/// (`nros-zpico-build::queryable_default_from`). Restating "six per node and
/// five" here is what issue 0827 measured and `check-infra-queryable-counts`
/// refuses: this crate does not depend on `nros-node` and can see neither the
/// constants nor whether their features are compiled in.
///
/// ZERO on an image that declares nothing (`DECLARED_APP_QUERYABLES` is then
/// `None`), so every queryable keeps the user-service geometry it has
/// today, byte for byte -- the rule W1 set for the action table, and the
/// reason an absent declaration means the OPPOSITE of what it means for the
/// table's SIZE. Over-reserving a table costs RAM; under-sizing a ring drops a
/// well-formed request, so the ring partition abstains where the table
/// assumes.
/// The builtin share of the QUERYABLES; the builtin rings are this plus the
/// lifecycle services that share a queryable (phase-554 W4).
const BUILTIN_QUERYABLES_PER_SESSION: usize = match DECLARED_APP_QUERYABLES {
    Some(app) => const_min(
        ZPICO_MAX_QUERYABLES - const_min(app, ZPICO_MAX_QUERYABLES),
        ZPICO_MAX_QUERYABLES - ACTION_INBOX_PER_SESSION,
    ),
    None => 0,
};
const BUILTIN_INBOX_PER_SESSION: usize =
    BUILTIN_QUERYABLES_PER_SESSION + ZPICO_LIFECYCLE_ATTACHED_SERVERS;
const USER_SERVICE_INBOX_PER_SESSION: usize =
    ZPICO_MAX_QUERYABLES - ACTION_INBOX_PER_SESSION - BUILTIN_QUERYABLES_PER_SESSION;
const USER_SERVICE_INBOX_COUNT: usize = ZPICO_MAX_SESSIONS * USER_SERVICE_INBOX_PER_SESSION;
const ACTION_INBOX_COUNT: usize = ZPICO_MAX_SESSIONS * ACTION_INBOX_PER_SESSION;
const BUILTIN_INBOX_COUNT: usize = ZPICO_MAX_SESSIONS * BUILTIN_INBOX_PER_SESSION;

/// The user-service family's rings, `NROS_SERVICE_INBOX_BYTES` x
/// `NROS_SERVICE_INBOX_DEPTH` each. Together with `ACTION_INBOX` this is the
/// storage the inline `[ServiceRequestSlot; 4]` arrays used to be: the two
/// tables hold `ZPICO_MAX_SESSIONS * SERVICE_HEADERS_PER_SESSION` rings between them.
static USER_SERVICE_INBOX: [InboxStorage<SERVICE_INBOX_BYTES, SERVICE_INBOX_DEPTH>;
    USER_SERVICE_INBOX_COUNT] = [const { InboxStorage::new() }; USER_SERVICE_INBOX_COUNT];

/// The action family's rings, `NROS_ACTION_INBOX_BYTES` x
/// `NROS_ACTION_INBOX_DEPTH` each. The depth stays the twin of
/// `ZPICO_MAX_PENDING_REPLIES`, the C shim's reply-slot table, because that is
/// the family depth 4 was designed for.
static ACTION_INBOX: [InboxStorage<ACTION_INBOX_BYTES, ACTION_INBOX_DEPTH>; ACTION_INBOX_COUNT] =
    [const { InboxStorage::new() }; ACTION_INBOX_COUNT];

/// phase-461 W2b -- the builtin family's rings,
/// `NROS_PARAMS_SERVICE_INBOX_BYTES` x `NROS_PARAMS_SERVICE_INBOX_DEPTH` each.
///
/// ONE table for the parameter and the lifecycle services, because their
/// geometry is equal: both carry `rcl_interfaces` requests bounded by the
/// contract's declared parameters, and every lifecycle request
/// (`ChangeState`, and four with an empty body) is smaller than every
/// parameter one. Two tables would always hold the same number.
///
/// This is the table the safety island's overflow is in. Twenty-four of its
/// twenty-six queryables are parameter services, and each was paying the
/// transport's 4 x 1,024 B for requests that cannot exceed 669.
static BUILTIN_INBOX: [InboxStorage<BUILTIN_INBOX_BYTES, BUILTIN_INBOX_DEPTH>;
    BUILTIN_INBOX_COUNT] = [const { InboxStorage::new() }; BUILTIN_INBOX_COUNT];

/// Next free ring in each family's table, per session pool slot.
/// GitHub #7500 -- released with the server that drew the ring.
static NEXT_USER_SERVICE_INBOX: [super::bump::ShimSlots<USER_SERVICE_INBOX_PER_SESSION>;
    ZPICO_MAX_SESSIONS] = [const { super::bump::ShimSlots::new() }; ZPICO_MAX_SESSIONS];
static NEXT_ACTION_INBOX: [super::bump::ShimSlots<ACTION_INBOX_PER_SESSION>; ZPICO_MAX_SESSIONS] =
    [const { super::bump::ShimSlots::new() }; ZPICO_MAX_SESSIONS];
static NEXT_BUILTIN_INBOX: [super::bump::ShimSlots<BUILTIN_INBOX_PER_SESSION>; ZPICO_MAX_SESSIONS] =
    [const { super::bump::ShimSlots::new() }; ZPICO_MAX_SESSIONS];

/// The shim's own three families.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShimFamily {
    UserService,
    Action,
    Builtin,
}

/// phase-461 W2b -- the eleven well-known endpoints a NODE serves because the
/// runtime registered them, not because the application asked.
///
/// The six ROS parameter services (`rcl_interfaces`, one set per node) and the
/// five REP-2002 lifecycle services (`lifecycle_msgs`, one set per lifecycle
/// node). The list is the WIRE's, which is why it can live here: these are
/// spellings ROS 2 fixes, the same eleven `rclcpp` builds from a node's FQN,
/// and not counts of what this image compiled in -- issue 0827's rule is about
/// the COUNTS, which this file still refuses to restate.
const BUILTIN_SERVICE_ENDPOINTS: [&str; 11] = [
    // rcl_interfaces, per node
    "get_parameters",
    "get_parameter_types",
    "set_parameters",
    "set_parameters_atomically",
    "describe_parameters",
    "list_parameters",
    // lifecycle_msgs, REP-2002
    "change_state",
    "get_state",
    "get_available_states",
    "get_available_transitions",
    "get_transition_graph",
];

/// Is `name` one of the builtin families' endpoints?
///
/// # The guard, and what it is guarding against
///
/// A service name is all this layer gets, and a user service MAY be called
/// `set_parameters`. Two things stop such a look-alike quietly receiving a
/// 672-byte ring and dropping a well-formed request, which is the defect half
/// of issue 1352 and would be a poor way to close its RAM half.
///
/// **The name must be a whole last SEGMENT under a node.** `contains` is what
/// the action family can afford -- `/_action/` is an infix ROS reserves -- and
/// it is not enough here. The match is the final `/`-segment, compared whole,
/// with a non-empty node FQN in front of it: `<ns...>/<node>/set_parameters`
/// matches, and `.../set_parameters_v2`, `.../my_set_parameters`,
/// `.../set_parameters/extra` and a bare `set_parameters` with no node in
/// front do not.
///
/// **And the image must have DECLARED the capability.** The name only selects
/// a TABLE; the table is empty unless this image's own declaration left slots
/// to the runtime (`BUILTIN_INBOX_PER_SESSION`, which is
/// `ZPICO_MAX_QUERYABLES - <what the declaration attributed to the
/// application>`). An image that declares nothing, and an image that declares
/// every one of its queryables as its own, both have an empty builtin table --
/// so on either one a look-alike draws exactly the ring it draws today. The
/// two halves are independent on purpose: the first is about the NAME being
/// well formed, the second about the image having said there is a runtime
/// service to name.
/// The family a service name selects, lifted out of [`ZenohServiceServer::new`]
/// so it can be tested without a zenoh session.
///
/// Action first: `/_action/` is an infix ROS reserves, and an action channel is
/// never one of the eleven builtin endpoints. Then the builtin families, then
/// everything else.
fn inbox_for(name: &str) -> InboxSpec {
    if name.contains("/_action/") {
        InboxSpec::Action
    } else if is_builtin_service(name) {
        InboxSpec::Builtin
    } else {
        InboxSpec::UserService
    }
}

fn is_builtin_service(name: &str) -> bool {
    let Some((fqn, endpoint)) = name.rsplit_once('/') else {
        // No `/` at all: not a node-qualified name.
        return false;
    };
    // A leading `/` alone is not a node. `rcl` resolves these under the node's
    // fully-qualified name, so there is always at least one segment in front.
    if fqn.trim_matches('/').is_empty() {
        return false;
    }
    BUILTIN_SERVICE_ENDPOINTS.contains(&endpoint)
}

/// Take the next ring of `family`'s table for `session_index`, with its index
/// in that table (for [`release_shim_ring`]), or `None` when the table is spent.
fn draw_from(session_index: usize, family: ShimFamily) -> Option<(InboxRing, usize)> {
    let (local, per_session) = match family {
        ShimFamily::UserService => (
            NEXT_USER_SERVICE_INBOX[session_index].claim()?,
            USER_SERVICE_INBOX_PER_SESSION,
        ),
        ShimFamily::Action => (
            NEXT_ACTION_INBOX[session_index].claim()?,
            ACTION_INBOX_PER_SESSION,
        ),
        ShimFamily::Builtin => (
            NEXT_BUILTIN_INBOX[session_index].claim()?,
            BUILTIN_INBOX_PER_SESSION,
        ),
    };
    let index = session_index * per_session + local;
    let ring = match family {
        ShimFamily::UserService => InboxRing::over(&USER_SERVICE_INBOX[index]),
        ShimFamily::Action => InboxRing::over(&ACTION_INBOX[index]),
        ShimFamily::Builtin => InboxRing::over(&BUILTIN_INBOX[index]),
    };
    Some((ring, local))
}

/// The ring a shim-family registration receives through, and which table and
/// slot it came from (so a failed declaration can hand it back).
///
/// Own family first, then the other's spare. The two tables hold exactly one
/// ring per header between them, so a header that is free always finds a
/// ring; which family's geometry it gets is exact on an image whose
/// declaration priced the action share and today's single geometry on one
/// that did not.
fn draw_shim_ring(
    session_index: usize,
    family: ShimFamily,
) -> Option<(InboxRing, (ShimFamily, usize))> {
    let order = match family {
        ShimFamily::UserService => [
            ShimFamily::UserService,
            ShimFamily::Action,
            ShimFamily::Builtin,
        ],
        ShimFamily::Action => [
            ShimFamily::Action,
            ShimFamily::UserService,
            ShimFamily::Builtin,
        ],
        // phase-461 W2b -- a builtin service that finds its own table spent
        // takes a LARGER ring rather than failing. The three tables hold one
        // ring per header between them, so a free header always finds one.
        ShimFamily::Builtin => [
            ShimFamily::Builtin,
            ShimFamily::UserService,
            ShimFamily::Action,
        ],
    };
    order
        .into_iter()
        .find_map(|f| draw_from(session_index, f).map(|(ring, local)| (ring, (f, local))))
}

fn release_shim_ring(session_index: usize, (family, local): (ShimFamily, usize)) {
    match family {
        ShimFamily::UserService => NEXT_USER_SERVICE_INBOX[session_index].release(local),
        ShimFamily::Action => NEXT_ACTION_INBOX[session_index].release(local),
        ShimFamily::Builtin => NEXT_BUILTIN_INBOX[session_index].release(local),
    }
}

/// GitHub #7500 -- a dropped lifecycle server leaves its group. Called after
/// the server's own queryable (if it owned the group's) is undeclared.
///
/// - The owner: nothing routes any more, so it releases every member that
///   left before it, detaches the rest and frees the group.
/// - A member while the owner's queryable can still route to it: its slots
///   stay reserved, recorded in the group for the owner to release.
/// - A member after the owner: it was detached, nothing routes to it, so it
///   releases its own slots.
fn leave_lifecycle_group(
    entry: &LifecycleGroup,
    endpoint: usize,
    owned_queryable: bool,
    slots: ServerSlots,
    buffer_index: usize,
) {
    entry.with_drop_lock(|| {
        if owned_queryable {
            for ep in 0..entry.members.len() {
                let packed = entry.retired[ep].swap(0, Ordering::AcqRel);
                if let Some(retired) = ServerSlots::unpack(slots.session_index, packed) {
                    retired.release();
                }
                entry.members[ep].store(0, Ordering::Release);
            }
            entry.set_queryable(-1, Ordering::Release);
            entry.in_use.store(false, Ordering::Release);
            slots.release();
        } else if entry.members[endpoint].load(Ordering::Acquire) == buffer_index + 1 {
            entry.retired[endpoint].store(slots.pack(), Ordering::Release);
        } else {
            slots.release();
        }
    });
}

/// GitHub #7500 -- the table slots one service server holds: its request
/// header and, unless the caller supplied the ring, the inbox ring it drew.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ServerSlots {
    session_index: usize,
    header: usize,
    ring: Option<(ShimFamily, usize)>,
}

impl ServerSlots {
    /// Give the slots back. The caller has made sure nothing writes them: the
    /// queryable that fills the header is undeclared, and zenoh-pico's
    /// undeclare waited for a callback already running.
    fn release(self) {
        NEXT_SERVICE_BUFFER_INDEX[self.session_index].release(self.header);
        if let Some(drawn) = self.ring {
            release_shim_ring(self.session_index, drawn);
        }
    }

    /// Packed into one `u32` for a lifecycle group's retired list: a valid
    /// bit, the header (15 bits), the ring's family (2 bits, 0 = none) and its
    /// slot (14 bits). The session is the group's own.
    fn pack(self) -> u32 {
        let (family, ring) = match self.ring {
            None => (0u32, 0u32),
            Some((ShimFamily::UserService, i)) => (1, i as u32),
            Some((ShimFamily::Action, i)) => (2, i as u32),
            Some((ShimFamily::Builtin, i)) => (3, i as u32),
        };
        (1 << 31) | ((self.header as u32 & 0x7fff) << 16) | (family << 14) | (ring & 0x3fff)
    }

    fn unpack(session_index: usize, packed: u32) -> Option<Self> {
        if packed & (1 << 31) == 0 {
            return None;
        }
        let ring = (packed & 0x3fff) as usize;
        let ring = match (packed >> 14) & 0b11 {
            1 => Some((ShimFamily::UserService, ring)),
            2 => Some((ShimFamily::Action, ring)),
            3 => Some((ShimFamily::Builtin, ring)),
            _ => None,
        };
        Some(Self {
            session_index,
            header: ((packed >> 16) & 0x7fff) as usize,
            ring,
        })
    }
}

// The packing above holds every header and ring index of a session.
const _: () = {
    assert!(SERVICE_HEADERS_PER_SESSION <= 0x7fff);
    // One sum bounds all three (any one of them may be 0).
    assert!(
        USER_SERVICE_INBOX_PER_SESSION + ACTION_INBOX_PER_SESSION + BUILTIN_INBOX_PER_SESSION
            <= 0x3fff
    );
};

/// Bind `ring` to header `buffer_index` and reset its cursors. Called once
/// per header, before the queryable that fills it is declared.
fn bind_ring(buffer_index: usize, ring: InboxRing) {
    let mut buf_ref = ServiceBufferRef::new(buffer_index);
    let buffer = buf_ref.get_mut();
    buffer.ring = ring;
    buffer.head.store(0, Ordering::Release);
    buffer.tail.store(0, Ordering::Release);
    buffer.drops.reset();
}

// ============================================================================
// ServiceBufferRef — safe accessor wrapper
// ============================================================================

/// Safe accessor for a statically-allocated service buffer.
///
/// Encapsulates the `unsafe` access to `SERVICE_BUFFERS` by validating
/// the index once at construction time. Subsequent accesses via [`get()`]
/// are safe because the index is guaranteed in-bounds.
///
/// # Safety invariant
///
/// `SERVICE_BUFFERS` is a module-level `static mut` with a fixed address
/// and element count equal to `SERVICE_BUFFER_COUNT`. The index is validated
/// at construction and never changes, so every `get()` / `get_mut()` call
/// dereferences a valid, in-bounds element.
pub(super) struct ServiceBufferRef {
    index: usize,
}

impl ServiceBufferRef {
    /// Create a new buffer reference with bounds validation.
    ///
    /// # Panics
    ///
    /// Panics if `index >= SERVICE_BUFFER_COUNT`.
    pub(super) fn new(index: usize) -> Self {
        assert!(
            index < SERVICE_BUFFER_COUNT,
            "service buffer index out of bounds: {index} >= {SERVICE_BUFFER_COUNT}"
        );
        Self { index }
    }

    /// Get an immutable reference to the service buffer.
    ///
    /// Safety is guaranteed by the bounds check at construction time.
    /// All shared fields use atomic types, preventing data races.
    pub(super) fn get(&self) -> &ServiceBuffer {
        // Safety: index was validated at construction time.
        // SERVICE_BUFFERS is a module-level static with fixed address.
        unsafe { &SERVICE_BUFFERS[self.index] }
    }

    /// Get a mutable reference to the service buffer.
    ///
    /// Only called from callbacks, which are invoked synchronously
    /// (single-threaded) by zenoh-pico — no concurrent mutable access.
    pub(super) fn get_mut(&mut self) -> &mut ServiceBuffer {
        // Safety: index was validated at construction time.
        // Mutable access is only used by callbacks invoked synchronously
        // by zenoh-pico, so there are no concurrent mutable accesses.
        unsafe { &mut SERVICE_BUFFERS[self.index] }
    }
}

/// Sequence counter for service requests
// Phase 237 — the production queryable callback now records the C shim's
// reply-slot index as the correlation token (seq); only the `#[cfg(test)]`
// service-buffer simulator still hands out monotonic counter values.
#[allow(dead_code)]
pub(super) static SERVICE_SEQ_COUNTER: AtomicSeqCounter = AtomicSeqCounter::new(0);

/// Callback function invoked by the C shim when queries arrive
// `c_char` is `u8` on ARM/aarch64 and `i8` on x86 — so `ptr as *const u8` is a
// no-op on one and a real reinterpret on the other, and `clippy::unnecessary_cast`
// fires under `-D warnings` on ARM hosts only. Repo-wide idiom is `.cast::<u8>()`,
// which compiles identically on both and is never linted; never an `as` cast plus
// an `#[allow]`, which only silences the site it is written on.
extern "C" fn queryable_callback(
    keyexpr: *const core::ffi::c_char,
    keyexpr_len: usize,
    payload: *const u8,
    payload_len: usize,
    ctx: *mut core::ffi::c_void,
) {
    // The request's key expression is not kept: the reply goes out on the
    // query's own key, which the C shim reads from the clone in its reply slot
    // (`query_reply(.., None, ..)`).
    let _ = (keyexpr, keyexpr_len);
    // phase-328/#376 — `ctx` is the GLOBAL buffer index
    // (session_index * SERVICE_HEADERS_PER_SESSION + local), set at server
    // registration.
    deliver(ctx as usize, payload, payload_len);
}

/// Put one request into header `buffer_index`'s ring and wake its consumer:
/// the producer half both queryable callbacks share (a server's own, and a
/// node's lifecycle group, which has routed the request to its member first).
fn deliver(buffer_index: usize, payload: *const u8, payload_len: usize) {
    if buffer_index >= SERVICE_BUFFER_COUNT {
        return;
    }

    let mut buf_ref = ServiceBufferRef {
        index: buffer_index,
    };
    let buffer = buf_ref.get_mut();

    // Drop empty-payload queries — they come from background discovery /
    // liveliness probes that zenoh-pico delivers through the same
    // queryable callback as real service requests. Flagging them as
    // `has_request` consumes the slot before the actual CDR-prefixed
    // request lands; the deserializer then trips on the empty buffer
    // and `handle_request` reports `ServiceReplyFailed`.
    if payload.is_null() || payload_len == 0 {
        return;
    }

    // phase-461 W1 - the ring is whatever this header was bound to at
    // registration; an unbound header has nowhere to put the bytes. Cannot
    // happen for a declared queryable (the bind precedes the declaration), so
    // this is a guard, not a path.
    let ring = buffer.ring;
    if !ring.is_bound() {
        return;
    }

    // Phase 237 follow-up — enqueue into the request ring. Drop the newest when
    // full (preserves in-order delivery of buffered requests), so a burst of
    // concurrent arrivals doesn't clobber an unread request. phase-461 W4 —
    // the drop is counted (`admit`).
    let Some(tail) = admit(buffer) else {
        return;
    };

    // Phase 237 — the reply correlation token is the C shim's reply-slot index
    // (the cloned query held for a possibly-deferred reply), not a free-running
    // counter. The slot table is keyed on the QUERYABLE that received the
    // query, which the header records (phase-554 W4: a lifecycle member's is
    // its node's group queryable, not its own index).
    // FFI returns i64; narrow to the counter's native width (i32 on 32-bit
    // targets, where AtomicSeqCounter is AtomicI32). Reply-slot indices are
    // small and fit. Symmetric with the `.into()` widening on load.
    let session = buffer.session.load(Ordering::Acquire);
    let queryable = buffer.queryable(Ordering::Acquire);
    if queryable < 0 {
        // Still being declared; see `new_with_inbox`. `admit` only read the
        // tail, so returning here publishes nothing.
        return;
    }
    let seq = unsafe { zpico_sys::zpico_queryable_take_reply_seq(session, queryable) };
    // Safety: payload pointer is valid for payload_len bytes (from C shim),
    // and non-null (checked above).
    let payload = unsafe { core::slice::from_raw_parts(payload, payload_len) };
    store(buffer, tail, payload, seq as SeqScalar);

    // Phase 122.3.c.6.e — wake the waker registered on this server (an
    // event-driven caller, or, phase-397 W2, the owning executor by slot).
    //
    // Issue 1195 / phase-436 D1 — with none registered, fire the nros-node
    // runtime wake callback instead, as `subscriber_notify_callback` does
    // (issue 0317). This callback runs on the zenoh-pico read task, so
    // `drive_io`'s poll path never sees the arrival; without a wake here a
    // parked server slept out its whole `spin_once` slice before dispatching
    // the request. Measured on native zenoh: every service round trip took one
    // 10 ms slice (p50 10.1 ms).
    buffer
        .waker
        .wake_or_session(super::session_wake_index(session));
}

// ============================================================================
// A node's lifecycle group (phase-554 W4, RFC-0128 D7 as amended 2026-11-24)
// ============================================================================

/// The five REP-2002 lifecycle endpoints, in the order a group stores its
/// members. The same five as the tail of [`BUILTIN_SERVICE_ENDPOINTS`].
const LIFECYCLE_ENDPOINTS: [&str; 5] = [
    "change_state",
    "get_state",
    "get_available_states",
    "get_available_transitions",
    "get_transition_graph",
];

/// The type package every lifecycle service's DDS type name starts with. A
/// user service that merely shares an endpoint NAME is not a lifecycle one.
const LIFECYCLE_TYPE_PREFIX: &str = "lifecycle_msgs::srv::dds_::";

/// One managed node's lifecycle services, served by ONE zenoh queryable.
///
/// A node's five lifecycle servers would each be a queryable. Instead the
/// first one created declares the node's queryable on
/// `<domain>/<node FQN>/*/lifecycle_msgs::srv::dds_::$*/*`, and the other four
/// ATTACH to it: each keeps its own request header, ring and liveliness token,
/// so `ros2 service list` and `ros2 lifecycle` see exactly five services, but
/// only one queryable is declared. The queryable's callback routes a request
/// to its member by the endpoint in the request's key, and every reply goes
/// out on its own query's key. The key names this node only, so the queryable
/// stays `complete` and routing stays exact; a key covering several nodes
/// cannot be written without matching other images' nodes too.
///
/// Attaching is deterministic and never falls back to a queryable of its own:
/// a member whose node identity disagrees with its name, an endpoint attached
/// twice, or a full group table is refused with the reason.
pub(super) struct LifecycleGroup {
    /// Whether this entry is a node's group.
    in_use: AtomicBool,
    /// The node, as a 32-bit hash of its FQN (the entry stores no string).
    /// 32 bits because a Cortex-M3 has no 64-bit atomics, and `portable_atomic`
    /// (as `bump.rs`) because a Cortex-M0 has no compare-and-swap. Two nodes of one
    /// image colliding (about 1 in 4e9) is not silent: the second node's
    /// services meet the first's members and are refused as duplicates.
    node: portable_atomic::AtomicU32,
    /// The C shim's handle of the node's queryable, as `handle + 1` (0 =
    /// none), so an unused group is all zeroes and the table sits in `.bss`
    /// rather than costing flash. Read and written through
    /// [`LifecycleGroup::queryable`] and [`LifecycleGroup::set_queryable`].
    queryable_plus_one: portable_atomic::AtomicI32,
    /// Each endpoint's request header, as `buffer index + 1` (0 = absent).
    members: [AtomicUsize; 5],
    /// GitHub #7500 -- a member dropped while the group's queryable can still
    /// route to it leaves its slots here ([`ServerSlots::pack`]); the
    /// queryable's owner releases them once its undeclare has returned.
    retired: [portable_atomic::AtomicU32; 5],
    /// Orders a member's drop against the owner's (never taken on the request
    /// path).
    drop_lock: AtomicBool,
}

impl LifecycleGroup {
    const fn new() -> Self {
        Self {
            in_use: AtomicBool::new(false),
            node: portable_atomic::AtomicU32::new(0),
            queryable_plus_one: portable_atomic::AtomicI32::new(0),
            members: [const { AtomicUsize::new(0) }; 5],
            retired: [const { portable_atomic::AtomicU32::new(0) }; 5],
            drop_lock: AtomicBool::new(false),
        }
    }

    /// The queryable's handle; negative when there is none.
    fn queryable(&self, order: Ordering) -> i32 {
        self.queryable_plus_one.load(order) - 1
    }

    /// Store the queryable's handle; a negative one stores none.
    fn set_queryable(&self, handle: i32, order: Ordering) {
        self.queryable_plus_one
            .store(handle.max(-1).saturating_add(1), order);
    }

    /// Run `f` holding this group's drop lock.
    fn with_drop_lock<T>(&self, f: impl FnOnce() -> T) -> T {
        while self
            .drop_lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        let out = f();
        self.drop_lock.store(false, Ordering::Release);
        out
    }
}

/// Groups per session. Each group declares one queryable, so a session can
/// never hold more groups than queryables.
const LIFECYCLE_GROUPS_PER_SESSION: usize = ZPICO_MAX_QUERYABLES;
const LIFECYCLE_GROUP_COUNT: usize = ZPICO_MAX_SESSIONS * LIFECYCLE_GROUPS_PER_SESSION;
static LIFECYCLE_GROUPS: [LifecycleGroup; LIFECYCLE_GROUP_COUNT] =
    [const { LifecycleGroup::new() }; LIFECYCLE_GROUP_COUNT];

/// 32-bit FNV-1a over a node FQN, with its surrounding `/`s trimmed so
/// `/ns/node` and `ns/node` name one node.
fn node_hash(fqn: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in fqn.trim_matches('/').bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// `(node FQN, endpoint index)` when `name` (typed `type_name`) is one of a
/// node's five lifecycle services: its last `/`-segment is one of
/// [`LIFECYCLE_ENDPOINTS`] under a non-empty node FQN, and its type is a
/// `lifecycle_msgs` service.
fn lifecycle_member<'a>(name: &'a str, type_name: &str) -> Option<(&'a str, usize)> {
    if !type_name.starts_with("lifecycle_msgs") {
        return None;
    }
    let (fqn, endpoint) = name.rsplit_once('/')?;
    if fqn.trim_matches('/').is_empty() {
        return None;
    }
    let index = LIFECYCLE_ENDPOINTS.iter().position(|e| *e == endpoint)?;
    Some((fqn, index))
}

/// Which member a request on `key` is for: the endpoint segment that the
/// `lifecycle_msgs::srv::dds_::` type segment follows.
fn lifecycle_route(key: &str) -> Option<usize> {
    let mut prev: Option<&str> = None;
    for seg in key.split('/') {
        if seg.starts_with(LIFECYCLE_TYPE_PREFIX) {
            let endpoint = prev?;
            return LIFECYCLE_ENDPOINTS.iter().position(|e| *e == endpoint);
        }
        prev = Some(seg);
    }
    None
}

/// The queryable callback of a node's lifecycle group: route to the member
/// and deliver as that member's own queryable would. A request for an
/// endpoint not (yet) attached is dropped; the C shim reclaims a reply slot
/// the callback never took (issue 0902).
extern "C" fn lifecycle_group_callback(
    keyexpr: *const core::ffi::c_char,
    keyexpr_len: usize,
    payload: *const u8,
    payload_len: usize,
    ctx: *mut core::ffi::c_void,
) {
    let group = ctx as usize;
    if group >= LIFECYCLE_GROUP_COUNT || keyexpr.is_null() {
        return;
    }
    // Safety: the C shim passes a key valid for `keyexpr_len` bytes.
    let key = unsafe { core::slice::from_raw_parts(keyexpr.cast::<u8>(), keyexpr_len) };
    let Ok(key) = core::str::from_utf8(key) else {
        return;
    };
    let Some(member) = lifecycle_route(key) else {
        return;
    };
    let slot = LIFECYCLE_GROUPS[group].members[member].load(Ordering::Acquire);
    if slot == 0 {
        return;
    }
    deliver(slot - 1, payload, payload_len);
}

/// The node's group in `session_index`'s table, or a free entry claimed for
/// it: `(group index, whether it was just claimed)`. `None` when the table is
/// full.
fn lifecycle_group_for(session_index: usize, node: u32) -> Option<(usize, bool)> {
    let base = session_index * LIFECYCLE_GROUPS_PER_SESSION;
    let table = &LIFECYCLE_GROUPS[base..base + LIFECYCLE_GROUPS_PER_SESSION];
    for (i, e) in table.iter().enumerate() {
        if e.in_use.load(Ordering::Acquire) && e.node.load(Ordering::Acquire) == node {
            return Some((base + i, false));
        }
    }
    for (i, e) in table.iter().enumerate() {
        let g = base + i;
        if e.in_use
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            e.node.store(node, Ordering::Release);
            e.set_queryable(-1, Ordering::Release);
            for m in &e.members {
                m.store(0, Ordering::Release);
            }
            return Some((g, true));
        }
    }
    None
}

// ============================================================================
// ZenohServiceServer
// ============================================================================

/// Zenoh service server using queryables
///
/// Receives service requests via queryable callbacks.
/// Note: The reply mechanism is limited due to the callback model.
pub struct ZenohServiceServer {
    /// The queryable this server DECLARED, kept alive to keep it registered.
    /// `None` for a lifecycle service that attached to its node's group
    /// queryable (phase-554 W4), which the group's first server holds.
    _queryable: Option<Queryable>,
    /// GitHub #7500 -- the table slots to give back on drop.
    slots: ServerSlots,
    /// The C shim's handle of the queryable that SERVES this server: its own,
    /// or its node's lifecycle group's. Reply slots are keyed on it.
    queryable_handle: i32,
    /// `(group, endpoint)` when this is one of a node's lifecycle services.
    lifecycle: Option<(usize, usize)>,
    /// Safe accessor for the static service buffer
    buf: ServiceBufferRef,
    /// Liveliness token for ROS 2 graph discovery (kept alive for server lifetime)
    _liveliness: Option<super::LivelinessToken>,
    /// Reference to context for replying
    context: *const Context,
    /// issue 1437 — the profile `qos::admit` GRANTED for this entity.
    ///
    /// ONE profile for BOTH directions, and that is the honest answer here
    /// rather than a shortcut: zenoh-pico has no per-endpoint QoS slot on a
    /// queryable, so nothing about this entity is negotiated per direction —
    /// the refusals, the request ring and the graph declaration are all
    /// whole-entity. A DDS backend answers the two directions separately
    /// because DDS really does negotiate them separately; this one would be
    /// inventing a distinction to report two values.
    ///
    /// `QOS_PROFILE_UNKNOWN` until `set_granted_qos`, which `create_*` calls
    /// with `admit`'s output.
    granted_qos: nros_rmw::QoSProfile,
    /// Issue 1632 — the size of the request the last `take_request` refused
    /// as too big for the caller's buffer, for
    /// [`ServiceTrait::refused_request_len`].
    refused_len: Option<usize>,
    /// phase-461 W4 -- which inbox-drop episodes this server has said.
    announcer: DropAnnouncer,
    /// phase-461 W4 -- the knobs that size this server's inbox, (depth, slot
    /// bytes), for the drop log line: they differ per family.
    inbox_knobs: (&'static str, &'static str),
    /// Issue 1942 — the metadata of the request the last `take_request`
    /// returned, for [`ServiceTrait::request_info`].
    request_info: nros_rmw::ServiceRequestInfo,
    /// Phantom to indicate ownership
    _phantom: PhantomData<()>,
}

/// Issue 1942 — a request's [`ServiceRequestInfo`](nros_rmw::ServiceRequestInfo)
/// from its query attachment.
///
/// The attachment is `rmw_zenoh_cpp`'s request layout, which our client writes
/// too (issue 0153): the CLIENT's sequence number, its source timestamp in
/// nanoseconds, and its 16-byte gid. All three are reported when it parses and
/// none when it does not (no attachment, a short one, a foreign gid length) —
/// never a zero standing in for an unknown. `received_timestamp` is not in
/// the attachment: `take_request` fills it from the time the queryable
/// callback stamped on the ring entry (issue 2135).
pub(crate) fn request_info_from_attachment(attachment: &[u8]) -> nros_rmw::ServiceRequestInfo {
    match super::RmwAttachment::deserialize(attachment) {
        Some(att) => nros_rmw::ServiceRequestInfo {
            source_timestamp: Some(nros_rmw::Time::from_nanos(att.timestamp)),
            received_timestamp: None,
            request_id: Some(nros_rmw::RequestId {
                writer_guid: att.rmw_gid,
                sequence_number: att.sequence_number,
            }),
        },
        None => nros_rmw::ServiceRequestInfo::NOT_REPORTED,
    }
}

impl ZenohServiceServer {
    /// Create a new service server for the given service.
    ///
    /// The inbox family is read off the name: the three
    /// queryables of an action server are `<action>/_action/{send_goal,
    /// cancel_goal,get_result}` (`nros_rmw::ActionInfo`); everything else is a
    /// user service. A caller that brings its OWN storage registers through
    /// [`Self::new_with_inbox`] instead.
    ///
    /// And the BUILTIN families the same way: the six ROS
    /// parameter services and the five REP-2002 lifecycle services are
    /// well-known endpoints under a node's FQN, so the shim can select their
    /// table from the name exactly as it selects the action one, with no ABI
    /// hop and no caller-owned storage. `is_builtin_service` is the match and
    /// states what stops a look-alike user service from taking a small ring.
    /// (Named, not linked: it is private, and a public item may not link to
    /// one under `NROS_RUSTDOC_LINKS_STRICT`.)
    pub fn new(
        context: &Context,
        service: &ServiceInfo,
        liveliness: Option<super::LivelinessToken>,
    ) -> Result<Self, TransportError> {
        Self::new_with_inbox(context, service, liveliness, inbox_for(service.name))
    }

    /// Create a service server that receives through `inbox`.
    pub fn new_with_inbox(
        context: &Context,
        service: &ServiceInfo,
        liveliness: Option<super::LivelinessToken>,
        inbox: InboxSpec,
    ) -> Result<Self, TransportError> {
        // phase-328/#376 — allocate a per-session LOCAL buffer index and map it
        // to a global `SERVICE_BUFFERS` slot, so two sessions' servers never
        // share a slot. `session_index` is the C shim's session pool slot.
        let session_index = unsafe { zpico_sys::zpico_session_index(context.handle()) };
        if session_index < 0 || (session_index as usize) >= ZPICO_MAX_SESSIONS {
            return Err(TransportError::ServiceServerCreationFailed);
        }
        let session_index = session_index as usize;
        // Issue 1956 -- `bump::claim`/`release`: a `fetch_sub` undo could hand
        // a live header out twice when another server was declared meanwhile.
        let Some(local) = NEXT_SERVICE_BUFFER_INDEX[session_index].claim() else {
            // issue 0406 — this table is the reason, and the bare
            // `ServiceServerCreationFailed` never said so. A service server IS a
            // queryable, and the runtime registers its own before the
            // application declares anything, so an entry enabling the parameter
            // and lifecycle services overflowed an 8-slot table AT BOOT and
            // reported only "creation failed" — which reads as a transport or
            // naming fault, not a capacity limit. Name the knob.
            //
            // issue 0827 — this message used to quote those counts ("param
            // services use 6 and lifecycle services use 6"). It was wrong
            // (lifecycle is 5) and it could not be otherwise: this crate does
            // not depend on `nros-node` and cannot see either the counts or
            // whether their features are even compiled in. A number stated
            // where it cannot be derived is a number that drifts, and this was
            // one of six such spellings. The counts now live beside the code
            // that creates them, as `PARAM_SERVICE_QUERYABLES` and
            // `LIFECYCLE_SERVICE_QUERYABLES`; the message names the knob and
            // the cause, which is all this layer actually knows.
            // phase-392 W5.e — the same exhaustion, TWO different faults, and
            // the message has to say which. Sized from the backend's own
            // budget, the table is simply too small and the fix is the knob.
            // Sized from the entry's DECLARATION (`ZPICO_QUERYABLE_TABLE_DECLARED`),
            // it holds exactly what the model said this image would create, so
            // reaching this point means the image created a service server the
            // model does not declare — and pointing that reader at the knob
            // sends them to enlarge a table that was already right.
            //
            // Being authoritative costs precisely this: "the declaration is
            // wrong" and "the table is too small" become the same event, so the
            // message must name the first (phase-392 W5.b2).
            #[cfg(feature = "std")]
            if ZPICO_QUERYABLE_TABLE_DECLARED {
                log::error!(
                    "service server rejected: this image created an UNDECLARED service \
                     server. Its queryable table holds {} slot(s) for session {}, sized \
                     from what the resolved SystemModel declares — so the table is not \
                     too small, the declaration is incomplete. Declare the service \
                     server in the launch file (a service server is a queryable, and an \
                     action server is three). Raising NROS_ZENOH_MAX_QUERYABLES also works \
                     and leaves the model disagreeing with the image.",
                    ZPICO_MAX_QUERYABLES,
                    session_index,
                );
            } else {
                log::error!(
                    "service server rejected: NROS_ZENOH_MAX_QUERYABLES={} exhausted for \
                     session {} (a service server is a queryable, and the ROS \
                     parameter and REP-2002 lifecycle services claim theirs before \
                     the application declares anything). Raise NROS_ZENOH_MAX_QUERYABLES \
                     and rebuild.",
                    ZPICO_MAX_QUERYABLES,
                    session_index,
                );
            }
            // issue 0460 — the `log::error!` above is the ONLY place that named
            // the knob, and it is `cfg(feature = "std")`: on every embedded
            // image the caller got a bare `ServiceServerCreationFailed` and no
            // explanation. `Backend` carries a `&'static str` through `no_std`
            // with no logger and no allocator, and the capability seam in
            // `nros` prints it verbatim — which is how the three zephyr
            // `workspaces/features` entries finally named their own failure
            // instead of dying quietly after "Network ready".
            // issue 0827 — this string used to quote the counts (6 and 5, and
            // 11 for the pair). Correct at the time, and still the wrong place
            // for them: this crate cannot see `nros-node`'s constants or
            // whether their features are compiled in, so the numbers could only
            // ever be copies. Seven copies existed; two had drifted to the
            // wrong value. Say what this layer knows — the table, the knob, and
            // that the runtime claims slots first.
            // The `no_std` half of the same split. `Backend` carries a
            // `&'static str`, so both spellings are compile-time constants and
            // the branch costs nothing at runtime.
            return Err(TransportError::Backend(if ZPICO_QUERYABLE_TABLE_DECLARED {
                "undeclared service server — the zenoh queryable table was sized from \
                 what this entry's SystemModel declares, and it is full. The table is \
                 not too small; the declaration is incomplete. Declare the service \
                 server in the launch file (an action server declares three)."
            } else {
                "zenoh queryable table exhausted — raise CONFIG_NROS_ENTITY_MAX_QUERYABLES \
                 (env NROS_ZENOH_MAX_QUERYABLES). A service server IS a queryable, and the \
                 ROS parameter and REP-2002 lifecycle services claim theirs before an \
                 entry's own callbacks."
            }));
        };
        let buffer_index = session_index * SERVICE_HEADERS_PER_SESSION + local;

        // phase-461 W1 - bind the ring BEFORE declaring, for the reason the
        // session is recorded first below: a query that arrives during
        // declaration must find storage to land in.
        let inbox_knobs = inbox.knobs();
        let (ring, drawn_from) = match inbox {
            InboxSpec::Caller(ring) => (*ring, None),
            InboxSpec::UserService | InboxSpec::Action | InboxSpec::Builtin => {
                let family = match inbox {
                    InboxSpec::Action => ShimFamily::Action,
                    InboxSpec::Builtin => ShimFamily::Builtin,
                    _ => ShimFamily::UserService,
                };
                match draw_shim_ring(session_index, family) {
                    Some((ring, from)) => (ring, Some(from)),
                    None => {
                        // Unreachable while the two tables hold one ring per
                        // header, which they do by construction; said rather
                        // than assumed, because the header space above can be
                        // raised without this file noticing.
                        NEXT_SERVICE_BUFFER_INDEX[session_index].release(local);
                        return Err(TransportError::Backend(
                            "zenoh service inbox tables exhausted - a queryable header was \
                             free but no ring was; USER_SERVICE_INBOX, ACTION_INBOX and \
                             BUILTIN_INBOX must hold NROS_ZENOH_MAX_QUERYABLES rings per session \
                             between them",
                        ));
                    }
                }
            }
        };
        bind_ring(buffer_index, ring);

        // phase-328 — record the owning session BEFORE declaring, so a query
        // that arrives during declaration finds the right pool slot.
        // phase-554 W4 — the queryable that serves this header is NOT known
        // until it is declared (a lifecycle member's is its node's group's, so
        // header indices and C handles no longer run in step). -1 until then:
        // a request that lands in that window is declined, and the C shim
        // reclaims its reply slot (issue 0902), rather than taking another
        // queryable's reply seq and making THAT queryable drop its request.
        let header = ServiceBufferRef::new(buffer_index);
        header
            .get()
            .session
            .store(context.handle(), Ordering::Release);
        header.get().set_queryable(-1, Ordering::Release);

        let slots = ServerSlots {
            session_index,
            header: local,
            ring: drawn_from,
        };
        let release = || slots.release();

        // phase-554 W4 — a node's lifecycle service shares the node's queryable.
        if let Some((fqn, endpoint)) = lifecycle_member(service.name, service.type_name) {
            return match Self::attach_lifecycle(
                context,
                service,
                session_index,
                buffer_index,
                fqn,
                endpoint,
            ) {
                Ok((queryable, handle, group)) => {
                    header.get().set_queryable(handle, Ordering::Release);
                    Ok(Self::assemble(
                        context,
                        queryable,
                        handle,
                        slots,
                        liveliness,
                        inbox_knobs,
                        Some((group, endpoint)),
                    ))
                }
                Err(e) => {
                    release();
                    Err(e)
                }
            };
        }

        // Generate the service key
        let key: heapless::String<KEYEXPR_STRING_SIZE> = service.to_key();

        // Create null-terminated keyexpr
        let mut keyexpr_buf = [0u8; KEYEXPR_BUFFER_SIZE];
        let bytes = key.as_bytes();
        if bytes.len() >= keyexpr_buf.len() {
            release();
            return Err(TransportError::TopicNameInvalid);
        }
        keyexpr_buf[..bytes.len()].copy_from_slice(bytes);
        keyexpr_buf[bytes.len()] = 0;

        // Create queryable with callback
        let queryable = unsafe {
            context.declare_queryable_raw(
                &keyexpr_buf,
                queryable_callback,
                buffer_index as *mut core::ffi::c_void,
            )
        }
        .map_err(|e| {
            release();
            TransportError::from(e)
        })?;
        let handle = queryable.handle();
        header.get().set_queryable(handle, Ordering::Release);

        Ok(Self::assemble(
            context,
            Some(queryable),
            handle,
            slots,
            liveliness,
            inbox_knobs,
            None,
        ))
    }

    /// The server's fields, whichever queryable serves it.
    fn assemble(
        context: &Context,
        queryable: Option<Queryable>,
        queryable_handle: i32,
        slots: ServerSlots,
        liveliness: Option<super::LivelinessToken>,
        inbox_knobs: (&'static str, &'static str),
        lifecycle: Option<(usize, usize)>,
    ) -> Self {
        Self {
            _queryable: queryable,
            slots,
            queryable_handle,
            lifecycle,
            buf: ServiceBufferRef::new(
                slots.session_index * SERVICE_HEADERS_PER_SESSION + slots.header,
            ),
            _liveliness: liveliness,
            context: context as *const Context,
            _phantom: PhantomData,
            granted_qos: nros_rmw::QoSProfile::QOS_PROFILE_UNKNOWN,
            refused_len: None,
            announcer: DropAnnouncer::default(),
            inbox_knobs,
            request_info: nros_rmw::ServiceRequestInfo::NOT_REPORTED,
        }
    }

    /// phase-554 W4 — join `fqn`'s lifecycle group as `endpoint`, declaring
    /// the group's queryable if this is the node's first lifecycle service.
    /// Returns the queryable to hold (the first member only), its handle, and
    /// the group's index. Every refusal names its cause: none falls back to a
    /// queryable of this service's own.
    fn attach_lifecycle(
        context: &Context,
        service: &ServiceInfo,
        session_index: usize,
        buffer_index: usize,
        fqn: &str,
        endpoint: usize,
    ) -> Result<(Option<Queryable>, i32, usize), TransportError> {
        // The name's node must be the node the service was created for.
        if let Some(node) = service.node_name {
            let ns = service.namespace.trim_matches('/');
            let named = fqn.trim_matches('/');
            let same = if ns.is_empty() {
                named == node
            } else {
                named.len() == ns.len() + 1 + node.len()
                    && named.starts_with(ns)
                    && named[ns.len()..].starts_with('/')
                    && named.ends_with(node)
            };
            if !same {
                return Err(TransportError::Backend(
                    "lifecycle service refused: its name's node differs from the node it was \
                     created for, so it cannot join that node's lifecycle queryable",
                ));
            }
        }
        let Some((group, fresh)) = lifecycle_group_for(session_index, node_hash(fqn)) else {
            return Err(TransportError::Backend(
                "lifecycle service refused: every lifecycle group of this session is in use \
                 (one per managed node, at most NROS_ZENOH_MAX_QUERYABLES)",
            ));
        };
        let entry = &LIFECYCLE_GROUPS[group];
        // Attach first, so the queryable routes from its first request.
        if entry.members[endpoint]
            .compare_exchange(0, buffer_index + 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(TransportError::Backend(
                "lifecycle service refused: this node already serves that lifecycle \
                 endpoint; a node has exactly five",
            ));
        }
        if !fresh {
            let handle = entry.queryable(Ordering::Acquire);
            if handle < 0 {
                entry.members[endpoint].store(0, Ordering::Release);
                return Err(TransportError::Backend(
                    "lifecycle service refused: its node's lifecycle queryable was never \
                     declared",
                ));
            }
            return Ok((None, handle, group));
        }
        let mut key: heapless::String<KEYEXPR_STRING_SIZE> = heapless::String::new();
        let written = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/*/{}$*/*",
                service.domain_id,
                fqn.trim_matches('/'),
                LIFECYCLE_TYPE_PREFIX
            ),
        );
        let mut keyexpr_buf = [0u8; KEYEXPR_BUFFER_SIZE];
        let bytes = key.as_bytes();
        if written.is_err() || bytes.len() >= keyexpr_buf.len() {
            entry.members[endpoint].store(0, Ordering::Release);
            entry.in_use.store(false, Ordering::Release);
            return Err(TransportError::TopicNameInvalid);
        }
        keyexpr_buf[..bytes.len()].copy_from_slice(bytes);
        keyexpr_buf[bytes.len()] = 0;
        let queryable = unsafe {
            context.declare_queryable_raw(
                &keyexpr_buf,
                lifecycle_group_callback,
                group as *mut core::ffi::c_void,
            )
        }
        .map_err(|e| {
            entry.members[endpoint].store(0, Ordering::Release);
            entry.in_use.store(false, Ordering::Release);
            TransportError::from(e)
        })?;
        let handle = queryable.handle();
        entry.set_queryable(handle, Ordering::Release);
        Ok((Some(queryable), handle, group))
    }

    /// What this server's inbox has dropped since it was
    /// declared: requests that met a full ring, and requests larger than a
    /// slot. Each is also logged once per transition into it.
    pub fn inbox_drop_stats(&self) -> InboxDropStats {
        self.buf.get().drops.stats()
    }

    /// phase-461 W4 -- say each new drop episode once. Read on the consumer's
    /// side, never in the callback: the callback runs on zenoh's read task,
    /// and `nros_log` is not a call to make there.
    fn announce_drops(&mut self) {
        let handle = self.queryable_handle;
        let (depth_knob, bytes_knob) = self.inbox_knobs;
        let ring = self.buf.get().ring;
        for a in self
            .announcer
            .take(&self.buf.get().drops)
            .into_iter()
            .flatten()
        {
            match a {
                // phase-461 W4
                DropAnnouncement::RingFull { dropped } => nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "zenoh service inbox FULL on queryable {}: {} request(s) dropped on arrival \
                     ({}-slot ring; {}). Their clients time out. Logged once per episode.",
                    handle,
                    dropped,
                    ring.depth(),
                    depth_knob
                ),
                // phase-461 W4
                DropAnnouncement::Overflow {
                    dropped,
                    request_len,
                } => nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "zenoh service inbox slot too small on queryable {}: a {} B request \
                     dropped ({} B slot; {}). {} so far. Logged once per episode.",
                    handle,
                    request_len,
                    ring.slot_bytes(),
                    bytes_knob,
                    dropped
                ),
            }
        }
    }

    pub(super) fn set_liveliness(&mut self, liveliness: Option<super::LivelinessToken>) {
        self._liveliness = liveliness;
    }

    /// Record what `qos::admit` granted, for `*_actual_qos` to answer with.
    pub(super) fn set_granted_qos(&mut self, qos: nros_rmw::QoSProfile) {
        self.granted_qos = qos;
    }

    /// This server's zenoh queryable handle, the
    /// argument `Context::reply_slot_stats` / `reply_slot_declines` take.
    ///
    /// The reply-slot table is per-queryable, so reading it needs the handle of
    /// the server that owns it. The process-global
    /// [`crate::reply_slot_refusals_total`] exists for a caller several layers
    /// above the `Context` (a probe binary); a caller holding the
    /// server itself should name it, so a count cannot be credited to the wrong
    /// queryable — the runtime declares its own before an entry's do.
    pub fn queryable_handle(&self) -> i32 {
        self.queryable_handle
    }
}

impl Drop for ZenohServiceServer {
    /// phase-554 W4 -- leave the node's lifecycle group. The member slot is
    /// cleared only if it still names this server, so a late drop cannot clear
    /// another node's member; the group's first server (which holds the
    /// queryable) frees the group, since dropping it undeclares the queryable.
    ///
    /// So the group lives as long as its FIRST server: the other members stop
    /// receiving, and lose any reply they still hold, once it is dropped. A
    /// node's lifecycle servers are one object in `nros-node` and are dropped
    /// together, which is the only shape this serves.
    ///
    /// GitHub #7485 -- first, no wake through this server's cell may still be
    /// running when its host entry is freed.
    ///
    /// GitHub #7500 -- and the server's table slots are given back, once
    /// nothing can write them. The queryable is undeclared FIRST: zenoh-pico's
    /// undeclare waits for a callback already running, so after it no request
    /// lands in this header. A lifecycle member's header is filled by its
    /// group's queryable, which another server owns; while that queryable can
    /// still route here, the member's slots stay reserved and are recorded in
    /// the group, and the owner releases them after its own undeclare.
    fn drop(&mut self) {
        let owned_queryable = self._queryable.is_some();
        drop(self._queryable.take());
        self.buf.get().waker.disarm();
        let Some((group, endpoint)) = self.lifecycle else {
            self.slots.release();
            return;
        };
        leave_lifecycle_group(
            &LIFECYCLE_GROUPS[group],
            endpoint,
            owned_queryable,
            self.slots,
            self.buf.index,
        );
    }
}

impl ServiceTrait for ZenohServiceServer {
    type Error = TransportError;

    fn has_request(&self) -> bool {
        let b = self.buf.get();
        b.head.load(Ordering::Relaxed) != b.tail.load(Ordering::Acquire)
    }

    fn register_waker(&self, waker: &core::task::Waker) -> bool {
        self.buf.get().waker.register(waker);
        true
    }

    fn refused_request_len(&self) -> Option<usize> {
        self.refused_len
    }

    fn request_info(&self) -> nros_rmw::ServiceRequestInfo {
        self.request_info
    }

    fn take_request<'a>(
        &mut self,
        buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, Self::Error> {
        // phase-461 W4 -- a drop episode the producer started since the last
        // take is said here, on the consumer's side. Two loads when there is
        // nothing to say.
        self.announce_drops();
        let buffer = self.buf.get();

        // Phase 237 follow-up — dequeue the head of the request ring. The Acquire
        // load of `tail` pairs with the callback's Release store, making the
        // slot's data/len/seq visible before we read them.
        let head = buffer.head.load(Ordering::Relaxed);
        let tail = buffer.tail.load(Ordering::Acquire);
        if head == tail {
            return Ok(None);
        }
        let ring = buffer.ring;
        if !ring.is_bound() {
            return Ok(None);
        }
        let index = head % ring.depth();
        let slot = ring.entry(index);

        // Advance past the head entry (drop it).
        let pop = || buffer.head.store(head.wrapping_add(1), Ordering::Release);

        if slot.overflow.load(Ordering::Acquire) {
            // phase-461 W4 -- the ring kept the request's length, so the
            // caller can name what the slot was too small for.
            self.refused_len = Some(slot.len.load(Ordering::Acquire));
            pop();
            self.announce_drops();
            return Err(TransportError::MessageTooLarge);
        }

        let len = slot.len.load(Ordering::Acquire);
        if len > buf.len() {
            // Oversized request dropped; the service recovers on the next one.
            // Issue 1632 — the ring holds the request's whole length, so the
            // caller can name what it dropped.
            pop();
            self.refused_len = Some(len);
            return Err(TransportError::BufferTooSmall);
        }

        // Copy the request under the FFI guard so the callback can't write the
        // slot mid-read (the ring keeps producer and consumer on different
        // slots).
        zpico::ffi_guard(|| {
            // Safety: the slot's data is valid for `len` bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    ring.slot_ptr(index).cast_const(),
                    buf.as_mut_ptr(),
                    len,
                );
            }
        });

        #[allow(clippy::useless_conversion)] // i32→i64 on embedded, no-op on std
        let seq: i64 = slot.seq.load(Ordering::Acquire).into();
        let received_ns = slot.recv_ns();
        pop();

        // Issue 1942 — `seq` names the reply slot holding this request's
        // cloned query, so its attachment is readable until the reply.
        let mut attachment = [0u8; RMW_ATTACHMENT_SIZE];
        // SAFETY: `context` outlives every server created on it.
        let context = unsafe { &*self.context };
        self.request_info =
            match context.queryable_request_attachment(self.queryable_handle, seq, &mut attachment)
            {
                Some(len) => request_info_from_attachment(&attachment[..len.min(attachment.len())]),
                None => nros_rmw::ServiceRequestInfo::NOT_REPORTED,
            };
        // Issue 2135 — the receive time is this server's own fact, so it is
        // reported whether or not the attachment parsed. 0 = no wall clock.
        self.request_info.received_timestamp =
            (received_ns != 0).then(|| nros_rmw::Time::from_nanos(received_ns));

        Ok(Some(ServiceRequest {
            data: &buf[..len],
            sequence_number: seq,
        }))
    }

    fn send_response(&mut self, sequence_number: i64, data: &[u8]) -> Result<(), Self::Error> {
        // Get context reference
        let context = unsafe { &*self.context };

        /* issue 0902 / phase-455 W1 — a NEGATIVE seq is not "the reply
         * failed"; it is "there was never a reply slot to fail with". The C
         * shim clones each query into one of `ZPICO_MAX_PENDING_REPLIES`
         * slots BEFORE the callback runs, and hands -1 on when the table is
         * full. Folding that into `ServiceReplyFailed` is what made a
         * saturated server read as a broken one — the same conflation issue
         * 1088 removed one layer up (`arena.rs`, where a `WouldBlock` from a
         * saturated `take_request` stopped being rewritten), and the reason
         * 0902's 20-90 % completion spread had no observable cause.
         *
         * Say it ONCE. The transition is latched in the C shim, which is the
         * only place that sees the allocation, and taken here — so a
         * permanently saturated table costs one line, not one per spin
         * (phase-444 W6 landed exactly this on the Cyclone parameter
         * services). `nros_log`, never `eprintln!`: this crate reaches
         * `no_std` targets, and std stdio SIGSEGVs a Zephyr native_sim image
         * (issue 0589). The C shim does not print it either — `printk`
         * compiles to a no-op under `ZPICO_SMOLTCP` / `ZPICO_SERIAL`, which is
         * the bare-metal serial board 0902 was measured on. */
        if sequence_number < 0 {
            let handle = self.queryable_handle;
            if context.take_reply_slot_announcement(handle) {
                let (held, refusals, capacity) =
                    context.reply_slot_stats(handle).unwrap_or((0, 0, 0));
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "zenoh reply-slot table exhausted on queryable {}: {}/{} slots held by \
                     deferred replies, {} request(s) refused. Every later request on this \
                     server is accepted and never answered until a slot is released. Raise \
                     ZPICO_MAX_PENDING_REPLIES if this server fields more concurrent \
                     in-flight requests than that.",
                    handle,
                    held,
                    capacity,
                    refusals
                );
            }
            return Err(TransportError::Backend(
                "zenoh reply-slot table exhausted — the query this reply answers was never \
                 cloned into one of ZPICO_MAX_PENDING_REPLIES slots, so there is nothing to \
                 reply to. Distinct from a failed reply: nothing was attempted.",
            ));
        }

        // Phase 237 — `sequence_number` selects the cloned query the C shim is
        // holding for this request (the reply-slot index from `take_request`),
        // so a deferred get_result reply reaches the original requester even
        // after later requests arrived. It goes out on THAT query's own key
        // (`None`), read from the same clone, so it is right per request even
        // when one queryable covers several service keys.
        context
            .query_reply(self.queryable_handle, sequence_number, None, data, None)
            .map_err(|_| TransportError::ServiceReplyFailed)?;

        Ok(())
    }

    /// See this server's `granted_qos` field — one granted profile serves
    /// both directions on this backend.
    fn request_subscription_actual_qos(&self) -> nros_rmw::QoSProfile {
        self.granted_qos
    }

    /// See [`Self::request_subscription_actual_qos`].
    fn response_publisher_actual_qos(&self) -> nros_rmw::QoSProfile {
        self.granted_qos
    }
}

// ============================================================================
// Reply Wakers (for async service client)
// ============================================================================

use crate::zpico::ZPICO_MAX_PENDING_GETS;

/// One AtomicWaker per (session, pending-get slot). phase-328 / issue 0376 —
/// sized `ZPICO_MAX_SESSIONS * ZPICO_MAX_PENDING_GETS` and indexed by
/// `session_index * ZPICO_MAX_PENDING_GETS + slot`, so a reply on session A's
/// slot N wakes A's future, not session B's future parked on the same C slot
/// index. At the default `ZPICO_MAX_SESSIONS == 1` this is unchanged.
/// Registered by `Promise::poll()`, woken from the C shim when a reply arrives
/// or the channel closes.
const REPLY_WAKER_COUNT: usize = ZPICO_MAX_SESSIONS * ZPICO_MAX_PENDING_GETS;
static REPLY_WAKERS: [super::WakeCell; REPLY_WAKER_COUNT] =
    [const { super::WakeCell::new() }; REPLY_WAKER_COUNT];

/// C callback invoked by zpico.c when a pending get slot gets a reply.
///
/// # Safety
///
/// Called from C (pending_get_reply_handler / pending_get_dropper) with the
/// owning session's pool index and the per-session slot (issue 0376).
/// `slot` must be in [0, ZPICO_MAX_PENDING_GETS); `session_index` in
/// [0, ZPICO_MAX_SESSIONS).
unsafe extern "C" fn reply_waker_callback(session_index: i32, slot: i32) {
    if session_index >= 0
        && (session_index as usize) < ZPICO_MAX_SESSIONS
        && slot >= 0
        && (slot as usize) < ZPICO_MAX_PENDING_GETS
    {
        let idx = session_index as usize * ZPICO_MAX_PENDING_GETS + slot as usize;
        // Issue 1195 / phase-436 D1 — a get with no waker armed is a caller
        // parked in `Promise::wait` (or the tick path's `call_raw`), which
        // waits on the runtime wake, not on `REPLY_WAKERS`: the reply lands on
        // the read task, where `drive_io` never sees it. Fired for the
        // channel-close edge too — a timeout is something a waiter must also
        // see. A get the owning executor armed (phase-397 W2) wakes that
        // executor alone.
        REPLY_WAKERS[idx].wake_or_session(session_index);
        return;
    }
    super::fire_runtime_wake(session_index);
}

/// Register the reply waker callback with the C shim.
///
/// Called once during session initialization.
pub(super) fn register_reply_waker(session: *mut zpico_sys::zpico_session_t) {
    unsafe {
        zpico_sys::zpico_set_reply_waker(session, Some(reply_waker_callback));
    }
}

// ============================================================================
// Service Client
// ============================================================================

// SERVICE_DEFAULT_TIMEOUT_MS is generated by build.rs from the
// NROS_SERVICE_TIMEOUT_MS env var (default 30000).
use crate::config::SERVICE_DEFAULT_TIMEOUT_MS;

/// Zenoh service client using z_get queries
///
/// Service clients send requests via z_get and receive responses from queryables.
pub struct ZenohServiceClient {
    /// Service key expression (null-terminated)
    keyexpr: [u8; 257],
    /// Length of valid keyexpr
    keyexpr_len: usize,
    /// phase-428 W13 — what a matching `SS` liveliness token carries for
    /// this service, rendered the way the token carries it: the mangled
    /// service name (`/add_two_ints` -> `%add_two_ints`) and the DDS type
    /// spelling (`example_interfaces::srv::dds_::AddTwoInts_`). Computed once
    /// at construction; `service_is_ready` compares against them on every
    /// call. The type hash and QoS are NOT matched — a server whose QoS is
    /// incompatible is a question upstream answers through
    /// `rmw_service_server_is_available` too, and it is not answered here
    /// either (issue 1087 leaves QoS matching to the request path).
    service_mangled: heapless::String<KEYEXPR_STRING_SIZE>,
    /// See `service_mangled`.
    dds_type: heapless::String<KEYEXPR_STRING_SIZE>,
    /// The domain the service was created in. The graph cache is already
    /// scoped to the session's domain by its keyexpr; this is the belt to
    /// that brace, because a wrong-domain match is the plausible-wrong-answer
    /// shape.
    domain_id: u32,
    /// Liveliness token for ROS 2 graph discovery (kept alive for client lifetime)
    _liveliness: Option<super::LivelinessToken>,
    /// Reference to context for making queries
    context: *const Context,
    /// phase-328/#376 — the owning session's pool index, cached at construction.
    /// Scopes this client's `REPLY_WAKERS` registrations so a reply on another
    /// session's same-numbered slot cannot wake this client's future.
    session_index: usize,
    /// Timeout in milliseconds
    timeout_ms: u32,
    /// Handles for outstanding non-blocking get operations.
    ///
    /// Was `Option<i32>` (single handle). The C-API blocking
    /// `rclc_client_call` resends the request every ~500 ms during a
    /// discovery race (Phase 89.12 cold-boot fix), each resend calling
    /// `send_request_raw` → `zpico_get_start` → fresh slot. Storing only
    /// the latest handle dropped the older slots: when the server's
    /// reply finally arrived on slot N (older than the current handle),
    /// `pending_get_reply_handler` set `received=true` on slot N but
    /// nothing polled it. The slot eventually had its dropper fire on
    /// zenoh-pico's query timeout (`Z_CONFIG_SOCKET_TIMEOUT`, 5 s on
    /// Zephyr), so `zpico_get_check` never returned the data to the
    /// caller. Tracking ALL outstanding handles + polling each in
    /// `take_response_raw` returns the first reply that lands,
    /// regardless of which generation of resend produced it.
    /// Capacity matches the C-side slot pool so we can never lose a
    /// handle the C allocator successfully returned.
    /// Issue 0778 — each outstanding get, PAIRED WITH THE SEQUENCE ID of the
    /// request that produced it. It was a bare `Vec<i32>` of handles, which is
    /// why the reply poll below could only take "first reply wins": with no id
    /// on either side there was nothing to tell a retry generation of the
    /// current request from a reply to a DIFFERENT one.
    pending_handles: heapless::Vec<(i32, i64), ZPICO_MAX_PENDING_GETS>,
    /// Issue 0153 — client GID for the rmw request attachment. rmw_zenoh_cpp
    /// service servers REQUIRE the (sequence_number, source_timestamp, gid)
    /// attachment on the query — `service_take_request` errors without it and
    /// the ROS 2 server never replies (nano↔nano tolerates its absence,
    /// which kept this invisible in-tree).
    ///
    /// Issue 1495 — derived like a publisher's: XXH3-128 of this client's
    /// liveliness keyexpr, set by the session through [`Self::set_gid`]. A
    /// stock server keys the request id on it, so it is the client's identity
    /// on the wire, not a nonce.
    rmw_gid: [u8; RMW_GID_SIZE],
    /// Issue 0153 — per-client request sequence counter for the attachment.
    request_seq: AtomicSeqCounter,
    /// Issue 1940 — the waker registered on the CLIENT, as opposed to on one
    /// outstanding request. `REPLY_WAKERS` is keyed per pending get, so a
    /// waker registered before a request exists had nowhere to go; this
    /// keeps it, and `track_outstanding` arms each new get with it.
    entity_waker: super::WakeCell,
    /// GitHub #7485 -- the `REPLY_WAKERS` slots this client has ever armed, one
    /// bit per pending-get handle. A running wake re-arms every outstanding
    /// slot from the read task, so a slot this client already stopped tracking
    /// can be armed again; drop disarms every slot in the mask, not only the
    /// ones still tracked.
    armed_slots: portable_atomic::AtomicU32,
    /// GitHub #7485 -- set when the client starts dropping, so a wake that is
    /// still running does not re-arm any cell afterwards.
    closing: portable_atomic::AtomicBool,
    /// issue 1437 — the profile `qos::admit` GRANTED. One profile for both
    /// directions; see `ZenohServiceServer::granted_qos` for why that is the
    /// honest answer on this backend and not a shortcut.
    granted_qos: nros_rmw::QoSProfile,
    /// Issue 1632 — the size of the reply the last `take_response_raw`
    /// refused as too big, for [`ClientTrait::refused_response_len`].
    refused_len: Option<usize>,
    /// Issue 2136 — the metadata of the reply the last `take_response_raw`
    /// returned, for [`ClientTrait::response_info`].
    response_info: nros_rmw::ServiceRequestInfo,
    /// Phantom to indicate ownership
    _phantom: PhantomData<()>,
}

/// Issue 2136 — a reply's [`ServiceRequestInfo`](nros_rmw::ServiceRequestInfo)
/// from its attachment and the time the reply callback stamped.
///
/// The attachment is `rmw_zenoh_cpp`'s reply layout: the sequence number of
/// the request it answers, the replier's send time in nanoseconds, and the
/// REQUESTING client's gid (a stock server copies both from the request; ours
/// echoes the request's attachment with the send time restamped). So
/// `request_id` is this client's own gid and sequence number, as upstream's
/// client reports it. All three are reported when it parses and none when it
/// does not. `received_ns` is the reply callback's wall-clock stamp, 0 when
/// the platform has none.
pub(crate) fn response_info_from_reply(
    attachment: &[u8],
    received_ns: i64,
) -> nros_rmw::ServiceRequestInfo {
    let mut info = match super::RmwAttachment::deserialize(attachment) {
        Some(att) => nros_rmw::ServiceRequestInfo {
            source_timestamp: (att.timestamp != 0)
                .then(|| nros_rmw::Time::from_nanos(att.timestamp)),
            received_timestamp: None,
            request_id: Some(nros_rmw::RequestId {
                writer_guid: att.rmw_gid,
                sequence_number: att.sequence_number,
            }),
        },
        None => nros_rmw::ServiceRequestInfo::NOT_REPORTED,
    };
    info.received_timestamp = (received_ns != 0).then(|| nros_rmw::Time::from_nanos(received_ns));
    info
}

/// Issue 0153 — the request attachment's source timestamp, in NANOSECONDS
/// (`rmw_zenoh_cpp`'s field is nanoseconds). Issue 1942: it wrote
/// MILLISECONDS until a server reported it as `ServiceInfo::source_timestamp`.
/// One spelling with the publisher: [`super::source_timestamp_ns`].
fn current_timestamp_ns(fallback_seq: i64) -> i64 {
    super::source_timestamp_ns(fallback_seq)
}

impl ZenohServiceClient {
    /// Create a new service client for the given service
    pub fn new(
        context: &Context,
        service: &ServiceInfo,
        liveliness: Option<super::LivelinessToken>,
    ) -> Result<Self, TransportError> {
        // Generate wildcard service key for queries (matches any type hash from ROS 2).
        let key: heapless::String<KEYEXPR_STRING_SIZE> = service.to_key_wildcard();

        // Create null-terminated keyexpr
        let mut keyexpr_buf = [0u8; KEYEXPR_BUFFER_SIZE];
        let bytes = key.as_bytes();
        if bytes.len() >= keyexpr_buf.len() {
            return Err(TransportError::TopicNameInvalid);
        }
        keyexpr_buf[..bytes.len()].copy_from_slice(bytes);
        keyexpr_buf[bytes.len()] = 0;

        // phase-428 W13 — the two fields a matching server's liveliness token
        // is recognised by. Rendered ONCE here, with the same mangler and the
        // same type renderer the token builders use, so what we look for and
        // what a peer declares cannot drift apart.
        let service_mangled: heapless::String<KEYEXPR_STRING_SIZE> =
            super::Ros2Liveliness::mangle_topic_name_pub(service.name);
        let mut dds_type: heapless::String<KEYEXPR_STRING_SIZE> = heapless::String::new();
        if core::fmt::write(
            &mut dds_type,
            format_args!("{}", crate::keyexpr::DdsTypeName(service.type_name)),
        )
        .is_err()
        {
            return Err(TransportError::TopicNameInvalid);
        }

        #[cfg(feature = "std")]
        log::debug!("Service client keyexpr: {}", key.as_str());

        // phase-328/#376 — cache the owning session's pool slot for
        // session-scoped REPLY_WAKERS indexing.
        let session_index = unsafe { zpico_sys::zpico_session_index(context.handle()) };
        if session_index < 0 || (session_index as usize) >= ZPICO_MAX_SESSIONS {
            return Err(TransportError::ServiceClientCreationFailed);
        }

        Ok(Self {
            keyexpr: keyexpr_buf,
            keyexpr_len: bytes.len(),
            service_mangled,
            dds_type,
            domain_id: service.domain_id,
            _liveliness: liveliness,
            context: context as *const Context,
            session_index: session_index as usize,
            timeout_ms: SERVICE_DEFAULT_TIMEOUT_MS,
            pending_handles: heapless::Vec::new(),
            rmw_gid: [0u8; RMW_GID_SIZE],
            request_seq: AtomicSeqCounter::new(0),
            entity_waker: super::WakeCell::new(),
            armed_slots: portable_atomic::AtomicU32::new(0),
            closing: portable_atomic::AtomicBool::new(false),
            granted_qos: nros_rmw::QoSProfile::QOS_PROFILE_UNKNOWN,
            refused_len: None,
            response_info: nros_rmw::ServiceRequestInfo::NOT_REPORTED,
            _phantom: PhantomData,
        })
    }

    /// Issue 1495 — see the `rmw_gid` field.
    pub(super) fn set_gid(&mut self, gid: [u8; RMW_GID_SIZE]) {
        self.rmw_gid = gid;
    }

    /// Record what `qos::admit` granted, for `*_actual_qos` to answer with.
    pub(super) fn set_granted_qos(&mut self, qos: nros_rmw::QoSProfile) {
        self.granted_qos = qos;
    }

    /// Set the timeout for service calls
    pub fn set_timeout(&mut self, timeout_ms: u32) {
        self.timeout_ms = timeout_ms;
    }

    /// #7483 -- stop the get in `handle`'s slot from waking this client.
    ///
    /// The waker an executor arms here does not own what it points at: the
    /// cffi adapter's waker refers to the client's host entry, which is freed
    /// with the client. The get outlives the client's interest in it -- its
    /// dropper fires once zenoh-pico finishes the query, at the latest when the
    /// session closes -- and calls `reply_waker_callback` for this slot. So the
    /// slot is emptied whenever this client stops tracking the get, and the
    /// callback then finds nothing to wake (it falls back to the session's
    /// runtime wake, which owns nothing of this client's).
    ///
    /// GitHub #7485 -- `disarm` also waits out a wake through the slot that is
    /// already running (see [`super::WakeCell::disarm`]).
    fn disarm(&self, handle: i32) {
        if (handle as usize) < ZPICO_MAX_PENDING_GETS {
            let idx = self.session_index * ZPICO_MAX_PENDING_GETS + handle as usize;
            REPLY_WAKERS[idx].disarm();
        }
    }

    /// Arm the get in `handle`'s slot with `waker`, and remember the slot
    /// (GitHub #7485, see `armed_slots`).
    fn arm(&self, handle: i32, waker: &core::task::Waker) {
        if (handle as usize) < ZPICO_MAX_PENDING_GETS {
            // phase-328/#376 — session-scoped slot (matches reply_waker_callback).
            let idx = self.session_index * ZPICO_MAX_PENDING_GETS + handle as usize;
            self.armed_slots.fetch_or(1 << handle, Ordering::SeqCst);
            REPLY_WAKERS[idx].register(waker);
        }
    }

    /// #7483 -- stop tracking every outstanding get `keep` refuses, disarming
    /// each one's slot first (see [`Self::disarm`]).
    fn forget_gets(&mut self, keep: impl Fn(&(i32, i64)) -> bool) {
        for &(handle, seq) in &self.pending_handles {
            if !keep(&(handle, seq)) {
                self.disarm(handle);
            }
        }
        self.pending_handles.retain(|g| keep(g));
    }

    /// Append a newly-allocated slot handle to the outstanding list.
    ///
    /// When the list is full we drop the OLDEST handle, not the new
    /// one — the C side has handed us a real slot and refusing to
    /// remember it would lose its reply. The dropped handle's reply
    /// (if any) is forfeited; that slot is recycled by the C
    /// allocator once its dropper fires (zenoh-pico query timeout).
    /// In practice this only triggers when `rclc_client_call`'s
    /// resend loop produces more than `ZPICO_MAX_PENDING_GETS`
    /// generations in a single user-visible call — unusual.
    fn track_outstanding(&mut self, handle: i32, seq: i64) {
        if self.pending_handles.is_full() {
            let (oldest, _) = self.pending_handles.remove(0);
            self.disarm(oldest);
        }
        // Cannot fail — we just made room above.
        let _ = self.pending_handles.push((handle, seq));
        // Issue 1940 — arm the new get with the client's waker. `take` empties
        // the cell, so the waker goes straight back. A reply that lands before
        // this line wakes nobody; the caller that just sent the request takes
        // the response on its next pass regardless, so it is a late wake, not
        // a lost reply.
        if let Some(waker) = self.entity_waker.take() {
            self.arm(handle, &waker);
            self.entity_waker.register(&waker);
        }
    }
}

/// #7483 -- a client dropped with a call outstanding leaves its gets with the
/// session, and closing the session runs their droppers, which call
/// `reply_waker_callback`. Each slot this client armed is emptied first, so
/// that callback cannot reach the freed host entry its waker points at.
///
/// GitHub #7485 -- and no wake through any of them may still be running when
/// the host entry is freed. A running wake re-arms every outstanding slot, so
/// the cells are emptied, then every running wake is waited out, then they are
/// emptied again; `closing` stops a wake that started before the first pass
/// from arming anything after the last.
impl Drop for ZenohServiceClient {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        let base = self.session_index * ZPICO_MAX_PENDING_GETS;
        let armed = self.armed_slots.load(Ordering::SeqCst);
        let cells = || {
            (0..ZPICO_MAX_PENDING_GETS)
                .filter(move |h| armed & (1 << h) != 0)
                .map(move |h| &REPLY_WAKERS[base + h])
                .chain(core::iter::once(&self.entity_waker))
        };
        for cell in cells() {
            drop(cell.take());
        }
        for cell in cells() {
            cell.wait_idle();
        }
        for cell in cells() {
            drop(cell.take());
        }
        self.pending_handles.clear();
    }
}

impl ClientTrait for ZenohServiceClient {
    type Error = TransportError;

    fn register_waker(&self, waker: &core::task::Waker) -> bool {
        // GitHub #7485 -- a wake still running while the client drops calls
        // this from the read task; arming anything now would outlive the
        // client.
        if self.closing.load(Ordering::SeqCst) {
            return true;
        }
        // Issue 1940 — kept for the gets not yet sent; see `entity_waker`.
        self.entity_waker.register(waker);
        // Wake on any outstanding handle — `rclc_client_call`'s resend
        // can leave several gens in flight; any of them could complete
        // first (see `pending_handles` docs).
        for &(handle, _seq) in &self.pending_handles {
            self.arm(handle, waker);
        }
        true
    }

    fn send_request_raw(&mut self, request: &[u8]) -> Result<i64, Self::Error> {
        let context = unsafe { &*self.context };

        // Issue 0153 — rmw request attachment, same 33-byte layout as the
        // publisher path ([seq le][ts le][gid len][gid]). Built once; the
        // retry loop below re-sends the SAME logical request, so it keeps
        // one sequence number.
        #[allow(clippy::useless_conversion)] // i32→i64 on embedded, no-op on std
        let seq: i64 = (self.request_seq.fetch_add(1, Ordering::Relaxed) + 1).into();
        let ts = current_timestamp_ns(seq);
        let mut attachment = [0u8; RMW_ATTACHMENT_SIZE];
        attachment[0..8].copy_from_slice(&seq.to_le_bytes());
        attachment[8..16].copy_from_slice(&ts.to_le_bytes());
        attachment[16] = RMW_GID_SIZE as u8;
        attachment[17..33].copy_from_slice(&self.rmw_gid);

        // Phase 89.12 #14 + Phase 89.13 flake fix: retry `zpico_get_start`
        // with a bounded wall-clock budget to cover two distinct race
        // classes on multi-threaded zpico backends (POSIX / Zephyr /
        // NuttX / FreeRTOS+lwIP):
        //
        // 1. **Dropper-pending race** (tens of microseconds). A z_get
        //    issued while zenoh-pico is mid-finalization of a *previous*
        //    query — the dropper callback for the prior get_check is
        //    enqueued but hasn't run yet — can be transiently rejected
        //    by the session's pending-query table. Typical surface:
        //        let (_, mut p) = client.send_goal(&g)?;
        //        ... p.take() sees the accept reply ...
        //        let r = client.get_result(&id)?;  // flaked here
        //    Resolves within a few μs once the scheduler runs the
        //    lease / read tasks.
        //
        // 2. **Cold-boot discovery race** (hundreds of milliseconds).
        //    On NuttX QEMU cold start, the Rust client boots in
        //    parallel with the server (the test harness can't delay
        //    the in-guest client, and the pubsub shape already
        //    requires parallel launch). The first `call()` can fire
        //    before zenoh-pico has discovered the server's queryable
        //    via router gossip. 3 tight retries all hit the same
        //    unresolved state within microseconds — the test saw
        //    `Application error: ServiceRequestFailed` as the first
        //    call on NuttX Rust service / action E2E.
        //
        // 800 ms total budget on std covers both cases comfortably
        // (cold-boot discovery empirically lands in 200–600 ms on
        // QEMU NuttX). Between attempts, yield ~5 ms via
        // `thread::sleep` so zenoh-pico's background pthread(s) can
        // advance the session state — spin-looping here starves the
        // lease / read task on single-core QEMU hosts. On no_std
        // fallback we keep the original tight 3-retry count: bare
        // metal / single-threaded zpico has no parallel progress to
        // wait on, and the dropper-pending race there is the only
        // reproducible failure mode.
        // rustc warns "value assigned to `last_err` is never read" because
        // only the *last* assignment in the loop is observable, and the
        // happy path exits via `return Ok(())`. Suppress — the value IS
        // read on the timeout/exhaustion fallthrough at the bottom.
        #[allow(unused_assignments)]
        let mut last_err = None;
        #[cfg(feature = "std")]
        {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
            loop {
                match context.get_start_with_attachment(
                    &self.keyexpr[..=self.keyexpr_len],
                    request,
                    &attachment,
                    self.timeout_ms,
                ) {
                    Ok(handle) => {
                        self.track_outstanding(handle, seq);
                        return Ok(seq);
                    }
                    Err(e) => last_err = Some(e),
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        #[cfg(not(feature = "std"))]
        {
            // 80 × 5 ms = 400 ms budget. Covers cold-boot discovery on
            // multi-threaded zpico backends (FreeRTOS+lwIP, ThreadX+NetX)
            // where the lease / read task needs scheduler quanta to
            // advance the session state past pending-query / queryable
            // gossip. `z_sleep_ms` yields cooperatively on those
            // backends; on bare-metal single-threaded zpico it's a
            // busy-loop fallback but the count keeps it bounded.
            #[cfg(not(feature = "platform-threadx"))]
            unsafe extern "C" {
                fn z_sleep_ms(time: usize) -> i8;
            }
            const MAX_ATTEMPTS: u32 = 80;
            const SLEEP_MS: usize = 5;
            for attempt in 0..MAX_ATTEMPTS {
                match context.get_start_with_attachment(
                    &self.keyexpr[..=self.keyexpr_len],
                    request,
                    &attachment,
                    self.timeout_ms,
                ) {
                    Ok(handle) => {
                        self.track_outstanding(handle, seq);
                        return Ok(seq);
                    }
                    Err(e) => last_err = Some(e),
                }
                if attempt + 1 < MAX_ATTEMPTS {
                    #[cfg(feature = "platform-threadx")]
                    unsafe {
                        let _ = zpico_sys::zpico_spin_once(context.handle(), SLEEP_MS as u32);
                    }
                    #[cfg(not(feature = "platform-threadx"))]
                    unsafe {
                        z_sleep_ms(SLEEP_MS)
                    };
                }
            }
        }
        Err(TransportError::from(last_err.unwrap()))
    }

    fn refused_response_len(&self) -> Option<usize> {
        self.refused_len
    }

    fn response_info(&self) -> nros_rmw::ServiceRequestInfo {
        self.response_info
    }

    fn take_response_raw(
        &mut self,
        reply_buf: &mut [u8],
    ) -> Result<Option<(usize, i64)>, Self::Error> {
        if self.pending_handles.is_empty() {
            return Ok(None);
        }

        let context = unsafe { &*self.context };

        #[cfg(not(feature = "std"))]
        {
            let _ = context.spin_once(0);
        }

        // Poll every outstanding handle and REPORT WHICH REQUEST replied.
        //
        // Issue 0778 — this used to be "first reply wins", justified by
        // "queryable is idempotent at the application layer". That is true of
        // the resend loop in the C-API blocking caller, which leaves several
        // generations of ONE logical request in flight — and false the moment
        // two DIFFERENT requests are outstanding, which this list cannot
        // distinguish on its own. `send_goal` and `SetParameters` both travel
        // this path and neither is idempotent. Each handle now carries the
        // sequence id of the request that produced it, so the caller can tell
        // which one it got back instead of the ABI assuming it does not matter.
        //
        // Newest first matches the common case where the latest send
        // is what completed — most calls allocate only one slot, so
        // we get out in one iteration.
        let mut hit_idx: Option<usize> = None;
        let mut hit_len: usize = 0;
        let mut hit_seq: i64 = 0;
        // Issue 2136 — the hit's attachment and receive stamp.
        let mut hit_att = [0u8; RMW_ATTACHMENT_SIZE];
        let mut hit_meta = crate::zpico::ReplyMeta::default();
        let mut hard_err: Option<Self::Error> = None;
        // Issue 1632 — a reply that ARRIVED and did not fit `reply_buf`.
        let mut refused: Option<(usize, Option<usize>)> = None;
        for (idx, &(handle, seq)) in self.pending_handles.iter().enumerate().rev() {
            match context.get_check_info(handle, reply_buf, &mut hit_att) {
                Ok(Some((len, meta))) => {
                    hit_idx = Some(idx);
                    hit_len = len;
                    hit_seq = seq;
                    hit_meta = meta;
                    break;
                }
                Ok(None) => continue,
                // Issue 1632 — `ZPICO_ERR_FULL` from `get_check` is THIS: the
                // reply is in hand and bigger than the caller's buffer. It
                // used to fall to the arm below and surface as
                // `InvalidConfig` (the pool-exhaustion meaning of FULL,
                // issue 0465), so a too-small reply buffer read as a
                // configuration error, and the size was lost.
                Err(super::super::zpico::ZpicoError::Full) => {
                    refused = Some((idx, context.get_reply_len(handle)));
                    break;
                }
                Err(e) => {
                    // Note the error but keep checking the others —
                    // one slot's dropper-only timeout shouldn't lose
                    // a sibling's still-pending reply. If everyone
                    // errored we'll surface the last one.
                    hard_err = Some(TransportError::from(e));
                }
            }
        }

        if let Some((idx, needed)) = refused {
            // The request WAS answered — by a reply this buffer cannot hold.
            // Retire it like an answered one, so the next poll does not meet
            // the same refusal forever, and report the size it needed.
            let answered = self.pending_handles[idx].1;
            self.forget_gets(|&(_, seq)| seq != answered);
            self.refused_len = needed;
            return Err(TransportError::BufferTooSmall);
        }

        if let Some(idx) = hit_idx {
            // Issue 0778 — drop only the generations of the request that
            // ANSWERED (everything sharing its sequence id), not every
            // outstanding slot. Clearing the lot is what made a second
            // in-flight request disappear when the first one replied.
            let answered = self.pending_handles[idx].1;
            self.forget_gets(|&(_, seq)| seq != answered);
            self.response_info =
                response_info_from_reply(&hit_att[..hit_meta.att_len], hit_meta.recv_ns);
            return Ok(Some((hit_len, hit_seq)));
        }

        if let Some(e) = hard_err {
            // Every outstanding handle errored (e.g. each got a
            // dropper-only timeout without data). Surface the failure.
            self.forget_gets(|_| false);
            return Err(e);
        }

        Ok(None)
    }

    /// phase-428 W13 — answered from the session's MATCHED-SERVER SET, not a
    /// latch and not a query.
    ///
    /// The set is the graph cache: one standing liveliness subscriber per
    /// session on `@ros2_lv/<domain>/**`, fed PUT on declare and DELETE on
    /// undeclare (`zpico_graph_cache_start`, `zpico_graph_set_apply`). This
    /// is what upstream's DDS discovery cache is to
    /// `rmw_service_server_is_available`: the middleware already knows which
    /// endpoints are matched, and no query is issued at call time. So the
    /// answer is synchronous, CURRENT, and can go from true back to false —
    /// the property issue 1087 was about, which the ~~`server_seen`~~ latch this
    /// replaces did not have (set on the first liveliness reply, never
    /// cleared, so a server that died read available for the client's
    /// lifetime).
    ///
    /// Three answers, kept apart:
    ///   * `Ok(true)`  — at least one `SS` token for this service name AND
    ///     type is in the set.
    ///   * `Ok(false)` — none is, and the set is complete.
    ///   * `Err(Unsupported)` — the cache is not running (the platform stubs
    ///     the subscriber, the session could not declare it, or the image was
    ///     built with graph discovery OFF, `ZPICO_GRAPH_DISCOVERY=0`). No later
    ///     probe can answer, so a wait loop ends at once (issue 1686).
    ///   * `Err(WouldBlock)` — the cache has DROPPED tokens for lack of room,
    ///     so an absence proves nothing yet; a wait loop keeps waiting.
    ///
    /// The match is on `(service name, type)`, the pair `rmw_zenoh_cpp` keys a
    /// service on (`liveliness_utils.cpp`, `Entity::Entity`); zid, node,
    /// namespace, type hash and QoS are not consulted.
    /// Issue 1978 — upstream (Jazzy) `rmw_get_gid_for_client`: the gid this
    /// client stamps into every request attachment (issue 0153), which a stock
    /// server keys the request id on. Same derivation and padding as
    /// `ZenohPublisher::get_gid` (issue 1495).
    fn get_gid(&self) -> Result<[u8; nros_rmw::PUBLISHER_GID_SIZE], Self::Error> {
        Ok(nros_rmw::pad_publisher_gid(&self.rmw_gid))
    }

    fn service_is_ready(&self) -> Result<bool, TransportError> {
        let context = unsafe { &*self.context };
        let mut found = false;
        let dropped =
            super::session::graph_cache_for_each(context.handle(), "service_is_ready", &mut |e| {
                if e.kind == super::EntityKind::ServiceServer
                    && e.domain_id == self.domain_id
                    && e.topic == Some(self.service_mangled.as_str())
                    && e.type_name == Some(self.dds_type.as_str())
                {
                    found = true;
                    return false; // one is enough
                }
                true
            })?;
        if found {
            Ok(true)
        } else if dropped == 0 {
            Ok(false)
        } else {
            // The token we want may be among the ones that did not fit.
            // "Cannot say RIGHT NOW" is the honest answer, and the caller waits
            // on it. Issue 1686 — `WouldBlock`, not `Unsupported`: the wait
            // loops (`ServerVisibility::of`) end a wait at once on
            // `Unsupported`, because there it means the backend can NEVER
            // answer (XRCE, or this cache not running), while a set with
            // dropped tokens may still receive the one we want.
            Err(TransportError::WouldBlock)
        }
    }

    /// See this server's `granted_qos` field — one granted profile serves
    /// both directions on this backend.
    fn request_publisher_actual_qos(&self) -> nros_rmw::QoSProfile {
        self.granted_qos
    }

    /// See [`Self::request_publisher_actual_qos`].
    fn response_subscription_actual_qos(&self) -> nros_rmw::QoSProfile {
        self.granted_qos
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use nros_rmw::TransportError;

    /// Issue 1942 — a request attachment in `rmw_zenoh_cpp`'s layout (the
    /// one our client writes, and a stock client too) reports the CLIENT's
    /// sequence number, its gid and its source timestamp; the receive time is
    /// not on the wire and stays unreported.
    #[test]
    fn request_info_reads_the_clients_attachment() {
        let gid = [0x3Cu8; RMW_GID_SIZE];
        let mut att = [0u8; RMW_ATTACHMENT_SIZE];
        super::super::RmwAttachment {
            sequence_number: 9,
            timestamp: 1_500_000_123,
            rmw_gid: gid,
        }
        .serialize(&mut att);

        let info = request_info_from_attachment(&att);
        assert_eq!(
            info.request_id,
            Some(nros_rmw::RequestId {
                writer_guid: gid,
                sequence_number: 9,
            })
        );
        assert_eq!(
            info.source_timestamp,
            Some(nros_rmw::Time::from_nanos(1_500_000_123))
        );
        assert_eq!(info.received_timestamp, None);
    }

    /// Issue 1942 — no attachment, a short one, or a foreign gid length
    /// reports NOTHING: no zeroed id, no timestamp of 0.
    #[test]
    fn an_unparseable_attachment_reports_nothing() {
        assert_eq!(
            request_info_from_attachment(&[]),
            nros_rmw::ServiceRequestInfo::NOT_REPORTED
        );
        assert_eq!(
            request_info_from_attachment(&[0u8; RMW_ATTACHMENT_SIZE - 1]),
            nros_rmw::ServiceRequestInfo::NOT_REPORTED
        );
        let mut foreign = [0u8; RMW_ATTACHMENT_SIZE];
        foreign[16] = 24; // a gid length rmw_zenoh_cpp never writes
        assert!(!request_info_from_attachment(&foreign).is_reported());
    }

    /// Issue 2136 — a reply's info: the request id and the replier's send
    /// time from the attachment, the receive time from the callback stamp.
    #[test]
    fn response_info_reads_the_reply_attachment_and_stamp() {
        let gid = [0x4Du8; RMW_GID_SIZE];
        let mut att = [0u8; RMW_ATTACHMENT_SIZE];
        super::super::RmwAttachment {
            sequence_number: 3,
            timestamp: 1_700_000_000_000_000_010,
            rmw_gid: gid,
        }
        .serialize(&mut att);

        let info = response_info_from_reply(&att, 1_700_000_000_000_000_020);
        assert_eq!(
            info.request_id,
            Some(nros_rmw::RequestId {
                writer_guid: gid,
                sequence_number: 3,
            })
        );
        assert_eq!(
            info.source_timestamp,
            Some(nros_rmw::Time::from_nanos(1_700_000_000_000_000_010))
        );
        assert_eq!(
            info.received_timestamp,
            Some(nros_rmw::Time::from_nanos(1_700_000_000_000_000_020))
        );
    }

    /// Issue 2136 — no attachment and no wall clock is nothing reported; a
    /// stamp alone is reported on its own.
    #[test]
    fn response_info_without_attachment_reports_only_the_stamp() {
        assert_eq!(
            response_info_from_reply(&[], 0),
            nros_rmw::ServiceRequestInfo::NOT_REPORTED
        );
        let only_stamp = response_info_from_reply(&[], 5);
        assert_eq!(only_stamp.request_id, None);
        assert_eq!(only_stamp.source_timestamp, None);
        assert_eq!(
            only_stamp.received_timestamp,
            Some(nros_rmw::Time::from_nanos(5))
        );
    }

    /// Issue 1195 / phase-436 D1 — a reply arriving on the read task must wake
    /// the executor's runtime wake, not only the async `REPLY_WAKERS`. Without
    /// it a `Promise::wait` parked in `spin_once` slept out the whole slice:
    /// every native zenoh round trip measured one 10 ms slice (p50 10.1 ms),
    /// and 0.19 ms with the wake fired.
    #[test]
    fn reply_arrival_fires_the_runtime_wake() {
        use core::sync::atomic::AtomicUsize;
        static FIRED: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn count(_ctx: *mut core::ffi::c_void) {
            FIRED.fetch_add(1, Ordering::SeqCst);
        }
        crate::shim::set_runtime_wake_cb(0, Some(count), core::ptr::null_mut());
        let before = FIRED.load(Ordering::SeqCst);
        unsafe { reply_waker_callback(0, 0) };
        let after = FIRED.load(Ordering::SeqCst);
        crate::shim::set_runtime_wake_cb(0, None, core::ptr::null_mut());
        assert_eq!(
            after,
            before + 1,
            "a reply arrival must fire the runtime wake exactly once"
        );
    }

    /// #7483 -- a client with a get outstanding, built without a session (its
    /// drop and its tracking never touch one).
    fn client_with_gets(gets: &[(i32, i64)]) -> ZenohServiceClient {
        let mut pending_handles = heapless::Vec::new();
        for g in gets {
            pending_handles.push(*g).unwrap();
        }
        ZenohServiceClient {
            keyexpr: [0u8; KEYEXPR_BUFFER_SIZE],
            keyexpr_len: 0,
            service_mangled: heapless::String::new(),
            dds_type: heapless::String::new(),
            domain_id: 0,
            _liveliness: None,
            context: core::ptr::null(),
            session_index: 0,
            timeout_ms: SERVICE_DEFAULT_TIMEOUT_MS,
            pending_handles,
            rmw_gid: [0u8; RMW_GID_SIZE],
            request_seq: AtomicSeqCounter::new(0),
            entity_waker: crate::shim::WakeCell::new(),
            armed_slots: portable_atomic::AtomicU32::new(0),
            closing: portable_atomic::AtomicBool::new(false),
            granted_qos: nros_rmw::QoSProfile::QOS_PROFILE_UNKNOWN,
            refused_len: None,
            response_info: nros_rmw::ServiceRequestInfo::NOT_REPORTED,
            _phantom: PhantomData,
        }
    }

    /// A waker that counts its wakes in `count`, standing in for the cffi
    /// adapter's (which, like this one, owns nothing it points at).
    fn counting_waker(count: &'static core::sync::atomic::AtomicUsize) -> core::task::Waker {
        use core::task::{RawWaker, RawWakerVTable};
        unsafe fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VTABLE)
        }
        unsafe fn wake(p: *const ()) {
            // SAFETY: `p` is the `&'static AtomicUsize` the waker was made from.
            unsafe { &*(p as *const core::sync::atomic::AtomicUsize) }
                .fetch_add(1, Ordering::SeqCst);
        }
        unsafe fn noop(_: *const ()) {}
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake, noop);
        // SAFETY: the vtable upholds the `RawWaker` contract over a `'static`.
        unsafe {
            core::task::Waker::from_raw(RawWaker::new(count as *const _ as *const (), &VTABLE))
        }
    }

    /// #7483 -- closing the session runs the dropper of every get still
    /// outstanding, and the dropper calls `reply_waker_callback` for its slot.
    /// A client dropped with a call outstanding must have emptied that slot:
    /// the waker there points at the client's freed host entry.
    #[test]
    fn a_dropped_client_leaves_no_waker_for_its_outstanding_gets() {
        const SLOT: i32 = (ZPICO_MAX_PENDING_GETS - 1) as i32;
        static WOKEN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
        let (woken, waker) = (&WOKEN, counting_waker(&WOKEN));
        let client = client_with_gets(&[(SLOT, 7)]);
        client.register_waker(&waker);
        drop(client);
        // What the dropper does when the session closes.
        unsafe { reply_waker_callback(0, SLOT) };
        assert_eq!(
            woken.load(Ordering::SeqCst),
            0,
            "the dropped client was woken"
        );
    }

    /// #7483 -- the same for a get the client stops tracking while it lives
    /// (its reply was taken before zenoh-pico ran the get's dropper): the
    /// dropper runs later, possibly after the client is gone.
    #[test]
    fn an_answered_get_leaves_no_waker_behind() {
        const SLOT: i32 = (ZPICO_MAX_PENDING_GETS - 1) as i32;
        static WOKEN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
        let (woken, waker) = (&WOKEN, counting_waker(&WOKEN));
        let mut client = client_with_gets(&[(SLOT, 7)]);
        client.register_waker(&waker);
        client.forget_gets(|&(_, seq)| seq != 7);
        unsafe { reply_waker_callback(0, SLOT) };
        assert_eq!(
            woken.load(Ordering::SeqCst),
            0,
            "a get no longer tracked woke the client"
        );
        // Positive control: a get it still tracks does wake it.
        client.track_outstanding(SLOT, 8);
        client.register_waker(&waker);
        unsafe { reply_waker_callback(0, SLOT) };
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        drop(client);
    }

    // --- Service buffer helpers ---

    /// The ring a test slot receives through: the shim's user table, bound on
    /// first use the way `new_with_inbox` binds it for a real server. A slot
    /// already bound (to a caller ring, below) keeps its binding.
    fn bind_shim_ring_for_test(slot: usize) {
        if !ServiceBufferRef::new(slot).get().ring.is_bound() {
            bind_ring(slot, InboxRing::over(&USER_SERVICE_INBOX[slot]));
        }
    }

    /// Give test slot `slot` the caller's ring, as `InboxSpec::Caller` would.
    pub(in crate::shim) fn bind_caller_ring_for_test(slot: usize, ring: &'static InboxRing) {
        bind_ring(slot, *ring);
    }

    /// Simulate a service request callback by enqueuing into the buffer ring:
    /// the producer half of `queryable_callback`, ring-full drop and overflow
    /// flag included.
    pub(in crate::shim) fn simulate_service_request(slot: usize, payload: &[u8], keyexpr: &[u8]) {
        bind_shim_ring_for_test(slot);
        let mut buf_ref = ServiceBufferRef::new(slot);
        let buffer = buf_ref.get_mut();

        // The key is not kept (the reply uses the query's own); accepted so
        // callers keep stating which service a simulated request is for.
        let _ = keyexpr;

        // phase-461 W4 -- the SAME two steps `queryable_callback` takes, so a
        // test of the drop counters tests the producer that ships.
        let Some(tail) = admit(buffer) else {
            return;
        };
        let seq = SERVICE_SEQ_COUNTER.fetch_add(1, Ordering::Relaxed);
        store(buffer, tail, payload, seq);
    }

    /// Reset a service buffer to idle state (empty ring).
    /// Hold service slot `slot` for the test and empty it.
    ///
    /// Returns the slot's test lock (`let _slot = reset_service_buffer(slot);`),
    /// the subscriber table's rule (`crate::shim::test_slots`).
    pub(in crate::shim) fn reset_service_buffer(slot: usize) -> crate::shim::test_slots::SlotGuard {
        static SLOT_LOCKS: crate::shim::test_slots::SlotLocks<SERVICE_BUFFER_COUNT> =
            crate::shim::test_slots::SlotLocks::new("service");
        let guard = SLOT_LOCKS.hold(slot);
        clear_service_buffer(slot);
        guard
    }

    /// Empty service slot `slot` without taking its lock: for a test that
    /// already holds it.
    pub(in crate::shim) fn clear_service_buffer(slot: usize) {
        bind_shim_ring_for_test(slot);
        let mut buf_ref = ServiceBufferRef::new(slot);
        let buffer = buf_ref.get_mut();
        buffer.head.store(0, Ordering::Release);
        buffer.tail.store(0, Ordering::Release);
        buffer.drops.reset();
    }

    /// Try to receive a service request from a buffer slot.
    /// Replicates `take_request` logic for testing without a zenoh queryable.
    pub(in crate::shim) fn take_service(
        slot: usize,
        recv_buf: &mut [u8],
    ) -> Result<Option<usize>, TransportError> {
        let buf_ref = ServiceBufferRef::new(slot);
        let buffer = buf_ref.get();

        let head = buffer.head.load(Ordering::Relaxed);
        let tail = buffer.tail.load(Ordering::Acquire);
        if head == tail {
            return Ok(None);
        }
        let ring = buffer.ring;
        let index = head % ring.depth();
        let entry = ring.entry(index);

        if entry.overflow.load(Ordering::Acquire) {
            buffer.head.store(head.wrapping_add(1), Ordering::Release);
            return Err(TransportError::MessageTooLarge);
        }

        let len = entry.len.load(Ordering::Acquire);
        if len > recv_buf.len() {
            buffer.head.store(head.wrapping_add(1), Ordering::Release);
            return Err(TransportError::BufferTooSmall);
        }

        // Safety: Data is valid up to len bytes
        unsafe {
            core::ptr::copy_nonoverlapping(
                ring.slot_ptr(index).cast_const(),
                recv_buf.as_mut_ptr(),
                len,
            );
        }

        buffer.head.store(head.wrapping_add(1), Ordering::Release);
        Ok(Some(len))
    }

    /// Read the sequence number of the next-to-consume request in a slot's ring.
    fn read_service_seq(slot: usize) -> i64 {
        let buf_ref = ServiceBufferRef::new(slot);
        let b = buf_ref.get();
        let head = b.head.load(Ordering::Relaxed);
        b.ring
            .entry(head % b.ring.depth())
            .seq
            .load(Ordering::Acquire)
    }

    /// Test-only: does the slot's request ring hold an unread request?
    fn service_buf_has_request(slot: usize) -> bool {
        let buf_ref = ServiceBufferRef::new(slot);
        let b = buf_ref.get();
        b.head.load(Ordering::Acquire) != b.tail.load(Ordering::Acquire)
    }

    // ========================================================================
    // 37.1: Service buffer bug fix tests
    // ========================================================================

    #[test]
    fn service_buf_oversized_request_clears_has_request() {
        let slot = 6;
        let _slot = reset_service_buffer(slot);

        let payload = [0xABu8; 512];
        simulate_service_request(slot, &payload, b"test/service");

        let mut small_buf = [0u8; 256];
        let result = take_service(slot, &mut small_buf);
        assert!(matches!(result, Err(TransportError::BufferTooSmall)));

        assert!(
            !service_buf_has_request(slot),
            "ring must be drained after BufferTooSmall to avoid stuck state"
        );

        simulate_service_request(slot, b"hello", b"test/service");
        let mut recv_buf = [0u8; 1024];
        let result = take_service(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(5))));
        assert_eq!(&recv_buf[..5], b"hello");

        clear_service_buffer(slot);
    }

    #[test]
    fn service_buf_normal_request_after_stuck_recovery() {
        let slot = 5;
        let _slot = reset_service_buffer(slot);

        simulate_service_request(slot, b"first", b"svc/a");
        let mut buf = [0u8; 1024];
        let result = take_service(slot, &mut buf);
        assert!(matches!(result, Ok(Some(5))));
        assert_eq!(&buf[..5], b"first");

        let result = take_service(slot, &mut buf);
        assert!(matches!(result, Ok(None)));

        simulate_service_request(slot, b"second", b"svc/a");
        let result = take_service(slot, &mut buf);
        assert!(matches!(result, Ok(Some(6))));
        assert_eq!(&buf[..6], b"second");

        clear_service_buffer(slot);
    }

    // ========================================================================
    // 37.1a: Service buffer state machine tests
    // ========================================================================

    /// phase-554 W4 -- a node's lifecycle service is recognised by its NAME and
    /// its TYPE together; a user service that shares an endpoint name is not one.
    #[test]
    fn lifecycle_members_need_the_name_and_the_type() {
        let ty = "lifecycle_msgs::srv::dds_::GetState_";
        assert_eq!(
            lifecycle_member("/ns/lc/get_state", ty),
            Some(("/ns/lc", 1))
        );
        assert_eq!(
            lifecycle_member(
                "/lc/get_transition_graph",
                "lifecycle_msgs::srv::dds_::GetAvailableTransitions_"
            ),
            Some(("/lc", 4))
        );
        // The type decides: a user service called `get_state` is not one.
        assert_eq!(
            lifecycle_member("/lc/get_state", "my_pkg::srv::dds_::GetState_"),
            None
        );
        // Neither is a lifecycle type under another endpoint, nor one with no node.
        assert_eq!(lifecycle_member("/lc/get_state_v2", ty), None);
        assert_eq!(lifecycle_member("/get_state", ty), None);
    }

    /// phase-554 W4 -- a request is routed by the endpoint segment its
    /// `lifecycle_msgs` type segment follows, on humble's and jazzy's keys.
    #[test]
    fn a_lifecycle_request_is_routed_by_its_endpoint() {
        let humble =
            "0/ns/lc/change_state/lifecycle_msgs::srv::dds_::ChangeState_/TypeHashNotSupported";
        assert_eq!(lifecycle_route(humble), Some(0));
        let jazzy =
            "7/lc/get_available_states/lifecycle_msgs::srv::dds_::GetAvailableStates_/RIHS01_ab";
        assert_eq!(lifecycle_route(jazzy), Some(2));
        // No lifecycle type segment, or an endpoint the group does not serve.
        assert_eq!(
            lifecycle_route("0/lc/get_state/my_pkg::srv::dds_::GetState_/x"),
            None
        );
        assert_eq!(
            lifecycle_route("0/lc/reset/lifecycle_msgs::srv::dds_::Reset_/x"),
            None
        );
    }

    /// phase-554 W4 -- one group per node: the same node finds its group again,
    /// another node gets its own, and a freed group is reused.
    #[test]
    fn server_slots_pack_round_trips() {
        for ring in [
            None,
            Some((ShimFamily::UserService, 0)),
            Some((ShimFamily::Action, 3)),
            Some((ShimFamily::Builtin, 0x3fff)),
        ] {
            let slots = ServerSlots {
                session_index: 0,
                header: 0x7fff,
                ring,
            };
            assert_eq!(ServerSlots::unpack(0, slots.pack()), Some(slots));
        }
        assert_eq!(ServerSlots::unpack(0, 0), None);
    }

    /// Claim a header and a ring the way a lifecycle member does, and attach
    /// it to `entry` at `endpoint`. Returns its slots and global header index.
    fn lifecycle_member_slots(entry: &LifecycleGroup, endpoint: usize) -> (ServerSlots, usize) {
        let header = NEXT_SERVICE_BUFFER_INDEX[0].claim().expect("a free header");
        let (_ring, from) = draw_shim_ring(0, ShimFamily::Builtin).expect("a free ring");
        entry.members[endpoint].store(header + 1, Ordering::Release);
        (
            ServerSlots {
                session_index: 0,
                header,
                ring: Some(from),
            },
            header,
        )
    }

    /// Whether a member's header and ring are both still held.
    fn held(slots: &ServerSlots) -> bool {
        let ring = match slots.ring {
            Some((ShimFamily::UserService, i)) => NEXT_USER_SERVICE_INBOX[0].is_used(i),
            Some((ShimFamily::Action, i)) => NEXT_ACTION_INBOX[0].is_used(i),
            Some((ShimFamily::Builtin, i)) => NEXT_BUILTIN_INBOX[0].is_used(i),
            None => true,
        };
        NEXT_SERVICE_BUFFER_INDEX[0].is_used(slots.header) && ring
    }

    /// GitHub #7500 -- members dropped before the owner keep their slots
    /// (the owner's queryable could still route a request to them) until the
    /// owner leaves; members dropped after it release their own.
    #[test]
    fn lifecycle_members_release_their_slots_in_either_drop_order() {
        let entry = LifecycleGroup::new();

        // Members first, then the owner.
        let owner = lifecycle_member_slots(&entry, 0);
        let members: [_; 4] = core::array::from_fn(|i| lifecycle_member_slots(&entry, i + 1));
        for (ep, (slots, index)) in members.iter().enumerate() {
            leave_lifecycle_group(&entry, ep + 1, false, *slots, *index);
            assert!(
                held(slots),
                "a member's slots were released while the owner's queryable could still \
                 route to it"
            );
        }
        leave_lifecycle_group(&entry, 0, true, owner.0, owner.1);
        assert!(!held(&owner.0));
        for (slots, _) in &members {
            assert!(
                !held(slots),
                "the owner left and a member's slots stayed held"
            );
        }
        assert!(entry.members.iter().all(|m| m.load(Ordering::SeqCst) == 0));
        assert!(entry.retired.iter().all(|r| r.load(Ordering::SeqCst) == 0));
        assert!(!entry.in_use.load(Ordering::SeqCst));

        // The owner first, then the members.
        let owner = lifecycle_member_slots(&entry, 0);
        let members: [_; 4] = core::array::from_fn(|i| lifecycle_member_slots(&entry, i + 1));
        leave_lifecycle_group(&entry, 0, true, owner.0, owner.1);
        for (ep, (slots, index)) in members.iter().enumerate() {
            assert!(held(slots));
            leave_lifecycle_group(&entry, ep + 1, false, *slots, *index);
            assert!(
                !held(slots),
                "a member left after its owner and kept its slots"
            );
        }
    }

    #[test]
    fn each_node_has_one_lifecycle_group() {
        // A session index no other test of this module uses for groups.
        let session = ZPICO_MAX_SESSIONS - 1;
        let a = node_hash("/ns/a");
        assert_eq!(
            a,
            node_hash("ns/a"),
            "surrounding slashes name the same node"
        );
        let (ga, fresh) = lifecycle_group_for(session, a).expect("a group for /ns/a");
        assert!(fresh);
        assert_eq!(lifecycle_group_for(session, a), Some((ga, false)));
        let (gb, fresh) =
            lifecycle_group_for(session, node_hash("/ns/b")).expect("a group for /ns/b");
        assert!(fresh);
        assert_ne!(ga, gb);
        // Leaving frees both entries for the next image of this test run.
        LIFECYCLE_GROUPS[ga].in_use.store(false, Ordering::Release);
        LIFECYCLE_GROUPS[gb].in_use.store(false, Ordering::Release);
    }

    #[test]
    fn svc_buf_idle_poll() {
        let slot = 0;
        let _slot = reset_service_buffer(slot);

        let mut buf = [0u8; 1024];
        let result = take_service(slot, &mut buf);
        assert!(matches!(result, Ok(None)));

        assert!(!service_buf_has_request(slot));
    }

    #[test]
    fn svc_buf_normal_request() {
        let slot = 1;
        let _slot = reset_service_buffer(slot);

        simulate_service_request(slot, b"request_data", b"svc/test");

        assert!(service_buf_has_request(slot));

        let mut recv_buf = [0u8; 1024];
        let result = take_service(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(12))));
        assert_eq!(&recv_buf[..12], b"request_data");

        assert!(!service_buf_has_request(slot));
    }

    #[test]
    fn svc_buf_max_payload() {
        let slot = 2;
        let _slot = reset_service_buffer(slot);

        // Exactly 1024 bytes = max capacity
        let payload = [0xCCu8; 1024];
        simulate_service_request(slot, &payload, b"svc/big");

        let mut recv_buf = [0u8; 1024];
        let result = take_service(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(1024))));
        assert_eq!(&recv_buf, &payload);
    }

    #[test]
    fn svc_buf_caller_too_small_recovery() {
        let slot = 3;
        let _slot = reset_service_buffer(slot);

        // Store 512 bytes, receive into 256-byte buffer
        let payload = [0xDDu8; 512];
        simulate_service_request(slot, &payload, b"svc/test");

        let mut small_buf = [0u8; 256];
        let result = take_service(slot, &mut small_buf);
        assert!(matches!(result, Err(TransportError::BufferTooSmall)));

        // Oversized head entry dropped → ring drained.
        assert!(!service_buf_has_request(slot));

        // Next request accepted
        simulate_service_request(slot, b"ok", b"svc/test");
        let mut recv_buf = [0u8; 1024];
        let result = take_service(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(2))));
        assert_eq!(&recv_buf[..2], b"ok");
    }

    #[test]
    fn svc_buf_ring_buffers_unread() {
        // Phase 237 follow-up — two requests arriving before a drain are both
        // buffered in the ring (in order), not overwritten (the old single-buffer
        // behaviour dropped the first).
        let slot = 4;
        let _slot = reset_service_buffer(slot);

        simulate_service_request(slot, b"first_req", b"svc/a");
        simulate_service_request(slot, b"second_req", b"svc/a");

        let mut recv_buf = [0u8; 1024];
        let r1 = take_service(slot, &mut recv_buf);
        assert!(matches!(r1, Ok(Some(9))));
        assert_eq!(&recv_buf[..9], b"first_req");

        let r2 = take_service(slot, &mut recv_buf);
        assert!(matches!(r2, Ok(Some(10))));
        assert_eq!(&recv_buf[..10], b"second_req");

        assert!(!service_buf_has_request(slot));
    }

    #[test]
    fn svc_buf_double_consume() {
        let slot = 0;
        let _slot = reset_service_buffer(slot);

        simulate_service_request(slot, b"once", b"svc/a");

        let mut recv_buf = [0u8; 1024];
        let result = take_service(slot, &mut recv_buf);
        assert!(matches!(result, Ok(Some(4))));

        let result = take_service(slot, &mut recv_buf);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn svc_buf_sequence_numbers() {
        let slot = 7;
        let _slot = reset_service_buffer(slot);

        // Three sequential requests — sequence numbers should increment
        simulate_service_request(slot, b"r1", b"svc/a");
        let seq1 = read_service_seq(slot);

        // Consume before next request
        let mut buf = [0u8; 1024];
        let _ = take_service(slot, &mut buf);

        simulate_service_request(slot, b"r2", b"svc/a");
        let seq2 = read_service_seq(slot);
        let _ = take_service(slot, &mut buf);

        simulate_service_request(slot, b"r3", b"svc/a");
        let seq3 = read_service_seq(slot);
        let _ = take_service(slot, &mut buf);

        assert!(seq2 > seq1, "seq2 ({seq2}) should be > seq1 ({seq1})");
        assert!(seq3 > seq2, "seq3 ({seq3}) should be > seq2 ({seq2})");
    }

    #[test]
    fn svc_buf_all_slots_independent() {
        let slot_a = 0;
        let slot_b = 7;
        let _slot_a = reset_service_buffer(slot_a);
        let _slot_b = reset_service_buffer(slot_b);

        simulate_service_request(slot_a, b"req_zero", b"svc/0");
        simulate_service_request(slot_b, b"req_seven", b"svc/7");

        // Consume slot_b first
        let mut recv_buf = [0u8; 1024];
        let result = take_service(slot_b, &mut recv_buf);
        assert!(matches!(result, Ok(Some(9))));
        assert_eq!(&recv_buf[..9], b"req_seven");

        // slot_a still has its request
        assert!(service_buf_has_request(slot_a));

        let result = take_service(slot_a, &mut recv_buf);
        assert!(matches!(result, Ok(Some(8))));
        assert_eq!(&recv_buf[..8], b"req_zero");
    }

    // ========================================================================
    // phase-461 W4: an inbox drop is counted and said once
    // ========================================================================

    /// One slot of 64 bytes: the smallest ring that can be full, and a slot a
    /// 200-byte request cannot fit.
    static DEPTH1_STORAGE: InboxStorage<64, 1> = InboxStorage::new();
    static DEPTH1_RING: InboxRing = InboxRing::over(&DEPTH1_STORAGE);

    /// Below `CALLER_SLOT`, above every slot the older tests use (0..=7).
    const DROP_SLOT: usize = SERVICE_BUFFER_COUNT - 2;

    fn drop_slot_fresh() -> (crate::shim::test_slots::SlotGuard, ServiceBufferRef) {
        const {
            assert!(
                DROP_SLOT >= 8,
                "DROP_SLOT (SERVICE_BUFFER_COUNT - 2) collides with the slots the older tests use"
            )
        };
        let guard = reset_service_buffer(DROP_SLOT);
        bind_caller_ring_for_test(DROP_SLOT, &DEPTH1_RING);
        clear_service_buffer(DROP_SLOT);
        (guard, ServiceBufferRef::new(DROP_SLOT))
    }

    /// Two requests in one batch at depth 1: the second is the ring-full drop.
    /// Counted once per request, said once per EPISODE -- a ring that stays
    /// full is one line, and only a request that gets in ends the episode.
    #[test]
    fn a_full_ring_drop_is_counted_and_said_once_per_episode() {
        let (_slot, slot) = drop_slot_fresh();
        let drops = &slot.get().drops;
        let mut said = DropAnnouncer::default();
        let mut recv = [0u8; 64];

        simulate_service_request(DROP_SLOT, b"first", b"svc/drop");
        simulate_service_request(DROP_SLOT, b"second", b"svc/drop");
        assert_eq!(
            drops.stats(),
            InboxDropStats {
                ring_full: 1,
                overflow: 0
            }
        );
        assert_eq!(
            said.take(drops),
            [Some(DropAnnouncement::RingFull { dropped: 1 }), None]
        );
        assert_eq!(said.take(drops), [None, None], "said once, not per read");

        // Still full: three more go, in the SAME episode -- counted, not said.
        for _ in 0..3 {
            simulate_service_request(DROP_SLOT, b"more", b"svc/drop");
        }
        assert_eq!(drops.stats().ring_full, 4);
        assert_eq!(said.take(drops), [None, None]);

        // The buffered request is the first one: the drop kept order.
        assert!(matches!(take_service(DROP_SLOT, &mut recv), Ok(Some(5))));
        assert_eq!(&recv[..5], b"first");

        // A request that gets in ends the episode; the next drop starts one.
        simulate_service_request(DROP_SLOT, b"in", b"svc/drop");
        simulate_service_request(DROP_SLOT, b"out", b"svc/drop");
        assert_eq!(
            said.take(drops),
            [Some(DropAnnouncement::RingFull { dropped: 5 }), None]
        );
    }

    /// A request larger than the slot is counted as an overflow and keeps its
    /// LENGTH, so both numbers can be said: the request's and the slot's.
    #[test]
    fn an_oversized_request_is_counted_with_its_length() {
        let (_slot, slot) = drop_slot_fresh();
        let drops = &slot.get().drops;
        let mut said = DropAnnouncer::default();
        let mut recv = [0u8; 64];
        let big = [0xEEu8; 200];

        simulate_service_request(DROP_SLOT, &big, b"svc/drop");
        assert_eq!(
            drops.stats(),
            InboxDropStats {
                ring_full: 0,
                overflow: 1
            }
        );
        assert_eq!(
            said.take(drops),
            [
                None,
                Some(DropAnnouncement::Overflow {
                    dropped: 1,
                    request_len: 200
                })
            ]
        );
        let ring = ServiceBufferRef::new(DROP_SLOT).get().ring;
        let head = ServiceBufferRef::new(DROP_SLOT)
            .get()
            .head
            .load(Ordering::Acquire);
        assert_eq!(
            ring.entry(head % ring.depth()).len.load(Ordering::Acquire),
            200,
            "the flagged entry keeps the length the take reports"
        );
        assert!(matches!(
            take_service(DROP_SLOT, &mut recv),
            Err(TransportError::MessageTooLarge)
        ));

        // A second oversize request is the same episode: counted, not said.
        simulate_service_request(DROP_SLOT, &big, b"svc/drop");
        let _ = take_service(DROP_SLOT, &mut recv);
        assert_eq!(drops.stats().overflow, 2);
        assert_eq!(said.take(drops), [None, None]);

        // One that fits ends it; the next oversize request starts another.
        simulate_service_request(DROP_SLOT, b"fits", b"svc/drop");
        let _ = take_service(DROP_SLOT, &mut recv);
        simulate_service_request(DROP_SLOT, &big[..65], b"svc/drop");
        assert_eq!(
            said.take(drops),
            [
                None,
                Some(DropAnnouncement::Overflow {
                    dropped: 3,
                    request_len: 65
                })
            ]
        );
    }

    /// Re-binding a header (a new server on it) starts its counts at zero.
    #[test]
    fn binding_a_ring_resets_its_drop_counts() {
        let (_slot, slot) = drop_slot_fresh();
        let drops = &slot.get().drops;
        simulate_service_request(DROP_SLOT, b"a", b"svc/drop");
        simulate_service_request(DROP_SLOT, b"b", b"svc/drop");
        assert_eq!(drops.stats().ring_full, 1);
        bind_caller_ring_for_test(DROP_SLOT, &DEPTH1_RING);
        assert_eq!(drops.stats(), InboxDropStats::default());
        assert_eq!(DropAnnouncer::default().take(drops), [None, None]);
    }

    // ========================================================================
    // phase-461 W1: the ring is a header over caller-visible storage
    // ========================================================================

    /// A family that knows its bound brings its own storage. 300-byte slots,
    /// two deep: neither number is a shim default, so a read that lands here
    /// used the caller's geometry and not the crate's.
    static CALLER_STORAGE: InboxStorage<300, 2> = InboxStorage::new();
    static CALLER_RING: InboxRing = InboxRing::over(&CALLER_STORAGE);

    /// The header slot the caller-ring test binds: the last one, above every
    /// slot the older tests in this module and in `shim/mod.rs` use (0..=7).
    const CALLER_SLOT: usize = SERVICE_BUFFER_COUNT - 1;

    #[test]
    fn an_inbox_ring_carries_the_callers_geometry() {
        assert!(CALLER_RING.is_bound());
        assert_eq!(CALLER_RING.slot_bytes(), 300);
        assert_eq!(CALLER_RING.depth(), 2);
        assert!(CALLER_RING.is_over(&CALLER_STORAGE));
        assert_eq!(CALLER_RING.storage_bytes(), InboxStorage::<300, 2>::BYTES);
        assert_eq!(
            InboxStorage::<300, 2>::BYTES,
            2 * (300 + core::mem::size_of::<InboxEntry>()),
            "a ring costs depth x (slot + entry); the entry is the 12 B of len, seq, overflow"
        );
        assert_ne!(
            (SERVICE_INBOX_BYTES, SERVICE_INBOX_DEPTH),
            (300, 2),
            "the caller's geometry must differ from the shim's for the test below to mean anything"
        );
    }

    #[test]
    fn a_caller_ring_receives_at_its_own_depth_and_slot_size() {
        // A const block, because the condition is a constant: clippy's
        // `assertions_on_constants` refuses the runtime form, and the compile-time
        // one is what this check wanted anyway. The interpolated value goes with
        // it -- a const panic message cannot carry format arguments.
        const {
            assert!(
                CALLER_SLOT >= 8,
                "CALLER_SLOT (SERVICE_BUFFER_COUNT - 1) collides with the slots the older tests use"
            )
        };
        let _caller_slot = reset_service_buffer(CALLER_SLOT);
        bind_caller_ring_for_test(CALLER_SLOT, &CALLER_RING);
        clear_service_buffer(CALLER_SLOT);
        assert!(
            ServiceBufferRef::new(CALLER_SLOT)
                .get()
                .ring
                .is_over(&CALLER_STORAGE),
            "reset must keep a caller binding"
        );

        // Slot size is the caller's: 300 bytes land, 301 overflow.
        let fits = [0x5Au8; 300];
        simulate_service_request(CALLER_SLOT, &fits, b"svc/caller");
        let mut recv = [0u8; 512];
        assert!(matches!(
            take_service(CALLER_SLOT, &mut recv),
            Ok(Some(300))
        ));
        assert_eq!(&recv[..300], &fits[..]);

        let too_big = [0xA5u8; 301];
        simulate_service_request(CALLER_SLOT, &too_big, b"svc/caller");
        assert!(matches!(
            take_service(CALLER_SLOT, &mut recv),
            Err(TransportError::MessageTooLarge)
        ));
        assert!(!service_buf_has_request(CALLER_SLOT));

        // Depth is the caller's: two are held, the third is the ring-full drop.
        simulate_service_request(CALLER_SLOT, b"one", b"svc/caller");
        simulate_service_request(CALLER_SLOT, b"two", b"svc/caller");
        simulate_service_request(CALLER_SLOT, b"three", b"svc/caller");
        assert!(matches!(take_service(CALLER_SLOT, &mut recv), Ok(Some(3))));
        assert_eq!(&recv[..3], b"one");
        assert!(matches!(take_service(CALLER_SLOT, &mut recv), Ok(Some(3))));
        assert_eq!(&recv[..3], b"two");
        assert!(matches!(take_service(CALLER_SLOT, &mut recv), Ok(None)));

        // And the bytes are the caller's: read them back off the static.
        simulate_service_request(CALLER_SLOT, b"mine", b"svc/caller");
        let head = ServiceBufferRef::new(CALLER_SLOT)
            .get()
            .head
            .load(Ordering::Acquire);
        let index = head % CALLER_RING.depth();
        // SAFETY: a test-only read of the caller's storage after the producer
        // published the slot; nothing writes it until it is taken below.
        let landed =
            unsafe { core::slice::from_raw_parts(CALLER_RING.slot_ptr(index).cast_const(), 4) };
        assert_eq!(landed, b"mine");
        let _ = take_service(CALLER_SLOT, &mut recv);
    }

    /// The shim's tables at their defaults ARE the single table this phase
    /// split: one ring per header between them, each `NROS_SERVICE_INBOX_DEPTH`
    /// x `NROS_SERVICE_INBOX_BYTES`, and the old name still spells the size.
    #[test]
    fn the_shim_tables_are_the_single_table_by_default() {
        assert_eq!(SERVICE_INBOX_DEPTH, SERVICE_REQUEST_RING_DEPTH);
        assert_eq!(
            SERVICE_INBOX_BYTES,
            crate::config::SERVICE_BUFFER_SIZE,
            "SERVICE_BUFFER_SIZE is the one-release alias of NROS_SERVICE_INBOX_BYTES"
        );
        assert_eq!(
            USER_SERVICE_INBOX_COUNT + ACTION_INBOX_COUNT,
            SERVICE_BUFFER_COUNT,
            "one ring per header, between the two tables"
        );
        let rings =
            core::mem::size_of_val(&USER_SERVICE_INBOX) + core::mem::size_of_val(&ACTION_INBOX);
        let user = USER_SERVICE_INBOX_COUNT
            * InboxStorage::<SERVICE_INBOX_BYTES, SERVICE_INBOX_DEPTH>::BYTES;
        let action =
            ACTION_INBOX_COUNT * InboxStorage::<ACTION_INBOX_BYTES, ACTION_INBOX_DEPTH>::BYTES;
        assert_eq!(
            rings,
            user + action,
            "the tables are priced by their own formula"
        );
        // This test build states no knob and declares nothing, so the crate
        // defaults are in force: 4 x 1024 per queryable, every queryable, and
        // an empty action table.
        assert_eq!(
            (
                SERVICE_INBOX_BYTES,
                SERVICE_INBOX_DEPTH,
                ACTION_INBOX_QUERYABLES
            ),
            (1024, 4, 0),
            "the crate defaults are today's single table (set a knob and this test is not the gate)"
        );
        assert_eq!(ACTION_INBOX_COUNT, 0);
        assert_eq!(
            rings,
            SERVICE_BUFFER_COUNT * 4 * (1024 + core::mem::size_of::<InboxEntry>()),
            "the ring bytes are exactly what the inline [ServiceRequestSlot; 4] arrays held"
        );
        // The per-queryable header no longer embeds a ring.
        assert!(core::mem::size_of::<ServiceBuffer>() < SERVICE_INBOX_BYTES);
    }

    /// phase-461 W2b -- a parameter- or lifecycle-named queryable selects the
    /// builtin table, and a look-alike user service does not.
    ///
    /// The eleven are matched as a whole last segment under a node FQN. The
    /// negatives are the mis-detections that a `contains` would wave through:
    /// a longer name with the endpoint as a prefix or a suffix, the endpoint
    /// as an inner segment, and the bare endpoint with no node in front.
    #[test]
    fn the_builtin_endpoints_are_matched_whole_and_under_a_node() {
        // `heapless` and not `format!`: this crate is `no_std` and its test
        // build has no allocator either.
        fn name(parts: &[&str]) -> heapless::String<128> {
            let mut s = heapless::String::new();
            for p in parts {
                s.push_str(p).expect("service name fits 128 bytes");
            }
            s
        }
        for endpoint in BUILTIN_SERVICE_ENDPOINTS {
            let under_node = name(&["/island/planner/", endpoint]);
            assert!(
                is_builtin_service(&under_node),
                "{endpoint} under a node FQN is a builtin service"
            );
            assert!(
                matches!(inbox_for(&under_node), InboxSpec::Builtin),
                "{endpoint} selects the builtin table"
            );
            assert!(
                is_builtin_service(&name(&["/planner/", endpoint])),
                "{endpoint} under a node with no namespace is a builtin service"
            );
            // The look-alikes a `contains` would wave through.
            for parts in [
                &["/island/planner/", endpoint, "_v2"][..],
                &["/island/planner/my_", endpoint][..],
                &["/island/planner/", endpoint, "/extra"][..],
                &["/", endpoint][..],
                &[endpoint][..],
            ] {
                let n = name(parts);
                assert!(
                    !is_builtin_service(&n),
                    "{n} is a user service, not a builtin one"
                );
                assert!(
                    matches!(inbox_for(&n), InboxSpec::UserService),
                    "{n} selects the user-service table"
                );
            }
        }
        // An action channel is neither, and is selected first.
        assert!(!is_builtin_service("/island/dock/_action/send_goal"));
        assert!(matches!(
            inbox_for("/island/dock/_action/send_goal"),
            InboxSpec::Action
        ));
    }

    /// The capability half of the same guard: the builtin TABLE is empty
    /// unless the image's own declaration left slots to the runtime, so on a
    /// build that declares nothing -- this one -- a parameter-named queryable
    /// draws exactly the ring it draws today.
    #[test]
    fn an_undeclared_image_has_no_builtin_table() {
        assert_eq!(
            DECLARED_APP_QUERYABLES, None,
            "this test build declares no application service surface"
        );
        assert_eq!(BUILTIN_INBOX_PER_SESSION, 0);
        assert_eq!(BUILTIN_INBOX_COUNT, 0);
        assert_eq!(core::mem::size_of_val(&BUILTIN_INBOX), 0);
        assert_eq!(
            USER_SERVICE_INBOX_PER_SESSION + ACTION_INBOX_PER_SESSION,
            ZPICO_MAX_QUERYABLES,
            "with no builtin share the partition is W1's, byte for byte"
        );
        let (ring, from) = draw_shim_ring(0, ShimFamily::Builtin).expect("a user ring is spare");
        assert_eq!(from.0, ShimFamily::UserService);
        assert_eq!(
            (ring.slot_bytes(), ring.depth()),
            (SERVICE_INBOX_BYTES, SERVICE_INBOX_DEPTH)
        );
        release_shim_ring(0, from);
        assert_eq!(NEXT_USER_SERVICE_INBOX[0].live(), 0);
        assert_eq!(NEXT_BUILTIN_INBOX[0].live(), 0);
    }

    /// The three tables still hold exactly one ring per header, which is what
    /// makes the fallback above total.
    #[test]
    fn the_three_tables_hold_one_ring_per_header() {
        assert_eq!(
            USER_SERVICE_INBOX_COUNT + ACTION_INBOX_COUNT + BUILTIN_INBOX_COUNT,
            SERVICE_BUFFER_COUNT
        );
    }

    /// On an image that declares no action server the action table is empty,
    /// and an action queryable draws a user ring: today's behaviour, byte for
    /// byte, until W3 prices the families apart.
    #[test]
    fn an_action_queryable_draws_a_user_ring_when_its_table_is_empty() {
        assert_eq!(
            ACTION_INBOX_PER_SESSION, 0,
            "this test build declares no action server"
        );
        let (ring, from) = draw_shim_ring(0, ShimFamily::Action).expect("a user ring is spare");
        assert_eq!(from.0, ShimFamily::UserService);
        assert_eq!(
            (ring.slot_bytes(), ring.depth()),
            (SERVICE_INBOX_BYTES, SERVICE_INBOX_DEPTH)
        );
        release_shim_ring(0, from);
        assert_eq!(NEXT_USER_SERVICE_INBOX[0].live(), 0);
        assert_eq!(NEXT_ACTION_INBOX[0].live(), 0);
    }
}
