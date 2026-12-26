//! Publisher FFI functions for the C++ API.
//!
//! The caller's opaque storage holds the
//! `RmwPublisher` handle -- no `CppPublisher` wrapper bundling topic-name
//! metadata. The `rclcpp::Publisher<M>` C++ class owns the topic name buffer
//! alongside the storage.
//!
//! The storage is [`CppPublisher`] again, but it is
//! the Rust handle's own shape, not metadata: `EmbeddedPublisher` carries its
//! contracted endpoint's `PubMonitorCell` beside the RMW handle and bumps it
//! on every publish, and this is the only place a C++ publish passes through
//! (every typed `M::ffi_publish` lands in `nros_cpp_publish_raw`). The cell
//! is resolved at create time by exact topic match against the executor's
//! installed table (`nros_cpp_install_monitors`), the same rule
//! `NodeHandle::create_publisher` applies; an uncontracted publisher carries a
//! null and pays one null test per publish.

use core::ffi::{c_char, c_void};

use nros_rmw::{Publisher as PublisherTrait, Session, TopicInfo};

use crate::{
    NROS_CPP_RET_INVALID_ARGUMENT, NROS_CPP_RET_OK, cstr_to_str, nros_cpp_node_t, nros_cpp_qos_t,
    nros_cpp_ret_t,
};
use nros_node::executor::ffi::ExecutorFfi as _;

/// What the caller's `NROS_CPP_PUBLISHER_STORAGE_SIZE` bytes hold: the
/// RMW handle, the contracted endpoint's counter cell (null when the topic
/// has no row in the installed monitor table) and the node's lifecycle gate.
///
/// `#[repr(C)]` so the size is the handle plus exactly three pointer widths
/// (the cell, and the gate's pointer and flag), which is what
/// `NROS_CPP_PUBLISHER_STORAGE_SIZE` reserves; the assert below is the
/// contract.
#[repr(C)]
pub(crate) struct CppPublisher {
    pub(crate) handle: nros::internals::RmwPublisher,
    pub(crate) monitor: *const nros::monitor::PubMonitorCell,
    // RFC-0128 D3 / phase-554 W6.
    /// The creating node's lifecycle gate, the
    /// same `PublisherGate` a Rust publisher holds: while a managed node is
    /// not `active` its publishes are dropped and reported once.
    pub(crate) gate: nros_node::lifecycle::PublisherGate,
}

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(
        size_of::<CppPublisher>()
            == size_of::<nros::internals::RmwPublisher>() + 3 * size_of::<*const c_void>()
    );
    // `rclcpp/publisher.hpp` declares the storage `alignas(8)`.
    assert!(align_of::<CppPublisher>() <= 8);
};

impl CppPublisher {
    /// RFC-0052 W3b.4 -- one relaxed bump per publish on a contracted
    /// endpoint; a null test otherwise. The mirror of
    /// `EmbeddedPublisher::bump_monitor`.
    #[inline]
    fn bump_monitor(&self) {
        if let Some(cell) = unsafe { self.monitor.as_ref() } {
            cell.count
                .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        // phase-463 W7 -- every C++ publish path passes here (raw, streamed,
        // loan commit), so this is where the host profile learns which topics
        // the dispatching callback published. Host `profile-mode` only.
        #[cfg(feature = "profile-mode")]
        nros::profile::on_publish(self.handle.topic_name());
    }
}

/// Create a publisher on a node.
///
/// The caller provides `storage` — a pointer to a buffer of at least
/// `size_of::<CppPublisher>()` bytes (`NROS_CPP_PUBLISHER_STORAGE_SIZE`:
/// `NROS_PUBLISHER_SIZE` from the generated header plus the monitor cell and
/// the node's lifecycle gate), 8-aligned. All three are written directly into
/// this buffer. The same as [`nros_cpp_publisher_create_with_options`] with
/// NULL options.
///
/// # Safety
/// All pointer parameters must be valid. `storage` must point to an
/// 8-aligned buffer of at least `NROS_CPP_PUBLISHER_STORAGE_SIZE` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_create(
    node: *const nros_cpp_node_t,
    topic: *const c_char,
    type_name: *const c_char,
    type_hash: *const c_char,
    qos: nros_cpp_qos_t,
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    unsafe {
        nros_cpp_publisher_create_with_options(
            node,
            topic,
            type_name,
            type_hash,
            qos,
            core::ptr::null(),
            storage,
        )
    }
}

/// The non-QoS creation axes of [`nros_cpp_publisher_create_with_options`].
/// Zero-initialised (as [`nros_cpp_publisher_default_options`] gives it),
/// it is what NULL `options` selects.
// GitHub #6038.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct nros_cpp_publisher_options_t {
    /// The E2E Data ID this publisher states (with the `safety-e2e`
    /// capability): each frame's CRC is seeded with it, so a validated
    /// subscription stating another Data ID reports the frame invalid. `0`
    /// is also the Data ID of a subscription that states none, so two such
    /// ends match and the check gives no protection against a frame from the
    /// wrong source.
    pub data_id: u16,
    /// Reserved; must be zero.
    pub _reserved: [u8; 6],
}

/// A zero-initialised [`nros_cpp_publisher_options_t`]: every field off,
/// identical to passing NULL.
#[unsafe(no_mangle)]
pub extern "C" fn nros_cpp_publisher_default_options() -> nros_cpp_publisher_options_t {
    nros_cpp_publisher_options_t::default()
}

/// [`nros_cpp_publisher_create`] with the publisher's creation options: a
/// NULLable pointer, NULL meaning every default.
///
/// # Safety
/// As [`nros_cpp_publisher_create`]; `options` is NULL or points at a valid
/// `nros_cpp_publisher_options_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_create_with_options(
    node: *const nros_cpp_node_t,
    topic: *const c_char,
    type_name: *const c_char,
    type_hash: *const c_char,
    qos: nros_cpp_qos_t,
    options: *const nros_cpp_publisher_options_t,
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    // GitHub #6038 -- the options state the publisher's Data ID.
    let data_id = if options.is_null() {
        0
    } else {
        unsafe { (*options).data_id }
    };
    unsafe {
        publisher_create(
            node,
            topic,
            type_name,
            type_hash,
            qos.to_qos_settings(),
            false,
            false,
            data_id,
            storage,
        )
    }
}

/// [`nros_cpp_publisher_create`] over a decoded profile.
///
/// Issue 2920 -- `runtime_profile` is true only for a profile the RUNTIME
/// chose for its own endpoint (`/rosout` with no profile from the caller):
/// that one is fitted to what the backend honours instead of being refused.
/// Overrides and the declared contract folded on afterwards stay requests.
///
/// `runtime_created` says the RUNTIME is creating this publisher for its own
/// use (`/rosout`), whatever profile it was given: the declared endpoint
/// inventory exempts it, and the metadata recorder is told.
///
/// # Safety
/// As [`nros_cpp_publisher_create`].
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn publisher_create(
    node: *const nros_cpp_node_t,
    topic: *const c_char,
    type_name: *const c_char,
    type_hash: *const c_char,
    base_qos: nros_node::QoSProfile,
    runtime_profile: bool,
    runtime_created: bool,
    // GitHub #6038 -- the Data ID the publisher states; 0 for none.
    data_id: u16,
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    if node.is_null()
        || topic.is_null()
        || type_name.is_null()
        || type_hash.is_null()
        || storage.is_null()
    {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    let node_ref = unsafe { &*node };
    if node_ref.executor.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    let topic_str = match unsafe { cstr_to_str(topic) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let type_str = match unsafe { cstr_to_str(type_name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    // Issue 0312 — an empty hash would land in the liveliness keyexpr as an
    // empty segment, making the entity invisible to ROS 2 discovery.
    let hash_str = match unsafe { cstr_to_str(type_hash) } {
        Some(s) => crate::normalize_type_hash(s),
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };

    // Extract node name/namespace from the node handle
    let node_name_str = core::str::from_utf8(&node_ref.name)
        .ok()
        .and_then(|s| s.split('\0').next());
    let ns_str = core::str::from_utf8(&node_ref.namespace)
        .ok()
        .and_then(|s| s.split('\0').next())
        .unwrap_or("/");

    let mut ctx_ref = unsafe { crate::cpp_ctx_locked(node_ref.executor) };
    let ctx: &mut crate::CppContext = &mut ctx_ref;

    // Phase 305 W3 (issue 0255) — expand `~`/relative topic names against this
    // node's identity and apply its launch remap rules (executor-side table)
    // before the name reaches the wire. QoS overrides below keep matching the
    // SOURCE spelling (the plan writes them against launch names).
    let resolved_topic = match crate::resolve_node_entity_name(ctx, node_ref, topic_str) {
        Ok(r) => r,
        Err(()) => return NROS_CPP_RET_INVALID_ARGUMENT,
    };

    let topic_info = TopicInfo::new(resolved_topic.as_str(), type_str, hash_str)
        .with_data_id(data_id)
        .with_domain(ctx.domain_id)
        .with_namespace(ns_str)
        // The name as written, for a recording backend; the wire name is the
        // resolved one.
        .with_source_name(topic_str)
        .with_runtime_created(runtime_created);
    let topic_info = match node_name_str {
        Some(name) if !name.is_empty() => topic_info.with_node_name(name),
        _ => topic_info,
    };

    // What the Node's backend supports, read through a short borrow: the
    // session itself is taken below, after the inventory check, which reads
    // the context's remap rules.
    let supported = match crate::node_id_opt(node_ref) {
        Some(id) => match ctx.executor.node_session_mut(id) {
            Some(s) => nros_node::Session::supported_qos_policies(&*s),
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        },
        None => nros_node::Session::supported_qos_policies(&*ctx.executor.session_mut()),
    };

    // Issue 2920 -- the runtime's own profile is fitted to this backend
    // before anything a person wrote is folded on.
    let base_qos = if runtime_profile {
        nros_node::executor::fit_runtime_qos(base_qos, supported, "publisher", topic_str)
    } else {
        base_qos
    };

    // Phase 211.H (issue 0052) — fold any plan qos_overrides for this topic +
    // publisher role, mirroring Rust's `create_publisher_with_qos`.
    let qos_settings = unsafe {
        crate::apply_qos_overrides(
            base_qos,
            node_ref.qos_overrides,
            node_ref.qos_overrides_len,
            topic_str,
            crate::NROS_CPP_QOS_OVERRIDE_ROLE_PUBLISHER,
        )
    };

    // issue 1608 -- the publisher half of the declared-QoS check. C++ has no
    // `NROS_SUBSCRIBE`-style seam for a publisher that took the declaration at
    // the call site, so it is HONOURED here rather than strict-checked: a
    // `create_publisher_in<M>(topic)` default profile is raised to a stronger
    // declared policy, and a call site asking for MORE than the contract
    // declares is refused. See `nros_node::declared_qos::honour_publisher`.
    let qos_settings = match nros_node::declared_qos::honour_publisher(
        topic_info.type_name,
        topic_info.name,
        qos_settings,
    ) {
        Ok(q) => q,
        Err(_) => return crate::NROS_CPP_RET_DECLARED_DEPTH_MISMATCH,
    };
    // The declared endpoint inventory: refused (and logged) before anything
    // exists.
    let claim = match nros_node::declared_inventory::admit(
        nros_node::declared_inventory::InventoryKind::Publisher,
        &topic_info,
        |source| crate::resolve_node_entity_name(ctx, node_ref, source),
    ) {
        Ok(c) => c,
        Err(e) => return crate::node_error_to_cpp_ret(e),
    };

    // Phase 104.C.9.b — route through the Node's session when the
    // Node was bound to a non-primary RMW backend via
    // `nros_cpp_node_create_ex`.
    let session = match crate::node_id_opt(node_ref) {
        Some(id) => match ctx.executor.node_session_mut(id) {
            Some(s) => s,
            None => return NROS_CPP_RET_INVALID_ARGUMENT,
        },
        None => ctx.executor.session_mut(),
    };
    match session.create_publisher(&topic_info, qos_settings) {
        Ok(handle) => {
            claim.keep();
            // phase-462 W1 -- attach the contracted endpoint's counter cell by
            // exact match on the SOURCE topic spelling, the rule
            // `NodeHandle::create_publisher` applies (the model's wiring
            // carries the same name). Null when the table has no row, which
            // is every publisher of an uncontracted image.
            // phase-554 W6 -- a publisher of a node in the executor's table
            // follows that node's lifecycle gate; one off any node has none.
            let gate = match crate::node_id_opt(node_ref) {
                Some(id) => ctx.executor.publisher_gate(id),
                None => nros_node::lifecycle::PublisherGate::none(),
            };
            let monitor = ctx
                .executor
                .monitor_table()
                .iter()
                .find(|m| m.topic == topic_str)
                .map_or(core::ptr::null(), |m| m.cell as *const _);
            unsafe {
                core::ptr::write(
                    storage as *mut CppPublisher,
                    CppPublisher {
                        handle,
                        monitor,
                        gate,
                    },
                );
            }
            NROS_CPP_RET_OK
        }
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// Publish raw CDR data.
///
/// # Safety
/// `storage` must be a valid publisher storage (initialised by
/// `nros_cpp_publisher_create`). `data` must point to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publish_raw(
    storage: *mut c_void,
    data: *const u8,
    len: usize,
) -> nros_cpp_ret_t {
    if storage.is_null() || data.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    let publisher = unsafe { &*(storage as *const CppPublisher) };
    let data_slice = unsafe { core::slice::from_raw_parts(data, len) };

    if publisher.gate.drops(publisher.handle.topic_name()) {
        return NROS_CPP_RET_OK;
    }
    publisher.bump_monitor();
    match publisher.handle.publish_raw(data_slice) {
        Ok(()) => NROS_CPP_RET_OK,
        // Issue 2978 -- the backend's own refusal (a sample too large is
        // NROS_CPP_RET_FULL), through the crate's one mapper.
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// Streamed publish.
///
/// Two callbacks: `size_cb` reports total payload length once,
/// `chunk_cb` fills the slot in chunks. Backends that support
/// streaming land each chunk directly in their outbound buffer;
/// backends that don't fall through to a stack staging buffer
/// (capped at ~4 KiB) + a single `publish_raw`.
///
/// # Safety
/// `storage` must be a valid publisher. The callbacks MUST NOT
/// outlive the call; `user_ctx` is valid only for the duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_publish_streamed(
    storage: *mut c_void,
    size_cb: Option<unsafe extern "C" fn(out_total_len: *mut usize, user_ctx: *mut c_void)>,
    chunk_cb: Option<
        unsafe extern "C" fn(
            out_buf: *mut u8,
            cap: usize,
            out_written: *mut usize,
            user_ctx: *mut c_void,
        ),
    >,
    user_ctx: *mut c_void,
) -> nros_cpp_ret_t {
    if storage.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let size_cb = match size_cb {
        Some(f) => f,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let chunk_cb = match chunk_cb {
        Some(f) => f,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let publisher = unsafe { &*(storage as *const CppPublisher) };
    if publisher.gate.drops(publisher.handle.topic_name()) {
        return NROS_CPP_RET_OK;
    }
    publisher.bump_monitor();
    // SAFETY: this C++ FFI entry point is unsafe; callers must keep
    // `user_ctx` valid for the synchronous callback sequence.
    // A backend with no native stream has it staged in a frame of the image's
    // message buffer, refused (not truncated) past it.
    match unsafe {
        nros_node::publish_streamed_or_stage(&publisher.handle, size_cb, chunk_cb, user_ctx)
    } {
        Ok(()) => NROS_CPP_RET_OK,
        // Issue 2978 -- as `nros_cpp_publish_raw`.
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

// ============================================================================
// Phase 124.A.7 — zero-copy publisher loan / commit / discard
// ============================================================================

/// Loan a writable slot of `requested_len` bytes from
/// the publisher's outbound buffer.
///
/// # AVAILABILITY — read this before calling
///
/// This symbol exists **only** in a nano-ros built with the `lending`
/// cargo feature, and **no shipped configuration enables it**: the
/// string `lending` appears zero times under `cmake/` and `zephyr/`,
/// `nros-rmw-zenoh-staticlib` declares no forwarder for it, and the only
/// crate in the tree that turns it on is the `nros-tests` harness.
///
/// Its presence in this header is therefore **not evidence that it can
/// be linked.** cbindgen emits every declaration unconditionally here,
/// by deliberate repo-wide policy, so a `#[cfg]`-gated Rust symbol still
/// appears. `rclcpp/publisher.hpp`'s `Publisher::loan()` calls it with no
/// guard of its own, so against a default build the failure surfaces at
/// LINK as an undefined symbol, not at the call site.
///
/// Only zenoh fills the loan slots (and there the loan makes no payload
/// copy, measured); on Cyclone, XRCE and uORB this call returns the
/// backend-cannot-lend error, the same in every build. The surface every
/// backend serves is `publish_streamed` and its receive twin
/// `process_raw_in_place`: no feature, no token, no arena, no size ceiling.
///
/// On success, `*out_buf` points at `*out_cap` writable bytes the
/// caller fills in place. Pass `*out_token` back to
/// `nros_cpp_publisher_commit` (to send) or
/// `nros_cpp_publisher_discard` (to abandon).
///
/// # Safety
/// All pointer parameters must be valid. `storage` must be an initialized
/// publisher handle. The token persists across FFI calls; caller MUST
/// commit OR discard before the publisher is destroyed.
#[cfg(feature = "lending")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_loan(
    storage: *mut c_void,
    requested_len: usize,
    out_buf: *mut *mut u8,
    out_cap: *mut usize,
    out_token: *mut *mut c_void,
) -> nros_cpp_ret_t {
    if storage.is_null()
        || out_buf.is_null()
        || out_cap.is_null()
        || out_token.is_null()
        || requested_len == 0
    {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }

    // Issue 0812 — `try_lend_raw` hands back the BACKEND's own token, so
    // nothing has to be stored on this side of the FFI boundary. This used
    // to `Box` a lifetime-erased slot per loan: a malloc on the path whose
    // entire purpose is removing copies.
    let publisher = unsafe { &*(storage as *const CppPublisher) };
    match publisher.handle.try_lend_raw(requested_len) {
        Ok(Some((buf_ptr, cap, token))) => {
            unsafe {
                *out_buf = buf_ptr;
                *out_cap = cap;
                *out_token = token.cast();
            }
            NROS_CPP_RET_OK
        }
        Ok(None) => crate::NROS_CPP_RET_TRY_AGAIN,
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// Commit a previously loaned slot.
///
/// **Availability:** `lending`-only, and no shipped build enables it —
/// see `nros_cpp_publisher_loan`.
///
/// # Safety
/// `storage` must be the publisher the token was loaned from. `token`
/// must come from a matching `nros_cpp_publisher_loan` and must not be
/// reused after this call.
#[cfg(feature = "lending")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_commit(
    storage: *mut c_void,
    token: *mut c_void,
    actual_len: usize,
) -> nros_cpp_ret_t {
    if storage.is_null() || token.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let publisher = unsafe { &*(storage as *const CppPublisher) };
    if publisher.gate.drops(publisher.handle.topic_name()) {
        // The slot goes back unsent; the token is consumed either way.
        // SAFETY: as for `commit_raw` below.
        let _ = unsafe { publisher.handle.discard_raw(token.cast()) };
        return NROS_CPP_RET_OK;
    }
    publisher.bump_monitor();
    // SAFETY: `token` is the backend token a prior `nros_cpp_publisher_loan`
    // handed out on this publisher; the caller's contract is that it is
    // still outstanding and is consumed here exactly once.
    match unsafe { publisher.handle.commit_raw(token.cast(), actual_len) } {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// Abandon a previously loaned slot.
///
/// **Availability:** `lending`-only, and no shipped build enables it —
/// see `nros_cpp_publisher_loan`.
///
/// # Safety
/// `storage` must be the publisher the token was loaned from. `token`
/// must come from a matching `nros_cpp_publisher_loan` and must not be
/// reused after this call.
#[cfg(feature = "lending")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_discard(
    storage: *mut c_void,
    token: *mut c_void,
) -> nros_cpp_ret_t {
    if storage.is_null() || token.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let publisher = unsafe { &*(storage as *const CppPublisher) };
    // SAFETY: `token` is the backend token a prior `nros_cpp_publisher_loan`
    // handed out on this publisher. `discard_raw` fires the backend's
    // pub_discard — issue 0812 retired the per-loan Box this used to
    // reconstitute.
    match unsafe { publisher.handle.discard_raw(token.cast()) } {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// Destroy a publisher (drop in place, no free).
///
/// # Safety
/// `storage` must be a valid initialized publisher storage, or NULL (no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_destroy(storage: *mut c_void) -> nros_cpp_ret_t {
    if storage.is_null() {
        return NROS_CPP_RET_OK;
    }
    unsafe {
        core::ptr::drop_in_place(storage as *mut CppPublisher);
    }
    // Issue 1972 — the backend registration died with the handle.
    nros_c::status_event_slots::release_owner(storage as usize);
    NROS_CPP_RET_OK
}

/// Relocate a publisher from `old_storage` to `new_storage`.
///
/// Neither the `RmwPublisher` nor the monitor cell pointer beside it
/// references the storage address, so relocation is a straight `ptr::read`
/// plus `ptr::write` (the cell itself is a static the executor owns).
/// Called by the C++ `Publisher` move ctor / move assignment.
///
/// # Safety
/// Both `old_storage` and `new_storage` must be valid, 8-aligned buffers of
/// at least `NROS_CPP_PUBLISHER_STORAGE_SIZE` bytes. `old_storage` must
/// contain an initialised publisher; `new_storage` must not. After the
/// call, `old_storage` is logically uninitialised and must not be destroyed
/// — the C++ side sets its `initialized_` flag to `false`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_relocate(
    old_storage: *mut c_void,
    new_storage: *mut c_void,
) -> nros_cpp_ret_t {
    if old_storage.is_null() || new_storage.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    unsafe {
        let value = core::ptr::read(old_storage as *mut CppPublisher);
        core::ptr::write(new_storage as *mut CppPublisher, value);
    }
    // Issue 1972 — a registered event callback receives the storage pointer;
    // it now lives here.
    nros_c::status_event_slots::rekey(old_storage as usize, new_storage as usize, new_storage);
    NROS_CPP_RET_OK
}

// ============================================================================
// Publisher-side status events — Phase 108 (Tier-1 kinds, wired by issue
// 1993) and issue 1972 (matched, incompatible type). Every setter keeps its
// `(callback, context, storage)` triple in nros-c's process-wide
// `status_event_slots` table, because the storage RELOCATES on a C++ move and
// has no room to spare; `relocate` and `destroy` above keep the table in step.
// The table holds 16 registrations across every C and C++ entity; one past
// that is `NROS_CPP_RET_FULL`.
// ============================================================================

/// Count payload for the publisher-side Tier-1 kinds (liveliness lost,
/// offered deadline missed). Layout-identical to `nros_rmw::CountStatus`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_pub_count_status_t {
    pub total_count: u32,
    pub total_count_change: u32,
}

const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    use nros_rmw::CountStatus as R;
    // The slot trampoline passes the `nros_rmw` payload BY VALUE.
    assert!(size_of::<nros_cpp_pub_count_status_t>() == size_of::<R>());
    assert!(align_of::<nros_cpp_pub_count_status_t>() == align_of::<R>());
    assert!(offset_of!(nros_cpp_pub_count_status_t, total_count) == offset_of!(R, total_count));
    assert!(
        offset_of!(nros_cpp_pub_count_status_t, total_count_change)
            == offset_of!(R, total_count_change)
    );
};

/// Callback for the publisher-side count kinds.
pub type nros_cpp_publisher_count_cb_t = Option<
    unsafe extern "C" fn(
        storage: *mut c_void,
        status: nros_cpp_pub_count_status_t,
        user_context: *mut c_void,
    ),
>;

/// Register a liveliness-lost callback — rclcpp's
/// `PublisherEventCallbacks::liveliness_callback`. Observed on the
/// publisher's poll points (publish, `assert_liveliness`).
///
/// Returns `NROS_CPP_RET_OK`, `NROS_CPP_RET_INVALID_ARGUMENT` (NULL storage or
/// callback), `NROS_CPP_RET_UNSUPPORTED` when the backend does not generate
/// the event (XRCE-DDS, uORB — the backend's answer, not this layer's), or
/// `NROS_CPP_RET_FULL` when the process-wide event-slot table (16
/// registrations) is full.
///
/// # Safety
/// `storage` must be a live publisher storage; `user_context` must outlive it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_set_liveliness_lost(
    storage: *mut c_void,
    cb: nros_cpp_publisher_count_cb_t,
    user_context: *mut c_void,
) -> nros_cpp_ret_t {
    let cb = cb.map_or(core::ptr::null(), |f| f as *const ());
    unsafe {
        publisher_set_slot(
            storage,
            nros_rmw::EventKind::LivelinessLost,
            0,
            cb,
            user_context,
        )
    }
}

/// Register an offered-deadline-missed callback — rclcpp's
/// `PublisherEventCallbacks::deadline_callback`. `deadline_ms`
/// reaches the backend's registration (zenoh uses it when the QoS states no
/// deadline; Cyclone DDS takes the QoS deadline). Same returns as
/// [`nros_cpp_publisher_set_liveliness_lost`].
///
/// # Safety
/// See [`nros_cpp_publisher_set_liveliness_lost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_set_offered_deadline_missed(
    storage: *mut c_void,
    deadline_ms: u32,
    cb: nros_cpp_publisher_count_cb_t,
    user_context: *mut c_void,
) -> nros_cpp_ret_t {
    let cb = cb.map_or(core::ptr::null(), |f| f as *const ());
    unsafe {
        publisher_set_slot(
            storage,
            nros_rmw::EventKind::OfferedDeadlineMissed,
            deadline_ms,
            cb,
            user_context,
        )
    }
}

/// Matched payload — rclcpp's `MatchedInfo` (upstream `rmw_matched_status_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct nros_cpp_matched_status_t {
    pub total_count: u32,
    pub total_count_change: u32,
    pub current_count: u32,
    pub current_count_change: i32,
}

/// Incompatible-type payload — rclcpp's `IncompatibleTypeInfo` (upstream
/// `rmw_incompatible_type_status_t`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct nros_cpp_incompatible_type_status_t {
    pub total_count: u32,
    pub total_count_change: u32,
}

const _: () = {
    use core::mem::{align_of, size_of};
    // The slot trampoline passes the `nros_rmw` payload BY VALUE.
    assert!(size_of::<nros_cpp_matched_status_t>() == size_of::<nros_rmw::MatchedStatus>());
    assert!(align_of::<nros_cpp_matched_status_t>() == align_of::<nros_rmw::MatchedStatus>());
    assert!(
        size_of::<nros_cpp_incompatible_type_status_t>()
            == size_of::<nros_rmw::IncompatibleTypeStatus>()
    );
    assert!(
        align_of::<nros_cpp_incompatible_type_status_t>()
            == align_of::<nros_rmw::IncompatibleTypeStatus>()
    );
};

/// Matched callback — `storage` is the entity's storage (publisher or
/// poll-subscription), as for the other C++ event callbacks.
pub type nros_cpp_matched_cb_t = Option<
    unsafe extern "C" fn(
        storage: *mut c_void,
        status: nros_cpp_matched_status_t,
        user_context: *mut c_void,
    ),
>;

/// Incompatible-type callback.
pub type nros_cpp_incompatible_type_cb_t = Option<
    unsafe extern "C" fn(
        storage: *mut c_void,
        status: nros_cpp_incompatible_type_status_t,
        user_context: *mut c_void,
    ),
>;

unsafe fn publisher_set_slot(
    storage: *mut c_void,
    kind: nros_rmw::EventKind,
    deadline_ms: u32,
    cb: *const (),
    user_context: *mut c_void,
) -> nros_cpp_ret_t {
    if storage.is_null() || cb.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let handle = unsafe { core::ptr::addr_of_mut!((*(storage as *mut CppPublisher)).handle) };
    // Issue 1993 — the backend decides whether it carries `kind`.
    if !PublisherTrait::supports_event(unsafe { &*handle }, kind) {
        return crate::NROS_CPP_RET_UNSUPPORTED;
    }
    let r = unsafe {
        nros_c::status_event_slots::register(
            storage as usize,
            storage,
            kind,
            cb,
            user_context,
            |k, tramp, tag| {
                PublisherTrait::register_event_callback(&mut *handle, k, deadline_ms, tramp, tag)
            },
        )
    };
    match r {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// Register a matched callback — rclcpp's
/// `PublisherEventCallbacks::matched_callback`. Observed on the
/// publisher's poll points (publish, `assert_liveliness`).
///
/// # Safety
/// `storage` must be a live publisher storage; `user_context` must outlive it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_set_matched(
    storage: *mut c_void,
    cb: nros_cpp_matched_cb_t,
    user_context: *mut c_void,
) -> nros_cpp_ret_t {
    let cb = cb.map_or(core::ptr::null(), |f| f as *const ());
    unsafe {
        publisher_set_slot(
            storage,
            nros_rmw::EventKind::PublicationMatched,
            0,
            cb,
            user_context,
        )
    }
}

/// Register an incompatible-type callback — rclcpp's
/// `PublisherEventCallbacks::incompatible_type_callback`.
///
/// # Safety
/// See [`nros_cpp_publisher_set_matched`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_set_incompatible_type(
    storage: *mut c_void,
    cb: nros_cpp_incompatible_type_cb_t,
    user_context: *mut c_void,
) -> nros_cpp_ret_t {
    let cb = cb.map_or(core::ptr::null(), |f| f as *const ());
    unsafe {
        publisher_set_slot(
            storage,
            nros_rmw::EventKind::PublisherIncompatibleType,
            0,
            cb,
            user_context,
        )
    }
}

/// Manually assert this publisher's liveliness.
///
/// Required for entities created with QoS `liveliness_kind =
/// MANUAL_BY_TOPIC` / `MANUAL_BY_NODE`; nothing to assert otherwise, and
/// those answer `OK` on every backend.
///
/// **`NROS_CPP_RET_UNSUPPORTED` under a manual kind on a backend with no
/// per-topic lease** (zenoh-pico, XRCE-DDS, uORB).
/// This doc used to say "Backends without
/// manual-assertion wiring return `OK` (the trait default)", and the mapping
/// below flattened every error to `NROS_CPP_RET_ERROR`, so neither half of
/// the answer reached a C++ caller. cyclonedds performs the assertion for
/// real.
///
/// # Safety
/// `storage` must be a valid publisher storage (initialised by
/// `nros_cpp_publisher_create`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_assert_liveliness(
    storage: *mut c_void,
) -> nros_cpp_ret_t {
    if storage.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let publisher = unsafe { &*(storage as *const CppPublisher) };
    match publisher.handle.assert_liveliness() {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// This publisher's own global identifier — upstream
/// `rmw_get_gid_for_publisher`, `rclcpp::PublisherBase::get_gid`.
///
/// Writes 24 bytes into
/// `out_gid` and touches nothing on any other verdict.
///
/// Upstream returns `const rmw_gid_t &`, which cannot fail. Ours can and must
/// (no exceptions, caller-placed storage), so the value leaves
/// through an out-param and the verdict through the return code.
///
/// * `NROS_CPP_RET_OK` — 24 bytes written
/// * `NROS_CPP_RET_INVALID_ARGUMENT` — NULL argument, or
///   `gid_capacity < 24`
/// * `NROS_CPP_RET_UNSUPPORTED` — this backend has no identity for this
///   publisher. Never an all-zero gid: that is what an unwritten buffer
///   holds, and the two must not read alike.
///
/// # Safety
/// `storage` must be a live publisher storage (initialised by
/// `nros_cpp_publisher_create`); `out_gid` must be writable for
/// `gid_capacity` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_get_gid(
    storage: *const c_void,
    out_gid: *mut u8,
    gid_capacity: usize,
) -> nros_cpp_ret_t {
    if storage.is_null() || out_gid.is_null() || gid_capacity < nros_rmw::PUBLISHER_GID_SIZE {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let publisher = unsafe { &*(storage as *const CppPublisher) };
    match PublisherTrait::get_gid(&publisher.handle) {
        Ok(gid) => {
            unsafe {
                core::ptr::copy_nonoverlapping(gid.as_ptr(), out_gid, nros_rmw::PUBLISHER_GID_SIZE);
            }
            NROS_CPP_RET_OK
        }
        Err(e) => crate::transport_error_to_cpp_ret(e),
    }
}

/// The image's counter for [`nros_cpp_publisher_local_gid`]. `portable_atomic`,
/// never `core::sync::atomic` (issue 2206): a CAS-less target gets the backend
/// its image chooses, and one that chooses none is refused at build time.
static LOCAL_GID_COUNTER: portable_atomic::AtomicU32 = portable_atomic::AtomicU32::new(0);

/// A gid unique within THIS image, for a publisher whose backend reports none
/// ([`nros_cpp_publisher_get_gid`] answered `NROS_CPP_RET_UNSUPPORTED`).
///
/// It is what C++'s upstream-shaped `get_gid()` returns there, so that ported
/// code keying a map on gids keeps two publishers apart. Bytes 0..4 are a
/// creation counter starting at 1 (little-endian) and the rest zero, so it is
/// never the all-zero "not reported" gid. Unique within one image only: two
/// images can mint the same one, so it must never be compared with a gid from
/// the wire. The caller marks it with the `"nros_local"` implementation
/// identifier for that reason.
///
/// * `NROS_CPP_RET_OK` — 24 bytes written
/// * `NROS_CPP_RET_INVALID_ARGUMENT` — NULL `out_gid`, or `gid_capacity < 24`
///
/// # Safety
/// `out_gid` must be writable for `gid_capacity` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_local_gid(
    out_gid: *mut u8,
    gid_capacity: usize,
) -> nros_cpp_ret_t {
    if out_gid.is_null() || gid_capacity < nros_rmw::PUBLISHER_GID_SIZE {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let n = LOCAL_GID_COUNTER.fetch_add(1, portable_atomic::Ordering::Relaxed) + 1;
    let mut gid = [0u8; nros_rmw::PUBLISHER_GID_SIZE];
    gid[..4].copy_from_slice(&n.to_le_bytes());
    // SAFETY: the caller guarantees `out_gid` is writable for `gid_capacity`
    // bytes, checked above to be at least the gid's width.
    unsafe {
        core::ptr::copy_nonoverlapping(gid.as_ptr(), out_gid, nros_rmw::PUBLISHER_GID_SIZE);
    }
    NROS_CPP_RET_OK
}

/// The QoS profile this publisher is ACTUALLY running.
///
/// `rmw_publisher_get_actual_qos`: what the backend GRANTED, which differs
/// from the request whenever the backend serves something else (zenoh clamps
/// history depth to its receive ring; DDS negotiates). A policy the backend
/// cannot report comes back as that enum's `UNKNOWN`, never as the request.
///
/// Read once at create and retained on the handle, so this never re-enters
/// the transport.
///
/// # Safety
/// `storage` must be a live publisher storage (initialised by
/// `nros_cpp_publisher_create`); `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_publisher_get_actual_qos(
    storage: *const c_void,
    out_qos: *mut nros_cpp_qos_t,
) -> nros_cpp_ret_t {
    if storage.is_null() || out_qos.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let publisher = unsafe { &*(storage as *const nros::internals::RmwPublisher) };
    unsafe {
        *out_qos = nros_cpp_qos_t::from_qos_settings(PublisherTrait::actual_qos(publisher));
    }
    NROS_CPP_RET_OK
}
