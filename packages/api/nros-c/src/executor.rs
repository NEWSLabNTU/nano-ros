//! Executor API for nros C API.
//!
//! Thin wrapper over `nros_node::Executor`. All dispatch logic, trigger
//! evaluation, LET semantics, and I/O driving are delegated to the Rust
//! executor — this module only handles C FFI translation.

use core::{
    ffi::{c_char, c_int},
    ptr,
};

use crate::{
    action::{
        ActionServerInternal, cancel_callback_trampoline, goal_callback_trampoline,
        rcl_action_client_t, rcl_action_server_t, rclc_action_client_state_t,
        rclc_action_server_state_t, rclc_goal_status_t, rclc_goal_uuid_t,
    },
    error::*,
    node::rcl_node_t,
    service::{rcl_client_t, rcl_service_t, rclc_client_state_t, rclc_service_state_t},
    subscription::{rcl_subscription_t, rclc_subscription_state_t},
    support::{rclc_support_state_t, rclc_support_t},
    timer::{rcl_timer_t, rclc_timer_state_t},
};
use nros_node::executor::ffi::{
    ActionClientRawHandleFfi as _, ActionServerRawHandleFfi as _, ExecutorFfi as _,
};

pub use crate::config::*;
use crate::constants::NROS_MAX_CONCURRENT_GOALS;

// ============================================================================
// Internal executor type
// ============================================================================

/// The concrete nros-node executor type used by the C API.
///
/// Sizes are configured via `NROS_EXECUTOR_MAX_CBS` and `NROS_EXECUTOR_ARENA_BYTES`
/// environment variables at build time (matching nros-node's build.rs).
// phase-271 — the executor borrows its per-entry storage (`Executor<'static>`);
// the C API keeps it heap-free by carving that backing from the SAME pinned
// `_opaque` buffer, laid out as [`nros_node::ExecutorInlineStorage`] (executor
// header at offset 0, backing tail). The executor still lives at offset 0, so
// [`get_executor`] / drop are unchanged.
pub(crate) type CExecutor = nros_node::Executor<'static>;

/// `u64` words of per-entry backing the inline executor carves from the tail of
/// its `_opaque` buffer (default sizing — same as the Rust `alloc` convenience).
#[cfg(feature = "rmw-cffi")]
pub(crate) const EXECUTOR_BACKING_U64S: usize = nros_node::INLINE_BACKING_U64S;

// Compile-time assertion: inline opaque storage must fit the executor header
// PLUS its carved backing (the `ExecutorInlineStorage` layout).
#[cfg(feature = "rmw-cffi")]
// issue 0665
const _: () = assert!(
    core::mem::size_of::<nros_node::ExecutorInlineStorage>()
        <= EXECUTOR_OPAQUE_U64S * core::mem::size_of::<u64>(),
    "EXECUTOR_OPAQUE_U64S too small for Executor + backing — this is a MEASUREMENT, not a budget. The stated size is \
     `size_of` taken while building the `nros` facade in the sizes PROBE, and \
     this compares it against `size_of` in the unit that LINKS. They differ only \
     when the probe built under a different feature set than this crate resolves \
     — for example `std` forwarding `nros/env` here but only the shared name \
     `std` in the probe, where one fat pointer of difference made the number 16 \
     bytes short. Check the forwarded set \
     (`nros_sizes_build::resolved_features_for`) before touching any knob. \
     NROS_EXECUTOR_ARENA_BYTES / NROS_EXECUTOR_MAX_CBS move BOTH sides equally \
     and cannot close a feature-set gap."
);

/// Get a mutable reference to the internal executor.
///
/// # Safety
/// `executor` must be initialised: its `_opaque` holds a live `CExecutor`.
#[inline]
pub(crate) unsafe fn get_executor<'a>(executor: *mut rclc_executor_t) -> CExecRef<'a> {
    // Unbound lifetime, on purpose: the `CExecutor` lives in `_opaque` (or the
    // host's storage) and never aliases the header fields callers keep writing
    // (`_handle_entities`, `in_dispatch`) while it is in use — the disjointness
    // the old `&mut [u64]` parameter expressed by borrowing `_opaque` alone.
    // SAFETY (RFC-0108 "As built in P9b"): `executor` is initialised (this
    // fn's contract), so `_opaque` holds the live executor; `lock` takes its
    // lock before any reference to it exists.
    unsafe { CExecRef::lock((*executor)._opaque.as_mut_ptr() as *mut CExecutor) }
}

/// Phase-573 W3 (RFC-0108 D9) -- the one place the C API refuses a call made
/// from inside a callback. A callback may make any call stock rclc allows; a
/// call is refused here only when it would block, spin the executor again,
/// or release an entry the running pass may still touch, and each of those
/// asks this function rather than reading `in_dispatch` itself, so the set of
/// refusing calls is the set of callers (`check-ffi-executor-derive`).
///
/// #5771 -- "in a callback" is asked PER THREAD and under the executor's
/// lock: the calling thread is in one when the executor has it running user
/// code (a callback window on a level's band pass, or a parameter, lifecycle
/// or tick callback; `Executor::calling_thread_in_user_code`), or when the
/// header's `in_dispatch` flag is set (an owned pass, which
/// `rclc_executor_spin_*` brackets and which opens no window). A multi-level
/// image's level passes set no flag, so the flag alone missed every callback
/// on a level thread; and as the only source it was executor-wide, read
/// unlocked.
///
/// # Safety
/// `executor` is a live executor header. Its executor is consulted only
/// while the header says it is initialised (a detach can arrive after
/// `rclc_executor_fini`); the flag is read through a raw place.
#[inline]
pub(crate) unsafe fn refuse_in_dispatch(executor: *mut rclc_executor_t) -> Result<(), rcl_ret_t> {
    // SAFETY: the caller's contract; a raw read.
    let state = unsafe { core::ptr::read(core::ptr::addr_of!((*executor).state)) };
    let live = !matches!(
        state,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
            | rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    );
    let in_callback = if live {
        // Do NOT drop this lock take as redundant: it is what makes the answer
        // right. Another thread's owned pass holds the lock across its
        // callbacks, so waiting here means the flag below reads that pass as
        // over, not as ours; and the window list is read only under the lock.
        // It cannot deadlock: the lock is recursive, and every caller of this
        // function goes on to take it anyway.
        // SAFETY: the header is initialised, so `_opaque` holds the executor;
        // `get_executor` takes its lock before any reference exists, and only
        // the raw pointer is used while the lock is held.
        let locked = unsafe { get_executor(executor) };
        // SAFETY: as above; the flag is read after the lock is taken.
        let flag = unsafe { core::ptr::read(core::ptr::addr_of!((*executor).in_dispatch)) };
        // SAFETY: the lock is held while `locked` lives.
        flag || unsafe { CExecutor::calling_thread_in_user_code(locked.as_ptr()) }
    } else {
        // SAFETY: the caller's contract.
        unsafe { core::ptr::read(core::ptr::addr_of!((*executor).in_dispatch)) }
    };
    if in_callback {
        Err(RCLC_RET_REENTRANT)
    } else {
        Ok(())
    }
}

/// phase-509 P9b (RFC-0108 "As built in P9b") -- the C API's executor
/// reference: it holds the executor's lock (taken BEFORE the reference
/// exists) until it drops. An executor with no lock installed takes none.
pub(crate) struct CExecRef<'a> {
    exec: *mut CExecutor,
    _guard: nros_node::executor::exec_lock::ExecGuard,
    _life: core::marker::PhantomData<&'a mut CExecutor>,
}

impl CExecRef<'_> {
    /// The executor this reference locks, as a raw pointer, for an entry that
    /// runs user callbacks (a spin) and so must hold no `&mut` across them
    /// (RFC-0108 D9, issue 2675). The lock stays held while `self` lives.
    pub(crate) fn as_ptr(&self) -> *mut CExecutor {
        self.exec
    }

    /// # Safety
    /// `exec` points at a live, initialised executor.
    pub(crate) unsafe fn lock(exec: *mut CExecutor) -> Self {
        // SAFETY: the caller's contract; the lock is read through the raw
        // pointer and taken before any reference to the executor exists.
        let guard = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
        Self {
            exec,
            _guard: guard,
            _life: core::marker::PhantomData,
        }
    }
}

impl core::ops::Deref for CExecRef<'_> {
    type Target = CExecutor;
    fn deref(&self) -> &CExecutor {
        // SAFETY: `lock`'s contract; the lock (when installed) makes this the
        // only thread holding a reference.
        unsafe { &*self.exec }
    }
}

/// phase-509 P9b -- an object inside the executor (a node's session) handed
/// back by a lookup together with the executor lock the lookup took; `None`
/// for an object outside the executor (a support context), which needs none.
pub(crate) struct CLocked<'a, T> {
    ptr: *mut T,
    _exec: Option<CExecRef<'a>>,
}

impl<'a, T> CLocked<'a, T> {
    /// # Safety
    /// `ptr` is valid while `exec` holds the lock (or for `'a` with `None`),
    /// and nothing else references it meanwhile.
    pub(crate) unsafe fn new(ptr: *mut T, exec: Option<CExecRef<'a>>) -> Self {
        Self { ptr, _exec: exec }
    }
}

impl<T> core::ops::Deref for CLocked<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: `new`'s contract.
        unsafe { &*self.ptr }
    }
}

impl<T> core::ops::DerefMut for CLocked<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as `deref`.
        unsafe { &mut *self.ptr }
    }
}

impl core::ops::DerefMut for CExecRef<'_> {
    fn deref_mut(&mut self) -> &mut CExecutor {
        // SAFETY: as `deref`.
        unsafe { &mut *self.exec }
    }
}

/// Issue 2768 -- an executor at its `max_handles` refuses the next add, and
/// SAYS so. Each of these was a bare `RCLC_RET_FULL`, which a component's
/// configure passes up as the image's exit status with nothing printed.
pub(crate) fn handles_full(executor: &rclc_executor_t, what: &str) -> rcl_ret_t {
    nros_log::log_error!(
        nros_log::get_logger("nros-c"),
        "{}: the executor is full ({} of max_handles = {}); the handle was not added.",
        what,
        executor.handle_count,
        executor.max_handles
    );
    nros_log::log_error!(
        nros_log::get_logger("nros-c"),
        "max_handles is rclc_executor_init's number_of_handles, at most NROS_EXECUTOR_MAX_CBS ({}).",
        NROS_EXECUTOR_MAX_HANDLES
    );
    RCLC_RET_FULL
}

/// The executor's `CExecutor`, as the untyped pointer entities store
/// (`get_executor_from_ptr`). Always the one in `_opaque`; `_host` names the
/// same place when a host owns it (phase-492 W4).
#[inline]
pub(crate) fn executor_ptr(executor: &mut rclc_executor_t) -> *mut core::ffi::c_void {
    // Phase-573 W5b: derived from a pointer to the WHOLE struct, never through
    // `&mut executor._opaque`. A field reborrow narrows the pointer's
    // provenance to the field, and `executor_of_opaque` steps back out of it
    // to reach the executor's tables. Same address as before.
    let whole: *mut rclc_executor_t = executor;
    whole
        .cast::<u8>()
        .wrapping_add(core::mem::offset_of!(rclc_executor_t, _opaque))
        .cast()
}

/// The `rclc_executor_t` whose `_opaque` is `opaque` — the inverse of
/// [`executor_ptr`], for an entity that records the opaque pointer (a timer,
/// an action server or client) and must reach the C executor's tables from
/// its own fini. Sound only for a pointer [`executor_ptr`] made, whose
/// provenance is the whole executor.
pub(crate) fn executor_of_opaque(opaque: *mut core::ffi::c_void) -> *mut rclc_executor_t {
    if opaque.is_null() {
        return ptr::null_mut();
    }
    (opaque as *mut u8).wrapping_sub(core::mem::offset_of!(rclc_executor_t, _opaque))
        as *mut rclc_executor_t
}

/// Phase-573 W5b — the executor an entity's fini still has to release its
/// entry from: the one the entity recorded, if it is still live.
///
/// `None` for an entity never added (or already removed), and for one whose
/// executor was finalised first: `rclc_executor_fini` dropped every entry it
/// held, so there is nothing left to release, and its `_opaque` is zeroed
/// storage that must not be read as an executor.
///
/// # Safety
/// `executor` is NULL or the entity's recorded executor, whose storage the
/// caller keeps alive until the entity is finalised (rclc's own contract).
pub(crate) unsafe fn fini_executor(
    executor: *mut rclc_executor_t,
) -> Option<&'static mut rclc_executor_t> {
    if executor.is_null() {
        return None;
    }
    // SAFETY: the caller's contract above.
    let executor = unsafe { &mut *executor };
    matches!(
        executor.state,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
            | rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    )
    .then_some(executor)
}

/// Get a mutable reference to the internal executor from a raw pointer.
///
/// Used by the action server module which stores a raw pointer to the
/// executor's opaque storage.
///
/// # Safety
/// `ptr` must point to the `_opaque` field of a live, initialized
/// `rclc_executor_t`.
#[inline]
pub(crate) unsafe fn get_executor_from_ptr(ptr: *mut core::ffi::c_void) -> CExecRef<'static> {
    // SAFETY (RFC-0108 "As built in P9b"): `ptr` is a live executor's
    // `_opaque` (this fn's contract); the lock is taken before the reference.
    unsafe { CExecRef::lock(ptr as *mut CExecutor) }
}

/// Propagate node identity from a C node into the executor before
/// registering an entity. The `add_*_raw_*` methods read
/// `self.node_name` / `self.namespace` to build the liveliness keyexpr;
/// without identity, no liveliness token is declared and rmw_zenoh
/// subscribers won't discover the entity.
///
/// # Safety
/// `node` must be NULL or point to an initialized `rcl_node_t` with
/// valid `name_len` / `namespace_len`.
unsafe fn set_executor_node_identity(
    rust_exec: &mut CExecutor,
    node: crate::node::rclc_node_ref_t,
) {
    // phase-379 W4 — resolve the IDENTITY against the executor's own
    // `NodeRecord`, rather than dereferencing a `*const rcl_node_t` the entity
    // captured at init.
    //
    // This is the call that made the stored pointer load-bearing: it reads the
    // node's name and namespace, long after the entity was created, from
    // caller-owned storage the runtime does not control. On an RTOS that
    // storage can be a task stack `vTaskDelete` has already freed. The record
    // holds the same two strings and outlives the caller's struct.
    //
    // The generation check belongs HERE and only here: `node` was minted when
    // the entity was created and this call happens later, which is the whole
    // premise. Eight of the nine callers pass such a stored reference; the
    // ninth had a live `*const rcl_node_t` and no stored reference, and used
    // `node_ref_of` to make one on the spot — which is the same counter
    // compared with itself (issue 1386). That caller takes
    // [`set_executor_node_identity_from_node`] instead.
    if !crate::node::node_ref_is_live(node) {
        return;
    }
    set_executor_node_identity_for_slot(rust_exec, node.node_id);
}

/// The same identity propagation, for a caller holding a LIVE node pointer.
///
/// issue 1386 — there is no stored reference here and therefore no generation
/// to compare: the node is in hand, so the questions that can actually fail are
/// "is there a node at all" and "is it initialised". `node` may legitimately be
/// NULL (the legacy single-Node path), and a NULL node must leave the
/// executor's identity alone rather than claim slot 0.
///
/// # Safety
/// `node` must be NULL or point to a valid `rcl_node_t`.
unsafe fn set_executor_node_identity_from_node(
    rust_exec: &mut CExecutor,
    node: *const crate::node::rcl_node_t,
) {
    if node.is_null() {
        return;
    }
    let node = &*node;
    if node.state != crate::node::rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return;
    }
    set_executor_node_identity_for_slot(rust_exec, node.node_id);
}

/// The lookup both forms share: slot -> `NodeRecord` -> the executor's identity.
///
/// One helper rather than a second spelling of the same three lines — the two
/// entry points differ ONLY in how they establish that the slot is worth
/// reading (a stored reference's generation, or a live pointer's state).
fn set_executor_node_identity_for_slot(rust_exec: &mut CExecutor, node_id: u8) {
    let id = nros_node::executor::NodeId::from_raw(node_id);
    let Some(record) = rust_exec.node(id) else {
        return;
    };
    let name = record.name.clone();
    let namespace = record.namespace.clone();
    rust_exec.set_node_identity(name.as_str(), namespace.as_str());
}

/// The executor slot an entity REGISTERS under: `Some` for a node bound with
/// `rclc_executor_node_init`, whichever slot it took, and `None` for a legacy
/// node, which has no `NodeRecord` and registers under the executor's own
/// identity on session 0.
///
/// issue 1405 — nine registration sites each decoded this as
/// `node_id != 0`. The first node an executor builds takes slot 0
/// (`NodeId::PRIMARY`), so the primary node took the legacy arm: harmless when
/// it lives on session 0, and wrong when its options name another backend and
/// it lives on an extra session — its executor-registered entities went to
/// session 0 while its eager publisher went to its own (measured by
/// `tests/run/executor_primary_node_session.c`). The slot cannot answer the
/// question, because a legacy node carries slot 0 too; the reference says how
/// the node was bound. ONE decode, because nine copies of a predicate that is
/// right by accident is how issue 1384 happened.
fn registration_node_id(node: crate::node::rclc_node_ref_t) -> Option<nros_node::executor::NodeId> {
    (node.is_bound() && node.executor_bound)
        .then(|| nros_node::executor::NodeId::from_raw(node.node_id))
}

/// RFC-0128 D8 (phase-554 W3 + W3.b, ruled 2026-11-14) -- refuse an entity
/// whose node was never bound to the executor.
///
/// An unbound node (`rclc_node_init_default` with no `rclc_executor_node_init`)
/// has no node record, so its entities would be announced under some other
/// node -- the image's primary node, or the executor's own label. The user
/// ruled that writing retired: every entity's node is bound, and the refusal
/// says how in plain words. `bound_nodes` only shapes the message.
fn refuse_unbound(
    node_id: Option<nros_node::executor::NodeId>,
    bound_nodes: usize,
    call: &str,
) -> Result<Option<nros_node::executor::NodeId>, rcl_ret_t> {
    if node_id.is_none() {
        if bound_nodes > 0 {
            nros_log::log_error!(
                nros_log::get_logger("nros-c"),
                "{}: this entity's node was not bound to the executor, but the executor \
                 already has {} node(s) bound with rclc_executor_node_init. Bind every node \
                 with rclc_executor_node_init before creating its entities.",
                call,
                bound_nodes
            );
        } else {
            nros_log::log_error!(
                nros_log::get_logger("nros-c"),
                "{}: this entity's node was not bound to the executor. Create the node \
                 with rclc_executor_node_init(&executor, &node, name, options) instead of \
                 rclc_node_init_default, then create its entities.",
                call
            );
        }
        return Err(RCL_RET_INVALID_ARGUMENT);
    }
    Ok(node_id)
}

/// [`registration_node_id`] for a caller holding a live node (`None` = the
/// legacy single-node path, a NULL `node`).
fn registration_node_id_of(
    node: Option<&crate::node::rcl_node_t>,
) -> Option<nros_node::executor::NodeId> {
    node.filter(|n| n.is_executor_bound())
        .map(|n| nros_node::executor::NodeId::from_raw(n.node_id))
}

// ============================================================================
// C types (kept for API compatibility)
// ============================================================================

/// One registered handle, as a trigger predicate sees it.
///
/// This is the array element `rclc_executor_trigger_t` walks — rclc's
/// `rclc_executor_handle_t` narrowed to the two things a trigger may
/// legitimately read. It deliberately does NOT take rclc's name (an
/// upstream name may be adopted only if the contract is the same), so a ported
/// custom trigger that reaches for `handles[i].subscription` fails to COMPILE
/// rather than reading a field that is not there.
///
/// The array exists so `rclc_executor_trigger_one` can
/// compare its `obj` against the ENTITY POINTER, which is upstream's contract.
/// The previous shape passed only a `const bool *` readiness array, which
/// carried no entity identity at all — see `rclc_executor_trigger_one`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rclc_executor_trigger_handle_t {
    /// The entity this handle was registered from: the `rcl_subscription_t *`,
    /// `rcl_timer_t *`, `rcl_service_t *`, `rcl_client_t *`,
    /// `rcl_guard_condition_t *`, `rcl_action_server_t *` or
    /// `rcl_action_client_t *` that was passed to the matching
    /// `nros_executor_add_*` / `rclc_executor_add_*` call.
    ///
    /// NULL for a handle whose registering entity is not a C object (nothing in
    /// the current surface), which a trigger must treat as "matches nothing".
    pub entity: *mut core::ffi::c_void,
    /// Whether this handle has data to process in the cycle being decided.
    pub data_available: bool,
}

/// Trigger function type for executor.
///
/// A trigger function receives the executor's registered handles, each carrying
/// its entity pointer and whether it has data this cycle. It returns true if
/// the executor should process callbacks.
///
/// Mirrors rclc's `rclc_executor_trigger_t`
/// (`bool (*)(rclc_executor_handle_t *, unsigned int, void *)`), with our
/// narrower handle element and a `size_t` count.
///
/// # Parameters
/// * `handles` - Pointer to an array of `size` registered handles
/// * `size` - Number of elements in the array
/// * `obj` - User-provided object pointer (rclc's `trigger_object`)
///
/// # Returns
/// * `true` if executor should process callbacks
/// * `false` if executor should skip processing
pub type rclc_executor_trigger_t = Option<
    unsafe extern "C" fn(
        handles: *const rclc_executor_trigger_handle_t,
        size: usize,
        obj: *mut core::ffi::c_void,
    ) -> bool,
>;

/// Callback invocation mode
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_executor_handle_invocation_t {
    /// Only invoke callback when new data is available
    ON_NEW_DATA = 0,
    /// Always invoke callback (even with NULL data)
    ALWAYS = 1,
}

/// Executor data communication semantics
///
/// Defines when data is taken from DDS during spin operations.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_executor_semantics_t {
    /// RCLCPP executor semantics: Data is taken from DDS just before
    /// the corresponding callback is called.
    RCLCPP_EXECUTOR = 0,
    /// Logical Execution Time (LET) semantics: At one sampling point,
    /// new data of all ready subscriptions are taken from DDS.
    /// During sequential processing, the data from that sampling point
    /// is used. New data arriving after the sampling point is not
    /// considered until the next spin iteration.
    LET = 1,
}

/// Executor state
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_executor_state_t {
    /// Not initialized
    RCLC_EXECUTOR_STATE_UNINITIALIZED = 0,
    /// Initialized and ready
    RCLC_EXECUTOR_STATE_INITIALIZED = 1,
    /// Currently spinning
    RCLC_EXECUTOR_STATE_SPINNING = 2,
    /// Shutdown
    RCLC_EXECUTOR_STATE_SHUTDOWN = 3,
}

/// Executor structure.
///
/// The executor delegates all dispatch logic to an internal
/// executor. The C struct retains state, timeout, and
/// per-type counters for API compatibility.
///
/// The internal executor is stored inline in `_opaque` — no heap
/// allocation is needed. The storage size is computed at build time
/// from `NROS_EXECUTOR_MAX_CBS` and `NROS_EXECUTOR_ARENA_BYTES`.
#[repr(C)]
pub struct rclc_executor_t {
    /// Current state
    pub state: rclc_executor_state_t,
    /// Timeout in nanoseconds for spin_some
    pub timeout_ns: u64,
    /// Data communication semantics
    pub semantics: rclc_executor_semantics_t,
    /// Pointer to support context
    pub support: *const rclc_support_t,
    /// Trigger function (NULL = default "any" trigger)
    pub trigger: rclc_executor_trigger_t,
    /// User context for trigger function
    pub trigger_context: *mut core::ffi::c_void,
    /// Number of handles registered
    pub handle_count: usize,
    /// Maximum handles (configured at init)
    pub max_handles: usize,
    /// Number of subscription handles
    pub subscription_count: usize,
    /// Number of timer handles
    pub timer_count: usize,
    /// Number of service handles
    pub service_count: usize,
    /// Next invocation time in nanoseconds for drift-compensated spin_period
    pub invocation_time_ns: u64,
    /// Reentrancy guard: set to `true` while `spin_once` is dispatching
    /// callbacks. Blocking helpers (`rclc_client_call`, `rclc_action_send_goal`,
    /// etc.) check this flag and return `RCLC_RET_REENTRANT` if set.
    pub in_dispatch: bool,
    /// Entity pointer per registered handle slot, indexed by the executor's
    /// handle id.
    ///
    /// Written by every `..._add_*` that registers a handle, read only when
    /// building the [`rclc_executor_trigger_handle_t`] array a trigger
    /// predicate walks. This is the storage that makes
    /// `rclc_executor_trigger_one`'s upstream contract — "fire iff `obj` is one
    /// of MY entities and that entity has data" — expressible at all: the
    /// readiness array alone carries no entity identity.
    ///
    /// NULL means "no entity recorded for this slot".
    ///
    /// Placed BEFORE `_opaque` on purpose. No C code reads it — it is written
    /// and read only here, at the Rust layout's offsets — and every field a C
    /// caller does read sits above it, so a committed fallback config header
    /// that states a different `NROS_EXECUTOR_MAX_HANDLES` (the NuttX snapshot
    /// states the 64-handle ceiling) only changes how much slack the C object
    /// carries, exactly like the `_opaque` bounds.
    pub _handle_entities: [*mut core::ffi::c_void; NROS_EXECUTOR_MAX_HANDLES],
    /// NULL for an executor `rclc_executor_init` built. Non-NULL
    /// when a HOST owns the executor (`host_executor_init`: the C++ binding's
    /// context embeds this struct), pointing at the executor in `_opaque`.
    /// `rclc_executor_fini` then drops nothing; the host does. Internal; no C
    /// code reads it.
    pub _host: *mut core::ffi::c_void,
    /// Inline opaque storage for the executor.
    /// Managed by rclc_executor_init/fini — no heap allocation needed.
    pub _opaque: [u64; EXECUTOR_OPAQUE_U64S],
}

impl Default for rclc_executor_t {
    fn default() -> Self {
        Self {
            state: rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED,
            timeout_ns: 100_000_000, // 100ms default
            semantics: rclc_executor_semantics_t::RCLCPP_EXECUTOR,
            support: ptr::null(),
            trigger: None,
            trigger_context: ptr::null_mut(),
            handle_count: 0,
            max_handles: NROS_EXECUTOR_MAX_HANDLES,
            subscription_count: 0,
            timer_count: 0,
            service_count: 0,
            invocation_time_ns: 0,
            in_dispatch: false,
            _handle_entities: [ptr::null_mut(); NROS_EXECUTOR_MAX_HANDLES],
            _host: ptr::null_mut(),
            #[allow(clippy::large_stack_arrays)] // Intentional: inline opaque storage avoids heap
            _opaque: [0u64; EXECUTOR_OPAQUE_U64S],
        }
    }
}

/// Get a zero-initialized executor.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_executor_get_zero_initialized_executor() -> rclc_executor_t {
    rclc_executor_t::default()
}

/// Initialize an executor — rclc's signature.
///
/// `rclc_executor_init(&executor, &support.context, n, &allocator)`, as an
/// rclc program writes it. `context` must be the `context` member of an
/// initialised `rclc_support_t`; that support's session is the one the
/// executor drives. `allocator` must be NULL or `rcl_get_default_allocator()`'s
/// (the executor lives in its own `_opaque`; nothing is allocated).
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if `executor` is NULL, `number_of_handles` is
///   0, or `allocator` is one we would have to ignore
/// * `RCL_RET_NOT_INIT` if `context` names no initialised support
///
/// # Safety
/// `executor` must be valid for writes; `context` and `allocator` NULL or
/// readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_init(
    executor: *mut rclc_executor_t,
    context: *mut crate::support::rcl_context_t,
    number_of_handles: usize,
    allocator: *const crate::allocator::rcl_allocator_t,
) -> rcl_ret_t {
    if executor.is_null() || !unsafe { crate::allocator::allocator_is_accepted(allocator) } {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let Some(support) = (unsafe { crate::support::support_of_context(context) }) else {
        return if context.is_null() {
            RCL_RET_INVALID_ARGUMENT
        } else {
            RCL_RET_NOT_INIT
        };
    };
    unsafe { executor_init_on_support(executor, support, number_of_handles) }
}

/// The body of [`rclc_executor_init`], once the context has named its support.
///
/// # Safety
/// `executor` and `support` must be valid pointers.
pub(crate) unsafe fn executor_init_on_support(
    executor: *mut rclc_executor_t,
    support: *const rclc_support_t,
    max_handles: usize,
) -> rcl_ret_t {
    validate_not_null!(executor, support);

    if max_handles == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let executor = &mut *executor;
    let support_ref = &*support;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED,
        RCLC_RET_BAD_SEQUENCE
    );
    validate_state!(
        support_ref,
        rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED
    );

    // Create the internal nros-node executor using a borrowed session pointer.
    // Written directly into inline opaque storage — no heap allocation.
    let session_ptr = support_ref.get_session_ptr();
    if session_ptr.is_null() {
        return RCL_RET_NOT_INIT;
    }
    // Issue 1970 -- an image whose executors are sized per sched task carries no
    // inline backing, so there is nothing here to carve one from. The sched task
    // runner opens every executor such an image has, each over its own backing.
    let Some(inline_sizing) = nros_node::INLINE_SIZING else {
        // issue 1970
        nros_log::log_error!(
            nros_log::get_logger("nros-c"),
            "rclc_executor_init: this image sizes its executors per sched task and \
             carries no inline executor backing; its executors are opened by the sched task \
             runner"
        );
        return RCL_RET_ERROR;
    };

    // `mut` only needed under `target_os = "linux"` where the
    // env-var-driven primary-identity block below mutates it;
    // on `no_std` (FreeRTOS / NuttX / ThreadX) the mutation
    // path compiles out and `-D unused-mut` would otherwise
    // hard-fail every cmake build of the C examples.
    // phase-271 — carve the per-entry backing from the tail of this same
    // (pinned, caller-owned, never-moved) `_opaque` buffer, then write the
    // executor header at offset 0. No heap. SAFETY: `_opaque` is sized for
    // `ExecutorInlineStorage` (asserted above); the buffer outlives the executor
    // (C owns it for the program) so treating the backing as `&'static mut` is
    // sound, and the header/backing sub-regions are disjoint.
    let inline = executor._opaque.as_mut_ptr() as *mut nros_node::ExecutorInlineStorage;
    let backing: &'static mut [core::mem::MaybeUninit<u64>] =
        core::slice::from_raw_parts_mut((*inline).backing.as_mut_ptr(), EXECUTOR_BACKING_U64S);
    #[allow(unused_mut)]
    let mut rust_exec = CExecutor::from_session_ptr_in(session_ptr, backing, inline_sizing);
    // Phase 156 — populate executor's primary identity fields
    // so `NodeBuilder::resolve_session_slot` can return slot 0
    // when a C-side `rclc_executor_node_init(rmw_name, ...)`
    // names the same backend the support session opened
    // against. Mirror env-var resolution `open_session` uses so
    // primary picks line up.
    // phase-359 W10 — reading `$NROS_RMW` is the process environment, which
    // every Linux process has (stage B: through `getenv`, `std` or not), the
    // same reader the boot config above resolved through.
    #[cfg(target_os = "linux")]
    {
        // issue 0687 — the shared selector. This used to read `$NROS_RMW`
        // directly AND pass an empty string through as the identity when it was
        // unset; `rmw_selector` reports unset as `None`, and the
        // `unwrap_or_default` below preserves the empty-identity behaviour the
        // C path expects.
        let name = nros::rmw_selector().unwrap_or_default();
        let name = name.as_str();
        let support_locator =
            core::str::from_utf8_unchecked(&support_ref.locator[..support_ref.locator_len]);
        rust_exec.set_primary_identity(name, support_locator);
        // Issue 0656 — the domain, beside the identity, for the same reason.
        // `from_session_ptr_in` takes a session and no config, so the executor
        // floors its domain to 0; every entity the C binding declares through
        // an executor path then lands on `0/…` however `ROS_DOMAIN_ID` was set.
        // MEASURED, not reasoned: with the executor fix alone, a rebuilt
        // `c_action_server` under `ROS_DOMAIN_ID=42` still declared
        // `0/fibonacci/_action/…` on a live `rmw_zenohd`.
        rust_exec.set_domain_id(u32::from(support_ref.domain_id));
    }
    ptr::write(executor._opaque.as_mut_ptr() as *mut CExecutor, rust_exec);

    // Issue 1385 — hand the backend the runtime wake callback, which is what
    // the three Rust `Executor::open*` paths do and what this one did not.
    // Without it `has_async_wake` stays false for the life of every C
    // executor, on every backend that implements the slot (zenoh, cyclone),
    // and `spin_once` takes the `else` arm: `drive_io(full timeout)`. An
    // arrival signalled from a backend worker thread or an ISR — rather than
    // from the recv we are parked in — then cannot cut the wait short, and the
    // executor spends the caller's whole budget.
    //
    // AFTER the `ptr::write`, deliberately. The context the backend is handed
    // is `Arc::as_ptr(&wake_ctx)` — a heap block, so it would survive the move
    // — but taking it from the executor at its FINAL address removes the
    // question instead of answering it in a comment.
    //
    // The matching clear is the executor's own (`clear_wake_signal`, run from
    // `Drop`), and it landed FIRST: `rclc_executor_fini` `drop_in_place`s this
    // executor and then ZERO-FILLS `_opaque` while the borrowed session lives
    // on in `rclc_support_t`, so installing without a clear is not a smaller
    // bug than the one being fixed — it is a use-after-free with an arbitrary
    // window.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    get_executor(executor).install_wake_signal_on_primary();

    executor.max_handles = max_handles.min(NROS_EXECUTOR_MAX_HANDLES);
    executor.handle_count = 0;
    executor._handle_entities = [ptr::null_mut(); NROS_EXECUTOR_MAX_HANDLES];
    executor.support = support;
    executor.timeout_ns = 100_000_000; // 100ms default
    executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;

    RCL_RET_OK
}

/// Set the executor timeout.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_set_timeout(
    executor: *mut rclc_executor_t,
    timeout_ns: u64,
) -> rcl_ret_t {
    validate_not_null!(executor);

    let executor = &mut *executor;

    if executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }

    executor.timeout_ns = timeout_ns;
    RCL_RET_OK
}

/// Session-level connectivity probe.
///
/// Sends a wire-level round-trip ("is the peer / agent / router
/// reachable?") and waits up to `timeout_ms`. Mirrors micro-ROS's
/// `rmw_uros_ping_agent`. Useful for reconnect-on-link-loss
/// patterns: bare-metal code calls `ping(100)` periodically and
/// tears down / re-opens the session on timeout.
///
/// # Returns
/// * `RCL_RET_OK` — peer responded within budget.
/// * `RCL_RET_TIMEOUT` — no reply before `timeout_ms`.
/// * `RCL_RET_UNSUPPORTED` — active backend can't probe.
/// * `RCL_RET_NOT_INIT` — executor not initialised.
/// * `RCL_RET_INVALID_ARGUMENT` — `executor` is NULL.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_ping(
    executor: *mut rclc_executor_t,
    timeout_ms: i32,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        let mut exec = get_executor(exec_t);
        match exec.ping(timeout_ms) {
            Ok(()) => RCL_RET_OK,
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Timeout)) => {
                RCL_RET_TIMEOUT
            }
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = timeout_ms;
        RCL_RET_UNSUPPORTED
    }
}

/// Visit one node on the graph.
///
/// `node_namespace` is a ROS namespace (`"/"`, `"/demo"`). `enclave` is NULL
/// where the backend does not track one, which is what lets one call answer
/// both `rmw_get_node_names` and `rmw_get_node_names_with_enclaves`.
///
/// Every string is BORROWED for the duration of the call — copy anything you
/// keep. Return `false` to stop the enumeration early.
pub type rclc_node_visit_fn = Option<
    unsafe extern "C" fn(
        ctx: *mut core::ffi::c_void,
        node_name: *const core::ffi::c_char,
        node_namespace: *const core::ffi::c_char,
        enclave: *const core::ffi::c_char,
    ) -> bool,
>;

/// Visit one name and the types on it.
///
/// `types_count` may legitimately be 0 on a partially discovered graph:
/// reporting the name without a type beats dropping it. Strings are BORROWED.
/// Return `false` to stop.
pub type rclc_names_and_types_visit_fn = Option<
    unsafe extern "C" fn(
        ctx: *mut core::ffi::c_void,
        name: *const core::ffi::c_char,
        types: *const *const core::ffi::c_char,
        types_count: usize,
    ) -> bool,
>;

/// Every node on the graph, with its namespace.
///
/// A VISITOR rather than an out-array: upstream's `rcutils_string_array_t`
/// allocates two levels deep, there is no allocator here, and a
/// caller-provided buffer needs a bound the caller cannot know. Peak extra
/// memory is one entry, and a caller with its own limit stops by returning
/// `false`.
///
/// **Reports what has been DISCOVERED; never blocks.** The first call after
/// startup legitimately sees a partial graph — the backend keeps a standing
/// query fed by the spin loop. Poll rather than calling once and concluding: an
/// empty enumeration means "nobody seen yet", never "nobody exists".
///
/// # Returns
/// * `RCL_RET_OK` — enumeration ran (possibly visiting nothing).
/// * `RCL_RET_UNSUPPORTED` — this backend has no graph. DISTINCT from an
///   empty graph, deliberately.
/// * `RCL_RET_NOT_INIT` — executor not initialised.
/// * `RCL_RET_INVALID_ARGUMENT` — `executor` or `visit` is NULL.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `visit` must be callable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_node_names(
    executor: *mut rclc_executor_t,
    visit: rclc_node_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let Some(visit) = visit else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        const NAME_MAX: usize = 256;
        let mut exec = get_executor(exec_t);
        let mut cb = |name: &str, ns: &str, enclave: Option<&str>| -> bool {
            // NUL-terminated on the stack: the C contract borrows for the call
            // only, so nothing is allocated on either side of the seam. A name
            // that does not fit is SKIPPED rather than truncated — a truncated
            // node name is a different, plausible node.
            let mut name_buf = [0u8; NAME_MAX];
            let mut ns_buf = [0u8; NAME_MAX];
            let mut enc_buf = [0u8; NAME_MAX];
            if name.len() >= NAME_MAX || ns.len() >= NAME_MAX {
                return true;
            }
            name_buf[..name.len()].copy_from_slice(name.as_bytes());
            ns_buf[..ns.len()].copy_from_slice(ns.as_bytes());
            let enc_ptr = match enclave {
                Some(e) if e.len() < NAME_MAX => {
                    enc_buf[..e.len()].copy_from_slice(e.as_bytes());
                    enc_buf.as_ptr() as *const core::ffi::c_char
                }
                _ => core::ptr::null(),
            };
            visit(
                ctx,
                name_buf.as_ptr() as *const core::ffi::c_char,
                ns_buf.as_ptr() as *const core::ffi::c_char,
                enc_ptr,
            )
        };
        match exec.get_node_names(&mut cb) {
            Ok(()) => RCL_RET_OK,
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (visit, ctx);
        RCL_RET_UNSUPPORTED
    }
}

/// Every topic on the graph, with the types on it.
///
/// Called once per distinct TOPIC: a topic carrying two types is one call with
/// two entries, not two calls. `types_count` may legitimately be 0 on a
/// partially discovered graph — reporting the name without a type beats
/// dropping it.
///
/// Same discovery caveat as `rclc_executor_get_node_names`: an empty
/// enumeration means "nobody seen yet", not "nobody exists".
///
/// # Returns
/// * `RCL_RET_OK` — enumeration ran (possibly visiting nothing).
/// * `RCL_RET_UNSUPPORTED` — this backend has no graph.
/// * `RCL_RET_NOT_INIT` — executor not initialised.
/// * `RCL_RET_INVALID_ARGUMENT` — `executor` or `visit` is NULL.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `visit` must be callable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_topic_names_and_types(
    executor: *mut rclc_executor_t,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_names_and_types_impl(executor, visit, ctx, NamesAndTypesKind::Topics)
}

/// Every service on the graph, with its types. As
/// `rclc_executor_get_topic_names_and_types`, over servers and clients.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `visit` must be callable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_service_names_and_types(
    executor: *mut rclc_executor_t,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_names_and_types_impl(executor, visit, ctx, NamesAndTypesKind::Services)
}

/// How many publishers are visible on `topic_name`.
///
/// `topic_name` is a ROS name (`"/chatter"`). The count reflects what has been
/// DISCOVERED, so it can be low right after startup and is never a proof of
/// absence.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `topic_name` must be a valid NUL-terminated string.
/// * `out_count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_count_publishers(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> rcl_ret_t {
    nros_executor_count_impl(executor, topic_name, out_count, CountKind::Publishers)
}

/// How many subscribers are visible on `topic_name`. See
/// `rclc_executor_count_publishers` for the caveats.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `topic_name` must be a valid NUL-terminated string.
/// * `out_count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_count_subscribers(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> rcl_ret_t {
    nros_executor_count_impl(executor, topic_name, out_count, CountKind::Subscribers)
}

/// How many service CLIENTS are visible on `service_name`,
/// upstream (Jazzy) `rcl_count_clients`, under the executor receiver every
/// graph verb here uses (`rclc_executor_count_publishers`). `service_name` is a
/// ROS name (`"/add_two_ints"`); same caveats as the publisher count, and a
/// backend with no graph returns `RCL_RET_UNSUPPORTED`, never a 0.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `service_name` must be a valid NUL-terminated string.
/// * `out_count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_count_clients(
    executor: *mut rclc_executor_t,
    service_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> rcl_ret_t {
    nros_executor_count_impl(executor, service_name, out_count, CountKind::Clients)
}

/// How many service SERVERS are visible on `service_name`,
/// upstream (Jazzy) `rcl_count_services`. See `rclc_executor_count_clients`.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `service_name` must be a valid NUL-terminated string.
/// * `out_count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_count_services(
    executor: *mut rclc_executor_t,
    service_name: *const core::ffi::c_char,
    out_count: *mut usize,
) -> rcl_ret_t {
    nros_executor_count_impl(executor, service_name, out_count, CountKind::Services)
}

/// Block until at least `count` publishers are visible on
/// `topic_name`, or `timeout_ms` elapses. Upstream's `rcl_wait_for_publishers`.
///
/// The startup-ordering primitive one entity kind over from
/// [`rclc_client_wait_for_service`](crate::service::rclc_client_wait_for_service),
/// and built the same way: a spin on the discovery count, so other
/// subscriptions and timers keep making progress while it waits (a
/// blocking helper takes the executor and drives it, which is what makes
/// the timeout reliable on a single-threaded transport).
///
/// This is the one BLOCKING member of the graph family, and it does not
/// weaken the family's contract — it composes it. `rclc_executor_count_publishers`
/// underneath still reports only what has been DISCOVERED and still never
/// blocks; what waits is this loop, by polling it.
///
/// A backend that cannot see the graph at all (XRCE) returns
/// `RCL_RET_UNSUPPORTED` IMMEDIATELY rather than waiting out the budget.
/// That differs deliberately from `rclc_client_wait_for_service`, which waits
/// and reports `RCL_RET_TIMEOUT`: for a service probe,
/// not-yet-answerable is a transient; for the graph it is permanent, and
/// spending the budget to say `TIMEOUT` would report "none appeared" for a
/// backend that cannot see publishers at all — collapsing "cannot tell you"
/// into "not there", which is the distinction the divergence catalog exists to keep.
///
/// `count == 0` returns `RCL_RET_OK` immediately without asking the backend:
/// "at least zero" is true of every graph and needs no discovery.
///
/// # Returns
/// * `RCL_RET_OK` — at least `count` publishers are visible.
/// * `RCL_RET_TIMEOUT` — `timeout_ms` elapsed with fewer than `count`.
/// * `RCL_RET_UNSUPPORTED` — the backend cannot read the graph.
/// * `RCLC_RET_REENTRANT` — called from inside a dispatch.
/// * `RCL_RET_NOT_INIT` — executor not initialised.
/// * `RCL_RET_INVALID_ARGUMENT` — `executor` or `topic_name` is null.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `topic_name` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_wait_for_publishers(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    count: usize,
    timeout_ms: u32,
) -> rcl_ret_t {
    nros_executor_wait_for_endpoints_impl(executor, topic_name, count, timeout_ms, true)
}

/// Block until at least `count` subscribers are visible on
/// `topic_name`. Upstream's `rcl_wait_for_subscribers`. See
/// `rclc_executor_wait_for_publishers` for the contract, the return codes,
/// and why a backend with no graph answers immediately.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `topic_name` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_wait_for_subscribers(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    count: usize,
    timeout_ms: u32,
) -> rcl_ret_t {
    nros_executor_wait_for_endpoints_impl(executor, topic_name, count, timeout_ms, false)
}

/// The shared body of the two `wait_for_*` entry points.
///
/// Written as a private helper with the two entry points LONGHAND above, for
/// the reason `NamesAndTypesKind` documents: cbindgen does not expand macros,
/// so a macro-generated `#[no_mangle]` function gets no header declaration and
/// is uncallable from C.
///
/// The WAIT itself is the Rust `Executor::wait_for_publishers` /
/// `wait_for_subscribers` — RFC-0019/0020, behaviour in Rust and a thin
/// wrapper in C. This function translates pointers and error codes and does
/// not decide anything.
unsafe fn nros_executor_wait_for_endpoints_impl(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    count: usize,
    timeout_ms: u32,
    publishers: bool,
) -> rcl_ret_t {
    validate_not_null!(executor);
    if topic_name.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    // RFC-0021's reentrancy guard: this helper drives the executor, so
    // calling it from inside a callback would re-enter the dispatch loop.
    if let Err(ret) = unsafe { refuse_in_dispatch(exec_t) } {
        return ret;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        let Ok(topic) = core::ffi::CStr::from_ptr(topic_name).to_str() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let timeout = core::time::Duration::from_millis(timeout_ms as u64);
        let mut exec = get_executor(exec_t);
        let r = if publishers {
            exec.wait_for_publishers(topic, count, timeout)
        } else {
            exec.wait_for_subscribers(topic, count, timeout)
        };
        match r {
            Ok(true) => RCL_RET_OK,
            Ok(false) => RCL_RET_TIMEOUT,
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (topic_name, count, timeout_ms, publishers);
        RCL_RET_UNSUPPORTED
    }
}

/// Which enumeration `nros_executor_names_and_types_impl` runs.
///
/// The four entry points above are written LONGHAND, not generated by a macro,
/// and that is deliberate: cbindgen does not expand macros, so a
/// macro-generated `#[no_mangle]` function gets no header declaration and is
/// uncallable from C — which is the entire point of these. Measured, not
/// assumed: the macro version compiled, passed `just check c`, and produced
/// zero lines in `nros_generated.h`. The shared body lives in a private helper
/// instead, so there is still one implementation.
#[cfg(feature = "rmw-cffi")]
enum NamesAndTypesKind {
    Topics,
    Services,
}

#[cfg(feature = "rmw-cffi")]
enum CountKind {
    Publishers,
    Subscribers,
    Clients,
    Services,
}

/// The shared body for the two names-and-types entry points.
///
/// # Safety
/// Same contract as its callers.
unsafe fn nros_executor_names_and_types_impl(
    executor: *mut rclc_executor_t,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
    #[allow(unused_variables)] kind: NamesAndTypesKind,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let Some(visit) = visit else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        const NAME_MAX: usize = 256;
        const TYPES_MAX: usize = 8;
        let mut exec = get_executor(exec_t);
        let mut cb = |name: &str, types: &[&str]| -> bool {
            // NUL-terminated on the stack; the C contract borrows for the call
            // only. A name or type that does not fit is SKIPPED rather than
            // truncated — a truncated type name is a different, plausible type.
            let mut name_buf = [0u8; NAME_MAX];
            if name.len() >= NAME_MAX {
                return true;
            }
            name_buf[..name.len()].copy_from_slice(name.as_bytes());
            let mut type_bufs = [[0u8; NAME_MAX]; TYPES_MAX];
            let mut ptrs: [*const core::ffi::c_char; TYPES_MAX] = [core::ptr::null(); TYPES_MAX];
            let mut n = 0usize;
            for t in types.iter().take(TYPES_MAX) {
                if t.len() >= NAME_MAX {
                    continue;
                }
                type_bufs[n][..t.len()].copy_from_slice(t.as_bytes());
                ptrs[n] = type_bufs[n].as_ptr() as *const core::ffi::c_char;
                n += 1;
            }
            visit(
                ctx,
                name_buf.as_ptr() as *const core::ffi::c_char,
                ptrs.as_ptr(),
                n,
            )
        };
        let r = match kind {
            NamesAndTypesKind::Topics => exec.get_topic_names_and_types(&mut cb),
            NamesAndTypesKind::Services => exec.get_service_names_and_types(&mut cb),
        };
        match r {
            Ok(()) => RCL_RET_OK,
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (visit, ctx);
        RCL_RET_UNSUPPORTED
    }
}

/// The shared body for the four count entry points (the name is a topic for
/// the first two, a service for the issue-1978 pair).
///
/// # Safety
/// Same contract as its callers.
unsafe fn nros_executor_count_impl(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    out_count: *mut usize,
    #[allow(unused_variables)] kind: CountKind,
) -> rcl_ret_t {
    validate_not_null!(executor);
    if topic_name.is_null() || out_count.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        let Ok(topic) = core::ffi::CStr::from_ptr(topic_name).to_str() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        let mut exec = get_executor(exec_t);
        let r = match kind {
            CountKind::Publishers => exec.count_publishers(topic),
            CountKind::Subscribers => exec.count_subscribers(topic),
            CountKind::Clients => exec.count_clients(topic),
            CountKind::Services => exec.count_services(topic),
        };
        match r {
            Ok(n) => {
                *out_count = n;
                RCL_RET_OK
            }
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (topic_name, out_count);
        RCL_RET_UNSUPPORTED
    }
}

/// Visit one discovered endpoint on a topic.
///
/// Strings are BORROWED for the duration of the call. Return `false` to stop.
///
/// No QoS: the GRANTED profile is what would answer "why is nothing arriving",
/// no backend can read one back yet, and reporting the remote's DECLARED
/// profile instead would be a confident wrong answer.
#[repr(C)]
pub struct rclc_endpoint_info_t {
    /// Node that owns the endpoint.
    pub node_name: *const core::ffi::c_char,
    /// That node's namespace.
    pub node_namespace: *const core::ffi::c_char,
    /// Fully-qualified type on the wire, e.g. `"std_msgs/msg/Int32"`.
    pub topic_type: *const core::ffi::c_char,
    /// `true` for a publisher, `false` for a subscription.
    pub is_publisher: bool,
    /// 24-byte identity; all-zero when the backend has none.
    pub endpoint_gid: [u8; 24],
}

/// Visit one endpoint. Return `false` to stop.
pub type rclc_endpoint_info_visit_fn = Option<
    unsafe extern "C" fn(ctx: *mut core::ffi::c_void, info: *const rclc_endpoint_info_t) -> bool,
>;

/// The shared body for the four `*_by_node` entry points.
///
/// # Safety
/// Same contract as its callers.
unsafe fn nros_executor_by_node_impl(
    executor: *mut rclc_executor_t,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
    #[allow(unused_variables)] kind: u8,
) -> rcl_ret_t {
    validate_not_null!(executor);
    if node_name.is_null() || node_namespace.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let Some(visit) = visit else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        let (Ok(name), Ok(ns)) = (
            core::ffi::CStr::from_ptr(node_name).to_str(),
            core::ffi::CStr::from_ptr(node_namespace).to_str(),
        ) else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        const NAME_MAX: usize = 256;
        const TYPES_MAX: usize = 8;
        let mut exec = get_executor(exec_t);
        let mut cb = |n: &str, types: &[&str]| -> bool {
            let mut name_buf = [0u8; NAME_MAX];
            if n.len() >= NAME_MAX {
                return true;
            }
            name_buf[..n.len()].copy_from_slice(n.as_bytes());
            let mut type_bufs = [[0u8; NAME_MAX]; TYPES_MAX];
            let mut ptrs: [*const core::ffi::c_char; TYPES_MAX] = [core::ptr::null(); TYPES_MAX];
            let mut count = 0usize;
            for t in types.iter().take(TYPES_MAX) {
                if t.len() >= NAME_MAX {
                    continue;
                }
                type_bufs[count][..t.len()].copy_from_slice(t.as_bytes());
                ptrs[count] = type_bufs[count].as_ptr() as *const core::ffi::c_char;
                count += 1;
            }
            visit(
                ctx,
                name_buf.as_ptr() as *const core::ffi::c_char,
                ptrs.as_ptr(),
                count,
            )
        };
        let r = match kind {
            0 => exec.get_publisher_names_and_types_by_node(name, ns, &mut cb),
            1 => exec.get_subscription_names_and_types_by_node(name, ns, &mut cb),
            2 => exec.get_service_names_and_types_by_node(name, ns, &mut cb),
            _ => exec.get_client_names_and_types_by_node(name, ns, &mut cb),
        };
        match r {
            Ok(()) => RCL_RET_OK,
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (node_name, node_namespace, visit, ctx);
        RCL_RET_UNSUPPORTED
    }
}

/// What one named node PUBLISHES, with the types.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `node_name` / `node_namespace` must be valid NUL-terminated strings.
/// * `visit` must be callable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_publisher_names_and_types_by_node(
    executor: *mut rclc_executor_t,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_by_node_impl(executor, node_name, node_namespace, visit, ctx, 0)
}

/// What one named node SUBSCRIBES to, with the types.
///
/// **`subscriber`, not `subscription`** — rcl spells it
/// `rcl_get_subscriber_names_and_types_by_node`, and the C surface takes its
/// vocabulary from rcl so a user porting C ROS 2 code types what they already
/// know. The C++ and Rust surfaces say `subscription` because rclcpp and rclrs
/// do. Three layers, three upstreams, one word each — not drift.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `node_name` / `node_namespace` must be valid NUL-terminated strings.
/// * `visit` must be callable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_subscriber_names_and_types_by_node(
    executor: *mut rclc_executor_t,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_by_node_impl(executor, node_name, node_namespace, visit, ctx, 1)
}

/// What services one named node SERVES, with the types.
///
/// # Safety
/// As `rclc_executor_get_publisher_names_and_types_by_node`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_service_names_and_types_by_node(
    executor: *mut rclc_executor_t,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_by_node_impl(executor, node_name, node_namespace, visit, ctx, 2)
}

/// What services one named node CALLS, with the types.
///
/// # Safety
/// As `rclc_executor_get_publisher_names_and_types_by_node`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_client_names_and_types_by_node(
    executor: *mut rclc_executor_t,
    node_name: *const core::ffi::c_char,
    node_namespace: *const core::ffi::c_char,
    visit: rclc_names_and_types_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_by_node_impl(executor, node_name, node_namespace, visit, ctx, 3)
}

/// The shared body for the two `*_info_by_topic` entry points.
///
/// # Safety
/// Same contract as its callers.
unsafe fn nros_executor_endpoint_info_impl(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    visit: rclc_endpoint_info_visit_fn,
    ctx: *mut core::ffi::c_void,
    #[allow(unused_variables)] publishers: bool,
) -> rcl_ret_t {
    validate_not_null!(executor);
    if topic_name.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let Some(visit) = visit else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let exec_t = &mut *executor;
    if exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || exec_t.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    #[cfg(feature = "rmw-cffi")]
    {
        let Ok(topic) = core::ffi::CStr::from_ptr(topic_name).to_str() else {
            return RCL_RET_INVALID_ARGUMENT;
        };
        const NAME_MAX: usize = 256;
        let mut exec = get_executor(exec_t);
        let mut cb = |info: &nros_rmw::GraphEndpointInfo<'_>| -> bool {
            let mut name_buf = [0u8; NAME_MAX];
            let mut ns_buf = [0u8; NAME_MAX];
            let mut ty_buf = [0u8; NAME_MAX];
            if info.node_name.len() >= NAME_MAX
                || info.node_namespace.len() >= NAME_MAX
                || info.topic_type.len() >= NAME_MAX
            {
                return true; // skip, never truncate
            }
            name_buf[..info.node_name.len()].copy_from_slice(info.node_name.as_bytes());
            ns_buf[..info.node_namespace.len()].copy_from_slice(info.node_namespace.as_bytes());
            ty_buf[..info.topic_type.len()].copy_from_slice(info.topic_type.as_bytes());
            let c_info = rclc_endpoint_info_t {
                node_name: name_buf.as_ptr() as *const core::ffi::c_char,
                node_namespace: ns_buf.as_ptr() as *const core::ffi::c_char,
                topic_type: ty_buf.as_ptr() as *const core::ffi::c_char,
                is_publisher: info.is_publisher,
                endpoint_gid: info.endpoint_gid,
            };
            visit(ctx, &c_info as *const rclc_endpoint_info_t)
        };
        let r = if publishers {
            exec.get_publishers_info_by_topic(topic, &mut cb)
        } else {
            exec.get_subscriptions_info_by_topic(topic, &mut cb)
        };
        match r {
            Ok(()) => RCL_RET_OK,
            Err(nros_node::NodeError::Transport(nros_rmw::TransportError::Unsupported)) => {
                RCL_RET_UNSUPPORTED
            }
            Err(_) => RCL_RET_ERROR,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (topic_name, visit, ctx);
        RCL_RET_UNSUPPORTED
    }
}

/// The publishers on `topic_name`, one visit each.
///
/// # Safety
/// * `executor` must point to an initialised executor.
/// * `topic_name` must be a valid NUL-terminated string.
/// * `visit` must be callable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_publishers_info_by_topic(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    visit: rclc_endpoint_info_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_endpoint_info_impl(executor, topic_name, visit, ctx, true)
}

/// The subscriptions on `topic_name`, one visit each.
///
/// # Safety
/// As `rclc_executor_get_publishers_info_by_topic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_subscriptions_info_by_topic(
    executor: *mut rclc_executor_t,
    topic_name: *const core::ffi::c_char,
    visit: rclc_endpoint_info_visit_fn,
    ctx: *mut core::ffi::c_void,
) -> rcl_ret_t {
    nros_executor_endpoint_info_impl(executor, topic_name, visit, ctx, false)
}

/// Set data communication semantics.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_set_semantics(
    executor: *mut rclc_executor_t,
    semantics: rclc_executor_semantics_t,
) -> rcl_ret_t {
    validate_not_null!(executor);

    let executor = &mut *executor;

    if executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }

    executor.semantics = semantics;

    // Forward to the internal executor
    if executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        || executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        let mut rust_exec = get_executor(executor);
        rust_exec.set_semantics(match semantics {
            rclc_executor_semantics_t::RCLCPP_EXECUTOR => {
                nros_node::ExecutorSemantics::RclcppExecutor
            }
            rclc_executor_semantics_t::LET => nros_node::ExecutorSemantics::LogicalExecutionTime,
        });
    }

    RCL_RET_OK
}

/// Initialize a Node via the executor's
/// [`node_builder`](nros_node::Executor::node_builder) chain.
///
/// Thin wrapper over Rust's
/// `executor.node_builder(name).rmw(...).locator(...).domain_id(...).
/// namespace(...).sched(...).build()`. Materialises a Node inside the
/// executor's node table and stores the returned NodeId in
/// `node.node_id` so subsequent
/// [`rclc_executor_add_subscription_raw`] / `_service` / `_client` /
/// `_action_*` calls route through `register_*_on(NodeId, ...)`
/// instead of the legacy single-Node path.
///
/// Replaces the pre-104.C ordering of `support_init → node_init →
/// executor_init` with the rclcpp-aligned `support_init → executor_init →
/// executor_node_init`. The old `rclc_node_init_default` / `rclc_node_init_ex`
/// entry points are preserved for source compatibility — they still
/// drive the single-Node legacy path and leave `node.node_id = 0`.
///
/// # Parameters
/// * `executor` — Pointer to an initialised executor.
/// * `node` — Pointer to a zero-initialised node. Populated on success.
/// * `name` — Node name (null-terminated). Must not be NULL.
/// * `options` — Pointer to populated `rcl_node_options_t`. NULL =
///   default options (no rmw override, inherits executor's locator
///   + domain, executor-default SchedContext).
///
/// # Returns
/// * `RCL_RET_OK` on success.
/// * `RCL_RET_INVALID_ARGUMENT` on NULL pointers / bad strings.
/// * `RCLC_RET_BAD_SEQUENCE` if node is already initialised.
/// * `RCL_RET_NOT_INIT` if executor isn't initialised.
/// * `RCL_RET_ERROR` if the executor's node table is full
///   (`NROS_EXECUTOR_MAX_NODES`) or the backend session open failed.
///
/// # Safety
/// All pointer arguments must satisfy their per-parameter rules. `options`
/// length fields must not overrun their buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_node_init(
    executor: *mut rclc_executor_t,
    node: *mut rcl_node_t,
    name: *const c_char,
    options: *const crate::node::rcl_node_options_t,
) -> rcl_ret_t {
    use crate::{
        constants::{MAX_LOCATOR_LEN, MAX_NAMESPACE_LEN, MAX_RMW_NAME_LEN},
        node::{NROS_DOMAIN_ID_INHERIT, rcl_node_options_t, rclc_node_state_t},
    };

    validate_not_null!(executor, node, name);

    let executor = &mut *executor;
    let node_ref = &mut *node;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    if node_ref.state != rclc_node_state_t::RCLC_NODE_STATE_UNINITIALIZED {
        return RCLC_RET_BAD_SEQUENCE;
    }

    // Length-bound + copy node name into struct.
    node_ref.name_len = crate::util::copy_cstr_into(name, &mut node_ref.name);
    if node_ref.name_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    // Stack-copy a defaulted options struct when caller passed NULL,
    // so the rest of the function reads a uniform shape.
    let default_opts = rcl_node_options_t::default();
    let opts = if options.is_null() {
        &default_opts
    } else {
        let opts_ref = &*options;
        if opts_ref.namespace_len > MAX_NAMESPACE_LEN
            || opts_ref.rmw_name_len > MAX_RMW_NAME_LEN
            || opts_ref.locator_len > MAX_LOCATOR_LEN
        {
            return RCL_RET_INVALID_ARGUMENT;
        }
        opts_ref
    };

    // Mirror options into node struct so subsequent helpers can read
    // namespace / rmw / domain_id without consulting `options` again.
    node_ref.namespace[..opts.namespace_len].copy_from_slice(&opts.namespace[..opts.namespace_len]);
    node_ref.namespace_len = opts.namespace_len;
    node_ref.rmw_name[..opts.rmw_name_len].copy_from_slice(&opts.rmw_name[..opts.rmw_name_len]);
    node_ref.rmw_name_len = opts.rmw_name_len;
    node_ref.domain_id_override = opts.domain_id_override;
    node_ref.sched_context_id = opts.sched_context_id;

    // Drive the Rust executor's NodeBuilder.
    let mut rust_exec = get_executor(executor);
    let name_str = core::str::from_utf8_unchecked(&node_ref.name[..node_ref.name_len]);
    let mut builder = rust_exec.node_builder(name_str);
    if opts.rmw_name_len > 0 {
        builder = builder.rmw(core::str::from_utf8_unchecked(
            &opts.rmw_name[..opts.rmw_name_len],
        ));
    }
    if opts.locator_len > 0 {
        builder = builder.locator(core::str::from_utf8_unchecked(
            &opts.locator[..opts.locator_len],
        ));
    }
    if opts.domain_id_override != NROS_DOMAIN_ID_INHERIT {
        builder = builder.domain_id(opts.domain_id_override);
    }
    if opts.namespace_len > 0 {
        builder = builder.namespace(core::str::from_utf8_unchecked(
            &opts.namespace[..opts.namespace_len],
        ));
    }
    if opts.sched_context_id != 0 {
        builder = builder.sched(nros_node::executor::sched_context::SchedContextId(
            opts.sched_context_id,
        ));
    }
    let node_id = match builder.build() {
        Ok(id) => id,
        // Issue 2304 -- say which node and why (a full node table names its
        // knob in the error's Display), not a bare ERROR.
        Err(e) => {
            return crate::support::report_node_refusal(
                "rclc_executor_node_init",
                format_args!("node {}", name_str),
                e,
            );
        }
    };

    // Issue 2739 -- the struct mirrors the record, which holds the identity
    // `nros_node::executor::env_identity` resolved (`NROS_NODE_NAME` in a
    // one-node image, `NROS_NODE_NAMESPACE` always), so `rcl_node_get_name`
    // answers what the graph shows.
    if let Some(rec) = get_executor(executor).node(node_id) {
        node_ref.name_len = crate::util::copy_str_into(rec.name.as_str(), &mut node_ref.name);
        if nros_node::executor::env_identity::replaces_namespace() {
            node_ref.namespace_len =
                crate::util::copy_str_into(rec.namespace.as_str(), &mut node_ref.namespace);
        }
    }

    // Persist NodeId so handle-creation paths can hit the `_on()`
    // multi-Session variants. Support pointer stays NULL on this path —
    // legacy single-Node paths key off support, multi-Node paths key
    // off node_id + executor pointer (Phase 156 Sub-bug D).
    // Issue 1556 item 1 — open this node in the census recorder so the
    // entities a C node declares next attribute to it (the RMW seam carries no
    // node). The namespace and domain the node LANDED in, read back from the
    // executor, as `nros-cpp`'s node entry points report them. No-op unless
    // `metadata-mode` is on -- and under `ACTIVE`, because the namespace
    // lookup is work an empty hook body does not remove (phase-463 W5 I4).
    if nros::census_hooks::ACTIVE {
        let rust_exec = get_executor(executor);
        let ns = match rust_exec.node(node_id).map(|r| r.namespace.as_str()) {
            Some(s) if !s.is_empty() => s,
            _ => "/",
        };
        let domain = if opts.domain_id_override != NROS_DOMAIN_ID_INHERIT {
            opts.domain_id_override
        } else {
            rust_exec.domain_id()
        };
        nros::census_hooks::on_node_create(
            core::str::from_utf8_unchecked(&node_ref.name[..node_ref.name_len]),
            ns,
            domain,
        );
    }

    node_ref.node_id = node_id.raw();
    node_ref.support = core::ptr::null();
    node_ref.executor = executor as *const rclc_executor_t;
    node_ref.state = rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;

    RCL_RET_OK
}

/// Make `executor` the C-API face of an executor a HOST owns,
/// and return the inline storage the host builds that executor in.
///
/// The C++ binding's context (`nros-cpp`'s `CppContext`) embeds an
/// `rclc_executor_t` and opens its executor inside that struct's `_opaque`,
/// exactly where `rclc_executor_init` would. So there is ONE executor object
/// whichever language hosts it, and a C component hosted by a C++ (or
/// generated C) entry is handed this very `rclc_executor_t` — it registers its
/// entities with `rclc_executor_add_*` on the executor the host spins.
///
/// The host keeps ownership: `_host` is set, so `rclc_executor_fini` drops
/// nothing and the host's own teardown drops the executor. Only the header is
/// written; `_opaque` is the caller's to fill (no 100 KiB zero-fill and no
/// stack temporary).
///
/// # Safety
/// `executor` must point at writable storage for an `rclc_executor_t` that is
/// pinned for the executor's life.
#[doc(hidden)]
pub unsafe fn host_executor_init(
    executor: *mut rclc_executor_t,
) -> *mut nros_node::ExecutorInlineStorage {
    use core::ptr::addr_of_mut as at;
    let opaque = at!((*executor)._opaque) as *mut core::ffi::c_void;
    ptr::write(
        at!((*executor).state),
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED,
    );
    ptr::write(at!((*executor).timeout_ns), 100_000_000); // rclc_executor_init's default
    ptr::write(
        at!((*executor).semantics),
        rclc_executor_semantics_t::RCLCPP_EXECUTOR,
    );
    ptr::write(at!((*executor).support), ptr::null());
    ptr::write(at!((*executor).trigger), None);
    ptr::write(at!((*executor).trigger_context), ptr::null_mut());
    ptr::write(at!((*executor).handle_count), 0);
    ptr::write(at!((*executor).max_handles), NROS_EXECUTOR_MAX_HANDLES);
    ptr::write(at!((*executor).subscription_count), 0);
    ptr::write(at!((*executor).timer_count), 0);
    ptr::write(at!((*executor).service_count), 0);
    ptr::write(at!((*executor).invocation_time_ns), 0);
    ptr::write(at!((*executor).in_dispatch), false);
    ptr::write(
        at!((*executor)._handle_entities),
        [ptr::null_mut(); NROS_EXECUTOR_MAX_HANDLES],
    );
    ptr::write(at!((*executor)._host), opaque);
    opaque as *mut nros_node::ExecutorInlineStorage
}

/// Make `node` the executor-bound C handle of the node a host
/// already created on `executor` as `node_id` (see [`host_executor_init`]).
///
/// The generated entry creates every node itself — it applies the launch
/// plan's namespace, scheduling, remaps and QoS overrides there — and hands a
/// C component this handle, so the component never creates the node and the
/// C++ FFI stays the C++ binding's.
///
/// # Safety
/// `executor` must be initialised and outlive `node`; `node` valid for writes.
#[doc(hidden)]
pub unsafe fn bind_host_node(
    executor: *mut rclc_executor_t,
    node_id: nros_node::executor::node_record::NodeId,
    node: *mut crate::node::rcl_node_t,
) -> rcl_ret_t {
    use crate::node::{NROS_DOMAIN_ID_INHERIT, rclc_node_state_t};
    validate_not_null!(executor, node);
    let exec_ref = get_executor(executor);
    let Some(record) = exec_ref.node(node_id) else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let n = &mut *node;
    let name = record.name.as_bytes();
    let ns = record.namespace.as_bytes();
    if name.len() > n.name.len() || ns.len() > n.namespace.len() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    n.name[..name.len()].copy_from_slice(name);
    n.name_len = name.len();
    n.namespace[..ns.len()].copy_from_slice(ns);
    n.namespace_len = ns.len();
    n.rmw_name_len = 0;
    n.domain_id_override = NROS_DOMAIN_ID_INHERIT;
    n.sched_context_id = record.default_sched.0;
    n.node_id = node_id.raw();
    n.support = ptr::null();
    n.executor = executor as *const rclc_executor_t;
    n.state = rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;
    RCL_RET_OK
}

/// Record the entity a handle slot was registered from, so a trigger predicate
/// can be handed the entity pointer rclc's `rclc_executor_trigger_one` compares
/// against (phase-417 stage 3).
///
/// One spelling, called from every `..._add_*` that registers a handle: an
/// unrecorded slot presents a NULL entity to the trigger, which is the "matches
/// nothing" case, i.e. exactly the silent never-fires this pass exists to
/// remove. Out-of-range ids are dropped rather than panicking — the executor's
/// own capacity check already bounds them.
#[inline]
pub(crate) fn record_trigger_entity(
    table: &mut [*mut core::ffi::c_void; NROS_EXECUTOR_MAX_HANDLES],
    handle_id: nros_node::HandleId,
    entity: *mut core::ffi::c_void,
) {
    if let Some(slot) = table.get_mut(handle_id.slot()) {
        *slot = entity;
    }
}

/// Bridge from the internal executor's readiness snapshot to the C trigger ABI.
///
/// `context` is the owning `rclc_executor_t *`. The internal executor knows
/// which slots have data but nothing about C entities; the C executor knows the
/// entities but not the readiness. This joins them into the
/// [`rclc_executor_trigger_handle_t`] array the user's predicate walks, which is
/// what lets `rclc_executor_trigger_one` be upstream's function rather than a
/// different one wearing its name.
///
/// # Safety
/// * `ready` must point to at least `count` booleans.
/// * `context` must be the live `rclc_executor_t` this trigger was set on.
unsafe extern "C" fn trigger_bridge(
    ready: *const bool,
    count: usize,
    context: *mut core::ffi::c_void,
) -> bool {
    if context.is_null() {
        return false;
    }
    let executor = &*(context as *const rclc_executor_t);
    let Some(trigger) = executor.trigger else {
        // No user trigger: `rclc_executor_set_trigger(exec, NULL, …)` maps to
        // the internal `Any` and never reaches this bridge. Reaching it anyway
        // means the executor was rewritten under us; dispatch nothing.
        return false;
    };

    // Bounded by BOTH ends of the join: our entity table is
    // `NROS_EXECUTOR_MAX_HANDLES` wide, and the readiness array the internal
    // executor builds is 64 (its readiness set is a `u64` bitmask, so a slot
    // above 63 has no bit and no element). Taking the smaller keeps a
    // hypothetical `NROS_EXECUTOR_MAX_CBS > 64` from reading past either.
    const READY_LEN: usize = 64;
    let n = count.min(NROS_EXECUTOR_MAX_HANDLES).min(READY_LEN);
    let mut handles = [rclc_executor_trigger_handle_t {
        entity: ptr::null_mut(),
        data_available: false,
    }; NROS_EXECUTOR_MAX_HANDLES];
    for (i, handle) in handles.iter_mut().enumerate().take(n) {
        handle.entity = executor._handle_entities[i];
        handle.data_available = *ready.add(i);
    }

    trigger(handles.as_ptr(), n, executor.trigger_context)
}

/// Whether an rclc trigger is `rclc_executor_trigger_any`, which fires
/// whenever any handle is ready and so holds no ready callback back.
fn holds_nothing_back(trigger: rclc_executor_trigger_t) -> bool {
    let any: rclc_executor_trigger_t = Some(rclc_executor_trigger_any);
    matches!((trigger, any), (Some(f), Some(g)) if core::ptr::fn_addr_eq(f, g))
}

/// Set the trigger condition for the executor.
///
/// `context` is rclc's `trigger_object`: it is handed to `trigger` unchanged on
/// every cycle. For `rclc_executor_trigger_one` it is the ENTITY pointer —
/// `rclc_executor_set_trigger(&exec, rclc_executor_trigger_one, &my_sub)`.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
/// * `executor` must not be moved or copied while the trigger is installed —
///   the internal executor holds its address so the trigger can be given the
///   handle array.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_set_trigger(
    executor: *mut rclc_executor_t,
    trigger: rclc_executor_trigger_t,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    validate_not_null!(executor);

    let executor_ptr = executor;
    let executor = &mut *executor;

    if executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }

    executor.trigger = trigger;
    executor.trigger_context = context;

    // Forward to the internal executor. The RAW predicate is always OUR bridge,
    // never the user's function directly: the user's function needs the entity
    // pointers, which live on this side.
    let mut rust_exec = get_executor(executor);
    match trigger {
        Some(_) => {
            // GitHub #6713 -- `rclc_executor_trigger_any` behind the bridge
            // fires whenever any handle is ready, so it holds no ready
            // callback back: the metadata probe is told it is the
            // any-trigger, not a narrow one.
            let any = holds_nothing_back(trigger);
            rust_exec.set_trigger_reporting(
                nros_node::Trigger::RawPredicate {
                    callback: trigger_bridge,
                    context: executor_ptr as *mut core::ffi::c_void,
                },
                any,
            );
        }
        None => {
            rust_exec.set_trigger(nros_node::Trigger::Any);
        }
    }

    RCL_RET_OK
}

// ============================================================================
// Built-in trigger functions (kept as C-exported convenience wrappers)
// ============================================================================

/// Built-in trigger: fire when ANY handle has data ready.
///
/// rclc's `rclc_executor_trigger_any`. `obj` is unused; an empty handle array
/// does not fire.
///
/// # Safety
/// * `handles` must point to a valid array of at least `size` elements
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_trigger_any(
    handles: *const rclc_executor_trigger_handle_t,
    size: usize,
    obj: *mut core::ffi::c_void,
) -> bool {
    let _ = obj;
    if handles.is_null() {
        return false;
    }
    for i in 0..size {
        if (*handles.add(i)).data_available {
            return true;
        }
    }
    false
}

/// Built-in trigger: fire when ALL handles have data ready.
///
/// rclc's `rclc_executor_trigger_all`. `obj` is unused.
///
/// An EMPTY handle array fires, because "every handle has data" is vacuously
/// true — upstream's loop simply does not execute and returns `true`. Ours
/// used to return `false` for that case; it was the same
/// compile-and-differ class as `rclc_executor_trigger_one` one function over,
/// found by sweeping the siblings rather than by a report.
///
/// # Safety
/// * `handles` must point to a valid array of at least `size` elements
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_trigger_all(
    handles: *const rclc_executor_trigger_handle_t,
    size: usize,
    obj: *mut core::ffi::c_void,
) -> bool {
    let _ = obj;
    if handles.is_null() {
        return false;
    }
    for i in 0..size {
        if !(*handles.add(i)).data_available {
            return false;
        }
    }
    true
}

/// Built-in trigger: always fire (unconditionally).
///
/// rclc's `rclc_executor_trigger_always`.
///
/// # Safety
/// * `handles`, `size` and `obj` are unused
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_trigger_always(
    handles: *const rclc_executor_trigger_handle_t,
    size: usize,
    obj: *mut core::ffi::c_void,
) -> bool {
    let _ = (handles, size, obj);
    true
}

/// Built-in trigger: fire when the handle registered from the entity `obj` has
/// data.
///
/// rclc's `rclc_executor_trigger_one`: `obj` is the ENTITY POINTER, and the
/// predicate walks the handle array looking for a handle that both has data and
/// was registered from that entity.
///
/// ```c
/// rclc_executor_set_trigger(&exec, rclc_executor_trigger_one, &my_subscription);
/// ```
///
/// This function used to read `*(size_t *)obj` and used it as an
/// INDEX into the readiness array. The upstream spelling above compiled with no
/// warning and then reinterpreted the entity's address as an index, which is
/// essentially always out of range — so the trigger never fired, the executor
/// dispatched nothing, and nothing said so (never compile and differ).
/// The index form still exists under its own name,
/// [`rclc_executor_trigger_index`].
///
/// A NULL `obj`, or an entity this executor never registered, matches nothing
/// and the trigger never fires — upstream's behaviour for an unknown object.
///
/// # Safety
/// * `handles` must point to a valid array of at least `size` elements
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_trigger_one(
    handles: *const rclc_executor_trigger_handle_t,
    size: usize,
    obj: *mut core::ffi::c_void,
) -> bool {
    if handles.is_null() || obj.is_null() {
        return false;
    }
    for i in 0..size {
        let handle = &*handles.add(i);
        if handle.data_available && !handle.entity.is_null() && handle.entity == obj {
            return true;
        }
    }
    false
}

/// Built-in trigger: fire when the handle at the index stored in `obj` has data.
///
/// OURS, not rclc's — ROS 2 has no counterpart. It is the earlier
/// behaviour of `rclc_executor_trigger_one`, kept under a name that cannot be
/// confused with upstream's entity-pointer contract. Reach for it only when the
/// image genuinely knows its registration order; naming the entity is safer and
/// is what a ported node does.
///
/// `obj` must point to a caller-owned `size_t` holding the handle index.
/// Passing `(void*)(size_t)idx` directly is NOT supported — that pattern is UB
/// on strict-alignment targets and CHERI, and the function will dereference the
/// pointer.
///
/// ```c
/// static size_t my_trigger_index = 2;
/// rclc_executor_set_trigger(&exec, rclc_executor_trigger_index, &my_trigger_index);
/// ```
///
/// # Safety
/// * `handles` must point to a valid array of at least `size` elements.
/// * `obj` must point to a valid `size_t` alive for the trigger's lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_trigger_index(
    handles: *const rclc_executor_trigger_handle_t,
    size: usize,
    obj: *mut core::ffi::c_void,
) -> bool {
    if handles.is_null() || obj.is_null() {
        return false;
    }
    let index = *(obj as *const usize);
    if index < size {
        (*handles.add(index)).data_available
    } else {
        false
    }
}

// ============================================================================
// Handle registration — delegated to nros-node Executor
// ============================================================================

/// The registration road every `rclc_executor_add_subscription*` that takes a
/// `rcl_subscription_t` shares — issue 1668.
///
/// Validates both objects, reads the subscription's topic / type / hash / QoS
/// and node, resolves the name, and hands those to `register` — the one part
/// that differs per verb (raw bytes, typed, raw + message info). On success it
/// records the entry the way [`rclc_executor_remove_subscription`] reads it
/// back: the `(handle, executor)` pair in the subscription, the trigger-entity
/// row, the invocation mode, the requested scheduling context, and both
/// counts. ONE spelling, so a new subscription verb cannot register an entry
/// the remover cannot find (the 1668 shape was a copy of this body that
/// recorded none of it).
/// The receive bound a subscription's type states (issue 1376).
///
/// `rclc_subscription_init_*` keeps the type descriptor on the subscription
/// (`ROSIDL_GET_MSG_TYPE_SUPPORT(...)`), and the generated descriptor carries
/// the type's `__RX_MAX_SERIALIZED_SIZE` as `serialized_size_max`. Every entry
/// point that takes an `rcl_subscription_t` forwards it, typed or raw: the
/// bound is a fact about the TYPE, so which entry point a call site picks must
/// not decide whether the arena slot is sized from it. The sizing descriptor
/// credits a C entry with the typed hint and cannot see the call site.
///
/// 0 = the type states no bound (unbounded, or a descriptor built from names
/// alone), so the image default applies — never a claim of zero bytes (issue
/// 0896 / phase-403 W5).
///
/// # Safety
/// `subscription` must be a valid, non-NULL `rcl_subscription_t`.
unsafe fn subscription_rx_bound(subscription: *const rcl_subscription_t) -> usize {
    (*subscription)
        .type_support
        .as_ref()
        .map_or(0, |t| t.serialized_size_max)
}

unsafe fn register_subscription_entry(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    invocation: rclc_executor_handle_invocation_t,
    register: impl FnOnce(
        &mut CExecutor,
        Option<nros_node::executor::NodeId>,
        &str,
        &str,
        &str,
        nros_node::QoSProfile,
    ) -> Result<nros_node::executor::HandleId, rcl_ret_t>,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);

    let executor = &mut *executor;
    let subscription_ref = &*subscription;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        subscription_ref,
        rclc_subscription_state_t::RCLC_SUBSCRIPTION_STATE_INITIALIZED
    );

    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_add_subscription");
    }

    // issue 1437 — taken BEFORE `get_executor` borrows `executor` mutably,
    // because the subscription records the arena it was registered into and
    // the borrow checker will not hand out a second `&mut` inside one block.
    let executor_ptr = executor as *mut _ as *mut core::ffi::c_void;
    let mut rust_exec = get_executor(executor);

    let topic_str = core::str::from_utf8_unchecked(
        &subscription_ref.topic_name[..subscription_ref.topic_name_len],
    );
    let type_str = core::str::from_utf8_unchecked(
        &subscription_ref.type_name[..subscription_ref.type_name_len],
    );
    let type_hash_str = core::str::from_utf8_unchecked(
        &subscription_ref.type_hash[..subscription_ref.type_hash_len],
    );
    let qos = subscription_ref.get_qos_settings();

    // Propagate node identity into the executor so the underlying
    // create_subscription call gets liveliness keyexpr metadata.
    set_executor_node_identity(&mut rust_exec, subscription_ref.node);
    // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
    // against the identity just set (executor-side remap table).
    let __resolved_name = match rust_exec
        .resolve_entity_name_on(registration_node_id(subscription_ref.node), topic_str)
    {
        Ok(r) => r,
        Err(()) => return RCL_RET_INVALID_ARGUMENT,
    };
    // The name as written, staged for a recording backend while the
    // registration creates the endpoint under its resolved name.
    let _written = nros_node::names::WrittenNameScope::enter(topic_str, __resolved_name.as_str());
    let topic_str = __resolved_name.as_str();

    // Phase 104.C.8.b — a Node created via `rclc_executor_node_init` routes
    // through `_on(NodeId, ...)` so multi-RMW bridges land on the right
    // session; a legacy Node takes the single-Node entry point (issue 1405).
    let node_id = match refuse_unbound(
        registration_node_id(subscription_ref.node),
        rust_exec.nodes().len(),
        "rclc_executor_add_subscription",
    ) {
        Ok(id) => id,
        Err(rc) => return rc,
    };

    let handle_id = match register(
        &mut rust_exec,
        node_id,
        topic_str,
        type_str,
        type_hash_str,
        qos,
    ) {
        Ok(handle_id) => handle_id,
        Err(ret) => return ret,
    };

    let sub_mut = &mut *subscription;
    sub_mut.set_arena_entry(handle_id, executor_ptr);
    record_trigger_entity(
        &mut executor._handle_entities,
        handle_id,
        subscription as *mut core::ffi::c_void,
    );

    if invocation == rclc_executor_handle_invocation_t::ALWAYS {
        rust_exec.set_invocation(handle_id, nros_node::InvocationMode::Always);
    }

    // Phase 189.M3 — apply a scheduling-context binding requested via
    // `rclc_subscription_init_with_options`. `0` = inherit the default (no-op).
    // A non-zero slot must be a valid id from
    // `rclc_executor_create_sched_context`; an unknown id fails the
    // registration so the caller learns the binding was rejected rather than
    // silently dropped.
    let requested_sc = sub_mut.options.sched_context;
    if requested_sc != 0 {
        let sc_id = nros_node::executor::sched_context::SchedContextId(requested_sc);
        if rust_exec
            .bind_handle_to_sched_context(handle_id, sc_id)
            .is_err()
        {
            return RCL_RET_INVALID_ARGUMENT;
        }
    }

    // GitHub #7582 -- the image contract's requested deadline for this
    // subscription, kept by the executor and handled by the contract's
    // reaction hook; `rclc_executor_add_subscription_deadline` gives it a
    // handler of the subscription's own.
    let qos_deadline = (qos.deadline_ms != 0)
        .then(|| core::time::Duration::from_millis(u64::from(qos.deadline_ms)));
    #[cfg(feature = "rmw-cffi")]
    if let Err(e) =
        rust_exec.arm_subscription_deadline_c(node_id, topic_str, handle_id, qos_deadline, None)
    {
        return crate::support::report_node_refusal(
            "rclc_executor_add_subscription",
            format_args!("the requested deadline of subscription {}", topic_str),
            e,
        );
    }
    #[cfg(not(feature = "rmw-cffi"))]
    let _ = qos_deadline;

    executor.handle_count += 1;
    executor.subscription_count += 1;
    RCL_RET_OK
}

// GitHub #7582.
/// What a deadline handler registered from C carries into the executor's
/// arena: the user's callback, its subscription and its context.
#[derive(Clone, Copy)]
#[repr(C)]
struct SubscriptionDeadlineCapture {
    callback: unsafe extern "C" fn(
        sub: *mut rcl_subscription_t,
        status: crate::event::rclc_count_status_t,
        user_context: *mut core::ffi::c_void,
    ),
    subscription: *mut rcl_subscription_t,
    context: *mut core::ffi::c_void,
}

/// The executor's call into a [`SubscriptionDeadlineCapture`]: `ctx` is the
/// arena's copy of it.
unsafe extern "C" fn subscription_deadline_trampoline(
    status: *const nros_rmw::CountStatus,
    ctx: *mut core::ffi::c_void,
) {
    // SAFETY: the registration copied a `SubscriptionDeadlineCapture` into the
    // arena and passes that copy; `status` is valid for this call.
    let (c, status) = unsafe { (&*(ctx as *const SubscriptionDeadlineCapture), &*status) };
    let status = crate::event::rclc_count_status_t {
        total_count: status.total_count,
        total_count_change: status.total_count_change,
    };
    // SAFETY: the registrant's contract: `subscription` and `context` outlive
    // the subscription's registration.
    unsafe { (c.callback)(c.subscription, status, c.context) }
}

/// Keep a requested deadline for a subscription already added to
/// `executor`, handled by `callback`: the executor keeps it on its own clock,
/// whatever the backend, and runs `callback(subscription, status, context)`
/// when the subscription has taken no message for the deadline, and again for
/// each further period it stays silent, as a job at the subscription's own
/// level (never inside the readiness poll). `status.total_count` counts every
/// missed period, `status.total_count_change` those since the last call.
///
/// The deadline is `deadline_ms` when it is not 0, and otherwise the
/// subscription's QoS deadline or the image contract's; when two of them
/// state one, they must agree. A handler given here replaces the contract's
/// reaction hook for this subscription.
///
/// Unlike `rclc_subscription_set_requested_deadline_missed_callback`, which
/// hands the deadline to the RMW backend and runs its callback inside the
/// readiness poll, this one is ranked like the subscription and its
/// detection is bounded by the deadline plus the executor's tick.
///
/// Returns `RCL_RET_INVALID_ARGUMENT` for a NULL argument, a subscription
/// not added to this executor, deadlines that disagree or no deadline at
/// all; `RCL_RET_UNSUPPORTED` on an executor with no clock; an error when
/// the executor has no slot left.
///
/// # Safety
///
/// `executor` and `subscription` must be valid and initialised, and
/// `subscription` added to `executor`. `context` must outlive the
/// subscription's registration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_deadline(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    deadline_ms: u32,
    callback: crate::event::rclc_event_subscriber_count_cb_t,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);
    let Some(callback) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    #[cfg(feature = "rmw-cffi")]
    {
        let executor_ptr = executor as *mut core::ffi::c_void;
        let sub = unsafe { &*subscription };
        if sub._executor != executor_ptr || sub.handle_id == usize::MAX {
            return RCL_RET_INVALID_ARGUMENT;
        }
        let handle_id = nros_node::HandleId::from_raw(sub.handle_id);
        let node_id = registration_node_id(sub.node);
        let topic_str =
            unsafe { core::str::from_utf8_unchecked(&sub.topic_name[..sub.topic_name_len]) };
        let qos_ms = sub.get_qos_settings().deadline_ms;
        // A deadline stated here must agree with the QoS's, as the QoS's must
        // with the contract's.
        if deadline_ms != 0 && qos_ms != 0 && deadline_ms != qos_ms {
            return RCL_RET_INVALID_ARGUMENT;
        }
        let stated = if deadline_ms != 0 {
            deadline_ms
        } else {
            qos_ms
        };
        let qos_deadline =
            (stated != 0).then(|| core::time::Duration::from_millis(u64::from(stated)));
        let capture = SubscriptionDeadlineCapture {
            callback,
            subscription,
            context,
        };
        // SAFETY: a `repr(C)` value of plain pointers, read as its bytes for
        // the duration of the copy below.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                &capture as *const SubscriptionDeadlineCapture as *const u8,
                core::mem::size_of::<SubscriptionDeadlineCapture>(),
            )
        };
        let mut rust_exec = unsafe { get_executor(executor) };
        let resolved = match rust_exec.resolve_entity_name_on(node_id, topic_str) {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        let topic_str = resolved.as_str();
        match rust_exec.arm_subscription_deadline_c(
            node_id,
            topic_str,
            handle_id,
            qos_deadline,
            Some(nros_node::executor::SubscriptionDeadlineHandlerC {
                callback: subscription_deadline_trampoline,
                capture: Some(bytes),
                context: core::ptr::null_mut(),
                capture_drop: None,
            }),
        ) {
            Ok(_) => RCL_RET_OK,
            Err(e) => crate::support::report_node_refusal(
                "rclc_executor_add_subscription_deadline",
                format_args!("subscription {}", topic_str),
                e,
            ),
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = (deadline_ms, callback, context);
        RCL_RET_UNSUPPORTED
    }
}

/// Register a raw subscription whose callback also receives
/// the sample's E2E integrity status (CRC + sequence gap / duplicate): the
/// C API's form of what a C component used to reach through the C++ FFI
/// (`nros_cpp_subscription_register_validated`), and the callback-style
/// sibling of `rclc_polling_subscription_take_validated`.
///
/// Requires the `safety-e2e` capability on both the runtime and the backend
/// (`NROS_SAFETY_E2E=ON`); without it this answers `RCL_RET_UNSUPPORTED`.
///
/// # Safety
/// * `executor` and `subscription` must be valid, initialised objects.
/// * `context` is passed through untouched and may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_raw_validated(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    callback: crate::subscription::rclc_subscription_validated_callback_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);
    #[cfg(feature = "safety-e2e")]
    {
        // The E2E sequence number and CRC travel in the attachment, not the
        // payload, so the type's own bound is the whole slot.
        let rx_bytes = subscription_rx_bound(subscription);
        // `0` = no bound of its own; the executor falls back to the topic's
        // contract `max_latency`.
        let max_latency_ms = match unsafe { (*subscription).options.max_latency_ms } {
            0 => None,
            ms => Some(ms),
        };
        // GitHub #6038 -- the Data ID each frame's CRC is checked against.
        let data_id = unsafe { (*subscription).options.data_id };
        register_subscription_entry(
            executor,
            subscription,
            invocation,
            |rust_exec, node_id, topic, type_name, type_hash, qos| {
                let Some(callback) = callback else {
                    return Err(RCL_RET_INVALID_ARGUMENT);
                };
                rust_exec
                    .add_arena_subscription_c_validated_callback::<MESSAGE_BUFFER_SIZE>(
                        node_id,
                        topic,
                        type_name,
                        type_hash,
                        qos,
                        nros_node::executor::SafetyCallbackC::Scalars(callback),
                        context,
                        rx_bytes,
                        max_latency_ms,
                        data_id,
                    )
                    .map_err(|e| {
                        // Issue 2304 -- say which subscription and why.
                        crate::support::report_node_refusal(
                            "rclc_executor_add_subscription_raw_validated",
                            format_args!("subscription {} ({})", topic, type_name),
                            e,
                        )
                    })
            },
        )
    }
    #[cfg(not(feature = "safety-e2e"))]
    {
        let _ = (callback, context, invocation);
        RCL_RET_UNSUPPORTED
    }
}

/// A subscription callback that receives the DESERIALISED
/// message, the shape rclc delivers
/// (`rclc_subscription_callback_with_context_t`, the alias `<rclc/executor.h>`
/// declares).
///
/// `msg` is the caller's own storage, populated by the subscription type's
/// deserialiser immediately before the call. It is valid for the duration of
/// the call and is overwritten by the next dispatch — copy out anything
/// retained.
pub type rclc_subscription_callback_with_context_t =
    Option<unsafe extern "C" fn(msg: *const core::ffi::c_void, context: *mut core::ffi::c_void)>;

/// rclc's `rclc_executor_add_subscription_with_context`, argument for argument:
///
/// ```c
/// rclc_executor_add_subscription_with_context(&exec, &sub, &msg, &cb, &ctx, ON_NEW_DATA);
/// ```
///
/// The deserialiser and the receive-buffer hint come from the descriptor the
/// subscription was created with (`ROSIDL_GET_MSG_TYPE_SUPPORT(...)`, kept on
/// the struct by `rclc_subscription_init_*`), which is why this takes no more
/// arguments than rclc's. When the descriptor had no codec, so the
/// typed registration carried a seventh argument and a generated per-type
/// macro collapsed it away; both are gone.
///
/// The CONTEXT-LESS form is [`rclc_executor_add_subscription`]:
/// this registration with a fixed trampoline, the user's callback held in the
/// arena entry's `context` slot -- executor state, not wrapper state.
///
/// **No allocator is involved, and none is needed.** The caller owning `msg`
/// (its strings and sequences wired by `<Msg>__init_in`) IS the mechanism — the
/// same one rclc uses.
///
/// # What the callback sees when decoding fails
/// **Nothing — it is not called.** A sample that does not decode (malformed, or
/// a string or sequence longer than the `capacity` the caller wired) is
/// dropped, counted as a `subscription_errors` in the spin result, and logged
/// (rate-limited) with its length and the return code. Dispatching anyway would
/// hand the callback the PREVIOUS message as if it were the new one.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` — a NULL `executor` / `subscription` / `msg` /
///   `callback`
/// * `RCL_RET_UNSUPPORTED` — the subscription's descriptor carries no
///   deserialiser (one built from type names alone); register it with
///   `rclc_executor_add_subscription_raw` instead
/// * otherwise as the raw registration
///
/// # Safety
/// * `executor` and `subscription` must be valid, initialised objects.
/// * `msg` must point to writable storage of the subscription's type and stay
///   valid for as long as the subscription is registered. Nothing here
///   allocates it, copies it, or frees it, and nothing CHECKS its size: rclc's
///   arguments carry none. [`rclc_executor_add_subscription_with_context_sized`]
///   is the checked form.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_with_context(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    msg: *mut core::ffi::c_void,
    callback: rclc_subscription_callback_with_context_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription, msg);

    let Some(callback_fn) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let Some(msg_nn) = core::ptr::NonNull::new(msg) else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let Some(type_info) = (*subscription).type_support.as_ref() else {
        return RCL_RET_UNSUPPORTED;
    };
    let Some(deserialize_fn) = type_info.deserialize else {
        return RCL_RET_UNSUPPORTED;
    };
    let rx_bytes = subscription_rx_bound(subscription);

    // The name resolution, node routing and bookkeeping are the raw path's —
    // one helper — so the two registrations cannot become two different
    // name-resolution answers (Phase 305 W3, issue 0255).
    register_subscription_entry(
        executor,
        subscription,
        invocation,
        |rust_exec, node_id, topic, type_name, type_hash, qos| {
            rust_exec
                .add_arena_subscription_c_typed_callback::<MESSAGE_BUFFER_SIZE>(
                    node_id,
                    topic,
                    type_name,
                    type_hash,
                    qos,
                    msg_nn,
                    deserialize_fn,
                    callback_fn,
                    context,
                    None,
                    rx_bytes,
                )
                .map_err(|e| {
                    // Issue 2304 -- say which subscription and why.
                    crate::support::report_node_refusal(
                        "rclc_executor_add_subscription_with_context",
                        format_args!("subscription {} ({})", topic, type_name),
                        e,
                    )
                })
        },
    )
}

/// rclc's context-LESS subscription callback, `void (*)(const void *msgin)`.
pub type rclc_subscription_callback_t =
    Option<unsafe extern "C" fn(msgin: *const core::ffi::c_void)>;

/// The dispatch half of [`rclc_executor_add_subscription`]: the arena entry's
/// `context` slot holds the user's context-less callback, and this calls it.
///
/// No state lives in the wrapper (RFC-0019/0020): the pointer is in the
/// executor's own arena entry, the slot that holds a context-carrying
/// registration's `context`, and this function only translates the ABI.
unsafe extern "C" fn context_less_subscription_trampoline(
    msg: *const core::ffi::c_void,
    context: *mut core::ffi::c_void,
) {
    // SAFETY: `rclc_executor_add_subscription` stored a non-null
    // `unsafe extern "C" fn(*const c_void)` in this slot, and a function
    // pointer and a data pointer have the same size and representation on
    // every target nano-ros builds for.
    let callback: unsafe extern "C" fn(*const core::ffi::c_void) =
        unsafe { core::mem::transmute(context) };
    unsafe { callback(msg) };
}

/// rclc's context-LESS `rclc_executor_add_subscription`, argument for
/// argument:
///
/// ```c
/// rcl_ret_t rclc_executor_add_subscription(rclc_executor_t *executor,
///     rcl_subscription_t *subscription, void *msg,
///     rclc_subscription_callback_t callback,
///     rclc_executor_handle_invocation_t invocation);
/// ```
///
/// [`rclc_executor_add_subscription_with_context`] with a fixed trampoline as
/// the callback and the user's `callback` in the arena entry's `context` slot.
/// That slot is the executor's state, not the wrapper's, which is why this is
/// thin-wrapper compliant where a wrapper-side table would not be.
///
/// # Returns
/// As [`rclc_executor_add_subscription_with_context`]; `RCL_RET_INVALID_ARGUMENT`
/// for a NULL `callback`.
///
/// # Safety
/// As [`rclc_executor_add_subscription_with_context`]: `msg`'s size is not
/// checked. [`rclc_executor_add_subscription_sized`] is the checked form.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    msg: *mut core::ffi::c_void,
    callback: rclc_subscription_callback_t,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    let Some(callback) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    unsafe {
        rclc_executor_add_subscription_with_context(
            executor,
            subscription,
            msg,
            Some(context_less_subscription_trampoline),
            callback as *mut core::ffi::c_void,
            invocation,
        )
    }
}

/// `Some(RCL_RET_INVALID_ARGUMENT)` when `msg_size` is smaller than the
/// subscription's message struct, which the deserialiser writes in full.
///
/// `None` (no opinion) for a subscription with no descriptor yet (its init
/// call answers for that) and for a descriptor that states no size
/// (`message_size == 0`: built from names alone, or generated before the
/// field existed).
unsafe fn undersized_msg(
    subscription: *const rcl_subscription_t,
    msg_size: usize,
) -> Option<rcl_ret_t> {
    if subscription.is_null() {
        return None;
    }
    // SAFETY: non-null, and the caller's contract makes it a valid object.
    let ty = unsafe { (*subscription).type_support };
    if ty.is_null() {
        return None;
    }
    // SAFETY: a non-null descriptor is the static the init call was given.
    let need = unsafe { (*ty).message_size };
    if need != 0 && msg_size < need {
        crate::error_handling::set_static(
            "msg_size is smaller than the subscription's message type: pass storage of that \
             type and sizeof it",
            file!(),
            line!(),
        );
        return Some(RCL_RET_INVALID_ARGUMENT);
    }
    None
}

/// [`rclc_executor_add_subscription_with_context`] with the size of `msg`,
/// CHECKED: a buffer smaller than the subscription's message struct (its
/// descriptor's `message_size`, the generated `sizeof`) is refused before
/// anything is registered, where the unsized form would let every dispatch
/// write past it.
///
/// ```c
/// std_msgs__msg__String msg;
/// rclc_executor_add_subscription_with_context_sized(&exec, &sub, &msg, sizeof msg,
///                                                   on_msg, &ctx, ON_NEW_DATA);
/// ```
///
/// # Returns
/// As [`rclc_executor_add_subscription_with_context`], and
/// `RCL_RET_INVALID_ARGUMENT` for `msg_size` below the type's size. A
/// descriptor that states no size (`message_size == 0`) refuses no buffer.
///
/// # Safety
/// As [`rclc_executor_add_subscription_with_context`]; `msg` must be valid
/// for `msg_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_with_context_sized(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    msg: *mut core::ffi::c_void,
    msg_size: usize,
    callback: rclc_subscription_callback_with_context_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription, msg);
    if let Some(ret) = unsafe { undersized_msg(subscription, msg_size) } {
        return ret;
    }
    unsafe {
        rclc_executor_add_subscription_with_context(
            executor,
            subscription,
            msg,
            callback,
            context,
            invocation,
        )
    }
}

/// [`rclc_executor_add_subscription`] with the size of `msg`, CHECKED as
/// [`rclc_executor_add_subscription_with_context_sized`] is.
///
/// # Returns
/// As [`rclc_executor_add_subscription_with_context_sized`].
///
/// # Safety
/// As [`rclc_executor_add_subscription_with_context_sized`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_sized(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    msg: *mut core::ffi::c_void,
    msg_size: usize,
    callback: rclc_subscription_callback_t,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription, msg);
    if let Some(ret) = unsafe { undersized_msg(subscription, msg_size) } {
        return ret;
    }
    unsafe { rclc_executor_add_subscription(executor, subscription, msg, callback, invocation) }
}

/// Register a BYTE-oriented subscription, supplying its
/// callback HERE rather than at `*_init`.
///
/// This is the raw-path sibling of [`rclc_executor_add_subscription_with_context`].
/// `rclc_subscription_init_default` takes no callback (rclc's arity), so the
/// byte callback that used to ride on ~~`nros_subscription_init`~~ is supplied at
/// registration, which is where rclc supplies it
/// (`rclc_executor_add_subscription`). The name keeps the `nros_` prefix
/// deliberately: rclc's `add_subscription` delivers a DESERIALIZED message into
/// caller storage, so the byte path has no upstream counterpart and must not
/// wear its name (the compile-or-conform rule — a plausible name over an
/// opposite data contract is the defect the rule exists to prevent).
///
/// The arena entry owns `callback` and `context` from here on; the
/// subscription struct keeps neither. This replaced the
/// three-argument ~~`nros_executor_add_subscription`~~, which dispatched the
/// callback an init call had stored in the struct.
///
/// # Returns
/// As [`rclc_executor_add_subscription_with_context`]; `RCL_RET_INVALID_ARGUMENT`
/// for a NULL `callback`, since an entry with nothing to dispatch would hold a
/// subscriber and a slot for no reader.
///
/// # Safety
/// * `executor` and `subscription` must be valid, initialised objects.
/// * `context` is passed through untouched and may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_raw(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    callback: crate::subscription::rclc_subscription_raw_callback_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);
    let rx_bytes = subscription_rx_bound(subscription);
    register_subscription_entry(
        executor,
        subscription,
        invocation,
        |rust_exec, node_id, topic, type_name, type_hash, qos| {
            // Checked here, after the state checks, so an uninitialised
            // subscription still answers NOT_INIT rather than "no callback".
            let Some(callback) = callback else {
                return Err(RCL_RET_INVALID_ARGUMENT);
            };
            // Phase 189.M2.b — the single kept C-FFI subscription core.
            rust_exec
                .add_arena_subscription_c_callback::<MESSAGE_BUFFER_SIZE>(
                    node_id, topic, type_name, type_hash, qos, callback, context,
                    None, // Phase 273 W3: group threading is via rclc_executor_add_subscription_in_group
                    // Issue 1376 — the type's bound, as the typed path forwards.
                    rx_bytes,
                )
                .map_err(|e| {
                    // Issue 2304 -- say which subscription and why.
                    crate::support::report_node_refusal(
                        "rclc_executor_add_subscription_raw",
                        format_args!("subscription {} ({})", topic, type_name),
                        e,
                    )
                })
        },
    )
}

/// Register a raw subscription whose callback also receives
/// the sample's wire **attachment** (the C analog of the Rust
/// `node.subscription(t).generic(..).message_info()` builder; rclc's
/// generic-with-info subscription). Direct-arg form (no `rcl_subscription_t`
/// struct): the callback signature differs from the plain
/// `rclc_subscription_raw_callback_t`, so this is its own entry point rather than
/// a flag on `rclc_executor_add_subscription_raw`.
///
/// **Not removable**: it takes no subscription object and hands
/// back nothing, so its entry — slot, arena bytes and subscriber — lives
/// until `rclc_executor_fini`. Kept for ABI compatibility (the change
/// was additive). Prefer [`rclc_executor_add_subscription_with_info`], which
/// registers the same entry into a `rcl_subscription_t` that
/// `rclc_executor_remove_subscription` takes back out.
///
/// `node` may be NULL (legacy single-Node path) or a Node created via
/// `rclc_executor_node_init` (routes to that Node's session). `qos` may be NULL
/// (defaults). Cross-RMW bridges read the bridge_origin tag from the
/// attachment for echo suppression.
///
/// # Safety
/// All non-NULL pointers must be valid; the C strings must be NUL-terminated
/// UTF-8 valid for the duration of the call.
#[deprecated(
    note = "delivers the wire attachment and NO message metadata; use rclc_executor_add_subscription_with_message_info"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_raw_with_info(
    executor: *mut rclc_executor_t,
    node: *const rcl_node_t,
    topic_name: *const c_char,
    type_name: *const c_char,
    type_hash: *const c_char,
    qos: *const crate::qos::rclc_qos_t,
    callback: crate::subscription::rclc_subscription_info_callback_t,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    validate_not_null!(executor, topic_name, type_name, type_hash);
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };

    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_add_subscription_raw_with_info");
    }

    let (Ok(topic_str), Ok(type_str), Ok(type_hash_str)) = (
        core::ffi::CStr::from_ptr(topic_name).to_str(),
        core::ffi::CStr::from_ptr(type_name).to_str(),
        core::ffi::CStr::from_ptr(type_hash).to_str(),
    ) else {
        return RCL_RET_INVALID_ARGUMENT;
    };

    let qos_settings = if qos.is_null() {
        nros_node::QoSProfile::default()
    } else {
        (*qos).to_qos_settings()
    };

    {
        let mut rust_exec = get_executor(executor);
        set_executor_node_identity_from_node(&mut rust_exec, node);
        // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
        // against the identity just set (executor-side remap table).
        let __resolved_name = match rust_exec
            .resolve_entity_name_on(registration_node_id_of(node.as_ref()), topic_str)
        {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        // The name as written, staged for a recording backend while the
        // registration creates the endpoint under its resolved name.
        let _written =
            nros_node::names::WrittenNameScope::enter(topic_str, __resolved_name.as_str());
        let topic_str = __resolved_name.as_str();
        let node_id = match refuse_unbound(
            registration_node_id_of(node.as_ref()),
            rust_exec.nodes().len(),
            "rclc_executor_add_subscription_raw_with_info",
        ) {
            Ok(id) => id,
            Err(rc) => return rc,
        };
        let result = rust_exec.add_arena_subscription_c_info_callback::<MESSAGE_BUFFER_SIZE>(
            node_id,
            topic_str,
            type_str,
            type_hash_str,
            qos_settings,
            cb,
            context,
            // phase-408 W5a / issue 1376 — this entry point takes type NAMES,
            // not an `rcl_subscription_t`, so no descriptor and no bound reach
            // it, and it states none. 0 is "no opinion", not a claim of zero
            // bytes: the subscription keeps the small payload class. A caller
            // that wants the type's bound registers through
            // `rclc_executor_add_subscription_with_info`, which reads it.
            0,
        );
        match result {
            Ok(_handle_id) => {
                executor.handle_count += 1;
                executor.subscription_count += 1;
                RCL_RET_OK
            }
            // Issue 2304 -- say which subscription and why, not a bare ERROR.
            Err(e) => crate::support::report_node_refusal(
                "rclc_executor_add_subscription_raw_with_info",
                format_args!("subscription {} ({})", topic_str, type_str),
                e,
            ),
        }
    }
}

/// Register a raw subscription whose callback also receives the
/// sample's wire **attachment**, into a `rcl_subscription_t` the caller keeps,
/// so it can be REMOVED.
///
/// The removable sibling of [`rclc_executor_add_subscription_raw_with_info`],
/// in the rclc shape every other subscription add has — the info-callback twin
/// of [`rclc_executor_add_subscription_raw`]:
///
/// ```c
/// rclc_subscription_init_default(&sub, &node, &type, "/topic");
/// rclc_executor_add_subscription_with_info(&exec, &sub, on_sample, ctx,
///                                          ON_NEW_DATA);
/// ...
/// rclc_executor_remove_subscription(&exec, &sub);
/// rcl_subscription_fini(&sub);
/// ```
///
/// Topic, type, hash, QoS and node come from the subscription (a caller that
/// holds only type-name strings builds a `rclc_message_type_t` from them — its
/// fields are the same two strings the direct-arg form takes). The entry is
/// the one the direct-arg form registers; what differs is that the
/// subscription records `(handle, executor)` and the trigger table names it,
/// so `rclc_executor_remove_subscription` releases it and
/// `rclc_executor_trigger_one` can name it. The subscription's own plain
/// `callback` field is left untouched; `callback` here is the one dispatched.
///
/// # Returns
/// As [`rclc_executor_add_subscription_raw`]; `RCL_RET_INVALID_ARGUMENT` for a
/// NULL `callback`.
///
/// # Safety
/// * `executor` and `subscription` must be valid, initialised objects.
/// * `context` is passed through untouched and may be NULL.
#[deprecated(
    note = "delivers the wire attachment and NO message metadata; use rclc_executor_add_subscription_with_message_info"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_with_info(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    callback: crate::subscription::rclc_subscription_info_callback_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);
    let rx_bytes = subscription_rx_bound(subscription);
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    register_subscription_entry(
        executor,
        subscription,
        invocation,
        |rust_exec, node_id, topic, type_name, type_hash, qos| {
            rust_exec
                .add_arena_subscription_c_info_callback::<MESSAGE_BUFFER_SIZE>(
                    node_id, topic, type_name, type_hash, qos, cb, context,
                    // Issue 1376 — the type's bound. Unlike the direct-arg
                    // form, this one HAS a subscription and so a descriptor.
                    rx_bytes,
                )
                .map_err(|e| {
                    // Issue 2304 -- say which subscription and why.
                    crate::support::report_node_refusal(
                        "rclc_executor_add_subscription_with_info",
                        format_args!("subscription {} ({})", topic, type_name),
                        e,
                    )
                })
        },
    )
}

/// Register a raw subscription whose callback also receives each message's
/// metadata, into a `rcl_subscription_t` the caller keeps, so it can be
/// REMOVED.
///
/// The callback gets an [`rmw_message_info_t`](crate::subscription::rmw_message_info_t):
/// when the publisher sent the message and when it was received, both
/// sequence numbers, and the publisher's GID, as the backend reported them.
/// `info` is NULL from a backend that reports no metadata.
///
/// ```c
/// rclc_subscription_init_default(&sub, &node, &type, "/topic");
/// rclc_executor_add_subscription_with_message_info(&exec, &sub, on_sample, ctx,
///                                                  ON_NEW_DATA);
/// ...
/// rclc_executor_remove_subscription(&exec, &sub);
/// ```
///
/// It replaces `rclc_executor_add_subscription_with_info` and
/// `rclc_executor_add_subscription_raw_with_info`, whose callbacks receive the
/// wire attachment and no metadata. The executor path is the one C++'s
/// `(msg, const rclcpp::MessageInfo&)` callback takes. The metadata comes
/// with a copying take, so this subscription cannot dispatch in place and
/// claims a receive buffer sized from the subscription's type.
///
/// # Returns
/// As [`rclc_executor_add_subscription_raw`]; `RCL_RET_INVALID_ARGUMENT` for a
/// NULL `callback`.
///
/// # Safety
/// * `executor` and `subscription` must be valid, initialised objects.
/// * `context` is passed through untouched and may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_with_message_info(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    callback: crate::subscription::rclc_subscription_message_info_callback_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);
    let rx_bytes = subscription_rx_bound(subscription);
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    // The context word crosses into a `'static` closure as an address.
    let ctx = context as usize;
    register_subscription_entry(
        executor,
        subscription,
        invocation,
        |rust_exec, node_id, topic, type_name, type_hash, qos| {
            rust_exec
                .add_arena_subscription_msg_info_closure(
                    node_id,
                    topic,
                    type_name,
                    type_hash,
                    qos,
                    rx_bytes,
                    move |data: &[u8], info: Option<&nros_core::MessageInfo>| {
                        let c_info =
                            info.map(crate::subscription::rmw_message_info_t::from_message_info);
                        let info_ptr = c_info.as_ref().map_or(core::ptr::null(), |i| i as *const _);
                        // SAFETY: the caller's callback, with bytes and
                        // metadata valid for the call and its own context.
                        unsafe {
                            cb(
                                data.as_ptr(),
                                data.len(),
                                info_ptr,
                                ctx as *mut core::ffi::c_void,
                            )
                        };
                    },
                )
                .map_err(|e| {
                    crate::support::report_node_refusal(
                        "rclc_executor_add_subscription_with_message_info",
                        format_args!("subscription {} ({})", topic, type_name),
                        e,
                    )
                })
        },
    )
}

/// Add a timer to the executor.
///
/// Wraps the C timer callback in a closure and registers it with the
/// internal nros-node executor.
///
/// # Safety
/// * All pointers must be valid and point to initialized objects
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_timer(
    executor: *mut rclc_executor_t,
    timer: *mut rcl_timer_t,
) -> rcl_ret_t {
    // #5778 -- the census counts the timer in the executor primitive
    // `add_timer_inner` reaches, as it counts every other route's.
    match unsafe { add_timer_inner(executor, timer, None) } {
        Ok(()) => RCL_RET_OK,
        Err(ret) => ret,
    }
}

/// The ONE body behind `rclc_executor_add_timer` and
/// `rclc_executor_add_timer_in_group` (issue 1974).
///
/// Before this the two were copies, and the in-group copy had already drifted:
/// it ignored the timer's clock and registered every grouped timer as a WALL
/// timer, so `rcl_timer_init` + `_add_timer_in_group` silently lost
/// ROS time. Both now take the clock, the callback flavour (plain context or
/// call info) and the autostart state from the timer, and land on the one
/// executor primitive `Executor::register_timer_with_info_on`, whose
/// dispatcher is the single producer of the call info.
///
/// A timer may be added RUNNING or CANCELLED: a cancelled one (initialised
/// with `autostart = false`, or `rcl_timer_cancel`led before being added) is
/// registered cancelled and starts at `rcl_timer_reset`.
///
/// The census counts the timer in the executor primitive this reaches
/// (`register_timer_entry_with`), so neither entry point records it (#5778).
///
/// # Safety
/// All non-NULL pointers must be valid and point to initialized objects.
unsafe fn add_timer_inner(
    executor: *mut rclc_executor_t,
    timer: *mut rcl_timer_t,
    group: Option<&str>,
) -> Result<(), rcl_ret_t> {
    if executor.is_null() || timer.is_null() {
        return Err(RCL_RET_INVALID_ARGUMENT);
    }

    let executor = unsafe { &mut *executor };
    let timer_ref = unsafe { &*timer };

    if executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED {
        return Err(RCL_RET_NOT_INIT);
    }
    let autostart = match timer_ref.state {
        rclc_timer_state_t::RCLC_TIMER_STATE_RUNNING => true,
        rclc_timer_state_t::RCLC_TIMER_STATE_CANCELED => false,
        _ => return Err(RCL_RET_NOT_INIT),
    };

    // Check capacity
    if executor.handle_count >= executor.max_handles {
        return Err(RCLC_RET_FULL);
    }

    // Issue 0505 — this used to truncate ns to MILLISECONDS, so the ABI
    // promised nanoseconds and rejected every sub-millisecond period with
    // INVALID_ARGUMENT (while the Rust API silently turned the same request
    // into a fire-every-spin timer). The executor's timer accounting is
    // microsecond-based, so convert to microseconds and reject only a
    // genuinely sub-microsecond request.
    let period_us = timer_ref.period_ns / 1_000;
    if period_us == 0 {
        return Err(RCL_RET_INVALID_ARGUMENT);
    }

    // phase-430 W1 — the clock the timer was initialised on selects the
    // schedule. A NULL clock is the wall timer `rclc_timer_init_default`
    // makes, which is `TimerClockSource::Steady`. The clock's type is read HERE
    // rather than cached at init because that is where rcl reads it too, and
    // because the mapping has exactly one implementation
    // (`nros_c::nros_timer_clock_source`) shared with the C++ verb. A clock
    // that has been finalised or was never initialised between init and this
    // call is refused rather than defaulted to a wall timer.
    let source = if timer_ref.clock.is_null() {
        nros_node::executor::TimerClockSource::Steady
    } else {
        let clock_ref = unsafe { &*timer_ref.clock };
        if clock_ref.state != crate::clock::rclc_clock_state_t::RCLC_CLOCK_STATE_READY {
            return Err(RCL_RET_NOT_INIT);
        }
        match crate::clock::nros_timer_clock_source(clock_ref.r#type as u8) {
            Some(source) => source,
            None => return Err(RCL_RET_INVALID_ARGUMENT),
        }
    };

    let timer_ptr = timer;
    let period = nros_node::TimerDuration::from_micros(period_us);
    let mut rust_exec = get_executor(executor);
    // GitHub #7731 -- the census files the timer under its init call's line.
    #[cfg(feature = "metadata-mode")]
    let _source = nros::metadata_mode::SourceScope::enter(unsafe { timer_ref.source() });

    // SAFETY (both closures): the C callback and timer pointer remain valid for
    // the lifetime of the executor (same guarantee as rclc). The callback gets
    // the caller's OWN timer, never a copy, which is what lets an rcl callback
    // with no context reach its state through `offsetof` (phase-515 D2).
    let registered = match (timer_ref.get_callback(), timer_ref.get_info_callback()) {
        (Some(c_callback), _) => rust_exec.register_timer_with_info_on(
            None,
            period,
            source,
            autostart,
            group,
            move |info: &nros_node::TimerCallInfo| unsafe {
                c_callback(timer_ptr, info.since_last_call_ns)
            },
        ),
        (None, Some(c_callback)) => rust_exec.register_timer_with_info_on(
            None,
            period,
            source,
            autostart,
            group,
            move |info: &nros_node::TimerCallInfo| {
                let info = crate::timer::rcl_timer_call_info_t::from(*info);
                unsafe { c_callback(timer_ptr, &info) }
            },
        ),
        (None, None) => return Err(RCL_RET_INVALID_ARGUMENT),
    };

    match registered {
        Ok(handle_id) => {
            // Store handle ID and executor pointer for cancel/reset operations
            let timer_mut = unsafe { &mut *timer };
            timer_mut.set_handle_id(handle_id);
            timer_mut.set_executor_ptr(executor_ptr(executor));
            record_trigger_entity(
                &mut executor._handle_entities,
                handle_id,
                timer as *mut core::ffi::c_void,
            );

            executor.handle_count += 1;
            executor.timer_count += 1;
            Ok(())
        }
        // GitHub #7629 -- the timer route was the one issue 2304 missed: a
        // full callback table (`ExecutorFull`, sized by NROS_EXECUTOR_MAX_CBS)
        // came back as a bare RCL_RET_ERROR with nothing printed, so a C
        // component's configure ended the image at "setup failed with code
        // -1" and no line said why. Say which timer and why, and return the
        // mapped code.
        Err(e) => Err(crate::support::report_node_refusal(
            match group {
                Some(_) => "rclc_executor_add_timer_in_group",
                None => "rclc_executor_add_timer",
            },
            format_args!(
                "timer (period {} us{}{})",
                period_us,
                if group.is_some() { ", group " } else { "" },
                group.unwrap_or("")
            ),
            e,
        )),
    }
}

/// Register a subscription in a named callback group.
///
/// Identical to [`rclc_executor_add_subscription_raw`] but additionally
/// passes the group name to the executor so the seeded `group_sched_table`
/// can bind the callback to the group's `SchedContext`. `callback_group` may
/// be NULL or an empty string — both behave identically to
/// `rclc_executor_add_subscription_raw`.
///
/// `callback` and `context` are arguments here, as on the
/// `_raw` path; the subscription struct no longer stores them.
///
/// # Safety
/// All non-NULL pointers must be valid and point to initialized objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_subscription_in_group(
    executor: *mut rclc_executor_t,
    subscription: *mut rcl_subscription_t,
    callback: crate::subscription::rclc_subscription_raw_callback_t,
    context: *mut core::ffi::c_void,
    invocation: rclc_executor_handle_invocation_t,
    callback_group: *const c_char,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);

    let executor = &mut *executor;
    let subscription_ref = &*subscription;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        subscription_ref,
        rclc_subscription_state_t::RCLC_SUBSCRIPTION_STATE_INITIALIZED
    );

    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_add_subscription_in_group");
    }

    {
        // issue 1437 — taken BEFORE `get_executor` borrows `executor`
        // mutably, because the subscription records the arena it was
        // registered into and the borrow checker will not hand out a second
        // `&mut` inside the same block.
        let executor_ptr = executor as *mut _ as *mut core::ffi::c_void;
        let mut rust_exec = get_executor(executor);

        let topic_str = core::str::from_utf8_unchecked(
            &subscription_ref.topic_name[..subscription_ref.topic_name_len],
        );
        let type_str = core::str::from_utf8_unchecked(
            &subscription_ref.type_name[..subscription_ref.type_name_len],
        );
        let type_hash_str = core::str::from_utf8_unchecked(
            &subscription_ref.type_hash[..subscription_ref.type_hash_len],
        );
        let qos = subscription_ref.get_qos_settings();
        let callback = match callback {
            Some(cb) => cb,
            None => return RCL_RET_INVALID_ARGUMENT,
        };

        set_executor_node_identity(&mut rust_exec, subscription_ref.node);
        // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
        // against the identity just set (executor-side remap table).
        let __resolved_name = match rust_exec
            .resolve_entity_name_on(registration_node_id(subscription_ref.node), topic_str)
        {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        // The name as written, staged for a recording backend while the
        // registration creates the endpoint under its resolved name.
        let _written =
            nros_node::names::WrittenNameScope::enter(topic_str, __resolved_name.as_str());
        let topic_str = __resolved_name.as_str();

        let node_id = match refuse_unbound(
            registration_node_id(subscription_ref.node),
            rust_exec.nodes().len(),
            "rclc_executor_add_subscription_in_group",
        ) {
            Ok(id) => id,
            Err(rc) => return rc,
        };

        // Extract the group name from the C string (NULL or empty ⇒ None).
        let group_str = if callback_group.is_null() {
            None
        } else {
            let s = core::ffi::CStr::from_ptr(callback_group)
                .to_str()
                .unwrap_or("");
            if s.is_empty() { None } else { Some(s) }
        };

        let result = rust_exec.add_arena_subscription_c_callback::<MESSAGE_BUFFER_SIZE>(
            node_id,
            topic_str,
            type_str,
            type_hash_str,
            qos,
            callback,
            context,
            group_str,
            // Issue 1376 — the type's bound, as the typed path forwards.
            subscription_rx_bound(subscription),
        );

        match result {
            Ok(handle_id) => {
                let sub_mut = &mut *subscription;
                sub_mut.set_arena_entry(handle_id, executor_ptr);
                record_trigger_entity(
                    &mut executor._handle_entities,
                    handle_id,
                    subscription as *mut core::ffi::c_void,
                );

                // Apply invocation override if not the default (on-new-data = 0).
                if invocation == rclc_executor_handle_invocation_t::ALWAYS {
                    rust_exec.set_invocation(handle_id, nros_node::InvocationMode::Always);
                }

                executor.handle_count += 1;
                // Issue 1631 — every other subscription add counts here, and
                // `rclc_executor_remove_subscription` uncounts.
                executor.subscription_count += 1;
                RCL_RET_OK
            }
            // Issue 2304 -- say which subscription and why, not a bare ERROR.
            Err(e) => crate::support::report_node_refusal(
                "rclc_executor_add_subscription_in_group",
                format_args!("subscription {} ({})", topic_str, type_str),
                e,
            ),
        }
    }
}

/// Register a timer in a named callback group.
///
/// Identical to `rclc_executor_add_timer` but additionally passes the
/// group name so the seeded `group_sched_table` can bind the callback to the
/// group's `SchedContext`. `callback_group` may be NULL or empty — both behave
/// identically to `rclc_executor_add_timer`.
///
/// # Safety
/// All non-NULL pointers must be valid and point to initialized objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_timer_in_group(
    executor: *mut rclc_executor_t,
    timer: *mut rcl_timer_t,
    callback_group: *const c_char,
) -> rcl_ret_t {
    // Extract the group name (NULL or empty ⇒ None). The C timer struct
    // carries no node_id, so the group lookup falls back to the executor's
    // primary node — sufficient for the single-node C use case.
    let group_str = if callback_group.is_null() {
        None
    } else {
        let s = unsafe { core::ffi::CStr::from_ptr(callback_group) }
            .to_str()
            .unwrap_or("");
        if s.is_empty() { None } else { Some(s) }
    };
    match unsafe { add_timer_inner(executor, timer, group_str) } {
        Ok(()) => RCL_RET_OK,
        Err(ret) => ret,
    }
}

/// Register a service server, supplying its request
/// callback HERE rather than at `*_init`.
///
/// `rclc_service_init_default` takes no callback (rclc's arity), so the handler
/// that used to ride on ~~`nros_service_init`~~ is supplied at registration — the
/// call rclc calls `rclc_executor_add_service`. The `nros_` prefix is kept for
/// the same reason as `rclc_executor_add_subscription_raw`: rclc's
/// `rclc_executor_add_service` carries caller-owned `request_msg` /
/// `response_msg` storage and a `void (*)(const void *, void *)` handler, while
/// ours is a CDR-byte handler that RETURNS a value. Same capability, different
/// signature, and only a signature can carry a name. A generated
/// `<Srv>_executor_add_service(executor, service, &handler)` wraps it for the
/// typed path.
///
/// The arena entry owns `callback` and `context`; the service struct keeps
/// neither. This replaced the two-argument
/// ~~`nros_executor_add_service`~~, which dispatched a callback an init call had
/// stored in the struct.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` for a NULL `callback`
/// * `RCLC_RET_FULL` when the executor has no handle left
/// * `RCL_RET_ERROR` when the server could not be created
///
/// # Safety
/// * Both pointers must reference initialized objects.
/// * `context` is passed through untouched and may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_service_raw(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    callback: crate::service::rclc_service_raw_callback_t,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    let callback = match callback {
        Some(cb) => ServiceRawCallback::Plain(cb),
        None => return RCL_RET_INVALID_ARGUMENT,
    };
    unsafe { add_service_raw(executor, service, callback, context) }
}

/// [`rclc_executor_add_service_raw`] whose callback also receives
/// the request's `rmw_request_id_t`: rclc's
/// `rclc_executor_add_service_with_request_id`, in this API's CDR-byte form.
///
/// rclc passes `(request, request_id, response)`; so does
/// `rclc_service_raw_callback_with_request_id_t`, with the byte lengths and the
/// context word every raw callback here carries:
///
/// ```c
/// static bool on_request(const uint8_t *req, size_t req_len,
///                        rmw_request_id_t *request_id,
///                        uint8_t *resp, size_t resp_cap, size_t *resp_len,
///                        void *context);
/// rclc_executor_add_service_raw_with_request_id(&exec, &service, on_request, ctx);
/// ```
///
/// `request_id` names who sent the request being answered — the client's
/// writer GUID and the sequence number that client assigned — as the RMW
/// backend reported it. A backend that reports no id leaves it all zero.
/// Which backends report it: zenoh, Cyclone DDS and XRCE-DDS.
///
/// # Returns
/// As [`rclc_executor_add_service_raw`].
///
/// # Safety
/// As [`rclc_executor_add_service_raw`]. `request_id` is valid for the
/// duration of the callback only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_service_raw_with_request_id(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    callback: crate::service::rclc_service_raw_callback_with_request_id_t,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    let callback = match callback {
        Some(cb) => ServiceRawCallback::WithRequestId(cb),
        None => return RCL_RET_INVALID_ARGUMENT,
    };
    unsafe { add_service_raw(executor, service, callback, context) }
}

/// rclc's `rclc_service_callback_t`: the request and response in the
/// caller's own message storage.
pub type rclc_service_callback_t = Option<
    unsafe extern "C" fn(request: *const core::ffi::c_void, response: *mut core::ffi::c_void),
>;

/// rclc's `rclc_service_callback_with_request_id_t`.
pub type rclc_service_callback_with_request_id_t = Option<
    unsafe extern "C" fn(
        request: *const core::ffi::c_void,
        request_id: *mut crate::service::rmw_request_id_t,
        response: *mut core::ffi::c_void,
    ),
>;

/// rclc's `rclc_service_callback_with_context_t`.
pub type rclc_service_callback_with_context_t = Option<
    unsafe extern "C" fn(
        request: *const core::ffi::c_void,
        response: *mut core::ffi::c_void,
        context: *mut core::ffi::c_void,
    ),
>;

/// rclc's `rclc_client_callback_t`: the response in the caller's own message
/// storage.
pub type rclc_client_callback_t = Option<unsafe extern "C" fn(response: *const core::ffi::c_void)>;

/// rclc's `rclc_client_callback_with_request_id_t`: the response
/// in the caller's own message storage, and the id of the request it answers.
pub type rclc_client_callback_with_request_id_t = Option<
    unsafe extern "C" fn(
        response: *const core::ffi::c_void,
        request_id: *mut crate::service::rmw_request_id_t,
    ),
>;

/// The user callback a typed service dispatches to — one of rclc's three.
#[derive(Clone, Copy)]
enum TypedServiceCallback {
    Plain(unsafe extern "C" fn(*const core::ffi::c_void, *mut core::ffi::c_void)),
    WithRequestId(
        unsafe extern "C" fn(
            *const core::ffi::c_void,
            *mut crate::service::rmw_request_id_t,
            *mut core::ffi::c_void,
        ),
    ),
    WithContext(
        unsafe extern "C" fn(
            *const core::ffi::c_void,
            *mut core::ffi::c_void,
            *mut core::ffi::c_void,
        ),
        *mut core::ffi::c_void,
    ),
}

/// What a typed service's trampoline needs at dispatch: the caller's two
/// messages, the descriptor's two codec halves and the callback. Five words
/// where the raw entry has one context, so it rides as an arena-owned CAPTURE
/// (copied at registration; released with the entry) and the C struct keeps
/// nothing (RFC-0096 D9).
#[repr(C)]
#[derive(Clone, Copy)]
struct TypedServiceCapture {
    request: *mut core::ffi::c_void,
    response: *mut core::ffi::c_void,
    request_deserialize: unsafe extern "C" fn(*const u8, usize, *mut core::ffi::c_void) -> i32,
    response_serialize:
        unsafe extern "C" fn(*const core::ffi::c_void, *mut u8, usize, *mut usize) -> i32,
    callback: TypedServiceCallback,
}

impl TypedServiceCapture {
    fn as_bytes(&self) -> &[u8] {
        // SAFETY: a `Copy` value of plain pointers, read as its own bytes for
        // the arena to copy; the copy is read back only as this type.
        unsafe {
            core::slice::from_raw_parts(
                self as *const Self as *const u8,
                core::mem::size_of::<Self>(),
            )
        }
    }
}

/// The typed service's dispatch: deserialise the request into the caller's
/// storage, run rclc's callback, serialise the caller's response. A request
/// that does not deserialise, or a response that does not serialise into the
/// reply buffer, sends no reply (`false`), as the raw path's callback can.
unsafe extern "C" fn typed_service_trampoline(
    req: *const u8,
    req_len: usize,
    request_id: *mut nros_node::RawRequestId,
    resp: *mut u8,
    resp_cap: usize,
    resp_len: *mut usize,
    context: *mut core::ffi::c_void,
) -> bool {
    // SAFETY: `context` is the arena copy of the `TypedServiceCapture` this
    // entry was registered with.
    let cap = unsafe { &*(context as *const TypedServiceCapture) };
    if unsafe { (cap.request_deserialize)(req, req_len, cap.request) } != 0 {
        return false;
    }
    match cap.callback {
        TypedServiceCallback::Plain(cb) => unsafe { cb(cap.request, cap.response) },
        TypedServiceCallback::WithRequestId(cb) => unsafe {
            cb(cap.request, request_id, cap.response)
        },
        TypedServiceCallback::WithContext(cb, ctx) => unsafe { cb(cap.request, cap.response, ctx) },
    }
    let mut len = 0usize;
    if unsafe { (cap.response_serialize)(cap.response, resp, resp_cap, &mut len) } != 0
        || len > resp_cap
    {
        return false;
    }
    unsafe { *resp_len = len };
    true
}

/// The descriptor's codec for a typed service, or the reason there is none.
unsafe fn typed_service_capture(
    service: *mut rcl_service_t,
    request: *mut core::ffi::c_void,
    response: *mut core::ffi::c_void,
    callback: TypedServiceCallback,
) -> Result<TypedServiceCapture, rcl_ret_t> {
    if service.is_null() || request.is_null() || response.is_null() {
        return Err(RCL_RET_INVALID_ARGUMENT);
    }
    let type_info = unsafe { (*service).type_support.as_ref() }.ok_or(RCL_RET_UNSUPPORTED)?;
    match (type_info.request_deserialize, type_info.response_serialize) {
        (Some(request_deserialize), Some(response_serialize)) => Ok(TypedServiceCapture {
            request,
            response,
            request_deserialize,
            response_serialize,
            callback,
        }),
        _ => Err(RCL_RET_UNSUPPORTED),
    }
}

/// rclc's `rclc_executor_add_service(executor, service, request_msg,
/// response_msg, callback)`.
///
/// On each request the executor deserialises it into `request_msg` through
/// the service's descriptor, calls `callback(request_msg, response_msg)`, and
/// sends `response_msg` serialised back, as rclc does. Both messages are the
/// caller's and must outlive the registration. The raw CDR form is
/// [`rclc_executor_add_service_raw`].
///
/// ADOPT-BOUNDED: a request that does not deserialise is dropped with no
/// reply, and a response larger than the image's message buffer is not sent —
/// where rclc's allocator-backed messages would grow.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` — a NULL argument or callback
/// * `RCL_RET_UNSUPPORTED` — the service's descriptor carries no codec (one
///   built from type names alone); use [`rclc_executor_add_service_raw`]
/// * otherwise as [`rclc_executor_add_service_raw`]
///
/// # Safety
/// `executor` and `service` must be initialised; `request_msg` and
/// `response_msg` must be the service type's request and response storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_service(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    request_msg: *mut core::ffi::c_void,
    response_msg: *mut core::ffi::c_void,
    callback: rclc_service_callback_t,
) -> rcl_ret_t {
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    unsafe {
        add_typed_service(
            executor,
            service,
            request_msg,
            response_msg,
            TypedServiceCallback::Plain(cb),
        )
    }
}

/// rclc's `rclc_executor_add_service_with_request_id`.
/// [`rclc_executor_add_service`] whose callback also receives the request's
/// `rmw_request_id_t`, as [`rclc_executor_add_service_raw_with_request_id`]
/// reports it.
///
/// # Safety
/// As [`rclc_executor_add_service`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_service_with_request_id(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    request_msg: *mut core::ffi::c_void,
    response_msg: *mut core::ffi::c_void,
    callback: rclc_service_callback_with_request_id_t,
) -> rcl_ret_t {
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    unsafe {
        add_typed_service(
            executor,
            service,
            request_msg,
            response_msg,
            TypedServiceCallback::WithRequestId(cb),
        )
    }
}

/// rclc's `rclc_executor_add_service_with_context`.
/// [`rclc_executor_add_service`] whose callback also receives `context`,
/// passed through untouched.
///
/// # Safety
/// As [`rclc_executor_add_service`]; `context` may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_service_with_context(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    request_msg: *mut core::ffi::c_void,
    response_msg: *mut core::ffi::c_void,
    callback: rclc_service_callback_with_context_t,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    unsafe {
        add_typed_service(
            executor,
            service,
            request_msg,
            response_msg,
            TypedServiceCallback::WithContext(cb, context),
        )
    }
}

unsafe fn add_typed_service(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    request_msg: *mut core::ffi::c_void,
    response_msg: *mut core::ffi::c_void,
    callback: TypedServiceCallback,
) -> rcl_ret_t {
    match unsafe { typed_service_capture(service, request_msg, response_msg, callback) } {
        Ok(capture) => unsafe {
            add_service_raw(
                executor,
                service,
                ServiceRawCallback::Typed(capture),
                core::ptr::null_mut(),
            )
        },
        Err(ret) => ret,
    }
}

/// What a typed client's trampoline needs: the caller's response storage, the
/// descriptor's deserialiser and the callback, as an arena-owned capture.
#[repr(C)]
#[derive(Clone, Copy)]
struct TypedClientCapture {
    response: *mut core::ffi::c_void,
    response_deserialize: unsafe extern "C" fn(*const u8, usize, *mut core::ffi::c_void) -> i32,
    callback: unsafe extern "C" fn(*const core::ffi::c_void),
}

/// The typed client's dispatch: deserialise the reply into the caller's
/// storage and hand it to rclc's callback. A reply that does not deserialise
/// is dropped without a callback.
unsafe extern "C" fn typed_client_trampoline(
    data: *const u8,
    len: usize,
    context: *mut core::ffi::c_void,
) {
    // SAFETY: `context` is the arena copy of this entry's `TypedClientCapture`.
    let cap = unsafe { &*(context as *const TypedClientCapture) };
    if unsafe { (cap.response_deserialize)(data, len, cap.response) } == 0 {
        unsafe { (cap.callback)(cap.response) };
    }
}

/// rclc's `rclc_executor_add_client(executor, client, response_msg,
/// callback)`.
///
/// Registers the client (what [`rclc_executor_attach_client`] does) with a
/// response callback: each reply is deserialised into `response_msg` through
/// the client's descriptor and `callback(response_msg)` runs, as rclc's does.
/// `response_msg` is the caller's and must outlive the registration. Requests
/// go out with ~~`rclc_client_send_request`~~ as before;
/// `rclc_client_set_response_callback` replaces the typed callback with a raw
/// one.
///
/// ADOPT-BOUNDED: a reply that does not deserialise is dropped without a
/// callback.
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` — a NULL argument or callback
/// * `RCL_RET_UNSUPPORTED` — the client's descriptor carries no response
///   deserialiser; use [`rclc_executor_attach_client`] and a raw callback
/// * otherwise as [`rclc_executor_attach_client`]
///
/// # Safety
/// `executor` and `client` must be initialised; `response_msg` must be the
/// service type's response storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_client(
    executor: *mut rclc_executor_t,
    client: *mut rcl_client_t,
    response_msg: *mut core::ffi::c_void,
    callback: rclc_client_callback_t,
) -> rcl_ret_t {
    let Some(callback) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    if client.is_null() || response_msg.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let Some(response_deserialize) =
        (unsafe { (*client).type_support.as_ref() }).and_then(|t| t.response_deserialize)
    else {
        return RCL_RET_UNSUPPORTED;
    };
    let capture = TypedClientCapture {
        response: response_msg,
        response_deserialize,
        callback,
    };
    // SAFETY: a `Copy` value of plain pointers, read as its own bytes for the
    // arena to copy; the copy is read back only as this type.
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &capture as *const TypedClientCapture as *const u8,
            core::mem::size_of::<TypedClientCapture>(),
        )
    };
    unsafe {
        attach_client_with(
            executor,
            client,
            Some(typed_client_trampoline),
            None,
            Some(bytes),
        )
    }
}

/// What issue 2136's typed request-id client trampoline needs: the caller's
/// response storage, the descriptor's deserialiser and rclc's callback.
#[repr(C)]
#[derive(Clone, Copy)]
struct TypedClientRequestIdCapture {
    response: *mut core::ffi::c_void,
    response_deserialize: unsafe extern "C" fn(*const u8, usize, *mut core::ffi::c_void) -> i32,
    callback: unsafe extern "C" fn(*const core::ffi::c_void, *mut crate::service::rmw_request_id_t),
}

/// The typed request-id client's dispatch: deserialise the reply into the
/// caller's storage and hand it, with the request id, to rclc's callback. A
/// reply that does not deserialise is dropped without a callback.
unsafe extern "C" fn typed_client_request_id_trampoline(
    data: *const u8,
    len: usize,
    request_id: *mut nros_node::RawRequestId,
    context: *mut core::ffi::c_void,
) {
    // SAFETY: `context` is the arena copy of this entry's capture.
    let cap = unsafe { &*(context as *const TypedClientRequestIdCapture) };
    if unsafe { (cap.response_deserialize)(data, len, cap.response) } == 0 {
        // `rmw_request_id_t` is an alias of `RawRequestId` (same layout).
        unsafe { (cap.callback)(cap.response, request_id.cast()) };
    }
}

/// rclc's `rclc_executor_add_client_with_request_id(executor, client,
/// response_msg, callback)`.
///
/// [`rclc_executor_add_client`] whose callback also receives the id of the
/// request each reply answers, as rclc's does: `request_id->sequence_number`
/// is the sequence number the request went out under (the one the reply was
/// matched on), and
/// `request_id->writer_guid` is this client's request-writer GUID where the
/// backend reports it through `take_response_with_info` (zenoh, Cyclone DDS),
/// all zero where it does not (XRCE-DDS, whose Agent owns the writer).
///
/// ADOPT-BOUNDED as [`rclc_executor_add_client`]: a reply that does not
/// deserialise is dropped without a callback.
///
/// # Returns
/// As [`rclc_executor_add_client`].
///
/// # Safety
/// As [`rclc_executor_add_client`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_client_with_request_id(
    executor: *mut rclc_executor_t,
    client: *mut rcl_client_t,
    response_msg: *mut core::ffi::c_void,
    callback: rclc_client_callback_with_request_id_t,
) -> rcl_ret_t {
    let Some(callback) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    if client.is_null() || response_msg.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let Some(response_deserialize) =
        (unsafe { (*client).type_support.as_ref() }).and_then(|t| t.response_deserialize)
    else {
        return RCL_RET_UNSUPPORTED;
    };
    let capture = TypedClientRequestIdCapture {
        response: response_msg,
        response_deserialize,
        callback,
    };
    // SAFETY: a `Copy` value of plain pointers, read as its own bytes for the
    // arena to copy; the copy is read back only as this type.
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &capture as *const TypedClientRequestIdCapture as *const u8,
            core::mem::size_of::<TypedClientRequestIdCapture>(),
        )
    };
    unsafe {
        attach_client_with(
            executor,
            client,
            None,
            Some(typed_client_request_id_trampoline),
            Some(bytes),
        )
    }
}

/// Issue 2081 — the two raw service callback shapes one registration body
/// serves.
#[derive(Clone, Copy)]
enum ServiceRawCallback {
    Plain(nros_node::RawServiceCallback),
    WithRequestId(nros_node::RawServiceRequestIdCallback),
    /// phase-515 C3 — rclc's typed forms: the trampoline below, reading this
    /// capture from the arena.
    Typed(TypedServiceCapture),
}

unsafe fn add_service_raw(
    executor: *mut rclc_executor_t,
    service: *mut rcl_service_t,
    callback: ServiceRawCallback,
    context: *mut core::ffi::c_void,
) -> rcl_ret_t {
    validate_not_null!(executor, service);

    let executor = &mut *executor;
    let service_ref = &*service;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        service_ref,
        rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED
    );

    // Check capacity
    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_add_service");
    }

    {
        let mut rust_exec = get_executor(executor);

        // Extract metadata from service struct
        let service_name = core::str::from_utf8_unchecked(
            &service_ref.service_name[..service_ref.service_name_len],
        );
        let type_str =
            core::str::from_utf8_unchecked(&service_ref.type_name[..service_ref.type_name_len]);
        let type_hash_str =
            core::str::from_utf8_unchecked(&service_ref.type_hash[..service_ref.type_hash_len]);

        // Propagate node identity for liveliness key expression.
        set_executor_node_identity(&mut rust_exec, service_ref.node);
        // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
        // against the identity just set (executor-side remap table).
        let __resolved_name = match rust_exec
            .resolve_entity_name_on(registration_node_id(service_ref.node), service_name)
        {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        // The name as written, staged for a recording backend while the
        // registration creates the endpoint under its resolved name.
        let _written =
            nros_node::names::WrittenNameScope::enter(service_name, __resolved_name.as_str());
        let service_name = __resolved_name.as_str();

        // Phase 104.C.8.b — route multi-Node services through the
        // `_on(NodeId, ...)` variant when the Node was created via
        // `rclc_executor_node_init`.
        let node_id = match refuse_unbound(
            registration_node_id(service_ref.node),
            rust_exec.nodes().len(),
            "rclc_executor_add_service",
        ) {
            Ok(id) => id,
            Err(rc) => return rc,
        };
        // Phase 193.4 — the service's QoS (set via rclc_service_init_with_qos;
        // defaults to services_default via nros_service_init).
        let svc_qos = service_ref.get_qos_settings();
        // Phase 189.M3.3.a — capture the requested sched-context slot before the
        // `&mut *service` reborrow in the Ok arm (avoids an aliasing borrow).
        let requested_sc = service_ref.options.sched_context;
        let result = match (callback, node_id) {
            (ServiceRawCallback::Plain(callback), Some(node_id)) => rust_exec
                .register_service_raw_sized_on::<MESSAGE_BUFFER_SIZE, MESSAGE_BUFFER_SIZE>(
                    node_id,
                    service_name,
                    type_str,
                    type_hash_str,
                    svc_qos,
                    callback,
                    context,
                ),
            (ServiceRawCallback::Plain(callback), None) => rust_exec
                .register_service_raw_sized::<MESSAGE_BUFFER_SIZE, MESSAGE_BUFFER_SIZE>(
                    service_name,
                    type_str,
                    type_hash_str,
                    svc_qos,
                    callback,
                    context,
                ),
            (ServiceRawCallback::Typed(capture), node_id) => rust_exec
                .register_service_raw_with_request_id_sized::<
                    MESSAGE_BUFFER_SIZE,
                    MESSAGE_BUFFER_SIZE,
                >(
                    node_id,
                    service_name,
                    type_str,
                    type_hash_str,
                    svc_qos,
                    typed_service_trampoline,
                    core::ptr::null_mut(),
                    Some(capture.as_bytes()),
                    None,
                ),
            (ServiceRawCallback::WithRequestId(callback), node_id) => rust_exec
                .register_service_raw_with_request_id_sized::<
                    MESSAGE_BUFFER_SIZE,
                    MESSAGE_BUFFER_SIZE,
                >(
                    node_id,
                    service_name,
                    type_str,
                    type_hash_str,
                    svc_qos,
                    callback,
                    context,
                    None,
                    None,
                ),
        };

        match result {
            Ok(handle_id) => {
                record_trigger_entity(
                    &mut executor._handle_entities,
                    handle_id,
                    service as *mut core::ffi::c_void,
                );
                // Phase 189.M3.3.a — apply a scheduling-context binding requested
                // via `rclc_service_init_with_options`. Done *before* the
                // `executor as *mut _` store below so `rust_exec`'s borrow of
                // `executor._opaque` ends here (no overlap with the whole-executor
                // reborrow). `0` = inherit the default (no-op). An unknown slot
                // fails the registration so the caller learns the binding was
                // rejected rather than silently dropped (mirrors subscriptions).
                if requested_sc != 0 {
                    let sc_id = nros_node::executor::sched_context::SchedContextId(requested_sc);
                    if rust_exec
                        .bind_handle_to_sched_context(handle_id, sc_id)
                        .is_err()
                    {
                        return RCL_RET_INVALID_ARGUMENT;
                    }
                }

                let service_mut = &mut *service;
                service_mut._internal.arena_entry_index = handle_id.slot() as i32;
                service_mut._internal.executor_ptr = executor as *mut _ as *mut core::ffi::c_void;

                executor.handle_count += 1;
                executor.service_count += 1;
                RCL_RET_OK
            }
            // Issue 2304 -- say which service server and why, not a bare ERROR.
            Err(e) => crate::support::report_node_refusal(
                "rclc_executor_add_service",
                format_args!("service server {} ({})", service_name, type_str),
                e,
            ),
        }
    }
}

/// Add a service client to the executor.
///
/// Creates the underlying `RmwServiceClient` inside the executor's arena
/// and stashes the executor pointer + arena entry index into the
/// client's `_internal` blob so subsequent calls to `rclc_client_call`,
/// `rclc_client_send_request_async`, and friends can drive the executor
/// without taking it as an explicit argument.
///
/// Must be called exactly once after `rclc_client_init_default` and before any
/// send/call. Calling it twice on the same client returns
/// `RCLC_RET_BAD_SEQUENCE`.
///
/// # Safety
/// * Both pointers must reference initialized objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_attach_client(
    executor: *mut rclc_executor_t,
    client: *mut rcl_client_t,
) -> rcl_ret_t {
    // phase-487 W2 — no callback yet: `rclc_client_set_response_callback`
    // writes the user's pair into this entry, and `rclc_client_call` swaps a
    // one-shot capture in and out of it. Until W2 the entry held a trampoline
    // whose context was the `rcl_client_t` itself, so a late reply read the C
    // struct (issue 1631's use-after-free).
    unsafe { attach_client_with(executor, client, None, None, None) }
}

/// The one client registration body: [`rclc_executor_attach_client`] with no
/// callback, and phase-515 C3's typed [`rclc_executor_add_client`] with its
/// trampoline and the arena-owned capture that trampoline reads.
unsafe fn attach_client_with(
    executor: *mut rclc_executor_t,
    client: *mut rcl_client_t,
    cb: Option<nros_node::RawResponseCallback>,
    request_id_cb: Option<nros_node::RawResponseRequestIdCallback>,
    capture: Option<&[u8]>,
) -> rcl_ret_t {
    validate_not_null!(executor, client);

    let executor = &mut *executor;
    let client_ref = &*client;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        client_ref,
        rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED
    );

    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_add_client");
    }

    {
        let opaque_ptr = executor_ptr(executor);
        let mut rust_exec = get_executor_from_ptr(opaque_ptr);

        let service_name =
            core::str::from_utf8_unchecked(&client_ref.service_name[..client_ref.service_name_len]);
        let type_str =
            core::str::from_utf8_unchecked(&client_ref.type_name[..client_ref.type_name_len]);
        let type_hash_str =
            core::str::from_utf8_unchecked(&client_ref.type_hash[..client_ref.type_hash_len]);

        // Propagate node identity for liveliness key expression.
        set_executor_node_identity(&mut rust_exec, client_ref.node);
        // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
        // against the identity just set (executor-side remap table).
        let __resolved_name = match rust_exec
            .resolve_entity_name_on(registration_node_id(client_ref.node), service_name)
        {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        // The name as written, staged for a recording backend while the
        // registration creates the endpoint under its resolved name.
        let _written =
            nros_node::names::WrittenNameScope::enter(service_name, __resolved_name.as_str());
        let service_name = __resolved_name.as_str();

        // Phase 104.C.8.b — service-client multi-Node dispatch.
        let node_id = match refuse_unbound(
            registration_node_id(client_ref.node),
            rust_exec.nodes().len(),
            "rclc_executor_add_client",
        ) {
            Ok(id) => id,
            Err(rc) => return rc,
        };
        // Phase 193.4b — the client's QoS (set via rclc_client_init_with_qos;
        // defaults to services_default via rclc_client_init_default).
        let client_qos = client_ref.get_qos_settings();
        // Phase 189.M3.3.a — capture the requested sched-context slot before the
        // `&mut *client` reborrow in the Ok arm (avoids an aliasing borrow).
        let requested_sc = client_ref.options.sched_context;
        let result = rust_exec.register_service_client_raw_capturing::<MESSAGE_BUFFER_SIZE>(
            node_id,
            service_name,
            type_str,
            type_hash_str,
            client_qos,
            cb,
            capture,
        );

        match result {
            Ok(handle_id) => {
                // Issue 2136 — the request-id shape rides beside the plain
                // one, with the same capture as its context.
                if request_id_cb.is_some() {
                    match rust_exec.service_client_entry_mut(handle_id.slot()) {
                        Some(entry) => entry.request_id_callback = request_id_cb,
                        None => return RCL_RET_ERROR,
                    }
                }
                record_trigger_entity(
                    &mut executor._handle_entities,
                    handle_id,
                    client as *mut core::ffi::c_void,
                );
                // Phase 189.M3.3.a — apply a sched-context binding requested via
                // `rclc_client_init_with_options`, *before* the `executor as
                // *mut _` store below so `rust_exec`'s `executor._opaque` borrow
                // ends here (no overlap with the whole-executor reborrow). `0` =
                // inherit (no-op); an unknown slot fails registration.
                if requested_sc != 0 {
                    let sc_id = nros_node::executor::sched_context::SchedContextId(requested_sc);
                    if rust_exec
                        .bind_handle_to_sched_context(handle_id, sc_id)
                        .is_err()
                    {
                        return RCL_RET_INVALID_ARGUMENT;
                    }
                }

                let client_mut = &mut *client;
                client_mut._internal.arena_entry_index = handle_id.slot() as i32;
                client_mut._internal.executor_ptr = executor as *mut _ as *mut core::ffi::c_void;
                client_mut.state = rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED;

                executor.handle_count += 1;
                RCL_RET_OK
            }
            // Issue 2304 -- say which service client and why, not a bare ERROR.
            Err(e) => crate::support::report_node_refusal(
                "rclc_executor_add_client",
                format_args!("service client {} ({})", service_name, type_str),
                e,
            ),
        }
    }
}

// ~~`nros_executor_add_guard_condition`~~ was RETIRED by phase-417 W4.e, with no
// forwarder (RFC-0089 stage 6 step B). It was the third of three calls a C
// caller had to make, and the only one that did anything: `init` and
// `set_callback` left the object inert, so a guard condition was unregistered —
// `handle_id == SIZE_MAX`, triggers landing on a local flag no executor
// watches — for however long the caller took to reach this function, and
// forever if it never did (the one in-tree example never did).
//
// The creation verb is `rclc_node_create_guard_condition(node, out, cb, ctx)`
// in `guard_condition.rs`: one call, on the owner a caller has in hand, with
// the callback bound at creation like every other entity (RFC-0041/0043) and
// the node's `SchedContext` inherited like every other handle the node makes.

/// Add an action server to the executor.
///
/// Extracts metadata from the action server struct, creates callback
/// trampolines, and registers with the internal executor.
///
/// # Safety
/// * All pointers must be valid and point to initialized objects
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_attach_action_server(
    executor: *mut rclc_executor_t,
    server: *mut rcl_action_server_t,
) -> rcl_ret_t {
    validate_not_null!(executor, server);

    let executor = &mut *executor;
    let server_ref = &*server;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        server_ref,
        rclc_action_server_state_t::RCLC_ACTION_SERVER_STATE_INITIALIZED
    );

    // Check capacity
    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_attach_action_server");
    }

    {
        // Grab the opaque pointer before borrowing for get_executor to avoid double borrow.
        let opaque_ptr = executor_ptr(executor);
        let mut rust_exec = get_executor_from_ptr(opaque_ptr);

        // Extract metadata from action server struct
        let action_name =
            core::str::from_utf8_unchecked(&server_ref.action_name[..server_ref.action_name_len]);
        let type_str =
            core::str::from_utf8_unchecked(&server_ref.type_name[..server_ref.type_name_len]);
        let type_hash_str =
            core::str::from_utf8_unchecked(&server_ref.type_hash[..server_ref.type_hash_len]);

        // The goal callback is required (validated during init too).
        // GitHub #6839 -- the server answers a goal it does not know with the
        // descriptor's default response; a descriptor from an older generator
        // has none, and an empty reply is one no ROS 2 client can decode.
        if server_ref
            .type_support
            .as_ref()
            .and_then(|t| t.get_result_response_serialize_default)
            .is_none()
        {
            nros_log::log_error!(
                nros_log::get_logger("nros-c"),
                "rclc_executor_attach_action_server: REFUSED, the action type '{}' has no \
                 GetResult_Response codec, so it was generated by codegen 21 or older (this \
                 runtime's actions need codegen 22). An action result now travels as the whole \
                 reply, one CDR stream. Regenerate the interfaces with `nros configure`.",
                core::str::from_utf8(&server_ref.type_name[..server_ref.type_name_len])
                    .unwrap_or("?")
            );
            return RCL_RET_INVALID_ARGUMENT;
        }
        if server_ref.goal_callback.is_none() {
            return RCL_RET_INVALID_ARGUMENT;
        }

        // Create the internal struct (handle filled after registration).
        // Phase 87.5: ActionServerInternal is now a typed `#[repr(C)]` field,
        // not an opaque blob — assign by value.
        let server_mut = &mut *server;
        server_mut._internal = ActionServerInternal {
            handle: nros_node::ActionServerRawHandle::invalid(),
            executor_ptr: opaque_ptr,
        };
        // phase-487 W4 — the trampolines' context is the server itself, whose
        // callback record they read. It was `&_internal`, which held a second
        // copy of that record and a pointer back to the server. The server
        // stays the arena entry's context either way: its callbacks receive
        // it, and the C++ action server is the same shape (phase-456 W3b-ii
        // refused moving the record into the arena; RFC-0096 D9's C half).
        let context = server as *mut core::ffi::c_void;

        // Propagate node identity for liveliness key expression.
        set_executor_node_identity(&mut rust_exec, server_ref.node);
        // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
        // against the identity just set (executor-side remap table).
        let __resolved_name = match rust_exec
            .resolve_entity_name_on(registration_node_id(server_ref.node), action_name)
        {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        // The name as written, staged for a recording backend while the
        // registration creates the endpoint under its resolved name.
        let _written =
            nros_node::names::WrittenNameScope::enter(action_name, __resolved_name.as_str());
        let action_name = __resolved_name.as_str();

        // Phase 104.C.8.b — action-server multi-Node dispatch.

        // Register with the nros-node executor using trampolines. The
        // accepted_callback_trampoline is invoked by the arena *after* the
        // accept reply is sent, so the user's long-running execution does
        // not delay the reply the client is blocking on.
        // Phase 193.4b — the action server's QoS (set via
        // rclc_action_server_init_with_qos; defaults to services_default via
        // rclc_action_server_init_with_callbacks). Applies to the three underlying service
        // servers.
        let server_qos = server_ref.get_qos_settings();
        // Phase 189.M3.3.b — requested sched-context slot (bind applied at the
        // Ok arm using the action server's goal-service handle).
        let requested_sc = server_ref.options.sched_context;
        let node_id = match refuse_unbound(
            registration_node_id(server_ref.node),
            rust_exec.nodes().len(),
            "rclc_executor_attach_action_server",
        ) {
            Ok(id) => id,
            Err(rc) => return rc,
        };
        let result = rust_exec
            .register_action_server_raw_sized::<MESSAGE_BUFFER_SIZE, MESSAGE_BUFFER_SIZE, MESSAGE_BUFFER_SIZE, NROS_MAX_CONCURRENT_GOALS>(
                nros_node::RawActionServerSpec {
                    node_id,
                    action_name,
                    type_name: type_str,
                    type_hash: type_hash_str,
                    hashes: server_ref.endpoint_hashes.resolve(type_hash_str),
                    qos: server_qos,
                    goal_callback: goal_callback_trampoline,
                    cancel_callback: cancel_callback_trampoline,
                    accepted_callback: Some(crate::action::accepted_callback_trampoline),
                    default_response: crate::action::default_response_trampoline,
                    context,
                },
            );

        match result {
            Ok(handle) => {
                record_trigger_entity(
                    &mut executor._handle_entities,
                    handle.handle_id(),
                    server as *mut core::ffi::c_void,
                );
                // Phase 189.M3.3.b — bind the action's goal-service handle to the
                // requested sched context (governs the action's callback
                // dispatch). `0` = inherit (no-op); an unknown slot fails
                // registration (mirrors subscriptions/services).
                if requested_sc != 0 {
                    let sc_id = nros_node::executor::sched_context::SchedContextId(requested_sc);
                    if rust_exec
                        .bind_handle_to_sched_context(handle.handle_id(), sc_id)
                        .is_err()
                    {
                        return RCL_RET_INVALID_ARGUMENT;
                    }
                }
                // Fill in the handle now that registration succeeded
                server_mut._internal.handle = handle;
                executor.handle_count += 1;
                RCL_RET_OK
            }
            Err(_) => {
                // Registration failed — reset the internal back to invalid.
                server_mut._internal = ActionServerInternal::invalid_default();
                RCL_RET_ERROR
            }
        }
    }
}

/// Register an action client with the executor for async (non-blocking) operation.
///
/// After registration, `rclc_executor_spin_some` polls the action client's
/// pending requests (goal response, feedback, result) and invokes the
/// registered callbacks.
///
/// The action client must already be initialized via `rcl_action_client_init`.
/// Callbacks should be set via `rclc_action_client_set_goal_response_callback`,
/// `rclc_action_client_set_feedback_callback`, and `rclc_action_client_set_result_callback`
/// before or after this call.
///
/// # Safety
/// * `executor` and `client` must be valid pointers to initialized structs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_attach_action_client(
    executor: *mut rclc_executor_t,
    client: *mut rcl_action_client_t,
) -> rcl_ret_t {
    validate_not_null!(executor, client);

    let executor = &mut *executor;
    let client_ref = &*client;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        client_ref,
        rclc_action_client_state_t::RCLC_ACTION_CLIENT_STATE_INITIALIZED
    );

    if executor.handle_count >= executor.max_handles {
        return handles_full(executor, "rclc_executor_attach_action_client");
    }

    {
        let opaque_ptr = executor_ptr(executor);
        let mut rust_exec = get_executor_from_ptr(opaque_ptr);

        // Always register trampolines — they check the C struct's callback
        // pointer at invocation time, so they handle None gracefully. This is
        // critical: the blocking wrappers (rclc_action_send_goal, etc.) install
        // temporary callbacks on the C struct AFTER registration. If we only
        // register trampolines when callbacks are non-None at registration time,
        // the arena will consume replies without invoking the trampoline,
        // causing the blocking wrapper's flag to never be set (→ timeout).
        let goal_response_cb: Option<nros_node::executor::RawGoalResponseCallback> =
            Some(goal_response_trampoline as nros_node::executor::RawGoalResponseCallback);

        let feedback_cb: Option<nros_node::executor::RawFeedbackCallback> =
            Some(feedback_trampoline as nros_node::executor::RawFeedbackCallback);

        let result_cb: Option<nros_node::executor::RawResultCallback> =
            Some(result_trampoline as nros_node::executor::RawResultCallback);

        // Issue 2030 — registered unconditionally too: its presence is what
        // makes the arena TAKE cancel replies, freeing each request's slot.
        let cancel_response_cb: Option<nros_node::executor::RawCancelResponseCallback> =
            Some(cancel_response_trampoline as nros_node::executor::RawCancelResponseCallback);

        let client_ctx = client as *mut core::ffi::c_void;

        let action_name =
            core::str::from_utf8_unchecked(&client_ref.action_name[..client_ref.action_name_len]);
        let type_str =
            core::str::from_utf8_unchecked(&client_ref.type_name[..client_ref.type_name_len]);
        let type_hash_str =
            core::str::from_utf8_unchecked(&client_ref.type_hash[..client_ref.type_hash_len]);

        // Propagate node identity for liveliness key expression.
        set_executor_node_identity(&mut rust_exec, client_ref.node);
        // Phase 305 W3 (issue 0255) — resolve `~`/relative names + launch remaps
        // against the identity just set (executor-side remap table).
        let __resolved_name = match rust_exec
            .resolve_entity_name_on(registration_node_id(client_ref.node), action_name)
        {
            Ok(r) => r,
            Err(()) => return RCL_RET_INVALID_ARGUMENT,
        };
        // The name as written, staged for a recording backend while the
        // registration creates the endpoint under its resolved name.
        let _written =
            nros_node::names::WrittenNameScope::enter(action_name, __resolved_name.as_str());
        let action_name = __resolved_name.as_str();

        // Phase 104.C.8.b — action-client multi-Node dispatch.
        // `spec.node_id` selects the target Node's session (or the
        // executor's own node when `None`).
        let node_id = match refuse_unbound(
            registration_node_id(client_ref.node),
            rust_exec.nodes().len(),
            "rclc_executor_attach_action_client",
        ) {
            Ok(id) => id,
            Err(rc) => return rc,
        };
        // Phase 189.M3.3.b — requested sched-context slot (bind applied at the
        // Ok arm; the client handle's entry_index is its callback slot).
        let requested_sc = client_ref.options.sched_context;

        // Create a NEW ActionClientCore in the arena via register_action_client_raw.
        // The async send functions will use this core (not the client's original).
        // Both share the same global zenoh session, so the arena core's service
        // clients can communicate with the server independently.
        let result = rust_exec.register_action_client_raw(nros_node::RawActionClientSpec {
            node_id,
            action_name,
            type_name: type_str,
            type_hash: type_hash_str,
            hashes: client_ref.endpoint_hashes.resolve(type_hash_str),
            goal_response_callback: goal_response_cb,
            feedback_callback: feedback_cb,
            result_callback: result_cb,
            cancel_response_callback: cancel_response_cb,
            // The C client asks for the result itself, after its goal
            // response says accepted.
            request_result_on_accept: false,
            context: client_ctx,
        });

        match result {
            Ok(handle) => {
                record_trigger_entity(
                    &mut executor._handle_entities,
                    nros_node::executor::HandleId::for_owned_slot(handle.entry_index()),
                    client as *mut core::ffi::c_void,
                );
                let client_mut = &mut *client;
                client_mut._internal.arena_entry_index = handle.entry_index() as i32;
                client_mut._internal.executor_ptr = opaque_ptr;

                // Phase 189.M3.3.b — bind the client's callback slot to the
                // requested sched context (the handle's entry_index is the
                // entries[] slot). `0` = inherit (no-op); unknown slot fails.
                if requested_sc != 0 {
                    let sc_id = nros_node::executor::sched_context::SchedContextId(requested_sc);
                    let handle_id =
                        nros_node::executor::HandleId::for_owned_slot(handle.entry_index());
                    if rust_exec
                        .bind_handle_to_sched_context(handle_id, sc_id)
                        .is_err()
                    {
                        return RCL_RET_INVALID_ARGUMENT;
                    }
                }

                executor.handle_count += 1;
                RCL_RET_OK
            }
            // Issue 2304 -- say which action client and why, not a bare ERROR.
            Err(e) => crate::support::report_node_refusal(
                "rclc_executor_attach_action_client",
                format_args!("action client {} ({})", action_name, type_str),
                e,
            ),
        }
    }
}

/// Remove an action server from the executor — the C twin of the C++
/// removal.
///
/// `rclc_executor_attach_action_server` registers an arena entry whose callback
/// `context` is `&server->_internal`, and `rcl_action_server_fini` does not
/// (and cannot) undo it: `fini` is handed only the entity, and the executor's
/// own tables — `handle_count` and the trigger entity table — live in the
/// `rclc_executor_t` it never sees. This is the call that can, in rclc's shape
/// (`rclc_executor_remove_*`: the executor and the entity).
///
/// It undoes all three tables at once:
/// * the arena entry is DROPPED in place
///   (`Executor::release_action_server_raw_sized`, with the same const
///   parameters the add used) — the action's three service servers and two
///   publishers are destroyed, so it LEAVES THE GRAPH and no late goal can
///   reach `server`; its callback slot is freed and its arena bytes go on the
///   executor's free list, where the next registration reuses them;
/// * `handle_count` comes back down, so a create/remove loop never hits
///   `max_handles`;
/// * the trigger table's entity pointer for the slot is cleared.
///
/// The server stays INITIALIZED: it can be re-added, or finalised with
/// `rcl_action_server_fini`, which removes a server still added itself
///. Either must happen before the `rcl_action_server_t`
/// storage goes away; until then the entry dispatches into it.
///
/// # Returns
/// * `RCL_RET_OK` — removed.
/// * `RCL_RET_INVALID_ARGUMENT` — a NULL pointer.
/// * `RCL_RET_NOT_INIT` — the executor or the server is not initialised.
/// * `RCLC_RET_NOT_FOUND` — the server is not registered on THIS executor.
/// * `RCLC_RET_REENTRANT` — called from inside a callback this executor is
///   dispatching; the entry may be the one running.
///
/// # Safety
/// `executor` and `server` must be valid pointers to initialised objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_action_server(
    executor: *mut rclc_executor_t,
    server: *mut rcl_action_server_t,
) -> rcl_ret_t {
    validate_not_null!(executor, server);

    let executor = &mut *executor;
    let server = &mut *server;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        server,
        rclc_action_server_state_t::RCLC_ACTION_SERVER_STATE_INITIALIZED
    );
    detach_action_server(executor, server)
}

/// The executor side of [`rclc_executor_remove_action_server`], past its argument checks: refuses from
/// inside a dispatch, answers NOT_FOUND for an entity registered elsewhere,
/// and otherwise releases the entry. The entity's own fini
/// reaches it too, so the two can never disagree.
pub(crate) unsafe fn detach_action_server(
    executor: &mut rclc_executor_t,
    server: &mut rcl_action_server_t,
) -> rcl_ret_t {
    if let Err(ret) = unsafe { refuse_in_dispatch(executor) } {
        return ret;
    }

    let opaque_ptr = executor_ptr(executor);
    if !server._internal.is_handle_set() || server._internal.executor_ptr != opaque_ptr {
        return RCLC_RET_NOT_FOUND;
    }

    let handle_id = server._internal.handle.handle_id();
    let mut rust_exec = get_executor_from_ptr(opaque_ptr);
    // SAFETY: the entry was registered by `rclc_executor_attach_action_server`
    // through `register_action_server_raw_sized` with exactly these const
    // parameters, and `server._internal` (the only copy of its handle) is
    // reset below, so nothing names the slot after it is handed back.
    let released = rust_exec.release_action_server_raw_sized::<
        MESSAGE_BUFFER_SIZE,
        MESSAGE_BUFFER_SIZE,
        MESSAGE_BUFFER_SIZE,
        NROS_MAX_CONCURRENT_GOALS,
    >(handle_id.slot());
    // Whatever the arena said, the server no longer owns an entry here: a
    // `false` means the slot was not a live action server, and keeping the
    // handle would let a later remove release whatever registered into that
    // slot since.
    server._internal = ActionServerInternal::invalid_default();
    forget_removed_handle(executor, handle_id, released)
}

/// Remove an action client from the executor.
///
/// The client half of [`rclc_executor_remove_action_server`], with the same
/// three tables and the same reason: the arena entry
/// `rclc_executor_attach_action_client` registered holds `client` itself as its
/// callback `context`, so it must go before that storage does
/// (`rcl_action_client_fini` also does this). The entry is dropped in place
/// (`Executor::release_action_client_raw`, the default-sized form the add
/// used) — its three service clients and feedback subscription are destroyed
/// and its slot and bytes are reused — `handle_count` comes back down, and the
/// trigger table forgets the client.
///
/// The client stays INITIALIZED (re-addable, or finalisable with
/// `rcl_action_client_fini`). Any goal it was waiting on is abandoned with
/// the entry.
///
/// # Returns
/// As [`rclc_executor_remove_action_server`].
///
/// # Safety
/// `executor` and `client` must be valid pointers to initialised objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_action_client(
    executor: *mut rclc_executor_t,
    client: *mut rcl_action_client_t,
) -> rcl_ret_t {
    validate_not_null!(executor, client);

    let executor = &mut *executor;
    let client = &mut *client;

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        client,
        rclc_action_client_state_t::RCLC_ACTION_CLIENT_STATE_INITIALIZED
    );
    detach_action_client(executor, client)
}

/// The executor side of [`rclc_executor_remove_action_client`], past its argument checks: refuses from
/// inside a dispatch, answers NOT_FOUND for an entity registered elsewhere,
/// and otherwise releases the entry. The entity's own fini
/// reaches it too, so the two can never disagree.
pub(crate) unsafe fn detach_action_client(
    executor: &mut rclc_executor_t,
    client: &mut rcl_action_client_t,
) -> rcl_ret_t {
    if let Err(ret) = unsafe { refuse_in_dispatch(executor) } {
        return ret;
    }

    let opaque_ptr = executor_ptr(executor);
    if client._internal.arena_entry_index < 0 || client._internal.executor_ptr != opaque_ptr {
        return RCLC_RET_NOT_FOUND;
    }

    let entry_index = client._internal.arena_entry_index as usize;
    let mut rust_exec = get_executor_from_ptr(opaque_ptr);
    // SAFETY: registered by `rclc_executor_attach_action_client` through the
    // default-sized `register_action_client_raw`; the index is cleared below,
    // so no copy of it is used after the slot is handed back.
    let released = rust_exec.release_action_client_raw(entry_index);
    client._internal = crate::action::ActionClientInternal::new();
    forget_removed_handle(
        executor,
        nros_node::executor::HandleId::for_owned_slot(entry_index),
        released,
    )
}

/// The executor-side tail every `rclc_executor_remove_*` shares — issues 1609,
/// 1631. ONE spelling, so no remover can clear the trigger table and forget
/// `handle_count`, or the reverse.
///
/// `released` is what the arena said. `false` means the slot was not a live
/// entry of the remover's kind; the entity has already forgotten its handle
/// (a stale handle kept would release whatever registers into the slot next),
/// and the executor's tables are left alone because they never counted it.
fn forget_removed_handle(
    executor: &mut rclc_executor_t,
    handle_id: nros_node::executor::HandleId,
    released: bool,
) -> rcl_ret_t {
    if !released {
        return RCLC_RET_NOT_FOUND;
    }
    record_trigger_entity(&mut executor._handle_entities, handle_id, ptr::null_mut());
    executor.handle_count = executor.handle_count.saturating_sub(1);
    RCL_RET_OK
}

/// Remove a subscription from the executor — rclc's
/// `rclc_executor_remove_subscription`.
///
/// Every `rclc_executor_add_subscription*` that takes a
/// `rcl_subscription_t` registers an arena entry and records it in the
/// subscription; `rcl_subscription_fini` is handed only the subscription, so
/// it cannot undo the executor's side. This does, the way
/// [`rclc_executor_remove_action_server`] does for an action: the arena entry
/// is DROPPED (the subscriber leaves the graph, its callback slot and its
/// arena bytes — receive ring included — are reused by the next
/// registration), `handle_count` and `subscription_count` come back down, and
/// the trigger table forgets the subscription.
///
/// The subscription stays INITIALIZED: it can be re-added, or finalised with
/// `rcl_subscription_fini`, which removes it itself if it is still added
///. Typed message storage
/// handed to `rclc_executor_add_subscription_with_context` is not written again
/// after this returns.
///
/// # Returns
/// * `RCL_RET_OK` — removed.
/// * `RCL_RET_INVALID_ARGUMENT` — a NULL pointer.
/// * `RCL_RET_NOT_INIT` — the executor or the subscription is not initialised.
/// * `RCLC_RET_NOT_FOUND` — the subscription is not registered on THIS executor.
/// * `RCLC_RET_REENTRANT` — called from inside a callback this executor is
///   dispatching; the entry may be the one running.
///
/// # Safety
/// `executor` and `subscription` must be valid pointers to initialised objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_subscription(
    executor: *mut rclc_executor_t,
    subscription: *const rcl_subscription_t,
) -> rcl_ret_t {
    validate_not_null!(executor, subscription);

    let executor = &mut *executor;
    // phase-492 W1.b — rclc takes `const`; the entity is the caller's mutable
    // storage, and removal clears the handle slot it records.
    let subscription = &mut *subscription.cast_mut();

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        subscription,
        rclc_subscription_state_t::RCLC_SUBSCRIPTION_STATE_INITIALIZED
    );
    detach_subscription(executor, subscription)
}

/// The executor side of [`rclc_executor_remove_subscription`], past its argument checks: refuses from
/// inside a dispatch, answers NOT_FOUND for an entity registered elsewhere,
/// and otherwise releases the entry. The entity's own fini
/// reaches it too, so the two can never disagree.
pub(crate) unsafe fn detach_subscription(
    executor: &mut rclc_executor_t,
    subscription: &mut rcl_subscription_t,
) -> rcl_ret_t {
    let executor_ptr = executor as *mut rclc_executor_t as *mut core::ffi::c_void;
    if let Err(ret) = unsafe { refuse_in_dispatch(executor) } {
        return ret;
    }
    if subscription.handle_id == usize::MAX || subscription._executor != executor_ptr {
        return RCLC_RET_NOT_FOUND;
    }

    let handle_id = nros_node::executor::HandleId::from_raw(subscription.handle_id);
    let mut rust_exec = get_executor(executor);
    // Issue 1993 — the status-event slots are keyed on the executor-owned
    // subscriber, which `release_subscription` drops; free them first, or
    // every remove/re-add cycle leaks registrations from the process-wide
    // table (`rcl_subscription_fini` can no longer find the handle after this).
    #[cfg(feature = "rmw-cffi")]
    if let Some(handle) = unsafe { rust_exec.subscription_handle(subscription.handle_id) } {
        crate::event::status_event_slots::release_owner(
            handle as *const nros::internals::RmwSubscriber as usize,
        );
    }
    // SAFETY: the subscription's (handle, executor) pair is its only record of
    // the slot and is cleared below, so nothing names the slot afterwards.
    let released = rust_exec.release_subscription(handle_id);
    subscription.handle_id = usize::MAX;
    subscription._executor = ptr::null_mut();
    if released {
        executor.subscription_count = executor.subscription_count.saturating_sub(1);
    }
    forget_removed_handle(executor, handle_id, released)
}

/// Remove a timer from the executor — rclc's
/// `rclc_executor_remove_timer`.
///
/// The arena entry `rclc_executor_add_timer` / `rclc_executor_add_timer_in_group`
/// registered wraps the timer's C callback in a closure that captured the
/// `rcl_timer_t *` itself, so after `rcl_timer_fini` alone it kept firing
/// with a pointer to the finalised (or freed) struct. This drops the entry —
/// the closure with it — and undoes `handle_count`, `timer_count` and the
/// trigger table, as [`rclc_executor_remove_subscription`] does.
///
/// The timer keeps its state (RUNNING or CANCELED) and can be re-added, or
/// finalised with `rcl_timer_fini`, which removes it itself if it is still
/// added.
///
/// # Returns
/// As [`rclc_executor_remove_subscription`].
///
/// # Safety
/// `executor` and `timer` must be valid pointers to initialised objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_timer(
    executor: *mut rclc_executor_t,
    timer: *const rcl_timer_t,
) -> rcl_ret_t {
    validate_not_null!(executor, timer);

    let executor = &mut *executor;
    // phase-492 W1.b — rclc takes `const`; the entity is the caller's mutable
    // storage, and removal clears the handle slot it records.
    let timer = &mut *timer.cast_mut();

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    if timer.state == crate::timer::rclc_timer_state_t::RCLC_TIMER_STATE_UNINITIALIZED
        || timer.state == crate::timer::rclc_timer_state_t::RCLC_TIMER_STATE_SHUTDOWN
    {
        return RCL_RET_NOT_INIT;
    }
    detach_timer(executor, timer)
}

/// The executor side of [`rclc_executor_remove_timer`], past its argument checks: refuses from
/// inside a dispatch, answers NOT_FOUND for an entity registered elsewhere,
/// and otherwise releases the entry. The entity's own fini
/// reaches it too, so the two can never disagree.
pub(crate) unsafe fn detach_timer(
    executor: &mut rclc_executor_t,
    timer: &mut rcl_timer_t,
) -> rcl_ret_t {
    if let Err(ret) = unsafe { refuse_in_dispatch(executor) } {
        return ret;
    }
    // The timer records the executor's OPAQUE pointer (its cancel/reset reach
    // the Rust executor through it), not the `rclc_executor_t`.
    let opaque_ptr = executor_ptr(executor);
    if timer.handle_id == usize::MAX || timer._executor != opaque_ptr {
        return RCLC_RET_NOT_FOUND;
    }

    let handle_id = nros_node::executor::HandleId::from_raw(timer.handle_id);
    let mut rust_exec = get_executor_from_ptr(opaque_ptr);
    // SAFETY: as in `rclc_executor_remove_subscription`.
    let released = rust_exec.release_timer(handle_id);
    timer.handle_id = usize::MAX;
    timer._executor = ptr::null_mut();
    if released {
        executor.timer_count = executor.timer_count.saturating_sub(1);
    }
    forget_removed_handle(executor, handle_id, released)
}

/// Remove a service server from the executor — rclc's
/// `rclc_executor_remove_service`.
///
/// Drops the arena entry `rclc_executor_add_service_raw` registered (the
/// server leaves the graph; its slot and bytes are reused) and undoes
/// `handle_count`, `service_count` and the trigger table, as
/// [`rclc_executor_remove_subscription`] does. The service stays INITIALIZED.
///
/// # Returns
/// As [`rclc_executor_remove_subscription`].
///
/// # Safety
/// `executor` and `service` must be valid pointers to initialised objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_service(
    executor: *mut rclc_executor_t,
    service: *const rcl_service_t,
) -> rcl_ret_t {
    validate_not_null!(executor, service);

    let executor = &mut *executor;
    // phase-492 W1.b — rclc takes `const`; the entity is the caller's mutable
    // storage, and removal clears the handle slot it records.
    let service = &mut *service.cast_mut();

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    validate_state!(
        service,
        rclc_service_state_t::RCLC_SERVICE_STATE_INITIALIZED
    );
    detach_service(executor, service)
}

/// The executor side of [`rclc_executor_remove_service`], past its argument checks: refuses from
/// inside a dispatch, answers NOT_FOUND for an entity registered elsewhere,
/// and otherwise releases the entry. The entity's own fini
/// reaches it too, so the two can never disagree.
pub(crate) unsafe fn detach_service(
    executor: &mut rclc_executor_t,
    service: &mut rcl_service_t,
) -> rcl_ret_t {
    let executor_ptr = executor as *mut rclc_executor_t as *mut core::ffi::c_void;
    if let Err(ret) = unsafe { refuse_in_dispatch(executor) } {
        return ret;
    }
    if service._internal.arena_entry_index < 0 || service._internal.executor_ptr != executor_ptr {
        return RCLC_RET_NOT_FOUND;
    }

    let handle_id =
        nros_node::executor::HandleId::for_owned_slot(service._internal.arena_entry_index as usize);
    let mut rust_exec = get_executor(executor);
    // SAFETY: as in `rclc_executor_remove_subscription`.
    let released = rust_exec.release_service(handle_id);
    service._internal.arena_entry_index = -1;
    service._internal.executor_ptr = ptr::null_mut();
    if released {
        executor.service_count = executor.service_count.saturating_sub(1);
    }
    forget_removed_handle(executor, handle_id, released)
}

/// Remove a service client from the executor — rclc's
/// `rclc_executor_remove_client`.
///
/// The arena entry `rclc_executor_attach_client` used to register
/// dispatched replies through a trampoline that READ the `rcl_client_t`, so
/// after `rcl_client_fini` alone a late reply was a use-after-free of a stack
/// or freed client; the entry now holds the user's callback itself. This drops the entry (the client leaves the graph, and a
/// reply it was still waiting for is abandoned), undoes `handle_count` and the
/// trigger table, and returns the client from REGISTERED to INITIALIZED — so
/// it can be re-added, or finalised with `rcl_client_fini`. Its timeout
/// setting is kept.
///
/// # Returns
/// As [`rclc_executor_remove_subscription`].
///
/// # Safety
/// `executor` and `client` must be valid pointers to initialised objects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_client(
    executor: *mut rclc_executor_t,
    client: *const rcl_client_t,
) -> rcl_ret_t {
    validate_not_null!(executor, client);

    let executor = &mut *executor;
    // phase-492 W1.b — rclc takes `const`; the entity is the caller's mutable
    // storage, and removal clears the handle slot it records.
    let client = &mut *client.cast_mut();

    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    // `add_client` moves the client to REGISTERED; INITIALIZED is accepted so
    // that a client never added answers NOT_FOUND, not NOT_INIT.
    if client.state != rclc_client_state_t::RCLC_CLIENT_STATE_REGISTERED
        && client.state != rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED
    {
        return RCL_RET_NOT_INIT;
    }
    detach_client(executor, client)
}

/// The executor side of [`rclc_executor_remove_client`], past its argument checks: refuses from
/// inside a dispatch, answers NOT_FOUND for an entity registered elsewhere,
/// and otherwise releases the entry. The entity's own fini
/// reaches it too, so the two can never disagree.
pub(crate) unsafe fn detach_client(
    executor: &mut rclc_executor_t,
    client: &mut rcl_client_t,
) -> rcl_ret_t {
    let executor_ptr = executor as *mut rclc_executor_t as *mut core::ffi::c_void;
    if let Err(ret) = unsafe { refuse_in_dispatch(executor) } {
        return ret;
    }
    if client._internal.arena_entry_index < 0 || client._internal.executor_ptr != executor_ptr {
        return RCLC_RET_NOT_FOUND;
    }

    let handle_id =
        nros_node::executor::HandleId::for_owned_slot(client._internal.arena_entry_index as usize);
    let mut rust_exec = get_executor(executor);
    // SAFETY: as in `rclc_executor_remove_subscription`.
    let released = rust_exec.release_service_client(handle_id);
    client._internal.arena_entry_index = -1;
    client._internal.executor_ptr = ptr::null_mut();
    client.state = rclc_client_state_t::RCLC_CLIENT_STATE_INITIALIZED;
    forget_removed_handle(executor, handle_id, released)
}

/// Goal response trampoline — adapts nros-node callback to C API callback.
///
/// # Safety
/// `context` must point to a valid `rcl_action_client_t`.
unsafe extern "C" fn goal_response_trampoline(
    goal_id: *const nros_node::GoalUuid,
    accepted: bool,
    context: *mut core::ffi::c_void,
) {
    let client = &*(context as *const rcl_action_client_t);
    if let Some(cb) = client.goal_response_callback {
        let uuid = rclc_goal_uuid_t {
            uuid: (*goal_id).uuid,
        };
        cb(&uuid, accepted, client.context);
    }
}

/// Feedback trampoline — adapts nros-node callback to C API callback.
///
/// # Safety
/// `context` must point to a valid `rcl_action_client_t`.
unsafe extern "C" fn feedback_trampoline(
    goal_id: *const nros_node::GoalUuid,
    feedback_data: *const u8,
    feedback_len: usize,
    context: *mut core::ffi::c_void,
) {
    let client = &*(context as *const rcl_action_client_t);
    if let Some(cb) = client.feedback_callback {
        let uuid = rclc_goal_uuid_t {
            uuid: (*goal_id).uuid,
        };
        cb(&uuid, feedback_data, feedback_len, client.context);
    }
}

/// Result trampoline — adapts nros-node callback to C API callback.
///
/// # Safety
/// `context` must point to a valid `rcl_action_client_t`.
unsafe extern "C" fn result_trampoline(
    goal_id: *const nros_node::GoalUuid,
    status: nros_node::GoalStatusCode,
    result_data: *const u8,
    result_len: usize,
    context: *mut core::ffi::c_void,
) {
    let client = &*(context as *const rcl_action_client_t);
    if let Some(cb) = client.result_callback {
        let uuid = rclc_goal_uuid_t {
            uuid: (*goal_id).uuid,
        };
        let c_status = match status {
            nros_node::GoalStatusCode::Succeeded => rclc_goal_status_t::RCLC_GOAL_STATUS_SUCCEEDED,
            nros_node::GoalStatusCode::Canceled => rclc_goal_status_t::RCLC_GOAL_STATUS_CANCELED,
            nros_node::GoalStatusCode::Aborted => rclc_goal_status_t::RCLC_GOAL_STATUS_ABORTED,
            _ => rclc_goal_status_t::RCLC_GOAL_STATUS_UNKNOWN,
        };
        cb(&uuid, c_status, result_data, result_len, client.context);
    }
}

/// Issue 2030 — arena trampoline for a cancel reply.
///
/// The C callback takes the code and the count; the request's `seq` and the
/// whole frame (issue 2034, for C++) are not part of its signature.
unsafe extern "C" fn cancel_response_trampoline(
    goal_id: *const nros_node::GoalUuid,
    _seq: i64,
    return_code: nros_node::CancelResponseCode,
    goals_canceling: usize,
    _reply: *const u8,
    _reply_len: usize,
    context: *mut core::ffi::c_void,
) {
    let client = &*(context as *const rcl_action_client_t);
    if let Some(cb) = client.cancel_response_callback {
        let uuid = rclc_goal_uuid_t {
            uuid: (*goal_id).uuid,
        };
        let code = crate::action::cancel_return_code_c(Some(return_code as i8));
        cb(&uuid, code, goals_canceling, client.context);
    }
}

// ============================================================================
// Spin functions — delegated to nros-node executor
// ============================================================================

/// What a COMPLETED spin cycle returns, as a function of whether it did any
/// work (phase-417 stage 3).
///
/// It returns `RCL_RET_OK` either way, and `any_work` is a parameter only so
/// the case that used to differ has a name. rclc's `rclc_executor_spin_some`
/// does `rc = rcl_wait(…); RCLC_UNUSED(rc);` — it DISCARDS the wait's
/// `RCL_RET_TIMEOUT` — so an idle tick is a success upstream, and its own
/// callers (`rclc_executor_spin`, `rclc_executor_spin_one_period`) accept
/// `RCL_RET_TIMEOUT` as well. Ours returned `RCL_RET_TIMEOUT` on every idle
/// tick, so the ported and legal
/// `if (rclc_executor_spin_some(&exec, t) != RCL_RET_OK) error();` fired the
/// first time the transport was quiet.
///
/// The idle/busy distinction is deliberately NOT re-exposed under another name:
/// the two in-tree readers of it were both REMOVED as wrong (issues 0324 and
/// 0355 — a live-but-idle transport is not a failing one), and no caller in the
/// tree wants it. Session health is `session_io_failures()`.
#[inline]
fn spin_cycle_ret(any_work: bool) -> rcl_ret_t {
    let _ = any_work;
    RCL_RET_OK
}

/// The WAIT BUDGET a period spin hands to `rclc_executor_spin_some`
/// (phase-417 stage 3).
///
/// Upstream's `rclc_executor_spin_one_period` calls
/// `rclc_executor_spin_some(executor, executor->timeout_ns)` and uses `period`
/// for nothing but sleeping until the next invocation point: the wait budget
/// and the invocation RATE are two knobs a caller sets independently. Ours
/// passed `period_ns` as the timeout, which conflated them — a node that set a
/// short `rclc_executor_set_timeout` and a long period had its wait stretched
/// to the whole period, and `rclc_executor_set_timeout` was honoured by
/// `rclc_executor_spin` and silently ignored by both period spins.
///
/// `period_ns` is taken and ignored so that a future edit re-conflating them has
/// to go through this function and its test.
#[inline]
fn period_spin_wait_ns(executor: &rclc_executor_t, period_ns: u64) -> u64 {
    let _ = period_ns;
    executor.timeout_ns
}

/// Spin the executor once.
///
/// Drives middleware I/O, then dispatches ready callbacks.
///
/// # Returns
/// `RCL_RET_OK` for any completed cycle, whether or not a callback ran —
/// rclc discards the wait's timeout, so an idle tick is a success. See
/// `spin_cycle_ret`.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_spin_some(
    executor: *mut rclc_executor_t,
    timeout_ns: u64,
) -> rcl_ret_t {
    validate_not_null!(executor);
    // Issue 1556 item 2 — a census run writes and exits here, instead of spinning.
    crate::census::finish_if_armed(executor);

    // RFC-0108 D9 (issue 2675) -- a callback this spin runs may call back
    // into the executor through `executor` (a timer cancel, a graph query),
    // so no reference to the header or to the executor is held across the
    // pass: the header is read and written through the raw pointer, and the
    // pass runs through `spin_once_raw`.
    //
    // SAFETY: `executor` is non-null (checked) and initialised (the caller's
    // contract); each field access is a raw place expression.
    let state = unsafe { core::ptr::read(core::ptr::addr_of!((*executor).state)) };
    // Accept both INITIALIZED and SPINNING states
    if state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        return RCL_RET_NOT_INIT;
    }

    {
        let rust_exec = get_executor(executor);

        // Issue 2965 -- the caller's budget as it is, in nanoseconds. This
        // truncated it to whole milliseconds and floored it at 1, so a
        // 100 us `spin_some` could park ten times as long and a 1.5 ms one
        // two thirds as long; the executor's park rounds the bound up to the
        // port's own granularity, which is the only rounding it needs.
        let timeout = core::time::Duration::from_nanos(timeout_ns);

        // spin_once drives I/O internally and handles trigger evaluation,
        // LET semantics, and dispatch. Guard against reentrancy so
        // blocking helpers called from inside a callback are detected.
        let in_dispatch = unsafe { core::ptr::addr_of_mut!((*executor).in_dispatch) };
        // SAFETY: a raw write to the header's own flag.
        unsafe { in_dispatch.write(true) };
        // SAFETY: `rust_exec` holds the executor's lock and its pointer is
        // the live executor; no reference to it is held across the call.
        let result = unsafe { CExecutor::spin_once_raw(rust_exec.as_ptr(), timeout) };
        // SAFETY: as above.
        unsafe { in_dispatch.write(false) };

        spin_cycle_ret(result.any_work())
    }
}

/// Spin the executor forever.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_spin(executor: *mut rclc_executor_t) -> rcl_ret_t {
    validate_not_null!(executor);
    // Issue 1556 item 2 — a census run writes and exits here, instead of spinning.
    crate::census::finish_if_armed(executor);

    let mut executor_ref = &mut *executor;

    validate_state!(
        executor_ref,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );

    executor_ref.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING;
    // phase-417 W4.c — this loop owns its own iteration, so it must tell the
    // executor: `enter_spin_loop` clears any stale cancel and raises the flag
    // `rclc_executor_is_spinning` reads. RFC-0019 — the loop keeps no bit of its
    // own. Paired with `exit_spin_loop` on BOTH exits below.
    get_executor(executor_ref).enter_spin_loop();

    // Spin until shutdown, or until the SESSION dies persistently.
    //
    // issue 0324 — this used `let _ = rclc_executor_spin_some(...)`, so a
    // transport that had died kept the loop running forever and the blocking
    // spin still returned OK on shutdown: the C caller could not distinguish
    // "ran until you stopped me" from "spun uselessly against a dead session".
    //
    // issue 0355 — dead-session detection reads the REAL `drive_io` health
    // counter, NOT `spin_some`'s return. `spin_some` returns `RCL_RET_TIMEOUT`
    // on every idle tick (`!any_work()`) against a perfectly LIVE transport, so
    // counting those returns killed a healthy listener that simply idled before
    // its publisher was discovered — normal DDS timing (the old
    // `SPIN_ERROR_TOLERANCE * timeout` ≈ 1.6 s is shorter than SPDP). The
    // executor's `session_io_failures()` counts only genuine `drive_io` errors
    // (dead router, closed socket, expired lease) and resets on any successful
    // drive, so a benign idle leaves it at 0. Same threshold, correct signal.
    // The cancel flag is the second exit, and it is the one `rclc_executor_cancel`
    // raises from a signal handler: `state` is only readable by whoever holds the
    // struct, while the flag is what a `drive_io` blocked mid-poll is woken on.
    while executor_ref.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
        && !get_executor(executor_ref).is_halted()
    {
        let ret = rclc_executor_spin_some(executor, executor_ref.timeout_ns);
        // RFC-0108 D9 (issue 2675) -- a callback may have written the header
        // through `executor`; derive the reference again.
        executor_ref = &mut *executor;
        if get_executor(executor_ref).session_io_failures() >= SPIN_ERROR_TOLERANCE {
            get_executor(executor_ref).exit_spin_loop();
            if executor_ref.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING {
                executor_ref.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
            }
            return if ret != RCL_RET_OK {
                ret
            } else {
                RCL_RET_ERROR
            };
        }
    }

    get_executor(executor_ref).exit_spin_loop();
    if executor_ref.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING {
        executor_ref.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
    }
    RCL_RET_OK
}

/// How many CONSECUTIVE `drive_io` failures (the executor's
/// [`session_io_failures`](nros_node::Executor::session_io_failures) counter) a
/// blocking spin tolerates before giving up and returning an error (issue 0324,
/// corrected in issue 0355).
///
/// Not 1: a drive can fail transiently (a momentary transport hiccup), and
/// aborting on the first would turn a blip into a dead node. Not unbounded
/// either — that was the 0324 bug: a `let _ =` let a dead session spin forever
/// while the blocking call still returned OK on shutdown.
///
/// It gates the REAL health counter (which increments only on a genuine
/// `drive_io` error and resets on any successful drive), NOT `spin_some`'s
/// return — issue 0355: a live-but-idle transport returns `RCL_RET_TIMEOUT`
/// every tick, so counting THOSE killed a healthy listener that idled before its
/// publisher was discovered.
const SPIN_ERROR_TOLERANCE: u32 = 16;

/// Spin the executor with a fixed period.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_spin_period(
    executor: *mut rclc_executor_t,
    period_ns: u64,
) -> rcl_ret_t {
    validate_not_null!(executor);
    // Issue 1556 item 2 — a census run writes and exits here, instead of spinning.
    crate::census::finish_if_armed(executor);

    if period_ns == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let mut executor_ref = &mut *executor;

    validate_state!(
        executor_ref,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );

    executor_ref.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING;
    executor_ref.invocation_time_ns = crate::platform::get_time_ns();
    // phase-417 W4.c — see `rclc_executor_spin`: one flag, owned by Rust.
    get_executor(executor_ref).enter_spin_loop();

    while executor_ref.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
        && !get_executor(executor_ref).is_halted()
    {
        // phase-417 stage 3 — the WAIT is `timeout_ns`
        // (`rclc_executor_set_timeout`), never `period_ns`; the period is the
        // invocation RATE and is spent in the sleep below. See
        // `period_spin_wait_ns`.
        //
        // The timer delta credited to spin_once is the *real* wall-clock
        // elapsed inside drive_io (measured via std::time::Instant when
        // available), not the requested timeout — transports like zenoh-pico's
        // condvar wake early on data arrival, and treating the requested
        // timeout as the delta would tick timers faster than wall-clock.
        let wait_ns = period_spin_wait_ns(executor_ref, period_ns);
        let ret = rclc_executor_spin_some(executor, wait_ns);
        // RFC-0108 D9 (issue 2675) -- a callback may have written the header
        // through `executor`; derive the reference again.
        executor_ref = &mut *executor;
        // issue 0355 — bail only on genuine SESSION death, read from the real
        // `drive_io` health counter, NOT from `spin_some`'s idle
        // `RCL_RET_TIMEOUT`. See `rclc_executor_spin` for the full rationale:
        // an idle tick against a live transport is expected while a publisher
        // is still discovering, and must not count toward the tolerance.
        if get_executor(executor_ref).session_io_failures() >= SPIN_ERROR_TOLERANCE {
            get_executor(executor_ref).exit_spin_loop();
            if executor_ref.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING {
                executor_ref.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
            }
            return if ret != RCL_RET_OK {
                ret
            } else {
                RCL_RET_ERROR
            };
        }

        // Accumulate next invocation time to prevent drift
        executor_ref.invocation_time_ns += period_ns;
        // phase-521 W6 (RFC-0113 D2) — the gap until the next invocation is a
        // PARK on the executor's wake object, not a sleep: an arrival, a
        // guard condition or a timer due inside it is dispatched when it
        // happens instead of at the next period, and `rclc_executor_cancel`
        // (which posts the wake object) ends it. Each `spin_some` returns once
        // it has dispatched something, so the gap is re-entered until the
        // invocation point. The invocation rate is unchanged: one
        // `spin_some(timeout_ns)` per period, at the period's start.
        loop {
            let now = crate::platform::get_time_ns();
            if executor_ref.invocation_time_ns <= now
                || executor_ref.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
                || get_executor(executor_ref).is_halted()
            {
                break;
            }
            let _ = rclc_executor_spin_some(executor, executor_ref.invocation_time_ns - now);
            // RFC-0108 D9 (issue 2675) -- a callback may have written the header
            // through `executor`; derive the reference again.
            executor_ref = &mut *executor;
            if get_executor(executor_ref).session_io_failures() >= SPIN_ERROR_TOLERANCE {
                break;
            }
        }
    }

    get_executor(executor_ref).exit_spin_loop();
    if executor_ref.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING {
        executor_ref.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
    }
    RCL_RET_OK
}

/// Spin the executor for one period.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_spin_one_period(
    executor: *mut rclc_executor_t,
    period_ns: u64,
) -> rcl_ret_t {
    validate_not_null!(executor);
    // Issue 1556 item 2 — a census run writes and exits here, instead of spinning.
    crate::census::finish_if_armed(executor);

    if period_ns == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let executor_ref = &mut *executor;

    if executor_ref.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && executor_ref.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        return RCL_RET_NOT_INIT;
    }

    let start = crate::platform::get_time_ns();

    // phase-417 stage 3 — the WAIT is `timeout_ns`, not `period_ns`; upstream's
    // `rclc_executor_spin_one_period` calls
    // `rclc_executor_spin_some(executor, executor->timeout_ns)` and spends the
    // period on the sleep below. See `period_spin_wait_ns`.
    let wait_ns = period_spin_wait_ns(executor_ref, period_ns);
    // `executor_ref` is not used past this point: a callback the spin runs
    // may write the header through `executor` (RFC-0108 D9, issue 2675).
    let _ = rclc_executor_spin_some(executor, wait_ns);

    // Sleep for remaining time in period
    let elapsed = crate::platform::get_time_ns().saturating_sub(start);
    if elapsed < period_ns {
        crate::platform::sleep_ns(period_ns - elapsed);
    }

    RCL_RET_OK
}

/// Ask a spinning executor to stop — `rclcpp::Executor::cancel` /
/// `rcl`'s context shutdown.
///
/// Renamed from ~~`nros_executor_stop`~~, whose deprecated `static inline`
/// forwarder in `<rclc/executor.h>` is retired.
/// Three of our own languages had three answers to "stop spinning"; `cancel`
/// is ROS 2's.
///
/// # ADOPT-BOUNDED
///
/// `cancel` sets a flag the spin loop observes at the NEXT POLL BOUNDARY, so it
/// returns BEFORE spinning has actually stopped;
/// [`rclc_executor_is_spinning`] is the observable that tells you when it has.
/// The boundary is one `spin_once` timeout wide (`rclc_executor_set_timeout`).
///
/// It does NOT tear down the session: the executor stays initialised, keeps its
/// entities, and can be spun again. `rclc_executor_fini` is the other verb.
///
/// Safe to call from a signal handler or another thread.
///
/// # Safety
/// * `executor` must be a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_cancel(executor: *mut rclc_executor_t) -> rcl_ret_t {
    validate_not_null!(executor);

    let executor = &mut *executor;

    // RFC-0019 — the state lives in Rust. This raises the ONE cancel flag
    // `nros_node::Executor` owns (which also wakes a `drive_io` blocked on its
    // full timeout); the `state` transition below is the C ABI's own
    // observable, not a second copy of the decision.
    if executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        && executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        get_executor(executor).cancel();
    }

    if executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING {
        executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
    }

    RCL_RET_OK
}

/// Is a blocking spin (`rclc_executor_spin` / `_spin_period`) running on this
/// executor right now? The C twin of `rclcpp::Executor::is_spinning`.
///
/// The C API has always MODELLED this (`RCLC_EXECUTOR_STATE_SPINNING`) and
/// never exported a way to ask, so a C caller could stop a spin but not observe
/// that it had stopped — the second half of [`rclc_executor_cancel`]'s envelope
/// had no reader.
///
/// A DIFFERENT question from "was cancel requested": between `cancel()` and the
/// loop's next poll boundary the request is in and the spin is still running.
/// This answers the second, which is the one a caller waits on.
///
/// `false` for a null pointer — "no executor" is not spinning, and this is a
/// predicate with no error channel.
///
/// # Safety
/// * `executor` must be null or a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_is_spinning(executor: *const rclc_executor_t) -> bool {
    if executor.is_null() {
        return false;
    }

    let executor = &*executor;

    if executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED
        || executor.state == rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN
    {
        return false;
    }

    // Read the Rust flag, not `state`. `state` is set to SPINNING before the
    // loop is entered and cleared by `cancel` before the loop has observed it,
    // so it answers "was a spin ASKED FOR"; the executor's own flag answers
    // "is one RUNNING", which is what the envelope promises.
    //
    // The cast drops `const`: `get_executor` hands out `&mut CExecutor` because
    // every other caller mutates through it. Nothing is mutated here.
    let executor = &raw const *executor;
    get_executor(&mut *executor.cast_mut()).is_spinning()
}

/// Finalize an executor.
///
/// IDEMPOTENT: a zero-initialised executor is not an error and returns
/// `RCL_RET_OK` (the same rule as
/// `rcl_guard_condition_fini` / `rcl_node_fini`). rclc says so in a comment of
/// its own — `rclc/src/rclc/executor.c` @ humble:
/// `} else { // Repeated calls to fini or calling fini on a zero initialized
/// executor is ok }` followed by `return RCL_RET_OK;`. Ours returned
/// `RCL_RET_NOT_INIT`.
///
/// # Safety
/// * `executor` must be a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_fini(executor: *mut rclc_executor_t) -> rcl_ret_t {
    validate_not_null!(executor);

    let executor = &mut *executor;

    if executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        // No live internal executor in `_opaque`: either one was never
        // constructed (UNINITIALIZED) or this fini already dropped it and
        // zeroed the storage (SHUTDOWN). Nothing to drop — and `drop_in_place`
        // on the zeroed storage is UB, which the old `== UNINITIALIZED` guard
        // let a second `fini` call reach. Idempotent, per rclc.
        return RCL_RET_OK;
    }

    if executor._host.is_null() {
        // Drop the internal executor in-place — arena entries are cleaned up
        core::ptr::drop_in_place(executor._opaque.as_mut_ptr() as *mut CExecutor);
        #[allow(clippy::large_stack_arrays)] // Intentional: zero-fill inline opaque storage
        {
            executor._opaque = [0u64; EXECUTOR_OPAQUE_U64S];
        }
    } else {
        // A host owns this executor (phase-492 W4) and drops it itself; the C
        // face just stops being usable.
    }
    executor.handle_count = 0;
    executor._handle_entities = [ptr::null_mut(); NROS_EXECUTOR_MAX_HANDLES];
    executor.subscription_count = 0;
    executor.timer_count = 0;
    executor.service_count = 0;
    executor.support = ptr::null();
    executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN;

    RCL_RET_OK
}

// ============================================================================
// Query functions
// ============================================================================

/// Get the number of handles in the executor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_handle_count(executor: *const rclc_executor_t) -> c_int {
    if executor.is_null() {
        return 0;
    }

    let executor = &*executor;
    executor.handle_count as c_int
}

/// Bytes of the executor's arena currently claimed — its high-water mark.
///
/// The arena is a bump allocator with a free list of released
/// regions: a registration first reuses a released region that
/// fits and only then moves the bump pointer, so this number grows only when
/// a registration found nothing to reuse. A create / remove loop whose value
/// stays at the first cycle's is reusing its bytes; one that climbs is
/// leaking them. Pair it with `rclc_executor_get_arena_capacity` for the
/// headroom.
///
/// Returns 0 for NULL or an executor that is not initialised.
///
/// # Safety
/// `executor` must be NULL or a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_arena_used(executor: *const rclc_executor_t) -> usize {
    if executor.is_null() {
        return 0;
    }
    let executor = &*executor;
    if executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        return 0;
    }
    // The cast drops `const` only to reach the shared accessor; nothing is
    // mutated (the same shape as `rclc_executor_is_spinning`).
    let executor = &raw const *executor;
    get_executor(&mut *executor.cast_mut()).arena_used()
}

/// Total bytes of arena this executor was given (`NROS_EXECUTOR_ARENA_BYTES`
/// as carved from its inline backing). 0 for NULL or an executor that is not
/// initialised.
///
/// # Safety
/// `executor` must be NULL or a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_arena_capacity(
    executor: *const rclc_executor_t,
) -> usize {
    if executor.is_null() {
        return 0;
    }
    let executor = &*executor;
    if executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && executor.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        return 0;
    }
    let executor = &raw const *executor;
    get_executor(&mut *executor.cast_mut()).arena_capacity()
}

/// The level this executor runs, 0 the most
/// urgent: the generated `NROS_ENTRY_LEVEL_OF_<node>` of the nodes it hosts.
/// An executor its runner never placed is level 0, which is every executor of
/// a one-level image. `RCL_RET_INVALID_ARGUMENT` for NULL or an executor that
/// is not initialised.
///
/// # Safety
/// `executor` must be NULL or a valid pointer; `level` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_level(
    executor: *const rclc_executor_t,
    level: *mut u8,
) -> rcl_ret_t {
    if executor.is_null() || level.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let e = &*executor;
    if e.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && e.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let executor = &raw const *e;
    *level = get_executor(&mut *executor.cast_mut()).level();
    RCL_RET_OK
}

/// Place this executor at `level` (0 the most urgent); its
/// spins check in as that level. A runner calls it once per level before the
/// level spins. `RCL_RET_INVALID_ARGUMENT` for NULL, an executor that is not
/// initialised, or a level at or past `rclc_levels_max()`.
///
/// # Safety
/// `executor` must be NULL or a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_set_level(
    executor: *mut rclc_executor_t,
    level: u8,
) -> rcl_ret_t {
    if executor.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let e = &*executor;
    if e.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
        && e.state != rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    {
        return RCL_RET_INVALID_ARGUMENT;
    }
    if get_executor(executor).set_level(level) {
        RCL_RET_OK
    } else {
        RCL_RET_INVALID_ARGUMENT
    }
}

/// The most levels an image can have.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_levels_max() -> u8 {
    nros_node::executor::MAX_LEVELS as u8
}

/// State how many levels the image runs; an
/// image that never does has one. `RCL_RET_INVALID_ARGUMENT` for 0 or more
/// than `rclc_levels_max()`.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_levels_set_count(n: u8) -> rcl_ret_t {
    if nros_node::executor::set_level_count(n) {
        RCL_RET_OK
    } else {
        RCL_RET_INVALID_ARGUMENT
    }
}

/// How many levels the image runs.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_levels_count() -> u8 {
    nros_node::executor::level_count()
}

/// The low 32 bits of the executor clock, in microseconds, at
/// `level`'s latest spin; false (and `*us` untouched) while it has not spun.
/// Compare two with a wrapping difference.
///
/// # Safety
/// `us` must be writable or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_level_last_spin_us(level: u8, us: *mut u32) -> bool {
    match nros_node::executor::level_last_spin_us(level) {
        Some(t) if !us.is_null() => {
            *us = t;
            true
        }
        _ => false,
    }
}

/// Whether every level of the image has spun
/// since the last `rclc_levels_take_alive()` that returned true.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_levels_alive() -> bool {
    nros_node::executor::every_level_alive()
}

/// The watchdog feed: true when every level
/// has spun since the last true, and the check-ins are then cleared; false,
/// and nothing cleared, while any level has not.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_levels_take_alive() -> bool {
    nros_node::executor::take_every_level_alive()
}

/// Check if executor is valid (initialized).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_is_valid(executor: *const rclc_executor_t) -> bool {
    if executor.is_null() {
        return false;
    }

    let executor = &*executor;
    matches!(
        executor.state,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
            | rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING
    )
}

/// Is the executor usable AND is the context it names still valid?
///
/// issue 1386 — the question an executor-BOUND node has to ask to answer rcl's
/// `rcl_node_is_valid`. `rclc_executor_node_init` leaves `rcl_node_t::support`
/// NULL on purpose (the multi-Node paths key off `node_id` + executor,
/// phase-156 sub-bug D), so such a node reaches its context only THROUGH the
/// executor, and the two halves fail independently:
///
/// * `rclc_executor_fini` zeroes `_opaque` and marks the executor `SHUTDOWN` —
///   `rclc_executor_is_valid` knows;
/// * `rclc_support_fini` drops the inline session, zeroes ITS `_opaque` and
///   marks the SUPPORT shut down while touching neither node nor executor —
///   only [`crate::support::rclc_support_is_valid`] knows. That is the same
///   split state phase-417 stage 3 measured for a legacy node (`node.rs`,
///   `a_node_over_a_finalised_support_is_not_valid`); an executor-bound node
///   had no predicate that reached it.
///
/// Both are also the precondition for `get_executor(executor)`,
/// which reinterprets that storage as a live `CExecutor` — over a zeroed
/// `_opaque` that is UB, not a wrong answer.
///
/// `rclc_executor_init` refuses a NULL or uninitialised support, so a valid
/// executor always has one to consult.
///
/// # Safety
/// `executor` must be NULL or point to a valid `rclc_executor_t`.
pub(crate) unsafe fn executor_context_is_valid(executor: *const rclc_executor_t) -> bool {
    // `rclc_executor_is_valid` short-circuits NULL, so the deref below is only
    // reached for a pointer it has already accepted.
    // A host-owned executor (phase-492 W4) has no support: its session is the
    // host's, alive for as long as the host keeps the executor.
    rclc_executor_is_valid(executor)
        && (!(*executor)._host.is_null()
            || crate::support::rclc_support_is_valid((*executor).support))
}

/// Get remaining total handle capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_get_remaining_handles(
    executor: *const rclc_executor_t,
) -> c_int {
    if executor.is_null() {
        return -1;
    }

    let executor = &*executor;
    (executor.max_handles - executor.handle_count) as c_int
}

// ============================================================================
// Kani verification
// ============================================================================

#[cfg(kani)]
mod verification {
    use super::*;

    #[kani::proof]
    #[kani::unwind(5)]
    fn executor_init_null_ptrs() {
        // NULL executor → INVALID_ARGUMENT
        let mut support = crate::support::rclc_support_get_zero_initialized();
        assert_eq!(
            unsafe {
                rclc_executor_init(
                    core::ptr::null_mut(),
                    &mut support.context,
                    4,
                    core::ptr::null(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL context → INVALID_ARGUMENT
        let mut executor = rclc_executor_get_zero_initialized_executor();
        assert_eq!(
            unsafe {
                rclc_executor_init(&mut executor, core::ptr::null_mut(), 4, core::ptr::null())
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // A context no initialised support owns → NOT_INIT
        assert_eq!(
            unsafe {
                rclc_executor_init(&mut executor, &mut support.context, 4, core::ptr::null())
            },
            RCL_RET_NOT_INIT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn executor_zero_initialized_state() {
        let executor = rclc_executor_get_zero_initialized_executor();
        assert_eq!(
            executor.state,
            rclc_executor_state_t::RCLC_EXECUTOR_STATE_UNINITIALIZED,
        );
        assert!(executor.support.is_null());
        assert_eq!(executor.handle_count, 0);
    }
}

// =============================================================================
// Phase 110.B / 110.C — SchedContext C-API surface
// =============================================================================

/// Scheduling class — picks the runtime queue + selection policy.
/// Mirrors `nros_node::executor::sched_context::SchedClass`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum rclc_sched_class_t {
    RCLC_SCHED_CLASS_FIFO = 0,
    RCLC_SCHED_CLASS_EDF = 1,
    RCLC_SCHED_CLASS_SPORADIC = 2,
    RCLC_SCHED_CLASS_BEST_EFFORT = 3,
    RCLC_SCHED_CLASS_TIME_TRIGGERED = 4,
}

/// Criticality bucket. Lower numeric value = higher priority.
/// Mirrors `nros_node::executor::sched_context::Priority`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum rclc_sched_priority_t {
    RCLC_SCHED_PRIORITY_CRITICAL = 0,
    RCLC_SCHED_PRIORITY_NORMAL = 1,
    RCLC_SCHED_PRIORITY_BEST_EFFORT = 2,
}

/// Deadline interpretation policy.
/// Mirrors `nros_node::executor::sched_context::DeadlinePolicy`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum rclc_deadline_policy_t {
    RCLC_DEADLINE_POLICY_RELEASED = 0,
    RCLC_DEADLINE_POLICY_ACTIVATED = 1,
    RCLC_DEADLINE_POLICY_INHERITED = 2,
}

/// Scheduling-context descriptor passed to
/// [`rclc_executor_create_sched_context`].
///
/// Time fields use a `0` sentinel for "absent" (mirrors the Rust
/// `OptUs` newtype). Cbindgen emits these as plain `uint32_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_camel_case_types)]
pub struct rclc_sched_context_t {
    pub class: rclc_sched_class_t,
    pub priority: rclc_sched_priority_t,
    pub deadline_policy: rclc_deadline_policy_t,
    /// Period in microseconds (0 = absent).
    pub period_us: u32,
    /// Budget in microseconds (0 = absent).
    pub budget_us: u32,
    /// Deadline in microseconds (0 = absent).
    pub deadline_us: u32,
    /// Opt-in OS-level priority for per-callback
    /// dispatch. `0` = no per-callback OS priority (default cooperative
    /// path runs every callback). Numeric meaning is platform-defined.
    pub os_pri: u8,
    /// TT-window offset within the executor's major
    /// frame, microseconds. `0` (with `tt_window_duration_us = 0`) =
    /// no TT gate.
    pub tt_window_offset_us: u32,
    /// TT-window length in microseconds. `0` disables
    /// the TT gate for this SC.
    pub tt_window_duration_us: u32,
}

/// Identifier of a registered scheduling context. `0` is the
/// auto-created default `Fifo` SC. Mirrors
/// `nros_node::executor::sched_context::SchedContextId`.
#[allow(non_camel_case_types)]
pub type rclc_sched_context_id_t = u8;

/// Identifier of the auto-created default `Fifo`-class SC. Every
/// callback registered without an explicit binding maps to it.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_executor_default_sched_context_id() -> rclc_sched_context_id_t {
    0
}

fn convert_sched_context(
    cfg: &rclc_sched_context_t,
) -> nros_node::executor::sched_context::SchedContext {
    use nros_node::executor::sched_context::{
        DeadlinePolicy, OptUs, Priority, SchedClass, SchedContext,
    };
    SchedContext {
        class: match cfg.class {
            rclc_sched_class_t::RCLC_SCHED_CLASS_FIFO => SchedClass::Fifo,
            rclc_sched_class_t::RCLC_SCHED_CLASS_EDF => SchedClass::Edf,
            rclc_sched_class_t::RCLC_SCHED_CLASS_SPORADIC => SchedClass::Sporadic,
            rclc_sched_class_t::RCLC_SCHED_CLASS_BEST_EFFORT => SchedClass::BestEffort,
            // Phase 110.G refactor: TimeTriggered is not a class (phase-482 W6
            // deleted the Rust variant);
            // accept the C-side enum value but route to Fifo. Callers
            // should switch to populating tt_window_offset_us /
            // tt_window_duration_us for the gate semantics.
            rclc_sched_class_t::RCLC_SCHED_CLASS_TIME_TRIGGERED => SchedClass::Fifo,
        },
        priority: match cfg.priority {
            rclc_sched_priority_t::RCLC_SCHED_PRIORITY_CRITICAL => Priority::Critical,
            rclc_sched_priority_t::RCLC_SCHED_PRIORITY_NORMAL => Priority::Normal,
            rclc_sched_priority_t::RCLC_SCHED_PRIORITY_BEST_EFFORT => Priority::BestEffort,
        },
        deadline_policy: match cfg.deadline_policy {
            rclc_deadline_policy_t::RCLC_DEADLINE_POLICY_RELEASED => DeadlinePolicy::Released,
            rclc_deadline_policy_t::RCLC_DEADLINE_POLICY_ACTIVATED => DeadlinePolicy::Activated,
            rclc_deadline_policy_t::RCLC_DEADLINE_POLICY_INHERITED => DeadlinePolicy::Inherited,
        },
        period_us: OptUs::from_us(cfg.period_us),
        budget_us: OptUs::from_us(cfg.budget_us),
        deadline_us: OptUs::from_us(cfg.deadline_us),
        os_pri: cfg.os_pri,
        // W3b.5 — no C surface for the deadline-miss action yet (Rust-only
        // until a C consumer exists; see phase-296 W3b.5 deferral note).
        deadline_action: Default::default(),
        tt_window_offset_us: OptUs::from_us(cfg.tt_window_offset_us),
        tt_window_duration_us: OptUs::from_us(cfg.tt_window_duration_us),
    }
}

/// Enable TT dispatch on this executor by setting the
/// major-frame length in microseconds. `0` disables the gate.
///
/// # Safety
/// `executor` must be a valid pointer to an initialized executor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_time_triggered_dispatcher(
    executor: *mut rclc_executor_t,
    major_frame_us: u32,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    rust_exec.register_time_triggered_dispatcher(major_frame_us);
    RCL_RET_OK
}

/// Register a new scheduling context with the executor.
///
/// On success writes the new `SchedContextId` through `out_sc_id` and
/// returns `RCL_RET_OK`. Returns `RCLC_RET_FULL` when no slot is
/// available (build-time `NROS_EXECUTOR_MAX_SC` exhausted).
///
/// # Safety
/// All pointers must be valid and the executor initialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_create_sched_context(
    executor: *mut rclc_executor_t,
    cfg: *const rclc_sched_context_t,
    out_sc_id: *mut rclc_sched_context_id_t,
) -> rcl_ret_t {
    validate_not_null!(executor, cfg, out_sc_id);
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    let sc = convert_sched_context(&*cfg);
    match rust_exec.create_sched_context(sc) {
        Ok(id) => {
            *out_sc_id = id.0;
            RCL_RET_OK
        }
        // issue 1198 — NAME THE KNOB. `NROS_EXECUTOR_MAX_SC` is derived per
        // image since phase-448 W6 (slot 0 plus one per sched task the schedule can
        // create), and the one thing that derivation cannot see is a caller
        // creating scheduling contexts BY HAND through this function. A bare
        // `RCLC_RET_FULL` made that under-count silent, which is exactly the
        // condition under which a count must not be derived. The text is
        // `NodeError::NoSchedContextSlot`'s own Display, so it is written once.
        Err(e) => {
            nros_log::log_error!(
                nros_log::get_logger("nros-c"),
                "rclc_executor_create_sched_context: {} — this image's \
                 NROS_EXECUTOR_MAX_SC is derived from its schedule, and a \
                 context created by hand is declared nowhere. State the knob.",
                e
            );
            RCLC_RET_FULL
        }
    }
}

/// Bind a registered callback to a scheduling context. The next
/// `spin_once` cycle dispatches that callback through the SC's queue
/// (FIFO bitmap or EDF heap, in the SC's priority bucket).
///
/// `handle` is the index returned by the corresponding
/// `nros_executor_add_*` call. `sc_id` must be a value previously
/// returned from [`rclc_executor_create_sched_context`] (or 0 for the
/// auto-created default Fifo SC).
///
/// Returns `RCL_RET_INVALID_ARGUMENT` for an out-of-range handle, an
/// empty entry slot, or an unknown `sc_id`, and for a context whose
/// priority would move the callback to another level than the rest of its
/// callback group (a group's callbacks share one level, which is what keeps
/// them from running at the same time). The log line names the reason.
///
/// # Safety
/// `executor` must be a valid pointer to an initialized executor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_bind_handle_to_sched_context(
    executor: *mut rclc_executor_t,
    handle: usize,
    sc_id: rclc_sched_context_id_t,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    let h = nros_node::executor::HandleId::from_raw(handle);
    let id = nros_node::executor::sched_context::SchedContextId(sc_id);
    match rust_exec.bind_handle_to_sched_context(h, id) {
        Ok(()) => RCL_RET_OK,
        // An unknown handle or context, or a context that would move the
        // callback to another priority than the rest of its callback group:
        // `RCL_RET_INVALID_ARGUMENT` either way; the log line says which.
        Err(e) => {
            nros_log::log_error!(
                nros_log::get_logger("nros-c"),
                "rclc_executor_bind_handle_to_sched_context: {}",
                e
            );
            RCL_RET_INVALID_ARGUMENT
        }
    }
}

// ============================================================================
// Shutdown hooks (issue 0790)
// ============================================================================

/// Shutdown-hook callback type.
///
/// # Parameters
/// * `context` - User-provided context pointer, handed back unchanged.
//
// A LOCAL alias, not `nros_node::ShutdownCallbackFn`. cbindgen runs with
// `parse_deps = false`, so a type owned by another crate in an `extern "C"`
// signature degrades to an opaque struct that C cannot call through — the same
// reason `rcl_timer_callback_t` is spelled in `timer.rs` rather than imported.
pub type rclc_shutdown_callback_t = Option<unsafe extern "C" fn(context: *mut core::ffi::c_void)>;

/// Handle to a registered shutdown hook.
///
/// Returned by `nros_executor_add_{pre,on}_shutdown_callback` and consumed by
/// the matching `remove`. Opaque: the only operations are "pass it back" and
/// "compare against `RCLC_SHUTDOWN_CALLBACK_HANDLE_INVALID`".
pub type rclc_shutdown_callback_handle_t = u32;

/// The value no successful registration ever produces.
//
// A LITERAL, not `u32::MAX` and not Something as u32: cbindgen silently DROPS
// a constant whose initializer it cannot evaluate, and a constant that is
// missing from the header is worse than one that is wrong — C compiles until
// someone uses it. The `const _` below is what keeps the literal honest.
pub const RCLC_SHUTDOWN_CALLBACK_HANDLE_INVALID: rclc_shutdown_callback_handle_t = 0xFFFF_FFFF;

const _: () = assert!(
    RCLC_SHUTDOWN_CALLBACK_HANDLE_INVALID == nros_node::ShutdownCallbackHandle::INVALID.0,
    "the C-visible invalid-handle literal drifted from nros_node's ShutdownCallbackHandle::INVALID"
);

/// Register a callback to run BEFORE the executor's session is closed.
///
/// This is the phase with no workaround: the callback runs while
/// every entity still works, so a node can publish a final state, answer a last
/// request, park an actuator or release a bus. After teardown it cannot.
///
/// On success writes the handle through `out_handle` and returns
/// `RCL_RET_OK`. Returns `RCLC_RET_FULL` when the phase's fixed table is
/// exhausted (build-time `NROS_EXECUTOR_MAX_SHUTDOWN_CBS`, default 2).
///
/// The hooks run when the executor is finalized — `rclc_executor_fini()`, or
/// whatever tears the executor down. They are a CLEAN-STOP facility: a watchdog
/// reset, a hard fault or an abort does not come through here.
///
/// # Safety
/// * `executor` must be a valid pointer to an initialized executor.
/// * `out_handle` must be a valid pointer.
/// * `callback` must be safe to invoke once with `context`, and `context` must
///   stay valid until the hook runs or is removed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_pre_shutdown_callback(
    executor: *mut rclc_executor_t,
    callback: rclc_shutdown_callback_t,
    context: *mut core::ffi::c_void,
    out_handle: *mut rclc_shutdown_callback_handle_t,
) -> rcl_ret_t {
    validate_not_null!(executor, out_handle);
    let Some(callback) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    match rust_exec.add_pre_shutdown_callback(callback, context) {
        Ok(handle) => {
            *out_handle = handle.0;
            RCL_RET_OK
        }
        Err(_) => {
            *out_handle = RCLC_SHUTDOWN_CALLBACK_HANDLE_INVALID;
            RCLC_RET_FULL
        }
    }
}

/// Register a callback to run AFTER the executor's session is closed.
///
/// rclcpp's `add_on_shutdown_callback` / `rclcpp::on_shutdown`.
/// The entities are gone by the time it runs, so anything that needs the wire
/// belongs in [`rclc_executor_add_pre_shutdown_callback`] instead.
///
/// # Safety
/// Same contract as [`rclc_executor_add_pre_shutdown_callback`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_add_on_shutdown_callback(
    executor: *mut rclc_executor_t,
    callback: rclc_shutdown_callback_t,
    context: *mut core::ffi::c_void,
    out_handle: *mut rclc_shutdown_callback_handle_t,
) -> rcl_ret_t {
    validate_not_null!(executor, out_handle);
    let Some(callback) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    match rust_exec.add_on_shutdown_callback(callback, context) {
        Ok(handle) => {
            *out_handle = handle.0;
            RCL_RET_OK
        }
        Err(_) => {
            *out_handle = RCLC_SHUTDOWN_CALLBACK_HANDLE_INVALID;
            RCLC_RET_FULL
        }
    }
}

/// Remove a previously registered pre-shutdown callback.
///
/// Returns `RCL_RET_OK` when `handle` named a live hook, `RCLC_RET_NOT_FOUND`
/// when it did not — including a handle that was already removed, and a handle
/// issued by `rclc_executor_add_on_shutdown_callback` (the phase is part of the
/// handle, so it cannot cross over and remove the wrong hook).
///
/// # Safety
/// `executor` must be a valid pointer to an initialized executor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_pre_shutdown_callback(
    executor: *mut rclc_executor_t,
    handle: rclc_shutdown_callback_handle_t,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    if rust_exec.remove_pre_shutdown_callback(nros_node::ShutdownCallbackHandle(handle)) {
        RCL_RET_OK
    } else {
        RCLC_RET_NOT_FOUND
    }
}

/// Remove a previously registered on-shutdown callback.
/// See [`rclc_executor_remove_pre_shutdown_callback`].
///
/// # Safety
/// `executor` must be a valid pointer to an initialized executor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_executor_remove_on_shutdown_callback(
    executor: *mut rclc_executor_t,
    handle: rclc_shutdown_callback_handle_t,
) -> rcl_ret_t {
    validate_not_null!(executor);
    let executor = &mut *executor;
    validate_state!(
        executor,
        rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    let mut rust_exec = get_executor(executor);
    if rust_exec.remove_on_shutdown_callback(nros_node::ShutdownCallbackHandle(handle)) {
        RCL_RET_OK
    } else {
        RCLC_RET_NOT_FOUND
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 1376 — the receive bound comes off the subscription's descriptor,
    /// and its absence reads as "no opinion" (0), never as a size.
    #[test]
    fn subscription_rx_bound_reads_the_descriptor_and_defaults_to_no_opinion() {
        let ty = crate::publisher::rclc_message_type_t {
            type_name: ptr::null(),
            type_hash: ptr::null(),
            serialized_size_max: 1234,
            serialize: None,
            deserialize: None,
            message_size: 0,
        };
        let unbounded = crate::publisher::rclc_message_type_t {
            serialized_size_max: 0,
            ..ty
        };
        let mut sub = rcl_subscription_t::default();
        unsafe {
            assert_eq!(subscription_rx_bound(&sub), 0, "no descriptor: no opinion");
            sub.type_support = &ty;
            assert_eq!(subscription_rx_bound(&sub), 1234);
            sub.type_support = &unbounded;
            assert_eq!(subscription_rx_bound(&sub), 0, "unbounded type: no opinion");
        }
    }

    /// Stand-in for a registered C entity (`rcl_subscription_t`, …). Only its
    /// ADDRESS is ever compared, but the payload is deliberately a `usize` that
    /// looks like a plausible handle index: the pre-phase-417
    /// `rclc_executor_trigger_one` read exactly this word and used it as one.
    struct FakeEntity(usize);

    /// The address of a stand-in entity, as the executor would record it.
    fn entity_ptr(e: &mut FakeEntity) -> *mut core::ffi::c_void {
        e as *mut FakeEntity as *mut core::ffi::c_void
    }

    /// One handle array element.
    fn handle(
        entity: *mut core::ffi::c_void,
        data_available: bool,
    ) -> rclc_executor_trigger_handle_t {
        rclc_executor_trigger_handle_t {
            entity,
            data_available,
        }
    }

    /// An empty handle array, spelled once so the `[]` has a type.
    const NO_HANDLES: [rclc_executor_trigger_handle_t; 0] = [];

    #[test]
    fn only_the_any_trigger_is_reported_as_holding_nothing_back() {
        // GitHub #6713 -- the probe hears the any-trigger behind the bridge
        // as the any-trigger, and every other rclc trigger as narrow.
        assert!(super::holds_nothing_back(Some(rclc_executor_trigger_any)));
        assert!(!super::holds_nothing_back(Some(rclc_executor_trigger_all)));
        assert!(!super::holds_nothing_back(Some(rclc_executor_trigger_one)));
        assert!(!super::holds_nothing_back(None));
    }

    #[test]
    fn trigger_any_fires_when_one_handle_has_data() {
        unsafe {
            let (mut a, mut b, mut c) = (FakeEntity(0), FakeEntity(1), FakeEntity(2));
            let (pa, pb, pc) = (entity_ptr(&mut a), entity_ptr(&mut b), entity_ptr(&mut c));

            let h = [handle(pa, true), handle(pb, false), handle(pc, true)];
            assert!(rclc_executor_trigger_any(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));

            let h = [handle(pa, false), handle(pb, false), handle(pc, false)];
            assert!(!rclc_executor_trigger_any(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));

            // rclc: an empty handle array does not fire `any`.
            assert!(!rclc_executor_trigger_any(
                NO_HANDLES.as_ptr(),
                0,
                ptr::null_mut()
            ));
        }
    }

    #[test]
    fn trigger_all_fires_only_when_every_handle_has_data() {
        unsafe {
            let (mut a, mut b, mut c) = (FakeEntity(0), FakeEntity(1), FakeEntity(2));
            let (pa, pb, pc) = (entity_ptr(&mut a), entity_ptr(&mut b), entity_ptr(&mut c));

            let h = [handle(pa, true), handle(pb, true), handle(pc, true)];
            assert!(rclc_executor_trigger_all(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));

            let h = [handle(pa, true), handle(pb, false), handle(pc, true)];
            assert!(!rclc_executor_trigger_all(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));

            let h = [handle(pa, false), handle(pb, false), handle(pc, false)];
            assert!(!rclc_executor_trigger_all(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));
        }
    }

    /// phase-417 stage 3 — the sibling `rclc_executor_trigger_one` was reported
    /// for. rclc's `trigger_all` loop does not execute for an empty array and
    /// returns `true`; ours special-cased `count == 0` to `false`.
    #[test]
    fn trigger_all_fires_on_an_empty_handle_array_like_rclc() {
        unsafe {
            assert!(
                rclc_executor_trigger_all(NO_HANDLES.as_ptr(), 0, ptr::null_mut()),
                "rclc_executor_trigger_all over zero handles is vacuously true upstream"
            );
        }
    }

    #[test]
    fn trigger_always_fires_regardless_of_readiness() {
        unsafe {
            let (mut a, mut b) = (FakeEntity(0), FakeEntity(1));
            let (pa, pb) = (entity_ptr(&mut a), entity_ptr(&mut b));

            assert!(rclc_executor_trigger_always(
                NO_HANDLES.as_ptr(),
                0,
                ptr::null_mut()
            ));

            let h = [handle(pa, false), handle(pb, false)];
            assert!(rclc_executor_trigger_always(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));
        }
    }

    /// phase-417 stage 3 / ledger row `c:executor_trigger_one`.
    ///
    /// rclc's contract: `obj` is the ENTITY POINTER, and the predicate fires iff
    /// some handle registered from that entity has data. Before this pass `obj`
    /// was read as `*(size_t *)obj` and used as an INDEX, so the documented
    /// upstream idiom
    /// `rclc_executor_set_trigger(&exec, rclc_executor_trigger_one, &my_sub)`
    /// compiled with no warning and then never fired.
    #[test]
    fn trigger_one_fires_for_the_entity_whose_handle_has_data() {
        unsafe {
            let (mut a, mut b, mut c) = (FakeEntity(0), FakeEntity(1), FakeEntity(2));
            let (pa, pb, pc) = (entity_ptr(&mut a), entity_ptr(&mut b), entity_ptr(&mut c));

            let h = [handle(pa, false), handle(pb, true), handle(pc, false)];

            // The entity whose handle has data fires...
            assert!(
                rclc_executor_trigger_one(h.as_ptr(), h.len(), pb),
                "obj is the entity pointer: handle 1 is b's and has data"
            );
            // ...and the entities whose handles do not, do not.
            assert!(!rclc_executor_trigger_one(h.as_ptr(), h.len(), pa));
            assert!(!rclc_executor_trigger_one(h.as_ptr(), h.len(), pc));

            // An entity this executor never registered matches nothing.
            let mut stranger = FakeEntity(1);
            assert!(!rclc_executor_trigger_one(
                h.as_ptr(),
                h.len(),
                entity_ptr(&mut stranger),
            ));

            // NULL obj matches nothing and dereferences nothing.
            assert!(!rclc_executor_trigger_one(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));
        }
    }

    /// The identity half, arranged so that reading the entity's FIRST WORD as
    /// an index — the pre-phase-417 body — gets BOTH answers wrong rather than
    /// coincidentally right.
    ///
    /// `a` holds the word `0` and owns handle 1, which HAS data.
    /// `b` holds the word `1` and owns handle 0, which has NOT.
    /// By identity: `obj = &a` fires, `obj = &b` does not. By first-word index:
    /// `&a` → handle 0 → false, `&b` → handle 1 → true. Exactly inverted.
    #[test]
    fn trigger_one_keys_on_identity_not_on_the_first_word_of_the_entity() {
        unsafe {
            let (mut a, mut b) = (FakeEntity(0), FakeEntity(1));
            let pa = entity_ptr(&mut a);
            let pb = entity_ptr(&mut b);

            let h = [handle(pb, false), handle(pa, true)];

            assert!(
                rclc_executor_trigger_one(h.as_ptr(), h.len(), pa),
                "a owns handle 1, which has data — reading a's first word (0) would say otherwise"
            );
            assert!(
                !rclc_executor_trigger_one(h.as_ptr(), h.len(), pb),
                "b owns handle 0, which has none — reading b's first word (1) would say otherwise"
            );
        }
    }

    /// Ours, not rclc's: the index form the old `rclc_executor_trigger_one`
    /// implemented, under a name that does not claim upstream's contract.
    #[test]
    fn trigger_index_selects_the_handle_at_the_stored_index() {
        unsafe {
            let (mut a, mut b, mut c) = (FakeEntity(0), FakeEntity(1), FakeEntity(2));
            let h = [
                handle(entity_ptr(&mut a), false),
                handle(entity_ptr(&mut b), true),
                handle(entity_ptr(&mut c), false),
            ];

            // A fresh binding per case: the index is read through a raw
            // pointer, which the unused-assignment lint cannot see.
            let mut ready_slot: usize = 1;
            assert!(rclc_executor_trigger_index(
                h.as_ptr(),
                h.len(),
                &mut ready_slot as *mut usize as *mut core::ffi::c_void,
            ));

            let mut idle_slot: usize = 0;
            assert!(!rclc_executor_trigger_index(
                h.as_ptr(),
                h.len(),
                &mut idle_slot as *mut usize as *mut core::ffi::c_void,
            ));

            let mut out_of_range: usize = 10;
            assert!(!rclc_executor_trigger_index(
                h.as_ptr(),
                h.len(),
                &mut out_of_range as *mut usize as *mut core::ffi::c_void,
            ));

            assert!(!rclc_executor_trigger_index(
                h.as_ptr(),
                h.len(),
                ptr::null_mut()
            ));
        }
    }

    /// phase-417 stage 3 / ledger row `c:executor_spin_some`. rclc discards
    /// `rcl_wait`'s `RCL_RET_TIMEOUT`, so a cycle that did nothing is still OK;
    /// ours returned `RCL_RET_TIMEOUT` and broke the ported
    /// `if (rclc_executor_spin_some(...) != RCL_RET_OK) error();`.
    #[test]
    fn spin_some_returns_ok_for_an_idle_cycle() {
        assert_eq!(spin_cycle_ret(false), RCL_RET_OK);
        assert_eq!(spin_cycle_ret(true), RCL_RET_OK);
    }

    /// phase-417 stage 3 / ledger rows `c:executor_spin_period` +
    /// `c:executor_set_timeout`. Upstream's period spins wait for
    /// `executor->timeout_ns` and spend `period` on the sleep; ours passed the
    /// period as the wait, so `rclc_executor_set_timeout` was obeyed by
    /// `rclc_executor_spin` and ignored by both period spins.
    #[test]
    fn period_spins_wait_for_the_configured_timeout_not_the_period() {
        let mut executor = rclc_executor_get_zero_initialized_executor();
        executor.timeout_ns = 5_000_000; // 5 ms, as rclc_executor_set_timeout writes it
        let period_ns = 1_000_000_000; // 1 s invocation rate

        assert_eq!(
            period_spin_wait_ns(&executor, period_ns),
            5_000_000,
            "the wait budget is the executor timeout, not the invocation period"
        );
    }

    /// phase-417 stage 3 — the `fini` idempotence sweep. rclc's own comment:
    /// "Repeated calls to fini or calling fini on a zero initialized executor
    /// is ok".
    #[test]
    fn executor_fini_is_idempotent() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();
            assert_eq!(rclc_executor_fini(&mut executor), RCL_RET_OK);
            // And again, now that the state says SHUTDOWN — the old guard let
            // this reach `drop_in_place` on zeroed storage.
            executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN;
            assert_eq!(rclc_executor_fini(&mut executor), RCL_RET_OK);

            assert_eq!(
                rclc_executor_fini(ptr::null_mut()),
                RCL_RET_INVALID_ARGUMENT,
                "a NULL handle is still an argument error, as in rcl"
            );
        }
    }

    #[test]
    fn test_set_trigger_requires_init() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();

            let ret = rclc_executor_set_trigger(
                &mut executor,
                Some(rclc_executor_trigger_all),
                ptr::null_mut(),
            );
            assert_eq!(ret, RCL_RET_NOT_INIT);
        }
    }

    #[test]
    fn test_set_trigger_null_executor() {
        unsafe {
            let ret = rclc_executor_set_trigger(
                ptr::null_mut(),
                Some(rclc_executor_trigger_all),
                ptr::null_mut(),
            );
            assert_eq!(ret, RCL_RET_INVALID_ARGUMENT);
        }
    }

    #[test]
    fn test_set_semantics_rclcpp() {
        unsafe {
            // Manually initialize (no real session needed for semantics test)
            let mut executor = rclc_executor_get_zero_initialized_executor();
            executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
            executor.max_handles = 4;

            assert_eq!(
                executor.semantics,
                rclc_executor_semantics_t::RCLCPP_EXECUTOR
            );

            let ret = rclc_executor_set_semantics(
                &mut executor,
                rclc_executor_semantics_t::RCLCPP_EXECUTOR,
            );
            assert_eq!(ret, RCL_RET_OK);
            assert_eq!(
                executor.semantics,
                rclc_executor_semantics_t::RCLCPP_EXECUTOR
            );
        }
    }

    #[test]
    fn test_set_semantics_let() {
        unsafe {
            // Manually initialize (no real session needed for semantics test)
            let mut executor = rclc_executor_get_zero_initialized_executor();
            executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
            executor.max_handles = 4;

            let ret = rclc_executor_set_semantics(&mut executor, rclc_executor_semantics_t::LET);
            assert_eq!(ret, RCL_RET_OK);
            assert_eq!(executor.semantics, rclc_executor_semantics_t::LET);
        }
    }

    #[test]
    fn test_set_semantics_requires_init() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();

            let ret = rclc_executor_set_semantics(&mut executor, rclc_executor_semantics_t::LET);
            assert_eq!(ret, RCL_RET_NOT_INIT);
        }
    }

    #[test]
    fn test_spin_one_period_null() {
        unsafe {
            let ret = rclc_executor_spin_one_period(ptr::null_mut(), 10_000_000);
            assert_eq!(ret, RCL_RET_INVALID_ARGUMENT);
        }
    }

    #[test]
    fn test_spin_one_period_zero_period() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();
            let ret = rclc_executor_spin_one_period(&mut executor, 0);
            assert_eq!(ret, RCL_RET_INVALID_ARGUMENT);
        }
    }

    #[test]
    fn test_spin_one_period_not_init() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();
            let ret = rclc_executor_spin_one_period(&mut executor, 10_000_000);
            assert_eq!(ret, RCL_RET_NOT_INIT);
        }
    }

    #[test]
    fn test_spin_period_null() {
        unsafe {
            let ret = rclc_executor_spin_period(ptr::null_mut(), 10_000_000);
            assert_eq!(ret, RCL_RET_INVALID_ARGUMENT);
        }
    }

    #[test]
    fn test_spin_period_zero_period() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();
            let ret = rclc_executor_spin_period(&mut executor, 0);
            assert_eq!(ret, RCL_RET_INVALID_ARGUMENT);
        }
    }

    #[test]
    fn test_invocation_time_ns_initialized() {
        let executor = rclc_executor_get_zero_initialized_executor();
        assert_eq!(executor.invocation_time_ns, 0);
    }

    #[test]
    fn test_per_type_counters_initialized_to_zero() {
        let executor = rclc_executor_get_zero_initialized_executor();
        assert_eq!(executor.subscription_count, 0);
        assert_eq!(executor.timer_count, 0);
        assert_eq!(executor.service_count, 0);
    }

    #[test]
    fn test_remaining_handles_null() {
        unsafe {
            assert_eq!(rclc_executor_get_remaining_handles(ptr::null()), -1);
        }
    }

    #[test]
    fn test_remaining_capacity_initial() {
        unsafe {
            let mut executor = rclc_executor_get_zero_initialized_executor();
            executor.state = rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
            executor.max_handles = NROS_EXECUTOR_MAX_HANDLES;

            assert_eq!(
                rclc_executor_get_remaining_handles(&executor),
                NROS_EXECUTOR_MAX_HANDLES as c_int
            );
        }
    }

    #[test]
    fn test_max_handles_equals_max_cbs() {
        assert_eq!(NROS_EXECUTOR_MAX_HANDLES, nros_node::config::MAX_CBS);
    }
}
