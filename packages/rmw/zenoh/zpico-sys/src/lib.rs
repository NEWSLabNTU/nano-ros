//! zpico-sys: C wrapper library for zenoh-pico with FFI bindings
//!
//! This crate provides:
//! - The compiled zpico C library (zpico.c)
//! - FFI constants and types
//! - zenoh-pico library (compiled from submodule)
//!
//! # Platform Backends
//!
//! Select one backend via feature flags:
//! - `posix` - Uses POSIX threads, for desktop testing
//! - `zephyr` - Uses Zephyr RTOS threads
//! - `bare-metal` - Uses polling (bare-metal platforms)
//! - `freertos` - Uses FreeRTOS threads + lwIP sockets

#![no_std]

#[cfg(any(feature = "std", test))]
extern crate std;

// Force-link the platform shim crate so its extern "C" symbols (z_clock_now,
// z_malloc, _z_mutex_lock, etc.) are available to the C objects in this crate.
// On POSIX/RTOS, `extern crate` suffices. On bare-metal, the board crate must
// also directly depend on zpico-platform-shim for the embedded linker to
// include the symbols (see board crate Cargo.toml).
// Force-link: POSIX/NuttX/FreeRTOS/ThreadX use the shim for platform symbols.
// Bare-metal board crates have their own extern crate for the embedded linker.
// Phase 129.D — `zpico-platform-shim` retired. The C alias TU
// (`c/zpico/platform_aliases.c`, default-on via `platform-aliases`)
// emits every `z_*` / `_z_*` symbol the shim used to provide;
// no `extern crate` keep-alive needed any more. IVC link-layer
// forwarders moved to the carved-out `zpico-link-ivc` crate,
// keep-alived below.
#[cfg(feature = "link-ivc")]
extern crate zpico_link_ivc;
#[cfg(feature = "link-rpmsg")]
extern crate zpico_link_rpmsg;

// Phase 115.B — force-link the Rust-side `nros_zpico_custom_take`
// symbol that the C custom-link factory calls. Same pattern as
// `extern crate zpico_platform_shim` above.
#[cfg(feature = "link-custom")]
extern crate zpico_platform_custom;

// Note: The smoltcp platform uses a custom bump allocator for C FFI (zenoh-pico),
// not Rust's global allocator. The `alloc` crate is NOT needed.

// Phase 227.3(B) — the C-ABI import declarations below are
// platform-agnostic (identical signatures on every target); the
// per-platform feature gate was vestigial. Imports are resolved at
// link time against the C lib (`c/zpico/zpico.c`), so declaring them
// unconditionally is harmless on a platform-feature-free `cargo
// build`. Only the `cbindgen` guard is genuine (cbindgen must not
// re-emit a Rust import of a C function into the generated header).
#[cfg(not(cbindgen))]
use core::ffi::c_void;

// ============================================================================
// Configuration Constants
// ============================================================================

pub mod config;
pub use config::*;

// ============================================================================
// FFI Declarations
// ============================================================================

mod ffi;
pub use ffi::*;

// ============================================================================
// Platform-specific Modules
// ============================================================================

// Note: The C platform layer (`c/platform/`) provides bare-metal
// headers and optional C shims. Platform crates (`zpico-platform-*`)
// provide system primitives (clock, memory, RNG) and the transport
// crate provides TCP symbols directly in Rust.

// ============================================================================
// Extern C Functions from the Shim
// ============================================================================

/// A key-value property for transport configuration (C-compatible)
#[repr(C)]
pub struct zpico_property_t {
    /// Property key (null-terminated C string)
    pub key: *const core::ffi::c_char,
    /// Property value (null-terminated C string)
    pub value: *const core::ffi::c_char,
}

/// SPSC ring descriptor mirroring
/// `zpico_ring_desc_t` in `c/include/zpico.h`. Field order, names,
/// and types track the C struct byte-for-byte. The Rust shim owns
/// the backing storage (a `SubscriberBuffer`) and fills this
/// descriptor; the C shim reads it from `sample_handler`.
///
/// `head` / `tail` are monotonic counters accessed with atomics on
/// both sides — the slot index is `counter % slot_count`.
#[repr(C)]
pub struct zpico_ring_desc_t {
    /// `slot_count * payload_stride` bytes of payload storage.
    pub payload_base: *mut u8,
    /// Bytes between payload slot starts.
    pub payload_stride: usize,
    /// `slot_count * att_stride` bytes of attachment storage.
    pub att_base: *mut u8,
    /// Bytes between attachment slot starts.
    pub att_stride: usize,
    /// Number of ring slots N.
    pub slot_count: usize,
    /// `slot_count` entries — per-slot payload length.
    pub payload_len: *mut usize,
    /// `slot_count` entries — per-slot attachment length.
    pub att_len: *mut usize,
    /// Consumer counter — written only by the Rust shim.
    pub head: *mut usize,
    /// Producer counter — written only by the C shim.
    pub tail: *mut usize,
    /// The consumer's claim: 0, or one more than the claimed
    /// head counter. Written only by `zpico_ring_claim_head` and
    /// `zpico_ring_consume_head`, under the session's slot lock; a producer
    /// never writes a claimed slot.
    pub claimed: *mut usize,
    /// Samples a full ring evicted, replaced or dropped.
    /// Written only by the C producer, under the session's slot lock.
    pub full_drops: *mut usize,
    /// The session whose slot lock serialises the claim with the
    /// producers. Set by `zpico_declare_subscriber_ring`; NULL (no lock)
    /// for a ring no session produces into.
    pub lock_session: *mut c_void,
    /// `slot_count` entries: the wall-clock time (ns since the
    /// Unix epoch, `nros_platform_time_now_ns`) the producer received each
    /// slot's sample, upstream `rmw_message_info_t::received_timestamp`.
    /// 0 when the platform has no wall clock. NULL: not recorded.
    pub recv_ns: *mut i64,
    // Issue 3097 (GitHub #5790).
    /// What the producer does with an attachment LONGER than `att_stride`.
    /// `false`: drop it, so the slot reads as
    /// carrying no attachment. `true`: keep its first `att_stride` bytes.
    /// A receiver built without `safety-e2e` sets `true`: its slot is the
    /// 33-byte RMW header, and a safety publisher's attachment is that header
    /// plus a CRC it has no use for. A receiver WITH `safety-e2e` sets
    /// `false`, because a tail it does not know (a later CRC-input version)
    /// must read as unchecked, never be parsed as the old CRC.
    pub att_keep_prefix: bool,
}

// These extern declarations import the zpico C functions.
// The actual implementations are in c/zpico/zpico.c
//
// Note: Excluded from cbindgen - these are Rust imports of C functions,
// not declarations for the header file.
// Phase 227.3(B) — un-gated from the per-platform umbrella (vestigial;
// see the `use core::ffi::c_void` note above). The `not(cbindgen)`
// guard stays — these are Rust imports of C functions, not header
// declarations.
/// Opaque per-session handle. A `zpico_session_t*`
/// points into the C shim's compile-time session pool
/// (`ZPICO_MAX_SESSIONS`, default 1). Every `zpico_*` entry point that
/// operates on a session takes one as its leading argument. Rust never
/// dereferences it — it is a bare pointer forwarded to the C shim.
///
/// EXCEPTIONS to the handle rule (process-wide, no session arg):
/// `zpico_set_task_config` / `zpico_set_flush_task_config` are process-wide
/// task-spawn DEFAULTS applied at `zpico_open` (they are called from board
/// boot before any session exists), and `zpico_get_diag_counters` /
/// `zpico_uses_polling` / the clock helpers are process-global.
#[repr(C)]
pub struct zpico_session_t {
    _private: [u8; 0],
}

#[cfg(not(cbindgen))]
#[allow(improper_ctypes)]
unsafe extern "C" {
    // Session lifecycle
    /// Acquire a free slot from the C shim's session pool. Returns NULL when
    /// the pool (`ZPICO_MAX_SESSIONS`) is exhausted. Pair with
    /// `zpico_session_release` after `zpico_close`.
    pub fn zpico_session_acquire() -> *mut zpico_session_t;
    /// Return a slot to the pool. Call after `zpico_close`; the pointer is
    /// invalid afterwards.
    pub fn zpico_session_release(session: *mut zpico_session_t);
    pub fn zpico_init(session: *mut zpico_session_t, locator: *const core::ffi::c_char) -> i32;
    pub fn zpico_init_with_config(
        session: *mut zpico_session_t,
        locator: *const core::ffi::c_char,
        mode: *const core::ffi::c_char,
        properties: *const zpico_property_t,
        num_properties: usize,
    ) -> i32;
    pub fn zpico_open(session: *mut zpico_session_t) -> i32;
    /// The connect budget for the next `zpico_open`.
    pub fn zpico_set_connect_timeout(session: *mut zpico_session_t, timeout_ms: i32) -> i32;
    pub fn zpico_is_open(session: *mut zpico_session_t) -> i32;
    /// Wire-level connectivity probe. Returns 0
    /// on success, `ZPICO_ERR_*` on failure.
    pub fn zpico_send_keep_alive(session: *mut zpico_session_t) -> i32;
    pub fn zpico_close(session: *mut zpico_session_t);

    // Task scheduling configuration (process-wide default; call before
    // zpico_open — see the zpico_session_t exception note above).
    pub fn zpico_set_task_config(read_priority: u32, read_stack_bytes: u32);

    // ZenohId
    pub fn zpico_get_zid(session: *mut zpico_session_t, zid_out: *mut u8) -> i32;

    // Publishers
    pub fn zpico_declare_publisher(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
    ) -> i32;
    pub fn zpico_declare_publisher_ex(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        is_express: i32,
        is_reliable: i32,
    ) -> i32;
    pub fn zpico_publish(
        session: *mut zpico_session_t,
        handle: i32,
        data: *const u8,
        len: usize,
    ) -> i32;
    /// Streamed publish via zenoh-pico's
    /// `z_bytes_writer` API. `chunk_cb` is invoked repeatedly with
    /// up to 1 KiB buffers until `total_len` bytes have landed.
    /// `attachment` carries the ROS-interop metadata (seq + source
    /// timestamp + GID); pass NULL / 0 for a bare publish.
    pub fn zpico_publish_streamed(
        session: *mut zpico_session_t,
        handle: i32,
        total_len: usize,
        chunk_cb: Option<
            unsafe extern "C" fn(
                out_buf: *mut u8,
                cap: usize,
                out_written: *mut usize,
                user_ctx: *mut core::ffi::c_void,
            ),
        >,
        user_ctx: *mut core::ffi::c_void,
        attachment: *const u8,
        attachment_len: usize,
    ) -> i32;
    pub fn zpico_publish_with_attachment(
        session: *mut zpico_session_t,
        handle: i32,
        data: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
    ) -> i32;
    /// Zero-copy publish via z_bytes_from_static_buf.
    /// Caller guarantees `data` outlives the call.
    pub fn zpico_publish_with_attachment_aliased(
        session: *mut zpico_session_t,
        handle: i32,
        data: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
    ) -> i32;
    // Issue 2956.
    /// A one-shot put on `keyexpr` (NUL-terminated, borrowed
    /// for the call) with no declared publisher.
    pub fn zpico_put(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        data: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
        is_express: i32,
        is_reliable: i32,
    ) -> i32;
    pub fn zpico_undeclare_publisher(session: *mut zpico_session_t, handle: i32) -> i32;
    // Issue 3107.
    /// Stamp zenoh source info (zid, `eid`, sequence number) on every put of
    /// this publisher.
    pub fn zpico_publisher_set_source(session: *mut zpico_session_t, handle: i32, eid: u32) -> i32;
    /// The sequence number the publisher's last put carried.
    pub fn zpico_publisher_source_sn(
        session: *mut zpico_session_t,
        handle: i32,
        sn_out: *mut u32,
    ) -> i32;

    // Subscribers
    pub fn zpico_declare_subscriber(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        callback: ZpicoCallback,
        ctx: *mut c_void,
    ) -> i32;
    pub fn zpico_declare_subscriber_with_attachment(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        callback: ZpicoCallbackWithAttachment,
        ctx: *mut c_void,
    ) -> i32;
    pub fn zpico_declare_subscriber_direct_write(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        buf_ptr: *mut u8,
        buf_capacity: usize,
        locked_ptr: *const bool,
        callback: ZpicoNotifyCallback,
        ctx: *mut c_void,
    ) -> i32;
    /// Which exit `zpico_declare_subscriber_ring` took (1..=6,
    /// 0 = entered and stamped nothing), and the raw zenoh-pico code when the
    /// declare itself failed. Written by the C shim on every call; read by the
    /// caller immediately after a failure. See the comment beside their
    /// definition in `c/zpico/zpico.c`.
    pub static zpico_last_sub_declare_exit: i32;
    /// Raw `z_declare_subscriber` return, valid when the exit above is 5.
    pub static zpico_last_sub_declare_ret: i32;

    pub fn zpico_declare_subscriber_ring(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        desc: *mut zpico_ring_desc_t,
        callback: ZpicoNotifyCallback,
        ctx: *mut c_void,
    ) -> i32;
    /// Claim the head slot for reading; -1 when empty.
    pub fn zpico_ring_claim_head(desc: *mut zpico_ring_desc_t) -> isize;
    /// Consume the claimed head slot and drop the claim.
    pub fn zpico_ring_consume_head(desc: *mut zpico_ring_desc_t);
    /// Push bytes through the C producer (unit tests).
    pub fn zpico_ring_push_bytes(
        desc: *mut zpico_ring_desc_t,
        payload: *const u8,
        len: usize,
    ) -> i32;
    /// `zpico_ring_push_bytes`, with an attachment, through the producer's
    /// attachment rule (unit tests).
    pub fn zpico_ring_push_sample_bytes(
        desc: *mut zpico_ring_desc_t,
        payload: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
    ) -> i32;
    pub fn zpico_subscribe_zero_copy(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        callback: ZpicoZeroCopyCallback,
        ctx: *mut c_void,
    ) -> i32;
    /// Transient-local, the subscriber half: the history query on `keyexpr`
    /// into ring subscription `handle`, sent now and again whenever a
    /// publisher's `@adv` liveliness token appears. See `c/zpico/zpico.c`.
    pub fn zpico_subscriber_history_query(
        session: *mut zpico_session_t,
        handle: i32,
        keyexpr: *const core::ffi::c_char,
        timeout_ms: u32,
    ) -> i32;
    /// The history queries' reply and drop counts; 1 while one is out.
    pub fn zpico_subscriber_history_stats(
        session: *mut zpico_session_t,
        handle: i32,
        out_replies: *mut u32,
        out_dropped: *mut u32,
    ) -> i32;
    pub fn zpico_undeclare_subscriber(session: *mut zpico_session_t, handle: i32) -> i32;

    // Liveliness
    pub fn zpico_declare_liveliness(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
    ) -> i32;
    pub fn zpico_undeclare_liveliness(session: *mut zpico_session_t, handle: i32) -> i32;

    // Queryables (for services)
    pub fn zpico_declare_queryable(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        callback: ZpicoQueryCallback,
        ctx: *mut c_void,
    ) -> i32;
    pub fn zpico_undeclare_queryable(session: *mut zpico_session_t, handle: i32) -> i32;
    // Issue 2366.
    /// The `@adv` liveliness token of a transient-local publisher's cache
    /// queryable `handle`, on its own keyexpr. See `c/zpico/zpico.c`.
    pub fn zpico_queryable_declare_adv_token(
        session: *mut zpico_session_t,
        handle: i32,
        keyexpr: *const core::ffi::c_char,
    ) -> i32;
    pub fn zpico_query_reply(
        session: *mut zpico_session_t,
        queryable_handle: i32,
        reply_seq: i64,
        keyexpr: *const core::ffi::c_char,
        data: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
    ) -> i32;
    /// `zpico_query_reply` that keeps the query open for another
    /// reply on the same `reply_seq`; a series ends with `zpico_query_reply`.
    pub fn zpico_query_reply_keep(
        session: *mut zpico_session_t,
        queryable_handle: i32,
        reply_seq: i64,
        keyexpr: *const core::ffi::c_char,
        data: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
    ) -> i32;
    // Issue 3107.
    /// A reply carrying zenoh source info: what the retained sample's own
    /// put carried. `keep` as `zpico_query_reply_keep`.
    pub fn zpico_query_reply_sourced(
        session: *mut zpico_session_t,
        queryable_handle: i32,
        reply_seq: i64,
        keyexpr: *const core::ffi::c_char,
        data: *const u8,
        len: usize,
        attachment: *const u8,
        attachment_len: usize,
        source_eid: u32,
        source_sn: u32,
        keep: bool,
    ) -> i32;
    /// Reply-slot index from the most recent query callback (the
    /// deferred-reply seq); call from inside the synchronous query callback.
    pub fn zpico_queryable_take_reply_seq(
        session: *mut zpico_session_t,
        queryable_handle: i32,
    ) -> i64;

    /// Copy the attachment of the request held in reply slot
    /// `reply_seq` into `out` (at most `out_cap` bytes). Returns the
    /// attachment's full length (0 when the query carried none) or
    /// `ZPICO_ERR_INVALID` (bad handle, or no query held in that slot).
    pub fn zpico_queryable_request_attachment(
        session: *mut zpico_session_t,
        queryable_handle: i32,
        reply_seq: i64,
        out: *mut u8,
        out_cap: usize,
    ) -> i32;

    /// Read one queryable's reply-slot table.
    ///
    /// Returns the number of slots currently HELD (cloned queries awaiting a
    /// deferred reply), or `ZPICO_ERR_INVALID`. `out_refusals` receives the
    /// cumulative count of allocations refused because the table was full —
    /// the condition `zpico_queryable_take_reply_seq`'s -1 could not
    /// distinguish from "no query pending", which is the whole of the reply-slot leak.
    /// `out_capacity` receives `ZPICO_MAX_PENDING_REPLIES` as the C TU sees
    /// it, so a caller reads the effective capacity rather than assuming one.
    ///
    /// Per-session AND per-queryable, so it is its own accessor rather than
    /// two more entries in the process-global `zpico_get_diag_counters`.
    pub fn zpico_reply_slot_stats(
        session: *mut zpico_session_t,
        queryable_handle: i32,
        out_refusals: *mut u32,
        out_capacity: *mut u32,
    ) -> i32;

    /// How many queries this queryable's
    /// callback DECLINED, or `ZPICO_ERR_INVALID` for a bad handle.
    ///
    /// A declined query is one the callback dropped without taking its reply
    /// seq — in `shim/service.rs`, the empty-payload liveliness probe, and the
    /// full request ring on an image whose reply table is larger than
    /// `SERVICE_REQUEST_RING_DEPTH` (at the shipped 4 = 4 a query meeting a full
    /// ring has already been refused a slot, so it holds nothing to decline).
    /// Those are what the reply-slot leak fed on, and the
    /// reason this count exists beside the refusal count is that the native
    /// host lane produces NONE of them: a `refusals == 0` there
    /// is the same value whether the table is managed correctly or never
    /// pressed at all. A test that means to control the leak asserts this
    /// moved first, and only then that refusals did not.
    pub fn zpico_reply_slot_declines(session: *mut zpico_session_t, queryable_handle: i32) -> i32;

    // phase-554 W4.
    /// How many queryables this session has declared right now, or
    /// `ZPICO_ERR_INVALID` for a NULL session: the run-time half of the
    /// queryable-table sizing, compared against the build's derivation.
    pub fn zpico_queryables_declared(session: *mut zpico_session_t) -> i32;

    /// Take the pending "this table just
    /// saturated" announcement, clearing it. 1 = announce now, 0 = nothing
    /// pending, `ZPICO_ERR_INVALID` for a bad handle.
    ///
    /// The once-ness lives here and nowhere else (an earlier correction:
    /// a permanent failure asked six times per spin). A second latch on the
    /// Rust side would be a second spelling of the same rule.
    pub fn zpico_reply_slot_take_announcement(
        session: *mut zpico_session_t,
        queryable_handle: i32,
    ) -> i32;

    /// Every reply-slot refusal in this process,
    /// summed, with NO session argument.
    ///
    /// The companion to `zpico_reply_slot_stats`, which answers "WHICH server
    /// saturated" and needs both handles to do it. A probe binary holds
    /// neither — it owns an `Executor` and a node, and the zenoh `Context` is
    /// several layers below the API it was written against — so the question
    /// it can ask is "did ANY reply slot get refused here", which is what
    /// the acceptance test asserts is zero. Never reset.
    pub fn zpico_reply_slot_refusals_total() -> u32;

    /// Every fragmented message this process's transport dropped in
    /// reassembly, over every session: a sample past the reassembly buffer
    /// (`NROS_ZENOH_FRAG_MAX_BYTES`) reaches no subscriber and returns no
    /// error, so this is the one count of it. Saturates; never reset.
    pub fn zpico_defrag_drops_total() -> u32;

    /// The PURE half of the reply-slot
    /// allocation, exported like `zpico_entry_at` / `zpico_graph_set_apply` so
    /// the accounting is reachable from a host test with no session, no router
    /// and no live peer.
    ///
    /// Returns the first free index in `valid[0..cap)`, `ZPICO_ERR_FULL` when
    /// every slot is held, or `ZPICO_ERR_INVALID` for a NULL argument or
    /// `cap == 0`. Does NOT mark the slot taken. `*refusals` is incremented on
    /// a refusal (saturating at `u32::MAX`); `*saturated` latches so
    /// `*out_announce` is true exactly on the TRANSITION into exhaustion.
    pub fn zpico_reply_slot_pick(
        valid: *const bool,
        cap: u32,
        refusals: *mut u32,
        saturated: *mut bool,
        out_announce: *mut bool,
    ) -> i32;

    // Non-blocking service client (async queries)
    pub fn zpico_get_start(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        payload: *const u8,
        payload_len: usize,
        timeout_ms: u32,
    ) -> i32;
    pub fn zpico_get_start_with_attachment(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        payload: *const u8,
        payload_len: usize,
        attachment: *const u8,
        attachment_len: usize,
        timeout_ms: u32,
    ) -> i32;
    pub fn zpico_get_check(
        session: *mut zpico_session_t,
        handle: i32,
        reply_buf: *mut u8,
        reply_buf_size: usize,
    ) -> i32;
    // Issue 2136 — `zpico_get_check` plus the reply's attachment and receive time.
    #[allow(clippy::too_many_arguments)]
    pub fn zpico_get_check_info(
        session: *mut zpico_session_t,
        handle: i32,
        reply_buf: *mut u8,
        reply_buf_size: usize,
        att_out: *mut u8,
        att_cap: usize,
        att_len_out: *mut usize,
        recv_ns_out: *mut i64,
    ) -> i32;
    // Issue 1632 — the size of a reply `zpico_get_check` refused as too big.
    pub fn zpico_get_reply_len(session: *mut zpico_session_t, handle: i32) -> i32;

    // Non-blocking liveliness query (for wait_for_service / wait_for_action_server).
    pub fn zpico_liveliness_get_start(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        timeout_ms: u32,
    ) -> i32;
    pub fn zpico_liveliness_get_check(session: *mut zpico_session_t, handle: i32) -> i32;
    /// Count of liveliness-token
    /// replies on this slot. Used by the subscriber-side
    /// `LivelinessChanged` bridge to surface `alive_count > 1`.
    pub fn zpico_liveliness_get_count(session: *mut zpico_session_t, handle: i32) -> i32;

    /// A liveliness query that KEEPS its replies' keyexprs.
    /// Poll with `zpico_liveliness_get_check`, then read with the two below.
    pub fn zpico_liveliness_collect_start(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
        timeout_ms: u32,
    ) -> i32;

    /// How many keyexprs were STORED — compare against
    /// `zpico_liveliness_get_count` (how many ARRIVED) to detect truncation.
    /// Has the collecting sweep FINISHED? `zpico_liveliness_get_check` returns
    /// 1 on the FIRST reply, so restarting on that truncates enumeration.
    pub fn zpico_liveliness_collect_done(session: *mut zpico_session_t, handle: i32) -> i32;

    pub fn zpico_liveliness_entry_count(session: *mut zpico_session_t, handle: i32) -> i32;

    /// Copy stored keyexpr `index` into `out`. Returns bytes written excluding
    /// the NUL, or a negative `ZPICO_ERR_*`.
    pub fn zpico_liveliness_entry(
        session: *mut zpico_session_t,
        handle: i32,
        index: u32,
        out: *mut core::ffi::c_char,
        cap: usize,
    ) -> i32;

    /// The PURE half of the graph-cache sample handler: apply
    /// one liveliness sample to a NUL-separated token set in a caller buffer.
    /// PUT inserts once (a duplicate is a no-op), DELETE removes and closes the
    /// gap, a PUT that does not fit is counted in `dropped` and never truncated.
    /// Returns 1 if the set changed, 0 if not, `ZPICO_ERR_INVALID` for NULL.
    /// Reachable without a session so the set semantics are testable against
    /// the real C code.
    pub fn zpico_graph_set_apply(
        buf: *mut u8,
        cap: usize,
        len: *mut usize,
        count: *mut u32,
        dropped: *mut u32,
        key: *const core::ffi::c_char,
        klen: usize,
        remove: bool,
    ) -> i32;

    /// The PURE half of `zpico_liveliness_entry`: index into a NUL-separated
    /// run. Reachable without a live session, which is why the graph cache
    /// reuses it to walk its snapshot instead of growing a second walk.
    pub fn zpico_entry_at(
        buf: *const u8,
        len: usize,
        count: u32,
        index: u32,
        out: *mut core::ffi::c_char,
        cap: usize,
    ) -> i32;

    /// The GRAPH CACHE, which replaces the per-question
    /// liveliness sweep.
    ///
    /// A liveliness get is an INTEREST under the hood, and a token only reaches
    /// a get's callback when the router tags its declaration with that interest
    /// id. Measured against a live `rmw_zenoh_cpp` talker, two sweeps in flight
    /// did not both receive replies, and a single sweep saw 2-4 of the dozen
    /// tokens the talker declares — a different subset each run. A SUBSCRIBER
    /// with `history` is what `rmw_zenoh_cpp` uses for its own graph cache and
    /// removes the class: one standing declaration, current tokens delivered
    /// once, later changes pushed.
    ///
    /// Idempotent, so every graph entry point may call it without coordinating.
    pub fn zpico_graph_cache_start(
        session: *mut zpico_session_t,
        keyexpr: *const core::ffi::c_char,
    ) -> i32;

    /// Stop the cache and release the subscriber. Idempotent.
    pub fn zpico_graph_cache_stop(session: *mut zpico_session_t) -> i32;

    /// How many tokens the cache holds, and how many did not fit.
    pub fn zpico_graph_entry_count(session: *mut zpico_session_t, out_dropped: *mut u32) -> i32;

    /// Copy cached keyexpr `index` into `out`, NUL-terminated. ONE entry per
    /// call, under the C side's lock — the cache is sized for a real ROS graph
    /// (tens of KB), which cannot live on an embedded caller's stack, and this
    /// keeps that capacity a fact about the C side alone.
    pub fn zpico_graph_entry_at(
        session: *mut zpico_session_t,
        index: u32,
        out: *mut core::ffi::c_char,
        cap: usize,
    ) -> i32;

    /// The session's pool index (0..ZPICO_MAX_SESSIONS), or -1 if the handle is
    /// not a valid pool slot. Used to scope the Rust shim's process-global
    /// service-buffer / reply-waker tables per session.
    pub fn zpico_session_index(session: *mut zpico_session_t) -> i32;

    // Reply waker callback (for async service client) — per-session. The
    // callback receives (session_index, slot) so the Rust waker table is
    // session-scoped (issue 0376).
    pub fn zpico_set_reply_waker(
        session: *mut zpico_session_t,
        func: Option<unsafe extern "C" fn(i32, i32)>,
    );

    // phase-467 Row 8 — the graph-CHANGE edge, per-session. The callback
    // receives the session's pool index, so the Rust target table is
    // session-scoped exactly as the reply-waker table is (issue 0376). NULL
    // clears, and a clear is also how the runtime probes for the capability.
    pub fn zpico_set_graph_change_cb(
        session: *mut zpico_session_t,
        func: Option<unsafe extern "C" fn(i32)>,
    );

    // Phase 127.D — get/get_check/reply-handler/dropper diagnostic counters
    // (process-global — see the zpico_session_t exception note above).
    // out fills with [get_start, get_check, get_check_returns_data,
    // reply_handler_calls, reply_dropper_calls].
    pub fn zpico_get_diag_counters(out: *mut u32);

    // Polling
    pub fn zpico_spin_once(session: *mut zpico_session_t, timeout_ms: u32) -> i32;
    pub fn zpico_uses_polling() -> bool;
    // RFC-0113 D6 — whether zenoh-pico's executor runs on its own thread
    // (RFC-0110 THREAD mode) — process-global, fixed at build time.
    pub fn zpico_drives_on_thread() -> bool;
    // phase-521 W5 (RFC-0113 D6) — when the session's executor next has work its
    // caller must wake for, link reads excluded: 1 and `*out_ms`, 0 none, -1 the
    // build cannot answer (THREAD mode).
    pub fn zpico_next_wake_ms(session: *mut zpico_session_t, out_ms: *mut u64) -> i8;
    // RFC-0151 D18 (#6456) — the TCP link's descriptor in a single-thread POSIX
    // build, for `Waitable` readiness; -1 when there is none to park on.
    pub fn zpico_link_fd(session: *mut zpico_session_t) -> i32;
    // phase-521 W6 (RFC-0113 D4) — the link's TCP receive notification (ThreadX
    // CALLER mode): 0 installed / removed / probed (`cb == None`), -1 no hook.
    pub fn zpico_set_link_rx_notify(
        session: *mut zpico_session_t,
        cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
        ctx: *mut core::ffi::c_void,
    ) -> i8;

    // Clock helpers (for FFI reentrancy guard timeout decomposition) — process-global.
    pub fn zpico_clock_start(clock_buf: *mut u8);
    pub fn zpico_clock_elapsed_ms_since(clock_buf: *mut u8) -> core::ffi::c_ulong;
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// phase-381 W1 — the NUL-separated entry walk, against the REAL C
    /// function rather than a Rust copy of it.
    ///
    /// `zpico_entry_at` is the pure half of `zpico_liveliness_entry`, split out
    /// precisely so it can be reached without a live zenoh session. This is
    /// where an off-by-one costs a WRONG keyexpr rather than a missing one, and
    /// a wrong one names a real, different node — so the last entry (which has
    /// no trailing separator to lean on) and the short-buffer refusal both get
    /// their own case.
    #[test]
    fn entry_walk_indexes_a_nul_separated_run() {
        unsafe extern "C" {
            fn zpico_entry_at(
                buf: *const u8,
                len: usize,
                count: u32,
                index: u32,
                out: *mut core::ffi::c_char,
                cap: usize,
            ) -> i32;
        }

        // Exactly what the reply handler writes: each keyexpr NUL-terminated.
        let raw: &[u8] =
            b"@ros2_lv/0/aa/1/2/talker\0@ros2_lv/0/bb/1/3/listener\0@ros2_lv/0/cc/1/4/x\0";
        let mut out = [0i8; 128];

        let read = |index: u32, cap: usize, out: &mut [i8; 128]| -> i32 {
            unsafe {
                zpico_entry_at(
                    raw.as_ptr(),
                    raw.len(),
                    3,
                    index,
                    out.as_mut_ptr().cast::<core::ffi::c_char>(),
                    cap,
                )
            }
        };
        // `no_std`: compare the written bytes directly rather than building a
        // String.
        fn written(out: &[i8; 128], n: i32) -> &[u8] {
            // SAFETY: `out` is a plain byte array reinterpreted as unsigned;
            // `n` is what the C function reported it wrote.
            unsafe { core::slice::from_raw_parts(out.as_ptr().cast::<u8>(), n as usize) }
        }

        let n = read(0, out.len(), &mut out);
        assert_eq!(written(&out, n), b"@ros2_lv/0/aa/1/2/talker", "first entry");

        let n = read(1, out.len(), &mut out);
        assert_eq!(
            written(&out, n),
            b"@ros2_lv/0/bb/1/3/listener",
            "middle entry"
        );

        let n = read(2, out.len(), &mut out);
        assert_eq!(
            written(&out, n),
            b"@ros2_lv/0/cc/1/4/x",
            "LAST entry — no trailing separator to lean on"
        );

        assert_eq!(
            read(3, out.len(), &mut out),
            ZPICO_ERR_INVALID,
            "an index past the stored count must be refused, not read off the end"
        );

        // The reason a short buffer must never truncate: the prefix of a
        // keyexpr is itself a VALID keyexpr, naming a different entity.
        assert_eq!(
            read(0, 10, &mut out),
            ZPICO_ERR_BUFFER,
            "a short buffer must be refused rather than truncated"
        );
    }

    /// phase-473 W2 / issue 2366 -- the transient-local dedup, through the REAL
    /// C rule. The cases it exists for: a latched topic's cache reply arriving
    /// AFTER a newer live sample must not become the last value the
    /// subscription reads, and a cache the subscription queries AGAIN (a late
    /// publisher's token, a session re-open) must not deliver a value twice --
    /// for every publisher it has recorded, not only the last one.
    #[test]
    fn history_dedup_drops_what_is_not_newer_from_each_publisher() {
        unsafe extern "C" {
            fn zpico_history_admit_apply(
                count: *mut u8,
                next: *mut u8,
                gids: *mut u8,
                seqs: *mut i64,
                capacity: u32,
                dropped: *mut u32,
                att: *const u8,
                att_len: usize,
            ) -> i32;
        }
        /// An rmw attachment: seq, timestamp, VLE 16, GID.
        fn att(seq: i64, gid_byte: u8) -> [u8; 33] {
            let mut a = [0u8; 33];
            a[..8].copy_from_slice(&seq.to_le_bytes());
            a[8..16].copy_from_slice(&1_000_i64.to_le_bytes());
            a[16] = 16;
            a[17..].fill(gid_byte);
            a
        }
        const CAP: usize = 2;
        struct W {
            count: u8,
            next: u8,
            gids: [[u8; 16]; CAP],
            seqs: [i64; CAP],
            dropped: u32,
        }
        impl W {
            fn admit(&mut self, a: &[u8]) -> i32 {
                unsafe {
                    zpico_history_admit_apply(
                        &mut self.count,
                        &mut self.next,
                        self.gids.as_mut_ptr().cast(),
                        self.seqs.as_mut_ptr(),
                        CAP as u32,
                        &mut self.dropped,
                        a.as_ptr(),
                        a.len(),
                    )
                }
            }
        }
        let mut w = W {
            count: 0,
            next: 0,
            gids: [[0; 16]; CAP],
            seqs: [0; CAP],
            dropped: 0,
        };
        // Live sample 7 from publisher A lands first; A's cache then answers
        // with 6 (stale), and with 7 (the same sample twice).
        assert_eq!(w.admit(&att(7, 0xA)), 1, "the first sample is admitted");
        assert_eq!(w.admit(&att(6, 0xA)), 0, "an older one from A is dropped");
        assert_eq!(w.admit(&att(7, 0xA)), 0, "a duplicate from A is dropped");
        assert_eq!(w.dropped, 2);
        // A second publisher's latched value is its own history, not stale.
        assert_eq!(w.admit(&att(3, 0xB)), 1, "another publisher is admitted");
        assert_eq!(w.admit(&att(8, 0xB)), 1, "and so is its newer sample");
        // A re-query returns A's cached 7 again AFTER B spoke: still a repeat.
        // One pair (the rule before issue 2366) admitted it a second time.
        assert_eq!(w.admit(&att(7, 0xA)), 0, "A's cached value read twice");
        assert_eq!(w.admit(&att(8, 0xB)), 0, "B's cached value read twice");
        assert_eq!(w.dropped, 4);
        // A third publisher past the capacity replaces the oldest row (A), so
        // A's cache is admitted once more -- a repeat, never a loss.
        assert_eq!(w.admit(&att(1, 0xC)), 1, "a third publisher is admitted");
        assert_eq!(w.admit(&att(7, 0xA)), 1, "the replaced publisher repeats");
        assert_eq!(w.admit(&att(8, 0xB)), 1, "and B was replaced by A");
        // An attachment the rule cannot read is never dropped on a guess.
        assert_eq!(w.admit(&att(1, 0xB)[..20]), 1, "a short attachment passes");
        assert_eq!(w.admit(&[]), 1, "no attachment passes");
        let mut bad = att(1, 0xB);
        bad[16] = 8;
        assert_eq!(w.admit(&bad), 1, "a GID length other than 16 passes");
        assert_eq!(w.dropped, 4, "none of those counted as a drop");
        assert_eq!(
            unsafe {
                zpico_history_admit_apply(
                    core::ptr::null_mut(),
                    &mut w.next,
                    w.gids.as_mut_ptr().cast(),
                    w.seqs.as_mut_ptr(),
                    CAP as u32,
                    &mut w.dropped,
                    core::ptr::null(),
                    0,
                )
            },
            ZPICO_ERR_INVALID
        );
        let a = att(9, 0xD);
        assert_eq!(
            unsafe {
                zpico_history_admit_apply(
                    &mut w.count,
                    &mut w.next,
                    w.gids.as_mut_ptr().cast(),
                    w.seqs.as_mut_ptr(),
                    0,
                    &mut w.dropped,
                    a.as_ptr(),
                    a.len(),
                )
            },
            ZPICO_ERR_INVALID,
            "no capacity is refused, not divided by"
        );
    }

    /// phase-428 W13 — the matched set `service_is_ready` answers from, driven
    /// through the REAL C set primitive with the two sample kinds a liveliness
    /// subscriber delivers: PUT on declare, DELETE on undeclare.
    ///
    /// The property issue 1087 was about is the DELETE arm: a server that goes
    /// away must leave the set, so the answer can go from true back to false.
    /// The latch this replaces had no such arm.
    #[test]
    fn graph_set_put_then_delete_round_trips() {
        unsafe extern "C" {
            fn zpico_graph_set_apply(
                buf: *mut u8,
                cap: usize,
                len: *mut usize,
                count: *mut u32,
                dropped: *mut u32,
                key: *const core::ffi::c_char,
                klen: usize,
                remove: bool,
            ) -> i32;
        }
        // Two real `rmw_zenoh_cpp` (humble, 0.1.9) service-server tokens for
        // `/add_two_ints`, differing only in zid/eid — two servers, one service.
        const A: &[u8] = b"@ros2_lv/0/3f8e0a1b2c3d4e5f/0/2/SS/%/%/add_two_ints_server/%add_two_ints/example_interfaces::srv::dds_::AddTwoInts_/TypeHashNotSupported/::,10:,:,:,,";
        const B: &[u8] = b"@ros2_lv/0/aa11bb22cc33dd44/0/5/SS/%/%/add_two_ints_server/%add_two_ints/example_interfaces::srv::dds_::AddTwoInts_/TypeHashNotSupported/::,10:,:,:,,";

        /// The set: a buffer plus the three counters the C handler keeps.
        struct Set {
            buf: [u8; 512],
            len: usize,
            count: u32,
            dropped: u32,
        }
        impl Set {
            fn apply(&mut self, key: &[u8], remove: bool) -> i32 {
                unsafe {
                    zpico_graph_set_apply(
                        self.buf.as_mut_ptr(),
                        self.buf.len(),
                        &mut self.len,
                        &mut self.count,
                        &mut self.dropped,
                        key.as_ptr().cast::<core::ffi::c_char>(),
                        key.len(),
                        remove,
                    )
                }
            }
        }
        let mut s = Set {
            buf: [0u8; 512],
            len: 0,
            count: 0,
            dropped: 0,
        };

        assert_eq!(s.apply(A, false), 1, "PUT inserts");
        assert_eq!(
            s.apply(A, false),
            0,
            "a second PUT of the same token is a no-op"
        );
        assert_eq!(s.apply(B, false), 1, "a different token is a second entry");
        assert_eq!((s.count, s.len), (2, A.len() + 1 + B.len() + 1));

        assert_eq!(s.apply(A, true), 1, "DELETE removes");
        assert_eq!(s.count, 1, "one server left");
        assert_eq!(s.apply(A, true), 0, "DELETE of an absent token is a no-op");
        // The run closed up: B is now entry 0, intact.
        assert_eq!(&s.buf[..B.len()], B, "the survivor moved down, unbroken");
        assert_eq!(s.len, B.len() + 1);

        assert_eq!(s.apply(B, true), 1);
        assert_eq!((s.count, s.len), (0, 0), "the set is empty again");
        assert_eq!(s.dropped, 0, "nothing was refused on the way");

        // A token that does not fit is COUNTED, never truncated.
        let mut tiny = [0u8; 16];
        let mut tlen = 0usize;
        let mut tcount = 0u32;
        let mut tdropped = 0u32;
        let rc = unsafe {
            zpico_graph_set_apply(
                tiny.as_mut_ptr(),
                tiny.len(),
                &mut tlen,
                &mut tcount,
                &mut tdropped,
                A.as_ptr().cast::<core::ffi::c_char>(),
                A.len(),
                false,
            )
        };
        assert_eq!((rc, tcount, tlen, tdropped), (0, 0, 0, 1));
    }

    /// issue 0902 / phase-455 W1 — drive a reply-slot table past its capacity
    /// and read the refusal back, against the REAL C function.
    ///
    /// The defect this gates is that exhaustion and "no query pending" were
    /// the SAME value: `query_handler` computed `reply_seq = -1` for a full
    /// table, handed it on, and recorded nothing. A goal was then accepted,
    /// executed and never answered, with the error discarded at four layers.
    /// So the three properties asserted here are exactly the three the issue
    /// says were missing — the refusal is COUNTED, the count is DISTINCT from
    /// "nothing pending", and the announcement fires ONCE per transition
    /// rather than per query (phase-444 W6's correction, one backend over).
    #[test]
    fn reply_slot_exhaustion_is_counted_and_announced_once() {
        unsafe extern "C" {
            fn zpico_reply_slot_pick(
                valid: *const bool,
                cap: u32,
                refusals: *mut u32,
                saturated: *mut bool,
                out_announce: *mut bool,
            ) -> i32;
        }

        /// One queryable's table, as `struct zpico_session` holds it.
        struct Table {
            valid: [bool; 4],
            refusals: u32,
            saturated: bool,
        }

        impl Table {
            fn new() -> Self {
                Self {
                    valid: [false; 4],
                    refusals: 0,
                    saturated: false,
                }
            }

            /// `(slot_or_error, announce)` — the pick, plus whether THIS call
            /// is the one that should say something.
            fn pick(&mut self) -> (i32, bool) {
                let mut announce = false;
                let rc = unsafe {
                    zpico_reply_slot_pick(
                        self.valid.as_ptr(),
                        self.valid.len() as u32,
                        &mut self.refusals,
                        &mut self.saturated,
                        &mut announce,
                    )
                };
                (rc, announce)
            }

            /// What `query_handler` does after a successful clone.
            fn take(&mut self, slot: i32) {
                self.valid[slot as usize] = true;
            }

            /// What `_zpico_release_reply_slot` does when a reply goes out.
            fn release(&mut self, slot: usize) {
                self.valid[slot] = false;
            }
        }

        let mut t = Table::new();

        // An empty table hands out every slot and refuses nothing. This is the
        // arm that makes the counter MEAN something: a server that has never
        // run out reads 0, which `last_reply_seq == -1` could never say.
        for expected in 0..4 {
            let (slot, announce) = t.pick();
            assert_eq!(slot, expected, "slot {expected} must be handed out");
            assert!(!announce, "a successful pick announces nothing");
            t.take(slot);
        }
        assert_eq!(t.refusals, 0, "four successful picks are not a refusal");

        // Full table. The FIRST refusal is the transition, and it is the only
        // one that announces.
        let (rc, announce) = t.pick();
        assert_eq!(rc, ZPICO_ERR_FULL, "a full table must refuse, not wrap");
        assert!(announce, "the transition into exhaustion is announced");
        assert_eq!(t.refusals, 1, "the refusal is COUNTED");

        // Every later refusal counts and stays quiet. This is the property
        // phase-444 W6 landed on the Cyclone parameter services: a PERMANENT
        // failure asked six times per spin reported six times per spin.
        for n in 2..=20u32 {
            let (rc, announce) = t.pick();
            assert_eq!(rc, ZPICO_ERR_FULL);
            assert!(!announce, "refusal {n} must not re-announce");
            assert_eq!(t.refusals, n, "every refusal is counted");
        }

        // A table that drains and saturates AGAIN is a new event, not a repeat
        // of the old one, so it announces again — and the cumulative count is
        // never reset behind the reader's back.
        t.release(2);
        let (slot, announce) = t.pick();
        assert_eq!(slot, 2, "the freed slot is handed out");
        assert!(!announce);
        t.take(slot);
        assert_eq!(t.refusals, 20, "a successful pick does not clear the count");

        let (rc, announce) = t.pick();
        assert_eq!(rc, ZPICO_ERR_FULL);
        assert!(announce, "re-saturation announces again");
        assert_eq!(t.refusals, 21);

        // Argument refusals, so a NULL from a caller is a refusal rather than
        // a write through a null pointer.
        let mut refusals = 0u32;
        let mut saturated = false;
        let mut announce = true;
        let rc = unsafe {
            zpico_reply_slot_pick(
                core::ptr::null(),
                4,
                &mut refusals,
                &mut saturated,
                &mut announce,
            )
        };
        assert_eq!(rc, ZPICO_ERR_INVALID, "a NULL table is refused");
        assert!(!announce, "a refused argument announces nothing");

        let valid = [false; 4];
        assert_eq!(
            unsafe {
                zpico_reply_slot_pick(
                    valid.as_ptr(),
                    0,
                    &mut refusals,
                    &mut saturated,
                    core::ptr::null_mut(),
                )
            },
            ZPICO_ERR_INVALID,
            "cap 0 is refused; `out_announce` may be NULL"
        );
    }

    #[test]
    fn test_constants() {
        assert_eq!(ZPICO_OK, 0);
        assert_eq!(ZPICO_ERR_GENERIC, -1);
        const { assert!(ZPICO_MAX_PUBLISHERS > 0) };
        const { assert!(ZPICO_MAX_SUBSCRIBERS > 0) };
    }
}
