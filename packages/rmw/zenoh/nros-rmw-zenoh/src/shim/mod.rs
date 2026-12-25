//! Zenoh transport backend
//!
//! Provides a transport backend using the nros-rmw-zenoh wrapper.
//! This is designed for embedded platforms that need a simpler API than
//! the full zenoh-pico bindings.
//!
//! Requires the `shim` feature flag.
//!
//! # Features
//!
//! - Session management with ZenohId support
//! - Publishers with RMW attachment support for rmw_zenoh compatibility
//! - Subscribers with wildcard matching
//! - Liveliness tokens for ROS 2 discovery
//! - Service servers via queryables
//! - Service clients via z_get queries
//! - Manual polling (no background threads) for embedded systems
//!
//! # Example
//!
//! ```ignore
//! use nros_rmw::{Transport, TransportConfig, SessionMode};
//! use nros_rmw_zenoh::ZenohTransport;
//!
//! // Create config
//! let config = TransportConfig {
//!     locator: Some("tcp/192.168.1.1:7447"),
//!     mode: SessionMode::Client,
//!     properties: &[],
//!     node_name: "my_node",
//!     namespace: "",
//!     domain_id: 0,
//! };
//!
//! // Open session
//! let mut session = ZenohTransport::open(&config).expect("Failed to open session");
//!
//! // Must poll periodically
//! session.spin_once(core::time::Duration::from_millis(10))?;
//! ```

mod bump;
pub mod entity_gid;
mod events;
mod local_gids;
mod matched;
mod node_topic;
pub mod occupancy;
pub(crate) mod payload_route;
pub mod publisher;
pub mod qos;
pub mod service;
pub mod session;
pub mod subscriber;
pub mod transport;

// Use AtomicI64 on 64-bit targets, AtomicI32 on 32-bit (e.g. Cortex-M, riscv32)
// portable-atomic provides fetch_add/fetch_sub even on targets without native
// atomic RMW instructions (e.g. riscv32imc) via software fallback.
#[cfg(target_has_atomic = "64")]
pub(crate) type AtomicSeqCounter = portable_atomic::AtomicI64;
#[cfg(not(target_has_atomic = "64"))]
pub(crate) type AtomicSeqCounter = portable_atomic::AtomicI32;

// Scalar matching `AtomicSeqCounter`'s width — i64 on 64-bit targets, i32 on
// 32-bit (riscv32, Cortex-M). Use it to narrow an i64 reply-seq/FFI value to the
// counter's native width before `.store()`; the FFI
// (`zpico_queryable_take_reply_seq`) always returns i64, but on 32-bit the
// counter is AtomicI32 (an `i64` store would be a type error — would break the
// esp32/cortex-m build). The load side already widens via `.into()`.
#[cfg(target_has_atomic = "64")]
pub(crate) type SeqScalar = i64;
#[cfg(not(target_has_atomic = "64"))]
pub(crate) type SeqScalar = i32;

use nros_rmw::{QoSProfile, ServiceInfo, TopicInfo, TransportError};

use crate::{
    keyexpr::QosKeyExpr,
    zpico::{Context, LivelinessToken, ZPICO_RMW_GID_SIZE, ZpicoError},
};

// Re-export for convenience
pub use crate::zpico::ZenohId;

// Re-export submodule types
pub use node_topic::NodeTopicWriter;
pub use publisher::ZenohPublisher;
pub use service::{
    InboxDropStats, InboxRing, InboxSpec, InboxStorage, ZenohServiceClient, ZenohServiceServer,
};
pub use session::{
    ZenohSession, effective_client_locator, normalize_locator, set_caller_rx_wakes_park,
};
pub use subscriber::{ZenohSubscriber, overflow_drops_total, ring_full_drops_total};
pub use transport::{ZenohRmw, ZenohTransport};

// ============================================================================
// Constants
// ============================================================================

/// RMW GID size for attachment serialization (16 bytes for Humble)
pub const RMW_GID_SIZE: usize = ZPICO_RMW_GID_SIZE;

/// Size of serialized RMW attachment (without safety CRC)
/// Format: sequence_number (8) + timestamp (8) + VLE length (1) + gid (16) = 33 bytes
pub(crate) const RMW_ATTACHMENT_SIZE: usize = 8 + 8 + 1 + RMW_GID_SIZE;

/// Size of the CRC-32 field appended when safety-e2e is enabled
#[cfg(feature = "safety-e2e")]
pub(crate) const SAFETY_CRC_SIZE: usize = 4;

/// The safety tail after the RMW header: the CRC, then the version of what it
/// covers (`[crc32:4][version:1]`). The CRC's offset is the same in every
/// version, so a receiver of any version finds it where it always was.
#[cfg(feature = "safety-e2e")]
pub(crate) const SAFETY_TAIL_SIZE: usize = SAFETY_CRC_SIZE + 1;

/// Total attachment size with the safety tail (38 bytes).
#[cfg(feature = "safety-e2e")]
pub(crate) const RMW_ATTACHMENT_SIZE_WITH_CRC: usize = RMW_ATTACHMENT_SIZE + SAFETY_TAIL_SIZE;

/// Write the safety tail of `att`, whose first `RMW_ATTACHMENT_SIZE` bytes
/// are the frame's RMW header: the version 2 CRC over the endpoint's Data ID,
/// that header, the version and `payload`, then the version. The one encoder
/// every safety publish uses.
// GitHub #6037 -- the version 2 tail; GitHub #6038 -- each endpoint states
// its own Data ID (`TopicInfo::data_id`).
#[cfg(feature = "safety-e2e")]
pub(crate) fn seal_safety_tail(
    att: &mut [u8; RMW_ATTACHMENT_SIZE_WITH_CRC],
    data_id: u16,
    payload: &[u8],
) {
    let crc = nros_rmw::frame_crc(data_id, &att[..RMW_ATTACHMENT_SIZE], payload);
    att[RMW_ATTACHMENT_SIZE..RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE]
        .copy_from_slice(&crc.to_le_bytes());
    att[RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE] = nros_rmw::CRC_INPUT_VERSION;
}

/// Flip the sealed CRC of `att` by `xor`. Zero (every publish outside an
/// armed test fault) leaves it as sealed.
// GitHub #7297 -- the test-only E2E fault hook corrupts the CRC this way.
#[cfg(feature = "safety-e2e")]
pub(crate) fn xor_safety_crc(att: &mut [u8; RMW_ATTACHMENT_SIZE_WITH_CRC], xor: u32) {
    let crc = &mut att[RMW_ATTACHMENT_SIZE..RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE];
    let sealed = u32::from_le_bytes([crc[0], crc[1], crc[2], crc[3]]);
    crc.copy_from_slice(&(sealed ^ xor).to_le_bytes());
}

/// The CRC verdict of a received attachment: `Some(true)` or `Some(false)`
/// for a version 2 tail whose CRC matches or not (a mismatch is corruption or
/// another Data ID, which a receiver cannot tell apart), and `None` for no
/// tail, a version 1 tail (37 bytes: a CRC over the payload alone, which a
/// version 2 receiver does not check) or an unknown version. The one decoder.
#[cfg(feature = "safety-e2e")]
pub(crate) fn safety_tail_verdict(attachment: &[u8], payload: &[u8], data_id: u16) -> Option<bool> {
    if attachment.len() < RMW_ATTACHMENT_SIZE_WITH_CRC
        || attachment[RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE] != nros_rmw::CRC_INPUT_VERSION
    {
        return None;
    }
    let mut b = [0u8; SAFETY_CRC_SIZE];
    b.copy_from_slice(&attachment[RMW_ATTACHMENT_SIZE..RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE]);
    Some(
        u32::from_le_bytes(b)
            == nros_rmw::frame_crc(data_id, &attachment[..RMW_ATTACHMENT_SIZE], payload),
    )
}

/// Null-terminated locator string buffer size.
pub(crate) const LOCATOR_BUFFER_SIZE: usize = 128;

/// Property key/value buffer size for session configuration.
/// std builds must hold file paths (TLS certificate paths, etc.) → 256.
/// no_std / bare-metal builds (e.g. esp32-c3, 18 KB stack) carry only small
/// property values (scouting/listen/zid) and have no TLS; the full 256 ×
/// `MAX_SESSION_PROPERTIES` × 2 (key+val) = 4 KB stack frame in
/// `ZenohSession::new` (~~`SmoltcpSession::new`~~ when issue 0064 measured it)
/// overflows the small stack into `.bss`, so
/// shrink it there. 64 covers every embedded property value.
#[cfg(feature = "std")]
pub(crate) const CONFIG_PROPERTY_SIZE: usize = 256;
#[cfg(not(feature = "std"))]
pub(crate) const CONFIG_PROPERTY_SIZE: usize = 64;

/// Maximum number of session configuration properties.
///
/// phase-206 W3 — split by build, for the same reason `CONFIG_PROPERTY_SIZE`
/// above is. zenoh-pico defines 23 run-time keys; `mode` and `connect` arrive
/// as dedicated `zpico_init_with_config` arguments, and the 13 TLS keys split
/// into a listen-side set and a connect-side set, so a full mTLS client states
/// roughly ten at once. Eight could not express that — and the overflow used
/// to be a silent `.min()` truncation, so the properties past the eighth
/// simply never happened.
///
/// The embedded cap stays 8: this array is `MAX_SESSION_PROPERTIES` × 2 ×
/// `CONFIG_PROPERTY_SIZE` bytes of stack in `ZenohSession::new`, no `no_std`
/// build has TLS at all (`Z_FEATURE_LINK_TLS` is a hosted/mbedtls build), and
/// issue 0064 is what a 4 KB frame costs on an esp32-c3. Overflow is now an
/// error on both, so a target that cannot carry a configuration says so
/// instead of carrying part of it.
#[cfg(feature = "std")]
pub(crate) const MAX_SESSION_PROPERTIES: usize = 16;
#[cfg(not(feature = "std"))]
pub(crate) const MAX_SESSION_PROPERTIES: usize = 8;

// KEYEXPR_STRING_SIZE and KEYEXPR_BUFFER_SIZE are generated by build.rs
// from the NROS_ZENOH_KEYEXPR_STRING_BYTES env var (default 256).
pub(crate) use crate::config::{KEYEXPR_BUFFER_SIZE, KEYEXPR_STRING_SIZE};

/// Buffer size for topic/namespace name mangling.
const MANGLED_NAME_SIZE: usize = 64;

/// 16-byte ZID formatted as hexadecimal (32 ASCII characters).
const ZID_HEX_SIZE: usize = 32;

/// QoS encoding string buffer size: the longest chunk `to_qos_string` can
/// write, every field stated at its widest
/// (`2:1:2,4294967295:4294967,999000000:4294967,999000000:3,4294967,999000000`,
/// 72 bytes). It was 32 while deadline, lifespan and liveliness were never
/// stated (phase-556 W6); a shorter buffer would truncate a token silently.
const QOS_STRING_SIZE: usize = 72;

/// Placeholder timestamp increment per publish (1ms in nanoseconds).
/// Retained as a documented landing place for legacy callers; the
/// publisher path now uses `<P as PlatformClock>::clock_ms()` directly
/// (Phase 108.C.zenoh.2).
#[allow(dead_code)]
pub(crate) const TIMESTAMP_INCREMENT_NS: i64 = 1_000_000;

/// Attachment buffer size: 33 bytes normally, 38 with the safety tail
#[cfg(not(feature = "safety-e2e"))]
pub(crate) const SUBSCRIBER_ATTACHMENT_BUF_SIZE: usize = RMW_ATTACHMENT_SIZE;
#[cfg(feature = "safety-e2e")]
pub(crate) const SUBSCRIBER_ATTACHMENT_BUF_SIZE: usize = RMW_ATTACHMENT_SIZE_WITH_CRC;

// `PUBLISHER_TX_BUFFER_SIZE` is re-exported unconditionally, like its
// subscriber-side twins — the publisher TX arena that consumes it is behind the
// `lending` feature, but the knob's value is a build fact either way and a
// feature-gated re-export would hide it from anyone sizing an image (issue 0813).
pub use crate::config::{
    MAX_LARGE_SUBSCRIBERS, PUBLISHER_TX_BUFFER_SIZE, SERVICE_BUFFER_SIZE, SUBSCRIBER_BUFFER_SIZE,
    SUBSCRIBER_LARGE_SIZE, SUBSCRIBER_RING_DEPTH, SUBSCRIBER_SIZE_THRESHOLD,
};

// ============================================================================
// Runtime wake callback — async transport-arrival signal (no_std-safe)
// ============================================================================
//
use crate::zpico::ZPICO_MAX_SESSIONS;

// Issue #0317 — the nros-node executor installs a runtime wake callback on the
// session via `Session::set_wake_callback` (→ `nros_rmw_runtime_wake_cb`, which
// fires the wake-latency probe's `on_wake` T0 + signals the executor cv). The
// zpico shim fired it only from the main-thread `drive_io` poll path
// (`if spin_once() saw work`). On the MULTI-THREADED backend the sample is
// received by the async read task, so `drive_io`'s `spin_once` returns 0 and the
// wake-cb never fires — even though the sample is enqueued + later dispatched.
// Mirror the runtime wake-cb into a table here so the read-task arrival hook
// (`subscriber_notify_callback` / service notify) can fire it at the real
// arrival instant, regardless of `std`.
//
// The table is PER SESSION, indexed by the session's pool index
// (`zpico_session_index`), because an arrival belongs to one session and
// that session's executor is the one to wake (issue 1929). It was one
// process-global slot, on the assumption of one executor/session per image;
// with two sessions under two executors in one process, the LAST session to
// install a callback owned every arrival, and the first session's executor
// slept out each `spin_once` bound and took one sample per spin (5 of 4999
// at 1 kHz, measured). An index outside the pool (a handle the C pool does
// not own, or the no-C stub, which answers -1) maps to slot 0 — the old
// single-slot behaviour, which is exact for a single-session process.

/// One `(callback, ctx)` row per session pool slot. Generic over the row count
/// so a test can exercise two sessions whatever `ZPICO_MAX_SESSIONS` this build
/// resolved to.
pub(crate) struct RuntimeWakeTable<const N: usize> {
    cb: [portable_atomic::AtomicPtr<()>; N],
    ctx: [portable_atomic::AtomicPtr<core::ffi::c_void>; N],
}

impl<const N: usize> RuntimeWakeTable<N> {
    pub(crate) const fn new() -> Self {
        Self {
            cb: [const { portable_atomic::AtomicPtr::new(core::ptr::null_mut()) }; N],
            ctx: [const { portable_atomic::AtomicPtr::new(core::ptr::null_mut()) }; N],
        }
    }

    /// The row for a session pool index; see the table's comment.
    fn slot(session_index: i32) -> usize {
        if session_index >= 0 && (session_index as usize) < N {
            session_index as usize
        } else {
            0
        }
    }

    pub(crate) fn set(
        &self,
        session_index: i32,
        cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
        ctx: *mut core::ffi::c_void,
    ) {
        use portable_atomic::Ordering;
        let i = Self::slot(session_index);
        let cb_ptr = cb.map_or(core::ptr::null_mut(), |f| f as *mut ());
        self.cb[i].store(cb_ptr, Ordering::Release);
        self.ctx[i].store(ctx, Ordering::Release);
    }

    pub(crate) fn fire(&self, session_index: i32) {
        use portable_atomic::Ordering;
        let i = Self::slot(session_index);
        let cb = self.cb[i].load(Ordering::Acquire);
        if !cb.is_null() {
            let ctx = self.ctx[i].load(Ordering::Acquire);
            // SAFETY: `cb` was installed from `set_wake_callback` as an
            // `unsafe extern "C" fn(*mut c_void)`; `ctx` is the executor-owned
            // wake state that outlives the session (cleared to null on executor
            // drop).
            let f: unsafe extern "C" fn(*mut core::ffi::c_void) =
                unsafe { core::mem::transmute(cb) };
            unsafe { f(ctx) };
        }
    }
}

static RUNTIME_WAKE: RuntimeWakeTable<ZPICO_MAX_SESSIONS> = RuntimeWakeTable::new();

/// The pool index of `session`, for keying the wake table.
pub(crate) fn session_wake_index(session: *mut zpico_sys::zpico_session_t) -> i32 {
    // SAFETY: `zpico_session_index` only compares the pointer against the
    // session pool's bounds; it never dereferences it.
    unsafe { zpico_sys::zpico_session_index(session) }
}

/// Record the runtime wake callback of the session at `session_index` so the
/// async arrival path can fire it. Called from `Session::set_wake_callback`.
pub(crate) fn set_runtime_wake_cb(
    session_index: i32,
    cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
    ctx: *mut core::ffi::c_void,
) {
    RUNTIME_WAKE.set(session_index, cb, ctx);
}

/// Fire the runtime wake callback (→ probe `on_wake` T0 + executor cv-signal)
/// of the session at `session_index`, if one is installed. Invoked from the
/// read-task arrival hooks so a blocked executor is woken and the probe
/// timestamps a real transport arrival on the multi-threaded backend.
/// no_std-safe; a no-op when that session has no callback installed.
pub(crate) fn fire_runtime_wake(session_index: i32) {
    RUNTIME_WAKE.fire(session_index);
}

/// One entity's wake cell: the waker the read task wakes on an arrival, plus a
/// count of wakes running right now.
///
/// GitHub #7485 -- the waker in here does not own what it points at (the cffi
/// adapter's waker borrows the entity's host entry, which is freed with the
/// entity). An arrival TAKES the waker and then wakes it, on the read task, and
/// the entity can be dropped on another thread in between. Emptying the cell at
/// drop (#7483) is not enough: the read task may already hold the waker. So a
/// wake is counted while it runs, and [`Self::disarm`] waits for the count to
/// reach zero before the entity may be freed. Every cell a backend arms with a
/// borrowed waker is a `WakeCell`, and every arrival goes through
/// [`Self::wake_or_session`], so there is one take-then-wake and one teardown.
pub(crate) struct WakeCell {
    waker: atomic_waker::AtomicWaker,
    in_flight: portable_atomic::AtomicUsize,
}

impl WakeCell {
    pub(crate) const fn new() -> Self {
        Self {
            waker: atomic_waker::AtomicWaker::new(),
            in_flight: portable_atomic::AtomicUsize::new(0),
        }
    }

    /// Store `waker` for the next arrival.
    pub(crate) fn register(&self, waker: &core::task::Waker) {
        self.waker.register(waker);
    }

    /// Take the stored waker without waking it. Only for moving a waker to
    /// another cell; to stop an entity from being woken, use [`Self::disarm`].
    pub(crate) fn take(&self) -> Option<core::task::Waker> {
        self.waker.take()
    }

    /// phase-397 W2 — an arrival on one entity: wake the waker that entity
    /// holds, and fall back to the session's runtime wake only when it holds
    /// none.
    ///
    /// A held waker ATTRIBUTES the arrival. The executor that owns the entity
    /// registered it (`*_set_on_new_*_callback`, re-armed on every wake by the
    /// cffi adapter), so it is woken through that waker by slot, and every
    /// other executor sharing this session is not: the wake fan-out stopped
    /// waking all of them per arrival (phase-436 step 5 measured 7-9 us of CPU
    /// each).
    ///
    /// An EMPTY cell is the case the session wake exists for. Nobody
    /// attributed this entity, or an async caller's future already took its
    /// wake and has not polled again, or the waiter is `Promise::wait`, which
    /// registers nothing and parks on the runtime wake. `take` + `wake` is
    /// exactly `AtomicWaker::wake`, so a one-shot async caller sees no change.
    pub(crate) fn wake_or_session(&self, session_index: i32) {
        // Counted BEFORE the take, so a `disarm` that misses this waker (we
        // took it first) sees the count and waits for the wake to finish.
        self.in_flight
            .fetch_add(1, portable_atomic::Ordering::SeqCst);
        match self.waker.take() {
            Some(w) => w.wake(),
            None => fire_runtime_wake(session_index),
        }
        self.in_flight
            .fetch_sub(1, portable_atomic::Ordering::SeqCst);
    }

    /// Stop this cell from waking anything its owner armed, before the owner
    /// is freed. On return no wake through this cell is running and the cell
    /// is empty.
    ///
    /// A wake that is running may re-arm the cell (the cffi adapter re-arms
    /// before it calls out), so the cell is emptied again once the running
    /// wakes are done. Must not be called from inside a wake through the same
    /// cell, which would wait on itself.
    pub(crate) fn disarm(&self) {
        drop(self.waker.take());
        self.wait_idle();
        drop(self.waker.take());
    }

    /// Wait until no wake through this cell is running. For an owner with
    /// several cells that re-arm each other: empty them all, wait on them all,
    /// then empty them all again (see `ZenohServiceClient`'s `Drop`).
    pub(crate) fn wait_idle(&self) {
        let mut spins = 0u32;
        while self.in_flight.load(portable_atomic::Ordering::SeqCst) != 0 {
            // The wake runs on the read task, which on an RTOS may be below the
            // dropping thread's priority: yield to it rather than spin.
            if spins < 64 {
                spins += 1;
                core::hint::spin_loop();
            } else {
                crate::zpico::sleep_ms(1);
            }
        }
    }
}

// ============================================================================
// Error Conversion
// ============================================================================

impl From<ZpicoError> for TransportError {
    fn from(err: ZpicoError) -> Self {
        // issue 0870 — `Generic` and `Session` both become `ConnectionFailed`
        // below, so by the time a caller sees it the reason is gone. Issue 0465
        // records what that costs: an exhausted session pool "spent two months
        // looking like `Transport(ConnectionFailed)` — a router/network
        // problem, and chased as one". Naming the variant here is the same
        // remedy 0465 applied one frame up, and it only runs on a path that has
        // already failed.
        //
        // `nros_log`, not `eprintln!`: this crate reaches `no_std` targets, and
        // std stdio is FATAL on Zephyr native_sim (issue 0589).
        // ONLY the two ambiguous variants. This conversion is on the hot
        // path — `drive_io` maps `Timeout` on every quiet tick (issue 0387),
        // so logging unconditionally would flood the console of a working
        // image. `Generic` and `Session` are the pair that collapse into one
        // `ConnectionFailed`, and they are the only ones whose identity is
        // lost here; every other variant maps 1:1 and needs no announcement.
        if matches!(err, ZpicoError::Generic | ZpicoError::Session) {
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "zpico {:?} -> ConnectionFailed (the two are indistinguishable downstream)",
                err
            );
        }
        match err {
            ZpicoError::Generic => TransportError::ConnectionFailed,
            ZpicoError::Config => TransportError::InvalidArgument,
            ZpicoError::Session => TransportError::ConnectionFailed,
            ZpicoError::Task => TransportError::TaskStartFailed,
            ZpicoError::KeyExpr => TransportError::TopicNameInvalid,
            // Issue 0465 — `Full` means a COMPILE-TIME capacity was exceeded
            // (`ZPICO_MAX_SESSIONS`, `ZPICO_MAX_PUBLISHERS`, …), so it is a
            // configuration fact, not a runtime failure of whatever call
            // happened to hit the ceiling. It used to say
            // `PublisherCreationFailed`, which is actively wrong when the
            // exhausted pool is the SESSION pool and no publisher is involved.
            //
            // `InvalidConfig` also maps to `NROS_RMW_RET_INVALID_ARGUMENT` (-4)
            // rather than the generic -1, so the distinction survives the C ABI
            // instead of arriving as an indistinguishable "rmw_ret error".
            ZpicoError::Full => TransportError::InvalidConfig,
            ZpicoError::Invalid => TransportError::InvalidArgument,
            ZpicoError::Publish => TransportError::PublishFailed,
            ZpicoError::NotOpen => TransportError::Disconnected,
            ZpicoError::Timeout => TransportError::Timeout,
        }
    }
}

// ============================================================================
// RMW Attachment Support
// ============================================================================

/// RMW attachment data for rmw_zenoh compatibility
///
/// This metadata is attached to each published message and is required
/// for ROS 2 nodes using rmw_zenoh_cpp to receive messages.
#[derive(Debug, Clone, Copy)]
pub struct RmwAttachment {
    /// Message sequence number (incremented per publish)
    pub sequence_number: i64,
    /// Timestamp in nanoseconds
    pub timestamp: i64,
    /// The sender's entity gid — XXH3-128 of its liveliness keyexpr
    /// ([`entity_gid::entity_gid`]), the derivation
    /// `rmw_zenoh_cpp` uses for its own entities.
    pub rmw_gid: [u8; RMW_GID_SIZE],
}

impl RmwAttachment {
    /// Serialize the attachment in the format expected by rmw_zenoh_cpp
    ///
    /// Format:
    /// - int64: sequence_number (little-endian, 8 bytes)
    /// - int64: timestamp (little-endian, 8 bytes)
    /// - VLE length (1 byte for length 16)
    /// - 16 x uint8: GID
    pub fn serialize(&self, buf: &mut [u8; RMW_ATTACHMENT_SIZE]) {
        // Sequence number (little-endian)
        buf[0..8].copy_from_slice(&self.sequence_number.to_le_bytes());
        // Timestamp (little-endian)
        buf[8..16].copy_from_slice(&self.timestamp.to_le_bytes());
        // VLE length (16 fits in single byte)
        buf[16] = RMW_GID_SIZE as u8;
        // GID bytes
        buf[17..33].copy_from_slice(&self.rmw_gid);
    }
}

impl RmwAttachment {
    /// Deserialize attachment from raw bytes received from RMW
    ///
    /// Format:
    /// - int64: sequence_number (little-endian, 8 bytes)
    /// - int64: timestamp (little-endian, 8 bytes)
    /// - VLE length (1 byte for length 16)
    /// - 16 x uint8: GID
    ///
    /// Returns None if the buffer is too small or malformed.
    pub fn deserialize(buf: &[u8]) -> Option<Self> {
        if buf.len() < RMW_ATTACHMENT_SIZE {
            return None;
        }

        // Parse sequence number (little-endian)
        let sequence_number = i64::from_le_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]);

        // Parse timestamp (little-endian)
        let timestamp = i64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]);

        // Parse VLE length (should be 16)
        let gid_len = buf[16] as usize;
        if gid_len != RMW_GID_SIZE {
            return None;
        }

        // Parse GID
        let mut rmw_gid = [0u8; RMW_GID_SIZE];
        rmw_gid.copy_from_slice(&buf[17..33]);

        Some(Self {
            sequence_number,
            timestamp,
            rmw_gid,
        })
    }
}

/// Message information parsed from RMW attachment
///
/// This struct contains metadata about a received message, extracted
/// from the rmw_zenoh attachment.
#[derive(Debug, Clone, Copy)]
pub struct MessageInfo {
    /// Message sequence number from the publisher
    pub sequence_number: i64,
    /// Timestamp in nanoseconds (source time)
    pub timestamp_ns: i64,
    /// Publisher's Global Identifier
    pub publisher_gid: [u8; RMW_GID_SIZE],
    /// When this subscriber RECEIVED the sample, wall-clock ns
    /// since the Unix epoch, stamped by the ring producer (the sample
    /// callback), as `rmw_zenoh_cpp` stamps `received_timestamp`. 0 = not
    /// stamped (no wall clock, or not read from a ring slot).
    pub received_timestamp_ns: i64,
}

impl MessageInfo {
    /// Parse MessageInfo from raw attachment data
    ///
    /// Returns None if no attachment or if parsing fails. The attachment
    /// carries no receive time, so `received_timestamp_ns` is 0.
    pub fn from_attachment(attachment: &[u8]) -> Option<Self> {
        RmwAttachment::deserialize(attachment).map(|att| Self {
            sequence_number: att.sequence_number,
            timestamp_ns: att.timestamp,
            publisher_gid: att.rmw_gid,
            received_timestamp_ns: 0,
        })
    }

    /// Issue 2135 — this message's metadata in the runtime's shape: the
    /// attachment's three fields plus the receive stamp.
    pub(crate) fn to_core(self) -> nros_core::MessageInfo {
        let mut info = nros_core::MessageInfo::new();
        info.set_publication_sequence_number(self.sequence_number);
        info.set_source_timestamp(nros_core::Time::from_nanos(self.timestamp_ns));
        info.set_received_timestamp(nros_core::Time::from_nanos(self.received_timestamp_ns));
        // 16 on the wire (`rmw_zenoh_cpp`'s attachment layout, which
        // cannot move), 24 in the field. One spelling of the padding.
        info.set_publisher_gid(nros_core::pad_publisher_gid(&self.publisher_gid));
        info.set_from_intra_process(local_gids::is_local(&self.publisher_gid));
        info
    }
}

/// Issue 2135 — the platform's wall clock in ns since the Unix epoch, the
/// clock upstream stamps `received_timestamp` from (`system_clock::now()` in
/// `rmw_zenoh_cpp`). 0 when the platform has none, which every reader treats
/// as "not stamped".
pub(crate) fn wall_clock_ns() -> i64 {
    unsafe extern "C" {
        fn nros_platform_time_now_ns() -> u64;
    }
    // SAFETY: a platform-ABI symbol every port defines; no arguments.
    let ns = unsafe { nros_platform_time_now_ns() };
    ns.min(i64::MAX as u64) as i64
}

/// The SOURCE timestamp a sample or request carries in its attachment, in ns
/// since the Unix epoch: the platform's WALL clock, as `rmw_zenoh_cpp` stamps
/// it (`system_clock::now()`), and on the same clock the receiver stamps
/// `received_timestamp` from ([`wall_clock_ns`]). `fallback` (a sequence-derived
/// value, so stamps still increase) when the platform has no wall clock.
///
/// The one spelling for every attachment writer (publisher and service
/// client). The publisher used to derive its stamp from the shim's MONOTONIC
/// millisecond clock: correct for the durations that clock measures (issue
/// 2760), and a stamp on the wrong clock. A subscriber then saw a source stamp
/// of ~37 days (host uptime) against a 2026 receive stamp.
pub(crate) fn source_timestamp_ns(fallback: i64) -> i64 {
    match wall_clock_ns() {
        0 => fallback,
        ns => ns,
    }
}

// ============================================================================
// Ros2Liveliness Helper
// ============================================================================

/// ROS 2 liveliness key expression builder for the shim transport
///
/// Generates the key expressions required for ROS 2 discovery via rmw_zenoh.
///
/// Protocol format:
/// `{PREFIX}/{domain_id}/{zid}/{version}/{entity}/%/{ns}/{node}[/{topic}/{type}/{hash}/{qos}]`
pub struct Ros2Liveliness;

// rmw_zenoh liveliness protocol constants
const LIVELINESS_PREFIX: &str = "@ros2_lv";
const PROTO_VERSION_NODE: &str = "0/0";
/// The `<node_id>/<entity_id>` pair a DISCOVERY query must not pin (issue 0890).
///
/// There is no ~~`PROTO_VERSION_TOPIC`~~ any more. The name was always wrong: the
/// two chunks are a node id and an ENTITY id, not a protocol version, and
/// issue 0292 measured what pinning them costs — every entity of an action
/// server collided at id 11 in `rmw_zenoh_cpp`'s graph cache and deduped to
/// one, so `ros2 action list` was empty. 0292 fixed the four DECLARATION
/// builders and left the two WILDCARD builders on the constant, where the same
/// literal stops being a collision and becomes a filter: a query pinned to
/// `0/11` matches only the eleventh entity a session declares.
///
/// A discovery query wildcards BOTH chunks. Not `0/*`: our own nodes use node
/// id 0, but the peers worth discovering are native `rmw_zenoh_cpp` ones, and
/// their node id is not ours to assume.
const ENTITY_ANY: &str = "*/*";
const ENTITY_NODE: &str = "NN";
const ENTITY_PUBLISHER: &str = "MP";
const ENTITY_SUBSCRIBER: &str = "MS";
const ENTITY_SERVICE_SERVER: &str = "SS";
const ENTITY_SERVICE_CLIENT: &str = "SC";

/// What a liveliness token describes.
///
/// The two-letter tokens are `rmw_zenoh_cpp`'s, not ours to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Node,
    Publisher,
    Subscriber,
    ServiceServer,
    ServiceClient,
}

impl EntityKind {
    /// `None` for an unrecognised token. A kind we do not know is not a kind we
    /// can report an entity as — guessing here would put a real node in the
    /// wrong column of `ros2 node info`.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            ENTITY_NODE => Some(Self::Node),
            ENTITY_PUBLISHER => Some(Self::Publisher),
            ENTITY_SUBSCRIBER => Some(Self::Subscriber),
            ENTITY_SERVICE_SERVER => Some(Self::ServiceServer),
            ENTITY_SERVICE_CLIENT => Some(Self::ServiceClient),
            _ => None,
        }
    }
}

/// One parsed `@ros2_lv` token. Every string BORROWS from the keyexpr it was
/// parsed from, and names stay MANGLED — see `Ros2Liveliness::parse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivelinessEntity<'a> {
    /// The whole token, as received. `rmw_zenoh_cpp` derives an
    /// entity's gid by hashing exactly this string ([`entity_gid::entity_gid`]),
    /// so it is what a graph query reports an endpoint's gid from.
    pub keyexpr: &'a str,
    pub domain_id: u32,
    pub zid: &'a str,
    pub node_id: u32,
    pub entity_id: u32,
    pub kind: EntityKind,
    /// Mangled (`%demo`), as it appears on the wire.
    pub namespace: &'a str,
    pub node_name: &'a str,
    /// `None` for a node token; `Some` for every entity kind.
    pub topic: Option<&'a str>,
    pub type_name: Option<&'a str>,
    pub type_hash: Option<&'a str>,
    pub qos: Option<&'a str>,
}

/// Issue 1828 — a liveliness key's type-hash SEGMENT is never empty. An
/// endpoint that knows no hash (the config-driven bridge forwards bytes with no
/// typed message, so its `type_hash` defaults to `""`) produced `<type>//<qos>`,
/// and zenoh refuses an empty chunk as `KeyExpr`: the entity worked and was
/// invisible to `ros2 node list`. The placeholder is the one the Humble data
/// key already uses for "no hash" (`keyexpr.rs`).
/// The hash itself is this build's edition's for `type_name`
/// ([`crate::keyexpr::wire_type_hash`], GitHub #7703).
fn hash_segment<'a>(type_name: &str, type_hash: &'a str) -> &'a str {
    let type_hash = crate::keyexpr::wire_type_hash(type_name, type_hash);
    if type_hash.is_empty() {
        "TypeHashNotSupported"
    } else {
        type_hash
    }
}

impl Ros2Liveliness {
    /// Build a node liveliness key expression
    ///
    /// Format: `@ros2_lv/<domain_id>/<zid>/0/0/NN/%/<mangled_ns>/<node_name>`
    ///
    /// The namespace is mangled using the same rules as topic names:
    /// - `/` → `%`
    /// - `/demo` → `%demo`
    /// - `/ns/sub` → `%ns%sub`
    pub fn node_keyexpr<const N: usize>(
        domain_id: u32,
        zid: &ZenohId,
        namespace: &str,
        node_name: &str,
    ) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let mut zid_hex = [0u8; ZID_HEX_SIZE];
        zid.to_hex_bytes(&mut zid_hex);
        let zid_str = core::str::from_utf8(&zid_hex).unwrap_or("");
        let ns_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(namespace);
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/{}/{}/{}/%/{}/{}",
                LIVELINESS_PREFIX,
                domain_id,
                zid_str,
                PROTO_VERSION_NODE,
                ENTITY_NODE,
                ns_mangled.as_str(),
                node_name
            ),
        );
        key
    }

    /// Build a publisher liveliness key expression
    ///
    /// Format: `@ros2_lv/<domain_id>/<zid>/0/<entity_id>/MP/%/<mangled_ns>/<node_name>/<topic>/<type>/<hash>/<qos>`
    /// Note: type_hash already includes the `RIHS01_` prefix from generated code
    pub fn publisher_keyexpr<const N: usize>(
        domain_id: u32,
        zid: &ZenohId,
        entity_id: u32,
        namespace: &str,
        node_name: &str,
        topic: &TopicInfo,
        qos: &QoSProfile,
    ) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let mut zid_hex = [0u8; ZID_HEX_SIZE];
        zid.to_hex_bytes(&mut zid_hex);
        let zid_str = core::str::from_utf8(&zid_hex).unwrap_or("");
        // Mangle topic name: replace slashes with percent signs
        let topic_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(topic.name);
        let ns_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(namespace);
        let qos_string: heapless::String<QOS_STRING_SIZE> = qos.to_qos_string();
        // `<node_id>/<entity_id>` — node is 0, entity id is per-session unique
        // (issue #0292); a hardcoded id collided every entity in a participant.
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/{}/0/{}/{}/%/{}/{}/{}/{}/{}/{}",
                LIVELINESS_PREFIX,
                domain_id,
                zid_str,
                entity_id,
                ENTITY_PUBLISHER,
                ns_mangled.as_str(),
                node_name,
                topic_mangled.as_str(),
                crate::keyexpr::DdsTypeName(topic.type_name),
                hash_segment(topic.type_name, topic.type_hash),
                qos_string.as_str()
            ),
        );
        key
    }

    /// Build a subscriber liveliness key expression
    ///
    /// Format: `@ros2_lv/<domain_id>/<zid>/0/<entity_id>/MS/%/<mangled_ns>/<node_name>/<topic>/<type>/<hash>/<qos>`
    /// Note: type_hash already includes the `RIHS01_` prefix from generated code
    pub fn subscriber_keyexpr<const N: usize>(
        domain_id: u32,
        zid: &ZenohId,
        entity_id: u32,
        namespace: &str,
        node_name: &str,
        topic: &TopicInfo,
        qos: &QoSProfile,
    ) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let mut zid_hex = [0u8; ZID_HEX_SIZE];
        zid.to_hex_bytes(&mut zid_hex);
        let zid_str = core::str::from_utf8(&zid_hex).unwrap_or("");
        let topic_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(topic.name);
        let ns_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(namespace);
        let qos_string: heapless::String<QOS_STRING_SIZE> = qos.to_qos_string();
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/{}/0/{}/{}/%/{}/{}/{}/{}/{}/{}",
                LIVELINESS_PREFIX,
                domain_id,
                zid_str,
                entity_id,
                ENTITY_SUBSCRIBER,
                ns_mangled.as_str(),
                node_name,
                topic_mangled.as_str(),
                crate::keyexpr::DdsTypeName(topic.type_name),
                hash_segment(topic.type_name, topic.type_hash),
                qos_string.as_str()
            ),
        );
        key
    }

    /// Build a service server liveliness key expression
    ///
    /// Format: `@ros2_lv/<domain_id>/<zid>/0/<entity_id>/SS/%/<mangled_ns>/<node_name>/<service>/<type>/<hash>/<qos>`
    /// Note: type_hash already includes the `RIHS01_` prefix from generated code
    pub fn service_server_keyexpr<const N: usize>(
        domain_id: u32,
        zid: &ZenohId,
        entity_id: u32,
        namespace: &str,
        node_name: &str,
        service: &ServiceInfo,
        qos: &QoSProfile,
    ) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let mut zid_hex = [0u8; ZID_HEX_SIZE];
        zid.to_hex_bytes(&mut zid_hex);
        let zid_str = core::str::from_utf8(&zid_hex).unwrap_or("");
        let service_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(service.name);
        let ns_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(namespace);
        let qos_string: heapless::String<QOS_STRING_SIZE> = qos.to_qos_string();
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/{}/0/{}/{}/%/{}/{}/{}/{}/{}/{}",
                LIVELINESS_PREFIX,
                domain_id,
                zid_str,
                entity_id,
                ENTITY_SERVICE_SERVER,
                ns_mangled.as_str(),
                node_name,
                service_mangled.as_str(),
                crate::keyexpr::DdsTypeName(service.type_name),
                hash_segment(service.type_name, service.type_hash),
                qos_string.as_str()
            ),
        );
        key
    }

    /// Build a service client liveliness key expression
    ///
    /// Format: `@ros2_lv/<domain_id>/<zid>/0/<entity_id>/SC/%/<mangled_ns>/<node_name>/<service>/<type>/<hash>/<qos>`
    /// Note: type_hash already includes the `RIHS01_` prefix from generated code
    pub fn service_client_keyexpr<const N: usize>(
        domain_id: u32,
        zid: &ZenohId,
        entity_id: u32,
        namespace: &str,
        node_name: &str,
        service: &ServiceInfo,
        qos: &QoSProfile,
    ) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let mut zid_hex = [0u8; ZID_HEX_SIZE];
        zid.to_hex_bytes(&mut zid_hex);
        let zid_str = core::str::from_utf8(&zid_hex).unwrap_or("");
        let service_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(service.name);
        let ns_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(namespace);
        let qos_string: heapless::String<QOS_STRING_SIZE> = qos.to_qos_string();
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/{}/0/{}/{}/%/{}/{}/{}/{}/{}/{}",
                LIVELINESS_PREFIX,
                domain_id,
                zid_str,
                entity_id,
                ENTITY_SERVICE_CLIENT,
                ns_mangled.as_str(),
                node_name,
                service_mangled.as_str(),
                crate::keyexpr::DdsTypeName(service.type_name),
                hash_segment(service.type_name, service.type_hash),
                qos_string.as_str()
            ),
        );
        key
    }

    /// Build a wildcard liveliness keyexpr matching any service-server token
    /// for the given service.
    ///
    /// Wildcard NODE liveliness keyexpr.
    ///
    /// Format: `@ros2_lv/<domain_id>/*/*/*/NN/%/*/*` — every field but the
    /// domain and the entity KIND wildcarded, because "which nodes exist" is a
    /// question about the whole domain.
    ///
    /// Node tokens use the fixed `0/0`, so `*/*` there is broader than we
    /// declare — deliberately: the peers
    /// worth enumerating are native `rmw_zenoh_cpp` nodes and their ids are not
    /// ours to assume.
    pub fn node_keyexpr_wildcard<const N: usize>(domain_id: u32) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/*/{}/{}/%/*/*",
                LIVELINESS_PREFIX, domain_id, ENTITY_ANY, ENTITY_NODE
            ),
        );
        key
    }

    /// The GRAPH CACHE keyexpr: every liveliness token
    /// on a domain, both shapes.
    ///
    /// `**` matches any number of chunks, so this covers the 9-chunk node token
    /// and the 13-chunk entity token alike — which no single-`*` pattern can.
    ///
    /// This width was tried once for the liveliness GET form and made things
    /// worse there (two tokens arrived, none of them a node token), because a
    /// get is an interest whose replies the router tags per interest id. A
    /// SUBSCRIBER has no such indirection: it simply matches, and the measured
    /// result is the whole graph rather than an arbitrary handful. Use this for
    /// the cache and the chunk-exact patterns for anything still querying.
    pub fn graph_keyexpr_wildcard<const N: usize>(domain_id: u32) -> heapless::String<N> {
        let mut out = heapless::String::new();
        let _ = core::fmt::write(
            &mut out,
            format_args!("{}/{}/**", LIVELINESS_PREFIX, domain_id),
        );
        out
    }

    /// Wildcard ENTITY liveliness keyexpr, all four kinds.
    ///
    /// NOTE: a `**` pattern was tried here to collapse this and
    /// the node wildcard into ONE standing query, because two concurrent
    /// liveliness gets do not both receive replies. It made things WORSE —
    /// measured, `**` delivered 2 tokens and none of them a node token, so node
    /// enumeration regressed from working to empty. Reverted; the concurrency
    /// problem is real and is NOT solved by widening the pattern.
    ///
    /// Format: `@ros2_lv/<domain_id>/*/*/*/*/%/*/*/*/*/*/*` — 13 chunks, every
    /// one wildcarded but the prefix and the domain, including the KIND, so a
    /// single standing query answers questions about publishers, subscribers,
    /// servers and clients alike. Four separate queries would put four sweeps on
    /// the wire to ask four things about one graph.
    ///
    /// Deliberately NOT merged with `node_keyexpr_wildcard`: a node token is 9
    /// chunks and an entity token is 13, and a single-`*` wildcard matches
    /// exactly one chunk, so no one pattern covers both shapes.
    pub fn entity_keyexpr_wildcard<const N: usize>(domain_id: u32) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let _ = core::fmt::write(
            &mut key,
            format_args!("{}/{}/*/*/*/*/%/*/*/*/*/*/*", LIVELINESS_PREFIX, domain_id),
        );
        key
    }

    /// Wildcard publisher liveliness keyexpr.
    ///
    /// Format: `@ros2_lv/<domain_id>/*/*/*/MP/%/*/*/<topic>/<type>/*/*`
    /// — wildcards on zid, namespace, node, type_hash, qos. Used by
    /// `ZenohSubscriber`'s LivelinessChanged emulation: the subscriber
    /// periodically polls this keyexpr via `liveliness_get_start` to
    /// discover any publisher matching its own (topic, type) pair, and
    /// fires `LivelinessChanged` on alive-state transitions.
    pub fn publisher_keyexpr_wildcard<const N: usize>(
        domain_id: u32,
        topic: &TopicInfo,
    ) -> heapless::String<N> {
        let mut key = heapless::String::new();
        let topic_mangled = Self::mangle_topic_name::<MANGLED_NAME_SIZE>(topic.name);
        let _ = core::fmt::write(
            &mut key,
            format_args!(
                "{}/{}/*/{}/{}/%/*/*/{}/{}/*/*",
                LIVELINESS_PREFIX,
                domain_id,
                ENTITY_ANY,
                ENTITY_PUBLISHER,
                topic_mangled.as_str(),
                crate::keyexpr::DdsTypeName(topic.type_name),
            ),
        );
        key
    }

    /// Demangle a `%`-separated name back to a ROS name (`%demo` -> `/demo`).
    ///
    /// The inverse of `mangle_topic_name` (private), and deliberately written
    /// beside it: the two are one format, and the round-trip test below is what
    /// keeps them one.
    pub fn demangle_topic_name<const N: usize>(mangled: &str) -> heapless::String<N> {
        let mut out = heapless::String::new();
        for c in mangled.chars() {
            let _ = out.push(if c == '%' { '/' } else { c });
        }
        out
    }

    /// A liveliness token's type back to its ROS name: the inverse of
    /// `keyexpr::DdsTypeName` (`std_msgs::msg::dds_::String_` ->
    /// `std_msgs/msg/String`), which is how `rmw_zenoh_cpp`'s graph and
    /// `ros2 topic list -t` spell it.
    ///
    /// Anything not exactly `<pkg>::<kind>::dds_::<Name>_` passes through
    /// unchanged. `None` when the ROS form does not fit `N`: the caller then
    /// reports the wire form, never a truncated name, which would be a
    /// different and plausible type.
    // Issue 2775.
    pub fn demangle_type_name<const N: usize>(dds: &str) -> Option<heapless::String<N>> {
        let mut out = heapless::String::new();
        let mut parts = dds.split("::");
        let ros = match (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            (Some(pkg), Some(kind), Some("dds_"), Some(name), None)
                if !pkg.is_empty() && !kind.is_empty() && name.len() > 1 && name.ends_with('_') =>
            {
                let name = &name[..name.len() - 1];
                out.push_str(pkg)
                    .and_then(|()| out.push('/'))
                    .and_then(|()| out.push_str(kind))
                    .and_then(|()| out.push('/'))
                    .and_then(|()| out.push_str(name))
            }
            _ => out.push_str(dds),
        };
        ros.ok().map(|()| out)
    }

    /// Parse a `@ros2_lv` liveliness keyexpr.
    ///
    /// ```text
    /// @ros2_lv/<domain>/<zid>/<node_id>/<entity_id>/<kind>/%/<ns>/<node>
    /// @ros2_lv/<domain>/<zid>/<node_id>/<entity_id>/<kind>/%/<ns>/<node>/<topic>/<type>/<hash>/<qos>
    /// ```
    ///
    /// **Refuses rather than guesses.** A graph query that returns a plausible
    /// wrong answer is worse than one that returns none, so every deviation is
    /// `None`: an unknown entity kind, a missing chunk, a non-numeric domain or
    /// id, the wrong prefix, or an entity kind whose chunk count does not match
    /// its shape. Nothing is defaulted and nothing is inferred.
    ///
    /// Strings are BORROWED from `key` — no allocation, and the mangled forms
    /// are returned as they appear on the wire. Demangle with
    /// [`Self::demangle_topic_name`] when a ROS name is wanted; doing it here
    /// would need a buffer this seam has nowhere to put.
    ///
    /// The grammar is `rmw_zenoh_cpp`'s and is pinned by ROUND TRIP against the
    /// builders above rather than by a copy of the spec: whatever we declare,
    /// this parses, and the tests assert exactly that. A builder change that
    /// this parser does not follow fails there.
    pub fn parse(key: &str) -> Option<LivelinessEntity<'_>> {
        let mut it = key.split('/');
        if it.next()? != LIVELINESS_PREFIX {
            return None;
        }
        let domain_id: u32 = it.next()?.parse().ok()?;
        let zid = it.next()?;
        let node_id: u32 = it.next()?.parse().ok()?;
        let entity_id: u32 = it.next()?.parse().ok()?;
        let kind = EntityKind::from_token(it.next()?)?;
        // The enclave field. `rmw_zenoh_cpp` mangles it like a name and ours is
        // always the root, but its PRESENCE is structural — without it every
        // field after this point shifts by one and still parses, which is the
        // silent-wrong-answer shape this parser exists to avoid.
        let enclave = it.next()?;
        if enclave.is_empty() {
            return None;
        }
        let namespace = it.next()?;
        let node_name = it.next()?;
        if node_name.is_empty() {
            return None;
        }

        let rest = (it.next(), it.next(), it.next(), it.next());
        let (topic, type_name, type_hash, qos) = match (kind, rest) {
            // A node token ends at the node name.
            (EntityKind::Node, (None, None, None, None)) => (None, None, None, None),
            // Every other kind carries its topic/service tail, all four fields.
            (EntityKind::Node, _) => return None,
            (_, (Some(t), Some(ty), Some(h), Some(q))) => (Some(t), Some(ty), Some(h), Some(q)),
            _ => return None,
        };
        // Anything after the tail is a shape this parser does not know.
        if it.next().is_some() {
            return None;
        }

        Some(LivelinessEntity {
            keyexpr: key,
            domain_id,
            zid,
            node_id,
            entity_id,
            kind,
            namespace,
            node_name,
            topic,
            type_name,
            type_hash,
            qos,
        })
    }

    /// The mangler, reachable from outside this module.
    ///
    /// A wrapper rather than making `mangle_topic_name` public, so the callers
    /// inside this file keep using the short name and there is still exactly
    /// ONE implementation. Graph queries need it to compare a caller's ROS topic
    /// name against the mangled form on the wire.
    pub fn mangle_topic_name_pub<const N: usize>(topic: &str) -> heapless::String<N> {
        Self::mangle_topic_name::<N>(topic)
    }

    /// Mangle a topic name by replacing '/' with '%'
    fn mangle_topic_name<const N: usize>(topic: &str) -> heapless::String<N> {
        let mut mangled = heapless::String::new();
        for c in topic.chars() {
            if c == '/' {
                let _ = mangled.push('%');
            } else {
                let _ = mangled.push(c);
            }
        }
        mangled
    }
}

// ============================================================================
// Tests
// ============================================================================

/// Per-slot test locks for the shim's process-wide slot tables.
///
/// The unit tests address the subscriber and service slots by number and
/// several share one, so under plain `cargo test` (threads, not nextest's
/// processes) two tests cleared and filled each other's slot. A test holds
/// a slot for its whole body through the guard the `reset_*` helper returns.
#[cfg(test)]
pub(in crate::shim) mod test_slots {
    extern crate alloc;
    extern crate std;

    use alloc::vec::Vec;
    use core::cell::RefCell;
    use std::sync::{Mutex, MutexGuard, TryLockError};

    /// One lock per slot of one table; `table` names it in the re-lock panic.
    pub(in crate::shim) struct SlotLocks<const N: usize> {
        table: &'static str,
        locks: [Mutex<()>; N],
    }

    std::thread_local! {
        /// The `(table, slot)` pairs this test thread holds.
        static HELD: RefCell<Vec<(&'static str, usize)>> = const { RefCell::new(Vec::new()) };
    }

    impl<const N: usize> SlotLocks<N> {
        pub(in crate::shim) const fn new(table: &'static str) -> Self {
            Self {
                table,
                locks: [const { Mutex::new(()) }; N],
            }
        }

        /// Hold `slot` until the guard drops.
        ///
        /// The lock is not re-entrant, so a second hold of a slot this thread
        /// already has would wait on itself forever and hang every later test
        /// on that slot behind it. That is refused with a panic instead. A
        /// test that holds two slots takes them in ascending order, and the
        /// subscriber table before the service table.
        pub(in crate::shim) fn hold(&'static self, slot: usize) -> SlotGuard {
            let key = (self.table, slot);
            let lock = match self.locks[slot].try_lock() {
                Ok(lock) => lock,
                // A test that panicked while holding the slot poisons it; the
                // caller resets the slot anyway.
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    assert!(
                        !HELD.with(|held| held.borrow().contains(&key)),
                        "{} slot {slot} is already held by this test: clear it \
                         again instead of resetting it",
                        self.table
                    );
                    self.locks[slot]
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                }
            };
            HELD.with(|held| held.borrow_mut().push(key));
            SlotGuard { key, _lock: lock }
        }
    }

    /// One test's hold on one slot; dropping it frees the slot.
    #[must_use = "hold the slot for the whole test: `let _slot = ...`"]
    pub(in crate::shim) struct SlotGuard {
        key: (&'static str, usize),
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for SlotGuard {
        fn drop(&mut self) {
            HELD.with(|held| held.borrow_mut().retain(|k| *k != self.key));
        }
    }

    /// A second hold of a slot the test already has is a panic naming the
    /// fix, not a hang. Its own table, so no other test waits on it.
    #[test]
    #[should_panic(expected = "already held by this test")]
    fn a_second_hold_of_one_slot_panics_rather_than_hangs() {
        static LOCKS: SlotLocks<1> = SlotLocks::new("relock-check");
        let _first = LOCKS.hold(0);
        let _second = LOCKS.hold(0);
    }

    /// Dropping the guard frees the slot for the same thread again.
    #[test]
    fn a_dropped_hold_frees_the_slot() {
        static LOCKS: SlotLocks<1> = SlotLocks::new("release-check");
        drop(LOCKS.hold(0));
        let _again = LOCKS.hold(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Phase 212.x3 — `TopicKeyExpr` is only re-exported as `QosKeyExpr` at the
    // module top, so the tests that call `topic.to_key()` / `topic.to_key_wildcard()`
    // need it in scope explicitly. Without this, every platform-feature build of
    // `cargo check --tests` fails E0599 (default features skip the `shim` module
    // entirely and so don't surface it).
    use crate::keyexpr::TopicKeyExpr;

    /// GitHub #7485 -- a wake that already took the waker must finish before
    /// `disarm` returns, or the owner's host entry is freed under it. The
    /// waker here blocks in `wake` until released, standing in for a read task
    /// preempted between its take and its wake.
    #[test]
    fn disarm_waits_for_a_wake_that_already_took_the_waker() {
        extern crate std;
        use core::task::{RawWaker, RawWakerVTable, Waker};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU8, Ordering as O},
        };

        // 0 = idle, 1 = inside wake, 2 = released, 3 = wake returned.
        static STATE: AtomicU8 = AtomicU8::new(0);
        unsafe fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VT)
        }
        unsafe fn wake(_: *const ()) {
            STATE.store(1, O::SeqCst);
            while STATE.load(O::SeqCst) != 2 {
                std::thread::yield_now();
            }
            STATE.store(3, O::SeqCst);
        }
        unsafe fn drop_w(_: *const ()) {}
        static VT: RawWakerVTable = RawWakerVTable::new(clone, wake, wake, drop_w);

        static CELL: WakeCell = WakeCell::new();
        // SAFETY: the vtable honours the RawWaker contract (no data owned).
        CELL.register(&unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VT)) });
        let waking = std::thread::spawn(|| CELL.wake_or_session(-1));
        while STATE.load(O::SeqCst) != 1 {
            std::thread::yield_now();
        }
        let disarmed = Arc::new(AtomicBool::new(false));
        let disarming = {
            let disarmed = disarmed.clone();
            std::thread::spawn(move || {
                CELL.disarm();
                disarmed.store(true, O::SeqCst);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !disarmed.load(O::SeqCst),
            "disarm returned while a wake through the cell was still running"
        );
        STATE.store(2, O::SeqCst);
        disarming.join().unwrap();
        waking.join().unwrap();
        assert_eq!(STATE.load(O::SeqCst), 3, "the wake did not finish");
        assert!(CELL.take().is_none(), "disarm left a waker in the cell");
    }
    // `core::write!` into a `heapless::String` needs the trait in scope.
    use core::fmt::Write as _;

    /// The attachment source stamp is on the WALL clock, the receiver's
    /// clock (tier-2 red, run 44916540238: rx was 2026 epoch ns while the
    /// publisher's ts was ~37 days, the host's monotonic uptime). The host
    /// test build links the POSIX port, whose wall clock is CLOCK_REALTIME.
    /// Negative control: the publisher's old stamp (monotonic ms x 1e6) reads
    /// the host's uptime, decades away from the epoch stamp this asserts.
    #[test]
    fn source_timestamp_is_on_the_wall_clock_the_receiver_stamps_from() {
        extern crate std;
        let epoch_ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64;
        let ts = source_timestamp_ns(7);
        let day = 86_400_000_000_000i64;
        assert!(
            (ts - epoch_ns).abs() < day,
            "source stamp {ts} is not on the wall clock (epoch now {epoch_ns})"
        );
        assert!(
            ts <= wall_clock_ns(),
            "source stamp ahead of the receive clock"
        );
        // The publisher's old stamp: its monotonic `now_ms`, in ns.
        let old = publisher::now_ms() as i64 * 1_000_000;
        assert!(
            (old - epoch_ns).abs() > day,
            "negative control: the monotonic clock happens to read the epoch here, \
             so this test cannot tell the two apart"
        );
    }

    // ========================================================================
    // Error Conversion Tests
    // ========================================================================

    /// Issue 1929 — an arrival on one session wakes that session's executor
    /// and no other. With the old single process-global slot, the session that
    /// installed its callback LAST received every wake, so `fire(0)` reached
    /// B's executor and A's was never woken.
    #[test]
    fn runtime_wake_reaches_only_the_arrivals_session() {
        use core::sync::atomic::{AtomicUsize, Ordering};
        static A: AtomicUsize = AtomicUsize::new(0);
        static B: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn wake_a(_ctx: *mut core::ffi::c_void) {
            A.fetch_add(1, Ordering::SeqCst);
        }
        extern "C" fn wake_b(_ctx: *mut core::ffi::c_void) {
            B.fetch_add(1, Ordering::SeqCst);
        }
        let table: RuntimeWakeTable<2> = RuntimeWakeTable::new();
        table.set(0, Some(wake_a), core::ptr::null_mut());
        table.set(1, Some(wake_b), core::ptr::null_mut());

        table.fire(0);
        assert_eq!((A.load(Ordering::SeqCst), B.load(Ordering::SeqCst)), (1, 0));
        table.fire(1);
        assert_eq!((A.load(Ordering::SeqCst), B.load(Ordering::SeqCst)), (1, 1));

        // An index outside the pool is the single-slot fallback: row 0.
        table.fire(-1);
        table.fire(2);
        assert_eq!((A.load(Ordering::SeqCst), B.load(Ordering::SeqCst)), (3, 1));

        // Clearing one session leaves the other's wake in place.
        table.set(0, None, core::ptr::null_mut());
        table.fire(0);
        table.fire(1);
        assert_eq!((A.load(Ordering::SeqCst), B.load(Ordering::SeqCst)), (3, 2));
    }

    #[test]
    fn test_error_conversion() {
        assert_eq!(
            TransportError::from(ZpicoError::Config),
            TransportError::InvalidArgument
        );
        assert_eq!(
            TransportError::from(ZpicoError::Publish),
            TransportError::PublishFailed
        );
    }

    // ========================================================================
    // C.6 RMW Zenoh Protocol Verification Tests
    // ========================================================================

    // ------------------------------------------------------------------------
    // RMW Attachment Format Tests
    // ------------------------------------------------------------------------

    #[test]
    fn test_rmw_attachment_serialization() {
        let att = RmwAttachment {
            sequence_number: 42,
            timestamp: 1000000,
            rmw_gid: entity_gid::entity_gid("@ros2_lv/0/x/0/1/MP"),
        };

        let mut buf = [0u8; RMW_ATTACHMENT_SIZE];
        att.serialize(&mut buf);

        // Check sequence number (little-endian)
        assert_eq!(&buf[0..8], &42i64.to_le_bytes());
        // Check timestamp (little-endian)
        assert_eq!(&buf[8..16], &1000000i64.to_le_bytes());
        // Check VLE length
        assert_eq!(buf[16], 16);
        // Check GID (should match)
        assert_eq!(&buf[17..33], &att.rmw_gid);
    }

    #[test]
    fn test_rmw_attachment_deserialization() {
        // Create known attachment bytes
        let mut buf = [0u8; RMW_ATTACHMENT_SIZE];
        // Sequence number: 123
        buf[0..8].copy_from_slice(&123i64.to_le_bytes());
        // Timestamp: 456789
        buf[8..16].copy_from_slice(&456789i64.to_le_bytes());
        // VLE length: 16
        buf[16] = 16;
        // GID: 0x01, 0x02, ..., 0x10
        for i in 0..16 {
            buf[17 + i] = (i + 1) as u8;
        }

        let parsed = RmwAttachment::deserialize(&buf);
        assert!(parsed.is_some());
        let att = parsed.unwrap();

        assert_eq!(att.sequence_number, 123);
        assert_eq!(att.timestamp, 456789);
        for (i, byte) in att.rmw_gid.iter().enumerate() {
            assert_eq!(*byte, (i + 1) as u8);
        }
    }

    #[test]
    fn test_rmw_attachment_roundtrip() {
        let original = RmwAttachment {
            sequence_number: 999,
            timestamp: 1234567890,
            rmw_gid: [
                0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
                0x88, 0x99,
            ],
        };

        let mut buf = [0u8; RMW_ATTACHMENT_SIZE];
        original.serialize(&mut buf);

        let parsed = RmwAttachment::deserialize(&buf).expect("Failed to deserialize");
        assert_eq!(parsed.sequence_number, original.sequence_number);
        assert_eq!(parsed.timestamp, original.timestamp);
        assert_eq!(parsed.rmw_gid, original.rmw_gid);
    }

    #[test]
    fn test_rmw_attachment_deserialize_too_short() {
        let buf = [0u8; 10]; // Too short
        assert!(RmwAttachment::deserialize(&buf).is_none());
    }

    #[test]
    fn test_rmw_attachment_deserialize_wrong_gid_length() {
        let mut buf = [0u8; RMW_ATTACHMENT_SIZE];
        buf[16] = 8; // Wrong GID length (should be 16)
        assert!(RmwAttachment::deserialize(&buf).is_none());
    }

    #[test]
    fn test_message_info_from_attachment() {
        let mut buf = [0u8; RMW_ATTACHMENT_SIZE];
        buf[0..8].copy_from_slice(&42i64.to_le_bytes());
        buf[8..16].copy_from_slice(&1000000i64.to_le_bytes());
        buf[16] = 16;

        let info = MessageInfo::from_attachment(&buf);
        assert!(info.is_some());
        let info = info.unwrap();
        assert_eq!(info.sequence_number, 42);
        assert_eq!(info.timestamp_ns, 1000000);
    }

    // ------------------------------------------------------------------------
    // Liveliness Token Format Tests
    // ------------------------------------------------------------------------

    #[test]
    fn test_ros2_liveliness_mangle() {
        let mangled = Ros2Liveliness::mangle_topic_name::<MANGLED_NAME_SIZE>("/chatter");
        assert_eq!(mangled.as_str(), "%chatter");

        let mangled2 = Ros2Liveliness::mangle_topic_name::<MANGLED_NAME_SIZE>("/foo/bar/baz");
        assert_eq!(mangled2.as_str(), "%foo%bar%baz");
    }

    #[test]
    fn test_ros2_liveliness_node_keyexpr() {
        let zid = ZenohId::from_bytes([
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
            0x0f, 0x10,
        ]);
        // Root namespace: "/" mangles to "%"
        let keyexpr = Ros2Liveliness::node_keyexpr::<256>(0, &zid, "/", "my_node");

        // Format: @ros2_lv/<domain_id>/<zid>/0/0/NN/%/<mangled_ns>/<node_name>
        // ZID is in LSB-first order
        assert!(keyexpr.as_str().starts_with("@ros2_lv/0/"));
        assert!(keyexpr.as_str().contains("/0/0/NN/%/%/"));
        assert!(keyexpr.as_str().ends_with("/my_node"));
    }

    #[test]
    fn test_ros2_liveliness_node_keyexpr_with_namespace() {
        let zid = ZenohId::from_bytes([0u8; 16]);

        // Non-root namespace: "/demo" mangles to "%demo"
        let keyexpr = Ros2Liveliness::node_keyexpr::<256>(0, &zid, "/demo", "talker");
        assert!(keyexpr.as_str().contains("/0/0/NN/%/%demo/talker"));

        // Nested namespace: "/ns/sub" mangles to "%ns%sub"
        let keyexpr2 = Ros2Liveliness::node_keyexpr::<256>(0, &zid, "/ns/sub", "my_node");
        assert!(keyexpr2.as_str().contains("/0/0/NN/%/%ns%sub/my_node"));
    }

    /// Zenoh's chunk matcher, enough of it to state the property below: a
    /// single `*` matches exactly ONE chunk, everything else is literal.
    #[cfg(test)]
    fn keyexpr_matches(pattern: &str, key: &str) -> bool {
        let mut p = pattern.split('/');
        let mut k = key.split('/');
        loop {
            match (p.next(), k.next()) {
                (None, None) => return true,
                (Some(pc), Some(kc)) if pc == "*" || pc == kc => continue,
                _ => return false,
            }
        }
    }

    type Name = heapless::String<64>;
    type Reported = heapless::Vec<(Name, heapless::Vec<Name, 8>), 128>;

    fn name(s: &str) -> Name {
        Name::try_from(s).expect("test name fits")
    }

    /// Run the session's grouping over a fixed list of `(mangled topic, type)`
    /// pairs and collect what it reports, demangled names included.
    fn group(entities: &[(&str, Option<&str>)]) -> Reported {
        let mut passes = 0usize;
        let mut out = Reported::new();
        let r: Result<(), ()> = session::group_names_and_types(
            |f| {
                passes += 1;
                for (t, ty) in entities {
                    if !f(t, *ty) {
                        break;
                    }
                }
                Ok(())
            },
            &mut |n, types| {
                let types = types.iter().map(|t| name(t)).collect();
                out.push((name(n), types)).expect("test reports fit");
                true
            },
        );
        assert!(r.is_ok());
        // Two passes a name, plus the one that finds no next name.
        assert_eq!(passes, 2 * out.len() + 1, "passes for {out:?}");
        out
    }

    /// phase-381 W3 — one entry per distinct NAME, carrying that name's
    /// distinct types: a two-publisher topic is one entry, and a two-type
    /// topic keeps both types. Calls the session's own grouping.
    #[test]
    fn grouping_reports_each_name_once_with_its_distinct_types() {
        let s = "std_msgs::msg::dds_::String_";
        let i = "std_msgs::msg::dds_::Int32_";
        let tf = "tf2_msgs::msg::dds_::TFMessage_";
        let out = group(&[
            ("%tf", Some(tf)),
            ("%chatter", Some(s)),
            ("%chatter", Some(s)), // second publisher, same type
            ("%chatter", Some(i)), // a second type on one topic
            ("%chatter", None),
        ]);
        assert_eq!(out.len(), 2, "one entry per DISTINCT name: {out:?}");
        assert_eq!(out[0].0, "/chatter", "ascending by name");
        // Issue 2775 -- types in their ROS form, as names are.
        assert_eq!(
            out[0].1.as_slice(),
            [name("std_msgs/msg/String"), name("std_msgs/msg/Int32")],
            "distinct, first-seen order"
        );
        assert_eq!(out[1].0, "/tf");
        assert_eq!(out[1].1.as_slice(), [name("tf2_msgs/msg/TFMessage")]);
    }

    /// Issue 2360 — the grouping keeps no table of names already seen, so it
    /// has no name cap: a graph with more distinct names than the 64 the old
    /// table held reports every one, once, in ascending order.
    #[test]
    fn grouping_reports_every_name_past_the_old_table_size() {
        let mut names: heapless::Vec<Name, 100> = heapless::Vec::new();
        for k in (0..100).rev() {
            let mut n = Name::new();
            write!(n, "%t{k:03}").unwrap();
            names.push(n).unwrap();
        }
        let mut entities: heapless::Vec<(&str, Option<&str>), 200> = heapless::Vec::new();
        for n in &names {
            entities.push((n.as_str(), Some("T_"))).unwrap();
            entities.push((n.as_str(), Some("T_"))).unwrap();
        }
        let out = group(&entities);
        assert_eq!(out.len(), 100);
        for (k, (n, types)) in out.iter().enumerate() {
            let mut want = Name::new();
            write!(want, "/t{k:03}").unwrap();
            assert_eq!(n, &want);
            assert_eq!(types.as_slice(), [name("T_")]);
        }
    }

    /// A name past `GRAPH_NAME_MAX` is skipped, never truncated (a truncated
    /// name is a different, plausible topic), and a ninth type is dropped
    /// while the name is still reported with the eight that fit.
    #[test]
    fn grouping_skips_an_overlong_name_and_reports_a_short_type_list() {
        let mut long: heapless::String<320> = heapless::String::new();
        long.push('%').unwrap();
        for _ in 0..300 {
            long.push('x').unwrap();
        }
        let types = [
            "T0_", "T1_", "T2_", "T3_", "T4_", "T5_", "T6_", "T7_", "T8_",
        ];
        let mut entities: heapless::Vec<(&str, Option<&str>), 10> = heapless::Vec::new();
        for t in types {
            entities.push(("%many", Some(t))).unwrap();
        }
        entities.push((long.as_str(), Some("T_"))).unwrap();
        let out = group(&entities);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].0, "/many");
        assert_eq!(out[0].1.len(), 8);
    }

    /// The visitor's `false` stops the enumeration after that name.
    #[test]
    fn grouping_stops_when_the_visitor_says_so() {
        let mut seen: heapless::Vec<Name, 4> = heapless::Vec::new();
        let r: Result<(), ()> = session::group_names_and_types(
            |f| {
                for t in ["%c", "%a", "%b"] {
                    if !f(t, Some("T_")) {
                        break;
                    }
                }
                Ok(())
            },
            &mut |n, _| {
                seen.push(name(n)).unwrap();
                false
            },
        );
        assert!(r.is_ok());
        assert_eq!(seen.as_slice(), [name("/a")]);
    }

    /// An error from the walk reaches the caller unchanged.
    #[test]
    fn grouping_returns_the_walks_error() {
        let r = session::group_names_and_types(|_| Err::<(), _>("no session"), &mut |_, _| true);
        assert_eq!(r, Err("no session"));
    }

    /// phase-381 W3 — the entity wildcard must match every entity KIND and id.
    ///
    /// One standing query serves all four kinds. If the kind chunk were pinned,
    /// three of the four slots would silently report nothing — the same failure
    /// as issue 0890, one field over.
    /// Issue 1828 — an endpoint with NO type hash (the config-driven bridge's
    /// default) must still produce a key zenoh accepts: no empty chunk, which
    /// is what `<type>//<qos>` was, and the placeholder where the hash goes.
    #[test]
    fn a_key_with_no_type_hash_has_no_empty_chunk() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::Int32_", "");
        let service = ServiceInfo::new("/add", "example_interfaces::srv::dds_::AddTwoInts_", "");
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;
        let keys = [
            Ros2Liveliness::publisher_keyexpr::<256>(0, &zid, 1, "/", "s0", &topic, &qos),
            Ros2Liveliness::subscriber_keyexpr::<256>(0, &zid, 2, "/", "s0", &topic, &qos),
            Ros2Liveliness::service_server_keyexpr::<256>(0, &zid, 3, "/", "s0", &service, &qos),
            Ros2Liveliness::service_client_keyexpr::<256>(0, &zid, 4, "/", "s0", &service, &qos),
        ];
        for k in &keys {
            assert!(
                k.as_str().split('/').all(|chunk| !chunk.is_empty()),
                "empty chunk in {}",
                k.as_str()
            );
            assert!(
                k.as_str().contains("/TypeHashNotSupported/"),
                "{}",
                k.as_str()
            );
        }
    }

    #[test]
    fn entity_wildcard_matches_all_four_kinds() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::String_", "RIHS01_abc");
        let service = ServiceInfo::new(
            "/add",
            "example_interfaces::srv::dds_::AddTwoInts_",
            "RIHS01_s",
        );
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;
        let wildcard = Ros2Liveliness::entity_keyexpr_wildcard::<256>(0);

        let declared = [
            Ros2Liveliness::publisher_keyexpr::<256>(0, &zid, 1, "/", "n", &topic, &qos),
            Ros2Liveliness::subscriber_keyexpr::<256>(0, &zid, 2, "/", "n", &topic, &qos),
            Ros2Liveliness::service_server_keyexpr::<256>(0, &zid, 3, "/", "n", &service, &qos),
            Ros2Liveliness::service_client_keyexpr::<256>(0, &zid, 4, "/", "n", &service, &qos),
        ];
        for d in &declared {
            assert!(
                keyexpr_matches(wildcard.as_str(), d.as_str()),
                "entity wildcard {} must match {}",
                wildcard.as_str(),
                d.as_str()
            );
        }

        // And it must NOT match a node token — different shape, different query.
        let node = Ros2Liveliness::node_keyexpr::<256>(0, &zid, "/", "n");
        assert!(
            !keyexpr_matches(wildcard.as_str(), node.as_str()),
            "a 13-chunk wildcard must not match a 9-chunk node token"
        );
    }

    /// Issue 2775 -- a token's type comes back in its ROS form, and the two
    /// directions are one format: every ROS type `DdsTypeName` puts on the
    /// wire demangles to itself, the action sub-types (already ending in `_`)
    /// included.
    #[test]
    fn a_token_type_demangles_to_its_ros_form() {
        for ros in [
            "std_msgs/msg/String",
            "example_interfaces/srv/AddTwoInts",
            "example_interfaces/action/Fibonacci_SendGoal",
            "rcl_interfaces/msg/ParameterEvent",
        ] {
            let mut wire = heapless::String::<64>::new();
            core::fmt::write(
                &mut wire,
                format_args!("{}", crate::keyexpr::DdsTypeName(ros)),
            )
            .expect("fits");
            let back = Ros2Liveliness::demangle_type_name::<64>(wire.as_str()).expect("fits");
            assert_eq!(back.as_str(), ros, "via {wire}");
        }
        // Not the mangled shape: passed through, never guessed at.
        for other in [
            "std_msgs/msg/String",
            "a::b",
            "a::b::c::d_",
            "a::b::dds_::_",
            "",
        ] {
            let got = Ros2Liveliness::demangle_type_name::<64>(other).expect("fits");
            assert_eq!(got.as_str(), other);
        }
        // A ROS form longer than the buffer is refused, not cut.
        assert_eq!(
            Ros2Liveliness::demangle_type_name::<8>("std_msgs::msg::dds_::String_"),
            None
        );
    }

    /// phase-381 W2 — the parser is pinned to the BUILDERS by round trip.
    ///
    /// The grammar is `rmw_zenoh_cpp`'s, and the risk W2 names is a parser that
    /// returns a plausible WRONG answer. Testing it against hand-written
    /// literals would pin it to my reading of the spec; testing it against the
    /// builders pins it to what we actually put on the wire, so a builder change
    /// this parser does not follow fails HERE rather than in interop.
    #[test]
    fn parse_round_trips_every_builder() {
        let zid = ZenohId::from_bytes([0xABu8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::String_", "RIHS01_abc123");
        let service = ServiceInfo::new(
            "/add_two_ints",
            "example_interfaces::srv::dds_::AddTwoInts_",
            "RIHS01_svc",
        );
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;

        // Node: no topic tail.
        let k = Ros2Liveliness::node_keyexpr::<256>(7, &zid, "/demo", "talker");
        let e = Ros2Liveliness::parse(k.as_str()).expect("node token must parse");
        assert_eq!(e.kind, EntityKind::Node);
        assert_eq!(e.domain_id, 7);
        assert_eq!((e.node_id, e.entity_id), (0, 0), "nodes are the fixed 0/0");
        assert_eq!(e.namespace, "%demo");
        assert_eq!(e.node_name, "talker");
        assert!(e.topic.is_none(), "a node token has no topic tail");
        assert_eq!(
            Ros2Liveliness::demangle_topic_name::<64>(e.namespace).as_str(),
            "/demo",
            "the demangler is the mangler's inverse"
        );

        // Publisher / subscriber: full tail, and the entity id survives.
        for (build, want) in [
            (
                Ros2Liveliness::publisher_keyexpr::<256>(3, &zid, 42, "/", "n", &topic, &qos),
                EntityKind::Publisher,
            ),
            (
                Ros2Liveliness::subscriber_keyexpr::<256>(3, &zid, 43, "/", "n", &topic, &qos),
                EntityKind::Subscriber,
            ),
        ] {
            let e = Ros2Liveliness::parse(build.as_str()).expect("entity token must parse");
            assert_eq!(e.kind, want);
            assert_eq!(e.domain_id, 3);
            assert_eq!(e.node_name, "n");
            assert_eq!(e.topic, Some("%chatter"));
            assert_eq!(e.type_name, Some("std_msgs::msg::dds_::String_"));
            assert_eq!(e.type_hash, Some("RIHS01_abc123"));
            assert!(e.qos.is_some());
        }
        // Bound rather than inlined: `LivelinessEntity` BORROWS from the
        // keyexpr, so the keyexpr has to outlive it — the borrow checker
        // enforcing the no-allocation design.
        let pub_key = Ros2Liveliness::publisher_keyexpr::<256>(3, &zid, 42, "/", "n", &topic, &qos);
        let e = Ros2Liveliness::parse(pub_key.as_str()).unwrap();
        assert_eq!(e.entity_id, 42, "the entity id must survive the round trip");

        // Services.
        for (build, want) in [
            (
                Ros2Liveliness::service_server_keyexpr::<256>(1, &zid, 5, "/", "s", &service, &qos),
                EntityKind::ServiceServer,
            ),
            (
                Ros2Liveliness::service_client_keyexpr::<256>(1, &zid, 6, "/", "s", &service, &qos),
                EntityKind::ServiceClient,
            ),
        ] {
            let e = Ros2Liveliness::parse(build.as_str()).expect("service token must parse");
            assert_eq!(e.kind, want);
            assert_eq!(e.topic, Some("%add_two_ints"));
        }
    }

    /// Every way the parser must REFUSE.
    ///
    /// Each case is a keyexpr that a lenient parser would accept and report as
    /// a real entity — which is the failure this phase is most concerned with,
    /// because the answer looks like an answer.
    #[test]
    fn parse_refuses_rather_than_guessing() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let good = Ros2Liveliness::node_keyexpr::<256>(0, &zid, "/", "n");
        assert!(Ros2Liveliness::parse(good.as_str()).is_some(), "control");

        for (key, why) in [
            ("@ros2_hb/0/aa/0/0/NN/%/%/n", "a different prefix"),
            ("@ros2_lv/x/aa/0/0/NN/%/%/n", "a non-numeric domain"),
            ("@ros2_lv/0/aa/0/x/NN/%/%/n", "a non-numeric entity id"),
            (
                "@ros2_lv/0/aa/0/0/ZZ/%/%/n",
                "an entity kind we do not know",
            ),
            (
                "@ros2_lv/0/aa/0/0/NN/%/%",
                "a node token missing its node name",
            ),
            (
                "@ros2_lv/0/aa/0/0/NN",
                "a token that stops before the enclave",
            ),
            (
                "@ros2_lv/0/aa/0/0/NN/%/%/n/%chatter/T/H/Q",
                "a NODE token carrying a topic tail",
            ),
            (
                "@ros2_lv/0/aa/0/1/MP/%/%/n/%chatter/T/H",
                "an entity token missing one tail field",
            ),
            (
                "@ros2_lv/0/aa/0/1/MP/%/%/n/%chatter/T/H/Q/extra",
                "a trailing chunk in a shape we do not know",
            ),
        ] {
            assert!(
                Ros2Liveliness::parse(key).is_none(),
                "must refuse {why}: {key}"
            );
        }
    }

    /// Issue 0890 — a DISCOVERY wildcard must match an entity whatever its id.
    ///
    /// The wildcard builders used to put ~~`PROTO_VERSION_TOPIC`~~ ("0/11") in the
    /// `<node_id>/<entity_id>` position. Issue 0292 had already measured what
    /// that literal costs on the DECLARATION side — every entity of an action
    /// server collided at id 11 and deduped to one — and fixed the four
    /// declaration builders, leaving the two wildcard builders behind. On this
    /// side the same literal is not a collision but a FILTER: after 0292 ids
    /// start at 1 and increment, so the query matched only a session's
    /// eleventh entity.
    ///
    /// The test is the property, not the spelling: build a declaration with an
    /// arbitrary id and require the wildcard to match it.
    #[test]
    fn publisher_wildcard_matches_any_entity_id() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::String_", "RIHS01_abc123");
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;
        let wildcard = Ros2Liveliness::publisher_keyexpr_wildcard::<256>(0, &topic);

        // 11 included deliberately: it is the one id the old code DID match, so
        // a regression that re-pins the field still passes on 11 alone.
        for entity_id in [1u32, 2, 7, 11, 4096] {
            let declared = Ros2Liveliness::publisher_keyexpr::<256>(
                0, &zid, entity_id, "/", "my_node", &topic, &qos,
            );
            assert!(
                keyexpr_matches(wildcard.as_str(), declared.as_str()),
                "wildcard {} must match a publisher declared with entity_id {}: {}",
                wildcard.as_str(),
                entity_id,
                declared.as_str(),
            );
        }
    }

    /// phase-428 W13 — `parse` against REAL `rmw_zenoh_cpp` (humble, 0.1.9)
    /// tokens, one of each shape a liveliness subscriber delivers: the node
    /// token (9 chunks) and the service-server token (13 chunks) that
    /// `service_is_ready` now matches on.
    ///
    /// The round-trip test above pins the parser to OUR builders; this one
    /// pins it to what a stock `add_two_ints_server` actually declares —
    /// `liveliness_utils.cpp:396-431` (`Entity::Entity`): enclave BEFORE
    /// namespace (the header docstring at `liveliness_utils.hpp:88` omits it),
    /// the DDS type spelling pkg::srv::dds_::Type_ with the `Response_`
    /// suffix stripped (`rmw_service_data.cpp:74-87`), the humble hash
    /// constant (`rmw_service_data.cpp:89-91`), and a QoS string whose
    /// default-valued fields are EMPTY (`qos_to_keyexpr`, `:237-298`).
    #[test]
    fn parse_reads_real_rmw_zenoh_tokens() {
        // A service server on `/add_two_ints`, node `/add_two_ints_server`,
        // root namespace, default enclave, domain 0, services-default QoS
        // (only `depth=10` differs from rmw_zenoh's defaults, so it is the one
        // QoS field spelled out).
        let ss = "@ros2_lv/0/3f8e0a1b2c3d4e5f/0/2/SS/%/%/add_two_ints_server/%add_two_ints/example_interfaces::srv::dds_::AddTwoInts_/TypeHashNotSupported/::,10:,:,:,,";
        let e = Ros2Liveliness::parse(ss).expect("a real SS token parses");
        assert_eq!(e.kind, EntityKind::ServiceServer);
        assert_eq!(e.domain_id, 0);
        assert_eq!(e.zid, "3f8e0a1b2c3d4e5f");
        assert_eq!((e.node_id, e.entity_id), (0, 2));
        assert_eq!(e.namespace, "%", "root namespace is mangled to `%`");
        assert_eq!(e.node_name, "add_two_ints_server");
        assert_eq!(
            e.topic,
            Some("%add_two_ints"),
            "the plain service name, mangled"
        );
        assert_eq!(
            e.type_name,
            Some("example_interfaces::srv::dds_::AddTwoInts_"),
            "DDS spelling, `Response_` stripped"
        );
        assert_eq!(e.type_hash, Some("TypeHashNotSupported"));
        assert_eq!(
            e.qos,
            Some("::,10:,:,:,,"),
            "default-valued QoS fields are empty"
        );

        // The same server's node token: no tail.
        let nn = "@ros2_lv/0/3f8e0a1b2c3d4e5f/0/0/NN/%/%/add_two_ints_server";
        let n = Ros2Liveliness::parse(nn).expect("a real NN token parses");
        assert_eq!(n.kind, EntityKind::Node);
        assert_eq!(n.node_name, "add_two_ints_server");
        assert_eq!(
            (n.topic, n.type_name, n.type_hash, n.qos),
            (None, None, None, None)
        );

        // What `service_is_ready` keys on is reproducible from OUR side of the
        // seam: the mangled service name and the DDS type name, rendered the
        // way the token carries them.
        let mangled = Ros2Liveliness::mangle_topic_name_pub::<64>("/add_two_ints");
        assert_eq!(e.topic, Some(mangled.as_str()));
        let mut dds = heapless::String::<128>::new();
        let _ = core::fmt::write(
            &mut dds,
            format_args!(
                "{}",
                crate::keyexpr::DdsTypeName("example_interfaces/srv/AddTwoInts")
            ),
        );
        assert_eq!(e.type_name, Some(dds.as_str()));
    }

    #[test]
    fn test_ros2_liveliness_publisher_keyexpr() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::String_", "RIHS01_abc123");
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;
        let keyexpr =
            Ros2Liveliness::publisher_keyexpr::<256>(0, &zid, 11, "/", "my_node", &topic, &qos);

        // Format: @ros2_lv/<domain_id>/<zid>/0/11/MP/%/<mangled_ns>/<node_name>/<mangled_topic>/<type>/<hash>/<qos>
        assert!(keyexpr.as_str().starts_with("@ros2_lv/0/"));
        assert!(keyexpr.as_str().contains("/0/11/MP/%/%/"));
        assert!(keyexpr.as_str().contains("/my_node/"));
        assert!(keyexpr.as_str().contains("%chatter/"));
        assert!(keyexpr.as_str().contains("std_msgs::msg::dds_::String_"));
        assert!(keyexpr.as_str().contains("RIHS01_abc123"));
    }

    #[test]
    fn test_ros2_liveliness_publisher_keyexpr_with_namespace() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::String_", "RIHS01_abc123");
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;
        let keyexpr =
            Ros2Liveliness::publisher_keyexpr::<256>(0, &zid, 11, "/demo", "talker", &topic, &qos);
        assert!(keyexpr.as_str().contains("/0/11/MP/%/%demo/talker/"));
    }

    #[test]
    fn test_ros2_liveliness_subscriber_keyexpr() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let topic = TopicInfo::new("/chatter", "std_msgs::msg::dds_::Int32_", "RIHS01_def456");
        let qos = QoSProfile::QOS_PROFILE_SENSOR_DATA;
        let keyexpr =
            Ros2Liveliness::subscriber_keyexpr::<256>(0, &zid, 11, "/", "my_node", &topic, &qos);

        // Format: @ros2_lv/<domain_id>/<zid>/0/11/MS/%/<mangled_ns>/<node_name>/<mangled_topic>/<type>/<hash>/<qos>
        assert!(keyexpr.as_str().starts_with("@ros2_lv/0/"));
        assert!(keyexpr.as_str().contains("/0/11/MS/%/%/"));
        assert!(keyexpr.as_str().contains("/my_node/"));
        assert!(keyexpr.as_str().contains("%chatter/"));
    }

    #[test]
    fn test_ros2_liveliness_service_server_keyexpr() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let service = ServiceInfo::new(
            "/add_two_ints",
            "example_interfaces::srv::dds_::AddTwoInts",
            "RIHS01_abc123",
        );
        let qos = QoSProfile::QOS_PROFILE_SERVICES_DEFAULT;
        let keyexpr = Ros2Liveliness::service_server_keyexpr::<256>(
            0, &zid, 11, "/", "my_node", &service, &qos,
        );

        // Format: @ros2_lv/<domain_id>/<zid>/0/11/SS/%/<mangled_ns>/<node_name>/<mangled_service>/<type>/<hash>/<qos>
        assert!(keyexpr.as_str().starts_with("@ros2_lv/0/"));
        assert!(keyexpr.as_str().contains("/0/11/SS/%/%/"));
        assert!(keyexpr.as_str().contains("/my_node/"));
        assert!(keyexpr.as_str().contains("%add_two_ints/"));
    }

    #[test]
    fn test_ros2_liveliness_service_server_keyexpr_with_namespace() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let service = ServiceInfo::new(
            "/add_two_ints",
            "example_interfaces::srv::dds_::AddTwoInts",
            "RIHS01_abc123",
        );
        let qos = QoSProfile::QOS_PROFILE_SERVICES_DEFAULT;
        let keyexpr = Ros2Liveliness::service_server_keyexpr::<256>(
            0, &zid, 11, "/demo", "my_node", &service, &qos,
        );
        assert!(keyexpr.as_str().contains("/0/11/SS/%/%demo/my_node/"));
    }

    #[test]
    fn test_ros2_liveliness_service_client_keyexpr() {
        let zid = ZenohId::from_bytes([0u8; 16]);
        let service = ServiceInfo::new(
            "/add_two_ints",
            "example_interfaces::srv::dds_::AddTwoInts",
            "RIHS01_abc123",
        );
        let qos = QoSProfile::QOS_PROFILE_SERVICES_DEFAULT;
        let keyexpr = Ros2Liveliness::service_client_keyexpr::<256>(
            0, &zid, 11, "/", "my_node", &service, &qos,
        );

        // Format: @ros2_lv/<domain_id>/<zid>/0/11/SC/%/<mangled_ns>/<node_name>/<mangled_service>/<type>/<hash>/<qos>
        assert!(keyexpr.as_str().starts_with("@ros2_lv/0/"));
        assert!(keyexpr.as_str().contains("/0/11/SC/%/%/"));
        assert!(keyexpr.as_str().contains("/my_node/"));
        assert!(keyexpr.as_str().contains("%add_two_ints/"));
    }

    // ------------------------------------------------------------------------
    // Data KeyExpr Format Tests
    // ------------------------------------------------------------------------

    #[test]
    fn test_topic_info_to_key_humble() {
        let topic = TopicInfo::new(
            "/chatter",
            "std_msgs::msg::dds_::Int32_",
            "TypeHashNotSupported",
        );

        let key: heapless::String<128> = topic.to_key();
        // Format: <domain_id>/<topic_name>/<type_name>/<type_hash>
        assert_eq!(
            key.as_str(),
            "0/chatter/std_msgs::msg::dds_::Int32_/TypeHashNotSupported"
        );
    }

    #[test]
    fn test_topic_info_to_key_wildcard() {
        let topic = TopicInfo::new(
            "/chatter",
            "std_msgs::msg::dds_::Int32_",
            "TypeHashNotSupported",
        );

        let key: heapless::String<128> = topic.to_key_wildcard();
        // Format: <domain_id>/<topic_name>/<type_name>/*
        assert_eq!(key.as_str(), "0/chatter/std_msgs::msg::dds_::Int32_/*");
    }

    // ------------------------------------------------------------------------
    // Service KeyExpr Format Tests
    // ------------------------------------------------------------------------

    #[test]
    fn test_service_info_format() {
        let service = ServiceInfo::new(
            "/add_two_ints",
            "example_interfaces::srv::dds_::AddTwoInts",
            "TypeHashNotSupported",
        );

        // Verify service info fields are correct
        assert_eq!(service.name, "/add_two_ints");
        // `DdsTypeName` is a Display ADAPTER, not a comparable value: it has no
        // `PartialEq`/`Debug`, so `assert_eq!` on it directly does not compile
        // (E0369 + E0277 — the whole test target of this crate was red on main).
        // Render it the way the sibling key tests render theirs, which also
        // keeps the assertion off `alloc`.
        let mut rendered: heapless::String<128> = heapless::String::new();
        core::write!(
            &mut rendered,
            "{}",
            crate::keyexpr::DdsTypeName(service.type_name)
        )
        .expect("DdsTypeName rendering must fit 128 bytes");
        // Already mangled (contains `::`), so it passes through untouched.
        assert_eq!(
            rendered.as_str(),
            "example_interfaces::srv::dds_::AddTwoInts"
        );
        assert_eq!(service.domain_id, 0);
    }

    // ------------------------------------------------------------------------
    // QoS String Encoding Tests
    // ------------------------------------------------------------------------

    #[test]
    fn test_qos_best_effort_volatile() {
        // BEST_EFFORT reliability (2), VOLATILE durability (2), KEEP_LAST history with depth 1
        let qos = "2:2:1,1:,:,:,,";
        assert!(qos.starts_with("2:")); // BEST_EFFORT
        assert!(qos.contains(":2:")); // VOLATILE
    }

    #[test]
    fn test_qos_reliable_transient_local() {
        // RELIABLE reliability (1), TRANSIENT_LOCAL durability (1)
        let qos = "1:1:1,1:,:,:,,";
        assert!(qos.starts_with("1:")); // RELIABLE
    }

    // ------------------------------------------------------------------------
    // ZenohId Format Tests
    // ------------------------------------------------------------------------

    #[test]
    fn test_zenoh_id_to_hex_lsb_first() {
        // Test that ZenohId is formatted in LSB-first order
        let zid = ZenohId::from_bytes([
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
            0x0f, 0x10,
        ]);
        let mut buf = [0u8; ZID_HEX_SIZE];
        zid.to_hex_bytes(&mut buf);
        let hex = core::str::from_utf8(&buf).unwrap();

        // LSB-first: byte 15 first, byte 0 last
        assert_eq!(hex, "100f0e0d0c0b0a090807060504030201");
    }
}

// =============================================================================
// Ghost model validation
// =============================================================================

#[cfg(test)]
mod ghost_checks {
    extern crate alloc;

    use super::*;
    use nros_ghost_types::{ServiceBufferGhost, SubscriberBufferGhost};
    use portable_atomic::Ordering;
    use service::ServiceBuffer;
    use subscriber::SubscriberBuffer;

    /// Structural check: project the Phase 124.D.3.c SPSC-ring
    /// `SubscriberBuffer` onto the ghost shape. `overflow` / `locked`
    /// no longer exist as fields — the ring is lock-free and drops
    /// oversized payloads at the producer — so they project to
    /// `false`. `stored_len` reads the head slot's length.
    fn ghost_from_buffer(b: &SubscriberBuffer) -> SubscriberBufferGhost {
        let head_slot = b.ring_head.load(Ordering::Relaxed) % SUBSCRIBER_RING_DEPTH;
        SubscriberBufferGhost {
            has_data: b.has_data(),
            overflow: false,
            locked: false,
            stored_len: b.ring_len[head_slot],
            buf_capacity: SUBSCRIBER_BUFFER_SIZE,
        }
    }

    #[test]
    fn ghost_new_state() {
        let buffer = SubscriberBuffer::new();
        let ghost = ghost_from_buffer(&buffer);
        assert!(!ghost.has_data);
        assert!(!ghost.overflow);
        assert!(!ghost.locked);
        assert_eq!(ghost.stored_len, 0);
        assert_eq!(ghost.buf_capacity, SUBSCRIBER_BUFFER_SIZE);
    }

    #[test]
    fn ghost_capacity_constant() {
        let buffer = SubscriberBuffer::new();
        let ghost = ghost_from_buffer(&buffer);
        assert_eq!(ghost.buf_capacity, SUBSCRIBER_BUFFER_SIZE);
    }

    // ========================================================================
    // ServiceBufferGhost Correspondence
    // ========================================================================

    /// phase-461 W1 - a header receives through a ring bound at registration;
    /// the ghost checks bind one over the shim's default geometry.
    /// A buffer over its OWN inbox: the tests write ring entries (the
    /// overflow flag), so one shared inbox let a test's writes reach the next.
    /// Leaked, because a ring needs `'static` storage; a test binary can spare it.
    fn ghost_service_buffer() -> ServiceBuffer {
        let inbox: &'static service::InboxStorage<SERVICE_BUFFER_SIZE, 4> =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(service::InboxStorage::new()));
        let mut buffer = ServiceBuffer::new();
        buffer.ring = service::InboxRing::over(inbox);
        buffer
    }

    /// Structural check: construct ServiceBufferGhost from ServiceBuffer private fields.
    /// If a field is renamed or retyped, this fails to compile.
    fn ghost_from_service_buffer(b: &ServiceBuffer) -> ServiceBufferGhost {
        // Phase 237 follow-up — the request inbox is now a ring; map the head
        // entry's state into the ghost (`has_request` = ring non-empty).
        let head = b.head.load(Ordering::Relaxed);
        let tail = b.tail.load(Ordering::Relaxed);
        let ring = b.ring;
        let slot = ring.entry(head % ring.depth());
        ServiceBufferGhost {
            has_request: head != tail,
            overflow: slot.overflow.load(Ordering::Relaxed),
            stored_len: slot.len.load(Ordering::Relaxed),
            buf_capacity: ring.slot_bytes(),
        }
    }

    #[test]
    fn ghost_service_new_state() {
        let buffer = ghost_service_buffer();
        let ghost = ghost_from_service_buffer(&buffer);
        assert!(!ghost.has_request);
        assert!(!ghost.overflow);
        assert_eq!(ghost.stored_len, 0);
        assert_eq!(ghost.buf_capacity, SERVICE_BUFFER_SIZE);
    }

    #[test]
    fn ghost_service_capacity_constant() {
        let buffer = ghost_service_buffer();
        let ghost = ghost_from_service_buffer(&buffer);
        assert_eq!(ghost.buf_capacity, SERVICE_BUFFER_SIZE);
    }

    #[test]
    fn svc_buf_overflow_signals_error() {
        let buffer = ghost_service_buffer();
        // Simulate the callback enqueuing an oversized request into the ring.
        buffer.ring.entry(0).overflow.store(true, Ordering::Release);
        buffer.tail.store(1, Ordering::Release);

        let ghost = ghost_from_service_buffer(&buffer);
        assert!(ghost.has_request);
        assert!(ghost.overflow);
    }

    // ========================================================================
    // E2E Safety Protocol Unit Tests
    // ========================================================================

    /// Helper: build a valid 38-byte safety attachment (version 2 tail, Data
    /// ID 0) from seq, timestamp and payload, through the one encoder.
    #[cfg(feature = "safety-e2e")]
    fn build_safety_attachment(
        seq: i64,
        ts: i64,
        payload: &[u8],
    ) -> [u8; RMW_ATTACHMENT_SIZE_WITH_CRC] {
        let mut att = [0u8; RMW_ATTACHMENT_SIZE_WITH_CRC];
        att[0..8].copy_from_slice(&seq.to_le_bytes());
        att[8..16].copy_from_slice(&ts.to_le_bytes());
        att[16] = RMW_GID_SIZE as u8; // VLE GID length
        // GID bytes 17..33 left as zero
        seal_safety_tail(&mut att, 0, payload);
        att
    }

    /// Helper: the shared attachment parser, with no receiver wall clock.
    #[cfg(feature = "safety-e2e")]
    fn validate_from_buffers(
        payload: &[u8],
        attachment: &[u8],
        validator: &mut nros_rmw::SafetyValidator,
    ) -> nros_rmw::IntegrityStatus {
        super::subscriber::validate_attachment(payload, attachment, validator, 0, 0)
    }

    /// Every row of the E2E design's version 2 receiver table, through real
    /// attachment bytes: what `crc_valid` reads, and whether the tracker
    /// moved (the next frame's gap tells: a tracker that took frame 5 expects
    /// 6, one that did not still expects 2). GitHub #6037.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn every_row_of_the_version_2_receiver_table() {
        let payload = b"payload";
        // Frame 1 sets the baseline; `row` is frame 5; frame 6 then reports a
        // gap of 0 if the row advanced the tracker, else of 4 (expected 2).
        fn check(row: &[u8], want: Option<bool>, advances: bool, what: &str) {
            let payload = b"payload";
            let mut v = nros_rmw::SafetyValidator::new();
            let _ =
                validate_from_buffers(payload, &build_safety_attachment(1, 1000, payload), &mut v);
            let status = validate_from_buffers(payload, row, &mut v);
            assert_eq!(status.crc_valid, want, "{what}: crc_valid");
            let next =
                validate_from_buffers(payload, &build_safety_attachment(6, 6000, payload), &mut v);
            assert_eq!(
                next.gap,
                if advances { 0 } else { 4 },
                "{what}: tracker moved?"
            );
        }
        let good = build_safety_attachment(5, 5000, payload);
        // No header (under 33 bytes): unchecked; no sequence number, so the
        // tracker reads it as sequence 0 (a duplicate) and stays at 2.
        check(&good[..20], None, false, "no header");
        // Header, no tail (33..36 bytes): a sender without safety.
        check(&good[..RMW_ATTACHMENT_SIZE], None, true, "header, no tail");
        check(
            &good[..RMW_ATTACHMENT_SIZE + 3],
            None,
            true,
            "header, short tail",
        );
        // A version 1 tail (37 bytes: the CRC over the payload alone), even
        // one whose CRC is right: not checked by a version 2 receiver.
        let mut v1 = [0u8; RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE];
        v1.copy_from_slice(&good[..RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE]);
        v1[RMW_ATTACHMENT_SIZE..].copy_from_slice(&nros_rmw::crc32(payload).to_le_bytes());
        check(&v1, None, true, "version 1 tail");
        // A version 2 tail whose CRC matches.
        check(&good, Some(true), true, "version 2, CRC matches");
        // A version 2 tail whose CRC fails: a flipped header byte (the
        // sequence number), a flipped payload, or another Data ID.
        let mut flipped = good;
        flipped[0] ^= 0x01;
        check(&flipped, Some(false), false, "version 2, header corrupted");
        let mut other_id = good;
        seal_safety_tail(&mut other_id, 0x0101, payload);
        check(&other_id, Some(false), false, "version 2, another Data ID");
        // A tail with an unknown version.
        let mut unknown = good;
        unknown[RMW_ATTACHMENT_SIZE + SAFETY_CRC_SIZE] = 3;
        check(&unknown, None, true, "unknown version");
    }

    /// GitHub #6038 -- a receiver checks each CRC against the Data ID its own
    /// endpoint states: a frame sealed with the same Data ID is valid, one
    /// sealed with another (including the unstated 0) fails, and the failure
    /// does not move the tracker.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn a_receiver_checks_the_crc_against_its_own_data_id() {
        let payload = b"\x00\x01\x00\x00\x2a\x00\x00\x00";
        let sealed = |seq: i64, data_id: u16| {
            let mut att = build_safety_attachment(seq, 0, payload);
            seal_safety_tail(&mut att, data_id, payload);
            att
        };
        let mut v = nros_rmw::SafetyValidator::new();
        let take = |v: &mut nros_rmw::SafetyValidator, att: &[u8]| {
            super::subscriber::validate_attachment(payload, att, v, 0, 0x0101)
        };
        assert_eq!(take(&mut v, &sealed(1, 0x0101)).crc_valid, Some(true));
        let other = take(&mut v, &sealed(2, 0x0202));
        assert_eq!(other.crc_valid, Some(false), "another Data ID");
        let unstated = take(&mut v, &sealed(3, 0));
        assert_eq!(unstated.crc_valid, Some(false), "the unstated Data ID 0");
        // The two refused frames did not advance the tracker past 1, so
        // frame 4 reads a gap over 2 and 3.
        let next = take(&mut v, &sealed(4, 0x0101));
        assert_eq!((next.crc_valid, next.gap), (Some(true), 2), "{next:?}");
    }

    /// GitHub #7407 -- nano-ros's own frames follow the L4 freshness rule: a
    /// stamp ahead of the receiver by no more than the bound is skew (age 0),
    /// further ahead its age is unknown, which a stated bound makes late.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn a_native_stamp_too_far_ahead_has_an_unknown_age() {
        let payload = b"\x00\x01\x00\x00\x2a\x00\x00\x00";
        let now: i64 = nros_rmw::FRESHNESS_STAMP_FLOOR_NS + 86_400_000_000_000;
        let mut v = nros_rmw::SafetyValidator::new();
        v.set_max_latency(Some(60));
        let near = build_safety_attachment(0, now + 5_000_000, payload);
        let s = super::subscriber::validate_attachment(payload, &near, &mut v, now, 0);
        assert_eq!((s.age_ms, s.ahead_ms, s.late), (Some(0), 5, false), "{s:?}");
        let far = build_safety_attachment(1, now + 61_000_000, payload);
        let s = super::subscriber::validate_attachment(payload, &far, &mut v, now, 0);
        assert_eq!((s.age_ms, s.ahead_ms, s.late), (None, 61, true), "{s:?}");
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_happy_path() {
        let payload = b"\x00\x01\x00\x00\x2a\x00\x00\x00"; // CDR-encoded Int32(42)
        let attachment = build_safety_attachment(0, 1000, payload);

        let mut validator = nros_rmw::SafetyValidator::new();
        let status = validate_from_buffers(payload, &attachment, &mut validator);

        assert!(status.is_valid());
        assert_eq!(status.crc_valid, Some(true));
        assert_eq!(status.gap, 0);
        assert!(!status.duplicate);
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_sequential_messages() {
        let mut validator = nros_rmw::SafetyValidator::new();

        for seq in 0..10i64 {
            let payload = seq.to_le_bytes();
            let attachment = build_safety_attachment(seq, seq * 1000, &payload);
            let status = validate_from_buffers(&payload, &attachment, &mut validator);

            assert!(status.is_valid(), "failed at seq {}: {:?}", seq, status);
            assert_eq!(status.gap, 0);
            assert!(!status.duplicate);
            assert_eq!(status.crc_valid, Some(true));
        }
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_tampered_crc() {
        let payload = b"hello world CDR data";
        let mut attachment = build_safety_attachment(0, 1000, payload);

        // Tamper with the CRC (flip a bit)
        attachment[RMW_ATTACHMENT_SIZE] ^= 0x01;

        let mut validator = nros_rmw::SafetyValidator::new();
        let status = validate_from_buffers(payload, &attachment, &mut validator);

        assert!(!status.is_valid());
        assert_eq!(status.crc_valid, Some(false));
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_tampered_payload() {
        let payload = b"original payload data";
        let attachment = build_safety_attachment(0, 1000, payload);

        // Tamper with the payload (simulating transport corruption)
        let mut tampered_payload = *payload;
        tampered_payload[0] ^= 0xFF;

        let mut validator = nros_rmw::SafetyValidator::new();
        let status = validate_from_buffers(&tampered_payload, &attachment, &mut validator);

        assert!(!status.is_valid());
        assert_eq!(status.crc_valid, Some(false));
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_sequence_gap() {
        let mut validator = nros_rmw::SafetyValidator::new();

        // First message: seq 0
        let payload0 = b"msg0";
        let att0 = build_safety_attachment(0, 0, payload0);
        let status = validate_from_buffers(payload0, &att0, &mut validator);
        assert!(status.is_valid());

        // seq 1
        let payload1 = b"msg1";
        let att1 = build_safety_attachment(1, 1000, payload1);
        let status = validate_from_buffers(payload1, &att1, &mut validator);
        assert!(status.is_valid());

        // Skip to seq 5 (gap of 3)
        let payload5 = b"msg5";
        let att5 = build_safety_attachment(5, 5000, payload5);
        let status = validate_from_buffers(payload5, &att5, &mut validator);

        assert!(!status.is_valid());
        assert_eq!(status.gap, 3);
        assert!(!status.duplicate);
        assert_eq!(status.crc_valid, Some(true));
    }

    /// A restarted publisher (a new GID, its sequence starting again) is
    /// re-baselined through the attachment, not read as a duplicate; a replay
    /// from the first publisher still is.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_publisher_restart_through_the_attachment() {
        fn from(gid: u8, seq: i64) -> ([u8; 8], [u8; RMW_ATTACHMENT_SIZE_WITH_CRC]) {
            let payload = seq.to_le_bytes();
            let mut att = build_safety_attachment(seq, seq * 1000, &payload);
            att[17..17 + RMW_GID_SIZE].fill(gid);
            // The CRC covers the header, GID included: seal it again.
            seal_safety_tail(&mut att, 0, &payload);
            (payload, att)
        }
        let mut validator = nros_rmw::SafetyValidator::new();
        for seq in 1..=100 {
            let (p, a) = from(0xA, seq);
            assert!(validate_from_buffers(&p, &a, &mut validator).is_valid());
        }
        for seq in 1..=10 {
            let (p, a) = from(0xB, seq);
            let status = validate_from_buffers(&p, &a, &mut validator);
            assert!(status.is_valid(), "restarted run, seq {seq}: {status:?}");
            assert_eq!(status.publisher_changed, seq == 1, "seq {seq}");
        }
        let (p, a) = from(0xB, 5);
        assert!(validate_from_buffers(&p, &a, &mut validator).duplicate);
    }

    /// The age comes from the attachment's source timestamp against the
    /// receiver's wall clock, and a stated latency bound turns an old sample,
    /// or one from a publisher with no wall clock, into a late one.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_frame_age_through_the_attachment() {
        let now: i64 = nros_rmw::FRESHNESS_STAMP_FLOOR_NS + 3_600_000_000_000;
        let mut validator = nros_rmw::SafetyValidator::new();
        validator.set_max_latency(Some(100));
        let mut judge = |seq: i64, stamp: i64| {
            let payload = seq.to_le_bytes();
            let att = build_safety_attachment(seq, stamp, &payload);
            super::subscriber::validate_attachment(&payload, &att, &mut validator, now, 0)
        };

        let fresh = judge(1, now - 40_000_000);
        assert_eq!(fresh.age_ms, Some(40));
        assert!(!fresh.late && fresh.is_valid(), "{fresh:?}");

        let old = judge(2, now - 250_000_000);
        assert_eq!(old.age_ms, Some(250));
        assert!(old.late && !old.is_valid(), "{old:?}");

        // A publisher with no wall clock stamps its counter: no judgeable age.
        let counter = judge(3, 3 * 1_000_000);
        assert_eq!(counter.age_ms, None);
        assert!(counter.late, "{counter:?}");
    }

    /// With no stated maximum, an old sample is reported with its age and is
    /// still valid: freshness changes nothing for a subscription that does
    /// not ask for it.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_frame_age_without_a_maximum() {
        let now: i64 = nros_rmw::FRESHNESS_STAMP_FLOOR_NS + 1_000_000_000_000;
        let mut validator = nros_rmw::SafetyValidator::new();
        let payload = 1i64.to_le_bytes();
        let att = build_safety_attachment(1, now - 9_000_000_000, &payload);
        let status = super::subscriber::validate_attachment(&payload, &att, &mut validator, now, 0);
        assert_eq!(status.age_ms, Some(9_000));
        assert!(!status.late && status.is_valid(), "{status:?}");
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_duplicate() {
        let mut validator = nros_rmw::SafetyValidator::new();

        // seq 0, 1, 2
        for seq in 0..3i64 {
            let payload = seq.to_le_bytes();
            let att = build_safety_attachment(seq, seq * 1000, &payload);
            validate_from_buffers(&payload, &att, &mut validator);
        }

        // Receive seq 1 again (duplicate)
        let payload1 = 1i64.to_le_bytes();
        let att1 = build_safety_attachment(1, 1000, &payload1);
        let status = validate_from_buffers(&payload1, &att1, &mut validator);

        assert!(!status.is_valid());
        assert!(status.duplicate);
        assert_eq!(status.crc_valid, Some(true));
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_validate_no_crc_interop() {
        // Simulate a 33-byte attachment (sender without safety-e2e)
        let payload = b"some data";
        let mut attachment = [0u8; RMW_ATTACHMENT_SIZE]; // Only 33 bytes, no CRC
        attachment[0..8].copy_from_slice(&0i64.to_le_bytes());
        attachment[8..16].copy_from_slice(&1000i64.to_le_bytes());
        attachment[16] = RMW_GID_SIZE as u8;

        let mut validator = nros_rmw::SafetyValidator::new();
        let status = validate_from_buffers(payload, &attachment, &mut validator);

        // No CRC reached this subscriber: NOT CHECKED, so not valid
        // (`IntegrityStatus::is_valid`); a subscriber that accepts such
        // senders reads `crc_valid` itself. The sequence still passes.
        assert_eq!(status.crc_valid, None);
        assert!(!status.is_valid());
        assert_eq!(status.gap, 0);
        assert!(!status.duplicate);
    }

    #[cfg(feature = "safety-e2e")]
    #[test]
    fn test_safety_attachment_format() {
        let payload = b"test payload for CRC";

        let attachment = build_safety_attachment(42, 999999, payload);

        // Verify format: 38 bytes total (version 2 tail)
        assert_eq!(attachment.len(), 38);
        let expected_crc = nros_rmw::frame_crc(0, &attachment[..33], payload);

        // Bytes 0..8: sequence number (LE)
        assert_eq!(i64::from_le_bytes(attachment[0..8].try_into().unwrap()), 42);

        // Bytes 8..16: timestamp (LE)
        assert_eq!(
            i64::from_le_bytes(attachment[8..16].try_into().unwrap()),
            999999
        );

        // Byte 16: GID VLE length
        assert_eq!(attachment[16], 16);

        // Bytes 33..37: the version 2 CRC (Data ID 0, header, version,
        // payload), LE; byte 37: the version.
        let crc = u32::from_le_bytes(attachment[33..37].try_into().unwrap());
        assert_eq!(crc, expected_crc);
        assert_eq!(attachment[37], nros_rmw::CRC_INPUT_VERSION);
    }

    // ========================================================================
    // 37.1a: Cross-buffer interaction tests
    // ========================================================================

    #[test]
    fn sub_svc_independent() {
        use service::tests::{reset_service_buffer, simulate_service_request, take_service};
        use subscriber::tests::{
            reset_subscriber_buffer, simulate_subscription_callback, take_subscription,
        };

        // Use slot 2 — subscription array and service array are separate
        let slot = 2;
        let _sub_slot = reset_subscriber_buffer(slot);
        let _svc_slot = reset_service_buffer(slot);

        simulate_subscription_callback(slot, b"sub_data");
        simulate_service_request(slot, b"svc_data", b"svc/x");

        let mut recv_buf = [0u8; 1024];
        let sub_result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(sub_result, Ok(Some(8))));
        assert_eq!(&recv_buf[..8], b"sub_data");

        let svc_result = take_service(slot, &mut recv_buf);
        assert!(matches!(svc_result, Ok(Some(8))));
        assert_eq!(&recv_buf[..8], b"svc_data");
    }

    #[test]
    fn sub_overflow_does_not_affect_svc() {
        use service::tests::{reset_service_buffer, simulate_service_request, take_service};
        use subscriber::tests::{
            reset_subscriber_buffer, simulate_subscription_callback, take_subscription,
        };

        let slot = 3;
        let _sub_slot = reset_subscriber_buffer(slot);
        let _svc_slot = reset_service_buffer(slot);

        // Subscription overflow — payload (2000 B) exceeds
        // SUBSCRIBER_BUFFER_SIZE (1024 B); `simulate_subscription_callback`
        // silently drops it (matches the C producer's behavior — overflow
        // is observable via `overflow_drops_total` per Phase 160.L.2, not
        // via the `take` path).
        simulate_subscription_callback(slot, &[0u8; 2000]);
        // Service normal request
        simulate_service_request(slot, b"svc_ok", b"svc/x");

        // Subscription ring stays empty (oversized payload was dropped).
        let mut recv_buf = [0u8; 1024];
        let sub_result = take_subscription(slot, &mut recv_buf);
        assert!(matches!(sub_result, Ok(None)));

        // Service buffer unaffected
        let svc_result = take_service(slot, &mut recv_buf);
        assert!(matches!(svc_result, Ok(Some(6))));
        assert_eq!(&recv_buf[..6], b"svc_ok");
    }
}
