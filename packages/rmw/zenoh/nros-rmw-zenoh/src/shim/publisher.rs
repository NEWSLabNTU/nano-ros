//! ZenohPublisher implementation

use portable_atomic::Ordering;

use nros_rmw::{Publisher, TransportError};

use super::{
    AtomicSeqCounter, Context, KEYEXPR_BUFFER_SIZE, KEYEXPR_STRING_SIZE, LivelinessToken,
    RMW_ATTACHMENT_SIZE, RMW_GID_SIZE,
};
use crate::keyexpr::TopicKeyExpr;

#[cfg(feature = "safety-e2e")]
use super::RMW_ATTACHMENT_SIZE_WITH_CRC;

// ============================================================================
// phase-455 W5 / issue 1341 — TRANSIENT_LOCAL retention, the PUBLISHER half
// ============================================================================

/// Publisher-side transient-local durability, served by query-on-match.
///
/// # What a stock peer actually does, measured rather than recalled
///
/// `rmw_zenoh_cpp` 0.1.9 builds its endpoints on zenoh's `ze_advanced_publisher`
/// / `ze_advanced_subscriber`. Read from a router's own debug log on
/// 2026-09-13, a stock TRANSIENT_LOCAL pair produces exactly this:
///
/// ```text
/// Declare queryable  77/tl_probe/std_msgs::msg::dds_::String_/…/@adv/pub/<zid>/<eid>/_
/// Declare subscriber 77/tl_probe/std_msgs::msg::dds_::String_/…
/// Declare subscriber 77/tl_probe/std_msgs::msg::dds_::String_/…/@adv/pub/**
/// Route query    for 77/tl_probe/std_msgs::msg::dds_::String_/…/@adv/**
/// Route query    for 77/tl_probe/std_msgs::msg::dds_::String_/…/@adv/pub/<zid>/<eid>/_
/// ```
///
/// So the cache of a transient-local publisher is a QUERYABLE at
/// `<topic keyexpr>/@adv/pub/<zid>/<eid>/_`, and a subscriber that joins issues
/// a GLOBAL history query at `<topic keyexpr>/@adv/**` — which INTERSECTS that
/// key. That global query is what serves the case the profile exists for: a
/// client attaching after a goal has already terminated. The per-publisher
/// query beside it is late-joiner detection, driven by a zenoh liveliness token
/// under the same `@adv` prefix, which this module declares on the cache's own
/// key (issue 2366), so a subscription that existed before the publisher --
/// stock or ours -- queries the cache when the token reaches it.
///
/// The reply carries the TOPIC keyexpr, not the queryable's — that is what the
/// cache does and why the advanced subscriber accepts a reply keyexpr differing
/// from the query's.
///
/// # What this does not do
///
/// * **The subscriber half** is not here: it is `shim/subscriber.rs`'s history
///   query at creation (phase-473 W2), which is how a nano-ros subscription
///   gets a latched topic's last value from this cache or a stock one.
/// * **Retain a STREAMED publish.** `publish_streamed` produces its payload
///   through caller callbacks, so it holds no contiguous buffer this module
///   could copy without invoking the producer a second time. It says so once,
///   at WARN, rather than leaving the retention silently behind the live
///   stream. The LOANED path (`commit_slot`) is NOT in this exception — the
///   arena slice is contiguous, so a transient-local publisher retains from it.
/// * **Retain more than `TL_RETAIN_DEPTH` samples.** The depth is the knob
///   `ZPICO_TL_RETAIN_DEPTH`, derived from the deepest `KEEP_LAST(N)` an image
///   declares on a transient-local publisher (issue 1709), else one --
///   `rcl_action_qos_profile_status_default`'s KEEP_LAST(1). `shim/qos.rs`
///   grants a deeper request down to it and ADVERTISES the grant, so the graph
///   never claims a history this does not keep.
pub(super) mod transient_local {
    use super::*;
    use core::{cell::UnsafeCell, ffi::c_void};

    use portable_atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, AtomicUsize};

    use crate::config::{MAX_TL_PUBLISHERS, TL_RETAIN_BYTES};

    /// The widest attachment a retained sample can carry — the same 33 or 37
    /// bytes `publish_raw` builds, so the reply is byte-identical to the live
    /// publication a peer would have received.
    #[cfg(not(feature = "safety-e2e"))]
    const TL_ATTACHMENT_MAX: usize = RMW_ATTACHMENT_SIZE;
    #[cfg(feature = "safety-e2e")]
    const TL_ATTACHMENT_MAX: usize = RMW_ATTACHMENT_SIZE_WITH_CRC;

    /// How many samples one slot retains: `ZPICO_TL_RETAIN_DEPTH`, which an
    /// image that declares its transient-local publishers DERIVES from the
    /// deepest `KEEP_LAST(N)` among them (issue 1709). Never zero: the build
    /// floors it, because a transient-local publisher retaining nothing serves
    /// no late joiner.
    const DEPTH: usize = crate::config::TL_RETAIN_DEPTH as usize;

    /// One publisher's retained HISTORY plus everything its query callback needs
    /// to answer without touching the `ZenohPublisher` that owns it.
    ///
    /// The callback runs on zenoh-pico's read task and is handed only a `void*`
    /// context, so it cannot borrow the publisher; it reads THIS, which is
    /// process-static and outlives any entity.
    ///
    /// The history is a ring of [`DEPTH`] samples: `head` is where the NEXT
    /// sample goes, `count` how many of the slots before it hold one. A late
    /// joiner is answered with all `count` of them, OLDEST FIRST, which is the
    /// order a stock `ze_advanced_subscriber` keeps them in.
    ///
    /// `nros-pool: MAX_TL_PUBLISHERS × (TL_RETAIN_DEPTH × (TL_RETAIN_BYTES +
    /// TL_ATTACHMENT_MAX) + KEYEXPR_BUFFER_SIZE)` — priced because, unlike
    /// `LendArena`, this one is reached by a SHIPPED image: every zenoh action
    /// server retains its `/status`.
    pub(crate) struct RetainSlot {
        /// Claimed by a live TRANSIENT_LOCAL publisher.
        claimed: AtomicBool,
        /// Held across the publisher's write so the read side can tell a
        /// half-written history from a complete one. The two never run on the
        /// same thread — the writer is the application, the reader is the
        /// zenoh-pico read task — and a reader that finds it set declines the
        /// query rather than replying with a torn buffer. A declined query is
        /// the same outcome as no retention yet, which a late joiner already
        /// has to tolerate.
        writing: AtomicBool,
        session: AtomicPtr<zpico_sys::zpico_session_t>,
        /// The queryable's handle as `handle + 1`, 0 = none: an unarmed slot
        /// is then all zeroes, so `TL_SLOTS` sits in `.bss` rather than
        /// costing its whole size in flash as well.
        queryable_plus_one: AtomicI32,
        /// Where the next sample is written, `0..DEPTH`.
        head: AtomicUsize,
        /// How many complete samples the ring holds, `0..=DEPTH`.
        count: AtomicUsize,
        lens: [AtomicUsize; DEPTH],
        att_lens: [AtomicUsize; DEPTH],
        // Issue 3107.
        /// The zenoh source sequence number each retained
        /// sample's put carried, so its reply carries the same one, and the
        /// `@adv` entity id both are stamped under.
        sns: [AtomicU32; DEPTH],
        eid: AtomicU32,
        /// How many publishes were too large to retain. Read by
        /// [`RetainSlot::oversize_drops`] so a test can assert the refusal
        /// rather than grep a log line.
        oversize: AtomicU32,
        data: UnsafeCell<[[u8; TL_RETAIN_BYTES]; DEPTH]>,
        att: UnsafeCell<[[u8; TL_ATTACHMENT_MAX]; DEPTH]>,
        /// The TOPIC keyexpr, null-terminated — what the reply is sent on.
        reply_keyexpr: UnsafeCell<[u8; KEYEXPR_BUFFER_SIZE]>,
    }

    // SAFETY: the three `UnsafeCell` buffers are written only by the slot's
    // owning publisher, between `writing = true` and `writing = false`, and read
    // only by the query callback, which returns early while `writing` is set.
    unsafe impl Sync for RetainSlot {}

    impl RetainSlot {
        const fn new() -> Self {
            Self {
                claimed: AtomicBool::new(false),
                writing: AtomicBool::new(false),
                session: AtomicPtr::new(core::ptr::null_mut()),
                queryable_plus_one: AtomicI32::new(0),
                head: AtomicUsize::new(0),
                count: AtomicUsize::new(0),
                lens: [const { AtomicUsize::new(0) }; DEPTH],
                att_lens: [const { AtomicUsize::new(0) }; DEPTH],
                sns: [const { AtomicU32::new(0) }; DEPTH],
                eid: AtomicU32::new(0),
                oversize: AtomicU32::new(0),
                data: UnsafeCell::new([[0u8; TL_RETAIN_BYTES]; DEPTH]),
                att: UnsafeCell::new([[0u8; TL_ATTACHMENT_MAX]; DEPTH]),
                reply_keyexpr: UnsafeCell::new([0u8; KEYEXPR_BUFFER_SIZE]),
            }
        }

        /// How many publishes this slot refused to retain because they exceeded
        /// `ZPICO_TL_RETAIN_BYTES`.
        pub(crate) fn oversize_drops(&self) -> u32 {
            self.oversize.load(Ordering::Relaxed)
        }

        /// How many samples a late joiner would be sent now.
        #[cfg(test)]
        pub(crate) fn retained(&self) -> usize {
            self.count.load(Ordering::Acquire)
        }

        /// The ring's indices, OLDEST FIRST, for `count` samples written up to
        /// (not including) `head`.
        fn oldest_first(head: usize, count: usize) -> impl Iterator<Item = usize> {
            oldest_first_in(DEPTH, head, count)
        }
    }

    /// [`RetainSlot::oldest_first`] for any ring depth, so the arithmetic is
    /// testable at depths the unit-test build does not configure.
    fn oldest_first_in(depth: usize, head: usize, count: usize) -> impl Iterator<Item = usize> {
        (0..count).map(move |i| (head + depth - count + i) % depth)
    }

    /// The process-wide retention pool.
    ///
    /// Length is `ZPICO_MAX_TL_PUBLISHERS`, which an image that declares its
    /// endpoints DERIVES — zero included. A zero-length pool is legal and
    /// costs nothing: [`claim`] iterates an empty range and returns `None`, and
    /// `ZenohPublisher::new` turns that into a refusal naming the knob. Nothing
    /// here indexes the pool without having been handed an index by `claim`,
    /// which is the condition `check-c-array-pool-floors` requires of the C
    /// arrays one language over before it allows a zero (issues 1015, 1033).
    pub(crate) static TL_SLOTS: [RetainSlot; MAX_TL_PUBLISHERS] =
        [const { RetainSlot::new() }; MAX_TL_PUBLISHERS];

    /// Entity ids for the `@adv` keyexpr. Only has to be unique within this
    /// session's own `@adv` namespace, which is keyed by our zid.
    static NEXT_ADV_EID: AtomicU32 = AtomicU32::new(0);

    pub(crate) fn next_adv_eid() -> u32 {
        NEXT_ADV_EID.fetch_add(1, Ordering::Relaxed)
    }

    // Issue 3107.
    /// Record the `@adv` entity id a slot's replies are stamped
    /// under; the publisher's puts are stamped under the same one.
    pub(crate) fn set_eid(slot: usize, eid: u32) {
        TL_SLOTS[slot].eid.store(eid, Ordering::Relaxed);
    }

    // Issue 3107.
    /// The source sequence number the publisher's last put
    /// carried, or 0 when it carried none (stamping failed to arm). A reply
    /// stamped 0 is still a valid sequence number to a stock subscriber.
    pub(crate) fn last_sn(slot: usize, publisher: i32) -> u32 {
        let session = TL_SLOTS[slot].session.load(Ordering::Acquire);
        if session.is_null() || publisher < 0 {
            return 0;
        }
        let mut sn = 0u32;
        // SAFETY: `session` is the live session this slot was armed with, and
        // `sn` outlives the call.
        let rc = unsafe { zpico_sys::zpico_publisher_source_sn(session, publisher, &mut sn) };
        if rc < 0 { 0 } else { sn }
    }

    /// Claim a free retention slot, or `None` when the pool is full.
    pub(crate) fn claim() -> Option<usize> {
        TL_SLOTS.iter().position(|s| {
            s.claimed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        })
    }

    /// Return a slot. The caller must have undeclared its queryable first.
    pub(crate) fn release(slot: usize) {
        let s = &TL_SLOTS[slot];
        s.count.store(0, Ordering::Release);
        s.head.store(0, Ordering::Relaxed);
        s.oversize.store(0, Ordering::Relaxed);
        s.session.store(core::ptr::null_mut(), Ordering::Release);
        s.queryable_plus_one.store(0, Ordering::Release);
        s.claimed.store(false, Ordering::Release);
    }

    /// Wire a claimed slot to the session and queryable that will answer for
    /// it, and to the keyexpr its replies go out on.
    pub(crate) fn arm(
        slot: usize,
        session: *mut zpico_sys::zpico_session_t,
        queryable: i32,
        reply_keyexpr: &[u8],
    ) {
        let s = &TL_SLOTS[slot];
        // SAFETY: called from `ZenohPublisher::new` before the queryable handle
        // is published below, so no callback can be reading this slot yet.
        let ke = unsafe { &mut *s.reply_keyexpr.get() };
        let n = reply_keyexpr.len().min(KEYEXPR_BUFFER_SIZE - 1);
        ke[..n].copy_from_slice(&reply_keyexpr[..n]);
        ke[n] = 0;
        s.session.store(session, Ordering::Release);
        // LAST: a non-negative handle is what the callback treats as "this slot
        // is answerable".
        s.queryable_plus_one
            .store(queryable.max(-1).saturating_add(1), Ordering::Release);
    }

    /// Retain one sample as the NEWEST of the history, evicting the oldest
    /// when the ring is full. Returns `false` when it did not fit, in which
    /// case the WHOLE history is dropped rather than left in place: a late
    /// joiner served the previous samples under a KEEP_LAST(N) promise would
    /// be told they are the last N, and they are not — while nothing is a
    /// condition it can detect.
    pub(crate) fn retain(slot: usize, data: &[u8], attachment: &[u8], sn: u32) -> bool {
        let s = &TL_SLOTS[slot];
        s.writing.store(true, Ordering::Release);
        let fits = data.len() <= TL_RETAIN_BYTES && attachment.len() <= TL_ATTACHMENT_MAX;
        if fits {
            let head = s.head.load(Ordering::Relaxed);
            // SAFETY: `writing` is set, so the query callback declines rather
            // than reading; the only other writer is this publisher.
            unsafe {
                (&mut *s.data.get())[head][..data.len()].copy_from_slice(data);
                (&mut *s.att.get())[head][..attachment.len()].copy_from_slice(attachment);
            }
            s.lens[head].store(data.len(), Ordering::Relaxed);
            s.att_lens[head].store(attachment.len(), Ordering::Relaxed);
            s.sns[head].store(sn, Ordering::Relaxed);
            // Wrapped by comparison, not `% DEPTH`: at the builtin depth of one
            // that is `% 1`, which clippy refuses (`modulo_one`).
            let next = if head + 1 == DEPTH { 0 } else { head + 1 };
            s.head.store(next, Ordering::Relaxed);
            let count = s.count.load(Ordering::Relaxed);
            s.count.store((count + 1).min(DEPTH), Ordering::Release);
        } else {
            s.count.store(0, Ordering::Release);
            s.oversize.store(
                s.oversize.load(Ordering::Relaxed).saturating_add(1),
                Ordering::Relaxed,
            );
        }
        s.writing.store(false, Ordering::Release);
        fits
    }

    /// Reported once per process: the answer and the knob are the same for
    /// every slot, so a line per publisher would be a line per publisher.
    static OVERSIZE_REPORTED: AtomicBool = AtomicBool::new(false);
    /// Its one caller is `publish_streamed`, which is itself
    /// `cfg(not(safety-e2e))` — the streamed path cannot build the trailing
    /// CRC over a payload it never holds contiguously. The gate is on the
    /// REPORTER rather than an `#[allow(dead_code)]` because a dead
    /// `#[allow]` is how a reporter that stops being called goes unnoticed;
    /// under `safety-e2e` there is no streamed publish to report on.
    #[cfg(not(feature = "safety-e2e"))]
    static STREAMED_REPORTED: AtomicBool = AtomicBool::new(false);

    pub(crate) fn report_oversize_once(name: &str, len: usize) {
        if !OVERSIZE_REPORTED.swap(true, Ordering::Relaxed) {
            nros_log::log_warn!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "qos: transient-local publisher '{}' published {} bytes; the retention \
                 slot holds {}. The sample was sent but NOT retained, so a late joiner \
                 gets nothing rather than a truncated message. Raise \
                 NROS_ZENOH_TL_RETAIN_BYTES.",
                name,
                len,
                TL_RETAIN_BYTES
            );
        }
    }

    #[cfg(not(feature = "safety-e2e"))]
    pub(crate) fn report_unretainable_path_once(name: &str, path: &str) {
        if !STREAMED_REPORTED.swap(true, Ordering::Relaxed) {
            nros_log::log_warn!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "qos: transient-local publisher '{}' used the {} path, which holds no \
                 contiguous payload to retain. The sample was sent; the retained one is \
                 unchanged, so a late joiner sees the last sample published through \
                 `publish_raw`.",
                name,
                path
            );
        }
    }

    /// The queryable callback a transient-local publisher declares.
    ///
    /// `ctx` is the slot index. Nothing else is safe to hand it: the callback
    /// outlives no borrow and the pool is static.
    ///
    /// # The reply-slot protocol, and why the order matters
    ///
    /// `query_handler` (C) clones the query into a reply slot BEFORE calling
    /// this, and reclaims that slot afterwards only if nobody took the seq
    /// (issue 0902). So a callback with nothing to say must return WITHOUT
    /// taking the seq — taking it and then not replying is exactly the leak
    /// that made an action server stop answering after four liveliness probes.
    pub(crate) extern "C" fn query_callback(
        _keyexpr: *const core::ffi::c_char,
        _keyexpr_len: usize,
        _payload: *const u8,
        _payload_len: usize,
        ctx: *mut c_void,
    ) {
        let slot = ctx as usize;
        if slot >= MAX_TL_PUBLISHERS {
            return;
        }
        let s = &TL_SLOTS[slot];
        let session = s.session.load(Ordering::Acquire);
        let queryable = s.queryable_plus_one.load(Ordering::Acquire) - 1;
        if session.is_null() || queryable < 0 {
            return;
        }
        // Nothing retained, or a write in flight: decline, and leave the seq
        // for `query_handler` to reclaim.
        let count = s.count.load(Ordering::Acquire);
        if count == 0 || s.writing.load(Ordering::Acquire) {
            return;
        }
        let head = s.head.load(Ordering::Relaxed);
        let seq = unsafe { zpico_sys::zpico_queryable_take_reply_seq(session, queryable) };
        if seq < 0 {
            return;
        }
        // Issue 1709 -- one reply PER retained sample, oldest first, on the
        // one stored query. Every reply but the last KEEPS the query open
        // (`zpico_query_reply_keep`); the last is a plain `zpico_query_reply`,
        // which releases its reply slot, so the slot is freed exactly once on
        // every path -- a failed reply of either kind releases it too, which
        // is why a failure stops the series rather than continuing on a seq
        // that no longer names anything.
        for (i, idx) in RetainSlot::oldest_first(head, count).enumerate() {
            // SAFETY: `count` is non-zero and `writing` is clear, so the ring
            // holds `count` complete samples and the only writer is quiescent.
            let (data, att, ke) = unsafe {
                let len = s.lens[idx].load(Ordering::Relaxed);
                let att_len = s.att_lens[idx].load(Ordering::Relaxed);
                (
                    &(&*s.data.get())[idx][..len],
                    &(&*s.att.get())[idx][..att_len],
                    &*s.reply_keyexpr.get(),
                )
            };
            let last = i + 1 == count;
            // Issue 3107 -- stamped with the source info this sample's put
            // carried, so a stock advanced subscriber that reads the cache
            // twice (its global query, then the per-publisher one the `@adv`
            // token prompts) drops what it already has. `keep` on every
            // reply but the last, as before.
            let eid = s.eid.load(Ordering::Relaxed);
            let sn = s.sns[idx].load(Ordering::Relaxed);
            // `ke` is null-terminated by `arm`, which is the contract the
            // reply's `const char*` takes.
            let rc = unsafe {
                zpico_sys::zpico_query_reply_sourced(
                    session,
                    queryable,
                    seq,
                    ke.as_ptr().cast(),
                    data.as_ptr(),
                    data.len(),
                    att.as_ptr(),
                    att.len(),
                    eid,
                    sn,
                    !last,
                )
            };
            // A failed reply has already released the slot inside the C
            // reply; there is no second chance and nothing a callback on the
            // read task can usefully do about it. The late joiner sees fewer
            // samples, the same outcome as a shorter history.
            if rc < 0 {
                return;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Issue 1709 -- a late joiner is owed the last `count` samples OLDEST
        /// FIRST, across the ring's wrap.
        #[test]
        fn the_history_is_replayed_oldest_first_across_the_wrap() {
            let v = |d, h, c| oldest_first_in(d, h, c).collect::<heapless::Vec<usize, 8>>();
            // Not yet wrapped: three samples written into a five-deep ring.
            assert_eq!(v(5, 3, 3), [0, 1, 2]);
            // Full and wrapped: the oldest is the slot the next write lands on.
            assert_eq!(v(5, 2, 5), [2, 3, 4, 0, 1]);
            // Depth one -- the pre-1709 shape -- is the one slot, whatever head is.
            assert_eq!(v(1, 0, 1), [0]);
            assert_eq!(v(4, 0, 0), [0usize; 0]);
        }

        /// Issue 1709 -- the ring keeps at most `DEPTH` and an oversize publish
        /// drops the whole history rather than leaving a stale tail. Uses the
        /// configured depth, whatever it is; the arithmetic above covers the
        /// others.
        #[test]
        fn retain_keeps_at_most_the_depth_and_an_oversize_publish_clears_it() {
            let Some(slot) = claim() else {
                // A zero-slot pool is legal (see `TL_SLOTS`); nothing to test.
                assert_eq!(MAX_TL_PUBLISHERS, 0);
                return;
            };
            for n in 0..(DEPTH + 3) {
                assert!(retain(slot, &[n as u8], &[], n as u32));
                assert_eq!(TL_SLOTS[slot].retained(), (n + 1).min(DEPTH));
            }
            let too_big = [0u8; TL_RETAIN_BYTES + 1];
            assert!(!retain(slot, &too_big, &[], 0));
            assert_eq!(TL_SLOTS[slot].retained(), 0);
            assert_eq!(TL_SLOTS[slot].oversize_drops(), 1);
            release(slot);
        }
    }
}

// ============================================================================
// ZenohPublisher
// ============================================================================

/// Zenoh publisher wrapping nros-rmw-zenoh ZenohPublisher
///
/// Includes RMW attachment support for rmw_zenoh compatibility.
pub struct ZenohPublisher {
    /// The zenoh publisher this ROS publisher writes through, or `None` for
    /// an ON-DEMAND publisher, which holds no zenoh publisher and
    /// is published only through `Session::publish_on_demand`, as a bare put
    /// on a key built on the stack. The liveliness token, gid and sequence
    /// number below are kept either way, so the graph lists both alike.
    publisher: Option<crate::zpico::Publisher<'static>>,
    /// issue 1437 — the profile `qos::admit` GRANTED for this entity, which is
    /// what [`nros_rmw::Publisher::actual_qos`] answers.
    ///
    /// The shim grants rather than echoes: the depth is clamped to the ring it
    /// actually enforces, reliability is granted as asked (issue 1687 —
    /// BEST_EFFORT is served by any delivery), and a transient-local
    /// publisher advertises the retention depth it really serves. The same
    /// profile goes into the liveliness token a `rmw_zenoh_cpp` peer parses,
    /// so what a caller reads back here and what the graph carries are one
    /// value and cannot disagree.
    ///
    /// No `Unknown` policy appears in it: `admit` either grants a concrete
    /// value or refuses the create, so this backend has an answer for every
    /// field.
    granted_qos: nros_rmw::QoSProfile,
    /// The E2E Data ID every safety tail this publisher seals is seeded with
    /// (`TopicInfo::data_id`); `0` when the endpoint states none.
    // GitHub #6038.
    #[cfg_attr(not(feature = "safety-e2e"), allow(dead_code))]
    data_id: u16,

    /// The 16-byte entity gid stamped into every attachment — issue 1495.
    ///
    /// `rmw_zenoh_cpp`'s derivation: XXH3-128 of this publisher's liveliness
    /// keyexpr, set by the session through [`Self::set_gid`] from the same
    /// keyexpr it declares (`ZenohSession::entity_identity`). All-zero until
    /// then, which is the ABI's spelling for "unknown", never an identity.
    rmw_gid: [u8; RMW_GID_SIZE],
    /// `rmw_gid`'s entry in the image's table of its own publishers, so a
    /// same-image subscriber reads `from_intra_process` (RFC-0125 D2). Freed
    /// with the publisher.
    local_gid: Option<super::local_gids::LocalGid>,
    /// Sequence number counter (atomic for interior mutability)
    sequence_counter: AtomicSeqCounter,
    /// Liveliness token for ROS 2 graph discovery (kept alive for publisher lifetime)
    _liveliness: Option<LivelinessToken>,
    /// Phase 99.F: per-publisher TX arena for SlotLending. Exists only
    /// when the `lending` feature is on.
    #[cfg(feature = "lending")]
    pub(super) lend_arena: lending::LendArena,
    /// Phase 108.C.zenoh.2 — offered-deadline period in ms (`0` =
    /// infinite). Captured from QoS at create time.
    deadline_ms: u32,
    /// Last successful publish timestamp in ms (platform clock).
    last_publish_at_ms: core::cell::Cell<u64>,
    /// Last `OfferedDeadlineMissed` fire timestamp; rate-limits
    /// callbacks to at most one per deadline period.
    last_deadline_fire_ms: core::cell::Cell<u64>,
    /// Cumulative `OfferedDeadlineMissed` count.
    deadline_total: core::cell::Cell<u32>,
    /// Phase 108.A — registered `OfferedDeadlineMissed` callback slot.
    deadline_cb: core::cell::Cell<Option<EventReg>>,
    /// Phase 108.A — registered `LivelinessLost` callback slot.
    liveliness_lost_cb: core::cell::Cell<Option<EventReg>>,
    /// Phase 108.C.zenoh.4-followup — liveliness kind captured from
    /// QoS at create time. `LivelinessLost` only fires when kind is
    /// `ManualByTopic` / `ManualByNode` AND `liveliness_lease_ms > 0`.
    /// AUTOMATIC + NONE never fire — zenoh session keepalive covers
    /// AUTOMATIC; NONE means the app opted out.
    liveliness_kind: nros_rmw::QoSLivelinessPolicy,
    /// Phase 108.C.zenoh.4-followup — liveliness lease in ms. `0` =
    /// infinite (no LivelinessLost firing).
    liveliness_lease_ms: u32,
    /// Phase 108.C.zenoh.4-followup — last `assert_liveliness()` (or
    /// `publish_raw` when liveliness_kind is one of the manual modes)
    /// timestamp in ms.
    last_assert_at_ms: core::cell::Cell<u64>,
    /// Phase 108.C.zenoh.4-followup — last `LivelinessLost` fire
    /// timestamp; rate-limits callbacks to ≤ 1 per lease window.
    last_liveliness_lost_fire_ms: core::cell::Cell<u64>,
    /// Phase 108.C.zenoh.4-followup — cumulative `LivelinessLost` count.
    liveliness_lost_total: core::cell::Cell<u32>,
    /// phase-455 W5 / issue 1341 — present exactly when this publisher was
    /// granted TRANSIENT_LOCAL durability. `None` for a VOLATILE publisher,
    /// which is every publisher in the tree bar an action server's `/status`
    /// and a deliberately latched topic, so the cost is paid by the images
    /// that asked for it.
    retention: Option<TransientLocalRetention>,
    /// The publisher's ROS name, for the one-shot retention diagnostics. A
    /// `&'static str` is not available here (the name is a `&str` on a
    /// `TopicInfo` that does not outlive `new`), and a heapless copy is cheaper
    /// than making every warning site take the name as an argument it does not
    /// have.
    name: heapless::String<KEYEXPR_STRING_SIZE>,
    /// Issue 1972 — `PublicationMatched` / `PublisherIncompatibleType`,
    /// derived from the session's graph cache. Inert until registered.
    matched: super::matched::MatchWatch,
    /// The companion publisher this one also sends every sample through, as
    /// an E2E frame, when its topic is protected with carrier `companion`.
    /// Set by the session after creation (`Self::set_companion`).
    // GitHub #7382.
    #[cfg(all(feature = "safety-e2e", feature = "alloc"))]
    companion: Option<alloc::boxed::Box<CompanionTx>>,
}

/// The sending side of a companion publisher: a publisher on the companion
/// topic, typed `std_msgs/msg/UInt8MultiArray`, the frame counter and a
/// staging buffer the frame is built in (a frame is the message plus 35 bytes,
/// so it cannot be sent from the caller's buffer).
// GitHub #7382.
#[cfg(all(feature = "safety-e2e", feature = "alloc"))]
pub(crate) struct CompanionTx {
    publisher: ZenohPublisher,
    sender: core::cell::Cell<nros_rmw::companion::CompanionSender>,
    staging: core::cell::RefCell<alloc::vec::Vec<u8>>,
}

#[cfg(all(feature = "safety-e2e", feature = "alloc"))]
impl CompanionTx {
    pub(crate) fn new(publisher: ZenohPublisher, data_id: u16) -> Self {
        Self {
            publisher,
            sender: core::cell::Cell::new(nros_rmw::companion::CompanionSender::new(data_id)),
            staging: core::cell::RefCell::new(alloc::vec::Vec::new()),
        }
    }

    /// Send `payload` (the sample just published on the original topic) as
    /// the next frame. The counter moves only for a frame handed to zenoh.
    fn send(&self, payload: &[u8]) -> Result<(), TransportError> {
        let mut staging = self
            .staging
            .try_borrow_mut()
            .map_err(|_| TransportError::WouldBlock)?;
        let len = nros_rmw::companion::message_bytes(payload.len());
        let have = staging.len();
        if have < len {
            staging
                .try_reserve(len - have)
                .map_err(|_| TransportError::BadAlloc)?;
            staging.resize(len, 0);
        }
        let mut sender = self.sender.get();
        // CLOCK_REALTIME, as the frame format states; a port without a wall
        // clock sends 0, which a receiver reads as an age it cannot judge.
        let stamp = u64::try_from(super::wall_clock_ns()).unwrap_or(0);
        let n = sender
            .write_message(stamp, payload, &mut staging)
            .ok_or(TransportError::MessageTooLarge)?;
        nros_rmw::Publisher::publish_raw(&self.publisher, &staging[..n])?;
        self.sender.set(sender);
        Ok(())
    }
}

/// One claimed retention slot plus the queryable that answers from it.
///
/// A struct with its own `Drop` rather than two fields on `ZenohPublisher`,
/// because the ORDER is load-bearing: the queryable must be undeclared before
/// the slot is released, or a query already in flight reads a slot that has
/// been handed to another publisher. Fields drop after the `Drop` body, so the
/// body takes the queryable out and drops it first.
struct TransientLocalRetention {
    slot: usize,
    queryable: Option<crate::zpico::Queryable>,
}

impl Drop for TransientLocalRetention {
    fn drop(&mut self) {
        drop(self.queryable.take());
        transient_local::release(self.slot);
    }
}

/// Phase 108.A — single-slot event registration. cb is `unsafe extern
/// "C" fn` (always Send); user_ctx outlives entity.
#[derive(Clone, Copy)]
struct EventReg {
    cb: nros_rmw::EventCallback,
    user_ctx: *mut core::ffi::c_void,
}

/// Phase 108.C.zenoh — read the platform clock in ms.
///
/// Phase 129.C.3.a — call the canonical `nros_platform_*` C
/// symbol directly instead of routing through `ConcretePlatform`.
/// Drops this crate's `nros-platform/platform-<rtos>` forward.
///
/// The MONOTONIC clock: every reader here measures a duration (deadline QoS,
/// publish and match timing). Issue 2760: it read the wall clock, which is 0
/// on a port without one and steps when the host's clock is set.
pub(super) fn now_ms() -> u64 {
    unsafe extern "C" {
        fn nros_platform_clock_ns() -> u64;
    }
    // The ABI is nanoseconds; this caller wants ms.
    unsafe { nros_platform_clock_ns() / 1_000_000 }
}

/// `topic`'s data keyexpr, built ONCE and NUL-terminated: the key and the
/// byte form the C call takes are one buffer.
///
/// Issue 2694. It used to be built as a `String` and copied into a
/// `[u8; KEYEXPR_BUFFER_SIZE]`, both returned by value and both kept, at
/// three call levels (`ZenohPublisher::new_on`, `declare_data_publisher` and
/// the builder), so publisher creation held about 520 B of key per level.
/// Pass it by reference.
pub(super) struct DataKeyexpr(heapless::String<KEYEXPR_BUFFER_SIZE>);

impl DataKeyexpr {
    /// The key of `topic`, or `TopicNameInvalid` when it does not fit
    /// `KEYEXPR_STRING_SIZE` plus its NUL.
    pub(super) fn of(topic: &nros_rmw::TopicInfo) -> Result<Self, TransportError> {
        // A key that does not fit names another topic once truncated, so it
        // is refused, never built short.
        let mut key = topic
            .try_to_key::<KEYEXPR_BUFFER_SIZE>()
            .ok_or(TransportError::TopicNameInvalid)?;
        if key.len() > KEYEXPR_STRING_SIZE || key.push('\0').is_err() {
            return Err(TransportError::TopicNameInvalid);
        }
        Ok(Self(key))
    }

    /// The key, without the NUL.
    pub(super) fn as_str(&self) -> &str {
        &self.0[..self.0.len() - 1]
    }

    /// The key and its NUL, as the C call takes it.
    pub(super) fn as_nul_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

/// Declare the zenoh publisher on `topic`'s data keyexpr, with the two
/// declare-time options a granted profile decides (express, reliability).
///
/// Issue 2493 -- the ONE declare site, shared by [`ZenohPublisher`] and
/// [`super::NodeTopicWriter`].
pub(super) fn declare_data_publisher(
    context: &Context,
    key: &DataKeyexpr,
    topic: &nros_rmw::TopicInfo,
    qos: &nros_rmw::QoSProfile,
) -> Result<crate::zpico::Publisher<'static>, TransportError> {
    #[cfg(feature = "std")]
    log::debug!("Publisher data keyexpr: {}", key.as_str());

    // Safety: We need to extend the lifetime because ZenohPublisher borrows from Context.
    // This is safe because:
    // 1. ZenohPublisher is stored in ZenohSession which owns the Context
    // 2. The underlying C shim manages its own state
    // 3. We transmute the lifetime to 'static for storage
    let publisher = unsafe {
        let pub_result = context.declare_publisher(
            key.as_nul_bytes(),
            topic.tx_express,
            qos.reliability == nros_rmw::QoSReliabilityPolicy::Reliable,
        );
        match pub_result {
            Ok(p) => core::mem::transmute::<
                crate::zpico::Publisher<'_>,
                crate::zpico::Publisher<'static>,
            >(p),
            Err(e) => return Err(TransportError::from(e)),
        }
    };
    Ok(publisher)
}

/// The rmw_zenoh attachment every publication carries: sequence number,
/// source timestamp (both little-endian), the gid's length and the gid.
pub(super) fn serialize_rmw_attachment(
    seq: i64,
    ts: i64,
    gid: &[u8; RMW_GID_SIZE],
    buf: &mut [u8; RMW_ATTACHMENT_SIZE],
) {
    buf[0..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..16].copy_from_slice(&ts.to_le_bytes());
    // VLE length (16 fits in single byte)
    buf[16] = RMW_GID_SIZE as u8;
    buf[17..33].copy_from_slice(gid);
}

impl ZenohPublisher {
    /// Create a new publisher for the given topic
    pub fn new(
        context: &Context,
        topic: &nros_rmw::TopicInfo,
        liveliness: Option<LivelinessToken>,
        qos: &nros_rmw::QoSProfile,
    ) -> Result<Self, TransportError> {
        Self::new_on(context, topic, liveliness, qos, None)
    }

    /// Issue 2493 -- [`Self::new`] over a zenoh publisher this session
    /// already holds on the same data key (`shared`, a counted holder from
    /// `ZenohSession::share_data_publisher`), or a fresh one when `None`.
    pub(super) fn new_on(
        context: &Context,
        topic: &nros_rmw::TopicInfo,
        liveliness: Option<LivelinessToken>,
        qos: &nros_rmw::QoSProfile,
        shared: Option<crate::zpico::Publisher<'static>>,
    ) -> Result<Self, TransportError> {
        let key = DataKeyexpr::of(topic)?;
        // Issue 2956 -- an on-demand publisher declares no zenoh publisher.
        // TRANSIENT_LOCAL keeps one: its retention cache answers late joiners
        // on the publisher's behalf, which a put cannot.
        let on_demand =
            topic.on_demand && qos.durability != nros_rmw::QoSDurabilityPolicy::TransientLocal;
        let publisher = match shared {
            Some(p) => Some(p),
            None if on_demand => None,
            None => Some(declare_data_publisher(context, &key, topic, qos)?),
        };

        // phase-455 W5 / issue 1341 — the transient-local half. `admit` has
        // already refused TRANSIENT_LOCAL for every kind but a publisher and
        // granted the depth this retention actually serves, so reaching here
        // with TransientLocal means "serve it".
        let retention = if qos.durability == nros_rmw::QoSDurabilityPolicy::TransientLocal {
            Some(Self::declare_retention(
                context,
                &key,
                publisher.as_ref().map_or(-1, |p| p.handle()),
            )?)
        } else {
            None
        };

        let now = now_ms();
        Ok(Self {
            data_id: topic.data_id,
            publisher,
            rmw_gid: [0u8; RMW_GID_SIZE],
            local_gid: None,
            sequence_counter: AtomicSeqCounter::new(0),
            _liveliness: liveliness,
            #[cfg(feature = "lending")]
            lend_arena: lending::LendArena::new(),
            // nros-qos-honours: DEADLINE — carried onto the publisher and
            // checked in `check_offered_deadline`, which fires
            // `OfferedDeadlineMissed` (rate-limited to one per window). 0 and
            // DURATION_INFINITE_MS both mean "no check".
            deadline_ms: qos.deadline_ms,
            last_publish_at_ms: core::cell::Cell::new(now),
            last_deadline_fire_ms: core::cell::Cell::new(now),
            deadline_total: core::cell::Cell::new(0),
            deadline_cb: core::cell::Cell::new(None),
            liveliness_lost_cb: core::cell::Cell::new(None),
            liveliness_kind: qos.liveliness_kind,
            liveliness_lease_ms: qos.liveliness_lease_ms,
            last_assert_at_ms: core::cell::Cell::new(now),
            last_liveliness_lost_fire_ms: core::cell::Cell::new(now),
            liveliness_lost_total: core::cell::Cell::new(0),
            retention,
            name: heapless::String::try_from(topic.name).unwrap_or_default(),
            granted_qos: *qos,
            matched: super::matched::MatchWatch::new(context.handle(), topic, true),
            #[cfg(all(feature = "safety-e2e", feature = "alloc"))]
            companion: None,
        })
    }

    /// Send every sample through `companion` too, as an E2E frame.
    // GitHub #7382.
    #[cfg(all(feature = "safety-e2e", feature = "alloc"))]
    pub(crate) fn set_companion(&mut self, companion: CompanionTx) {
        self.companion = Some(alloc::boxed::Box::new(companion));
    }

    /// After a sample went out on the original topic: send it as a frame too,
    /// when this publisher has a companion.
    fn send_companion(&self, _data: &[u8]) -> Result<(), TransportError> {
        #[cfg(all(feature = "safety-e2e", feature = "alloc"))]
        if let Some(c) = &self.companion {
            return c.send(_data);
        }
        Ok(())
    }

    /// Claim a retention slot and declare the cache queryable a stock
    /// `ze_advanced_subscriber` queries.
    ///
    /// The keyexpr is `<topic keyexpr>/@adv/pub/<zid>/<eid>/_`, which is the
    /// shape measured off a stock pair (see the module doc). The trailing `_`
    /// is zenoh's empty-metadata chunk; the `zid` is ours, in the same LSB-first
    /// hex the ROS liveliness tokens use, and the `eid` only has to be unique
    /// under that zid.
    fn declare_retention(
        context: &Context,
        key: &DataKeyexpr,
        publisher: i32,
    ) -> Result<TransientLocalRetention, TransportError> {
        let topic_key = key.as_str();
        let Some(slot) = transient_local::claim() else {
            // issue 0460's shape, one pool over: name the knob, say what the
            // pool is for, and do it through `nros_log` so an embedded image
            // that has no `std` logger still gets the sentence. The build-time
            // refusal in `build.rs` is the one that catches this on a DECLARED
            // image; this arm is the undeclared road's answer.
            // Issue 1378's second defect, fixed for the whole family: THE CAUSE
            // AND THE KNOB COME FIRST, the topic key LAST. `nros_log`'s
            // call-site buffer is 256 bytes and truncates with a `…`
            // (`nros_log::buffer`), and a ROS action topic key is ~90 of them
            // ('0/fibonacci/_action/status/action_msgs::msg::dds_::GoalStatusArray_/
            // TypeHashNotSupported'), so a message that opens with the topic
            // spends its budget before it says anything. That is how issue 1378
            // was reported reading `…could not be declared (Full…` — cut one
            // word into the only fact the reader came for.
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "qos: TRANSIENT_LOCAL retention pool exhausted ({} slot(s), all taken) \
                 — raise NROS_ZENOH_MAX_TL_PUBLISHERS. Each such publisher retains its last \
                 sample and answers a late joiner's query from it. topic '{}'",
                crate::config::MAX_TL_PUBLISHERS,
                topic_key
            );
            return Err(TransportError::Backend(
                "zenoh transient-local retention pool exhausted — raise \
                 NROS_ZENOH_MAX_TL_PUBLISHERS. A TRANSIENT_LOCAL publisher retains its last \
                 sample and declares a queryable to serve it to a late joiner.",
            ));
        };
        let mut adv: heapless::String<KEYEXPR_STRING_SIZE> = heapless::String::new();
        let mut hex = [0u8; 32];
        match context.zid() {
            Ok(zid) => zid.to_hex_bytes(&mut hex),
            Err(e) => {
                transient_local::release(slot);
                return Err(TransportError::from(e));
            }
        }
        let eid = transient_local::next_adv_eid();
        let mut eid_buf: heapless::String<12> = heapless::String::new();
        let _ = core::fmt::Write::write_fmt(&mut eid_buf, format_args!("{eid}"));
        let built = (|| -> Result<(), ()> {
            adv.push_str(topic_key).map_err(|_| ())?;
            adv.push_str("/@adv/pub/").map_err(|_| ())?;
            adv.push_str(core::str::from_utf8(&hex).map_err(|_| ())?)
                .map_err(|_| ())?;
            adv.push('/').map_err(|_| ())?;
            adv.push_str(eid_buf.as_str()).map_err(|_| ())?;
            adv.push_str("/_").map_err(|_| ())
        })();
        if built.is_err() {
            transient_local::release(slot);
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "qos: TRANSIENT_LOCAL cache keyexpr does not fit \
                 NROS_ZENOH_KEYEXPR_STRING_BYTES={}. The cache key is the topic key plus 47 \
                 bytes; raise the knob. topic '{}'",
                KEYEXPR_STRING_SIZE,
                topic_key
            );
            return Err(TransportError::TopicNameInvalid);
        }
        let mut adv_nul = [0u8; KEYEXPR_BUFFER_SIZE];
        let bytes = adv.as_bytes();
        if bytes.len() >= adv_nul.len() {
            transient_local::release(slot);
            return Err(TransportError::TopicNameInvalid);
        }
        adv_nul[..bytes.len()].copy_from_slice(bytes);
        adv_nul[bytes.len()] = 0;

        // Wire the reply keyexpr BEFORE the queryable exists, so the first
        // query cannot find a slot that knows where to reply but not how.
        transient_local::arm(slot, context.handle(), -1, key.as_nul_bytes());
        // SAFETY: the callback's context is a slot INDEX into a process-static
        // pool, so it is valid for the queryable's whole life and beyond.
        let queryable = unsafe {
            context.declare_queryable_raw(
                &adv_nul,
                transient_local::query_callback,
                slot as *mut core::ffi::c_void,
            )
        };
        let queryable = match queryable {
            Ok(q) => q,
            Err(e) => {
                transient_local::release(slot);
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    // THE LINE ISSUE 1378 WAS REPORTED FROM, and it was cut at
                    // `(Full…` because the topic key ate the 256-byte buffer
                    // before the reason and the knob were reached. Cause first
                    // now; the topic is the part that may truncate.
                    "qos: TRANSIENT_LOCAL cache queryable refused ({:?}); if Full raise \
                     NROS_ZENOH_MAX_QUERYABLES (Zephyr: CONFIG_NROS_ENTITY_MAX_QUERYABLES) — a TL \
                     publisher is a queryable on top of every service server, and an \
                     action server has one for /status. topic '{}'",
                    e,
                    topic_key
                );
                return Err(TransportError::from(e));
            }
        };
        transient_local::arm(
            slot,
            context.handle(),
            queryable.handle(),
            key.as_nul_bytes(),
        );
        // Issue 3107 -- stamp this publisher's puts with zenoh source info
        // under the cache's own entity id, and its cache replies with the
        // same, as a stock advanced publisher does. A stock advanced
        // subscriber de-duplicates by that and nothing else it can read from
        // us; without it, reading the cache twice delivers the history twice.
        // Armed before the token, so every put a token-prompted query could
        // overlap is stamped. Not fatal: an unstamped publisher behaves as it
        // did before.
        transient_local::set_eid(slot, eid);
        if publisher >= 0 {
            let src_rc = crate::zpico::ffi_guard(|| unsafe {
                zpico_sys::zpico_publisher_set_source(context.handle(), publisher, eid)
            });
            if src_rc < 0 {
                nros_log::log_warn!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "qos: TRANSIENT_LOCAL publisher does not stamp source info ({}); a \
                     stock late joiner may receive its history twice. topic '{}'",
                    src_rc,
                    topic_key
                );
            }
        }
        // Issue 2366 -- the `@adv` liveliness token, on the cache's own key, so
        // a subscription that exists BEFORE this publisher queries the cache
        // when the token reaches it. Without it, the one way such a
        // subscription reads a latched value is the live sample, and this
        // publisher's first one is dropped by zenoh-pico's write filter until
        // the router has answered its interest (measured: lost in 4 of 5 runs
        // of a publish-once at creation). Declared AFTER the queryable is armed,
        // so a query the token prompts finds a cache that can answer.
        // Not fatal: the cache still serves the global query a subscription
        // sends at its own creation.
        let token_rc = crate::zpico::ffi_guard(|| unsafe {
            zpico_sys::zpico_queryable_declare_adv_token(
                context.handle(),
                queryable.handle(),
                adv_nul.as_ptr().cast(),
            )
        });
        if token_rc < 0 {
            nros_log::log_warn!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "qos: TRANSIENT_LOCAL cache token not declared ({}); a subscription \
                 created before this publisher reads its latched value only if a live \
                 sample reaches it. topic '{}'",
                token_rc,
                topic_key
            );
        }
        Ok(TransientLocalRetention {
            slot,
            queryable: Some(queryable),
        })
    }

    pub(super) fn set_liveliness(&mut self, liveliness: Option<LivelinessToken>) {
        self._liveliness = liveliness;
    }

    /// Issue 1495 — the gid derived from this publisher's liveliness keyexpr.
    /// See the `rmw_gid` field.
    pub(super) fn set_gid(&mut self, gid: [u8; RMW_GID_SIZE]) {
        self.rmw_gid = gid;
        self.local_gid = super::local_gids::register(&gid);
    }

    /// The attachment's source timestamp: the platform's WALL clock in ns
    /// ([`super::source_timestamp_ns`]), falling back to a per-publisher
    /// counter (1 ms a sample) when the platform has none, so stamps still
    /// increase. Never the monotonic `now_ms`: that clock measures durations.
    fn current_timestamp(&self) -> i64 {
        #[allow(clippy::unnecessary_cast)] // i32→i64 on embedded, no-op on std
        let fallback = self
            .sequence_counter
            .load(Ordering::Relaxed)
            .saturating_mul(1_000_000) as i64;
        super::source_timestamp_ns(fallback)
    }

    /// Phase 108.C.zenoh.2 — fire `OfferedDeadlineMissed` if we
    /// haven't published within the deadline window. Called from
    /// `publish_raw`; rate-limited to one fire per deadline.
    fn check_offered_deadline(&self) {
        if self.deadline_ms == 0 {
            return;
        }
        let now = now_ms();
        let last = self.last_publish_at_ms.get();
        let dl = self.deadline_ms as u64;
        if now < last.saturating_add(dl) {
            return;
        }
        let last_fire = self.last_deadline_fire_ms.get();
        if now < last_fire.saturating_add(dl) {
            return;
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
            // entity per Phase 108.A.7.
            unsafe {
                (reg.cb)(
                    nros_rmw::EventKind::OfferedDeadlineMissed,
                    &status as *const _ as *const core::ffi::c_void,
                    reg.user_ctx,
                );
            }
        }
    }

    /// Phase 108.C.zenoh.4-followup — fire `LivelinessLost` when the
    /// gap since the last manual assertion exceeds `liveliness_lease_ms`.
    /// Only fires for `ManualByTopic` / `ManualByNode` kinds with a
    /// non-zero lease. Rate-limited to one fire per lease window.
    /// Called from `publish_raw`; if the app stops publishing entirely,
    /// no event fires (publisher path has no spin tick).
    fn check_liveliness_lost(&self) {
        if !self.liveliness_kind.is_manual() {
            return;
        }
        if self.liveliness_lease_ms == 0 {
            return;
        }
        let now = now_ms();
        if now == 0 {
            return;
        }
        let lease = self.liveliness_lease_ms as u64;
        let last_assert = self.last_assert_at_ms.get();
        if now < last_assert.saturating_add(lease) {
            return;
        }
        let last_fire = self.last_liveliness_lost_fire_ms.get();
        if now < last_fire.saturating_add(lease) {
            return;
        }
        self.last_liveliness_lost_fire_ms.set(now);
        let total = self.liveliness_lost_total.get().saturating_add(1);
        self.liveliness_lost_total.set(total);
        if let Some(reg) = self.liveliness_lost_cb.get() {
            let status = nros_rmw::CountStatus {
                total_count: total,
                total_count_change: 1,
            };
            // SAFETY: cb is `unsafe extern "C" fn`; user_ctx outlives
            // entity per Phase 108.A.7.
            unsafe {
                (reg.cb)(
                    nros_rmw::EventKind::LivelinessLost,
                    &status as *const _ as *const core::ffi::c_void,
                    reg.user_ctx,
                );
            }
        }
    }

    /// phase-455 W5 — keep this sample for a late joiner, when this publisher
    /// was granted TRANSIENT_LOCAL. A no-op on a VOLATILE publisher, which is
    /// the reason the branch is a `match` on an `Option` rather than a flag:
    /// there is no slot, so there is nothing to test against.
    fn retain_sample(&self, data: &[u8], attachment: &[u8]) {
        let Some(retention) = self.retention.as_ref() else {
            return;
        };
        let sn = transient_local::last_sn(
            retention.slot,
            self.publisher.as_ref().map_or(-1, |p| p.handle()),
        );
        if !transient_local::retain(retention.slot, data, attachment, sn) {
            transient_local::report_oversize_once(self.name.as_str(), data.len());
        }
    }

    /// phase-455 W5 — a publish path that holds no contiguous payload says so,
    /// once, instead of leaving the retention silently behind the live stream.
    ///
    /// `cfg`-gated with its one caller, `publish_streamed`. See the note on
    /// `transient_local::STREAMED_REPORTED`.
    #[cfg(not(feature = "safety-e2e"))]
    fn report_unretainable(&self, path: &str) {
        if self.retention.is_some() {
            transient_local::report_unretainable_path_once(self.name.as_str(), path);
        }
    }

    /// How many publishes this publisher's retention slot refused
    /// because they exceeded `ZPICO_TL_RETAIN_BYTES`, and `None` when it is not
    /// a transient-local publisher at all. A counter rather than a log grep,
    /// for the same reason the reply-slot refusals are one.
    pub fn transient_local_oversize_drops(&self) -> Option<u32> {
        self.retention
            .as_ref()
            .map(|r| transient_local::TL_SLOTS[r.slot].oversize_drops())
    }

    /// Serialize attachment for RMW compatibility
    fn serialize_attachment(&self, seq: i64, ts: i64, buf: &mut [u8; RMW_ATTACHMENT_SIZE]) {
        serialize_rmw_attachment(seq, ts, &self.rmw_gid, buf);
    }

    // Issue 2493.
    /// The zenoh publisher handle this publisher publishes on: the session's
    /// data-key table keys on it, and two publishers that report the same
    /// handle share one zenoh publisher.
    ///
    /// `-1` for an on-demand publisher, which holds none.
    pub fn zenoh_handle(&self) -> i32 {
        self.publisher.as_ref().map_or(-1, |p| p.handle())
    }

    // Issue 2956.
    /// Whether this publisher holds no zenoh publisher and is
    /// published through `Session::publish_on_demand` alone.
    pub fn is_on_demand(&self) -> bool {
        self.publisher.is_none()
    }

    /// The zenoh publisher, or the refusal an on-demand publisher gives a
    /// caller that publishes it directly.
    fn data_publisher(&self) -> Result<&crate::zpico::Publisher<'static>, TransportError> {
        self.publisher.as_ref().ok_or(TransportError::Backend(
            "this publisher was created on demand and holds no zenoh publisher; \
             publish it through Session::publish_on_demand",
        ))
    }

    // GitHub #7297.
    /// The next sample's sequence number, and the mask its CRC is XORed with
    /// (0 but under an armed test fault). `None` when an armed fault drops
    /// the sample: its sequence number is used up and nothing is sent.
    fn next_stamp(&self) -> Option<(i64, u32)> {
        #[allow(clippy::useless_conversion)] // i32→i64 on embedded, no-op on std
        let next = || -> i64 { (self.sequence_counter.fetch_add(1, Ordering::Relaxed) + 1).into() };
        #[cfg(feature = "e2e-fault-injection")]
        {
            #[allow(clippy::useless_conversion)]
            let last = || -> i64 { self.sequence_counter.load(Ordering::Relaxed).into() };
            match crate::e2e_fault::stamp(self.name.as_str(), next, last) {
                crate::e2e_fault::Stamp::Send { seq, crc_xor } => Some((seq, crc_xor)),
                crate::e2e_fault::Stamp::Drop => None,
            }
        }
        #[cfg(not(feature = "e2e-fault-injection"))]
        Some((next(), 0))
    }

    // Issue 2956.
    /// Publish `data` as a bare put on `key`, with this
    /// publisher's own sequence number and gid in the attachment, exactly as
    /// `publish_raw` stamps them. `key` is the data keyexpr of the topic this
    /// publisher was created on, built by the caller on its stack.
    pub(super) fn put_on(
        &self,
        context: &Context,
        key: &DataKeyexpr,
        data: &[u8],
        tx_express: bool,
    ) -> Result<(), TransportError> {
        self.check_offered_deadline();
        self.check_liveliness_lost();
        self.matched.poll(now_ms());
        // GitHub #7297 -- a test fixture's armed fault may drop the sample.
        let Some((seq, _crc_xor)) = self.next_stamp() else {
            return Ok(());
        };
        let ts = self.current_timestamp();
        let reliable = self.granted_qos.reliability == nros_rmw::QoSReliabilityPolicy::Reliable;
        let express = tx_express || self.granted_qos.tx_express;

        #[cfg(not(feature = "safety-e2e"))]
        let result = {
            let mut att_buf = [0u8; RMW_ATTACHMENT_SIZE];
            self.serialize_attachment(seq, ts, &mut att_buf);
            context.put(key.as_nul_bytes(), data, Some(&att_buf), express, reliable)
        };
        #[cfg(feature = "safety-e2e")]
        let result = {
            let mut att_buf = [0u8; RMW_ATTACHMENT_SIZE_WITH_CRC];
            self.serialize_attachment(
                seq,
                ts,
                (&mut att_buf[..RMW_ATTACHMENT_SIZE]).try_into().unwrap(),
            );
            super::seal_safety_tail(&mut att_buf, self.data_id, data);
            super::xor_safety_crc(&mut att_buf, _crc_xor);
            context.put(key.as_nul_bytes(), data, Some(&att_buf), express, reliable)
        };
        let result = result.map_err(TransportError::from);
        if result.is_ok() {
            self.last_publish_at_ms.set(now_ms());
        }
        // GitHub #7382 -- the frame follows the sample it protects.
        result?;
        self.send_companion(data)
    }
}

impl Publisher for ZenohPublisher {
    type Error = TransportError;

    fn publish_raw(&self, data: &[u8]) -> Result<(), Self::Error> {
        // Phase 108.C.zenoh.2 — fire OfferedDeadlineMissed BEFORE the
        // publish so the user observes the late-publish event with
        // the correct delta (last_publish_at gets bumped after).
        self.check_offered_deadline();
        // Phase 108.C.zenoh.4-followup — same idea for LivelinessLost.
        // Manual liveliness kinds: a publish does NOT count as a
        // liveliness assertion (only `assert_liveliness()` does), so
        // the check fires when the lease has expired since the last
        // explicit assert.
        self.check_liveliness_lost();
        // Issue 1972 — matched / incompatible-type, rate-limited graph walk.
        self.matched.poll(now_ms());

        // Get next sequence number and timestamp atomically. GitHub #7297 --
        // a test fixture's armed fault may drop the sample.
        let Some((seq, _crc_xor)) = self.next_stamp() else {
            return Ok(());
        };
        let ts = self.current_timestamp();

        // Without safety-e2e: 33-byte attachment
        #[cfg(not(feature = "safety-e2e"))]
        let result: Result<(), Self::Error> = {
            let mut att_buf = [0u8; RMW_ATTACHMENT_SIZE];
            self.serialize_attachment(seq, ts, &mut att_buf);

            #[cfg(feature = "std")]
            log::trace!(
                "Publishing {} bytes with attachment: topic={}, seq={}, ts={}, gid={:02x?}",
                data.len(),
                self.name,
                seq,
                ts,
                &self.rmw_gid[..4],
            );

            let r = self
                .data_publisher()?
                .publish_with_attachment(data, Some(&att_buf))
                .map_err(TransportError::from);
            if r.is_ok() {
                self.retain_sample(data, &att_buf);
            }
            r
        };

        // With safety-e2e: 38-byte attachment (33 + the CRC + its version)
        #[cfg(feature = "safety-e2e")]
        let result: Result<(), Self::Error> = {
            let mut att_buf = [0u8; RMW_ATTACHMENT_SIZE_WITH_CRC];
            self.serialize_attachment(
                seq,
                ts,
                (&mut att_buf[..RMW_ATTACHMENT_SIZE]).try_into().unwrap(),
            );

            super::seal_safety_tail(&mut att_buf, self.data_id, data);
            super::xor_safety_crc(&mut att_buf, _crc_xor);

            #[cfg(feature = "std")]
            log::trace!(
                "Publishing {} bytes with safety attachment: seq={}, ts={}, crc={:#010x}",
                data.len(),
                seq,
                ts,
                u32::from_le_bytes([att_buf[33], att_buf[34], att_buf[35], att_buf[36]]),
            );

            let r = self
                .data_publisher()?
                .publish_with_attachment(data, Some(&att_buf))
                .map_err(TransportError::from);
            if r.is_ok() {
                self.retain_sample(data, &att_buf);
            }
            r
        };

        // Phase 108.C.zenoh.2 — only update last_publish_at on a
        // successful wire write so a failed publish doesn't reset the
        // deadline window.
        if result.is_ok() {
            self.last_publish_at_ms.set(now_ms());
        }
        // GitHub #7382 -- the frame follows the sample it protects.
        result?;
        self.send_companion(data)
    }

    /// Phase 124.E.3 — native streamed publish.
    ///
    /// Drives zenoh-pico's `z_bytes_writer` so the payload assembles
    /// directly inside zenoh's allocator-managed `z_owned_bytes_t`
    /// rather than first into a caller-side staging buffer. The
    /// ROS-interop attachment (sequence number + source timestamp +
    /// GID) is built here exactly like `publish_raw` and handed to
    /// the C shim alongside the chunk callback.
    ///
    /// `safety-e2e` builds fall through to the default staging-buffer
    /// path: the safety attachment's trailing CRC-32 is computed over
    /// the *whole* payload, which the streamed path never holds
    /// contiguously. Incremental CRC across the writer chunks is
    /// possible but out of scope for the v1 surface.
    #[cfg(not(feature = "safety-e2e"))]
    unsafe fn publish_streamed(
        &self,
        size_cb: unsafe extern "C" fn(out_total_len: *mut usize, user_ctx: *mut core::ffi::c_void),
        chunk_cb: unsafe extern "C" fn(
            out_buf: *mut u8,
            cap: usize,
            out_written: *mut usize,
            user_ctx: *mut core::ffi::c_void,
        ),
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), Self::Error> {
        self.check_offered_deadline();
        self.check_liveliness_lost();
        self.report_unretainable("streamed publish");

        #[allow(clippy::useless_conversion)] // i32→i64 on embedded, no-op on std
        let seq: i64 = (self.sequence_counter.fetch_add(1, Ordering::Relaxed) + 1).into();
        let ts = self.current_timestamp();
        let mut att_buf = [0u8; RMW_ATTACHMENT_SIZE];
        self.serialize_attachment(seq, ts, &mut att_buf);

        // Resolve the total length up-front so the C shim can size
        // the writer in one shot.
        let mut total: usize = 0;
        // SAFETY: `size_cb` writes a single `usize` via the
        // out-pointer per the 124.E.1 contract.
        unsafe { size_cb(&mut total as *mut usize, user_ctx) };

        let publisher = self.data_publisher()?;
        let rc = unsafe {
            zpico_sys::zpico_publish_streamed(
                publisher.session(),
                publisher.handle(),
                total,
                Some(chunk_cb),
                user_ctx,
                att_buf.as_ptr(),
                att_buf.len(),
            )
        };
        if rc == 0 {
            self.last_publish_at_ms.set(now_ms());
            Ok(())
        } else {
            Err(TransportError::PublishFailed)
        }
    }

    /// Phase 108.C.zenoh.4-followup — manual liveliness assertion.
    ///
    /// **`Unsupported` under a manual kind, and that is the correction**
    /// (the phase-467 RMW gap-closure design study's Row 7). This returned
    /// `Ok(())` unconditionally while sending NOTHING: zenoh-pico's
    /// liveliness is a SESSION-scoped keepalive, and a per-topic lease a peer
    /// can renew on demand is a DDS concept this transport does not have.
    /// Re-declaring the `@ros2_lv` token on every assert was the alternative
    /// and is worse than silence — a peer reads the churn as leave/join. So
    /// the honest answer is the one `rmw_vtable.h` already prescribes for a
    /// backend without manual liveliness. Cyclone DOES implement this
    /// (`dds_assert_liveliness`), which is why the divergence is per backend
    /// and not a property of the API.
    ///
    /// The LOCAL record survives, deliberately. `last_assert_at_ms` drives
    /// `check_liveliness_lost`, a watchdog that fires this
    /// publisher's own `LivelinessLost` callback when the app stops
    /// asserting — a real, working, LOCAL capability. Recording the call and
    /// then reporting `Unsupported` is not a contradiction: the return value
    /// says what a PEER can see.
    ///
    /// `Ok(())` for `Automatic` (zenoh's session keepalive covers it) and
    /// `None` — under those kinds there was nothing to assert, so nothing
    /// was lost.
    fn assert_liveliness(&self) -> Result<(), Self::Error> {
        // Issue 1972 — the publisher's other poll point, so a publisher that
        // waits for a listener before publishing has one to call.
        self.matched.poll(now_ms());
        if !self.liveliness_kind.is_manual() {
            return Ok(());
        }
        let now = now_ms();
        if now != 0 {
            self.last_assert_at_ms.set(now);
        }
        Err(TransportError::Unsupported)
    }

    /// Upstream `rmw_get_gid_for_publisher` — the phase-467 RMW gap-closure
    /// design study's Q1, step 2 for the shim road.
    ///
    /// zenoh is the one backend that can answer this from a value it already
    /// PUBLISHES: `rmw_gid` is the 16-byte id stamped into every outgoing
    /// attachment, so a subscriber's
    /// [`MessageInfo::publisher_gid`](nros_core::MessageInfo::publisher_gid)
    /// and this answer are the SAME BYTES, zero-extended by the one spelling
    /// of the padding. Nothing here touches the wire — the attachment stays
    /// 16 bytes, which is `rmw_zenoh_cpp`'s layout and whose reader rejects
    /// any other length.
    ///
    /// And since issue 1495 it is the value a stock ROS 2 peer computes for
    /// the same publisher: XXH3-128 of our liveliness keyexpr, which is how
    /// `rmw_zenoh_cpp` derives every entity's gid, so the GID
    /// `ros2 topic info --verbose` prints for our token is this one too.
    fn get_gid(&self) -> Result<[u8; nros_rmw::PUBLISHER_GID_SIZE], Self::Error> {
        Ok(nros_rmw::pad_publisher_gid(&self.rmw_gid))
    }

    fn buffer_error(&self) -> Self::Error {
        TransportError::BufferTooSmall
    }

    fn serialization_error(&self) -> Self::Error {
        TransportError::SerializationError
    }

    fn supports_event(&self, kind: nros_rmw::EventKind) -> bool {
        // Phase 108.C.zenoh — pub side surfaces OfferedDeadlineMissed
        // (clock-based check on publish_raw) and a slot for
        // LivelinessLost (not fired today; needs per-publisher
        // keepalive-timer infra, separate phase).
        //
        // Issue 1978 — the kind list lives in `shim::events`, shared with the
        // backend-level `event_type_is_supported`.
        super::events::publisher_event_supported(kind)
    }

    unsafe fn register_event_callback(
        &mut self,
        kind: nros_rmw::EventKind,
        deadline_ms: u32,
        cb: nros_rmw::EventCallback,
        user_ctx: *mut core::ffi::c_void,
    ) -> Result<(), TransportError> {
        match kind {
            nros_rmw::EventKind::OfferedDeadlineMissed => {
                if self.deadline_ms == 0 && deadline_ms != 0 {
                    let p = self as *const Self as *mut Self;
                    unsafe { (*p).deadline_ms = deadline_ms };
                }
                self.deadline_cb.set(Some(EventReg { cb, user_ctx }));
                Ok(())
            }
            nros_rmw::EventKind::LivelinessLost => {
                // Slot landed; never fired today (see struct doc).
                self.liveliness_lost_cb.set(Some(EventReg { cb, user_ctx }));
                Ok(())
            }
            nros_rmw::EventKind::PublicationMatched
            | nros_rmw::EventKind::PublisherIncompatibleType => {
                self.matched.register(kind, cb, user_ctx)
            }
            _ => Err(TransportError::Unsupported),
        }
    }

    /// What this backend GRANTED, which for a zenoh publisher is not always
    /// what was asked: RELIABLE whatever the request said, and a
    /// transient-local publisher's depth clamped to the retention it serves.
    /// Same value the liveliness token advertises to the graph.
    fn actual_qos(&self) -> nros_rmw::QoSProfile {
        self.granted_qos
    }
}

// ============================================================================
// Phase 99.F — ZenohPublisher SlotLending (zero-copy publish)
// ============================================================================

#[cfg(feature = "lending")]
mod lending {
    use super::*;
    use core::{
        cell::UnsafeCell,
        sync::atomic::{AtomicBool, Ordering as CoreOrdering},
    };

    /// Per-publisher TX arena slot capacity — set at build time via
    /// `ZPICO_PUBLISHER_TX_BUFFER_SIZE` (default 1024). It is the ceiling
    /// `try_claim` enforces: a loan longer than this is `TooLarge`, so a
    /// consumer publishing images or scans through the zero-copy path raises
    /// this knob rather than editing the crate.
    pub const ZENOH_TX_BUF: usize = crate::config::PUBLISHER_TX_BUFFER_SIZE;

    /// Backend-owned arena for a `ZenohPublisher`. Single-slot;
    /// concurrent loans return Err(WouldBlock).
    ///
    /// issue 0813 — the arena is embedded in each `ZenohPublisher`, and a
    /// session holds at most `ZPICO_MAX_PUBLISHERS` of them, so the knob's cost
    /// is that product. It carries NO `// nros-pool:` annotation, deliberately:
    /// the arena exists only under the `lending` feature, which issue 0814
    /// measured as enabled by exactly one posix test crate and by no shipped
    /// image. `nm` on a built zenoh example finds zero of these. A pool row
    /// would publish 8,192 bytes of cost that no consumer's image actually
    /// pays, in the one page people use to rightsize a board — the opposite of
    /// what the inventory is for. The KNOB is enumerated either way, which is
    /// what issue 0813 asked for; annotate the pool when `lending` reaches a
    /// shipped image, and verify the figure with `just mem-report` then.
    #[allow(dead_code)]
    pub(crate) struct LendArena {
        busy: AtomicBool,
        buf: UnsafeCell<[u8; ZENOH_TX_BUF]>,
    }

    // SAFETY: `busy` flag enforces exclusive access; only the loan
    // holder may mutate `buf` until commit/discard.
    unsafe impl Sync for LendArena {}

    impl LendArena {
        pub(super) const fn new() -> Self {
            Self {
                busy: AtomicBool::new(false),
                buf: UnsafeCell::new([0u8; ZENOH_TX_BUF]),
            }
        }

        // `clippy::mut_from_ref` is the right lint to raise here and the wrong
        // verdict: the `&mut` is minted from a `&self` because the CAS above is
        // what grants exclusivity, not the borrow. A caller that loses the CAS
        // gets `WouldBlock` and never sees the slice, so at most one `&mut`
        // exists at a time — which is the invariant the `unsafe impl Sync` is
        // written against. Surfaced 2026-08-24 by issue 0779: no lane clippies
        // `lending`, so this had never been raised at all.
        #[allow(clippy::mut_from_ref)]
        pub(super) fn try_claim(&self, len: usize) -> Result<&mut [u8], TransportError> {
            if len > ZENOH_TX_BUF {
                return Err(TransportError::TooLarge);
            }
            if self
                .busy
                .compare_exchange(false, true, CoreOrdering::AcqRel, CoreOrdering::Acquire)
                .is_err()
            {
                return Err(TransportError::WouldBlock);
            }
            // SAFETY: busy CAS won; exclusive access until release.
            let buf_ref: &mut [u8; ZENOH_TX_BUF] = unsafe { &mut *self.buf.get() };
            Ok(&mut buf_ref[..len])
        }

        pub(super) fn release(&self) {
            self.busy.store(false, CoreOrdering::Release);
        }
    }

    /// Backend-lent writable slot into ZenohPublisher's arena. Lifetime
    /// tied to `&'a ZenohPublisher` so it can't outlive the underlying
    /// zenoh session.
    pub struct ZenohSlot<'a> {
        bytes: &'a mut [u8],
        publisher: &'a ZenohPublisher,
    }

    impl<'a> AsMut<[u8]> for ZenohSlot<'a> {
        fn as_mut(&mut self) -> &mut [u8] {
            self.bytes
        }
    }

    impl<'a> ZenohSlot<'a> {
        /// Truncate the slot to `actual_len` bytes.
        /// Called by the cffi `pub_commit` trampoline when the caller's
        /// `actual_len` is shorter than the originally loaned capacity.
        /// No-op when `actual_len >= self.bytes.len()`.
        pub fn truncate(&mut self, actual_len: usize) {
            if actual_len >= self.bytes.len() {
                return;
            }
            // SAFETY: re-borrow the same buffer with a shorter prefix.
            // The slot owns the busy-flag exclusivity so this is sound
            // for the lifetime of `self`.
            let ptr = self.bytes.as_mut_ptr();
            self.bytes = unsafe { core::slice::from_raw_parts_mut(ptr, actual_len) };
        }

        /// Re-materialise a publisher's outstanding loan
        /// from nothing but its length.
        ///
        /// The arena is single-slot and `try_claim` always hands out a
        /// prefix of the same buffer, so a LIVE loan is fully described
        /// by its publisher plus the length it was granted. The cffi
        /// loan trampolines use that to carry a loan across the C
        /// boundary as an INTEGER token rather than a heap-allocated
        /// slot; this is the other half of that encoding.
        ///
        /// Dropping the returned slot releases the arena, exactly as
        /// dropping the original would have.
        ///
        /// # Safety
        /// * `publisher` must have exactly one loan outstanding — a
        ///   `try_lend_slot` that returned `Some` and has since been
        ///   neither committed nor discarded, so the busy flag is still
        ///   set and no other `ZenohSlot` for it exists.
        /// * `len` must be the length that loan was granted with.
        pub unsafe fn from_outstanding_loan(
            publisher: &'a ZenohPublisher,
            len: usize,
        ) -> ZenohSlot<'a> {
            // SAFETY: the busy flag is still set (the loan is
            // outstanding and this is its only holder), which is the
            // same grant of exclusivity `try_claim` mints its `&mut`
            // under.
            let buf: &'a mut [u8; ZENOH_TX_BUF] = unsafe { &mut *publisher.lend_arena.buf.get() };
            let end = len.min(ZENOH_TX_BUF);
            ZenohSlot {
                bytes: &mut buf[..end],
                publisher,
            }
        }
    }

    impl<'a> Drop for ZenohSlot<'a> {
        fn drop(&mut self) {
            // Always release the arena slot. commit_slot also calls
            // release indirectly via ownership transfer + drop.
            self.publisher.lend_arena.release();
        }
    }

    impl ZenohPublisher {
        // Wire the arena into the constructor — see Phase 99.F note in
        // `new()` for why this lives outside the main impl block.
        #[allow(dead_code)]
        pub(crate) const fn lend_arena_init() -> LendArena {
            LendArena::new()
        }
    }

    impl nros_rmw::SlotLending for ZenohPublisher {
        type Slot<'a>
            = ZenohSlot<'a>
        where
            Self: 'a;

        fn try_lend_slot(&self, len: usize) -> Result<Option<Self::Slot<'_>>, TransportError> {
            match self.lend_arena.try_claim(len) {
                Ok(bytes) => Ok(Some(ZenohSlot {
                    bytes,
                    publisher: self,
                })),
                Err(TransportError::WouldBlock) => Ok(None),
                Err(e) => Err(e),
            }
        }

        fn commit_slot(&self, slot: Self::Slot<'_>) -> Result<(), TransportError> {
            // Build the RMW attachment as in publish_raw.
            #[allow(clippy::useless_conversion)]
            let seq: i64 = (self.sequence_counter.fetch_add(1, Ordering::Relaxed) + 1).into();
            let ts = self.current_timestamp();
            let mut att_buf = [0u8; RMW_ATTACHMENT_SIZE];
            self.serialize_attachment(seq, ts, &mut att_buf);

            // Aliased publish: zenoh-pico calls z_bytes_from_static_buf
            // — no payload copy. Bytes consumed synchronously by
            // z_publisher_put before return on posix/embedded.
            let res = self
                .data_publisher()?
                .publish_with_attachment_aliased(slot.bytes, Some(&att_buf))
                .map_err(TransportError::from);
            // phase-455 W5 — the loan path DOES hold a contiguous payload (the
            // arena slice), so a transient-local publisher retains it here too.
            // The copy is the price of retention and is paid only by a
            // publisher that asked for TRANSIENT_LOCAL; the zero-copy claim is
            // about the WIRE, which is still aliased.
            if res.is_ok() {
                self.retain_sample(slot.bytes, &att_buf);
            }
            // GitHub #7382 -- the frame follows the sample it protects.
            res?;
            let sent = self.send_companion(slot.bytes);
            // slot drops here, releasing the arena.
            sent
        }
    }
}

#[cfg(feature = "lending")]
pub use lending::{ZENOH_TX_BUF, ZenohSlot};

#[cfg(test)]
mod data_keyexpr_tests {
    use super::{DataKeyexpr, KEYEXPR_STRING_SIZE};
    use crate::keyexpr::TopicKeyExpr as _;
    use nros_rmw::TopicInfo;

    // Issue 2694 -- the one buffer is both forms: the key, and the key and
    // its NUL for the C call.
    #[test]
    fn the_key_and_its_nul_form_are_one_buffer() {
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::String_", "abc123");
        let want: heapless::String<KEYEXPR_STRING_SIZE> = topic.to_key();
        let key = DataKeyexpr::of(&topic).unwrap();
        assert_eq!(key.as_str(), want.as_str());
        let nul = key.as_nul_bytes();
        assert_eq!(&nul[..nul.len() - 1], want.as_bytes());
        assert_eq!(nul.last(), Some(&0));
    }

    #[test]
    fn a_key_over_the_bound_is_refused() {
        let long = "x".repeat(KEYEXPR_STRING_SIZE);
        let topic = TopicInfo::new(&long, "std_msgs::msg::dds_::String_", "abc123");
        assert!(DataKeyexpr::of(&topic).is_err());
    }
}
