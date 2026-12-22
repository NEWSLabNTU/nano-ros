//! Service API for nros C API.
//!
//! Services provide request-reply communication patterns.
//! This module implements both service servers and clients.

use core::{
    ffi::{c_char, c_void},
    ptr,
    sync::atomic::AtomicBool,
    task::{RawWaker, RawWakerVTable, Waker},
};

use crate::{
    constants::{MAX_SERVICE_NAME_LEN, MAX_TYPE_HASH_LEN, MAX_TYPE_NAME_LEN},
    error::*,
    executor::rclc_executor_t,
    node::{rcl_node_t, rclc_node_state_t},
    opaque_sizes::{SERVICE_CLIENT_OPAQUE_U64S, SERVICE_SERVER_OPAQUE_U64S},
    publisher::rclc_service_type_t,
    qos::rclc_qos_t,
};
use nros_node::executor::ffi::ExecutorFfi as _;

// ============================================================================
// Waker helper — creates a Waker that sets an AtomicBool
// ============================================================================

/// Create a [`Waker`] whose `wake()` stores `true` into `flag`.
///
/// Used to bridge `transport.register_waker(&Waker)` to the arena
/// entry's `reply_ready` `AtomicBool`. Alloc-free — the returned
/// `Waker` holds the raw `*const AtomicBool` derived from `flag`,
/// not an owned Arc.
///
/// # Safety
///
/// The caller must uphold all three invariants below; the function
/// signature returns an effectively `'static` `Waker` that cannot
/// carry the lifetime, so the borrow checker CANNOT enforce them.
/// Phase 214 audit (G/J review) made the contract explicit.
///
/// 1. **Lifetime**: `flag` and every byte of the pointed-to
///    `AtomicBool` must remain valid for the entire reachable
///    lifetime of the returned `Waker` AND of every `Waker` cloned
///    from it. The vtable does not refcount; the underlying
///    `AtomicBool` must outlive the longest-living clone.
///
/// 2. **Unregister-before-free**: if `flag` lives in a recyclable
///    arena slot, the caller MUST unregister the `Waker` from any
///    holder (e.g. `transport.register_waker(&noop)`) before
///    dropping / repositioning / freeing the slot. The `Waker`'s
///    own `Drop` impl is a no-op and does NOT detach the borrow.
///
/// 3. **Concurrent wake races**: `Waker: Send + Sync`. A transport
///    that delivers wakes from a background thread MAY race with
///    the spin loop. The caller MUST ensure that
///    `transport.register_waker(&noop)` (or equivalent unregister)
///    completes — including draining in-flight clones — before the
///    `AtomicBool`'s storage is invalidated.
///
/// Callsites: today's only callsite at `service.rs::rclc_client_send_request_async`
/// borrows `&entry.reply_ready` where `entry` lives in the executor's
/// service-client arena. The arena is heap-allocated via `core::ptr::write`
/// at session-open and is never resized or recycled until the executor is
/// destroyed; the transport's `register_waker` slot is single-Waker and
/// gets overwritten on each subsequent call. Both contracts above hold by
/// construction.
unsafe fn atomic_bool_waker(flag: &AtomicBool) -> Waker {
    static VTABLE: RawWakerVTable = RawWakerVTable::new(
        // clone: return a new RawWaker pointing to the same flag.
        // NB: no refcount — clones share the borrow per the # Safety
        // invariant 1.
        |data| RawWaker::new(data, &VTABLE),
        // wake: set the flag (by value — consumes the waker)
        |data| unsafe {
            (*(data as *const AtomicBool)).store(true, core::sync::atomic::Ordering::Release);
        },
        // wake_by_ref: set the flag (by reference — waker stays alive)
        |data| unsafe {
            (*(data as *const AtomicBool)).store(true, core::sync::atomic::Ordering::Release);
        },
        // drop: no-op — the flag is borrowed, not owned. Unregister
        // happens via the transport-side `register_waker` overwrite
        // contract (# Safety invariant 2).
        |_data| {},
    );
    let raw = RawWaker::new(flag as *const AtomicBool as *const (), &VTABLE);
    // SAFETY: the vtable is valid; per the function's # Safety contract,
    // the caller asserts `flag` outlives the returned Waker + clones.
    unsafe { Waker::from_raw(raw) }
}

// ============================================================================
// Service Server
// ============================================================================

/// Service server callback function type.
///
/// # Parameters
/// * `request_data` - Pointer to CDR-serialized request data
/// * `request_len` - Length of request data in bytes
/// * `response_data` - Pointer to buffer for CDR-serialized response
/// * `response_capacity` - Capacity of response buffer
/// * `response_len` - Output: actual length of response data written
/// * `context` - User-provided context pointer
///
/// # Returns
/// * `true` if the request was handled successfully
/// * `false` if there was an error handling the request
pub type rclc_service_raw_callback_t = Option<
    unsafe extern "C" fn(
        request_data: *const u8,
        request_len: usize,
        response_data: *mut u8,
        response_capacity: usize,
        response_len: *mut usize,
        context: *mut c_void,
    ) -> bool,
>;

/// Upstream `rmw_request_id_t`: who sent a service request (the
/// client's writer GUID) and the sequence number it assigned.
///
/// Declared in C by `<rclc/detail/request_id.h>` (cbindgen does not emit it);
/// this alias is the same layout, `nros_node::RawRequestId`. All zero when the
/// backend reports no id.
#[allow(non_camel_case_types)]
pub type rmw_request_id_t = nros_node::RawRequestId;

/// A raw service callback that also receives the request's
/// [`rmw_request_id_t`], registered with
/// `rclc_executor_add_service_raw_with_request_id`.
///
/// rclc's `rclc_service_callback_with_request_id_t` is
/// `void (*)(const void *request, rmw_request_id_t *request_id, void *response)`;
/// this is the same three, in that order, in the CDR-byte form every raw
/// callback here takes — with the byte lengths, the context word, and the
/// `bool` that decides whether a reply is sent (see
/// [`rclc_service_raw_callback_t`]).
///
/// # Parameters
/// * `request_data` / `request_len` — the request's CDR bytes.
/// * `request_id` — who sent it; valid for the call only.
/// * `response_data` / `response_capacity` / `response_len` — as for
///   [`rclc_service_raw_callback_t`].
/// * `context` — the pointer given at registration.
pub type rclc_service_raw_callback_with_request_id_t = Option<
    unsafe extern "C" fn(
        request_data: *const u8,
        request_len: usize,
        request_id: *mut rmw_request_id_t,
        response_data: *mut u8,
        response_capacity: usize,
        response_len: *mut usize,
        context: *mut c_void,
    ) -> bool,
>;

/// Service server state
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_service_state_t {
    /// Not initialized
    RCLC_SERVICE_STATE_UNINITIALIZED = 0,
    /// Initialized. For a `rcl_service_t` the server is created later, by
    /// `rclc_executor_add_service_raw`, inside the executor arena. For a
    /// `rclc_polling_service_t` the server is live in the struct's storage.
    RCLC_SERVICE_STATE_INITIALIZED = 1,
    /// Shutdown
    RCLC_SERVICE_STATE_SHUTDOWN = 2,
}

/// A service server the executor dispatches (rclc's `rcl_service_t`).
///
/// The arena entry owns the server,
/// its request and reply buffers, the callback and its context. This struct
/// keeps the arena handle (`_internal`) and the description the
/// registration reads. A server the caller drains itself is a
/// [`rclc_polling_service_t`].
#[repr(C)]
pub struct rcl_service_t {
    /// Current state
    pub state: rclc_service_state_t,
    /// Service name storage
    pub service_name: [u8; MAX_SERVICE_NAME_LEN],
    /// Service name length
    pub service_name_len: usize,
    /// Type name storage
    pub type_name: [u8; MAX_TYPE_NAME_LEN],
    /// Type name length
    pub type_name_len: usize,
    /// Type hash storage
    pub type_hash: [u8; MAX_TYPE_HASH_LEN],
    /// Type hash length
    pub type_hash_len: usize,
    /// Pointer to parent node
    pub node: crate::node::rclc_node_ref_t,
    /// The descriptor this service was created with, kept so
    /// `rclc_executor_add_service` (de)serialises through its codec with
    /// rclc's arguments, as a subscription keeps its own.
    /// Descriptors are generated `static const`s, so the pointer outlives the
    /// service.
    pub type_support: *const rclc_service_type_t,
    /// Service QoS (applied to both request + reply endpoints).
    /// Defaults to the services profile (RELIABLE+VOLATILE+KEEP_LAST(10));
    /// set via `rclc_service_init_with_qos`.
    pub qos: crate::qos::rclc_qos_t,
    /// Scheduling-context slot to bind the service's
    /// executor handle to. `0` = inherit the executor / Node default (no
    /// explicit bind); set via `rclc_service_init_with_options`. When non-zero,
    /// `rclc_executor_add_service_raw` binds the freshly-created handle to
    /// this SC after registration.
    pub options: rcl_service_options_t,
    /// Internal state (arena entry index + executor pointer).
    /// Typed C-ABI handle field (was an opaque blob in earlier versions).
    pub _internal: ServiceServerInternal,
}

impl Default for rcl_service_t {
    fn default() -> Self {
        Self {
            state: rclc_service_state_t::RCLC_SERVICE_STATE_UNINITIALIZED,
            service_name: [0u8; MAX_SERVICE_NAME_LEN],
            service_name_len: 0,
            type_name: [0u8; MAX_TYPE_NAME_LEN],
            type_name_len: 0,
            type_hash: [0u8; MAX_TYPE_HASH_LEN],
            type_hash_len: 0,
            node: crate::node::rclc_node_ref_t::none(),
            type_support: core::ptr::null(),
            qos: crate::qos::rclc_qos_t::default(),
            options: rcl_service_options_t::zeroed(),
            _internal: ServiceServerInternal::new(),
        }
    }
}

#[cfg(feature = "rmw-cffi")]
type RawServer = nros_node::RawServiceServer<
    { crate::config::MESSAGE_BUFFER_SIZE },
    { crate::config::MESSAGE_BUFFER_SIZE },
>;
#[cfg(feature = "rmw-cffi")]
type RawClient = nros_node::RawServiceClient<
    { crate::config::MESSAGE_BUFFER_SIZE },
    { crate::config::MESSAGE_BUFFER_SIZE },
>;

/// A service server the CALLER drains, with no executor.
///
/// The C counterpart of C++'s `nros::PollService<S>`. Nothing dispatches it,
/// so it has no arena slot: `_opaque` holds a `RawServiceServer` from
/// `rclc_polling_service_init` until `rclc_polling_service_fini`.
/// Zero-initialised is UNINITIALIZED. It used to be the
/// ~~`NROS_SERVICE_STATE_POLLING`~~ state of `rcl_service_t`, which made every
/// dispatched server carry this storage unused.
#[repr(C)]
pub struct rclc_polling_service_t {
    /// Current state: UNINITIALIZED, INITIALIZED (server live) or SHUTDOWN.
    pub state: rclc_service_state_t,
    /// The node the server was created on.
    pub node: crate::node::rclc_node_ref_t,
    /// Inline storage for the `RawServiceServer`. Internal: treat as opaque.
    pub _opaque: [u64; SERVICE_SERVER_OPAQUE_U64S],
}

impl Default for rclc_polling_service_t {
    fn default() -> Self {
        Self {
            state: rclc_service_state_t::RCLC_SERVICE_STATE_UNINITIALIZED,
            node: crate::node::rclc_node_ref_t::none(),
            _opaque: [0u64; SERVICE_SERVER_OPAQUE_U64S],
        }
    }
}

impl rclc_polling_service_t {
    /// The live server, or `None` if this service is not INITIALIZED.
    #[cfg(feature = "rmw-cffi")]
    unsafe fn raw(&mut self) -> Option<&mut RawServer> {
        if self.state != rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED {
            return None;
        }
        Some(unsafe { &mut *(self._opaque.as_mut_ptr() as *mut RawServer) })
    }
}

/// Get a zero-initialized polling service server.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_get_zero_initialized_polling_service() -> rclc_polling_service_t {
    rclc_polling_service_t::default()
}

impl rcl_service_t {
    /// Phase 193.4 — the service's QoS as `nros_node` settings.
    pub(crate) fn get_qos_settings(&self) -> nros_rmw::QoSProfile {
        self.qos.to_qos_settings()
    }
}

/// Get a zero-initialized service server.
#[unsafe(no_mangle)]
pub extern "C" fn rcl_get_zero_initialized_service() -> rcl_service_t {
    rcl_service_t::default()
}

/// Initialize a service server with an explicit QoS profile.
///
/// # Parameters
/// * `service` - Pointer to a zero-initialized service
/// * `node` - Pointer to an initialized node
/// * `type_info` - Pointer to service type information
/// * `service_name` - Service name (null-terminated string)
/// * `qos` - QoS for both endpoints, or NULL for the services default
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if any required pointer is NULL
/// * `RCL_RET_NOT_INIT` if node is not initialized
/// * `RCL_RET_ERROR` on initialization failure
///
/// The `callback` and `context` this took between the
/// name and the QoS are gone: the struct stored them only for the (since removed)
/// two-argument ~~`nros_executor_add_service`~~ to read back, while the arena
/// entry kept its own copies. The callback is supplied at registration, by
/// `rclc_executor_add_service_raw` or a generated
/// `<Srv>_executor_add_service`, as rclc supplies it at
/// `rclc_executor_add_service`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_service_init_with_qos(
    service: *mut rcl_service_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
    qos: *const crate::qos::rclc_qos_t,
) -> rcl_ret_t {
    validate_not_null!(service, node, type_info, service_name);

    let service = &mut *service;
    let node_ref = &*node;
    let type_info = &*type_info;

    validate_state!(
        service,
        rclc_service_state_t::RCLC_SERVICE_STATE_UNINITIALIZED,
        RCLC_RET_BAD_SEQUENCE
    );
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    // Copy service name (required — empty rejected)
    service.service_name_len = crate::util::copy_cstr_into(service_name, &mut service.service_name);
    if service.service_name_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    // Copy type name + hash (both optional — null sources leave dst untouched)
    service.type_name_len =
        crate::util::copy_cstr_into(type_info.type_name, &mut service.type_name);
    service.type_hash_len =
        crate::util::copy_cstr_into(type_info.type_hash, &mut service.type_hash);

    service.node = unsafe { crate::node::node_ref_of(node) };
    service.type_support = type_info;
    // Phase 193.4 — default to the services profile; a non-NULL `qos`
    // overrides. (`register_service` reads this at registration time.)
    service.qos = if qos.is_null() {
        crate::qos::rclc_qos_t::default()
    } else {
        *qos
    };

    // Service server creation is deferred to `rclc_executor_add_service_raw`,
    // which creates it inside the executor arena.
    // Initialise the internal state (executor_ptr null until registration).
    service._internal = ServiceServerInternal::new();
    service.state = rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED;

    RCL_RET_OK
}

/// rclc's `rclc_service_init_default`, in rclc's argument order and at rclc's
/// ARITY. The old ~~`nros_service_init`~~ carried `callback`
/// and `context` in positions 5 and 6; the binding site
/// was never mandated (the receive model governs the DISPATCH MODEL, and
/// `executor-owns-no-entity-storage` is defined nowhere), so the callback moves
/// to registration where rclc puts it — `rclc_executor_add_service_raw`.
///
/// The typesupport parameter keeps OUR type for the reason settled on
/// 2026-09-04: a rosidl typesupport's members are its contract, including a
/// `func` dispatcher we do not have.
///
/// The six-argument ~~`nros_service_init`~~ is GONE, and no init entry point takes a callback.
///
/// # Safety
/// All non-NULL pointers must be valid + the node initialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_service_init_default(
    service: *mut rcl_service_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
) -> rcl_ret_t {
    rclc_service_init_with_qos(service, node, type_info, service_name, core::ptr::null())
}

/// rclc-style named service options.
///
/// Sits ALONGSIDE the QoS profile (same convention as
/// `rcl_subscription_options_t`): QoS is passed separately, this struct
/// carries the non-QoS service-creation axes. Plain scalar fields only — safe
/// to stack-allocate, memcpy, and pass across the FFI. Zero-init selects the
/// default behaviour, identical to `rclc_service_init_with_qos`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct rcl_service_options_t {
    /// Scheduling-context slot to bind the service's executor handle to.
    /// `0` = inherit the executor / Node default (no explicit bind). A non-zero
    /// value must be an id previously returned from
    /// `rclc_executor_create_sched_context`; the bind is applied by
    /// `rclc_executor_add_service_raw` once the handle exists.
    pub sched_context: crate::executor::rclc_sched_context_id_t,
    /// Reserved for future use; must be zero. Pads the struct for ABI stability.
    pub _reserved: [u8; 3],
}

impl rcl_service_options_t {
    /// Every field zero, as `Default` gives -- `const`, for the handles'
    /// zero-initialisers (phase-515 C6).
    pub(crate) const fn zeroed() -> Self {
        Self {
            sched_context: 0,
            _reserved: [0; 3],
        }
    }
}

/// rcl's `rcl_service_get_options(service)`: the options the service was
/// initialised with -- all zero when it was initialised without any -- or
/// NULL for a NULL or unusable handle.
///
/// ADOPT-BOUNDED: nano-ros's options carry the scheduling context, not rcl's `qos`,
/// `allocator` or rmw-specific options, so a ported `->qos` does not compile;
/// the handle's QoS is the one it was created with.
///
/// # Safety
/// `service` must be NULL or point to a valid `rcl_service_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_service_get_options(
    service: *const rcl_service_t,
) -> *const rcl_service_options_t {
    if service.is_null() {
        return core::ptr::null();
    }
    let service = &*service;
    if !service.is_usable() {
        return core::ptr::null();
    }
    &service.options
}

/// Get a zero-initialised [`rcl_service_options_t`] (`sched_context = 0`).
#[unsafe(no_mangle)]
pub extern "C" fn rcl_service_get_default_options() -> rcl_service_options_t {
    rcl_service_options_t::default()
}

/// Initialize a service server with custom QoS + named
/// options. Behaves like [`rclc_service_init_with_qos`] except a non-zero
/// `options->sched_context` is stashed on the service so that
/// `rclc_executor_add_service_raw` binds the resulting executor handle to
/// that scheduling context once the handle is known (server creation is
/// deferred to registration, so the handle does not exist at init time).
///
/// # Safety
/// All non-NULL pointers must be valid + the node initialized; `qos` / `options`
/// may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_service_init_with_options(
    service: *mut rcl_service_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
    qos: *const crate::qos::rclc_qos_t,
    options: *const rcl_service_options_t,
) -> rcl_ret_t {
    let ret = rclc_service_init_with_qos(service, node, type_info, service_name, qos);
    if ret != RCL_RET_OK {
        return ret;
    }
    if !options.is_null() {
        (*service).options = *options;
    }
    RCL_RET_OK
}

/// Finalize a service server.
///
/// A server still added to an executor is removed from it first, as
/// `rclc_executor_remove_service` would; its executor must
/// still exist, and one already finalised released the entry itself. This
/// resets the description and the handle.
///
/// # Parameters
/// * `service` - Pointer to an initialized service
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if service is NULL
/// * `RCL_RET_NOT_INIT` if not initialized
/// * `RCLC_RET_REENTRANT` if called from a callback its executor is
///   dispatching (the entry may be the one running); nothing is changed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_service_fini(
    service: *mut rcl_service_t,
    node: *mut crate::node::rcl_node_t,
) -> rcl_ret_t {
    // phase-492 W1.b — rcl's arity: the node the entity was created on.
    // Checked non-NULL only; teardown needs nothing from it (RFC-0089
    // ADOPT-BOUNDED, ledger `c:service_fini`).
    validate_not_null!(service, node);

    let service = &mut *service;
    if service.state != rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED {
        return RCL_RET_NOT_INIT;
    }

    // phase-573 W5b — still added to a live executor: leave it here, the
    // release `rclc_executor_remove_service` performs, so nothing dispatches into
    // this struct after it returns. Refused from a callback, as remove is.
    if service._internal.arena_entry_index >= 0
        && let Some(exec) = crate::executor::fini_executor(
            service._internal.executor_ptr as *mut crate::executor::rclc_executor_t,
        )
        && crate::executor::detach_service(exec, service) == crate::error::RCLC_RET_REENTRANT
    {
        return crate::error::RCLC_RET_REENTRANT;
    }

    service._internal = ServiceServerInternal::new();
    service.node = crate::node::rclc_node_ref_t::none();
    service.state = rclc_service_state_t::RCLC_SERVICE_STATE_SHUTDOWN;

    RCL_RET_OK
}

// ============================================================================
// Phase 122.3.c.4 — Layer-1 primitive entry points (caller polls)
// ============================================================================
//
// L1 path: caller owns scheduling. The transport server is created
// during `rclc_polling_service_init` and stored inline in the
// `rclc_polling_service_t`; caller drains requests via
// `rclc_polling_service_take_request_raw` and replies via
// `rclc_polling_service_send_response_raw`. No executor registration.
// phase-487 W2 made L1 its own TYPE, as W1 did for subscriptions. Used by
// RTIC / embassy / FreeRTOS-task-per-entity patterns and the C/C++
// FFI shims for callers that drive their own poll loops.

/// Initialize an L1 polling-mode service server.
///
/// Creates the underlying RMW server immediately and stores it inline
/// in the service's `_opaque` field. The caller drains received
/// requests via `rclc_polling_service_take_request_raw` and sends replies
/// via `rclc_polling_service_send_response_raw`.
///
/// # Parameters
/// * `service` - Pointer to a zero-initialized service
/// * `node` - Pointer to an initialized node
/// * `type_info` - Pointer to service type information
/// * `service_name` - Service name (null-terminated)
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if any pointer is NULL or name empty
/// * `RCL_RET_NOT_INIT` if node / support not initialized
/// * `RCL_RET_ERROR` if server creation failed
///
/// # Safety
/// All pointers must be valid; `service_name` must be a valid
/// null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_init(
    service: *mut rclc_polling_service_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
) -> rcl_ret_t {
    validate_not_null!(service, node, type_info, service_name);

    let service_mut = &mut *service;
    let node_ref = &*node;
    let type_info_ref = &*type_info;

    validate_state!(
        service_mut,
        rclc_service_state_t::RCLC_SERVICE_STATE_UNINITIALIZED,
        RCLC_RET_BAD_SEQUENCE
    );
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    // Read into locals: the polled struct keeps the server, not the
    // description it was created from (same as W1's subscription).
    let mut name_buf = [0u8; MAX_SERVICE_NAME_LEN];
    let name_len = crate::util::copy_cstr_into(service_name, &mut name_buf);
    if name_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let mut type_buf = [0u8; MAX_TYPE_NAME_LEN];
    let type_len = crate::util::copy_cstr_into(type_info_ref.type_name, &mut type_buf);
    let mut hash_buf = [0u8; MAX_TYPE_HASH_LEN];
    let hash_len = crate::util::copy_cstr_into(type_info_ref.type_hash, &mut hash_buf);
    // Read only by the server creation below, which a no-RMW build omits.
    #[cfg(not(feature = "rmw-cffi"))]
    let _ = (&type_buf, type_len, &hash_buf, hash_len);

    // Resolve the SOURCE service name to its wire name — see
    // `rclc_publisher_init_with_qos`. The callback-mode service reaches this
    // through `rclc_executor_add_service_raw`; the polling one creates here.
    let _resolved_name = {
        let source = core::str::from_utf8_unchecked(&name_buf[..name_len]);
        match crate::node::resolve_entity_name_on_node(node_ref, source) {
            Some(r) => r,
            None => return RCL_RET_INVALID_ARGUMENT,
        }
    };

    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::{ServiceInfo, Session};

        // Phase 156 Sub-bug D — multi-Session dispatch (see
        // `rclc_publisher_init_default`).
        let (mut session, domain_id) = match crate::node::resolve_session_and_domain(node_ref) {
            Some(t) => t,
            None => return RCL_RET_NOT_INIT,
        };

        let type_str = core::str::from_utf8_unchecked(&type_buf[..type_len]);
        let type_hash_str = core::str::from_utf8_unchecked(&hash_buf[..hash_len]);
        let node_name_str = core::str::from_utf8_unchecked(&node_ref.name[..node_ref.name_len]);
        let namespace_str =
            core::str::from_utf8_unchecked(&node_ref.namespace[..node_ref.namespace_len]);

        // RESOLVED name on the wire.
        let info = ServiceInfo::new(_resolved_name.as_str(), type_str, type_hash_str)
            .with_domain(domain_id)
            .with_node_name(node_name_str)
            .with_namespace(namespace_str)
            // The name as written, for a recording backend; the wire name is
            // the resolved one.
            .with_source_name(core::str::from_utf8_unchecked(&name_buf[..name_len]));

        match session.create_service(&info, nros_node::QoSProfile::services_default()) {
            Ok(handle) => {
                core::ptr::write(
                    service_mut._opaque.as_mut_ptr() as *mut RawServer,
                    RawServer::new(handle),
                );
            }
            // Issue 2304 -- say which service server and why, not a bare ERROR.
            Err(e) => {
                return crate::support::report_transport_refusal(
                    "rclc_polling_service_init",
                    format_args!("service server {} ({})", info.name, info.type_name),
                    e,
                );
            }
        }
    }

    service_mut.node = unsafe { crate::node::node_ref_of(node) };
    service_mut.state = rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED;
    RCL_RET_OK
}

/// Finalize a polled service server: drops the inline server, which closes
/// the RMW entity.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if `service` is NULL
/// * `RCL_RET_NOT_INIT` if it is not initialised
/// * `RCLC_RET_STALE_NODE` if its node has already been finalised — the
///   teardown order was wrong, and nothing is dropped
///
/// # Safety
/// `service` must be a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_fini(
    service: *mut rclc_polling_service_t,
) -> rcl_ret_t {
    validate_not_null!(service);
    let service = &mut *service;
    if service.state != rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED {
        return RCL_RET_NOT_INIT;
    }
    if service.node.is_bound() && !crate::node::node_ref_is_live(service.node) {
        return crate::error::RCLC_RET_STALE_NODE;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        core::ptr::drop_in_place(service._opaque.as_mut_ptr() as *mut RawServer);
        service._opaque = [0u64; SERVICE_SERVER_OPAQUE_U64S];
    }
    service.node = crate::node::rclc_node_ref_t::none();
    service.state = rclc_service_state_t::RCLC_SERVICE_STATE_SHUTDOWN;
    RCL_RET_OK
}

/// C-ABI wake-state slot. Caller declares one
/// per (entity, channel) pair next to the entity, passes a pointer
/// to it into the matching `nros_*_set_wake_callback` and keeps it
/// alive at the same address for as long as the entity is in
/// initialized. Two `uint64_t` slots are enough to hold the
/// `(fn_ptr, ctx)` pair plus 8-byte alignment.
#[repr(C)]
#[derive(Default)]
pub struct rclc_wake_state_t {
    pub _opaque: [u64; 2],
}

/// Zero-initialise a wake-state slot.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_wake_state_get_zero_initialized() -> rclc_wake_state_t {
    rclc_wake_state_t::default()
}

/// Register a C wake callback on an L1
/// polling-mode service server. `state` must point to a
/// `rclc_wake_state_t` allocated by the caller; it must outlive
/// the service (typically declared inline next to the
/// `rclc_polling_service_t`) and must not move after this call.
/// Pass `cb = NULL` to disable. The backend wakes the callback
/// when a new request arrives.
///
/// Returns `RCL_RET_UNSUPPORTED` when the backend cannot name the entity
/// whose data arrived (uORB, a poll-only link) — it has no
/// per-entity new-data slot, so the callback would never fire.
///
/// # Safety
/// All pointers valid; `state` storage stable for the entity's
/// lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_set_wake_callback(
    service: *mut rclc_polling_service_t,
    state: *mut rclc_wake_state_t,
    cb: Option<unsafe extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
) -> rcl_ret_t {
    if service.is_null() || state.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let service_mut = &mut *service;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = service_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let state_ptr = state as *mut nros_node::c_waker::CWakeState;
        // Re-initialise via volatile write — caller may pass a
        // zero-initialised state (first call) or a state already
        // holding an older callback (re-registration). Either way,
        // overwriting both fields is safe before the new Waker is
        // built.
        core::ptr::write(
            state_ptr,
            nros_node::c_waker::CWakeState { fn_ptr: cb, ctx },
        );
        let waker = nros_node::c_waker::make_waker(state_ptr);
        // Issue 1940 — a backend with no per-entity wake says so; `OK` here
        // would promise a callback that never fires.
        if raw.register_waker(&waker) {
            RCL_RET_OK
        } else {
            RCL_RET_UNSUPPORTED
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (service_mut, state, cb, ctx);
        RCL_RET_NOT_INIT
    }
}

/// Register a C wake callback on an L1
/// polling-mode service client. Wakes when a reply lands. See
/// `rclc_polling_service_set_wake_callback` for the lifetime contract
/// and the `RCL_RET_UNSUPPORTED` return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_set_wake_callback(
    client: *mut rclc_polling_client_t,
    state: *mut rclc_wake_state_t,
    cb: Option<unsafe extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
) -> rcl_ret_t {
    if client.is_null() || state.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let client_mut = &mut *client;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = client_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let state_ptr = state as *mut nros_node::c_waker::CWakeState;
        core::ptr::write(
            state_ptr,
            nros_node::c_waker::CWakeState { fn_ptr: cb, ctx },
        );
        let waker = nros_node::c_waker::make_waker(state_ptr);
        // Issue 1940 — a backend with no per-entity wake says so; `OK` here
        // would promise a callback that never fires.
        if raw.register_waker(&waker) {
            RCL_RET_OK
        } else {
            RCL_RET_UNSUPPORTED
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client_mut, state, cb, ctx);
        RCL_RET_NOT_INIT
    }
}

/// Non-blocking poll for a pending request on an L1
/// polling-mode service. Writes the request bytes into the caller's
/// `buf` and the matching `sequence_number` (required for reply).
///
/// # Returns
/// * `>= 0` — number of bytes written to `buf` (0 = no request)
/// * `RCLC_RET_TRY_AGAIN` if a request IS pending but every reply slot is
///   held by a request not yet answered — send a response, then take again
///   (distinct from the `0` that means nothing is pending)
/// * `RCL_RET_INVALID_ARGUMENT` if pointers / state wrong
/// * `RCL_RET_ERROR` on transport failure
///
/// # Safety
/// `service` must be an initialized polling service. `buf` writable for `buf_len`
/// bytes. `sequence_number` writable for `i64`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_take_request_raw(
    service: *mut rclc_polling_service_t,
    buf: *mut u8,
    buf_len: usize,
    sequence_number: *mut i64,
) -> i32 {
    if service.is_null() || (buf.is_null() && buf_len != 0) || sequence_number.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let service_mut = &mut *service;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = service_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        match raw.take_request_raw() {
            Ok(Some((len, seq))) => {
                let copy_len = len.min(buf_len);
                core::ptr::copy_nonoverlapping(raw.req_buffer().as_ptr(), buf, copy_len);
                *sequence_number = seq;
                copy_len as i32
            }
            Ok(None) => 0,
            // issue 1088 — "pending, but every reply slot is held" is
            // `RCLC_RET_TRY_AGAIN`, not the generic `RCL_RET_ERROR` and not
            // the `0` that means nothing is pending.
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::WouldBlock)) => {
                RCLC_RET_TRY_AGAIN
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (service_mut, buf, buf_len, sequence_number);
        RCL_RET_NOT_INIT
    }
}

/// Send a reply on an L1 polling-mode service.
///
/// `sequence_number` must equal the value returned by the most recent
/// `rclc_polling_service_take_request_raw` for the request being replied
/// to.
///
/// # Safety
/// `service` must be an initialized polling service. `data` readable for `len`
/// bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_send_response_raw(
    service: *mut rclc_polling_service_t,
    sequence_number: i64,
    data: *const u8,
    len: usize,
) -> rcl_ret_t {
    if service.is_null() || (data.is_null() && len != 0) {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let service_mut = &mut *service;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = service_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let slice = core::slice::from_raw_parts(data, len);
        match raw.send_response_raw(sequence_number, slice) {
            Ok(()) => RCL_RET_OK,
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (service_mut, sequence_number, data, len);
        RCL_RET_NOT_INIT
    }
}

// ============================================================================
// Typed service / client path — the reporting half (phase-417 W5.e)
// ============================================================================
//
// The generated `<Srv>_service_handle_request` / `<Srv>_client_handle_response`
// trampolines in `packs/c/service.h.jinja` are `static inline` glue over the
// per-type `_deserialize` / `_serialize` the same pack emits. Everything a
// trampoline needs is in `<rclc/types.h>` EXCEPT one thing: a way to be LOUD.
//
// RFC-0089 requires a deserialise failure or an oversized payload to be loud
// rather than a silent truncation, and the executor's own dispatch cannot
// supply that — `srv_raw_try_process`
// (`nros-node/src/executor/arena.rs:2559`) reads the callback's `false` as
// "send nothing" and returns `Ok(true)`, so a refusal is indistinguishable
// from a reply that has not arrived yet. The peer eventually times out with
// no statement of why.
//
// So the diagnostic lands HERE, in Rust, for the reason RFC-0089 §"Who
// implements an adopted name" gives: the logger is Rust's, and a second
// formatting path in a generated header would be a second implementation.
// Pulling `<rclc/log.h>` into every generated service header is not an option
// either — it includes `<stdio.h>`, and these headers are freestanding.
//
// The generated glue therefore calls ONE exported symbol with an error code
// and the type's own name, and this function turns that into an `ERROR`
// record on the same sink chain every other C log record uses.

/// Typed glue succeeded.
pub const RCLC_SERVICE_TYPED_OK: i32 = 0;
/// `<Req>_deserialize` rejected the request bytes — the request was malformed,
/// truncated, or encoded by a peer whose schema disagrees. No reply is sent.
pub const RCLC_SERVICE_TYPED_ERR_REQUEST_DESERIALIZE: i32 = -1;
/// `<Resp>_serialize` did not fit the executor's reply buffer. No reply is
/// sent — a truncated CDR payload is a wrong answer, not a partial one.
pub const RCLC_SERVICE_TYPED_ERR_RESPONSE_SERIALIZE: i32 = -2;
/// `<Req>_serialize` did not fit the scratch buffer the caller supplied to
/// `<Srv>_client_send_request`. Nothing is sent.
pub const RCLC_SERVICE_TYPED_ERR_REQUEST_SERIALIZE: i32 = -3;
/// `<Resp>_deserialize` rejected the reply bytes. The response struct is left
/// zero-initialised rather than half-filled.
pub const RCLC_SERVICE_TYPED_ERR_RESPONSE_DESERIALIZE: i32 = -4;
/// The handler struct reached the trampoline with no user callback installed —
/// `<Srv>_service_handler_init` was skipped or the struct was re-zeroed.
pub const RCLC_SERVICE_TYPED_ERR_NO_CALLBACK: i32 = -5;

/// Append as much of `s` as fits, silently stopping at the end of `buf`.
///
/// Truncating a DIAGNOSTIC is not the truncation RFC-0089 forbids: the
/// payload is refused either way, and this only bounds how much of the type
/// name the message can carry.
fn append_bytes(buf: &mut [u8], n: &mut usize, s: &[u8]) {
    let room = buf.len().saturating_sub(*n);
    let take = if s.len() < room { s.len() } else { room };
    buf[*n..*n + take].copy_from_slice(&s[..take]);
    *n += take;
}

/// Borrow a NUL-terminated C string as bytes, bounded so a missing NUL cannot
/// walk off the end.
///
/// # Safety
/// `ptr` is NULL or points to at least one readable byte, NUL-terminated
/// within `max` bytes or not at all.
unsafe fn bounded_cstr(ptr: *const c_char, max: usize) -> &'static [u8] {
    if ptr.is_null() {
        return b"<unknown>";
    }
    let mut len = 0usize;
    while len < max && *ptr.add(len) != 0 {
        len += 1;
    }
    // `c_char` is `i8` on x86_64/aarch64-linux and `u8` on some targets, so the
    // pointer must be re-cast rather than assumed: `from_raw_parts::<u8>` on a
    // `*const c_char` compiles on exactly one of them.
    core::slice::from_raw_parts(ptr.cast::<u8>(), len)
}

/// Report a typed service/client glue failure as an `ERROR` log record.
///
/// Called by the generated `static inline` trampolines. `error` is one of the
/// `RCLC_SERVICE_TYPED_ERR_*` codes above; `type_name` is the service type's
/// own `<Srv>_get_type_name()`, so the record names the type without the
/// generated header having to duplicate any string.
///
/// Deliberately returns nothing and cannot fail: it is the loudness path, and
/// a loudness path that itself has an error channel just moves the silence.
///
/// # Safety
/// `type_name` is NULL or a NUL-terminated string readable for its length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_service_typed_report_error(error: i32, type_name: *const c_char) {
    let reason: &[u8] = match error {
        RCLC_SERVICE_TYPED_ERR_REQUEST_DESERIALIZE => {
            b"request CDR did not decode; no reply sent" as &[u8]
        }
        RCLC_SERVICE_TYPED_ERR_RESPONSE_SERIALIZE => {
            b"response did not fit the reply buffer; no reply sent" as &[u8]
        }
        RCLC_SERVICE_TYPED_ERR_REQUEST_SERIALIZE => {
            b"request did not fit the caller's scratch buffer; nothing sent" as &[u8]
        }
        RCLC_SERVICE_TYPED_ERR_RESPONSE_DESERIALIZE => {
            b"response CDR did not decode; response left zeroed" as &[u8]
        }
        RCLC_SERVICE_TYPED_ERR_NO_CALLBACK => {
            b"no typed callback installed on the handler" as &[u8]
        }
        _ => b"unknown typed service failure" as &[u8],
    };

    let mut buf = [0u8; 256];
    let mut n = 0usize;
    append_bytes(&mut buf, &mut n, b"typed service glue refused a payload: ");
    append_bytes(&mut buf, &mut n, reason);
    append_bytes(&mut buf, &mut n, b" (type=");
    append_bytes(&mut buf, &mut n, bounded_cstr(type_name, 128));
    append_bytes(&mut buf, &mut n, b")");

    crate::log::rclc_log_emit_at(
        crate::log::rclc_log_default_logger(),
        crate::log::rcl_log_severity_t::RCLC_LOG_SEVERITY_ERROR,
        buf.as_ptr() as *const c_char,
        n,
        c"<nros-c typed service>".as_ptr(),
        0,
    );
}

impl rcl_service_t {
    /// Can this handle be USED? — the one predicate behind both
    /// `rcl_service_is_valid` and `rcl_service_get_service_name`.
    ///
    /// phase-417 stage 3, ledger row `c:service_is_valid`. `rcl_*_is_valid` is
    /// upstream's guard, true for any handle a call can be made on, so the test
    /// is over EVERY live state. A polled server was a second live state of
    /// this struct until phase-487 W2 made it its own type, so `INITIALIZED`
    /// is the whole of "usable" here.
    pub(crate) const fn is_usable(&self) -> bool {
        matches!(
            self.state,
            rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED
        )
    }
}

/// Get the service name.
///
/// # Parameters
/// * `service` - Pointer to a service
///
/// # Returns
/// * Pointer to service name (null-terminated), or NULL if the handle is not
///   usable (see `rcl_service_t::is_usable`) or NULL
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_service_get_service_name(
    service: *const rcl_service_t,
) -> *const c_char {
    if service.is_null() {
        return ptr::null();
    }

    let service = &*service;
    if !service.is_usable() {
        return ptr::null();
    }

    service.service_name.as_ptr() as *const c_char
}

/// Is this service handle usable?
///
/// rcl's `rcl_service_is_valid`, whose contract is "true for any handle that
/// can be used" — the ported idiom is a guard. See
/// `rcl_service_t::is_usable` for which states those are.
///
/// # Parameters
/// * `service` - Pointer to a service
///
/// # Returns
/// * `true` if usable, `false` if finalised, uninitialised or NULL
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_service_is_valid(service: *const rcl_service_t) -> bool {
    if service.is_null() {
        return false;
    }

    (*service).is_usable()
}

// ============================================================================
// Service Server Internal
// ============================================================================

/// Internal state for the service server.
///
/// Lightweight — stores only the arena entry index and the executor
/// pointer where the actual transport handle lives. Mirrors
/// `ServiceClientInternal` and `ActionClientInternal`.
///
/// struct definition directly — no hand-math or `u64s_for::<T>()` probe
/// required.
#[repr(C)]
pub struct ServiceServerInternal {
    /// Arena entry index. -1 means not registered with any executor yet.
    pub arena_entry_index: i32,
    /// Pointer to the outer `rclc_executor_t` that owns the arena entry.
    pub executor_ptr: *mut c_void,
}

impl ServiceServerInternal {
    pub const fn new() -> Self {
        Self {
            arena_entry_index: -1,
            executor_ptr: core::ptr::null_mut(),
        }
    }
}

impl Default for ServiceServerInternal {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Service Client
// ============================================================================

/// Default service-client RPC timeout in milliseconds (Phase 82).
///
/// `rclc_client_call` reads this from `ServiceClientInternal.timeout_ms`,
/// which is initialised to this value by `rclc_client_init_default` and can be
/// changed at any time via `rclc_client_set_timeout`.
///
/// Phase 192.4 — baked from `NROS_SERVICE_TIMEOUT_MS` at build time (default
/// 30000), the same env var and default the zenoh backend uses, so the two
/// RMW paths no longer disagree.
const NROS_DEFAULT_SERVICE_TIMEOUT_MS: u32 = crate::config::SERVICE_DEFAULT_TIMEOUT_MS;

/// Service-client response callback type.
///
/// Invoked by the executor's `spin_some` dispatch when a previously-sent
/// request has its response delivered. The CDR bytes are owned by the
/// arena entry's reply buffer for the duration of the call — copy if you
/// need to keep them.
pub type rclc_response_callback_t =
    Option<unsafe extern "C" fn(response: *const u8, response_len: usize, context: *mut c_void)>;

/// Internal state for the service client.
///
/// Lightweight — stores only the arena entry index and the executor
/// pointer where the actual transport handle lives. Mirrors
/// `ActionClientInternal`.
#[repr(C)]
pub struct ServiceClientInternal {
    /// Arena entry index. -1 means not registered with any executor yet.
    pub arena_entry_index: i32,
    /// Pointer to the executor that owns the arena entry.
    pub executor_ptr: *mut c_void,
    /// Default timeout used by `rclc_client_call`.
    pub timeout_ms: u32,
}

impl ServiceClientInternal {
    pub const fn new() -> Self {
        Self {
            arena_entry_index: -1,
            executor_ptr: ptr::null_mut(),
            timeout_ms: NROS_DEFAULT_SERVICE_TIMEOUT_MS,
        }
    }
}

impl Default for ServiceClientInternal {
    fn default() -> Self {
        Self::new()
    }
}

/// Client state
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_client_state_t {
    /// Not initialized
    RCLC_CLIENT_STATE_UNINITIALIZED = 0,
    /// Initialized — metadata stored, *not yet registered with an executor*.
    RCLC_CLIENT_STATE_INITIALIZED = 1,
    /// Registered with an executor and ready for `send_request_async` / `call`.
    RCLC_CLIENT_STATE_REGISTERED = 2,
    /// Shutdown
    RCLC_CLIENT_STATE_SHUTDOWN = 3,
}

/// A service client the executor dispatches (rclc's `rcl_client_t`).
///
/// The arena entry owns the client,
/// its reply buffer, the response callback and its context. This struct
/// keeps the arena handle (`_internal`, with the `rclc_client_call` timeout)
/// and the description the registration reads. Before W2 the arena entry's
/// callback was a trampoline that read the callback out of THIS struct, a
/// back-reference that made a late reply after `rcl_client_fini` a
/// use-after-free; the entry now holds the user's callback
/// directly. A client the caller drives itself is a
/// [`rclc_polling_client_t`].
#[repr(C)]
pub struct rcl_client_t {
    /// Current state
    pub state: rclc_client_state_t,
    /// Service name storage
    pub service_name: [u8; MAX_SERVICE_NAME_LEN],
    /// Service name length
    pub service_name_len: usize,
    /// Type name storage
    pub type_name: [u8; MAX_TYPE_NAME_LEN],
    /// Type name length
    pub type_name_len: usize,
    /// Type hash storage
    pub type_hash: [u8; MAX_TYPE_HASH_LEN],
    /// Type hash length
    pub type_hash_len: usize,
    /// Pointer to parent node
    pub node: crate::node::rclc_node_ref_t,
    /// The descriptor this client was created with, kept so
    /// `rclc_executor_add_client` (de)serialises through its codec with
    /// rclc's arguments, as a subscription keeps its own.
    /// Descriptors are generated `static const`s, so the pointer outlives the
    /// client.
    pub type_support: *const rclc_service_type_t,
    /// Service-client QoS (applied to both request + reply
    /// endpoints). Defaults to the services profile
    /// (RELIABLE+VOLATILE+KEEP_LAST(10)); set via `rclc_client_init_with_qos`.
    pub qos: crate::qos::rclc_qos_t,
    /// Scheduling-context slot to bind the client's executor
    /// handle to. `0` = inherit the executor / Node default; set via
    /// `rclc_client_init_with_options`. When non-zero,
    /// `rclc_executor_attach_client` binds the freshly-created handle to this
    /// SC after registration.
    pub options: rcl_client_options_t,
    /// Internal state (arena entry index + executor pointer + timeout).
    /// Typed C-ABI handle field.
    pub _internal: ServiceClientInternal,
}

impl Default for rcl_client_t {
    fn default() -> Self {
        Self {
            state: rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED,
            service_name: [0u8; MAX_SERVICE_NAME_LEN],
            service_name_len: 0,
            type_name: [0u8; MAX_TYPE_NAME_LEN],
            type_name_len: 0,
            type_hash: [0u8; MAX_TYPE_HASH_LEN],
            type_hash_len: 0,
            node: crate::node::rclc_node_ref_t::none(),
            type_support: core::ptr::null(),
            qos: crate::qos::rclc_qos_t::default(),
            options: rcl_client_options_t::zeroed(),
            _internal: ServiceClientInternal::new(),
        }
    }
}

/// A service client the CALLER drives, with no executor.
///
/// The C counterpart of C++'s `nros::PollClient<S>`. `_opaque` holds a
/// `RawServiceClient` from `rclc_polling_client_init` until
/// `rclc_polling_client_fini`. Zero-initialised is UNINITIALIZED. It
/// used to be the ~~`NROS_CLIENT_STATE_POLLING`~~ state of
/// `rcl_client_t`.
#[repr(C)]
pub struct rclc_polling_client_t {
    /// Current state: UNINITIALIZED, INITIALIZED (client live) or SHUTDOWN.
    pub state: rclc_client_state_t,
    /// The node the client was created on.
    pub node: crate::node::rclc_node_ref_t,
    /// Inline storage for the `RawServiceClient`. Internal: treat as opaque.
    pub _opaque: [u64; SERVICE_CLIENT_OPAQUE_U64S],
}

impl Default for rclc_polling_client_t {
    fn default() -> Self {
        Self {
            state: rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED,
            node: crate::node::rclc_node_ref_t::none(),
            _opaque: [0u64; SERVICE_CLIENT_OPAQUE_U64S],
        }
    }
}

impl rclc_polling_client_t {
    /// The live client, or `None` if this client is not INITIALIZED.
    #[cfg(feature = "rmw-cffi")]
    unsafe fn raw(&mut self) -> Option<&mut RawClient> {
        if self.state != rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED {
            return None;
        }
        Some(unsafe { &mut *(self._opaque.as_mut_ptr() as *mut RawClient) })
    }
}

/// Get a zero-initialized polling service client.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_get_zero_initialized_polling_client() -> rclc_polling_client_t {
    rclc_polling_client_t::default()
}

impl rcl_client_t {
    /// Phase 193.4b — the client's QoS as `nros_node` settings.
    pub(crate) fn get_qos_settings(&self) -> nros_rmw::QoSProfile {
        self.qos.to_qos_settings()
    }
}

/// Get a zero-initialized client.
#[unsafe(no_mangle)]
pub extern "C" fn rcl_get_zero_initialized_client() -> rcl_client_t {
    rcl_client_t::default()
}

/// Initialize a service client (metadata-only).
///
/// Stores the service name/type metadata and a `ServiceClientInternal`
/// blob; the actual transport handle (`RmwServiceClient`) is created
/// later by `rclc_executor_attach_client`. This deferred lifecycle matches
/// `rclc_service_init_default` (server side) and the action client.
///
/// rclc's `rclc_client_init_default`, at rclc's arity. The typesupport
/// argument keeps OUR type: `const rclc_service_type_t*` where rclc takes a
/// `const rosidl_service_type_support_t*`, so passing a rosidl typesupport is
/// an incompatible-pointer diagnostic at the call (same reason as
/// `rclc_service_init_default`: a typesupport's members are its contract). The
/// response callback is supplied at registration (`rclc_executor_attach_client*`),
/// as rclc's is at `rclc_executor_add_client`.
///
/// # Parameters
/// * `client` - Pointer to a zero-initialized client
/// * `node` - Pointer to an initialized node
/// * `type_info` - Pointer to service type information
/// * `service_name` - Service name (null-terminated string)
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if any required pointer is NULL
/// * `RCL_RET_NOT_INIT` if node is not initialized
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_init_default(
    client: *mut rcl_client_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
) -> rcl_ret_t {
    validate_not_null!(client, node, type_info, service_name);

    let client = &mut *client;
    let node_ref = &*node;
    let type_info = &*type_info;

    validate_state!(
        client,
        rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED,
        RCLC_RET_BAD_SEQUENCE
    );
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    // Copy service name (required — empty rejected)
    client.service_name_len = crate::util::copy_cstr_into(service_name, &mut client.service_name);
    if client.service_name_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    // Copy type name + hash (both optional — null sources leave dst untouched)
    client.type_name_len = crate::util::copy_cstr_into(type_info.type_name, &mut client.type_name);
    client.type_hash_len = crate::util::copy_cstr_into(type_info.type_hash, &mut client.type_hash);

    client.node = unsafe { crate::node::node_ref_of(node) };
    client.type_support = type_info;

    // Phase 193.4b — default to the services profile; rclc_client_init_with_qos
    // overrides. (`rclc_executor_attach_client` reads this at registration.)
    client.qos = crate::qos::rclc_qos_t::default();

    // Initialise the internal state (executor_ptr null until registration).
    client._internal = ServiceClientInternal::new();

    client.state = rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED;
    RCL_RET_OK
}

/// Initialize a service client with an explicit QoS profile
/// (rclc's `_with_options`; the profile applies to both the request + reply
/// endpoints). `qos` NULL ⇒ the services default. Same as
/// [`rclc_client_init_default`] otherwise.
///
/// # Safety
/// All non-NULL pointers must be valid + the node initialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_init_with_qos(
    client: *mut rcl_client_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
    qos: *const crate::qos::rclc_qos_t,
) -> rcl_ret_t {
    let ret = rclc_client_init_default(client, node, type_info, service_name);
    if ret == RCL_RET_OK && !qos.is_null() {
        (*client).qos = *qos;
    }
    ret
}

/// rclc-style named service-client options (mirrors
/// `rcl_service_options_t`). QoS is passed separately; this carries the
/// non-QoS axes. Zero-init selects the default behaviour.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct rcl_client_options_t {
    /// Scheduling-context slot to bind the client's executor handle to.
    /// `0` = inherit the executor / Node default. A non-zero value must be an id
    /// from `rclc_executor_create_sched_context`; the bind is applied by
    /// `rclc_executor_attach_client` once the handle exists.
    pub sched_context: crate::executor::rclc_sched_context_id_t,
    /// Reserved for future use; must be zero. Pads for ABI stability.
    pub _reserved: [u8; 3],
}

impl rcl_client_options_t {
    /// Every field zero, as `Default` gives -- `const`, for the handles'
    /// zero-initialisers (phase-515 C6).
    pub(crate) const fn zeroed() -> Self {
        Self {
            sched_context: 0,
            _reserved: [0; 3],
        }
    }
}

/// rcl's `rcl_client_get_options(client)`: the options the client was
/// initialised with -- all zero when it was initialised without any -- or
/// NULL for a NULL or unusable handle.
///
/// ADOPT-BOUNDED: nano-ros's options carry the scheduling context, not rcl's `qos`,
/// `allocator` or rmw-specific options, so a ported `->qos` does not compile;
/// the handle's QoS is the one it was created with.
///
/// # Safety
/// `client` must be NULL or point to a valid `rcl_client_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_client_get_options(
    client: *const rcl_client_t,
) -> *const rcl_client_options_t {
    if client.is_null() {
        return core::ptr::null();
    }
    let client = &*client;
    if !client.is_usable() {
        return core::ptr::null();
    }
    &client.options
}

/// Get a zero-initialised [`rcl_client_options_t`] (`sched_context = 0`).
#[unsafe(no_mangle)]
pub extern "C" fn rcl_client_get_default_options() -> rcl_client_options_t {
    rcl_client_options_t::default()
}

/// Initialize a service client with custom QoS + named
/// options. Like [`rclc_client_init_with_qos`] except a non-zero
/// `options->sched_context` is stashed so `rclc_executor_attach_client`
/// binds the resulting executor handle to that scheduling context once known.
///
/// # Safety
/// All non-NULL pointers must be valid + the node initialized; `qos` / `options`
/// may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_init_with_options(
    client: *mut rcl_client_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
    qos: *const crate::qos::rclc_qos_t,
    options: *const rcl_client_options_t,
) -> rcl_ret_t {
    let ret = rclc_client_init_with_qos(client, node, type_info, service_name, qos);
    if ret != RCL_RET_OK {
        return ret;
    }
    if !options.is_null() {
        (*client).options = *options;
    }
    RCL_RET_OK
}

/// Finalize a service client.
///
/// A client still added to an executor is removed from it first, as
/// `rclc_executor_remove_client` would: its entry is
/// released, and a reply still in flight is abandoned. Its executor must still
/// exist; one already finalised released the entry itself.
///
/// # Parameters
/// * `client` - Pointer to an initialized client
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if client is NULL
/// * `RCL_RET_NOT_INIT` if not initialized
/// * `RCLC_RET_REENTRANT` if called from a callback its executor is
///   dispatching (the entry may be the one running); nothing is changed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_client_fini(
    client: *mut rcl_client_t,
    node: *mut crate::node::rcl_node_t,
) -> rcl_ret_t {
    // phase-492 W1.b — rcl's arity: the node the entity was created on.
    // Checked non-NULL only; teardown needs nothing from it (RFC-0089
    // ADOPT-BOUNDED, ledger `c:client_fini`).
    validate_not_null!(client, node);

    let client = &mut *client;

    if client.state == rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED
        || client.state == rclc_client_state_t::RCLC_CLIENT_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }

    // phase-573 W5b — still added to a live executor: leave it here, the
    // release `rclc_executor_remove_client` performs, so nothing dispatches into
    // this struct after it returns. Refused from a callback, as remove is.
    if client._internal.arena_entry_index >= 0
        && let Some(exec) = crate::executor::fini_executor(
            client._internal.executor_ptr as *mut crate::executor::rclc_executor_t,
        )
        && crate::executor::detach_client(exec, client) == crate::error::RCLC_RET_REENTRANT
    {
        return crate::error::RCLC_RET_REENTRANT;
    }

    client._internal = ServiceClientInternal::new();
    client.node = crate::node::rclc_node_ref_t::none();
    client.state = rclc_client_state_t::RCLC_CLIENT_STATE_SHUTDOWN;

    RCL_RET_OK
}

// ============================================================================
// Phase 122.3.c.5 — Layer-1 primitive entry points for service client
// ============================================================================

/// Initialize an L1 polling-mode service client.
///
/// Creates the underlying RMW client immediately and stores it inline
/// in the client's `_opaque` field. The caller drives the
/// request/reply cycle via `rclc_polling_client_send_request_raw` +
/// `rclc_polling_client_take_response_raw`.
///
/// # Parameters
/// * `client` - Pointer to a zero-initialized client
/// * `node` - Pointer to an initialized node
/// * `type_info` - Pointer to service type information
/// * `service_name` - Service name (null-terminated)
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if any pointer is NULL or name empty
/// * `RCL_RET_NOT_INIT` if node / support not initialized
/// * `RCL_RET_ERROR` if client creation failed
///
/// # Safety
/// All pointers must be valid; `service_name` must be a valid
/// null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_init(
    client: *mut rclc_polling_client_t,
    node: *const rcl_node_t,
    type_info: *const rclc_service_type_t,
    service_name: *const c_char,
) -> rcl_ret_t {
    validate_not_null!(client, node, type_info, service_name);

    let client_mut = &mut *client;
    let node_ref = &*node;
    let type_info_ref = &*type_info;

    validate_state!(
        client_mut,
        rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED,
        RCLC_RET_BAD_SEQUENCE
    );
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    // Read into locals: the polled struct keeps the client, not the
    // description it was created from.
    let mut name_buf = [0u8; MAX_SERVICE_NAME_LEN];
    let name_len = crate::util::copy_cstr_into(service_name, &mut name_buf);
    if name_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let mut type_buf = [0u8; MAX_TYPE_NAME_LEN];
    let type_len = crate::util::copy_cstr_into(type_info_ref.type_name, &mut type_buf);
    let mut hash_buf = [0u8; MAX_TYPE_HASH_LEN];
    let hash_len = crate::util::copy_cstr_into(type_info_ref.type_hash, &mut hash_buf);
    // Read only by the client creation below, which a no-RMW build omits.
    #[cfg(not(feature = "rmw-cffi"))]
    let _ = (&type_buf, type_len, &hash_buf, hash_len);

    // Resolve the SOURCE service name to its wire name — see
    // `rclc_publisher_init_with_qos`. A client that resolved differently from
    // the server it calls is the same split one direction over.
    let _resolved_name = {
        let source = core::str::from_utf8_unchecked(&name_buf[..name_len]);
        match crate::node::resolve_entity_name_on_node(node_ref, source) {
            Some(r) => r,
            None => return RCL_RET_INVALID_ARGUMENT,
        }
    };

    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::{ServiceInfo, Session};

        // Phase 156 Sub-bug D — multi-Session dispatch (see
        // `rclc_publisher_init_default`).
        let (mut session, domain_id) = match crate::node::resolve_session_and_domain(node_ref) {
            Some(t) => t,
            None => return RCL_RET_NOT_INIT,
        };

        let type_str = core::str::from_utf8_unchecked(&type_buf[..type_len]);
        let type_hash_str = core::str::from_utf8_unchecked(&hash_buf[..hash_len]);
        let node_name_str = core::str::from_utf8_unchecked(&node_ref.name[..node_ref.name_len]);
        let namespace_str =
            core::str::from_utf8_unchecked(&node_ref.namespace[..node_ref.namespace_len]);

        // RESOLVED name on the wire — see the resolution above.
        let info = ServiceInfo::new(_resolved_name.as_str(), type_str, type_hash_str)
            .with_domain(domain_id)
            .with_node_name(node_name_str)
            .with_namespace(namespace_str)
            // The name as written, for a recording backend; the wire name is
            // the resolved one.
            .with_source_name(core::str::from_utf8_unchecked(&name_buf[..name_len]));

        match session.create_client(&info, nros_node::QoSProfile::services_default()) {
            Ok(handle) => {
                core::ptr::write(
                    client_mut._opaque.as_mut_ptr() as *mut RawClient,
                    RawClient::new(handle),
                );
            }
            // Issue 2304 -- say which service client and why, not a bare ERROR.
            Err(e) => {
                return crate::support::report_transport_refusal(
                    "rclc_polling_client_init",
                    format_args!("service client {} ({})", info.name, info.type_name),
                    e,
                );
            }
        }
    }

    client_mut.node = unsafe { crate::node::node_ref_of(node) };
    client_mut.state = rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED;
    RCL_RET_OK
}

/// Finalize a polled service client: drops the inline client, which closes
/// the RMW entity.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if `client` is NULL
/// * `RCL_RET_NOT_INIT` if it is not initialised
/// * `RCLC_RET_STALE_NODE` if its node has already been finalised
///
/// # Safety
/// `client` must be a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_fini(client: *mut rclc_polling_client_t) -> rcl_ret_t {
    validate_not_null!(client);
    let client = &mut *client;
    if client.state != rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED {
        return RCL_RET_NOT_INIT;
    }
    if client.node.is_bound() && !crate::node::node_ref_is_live(client.node) {
        return crate::error::RCLC_RET_STALE_NODE;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        core::ptr::drop_in_place(client._opaque.as_mut_ptr() as *mut RawClient);
        client._opaque = [0u64; SERVICE_CLIENT_OPAQUE_U64S];
    }
    client.node = crate::node::rclc_node_ref_t::none();
    client.state = rclc_client_state_t::RCLC_CLIENT_STATE_SHUTDOWN;
    RCL_RET_OK
}

/// Send a raw request on an L1 polling-mode client.
/// Non-blocking. Poll for the reply via
/// `rclc_polling_client_take_response_raw`.
///
/// # Safety
/// `client` must be an initialized polling client. `data` readable for `len`
/// bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_send_request_raw(
    client: *mut rclc_polling_client_t,
    data: *const u8,
    len: usize,
) -> rcl_ret_t {
    if client.is_null() || (data.is_null() && len != 0) {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let client_mut = &mut *client;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = client_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let slice = core::slice::from_raw_parts(data, len);
        match raw.send_request_raw(slice) {
            Ok(_seq) => RCL_RET_OK,
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client_mut, data, len);
        RCL_RET_NOT_INIT
    }
}

/// [`rclc_polling_client_send_request_raw`] that also reports the
/// request's SEQUENCE NUMBER, upstream's `rcl_send_request(client, request,
/// &sequence_number)`.
///
/// A polling client keeps no pending table: a caller with more than one
/// request outstanding matches each reply's number
/// ([`rclc_polling_client_take_response_raw_seq`]) against these. On a backend
/// that cannot assign ids the number is `NROS_RMW_SEQUENCE_ID_UNKNOWN`
/// (`INT64_MIN`), and replies cannot be told apart — keep one request in
/// flight there.
///
/// # Returns
/// `RCL_RET_OK` (and `*sequence_number` written), `RCL_RET_INVALID_ARGUMENT`,
/// `RCL_RET_ERROR` on transport failure, `RCL_RET_NOT_INIT` without
/// `rmw-cffi`.
///
/// # Safety
/// `client` must be an initialized polling client; `data` readable for `len`
/// bytes; `sequence_number` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_send_request_raw_seq(
    client: *mut rclc_polling_client_t,
    data: *const u8,
    len: usize,
    sequence_number: *mut i64,
) -> rcl_ret_t {
    if client.is_null() || (data.is_null() && len != 0) || sequence_number.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let client_mut = &mut *client;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = client_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let slice = core::slice::from_raw_parts(data, len);
        match raw.send_request_raw(slice) {
            Ok(seq) => {
                *sequence_number = seq;
                RCL_RET_OK
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client_mut, data, len, sequence_number);
        RCL_RET_NOT_INIT
    }
}

/// Non-blocking poll for a reply on an L1
/// polling-mode client. Writes reply bytes into the caller's `buf`.
///
/// # Returns
/// * `>= 0` — number of bytes written to `buf` (0 = no reply yet)
/// * `RCL_RET_INVALID_ARGUMENT` if pointers / state wrong
/// * `RCL_RET_ERROR` on transport failure
///
/// # Safety
/// `client` must be an initialized polling client. `buf` writable for `buf_len`
/// bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_take_response_raw(
    client: *mut rclc_polling_client_t,
    buf: *mut u8,
    buf_len: usize,
) -> i32 {
    if client.is_null() || (buf.is_null() && buf_len != 0) {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let client_mut = &mut *client;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = client_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        match raw.take_response_raw() {
            // Issue 2009 — this spelling has no out-parameter for the id; a
            // caller with more than one request in flight uses
            // `rclc_polling_client_take_response_raw_seq`.
            Ok(Some((len, _seq))) => {
                let copy_len = len.min(buf_len);
                core::ptr::copy_nonoverlapping(raw.reply_buffer().as_ptr(), buf, copy_len);
                copy_len as i32
            }
            Ok(None) => 0,
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client_mut, buf, buf_len);
        RCL_RET_NOT_INIT
    }
}

/// [`rclc_polling_client_take_response_raw`] that also reports
/// the SEQUENCE NUMBER of the request the reply answers: the number
/// [`rclc_polling_client_send_request_raw_seq`] returned for it. Upstream's
/// `rcl_take_response(client, &request_header, response)`, whose header
/// carries the same number.
///
/// `*sequence_number` is written only when a reply was copied (return `> 0`).
///
/// # Returns
/// Same as [`rclc_polling_client_take_response_raw`].
///
/// # Safety
/// `client` must be an initialized polling client. `buf` writable for
/// `buf_len` bytes; `sequence_number` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_take_response_raw_seq(
    client: *mut rclc_polling_client_t,
    buf: *mut u8,
    buf_len: usize,
    sequence_number: *mut i64,
) -> i32 {
    if client.is_null() || (buf.is_null() && buf_len != 0) || sequence_number.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let client_mut = &mut *client;

    #[cfg(feature = "rmw-cffi")]
    {
        let Some(raw) = client_mut.raw() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        match raw.take_response_raw() {
            Ok(Some((len, seq))) => {
                let copy_len = len.min(buf_len);
                core::ptr::copy_nonoverlapping(raw.reply_buffer().as_ptr(), buf, copy_len);
                *sequence_number = seq;
                copy_len as i32
            }
            Ok(None) => 0,
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client_mut, buf, buf_len, sequence_number);
        RCL_RET_NOT_INIT
    }
}

// ============================================================================
// Service Client async pair + setters (Phase 82)
// ============================================================================

/// The callbacks in a client's arena entry: the plain response callback, issue
/// 2136's request-id one (dispatched in its place when set), and their shared
/// context.
#[derive(Clone, Copy)]
struct ClientEntryCallbacks {
    callback: rclc_response_callback_t,
    request_id_callback: Option<nros_node::RawResponseRequestIdCallback>,
    context: *mut c_void,
}

impl ClientEntryCallbacks {
    /// A plain callback, replacing whatever the entry held (a typed
    /// request-id registration included).
    fn plain(callback: rclc_response_callback_t, context: *mut c_void) -> Self {
        Self {
            callback,
            request_id_callback: None,
            context,
        }
    }
}

/// The callbacks in this client's arena entry, or `None` if the client is not
/// REGISTERED. With `set`, they are replaced first and the NEW ones returned.
///
/// # Safety
/// `client._internal.executor_ptr`, when set, must point to the live
/// `rclc_executor_t` that registered it.
#[cfg(feature = "rmw-cffi")]
unsafe fn client_entry_callback(
    client: &rcl_client_t,
    set: Option<ClientEntryCallbacks>,
) -> Option<ClientEntryCallbacks> {
    if client.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
        return None;
    }
    let internal = &client._internal;
    if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
        return None;
    }
    let exec_t = unsafe { &mut *(internal.executor_ptr as *mut rclc_executor_t) };
    let mut exec = crate::executor::get_executor(exec_t);
    let entry = unsafe { exec.service_client_entry_mut(internal.arena_entry_index as usize) }?;
    if let Some(cbs) = set {
        entry.callback = cbs.callback;
        entry.request_id_callback = cbs.request_id_callback;
        entry.context = cbs.context;
    }
    Some(ClientEntryCallbacks {
        callback: entry.callback,
        request_id_callback: entry.request_id_callback,
        context: entry.context,
    })
}

/// No RMW, no arena entry to read.
#[cfg(not(feature = "rmw-cffi"))]
unsafe fn client_entry_callback(
    client: &rcl_client_t,
    set: Option<ClientEntryCallbacks>,
) -> Option<ClientEntryCallbacks> {
    let _ = (client, set);
    None
}

/// Set the response callback fired by `rclc_executor_spin_some` when an
/// async request has its reply delivered.
///
/// The callback and `context` are written into the client's
/// executor-arena entry, which owns them; the client struct keeps neither.
/// So the client must be ADDED first (`rclc_executor_attach_client`), and a
/// client removed and re-added starts with no callback. Before W2 the setter
/// wrote the struct and the arena dispatched through a trampoline that read
/// it back, which is the back-reference executor-owned storage removes.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if `client` is NULL
/// * `RCL_RET_NOT_INIT` if the client is not added to an executor
///
/// # Safety
/// `client` must be a valid pointer; `context` is passed through untouched.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_set_response_callback(
    client: *mut rcl_client_t,
    callback: rclc_response_callback_t,
    context: *mut c_void,
) -> rcl_ret_t {
    validate_not_null!(client);

    #[cfg(feature = "rmw-cffi")]
    {
        match client_entry_callback(
            &*client,
            Some(ClientEntryCallbacks::plain(callback, context)),
        ) {
            Some(_) => RCL_RET_OK,
            None => RCL_RET_NOT_INIT,
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (callback, context);
        RCL_RET_NOT_INIT
    }
}

/// Set the default timeout used by `rclc_client_call`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_set_timeout(
    client: *mut rcl_client_t,
    timeout_ms: u32,
) -> rcl_ret_t {
    validate_not_null!(client);
    let client = &mut *client;
    client._internal.timeout_ms = timeout_ms;
    RCL_RET_OK
}

/// Synchronous, graph-aware "is the matching server up?"
/// probe. Unlike [`rclc_client_wait_for_service`] this never spins the
/// executor: it asks the active RMW backend whether at least one
/// matching server has been observed on the RMW graph and returns
/// immediately.
///
/// `out` receives `1` if a server is visible, `0` if none is yet,
/// `-1` if the backend cannot answer (e.g. XRCE without participant
/// enumeration). Callers that want the same answer rounded to a
/// hard yes/no should treat `-1` as "unknown — assume yes" or use
/// [`rclc_client_wait_for_service`] instead.
///
/// Superseded by [`rcl_service_server_is_available`], rcl's
/// name and shape, whose `RCL_RET_UNSUPPORTED` is this function's `-1`; kept
/// one release.
///
/// # Returns
/// * `RCL_RET_OK` — `*out` was written (`0`, `1`, or `-1`).
/// * `RCL_RET_INVALID_ARGUMENT` — `client` or `out` is null.
/// * `RCL_RET_NOT_INIT` — client not registered with an executor.
/// * `RCL_RET_ERROR` — transport-level failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_server_available(
    client: *mut rcl_client_t,
    out: *mut i32,
) -> rcl_ret_t {
    validate_not_null!(client);
    if out.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::ClientTrait;

        let client_ref = &mut *client;
        if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
            return RCL_RET_NOT_INIT;
        }
        let internal = &mut client_ref._internal;
        if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
            return RCL_RET_NOT_INIT;
        }
        let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
        let mut exec = crate::executor::get_executor(exec_t);
        let entry = match exec.service_client_entry_mut(internal.arena_entry_index as usize) {
            Some(e) => e,
            None => return RCL_RET_NOT_INIT,
        };
        match entry.handle.service_is_ready() {
            Ok(true) => {
                *out = 1;
                RCL_RET_OK
            }
            Ok(false) => {
                *out = 0;
                RCL_RET_OK
            }
            Err(_) => {
                // Backend can't answer (Unsupported). Surface a sentinel
                // so callers can distinguish "no" (0) from "don't know"
                // (-1) without losing the OK status.
                *out = -1;
                RCL_RET_OK
            }
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = client;
        *out = -1;
        RCL_RET_OK
    }
}

/// Block until a matching service server is discoverable, or `timeout_ms`
/// elapses. Mirrors `rclcpp::ClientBase::wait_for_service` and the
/// the underlying `Client::wait_for_service`.
///
/// The client must already have been registered with the executor via
/// `rclc_executor_attach_client`. A spin on `rclc_client_service_is_ready`'s
/// query: the executor is spun cooperatively between checks, and each check
/// is a synchronous read of the discovery state the backend maintains (on
/// zenoh, the matched-server set fed by liveliness PUT/DELETE).
/// Nothing is latched.
///
/// # Returns
/// * `RCL_RET_OK` — server is visible (proceed with `rclc_client_call`).
/// * `RCL_RET_TIMEOUT` — `timeout_ms` elapsed without seeing a token.
/// * `RCL_RET_UNSUPPORTED` — the backend cannot know (XRCE), returned at
///   once: an earlier version made such a backend wait out the budget and report
///   TIMEOUT, which every client read as "no server". A caller
///   that may send blind proceeds; the call's own timeout is the probe.
/// * `RCL_RET_NOT_INIT` — client not registered with an executor.
/// * `RCL_RET_ERROR` — transport-level failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_wait_for_service(
    client: *mut rcl_client_t,
    timeout_ms: u32,
) -> rcl_ret_t {
    validate_not_null!(client);

    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::ClientTrait;

        let client_ref = &mut *client;
        if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
            return RCL_RET_NOT_INIT;
        }
        let internal = &mut client_ref._internal;
        if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
            return RCL_RET_NOT_INIT;
        }

        let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
        if let Err(ret) = unsafe { crate::executor::refuse_in_dispatch(exec_t) } {
            return ret;
        }
        let executor = exec_t as *mut rclc_executor_t;

        // phase-428 W13 — spin, then ask again. `Ok(true)` only means visible
        // (issue 1008); a backend that cannot answer returns at once (issue
        // 1686) — `ServerVisibility` is the one classification.
        let start_ns = crate::platform::get_time_ns();
        let timeout_ns: u64 = (timeout_ms as u64).saturating_mul(1_000_000);
        loop {
            {
                let mut exec = crate::executor::get_executor(exec_t);
                let entry = match exec.service_client_entry_mut(internal.arena_entry_index as usize)
                {
                    Some(e) => e,
                    None => return RCL_RET_NOT_INIT,
                };
                match nros_node::executor::ServerVisibility::of(entry.handle.service_is_ready()) {
                    nros_node::executor::ServerVisibility::Visible => return RCL_RET_OK,
                    nros_node::executor::ServerVisibility::Unknowable => {
                        return RCL_RET_UNSUPPORTED;
                    }
                    nros_node::executor::ServerVisibility::NotYet => {}
                }
            }
            let elapsed_ns = crate::platform::get_time_ns().saturating_sub(start_ns);
            if elapsed_ns >= timeout_ns {
                return RCL_RET_TIMEOUT;
            }
            crate::executor::rclc_executor_spin_some(executor, 10_000_000);
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client, timeout_ms);
        RCL_RET_OK
    }
}

/// rcl's `rcl_service_server_is_available(node, client, is_available)`,
/// argument for argument.
///
/// Writes whether at least one matching service server is visible on the RMW
/// graph, without spinning. ADOPT-BOUNDED: a backend that cannot answer
/// (XRCE without participant enumeration) returns `RCL_RET_UNSUPPORTED` and
/// leaves `*is_available` untouched, where rcl always answers. `node` is
/// checked and otherwise unused: the client reaches its session directly
/// (`rmw_vtable.h`'s declared deviation for this slot).
///
/// This is the name to use. `rclc_client_server_available` (a tri-state
/// `int32_t`) and the bare-`bool` `rclc_client_service_is_ready` predate it and
/// stay one release.
///
/// # Returns
/// * `RCL_RET_OK` -- `*is_available` was written.
/// * `RCL_RET_INVALID_ARGUMENT` -- `node`, `client` or `is_available` is NULL.
/// * `RCL_RET_NOT_INIT` -- the client is not registered with an executor.
/// * `RCL_RET_UNSUPPORTED` -- the backend cannot tell.
///
/// # Safety
/// `node` and `client` must be valid objects; `is_available` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_service_server_is_available(
    node: *const crate::node::rcl_node_t,
    client: *const rcl_client_t,
    is_available: *mut bool,
) -> rcl_ret_t {
    if node.is_null() || client.is_null() || is_available.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::ClientTrait;
        let client_ref = unsafe { &*client };
        if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
            return RCL_RET_NOT_INIT;
        }
        let internal = &client_ref._internal;
        if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
            return RCL_RET_NOT_INIT;
        }
        let exec_t = unsafe { &mut *(internal.executor_ptr as *mut rclc_executor_t) };
        let mut exec = crate::executor::get_executor(exec_t);
        let Some(entry) = exec.service_client_entry_mut(internal.arena_entry_index as usize) else {
            return RCL_RET_NOT_INIT;
        };
        match entry.handle.service_is_ready() {
            Ok(ready) => {
                unsafe { *is_available = ready };
                RCL_RET_OK
            }
            Err(_) => RCL_RET_UNSUPPORTED,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        RCL_RET_UNSUPPORTED
    }
}

/// Non-blocking snapshot of whether a matching service server is
/// currently visible. Mirrors `rclcpp::ClientBase::service_is_ready`
/// and rcl's `rcl_service_server_is_available`.
///
/// Superseded by [`rcl_service_server_is_available`], rcl's
/// name and shape; kept one release. Returns `false` when
/// the client isn't registered with an executor or the backend lacks
/// liveliness discovery (in which case use `rclc_client_wait_for_service`
/// instead, which handles those cases conservatively).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_service_is_ready(client: *const rcl_client_t) -> bool {
    if client.is_null() {
        return false;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::ClientTrait;

        let client_ref = &*client;
        if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
            return false;
        }
        let internal = &client_ref._internal;
        if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
            return false;
        }
        let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
        let mut exec = crate::executor::get_executor(exec_t);
        match exec.service_client_entry_mut(internal.arena_entry_index as usize) {
            // issue 1008 — a backend that cannot answer reports NOT ready.
            Some(entry) => matches!(entry.handle.service_is_ready(), Ok(true)),
            None => false,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = client;
        true
    }
}

/// Send a service request asynchronously.
///
/// Non-blocking. The reply is delivered via the registered
/// ~~`response_callback`~~ during `rclc_executor_spin_some`. The user must
/// have previously registered the client with `rclc_executor_attach_client`.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_NOT_INIT` if the client is not registered with an executor
/// * `RCLC_RET_BAD_SEQUENCE` if a previous request is still pending
/// * `RCL_RET_ERROR` on transport failure
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_send_request_async(
    client: *mut rcl_client_t,
    request_data: *const u8,
    request_len: usize,
) -> rcl_ret_t {
    validate_not_null!(client, request_data);
    send_request_async_inner(client, request_data, request_len, false)
}

/// The body of [`rclc_client_send_request_async`]. `resend` is
/// `rclc_client_call`'s discovery-race retry of the SAME logical call: it skips
/// the one-call-in-flight gate (the call is still in flight — that is the
/// point) and records its id as another generation of that call, so a reply to
/// ANY generation completes it (issue 2009).
unsafe fn send_request_async_inner(
    client: *mut rcl_client_t,
    request_data: *const u8,
    request_len: usize,
    resend: bool,
) -> rcl_ret_t {
    #[cfg(feature = "rmw-cffi")]
    {
        use nros_node::ClientTrait;

        let client_ref = &mut *client;
        if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
            return RCL_RET_NOT_INIT;
        }

        let internal = &mut client_ref._internal;
        if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
            return RCL_RET_NOT_INIT;
        }

        let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
        let mut exec = crate::executor::get_executor(exec_t);
        let entry = match exec.service_client_entry_mut(internal.arena_entry_index as usize) {
            Some(e) => e,
            None => return RCL_RET_NOT_INIT,
        };
        if entry.pending && !resend {
            return RCLC_RET_BAD_SEQUENCE;
        }

        let request = core::slice::from_raw_parts(request_data, request_len);
        // Clear the ready flag before sending so we don't pick up a
        // stale wake from a previous request.
        entry
            .reply_ready
            .store(false, core::sync::atomic::Ordering::Release);
        match entry.handle.send_request_raw(request) {
            Ok(seq) => {
                // Issue 2009 — the reply is taken only if it names this id (or
                // another generation of this same call). A late reply to an
                // EARLIER call is dropped instead of answering this one.
                entry.record_send(seq, resend);
                entry.pending = true;
                // Register a waker that sets reply_ready when the
                // transport delivers the reply. This replaces blind
                // polling of get_check on every spin tick.
                //
                // SAFETY (Phase 214.J.1 audit): `atomic_bool_waker`
                // requires that `&entry.reply_ready` outlives every
                // reachable clone of the returned Waker. `entry`
                // lives in the executor's service-client arena, which
                // is heap-allocated at session-open and only freed
                // when the executor is destroyed; the transport's
                // single-Waker slot is overwritten on each subsequent
                // `register_waker(...)`, bounding the clone lifetime
                // to the next call. Both # Safety invariants hold.
                let waker = unsafe { atomic_bool_waker(&entry.reply_ready) };
                entry.handle.register_waker(&waker);
                RCL_RET_OK
            }
            Err(_) => RCL_RET_ERROR,
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client, request_data, request_len, resend);
        RCL_RET_ERROR
    }
}

/// Poll for the reply to the most recently sent async request.
///
/// # Returns
/// * `RCL_RET_OK` if the reply was filled into `response_data`
/// * `RCLC_RET_TRY_AGAIN` if no reply yet (caller should spin and retry)
/// * `RCL_RET_NOT_INIT` if the client isn't registered or has no pending request
/// * `RCL_RET_ERROR` on transport failure
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_take_response(
    client: *mut rcl_client_t,
    response_data: *mut u8,
    response_capacity: usize,
    response_len: *mut usize,
) -> rcl_ret_t {
    validate_not_null!(client, response_data, response_len);

    #[cfg(feature = "rmw-cffi")]
    {
        let client_ref = &mut *client;
        if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
            return RCL_RET_NOT_INIT;
        }

        let internal = &mut client_ref._internal;
        if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
            return RCL_RET_NOT_INIT;
        }

        let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
        let mut exec = crate::executor::get_executor(exec_t);
        let entry = match exec.service_client_entry_mut(internal.arena_entry_index as usize) {
            Some(e) => e,
            None => return RCL_RET_NOT_INIT,
        };
        if !entry.pending {
            return RCL_RET_NOT_INIT;
        }

        let buf = core::slice::from_raw_parts_mut(response_data, response_capacity);
        // Issue 2009 — only the reply to the call in flight; a late reply to
        // an earlier (timed-out) call is dropped on the way.
        match entry.take_reply(buf) {
            Ok(Some(len)) => {
                entry.pending = false;
                *response_len = len;
                RCL_RET_OK
            }
            Ok(None) => RCLC_RET_TRY_AGAIN,
            Err(_) => {
                entry.pending = false;
                RCL_RET_ERROR
            }
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (client, response_data, response_capacity, response_len);
        RCL_RET_ERROR
    }
}

/// Call a service (blocking convenience over the async pair).
///
/// Signature unchanged, but no longer blocks at the transport
/// layer. Internally calls `rclc_client_send_request_async` and spins
/// the registered executor via `rclc_executor_spin_some` until the
/// response arrives or the client's `timeout_ms` elapses. The client
/// must have been registered with `rclc_executor_attach_client`.
///
/// # Parameters
/// * `client` - Pointer to a registered client
/// * `request_data` - CDR-serialized request data
/// * `request_len` - Length of request data
/// * `response_data` - Buffer to receive CDR-serialized response
/// * `response_capacity` - Capacity of response buffer
/// * `response_len` - Output: actual length of response data
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if any pointer is NULL
/// * `RCL_RET_NOT_INIT` if the client isn't registered with an executor
/// * `RCL_RET_TIMEOUT` if no response within `timeout_ms`
/// * `RCL_RET_ERROR` on call failure
#[unsafe(no_mangle)]
#[allow(static_mut_refs)]
pub unsafe extern "C" fn rclc_client_call(
    client: *mut rcl_client_t,
    request_data: *const u8,
    request_len: usize,
    response_data: *mut u8,
    response_capacity: usize,
    response_len: *mut usize,
) -> rcl_ret_t {
    validate_not_null!(client, request_data, response_data, response_len);

    let client_ref = &mut *client;
    if client_ref.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED {
        return RCL_RET_NOT_INIT;
    }

    let executor_ptr = client_ref._internal.executor_ptr;
    let timeout_ms = client_ref._internal.timeout_ms;
    if executor_ptr.is_null() {
        return RCL_RET_NOT_INIT;
    }

    // Reentrancy guard: rclc_client_call spins the executor internally,
    // so it must not be called from inside a dispatch callback.
    // #5771 -- the raw header: the refusal takes the executor's lock and
    // builds no reference to it.
    let exec_t = executor_ptr as *mut rclc_executor_t;
    if let Err(ret) = unsafe { crate::executor::refuse_in_dispatch(exec_t) } {
        return ret;
    }

    // One-shot blocking response capture. Static is fine because
    // rclc_client_call is non-reentrant by design (callable only from
    // outside spin_some; the reentrancy guard in 82.8 will enforce it).
    //
    // Phase 214.G.1 — replaced `static mut BLK_DONE/BLK_LEN/BLK_BUF`
    // with atomics + `Sync`-asserting `UnsafeCell` so the callback +
    // spin loop have an explicit happens-before: the callback's
    // Release store on `BLK_DONE` publishes the buffer write, and
    // the loop's Acquire load fences the buffer read.
    const BLK_BUF_LEN: usize = 4096; // max captured service-response CDR
    use core::{
        cell::UnsafeCell,
        sync::atomic::{AtomicI32, AtomicUsize, Ordering},
    };
    struct BlkBuf(UnsafeCell<[u8; BLK_BUF_LEN]>);
    // SAFETY: cross-thread access gated by BLK_DONE's Release/Acquire
    // pair; non-reentrancy guarantees a single in-flight caller.
    unsafe impl Sync for BlkBuf {}
    static BLK_DONE: AtomicI32 = AtomicI32::new(-1);
    static BLK_LEN: AtomicUsize = AtomicUsize::new(0);
    static BLK_BUF: BlkBuf = BlkBuf(UnsafeCell::new([0u8; BLK_BUF_LEN]));
    BLK_DONE.store(-1, Ordering::Relaxed);
    BLK_LEN.store(0, Ordering::Relaxed);

    // phase-487 W2 — the response callback lives in the arena entry, so the
    // one-shot capture is installed THERE and the caller's callback restored
    // on every exit. The entry cannot be missing: the state check above
    // guarantees a registration, and `remove_client` (the only release)
    // cannot run while this call holds the thread.
    // Issue 2136 — all of it, a typed request-id registration included.
    let Some(orig) = client_entry_callback(client_ref, None) else {
        return RCL_RET_NOT_INIT;
    };

    unsafe extern "C" fn blocking_response_cb(data: *const u8, len: usize, _ctx: *mut c_void) {
        let copy = len.min(BLK_BUF_LEN);
        // SAFETY: see BlkBuf Sync assertion above.
        unsafe {
            core::ptr::copy_nonoverlapping(data, (*BLK_BUF.0.get()).as_mut_ptr(), copy);
        }
        BLK_LEN.store(copy, Ordering::Relaxed);
        // Release: publish buffer + LEN to any loop observing DONE ≥ 0.
        BLK_DONE.store(1, Ordering::Release);
    }
    client_entry_callback(
        client_ref,
        Some(ClientEntryCallbacks::plain(
            Some(blocking_response_cb),
            ptr::null_mut(),
        )),
    );
    let restore = |client_ref: &rcl_client_t| {
        client_entry_callback(client_ref, Some(orig));
    };

    let send = rclc_client_send_request_async(client, request_data, request_len);
    if send != RCL_RET_OK {
        restore(client_ref);
        return send;
    }

    // Spin: drive I/O then dispatch arena entries. On single-threaded
    // transports (smoltcp/NuttX), drive_io reads from the socket. On
    // multi-threaded (POSIX), the background thread handles I/O and
    // the waker signals reply_ready when the response arrives.
    //
    // Phase 89.2: wall-clock budgeting instead of `max_spins = timeout_ms/10`.
    // On multi-threaded zpico backends (POSIX/Zephyr) the condvar-wait in
    // `zpico_spin_once(10)` can return early on any incoming frame
    // (keep-alives, discovery gossip, …), so a pure iteration count can
    // burn through the nominal timeout in milliseconds and return TIMEOUT
    // before the reply actually has a chance to arrive. Budget by the clock.
    let executor = executor_ptr as *mut rclc_executor_t;
    let start_ns = crate::platform::get_time_ns();
    let timeout_ns: u64 = (timeout_ms as u64).saturating_mul(1_000_000);
    // Resend the request periodically until the reply arrives. The first
    // request can be published before the backend's request writer is
    // matched to the server's reader — the RTPS discovery race on XRCE
    // (agent bridges each session to its own DDS participant; reliable +
    // volatile drops a request published pre-match) and the cold-boot
    // server case on NuttX both lose the first request. Resending lets a
    // later attempt land once discovery completes, within the timeout.
    let resend_interval_ns: u64 = 500_000_000;
    let mut last_send_ns = start_ns;
    loop {
        crate::executor::rclc_executor_spin_some(executor, 10_000_000);
        if BLK_DONE.load(Ordering::Acquire) >= 0 {
            restore(client_ref);
            let blk_len = BLK_LEN.load(Ordering::Relaxed);
            if blk_len > response_capacity {
                return RCL_RET_ERROR;
            }
            // SAFETY: BLK_DONE's Acquire load above fences the buffer
            // write in `blocking_response_cb`.
            let buf_ptr = unsafe { (*BLK_BUF.0.get()).as_ptr() };
            core::ptr::copy_nonoverlapping(buf_ptr, response_data, blk_len);
            *response_len = blk_len;
            return RCL_RET_OK;
        }
        let now_ns = crate::platform::get_time_ns();
        if now_ns.saturating_sub(start_ns) >= timeout_ns {
            break;
        }
        if now_ns.saturating_sub(last_send_ns) >= resend_interval_ns {
            // Re-issue the same request as another GENERATION of this call
            // (issue 2009): the one-call gate is skipped and a reply to any
            // generation completes the call.
            let _ = send_request_async_inner(client, request_data, request_len, true);
            last_send_ns = now_ns;
        }
    }
    restore(client_ref);

    // Phase 89.12: clear `entry.pending` (set by `rclc_client_send_request_async`
    // at line ~763) so the next `rclc_client_call` doesn't bounce off
    // RCLC_RET_BAD_SEQUENCE. Without this, a single slow-first-RPC
    // timeout cascades every subsequent blocking call on the same
    // client — which is exactly what NuttX lang_2_C rtos_e2e flakes
    // hit on QEMU cold-boot: call [1] times out because the server
    // queryable isn't ready, calls [2–4] all return BAD_SEQUENCE, the
    // test sees 0 responses and fails even though the server came up
    // fine. Symmetrical to the RAII-style reset on Rust's `Promise`
    // drop path (handles.rs::Promise::take clears `in_flight` on
    // successful reception) — we reset here on the timeout path.
    //
    // Issue 2009 — and forget the timed-out call's ids, so its late reply is
    // DROPPED. It used to be picked up by the next `rclc_client_take_response`
    // / spin dispatch and handed to the NEXT call as its answer (the "stale
    // reply quirk" this comment once accepted).
    let internal = &mut client_ref._internal;
    if !internal.executor_ptr.is_null() && internal.arena_entry_index >= 0 {
        let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
        let mut exec = crate::executor::get_executor(exec_t);
        if let Some(entry) = exec.service_client_entry_mut(internal.arena_entry_index as usize) {
            entry.pending = false;
            entry.sequences.clear();
            entry
                .reply_ready
                .store(false, core::sync::atomic::Ordering::Release);
        }
    }

    RCL_RET_TIMEOUT
}

impl rcl_client_t {
    /// Can this handle be USED? — the one predicate behind both
    /// `rcl_client_is_valid` and `rcl_client_get_service_name`.
    ///
    /// phase-417 stage 3, ledger row `c:client_is_valid`. `REGISTERED` is the
    /// ORDINARY callback-mode state, set by `rclc_executor_attach_client`.
    /// Testing `state == INITIALIZED` exactly meant the upstream guard
    /// `if (!rcl_client_is_valid(&c)) { bail; }` rejected a working client,
    /// and the name accessor returned NULL into whatever `%s` printed it. A
    /// polled client was a third live state until phase-487 W2 made it its
    /// own type.
    pub(crate) const fn is_usable(&self) -> bool {
        matches!(
            self.state,
            rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED
                | rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED
        )
    }
}

/// Get the service name of a client.
///
/// # Parameters
/// * `client` - Pointer to a client
///
/// # Returns
/// * Pointer to service name (null-terminated), or NULL if the handle is not
///   usable (see `rcl_client_t::is_usable`) or NULL
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_client_get_service_name(client: *const rcl_client_t) -> *const c_char {
    if client.is_null() {
        return ptr::null();
    }

    let client = &*client;
    if !client.is_usable() {
        return ptr::null();
    }

    client.service_name.as_ptr() as *const c_char
}

/// Is this client handle usable?
///
/// rcl's `rcl_client_is_valid`, whose contract is "true for any handle that can
/// be used" — the ported idiom is a guard. See `rcl_client_t::is_usable` for
/// which states those are.
///
/// # Parameters
/// * `client` - Pointer to a client
///
/// # Returns
/// * `true` if usable, `false` if finalised, uninitialised or NULL
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_client_is_valid(client: *const rcl_client_t) -> bool {
    if client.is_null() {
        return false;
    }

    (*client).is_usable()
}

// ============================================================================
// Kani Verification
// ============================================================================

#[cfg(kani)]
mod verification {
    use super::*;
    use core::ptr;

    // Helper to create a dummy type_info
    fn dummy_service_type() -> rclc_service_type_t {
        let type_name = b"example_interfaces::srv::dds_::AddTwoInts_\0";
        let type_hash = b"RIHS01_test\0";
        rclc_service_type_t {
            type_name: type_name.as_ptr() as *const core::ffi::c_char,
            type_hash: type_hash.as_ptr() as *const core::ffi::c_char,
            request_serialize: None,
            request_deserialize: None,
            response_serialize: None,
            response_deserialize: None,
        }
    }

    // -- Service Server Harnesses --

    #[kani::proof]
    #[kani::unwind(5)]
    fn service_init_null_ptrs() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let node = crate::node::rcl_get_zero_initialized_node();

        // NULL service
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(
                    ptr::null_mut(),
                    &node,
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                    ptr::null(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL node
        let mut svc = rcl_get_zero_initialized_service();
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(
                    &mut svc,
                    ptr::null(),
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                    ptr::null(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL type_info
        let mut svc = rcl_get_zero_initialized_service();
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(
                    &mut svc,
                    &node,
                    ptr::null(),
                    svc_name.as_ptr() as *const core::ffi::c_char,
                    ptr::null(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL service_name
        let mut svc = rcl_get_zero_initialized_service();
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(&mut svc, &node, &type_info, ptr::null(), ptr::null())
            },
            RCL_RET_INVALID_ARGUMENT,
        );
    }

    // Phase 189.M3.3.a — `rclc_service_init_with_options` stashes the requested sched-context
    // slot on the service (the executor applies the bind at register time). A
    // NULL options pointer leaves the default (0 = inherit).
    #[kani::proof]
    #[kani::unwind(46)] // the 44-byte type name, its NUL, the loop exit
    fn service_init_with_options_stashes_sched_context() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let mut node = crate::node::rcl_get_zero_initialized_node();
        node.state = crate::node::rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;

        let requested: crate::executor::rclc_sched_context_id_t = 7;
        let options = rcl_service_options_t {
            sched_context: requested,
            _reserved: [0; 3],
        };
        let mut svc = rcl_get_zero_initialized_service();
        let ret = unsafe {
            rclc_service_init_with_options(
                &mut svc,
                &node,
                &type_info,
                svc_name.as_ptr() as *const core::ffi::c_char,
                ptr::null(),
                &options,
            )
        };
        assert_eq!(ret, RCL_RET_OK);
        assert_eq!(svc.options.sched_context, requested);

        // NULL options ⇒ default (inherit).
        let mut svc2 = rcl_get_zero_initialized_service();
        let ret2 = unsafe {
            rclc_service_init_with_options(
                &mut svc2,
                &node,
                &type_info,
                svc_name.as_ptr() as *const core::ffi::c_char,
                ptr::null(),
                ptr::null(),
            )
        };
        assert_eq!(ret2, RCL_RET_OK);
        assert_eq!(svc2.options.sched_context, 0);
    }

    #[kani::proof]
    #[kani::unwind(5)]
    // The callback is supplied at registration now, so the init has none to
    // refuse; what it refuses here is a node that was never initialized.
    fn service_init_uninitialized_node() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let node = crate::node::rcl_get_zero_initialized_node();

        let mut svc = rcl_get_zero_initialized_service();
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(
                    &mut svc,
                    &node,
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                    ptr::null(),
                )
            },
            RCL_RET_NOT_INIT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn service_init_uninit_node() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let node = crate::node::rcl_get_zero_initialized_node();

        // Node is UNINITIALIZED → NOT_INIT
        let mut svc = rcl_get_zero_initialized_service();
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(
                    &mut svc,
                    &node,
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                    ptr::null(),
                )
            },
            RCL_RET_NOT_INIT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn service_zero_initialized_state() {
        let svc = rcl_get_zero_initialized_service();
        assert_eq!(
            svc.state,
            rclc_service_state_t::RCLC_SERVICE_STATE_UNINITIALIZED,
        );
        assert!(!svc.node.is_bound(), "fini must unbind the node reference");
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn service_fini_null_safety() {
        // NULL → INVALID_ARGUMENT
        assert_eq!(
            unsafe {
                rcl_service_fini(
                    ptr::null_mut(),
                    &mut crate::node::rcl_get_zero_initialized_node(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // UNINITIALIZED → NOT_INIT
        let mut svc = rcl_get_zero_initialized_service();
        assert_eq!(
            unsafe {
                rcl_service_fini(&mut svc, &mut crate::node::rcl_get_zero_initialized_node())
            },
            RCL_RET_NOT_INIT,
        );
    }

    #[kani::proof]
    #[kani::unwind(46)] // the 44-byte type name, its NUL, the loop exit
    fn service_double_init_rejected() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let mut node = crate::node::rcl_get_zero_initialized_node();
        // Manually set node to initialized state for this test
        node.state = crate::node::rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;

        let mut svc = rcl_get_zero_initialized_service();
        // First init succeeds (metadata only)
        let ret = unsafe {
            rclc_service_init_with_qos(
                &mut svc,
                &node,
                &type_info,
                svc_name.as_ptr() as *const core::ffi::c_char,
                ptr::null(),
            )
        };
        assert_eq!(ret, RCL_RET_OK);

        // Second init → BAD_SEQUENCE
        assert_eq!(
            unsafe {
                rclc_service_init_with_qos(
                    &mut svc,
                    &node,
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                    ptr::null(),
                )
            },
            RCLC_RET_BAD_SEQUENCE,
        );
    }

    // -- Service Client Harnesses --

    // Phase 189.M3.3.a — `rclc_client_init_with_options` mirrors the service: stash
    // the requested sched-context slot (bind applied at register time).
    #[kani::proof]
    #[kani::unwind(46)] // the 44-byte type name, its NUL, the loop exit
    fn client_init_with_options_stashes_sched_context() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let mut node = crate::node::rcl_get_zero_initialized_node();
        node.state = crate::node::rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;

        let options = rcl_client_options_t {
            sched_context: 5,
            _reserved: [0; 3],
        };
        let mut client = rcl_get_zero_initialized_client();
        let ret = unsafe {
            rclc_client_init_with_options(
                &mut client,
                &node,
                &type_info,
                svc_name.as_ptr() as *const core::ffi::c_char,
                ptr::null(),
                &options,
            )
        };
        assert_eq!(ret, RCL_RET_OK);
        assert_eq!(client.options.sched_context, 5);
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn client_init_null_ptrs() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let node = crate::node::rcl_get_zero_initialized_node();

        // NULL client
        assert_eq!(
            unsafe {
                rclc_client_init_default(
                    ptr::null_mut(),
                    &node,
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL node
        let mut client = rcl_get_zero_initialized_client();
        assert_eq!(
            unsafe {
                rclc_client_init_default(
                    &mut client,
                    ptr::null(),
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL type_info
        let mut client = rcl_get_zero_initialized_client();
        assert_eq!(
            unsafe {
                rclc_client_init_default(
                    &mut client,
                    &node,
                    ptr::null(),
                    svc_name.as_ptr() as *const core::ffi::c_char,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL service_name
        let mut client = rcl_get_zero_initialized_client();
        assert_eq!(
            unsafe { rclc_client_init_default(&mut client, &node, &type_info, ptr::null()) },
            RCL_RET_INVALID_ARGUMENT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn client_init_uninit_node() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let node = crate::node::rcl_get_zero_initialized_node();

        let mut client = rcl_get_zero_initialized_client();
        assert_eq!(
            unsafe {
                rclc_client_init_default(
                    &mut client,
                    &node,
                    &type_info,
                    svc_name.as_ptr() as *const core::ffi::c_char,
                )
            },
            RCL_RET_NOT_INIT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn client_zero_initialized_state() {
        let client = rcl_get_zero_initialized_client();
        assert_eq!(
            client.state,
            rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED,
        );
        assert!(
            !client.node.is_bound(),
            "fini must unbind the node reference"
        );
        assert_eq!(client._internal.arena_entry_index, -1);
        assert!(client._internal.executor_ptr.is_null());
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn client_fini_null_safety() {
        // NULL → INVALID_ARGUMENT
        assert_eq!(
            unsafe {
                rcl_client_fini(
                    ptr::null_mut(),
                    &mut crate::node::rcl_get_zero_initialized_node(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // UNINITIALIZED → NOT_INIT
        let mut client = rcl_get_zero_initialized_client();
        assert_eq!(
            unsafe {
                rcl_client_fini(
                    &mut client,
                    &mut crate::node::rcl_get_zero_initialized_node(),
                )
            },
            RCL_RET_NOT_INIT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn client_call_null_safety() {
        let req = [0u8; 8];
        let mut resp = [0u8; 8];
        let mut resp_len: usize = 0;

        // NULL client
        assert_eq!(
            unsafe {
                rclc_client_call(
                    ptr::null_mut(),
                    req.as_ptr(),
                    req.len(),
                    resp.as_mut_ptr(),
                    resp.len(),
                    &mut resp_len,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL request_data
        let mut client = rcl_get_zero_initialized_client();
        assert_eq!(
            unsafe {
                rclc_client_call(
                    &mut client,
                    ptr::null(),
                    0,
                    resp.as_mut_ptr(),
                    resp.len(),
                    &mut resp_len,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL response_data
        assert_eq!(
            unsafe {
                rclc_client_call(
                    &mut client,
                    req.as_ptr(),
                    req.len(),
                    ptr::null_mut(),
                    0,
                    &mut resp_len,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL response_len
        assert_eq!(
            unsafe {
                rclc_client_call(
                    &mut client,
                    req.as_ptr(),
                    req.len(),
                    resp.as_mut_ptr(),
                    resp.len(),
                    ptr::null_mut(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );
    }

    #[kani::proof]
    #[kani::unwind(46)] // the 44-byte type name, its NUL, the loop exit
    fn client_call_reentrant_rejected() {
        let svc_name = b"/add_two_ints\0";
        let type_info = dummy_service_type();
        let mut node = crate::node::rcl_get_zero_initialized_node();
        node.state = crate::node::rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;

        let mut client = rcl_get_zero_initialized_client();
        let ret = unsafe {
            rclc_client_init_default(
                &mut client,
                &node,
                &type_info,
                svc_name.as_ptr() as *const core::ffi::c_char,
            )
        };
        assert_eq!(ret, RCL_RET_OK);

        // Simulate registration: set state to REGISTERED and stash
        // a pointer to a fake executor with in_dispatch = true.
        let mut executor = crate::executor::rclc_executor_get_zero_initialized_executor();
        executor.state = crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
        executor.in_dispatch = true;

        client.state = rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED;
        client._internal.executor_ptr = &mut executor as *mut _ as *mut core::ffi::c_void;
        client._internal.timeout_ms = NROS_DEFAULT_SERVICE_TIMEOUT_MS;

        let req = [0u8; 8];
        let mut resp = [0u8; 8];
        let mut resp_len: usize = 0;

        assert_eq!(
            unsafe {
                rclc_client_call(
                    &mut client,
                    req.as_ptr(),
                    req.len(),
                    resp.as_mut_ptr(),
                    resp.len(),
                    &mut resp_len,
                )
            },
            RCLC_RET_REENTRANT,
        );
    }

    // -- Name Getter Harnesses --

    #[kani::proof]
    #[kani::unwind(5)]
    fn service_name_getter_null() {
        let result = unsafe { rcl_service_get_service_name(ptr::null()) };
        assert!(result.is_null());
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn client_name_getter_null() {
        let result = unsafe { rcl_client_get_service_name(ptr::null()) };
        assert!(result.is_null());
    }
}

// ============================================================================
// issue 1437 / phase-444 — the granted-QoS read-back, service + client.
//
// ONE service `create` builds TWO endpoints — a request subscription and a
// response publisher — and they negotiate against DIFFERENT peers, so the
// grant is two answers and neither stands for the other. `rmw_service_t` and
// `rmw_client_t` have no `qos` field for exactly that reason, and upstream
// ships four accessors rather than two. So do we.
//
// Both roads answer. The dispatched `rcl_service_t` / `rcl_client_t` read
// through the executor arena, where `_internal = (executor_ptr,
// arena_entry_index)` points; the polled `rclc_polling_service_t` /
// `rclc_polling_client_t` (phase-487 W2) read their inline entity through
// their own four `rclc_polling_*` accessors below.
// ============================================================================

/// The `(request, response)` grant of a dispatched service, or the status to
/// report. Written once so the two entry points below cannot disagree.
#[cfg(feature = "rmw-cffi")]
unsafe fn service_granted_qos(
    service: &rcl_service_t,
) -> Result<(nros_rmw::QoSProfile, nros_rmw::QoSProfile), rcl_ret_t> {
    match service.state {
        rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED => {
            let internal = &service._internal;
            if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
                return Err(RCL_RET_NOT_INIT);
            }
            let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
            let exec = crate::executor::get_executor(exec_t);
            match exec.service_server_handle(internal.arena_entry_index as usize) {
                Some(handle) => Ok((
                    nros_rmw::ServiceTrait::request_subscription_actual_qos(handle),
                    nros_rmw::ServiceTrait::response_publisher_actual_qos(handle),
                )),
                None => Err(RCL_RET_NOT_INIT),
            }
        }
        _ => Err(RCL_RET_NOT_INIT),
    }
}

/// The `(request, response)` grant of a dispatched client. Sibling of
/// [`service_granted_qos`].
#[cfg(feature = "rmw-cffi")]
unsafe fn client_granted_qos(
    client: &rcl_client_t,
) -> Result<(nros_rmw::QoSProfile, nros_rmw::QoSProfile), rcl_ret_t> {
    match client.state {
        rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED => {
            let internal = &client._internal;
            if internal.executor_ptr.is_null() || internal.arena_entry_index < 0 {
                return Err(RCL_RET_NOT_INIT);
            }
            let exec_t = &mut *(internal.executor_ptr as *mut rclc_executor_t);
            let exec = crate::executor::get_executor(exec_t);
            match exec.service_client_handle(internal.arena_entry_index as usize) {
                Some(handle) => Ok((
                    nros_rmw::ClientTrait::request_publisher_actual_qos(handle),
                    nros_rmw::ClientTrait::response_subscription_actual_qos(handle),
                )),
                None => Err(RCL_RET_NOT_INIT),
            }
        }
        _ => Err(RCL_RET_NOT_INIT),
    }
}

// The four entry points below differ only in WHICH HALF of a pair they
// return, and the pair is computed once per entity kind above — so a wrong
// half is the one mistake available here, and it is visible in a two-line
// diff. They are written out rather than macro-generated because cbindgen
// parses the source and does not expand macros: a macro here emits four
// symbols the committed C header never declares, which is a link error for
// every C caller and passes every Rust-side check.

/// The QoS the backend GRANTED this service's REQUEST endpoint — the
/// subscription that receives calls.
///
/// `rcl_service_request_subscription_get_actual_qos`. **A policy the backend could not report reads back as
/// `NROS_QOS_*_UNKNOWN`**, never as your request — see
/// [`rclc_publisher_get_actual_qos`](crate::publisher::rclc_publisher_get_actual_qos).
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if either pointer is NULL
/// * `RCL_RET_NOT_INIT` if the handle is in no usable state, or is
///   callback-mode and not yet added to an executor — there is no entity to
///   ask, which is a different answer from `UNKNOWN` ("there is an entity and
///   it cannot say")
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_service_request_subscription_get_actual_qos(
    handle: *const rcl_service_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match service_granted_qos(&*handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.0);
                RCL_RET_OK
            }
            Err(ret) => ret,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = handle;
        RCL_RET_NOT_INIT
    }
}

/// The QoS the backend GRANTED this service's RESPONSE endpoint — the
/// publisher that sends replies.
///
/// `rcl_service_response_publisher_get_actual_qos`. **A policy the backend could not report reads back as
/// `NROS_QOS_*_UNKNOWN`**, never as your request — see
/// [`rclc_publisher_get_actual_qos`](crate::publisher::rclc_publisher_get_actual_qos).
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if either pointer is NULL
/// * `RCL_RET_NOT_INIT` if the handle is in no usable state, or is
///   callback-mode and not yet added to an executor — there is no entity to
///   ask, which is a different answer from `UNKNOWN` ("there is an entity and
///   it cannot say")
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_service_response_publisher_get_actual_qos(
    handle: *const rcl_service_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match service_granted_qos(&*handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.1);
                RCL_RET_OK
            }
            Err(ret) => ret,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = handle;
        RCL_RET_NOT_INIT
    }
}

/// The QoS the backend GRANTED this client's REQUEST endpoint — the
/// publisher that sends calls.
///
/// `rcl_client_request_publisher_get_actual_qos`. **A policy the backend could not report reads back as
/// `NROS_QOS_*_UNKNOWN`**, never as your request — see
/// [`rclc_publisher_get_actual_qos`](crate::publisher::rclc_publisher_get_actual_qos).
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if either pointer is NULL
/// * `RCL_RET_NOT_INIT` if the handle is in no usable state, or is
///   callback-mode and not yet added to an executor — there is no entity to
///   ask, which is a different answer from `UNKNOWN` ("there is an entity and
///   it cannot say")
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_request_publisher_get_actual_qos(
    handle: *const rcl_client_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match client_granted_qos(&*handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.0);
                RCL_RET_OK
            }
            Err(ret) => ret,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = handle;
        RCL_RET_NOT_INIT
    }
}

/// The QoS the backend GRANTED this client's RESPONSE endpoint — the
/// subscription that receives replies.
///
/// `rcl_client_response_subscription_get_actual_qos`. **A policy the backend could not report reads back as
/// `NROS_QOS_*_UNKNOWN`**, never as your request — see
/// [`rclc_publisher_get_actual_qos`](crate::publisher::rclc_publisher_get_actual_qos).
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if either pointer is NULL
/// * `RCL_RET_NOT_INIT` if the handle is in no usable state, or is
///   callback-mode and not yet added to an executor — there is no entity to
///   ask, which is a different answer from `UNKNOWN` ("there is an entity and
///   it cannot say")
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_client_response_subscription_get_actual_qos(
    handle: *const rcl_client_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match client_granted_qos(&*handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.1);
                RCL_RET_OK
            }
            Err(ret) => ret,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = handle;
        RCL_RET_NOT_INIT
    }
}

/// The `(request, response)` grant of a polled service — its inline server.
#[cfg(feature = "rmw-cffi")]
unsafe fn polling_service_granted_qos(
    service: *mut rclc_polling_service_t,
) -> Result<(nros_rmw::QoSProfile, nros_rmw::QoSProfile), rcl_ret_t> {
    match (*service).raw() {
        Some(raw) => Ok((
            raw.request_subscription_actual_qos(),
            raw.response_publisher_actual_qos(),
        )),
        None => Err(RCL_RET_NOT_INIT),
    }
}

/// The `(request, response)` grant of a polled client — its inline client.
#[cfg(feature = "rmw-cffi")]
unsafe fn polling_client_granted_qos(
    client: *mut rclc_polling_client_t,
) -> Result<(nros_rmw::QoSProfile, nros_rmw::QoSProfile), rcl_ret_t> {
    match (*client).raw() {
        Some(raw) => Ok((
            raw.request_publisher_actual_qos(),
            raw.response_subscription_actual_qos(),
        )),
        None => Err(RCL_RET_NOT_INIT),
    }
}

/// The QoS a polled entity's backend GRANTED: the polled twin of [`rclc_service_request_subscription_get_actual_qos`], which carries the
/// contract. Returns `RCL_RET_NOT_INIT` when the handle is not initialised.
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_request_subscription_get_actual_qos(
    handle: *mut rclc_polling_service_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match polling_service_granted_qos(handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.0);
                RCL_RET_OK
            }
            Err(rc) => rc,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        RCL_RET_NOT_INIT
    }
}

/// The QoS a polled entity's backend GRANTED: the polled twin of [`rclc_service_response_publisher_get_actual_qos`], which carries the
/// contract. Returns `RCL_RET_NOT_INIT` when the handle is not initialised.
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_service_response_publisher_get_actual_qos(
    handle: *mut rclc_polling_service_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match polling_service_granted_qos(handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.1);
                RCL_RET_OK
            }
            Err(rc) => rc,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        RCL_RET_NOT_INIT
    }
}

/// The QoS a polled entity's backend GRANTED: the polled twin of [`rclc_client_request_publisher_get_actual_qos`], which carries the
/// contract. Returns `RCL_RET_NOT_INIT` when the handle is not initialised.
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_request_publisher_get_actual_qos(
    handle: *mut rclc_polling_client_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match polling_client_granted_qos(handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.0);
                RCL_RET_OK
            }
            Err(rc) => rc,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        RCL_RET_NOT_INIT
    }
}

/// The QoS a polled entity's backend GRANTED: the polled twin of [`rclc_client_response_subscription_get_actual_qos`], which carries the
/// contract. Returns `RCL_RET_NOT_INIT` when the handle is not initialised.
///
/// # Safety
/// Both pointers must be valid; `out_qos` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_polling_client_response_subscription_get_actual_qos(
    handle: *mut rclc_polling_client_t,
    out_qos: *mut rclc_qos_t,
) -> rcl_ret_t {
    if handle.is_null() || out_qos.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        match polling_client_granted_qos(handle) {
            Ok(pair) => {
                *out_qos = rclc_qos_t::from_qos_settings(pair.1);
                RCL_RET_OK
            }
            Err(rc) => rc,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        RCL_RET_NOT_INIT
    }
}

// ============================================================================
// phase-417 stage 3 — the validity predicates and their name accessors.
//
// Ledger rows `c:client_is_valid` / `c:service_is_valid` /
// `c:client_get_service_name` / `c:service_get_service_name`. `rcl_*_is_valid`
// is upstream's GUARD — true for any handle that can be USED — and the ported
// idiom is `if (!rcl_client_is_valid(&c)) { bail; }`.
// ============================================================================

#[cfg(test)]
mod validity_tests {
    use super::*;

    /// Every state a client can be USED in. `REGISTERED` is the ordinary
    /// callback-mode path (`rclc_executor_attach_client`); a polled client is its
    /// own type since phase-487 W2.
    const LIVE_CLIENT_STATES: [rclc_client_state_t; 2] = [
        rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED,
        rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED,
    ];

    const DEAD_CLIENT_STATES: [rclc_client_state_t; 2] = [
        rclc_client_state_t::RCLC_CLIENT_STATE_UNINITIALIZED,
        rclc_client_state_t::RCLC_CLIENT_STATE_SHUTDOWN,
    ];

    const LIVE_SERVICE_STATES: [rclc_service_state_t; 1] =
        [rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED];

    const DEAD_SERVICE_STATES: [rclc_service_state_t; 2] = [
        rclc_service_state_t::RCLC_SERVICE_STATE_UNINITIALIZED,
        rclc_service_state_t::RCLC_SERVICE_STATE_SHUTDOWN,
    ];

    fn named_client(state: rclc_client_state_t) -> rcl_client_t {
        let mut c = rcl_client_t::default();
        c.service_name[..10].copy_from_slice(b"/add_two_i");
        c.service_name_len = 10;
        c.state = state;
        c
    }

    fn named_service(state: rclc_service_state_t) -> rcl_service_t {
        let mut s = rcl_service_t::default();
        s.service_name[..10].copy_from_slice(b"/add_two_i");
        s.service_name_len = 10;
        s.state = state;
        s
    }

    /// Answering `false` for a REGISTERED client makes the ported guard reject
    /// a client that is sending requests.
    #[test]
    fn client_is_valid_accepts_every_state_a_client_works_in() {
        for state in LIVE_CLIENT_STATES {
            let c = named_client(state);
            assert!(
                unsafe { rcl_client_is_valid(&c) },
                "{state:?} is a state a client sends requests from"
            );
        }
        for state in DEAD_CLIENT_STATES {
            let c = named_client(state);
            assert!(!unsafe { rcl_client_is_valid(&c) }, "{state:?}");
        }
        assert!(!unsafe { rcl_client_is_valid(ptr::null()) });
    }

    /// The accessor half. NULL out of `rcl_client_get_service_name` lands in a
    /// `printf("%s")` or a `strcmp`, so the wrong answer here is a segfault
    /// rather than a bail.
    #[test]
    fn client_name_is_readable_in_every_state_the_client_works_in() {
        for state in LIVE_CLIENT_STATES {
            let c = named_client(state);
            assert!(
                !unsafe { rcl_client_get_service_name(&c) }.is_null(),
                "{state:?}"
            );
        }
        for state in DEAD_CLIENT_STATES {
            let c = named_client(state);
            assert!(
                unsafe { rcl_client_get_service_name(&c) }.is_null(),
                "{state:?}"
            );
        }
        assert!(unsafe { rcl_client_get_service_name(ptr::null()) }.is_null());
    }

    /// A handle the guard admits and the accessor refuses is the crash this
    /// row is about, so the two must answer alike in every state.
    #[test]
    fn the_client_predicate_and_its_accessor_agree_in_every_state() {
        for state in LIVE_CLIENT_STATES.iter().chain(DEAD_CLIENT_STATES.iter()) {
            let c = named_client(*state);
            assert_eq!(
                unsafe { rcl_client_is_valid(&c) },
                !unsafe { rcl_client_get_service_name(&c) }.is_null(),
                "{state:?}: is_valid and get_service_name must answer alike"
            );
        }
    }

    #[test]
    fn service_is_valid_accepts_every_state_a_service_works_in() {
        for state in LIVE_SERVICE_STATES {
            let s = named_service(state);
            assert!(
                unsafe { rcl_service_is_valid(&s) },
                "{state:?} is a state a service answers requests in"
            );
        }
        for state in DEAD_SERVICE_STATES {
            let s = named_service(state);
            assert!(!unsafe { rcl_service_is_valid(&s) }, "{state:?}");
        }
        assert!(!unsafe { rcl_service_is_valid(ptr::null()) });
    }

    #[test]
    fn service_name_is_readable_in_every_state_the_service_works_in() {
        for state in LIVE_SERVICE_STATES {
            let s = named_service(state);
            assert!(
                !unsafe { rcl_service_get_service_name(&s) }.is_null(),
                "{state:?}"
            );
        }
        for state in DEAD_SERVICE_STATES {
            let s = named_service(state);
            assert!(
                unsafe { rcl_service_get_service_name(&s) }.is_null(),
                "{state:?}"
            );
        }
        assert!(unsafe { rcl_service_get_service_name(ptr::null()) }.is_null());
    }

    #[test]
    fn the_service_predicate_and_its_accessor_agree_in_every_state() {
        for state in LIVE_SERVICE_STATES.iter().chain(DEAD_SERVICE_STATES.iter()) {
            let s = named_service(*state);
            assert_eq!(
                unsafe { rcl_service_is_valid(&s) },
                !unsafe { rcl_service_get_service_name(&s) }.is_null(),
                "{state:?}: is_valid and get_service_name must answer alike"
            );
        }
    }
}
