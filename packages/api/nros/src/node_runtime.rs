//! The executor-backed component runtime for nano-ros.
//!
//! [`MetadataRecorder`] (the planner sink) records what a [`Component`] /
//! [`ExecutableNode`] declares. This module is the
//! missing twin: it binds the same traits to a live [`Executor`] so
//! a Node pkg can actually run — nodes, publishers,
//! subscriptions, timers materialise as real executor handles, and
//! every fired callback dispatches into
//! [`ExecutableNode::on_callback`] with the right
//! [`CallbackId`].
//!
//! Shape:
//!
//! ```ignore
//! use nros::{Executor, ExecutorConfig};
//! use nros::node_runtime::ExecutorNodeRuntime;
//!
//! let cfg = ExecutorConfig::from_env().node_name("talker_main");
//! let executor = Executor::open(&cfg).unwrap();
//! let mut runtime = ExecutorNodeRuntime::from_executor(executor);
//! let _handle = runtime.register_node::<Talker>().unwrap();
//! runtime.spin().unwrap();
//! ```
//!
//! Owned-spin / board consumer: the macro-emitted `<pkg>::register(runtime)`
//! wrapper installs each Node onto the runtime's executor
//! through the uniform `install_node_typed` seam — the same seam the C/C++
//! typed entries use. The codegen `run_plan(runtime)` body + `nros::main!`
//! owned-spin loop drive one `register(runtime)?` per launch-XML `<node>`,
//! then `runtime.spin()`. (The retired four-fn-ptr BSP-baker
//! ABI — ~~`register_dispatch_slot`~~ / ~~`nros_run_components`~~ — is gone.)
//!
//! ## Coverage today
//!
//! Publishers, subscriptions, and repeating timers wire end-to-end:
//! the live executor delivers callbacks; the bound
//! [`ExecutableNode::on_callback`] body runs with a
//! [`CallbackCtx`] backed by the per-component publisher resolver.
//! Service servers / clients and action servers / clients wire
//! end-to-end too: `create_entity` registers them on
//! the executor with C-ABI trampolines that route inbound requests /
//! goals into the component's `on_callback`, and the tick-time client /
//! action surface ([`TickCtx`]) is backed by `RuntimeClientDispatch` /
//! `RuntimeActions` over the live executor. Parameters are still a
//! follow-up (registration succeeds; param callbacks don't fire yet).

#![cfg(feature = "rmw-cffi")]

// W5-endgame (issue 0843): the DECLARATION is gated too — a bare
// `extern crate alloc` links the alloc crate into every image and rustc then
// demands a `#[global_allocator]` even when nothing here allocates. This line
// is what kept the first heap-free-tier image from linking.
#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
use alloc::{boxed::Box, vec::Vec};
use core::{
    cell::{Ref, RefCell, UnsafeCell},
    marker::PhantomData,
    mem::MaybeUninit,
    time::Duration,
};
// GitHub #7708 -- only the action arms call these.
#[cfg_attr(not(nros_actions), allow(unused_imports))]
use nros_node::executor::ffi::{
    ActionClientCoreFfi as _, ActionClientRawHandleFfi as _, ActionServerRawHandleFfi as _,
};

// Via nros-core's re-export rather than a new direct dependency — every graph
// containing `nros` would otherwise move (16 leaf lockfiles, measured on W5.1).
use nros_core::heapless;
// phase-515 R9: the raw service/client entry points this runtime drives are
// the executor's FFI surface. Imported, never re-exported.
use nros_node::executor::ffi::ExecutorFfi as _;
use portable_atomic::{AtomicUsize, Ordering};
#[cfg(feature = "alloc")]
use portable_atomic_util::Arc;

/// phase-391 W5 — entity/callback identifier, fixed-capacity.
///
/// Same bound as `nros_node::names::ResolvedName` (`MAX_RESOLVED_NAME_LEN` =
/// 128): every string these registries hold is a resolved entity id, callback
/// id, node name or namespace, i.e. name-shaped. An id that does not fit is a
/// REGISTRATION error, never a truncation.
type IdStr = heapless::String<{ nros_node::names::MAX_RESOLVED_NAME_LEN }>;

/// W5-endgame alloc-off — nodes one component's `register()` may create.
/// Components create one node in every in-tree class; 4 leaves room without
/// costing anything that outlives registration (the sink is a stack local).
const MAX_SINK_NODES: usize = 4;

// phase-391 W5 (amended by W5-endgame step 2a): the per-cell registry bound,
// PER KIND, is the `MAX_CELL_ENTITIES` knob — now spelled as `ComponentCell`'s
// const-parameter DEFAULTS rather than a shared ~~`CELL_REG_CAP`~~ const, so the
// macro can name tighter per-class bounds while every existing spelling keeps
// the knob-capped layout. Was `DEFAULT_MAX_METADATA_ENTITIES` (32), borrowed
// from the metadata twin — but that figure is per-PLAN-shaped and made every
// cell ~20 KB up front. 8 is per-component-shaped; a component declaring more
// gets a loud registration error naming `NROS_RUNTIME_MAX_CELL_ENTITIES`.

/// The extension table refused an entry: logged as well as returned, as
/// [`cell_full`] is, and naming the bound the class has to state.
pub(crate) fn extensions_full() -> NodeDeclError {
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "component extension table full: a companion package opened more entities \
         (device stages, ...) for this class than its ENTITY_BOUNDS.extensions holds \
         (0 unless the class states it). Add .with_extensions(n) to the class's \
         ENTITY_BOUNDS, n = the entities it opens."
    );
    NodeDeclError::CellRegistryFull
}

/// issue 1130 -- a cell registry refused an entity. ONE spelling for all six
/// sites (four registries, three ctx slabs, minus the overlap), so none of them
/// can go back to a bare `Runtime`. Logged as well as returned: the install
/// seam collapses every non-`ExecutorFull` error to `NodeRegister(pkg)`, so the
/// console line is what a board with no debugger actually shows.
pub(crate) fn cell_full(kind: &str) -> NodeDeclError {
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "component cell registry full: this class creates more {} than its \
         registry holds. Raise the class's ENTITY_BOUNDS, or \
         NROS_RUNTIME_MAX_CELL_ENTITIES (build-time, default 8; derived from \
         the image's declared entities when nothing states it).",
        kind
    );
    NodeDeclError::CellRegistryFull
}

/// Owned copy of a name-shaped `&str`, or the registration error that says
/// which knob-less bound it burst.
fn id_str(s: &str) -> Result<IdStr, NodeDeclError> {
    IdStr::try_from(s).map_err(|_| NodeDeclError::Runtime)
}

use crate::{
    EmbeddedRawPublisher, Executor, GoalStatusCode, GoalUuid,
    node::{
        ActionExecutor, Callback, CallbackCtx, ClientDispatch, ExecutableNode, NodeContext,
        NodeDeclError, NodeOptions, NodeResult, PublisherResolver, TickCtx, TimerOp,
    },
    node_metadata::{
        CallbackEffectKind, CallbackId, EntityId, EntityKind, EntityMetadata, NodeId as MetaNodeId,
        NodeMetadataError,
    },
};

// Phase 212.N.7 closing sweep — ~~`component_register_symbol`~~ retired
// (no live callers after the BSP baker + macro extern emit were
// removed). The former re-export here is gone.

// =============================================================================
// Public types
// =============================================================================

/// Opaque handle returned by
/// [`ExecutorNodeRuntime::register_node`].
///
/// `C` distinguishes handles at the type level so a caller who keeps
/// the handle can later (post-M.5.a.3) recover a typed mut-state
/// borrow. For today the handle is purely a witness that registration
/// succeeded.
pub struct RegisteredNode<C: ExecutableNode> {
    component_idx: usize,
    _phantom: PhantomData<fn() -> C>,
}

impl<C: ExecutableNode> RegisteredNode<C> {
    /// Slot index of this component inside the runtime.
    pub fn slot(&self) -> usize {
        self.component_idx
    }
}

/// Errors returned by the runtime entry points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutorError {
    /// One of the components' register / lifecycle calls failed.
    Node(NodeDeclError),
    /// The executor's spin loop returned an unexpected error.
    SpinFailed,
}

impl From<NodeDeclError> for ExecutorError {
    fn from(e: NodeDeclError) -> Self {
        Self::Node(e)
    }
}

// =============================================================================
// Internal slot — type-erases the component's `State` so the runtime
// can hold a heterogeneous vec.
// =============================================================================

trait ComponentSlot {
    fn dispatch(&mut self, cb_id: &str, ctx: &mut CallbackCtx<'_>);
    fn tick(&mut self, ctx: &mut TickCtx<'_>);
    fn shutdown(&mut self, ctx: &mut TickCtx<'_>);
}

struct TypedSlot<C: ExecutableNode> {
    state: C::State,
    _phantom: PhantomData<fn() -> C>,
}

impl<C: ExecutableNode> ComponentSlot for TypedSlot<C> {
    fn dispatch(&mut self, cb_id: &str, ctx: &mut CallbackCtx<'_>) {
        C::on_callback(
            &mut self.state,
            Callback::__from_id(CallbackId::new(cb_id)),
            ctx,
        );
    }
    fn tick(&mut self, ctx: &mut TickCtx<'_>) {
        C::tick(&mut self.state, ctx);
    }
    fn shutdown(&mut self, ctx: &mut TickCtx<'_>) {
        C::on_shutdown(&mut self.state, ctx);
    }
}

// Phase 258 (Track 2, w5) — ~~`BspDispatchSlot`~~ (the type-erased
// four-fn-ptr BSP dispatch slot) is gone with the retired
// ~~`register_dispatch_slot`~~ / ~~`nros_run_components`~~ BSP-baker path. The
// only remaining `ComponentSlot` impl is `TypedSlot<C>` above (used by
// `register_node` / `register_node_borrowed` / `install_node_typed`).

/// Per-class slot storage the `nros::node!` macro emits.
///
/// One `static` of this type per macro expansion, so `C` is CONCRETE at the
/// emission site and the storage is sized `size_of::<TypedSlot<C>>()` exactly —
/// no byte-budget guessing on the FFI install path. The type is public API for
/// the MACRO EMIT only; it never crosses the C ABI (the trampoline keeps its
/// `(ptr, ptr, ptr) -> i32` shape), which is what keeps the const-generic
/// parameter legal under the "no const generics on FFI-visible types" rule.
///
/// `N` is the per-class INSTANCE cap: the launch path bakes one identity per
/// plan node and can name the same class twice, so this is an array, not one
/// slot. Taking past `N` is a registration error (`take` returns `None`), the
/// same Full shape as the executor's node table. Slots are one-shot — `next`
/// never rewinds — so storage is never re-initialised under a stale reference.
pub struct ComponentSlotStorage<
    C: ExecutableNode,
    const N: usize = { crate::config::MAX_CLASS_INSTANCES },
    const PUBS: usize = { crate::config::MAX_CELL_ENTITIES },
    const SVCS: usize = { crate::config::MAX_CELL_ENTITIES },
    const ACTC: usize = { crate::config::MAX_CELL_ENTITIES },
    const ACTS: usize = { crate::config::MAX_CELL_ENTITIES },
    const SSRV: usize = { crate::config::MAX_CELL_ENTITIES },
    const TIMS: usize = { crate::config::MAX_CELL_ENTITIES },
    // Extensions cost nothing unless a class states them.
    const EXTS: usize = 0,
> {
    slots: [UnsafeCell<MaybeUninit<TypedSlot<C>>>; N],
    /// W5-endgame step 2b (issue 0857) — the per-instance CELL lives here too,
    /// so the whole component (state + registries) is `.bss`, not heap. Handed
    /// out pairwise with its slot by `take`; the cell's `slot` field then
    /// borrows the sibling region, which is sound because the two arrays are
    /// distinct `UnsafeCell`s claimed by the same monotonic index.
    cells: [UnsafeCell<MaybeUninit<ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>>>; N],
    next: AtomicUsize,
}

// SAFETY: `take` hands each slot out at most once (monotonic `fetch_add`), so
// no two references to the same `UnsafeCell` contents ever coexist.
unsafe impl<
    C: ExecutableNode,
    const N: usize,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
> Sync for ComponentSlotStorage<C, N, PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
{
}

impl<
    C: ExecutableNode,
    const N: usize,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
> ComponentSlotStorage<C, N, PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
{
    /// Const constructor — the macro emits `static STORE: ... = ...::new();`.
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            slots: [const { UnsafeCell::new(MaybeUninit::uninit()) }; N],
            cells: [const { UnsafeCell::new(MaybeUninit::uninit()) }; N],
            next: AtomicUsize::new(0),
        }
    }

    /// Hand out the next uninitialised slot, or `None` past the instance cap.
    ///
    /// `clippy::mut_from_ref` fires because a `&mut` derived from a `&self` is
    /// usually unsound. It is not here, and the reason is already written down
    /// on the `unsafe impl Sync` above: the monotonic `fetch_add` hands each
    /// index out at most once, so no two `&mut` to one `UnsafeCell` can coexist,
    /// and `i >= N` bounds it. Allowed rather than restructured — the lint
    /// cannot see the atomic, and the invariant is the point of the type.
    #[allow(clippy::mut_from_ref)]
    fn take(
        &'static self,
    ) -> Option<(
        &'static mut MaybeUninit<TypedSlot<C>>,
        &'static mut MaybeUninit<ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>>,
    )> {
        let i = self.next.fetch_add(1, Ordering::Relaxed);
        if i >= N {
            return None;
        }
        // SAFETY: `i` was claimed exactly once by the fetch_add above, so these
        // are the only references that will ever exist to `slots[i]`'s /
        // `cells[i]`'s contents; the storage is a `static`, so `'static` is
        // honest.
        Some(unsafe { (&mut *self.slots[i].get(), &mut *self.cells[i].get()) })
    }
}

/// Placement-init a [`TypedSlot<C>`] into `slot` and erase it.
///
/// Both registration paths end here: the FFI path with a slot from the
/// macro-emitted [`ComponentSlotStorage`], the dynamic path with one carved
/// from the runtime's caller-supplied backing.
fn place_slot<C: ExecutableNode>(
    slot: &'static mut MaybeUninit<TypedSlot<C>>,
) -> &'static mut dyn ComponentSlot
where
    C::State: 'static,
{
    slot.write(TypedSlot::<C> {
        state: C::init(),
        _phantom: PhantomData,
    })
}

/// Issue 2075 — one controllable declared timer in a component cell.
#[derive(Clone, Copy)]
struct TimerSlot {
    /// FNV-1a 64 of the timer's entity id. A hash, not an [`IdStr`]: an id
    /// string is `MAX_RESOLVED_NAME_LEN` bytes, a row here is 16 + 1.
    key: u64,
    handle: crate::HandleId,
    /// The op a context requested since the last tick, applied by
    /// [`apply_timer_ops`]. The last request wins.
    pending: Option<TimerOp>,
}

/// Issue 2075 — the key a timer's entity id is filed under (FNV-1a 64).
pub(crate) fn timer_key(entity_id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in entity_id.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// phase-391 W5-endgame step 2b (issue 0857) — the NON-GENERIC head of every
/// `ComponentCell<..>`, guaranteed FIRST FIELD by the cell's `#[repr(C)]`.
///
/// The executor's enrolled-component state is a thin pointer to a cell whose
/// const parameters only the enrolling monomorphization knows. The tick/drop
/// trampolines are monomorphized alongside it and cast back to the concrete
/// type; the one consumer that iterates ALL enrolled states regardless of
/// class — the dispatch-stats fold — casts to this header instead. Both casts
/// are sound because the header is the first field of a `repr(C)` struct, so
/// a cell pointer IS a header pointer.
struct CellHeader {
    callback_dispatches: AtomicUsize,
    message_dispatches: AtomicUsize,
    /// Extension results dispatched into `on_callback` that the component
    /// never read (`nros::extension::Dispatched::Unread`), every one counted.
    extension_unread: AtomicUsize,
}

/// One named extension entry of a component: what a companion package filed
/// under an entity name at registration (`nros::extension::Registrar::file`),
/// and whether an unread result for that entity was reported yet.
#[derive(Clone, Copy)]
struct ExtensionRow {
    /// FNV-1a 64 of the entity name, as [`TimerSlot::key`].
    key: u64,
    /// The filed bytes; `None` while only a dispatcher names the entity.
    entry: Option<[u8; crate::extension::ENTRY_BYTES]>,
    /// A result `on_callback` did not read was logged already.
    warned_unread: bool,
    /// A result dropped on a busy component was logged already.
    warned_busy: bool,
}

impl ExtensionRow {
    fn new(key: u64, entry: Option<[u8; crate::extension::ENTRY_BYTES]>) -> Self {
        Self {
            key,
            entry,
            warned_unread: false,
            warned_busy: false,
        }
    }
}

/// Issue 1865 — the NON-GENERIC prefix of every `ComponentCell<..>`: its
/// header and its slot, the two fields that precede every const-generic one.
///
/// [`ExecutorNodeRuntime::dispatch_callback`] must reach the component state
/// of an ENROLLED cell (the install seam's) to hand it a deferred callback,
/// and like the stats fold it cannot name the cell's const parameters. Under
/// `#[repr(C)]` a field's offset depends only on the fields before it, so a
/// `repr(C)` struct that repeats the first two fields has their offsets —
/// asserted below rather than trusted, because reordering the cell's fields
/// would otherwise turn this cast into a read of the wrong bytes.
#[repr(C)]
struct CellPrefix {
    header: CellHeader,
    slot: RefCell<&'static mut dyn ComponentSlot>,
}

const _: () = {
    assert!(
        core::mem::offset_of!(ComponentCell<0, 0, 0, 0, 0, 0>, header)
            == core::mem::offset_of!(CellPrefix, header)
    );
    assert!(
        core::mem::offset_of!(ComponentCell<0, 0, 0, 0, 0, 0>, slot)
            == core::mem::offset_of!(CellPrefix, slot)
    );
    assert!(
        core::mem::offset_of!(ComponentCell<1, 1, 1, 1, 1, 1>, slot)
            == core::mem::offset_of!(CellPrefix, slot)
    );
};

/// Shared per-component cell. Subscription / timer closures registered
/// against the executor hold a [`CellHandle`] so they can dispatch +
/// publish back through the resolver.
///
/// phase-391 W5-endgame step 2a (issue 0857) — generic over the four registry
/// capacities, defaulted to the `MAX_CELL_ENTITIES` knob so every existing
/// spelling (`ComponentCell`) keeps meaning the pool-capped layout. The
/// per-class macro emission names tighter bounds; everything downstream of
/// construction consumes the cell through the non-generic [`CellView`], so
/// the const params never cross an FFI or public signature.
#[repr(C)]
struct ComponentCell<
    const PUBS: usize = { crate::config::MAX_CELL_ENTITIES },
    const SVCS: usize = { crate::config::MAX_CELL_ENTITIES },
    const ACTC: usize = { crate::config::MAX_CELL_ENTITIES },
    const ACTS: usize = { crate::config::MAX_CELL_ENTITIES },
    const SSRV: usize = { crate::config::MAX_CELL_ENTITIES },
    const TIMS: usize = { crate::config::MAX_CELL_ENTITIES },
    // Extensions cost nothing unless a class states them.
    const EXTS: usize = 0,
> {
    /// W5-endgame step 2b — MUST stay first; see [`CellHeader`].
    header: CellHeader,
    /// phase-391 W5.3b — BORROWED from per-class or pool storage, not boxed.
    /// The storage is `'static` (macro-emitted static / caller backing), so the
    /// reference outlives every closure that dispatches through it.
    slot: RefCell<&'static mut dyn ComponentSlot>,
    publishers: RefCell<heapless::Vec<(IdStr, EmbeddedRawPublisher), PUBS>>,
    // Phase 212.M-F.23 — declarative service/action CLIENT + action-SERVER
    // handles, keyed by stable entity id, resolved during tick dispatch.
    // Built at registration time on the single-node runtime (they mirrored the
    // orchestration's ~~`GenClientDispatch`~~/~~`GenActionExec`~~ arrays, both
    // retired). Service- and
    // action-SERVER request/goal dispatch is owned by the executor (the
    // trampolines registered in `create_entity`); only the action-server
    // handle is kept here so the tick can complete goals / publish feedback.
    service_clients: RefCell<heapless::Vec<ServiceClientSlot, SVCS>>,
    action_clients: RefCell<heapless::Vec<(IdStr, usize), ACTC>>,
    action_servers: RefCell<heapless::Vec<(IdStr, crate::internals::ActionServerRawHandle), ACTS>>,
    /// Issue 2075 — the component's controllable declared timers, keyed by
    /// the FNV-1a hash of the entity id, with the op a context requested.
    /// Bounded by the class's `ENTITY_BOUNDS.timers`; a timer past the bound
    /// registers and fires but is not in here.
    timers: RefCell<heapless::Vec<TimerSlot, TIMS>>,
    /// The component's named extension entries (`nros::extension`), keyed by
    /// the FNV-1a hash of the entity name. Bounded by the class's
    /// `ENTITY_BOUNDS.extensions`; one past the bound is a loud registration
    /// error.
    extensions: RefCell<heapless::Vec<ExtensionRow, EXTS>>,
    // W5-endgame ctx slabs (issue 0857) — the leaked trampoline contexts the
    // sink used to `Box::into_raw` live INSIDE the cell, sized by the class's
    // declared bounds, so the macro path allocates nothing. Monotonic
    // counters; a full slab is a loud registration error. The entries die
    // with the cell (executor drop), after which no trampoline can fire.
    svc_ctxs: [UnsafeCell<MaybeUninit<ServiceServerCtx>>; SSRV],
    svc_ctxs_used: core::cell::Cell<usize>,
    svc_cli_ctxs: [UnsafeCell<MaybeUninit<ServiceClientCtx>>; SVCS],
    svc_cli_ctxs_used: core::cell::Cell<usize>,
    act_srv_ctxs: [UnsafeCell<MaybeUninit<ActionServerCtx>>; ACTS],
    act_srv_ctxs_used: core::cell::Cell<usize>,
    act_cli_ctxs: [UnsafeCell<MaybeUninit<ActionClientCtx>>; ACTC],
    act_cli_ctxs_used: core::cell::Cell<usize>,
    // Phase 264 W4c — raw pointer to the executor's volatile parameter store, so a
    // subscription/timer/service/action callback can read `ctx.parameter::<T>(name)`.
    // The callback closures + leaked trampolines hold only a `CellHandle` (the
    // executor is unreachable when they fire), so the store address is threaded HERE by
    // `apply_param_services`' post-pass (mirrors the `run_ticks` disjoint borrow). Null
    // until param services are registered. Stable for the executor's life: the server
    // lives in a `Box<ParamState>`, and since phase-382 W2' its SLOTS live in
    // caller-owned storage it merely borrows — a fixed-length table either way, so a
    // declare never moves anything this pointer or a stored `&ParameterValue` names.
    #[cfg(feature = "param-store")]
    param_server: core::cell::Cell<*const nros_params::ParameterServer<'static>>,
    // phase-426 W3 — WHICH node in that store this component's callbacks read.
    //
    // The store is keyed by node and the six parameter services are registered
    // per node, so a cell holding the store address and nothing else can only
    // answer for the executor's first node: every component on a multi-node
    // executor read the primary's values. Set from the sink's own
    // `create_node` result once `register()` has run — the raw index rather
    // than a `NodeKey`, because `Cell<T>` wants a `Copy` payload and the key is
    // exactly this byte. `NodeId::PRIMARY` (0) until then, which is what a
    // component that declares no node means.
    #[cfg(feature = "param-store")]
    param_node: core::cell::Cell<u8>,
}

impl<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
> Drop for ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
{
    fn drop(&mut self) {
        // phase-391 W5.3b — the slot is BORROWED from one-shot storage, so the
        // component state's destructor no longer rides a `Box` drop. Run it
        // here instead: the cell drops exactly once (the executor's drop
        // trampoline runs it in place on the enrolled path; the dynamic
        // path's `Arc` drops it on runtime drop), and the
        // storage slot is never handed out again (`take`/`next_slot` counters
        // are monotonic), so nothing can observe the dropped bytes.
        // W5-endgame ctx slabs — run the placed ctxs' destructors (their
        // `CellHandle` may hold an `Arc` on the pooled arm). Monotonic
        // counters bound the initialized prefix exactly.
        for ctx in &self.svc_ctxs[..self.svc_ctxs_used.get()] {
            // SAFETY: entries [0, used) were initialized by `place_service_ctx`
            // and are dropped exactly once, here.
            unsafe { (*ctx.get()).assume_init_drop() };
        }
        for ctx in &self.svc_cli_ctxs[..self.svc_cli_ctxs_used.get()] {
            // SAFETY: as above, for `place_service_client_ctx`.
            unsafe { (*ctx.get()).assume_init_drop() };
        }
        for ctx in &self.act_srv_ctxs[..self.act_srv_ctxs_used.get()] {
            // SAFETY: as above, for `place_action_server_ctx`.
            unsafe { (*ctx.get()).assume_init_drop() };
        }
        for ctx in &self.act_cli_ctxs[..self.act_cli_ctxs_used.get()] {
            // SAFETY: as above, for `place_action_client_ctx`.
            unsafe { (*ctx.get()).assume_init_drop() };
        }
        let slot: &mut &'static mut dyn ComponentSlot = self.slot.get_mut();
        let p: *mut dyn ComponentSlot = &raw mut **slot;
        // SAFETY: `p` targets storage uniquely owned by this cell (handed out
        // at most once), reachable only through the reference being dropped
        // with us; it is dropped at most once because the cell is.
        unsafe { core::ptr::drop_in_place(p) };
    }
}

impl<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
> ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
{
    /// A cell over `slot` with empty registries. Both install paths build
    /// their cell here: the macro path places it in static storage, the
    /// dynamic path in an `Arc`.
    fn new(slot: &'static mut dyn ComponentSlot) -> Self {
        Self {
            slot: RefCell::new(slot),
            publishers: RefCell::new(heapless::Vec::new()),
            service_clients: RefCell::new(heapless::Vec::new()),
            action_clients: RefCell::new(heapless::Vec::new()),
            action_servers: RefCell::new(heapless::Vec::new()),
            timers: RefCell::new(heapless::Vec::new()),
            extensions: RefCell::new(heapless::Vec::new()),
            svc_ctxs: [const { UnsafeCell::new(MaybeUninit::uninit()) }; _],
            svc_ctxs_used: core::cell::Cell::new(0),
            svc_cli_ctxs: [const { UnsafeCell::new(MaybeUninit::uninit()) }; _],
            svc_cli_ctxs_used: core::cell::Cell::new(0),
            act_srv_ctxs: [const { UnsafeCell::new(MaybeUninit::uninit()) }; _],
            act_srv_ctxs_used: core::cell::Cell::new(0),
            act_cli_ctxs: [const { UnsafeCell::new(MaybeUninit::uninit()) }; _],
            act_cli_ctxs_used: core::cell::Cell::new(0),
            header: CellHeader {
                callback_dispatches: AtomicUsize::new(0),
                message_dispatches: AtomicUsize::new(0),
                extension_unread: AtomicUsize::new(0),
            },
            // W4c — set by `apply_param_services` once the store exists.
            #[cfg(feature = "param-store")]
            param_server: core::cell::Cell::new(core::ptr::null()),
            // phase-426 W3 — overwritten with the node `register()` created.
            #[cfg(feature = "param-store")]
            param_node: core::cell::Cell::new(0),
        }
    }

    /// Phase 264 W4c — the executor's parameter store, or `None` until
    /// `apply_param_services` threads it in. The deref is sound: single-threaded
    /// executor, param services mutate the server only outside callback dispatch.
    #[cfg(feature = "param-store")]
    fn param_server(&self) -> Option<&nros_params::ParameterServer<'static>> {
        let ptr = self.param_server.get();
        if ptr.is_null() {
            None
        } else {
            // SAFETY: `ptr` is the address of the executor's boxed `ParameterServer`
            // (stable for the executor's life); param services mutate it before/after
            // dispatch (`spin.rs` pre/post), never during, so no aliasing `&mut` is live.
            Some(unsafe { &*ptr })
        }
    }
}

/// phase-391 W5-endgame step 1 (issue 0857) — the NON-GENERIC view every
/// dispatch/tick path consumes instead of the concrete [`ComponentCell`].
///
/// Why a trait and not the cell: the endgame emits a per-class cell whose
/// registries are sized to the class's DECLARED entity counts (const generics,
/// which the "never public to other languages" rule confines to the macro
/// emission), while the dynamic `register_node` path keeps pool-backed cells at
/// the knob caps. Two cell layouts, ONE dispatch implementation — this trait is
/// the seam that makes the split affordable. `Ref<'_, [T]>` erases the
/// `heapless::Vec` capacity; `try_with_slot_mut` erases the slot's storage
/// shape (borrowed `&'static mut dyn` today, fused inline in the per-class
/// static tomorrow).
///
/// Object-safe on purpose: the FFI trampolines carry a THIN `*mut c_void`, so
/// each concrete cell type casts back to itself and only then widens to
/// `&dyn CellView`.
trait CellView {
    /// Bump the dispatch counters (`message` = payload was non-empty).
    fn note_dispatch(&self, message: bool);
    /// The publisher registered under `entity_id`, if this component declared
    /// one. Holds the registry's shared borrow for the returned `Ref`'s life.
    fn publisher(&self, entity_id: &str) -> Option<Ref<'_, EmbeddedRawPublisher>>;
    fn service_clients(&self) -> Ref<'_, [ServiceClientSlot]>;
    fn action_clients(&self) -> Ref<'_, [(IdStr, usize)]>;
    fn action_servers(&self) -> Ref<'_, [(IdStr, crate::internals::ActionServerRawHandle)]>;
    /// Run `f` over the component slot unless it is already mutably borrowed
    /// (a re-entrant dispatch on the same cell) — in which case the dispatch
    /// is dropped, exactly as the pre-trait `try_borrow_mut` spelled it.
    /// `false` when it was dropped.
    fn try_with_slot_mut(&self, f: &mut dyn FnMut(&mut dyn ComponentSlot)) -> bool;
    /// This cell as the extension seam sees it.
    fn extensions(&self) -> &dyn crate::extension::ExtensionView;
    /// The executor's parameter store, or `None` until `apply_param_services`
    /// threads it in.
    #[cfg(feature = "param-store")]
    fn view_param_server(&self) -> Option<&nros_params::ParameterServer<'static>>;
    /// phase-426 W3 — the node key this component's parameter reads are about.
    /// Travels with the store, because a store keyed by node and a reader that
    /// cannot name one is how every component read the primary's values.
    #[cfg(feature = "param-store")]
    fn view_param_node(&self) -> nros_params::NodeKey;
    /// The `(callbacks, messages)` dispatch counters. Only the dynamic
    /// runtime's stats fold reads them through the trait; the macro path's
    /// fold reads the `CellHeader` directly.
    #[cfg(feature = "alloc")]
    fn dispatch_counts(&self) -> (usize, usize);
    /// Registration-time registry appends. `Err(())` = registry full — the
    /// component declared more entities of that kind than its cell's bound,
    /// which the caller reports loudly (never a silent drop).
    fn push_publisher(&self, id: IdStr, handle: EmbeddedRawPublisher) -> Result<(), ()>;
    fn push_service_client(&self, slot: ServiceClientSlot) -> Result<(), ()>;
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    fn push_action_client(&self, id: IdStr, entry_index: usize) -> Result<(), ()>;
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    fn push_action_server(
        &self,
        id: IdStr,
        handle: crate::internals::ActionServerRawHandle,
    ) -> Result<(), ()>;
    /// W5-endgame ctx slabs — place a trampoline context into the cell's slab
    /// and return its stable address for the executor's C-ABI registration.
    /// `Err(())` = slab full (the class declared fewer of that kind than
    /// `register()` creates). The entry lives — and is dropped — with the cell.
    fn place_service_ctx(&self, ctx: ServiceServerCtx) -> Result<*mut core::ffi::c_void, ()>;
    fn place_service_client_ctx(&self, ctx: ServiceClientCtx) -> Result<*mut ServiceClientCtx, ()>;
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    fn place_action_server_ctx(&self, ctx: ActionServerCtx) -> Result<*mut core::ffi::c_void, ()>;
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    fn place_action_client_ctx(&self, ctx: ActionClientCtx) -> Result<*mut core::ffi::c_void, ()>;
    /// Issue 2075 — file a declared timer's handle under its id's key.
    /// `Ok(true)` = filed; `Ok(false)` = the table is full, so the timer runs
    /// but cannot be controlled by id; `Err(())` = another timer of this
    /// component already has that key (an FNV-1a collision between two
    /// distinct ids — the metadata already refuses a duplicate id).
    fn push_timer(&self, key: u64, handle: crate::HandleId) -> Result<bool, ()>;
    /// Issue 2075 — record `op` for the timer filed under `key`; `false` when
    /// none is.
    fn request_timer_op(&self, key: u64, op: TimerOp) -> bool;
    /// Issue 2075 — hand every pending op to `f` and clear it.
    fn drain_timer_ops(&self, f: &mut dyn FnMut(crate::HandleId, TimerOp));
}

impl<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
> CellView for ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
{
    fn note_dispatch(&self, message: bool) {
        self.header
            .callback_dispatches
            .fetch_add(1, Ordering::Relaxed);
        if message {
            self.header
                .message_dispatches
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(feature = "alloc")]
    fn dispatch_counts(&self) -> (usize, usize) {
        (
            self.header.callback_dispatches.load(Ordering::Relaxed),
            self.header.message_dispatches.load(Ordering::Relaxed),
        )
    }

    fn push_publisher(&self, id: IdStr, handle: EmbeddedRawPublisher) -> Result<(), ()> {
        self.publishers
            .borrow_mut()
            .push((id, handle))
            .map_err(|_| ())
    }

    fn push_service_client(&self, slot: ServiceClientSlot) -> Result<(), ()> {
        self.service_clients.borrow_mut().push(slot).map_err(|_| ())
    }

    fn push_action_client(&self, id: IdStr, entry_index: usize) -> Result<(), ()> {
        self.action_clients
            .borrow_mut()
            .push((id, entry_index))
            .map_err(|_| ())
    }

    fn push_action_server(
        &self,
        id: IdStr,
        handle: crate::internals::ActionServerRawHandle,
    ) -> Result<(), ()> {
        self.action_servers
            .borrow_mut()
            .push((id, handle))
            .map_err(|_| ())
    }

    fn place_service_ctx(&self, ctx: ServiceServerCtx) -> Result<*mut core::ffi::c_void, ()> {
        let i = self.svc_ctxs_used.get();
        if i >= SSRV {
            return Err(());
        }
        self.svc_ctxs_used.set(i + 1);
        // SAFETY: `i` is claimed exactly once (monotonic counter, single-
        // threaded executor contract), so no other reference to this entry
        // exists; the address is stable because the cell never moves after
        // placement.
        Ok(
            unsafe { (*self.svc_ctxs[i].get()).write(ctx) as *mut ServiceServerCtx }
                as *mut core::ffi::c_void,
        )
    }

    fn place_service_client_ctx(&self, ctx: ServiceClientCtx) -> Result<*mut ServiceClientCtx, ()> {
        let i = self.svc_cli_ctxs_used.get();
        if i >= SVCS {
            return Err(());
        }
        self.svc_cli_ctxs_used.set(i + 1);
        // SAFETY: as `place_service_ctx`.
        Ok(unsafe { (*self.svc_cli_ctxs[i].get()).write(ctx) as *mut ServiceClientCtx })
    }

    fn place_action_server_ctx(&self, ctx: ActionServerCtx) -> Result<*mut core::ffi::c_void, ()> {
        let i = self.act_srv_ctxs_used.get();
        if i >= ACTS {
            return Err(());
        }
        self.act_srv_ctxs_used.set(i + 1);
        // SAFETY: as `place_service_ctx`.
        Ok(
            unsafe { (*self.act_srv_ctxs[i].get()).write(ctx) as *mut ActionServerCtx }
                as *mut core::ffi::c_void,
        )
    }

    fn place_action_client_ctx(&self, ctx: ActionClientCtx) -> Result<*mut core::ffi::c_void, ()> {
        let i = self.act_cli_ctxs_used.get();
        if i >= ACTC {
            return Err(());
        }
        self.act_cli_ctxs_used.set(i + 1);
        // SAFETY: as `place_service_ctx`.
        Ok(
            unsafe { (*self.act_cli_ctxs[i].get()).write(ctx) as *mut ActionClientCtx }
                as *mut core::ffi::c_void,
        )
    }

    fn push_timer(&self, key: u64, handle: crate::HandleId) -> Result<bool, ()> {
        let mut timers = self.timers.borrow_mut();
        if timers.iter().any(|t| t.key == key) {
            return Err(());
        }
        Ok(timers
            .push(TimerSlot {
                key,
                handle,
                pending: None,
            })
            .is_ok())
    }

    fn request_timer_op(&self, key: u64, op: TimerOp) -> bool {
        // `try_borrow_mut`: a request made while the table is being drained
        // (a timer op reaching back into the component) is refused rather
        // than panicking; nothing on the drain path calls back in today.
        let Ok(mut timers) = self.timers.try_borrow_mut() else {
            return false;
        };
        match timers.iter_mut().find(|t| t.key == key) {
            Some(t) => {
                t.pending = Some(op);
                true
            }
            None => false,
        }
    }

    fn drain_timer_ops(&self, f: &mut dyn FnMut(crate::HandleId, TimerOp)) {
        let mut timers = self.timers.borrow_mut();
        for t in timers.iter_mut() {
            if let Some(op) = t.pending.take() {
                f(t.handle, op);
            }
        }
    }

    fn publisher(&self, entity_id: &str) -> Option<Ref<'_, EmbeddedRawPublisher>> {
        Ref::filter_map(self.publishers.borrow(), |pubs| {
            pubs.iter().find(|(id, _)| id == entity_id).map(|(_, p)| p)
        })
        .ok()
    }

    fn service_clients(&self) -> Ref<'_, [ServiceClientSlot]> {
        Ref::map(self.service_clients.borrow(), |v| v.as_slice())
    }

    fn action_clients(&self) -> Ref<'_, [(IdStr, usize)]> {
        Ref::map(self.action_clients.borrow(), |v| v.as_slice())
    }

    fn action_servers(&self) -> Ref<'_, [(IdStr, crate::internals::ActionServerRawHandle)]> {
        Ref::map(self.action_servers.borrow(), |v| v.as_slice())
    }

    fn try_with_slot_mut(&self, f: &mut dyn FnMut(&mut dyn ComponentSlot)) -> bool {
        match self.slot.try_borrow_mut() {
            Ok(mut slot) => {
                f(*slot);
                true
            }
            Err(_) => false,
        }
    }

    fn extensions(&self) -> &dyn crate::extension::ExtensionView {
        self
    }

    #[cfg(feature = "param-store")]
    fn view_param_server(&self) -> Option<&nros_params::ParameterServer<'static>> {
        self.param_server()
    }

    #[cfg(feature = "param-store")]
    fn view_param_node(&self) -> nros_params::NodeKey {
        nros_params::NodeKey::new(self.param_node.get())
    }
}

impl<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
> crate::extension::ExtensionView for ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
{
    fn run(
        &self,
        callback: &str,
        payload: crate::extension::Payload,
    ) -> crate::extension::Dispatched {
        dispatch_extension_into_cell(self, callback, payload)
    }

    fn claim(&self, key: u64) -> Result<(), crate::extension::FileRefusal> {
        use crate::extension::FileRefusal;
        let mut rows = self
            .extensions
            .try_borrow_mut()
            .map_err(|_| FileRefusal::Busy)?;
        if rows.iter().any(|r| r.key == key) {
            return Ok(());
        }
        rows.push(ExtensionRow::new(key, None))
            .map_err(|_| FileRefusal::Full)
    }

    fn file(
        &self,
        key: u64,
        entry: [u8; crate::extension::ENTRY_BYTES],
    ) -> Result<(), crate::extension::FileRefusal> {
        use crate::extension::FileRefusal;
        let mut rows = self
            .extensions
            .try_borrow_mut()
            .map_err(|_| FileRefusal::Busy)?;
        match rows.iter_mut().find(|r| r.key == key) {
            Some(r) if r.entry.is_some() => Err(FileRefusal::Duplicate),
            Some(r) => {
                r.entry = Some(entry);
                Ok(())
            }
            None => rows
                .push(ExtensionRow::new(key, Some(entry)))
                .map_err(|_| FileRefusal::Full),
        }
    }

    fn entry(&self, key: u64) -> Option<[u8; crate::extension::ENTRY_BYTES]> {
        // `try_borrow`: rows change only at registration, so a lookup never
        // finds them borrowed; if one did, it answers "none" rather than panic.
        let rows = self.extensions.try_borrow().ok()?;
        rows.iter().find(|r| r.key == key).and_then(|r| r.entry)
    }

    fn note_unread(&self, key: u64, busy: bool) -> bool {
        self.header.extension_unread.fetch_add(1, Ordering::Relaxed);
        let Ok(mut rows) = self.extensions.try_borrow_mut() else {
            return false;
        };
        let Some(row) = rows.iter_mut().find(|r| r.key == key) else {
            return false;
        };
        let warned = if busy {
            &mut row.warned_busy
        } else {
            &mut row.warned_unread
        };
        !core::mem::replace(warned, true)
    }

    fn unread(&self) -> usize {
        self.header.extension_unread.load(Ordering::Relaxed)
    }
}

/// phase-391 W5-endgame step 2b — the two ways a cell is held, one spelling.
///
/// The macro/FFI install path places its cell in per-class static storage and
/// holds `&'static`; the dynamic `register_node` path (alloc-gated, hosted)
/// keeps the `Arc` it always had — its cells are not 0857's embedded heap
/// cost, and `Arc` gives them the drop-on-runtime-drop lifetime the dynamic
/// path needs. Closures and leaked ctxs clone the HANDLE (a ref copy or an
/// `Arc` bump) and dispatch through [`CellHandle::view`].
#[derive(Clone)]
enum CellHandle {
    Static(&'static dyn CellView),
    #[cfg(feature = "alloc")]
    Pooled(Arc<ComponentCell>),
}

impl CellHandle {
    fn view(&self) -> &dyn CellView {
        match self {
            CellHandle::Static(v) => *v,
            #[cfg(feature = "alloc")]
            CellHandle::Pooled(cell) => cell.as_ref(),
        }
    }
}

/// `PublisherResolver` implementation backed by a [`CellView`].
struct CellResolver<'a> {
    cell: &'a dyn CellView,
}

impl PublisherResolver for CellResolver<'_> {
    fn publish_raw(&self, entity_id: &str, data: &[u8]) -> NodeResult<()> {
        // issue 0736 — the two arms report DIFFERENT failures. A miss on
        // the cell's publisher lookup (~~`lookup_publisher`~~ once) means this
        // component declared no publisher for the
        // entity, so nothing ever reached the transport; a `publish_raw` error
        // means the transport had the sample and refused it. Both used to
        // return `Runtime`, which is why a console full of "publish FAILED"
        // could not distinguish a wiring bug from a congested link.
        match self.cell.publisher(entity_id) {
            Some(p) => p
                .publish_serialized(data)
                .map_err(|_| NodeDeclError::Runtime),
            None => Err(NodeDeclError::UnknownPublisher),
        }
    }

    fn request_timer(&self, entity_id: &str, op: TimerOp) -> NodeResult<()> {
        if self.cell.request_timer_op(timer_key(entity_id), op) {
            Ok(())
        } else {
            Err(NodeDeclError::UnknownTimer)
        }
    }

    fn queue_request(&self, entity_id: &str, request_cdr: &[u8]) -> NodeResult<()> {
        let clients = self.cell.service_clients();
        let client = clients
            .iter()
            .find(|c| c.id == entity_id)
            .ok_or(NodeDeclError::Runtime)?;
        let cctx = client.reply_ctx().ok_or(NodeDeclError::NoReplyCallback)?;
        if cctx.busy() {
            return Err(NodeDeclError::Busy);
        }
        let (buf, cap) = cctx.request.get();
        if request_cdr.is_empty() || request_cdr.len() > cap || buf.is_null() {
            return Err(if request_cdr.is_empty() {
                NodeDeclError::Runtime
            } else {
                NodeDeclError::RequestTooLarge
            });
        }
        // SAFETY: `buf` is this client's request buffer, `cap` bytes in the
        // executor arena, which nothing else touches while nothing is queued.
        unsafe { core::ptr::copy_nonoverlapping(request_cdr.as_ptr(), buf, request_cdr.len()) };
        cctx.queued.set(request_cdr.len());
        Ok(())
    }

    fn __extension(&self) -> Option<crate::extension::CellRef<'_>> {
        Some(crate::extension::CellRef(self.cell.extensions()))
    }
}

/// Issue 2075 — apply the timer ops this cell's contexts requested, against
/// the executor. Runs on both sides of the component's tick: before it for
/// the ops callbacks requested during the pass's dispatch, after it for those
/// the tick itself requested. The executor's own `reset_timer` /
/// `cancel_timer` are the ops (a reset re-seeds a clock timer's reading, so
/// a timer declared stopped starts a FRESH period). A timer already released
/// answers an error, which is dropped: there is nothing left to control.
fn apply_timer_ops(cell: &dyn CellView, exec_ptr: *mut Executor<'static>) {
    cell.drain_timer_ops(&mut |handle, op| {
        // SAFETY: as `tick_one_cell`'s other executor uses: no callback is
        // running and nothing else holds the executor between dispatches.
        let executor = unsafe { &mut *exec_ptr };
        let _ = match op {
            TimerOp::Reset => executor.reset_timer(handle),
            TimerOp::Cancel => executor.cancel_timer(handle),
        };
    });
}

// Phase 212.M-F.23 — the ~~`UnsupportedActions`~~ / ~~`UnsupportedClients`~~ tick-side
// stubs are retired. Real service/action client + action-server dispatch on the
// single-node runtime lives in `RuntimeClientDispatch` / `RuntimeActions`
// (below), wired into `run_ticks`.

// =============================================================================
// ExecutorNodeRuntime
// =============================================================================

/// Executor-backed component runtime.
///
/// Owns the [`Executor`] and one slot per registered component. The
/// register / spin lifecycle:
///
/// 1. [`from_executor`](Self::from_executor) wraps an open
///    [`Executor`].
/// 2. [`register_node`](Self::register_node) builds the
///    component's `State`, runs [`Component::register`](crate::node::Component::register)
///    against the live executor, whose registration sink materialises nodes /
///    pubs / subs / timers on the real executor, and wires each
///    subscription + timer callback to dispatch into
///    [`ExecutableNode::on_callback`] with the right
///    [`CallbackId`].
/// 3. [`spin`](Self::spin) / [`spin_once`](Self::spin_once) drive the
///    executor; between iterations every registered component's
///    [`ExecutableNode::tick`] runs.
#[cfg(feature = "alloc")]
pub struct ExecutorNodeRuntime {
    executor: Executor<'static>,
    components: Vec<Arc<ComponentCell>>,
    /// Issue 2020 -- the level that registered each of `components`, by
    /// index (`Executor::registering_level` at registration; `None` before a
    /// level runner set one). Only that level's pass ticks the component.
    component_levels: Vec<Option<u8>>,
    /// phase-391 W5.3b — slot storage for [`register_node`](Self::register_node).
    /// Always present: the leaking constructor allocates it once, `new_in`
    /// carves the caller's backing.
    pool: ComponentPool,
    /// phase-521 W6 — whether a component registered through
    /// [`register_node`](Self::register_node) has a working `tick`
    /// ([`ExecutableNode::HAS_TICK`]); see [`Self::entry_spin_budget`].
    ticking: bool,
    /// Whether the components registered through
    /// [`register_node`](Self::register_node) have had their
    /// [`ExecutableNode::on_shutdown`] run (by [`close`](Self::close) or the
    /// drop), so neither runs them twice.
    shut_down: bool,
}

/// Bump view over the runtime's slot backing. Raw pointer, not a slice, so the
/// runtime stays movable — the SLOTS never move; they live in the backing.
#[cfg(feature = "alloc")]
struct ComponentPool {
    base: *mut MaybeUninit<u8>,
    len_bytes: usize,
    per_slot: usize,
    capacity: usize,
    next: usize,
}

// SAFETY: the pool is confined to the runtime (`&mut self` on every use); the
// raw pointer targets `'static` backing handed over at construction.
#[cfg(feature = "alloc")]
unsafe impl Send for ComponentPool {}

#[cfg(feature = "alloc")]
impl ComponentPool {
    /// Next disjoint slot window, or `None` when the pool is full.
    fn next_slot(&mut self) -> Option<&'static mut [MaybeUninit<u8>]> {
        if self.next >= self.capacity {
            return None;
        }
        let off = self.next * self.per_slot;
        debug_assert!(off + self.per_slot <= self.len_bytes);
        self.next += 1;
        // SAFETY: `base` points at `'static` backing of `len_bytes`; the
        // window is in-bounds by the checks above and DISJOINT from every
        // earlier one because `next` only increases.
        Some(unsafe { core::slice::from_raw_parts_mut(self.base.add(off), self.per_slot) })
    }
}

#[cfg(feature = "alloc")]
impl ExecutorNodeRuntime {
    /// Wrap an already-built [`Executor`], LEAKING the slot backing.
    ///
    /// The convenience constructor — allocates `RuntimeSizing::DEFAULT`'s
    /// backing once and never frees it, exactly the relationship
    /// `Executor::from_session` has to `Executor::open_in`. Use
    /// [`new_in`](Self::new_in) on an image that must not allocate.
    pub fn from_executor(executor: Executor<'static>) -> Self {
        let sizing = crate::runtime_storage::RuntimeSizing::DEFAULT;
        let backing: &'static mut [MaybeUninit<u64>] =
            Vec::leak(alloc::vec![MaybeUninit::uninit(); sizing.u64_len()]);
        // SAFETY: freshly leaked — `'static`, uniquely owned, exactly
        // `u64_len()` words.
        unsafe { Self::new_in(executor, backing, sizing) }
    }

    /// Wrap an already-built [`Executor`] over CALLER-SUPPLIED slot storage.
    ///
    /// Size `backing` with [`crate::runtime_storage::RuntimeSizing::u64_len`]; a short one panics,
    /// naming both sizes (fail-loud on every profile — a short backing is
    /// silent corruption, the `executor::storage::carve` lesson).
    ///
    /// # Safety
    /// `backing` must be uniquely owned by this runtime for its whole life:
    /// slots carved from it are handed out as `&'static mut`, so aliasing it
    /// anywhere else is undefined behaviour.
    pub unsafe fn new_in(
        executor: Executor<'static>,
        backing: &'static mut [MaybeUninit<u64>],
        sizing: crate::runtime_storage::RuntimeSizing,
    ) -> Self {
        let need = sizing.u64_len();
        assert!(
            backing.len() >= need,
            "component pool backing too small: {} u64 words < {} required for {} slot(s) \
             of {} bytes — size it with RuntimeSizing::u64_len()",
            backing.len(),
            need,
            sizing.components,
            sizing.slot_bytes,
        );
        Self {
            executor,
            components: Vec::new(),
            component_levels: Vec::new(),
            pool: ComponentPool {
                base: backing.as_mut_ptr() as *mut MaybeUninit<u8>,
                len_bytes: backing.len() * 8,
                per_slot: (sizing.slot_bytes.div_ceil(8) * 8).max(1),
                capacity: sizing.components,
                next: 0,
            },
            ticking: false,
            shut_down: false,
        }
    }

    /// The budget this runtime's entry loop
    /// passes to [`spin_once`](Self::spin_once):
    /// [`Executor::entry_spin_budget`], or the 10 ms cadence while a component
    /// registered here has a working `tick` (it runs once per spin).
    pub fn entry_spin_budget(&self) -> Duration {
        if self.ticking {
            nros_node::ENTRY_POLL_BUDGET
        } else {
            self.executor.entry_spin_budget()
        }
    }

    /// Borrow the underlying executor.
    pub fn executor(&self) -> &Executor<'static> {
        &self.executor
    }

    /// The executor's address, through a raw runtime
    /// pointer and without a reference: what a level runner takes the
    /// executor's lock through before it touches the runtime
    /// ([`crate::levels::LevelCore`]).
    ///
    /// # Safety
    /// `this` points at a live runtime.
    pub unsafe fn executor_ptr(this: *mut Self) -> *mut Executor<'static> {
        // SAFETY: only the field address is computed.
        unsafe { core::ptr::addr_of_mut!((*this).executor) }
    }

    /// [`spin_once`](Self::spin_once) on a runtime other
    /// level workers share: the executor's lock is taken first, the pass
    /// releases it around each user callback
    /// ([`Executor::spin_once_shared`]), and the components' ticks run under
    /// it. On a level image, only the boot level's components
    /// (and any registered before a level was set): each other level's pass
    /// ticks its own ([`crate::levels::LevelCore::spin_level_once`]).
    ///
    /// # Safety
    /// `this` points at a live runtime whose executor has the lock installed
    /// if any other thread can reach it, and no reference to the runtime is
    /// live in the caller.
    #[cfg(feature = "rmw-cffi")]
    pub unsafe fn spin_once_shared(
        this: *mut Self,
        timeout: Duration,
    ) -> nros_node::SpinOnceResult {
        // SAFETY: the caller's contract; the lock is taken before any
        // reference to the runtime exists.
        let exec = unsafe { Self::executor_ptr(this) };
        let mut guard = unsafe { nros_node::executor::exec_lock::ExecGuard::acquire(exec) };
        let result = unsafe { Executor::spin_once_shared(exec, timeout) };
        // SAFETY: the lock is held, and no reference to the runtime lives.
        unsafe { Self::run_ticks_for(this, None, Some(&mut guard)) };
        result
    }

    /// Mutably borrow the underlying executor — for advanced wiring
    /// (parameter services, custom guard conditions). Don't use during
    /// [`spin`](Self::spin) from another thread; the runtime is
    /// single-threaded.
    pub fn executor_mut(&mut self) -> &mut Executor<'static> {
        &mut self.executor
    }

    /// Lower a sched task's RTOS-agnostic scheduling
    /// policy onto this executor's DEFAULT scheduling context. One `Executor`
    /// per sched task means "the sched task's policy" == "this executor's default SC";
    /// per-group/per-handle bindings still take precedence.
    ///
    /// **Portable** across every board — call from each board's `run_sched_tasks`
    /// after building the runtime. Takes the sched task fields as primitives (not a
    /// `SchedTaskSpec`) so `nros` needs no board/platform dependency; a board passes
    /// `sched_task.class`, `sched_task.period_us`, … straight through.
    ///
    /// `real_time` + `budget_us` + `period_us` → [`SchedClass::Sporadic`](crate::SchedClass::Sporadic);
    /// `best_effort` → [`SchedClass::BestEffort`](crate::SchedClass::BestEffort); `time_triggered` +
    /// `period_us` → the cyclic dispatcher (major frame = period, window =
    /// `budget_us` or the whole frame); `deadline_us` sets the SC deadline and
    /// `deadline_policy` its action. A sched task with no class/budget/deadline
    /// leaves the default `Fifo` SC untouched (byte-identical pre-W3 behavior).
    pub fn apply_sched_task_sched_policy(
        &mut self,
        class: Option<&str>,
        period_us: Option<u64>,
        budget_us: Option<u64>,
        deadline_us: Option<u64>,
        deadline_policy: Option<&str>,
    ) {
        use crate::SchedContext;
        // Common backend (RFC-0052): the sched task→SchedContext lowering lives ONCE
        // in `SchedContext::from_sched_task_policy`, shared with the C / C++ entries
        // (`nros_{c,cpp}_create_sched_context_from_policy`) so the mapping never
        // drifts between languages. `None` → keep the default `Fifo` SC.
        let Some((sc, tt_frame)) = SchedContext::from_sched_task_policy(
            class,
            period_us,
            budget_us,
            deadline_us,
            deadline_policy,
        ) else {
            return;
        };
        if let Some(frame_us) = tt_frame {
            self.executor_mut()
                .register_time_triggered_dispatcher(frame_us);
        }
        // Boards call this before creating any entity, so no group exists
        // yet and the split guard cannot refuse; if a caller ever applies a
        // policy later and it would split a callback group, the default
        // context is kept and the refusal is logged.
        if let Err(e) = self.executor_mut().set_default_sched_context(sc) {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "sched task policy not applied: {:?}",
                e
            );
        }
    }

    /// Lower a LEVEL's policy onto its own
    /// scheduling context, the level-runner twin of
    /// [`apply_sched_task_sched_policy`](Self::apply_sched_task_sched_policy). Call it on
    /// the registering level (after the runner opened or adopted it), before
    /// its setup: what the setup registers then binds to the level's context
    /// instead of the executor's default, which every level on the core
    /// shares.
    ///
    /// `kernel_enforces_budget` says the kernel throttles the level's thread
    /// with the same budget and period (NuttX `SCHED_SPORADIC`, Linux
    /// `SCHED_DEADLINE`), so the executor does not enforce it a second time
    /// ([`Executor::defer_budget_to_kernel`](crate::Executor::defer_budget_to_kernel)).
    /// Returns the context, or `None` when the level declares no policy (it
    /// keeps the default) or no context slot was free (said on the console:
    /// the level then runs on the default context, unbudgeted by the
    /// executor).
    pub fn apply_level_sched_policy(
        &mut self,
        class: Option<&str>,
        period_us: Option<u64>,
        budget_us: Option<u64>,
        deadline_us: Option<u64>,
        deadline_policy: Option<&str>,
        kernel_enforces_budget: bool,
    ) -> Option<crate::SchedContextId> {
        use crate::SchedContext;
        let (sc, tt_frame) = SchedContext::from_sched_task_policy(
            class,
            period_us,
            budget_us,
            deadline_us,
            deadline_policy,
        )?;
        if let Some(frame_us) = tt_frame {
            self.executor_mut()
                .register_time_triggered_dispatcher(frame_us);
        }
        match self.executor_mut().set_level_sched_context(sc) {
            Ok(id) => {
                if kernel_enforces_budget {
                    self.executor_mut().defer_budget_to_kernel(id);
                }
                Some(id)
            }
            Err(e) => {
                nros_log::log_warn!(
                    nros_log::get_logger("nros"),
                    "a level's sched context was not created ({}): the level runs on \
                     the default context, unbudgeted by the executor",
                    e
                );
                None
            }
        }
    }

    /// Number of registered components.
    pub fn component_count(&self) -> usize {
        self.components.len()
    }

    /// Shut down cleanly: run every component's
    /// [`ExecutableNode::on_shutdown`] once, while the session is open, then
    /// [`Executor::close`].
    ///
    /// The components registered through [`register_node`](Self::register_node)
    /// run first, then the executor's own pre-shutdown hooks and the
    /// components installed on the executor. Dropping the runtime does the
    /// same if this was never called. Calling `executor_mut().close()`
    /// directly skips this runtime's components until the drop, by which time
    /// the session is closed.
    pub fn close(&mut self) -> Result<(), crate::NodeError> {
        self.run_component_shutdowns();
        self.executor.close()
    }

    /// Run the `on_shutdown` of every component this runtime owns, once.
    fn run_component_shutdowns(&mut self) {
        if core::mem::replace(&mut self.shut_down, true) {
            return;
        }
        let exec_ptr: *mut Executor<'static> = &mut self.executor;
        for cell in self.components.iter() {
            shutdown_one_cell(cell.as_ref(), exec_ptr);
        }
    }

    /// Register a [`Component`](crate::node::Component) (which must also be
    /// [`ExecutableNode`]) into this runtime. Builds the
    /// component's `State` (via [`ExecutableNode::init`]) and
    /// walks [`Component::register`](crate::node::Component::register) over the live executor — every
    /// declared node / pub / sub / timer materialises as a real
    /// executor handle, and subscription + timer callbacks are wired
    /// to dispatch into [`ExecutableNode::on_callback`].
    pub fn register_node<C: ExecutableNode + 'static>(&mut self) -> NodeResult<RegisteredNode<C>>
    where
        C::State: 'static,
    {
        // phase-391 W5.3b — draw slot storage from the runtime's pool instead
        // of boxing. Full → the executor-table-Full class (raise
        // NROS_RUNTIME_MAX_COMPONENTS); too big for `slot_bytes` → likewise a
        // registration error (raise NROS_RUNTIME_COMPONENT_SLOT_BYTES), never
        // a truncation.
        let raw = self.pool.next_slot().ok_or(NodeDeclError::ExecutorFull)?;
        if raw.len() < core::mem::size_of::<TypedSlot<C>>()
            || !(raw.as_ptr() as usize).is_multiple_of(core::mem::align_of::<TypedSlot<C>>())
        {
            return Err(NodeDeclError::Runtime);
        }
        // SAFETY: sized + aligned for `TypedSlot<C>` by the check above;
        // uniquely owned (`next_slot` windows are disjoint); `'static` backing.
        let slot_mu: &'static mut MaybeUninit<TypedSlot<C>> =
            unsafe { &mut *(raw.as_mut_ptr() as *mut MaybeUninit<TypedSlot<C>>) };
        let cell = Arc::new(ComponentCell::new(place_slot::<C>(slot_mu)));
        let component_idx = self.components.len();
        self.ticking |= C::HAS_TICK;
        self.components.push(cell.clone());
        self.component_levels
            .push(self.executor.registering_level());

        let mut sink = ExecutorSink {
            cell: CellHandle::Pooled(cell.clone()),
            nodes: heapless::Vec::new(),
            node_identity: LaunchIdentity::NONE, // direct API — no launch injection
            remaps: crate::node::LaunchParams::EMPTY, // direct API — no launch remaps
            qos_overrides: nros_rmw::QoSOverrideTable::EMPTY, // direct API — no plan overrides
            launch_params: crate::node::LaunchParams::EMPTY, // direct API -- no launch params
        };
        let result = {
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut context = NodeContext::new(C::NAME, &mut self.executor, &mut frame);
            C::register(&mut context)
        };
        // phase-426 W3 — the node this component actually created, so its
        // callbacks read ITS parameters and not the primary's. First node: a
        // component declares one in every shipped shape, and the reads are
        // per COMPONENT, which is the granularity a cell has.
        #[cfg(feature = "param-store")]
        if let Some(node) = sink.nodes.first() {
            cell.param_node.set(node.node_id.raw());
        }
        if result.is_err() {
            // Roll back the slot push so `component_count` stays
            // consistent with what users observe.
            self.components.pop();
            self.component_levels.pop();
        }
        result?;

        // W4c — capture the executor's volatile param store on the cell (if param
        // services were registered before this call) so the node's callbacks can read
        // `ctx.parameter::<T>(name)`. Mirrors the install-seam path.
        #[cfg(feature = "param-store")]
        if let Some(server) = self.executor.params() {
            cell.param_server.set(server as *const _);
        }

        Ok(RegisteredNode {
            component_idx,
            _phantom: PhantomData,
        })
    }

    // Phase 258 (Track 2, w5) — ~~`register_dispatch_slot`~~ (the four-fn-ptr
    // BSP registration) is gone with the retired ~~`register_dispatch_slot_dyn`~~
    // bridge + ~~`nros_run_components`~~. Owned-spin / BSP entries now register
    // through `install_node_typed` (the uniform install seam).

    /// Drive one executor iteration + a `tick` per registered
    /// component.
    pub fn spin_once(&mut self, timeout: Duration) -> Result<(), ExecutorError> {
        let _result = self.executor.spin_once(timeout);
        self.run_ticks();
        Ok(())
    }

    /// [`Self::spin_once`], returning the executor's own per-iteration counts
    /// instead of discarding them.
    ///
    /// `spin_once` throws away a `SpinOnceResult` that already carries exactly
    /// what a stalled sched task needs to be diagnosed: how many timers fired, how
    /// many subscription callbacks ran, and how many errored. Without it, "the
    /// sched task's timer never fires" and "the sched task's callback runs and its publish
    /// fails" are the same observation from outside the guest — a silent topic.
    pub fn spin_once_counted(
        &mut self,
        timeout: Duration,
    ) -> Result<nros_node::SpinOnceResult, ExecutorError> {
        let result = self.executor.spin_once(timeout);
        self.run_ticks();
        Ok(result)
    }

    /// Route a signaled callback to
    /// every registered component slot.
    ///
    /// The RTIC (`nros-board-rtic-stm32f4`) and Embassy
    /// (`nros-board-embassy-stm32f4`) dispatch tasks dequeue a
    /// [`nros_platform::SignaledCallback`] envelope from their SPSC
    /// queue / Embassy channel and need a routing entry point that
    /// hands the callback off to the right Node's `on_callback`
    /// trampoline. This method is that entry point.
    ///
    /// # Strategy — linear scan
    ///
    /// Each registered slot dispatches through the codegen-emitted
    /// `d()` trampoline from `nros::node!()` (a ~~`dispatch_fn`~~ pointer once;
    /// see
    /// `packages/core/nros-macros/src/lib.rs`). That trampoline calls
    /// `<NodeTy as ExecutableNode>::on_callback`, whose body
    /// `match`es on the callback's own tag set
    /// (`Subscription` / `Timer` / `Service` / `Action` ids) and is a
    /// no-op for non-matching `cb_id`s. So a linear scan across every
    /// slot is correct — each slot self-filters and at most one
    /// component actually acts on a given `cb_id`. A focused
    /// `cb_id → slot` index is a separate follow-up; the trampoline's
    /// tag dispatch already gates the real work cheaply (string
    /// compare on statically known literals), so the linear scan is
    /// the minimum-viable wiring that closes the conceptual gap left
    /// by the B.3 / C.3 skeleton emits.
    ///
    /// # Borrow semantics
    ///
    /// Each `ComponentCell`'s slot lives behind a [`RefCell`]; the
    /// per-slot dispatch takes `try_borrow_mut` and is a no-op on
    /// re-entrancy. The runtime is single-threaded by construction
    /// (the dispatch task owns it via `&mut self`), so the borrow
    /// always succeeds in normal flow.
    ///
    /// # Both populations
    ///
    /// A component reaches this runtime one of two ways, and the
    /// two are disjoint (see the `observed_callback_counts` fold):
    /// [`register_node`](Self::register_node) pushes it to `components`, while
    /// the install seam every `nros::node!` `register(runtime)` goes through
    /// (`install_node_typed*` → `register_node_borrowed`) ENROLLS it in the
    /// executor and never pushes. This scanned `components` alone, so since
    /// the RTIC entry moved onto `register(runtime)` every signaled
    /// callback the RTIC/Embassy dispatch task forwarded reached no component.
    pub fn dispatch_callback(&mut self, cb_id: &str, ctx: &mut CallbackCtx<'_>) {
        for cell in &self.components {
            if let Ok(mut slot) = cell.slot.try_borrow_mut() {
                slot.dispatch(cb_id, ctx);
            }
        }
        for state in self.executor.enrolled_component_states() {
            // SAFETY: every enrolled state is a placed `ComponentCell` from
            // `register_node_borrowed` (the only enroll site), kept alive until
            // `Executor::drop`; `CellPrefix` is its layout-checked prefix.
            let cell = unsafe { &*(state as *const CellPrefix) };
            if let Ok(mut slot) = cell.slot.try_borrow_mut() {
                slot.dispatch(cb_id, ctx);
            }
        }
    }

    /// Spin until the executor's halt flag is raised.
    ///
    /// This used to be `#[cfg(feature = "std")]` and described
    /// itself as hosted-only, but the body is `Duration` + `spin_once` +
    /// `is_halted`, none of which need an OS. The gate was describing a
    /// CONVENTION (a BSP usually wants its own loop so it can interleave
    /// board work) as if it were a requirement, and a bare-metal image that
    /// wants exactly this loop had to hand-roll it to get it.
    ///
    /// It does need `alloc`: the halt flag is an `Arc`, so a core-only image
    /// has no flag to poll.
    #[cfg(feature = "alloc")]
    pub fn spin(&mut self) -> Result<(), ExecutorError> {
        // 10 ms tick cadence — matches the existing executor spin
        // budgeting (see `SpinOptions::poll_interval`); short enough that
        // component `tick` hooks observe latency under one cycle.
        let tick = Duration::from_millis(10);
        while !self.executor.is_halted() {
            let _ = self.executor.spin_once(tick);
            self.run_ticks();
        }
        Ok(())
    }

    /// Halt a running [`spin`](Self::spin). Idempotent.
    ///
    /// Forwards to `Executor::cancel()`, the rclcpp spelling.
    /// `Executor::halt` is now a deprecated forwarder onto it, so naming the old
    /// spelling here would be this crate warning at itself.
    #[cfg(feature = "alloc")]
    pub fn halt(&self) {
        self.executor.cancel();
    }

    fn run_ticks(&mut self) {
        // SAFETY: the only reference to the runtime, not used during the call.
        unsafe { Self::run_ticks_for(self, None, None) };
    }

    /// The registered components' ticks for one pass. Issue 2020 -- only
    /// those the pass's level owns (`Executor::pass_ticks_owner`):
    /// `band_level` is a level worker's band pass, `None` the executor's own
    /// worker (the boot level, or the only one).
    ///
    /// `guard` is the lock the caller holds, when levels share the runtime: it
    /// is held across each tick and given up before it, so another level waits
    /// for one tick and not for all of them.
    ///
    /// # Safety
    /// `this` points at a live runtime, its lock held once by `guard` when
    /// another thread can reach it, and no reference to it is live in the
    /// caller.
    pub(crate) unsafe fn run_ticks_for(
        this: *mut Self,
        band_level: Option<u8>,
        mut guard: Option<&mut nros_node::executor::exec_lock::ExecGuard>,
    ) {
        // Phase 212.M-F.23: the tick reaches the executor (service-client
        // call_raw poll, action-server complete/feedback) through a raw
        // pointer, and the cell is held by its own `Arc`, so no reference to
        // the runtime is live during a tick or while the lock is given up.
        // SAFETY: the caller's contract; a field address only.
        let exec_ptr = unsafe { Self::executor_ptr(this) };
        let mut i = 0;
        loop {
            // SAFETY: the lock is held; both references end with the block.
            let next = {
                let rt = unsafe { &*this };
                rt.components
                    .get(i)
                    .map(|cell| (cell.clone(), rt.component_levels[i]))
            };
            let Some((cell, owner)) = next else { break };
            i += 1;
            // SAFETY: a shared read of the executor between ticks.
            if !unsafe { &*exec_ptr }.pass_ticks_owner(band_level, owner) {
                continue;
            }
            // Before the first too: the executor's pass may have ended in a
            // tick of a component it holds itself.
            if let Some(g) = guard.as_deref_mut() {
                g.yield_between();
            }
            tick_one_cell(cell.as_ref(), exec_ptr);
        }
    }
}

/// Phase 258 (Track 2, 2a) — drive one component cell's `tick` against the
/// executor. The single source of truth for the per-component tick body,
/// shared by [`ExecutorNodeRuntime::run_ticks`] (the owned-runtime path) and
/// the executor-enrolled [`component_tick_trampoline`] (the `install` path).
///
/// `exec_ptr` is reached through a raw `*mut Executor<'static>` so the caller can hold
/// the component (`&ComponentCell`) and the executor live at once — they are
/// disjoint, and `RuntimeActions` / `RuntimeClientDispatch` reborrow `&mut`
/// per call (see their docs).
fn tick_one_cell(cell: &dyn CellView, exec_ptr: *mut Executor<'static>) {
    drive_one_cell(cell, exec_ptr, CellBody::Tick);
}

/// Run one component cell's [`ExecutableNode::on_shutdown`] against the
/// executor, with the same context a tick gets, so a publish from it goes out
/// on the still-open session.
///
/// A census run (`$NROS_CENSUS_OUT`, which selects the recording backend)
/// registers components and exits without ever running them, so it skips this
/// too: `on_shutdown` is not a declaration, and user code run there would
/// describe nothing. GitHub #7659: that is decided per RUN, never by the
/// `metadata-mode` feature, because every generated host image is built with
/// it (the image is its own census producer, issue 1419) and keying on the
/// feature skipped `on_shutdown` in every one of them.
fn shutdown_one_cell(cell: &dyn CellView, exec_ptr: *mut Executor<'static>) {
    if crate::census_hooks::recording_run() {
        return;
    }
    drive_one_cell(cell, exec_ptr, CellBody::Shutdown);
}

/// Which component body [`drive_one_cell`] runs.
#[derive(Clone, Copy)]
enum CellBody {
    /// [`ExecutableNode::tick`], once per spin.
    Tick,
    /// [`ExecutableNode::on_shutdown`], once, at a clean shutdown.
    Shutdown,
}

/// The shared body of [`tick_one_cell`] and [`shutdown_one_cell`]: build the
/// tick context over `cell`, run the queued timer ops and requests, run
/// `body`, then the ops and requests `body` queued.
fn drive_one_cell(cell: &dyn CellView, exec_ptr: *mut Executor<'static>, body: CellBody) {
    let resolver = CellResolver { cell };
    let service_clients = cell.service_clients();
    let action_clients = cell.action_clients();
    let action_servers = cell.action_servers();
    let mut actions = RuntimeActions {
        executor: exec_ptr,
        handles: &action_servers,
    };
    let mut clients = RuntimeClientDispatch {
        executor: exec_ptr,
        services: &service_clients,
        actions: &action_clients,
    };
    let mut graph = RuntimeGraph { executor: exec_ptr };
    let mut ctx = TickCtx::new(&resolver, &mut actions, &mut clients);
    ctx.set_graph(&mut graph);
    // W4c — `tick` reads `ctx.parameter::<T>(name)` from the store via the cell pointer
    // (the store is a separate `Box<ParamState>` allocation, so this does NOT alias the
    // `&mut Executor<'static>` the action/client tick calls reborrow through `exec_ptr`).
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    // Issue 2075 — ops the pass's callbacks requested, then the tick, then
    // the ops the tick requested.
    apply_timer_ops(cell, exec_ptr);
    // #7437 -- the requests the pass's callbacks queued, sent with the timer
    // ops; a call that ends here (its send failed) runs its callback first.
    flush_requests(cell, &service_clients, exec_ptr);
    expire_calls(cell, &service_clients, exec_ptr);
    cell.try_with_slot_mut(&mut |slot| match body {
        CellBody::Tick => slot.tick(&mut ctx),
        CellBody::Shutdown => slot.shutdown(&mut ctx),
    });
    apply_timer_ops(cell, exec_ptr);
    // And those a reply callback the tick's own spin ran queued.
    flush_requests(cell, &service_clients, exec_ptr);
}

/// Phase 258 (Track 2, 2a) — executor `ComponentSlot.tick` trampoline. Casts
/// the enrolled state back to the component cell + `exec_ctx` back to the
/// executor and drives one tick. The layering-clean `extern "C"` shim the
/// `nros-node` [`Executor`] calls each `spin_once` (it can't name `nros`'s
/// [`ComponentCell`] — see [`register_node_borrowed`]'s enroll).
///
/// # Safety
/// `state` must be the placed `ComponentCell` enrolled via
/// [`Executor::enroll_component`] from [`register_node_borrowed`] (per-class
/// static storage or the alloc convenience's leaked box — live until
/// `component_drop_trampoline`); `exec_ctx` must be the live
/// `*mut Executor<'static>` the executor passes itself.
unsafe extern "C" fn component_tick_trampoline<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    state: *mut core::ffi::c_void,
    exec_ctx: *mut core::ffi::c_void,
) {
    // SAFETY: `state` is a live placed `ComponentCell` (kept in place until
    // the drop trampoline); this monomorphization was enrolled alongside it,
    // so the cast target is the cell's true type.
    let cell =
        unsafe { &*(state as *const ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>) };
    tick_one_cell(cell, exec_ctx as *mut Executor<'static>);
}

/// Executor `ComponentSlot.shutdown` trampoline: runs the enrolled cell's
/// [`ExecutableNode::on_shutdown`] once, from `Executor::close` or the drop
/// sweep, before the session closes.
///
/// # Safety
/// As [`component_tick_trampoline`].
unsafe extern "C" fn component_shutdown_trampoline<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    state: *mut core::ffi::c_void,
    exec_ctx: *mut core::ffi::c_void,
) {
    // SAFETY: as `component_tick_trampoline`: the cell is live (it is dropped
    // only after this runs) and this monomorphization was enrolled with it.
    let cell =
        unsafe { &*(state as *const ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>) };
    shutdown_one_cell(cell, exec_ctx as *mut Executor<'static>);
}

/// Phase 258 (Track 2, 2a; W5-endgame step 2b) — executor `ComponentSlot.drop`
/// trampoline. Drops the placed `ComponentCell` (which drops the component
/// state through its borrowed slot) IN PLACE — the storage itself is a
/// `static` (or the alloc convenience's leaked box, whose bytes are never
/// freed, matching its slot's documented leak). Run exactly once on
/// `Executor::drop`; the storage's monotonic `take` never re-hands the
/// region out, so nothing can observe the dropped bytes.
///
/// # Safety
/// `state` must be the placed `ComponentCell` enrolled via
/// [`Executor::enroll_component`], not yet dropped.
unsafe extern "C" fn component_drop_trampoline<
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    state: *mut core::ffi::c_void,
) {
    // SAFETY: enroll's contract above; dropped exactly once by the executor,
    // through the monomorphization enrolled with the cell.
    unsafe {
        core::ptr::drop_in_place(
            state as *mut ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
        )
    };
}

// =============================================================================
// Phase 212.N.7 step-3.3 — bridge to platform-side `NodeDispatchRuntime`.
// =============================================================================
//
// `nros_platform::NodeDispatchRuntime` is the board-side sink: object-safe +
// `no_std`. `BoardEntry::run` installs this `ExecutorNodeRuntime` impl on the
// per-boot `RuntimeCtx::runtime` slot. The owned-spin entry reaches the live
// executor through `executor_handle()` (a raw pointer crosses the layering wall
// cleanly) and installs via `nros::__macro::install_node_typed`. Phase 258 (w5) retired
// the old ~~`register_dispatch_slot_dyn`~~ four-fn-ptr bridge.

#[cfg(feature = "alloc")]
impl Drop for ExecutorNodeRuntime {
    /// A runtime dropped without [`close`](ExecutorNodeRuntime::close) still
    /// runs its components' `on_shutdown`, before the executor field drops
    /// and closes the session.
    fn drop(&mut self) {
        self.run_component_shutdowns();
    }
}

#[cfg(feature = "alloc")]
impl ::nros_platform::NodeDispatchRuntime for ExecutorNodeRuntime {
    fn spin_once(&mut self, timeout_ms: u32) -> Result<(), ()> {
        Self::spin_once(self, Duration::from_millis(timeout_ms.into())).map_err(|_| ())
    }

    fn entry_spin_budget_ms(&self) -> u32 {
        Self::entry_spin_budget(self)
            .as_millis()
            .min(u32::MAX as u128) as u32
    }

    fn restart_timing(&mut self) {
        self.executor.restart_timing();
    }

    fn executor_handle(&mut self) -> *mut core::ffi::c_void {
        // Phase 258 (Track 2, 2a) — hand the owned-spin entry a raw pointer to
        // the executor this runtime owns, so a Node pkg's `register(runtime)`
        // can install through `nros::__macro::install_node_typed` (same seam as the
        // C/C++ typed entries). The pointer is valid for the runtime's life
        // (the executor is an inline field); the install call uses it only
        // during registration, before any concurrent spin.
        &mut self.executor as *mut Executor<'static> as *mut core::ffi::c_void
    }

    // phase-446 W6 -- record the contract's declared parameters on the owned
    // executor; `ExecutorSink`'s parameter arm checks each declaration against
    // them. Without `param-services` there is no store, so the default no-op.
    #[cfg(feature = "param-store")]
    fn apply_declared_params(
        &mut self,
        nodes: &'static [(&'static str, &'static str)],
        params: &'static [(&'static str, &'static str, u8)],
    ) -> Result<(), &'static str> {
        self.executor
            .set_declared_params(nros_params::DeclaredParams::new(nodes, params));
        Ok(())
    }

    // RFC-0128 D2 (phase-554 W2) — one managed node: find the node its launch
    // entry created, give it a machine served under its own name, and drive
    // its own boot autostart. Only compiled with `lifecycle-services`; without
    // it the trait default no-op applies (and `nros::main!` const-asserts the
    // feature for an image that has managed nodes). Nothing here touches the
    // executor's own identity: an image registers a machine for exactly the
    // nodes its model marks managed.
    #[cfg(feature = "lifecycle-services")]
    fn apply_lifecycle_node(
        &mut self,
        namespace: &'static str,
        name: &'static str,
        autostart: u8,
    ) -> Result<(), &'static str> {
        let Some(node) = self.executor.managed_node_id(name, namespace) else {
            return Err(
                "the launch file marks this node managed, but no node with its \
                        name and namespace is in the executor's node table: its \
                        component did not create it under the launch name",
            );
        };
        manage_node(&mut self.executor, node, autostart)
    }

    // RFC-0128 D2, ruled 2026-11-13 ("the code decides, as in ROS 2"): a
    // self-bringup has no launch file to mark a node managed, so the managed
    // nodes are exactly those whose own code registered a machine while its
    // component was built. Nothing is inferred from build order: a plain node
    // stays plain and publishes at once. Each code-managed node is driven to
    // the image's `[lifecycle] autostart`, in node-table order.
    #[cfg(feature = "lifecycle-services")]
    fn apply_lifecycle_self_bringup(&mut self, autostart: u8) -> Result<(), &'static str> {
        // SAFETY: each machine and its callbacks were registered by the
        // node's own component, which the runtime keeps alive for the
        // executor's life.
        unsafe { self.executor.drive_code_managed_autostart(autostart) }
            .map(|_| ())
            .map_err(|_| "a node's boot autostart transition was refused by its callback")
    }

    // Phase 264 W4b -- register the 6 ROS 2 parameter services on the owned executor
    // and create the volatile param store. issue 1272 -- it no longer seeds the
    // launch `<param>` initials: those used to arrive here as one flat list and all
    // land on the primary node; now `ExecutorSink::seed_launch_params` declares each
    // node's own on the node `create_node` builds. Only
    // compiled with `param-services`; without it the trait default no-op applies, so a
    // `[param_services]` block is silently inert (the Entry opts in by enabling
    // `nros/param-services`). `nros::main!` calls this when `system.toml` declares
    // `[param_services]`. Reconfigured values (via `ros2 param set`) live in RAM until
    // the next boot — persistence is out of scope (issue 0080).
    // W4c note: `nros::main!` emits this BEFORE the per-node `register` calls, so the
    // store exists when each cell is created — `register_node_borrowed` / `register_node`
    // then capture the (stable, boxed) `ParameterServer` address on the cell, letting a
    // callback read `ctx.parameter::<T>(name)`. (The macro-path cells live in the
    // executor's tick registry, not `self.components`, so a post-pass here wouldn't reach
    // them — capture-at-registration does.)
    #[cfg(feature = "param-services")]
    fn apply_param_services(&mut self) -> Result<(), &'static str> {
        self.executor
            .register_parameter_services()
            .map_err(|e| capability_reason(&e))
    }

    // phase-461 W6 — the `params` axis: build the store before the per-node
    // `register` calls (so each cell captures it, as above) and register no
    // service. `ros2 param` reaches nothing in such an image, by declaration.
    #[cfg(feature = "param-store")]
    fn apply_param_store(&mut self) -> Result<(), &'static str> {
        self.executor
            .register_parameter_store()
            .map_err(|e| capability_reason(&e))
    }

    fn observed_callback_counts(&self) -> (usize, usize) {
        let direct = self
            .components
            .iter()
            .fold((0, 0), |(callbacks, messages), cell| {
                let (c, m) = cell.dispatch_counts();
                (callbacks + c, messages + m)
            });
        // issue 0140 — install-seam components (`nros::node!` →
        // `install_node_typed*` → `register_node_borrowed`) never enter
        // `self.components`; their cells live only as the executor's enrolled
        // component slots (leaked `Arc<ComponentCell>`s). Without folding them
        // the hosted spin reported callbacks=0 for every macro-baked entry
        // (multihost robot2 et al.) while dispatch demonstrably ran. The two
        // populations are disjoint by construction: `register_node` pushes to
        // `components` and does not enroll; `register_node_borrowed` enrolls
        // and does not push.
        self.executor
            .enrolled_component_states()
            .fold(direct, |(callbacks, messages), state| {
                // SAFETY: every enrolled state is a leaked `Arc<ComponentCell>`
                // from `register_node_borrowed` (the only enroll site); the
                // executor keeps it alive until `Executor::drop`, and we only
                // read its atomic counters here.
                let header = unsafe { &*(state as *const CellHeader) };
                (
                    callbacks + header.callback_dispatches.load(Ordering::Relaxed),
                    messages + header.message_dispatches.load(Ordering::Relaxed),
                )
            })
    }
}

// =============================================================================
// Internal sink — bridges `NodeRuntime` declarations onto the
// live executor.
// =============================================================================

/// The launch `<node name= namespace=>` identity for one component: each half
/// `None` when the launch states none, and then the component's `NodeOptions`
/// value stands for that half (issue 2590).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LaunchIdentity {
    name: Option<&'static str>,
    namespace: Option<&'static str>,
}

impl LaunchIdentity {
    /// No launch identity: the component's `NodeOptions` name and namespace.
    pub(crate) const NONE: Self = Self {
        name: None,
        namespace: None,
    };
}

impl From<Option<(&'static str, &'static str)>> for LaunchIdentity {
    /// `nros::main!`'s form: both halves or neither.
    fn from(v: Option<(&'static str, &'static str)>) -> Self {
        match v {
            Some((name, namespace)) => Self {
                name: Some(name),
                namespace: Some(namespace),
            },
            None => Self::NONE,
        }
    }
}

/// phase-483 W3 — the live component runtime's registration sink. It no
/// longer holds the executor: the [`crate::Node`] a component's `register`
/// holds borrows it, so the sink receives it per call (`FrameSink`).
struct ExecutorSink<'a> {
    cell: CellHandle,
    /// Per-registration node mapping: stable id → executor `NodeId` plus the
    /// EFFECTIVE `(name, namespace)` the node was created with (launch identity
    /// or the `NodeOptions` default) — phase-306 W3 needs it to expand
    /// `~`/relative entity names per node.
    /// W5-endgame alloc-off — heapless: a component class declares a small,
    /// statically bounded number of NODES (nearly always one). Full = loud
    /// registration error, the registries' rule.
    nodes: heapless::Vec<SinkNode, MAX_SINK_NODES>,
    /// Phase 268 W1 — launch-injected node identity `(name, namespace)` baked by
    /// `nros::main!` per component. When `Some`, `create_node` uses this identity
    /// instead of the `NodeOptions` default; `None` → default stands (backward-compat).
    ///
    /// Issue 2590 -- each half on its own: a C/C++ entry's launch may name a
    /// node without a namespace (or the reverse), and the half it leaves out is
    /// the `NodeOptions` one, as the C++ entry's `rclcpp` arm treats it.
    node_identity: LaunchIdentity,
    /// Phase 305 W3 (issue 0255) — launch `<remap from= to=/>` rules baked by
    /// `nros::main!` for this component, or handed in by a C/C++ entry as a
    /// flat `[from, to, ...]` array (issue 2590). Applied in `create_entity`
    /// via the shared `node_metadata::resolve_name` seam (exact-FQN match,
    /// first rule wins). Empty → names still get ROS 2 expansion, no
    /// substitution.
    remaps: crate::node::LaunchParams<'a>,
    /// Issue 0052 — the component's baked QoS-override codes, installed on each
    /// node this sink creates (`Executor::set_node_qos_overrides`) BEFORE the
    /// component declares entities, so `create_publisher`/`create_subscription`
    /// fold the matching ones in. Empty → nothing installed, zero cost.
    qos_overrides: nros_rmw::QoSOverrideTable,
    /// issue 1272 -- the launch `<param>` initials `nros::main!` baked for this
    /// component (`RuntimeCtx::params`). `create_node` seeds them on the node it
    /// builds (see [`ExecutorSink::seed_launch_params`]). Empty for the direct
    /// API, which has no launch.
    #[cfg_attr(not(feature = "param-store"), allow(dead_code))]
    launch_params: crate::node::LaunchParams<'a>,
}

struct SinkNode {
    stable_id: IdStr,
    node_id: nros_node::executor::NodeId,
    name: IdStr,
    namespace: IdStr,
}

impl ExecutorSink<'_> {
    fn lookup_node(&self, stable_id: &str) -> Option<&SinkNode> {
        self.nodes.iter().find(|n| n.stable_id == stable_id)
    }

    /// issue 1272 -- declare this component's launch `<param>` initials on
    /// `node`, the node `create_node` has just built.
    ///
    /// Before 1272 `nros::main!` flattened every node's initials into one list
    /// and `apply_param_services` declared them all on `NodeId::PRIMARY`, ahead
    /// of the `register` calls: node 0 held every node's values, and a second
    /// node's identical name was refused as a duplicate. Seeding here keys each
    /// value on the `NodeId` construction actually returned, so no index has
    /// to be predicted and none can drift.
    ///
    /// Only when the executor already has a parameter store, i.e. the system
    /// declared `[param_services]` and `apply_param_services` ran before this
    /// `register` call. That is the condition the flat seed had.
    ///
    /// A `false` from the store is a refusal only if the name is still absent
    /// afterwards: the store also answers `false` for "already declared".
    #[cfg(feature = "param-store")]
    fn seed_launch_params(
        &mut self,
        executor: &mut Executor<'static>,
        node: nros_node::executor::NodeId,
    ) -> NodeResult<()> {
        if executor.params().is_none() {
            return Ok(());
        }
        seed_launch_params_on(executor, node, self.launch_params)
    }
}

/// Declare `params`, one component's launch `<param>` initials, on `node`:
/// the seed a board's entry gives the node it builds (issue 1272), and the one
/// the Rust metadata probe gives its node (phase-566 W4), so the two cannot
/// type a value differently.
///
/// A name the store already holds keeps its value: that is not a refusal.
#[cfg(feature = "param-store")]
pub(crate) fn seed_launch_params_on(
    executor: &mut Executor<'static>,
    node: nros_node::executor::NodeId,
    params: crate::node::LaunchParams<'_>,
) -> NodeResult<()> {
    for (name, raw) in params.iter() {
        // phase-446 seam: the value's type is inferred from the launch
        // string; a type declared in the contract replaces this call.
        // Issue 2638 -- `[a, b]` is an array; `[]` seeds nothing (ROS
        // gives an empty sequence no value) and a list ROS refuses is
        // refused here, never seeded as a string.
        // Issue 2969 -- declared AS a launch seed, so the code's own first
        // declaration of the name adopts it instead of being refused.
        // Issue 2992 -- parsed straight into the store's slot: a
        // `ParameterValue` here is ~8 KiB in this frame (8,728 B on
        // Cortex-M3, over the 4 KiB frame cap).
        match executor.seed_launch_text_on(node, name, raw) {
            Some(Ok(_)) => {}
            Some(Err(nros_params::LaunchSeedError::Declare(
                nros_params::DeclarationError::AlreadyDeclared,
            ))) => {}
            Some(Err(nros_params::LaunchSeedError::Text(e))) => {
                nros_log::log_error!(
                    nros_log::get_logger("nros"),
                    "launch parameter '{name}' = `{raw}` has no value the store can hold \
                     ({e:?}): refusing it"
                );
                return Err(NodeDeclError::Runtime);
            }
            Some(Err(nros_params::LaunchSeedError::Declare(_))) | None => {
                // GitHub #4018 -- the line names the store's capacity and the
                // knob that sizes it, not only the refusal.
                executor.report_parameter_refused(node, name);
                return Err(NodeDeclError::ParameterRejected);
            }
        }
    }
    Ok(())
}

/// Issue 2360 — run one `create_entity` arm in its OWN frame.
///
/// `create_entity` is one `match` over entity kinds, and LLVM sized its frame
/// for everything it inlined from every arm: 26,996 B on a Rust Zephyr action
/// server (5,504 B on a talker), live on the main stack whichever arm ran, with
/// the registration it calls stacked on top. Each arm is a closure passed
/// here, and a never-inlined generic is one instance per closure, so only the
/// arm that runs has its frame live.
#[inline(never)]
fn out_of_line<R>(f: impl FnOnce() -> R) -> R {
    f()
}

impl crate::node::FrameSink for ExecutorSink<'_> {
    fn create_node(
        &mut self,
        executor: &mut Executor<'static>,
        id: MetaNodeId<'_>,
        options: NodeOptions<'_>,
    ) -> NodeResult<nros_node::executor::NodeId> {
        if self.nodes.iter().any(|n| n.stable_id == id.as_str()) {
            return Err(NodeDeclError::Runtime);
        }
        // Phase 268 W1 — launch wins over the NodeOptions default (RFC-0046).
        // When `nros::main!` injected an identity for this component, use it;
        // otherwise fall back to what the Node declared in its `create_node` call.
        let name = self.node_identity.name.unwrap_or(options.name);
        let ns = self.node_identity.namespace.unwrap_or(options.namespace);
        let mut builder = executor.node_builder(name).namespace(ns);
        // GitHub #7508 -- 0 is "unset" in `NodeOptions`, as in
        // `Executor::create_node`: the node takes the session's domain.
        if options.domain_id != 0 {
            builder = builder.domain_id(options.domain_id);
        }
        let node_id = builder.build().map_err(decl_err_from_node)?;
        // Issue 1419 — open this node in the census recorder so the entities
        // `register()` declares next attribute to it (the RMW seam carries no
        // node). The namespace the node LANDED in, read back from the
        // executor, as the C and C++ node entry points report it. No-op unless
        // `metadata-mode` is on -- and under `ACTIVE`, because the namespace
        // lookup is work an empty hook body does not remove (phase-463 W5 I4).
        if crate::census_hooks::ACTIVE {
            let landed = match executor.node(node_id).map(|r| r.namespace.as_str()) {
                Some(s) if !s.is_empty() => s,
                _ => "/",
            };
            crate::census_hooks::on_node_create(name, landed, options.domain_id);
        }
        // Issue 0052 — install the bake BEFORE the component declares any
        // entity on this node; entities created earlier could not be folded.
        if !self.qos_overrides.is_empty() {
            executor.set_node_qos_override_table(node_id, self.qos_overrides);
        }
        // issue 1272 -- the launch values belong to the component's launch
        // node, which is the FIRST node it builds (the same node its cell reads
        // parameters from, see `register_node_borrowed`). Seeded before the
        // component declares any entity, so its own declarations adopt them.
        #[cfg(feature = "param-store")]
        if self.nodes.is_empty() {
            self.seed_launch_params(executor, node_id)?;
        }
        self.nodes
            .push(SinkNode {
                stable_id: id_str(id.as_str())?,
                node_id,
                name: id_str(name)?,
                namespace: id_str(ns)?,
            })
            .map_err(|_| NodeDeclError::Runtime)?;
        Ok(node_id)
    }

    fn create_entity(
        &mut self,
        executor: &mut Executor<'static>,
        metadata: &mut EntityMetadata,
    ) -> NodeResult<()> {
        // Phase 228.C tier gate: when this executor runs a specific tier
        // (`active_groups` set by codegen), an entity whose callback group
        // is not active on this sched task is a no-op — no RMW handle, no slot.
        // An unlabeled entity (`callback_group == None`) is wildcard-eligible
        // and always registers; the degenerate single-sched-task executor leaves
        // `active_groups == None`, so every entity registers (byte-identical
        // to pre-228 output).
        //
        // issue 1172 — the lookup moved ABOVE this gate because the gate is now
        // node-qualified. It used to ask "is this GROUP active", which cannot
        // tell node A's `ctrl` from node B's `ctrl`: two nodes may legitimately
        // declare the same group id on different sched tasks, and the sched task then
        // admitted entities it did not own. Reordering is safe — a missing node
        // was already `NodeDeclError::Runtime` three lines below, so the only
        // change is which error wins for an entity that is BOTH off-sched-task and
        // owned by an unknown node, and that combination is a bug either way.
        let (node, node_name, node_ns) = {
            let entry = self
                .lookup_node(metadata.node_id.as_str())
                .ok_or(NodeDeclError::Runtime)?;
            (entry.node_id, entry.name.clone(), entry.namespace.clone())
        };
        if let Some(group) = metadata.callback_group.as_ref()
            && !executor.group_active(node_name.as_str(), node_ns.as_str(), group.as_str())
        {
            return Ok(());
        }
        // GitHub #6664 -- RFC-0150 S2.R5's partly bound node. A callback in no
        // group is in the node's default group, which belongs on the default
        // task; but a node whose other groups bind it to THIS task is built
        // here only, so the ungrouped callback runs here with it. Reported,
        // because the placement differs from the rule's.
        if metadata.callback_group.is_none()
            && !matches!(metadata.kind, EntityKind::Parameter | EntityKind::Publisher)
            && executor.node_bound_here(node_name.as_str(), node_ns.as_str())
        {
            nros_log::log_info!(
                nros_log::get_logger("nros"),
                "nros: `{}` of node `{}` is in no callback group, so it runs on this sched \
                 task with its node's bound groups, not on the default task",
                metadata.id.as_str(),
                node_name.as_str()
            );
        }
        // Phase 305 W3 (issue 0255) — expand `~`/relative source names against
        // the owning node's identity and apply the launch remap rules (shared
        // `nros_node::names` seam) before any name reaches the wire.
        // Timers have no wire name; parameter names are NOT remapped (matches
        // ROS 2 basic name remapping — param remaps are a separate rule class).
        //
        // Two tiers: `self.remaps` is the launch projection and therefore
        // AUTHORITATIVE; the executor's `--ros-args` rules (installed by
        // `nros::Context::create_executor` from `init_with_args`) are the
        // FALLBACK, consulted only when no launch rule matched — RFC-0046's
        // precedence, and rcl's local-before-global. Executors no `Context`
        // seeded carry no argv rules, so for every generated image this is the
        // launch slice alone, as it always was.
        let resolved_name = match metadata.kind {
            EntityKind::Timer | EntityKind::Parameter => None,
            _ => Some(
                nros_node::names::resolve_name_layered(
                    metadata.source_name.as_str(),
                    &node_name,
                    &node_ns,
                    self.remaps.iter(),
                    nros_node::ros_args::argv_fallback(&*executor, &node_name, &node_ns),
                )
                .map_err(|_| NodeDeclError::Runtime)?,
            ),
        };
        let entity_name = resolved_name.as_ref().map(|r| r.as_str()).unwrap_or("");
        match metadata.kind {
            EntityKind::Publisher => out_of_line(|| {
                // Issue 0306 — the node's DECLARED profile
                // (`create_publisher_for_topic_with_qos`) rides
                // `metadata.qos`; this used to call the default-QoS
                // constructor, so every declarative entity was created
                // `QoSProfile::default()` and a node's own QoS was silently
                // discarded. Plan overrides still win: they fold in below this,
                // inside the executor's create path.
                let handle = executor
                    .node_mut(node)
                    .create_generic_publisher_with_qos(
                        entity_name,
                        metadata.type_name,
                        metadata.type_hash,
                        metadata.qos,
                    )
                    .map_err(decl_err_from_node)?;
                let id_owned = id_str(metadata.id.as_str())?;
                // Registry full = this component declared more entities than
                // CELL_REG_CAP — a registration error, never a silent drop.
                self.cell
                    .view()
                    .push_publisher(id_owned, handle)
                    .map_err(|_| cell_full("publishers"))?;
                Ok(())
            }),
            EntityKind::Subscription => out_of_line(|| {
                let cb_id = metadata
                    .callback_id
                    .as_ref()
                    .ok_or(NodeDeclError::Runtime)?;
                let cb_id_owned = id_str(cb_id.as_str())?;
                let cell = self.cell.clone();
                // phase-457 W5 (issue 1522) — THE branch, and it is on the
                // CLASSIFIER, not on `metadata.safety`.
                //
                // The metadata recorder states this subscription's
                // `in_place_capable` from the same call, because a Rust probe
                // opens no executor and so observes no registration
                // (`registration_observer` never fires on this road). Testing
                // the flag here as well would make the probe's answer a second
                // opinion about this site rather than a reading of it — which
                // is exactly what W3 deleted from the CLI. Gated by
                // `check-declared-subscription-shape`: every variant of
                // `DeclaredSubscriptionShape` must be named in this arm, so a
                // third lowering cannot fall through to the basic path while
                // the probe keeps stating the basic path's answer.
                let shape = metadata.declared_subscription_shape();
                use nros_node::executor::declared_shape::DeclaredSubscriptionShape;
                // Issue 2349 -- a subscription that asked for the message's
                // metadata registers on the info path, and its callback reads
                // it as `CallbackCtx::message_info()`. Not in place: the
                // classifier says so, and the probe states the same.
                if shape == DeclaredSubscriptionShape::BufferedRawInfo {
                    let cell_i = self.cell.clone();
                    let cb_i = cb_id_owned.clone();
                    let handle = executor
                        .node_mut(node)
                        .create_generic_subscription_with_info_and_rx_hint(
                            entity_name,
                            metadata.type_name,
                            metadata.type_hash,
                            metadata.qos,
                            metadata.rx_bound,
                            move |payload: &[u8], info: Option<&nros_core::MessageInfo>| {
                                dispatch_into_cell_with_info(cell_i.view(), &cb_i, payload, info);
                            },
                        )
                        .map_err(decl_err_from_node)?;
                    return arm_qos_deadline(executor, node, entity_name, handle, &self.cell);
                }
                // Phase 250 (Wave 2b) — a `.safety()` subscription registers via
                // the integrity-aware generic path so `CallbackCtx::integrity()`
                // surfaces CRC + sequence gap/dup. Gated: when `safety-e2e` is off
                // `declared_subscription_shape` masks the flag, never answers
                // `BufferedRawSafety`, and the basic path below runs.
                #[cfg(feature = "safety-e2e")]
                if shape == DeclaredSubscriptionShape::BufferedRawSafety {
                    let cell_s = self.cell.clone();
                    let cb_s = cb_id_owned.clone();
                    // GitHub #7383 -- the topic a refusal names.
                    let topic_s = id_str(entity_name)?;
                    let handle = executor
                        .node_mut(node)
                        .create_generic_subscription_with_integrity_events_and_rx_hint(
                            entity_name,
                            metadata.type_name,
                            metadata.type_hash,
                            metadata.rx_bound,
                            move |event: nros_node::SafetyEvent<'_>| match event {
                                nros_node::SafetyEvent::Message { payload, status } => {
                                    dispatch_into_cell_with_integrity(
                                        cell_s.view(),
                                        &cb_s,
                                        payload,
                                        status,
                                    );
                                }
                                // A refused frame reaches the node in its place
                                // among the messages (maintainer ruling
                                // 2026-12-21: by default, no opt-in).
                                nros_node::SafetyEvent::Refused { fault, refused } => {
                                    dispatch_refusal_into_cell(
                                        cell_s.view(),
                                        &cb_s,
                                        &crate::node::Refusal::new(&topic_s, fault, refused),
                                    );
                                }
                            },
                        )
                        .map_err(decl_err_from_node)?;
                    return arm_qos_deadline(executor, node, entity_name, handle, &self.cell);
                }
                // `DeclaredSubscriptionShape::BufferedRaw` — the only shape
                // left, named so the gate can see that this arm handles it.
                //
                // Issue 0306 — same as the publisher branch: honour the
                // node's declared profile instead of defaulting it.
                let handle = executor
                    .node_mut(node)
                    // Issue 2208 -- with the type's bound the declaration
                    // recorded, so the backend gets the same `rx_buffer_hint`
                    // the typed executor path gives it.
                    .create_generic_subscription_with_qos_and_rx_hint(
                        entity_name,
                        metadata.type_name,
                        metadata.type_hash,
                        metadata.qos,
                        metadata.rx_bound,
                        move |payload: &[u8]| {
                            dispatch_into_cell(cell.view(), &cb_id_owned, payload);
                        },
                    )
                    .map_err(decl_err_from_node)?;
                arm_qos_deadline(executor, node, entity_name, handle, &self.cell)
            }),
            EntityKind::Timer => out_of_line(|| {
                let cb_id = metadata
                    .callback_id
                    .as_ref()
                    .ok_or(NodeDeclError::Runtime)?;
                let cb_id_owned = id_str(cb_id.as_str())?;
                // Issue 0505 — prefer the microsecond field; fall back to
                // the millisecond one only for metadata that predates it.
                let period = match metadata.period_us {
                    Some(us) => nros_node::TimerDuration::from_micros(us),
                    None => nros_node::TimerDuration::from_millis(
                        metadata.period_ms.ok_or(NodeDeclError::Runtime)?,
                    ),
                };
                let cell = self.cell.clone();
                // phase-430 W4 — ONE registrar for both spellings. A timer
                // declared with no clock carries `TimerClockSource::Steady`,
                // which is the arena entry `register_timer` built anyway (same
                // fields, same seed), so the wall case is unchanged and a `Ros`
                // one now reaches the executor at all. Before W4 this site
                // called `register_timer` unconditionally and the declarative
                // surface could not express a clock, which is why a
                // `nros::main!` component had no way to own a ROS-time timer.
                //
                // Issue 2038 — and ONE registrar for the call info and the
                // autostart flag too: `register_timer_with_info` is the entry
                // `register_timer_on_clock` builds (same arena entry, same
                // seed) with the dispatcher's `TimerCallInfo` handed to the
                // closure and rcl's `autostart` honoured, the call
                // `Node::create_timer_with_info` makes. The info reaches the
                // component as `CallbackCtx::timer_info`.
                let autostart = metadata.timer_autostart;
                let handle = executor
                    .register_timer_with_info(
                        period,
                        metadata.timer_clock,
                        autostart,
                        move |info: &nros_node::TimerCallInfo| {
                            dispatch_timer_into_cell(cell.view(), &cb_id_owned, info);
                        },
                    )
                    .map_err(decl_err_from_node)?;
                // Issue 2075 — file the handle so a context can reset or
                // cancel it by id. A full table leaves the timer running and
                // uncontrollable (`UnknownTimer` names the bound when it is
                // asked for); a key collision is a loud registration error.
                self.cell
                    .view()
                    .push_timer(timer_key(metadata.id.as_str()), handle)
                    .map_err(|()| NodeDeclError::Metadata(NodeMetadataError::DuplicateId))?;
                Ok(())
            }),
            // Phase 212.M-F.23 — service / action client + server dispatch on
            // the single-node runtime. The executor-level `register_*_on`
            // calls add an arena dispatch entry, so inbound requests / goals
            // are serviced inside `spin_once`; the leaked `*Ctx` trampoline
            // contexts bridge back into the component's `on_callback`. Client
            // handles are stashed in the cell for the tick-side dispatch
            // (`RuntimeClientDispatch` / `RuntimeActions` in `run_ticks`).
            EntityKind::ServiceServer => out_of_line(|| {
                let cb_id = metadata
                    .callback_id
                    .as_ref()
                    .ok_or(NodeDeclError::Runtime)?;
                let ctx = self
                    .cell
                    .view()
                    .place_service_ctx(ServiceServerCtx {
                        cell: self.cell.clone(),
                        callback_id: id_str(cb_id.as_str())?,
                    })
                    .map_err(|_| cell_full("service servers"))?;
                let hid = executor
                    .register_service_raw_sized_on::<1024, 1024>(
                        node,
                        entity_name,
                        metadata.type_name,
                        metadata.type_hash,
                        crate::QoSProfile::services_default(),
                        service_server_trampoline,
                        ctx,
                    )
                    .map_err(decl_err_from_node)?;
                // So a refused call can name the server's node.
                executor.set_entry_owner(hid, node);
                Ok(())
            }),
            EntityKind::ServiceClient => out_of_line(|| {
                // The contract's `cli.<e>.timeout` for THIS node's client.
                let timeout = nros_node::declared_inventory::declared_client_timeout(
                    &node_name,
                    &node_ns,
                    metadata.type_name,
                    entity_name,
                    |written| {
                        nros_node::names::resolve_name_layered(
                            written,
                            &node_name,
                            &node_ns,
                            self.remaps.iter(),
                            nros_node::ros_args::argv_fallback(&*executor, &node_name, &node_ns),
                        )
                        .map_err(|_| ())
                    },
                );
                // A bound `callback_id`
                // (`create_service_client_with_callback_for_name`) routes the
                // reply into `on_callback`. Without one the client is for the
                // blocking `call`, which takes its reply itself.
                let reply = match metadata.callback_id.as_ref() {
                    Some(cb) => Some(
                        self.cell
                            .view()
                            .place_service_client_ctx(ServiceClientCtx {
                                cell: self.cell.clone(),
                                callback_id: id_str(cb.as_str())?,
                                in_flight: core::cell::Cell::new(None),
                                request: core::cell::Cell::new((core::ptr::null_mut(), 0)),
                                queued: core::cell::Cell::new(0),
                            })
                            .map_err(|_| cell_full("service clients"))?,
                    ),
                    None => None,
                };
                // #7437 -- the reply buffer at the image's derived receive size,
                // the size `service_client_entry_mut` reads the entry at (a
                // literal 1024 here disagreed with it whenever the descriptor
                // stated another). A client with a reply callback also holds a
                // request buffer of the same size, for a request queued in a
                // callback.
                const RX: usize = nros_node::config::DEFAULT_RX_BUF_SIZE;
                let request_bytes = if reply.is_some() { RX } else { 0 };
                let (hid, request) = executor
                    .register_service_client_raw_with_request_buffer_on::<RX>(
                        node,
                        entity_name,
                        metadata.type_name,
                        metadata.type_hash,
                        crate::QoSProfile::services_default(),
                        reply.map(|_| service_reply_trampoline as _),
                        reply.map_or(core::ptr::null_mut(), |c| c.cast()),
                        request_bytes,
                    )
                    .map_err(decl_err_from_node)?;
                if let Some(ctx) = reply {
                    // SAFETY: placed in this cell's slab just above; only its
                    // `Cell`s change.
                    unsafe { &*ctx }.request.set((request, request_bytes));
                }
                executor.set_entry_owner(hid, node);
                self.cell
                    .view()
                    .push_service_client(ServiceClientSlot {
                        id: id_str(metadata.id.as_str())?,
                        handle: hid,
                        timeout,
                        no_timeout_said: core::cell::Cell::new(false),
                        reply,
                    })
                    .map_err(|_| cell_full("service clients"))?;
                Ok(())
            }),
            // GitHub #7708 -- both action arms exist only where the image can
            // declare an action (`cfg(nros_actions)`, from the sizing
            // descriptor): this match is reached through a dyn vtable, so an
            // arm here keeps the whole action runtime linked.
            #[cfg(nros_actions)]
            EntityKind::ActionServer => out_of_line(|| {
                let goal_cb = metadata
                    .callback_id
                    .as_ref()
                    .ok_or(NodeDeclError::Runtime)?;
                let cancel_cb = metadata
                    .action_cancel_callback_id
                    .as_ref()
                    .ok_or(NodeDeclError::Runtime)?;
                let accepted_cb = metadata
                    .action_accepted_callback_id
                    .as_ref()
                    .map(|c| id_str(c.as_str()))
                    .transpose()?;
                let ctx = self
                    .cell
                    .view()
                    .place_action_server_ctx(ActionServerCtx {
                        cell: self.cell.clone(),
                        goal_callback_id: id_str(goal_cb.as_str())?,
                        cancel_callback_id: id_str(cancel_cb.as_str())?,
                        accepted_callback_id: accepted_cb,
                    })
                    .map_err(|_| cell_full("action servers"))?;
                let handle = executor
                    .register_action_server_raw_sized::<1024, 1024, 1024, 4>(
                        crate::internals::RawActionServerSpec {
                            node_id: Some(node),
                            action_name: entity_name,
                            type_name: metadata.type_name,
                            type_hash: metadata.type_hash,
                            hashes: metadata.action_hashes.ok_or(NodeDeclError::Runtime)?,
                            qos: crate::QoSProfile::services_default(),
                            goal_callback: action_goal_trampoline,
                            cancel_callback: action_cancel_trampoline,
                            accepted_callback: Some(action_accepted_trampoline),
                            default_response: metadata
                                .action_default_response
                                .ok_or(NodeDeclError::Runtime)?
                                .0,
                            context: ctx,
                        },
                    )
                    .map_err(decl_err_from_node)?;
                self.cell
                    .view()
                    .push_action_server(id_str(metadata.id.as_str())?, handle)
                    .map_err(|_| cell_full("action servers"))?;
                Ok(())
            }),
            #[cfg(nros_actions)]
            EntityKind::ActionClient => out_of_line(|| {
                // A bound `callback_id` (set by
                // `create_action_client_with_callbacks_for_name`) delivers the
                // terminal goal result to the component via `on_callback`; the
                // optional `action_accepted_callback_id` slot carries the
                // feedback callback (reused — unused on a client). The executor
                // auto-drives accept → feedback → result during spin and invokes
                // these trampolines. No callbacks → send-goal only.
                let (result_callback, feedback_callback, ctx) = match metadata.callback_id.as_ref()
                {
                    Some(result_cb) => {
                        let feedback_cb = metadata
                            .action_accepted_callback_id
                            .as_ref()
                            .map(|c| id_str(c.as_str()))
                            .transpose()?;
                        let ctx = self
                            .cell
                            .view()
                            .place_action_client_ctx(ActionClientCtx {
                                cell: self.cell.clone(),
                                result_callback_id: id_str(result_cb.as_str())?,
                                feedback_callback_id: feedback_cb.clone(),
                            })
                            .map_err(|_| cell_full("action clients"))?;
                        let fb = feedback_cb.map(|_| action_feedback_trampoline as _);
                        (Some(action_result_trampoline as _), fb, ctx)
                    }
                    None => (None, None, core::ptr::null_mut()),
                };
                let handle = executor
                    .register_action_client_raw_sized::<1024, 1024, 1024>(
                        crate::internals::RawActionClientSpec {
                            node_id: Some(node),
                            action_name: entity_name,
                            type_name: metadata.type_name,
                            type_hash: metadata.type_hash,
                            hashes: metadata.action_hashes.ok_or(NodeDeclError::Runtime)?,
                            goal_response_callback: None,
                            feedback_callback,
                            result_callback,
                            cancel_response_callback: None,
                            // GitHub #7821 -- the executor asks for the
                            // result when the goal is ACCEPTED, never at send
                            // time; see `send_goal_raw` below.
                            request_result_on_accept: result_callback.is_some(),
                            context: ctx,
                        },
                    )
                    .map_err(decl_err_from_node)?;
                self.cell
                    .view()
                    .push_action_client(id_str(metadata.id.as_str())?, handle.entry_index())
                    .map_err(|_| cell_full("action clients"))?;
                Ok(())
            }),
            #[cfg(not(nros_actions))]
            EntityKind::ActionServer | EntityKind::ActionClient => {
                Err(NodeDeclError::ActionsNotBuilt)
            }
            EntityKind::Parameter => out_of_line(|| {
                // Issue 2360 -- ONE value, filled in place. A `ParameterValue`
                // is as large as its largest variant (~8 KiB at the default
                // capacities). Built by value, every arm of the conversion and
                // the `unwrap_or` fallback kept its own copy in this frame:
                // 24,960 B of main stack on thumbv7m for one declared
                // parameter.
                //
                // Issue 2968 -- and now none at all: the default is written
                // straight into its store slot
                // (`declare_parameter_on_with`), and every question asked
                // before that (the contract check, the launch seed) needs only
                // its TYPE. The ONE value this arm held was 8.3-16.9 KB of
                // frame across the FreeRTOS, bare-metal and Zephyr images.
                #[cfg(any(feature = "param-store", feature = "metadata-mode"))]
                let default = metadata.parameter_default.as_ref();
                // Issue 1419 — the declaration as the code made it, BEFORE the
                // store answers and whether or not `param-services` gives this
                // image a store at all: the census describes the code.
                //
                // Issue 2968 -- the record needs a whole `ParameterValue`,
                // built here only under `metadata-mode`, a host build; no
                // embedded image carries this local.
                #[cfg(feature = "metadata-mode")]
                {
                    let mut value = nros_params::ParameterValue::NotSet;
                    param_default_into(default, &mut value);
                    crate::census_hooks::on_param_declare(metadata.source_name.as_str(), &value);
                }
                // Phase 212.M-F.23 Wave 2 — declarative parameter dispatch on
                // the single-node runtime. The first declared parameter lazily
                // stands up the 6 ROS 2 parameter services for this executor's
                // node; `spin_once` drives those service servers thereafter
                // (`#[cfg(param-services)]` block at spin.rs). The declared
                // source default seeds the value. With `param-services` off the
                // arm is a no-op (entity declared, no RMW handle) — byte-
                // identical to the pre-Wave-2 behavior.
                #[cfg(feature = "param-store")]
                {
                    // Issue 1897 -- a store-only build has no services to
                    // stand up; it builds the store and serves nothing.
                    if executor.params().is_none() {
                        #[cfg(feature = "param-services")]
                        executor
                            .register_parameter_services()
                            .map_err(decl_err_from_node)?;
                        #[cfg(not(feature = "param-services"))]
                        executor
                            .register_parameter_store()
                            .map_err(decl_err_from_node)?;
                    }
                    let name = metadata.source_name.as_str();
                    let declared_type = param_default_type(default);
                    // phase-446 W6 -- the code must declare what the node's
                    // contract declares: the store was sized from it (W4). A
                    // node whose contract has no `params:` is not checked.
                    if let Err(m) = executor.declared_params().check(
                        node_ns.as_str(),
                        node_name.as_str(),
                        name,
                        declared_type,
                    ) {
                        let passed = nros_params::declared::type_name(declared_type);
                        match m.declared {
                            // phase-446 W6
                            None => nros_log::log_error!(
                                nros_log::get_logger("nros"),
                                "node '{}': parameter '{}' is not declared in its contract \
                                 ({}, `params:`). The parameter store is sized from that \
                                 declaration; declare it there with its type, or stop \
                                 declaring it in the code.",
                                m.node,
                                name,
                                m.contract
                            ),
                            // phase-446 W6
                            Some(declared) => nros_log::log_error!(
                                nros_log::get_logger("nros"),
                                "node '{}': parameter '{}' is declared `{}` in its contract \
                                 ({}) but the code declares it as `{}`. Fix the contract or \
                                 the code so they state one type.",
                                m.node,
                                name,
                                nros_params::declared::type_name(declared),
                                m.contract,
                                passed
                            ),
                        }
                        return Err(NodeDeclError::Runtime);
                    }
                    // Same rule as `seed_launch_params`: already-declared is
                    // not a refusal (the launch seed may have declared it
                    // first); refused-and-absent is — and it gets its own
                    // variant, not the opaque `Runtime` (issue 1260). On THIS
                    // entity's node, not the executor's primary (issue 1272):
                    // a second node declaring a name the first also declares
                    // is its own parameter, not a duplicate.
                    // Issue 2969 -- a launch seed for this name is adopted by
                    // the one store rule every language shares: kept if it has
                    // the declared type, refused naming the cause if not.
                    match executor.adopt_launch_seed_on(node, name, declared_type, None) {
                        Some(Ok(())) => return Ok(()),
                        // Issue 3020 -- the parameter, both types and the fix.
                        Some(Err(nros_params::DeclarationError::LaunchValueTypeMismatch)) => {
                            if let Some(launch) = executor.get_parameter_on(node, name) {
                                nros_log::log_error!(
                                    nros_log::get_logger("nros"),
                                    "{}",
                                    nros_params::LaunchTypeMismatch {
                                        name,
                                        declared: declared_type,
                                        launch,
                                    }
                                );
                            }
                            return Err(NodeDeclError::ParameterRejected);
                        }
                        Some(Err(e)) => {
                            nros_log::log_error!(
                                nros_log::get_logger("nros"),
                                "parameter '{name}': {e}"
                            );
                            return Err(NodeDeclError::ParameterRejected);
                        }
                        None => {}
                    }
                    if !executor.declare_parameter_on_with(node, name, &mut |slot| {
                        param_default_into(default, slot)
                    }) && executor.get_parameter_on(node, name).is_none()
                    {
                        // GitHub #4018 -- capacity and knob, not only "refused".
                        executor.report_parameter_refused(node, name);
                        return Err(NodeDeclError::ParameterRejected);
                    }
                }
                Ok(())
            }),
        }
    }

    fn record_callback_effect(
        &mut self,
        _executor: &mut Executor<'static>,
        _callback_id: CallbackId<'_>,
        _kind: CallbackEffectKind,
        _entity_id: EntityId<'_>,
    ) -> NodeResult<()> {
        // Planner concern only — the live runtime doesn't need the
        // effect graph at spin time.
        Ok(())
    }

    fn extension_cell(&self) -> Option<&dyn crate::extension::ExtensionView> {
        Some(self.cell.view().extensions())
    }

    fn extension_dispatch_cell(&self) -> NodeResult<&'static dyn crate::extension::ExtensionView> {
        match &self.cell {
            CellHandle::Static(v) => Ok(v.extensions()),
            // A dispatcher is `Copy` and holds its cell by reference; an
            // `Arc`'d cell has no lifetime it could name, so the dynamic
            // runtime does not serve one.
            #[cfg(feature = "alloc")]
            CellHandle::Pooled(_) => {
                nros_log::log_error!(
                    nros_log::get_logger("nros"),
                    "a companion package's event source cannot dispatch into a component \
                     registered on the dynamic runtime (ExecutorNodeRuntime::register_node); \
                     install the component through nros::node! instead"
                );
                Err(NodeDeclError::Runtime)
            }
        }
    }

    fn declare_extension_entity(&mut self, _metadata: &mut EntityMetadata) -> NodeResult<()> {
        // The live runtime records nothing: the executor counts the callback
        // slot where the companion registers it (`register_device_on`), so a
        // row here would count it twice, and a `Timer` declaration through
        // `create_entity` would register a real timer.
        Ok(())
    }
}

/// Lower a source-recorded [`ParameterDefault`] into the executor-facing
/// [`nros_params::ParameterValue`] used to seed a declared parameter. Scalar
/// defaults carry their value directly; the array variants record only the
/// declared type (no element data at the source layer) so they seed as
/// `NotSet` — the parameter is still declared, just without a concrete array
/// default. A `Double` default is stored as a string at the metadata layer and
/// parsed here (unparseable → `0.0`).
/// Write a declared parameter's source default into `out`, in place.
///
/// Issue 2360. This used to return the value, and a `ParameterValue` is as
/// large as its largest variant (~8 KiB at the default capacities), so each
/// match arm and the string arm's `unwrap_or` fallback built a full-size copy
/// in the caller's frame. Writing through `out` keeps exactly one: the
/// caller's. A string longer than the store's string capacity is `NotSet`, as
/// before.
// Issue 2968 -- reached only through a store or the census.
#[cfg_attr(
    not(any(feature = "param-store", feature = "metadata-mode")),
    allow(dead_code)
)]
#[inline(never)]
fn param_default_into(
    default: Option<&crate::node_metadata::ParameterDefault>,
    out: &mut nros_params::ParameterValue,
) {
    use crate::node_metadata::ParameterDefault;
    use nros_params::ParameterValue;
    match default {
        None => *out = ParameterValue::NotSet,
        Some(ParameterDefault::Bool(b)) => *out = ParameterValue::Bool(*b),
        Some(ParameterDefault::Integer(i)) => *out = ParameterValue::Integer(*i),
        Some(ParameterDefault::Double(s)) => {
            *out = ParameterValue::Double(s.as_str().parse::<f64>().unwrap_or(0.0))
        }
        Some(ParameterDefault::String(s)) => {
            *out = ParameterValue::String(Default::default());
            let fits = match out {
                ParameterValue::String(dst) => dst.push_str(s.as_str()).is_ok(),
                _ => false,
            };
            if !fits {
                *out = ParameterValue::NotSet;
            }
        }
        Some(
            ParameterDefault::BoolArray
            | ParameterDefault::IntegerArray
            | ParameterDefault::DoubleArray
            | ParameterDefault::StringArray,
        ) => *out = ParameterValue::NotSet,
    }
}

/// The [`nros_params::ParameterType`] [`param_default_into`] writes for
/// `default`, without building the ~8 KiB value -- issue 2968. Every question
/// the declarative runtime asks before the store write (the contract check,
/// the launch seed) needs only the type, and the value itself goes straight
/// into its slot. Must agree with `param_default_into` on every default,
/// including a string past the store's bound (`NotSet`); a test pins that.
#[cfg_attr(not(feature = "param-store"), allow(dead_code))]
fn param_default_type(
    default: Option<&crate::node_metadata::ParameterDefault>,
) -> nros_params::ParameterType {
    use crate::node_metadata::ParameterDefault;
    use nros_params::ParameterType;
    match default {
        Some(ParameterDefault::Bool(_)) => ParameterType::Bool,
        Some(ParameterDefault::Integer(_)) => ParameterType::Integer,
        Some(ParameterDefault::Double(_)) => ParameterType::Double,
        Some(ParameterDefault::String(s))
            if s.as_str().len() <= nros_params::MAX_STRING_VALUE_LEN =>
        {
            ParameterType::String
        }
        Some(
            ParameterDefault::String(_)
            | ParameterDefault::BoolArray
            | ParameterDefault::IntegerArray
            | ParameterDefault::DoubleArray
            | ParameterDefault::StringArray,
        )
        | None => ParameterType::NotSet,
    }
}

fn dispatch_into_cell(cell: &dyn CellView, cb_id: &str, payload: &[u8]) {
    cell.note_dispatch(!payload.is_empty());
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new(payload, &resolver);
    // W4c — let the callback read `ctx.parameter::<T>(name)` from the executor's store
    // (threaded onto the cell by `apply_param_services`; `None` until then).
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    // If the slot is already borrowed (a re-entrant publish from a
    // tick hook on the same cell, etc.) the view drops this dispatch. In
    // practice the borrow succeeds because subscription / timer
    // callbacks run sequentially under the single-threaded executor.
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx));
}

// Issue 2349.
/// Dispatch a subscription message into the component's `on_callback` with
/// the message's metadata attached, read as `CallbackCtx::message_info()`.
/// The metadata twin of [`dispatch_into_cell`].
fn dispatch_into_cell_with_info(
    cell: &dyn CellView,
    cb_id: &str,
    payload: &[u8],
    info: Option<&nros_core::MessageInfo>,
) {
    cell.note_dispatch(!payload.is_empty());
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new(payload, &resolver);
    // `None` from a backend that reports no metadata: the callback then reads
    // `message_info()` as `None`, which is what that backend can say.
    if let Some(info) = info {
        ctx.set_message_info(info);
    }
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx));
}

/// Issue 2038 — dispatch a declared timer's activation into the component's
/// `on_callback`, with its call info readable as `CallbackCtx::timer_info`.
/// The timer twin of [`dispatch_into_cell`] (a timer has no payload).
fn dispatch_timer_into_cell(cell: &dyn CellView, cb_id: &str, info: &nros_node::TimerCallInfo) {
    cell.note_dispatch(false);
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new(&[], &resolver);
    ctx.set_timer_info(*info);
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx));
}

/// Dispatch a companion package's result into the component's `on_callback`
/// under `cb_id`, with `payload` readable through the extension seam. Unlike
/// the other dispatches it says what happened: whether the callback read the
/// payload, and whether it ran at all (a re-entrant dispatch on a busy slot
/// does not).
fn dispatch_extension_into_cell(
    cell: &dyn CellView,
    cb_id: &str,
    payload: crate::extension::Payload,
) -> crate::extension::Dispatched {
    use crate::extension::Dispatched;
    cell.note_dispatch(false);
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new(&[], &resolver);
    ctx.set_extension_payload(payload);
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    if !cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx)) {
        Dispatched::SlotBusy
    } else if ctx.extension_payload_read() {
        Dispatched::Read
    } else {
        Dispatched::Unread
    }
}

// GitHub #7573.
/// Dispatch a missed requested deadline into the component's `on_callback`:
/// the reaction callback the contract names, with no message, the count read
/// as `CallbackCtx::deadline_missed()`.
fn dispatch_deadline_into_cell(cell: &dyn CellView, cb_id: &str, status: nros_rmw::CountStatus) {
    cell.note_dispatch(false);
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new(&[], &resolver);
    ctx.set_deadline_missed(status);
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx));
}

// GitHub #7573.
/// Keep the requested deadline the image's contract states for the
/// subscription `sub` of `node` on `topic`, if it states one
/// ([`nros_node::qos_deadline`]): the executor runs the row's reaction
/// callback on the node when the subscription stays silent for a deadline.
fn arm_qos_deadline(
    executor: &mut Executor<'static>,
    node: nros_node::executor::NodeId,
    topic: &str,
    sub: nros_node::HandleId,
    cell: &CellHandle,
) -> NodeResult<()> {
    let Some(row) = executor.qos_deadline_row_for(node, topic) else {
        return Ok(());
    };
    let reaction = row.reaction;
    let cell = cell.clone();
    executor
        .register_subscription_deadline(
            sub,
            core::time::Duration::from_micros(row.deadline_us),
            move |status| dispatch_deadline_into_cell(cell.view(), reaction, status),
        )
        .map_err(decl_err_from_node)?;
    Ok(())
}

/// Phase 250 (Wave 2b) — dispatch a `.safety()` subscription message into the
/// component's `on_callback` with its E2E [`IntegrityStatus`] attached, read via
/// `CallbackCtx::integrity()`. The integrity-aware twin of [`dispatch_into_cell`].
#[cfg(feature = "safety-e2e")]
fn dispatch_into_cell_with_integrity(
    cell: &dyn CellView,
    cb_id: &str,
    payload: &[u8],
    status: &nros_node::IntegrityStatus,
) {
    cell.note_dispatch(!payload.is_empty());
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new_with_integrity(payload, &resolver, status);
    // W4c — param store for a `.safety()` subscription callback too.
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx));
}

/// GitHub #7383 -- dispatch a frame a protected subscription refused into the
/// component's `on_callback`: no message, the refusal read via
/// `CallbackCtx::refusal()`.
#[cfg(feature = "safety-e2e")]
fn dispatch_refusal_into_cell(
    cell: &dyn CellView,
    cb_id: &str,
    refusal: &crate::node::Refusal<'_>,
) {
    cell.note_dispatch(false);
    let resolver = CellResolver { cell };
    let mut ctx = CallbackCtx::new_with_refusal(&resolver, refusal);
    #[cfg(feature = "param-store")]
    ctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut ctx));
}

// =============================================================================
// Phase 212.M-F.23 — service / action SERVER trampolines + tick-side client /
// action dispatch.
//
// The executor's raw service/action-server registration takes C-ABI fn
// pointers, so the runtime leaks a `*Ctx` (lives for the runtime's lifetime,
// like the executor) holding the owning `ComponentCell` + the declared
// callback ids. Each trampoline rebuilds a `CallbackCtx` and routes into the
// component's `on_callback`, exactly as the orchestration codegen's
// svc_tramp_* / goal_tramp_* do for the Entry path.
// =============================================================================

/// Leaked context for a service-server arena callback.
struct ServiceServerCtx {
    cell: CellHandle,
    callback_id: IdStr,
}

/// One declared service client, as the tick reaches it.
struct ServiceClientSlot {
    id: IdStr,
    handle: crate::HandleId,
    /// The contract's `cli.<e>.timeout`, when it states one.
    timeout: Option<Duration>,
    /// A call has logged that the contract declares no timeout.
    no_timeout_said: core::cell::Cell<bool>,
    /// The reply callback's context, in the owning cell's slab. `None` for a
    /// client declared without one.
    reply: Option<*mut ServiceClientCtx>,
}

impl ServiceClientSlot {
    /// The reply callback's context. It lives in the cell that holds `self`,
    /// and only its `Cell` ever changes, so a shared reference is sound.
    fn reply_ctx(&self) -> Option<&ServiceClientCtx> {
        // SAFETY: placed at registration, never moved, dropped with the cell.
        self.reply.map(|c| unsafe { &*c })
    }
}

/// A request sent with `send_request`, until its callback has run.
#[derive(Clone, Copy)]
struct InFlight {
    /// When the declared timeout passes, on [`crate::time::now`]'s clock.
    deadline: Option<Duration>,
}

/// Leaked context for a service client's reply callback.
struct ServiceClientCtx {
    cell: CellHandle,
    callback_id: IdStr,
    in_flight: core::cell::Cell<Option<InFlight>>,
    /// #7437 -- the request buffer the executor arena holds for this client,
    /// past its entry: `(address, capacity)`. Set once the entry exists.
    request: core::cell::Cell<(*mut u8, usize)>,
    /// #7437 -- the length of the request a callback queued, still to be sent;
    /// 0 when none is.
    queued: core::cell::Cell<usize>,
}

impl ServiceClientCtx {
    /// A request is queued or waits for its reply.
    fn busy(&self) -> bool {
        self.queued.get() != 0 || self.in_flight.get().is_some()
    }
}

/// Leaked context for an action-server arena callback (goal + cancel + the
/// optional accepted hook all share one).
#[cfg_attr(not(nros_actions), allow(dead_code))]
struct ActionServerCtx {
    cell: CellHandle,
    goal_callback_id: IdStr,
    cancel_callback_id: IdStr,
    accepted_callback_id: Option<IdStr>,
}

/// Leaked context for an action-CLIENT result + feedback callbacks.
#[cfg_attr(not(nros_actions), allow(dead_code))]
struct ActionClientCtx {
    cell: CellHandle,
    result_callback_id: IdStr,
    feedback_callback_id: Option<IdStr>,
}

/// Run a service client's reply callback, once, and end its call: with the
/// reply, or with why none came. Nothing runs, and the call stays in flight,
/// when the component is in the middle of a callback or tick of its own.
fn dispatch_reply(cctx: &ServiceClientCtx, reply: Result<&[u8], crate::node::NoReply>) {
    let cell = cctx.cell.view();
    let resolver = CellResolver { cell };
    let mut cb = CallbackCtx::new(reply.unwrap_or(&[]), &resolver);
    if let Err(why) = reply {
        cb.mark_no_reply(why);
    }
    #[cfg(feature = "param-store")]
    cb.set_param_server(cell.view_param_server(), cell.view_param_node());
    cell.try_with_slot_mut(&mut |slot| {
        cctx.in_flight.set(None);
        cell.note_dispatch(reply.is_ok());
        slot.dispatch(&cctx.callback_id, &mut cb);
    });
}

/// Service-client reply callback: the executor took the reply to the call in
/// flight during spin; route it into the component's `on_callback`.
unsafe extern "C" fn service_reply_trampoline(
    reply: *const u8,
    reply_len: usize,
    ctx: *mut core::ffi::c_void,
) {
    let cctx = unsafe { &*(ctx as *const ServiceClientCtx) };
    let reply = unsafe { core::slice::from_raw_parts(reply, reply_len) };
    // The component is never busy here: `call_raw` holds its own component's
    // replies back while it spins.
    dispatch_reply(cctx, Ok(reply));
}

/// End the calls of this component that will get no reply: those past their
/// declared timeout, and those without one that the backend gave up. Runs
/// before each tick, between callbacks. The request's ids are forgotten first,
/// so a reply that still comes is dropped.
fn expire_calls(
    cell: &dyn CellView,
    clients: &[ServiceClientSlot],
    exec_ptr: *mut Executor<'static>,
) {
    for client in clients {
        let Some(cctx) = client.reply_ctx() else {
            continue;
        };
        let Some(call) = cctx.in_flight.get() else {
            continue;
        };
        // Asked before anything is forgotten: a nested spin reaches this while
        // the component's own tick runs, and the call must outlive that.
        let mut free = false;
        cell.try_with_slot_mut(&mut |_| free = true);
        if !free {
            return;
        }
        {
            // SAFETY: as `apply_timer_ops`; the reference ends with the block.
            let executor = unsafe { &mut *exec_ptr };
            let Some(slot) = executor.resolve_handle(client.handle) else {
                continue;
            };
            // SAFETY: a handle this runtime registered as a service client.
            let Some(entry) = (unsafe { executor.service_client_entry_mut(slot) }) else {
                continue;
            };
            let over = match call.deadline {
                Some(at) => crate::time::now() >= at,
                // The executor clears `pending` when the backend reports that
                // the request failed.
                None => !entry.pending,
            };
            if !over {
                continue;
            }
            entry.pending = false;
            entry.sequences.clear();
            executor.set_service_call_deadline(slot, None);
        }
        dispatch_reply(cctx, Err(crate::node::NoReply::TimedOut));
    }
}

/// Action-client result callback: the executor's spin auto-drives the goal to
/// completion and hands the terminal result CDR here; route it into the
/// component's `on_callback` (read with `CallbackCtx::message`).
#[cfg_attr(not(nros_actions), allow(dead_code))]
unsafe extern "C" fn action_result_trampoline(
    _goal_id: *const GoalUuid,
    status: GoalStatusCode,
    result_data: *const u8,
    result_len: usize,
    ctx: *mut core::ffi::c_void,
) {
    // GitHub #7821 -- a server's UNKNOWN reply says it has no such goal, and
    // its result is the type's default, not one any goal produced. It is not
    // a result, so the component is not told it got one; a client that
    // resends on silence then resends. This also hides a result the server
    // reclaimed before it was asked for: that goal now gets no result at all,
    // never an empty one passed off as its answer.
    //
    // UNKNOWN with NO payload is not a reply but the executor reporting that
    // the server REJECTED the goal (`request_result_on_accept`); it is
    // delivered, with no result, so the component learns it will get none.
    if status == GoalStatusCode::Unknown && result_len != 0 {
        return;
    }
    let actx = unsafe { &*(ctx as *const ActionClientCtx) };
    let result_slice = unsafe { core::slice::from_raw_parts(result_data, result_len) };
    // GitHub #6840 -- the reply is a whole `GetResult_Response`.
    let cell = actx.cell.view();
    cell.note_dispatch(!result_slice.is_empty());
    let resolver = CellResolver { cell };
    let mut cctx = CallbackCtx::new(result_slice, &resolver);
    cctx.mark_action_result(status);
    #[cfg(feature = "param-store")]
    cctx.set_param_server(cell.view_param_server(), cell.view_param_node());
    let cb_id: &str = &actx.result_callback_id;
    cell.try_with_slot_mut(&mut |slot| slot.dispatch(cb_id, &mut cctx));
}

/// Action-client feedback callback: route each feedback CDR into the
/// component's `on_callback` under the bound feedback callback id.
#[cfg_attr(not(nros_actions), allow(dead_code))]
unsafe extern "C" fn action_feedback_trampoline(
    _goal_id: *const GoalUuid,
    feedback_data: *const u8,
    feedback_len: usize,
    ctx: *mut core::ffi::c_void,
) {
    let actx = unsafe { &*(ctx as *const ActionClientCtx) };
    let Some(cb_id) = actx.feedback_callback_id.as_ref() else {
        return;
    };
    let feedback_slice = unsafe { core::slice::from_raw_parts(feedback_data, feedback_len) };
    dispatch_into_cell(actx.cell.view(), cb_id, feedback_slice);
}

/// Service-server request callback: deserialize-side runs in the component's
/// `on_callback` via `CallbackCtx::with_reply`; the executor sends the reply
/// from the bytes written into `resp`.
unsafe extern "C" fn service_server_trampoline(
    req: *const u8,
    req_len: usize,
    resp: *mut u8,
    resp_cap: usize,
    resp_len: *mut usize,
    ctx: *mut core::ffi::c_void,
) -> bool {
    let sctx = unsafe { &*(ctx as *const ServiceServerCtx) };
    let req_slice = unsafe { core::slice::from_raw_parts(req, req_len) };
    let resp_slice = unsafe { core::slice::from_raw_parts_mut(resp, resp_cap) };
    let mut written = 0usize;
    let view = sctx.cell.view();
    let resolver = CellResolver { cell: view };
    let mut cb = CallbackCtx::with_reply(req_slice, &resolver, resp_slice, &mut written);
    // W4c — service-server callback can read `ctx.parameter::<T>(name)` too.
    #[cfg(feature = "param-store")]
    cb.set_param_server(view.view_param_server(), view.view_param_node());
    view.try_with_slot_mut(&mut |slot| slot.dispatch(&sctx.callback_id, &mut cb));
    unsafe { *resp_len = written };
    true
}

/// Action-server goal callback → component `on_callback` with a goal decision.
#[cfg_attr(not(nros_actions), allow(dead_code))]
unsafe extern "C" fn action_goal_trampoline(
    _goal_id: *const GoalUuid,
    goal_data: *const u8,
    goal_len: usize,
    ctx: *mut core::ffi::c_void,
) -> crate::GoalResponse {
    let actx = unsafe { &*(ctx as *const ActionServerCtx) };
    let goal_slice = unsafe { core::slice::from_raw_parts(goal_data, goal_len) };
    let mut resp = crate::GoalResponse::Reject;
    let view = actx.cell.view();
    let resolver = CellResolver { cell: view };
    let mut cb = CallbackCtx::with_goal_decision(goal_slice, &resolver, &mut resp);
    // W4c — action goal callback can read `ctx.parameter::<T>(name)` too.
    #[cfg(feature = "param-store")]
    cb.set_param_server(view.view_param_server(), view.view_param_node());
    view.try_with_slot_mut(&mut |slot| slot.dispatch(&actx.goal_callback_id, &mut cb));
    resp
}

/// Action-server cancel callback → component `on_callback` with a cancel
/// decision. The cancel callback has no goal payload.
#[cfg_attr(not(nros_actions), allow(dead_code))]
unsafe extern "C" fn action_cancel_trampoline(
    _goal_id: *const GoalUuid,
    _status: GoalStatusCode,
    ctx: *mut core::ffi::c_void,
) -> crate::CancelResponse {
    let actx = unsafe { &*(ctx as *const ActionServerCtx) };
    let mut resp = crate::CancelResponse::Reject;
    let view = actx.cell.view();
    let resolver = CellResolver { cell: view };
    let mut cb = CallbackCtx::with_cancel_decision(&[], &resolver, &mut resp);
    // W4c — action cancel callback can read `ctx.parameter::<T>(name)` too.
    #[cfg(feature = "param-store")]
    cb.set_param_server(view.view_param_server(), view.view_param_node());
    view.try_with_slot_mut(&mut |slot| slot.dispatch(&actx.cancel_callback_id, &mut cb));
    resp
}

/// Action-server accepted hook → component `on_callback` (no decision, no
/// payload). No-op when the component didn't declare an accepted callback.
#[cfg_attr(not(nros_actions), allow(dead_code))]
unsafe extern "C" fn action_accepted_trampoline(
    _goal_id: *const GoalUuid,
    ctx: *mut core::ffi::c_void,
) {
    let actx = unsafe { &*(ctx as *const ActionServerCtx) };
    let Some(cb_id) = actx.accepted_callback_id.as_ref() else {
        return;
    };
    dispatch_into_cell(actx.cell.view(), cb_id, &[]);
}

/// phase-572 W2 -- the tick's graph queries. Holds the executor's raw
/// pointer and nothing else: each query reborrows `&mut Executor` for that one
/// call and runs the executor's own graph method inside it, the way
/// `RuntimeActions` and `RuntimeClientDispatch` do. No session pointer is
/// taken or kept, so nothing outlives the call (phase-573's ruling on this
/// path: the tick runs between callback dispatch, where the executor is free).
struct RuntimeGraph {
    executor: *mut Executor<'static>,
}

impl RuntimeGraph {
    /// The executor, for the length of the caller's one query.
    fn executor(&mut self) -> &mut Executor<'static> {
        // SAFETY: see the type's doc -- the tick driver hands a live executor
        // that nothing else references during the tick, and the borrow ends
        // with the query that asked for it.
        unsafe { &mut *self.executor }
    }
}

impl crate::node::GraphQuery for RuntimeGraph {
    fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_node_names(executor, visit)
    }
    fn get_node_names_with_enclaves(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_node_names_with_enclaves(executor, visit)
    }
    fn get_topic_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_topic_names_and_types(executor, visit)
    }
    fn get_service_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_service_names_and_types(executor, visit)
    }
    fn count_publishers(&mut self, topic_name: &str) -> Result<usize, crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::count_publishers(executor, topic_name)
    }
    fn count_subscriptions(&mut self, topic_name: &str) -> Result<usize, crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::count_subscriptions(executor, topic_name)
    }
    fn count_clients(&mut self, service_name: &str) -> Result<usize, crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::count_clients(executor, service_name)
    }
    fn count_services(&mut self, service_name: &str) -> Result<usize, crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::count_services(executor, service_name)
    }
    fn get_publisher_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_publisher_names_and_types_by_node(
            executor,
            node_name,
            node_namespace,
            visit,
        )
    }
    fn get_subscription_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_subscription_names_and_types_by_node(
            executor,
            node_name,
            node_namespace,
            visit,
        )
    }
    fn get_service_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_service_names_and_types_by_node(
            executor,
            node_name,
            node_namespace,
            visit,
        )
    }
    fn get_client_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_client_names_and_types_by_node(
            executor,
            node_name,
            node_namespace,
            visit,
        )
    }
    fn get_publishers_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_publishers_info_by_topic(executor, topic_name, visit)
    }
    fn get_subscriptions_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), crate::NodeError> {
        let executor = self.executor();
        crate::node::GraphQuery::get_subscriptions_info_by_topic(executor, topic_name, visit)
    }
}

/// Tick-side service/action CLIENT dispatch — the single-node runtime's own
/// (it mirrored the orchestration's ~~`GenClientDispatch`~~, since retired). Resolves the per-component client
/// handle arrays + a `*mut Executor<'static>` (the tick borrows `&components` while
/// needing `&mut executor`, so the executor is reached through a raw pointer,
/// reborrowed `&mut` per call; no aliasing — `executor` and `components` are
/// disjoint fields).
struct RuntimeClientDispatch<'a> {
    executor: *mut Executor<'static>,
    services: &'a [ServiceClientSlot],
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    actions: &'a [(IdStr, usize)],
}

impl<'a> RuntimeClientDispatch<'a> {
    /// Wait up to `wait` for the reply to the request just sent through `hid`.
    fn wait_for_reply(
        &mut self,
        hid: crate::HandleId,
        wait: Duration,
        response_buf: &mut [u8],
    ) -> NodeResult<usize> {
        // GitHub #6833 -- a spin here holds the executor's lock for the whole
        // wait, so on an executor that levels share the call waits with the
        // lock given up instead, and no callback of its own level runs.
        const SPIN: Duration = Duration::from_millis(10);
        const POLL: Duration = Duration::from_millis(1);
        let start = crate::time::now();
        let mut slices = Duration::ZERO;
        loop {
            let waited = crate::time::now().saturating_sub(start);
            // A platform with no clock counts the slices it asked for. Only
            // then: a spin returns early whenever a callback runs, so the
            // slices of a busy component add up faster than the time.
            if waited >= wait || (waited.is_zero() && slices >= wait) {
                break;
            }
            // SAFETY: a tick runs holding the lock once, and no reference to
            // the executor is live here.
            if unsafe { Executor::wait_in_pass(self.executor, POLL) } {
                slices += POLL;
            } else {
                let executor = unsafe { &mut *self.executor };
                let slice = SPIN.min(wait.saturating_sub(waited));
                executor.spin_once(slice);
                slices += slice;
            }
            let executor = unsafe { &mut *self.executor };
            let slot = executor.resolve_handle(hid).ok_or(NodeDeclError::Runtime)?;
            let entry =
                unsafe { executor.service_client_entry_mut(slot) }.ok_or(NodeDeclError::Runtime)?;
            match entry.take_reply(response_buf) {
                Ok(Some(len)) => return Ok(len),
                Ok(None) => continue,
                Err(_) => return Err(NodeDeclError::Runtime),
            }
        }
        // Timed out: forget the call, so its reply — if it still comes — is
        // dropped rather than returned by the next `call_raw` (issue 2009).
        let executor = unsafe { &mut *self.executor };
        if let Some(slot) = executor.resolve_handle(hid)
            && let Some(entry) = unsafe { executor.service_client_entry_mut(slot) }
        {
            entry.sequences.clear();
        }
        Err(NodeDeclError::Runtime)
    }

    fn service(&self, entity: &str) -> NodeResult<&'a ServiceClientSlot> {
        self.services
            .iter()
            .find(|c| c.id == entity)
            .ok_or(NodeDeclError::Runtime)
    }

    /// Whether this component's reply callbacks may run. Its tick is running,
    /// so a reply dispatched by a spin inside a blocking call would be dropped:
    /// held, the executor leaves it with the backend until the next spin.
    fn hold_replies(&mut self, hold: bool) {
        for client in self.services.iter().filter(|c| c.reply.is_some()) {
            let executor = unsafe { &mut *self.executor };
            if let Some(slot) = executor.resolve_handle(client.handle)
                && let Some(entry) = unsafe { executor.service_client_entry_mut(slot) }
            {
                entry.callback = (!hold).then_some(service_reply_trampoline as _);
            }
        }
    }

    #[cfg_attr(not(nros_actions), allow(dead_code))]
    fn action_entry(&self, entity: &str) -> NodeResult<usize> {
        self.actions
            .iter()
            .find(|(e, _)| e == entity)
            .map(|(_, i)| *i)
            .ok_or(NodeDeclError::Runtime)
    }
}

/// #7437 -- send `request_cdr` through `client` and start its call: what a
/// tick's `send_request_raw` and the flush of a request a callback queued both
/// do. The caller has checked that the client has a reply callback and no call.
fn start_call(
    client: &ServiceClientSlot,
    cctx: &ServiceClientCtx,
    request_cdr: &[u8],
    exec_ptr: *mut Executor<'static>,
) -> NodeResult<()> {
    use nros_rmw::ClientTrait;
    // The build warns about a client that states `call: async`; this is for
    // one whose contract does not say how it calls, or states nothing.
    if client.timeout.is_none() && !client.no_timeout_said.replace(true) {
        nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "nros: service client `{}` sends with no declared `timeout`: a request nobody \
             answers stays open until the RMW backend gives it up",
            client.id.as_str()
        );
    }
    // SAFETY: as `apply_timer_ops`; the reference ends with this function.
    let executor = unsafe { &mut *exec_ptr };
    let slot = executor
        .resolve_handle(client.handle)
        .ok_or(NodeDeclError::Runtime)?;
    let entry = unsafe { executor.service_client_entry_mut(slot) }.ok_or(NodeDeclError::Runtime)?;
    let seq = entry
        .handle
        .send_request_raw(request_cdr)
        .map_err(|_| NodeDeclError::Runtime)?;
    entry.record_send(seq, false);
    entry.pending = true;
    cctx.in_flight.set(Some(InFlight {
        deadline: client.timeout.map(|t| crate::time::now().saturating_add(t)),
    }));
    // #7437 -- the executor parks no later than the timeout, so the call
    // ends on time even when nothing else wakes this entry.
    executor.set_service_call_deadline(slot, client.timeout);
    Ok(())
}

/// #7437 -- send the requests this component's callbacks queued. Runs in
/// `tick_one_cell` with the timer ops, once the pass's callbacks have
/// returned. A send that fails runs the client's reply callback with
/// `send_failed()`, so a queued request always ends in that callback.
fn flush_requests(
    cell: &dyn CellView,
    clients: &[ServiceClientSlot],
    exec_ptr: *mut Executor<'static>,
) {
    for client in clients {
        let Some(cctx) = client.reply_ctx() else {
            continue;
        };
        let len = cctx.queued.get();
        if len == 0 {
            continue;
        }
        // As `expire_calls`: not while the component runs a callback or tick.
        let mut free = false;
        cell.try_with_slot_mut(&mut |_| free = true);
        if !free {
            return;
        }
        cctx.queued.set(0);
        let (buf, _) = cctx.request.get();
        // SAFETY: the `len` bytes `queue_request` copied into this client's
        // buffer; nothing writes it again until `queued` is set once more.
        let request = unsafe { core::slice::from_raw_parts(buf as *const u8, len) };
        if start_call(client, cctx, request, exec_ptr).is_err() {
            dispatch_reply(cctx, Err(crate::node::NoReply::SendFailed));
        }
    }
}

impl ClientDispatch for RuntimeClientDispatch<'_> {
    fn call_raw(
        &mut self,
        service_entity: &str,
        request_cdr: &[u8],
        response_buf: &mut [u8],
    ) -> NodeResult<usize> {
        use nros_rmw::ClientTrait;
        let client = self.service(service_entity)?;
        let hid = client.handle;
        // Sending here would forget the request that call waits on.
        if client.reply_ctx().is_some_and(ServiceClientCtx::busy) {
            return Err(NodeDeclError::Busy);
        }
        // Bounded wait: the client's declared timeout, or a default, so the
        // tick never waits without end.
        const DEFAULT_WAIT: Duration = Duration::from_secs(2);
        let wait = client.timeout.unwrap_or(DEFAULT_WAIT);
        if client.timeout.is_none() && !client.no_timeout_said.replace(true) {
            nros_log::log_info!(
                nros_log::get_logger("nros"),
                "nros: the call through service client `{}` waits up to {} ms for its reply: its \
                 contract declares no `timeout`",
                service_entity,
                DEFAULT_WAIT.as_millis() as u32
            );
        }
        {
            let executor = unsafe { &mut *self.executor };
            let slot = executor.resolve_handle(hid).ok_or(NodeDeclError::Runtime)?;
            if executor.refuses_call_to_own_level(slot) {
                return Err(NodeDeclError::ServerOnOwnLevel);
            }
            let entry =
                unsafe { executor.service_client_entry_mut(slot) }.ok_or(NodeDeclError::Runtime)?;
            let seq = entry
                .handle
                .send_request_raw(request_cdr)
                .map_err(|_| NodeDeclError::Runtime)?;
            // Issue 2009 — only the reply naming this request completes the
            // call; an earlier call's late reply is dropped.
            entry.record_send(seq, false);
        }
        self.hold_replies(true);
        let answer = self.wait_for_reply(hid, wait, response_buf);
        self.hold_replies(false);
        answer
    }

    fn send_request_raw(&mut self, service_entity: &str, request_cdr: &[u8]) -> NodeResult<()> {
        let client = self.service(service_entity)?;
        let cctx = client.reply_ctx().ok_or(NodeDeclError::NoReplyCallback)?;
        if cctx.busy() {
            return Err(NodeDeclError::Busy);
        }
        start_call(client, cctx, request_cdr, self.executor)
    }

    fn service_is_ready(&self, service_entity: &str) -> NodeResult<bool> {
        use nros_rmw::ClientTrait;
        let hid = self.service(service_entity)?.handle;
        let executor = unsafe { &mut *self.executor };
        let slot = executor.resolve_handle(hid).ok_or(NodeDeclError::Runtime)?;
        let entry =
            unsafe { executor.service_client_entry_mut(slot) }.ok_or(NodeDeclError::Runtime)?;
        // `Err` here is the backend's "cannot say" (XRCE has no discovery
        // channel); it is folded into the same `Runtime` the trait default
        // returns, so a caller has ONE branch for "did not get an answer".
        entry
            .handle
            .service_is_ready()
            .map_err(|_| NodeDeclError::Runtime)
    }

    #[cfg(not(nros_actions))]
    fn action_server_is_ready(&self, _action_entity: &str) -> NodeResult<bool> {
        Err(NodeDeclError::ActionsNotBuilt)
    }

    #[cfg(nros_actions)]
    fn action_server_is_ready(&self, action_entity: &str) -> NodeResult<bool> {
        let entry_index = self.action_entry(action_entity)?;
        let executor = unsafe { &mut *self.executor };
        let core = unsafe { executor.action_client_core_mut(entry_index) }
            .ok_or(NodeDeclError::Runtime)?;
        // As for `service_is_ready`: the backend's "cannot say" folds into the
        // trait default's `Runtime`, one branch for "no answer".
        core.server_readiness().map_err(|_| NodeDeclError::Runtime)
    }

    #[cfg(not(nros_actions))]
    fn send_goal_raw(&mut self, _action_entity: &str, _goal_cdr: &[u8]) -> NodeResult<GoalUuid> {
        Err(NodeDeclError::ActionsNotBuilt)
    }

    #[cfg(nros_actions)]
    fn send_goal_raw(&mut self, action_entity: &str, goal_cdr: &[u8]) -> NodeResult<GoalUuid> {
        let entry_index = self.action_entry(action_entity)?;
        let executor = unsafe { &mut *self.executor };
        let core = unsafe { executor.action_client_core_mut(entry_index) }
            .ok_or(NodeDeclError::Runtime)?;
        // GitHub #7821 -- the result is NOT requested here. The executor asks
        // for it when this goal's response says accepted (the entry was
        // registered with `request_result_on_accept`), as rclcpp does. Asked
        // here, at send time, a goal lost before it reached the server (XRCE's
        // Agent matches endpoints asynchronously, so a blind send can be
        // dropped) still had its `get_result` answered: a server answers an
        // unknown goal at once with status UNKNOWN and the default result,
        // and the component was handed an empty result for a goal that never
        // ran.
        core.send_goal_raw(goal_cdr).map_err(decl_err_from_node)
    }
}

/// Tick-side action-SERVER execution (it mirrored the retired
/// ~~`GenActionExec`~~). Lets a
/// component complete goals / publish feedback / enumerate active goals from
/// its `tick` via `TickCtx`.
struct RuntimeActions<'a> {
    executor: *mut Executor<'static>,
    handles: &'a [(IdStr, crate::internals::ActionServerRawHandle)],
}

impl RuntimeActions<'_> {
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    fn handle(&self, entity: &str) -> NodeResult<crate::internals::ActionServerRawHandle> {
        self.handles
            .iter()
            .find(|(e, _)| e == entity)
            .map(|(_, h)| *h)
            .ok_or(NodeDeclError::Runtime)
    }
}

#[cfg(nros_actions)]
impl ActionExecutor for RuntimeActions<'_> {
    fn complete_goal_raw(
        &mut self,
        action_entity: &str,
        goal_id: &GoalUuid,
        status: GoalStatusCode,
        result: &[u8],
    ) -> NodeResult<()> {
        let handle = self.handle(action_entity)?;
        let executor = unsafe { &mut *self.executor };
        // issue 0796 — a result too large for the server's RESULT_BUF is
        // reported rather than silently dropped.
        handle
            .complete_goal_raw(executor, goal_id, status, result)
            .map_err(|_| NodeDeclError::Runtime)
    }

    fn publish_feedback_raw(
        &mut self,
        action_entity: &str,
        goal_id: &GoalUuid,
        feedback: &[u8],
    ) -> NodeResult<()> {
        let handle = self.handle(action_entity)?;
        let executor = unsafe { &mut *self.executor };
        handle
            .publish_feedback_raw(executor, goal_id, feedback)
            .map_err(|_| NodeDeclError::Runtime)
    }

    fn for_each_active_goal(
        &self,
        action_entity: &str,
        visit: &mut dyn FnMut(&GoalUuid, GoalStatusCode),
    ) {
        if let Ok(handle) = self.handle(action_entity) {
            let executor = unsafe { &*self.executor };
            handle.for_each_active_goal(executor, |g| visit(&g.goal_id, g.status));
        }
    }
}

// GitHub #7708 -- with no action runtime linked, no action server is ever
// registered, so every lookup would fail anyway; answering here keeps the
// action server paths out of the image.
#[cfg(not(nros_actions))]
impl ActionExecutor for RuntimeActions<'_> {
    fn complete_goal_raw(
        &mut self,
        _action_entity: &str,
        _goal_id: &GoalUuid,
        _status: GoalStatusCode,
        _result: &[u8],
    ) -> NodeResult<()> {
        let _ = (self.executor, self.handles);
        Err(NodeDeclError::ActionsNotBuilt)
    }

    fn publish_feedback_raw(
        &mut self,
        _action_entity: &str,
        _goal_id: &GoalUuid,
        _feedback: &[u8],
    ) -> NodeResult<()> {
        Err(NodeDeclError::ActionsNotBuilt)
    }

    fn for_each_active_goal(
        &self,
        _action_entity: &str,
        _visit: &mut dyn FnMut(&GoalUuid, GoalStatusCode),
    ) {
    }
}

// Phase 258 (Track 2, w5) — the typed BSP fn-ptr aliases (~~`NodeRegisterFn`~~ /
// ~~`NodeInitFn`~~ / ~~`NodeDispatchFn`~~ / ~~`NodeTickFn`~~) are gone with the retired
// ~~`register_dispatch_slot`~~ / ~~`nros_run_components`~~ BSP-baker path. The
// macro-emitted `register(runtime)` wrapper now installs via the
// `install_node_typed` seam (Track 2 w4).

/// Phase 257 (W0-B) — register an [`ExecutableNode`] `C` against a **borrowed**
/// executor (the shared cffi `Executor` a foreign-language typed entry hands in via
/// its `nros::global_handle()` / `Node::executor_handle()`), returning the live
/// [`ComponentCell`].
///
/// Unlike [`ExecutorNodeRuntime::register_node`] this owns neither the executor nor a
/// components list: the executor's per-entity callbacks hold `CellHandle`s
/// clones (see [`ExecutorSink`]), so the cell stays alive for the executor's lifetime
/// via dispatch alone — the caller may drop the returned cell (pub/sub/timer nodes, the
/// W0-B target) or stash it to drive `tick` (service-client/action nodes; phase-257 D2).
/// The node self-creates its node (its `Node::NAME`) on the shared executor (phase-257
/// D7 Option C — Rust nodes in a foreign entry self-name, no entry-side qos-override).
/// Issue 0095 — preserve executor callback-table exhaustion through the
/// `NodeError → NodeDeclError` collapse so the register seam (and ultimately
/// the `nros::main!` entry) can name `NROS_EXECUTOR_MAX_CBS` instead of an
/// opaque `NodeRegister`. Every other `NodeError` stays `Runtime`.
fn decl_err_from_node(e: nros_node::NodeError) -> NodeDeclError {
    // Issue 0428 — `NodeDeclError::Runtime` collapses every non-`ExecutorFull`
    // cause into one opaque `NodeRegister("<pkg>")`, "four collapses away from the
    // cause" (node.rs). That is how a Cyclone descriptor/transport failure was
    // mis-diagnosed twice. Surface the real variant on the error path (rare — this
    // only runs when a declaration is already failing), so the register seam names
    // WHAT failed, not just WHERE.
    // issue 0589 — `nros_log`, not `std::eprintln!`: std stdio is fatal on Zephyr
    // native_sim, and this crate cannot gate on the platform. Routing it here
    // also means a `no_std` image gets the diagnostic, which the old
    // `cfg(feature = "std")` arm never delivered.
    if !matches!(e, nros_node::NodeError::ExecutorFull) {
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "node declaration failed — NodeError::{e:?}"
        );
    }
    // The same diagnostic through the `log` facade (every RTOS board bridges
    // it); without this the collapse left only an opaque `NodeRegister("<pkg>")`
    // on embedded — e.g. a static subscriber-pool exhaustion
    // (NROS_RMW_SUBSCRIBER_SLOTS) surfaced with no cause at all. phase-359 W10
    // stage B: this was `not(std)`, and `nros` has no `std` any more; on a host
    // with a `log` logger installed the line appears twice, on an error path
    // that only runs when a declaration is already failing.
    if !matches!(e, nros_node::NodeError::ExecutorFull) {
        log::error!("nros: node declaration failed — NodeError::{e:?}");
    }
    match e {
        nros_node::NodeError::ExecutorFull => NodeDeclError::ExecutorFull,
        _ => NodeDeclError::Runtime,
    }
}

fn register_node_borrowed<
    'p,
    C: ExecutableNode + 'static,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    executor: &mut Executor<'static>,
    params: crate::node::LaunchParams<'p>,
    node_identity: LaunchIdentity,
    remaps: crate::node::LaunchParams<'p>,
    qos_overrides: nros_rmw::QoSOverrideTable,
    slot_mu: &'static mut MaybeUninit<TypedSlot<C>>,
    cell_mu: &'static mut MaybeUninit<ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>>,
) -> NodeResult<&'static ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>>
where
    C::State: 'static,
{
    // W5-endgame step 2b (issue 0857) — the cell is PLACED into caller
    // storage (the per-class static's paired region, or the alloc
    // convenience's leaked box), never `Arc`'d: 0857 measured the Arc'd cell
    // at ~17.5 KiB of heap per component. Closures and leaked ctxs hold a
    // `CellHandle::Static` copy; the executor's drop trampoline runs the
    // cell's destructor in place.
    let cell: &'static ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS> =
        cell_mu.write(ComponentCell::new(place_slot::<C>(slot_mu)));
    let mut sink = ExecutorSink {
        cell: CellHandle::Static(cell),
        nodes: heapless::Vec::new(),
        // Phase 268 W1 — thread the per-component identity bake (RFC-0046).
        node_identity,
        // Phase 305 W3 (issue 0255) — thread the per-component remap bake.
        remaps,
        // Issue 0052 — thread the per-component QoS-override bake.
        qos_overrides,
        // issue 1272 -- the launch `<param>` initials, seeded on the node
        // `create_node` builds rather than on the executor's primary node.
        launch_params: params,
    };
    {
        let mut frame = crate::node::ComponentFrame::new(&mut sink);
        let mut context = NodeContext::new(C::NAME, &mut *executor, &mut frame);
        // Phase 264 W4a — seed the baked launch-param initials so `register()` can read
        // them via `NodeContext::param`.
        context.set_launch_params(params);
        C::register(&mut context)?;
    }
    // phase-426 W3 — see the sibling in `register_node`: the cell records the
    // node it created, so `ctx.parameter::<T>(name)` reads that node's slot.
    #[cfg(feature = "param-store")]
    if let Some(node) = sink.nodes.first() {
        cell.param_node.set(node.node_id.raw());
    }

    // Phase 258 (Track 2, 2a) — enroll the cell in the executor's component
    // tick registry so `install`'d nodes tick (closes phase-257 D2: poll-only
    // service-client/action nodes have no callbacks keeping the cell alive AND
    // never ran `tick`). The executor runs `tick` each `spin_once` and runs
    // the cell's destructor in place on `Executor::drop`. Harmless for
    // pub/sub/timer-only nodes — their tick body is a no-op. Registry-full
    // (`MAX_NODES`) proceeds without a tick slot; the placed cell then simply
    // lives (and leaks its component state's destructor) with its storage,
    // which a monotonic `take` never re-hands out.
    let raw = cell as *const ComponentCell<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>
        as *mut core::ffi::c_void;
    // SAFETY: `raw` is the freshly placed cell; the enrolled trampoline
    // monomorphizations match its exact type (borrow on tick, drop_in_place
    // on executor drop).
    let _ = unsafe {
        executor.enroll_component_with_shutdown(
            raw,
            component_tick_trampoline::<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
            component_drop_trampoline::<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
            C::HAS_TICK,
            Some(component_shutdown_trampoline::<PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>),
        )
    };

    // W4c — capture the executor's volatile param store on the cell so this node's
    // callbacks can read `ctx.parameter::<T>(name)`. Non-null only when `nros::main!`
    // emitted `apply_param_services` BEFORE this register call (`[param_services]`
    // declared); otherwise the store is absent and the field stays null.
    #[cfg(feature = "param-store")]
    if let Some(server) = executor.params() {
        cell.param_server.set(server as *const _);
    }

    Ok(cell)
}

/// Issue 1535 — the install seam's return code for a refused executor handle:
/// `-1` for null (unchanged), `-4` for an nros-cpp context that was not
/// unwrapped with `nros_cpp_executor_inner`.
fn install_handle_refusal_code(refusal: crate::executor_handle::HandleRefusal) -> i32 {
    match refusal {
        crate::executor_handle::HandleRefusal::Null => -1,
        crate::executor_handle::HandleRefusal::CppContext => -4,
    }
}

/// C-ABI typed component install. Recovers the shared `Executor`
/// from the handle a typed entry passes — a bare `*mut Executor<'static>`. A C/C++
/// entry's `rclcpp::global_handle()` is NOT one: it is an nros-cpp context, and
/// the entry unwraps it with `nros_cpp_executor_inner` first. Registers
/// `C` on it via `register_node_borrowed` (private helper). The component's `ComponentCell`
/// is PLACED in caller/leaked storage (W5-endgame step 2b) and dropped in place by the
/// executor on `Executor::drop`. Returns `0` on success, `-1` on a null handle or a
/// registration error, `-4` on an nros-cpp context that was not unwrapped.
///
/// This backs the `__nros_component_<pkg>_install(node, executor, self, ...)` symbol
/// `nros::node!()` emits — the uniform cross-language install seam.
///
/// # Safety
/// `executor` must be the live `*mut Executor<'static>` handle a typed entry passes (its
/// `nros::global_handle()` / a node's `executor_handle()`), valid for the call.
#[cfg(feature = "alloc")]
pub unsafe fn install_node_typed<C: ExecutableNode + 'static>(
    executor: *mut core::ffi::c_void,
) -> i32
where
    C::State: 'static,
{
    // SAFETY: forwarded per this fn's contract; no baked params.
    unsafe { install_node_typed_with_params::<C>(executor, &[]) }
}

/// W4a — same as [`install_node_typed`] but seeds the node's [`NodeContext`] with the
/// launch-baked `<param>` initial values, so a `register`/`init`-time `ctx.param(name)`
/// observes the compile-time launch value. `params` must outlive the call.
///
/// # Safety
/// `executor` must be the live `*mut Executor<'static>` handle a typed entry passes, valid for the call.
#[cfg(feature = "alloc")]
pub unsafe fn install_node_typed_with_params<C: ExecutableNode + 'static>(
    executor: *mut core::ffi::c_void,
    params: &[(&str, &str)],
) -> i32
where
    C::State: 'static,
{
    // SAFETY: forwarded per this fn's contract; no identity injection.
    unsafe { install_node_typed_with_node_identity::<C>(executor, params, None) }
}

/// Same as [`install_node_typed_with_params`] but also injects the
/// launch `<node name= namespace=>` identity so `ExecutorSink::create_node` uses it
/// instead of the `NodeOptions` default. `None` → backward-compatible
/// (NodeOptions stands). `nros::node!()` calls this variant to carry the identity from
/// `RuntimeCtx::node_identity` set by `nros::main!` per component. `params` and
/// `node_identity` strings must outlive the call (both are `'static` in the macro emit).
///
/// # Safety
/// `executor` must be the live `*mut Executor<'static>` handle a typed entry passes, valid for the call.
#[cfg(feature = "alloc")]
pub unsafe fn install_node_typed_with_node_identity<C: ExecutableNode + 'static>(
    executor: *mut core::ffi::c_void,
    params: &[(&str, &str)],
    node_identity: Option<(&'static str, &'static str)>,
) -> i32
where
    C::State: 'static,
{
    // SAFETY: forwarded per this fn's contract; no remap rules.
    unsafe { install_node_typed_with_launch::<C>(executor, params, node_identity, &[], &[]) }
}

/// Same as [`install_node_typed_with_node_identity`]
/// but also carries the launch `<remap from= to=/>` rules `nros::main!` baked for
/// this component (`RuntimeCtx::remaps`). `ExecutorSink::create_entity` applies
/// them (plus `~`/relative expansion) before any entity name reaches the wire.
/// All slices must outlive the call (`'static` promoted in the macro emit).
///
/// # Safety
/// `executor` must be the live `*mut Executor<'static>` handle a typed entry passes, valid for the call.
#[cfg(feature = "alloc")]
pub unsafe fn install_node_typed_with_launch<C: ExecutableNode + 'static>(
    executor: *mut core::ffi::c_void,
    params: &[(&str, &str)],
    node_identity: Option<(&'static str, &'static str)>,
    remaps: &[(&str, &str)],
    qos_overrides: &'static [nros_node::executor::node_record::QoSOverrideCode],
) -> i32
where
    C::State: 'static,
{
    // Issue 1535 — the ONE handle check: null, or an nros-cpp context a C/C++
    // entry forgot to unwrap, is refused before anything is written through it.
    let exec: &mut Executor<'static> = match unsafe {
        crate::executor_handle::executor_from_handle(executor, "install_node_typed")
    } {
        Ok(exec) => exec,
        Err(refusal) => return install_handle_refusal_code(refusal),
    };
    // phase-391 W5.3b — the alloc convenience: leak exactly-sized slot storage
    // per call, the same relationship `from_executor` has to `new_in`. The
    // macro-emitted entries call the `_in` twin with their per-class static
    // instead, so GENERATED images do not take this branch.
    let slot_mu: &'static mut MaybeUninit<TypedSlot<C>> =
        Box::leak(Box::new(MaybeUninit::uninit()));
    // W5-endgame step 2b — the cell leaks the same way; its destructor still
    // runs (executor drop trampoline, in place), only the bytes stay.
    let cell_mu: &'static mut MaybeUninit<ComponentCell> =
        Box::leak(Box::new(MaybeUninit::uninit()));
    match register_node_borrowed::<C, _, _, _, _, _, _, _>(
        exec,
        crate::node::LaunchParams::Pairs(params),
        LaunchIdentity::from(node_identity),
        crate::node::LaunchParams::Pairs(remaps),
        nros_rmw::QoSOverrideTable::from_codes(qos_overrides),
        slot_mu,
        cell_mu,
    ) {
        Ok(_cell) => 0,
        // Issue 0095 — distinct code for executor-table exhaustion so the macro
        // register seam can name `NROS_EXECUTOR_MAX_CBS` instead of an opaque
        // `NodeRegister`. Every other failure stays the generic `-1`.
        Err(NodeDeclError::ExecutorFull) => -2,
        Err(_) => -1,
    }
}

/// [`install_node_typed_with_launch`] over the CALLER's
/// per-class slot storage: the heap-free FFI install path. The `nros::node!`
/// macro emits one `static ComponentSlotStorage<C>` per expansion and calls
/// this twin; the C ABI trampoline above it keeps its `(ptr, ptr, ptr) -> i32`
/// shape, so nothing foreign changes.
///
/// Returns `-3` when the class's instance cap is exhausted — raise
/// `NROS_RUNTIME_MAX_CLASS_INSTANCES`. (Distinct from `-2`, the executor
/// callback-table Full.) Returns `-4` for an nros-cpp context handle that the
/// C/C++ caller did not unwrap with `nros_cpp_executor_inner`.
///
/// # Safety
/// `executor` must be null, an nros-cpp context (refused), or the live
/// `*mut Executor<'static>` handle a typed entry passes, valid for the call.
pub unsafe fn install_node_typed_with_launch_in<
    C: ExecutableNode + 'static,
    const N: usize,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    executor: *mut core::ffi::c_void,
    store: &'static ComponentSlotStorage<C, N, PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
    params: &[(&str, &str)],
    node_identity: Option<(&'static str, &'static str)>,
    remaps: &[(&str, &str)],
    qos_overrides: &'static [nros_node::executor::node_record::QoSOverrideCode],
) -> i32
where
    C::State: 'static,
{
    // SAFETY: forwarded per this fn's contract.
    unsafe {
        install_in_with_launch_params(
            executor,
            store,
            crate::node::LaunchParams::Pairs(params),
            LaunchIdentity::from(node_identity),
            crate::node::LaunchParams::Pairs(remaps),
            nros_rmw::QoSOverrideTable::from_codes(qos_overrides),
        )
    }
}

/// [`install_node_typed_in`] carrying the launch `<param>` initials a C or C++
/// entry passes as a flat C-string array: `kv` holds `2 * n_pairs` pointers,
/// `[name0, value0, name1, value1, ...]`. This backs the component's C-ABI
/// install symbol, so a Rust component installed by a foreign entry sees the
/// same `ctx.param(name)` values one installed by `nros::main!` does.
///
/// The array is read in place and only for the duration of the call; a null
/// `kv` with `n_pairs == 0` means no params.
///
/// It carries the rest of the node's launch facts the `nros::main!` road
/// carries, so the component lands where the launch says:
/// - `name` / `namespace`: the launch `<node name= namespace=>`, each NULL
///   when the launch states none, and then the component's `NodeOptions`
///   value stands for that half;
/// - `remaps` / `n_remaps`: the node's launch `<remap from= to=/>` rules as a
///   flat `[from0, to0, from1, to1, ...]` array (NULL + 0 for none), applied
///   to every name the component declares;
/// - `qos_overrides` / `n_qos_overrides`: the node's `qos_overrides.*` table
///   as [`nros_rmw::QoSOverrideRow`]s (NULL + 0 for none), installed on every
///   node the component creates before it declares an entity, exactly as the
///   `nros::main!` road installs its codes. An override the active RMW cannot
///   honour still fails that entity's creation.
///
/// Returns `-5`, before the class's storage is taken, when an array is null
/// with a non-zero count, or any string is null (except `name`/`namespace`)
/// or not UTF-8. Every other code is as for
/// [`install_node_typed_with_launch_in`].
///
/// # Safety
/// As [`install_node_typed_with_launch_in`]; and when `n_pairs > 0`, `kv`
/// must point to `2 * n_pairs` readable pointers, each null or a
/// NUL-terminated string, all valid for the call (`remaps` likewise).
/// `name` and `namespace` must each be NULL or a NUL-terminated string that
/// lives as long as the image: the node keeps it (a generated entry passes
/// string literals). When `n_qos_overrides > 0`, `qos_overrides` must point
/// to that many rows that, with every topic they name, are never written and
/// live as long as the image: the node borrows the table for its lifetime
/// (a generated entry passes a `static const` array of literals).
#[allow(clippy::too_many_arguments)] // the C-ABI seam's arguments, forwarded one for one
pub unsafe fn install_node_typed_with_c_params_in<
    C: ExecutableNode + 'static,
    const N: usize,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    executor: *mut core::ffi::c_void,
    store: &'static ComponentSlotStorage<C, N, PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
    kv: *const *const core::ffi::c_char,
    n_pairs: usize,
    name: *const core::ffi::c_char,
    namespace: *const core::ffi::c_char,
    remaps: *const *const core::ffi::c_char,
    n_remaps: usize,
    qos_overrides: *const nros_rmw::QoSOverrideRow,
    n_qos_overrides: usize,
) -> i32
where
    C::State: 'static,
{
    // issue 2568 -- the C++ entry's Rust arm reaches the component through
    // this seam, and before it carried no params `ctx.param()` answered the
    // default for every launch `<param>`.
    // SAFETY: forwarded per this fn's contract.
    let Some(params) = (unsafe { crate::node::LaunchParams::from_c_pairs(kv, n_pairs) }) else {
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "component install refused its launch parameters: the array is null or \
             holds a null or non-UTF-8 string ({n_pairs} pair(s))"
        );
        return -5;
    };
    // Issue 2590 -- and before it carried no identity or remaps, the node took
    // its `NodeOptions` name and every launch remap was dropped.
    // SAFETY: forwarded per this fn's contract.
    let Some(remaps) = (unsafe { crate::node::LaunchParams::from_c_pairs(remaps, n_remaps) })
    else {
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "component install refused its launch remaps: the array is null or \
             holds a null or non-UTF-8 string ({n_remaps} rule(s))"
        );
        return -5;
    };
    // SAFETY: each NULL or a NUL-terminated string living as long as the image,
    // per this fn's contract.
    let (Some(name), Some(namespace)) = (unsafe { static_c_str(name) }, unsafe {
        static_c_str(namespace)
    }) else {
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "component install refused its launch node name or namespace: not UTF-8"
        );
        return -5;
    };
    // GitHub #7789 -- and before it carried no override table, the node ran
    // with the code's QoS while the plan stated another.
    // SAFETY: forwarded per this fn's contract.
    let Some(qos_overrides) = (unsafe { static_qos_override_rows(qos_overrides, n_qos_overrides) })
    else {
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "component install refused its QoS overrides: the table is null or a \
             row's topic is null or not UTF-8 ({n_qos_overrides} row(s))"
        );
        return -5;
    };
    // SAFETY: forwarded per this fn's contract.
    unsafe {
        install_in_with_launch_params(
            executor,
            store,
            params,
            LaunchIdentity { name, namespace },
            remaps,
            qos_overrides,
        )
    }
}

/// The QoS-override table a C or C++ entry passes: NULL with `n == 0` is no
/// table; NULL with `n > 0`, or a row whose topic is null or not UTF-8, is
/// `None`.
///
/// # Safety
/// When `n > 0`, `rows` points to `n` rows that, with every topic they name,
/// are never written and live as long as the image.
unsafe fn static_qos_override_rows(
    rows: *const nros_rmw::QoSOverrideRow,
    n: usize,
) -> Option<nros_rmw::QoSOverrideTable> {
    if n == 0 {
        return Some(nros_rmw::QoSOverrideTable::EMPTY);
    }
    if rows.is_null() {
        return None;
    }
    // SAFETY: `n` rows living as long as the image, per this fn's contract.
    let rows: &'static [nros_rmw::QoSOverrideRow] = unsafe { core::slice::from_raw_parts(rows, n) };
    // SAFETY: every topic lives as long as the image, per this fn's contract.
    unsafe { nros_rmw::QoSOverrideTable::from_rows(rows) }
}

/// A launch identity half from a C string: `Some(None)` for NULL (the launch
/// states none), `Some(Some(s))` for a UTF-8 string, `None` when it is not
/// UTF-8.
///
/// # Safety
/// `p` is NULL or a NUL-terminated string that lives as long as the image.
unsafe fn static_c_str(p: *const core::ffi::c_char) -> Option<Option<&'static str>> {
    if p.is_null() {
        return Some(None);
    }
    // SAFETY: per this fn's contract.
    let bytes = unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes();
    core::str::from_utf8(bytes).ok().map(Some)
}

/// The one body behind both `_in` installs.
///
/// # Safety
/// As [`install_node_typed_with_launch_in`].
unsafe fn install_in_with_launch_params<
    C: ExecutableNode + 'static,
    const N: usize,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    executor: *mut core::ffi::c_void,
    store: &'static ComponentSlotStorage<C, N, PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
    params: crate::node::LaunchParams<'_>,
    node_identity: LaunchIdentity,
    remaps: crate::node::LaunchParams<'_>,
    qos_overrides: nros_rmw::QoSOverrideTable,
) -> i32
where
    C::State: 'static,
{
    // Issue 1535 — checked BEFORE the class's storage is taken, so a refused
    // handle leaves the slot for a corrected retry.
    let exec: &mut Executor<'static> = match unsafe {
        crate::executor_handle::executor_from_handle(executor, "install_node_typed_in")
    } {
        Ok(exec) => exec,
        Err(refusal) => return install_handle_refusal_code(refusal),
    };
    let Some((slot_mu, cell_mu)) = store.take() else {
        return -3;
    };
    match register_node_borrowed::<C, _, _, _, _, _, _, _>(
        exec,
        params,
        node_identity,
        remaps,
        qos_overrides,
        slot_mu,
        cell_mu,
    ) {
        Ok(_cell) => 0,
        Err(NodeDeclError::ExecutorFull) => -2,
        Err(_) => -1,
    }
}

/// [`install_node_typed`] over caller storage; see
/// [`install_node_typed_with_launch_in`].
///
/// # Safety
/// As [`install_node_typed_with_launch_in`].
pub unsafe fn install_node_typed_in<
    C: ExecutableNode + 'static,
    const N: usize,
    const PUBS: usize,
    const SVCS: usize,
    const ACTC: usize,
    const ACTS: usize,
    const SSRV: usize,
    const TIMS: usize,
    const EXTS: usize,
>(
    executor: *mut core::ffi::c_void,
    store: &'static ComponentSlotStorage<C, N, PUBS, SVCS, ACTC, ACTS, SSRV, TIMS, EXTS>,
) -> i32
where
    C::State: 'static,
{
    // SAFETY: forwarded per this fn's contract.
    unsafe { install_node_typed_with_launch_in(executor, store, &[], None, &[], &[]) }
}

// Phase 258 (Track 2, w5) — ~~`nros_run_components`~~ (the BSP shim that registered
// every component via the four-fn-ptr ~~`register_dispatch_slot`~~ then spun) is
// gone. It had no callers; owned-spin / BSP entries register through the
// `install_node_typed` seam + drive `ExecutorNodeRuntime::spin`.

/// RFC-0128 D2/D6 — register `node`'s machine (keeping one its component
/// already registered) and drive its boot autostart. The transitions run with
/// no callbacks of the entry's own: a component's registered callbacks run,
/// otherwise each takes the default-success path.
#[cfg(all(feature = "alloc", feature = "lifecycle-services"))]
fn manage_node(
    executor: &mut Executor<'static>,
    node: nros_node::executor::NodeId,
    autostart: u8,
) -> Result<(), &'static str> {
    executor
        .register_managed_node_on(node)
        .map_err(|e| capability_reason(&e))?;
    // SAFETY: any callbacks on this machine were registered by the node's own
    // component, which the runtime keeps alive for the executor's life.
    unsafe { executor.drive_lifecycle_autostart_on(node, autostart) }
        .map_err(|_| "the node's boot autostart transition was refused by its callback")
}

/// issue 0460 — map a `NodeError` to a static reason a capability failure can
/// carry across the `nros-platform` trait boundary (which cannot name
/// `NodeError`). Static strings, so this works on `no_std` targets with no
/// allocator and no `log` dependency in this crate.
///
/// Both matches are EXHAUSTIVE on purpose. A wildcard arm is how this issue got
/// its diagnostic — `NodeRegister("lifecycle")` named the capability and
/// nothing about the cause — and a `_ =>` here would reintroduce exactly that
/// for whichever variant is added next. The compile error is the point.
///
/// Gated on `alloc` as well, because its only callers are
/// `ExecutorNodeRuntime`'s capability hooks, and that runtime is `alloc`-only.
/// A heap-free C++ image with a carved parameter store (`param-store`, no
/// `alloc`) compiled it with nothing calling it, which `-D warnings` refuses
/// (issue 2115).
#[cfg(all(
    feature = "alloc",
    any(feature = "lifecycle-services", feature = "param-store")
))]
fn capability_reason(e: &nros_node::NodeError) -> &'static str {
    use nros_node::NodeError;
    match e {
        NodeError::Transport(t) => capability_transport_reason(t),
        NodeError::NameTooLong => {
            "NameTooLong (the node FQN or a service name overflowed its fixed buffer)"
        }
        NodeError::ExecutorFull => {
            "ExecutorFull (no callback slot left — raise CONFIG_NROS_EXECUTOR_MAX_CBS; \
             a capability's services are not counted by the model)"
        }
        NodeError::NodeTableFull => "NodeTableFull (NROS_EXECUTOR_MAX_NODES reached)",
        NodeError::NotInitialized => "NotInitialized (a required subsystem was never registered)",
        NodeError::BackendMismatch => "BackendMismatch (the RMW is not the executor's session)",
        NodeError::BufferTooSmall => "BufferTooSmall",
        NodeError::Serialization => "Serialization",
        NodeError::Deserialization => "Deserialization",
        NodeError::ActionCreationFailed => "ActionCreationFailed",
        NodeError::ServiceRequestFailed => "ServiceRequestFailed",
        NodeError::ServiceReplyFailed => "ServiceReplyFailed",
        NodeError::Timeout => "Timeout",
        NodeError::RequestInFlight => "RequestInFlight",
        NodeError::NoSchedContextSlot => "NoSchedContextSlot",
        NodeError::InvalidSchedContextBinding => "InvalidSchedContextBinding",
        // issue 0790 added this variant and did not add the arm; the exhaustive
        // match above did exactly what its doc comment says it is for, and the
        // lanes that were run could not see it (`--all-targets` enables `test`,
        // which pulls in a different cfg path, and `cargo doc` does no
        // exhaustiveness checking, so the parity lane stayed green over it).
        NodeError::ShutdownCallbacksFull => {
            "ShutdownCallbacksFull (the executor's pre/on-shutdown callback table is \
             full — raise NROS_EXECUTOR_MAX_SHUTDOWN_CBS)"
        }
        NodeError::LifecycleAlreadyRegistered => {
            "LifecycleAlreadyRegistered (this node already has a lifecycle state machine)"
        }
        NodeError::LifecycleNodeUnnamed => {
            "LifecycleNodeUnnamed (a lifecycle state machine needs a declared node; this \
             image declares none and the executor has no name)"
        }
        // phase-454 W10. The two numbers and the topic are already on the log
        // by the time this renders — this string is the CLASS, and a reason
        // that repeated the numbers without the topic would be worse than one
        // that points at the line which has all three.
        NodeError::DeclaredDepthMismatch => {
            "DeclaredDepthMismatch (this subscription's QoS depth disagrees with the depth \
             the contract sidecar declares for that topic — the log line above names the \
             topic and both numbers; depth multiplies the executor arena, so the two must \
             state one number)"
        }
        // issue 1256. Same shape: the policy, the topic and both values are on
        // the log line above.
        NodeError::DeclaredQosMismatch => {
            "DeclaredQosMismatch (this subscription's QoS reliability or durability \
             disagrees with what the contract sidecar declares for that topic — the log \
             line above names the policy, the topic and both values; an incompatible-QoS \
             match never delivers)"
        }
        NodeError::CallbackGroupSplit { .. } => {
            "CallbackGroupSplit (a binding would move one callback of a callback group to \
             another priority than the rest of its group; move the whole group instead)"
        }
        // The row and the reason are in the error's Display text and on the
        // log line above; this string is the class.
        NodeError::InventoryRefused { .. } => {
            "InventoryRefused (a publisher or subscription the image's declared endpoint \
             inventory does not allow, or an init endpoint missing at the first spin -- the \
             log line above names it)"
        }
        // GitHub #7556 follow-up.
        NodeError::PlainCompanionSubscription => {
            "PlainCompanionSubscription (NROS-0067: a plain subscription on an E2E-protected \
             topic, which this image denies; subscribe with `_with_safety` -- the log line \
             above names the topic)"
        }
        // GitHub #6877.
        NodeError::NodeIdentityCollision => {
            "NodeIdentityCollision (this node's identity hash equals another node's in the \
             executor, so their callback groups could not be told apart -- the log line \
             above names both nodes; rename either)"
        }
        // GitHub #7303.
        NodeError::ExceedsTypeBound { .. } => {
            "ExceedsTypeBound (a published sample larger than its message type's stated \
             bound, which every receiver of the type is sized from; it was refused rather \
             than lost at a receiver)"
        }
    }
}

/// The `NodeError::Transport` payload, which is the half that actually names
/// what the RMW refused. `Backend(&'static str)` passes its own diagnostic
/// straight through — it is already the string the backend wanted to say.
///
/// Unlike `capability_reason` above this one keeps a wildcard, for
/// `TransportError::BackendDynamic`, which is gated on `nros-rmw/alloc`. This
/// function is compiled only with `nros/alloc`, which turns that on, so the
/// variant always exists here; the wildcard stands for it rather than naming
/// it, so its text is what any unmapped variant looks like. (Before issue 2115
/// this function was compiled without `alloc` too, where the variant does not
/// exist and the wildcard was an `unreachable_patterns` error.)
#[cfg(all(
    feature = "alloc",
    any(feature = "lifecycle-services", feature = "param-store")
))]
fn capability_transport_reason(t: &nros_rmw::TransportError) -> &'static str {
    use nros_rmw::TransportError as T;
    match t {
        T::Backend(s) => s,
        T::ServiceServerCreationFailed => {
            "Transport::ServiceServerCreationFailed (the RMW refused to declare the queryable)"
        }
        T::ServiceClientCreationFailed => "Transport::ServiceClientCreationFailed",
        T::PublisherCreationFailed => "Transport::PublisherCreationFailed",
        T::SubscriberCreationFailed => "Transport::SubscriberCreationFailed",
        T::ConnectionFailed => "Transport::ConnectionFailed (no session to the router)",
        T::Disconnected => "Transport::Disconnected",
        T::SessionLost => "Transport::SessionLost (the Agent restarted; re-open the executor)",
        T::TopicNameInvalid => "Transport::TopicNameInvalid",
        T::NodeNameNonExistent => "Transport::NodeNameNonExistent",
        // phase-417 G7 — the variant carries the refused `QoSPolicyMask` bit
        // now, and this function's return type has no room for it: a
        // `&'static str` cannot be composed, and a second table of twelve
        // pre-written sentences is exactly the parallel vocabulary the bit's
        // own name exists to avoid. The policy is already on the line ABOVE
        // this one — `nros_node`'s `validate_qos_or_report` logs it at ERROR
        // at the refusing create — so this string is the CLASS and points at
        // the line that has the name, the same shape `DeclaredDepthMismatch`
        // uses two arms up. A Rust caller holding the error reads
        // `err.qos_policy_name()` and needs neither.
        T::IncompatibleQos(_) => {
            "Transport::IncompatibleQos (the backend does not honour a policy this \
             profile states — the log line above names which)"
        }
        T::IncompatibleAbi => "Transport::IncompatibleAbi",
        T::InvalidConfig => "Transport::InvalidConfig",
        T::InvalidArgument => "Transport::InvalidArgument",
        T::Unsupported => "Transport::Unsupported (the backend does not implement this)",
        T::BadAlloc => "Transport::BadAlloc",
        T::PublishFailed => "Transport::PublishFailed",
        T::ServiceRequestFailed => "Transport::ServiceRequestFailed",
        T::ServiceReplyFailed => "Transport::ServiceReplyFailed",
        T::SerializationError => "Transport::SerializationError",
        T::DeserializationError => "Transport::DeserializationError",
        T::BufferTooSmall => "Transport::BufferTooSmall",
        T::MessageTooLarge => "Transport::MessageTooLarge",
        T::Timeout => "Transport::Timeout",
        T::WouldBlock => "Transport::WouldBlock",
        T::TooLarge => "Transport::TooLarge",
        T::TaskStartFailed => "Transport::TaskStartFailed",
        T::PollFailed => "Transport::PollFailed",
        T::KeepaliveFailed => "Transport::KeepaliveFailed",
        T::JoinFailed => "Transport::JoinFailed",
        T::LoanNotSupported => "Transport::LoanNotSupported",
        T::NoData => "Transport::NoData",
        _ => "Transport::<variant with no reason mapping — add it here>",
    }
}

// =============================================================================
// Tests
// =============================================================================
//
// Concrete `Executor` construction needs a real RMW backend session
// (with `rmw-cffi` on, `Executor::from_session` takes the cffi
// session). MockSession only exists when `rmw-cffi` is off — so the
// unit tests that exercise live timer firing live in
// `packages/testing/nros-tests/tests/phase212_m5a2_component_runtime.rs`
// gated behind the `component-runtime-test` feature (pulls
// `nros-rmw-zenoh`). The compile-only smoke here verifies the public
// types are reachable through the umbrella surface.

/// Seed the contract rank of the node the
/// NEXT `register` call creates, `(name, namespace)`, on the executor the
/// runtime holds: 0 is the most urgent, as the derivation normalises it
/// (`nros_orchestration_ir::levels::node_ranks`). `nros::main!` emits it before
/// each ranked node's `register`, the Rust twin of the C/C++ packs'
/// `nros_cpp_bind_node_rank`.
///
/// A runtime with no executor handle (no live executor) has nothing to
/// order and seeds nothing. A binding that does not fit the node-name table
/// is refused with the node's name, never dropped.
pub fn seed_node_rank(
    runtime: &mut nros_platform::RuntimeCtx<'_>,
    name: &'static str,
    namespace: &'static str,
    rank: u8,
) -> Result<(), nros_platform::RuntimeError> {
    let handle = runtime.runtime.executor_handle();
    if handle.is_null() {
        return Ok(());
    }
    // SAFETY: a non-null handle from the runtime sink is its live executor
    // (or an nros-cpp context, which the one handle check refuses), and
    // nothing else borrows it during this call.
    let exec = unsafe { crate::executor_handle::executor_from_handle(handle, "seed_node_rank") }
        .map_err(|_| nros_platform::RuntimeError::NodeRegister(name))?;
    exec.bind_node_rank(name, namespace, rank)
        .map_err(|_| nros_platform::RuntimeError::NodeRegister(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::Component;

    /// Issue 2360 -- the in-place conversion gives what the by-value one gave:
    /// the string arm is `from_string`'s answer (`NotSet` when the string does
    /// not fit the store's capacity), a double is parsed, and an array default
    /// is `NotSet`. Each case starts from a value of a DIFFERENT variant, so a
    /// stale payload left in `out` would show.
    #[test]
    fn a_parameter_default_is_written_in_place() {
        use crate::node_metadata::{MetadataString, ParameterDefault};
        use core::fmt::Write as _;
        use nros_params::ParameterValue;
        let text = |s: &str| MetadataString::try_from(s).unwrap();
        // `ParameterValue` has no `PartialEq`; its `Debug` names the variant
        // and the payload, which is what these cases compare.
        let shown = |v: &ParameterValue| {
            let mut out: heapless::String<512> = heapless::String::new();
            write!(out, "{v:?}").unwrap();
            out
        };
        let convert = |d: Option<&ParameterDefault>| {
            let mut out = ParameterValue::Integer(7);
            param_default_into(d, &mut out);
            shown(&out)
        };
        assert_eq!(convert(None), shown(&ParameterValue::NotSet));
        assert_eq!(
            convert(Some(&ParameterDefault::Bool(true))),
            shown(&ParameterValue::Bool(true))
        );
        assert_eq!(
            convert(Some(&ParameterDefault::Integer(-3))),
            shown(&ParameterValue::Integer(-3))
        );
        assert_eq!(
            convert(Some(&ParameterDefault::Double(text("2.5")))),
            shown(&ParameterValue::Double(2.5))
        );
        assert_eq!(
            convert(Some(&ParameterDefault::Double(text("not a number")))),
            shown(&ParameterValue::Double(0.0))
        );
        for s in ["", "hello", "a longer default string than most"] {
            let mut out = ParameterValue::Bool(false);
            param_default_into(Some(&ParameterDefault::String(text(s))), &mut out);
            assert_eq!(
                shown(&out),
                shown(&ParameterValue::from_string(s).unwrap_or(ParameterValue::NotSet)),
                "string default {s:?}"
            );
        }
        assert_eq!(
            convert(Some(&ParameterDefault::StringArray)),
            shown(&ParameterValue::NotSet)
        );
    }

    /// Issue 2968 -- the declarative runtime asks the contract and the launch
    /// seed about the TYPE `param_default_type` names, then has
    /// `param_default_into` write the value; the two must agree on every
    /// default, or a parameter is checked as one type and stored as another.
    #[test]
    fn a_parameter_default_type_is_the_type_written() {
        use crate::node_metadata::{MetadataString, ParameterDefault};
        use nros_params::ParameterValue;
        let check = |d: &ParameterDefault| {
            let mut out = ParameterValue::Integer(7);
            param_default_into(Some(d), &mut out);
            assert_eq!(
                param_default_type(Some(d)),
                out.param_type(),
                "default {d:?}"
            );
        };
        for d in [
            ParameterDefault::Bool(false),
            ParameterDefault::Integer(1),
            ParameterDefault::BoolArray,
            ParameterDefault::IntegerArray,
            ParameterDefault::DoubleArray,
            ParameterDefault::StringArray,
        ] {
            check(&d);
        }
        for s in ["2.5", "not a number"] {
            check(&ParameterDefault::Double(
                MetadataString::try_from(s).unwrap(),
            ));
        }
        // Up to and past the store's string bound, where the metadata string
        // can hold it: past it, both answer `NotSet`.
        let long = [b'x'; nros_params::MAX_STRING_VALUE_LEN + 1];
        let long = core::str::from_utf8(&long).unwrap();
        for s in [
            "",
            "hello",
            &long[..nros_params::MAX_STRING_VALUE_LEN],
            long,
        ] {
            if let Ok(t) = MetadataString::try_from(s) {
                check(&ParameterDefault::String(t));
            }
        }
        assert_eq!(param_default_type(None), nros_params::ParameterType::NotSet);
    }

    #[test]
    fn handle_slot_is_observable() {
        // Trivial smoke — the handle type carries the slot index.
        let h = RegisteredNode::<DummyComp> {
            component_idx: 7,
            _phantom: PhantomData,
        };
        assert_eq!(h.slot(), 7);
    }

    /// Issue 0857 — the per-class store pays its DECLARED capacity, and the
    /// publisher registry is where the bytes are.
    ///
    /// The same quantity `nm -S` reads off a linked image, without the link
    /// step. Measured both ways on `examples/workspaces/rust`'s
    /// `linux_service_server_entry` (2026-09-06, one build dir, one file
    /// changed): `__NROS_COMPONENT_service_server_pkg_SLOT_STORE` is 50,824 B
    /// of `.bss` when the class declares nothing and 568 B when it declares
    /// `EntityBounds::exact(0, 1, 0, 0, 0)`.
    ///
    /// The assertions are on the SHAPE rather than on those two literals,
    /// because both move with the knob, with `DEFAULT_LOAN_BUF` and with the
    /// target's pointer width. What must not move is the direction: one
    /// publisher slot is kilobytes, and declaring less costs less.
    #[test]
    fn a_declared_cell_pays_for_what_it_declares() {
        use core::mem::size_of;
        const N: usize = crate::config::MAX_CLASS_INSTANCES;
        type Zero = ComponentSlotStorage<DummyComp, N, 0, 0, 0, 0, 0, 0, 0>;
        type OnePub = ComponentSlotStorage<DummyComp, N, 1, 0, 0, 0, 0, 0, 0>;
        type Capped = ComponentSlotStorage<DummyComp>;
        // Issue 2075 -- a controllable-timer row is a hash and a handle, not
        // a name: at most 32 B an instance (16 B of payload plus the op and
        // padding), so the table the knob default carries is small.
        type OneTimer = ComponentSlotStorage<DummyComp, N, 0, 0, 0, 0, 0, 1, 0>;
        // An extension row is a hash, the filed bytes and two flags, not a name.
        type OneExtension = ComponentSlotStorage<DummyComp, N, 0, 0, 0, 0, 0, 0, 1>;
        // A class that states no extension bound pays for none.
        {
            const K: usize = crate::config::MAX_CELL_ENTITIES;
            type CappedNoExt = ComponentSlotStorage<DummyComp, N, K, K, K, K, K, K, 0>;
            assert_eq!(size_of::<Capped>(), size_of::<CappedNoExt>());
        }
        assert!(
            size_of::<OneExtension>() - size_of::<Zero>() <= 64 * N,
            "an extension row costs {} B for {N} instances; it should be a hash + {} B",
            size_of::<OneExtension>() - size_of::<Zero>(),
            crate::extension::ENTRY_BYTES
        );
        assert!(
            size_of::<OneTimer>() - size_of::<Zero>() <= 32 * N,
            "a timer row costs {} B for {N} instances; it should be a hash + a handle",
            size_of::<OneTimer>() - size_of::<Zero>()
        );

        let zero = size_of::<Zero>();
        let one_pub = size_of::<OnePub>();
        let capped = size_of::<Capped>();

        // `EmbeddedRawPublisher` embeds a `TxArena<DEFAULT_LOAN_BUF>`, so ONE
        // publisher slot is the whole reason the knob-capped default is
        // measured in tens of kilobytes. If this ever drops below a kilobyte
        // the issue's cost model has changed and the sweep is worth revisiting.
        assert!(
            one_pub - zero >= 1024 * N,
            "a publisher registry slot should cost >= 1 KiB per instance; \
             zero={zero} one_pub={one_pub} N={N}"
        );

        // Declaring nothing must cost strictly less than the knob caps —
        // unless the knob itself is 0, in which case they are the same store.
        if crate::config::MAX_CELL_ENTITIES > 0 {
            assert!(
                zero < capped,
                "declaring nothing ({zero} B) is not cheaper than the knob caps \
                 ({capped} B at MAX_CELL_ENTITIES={})",
                crate::config::MAX_CELL_ENTITIES
            );
            assert!(
                capped - zero >= (one_pub - zero) * crate::config::MAX_CELL_ENTITIES,
                "the knob-capped store should carry MAX_CELL_ENTITIES publisher \
                 slots at least; zero={zero} one_pub={one_pub} capped={capped}"
            );
        }
    }

    struct DummyComp;
    impl Component for DummyComp {
        const NAME: &'static str = "dummy";
        fn register(_ctx: &mut NodeContext<'_>) -> NodeResult<()> {
            Ok(())
        }
    }
    impl ExecutableNode for DummyComp {
        type State = ();
        fn init() -> Self::State {}
        fn on_callback(_s: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
    }

    /// The extension seam: a companion package reaches a component's
    /// `on_callback` through a dispatcher, files an entry by name at
    /// registration and finds it again from a callback.
    mod extension_seam {
        use super::*;
        use crate::extension::{Dispatched, Payload, Registrar};
        use std::{
            string::{String, ToString},
            sync::Mutex,
            vec::Vec,
        };

        /// What one test component saw. Indexed by the component's `ID`, so
        /// tests running in one process never share a row.
        #[derive(Default)]
        struct Seen {
            callbacks: Vec<String>,
            payload: Option<(u32, usize)>,
            entry: Option<Option<[u8; crate::extension::ENTRY_BYTES]>>,
            missing_entry: Option<Option<[u8; crate::extension::ENTRY_BYTES]>>,
        }

        static SEEN: [Mutex<Option<Seen>>; 16] = [const { Mutex::new(None) }; 16];

        fn seen<R>(id: usize, f: impl FnOnce(&mut Seen) -> R) -> R {
            let mut row = SEEN[id].lock().unwrap();
            f(row.get_or_insert_with(Seen::default))
        }

        /// A component that records each callback name and, when `READS`,
        /// reads the companion payload and looks up the `detector` entry.
        struct Probe<const ID: usize, const READS: bool>;
        impl<const ID: usize, const READS: bool> Component for Probe<ID, READS> {
            const NAME: &'static str = "companion_probe";
            fn register(_ctx: &mut NodeContext<'_>) -> NodeResult<()> {
                Ok(())
            }
        }
        impl<const ID: usize, const READS: bool> ExecutableNode for Probe<ID, READS> {
            type State = ();
            fn init() -> Self::State {}
            fn on_callback(_s: &mut (), cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
                seen(ID, |s| s.callbacks.push(cb.as_str().to_string()));
                if READS {
                    let mut call = ctx.__extension();
                    let payload = call.payload().map(|p| (p.kind, p.ptr as usize));
                    let entry = call.entry("detector");
                    let missing = call.entry("nope");
                    seen(ID, |s| {
                        s.payload = payload;
                        s.entry = Some(entry);
                        s.missing_entry = Some(missing);
                    });
                }
            }
        }

        /// A placed cell for `C`, leaked for the test's life, as the install
        /// path places one in static storage.
        const M: usize = crate::config::MAX_CELL_ENTITIES;
        /// Room for this many extension entries in a test cell.
        const EXT_ROWS: usize = 4;
        type TestCell = ComponentCell<M, M, M, M, M, M, EXT_ROWS>;

        /// A placed cell for `C`, leaked for the test's life, as the install
        /// path places one in static storage. Never dropped, so a dispatcher
        /// over it stays valid for the whole test.
        fn leak_cell<C: ExecutableNode + 'static>() -> &'static TestCell {
            leak_cell_sized::<C, EXT_ROWS>()
        }

        fn leak_cell_sized<C: ExecutableNode + 'static, const EXTS: usize>()
        -> &'static ComponentCell<M, M, M, M, M, M, EXTS> {
            let slot: &'static mut MaybeUninit<TypedSlot<C>> =
                std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()));
            std::boxed::Box::leak(std::boxed::Box::new(ComponentCell::new(place_slot::<C>(
                slot,
            ))))
        }

        /// The tests' own payload kind: no reader dereferences a payload of
        /// it, so its pointer may be null or point at anything.
        /// `KIND_DEVICE_RESULT` stays `nros-device`'s alone.
        const TEST_KIND: u32 = u32::MAX;

        /// Dispatch through `d` in a test, with a payload of [`TEST_KIND`].
        fn dispatch(d: &crate::extension::Dispatcher, payload: Payload) -> Dispatched {
            assert_eq!(payload.kind, TEST_KIND, "tests dispatch their own kind");
            // SAFETY: every test cell is leaked (`leak_cell`) and never
            // dropped, so the cell a dispatcher names is alive for the call.
            // The payload is of `TEST_KIND` (asserted above), a kind only
            // these tests use and whose readers (`Probe` records its address,
            // `Reenters` ignores it) never dereference it, so a null or
            // byte pointer is the value that kind names.
            unsafe { d.dispatch(payload) }
        }

        /// The live sink's cell, without the executor half: a `dyn FrameSink`
        /// over `ExecutorSink` would link the executor, which these tests do
        /// not open. Its extension half is `ExecutorSink`'s own.
        struct CellSink(CellHandle);
        impl crate::node::FrameSink for CellSink {
            fn create_node(
                &mut self,
                _: &mut Executor<'static>,
                _: MetaNodeId<'_>,
                _: NodeOptions<'_>,
            ) -> NodeResult<nros_node::executor::NodeId> {
                Err(NodeDeclError::Runtime)
            }
            fn create_entity(
                &mut self,
                _: &mut Executor<'static>,
                _: &mut EntityMetadata,
            ) -> NodeResult<()> {
                Err(NodeDeclError::Runtime)
            }
            fn record_callback_effect(
                &mut self,
                _: &mut Executor<'static>,
                _: CallbackId<'_>,
                _: CallbackEffectKind,
                _: EntityId<'_>,
            ) -> NodeResult<()> {
                Ok(())
            }
            fn extension_cell(&self) -> Option<&dyn crate::extension::ExtensionView> {
                Some(self.0.view().extensions())
            }
            fn extension_dispatch_cell(
                &self,
            ) -> NodeResult<&'static dyn crate::extension::ExtensionView> {
                match &self.0 {
                    CellHandle::Static(v) => Ok(v.extensions()),
                    #[cfg(feature = "alloc")]
                    CellHandle::Pooled(_) => Err(NodeDeclError::Runtime),
                }
            }
            fn declare_extension_entity(&mut self, _: &mut EntityMetadata) -> NodeResult<()> {
                Ok(())
            }
        }

        /// The probe's sink, without its executor half, for the reason
        /// [`CellSink`] has. Its extension half is `RecordSink`'s own.
        struct ProbeSink<'r>(crate::node::RecordSink<'r>);
        impl crate::node::FrameSink for ProbeSink<'_> {
            fn create_node(
                &mut self,
                _: &mut Executor<'static>,
                _: MetaNodeId<'_>,
                _: NodeOptions<'_>,
            ) -> NodeResult<nros_node::executor::NodeId> {
                Err(NodeDeclError::Runtime)
            }
            fn create_entity(
                &mut self,
                _: &mut Executor<'static>,
                _: &mut EntityMetadata,
            ) -> NodeResult<()> {
                Err(NodeDeclError::Runtime)
            }
            fn record_callback_effect(
                &mut self,
                _: &mut Executor<'static>,
                _: CallbackId<'_>,
                _: CallbackEffectKind,
                _: EntityId<'_>,
            ) -> NodeResult<()> {
                Ok(())
            }
            fn extension_cell(&self) -> Option<&dyn crate::extension::ExtensionView> {
                crate::node::FrameSink::extension_cell(&self.0)
            }
            fn extension_dispatch_cell(
                &self,
            ) -> NodeResult<&'static dyn crate::extension::ExtensionView> {
                crate::node::FrameSink::extension_dispatch_cell(&self.0)
            }
            fn declare_extension_entity(&mut self, m: &mut EntityMetadata) -> NodeResult<()> {
                crate::node::FrameSink::declare_extension_entity(&mut self.0, m)
            }
        }

        fn sink_over(cell: &'static dyn CellView) -> CellSink {
            CellSink(CellHandle::Static(cell))
        }

        /// Every log line, so a test can count the ones naming its entity.
        struct Lines(Mutex<Vec<String>>);
        impl nros_log::LogSink for Lines {
            fn log(&self, record: &nros_log::Record<'_>) {
                self.0.lock().unwrap().push(record.message.to_string());
            }
        }
        static LINES: Lines = Lines(Mutex::new(Vec::new()));

        /// Install the capturing sink, once per process: under nextest each
        /// test is its own process, under `cargo test` they share one.
        fn capture_lines() {
            static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let installed = *INSTALLED.get_or_init(|| nros_log::add_sink(&LINES));
            assert!(installed, "install the capturing sink");
        }

        #[test]
        fn a_dispatcher_runs_on_callback_under_its_callback_name() {
            let cell = leak_cell::<Probe<0, true>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            assert!(reg.executor().is_none(), "no executor in this harness");
            let d = reg.dispatcher("detector", "on_result").unwrap();
            let target = 0xA5u8;
            let ptr = (&raw const target).cast::<core::ffi::c_void>();
            let out = dispatch(
                &d,
                Payload {
                    kind: TEST_KIND,
                    ptr,
                },
            );
            assert_eq!(out, Dispatched::Read);
            seen(0, |s| {
                assert_eq!(s.callbacks, ["on_result"]);
                assert_eq!(s.payload, Some((TEST_KIND, ptr as usize)));
            });
        }

        #[test]
        fn an_unread_payload_is_logged_once_and_counted_each_time() {
            capture_lines();
            let cell = leak_cell::<Probe<1, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            let d = reg.dispatcher("unread_stage", "on_reslt").unwrap();
            for _ in 0..3 {
                let out = dispatch(
                    &d,
                    Payload {
                        kind: TEST_KIND,
                        ptr: core::ptr::null(),
                    },
                );
                assert_eq!(out, Dispatched::Unread);
            }
            assert_eq!(d.unread(), 3);
            let naming = LINES
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.contains("unread_stage"))
                .count();
            assert_eq!(naming, 1, "one line names the entity");
            seen(1, |s| assert_eq!(s.callbacks.len(), 3));
        }

        #[test]
        fn a_callback_name_used_by_another_entity_is_refused() {
            let cell = leak_cell::<Probe<2, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            // What declaring a timer `on_tick` notes for the component.
            frame.note_entity("on_tick", Some("on_tick"));
            let mut reg = Registrar::from_frame(None, &mut frame);
            assert_eq!(
                reg.dispatcher("detector", "on_tick").err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            assert_eq!(
                reg.dispatcher("detector", "").err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            let long = [b'x'; nros_node::names::MAX_RESOLVED_NAME_LEN + 1];
            let long = core::str::from_utf8(&long).unwrap();
            assert!(reg.dispatcher("detector", long).is_err());
            // At the bound it fits.
            assert!(
                reg.dispatcher("detector", &long[..nros_node::names::MAX_RESOLVED_NAME_LEN])
                    .is_ok()
            );
            // A stage's entity name may not take another entity's either.
            assert!(reg.dispatcher("on_tick", "on_result").is_err());
        }

        #[test]
        fn a_filed_entry_is_found_by_name_from_a_callback() {
            let cell = leak_cell::<Probe<3, true>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            let bytes = [7u8; crate::extension::ENTRY_BYTES];
            let d = reg.dispatcher("detector", "on_result").unwrap();
            reg.file("detector", bytes).unwrap();
            assert_eq!(
                reg.file("detector", bytes).err(),
                Some(NodeDeclError::Metadata(NodeMetadataError::DuplicateId))
            );
            // An entity with an entry is open: a second dispatcher for it is
            // refused before the companion registers anything.
            assert_eq!(
                reg.dispatcher("detector", "on_result").err(),
                Some(NodeDeclError::Metadata(NodeMetadataError::DuplicateId))
            );
            assert_eq!(
                dispatch(
                    &d,
                    Payload {
                        kind: TEST_KIND,
                        ptr: core::ptr::null(),
                    }
                ),
                Dispatched::Read
            );
            seen(3, |s| {
                assert_eq!(s.entry, Some(Some(bytes)));
                assert_eq!(s.missing_entry, Some(None));
            });
        }

        #[test]
        fn a_full_extension_table_is_a_loud_registration_error() {
            let cell = leak_cell::<Probe<4, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            let mut name = String::new();
            for i in 0..EXT_ROWS {
                name.clear();
                name.push_str("stage");
                name.push_str(&i.to_string());
                reg.file(&name, [0; crate::extension::ENTRY_BYTES]).unwrap();
            }
            assert_eq!(
                reg.file("one_too_many", [0; crate::extension::ENTRY_BYTES])
                    .err(),
                Some(NodeDeclError::CellRegistryFull)
            );
        }

        /// A class that states no extension bound has none, and the refusal
        /// says how to add one.
        #[test]
        fn a_class_without_an_extension_bound_is_told_to_add_one() {
            assert_eq!(crate::EntityBounds::knob_caps().extensions, 0);
            capture_lines();
            let cell = leak_cell_sized::<Probe<7, false>, 0>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            assert_eq!(
                reg.dispatcher("detector", "on_result").err(),
                Some(NodeDeclError::CellRegistryFull)
            );
            let told = LINES
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("with_extensions"));
            assert!(told, "the log names EntityBounds::with_extensions");
        }

        /// A stage registered first claims its callback name: a timer declared
        /// after it under that name is refused.
        #[test]
        fn an_entity_declared_after_a_stage_may_not_take_its_names() {
            let cell = leak_cell::<Probe<8, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            {
                let mut reg = Registrar::from_frame(None, &mut frame);
                reg.dispatcher("detector", "on_result").unwrap();
            }
            // What `__declare_entity` asks before it declares a timer.
            assert_eq!(
                frame.admit_entity("on_result", Some("on_result")).err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            assert_eq!(
                frame.admit_entity("tick", Some("on_result")).err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            assert_eq!(
                frame.admit_entity("detector", Some("on_tick")).err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            assert!(frame.admit_entity("on_tick", Some("on_tick")).is_ok());
        }

        /// The dynamic runtime's cells live in an `Arc`, which a `Copy`
        /// dispatcher cannot keep alive: it is refused there.
        #[cfg(feature = "alloc")]
        #[test]
        fn a_pooled_cell_refuses_a_dispatcher() {
            let slot: &'static mut MaybeUninit<TypedSlot<Probe<9, false>>> =
                std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()));
            let pooled: Arc<ComponentCell> =
                Arc::new(ComponentCell::new(place_slot::<Probe<9, false>>(slot)));
            // The live sink's own answer, called directly so the test links
            // no executor.
            let live = ExecutorSink {
                cell: CellHandle::Pooled(pooled.clone()),
                nodes: heapless::Vec::new(),
                node_identity: LaunchIdentity::NONE,
                remaps: crate::node::LaunchParams::EMPTY,
                qos_overrides: nros_rmw::QoSOverrideTable::EMPTY,
                launch_params: crate::node::LaunchParams::EMPTY,
            };
            assert_eq!(
                crate::node::FrameSink::extension_dispatch_cell(&live).err(),
                Some(NodeDeclError::Runtime)
            );
            // It still has a cell: entries and the executor are served.
            assert!(crate::node::FrameSink::extension_cell(&live).is_some());
            let mut sink = CellSink(CellHandle::Pooled(pooled));
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            assert_eq!(
                reg.dispatcher("detector", "on_result").err(),
                Some(NodeDeclError::Runtime)
            );
        }

        #[test]
        fn a_dispatcher_and_its_metadata_name_one_entity() {
            let cell = leak_cell::<Probe<6, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            frame
                .push(nros_node::executor::NodeId::from_raw(0), "cam")
                .unwrap();
            let mut reg = Registrar::from_frame(None, &mut frame);
            // The order a stage takes: metadata, dispatcher, entry.
            reg.declare_device_callback("detector", "on_result")
                .unwrap();
            reg.dispatcher("detector", "on_result").unwrap();
            reg.file("detector", [1; crate::extension::ENTRY_BYTES])
                .unwrap();
            // A second stage may not take the first one's callback name.
            assert_eq!(
                reg.dispatcher("tracker", "on_result").err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            // Its own names are free.
            assert!(reg.dispatcher("tracker", "on_track").is_ok());
        }

        // The dispatcher parked here names a leaked cell, which outlives the
        // test, and is taken (not copied) by the one callback that uses it,
        // inside the outer dispatch: the `dispatch` contract holds.
        std::thread_local! {
            static AGAIN: core::cell::Cell<Option<crate::extension::Dispatcher>> =
                const { core::cell::Cell::new(None) };
            static INNER: core::cell::Cell<Option<Dispatched>> =
                const { core::cell::Cell::new(None) };
        }

        /// Dispatches again from inside its own callback; reads the payload
        /// when `READS`.
        struct Reenters<const READS: bool>;
        impl<const READS: bool> Component for Reenters<READS> {
            const NAME: &'static str = "reenters";
            fn register(_ctx: &mut NodeContext<'_>) -> NodeResult<()> {
                Ok(())
            }
        }
        impl<const READS: bool> ExecutableNode for Reenters<READS> {
            type State = ();
            fn init() -> Self::State {}
            fn on_callback(_s: &mut (), _cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
                if READS {
                    let _ = ctx.__extension().payload();
                }
                if let Some(d) = AGAIN.with(|a| a.take()) {
                    let inner = dispatch(
                        &d,
                        Payload {
                            kind: TEST_KIND,
                            ptr: core::ptr::null(),
                        },
                    );
                    INNER.with(|i| i.set(Some(inner)));
                }
            }
        }

        /// A result dropped because the component was busy is reported as an
        /// unread one: counted, and logged once for the entity, naming it.
        #[test]
        fn a_dispatch_into_a_busy_component_is_slot_busy() {
            capture_lines();
            let cell = leak_cell::<Reenters<true>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            let d = reg.dispatcher("busy_stage", "on_result").unwrap();
            for round in 1..=2 {
                AGAIN.with(|a| a.set(Some(d)));
                let outer = dispatch(
                    &d,
                    Payload {
                        kind: TEST_KIND,
                        ptr: core::ptr::null(),
                    },
                );
                assert_eq!(outer, Dispatched::Read);
                assert_eq!(INNER.with(|i| i.take()), Some(Dispatched::SlotBusy));
                assert_eq!(d.unread(), round, "each dropped result is counted");
            }
            let naming: Vec<_> = LINES
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.contains("busy_stage"))
                .cloned()
                .collect();
            assert_eq!(naming.len(), 1, "one line names the entity: {naming:?}");
            assert!(naming[0].contains("dropped"), "{naming:?}");
        }

        /// An unread result and a dropped one are two different faults: each
        /// gets its own one line for the entity, however often either recurs.
        #[test]
        fn an_unread_and_a_dropped_result_each_get_a_line() {
            capture_lines();
            let cell = leak_cell::<Reenters<false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut reg = Registrar::from_frame(None, &mut frame);
            let d = reg.dispatcher("both_stage", "on_result").unwrap();
            for round in 1..=2 {
                AGAIN.with(|a| a.set(Some(d)));
                let outer = dispatch(
                    &d,
                    Payload {
                        kind: TEST_KIND,
                        ptr: core::ptr::null(),
                    },
                );
                assert_eq!(outer, Dispatched::Unread);
                assert_eq!(INNER.with(|i| i.take()), Some(Dispatched::SlotBusy));
                assert_eq!(d.unread(), 2 * round, "both are counted, every time");
            }
            let naming: Vec<_> = LINES
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.contains("both_stage"))
                .cloned()
                .collect();
            assert_eq!(naming.len(), 2, "one line for each fault: {naming:?}");
            assert_eq!(
                naming.iter().filter(|l| l.contains("dropped")).count(),
                1,
                "{naming:?}"
            );
        }

        /// An entity that already has a filed entry is open: declaring it
        /// again is refused before anything is noted, as the probe refuses a
        /// second row of the same id.
        #[test]
        fn declaring_an_open_entity_again_is_refused() {
            let cell = leak_cell::<Probe<10, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            frame
                .push(nros_node::executor::NodeId::from_raw(0), "cam")
                .unwrap();
            let mut reg = Registrar::from_frame(None, &mut frame);
            reg.declare_device_callback("detector", "on_result")
                .unwrap();
            reg.dispatcher("detector", "on_result").unwrap();
            reg.file("detector", [1; crate::extension::ENTRY_BYTES])
                .unwrap();
            assert_eq!(
                reg.declare_device_callback("detector", "on_again").err(),
                Some(NodeDeclError::Metadata(NodeMetadataError::DuplicateId))
            );
            // The refused second open noted nothing: its callback name is
            // still free for another stage.
            assert!(reg.dispatcher("tracker", "on_again").is_ok());
        }

        /// A registration that declares more names than the frame remembers
        /// cannot have a stage's names checked: refused, and the log names
        /// the bound.
        #[test]
        fn a_full_name_table_is_refused_and_logged() {
            capture_lines();
            let cell = leak_cell::<Probe<11, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            let mut name = String::new();
            for i in 0..=crate::node::MAX_FRAME_NAMES {
                name.clear();
                name.push_str("overflow_timer");
                name.push_str(&i.to_string());
                frame.note_entity(&name, None);
            }
            let mut reg = Registrar::from_frame(None, &mut frame);
            assert_eq!(
                reg.dispatcher("overflow_stage", "on_result").err(),
                Some(NodeDeclError::Metadata(NodeMetadataError::Capacity))
            );
            let bound = crate::node::MAX_FRAME_NAMES.to_string();
            let told = LINES
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("overflow_stage") && l.contains(&bound));
            assert!(told, "the log names the stage and the name bound");
        }

        /// Fill `frame`'s name table with `rows` rows, as component entities
        /// do: a timer with its own callback name notes two rows (its id and
        /// that name), one whose callback name is its id notes one.
        fn fill_names(frame: &mut crate::node::ComponentFrame<'_>, rows: usize) {
            let mut id = String::new();
            let mut cb = String::new();
            for i in 0..rows / 2 {
                id.clear();
                id.push_str("named_timer");
                id.push_str(&i.to_string());
                cb.clear();
                cb.push_str("on_named");
                cb.push_str(&i.to_string());
                frame.note_entity(&id, Some(&cb));
            }
            if rows % 2 == 1 {
                frame.note_entity("odd_timer", Some("odd_timer"));
            }
        }

        /// A stage notes two rows (its id and its callback name) once, though
        /// its metadata and its dispatcher both note them. With exactly two
        /// rows left it fits, and a later entity may not take its callback
        /// name.
        #[test]
        fn a_stage_in_the_last_two_name_rows_keeps_its_callback_name() {
            let cell = leak_cell::<Probe<12, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            frame
                .push(nros_node::executor::NodeId::from_raw(0), "cam")
                .unwrap();
            // Fifteen timers with their own callback names: 30 of 32 rows.
            fill_names(&mut frame, crate::node::MAX_FRAME_NAMES - 2);
            {
                let mut reg = Registrar::from_frame(None, &mut frame);
                // The live order a stage takes: metadata, then dispatcher.
                reg.declare_device_callback("edge_stage", "on_edge")
                    .unwrap();
                reg.dispatcher("edge_stage", "on_edge").unwrap();
            }
            // What `__declare_entity` asks before it declares a timer.
            assert_eq!(
                frame.admit_entity("late_timer", Some("on_edge")).err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            assert_eq!(
                frame.admit_entity("on_edge", Some("on_edge")).err(),
                Some(NodeDeclError::InvalidCallbackName)
            );
            // The table is full, not overflowed: every check still answers.
            assert_eq!(frame.entity_declared("edge_stage"), Ok(false));
        }

        /// With one name row left, a stage's two rows do not fit: the stage
        /// itself is refused, naming the bound, before it declares or notes
        /// anything.
        #[test]
        fn a_stage_without_room_for_both_names_is_refused_whole() {
            capture_lines();
            let cell = leak_cell::<Probe<13, false>>();
            let mut sink = sink_over(cell);
            let mut frame = crate::node::ComponentFrame::new(&mut sink);
            frame
                .push(nros_node::executor::NodeId::from_raw(0), "cam")
                .unwrap();
            // Fifteen named timers and one more: 31 of 32 rows.
            fill_names(&mut frame, crate::node::MAX_FRAME_NAMES - 1);
            {
                let mut reg = Registrar::from_frame(None, &mut frame);
                assert_eq!(
                    reg.declare_device_callback("full_stage", "on_full").err(),
                    Some(NodeDeclError::Metadata(NodeMetadataError::Capacity))
                );
                assert_eq!(
                    reg.dispatcher("full_stage", "on_full").err(),
                    Some(NodeDeclError::Metadata(NodeMetadataError::Capacity))
                );
            }
            let bound = crate::node::MAX_FRAME_NAMES.to_string();
            let told = LINES
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("full_stage") && l.contains(&bound));
            assert!(told, "the log names the stage and the name bound");
            // Not half-noted: no row of the stage is left, and the table did
            // not overflow, so every check still answers.
            assert_eq!(frame.entity_declared("full_stage"), Ok(false));
            assert_eq!(frame.name_used_by_other("x", "full_stage"), Ok(false));
            assert_eq!(frame.name_used_by_other("x", "on_full"), Ok(false));
            assert!(frame.admit_entity("late_timer", Some("on_full")).is_ok());
        }

        #[test]
        fn a_context_without_a_cell_has_no_payload() {
            struct NotACell;
            impl PublisherResolver for NotACell {
                fn publish_raw(&self, _: &str, _: &[u8]) -> NodeResult<()> {
                    Err(NodeDeclError::Runtime)
                }
            }
            let resolver = NotACell;
            let mut ctx = CallbackCtx::new(&[], &resolver);
            let mut call = ctx.__extension();
            assert!(call.payload().is_none());
            assert!(call.entry("detector").is_none());
            assert!(!call.has_component());
            assert_eq!(call.unread(), 0);
        }

        #[test]
        fn a_device_callback_is_recorded_under_the_probe_and_not_live() {
            use crate::node_metadata::{EntityKind, MetadataRecorder, TimerKind};
            let mut recorder: MetadataRecorder = MetadataRecorder::new();
            // The probe's sink records the node when the component creates it.
            crate::node::NodeRuntime::create_node(
                &mut recorder,
                crate::node_metadata::NodeId::new("cam"),
                crate::IntoNodeOptions::into_node_options("cam"),
            )
            .unwrap();
            {
                let mut sink = ProbeSink(crate::node::RecordSink {
                    recorder: &mut recorder,
                    launch_params: crate::node::LaunchParams::EMPTY,
                    seeded: true,
                });
                let mut frame = crate::node::ComponentFrame::new(&mut sink);
                frame
                    .push(nros_node::executor::NodeId::from_raw(0), "cam")
                    .unwrap();
                let mut reg = Registrar::from_frame(None, &mut frame);
                assert!(reg.executor().is_none());
                reg.declare_device_callback("detector", "on_result")
                    .unwrap();
                assert_eq!(
                    reg.declare_device_callback("other", "").err(),
                    Some(NodeDeclError::InvalidCallbackName)
                );
            }
            let rows: Vec<_> = recorder.entities().iter().collect();
            assert_eq!(rows.len(), 1);
            let row = rows[0];
            assert_eq!(row.id.as_str(), "detector");
            assert_eq!(row.node_id.as_str(), "cam");
            assert_eq!(row.kind, EntityKind::Timer);
            assert_eq!(row.timer_kind, TimerKind::Device);
            assert_eq!(
                row.callback_id.as_ref().map(|c| c.as_str()),
                Some("on_result")
            );
            assert_eq!(row.period_ms, None);

            // The live sink declares nothing: the executor counts the slot.
            // Called directly, so the test links no executor.
            let cell = leak_cell::<Probe<5, false>>();
            let mut live = ExecutorSink {
                cell: CellHandle::Static(cell),
                nodes: heapless::Vec::new(),
                node_identity: LaunchIdentity::NONE,
                remaps: crate::node::LaunchParams::EMPTY,
                qos_overrides: nros_rmw::QoSOverrideTable::EMPTY,
                launch_params: crate::node::LaunchParams::EMPTY,
            };
            let mut row = row.clone();
            crate::node::FrameSink::declare_extension_entity(&mut live, &mut row).unwrap();
            assert!(crate::node::FrameSink::extension_cell(&live).is_some());
        }
    }
}
