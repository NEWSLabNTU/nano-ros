//! High-level Rust API for zenoh-pico
//!
//! This module provides a safe Rust wrapper around the zenoh-pico C shim,
//! enabling embedded applications to use zenoh for communication.

use core::{ffi::c_void, marker::PhantomData};

// ============================================================================
// FFI Reentrancy Guard
// ============================================================================

/// Execute a closure with FFI reentrancy protection.
///
/// When the `ffi-sync` feature is enabled, wraps the closure in
/// `critical_section::with()` to prevent concurrent access to zpico global
/// state from mixed-priority tasks or ISRs.
///
/// When the feature is disabled, this is a zero-cost passthrough.
#[allow(dead_code)] // used only when a platform feature is enabled
#[inline(always)]
pub(crate) fn ffi_guard<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "ffi-sync")]
    {
        critical_section::with(|_cs| f())
    }
    #[cfg(not(feature = "ffi-sync"))]
    {
        f()
    }
}

// Re-export FFI types and constants from sys crate
pub use zpico_sys::{
    ZPICO_ERR_CONFIG, ZPICO_ERR_FULL, ZPICO_ERR_GENERIC, ZPICO_ERR_INVALID, ZPICO_ERR_KEYEXPR,
    ZPICO_ERR_PUBLISH, ZPICO_ERR_SESSION, ZPICO_ERR_TASK, ZPICO_ERR_TIMEOUT,
    ZPICO_LIFECYCLE_ATTACHED_SERVERS, ZPICO_MAX_LIVELINESS, ZPICO_MAX_PENDING_GETS,
    ZPICO_MAX_PUBLISHERS, ZPICO_MAX_QUERYABLES, ZPICO_MAX_SESSIONS, ZPICO_MAX_SUBSCRIBERS,
    ZPICO_OK, ZPICO_PEER_MODE_SUPPORTED, ZPICO_POINT_TO_POINT_PEER_SUPPORTED,
    ZPICO_QUERYABLE_TABLE_DECLARED, ZPICO_RMW_GID_SIZE, ZPICO_ZID_SIZE, ZpicoCallback,
    ZpicoCallbackWithAttachment, ZpicoNotifyCallback, ZpicoQueryCallback, zpico_property_t,
    zpico_ring_desc_t,
};

// Import FFI functions from sys crate
use zpico_sys::{
    zpico_close, zpico_declare_liveliness, zpico_declare_publisher_ex, zpico_declare_queryable,
    zpico_declare_subscriber, zpico_declare_subscriber_direct_write, zpico_declare_subscriber_ring,
    zpico_declare_subscriber_with_attachment, zpico_defrag_drops_total, zpico_get_zid, zpico_init,
    zpico_init_with_config, zpico_is_open, zpico_open, zpico_publish,
    zpico_publish_with_attachment, zpico_publish_with_attachment_aliased, zpico_put,
    zpico_query_reply, zpico_queryable_request_attachment, zpico_queryable_take_reply_seq,
    zpico_queryables_declared, zpico_reply_slot_declines, zpico_reply_slot_refusals_total,
    zpico_reply_slot_stats, zpico_reply_slot_take_announcement, zpico_session_acquire,
    zpico_session_release, zpico_session_t, zpico_set_connect_timeout, zpico_spin_once,
    zpico_undeclare_liveliness, zpico_undeclare_publisher, zpico_undeclare_queryable,
    zpico_undeclare_subscriber, zpico_uses_polling,
};

// ============================================================================
// Error Types
// ============================================================================

/// Error type for shim operations
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZpicoError {
    /// Generic error
    Generic,
    /// Configuration error
    Config,
    /// Session error
    Session,
    /// Task creation error
    Task,
    /// Invalid key expression
    KeyExpr,
    /// Resource limit reached
    Full,
    /// Invalid handle
    Invalid,
    /// Publish error
    Publish,
    /// Session not open
    NotOpen,
    /// Query timeout (no reply received)
    Timeout,
}

impl ZpicoError {
    fn from_code(code: i32) -> Self {
        match code {
            -1 => ZpicoError::Generic,
            -2 => ZpicoError::Config,
            -3 => ZpicoError::Session,
            -4 => ZpicoError::Task,
            -5 => ZpicoError::KeyExpr,
            -6 => ZpicoError::Full,
            -7 => ZpicoError::Invalid,
            -8 => ZpicoError::Publish,
            // ZPICO_ERR_TIMEOUT. Added to zpico.h without extending this
            // mirror, so -9 fell into the Generic catch-all — an idle
            // spin_once (the ThreadX poll branch's normal quiet tick)
            // became ConnectionFailed and fed the executor's session-death
            // counter (issue 0387: quiet C talkers died at
            // SPIN_ERROR_TOLERANCE × period).
            -9 => ZpicoError::Timeout,
            _ => ZpicoError::Generic,
        }
    }
}

impl core::fmt::Display for ZpicoError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ZpicoError::Generic => write!(f, "generic error"),
            ZpicoError::Config => write!(f, "configuration error"),
            ZpicoError::Session => write!(f, "session error"),
            ZpicoError::Task => write!(f, "task creation error"),
            ZpicoError::KeyExpr => write!(f, "invalid key expression"),
            ZpicoError::Full => write!(f, "resource limit reached"),
            ZpicoError::Invalid => write!(f, "invalid handle"),
            ZpicoError::Publish => write!(f, "publish error"),
            ZpicoError::NotOpen => write!(f, "session not open"),
            ZpicoError::Timeout => write!(f, "query timeout"),
        }
    }
}

/// Result type for shim operations
pub type Result<T> = core::result::Result<T, ZpicoError>;

/// Every reply-slot refusal in this PROCESS, summed.
///
/// A refusal means the C shim had no free slot to clone an incoming query
/// into, so the request was accepted and can never be answered. **Zero is a
/// statement**, not the absence of one: this process has never run out. That
/// is the distinction `zpico_queryable_take_reply_seq`'s `-1` could not make,
/// and the whole complaint of the reply-slot leak — a 20-90 % goal-completion spread with no
/// observable cause is not measurable as a regression gate.
///
/// The per-server answer is [`Context::reply_slot_stats`], which needs the
/// session and queryable handles. This one needs neither, because the callers
/// that most want it — a probe binary holding an `Executor` and a node — have
/// neither. Never reset.
pub fn reply_slot_refusals_total() -> u32 {
    unsafe { zpico_reply_slot_refusals_total() }
}

/// Every fragmented sample this PROCESS's transport dropped in reassembly,
/// summed over every session.
///
/// zenoh-pico reassembles a fragmented sample into a buffer of
/// `NROS_ZENOH_FRAG_MAX_BYTES`; a sample whose fragments overflow it is freed
/// in the read loop on a success return, so it reaches no subscriber and no
/// call anywhere returns an error for it. This is the one count of such a
/// loss. A subscription with end-to-end protection also sees each one as a
/// sequence gap on the next sample it does receive (`IntegrityStatus::gap`).
///
/// **Zero is a statement**: nothing was dropped in reassembly. Saturates at
/// `u32::MAX`; never reset.
pub fn defrag_drops_total() -> u32 {
    unsafe { zpico_defrag_drops_total() }
}

// ============================================================================
// ZenohId
// ============================================================================

/// A 16-byte Zenoh session ID
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZenohId {
    /// The raw 16-byte ID
    pub id: [u8; 16],
}

impl ZenohId {
    /// Create a new ZenohId from raw bytes
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self { id: bytes }
    }

    // ~~`to_hex_string()`~~ removed — was dead code requiring `alloc`.
    // Use `to_hex_bytes()` instead (alloc-free, writes into caller-provided buffer).

    /// Format the ID into a fixed-size buffer (for no_std)
    ///
    /// Returns the number of bytes written (always 32).
    pub fn to_hex_bytes(&self, buf: &mut [u8; 32]) {
        const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";
        // LSB-first order
        for i in 0..16 {
            let byte = self.id[15 - i];
            buf[i * 2] = HEX_CHARS[(byte >> 4) as usize];
            buf[i * 2 + 1] = HEX_CHARS[(byte & 0xf) as usize];
        }
    }
}

// ============================================================================
// LivelinessToken
// ============================================================================

/// A liveliness token for ROS 2 discovery
///
/// When a liveliness token is declared, subscribers on intersecting key expressions
/// will receive a PUT sample when connectivity is achieved, and a DELETE sample
/// if it's lost.
///
/// Liveliness tokens are automatically undeclared when dropped.
///
/// Note: The C shim manages tokens via static storage with integer handles,
/// so the token does not need a lifetime parameter.
pub struct LivelinessToken {
    session: *mut zpico_session_t,
    handle: i32,
}

impl LivelinessToken {
    /// Get the liveliness handle
    pub fn handle(&self) -> i32 {
        self.handle
    }
}

impl Drop for LivelinessToken {
    fn drop(&mut self) {
        ffi_guard(|| unsafe {
            zpico_undeclare_liveliness(self.session, self.handle);
        });
    }
}

// ============================================================================
// Queryable
// ============================================================================

/// A queryable for receiving service requests
///
/// Queryables receive queries and can send replies. This is used to implement
/// ROS 2 service servers.
///
/// Note: The C shim manages queryables via static storage with integer handles,
/// so the queryable does not need a lifetime parameter.
pub struct Queryable {
    session: *mut zpico_session_t,
    handle: i32,
}

impl Queryable {
    /// Get the queryable handle
    pub fn handle(&self) -> i32 {
        self.handle
    }
}

impl Drop for Queryable {
    fn drop(&mut self) {
        ffi_guard(|| unsafe {
            zpico_undeclare_queryable(self.session, self.handle);
        });
    }
}

// ============================================================================
// Context
// ============================================================================

/// Context for managing zenoh-pico shim session
///
/// The context manages the zenoh session lifecycle and provides methods
/// for creating publishers and subscribers.
///
/// # Note
///
/// Each `Context` owns one slot of the C shim's session pool
/// (`ZPICO_MAX_SESSIONS`, default 1). The raw
/// `handle` pointer also makes `Context` `!Send`/`!Sync`, matching the
/// old `PhantomData<*const ()>` marker.
/// What [`Context::get_check_info`] reports beside a reply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplyMeta {
    /// Bytes of the reply's attachment copied into the caller's buffer.
    pub att_len: usize,
    /// Wall-clock ns when the reply arrived; 0 = no wall clock.
    pub recv_ns: i64,
}

pub struct Context {
    handle: *mut zpico_session_t,
}

/// The message an exhausted session pool prints, and the marker a test greps.
///
/// Named because it is asserted from OUTSIDE this crate, and CLAUDE.md's rule is
/// that test greps use constants rather than literals — a slimmed banner has
/// broken ~10 tests before.
pub const SESSION_POOL_EXHAUSTED_MARKER: &str = "zenoh session pool exhausted";

/// Take a pool slot, or report the one failure whose reason exists only here.
///
/// Issue 0465 — this is the ONLY frame that knows why. Downstream the C ABI
/// collapses it to an int and the reason is gone, which is how an exhausted
/// session pool spent two months looking like `Transport(ConnectionFailed)` —
/// a router/network problem, and chased as one.
///
/// issue 0589 — `nros_log`, not `std::eprintln!`: std stdio SIGSEGVs a Zephyr
/// native_sim image, which would replace the one explanation this failure has
/// with a bare core dump. It also reaches `no_std` targets, where the old
/// `cfg(feature = "std")` arm left the pool exhaustion mute — and firmware is
/// where a fixed-size pool actually fills.
///
/// issue 0697 — ONE function, because this block was duplicated BYTE FOR BYTE in
/// `new` and `with_config`, 25 lines each with the comments. Two copies of a
/// message a test greps is two things to keep in step, and the test would have
/// pinned only one of them.
fn acquire_session_slot() -> Result<*mut zpico_sys::zpico_session_t> {
    // SAFETY: no arguments; returns a pool slot or null.
    let handle = unsafe { zpico_session_acquire() };
    if handle.is_null() {
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "{} — this build allows NROS_ZENOH_MAX_SESSIONS={} and one is already \
             open. A non-bridge application opens exactly ONE session; two \
             usually means something opened a second executor instead of \
             reusing the global one. Rebuild with NROS_ZENOH_MAX_SESSIONS=<n> only if \
             the extra session is genuinely wanted (a bridge).",
            SESSION_POOL_EXHAUSTED_MARKER,
            crate::zpico::ZPICO_MAX_SESSIONS
        );
        return Err(ZpicoError::Full);
    }
    Ok(handle)
}

/// #6132 -- one entity pool of this session is full. `ZpicoError::Full` from a
/// declare is a COMPILE-TIME capacity, and it reaches the caller as
/// `InvalidConfig`, which names neither the pool nor the knob that sizes it.
/// The session pool already says both (`zpico_session_acquire` above); the
/// three entity pools say them here, once per refusal, in two records short
/// enough for a small log buffer.
///
/// `pool` is the pool's size and `env` its env spelling; `knob` is the entity
/// demand an image states in `system.toml`, which the pool is derived from.
#[derive(Clone, Copy)]
struct EntityPool {
    kind: &'static str,
    pool: usize,
    env: &'static str,
    knob: &'static str,
}

const PUBLISHER_POOL: EntityPool = EntityPool {
    kind: "publisher",
    pool: ZPICO_MAX_PUBLISHERS,
    env: "NROS_ZENOH_MAX_PUBLISHERS",
    knob: "max_publishers",
};
const SUBSCRIBER_POOL: EntityPool = EntityPool {
    kind: "subscriber",
    pool: ZPICO_MAX_SUBSCRIBERS,
    env: "NROS_ZENOH_MAX_SUBSCRIBERS",
    knob: "max_subscribers",
};
const QUERYABLE_POOL: EntityPool = EntityPool {
    kind: "queryable",
    pool: ZPICO_MAX_QUERYABLES,
    env: "NROS_ZENOH_MAX_QUERYABLES",
    knob: "max_queryables",
};

/// [`ZpicoError::from_code`] for an entity declare, reporting a full pool
/// first (#6132).
#[inline]
fn declare_error(code: i32, pool: EntityPool) -> ZpicoError {
    let err = ZpicoError::from_code(code);
    if err == ZpicoError::Full {
        report_full_pool(pool);
    }
    err
}

/// The two records of [`declare_error`], in a frame of their own.
///
/// Each record formats into a log buffer on the stack. Inlined into a
/// declare, both buffers sat in that declare's frame, under every call the
/// declare makes. Out of line, they sit beside those calls instead, on the
/// path that is refusing anyway.
// #6132: this does not shrink the static stack walk. On
// talker/c/zenoh@mps2-an385-freertos it measured 154,336 B with the cold
// frame against 154,368 B without it.
#[cold]
#[inline(never)]
fn report_full_pool(pool: EntityPool) {
    let logger = nros_log::get_logger("nros_rmw_zenoh");
    nros_log::log_error!(
        logger,
        "{} pool full: all {} slot(s) in use ({}).",
        pool.kind,
        pool.pool,
        pool.env
    );
    nros_log::log_error!(
        logger,
        "Raise it with `[image.<id>.knobs.entity] {} = <n>` in system.toml.",
        pool.knob
    );
}

/// zenoh-pico's platform sleep — on every platform, ThreadX included.
///
/// phase-517 W15: ThreadX used to be cfg'd out of this on the belief that it
/// had no sleep outside the cooperative spin path. It has had one since the
/// platform alias TU (`platform_aliases.c`: `z_sleep_ms` ->
/// `nros_platform_sleep_ms` -> `tx_thread_sleep`), and the substitute the
/// connect backoff got — `zpico_spin_once` on the session being opened —
/// returns `ZPICO_ERR_SESSION` at once on a session that is not open yet, so
/// it never slept. Every connect retry then ran back to back, and the bounded
/// ~3 s budget collapsed to the cost of ten refused TCP connects (0.13 s on
/// threadx-linux), which a router started a moment earlier loses.
pub(crate) fn sleep_ms(ms: usize) {
    unsafe extern "C" {
        fn z_sleep_ms(time: usize) -> i8;
    }
    unsafe {
        let _ = z_sleep_ms(ms);
    }
}

/// Issue 1835 — one session OPEN at a time, process-wide.
///
/// Opening a session is not reentrant on three counts, all process-global:
/// `zpico_session_acquire` tests and sets `g_session_inuse[i]` with no lock,
/// so two threads opening at once can claim the SAME pool slot and both
/// `memset` and configure it; the config they then build lives in that one
/// slot, so one thread's `z_config_drop` inside `z_open` frees what the other
/// is still inserting into (measured: `double free or corruption` in
/// `z_config_drop`, and a SIGSEGV in `_z_hashmap_insert` on
/// `g_sessions[0].config`); and `with_config` stages its locator in the
/// `static mut LOC_BUF`, which a second open overwrites mid-retry.
///
/// Holding this across the whole open (claim, init, connect with its retries)
/// makes the three one critical section. An open is rare and a waiter is
/// waiting on someone else's connect, so it sleeps between tries rather than
/// spinning; with one thread, as on every embedded image, it never waits.
static OPEN_LOCK: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);

struct OpenGuard;

impl OpenGuard {
    fn acquire() -> Self {
        use portable_atomic::Ordering;
        while OPEN_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            sleep_ms(1);
        }
        OpenGuard
    }
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        OPEN_LOCK.store(false, portable_atomic::Ordering::Release);
    }
}

/// Issue 2389 — say on the console that the open gave up, with what it dialled
/// and the budget it gave up under. `nros_log`, not `eprintln!`: std stdio is
/// fatal on Zephyr native_sim (issue 0589), and this crate reaches `no_std`.
///
/// The line names the budget because the budget is the decision: a board that
/// boots before its router needs `connect_forever`, one whose router is slow
/// needs a larger `connect_timeout_ms`, and a log that only said
/// `ConnectionFailed` named neither.
fn report_open_budget_spent(locator: Option<&[u8]>, budget_ms: i32) {
    let locator = locator
        .map(|l| l.split(|&b| b == 0).next().unwrap_or(&[]))
        .and_then(|l| core::str::from_utf8(l).ok())
        .filter(|l| !l.is_empty())
        .unwrap_or("(no locator: scouting)");
    let logger = nros_log::get_logger("nros_rmw_zenoh");
    if budget_ms > 0 {
        nros_log::log_error!(
            logger,
            "zenoh open: no session with {} within connect_timeout_ms={} \
             (refused, unreachable, or no answer to the handshake)",
            locator,
            budget_ms
        );
    } else if budget_ms == 0 {
        nros_log::log_error!(
            logger,
            "zenoh open: no session with {} in one attempt (connect_timeout_ms=0) \
             (refused, unreachable, or no answer to the handshake)",
            locator
        );
    } else {
        nros_log::log_error!(
            logger,
            "zenoh open: no session with {} (connect_forever): a failure that is \
             not retried",
            locator
        );
    }
}

impl Context {
    /// Create a new shim context with the given locator
    ///
    /// The locator should be a null-terminated string like `b"tcp/127.0.0.1:7447\0"`.
    ///
    /// # Errors
    ///
    /// Returns an error if initialization or session opening fails.
    /// Open the session `zpico_init*` just configured, under this image's
    /// connect budget (issue 2207).
    ///
    /// One call, no retry loop of our own. The budget is
    /// [`crate::config::CONNECT_TIMEOUT_MS`], resolved over the RFC-0049 ladder
    /// (`[knobs.zenoh.limits] connect_timeout_ms` / `connect_forever`, default
    /// one attempt), and zenoh-pico applies its own policy under it: it retries
    /// only a transport failure, sleeping 100 ms doubling to 1 s, until a router
    /// answers or the budget is spent. A board that boots before its router
    /// states `connect_forever`; a test that loses a start race fails at once.
    ///
    /// The loop this replaces retried every failure ten times with a 300 ms
    /// backoff, sized for router-accept races in parallel test runs; against a
    /// peer that accepts TCP and never answers it cost 103.7 s (measured).
    ///
    /// Issue 2389 — the budget bounds the WHOLE open, the handshake included
    /// (the zenoh-pico fork gives each attempt's handshake the budget's
    /// deadline), and a spent budget is said on the console with the locator
    /// and the budget, so a board whose router never answers reports why it
    /// gave up instead of reading as a hang.
    fn open_configured(
        handle: *mut zpico_sys::zpico_session_t,
        locator: Option<&[u8]>,
    ) -> Result<()> {
        let ret = unsafe { zpico_set_connect_timeout(handle, crate::config::CONNECT_TIMEOUT_MS) };
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        let ret = unsafe { zpico_open(handle) };
        if ret < 0 {
            let err = ZpicoError::from_code(ret);
            if err == ZpicoError::Session {
                report_open_budget_spent(locator, crate::config::CONNECT_TIMEOUT_MS);
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn new(locator: &[u8]) -> Result<Self> {
        ffi_guard(|| {
            let _open = OpenGuard::acquire();
            // Acquire a pool slot up front; release it on any init/open failure.
            let handle = acquire_session_slot()?;
            let connect = (|| {
                // Safety: locator is a valid byte slice, cast to c_char for C string
                let ret = unsafe { zpico_init(handle, locator.as_ptr().cast()) };
                if ret < 0 {
                    return Err(ZpicoError::from_code(ret));
                }
                Self::open_configured(handle, Some(locator))
            })();
            if let Err(e) = connect {
                unsafe { zpico_session_release(handle) };
                return Err(e);
            }

            Ok(Context { handle })
        })
    }

    /// Create a new shim context with mode, locator, and properties
    ///
    /// Byte slices for locator and mode must be null-terminated C strings.
    ///
    /// # Arguments
    ///
    /// * `locator` - Null-terminated locator (e.g., `b"tcp/127.0.0.1:7447\0"`), or `None` for peer mode
    /// * `mode` - Null-terminated mode string (`b"client\0"` or `b"peer\0"`)
    /// * `properties` - Array of C-compatible key-value properties
    ///
    /// # Errors
    ///
    /// Returns an error if initialization or session opening fails.
    pub fn with_config(
        locator: Option<&[u8]>,
        mode: &[u8],
        properties: &[zpico_sys::zpico_property_t],
    ) -> Result<Self> {
        // Issue 0064 — stage the locator into a fixed-address static instead of
        // passing a captured `&[u8]`. On esp32-c3 a failed first `zpico_open()`
        // is retryable; during the ~~`connect_backoff_ms`~~ → `z_sleep_ms` network
        // poll, a wild write on the OpenETH poll/DMA path overwrites the retry
        // closure's *captured* locator pointer field with `0xffffffff`, so the
        // 2nd `zpico_init_with_config` faults in `_z_str_clone(0xffffffff)`. The
        // `.bss` static lives outside the clobbered frame and its address is a
        // link constant (recomputed each attempt, never stored in a corruptible
        // stack slot). zpico is single-session/global already, so a static
        // connect buffer matches the existing design. `mode` is a `'static`
        // flash pointer and `properties` is empty on embedded, so both survive
        // as-is; only the DRAM-backed locator needs staging.
        // Issue 1835 — held across the staging below and the whole open, so a
        // concurrent open can neither claim this slot nor rewrite `LOC_BUF`.
        let _open = OpenGuard::acquire();
        const LOC_CAP: usize = 256;
        static mut LOC_BUF: [u8; LOC_CAP] = [0; LOC_CAP];
        static mut LOC_VALID: bool = false;
        match locator {
            Some(loc) if loc.len() <= LOC_CAP => unsafe {
                core::ptr::copy_nonoverlapping(
                    loc.as_ptr(),
                    (&raw mut LOC_BUF) as *mut u8,
                    loc.len(),
                );
                LOC_VALID = true;
            },
            Some(_) => return Err(ZpicoError::Config),
            None => unsafe { LOC_VALID = false },
        }
        ffi_guard(|| {
            let handle = acquire_session_slot()?;
            let connect = (|| {
                // Read the locator from its constant static address (not a
                // captured pointer); see the issue 0064 note above.
                let locator_ptr: *const core::ffi::c_char = if unsafe { LOC_VALID } {
                    (&raw const LOC_BUF) as *const core::ffi::c_char
                } else {
                    core::ptr::null()
                };
                let props_ptr = if properties.is_empty() {
                    core::ptr::null()
                } else {
                    properties.as_ptr()
                };
                let ret = unsafe {
                    zpico_init_with_config(
                        handle,
                        locator_ptr,
                        mode.as_ptr().cast(),
                        props_ptr,
                        properties.len(),
                    )
                };
                if ret < 0 {
                    return Err(ZpicoError::from_code(ret));
                }
                // The staged copy, for the same reason as `locator_ptr`.
                // SAFETY: `LOC_BUF`/`LOC_VALID` are written above under the
                // open lock this call still holds, and read-only from here.
                let staged: Option<&[u8]> = unsafe {
                    LOC_VALID.then(|| {
                        core::slice::from_raw_parts((&raw const LOC_BUF).cast::<u8>(), LOC_CAP)
                    })
                };
                Self::open_configured(handle, staged)
            })();
            if let Err(e) = connect {
                unsafe { zpico_session_release(handle) };
                return Err(e);
            }

            Ok(Context { handle })
        })
    }

    /// The raw session handle (for callers that reach `zpico_sys` directly,
    /// e.g. the shim's queryable/reply-waker callbacks and `ping_session`).
    pub(crate) fn handle(&self) -> *mut zpico_session_t {
        self.handle
    }

    /// Check if the session is open
    pub fn is_open(&self) -> bool {
        ffi_guard(|| unsafe { zpico_is_open(self.handle) != 0 })
    }

    /// Check if this backend uses polling
    ///
    /// If true, you must call `poll()` or `spin_once()` regularly to
    /// process network data and dispatch callbacks.
    pub fn uses_polling(&self) -> bool {
        ffi_guard(|| unsafe { zpico_uses_polling() })
    }

    // Issue 2956.
    /// Put `data` on `keyexpr` with no declared publisher.
    ///
    /// `keyexpr` is NUL-terminated, as for [`Self::declare_publisher`], and
    /// borrowed for the call only: nothing of the key outlives it. `reliable`
    /// and `tx_express` mean what they mean at `declare_publisher`, applied
    /// to this one put.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not open, the key expression is
    /// invalid, or the put fails.
    pub fn put(
        &self,
        keyexpr: &[u8],
        data: &[u8],
        attachment: Option<&[u8]>,
        tx_express: bool,
        reliable: bool,
    ) -> Result<()> {
        if keyexpr.last() != Some(&0) {
            return Err(ZpicoError::KeyExpr);
        }
        let (att_ptr, att_len) = match attachment {
            Some(a) => (a.as_ptr(), a.len()),
            None => (core::ptr::null(), 0),
        };
        let ret = ffi_guard(|| unsafe {
            zpico_put(
                self.handle,
                keyexpr.as_ptr().cast(),
                data.as_ptr(),
                data.len(),
                att_ptr,
                att_len,
                tx_express as i32,
                reliable as i32,
            )
        });
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(())
    }

    /// Declare a publisher for the given key expression
    ///
    /// The key expression should be a null-terminated string like `b"demo/topic\0"`.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not open, the key expression is invalid,
    /// or the maximum number of publishers has been reached.
    ///
    /// `reliable`: a put on a RELIABLE publisher waits for the
    /// transport's TX mutex rather than being dropped while another thread
    /// holds it.
    pub fn declare_publisher(
        &self,
        keyexpr: &[u8],
        tx_express: bool,
        reliable: bool,
    ) -> Result<Publisher<'_>> {
        let handle = ffi_guard(|| unsafe {
            zpico_declare_publisher_ex(
                self.handle,
                keyexpr.as_ptr().cast(),
                tx_express as i32,
                reliable as i32,
            )
        });
        if handle < 0 {
            return Err(declare_error(handle, PUBLISHER_POOL));
        }
        // Issue 2493 -- the declaring holder is the first user.
        if let Some(users) = publisher_users(self.handle, handle) {
            users.store(1, portable_atomic::Ordering::Release);
        }

        Ok(Publisher {
            session: self.handle,
            handle,
            _ctx: PhantomData,
        })
    }

    /// Issue 2493 -- one more holder of the publisher this session declared
    /// at `handle`, or `None` when nothing holds it any more (or this build's
    /// session pool cannot count holders, see [`publisher_users`]).
    ///
    /// The publisher is undeclared when its LAST holder drops, so a holder
    /// obtained here keeps the zenoh publisher up however the holders drop.
    /// Nothing but the holder count decides it: a publisher whose count
    /// already reached zero has been undeclared, and its handle may since
    /// name another key, so a zero is never revived.
    ///
    /// `'static` for the reason the shim extends every publisher's lifetime:
    /// the holder is stored beside the session that owns this context, and
    /// the C shim keeps the publisher's state, not the borrow.
    pub(crate) fn share_publisher(&self, handle: i32) -> Option<Publisher<'static>> {
        if !acquire_holder(publisher_users(self.handle, handle)?) {
            return None;
        }
        Some(Publisher {
            session: self.handle,
            handle,
            _ctx: PhantomData,
        })
    }

    /// Declare a subscriber for the given key expression
    ///
    /// The key expression should be a null-terminated string like `b"demo/topic\0"`.
    /// The callback will be invoked when samples arrive.
    ///
    /// # Safety
    ///
    /// The callback and context must remain valid for the lifetime of the subscriber.
    /// The context pointer must be valid for the callback to dereference.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not open, the key expression is invalid,
    /// or the maximum number of subscribers has been reached.
    pub unsafe fn declare_subscriber_raw<'a>(
        &'a self,
        keyexpr: &[u8],
        callback: ZpicoCallback,
        ctx: *mut c_void,
    ) -> Result<Subscriber<'a>> {
        let handle = ffi_guard(|| unsafe {
            zpico_declare_subscriber(self.handle, keyexpr.as_ptr().cast(), callback, ctx)
        });
        if handle < 0 {
            return Err(declare_error(handle, SUBSCRIBER_POOL));
        }

        Ok(Subscriber {
            session: self.handle,
            handle,
            _ctx: PhantomData,
        })
    }

    /// Declare a subscriber with attachment support for RMW compatibility
    ///
    /// The key expression should be a null-terminated string like `b"demo/topic\0"`.
    /// The callback will be invoked when samples arrive, with attachment data if present.
    ///
    /// # Safety
    ///
    /// The callback and context must remain valid for the lifetime of the subscriber.
    /// The context pointer must be valid for the callback to dereference.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not open, the key expression is invalid,
    /// or the maximum number of subscribers has been reached.
    pub unsafe fn declare_subscriber_with_attachment_raw<'a>(
        &'a self,
        keyexpr: &[u8],
        callback: ZpicoCallbackWithAttachment,
        ctx: *mut c_void,
    ) -> Result<Subscriber<'a>> {
        let handle = ffi_guard(|| unsafe {
            zpico_declare_subscriber_with_attachment(
                self.handle,
                keyexpr.as_ptr().cast(),
                callback,
                ctx,
            )
        });
        if handle < 0 {
            return Err(declare_error(handle, SUBSCRIBER_POOL));
        }

        Ok(Subscriber {
            session: self.handle,
            handle,
            _ctx: PhantomData,
        })
    }

    /// Declare a subscriber with direct-write to a Rust buffer.
    ///
    /// The C shim reads the payload directly into `buf_ptr` using
    /// `z_bytes_reader_read()`, avoiding a malloc. The notify callback
    /// is called after the write, providing only the length and attachment.
    ///
    /// # Safety
    ///
    /// `buf_ptr` must point to valid memory for `buf_capacity` bytes that
    /// outlives the subscriber. `locked_ptr` must point to a valid `AtomicBool`.
    pub unsafe fn declare_subscriber_direct_write_raw<'a>(
        &'a self,
        keyexpr: &[u8],
        buf_ptr: *mut u8,
        buf_capacity: usize,
        locked_ptr: *const bool,
        callback: ZpicoNotifyCallback,
        ctx: *mut c_void,
    ) -> Result<Subscriber<'a>> {
        let handle = ffi_guard(|| unsafe {
            zpico_declare_subscriber_direct_write(
                self.handle,
                keyexpr.as_ptr().cast(),
                buf_ptr,
                buf_capacity,
                locked_ptr,
                callback,
                ctx,
            )
        });
        if handle < 0 {
            return Err(declare_error(handle, SUBSCRIBER_POOL));
        }

        Ok(Subscriber {
            session: self.handle,
            handle,
            _ctx: PhantomData,
        })
    }

    /// Declare a burst-tolerant direct-write
    /// subscriber backed by an SPSC ring.
    ///
    /// # Safety
    ///
    /// `desc` must point at a `zpico_ring_desc_t` whose backing
    /// storage (payload / attachment / len arrays / head / tail)
    /// outlives the returned `Subscriber`. The C shim is the sole
    /// writer of `tail`; the caller must be the sole writer of
    /// `head`.
    pub unsafe fn declare_subscriber_ring_raw<'a>(
        &'a self,
        keyexpr: &[u8],
        desc: *mut zpico_ring_desc_t,
        callback: ZpicoNotifyCallback,
        ctx: *mut c_void,
    ) -> Result<Subscriber<'a>> {
        let handle = ffi_guard(|| unsafe {
            zpico_declare_subscriber_ring(self.handle, keyexpr.as_ptr().cast(), desc, callback, ctx)
        });
        if handle < 0 {
            return Err(declare_error(handle, SUBSCRIBER_POOL));
        }
        Ok(Subscriber {
            session: self.handle,
            handle,
            _ctx: PhantomData,
        })
    }

    /// Combined poll and keepalive operation
    ///
    /// This is equivalent to calling `poll()` and performing any necessary
    /// keepalive operations.
    ///
    /// # Arguments
    ///
    /// * `timeout_ms` - Maximum time to wait (0 = non-blocking)
    ///
    /// # Returns
    ///
    /// Number of events processed, or error
    pub fn spin_once(&self, timeout_ms: u32) -> Result<i32> {
        // When FFI guard is enabled, each `zpico_spin_once` call must
        // run inside a `critical_section::with()` to serialise against
        // mixed-priority tasks that also touch zenoh-pico globals.
        //
        // Phase 77.19 — the inner call is now `zpico_spin_once(remaining_ms)`
        // instead of a busy `zpico_spin_once(0)` tight-loop. On platforms
        // that have event-driven wake primitives (POSIX condvar, Zephyr
        // condvar, FreeRTOS binary semaphore, NuttX `sem_timedwait` — all
        // landed in 77.16 / 77.17), this returns immediately on data
        // arrival instead of burning CPU until the deadline. On
        // polled-smoltcp / polled-serial bare-metal the inner call is
        // still a tight loop but the outer loop no longer adds a second
        // layer of busy-waiting on top.
        //
        // The critical section is held for up to `remaining_ms` per
        // iteration, which is fine today because the only active
        // `ffi-sync` consumer is bare-metal RTIC mixed-priority, and
        // those examples always call with `timeout_ms == 0` (single pass,
        // never enters the loop). If a future consumer calls with
        // `timeout_ms > 0` on a cortex-m RTIC target, this will hold
        // IRQs off for that duration and should be revisited (split the
        // wait and the zpico-state touch into separate CS regions).
        #[cfg(feature = "ffi-sync")]
        {
            let ret = ffi_guard(|| unsafe { zpico_spin_once(self.handle, 0) });
            if ret < 0 {
                return Err(ZpicoError::from_code(ret));
            }
            if ret > 0 || timeout_ms == 0 {
                return Ok(ret);
            }
            // Loop with guarded blocking spin_once calls until timeout
            let mut clock = [0u8; 16];
            unsafe { zpico_sys::zpico_clock_start(clock.as_mut_ptr()) };
            loop {
                let elapsed =
                    unsafe { zpico_sys::zpico_clock_elapsed_ms_since(clock.as_mut_ptr()) };
                let elapsed_u32 = elapsed as u32;
                if elapsed_u32 >= timeout_ms {
                    return Ok(0);
                }
                let remaining_ms = timeout_ms - elapsed_u32;
                let ret = ffi_guard(|| unsafe { zpico_spin_once(self.handle, remaining_ms) });
                if ret < 0 {
                    return Err(ZpicoError::from_code(ret));
                }
                if ret > 0 {
                    return Ok(ret);
                }
            }
        }
        #[cfg(not(feature = "ffi-sync"))]
        {
            let ret = unsafe { zpico_spin_once(self.handle, timeout_ms) };
            if ret < 0 {
                return Err(ZpicoError::from_code(ret));
            }
            Ok(ret)
        }
    }

    /// Get the session's Zenoh ID
    ///
    /// The Zenoh ID uniquely identifies this session in the Zenoh network.
    /// It is used in liveliness token key expressions for ROS 2 discovery.
    pub fn zid(&self) -> Result<ZenohId> {
        let mut id = [0u8; 16];
        let ret = ffi_guard(|| unsafe { zpico_get_zid(self.handle, id.as_mut_ptr()) });
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(ZenohId::from_bytes(id))
    }

    /// Declare a liveliness token for ROS 2 discovery
    ///
    /// The key expression should be a null-terminated string.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not open, the key expression is invalid,
    /// or the maximum number of liveliness tokens has been reached.
    pub fn declare_liveliness(&self, keyexpr: &[u8]) -> Result<LivelinessToken> {
        let handle =
            ffi_guard(|| unsafe { zpico_declare_liveliness(self.handle, keyexpr.as_ptr().cast()) });
        if handle < 0 {
            return Err(ZpicoError::from_code(handle));
        }

        Ok(LivelinessToken {
            session: self.handle,
            handle,
        })
    }

    /// Declare a queryable for receiving service requests
    ///
    /// The key expression should be a null-terminated string.
    /// The callback will be invoked when queries arrive.
    ///
    /// # Safety
    ///
    /// The callback and context must remain valid for the lifetime of the queryable.
    /// The context pointer must be valid for the callback to dereference.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not open, the key expression is invalid,
    /// or the maximum number of queryables has been reached.
    pub unsafe fn declare_queryable_raw(
        &self,
        keyexpr: &[u8],
        callback: ZpicoQueryCallback,
        ctx: *mut c_void,
    ) -> Result<Queryable> {
        let handle = ffi_guard(|| unsafe {
            zpico_declare_queryable(self.handle, keyexpr.as_ptr().cast(), callback, ctx)
        });
        if handle < 0 {
            return Err(declare_error(handle, QUERYABLE_POOL));
        }

        Ok(Queryable {
            session: self.handle,
            handle,
        })
    }

    /// Reply to a query (must be called within query callback)
    ///
    /// This sends a reply to the current query being processed.
    /// Must only be called from within a queryable callback.
    ///
    /// # Parameters
    ///
    /// * `queryable_handle` - Handle of the queryable that received the query
    /// * `keyexpr` - Reply key expression (null-terminated), or `None` to reply
    ///   on the query's own key
    /// * `data` - Reply payload
    /// * `attachment` - Optional attachment data
    ///
    /// # Errors
    ///
    /// Returns an error if the queryable handle is invalid, no stored query exists,
    /// or if the reply operation fails.
    pub fn query_reply(
        &self,
        queryable_handle: i32,
        reply_seq: i64,
        keyexpr: Option<&[u8]>,
        data: &[u8],
        attachment: Option<&[u8]>,
    ) -> Result<()> {
        let (att_ptr, att_len) = match attachment {
            Some(att) => (att.as_ptr(), att.len()),
            None => (core::ptr::null(), 0),
        };
        // `None` replies on the query's own key expression (the shim reads it
        // from the clone it holds), so a request is answered on the key it
        // arrived on whatever arrived after it.
        let keyexpr_ptr = keyexpr.map_or(core::ptr::null(), |k| k.as_ptr().cast());

        let ret = ffi_guard(|| unsafe {
            zpico_query_reply(
                self.handle,
                queryable_handle,
                reply_seq,
                keyexpr_ptr,
                data.as_ptr(),
                data.len(),
                att_ptr,
                att_len,
            )
        });
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(())
    }

    /// Reply-slot index allocated by the most recent query callback
    /// for `queryable_handle` (the deferred-reply seq). Call from inside the
    /// synchronous query callback; -1 if the reply table was full.
    pub fn queryable_take_reply_seq(&self, queryable_handle: i32) -> i64 {
        unsafe { zpico_queryable_take_reply_seq(self.handle, queryable_handle) }
    }

    /// Copy the attachment of the request held in reply slot
    /// `reply_seq` into `out`. `Some(len)` is the attachment's FULL length
    /// (`0` when the query carried none; more than `out.len()` means it was
    /// truncated), `None` when no query is held there.
    pub fn queryable_request_attachment(
        &self,
        queryable_handle: i32,
        reply_seq: i64,
        out: &mut [u8],
    ) -> Option<usize> {
        let ret = ffi_guard(|| unsafe {
            zpico_queryable_request_attachment(
                self.handle,
                queryable_handle,
                reply_seq,
                out.as_mut_ptr(),
                out.len(),
            )
        });
        (ret >= 0).then_some(ret as usize)
    }

    // phase-554 W4.
    /// How many queryables this session has declared right
    /// now: the run-time half of the queryable-table sizing, which a test
    /// compares with the build's derivation. `None` if the shim refuses.
    pub fn queryables_declared(&self) -> Option<u32> {
        let n = unsafe { zpico_queryables_declared(self.handle) };
        u32::try_from(n).ok()
    }

    /// One queryable's reply-slot table:
    /// `(held, refusals, capacity)`, or `None` for an invalid handle.
    ///
    /// `refusals` is the count of allocations the C shim refused because every
    /// slot was held. Zero means this server has never run out; the -1 that
    /// `queryable_take_reply_seq` returns cannot say that, and that conflation
    /// is what made the reply-slot leak's 20-90 % completion spread unfalsifiable.
    /// `capacity` is `ZPICO_MAX_PENDING_REPLIES` as the C TU was compiled with
    /// it, so a caller reads the effective size instead of assuming a `-D`
    /// arrived.
    pub fn reply_slot_stats(&self, queryable_handle: i32) -> Option<(u32, u32, u32)> {
        let mut refusals: u32 = 0;
        let mut capacity: u32 = 0;
        let held = unsafe {
            zpico_reply_slot_stats(self.handle, queryable_handle, &mut refusals, &mut capacity)
        };
        if held < 0 {
            return None;
        }
        Some((held as u32, refusals, capacity))
    }

    /// How many queries this queryable's
    /// callback DECLINED, or `None` for an invalid handle.
    ///
    /// Read this BEFORE believing a `refusals == 0`. The reply-slot leak is fed
    /// by declined queries, and the native host lane produces none of them, so
    /// zero refusals there is not evidence that the table is managed — it is
    /// the value an unpressed table also reports. Non-zero declines is what
    /// makes the refusal count a statement.
    pub fn reply_slot_declines(&self, queryable_handle: i32) -> Option<u32> {
        let declines = unsafe { zpico_reply_slot_declines(self.handle, queryable_handle) };
        (declines >= 0).then_some(declines as u32)
    }

    /// True exactly once per TRANSITION of this
    /// queryable's reply-slot table into exhaustion; the pending flag is
    /// cleared by the read.
    ///
    /// The once-ness lives in the C shim (`zpico_reply_slot_pick`), which is
    /// the only place that sees the allocation. Latching again here would be a
    /// second spelling of one rule, which is how a permanent failure ends up
    /// reported per spin (as happened on the Cyclone parameter services).
    pub fn take_reply_slot_announcement(&self, queryable_handle: i32) -> bool {
        unsafe { zpico_reply_slot_take_announcement(self.handle, queryable_handle) == 1 }
    }

    /// Start a non-blocking query (for async service client).
    ///
    /// Returns a slot handle on success that can be polled with [`get_check()`](Self::get_check).
    pub fn get_start(&self, keyexpr: &[u8], payload: &[u8], timeout_ms: u32) -> Result<i32> {
        self.get_start_with_attachment(keyexpr, payload, &[], timeout_ms)
    }

    /// Query start carrying an rmw attachment (sequence_number +
    /// source_timestamp + gid). rmw_zenoh_cpp service servers REQUIRE it on
    /// the query; an empty `attachment` omits it (nano↔nano tolerates both).
    pub fn get_start_with_attachment(
        &self,
        keyexpr: &[u8],
        payload: &[u8],
        attachment: &[u8],
        timeout_ms: u32,
    ) -> Result<i32> {
        let (payload_ptr, payload_len) = if payload.is_empty() {
            (core::ptr::null(), 0)
        } else {
            (payload.as_ptr(), payload.len())
        };
        let (att_ptr, att_len) = if attachment.is_empty() {
            (core::ptr::null(), 0)
        } else {
            (attachment.as_ptr(), attachment.len())
        };

        let ret = ffi_guard(|| unsafe {
            zpico_sys::zpico_get_start_with_attachment(
                self.handle,
                keyexpr.as_ptr().cast(),
                payload_ptr,
                payload_len,
                att_ptr,
                att_len,
                timeout_ms,
            )
        });

        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }

        Ok(ret)
    }

    /// Check for a reply to a pending non-blocking query.
    ///
    /// Returns `Ok(Some(len))` when a reply has arrived, `Ok(None)` if still
    /// pending, or `Err` on failure/timeout.
    pub fn get_check(&self, handle: i32, reply_buf: &mut [u8]) -> Result<Option<usize>> {
        let ret = ffi_guard(|| unsafe {
            zpico_sys::zpico_get_check(self.handle, handle, reply_buf.as_mut_ptr(), reply_buf.len())
        });

        if ret > 0 {
            Ok(Some(ret as usize))
        } else if ret == 0 {
            Ok(None)
        } else {
            if ret == -9 {
                return Err(ZpicoError::Timeout);
            }
            Err(ZpicoError::from_code(ret))
        }
    }

    /// [`get_check`](Self::get_check), plus the reply's metadata:
    /// its rmw attachment, copied into `att_buf` (length in the returned
    /// [`ReplyMeta`]; 0 when it had none or one that does not fit), and the
    /// wall-clock time it arrived (0 = no wall clock).
    pub fn get_check_info(
        &self,
        handle: i32,
        reply_buf: &mut [u8],
        att_buf: &mut [u8],
    ) -> Result<Option<(usize, ReplyMeta)>> {
        let mut att_len: usize = 0;
        let mut recv_ns: i64 = 0;
        let ret = ffi_guard(|| unsafe {
            zpico_sys::zpico_get_check_info(
                self.handle,
                handle,
                reply_buf.as_mut_ptr(),
                reply_buf.len(),
                att_buf.as_mut_ptr(),
                att_buf.len(),
                &mut att_len,
                &mut recv_ns,
            )
        });

        if ret > 0 {
            Ok(Some((ret as usize, ReplyMeta { att_len, recv_ns })))
        } else if ret == 0 {
            Ok(None)
        } else {
            if ret == -9 {
                return Err(ZpicoError::Timeout);
            }
            Err(ZpicoError::from_code(ret))
        }
    }

    /// The size of the reply [`get_check`](Self::get_check)
    /// refused with [`ZpicoError::Full`] because it did not fit `reply_buf`.
    /// `None` when no reply was received on `handle`.
    pub fn get_reply_len(&self, handle: i32) -> Option<usize> {
        let ret = ffi_guard(|| unsafe { zpico_sys::zpico_get_reply_len(self.handle, handle) });
        usize::try_from(ret).ok()
    }

    /// Start a non-blocking liveliness query.
    ///
    /// Returns a slot handle on success that can be polled with
    /// [`liveliness_get_check()`](Self::liveliness_get_check).
    /// `keyexpr` must be a null-terminated byte slice.
    pub fn liveliness_get_start(&self, keyexpr: &[u8], timeout_ms: u32) -> Result<i32> {
        let ret = ffi_guard(|| unsafe {
            zpico_sys::zpico_liveliness_get_start(self.handle, keyexpr.as_ptr().cast(), timeout_ms)
        });

        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(ret)
    }

    /// Poll a pending liveliness query.
    ///
    /// Returns `Ok(true)` once at least one matching liveliness token has
    /// reported back, `Ok(false)` while the query is still in flight with
    /// no replies yet. Returns `Err(ZpicoError::Timeout)` when the query
    /// dropper fired without seeing any matching token (no server visible
    /// within the timeout).
    pub fn liveliness_get_check(&self, handle: i32) -> Result<bool> {
        let ret =
            ffi_guard(|| unsafe { zpico_sys::zpico_liveliness_get_check(self.handle, handle) });

        if ret == 1 {
            Ok(true)
        } else if ret == 0 {
            Ok(false)
        } else if ret == -9 {
            Err(ZpicoError::Timeout)
        } else {
            Err(ZpicoError::from_code(ret))
        }
    }

    /// Count of liveliness-token replies
    /// received on this slot. Used by the subscriber-side
    /// `LivelinessChanged` bridge to surface `alive_count > 1` when more
    /// than one publisher matches the wildcard liveliness keyexpr.
    /// Returns `0` while the query is in flight; the count is final
    /// once `liveliness_get_check` returns `Ok(true)` / `Err(Timeout)`.
    pub fn liveliness_get_count(&self, handle: i32) -> Result<u32> {
        let ret =
            ffi_guard(|| unsafe { zpico_sys::zpico_liveliness_get_count(self.handle, handle) });
        if ret < 0 {
            Err(ZpicoError::from_code(ret))
        } else {
            Ok(ret as u32)
        }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        ffi_guard(|| unsafe {
            zpico_close(self.handle);
            zpico_session_release(self.handle);
        });
    }
}

// ============================================================================
// Publisher
// ============================================================================

/// Publisher handle for sending data
///
/// Created via `Context::declare_publisher()`.
pub struct Publisher<'a> {
    session: *mut zpico_session_t,
    handle: i32,
    _ctx: PhantomData<&'a Context>,
}

impl<'a> Publisher<'a> {
    /// Publish data
    ///
    /// # Errors
    ///
    /// Returns an error if the publish operation fails.
    pub fn publish(&self, data: &[u8]) -> Result<()> {
        let ret = ffi_guard(|| unsafe {
            zpico_publish(self.session, self.handle, data.as_ptr(), data.len())
        });
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(())
    }

    /// Publish data with an attachment
    ///
    /// This is used for RMW compatibility, where an attachment contains
    /// metadata like sequence number, timestamp, and GID.
    ///
    /// # Parameters
    ///
    /// * `data` - The message payload
    /// * `attachment` - Optional attachment data (for RMW compatibility)
    ///
    /// # Errors
    ///
    /// Returns an error if the publish operation fails.
    pub fn publish_with_attachment(&self, data: &[u8], attachment: Option<&[u8]>) -> Result<()> {
        let (att_ptr, att_len) = match attachment {
            Some(att) => (att.as_ptr(), att.len()),
            None => (core::ptr::null(), 0),
        };

        let ret = ffi_guard(|| unsafe {
            zpico_publish_with_attachment(
                self.session,
                self.handle,
                data.as_ptr(),
                data.len(),
                att_ptr,
                att_len,
            )
        });
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(())
    }

    /// Zero-copy publish via z_bytes_from_static_buf.
    ///
    /// Identical to [`Self::publish_with_attachment`] but ALIASES the
    /// payload pointer instead of copying. Caller MUST guarantee
    /// `data` outlives the call (zenoh-pico's posix/embedded
    /// transports consume the alias synchronously before
    /// `z_publisher_put` returns).
    ///
    /// Used by the SlotLending impl on ZenohPublisher to back the
    /// EmbeddedRawPublisher::try_loan zero-copy path.
    pub fn publish_with_attachment_aliased(
        &self,
        data: &[u8],
        attachment: Option<&[u8]>,
    ) -> Result<()> {
        let (att_ptr, att_len) = match attachment {
            Some(att) => (att.as_ptr(), att.len()),
            None => (core::ptr::null(), 0),
        };

        let ret = ffi_guard(|| unsafe {
            zpico_publish_with_attachment_aliased(
                self.session,
                self.handle,
                data.as_ptr(),
                data.len(),
                att_ptr,
                att_len,
            )
        });
        if ret < 0 {
            return Err(ZpicoError::from_code(ret));
        }
        Ok(())
    }

    /// Get the publisher handle
    pub fn handle(&self) -> i32 {
        self.handle
    }

    /// The owning session handle (for the shim's direct `publish_streamed`
    /// call, which bypasses this wrapper, and since issue 2493 for
    /// `NodeTopicWriter::put`'s check that it is put on its own session).
    pub(crate) fn session(&self) -> *mut zpico_session_t {
        self.session
    }
}

impl<'a> Drop for Publisher<'a> {
    fn drop(&mut self) {
        // Issue 2493 -- undeclare only when this is the LAST holder; the
        // others keep publishing on the handle.
        if let Some(users) = publisher_users(self.session, self.handle)
            && !release_holder(users)
        {
            return;
        }
        ffi_guard(|| unsafe {
            zpico_undeclare_publisher(self.session, self.handle);
        });
    }
}

/// Issue 2493 -- how many [`Publisher`] values hold each declared zenoh
/// publisher, per session pool slot and publisher handle.
///
/// Several ROS publishers of one session may share ONE zenoh publisher on one
/// data key expression (each with its own liveliness token and gid, which
/// live in the shim's wrapper, not here): the zenoh shim does it for a second
/// VOLATILE publisher on a key the session already publishes on, which is how
/// every node of an image is a `/parameter_events` publisher without a zenoh
/// publisher each. The C shim has one undeclare per handle, so the count says
/// when it is time. Process-static and indexed by the session's POOL index,
/// like the shim's wake table, because a holder's drop has no session to ask.
type PublisherUsers = portable_atomic::AtomicU16;

static PUBLISHER_USERS: [[PublisherUsers; ZPICO_MAX_PUBLISHERS]; ZPICO_MAX_SESSIONS] =
    [const { [const { PublisherUsers::new(0) }; ZPICO_MAX_PUBLISHERS] }; ZPICO_MAX_SESSIONS];

/// One more holder of a publisher that still has one. `false` when the count
/// is zero (undeclared, never revived) or saturated.
fn acquire_holder(users: &PublisherUsers) -> bool {
    use portable_atomic::Ordering;
    users
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n != 0 && n != u16::MAX).then(|| n + 1)
        })
        .is_ok()
}

/// One holder fewer; `true` when it was the LAST (or the count was never
/// set), so the caller undeclares.
fn release_holder(users: &PublisherUsers) -> bool {
    use portable_atomic::Ordering;
    let prev = users
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            Some(n.saturating_sub(1))
        })
        .unwrap_or(0);
    prev <= 1
}

#[cfg(test)]
mod publisher_holder_tests {
    use super::{PublisherUsers, acquire_holder, release_holder};

    /// Issue 2493 -- the declaring holder plus two shares: only the third
    /// release undeclares, whichever holder it is, and a released count is
    /// never revived (its handle may since name another key).
    #[test]
    fn the_last_holder_undeclares_and_zero_is_never_revived() {
        let users = PublisherUsers::new(1);
        assert!(acquire_holder(&users));
        assert!(acquire_holder(&users));
        assert!(!release_holder(&users), "two holders left");
        assert!(!release_holder(&users), "one holder left");
        assert!(release_holder(&users), "the last one undeclares");
        assert!(!acquire_holder(&users), "a zero count is not revived");
    }

    /// A count that was never set (a handle declared before the table, or a
    /// stray drop) still undeclares, as every drop did before issue 2493.
    #[test]
    fn an_uncounted_drop_undeclares() {
        let users = PublisherUsers::new(0);
        assert!(release_holder(&users));
        assert!(!acquire_holder(&users));
    }

    /// A saturated count refuses another share rather than wrapping to zero.
    #[test]
    fn a_saturated_count_refuses_a_share() {
        let users = PublisherUsers::new(u16::MAX);
        assert!(!acquire_holder(&users));
    }
}

/// The holder count of `session`'s publisher `handle`, or `None` when the
/// session is not a pool slot (the no-C stub answers -1) or the handle is out
/// of range. `None` means "not counted": a drop then undeclares, as every
/// drop did before issue 2493, and nothing can share the publisher.
fn publisher_users(session: *mut zpico_session_t, handle: i32) -> Option<&'static PublisherUsers> {
    let s = usize::try_from(crate::shim::session_wake_index(session)).ok()?;
    let h = usize::try_from(handle).ok()?;
    PUBLISHER_USERS.get(s)?.get(h)
}

// ============================================================================
// Subscriber
// ============================================================================

/// Subscriber handle for receiving data
///
/// Created via `Context::declare_subscriber_raw()`.
pub struct Subscriber<'a> {
    session: *mut zpico_session_t,
    handle: i32,
    _ctx: PhantomData<&'a Context>,
}

impl<'a> Subscriber<'a> {
    /// Get the subscriber handle
    pub fn handle(&self) -> i32 {
        self.handle
    }
}

impl<'a> Drop for Subscriber<'a> {
    fn drop(&mut self) {
        ffi_guard(|| unsafe {
            zpico_undeclare_subscriber(self.session, self.handle);
        });
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::format;

    #[test]
    fn test_error_from_code() {
        assert_eq!(ZpicoError::from_code(-1), ZpicoError::Generic);
        assert_eq!(ZpicoError::from_code(-2), ZpicoError::Config);
        assert_eq!(ZpicoError::from_code(-3), ZpicoError::Session);
        assert_eq!(ZpicoError::from_code(-4), ZpicoError::Task);
        assert_eq!(ZpicoError::from_code(-5), ZpicoError::KeyExpr);
        assert_eq!(ZpicoError::from_code(-6), ZpicoError::Full);
        assert_eq!(ZpicoError::from_code(-7), ZpicoError::Invalid);
        assert_eq!(ZpicoError::from_code(-8), ZpicoError::Publish);
        assert_eq!(ZpicoError::from_code(-99), ZpicoError::Generic);
    }

    #[test]
    fn test_error_display() {
        assert_eq!(format!("{}", ZpicoError::Generic), "generic error");
        assert_eq!(format!("{}", ZpicoError::Session), "session error");
    }
}
